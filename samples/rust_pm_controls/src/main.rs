// SPDX-License-Identifier: GPL-3.0-or-later
//! PM controls, menus, dialogs and drawing from Rust, one source for
//! 32-bit (LX) and 64-bit (WE) programs, over `warpine-os2`'s `pm` module.
//!
//! It opens a standard window whose menu comes from its resources
//! (`controls.rc`, compiled by `os2rc` in `build.rs`), with a push button,
//! an entry field and a static text in its client. It sets and reads the
//! field's text, clicks the button by message (`BM_CLICK`), whose
//! `WM_COMMAND` the client checks, reads, checks and disables menu items,
//! loads the dialog resource modelessly and reads its items, and draws
//! lines and boxes with GPI. Then it waits for the user (the test's
//! script): the File menu's Dialog item, picked from the keyboard, runs the
//! dialog from its resources, the name typed there is read back when OK
//! ends it, and the program ends. An ok / FAIL line for each step and
//! "rust_pm_controls: done".
//!
//! Build (32-bit, or `x86_64-warpine-we.json` for WE), with `lx-link` and
//! `os2rc` on PATH:
//!   cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem \
//!     -Z json-target-spec --target ../../targets/i686-warpine-os2.json

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use warpine_os2::pm::{self, gpi, Class, EntryField, ListBox, Menu, Mle, Place};
use warpine_os2::profile;
use warpine_os2::sys;

const ID_BUTTON: u32 = 10;
const ID_ENTRY: u32 = 11;
const ID_LABEL: u32 = 12;
const ID_LIST: u32 = 13;
const ID_MLE: u32 = 14;
/// A fallback: the program ends by itself if nobody picks the menu item.
const QUIT_TIMER: sys::ULONG = 1;
const QUIT_AFTER_MS: sys::ULONG = 20_000;

// controls.rc's ids.
const ID_MAIN: u32 = 1;
const IDM_FILE: u16 = 100;
const IDM_DIALOG: u16 = 101;
const IDM_CHECK: u16 = 102;
const IDM_EXIT: u16 = 103;
const ID_DLG: u32 = 200;
const ID_DLG_LABEL: u32 = 201;
const ID_DLG_EDIT: u32 = 202;

static COMMANDS: AtomicU32 = AtomicU32::new(0);
static COMMAND_OK: AtomicBool = AtomicBool::new(false);
static PAINTED: AtomicBool = AtomicBool::new(false);
static FAILURES: AtomicU32 = AtomicU32::new(0);
/// The modal dialog's run: its WM_INITDLG seen, the name typed when OK
/// came. (Warpine queues WM_INITDLG, so the modeless dialog, destroyed
/// at once, never sees its own.)
static MODAL: AtomicBool = AtomicBool::new(false);
static MODAL_INITDLG: AtomicU32 = AtomicU32::new(0);
static TYPED_OK: AtomicBool = AtomicBool::new(false);
static MENU_PICKED: AtomicBool = AtomicBool::new(false);
static DIALOG_RESULT: AtomicU32 = AtomicU32::new(0);

fn report(what: &str, ok: bool) {
    let _ = warpine_os2::file::write_stdout(if ok { b"rust_pm_controls: ok " } else { b"rust_pm_controls: FAIL " });
    let _ = warpine_os2::file::write_stdout(what.as_bytes());
    let _ = warpine_os2::file::write_stdout(b"\r\n");
    if !ok { FAILURES.fetch_add(1, Ordering::Relaxed); }
}

/// The dialog of `controls.rc`: modeless it only answers; run modally it
/// empties the entry field and gives it the focus, and on OK reads what
/// was typed before the default processing dismisses it.
unsafe extern "C" fn dialog_proc(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
    match msg {
        sys::WM_INITDLG => {
            if !MODAL.load(Ordering::Relaxed) { return core::ptr::null_mut(); }
            MODAL_INITDLG.fetch_add(1, Ordering::Relaxed);
            pm::set_item_text(hwnd, ID_DLG_EDIT, c"");
            // SAFETY: plain values; the entry field is this dialog's.
            unsafe { sys::WinSetFocus(sys::HWND_DESKTOP, sys::WinWindowFromID(hwnd, ID_DLG_EDIT)) };
            pm::mp_from_long(1) // the focus was set here
        }
        sys::WM_COMMAND => {
            if u32::from(pm::short1_from_mp(mp1)) == sys::DID_OK {
                let mut buf = [0u8; 32];
                TYPED_OK.store(pm::item_text(hwnd, ID_DLG_EDIT, &mut buf) == b"Rust", Ordering::Relaxed);
            }
            pm::default_dialog(hwnd, msg, mp1, mp2)
        }
        _ => pm::default_dialog(hwnd, msg, mp1, mp2),
    }
}

unsafe extern "C" fn client_proc(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
    match msg {
        sys::WM_COMMAND => {
            let (id, source) = (pm::short1_from_mp(mp1), u32::from(pm::short1_from_mp(mp2)));
            if u32::from(id) == ID_BUTTON {
                // The button's click: its id, from a push button.
                COMMANDS.fetch_add(1, Ordering::Relaxed);
                COMMAND_OK.store(source == sys::CMDSRC_PUSHBUTTON, Ordering::Relaxed);
            } else if id == IDM_DIALOG && source == sys::CMDSRC_MENU {
                // The menu's Dialog item: the dialog from the resources.
                MENU_PICKED.store(true, Ordering::Relaxed);
                MODAL.store(true, Ordering::Relaxed);
                DIALOG_RESULT.store(pm::dialog_box(hwnd, dialog_proc, ID_DLG), Ordering::Relaxed);
                pm::post(hwnd, sys::WM_QUIT);
            } else if id == IDM_EXIT {
                pm::post(hwnd, sys::WM_QUIT);
            }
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
                    let id = unsafe { sys::WinStartTimer(sys::WinQueryAnchorBlock(hwnd), hwnd, QUIT_TIMER, QUIT_AFTER_MS) };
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

/// The menu bar of `controls.rc`: its items' texts, a check mark and a
/// disabled item, set and read back.
fn menu_checks(frame: sys::HWND) {
    let menu = Menu::of_frame(frame);
    report("FCF_MENU: the menu bar from the resources", menu.is_some());
    let Some(menu) = menu else { return };
    let mut buf = [0u8; 32];
    report("MM_QUERYITEMCOUNT: one item on the bar", menu.item_count() == 1);
    report("MM_QUERYITEMTEXT: the bar's and a submenu's item",
           menu.item_text(IDM_FILE, &mut buf) == b"~File" && menu.item_text(IDM_DIALOG, &mut buf) == b"~Dialog...");
    report("MM_QUERYITEMTEXT: no such item, no text", menu.item_text(999, &mut buf).is_empty());
    report("MM_SETITEMATTR / MM_QUERYITEMATTR: checked, then not",
           !menu.is_checked(IDM_CHECK) && menu.set_checked(IDM_CHECK, true) && menu.is_checked(IDM_CHECK)
           && menu.set_checked(IDM_CHECK, false) && !menu.is_checked(IDM_CHECK));
    report("MIA_DISABLED: disabled, then enabled",
           menu.set_enabled(IDM_EXIT, false) && !menu.is_enabled(IDM_EXIT)
           && menu.set_enabled(IDM_EXIT, true) && menu.is_enabled(IDM_EXIT));
}

/// The dialog of `controls.rc`, loaded modelessly: its items from the
/// resources, one changed and read back.
fn modeless_checks(frame: sys::HWND) {
    let dialog = pm::load_dialog(frame, dialog_proc, ID_DLG);
    report("WinLoadDlg: the dialog from the resources", dialog.is_some());
    let Some(dialog) = dialog else { return };
    let mut buf = [0u8; 32];
    report("WinQueryDlgItemText: the label's text from the template",
           pm::item_text(dialog, ID_DLG_LABEL, &mut buf) == b"Your name:");
    report("WinSetDlgItemText / WinQueryDlgItemText (entry field)",
           pm::set_item_text(dialog, ID_DLG_EDIT, c"in a dialog") && pm::item_text(dialog, ID_DLG_EDIT, &mut buf) == b"in a dialog");
    report("WinSendDlgItemMsg: the OK button is the default one",
           pm::long_from_mp(pm::send_item(dialog, sys::DID_OK, sys::WM_QUERYDLGCODE, core::ptr::null_mut(), core::ptr::null_mut()))
               & sys::DLGC_DEFAULT != 0);
    report("WinDestroyWindow (the modeless dialog)", pm::destroy(dialog));
}

/// The controls' own messages through `pm`'s wrappers (round eight T2):
/// a list box's items and selection, an MLE's text and selection, an
/// entry field's limit, selection and read-only state, a font set and read
/// back, and the user profile's strings and data.
fn control_checks(client: sys::HWND, entry: Option<sys::HWND>) {
    let mut buf = [0u8; 64];
    let list = pm::create_child(client, Class::BuiltIn(sys::WC_LISTBOX), c"", sys::WS_VISIBLE,
                                Place { x: 320, y: 20, cx: 120, cy: 100 }, ID_LIST).map(ListBox);
    let mle = pm::create_child(client, Class::BuiltIn(sys::WC_MLE), c"", sys::MLS_BORDER | sys::WS_VISIBLE,
                               Place { x: 20, y: 150, cx: 280, cy: 60 }, ID_MLE).map(Mle);
    report("WinCreateWindow (list box, MLE)", list.is_some() && mle.is_some());
    if let Some(list) = list {
        report("LM_INSERTITEM at the end, LM_QUERYITEMCOUNT",
               list.push(c"pear") == Some(0) && list.push(c"apple") == Some(1) && list.count() == 2);
        report("LM_QUERYITEMTEXT", list.item_text(1, &mut buf) == b"apple");
        report("LM_QUERYSELECTION: none, then the one selected",
               list.selection().is_none() && list.select(1, true) && list.selection() == Some(1));
        report("LM_DELETEITEM, LM_DELETEALL", list.remove(0) == Some(1) && list.clear() && list.count() == 0);
    }
    if let Some(mle) = mle {
        report("MLM_INSERT, MLM_QUERYTEXTLENGTH", mle.insert(c"Hello, Rust") == 11 && mle.text_length() == 11);
        report("MLM_SETSEL / MLM_QUERYSEL", mle.set_selection(7, 11) && mle.selection() == (7, 11));
        report("MLM_DELETE", mle.delete(5, 6) == 6 && mle.text_length() == 5);
        report("MLM_SETREADONLY / MLM_QUERYREADONLY", !mle.set_read_only(true) && mle.is_read_only());
    }
    if let Some(entry) = entry.map(EntryField) {
        // Whether a limit also cuts WinSetWindowText's text short is not
        // documented: only the message's result is checked.
        report("EM_SETTEXTLIMIT", entry.set_limit(64));
        report("EM_SETSEL / EM_QUERYSEL", entry.set_selection(1, 3) && entry.selection() == (1, 3));
        report("EM_SETREADONLY / EM_QUERYREADONLY", !entry.set_read_only(true) && entry.is_read_only()
               && entry.set_read_only(false));
        report("PP_FONTNAMESIZE set and read back", pm::set_font(entry.0, c"12.Courier") && pm::font(entry.0, &mut buf) == b"12.Courier");
    }
    let (app, key) = (c"RustPmControls", c"Greeting");
    report("PrfWriteProfileString / PrfQueryProfileString",
           profile::write_string(profile::USER, app, key, Some(c"hello"))
           && profile::read_string(profile::USER, app, key, &mut buf) == Some(&b"hello"[..]));
    report("PrfWriteProfileData / PrfQueryProfileData",
           profile::write_data(profile::USER, app, c"Bytes", &[1, 0, 2])
           && profile::read_data(profile::USER, app, c"Bytes", &mut buf) == Some(&[1u8, 0, 2][..]));
    report("a profile key deleted reads as none",
           profile::write_string(profile::USER, app, key, None) && profile::write_string(profile::USER, app, c"Bytes", None)
           && profile::read_string(profile::USER, app, key, &mut buf).is_none());
}

/// Entry point, called by `warpine-os2-rt::_start`.
#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let Some(anchor) = pm::Anchor::new() else { report("WinInitialize", false); return 1 };
    let Some(queue) = pm::Queue::new(&anchor) else { report("WinCreateMsgQueue", false); return 1 };
    report("WinRegisterClass", anchor.register_class(c"RustPmControls", client_proc, sys::CS_SIZEREDRAW));
    let Some((frame, client)) = pm::create_std_window_from(c"RustPmControls", c"Rust PM controls",
                                                            sys::FCF_TITLEBAR | sys::FCF_SYSMENU | sys::FCF_SIZEBORDER
                                                                | sys::FCF_MENU, ID_MAIN)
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
    menu_checks(frame);
    modeless_checks(frame);
    control_checks(client, entry);
    // SAFETY: plain values; the client is this program's.
    unsafe { sys::WinSetFocus(sys::HWND_DESKTOP, client) };
    anchor.run(&queue);
    report("BM_CLICK: one WM_COMMAND, from the button", COMMANDS.load(Ordering::Relaxed) == 1 && COMMAND_OK.load(Ordering::Relaxed));
    report("painted before WM_QUIT", PAINTED.load(Ordering::Relaxed));
    report("the menu's Dialog item picked from the keyboard (CMDSRC_MENU)", MENU_PICKED.load(Ordering::Relaxed));
    report("WinDlgBox: the dialog from the resources, ended by OK",
           DIALOG_RESULT.load(Ordering::Relaxed) == sys::DID_OK && MODAL_INITDLG.load(Ordering::Relaxed) == 1);
    report("the name typed in the dialog, read when OK came", TYPED_OK.load(Ordering::Relaxed));
    report("message parameters", pm::short2_from_mp(pm::mp_from_2short(3, 7)) == 7 && pm::short1_from_mp(pm::mp_from_2short(3, 7)) == 3);
    report("WinDestroyWindow", pm::destroy(frame));
    drop(queue);
    drop(anchor);
    let _ = warpine_os2::file::write_stdout(b"rust_pm_controls: done\r\n");
    FAILURES.load(Ordering::Relaxed)
}
