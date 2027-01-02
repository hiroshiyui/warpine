// SPDX-License-Identifier: GPL-3.0-or-later
//! A Presentation Manager window from Rust, one source for 32-bit (LX)
//! and 64-bit (WE) programs, over `warpine-os2`'s `pm` module and the
//! bindings `gen_api gen-rust-sys` generates from the C SDK's headers.
//!
//! It opens a standard window, paints a line of text, reads its title
//! back and ends itself with a timer, writing an ok / FAIL line for each
//! step and "rust_pm_hello: done".
//!
//! Build (32-bit, or `x86_64-warpine-we.json` for WE):
//!   cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem \
//!     -Z json-target-spec --target ../../targets/i686-warpine-os2.json

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use warpine_os2::pm;
use warpine_os2::sys;

/// The text the client paints.
const GREETING: &[u8] = b"Hello from Rust on Presentation Manager";
/// The timer that ends the program once it has painted.
const QUIT_TIMER: sys::ULONG = 1;

static PAINTED: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);

fn report(what: &str, ok: bool) {
    let _ = warpine_os2::file::write_stdout(if ok { b"rust_pm_hello: ok " } else { b"rust_pm_hello: FAIL " });
    let _ = warpine_os2::file::write_stdout(what.as_bytes());
    let _ = warpine_os2::file::write_stdout(b"\r\n");
    if !ok { FAILURES.fetch_add(1, Ordering::Relaxed); }
}

unsafe extern "C" fn client_proc(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
    match msg {
        sys::WM_PAINT => {
            pm::paint(hwnd, |hps, rect| {
                let filled = pm::fill(hps, rect, sys::CLR_WHITE);
                let drawn = pm::text_at(hps, 20, 40, GREETING);
                if !PAINTED.swap(true, Ordering::Relaxed) {
                    report("WinFillRect", filled);
                    report("GpiCharStringAt", drawn);
                    // SAFETY: plain values; the window is this client.
                    let id = unsafe { sys::WinStartTimer(sys::WinQueryAnchorBlock(hwnd), hwnd, QUIT_TIMER, 300) };
                    report("WinStartTimer", id != 0);
                }
            });
            core::ptr::null_mut()
        }
        sys::WM_TIMER => {
            report("WM_TIMER", true);
            pm::post(hwnd, sys::WM_QUIT);
            core::ptr::null_mut()
        }
        // SAFETY: the message's own parameters.
        _ => unsafe { pm::default(hwnd, msg, mp1, mp2) },
    }
}

/// Entry point, called by `warpine-os2-rt::_start`.
#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let Some(anchor) = pm::Anchor::new() else { report("WinInitialize", false); return 1 };
    report("WinInitialize", true);
    let Some(queue) = pm::Queue::new(&anchor) else { report("WinCreateMsgQueue", false); return 1 };
    report("WinCreateMsgQueue", true);
    // SAFETY: `client_proc` is a window procedure.
    report("WinRegisterClass", unsafe { anchor.register_class(c"RustPmHello", client_proc, sys::CS_SIZEREDRAW) });
    let title = c"Rust on PM";
    let Some((frame, client)) = pm::create_std_window(c"RustPmHello", title,
                                                       sys::FCF_TITLEBAR | sys::FCF_SHELLPOSITION | sys::FCF_SYSMENU | sys::FCF_SIZEBORDER | sys::FCF_TASKLIST)
    else { report("WinCreateStdWindow", false); return 1 };
    report("WinCreateStdWindow", client != 0);
    let mut text = [0u8; 32];
    // SAFETY: `text` holds the bytes the count names.
    let len = unsafe { sys::WinQueryWindowText(frame, text.len() as sys::LONG, text.as_mut_ptr().cast()) };
    report("WinQueryWindowText", text.get(..len.max(0) as usize) == Some(title.to_bytes()));
    anchor.run(&queue);
    report("painted before WM_QUIT", PAINTED.load(Ordering::Relaxed));
    // SAFETY: the frame this program made.
    report("WinDestroyWindow", unsafe { sys::WinDestroyWindow(frame) } != 0);
    drop(queue);
    drop(anchor);
    let _ = warpine_os2::file::write_stdout(b"rust_pm_hello: done\r\n");
    FAILURES.load(Ordering::Relaxed)
}
