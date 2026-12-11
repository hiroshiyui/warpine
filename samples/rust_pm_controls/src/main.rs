// SPDX-License-Identifier: GPL-3.0-or-later
//! PM controls and drawing from Rust, one source for 32-bit (LX) and
//! 64-bit (WE) programs, over `warpine-os2`'s `pm` module.
//!
//! It opens a standard window with a push button, an entry field and a
//! static text in its client, sets and reads the field's text, clicks the
//! button by message (`BM_CLICK`), whose `WM_COMMAND` the client checks,
//! draws lines and boxes with GPI, and ends itself with a timer: an
//! ok / FAIL line for each step and "rust_pm_controls: done".
//!
//! Build (32-bit, or `x86_64-warpine-we.json` for WE):
//!   cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem \
//!     -Z json-target-spec --target ../../targets/i686-warpine-os2.json

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use warpine_os2::pm::{self, gpi, Class, Place};
use warpine_os2::sys;

const ID_BUTTON: u32 = 10;
const ID_ENTRY: u32 = 11;
const ID_LABEL: u32 = 12;
const QUIT_TIMER: sys::ULONG = 1;

static COMMANDS: AtomicU32 = AtomicU32::new(0);
static COMMAND_OK: AtomicBool = AtomicBool::new(false);
static PAINTED: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);

fn report(what: &str, ok: bool) {
    let _ = warpine_os2::file::write_stdout(if ok { b"rust_pm_controls: ok " } else { b"rust_pm_controls: FAIL " });
    let _ = warpine_os2::file::write_stdout(what.as_bytes());
    let _ = warpine_os2::file::write_stdout(b"\r\n");
    if !ok { FAILURES.fetch_add(1, Ordering::Relaxed); }
}

unsafe extern "C" fn client_proc(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
    match msg {
        // The button's click: its id, from a push button.
        sys::WM_COMMAND => {
            COMMANDS.fetch_add(1, Ordering::Relaxed);
            COMMAND_OK.store(u32::from(pm::short1_from_mp(mp1)) == ID_BUTTON
                             && u32::from(pm::short1_from_mp(mp2)) == sys::CMDSRC_PUSHBUTTON, Ordering::Relaxed);
            core::ptr::null_mut()
        }
        sys::WM_PAINT => {
            pm::paint(hwnd, |hps, rect| {
                pm::fill(hps, rect, sys::CLR_WHITE);
                let drawn = gpi::set_color(hps, sys::CLR_RED as i32)
                    && gpi::move_to(hps, 20, 20) && gpi::line_to(hps, 200, 20) && gpi::line_to(hps, 200, 60)
                    && gpi::set_color(hps, sys::CLR_BLUE as i32)
                    && gpi::move_to(hps, 220, 20) && gpi::box_to(hps, 300, 60, true);
                if !PAINTED.swap(true, Ordering::Relaxed) {
                    report("GpiSetColor, GpiMove, GpiLine, GpiBox", drawn);
                    // SAFETY: plain values; the window is this client.
                    let id = unsafe { sys::WinStartTimer(sys::WinQueryAnchorBlock(hwnd), hwnd, QUIT_TIMER, 300) };
                    report("WinStartTimer", id != 0);
                }
            });
            core::ptr::null_mut()
        }
        sys::WM_TIMER => {
            pm::post(hwnd, sys::WM_QUIT);
            core::ptr::null_mut()
        }
        _ => pm::default(hwnd, msg, mp1, mp2),
    }
}

/// Entry point, called by `warpine-os2-rt::_start`.
#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let Some(anchor) = pm::Anchor::new() else { report("WinInitialize", false); return 1 };
    let Some(queue) = pm::Queue::new(&anchor) else { report("WinCreateMsgQueue", false); return 1 };
    report("WinRegisterClass", anchor.register_class(c"RustPmControls", client_proc, sys::CS_SIZEREDRAW));
    let Some((frame, client)) = pm::create_std_window(c"RustPmControls", c"Rust PM controls",
                                                       sys::FCF_TITLEBAR | sys::FCF_SYSMENU | sys::FCF_SIZEBORDER)
    else { report("WinCreateStdWindow", false); return 1 };
    let button = pm::create_child(client, Class::BuiltIn(sys::WC_BUTTON), c"Click", sys::BS_PUSHBUTTON | sys::WS_VISIBLE,
                                  Place { x: 20, y: 80, cx: 100, cy: 30 }, ID_BUTTON);
    let entry = pm::create_child(client, Class::BuiltIn(sys::WC_ENTRYFIELD), c"", sys::ES_MARGIN | sys::WS_VISIBLE,
                                 Place { x: 140, y: 84, cx: 160, cy: 22 }, ID_ENTRY);
    let label = pm::create_child(client, Class::BuiltIn(sys::WC_STATIC), c"A label", sys::SS_TEXT | sys::WS_VISIBLE,
                                 Place { x: 20, y: 120, cx: 200, cy: 20 }, ID_LABEL);
    report("WinCreateWindow (button, entry field, static)", button.is_some() && entry.is_some() && label.is_some());
    report("WinWindowFromID", pm::child(client, ID_ENTRY) == entry);
    let mut buf = [0u8; 32];
    let set = entry.is_some_and(|e| pm::set_text(e, c"typed by Rust"));
    report("WinSetWindowText / WinQueryWindowText (entry field)",
           set && entry.is_some_and(|e| pm::text(e, &mut buf) == b"typed by Rust"));
    if let Some(b) = button { pm::send(b, sys::BM_CLICK, pm::mp_from_long(1), core::ptr::null_mut()); }
    anchor.run(&queue);
    report("BM_CLICK: one WM_COMMAND, from the button", COMMANDS.load(Ordering::Relaxed) == 1 && COMMAND_OK.load(Ordering::Relaxed));
    report("painted before WM_QUIT", PAINTED.load(Ordering::Relaxed));
    report("message parameters", pm::short2_from_mp(pm::mp_from_2short(3, 7)) == 7 && pm::short1_from_mp(pm::mp_from_2short(3, 7)) == 3);
    // SAFETY: the frame this program made.
    report("WinDestroyWindow", unsafe { sys::WinDestroyWindow(frame) } != 0);
    drop(queue);
    drop(anchor);
    let _ = warpine_os2::file::write_stdout(b"rust_pm_controls: done\r\n");
    FAILURES.load(Ordering::Relaxed)
}
