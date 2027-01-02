// SPDX-License-Identifier: GPL-3.0-or-later
//! More of PM from Rust, one source for 32-bit (LX) and 64-bit (WE)
//! programs, over `warpine-os2`'s `pm` module (round thirty-two): menu
//! items added, renamed and removed, a pop-up menu, accelerator keys, a
//! value set, a container's records by index and its selection, a
//! notebook's page removed, the clipboard's text, a help instance, and
//! drag and drop (`pm::drag`).
//!
//! Its checks at the start need no user. Then it shows the pop-up menu and
//! waits for the test's script: Enter picks the pop-up's Copy item, Ctrl+O
//! and F5 are the accelerator table's keys, and a drag with button 2
//! inside the client is offered (`WM_BEGINDRAG`), accepted (`DM_DRAGOVER`)
//! and dropped (`DM_DROP`) there, which ends the program. An ok / FAIL
//! line for each step and "rust_pm_more: done".
//!
//! Build (32-bit, or `x86_64-warpine-we.json` for WE), with `lx-link` and
//! `os2rc` on PATH:
//!   cargo build -Z build-std=core,alloc -Z build-std-features=compiler-builtins-mem \
//!     -Z json-target-spec --target ../../targets/i686-warpine-os2.json

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use warpine_os2::pm::{self, drag, Accelerators, Class, Clipboard, Container, Help, Menu, Notebook, Place, ValueSet};
use warpine_os2::sys;

const ID_VALUESET: u32 = 10;
const ID_CNR: u32 = 11;
const ID_NOTEBOOK: u32 = 12;
/// A fallback: the program ends by itself if the script never drags.
const QUIT_TIMER: sys::ULONG = 1;
const QUIT_AFTER_MS: sys::ULONG = 20_000;

// more.rc's ids.
const ID_MAIN: u32 = 1;
const ID_POPUP: u32 = 2;
const IDM_FILE: u16 = 100;
const IDM_OPEN: u16 = 101;
const IDM_COPY: u16 = 110;
const IDM_PASTE: u16 = 111;
/// What an item's handle points to in this program's checks.
static HANDLE_TARGET: u32 = 0x600D;
/// The list box the handle checks make.
const ID_HANDLE_LIST: u32 = 77;
/// An item this program adds to the File menu.
const IDM_ADDED: u16 = 120;

/// What the drag offers, and what its target must find.
const DRAG_KIND: &core::ffi::CStr = c"Plain Text";
const DRAG_RMF: &core::ffi::CStr = c"<DRM_SHAREDMEM,DRF_TEXT>";
const DRAG_NAME: &core::ffi::CStr = c"RUST.TXT";
const DRAG_ITEM_ID: u32 = 7;

static FAILURES: AtomicU32 = AtomicU32::new(0);
/// The commands the script's keys bring, by where they come from.
static POPUP_COPY: AtomicU32 = AtomicU32::new(0);
static ACCEL_OPEN: AtomicU32 = AtomicU32::new(0);
static ACCEL_COPY: AtomicU32 = AtomicU32::new(0);
static OTHER_COMMANDS: AtomicU32 = AtomicU32::new(0);
/// The drag: begun once, its DRAGINFO read by the target in DM_DRAGOVER
/// and DM_DROP, and dropped on the client.
static DRAGS: AtomicU32 = AtomicU32::new(0);
static DRAG_MADE: AtomicBool = AtomicBool::new(false);
static OVER: AtomicU32 = AtomicU32::new(0);
static OVER_OK: AtomicBool = AtomicBool::new(false);
static DROPS: AtomicU32 = AtomicU32::new(0);
static DROP_OK: AtomicBool = AtomicBool::new(false);
static DROPPED_ON_CLIENT: AtomicBool = AtomicBool::new(false);

fn report(what: &str, ok: bool) {
    let _ = warpine_os2::file::write_stdout(if ok { b"rust_pm_more: ok " } else { b"rust_pm_more: FAIL " });
    let _ = warpine_os2::file::write_stdout(what.as_bytes());
    let _ = warpine_os2::file::write_stdout(b"\r\n");
    if !ok { FAILURES.fetch_add(1, Ordering::Relaxed); }
}

/// The one item this program drags.
fn offered() -> drag::Item<'static> {
    drag::Item { kind: DRAG_KIND, rmf: DRAG_RMF, container: c"C:\\", source_name: DRAG_NAME, target_name: DRAG_NAME,
                 operations: (sys::DO_COPYABLE | sys::DO_MOVEABLE) as u16, id: DRAG_ITEM_ID }
}

/// Whether `info` is the drag this program offers, as a target reads it.
fn is_offered(info: &drag::Info) -> bool {
    let mut buf = [0u8; 64];
    info.count() == 1
        && info.is_kind(0, DRAG_KIND)
        && info.renders(0, c"DRM_SHAREDMEM", c"DRF_TEXT")
        && !info.renders(0, c"DRM_OS2FILE", c"DRF_TEXT")
        && info.name(0, drag::Name::Source, &mut buf) == DRAG_NAME.to_bytes()
        && info.operations(0) == (sys::DO_COPYABLE | sys::DO_MOVEABLE) as u16
}

unsafe extern "C" fn client_proc(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
    match msg {
        sys::WM_COMMAND => {
            let (id, source) = (pm::short1_from_mp(mp1), u32::from(pm::short1_from_mp(mp2)));
            let counter = match (id, source) {
                (IDM_COPY, sys::CMDSRC_MENU) => &POPUP_COPY,
                (IDM_OPEN, sys::CMDSRC_ACCELERATOR) => &ACCEL_OPEN,
                (IDM_COPY, sys::CMDSRC_ACCELERATOR) => &ACCEL_COPY,
                _ => &OTHER_COMMANDS,
            };
            counter.fetch_add(1, Ordering::Relaxed);
            core::ptr::null_mut()
        }
        sys::WM_BEGINDRAG => {
            DRAGS.fetch_add(1, Ordering::Relaxed);
            if let Some(info) = drag::Info::new(hwnd, &[offered()]) {
                DRAG_MADE.store(true, Ordering::Relaxed);
                // SAFETY: plain values; the system's file pointer.
                let icon = unsafe { sys::WinQuerySysPointer(sys::HWND_DESKTOP, sys::SPTR_FILE as i32, 0) };
                DROPPED_ON_CLIENT.store(info.drag(hwnd, icon) == Some(hwnd), Ordering::Relaxed);
            }
            pm::post(hwnd, sys::WM_QUIT);
            pm::mp_from_long(1)
        }
        sys::DM_DRAGOVER => {
            // SAFETY: DM_DRAGOVER's first parameter, while it is handled.
            let ok = unsafe { drag::Info::access(mp1) }.is_some_and(|info| is_offered(&info));
            if OVER.fetch_add(1, Ordering::Relaxed) == 0 { OVER_OK.store(ok, Ordering::Relaxed); }
            if ok { pm::mp_from_2short(sys::DOR_DROP as u16, sys::DO_COPY as u16) } else { pm::mp_from_2short(sys::DOR_NEVERDROP as u16, 0) }
        }
        sys::DM_DROP => {
            // SAFETY: DM_DROP's first parameter, while it is handled.
            let ok = unsafe { drag::Info::accept(mp1) }.is_some_and(|info| is_offered(&info));
            DROPS.fetch_add(1, Ordering::Relaxed);
            DROP_OK.store(ok, Ordering::Relaxed);
            core::ptr::null_mut()
        }
        sys::WM_PAINT => {
            pm::paint(hwnd, |hps, rect| { pm::fill(hps, rect, sys::CLR_WHITE as i32); });
            core::ptr::null_mut()
        }
        sys::WM_TIMER if pm::short1_from_mp(mp1) as sys::ULONG == QUIT_TIMER => {
            pm::post(hwnd, sys::WM_QUIT);
            core::ptr::null_mut()
        }
        // SAFETY: the message's own parameters.
        _ => unsafe { pm::default(hwnd, msg, mp1, mp2) },
    }
}

/// Menu items added, renamed and removed (`MM_INSERTITEM`,
/// `MM_SETITEMTEXT`, `MM_DELETEITEM`).
fn menu_checks(frame: sys::HWND) {
    let Some(bar) = Menu::of_frame(frame) else { report("the frame's menu bar", false); return };
    let mut buf = [0u8; 32];
    report("the menu bar from the resources: one item", bar.item_count() == 1 && bar.item_text(IDM_FILE, &mut buf) == b"~File");
    report("MM_INSERTITEM: a second item on the bar, at position 1", bar.push_item(IDM_ADDED, c"~Added") == Some(1) && bar.item_count() == 2);
    // Handles are pointer-sized (ADR-0214): a pointer, and a value with
    // every high bit the program's width has.
    let (pointer, token) = (&raw const HANDLE_TARGET as usize, usize::MAX - 0x1234);
    report("MM_SETITEMHANDLE, MM_QUERYITEM's hItem: a pointer and a value of this program's width, whole",
           bar.set_item_handle(IDM_ADDED, pointer) && bar.item_handle(IDM_ADDED) == Some(pointer)
           && bar.set_item_handle(IDM_ADDED, token) && bar.item_handle(IDM_ADDED) == Some(token)
           && bar.item_handle(IDM_ADDED + 500).is_none());
    report("... its text read back", bar.item_text(IDM_ADDED, &mut buf) == b"~Added");
    report("MM_SETITEMTEXT, in the bar and in a submenu",
           bar.set_item_text(IDM_ADDED, c"~Renamed") && bar.item_text(IDM_ADDED, &mut buf) == b"~Renamed"
           && bar.set_item_text(IDM_OPEN, c"~Open...") && bar.item_text(IDM_OPEN, &mut buf) == b"~Open...");
    report("MM_SETITEMTEXT of an item that is not there fails", !bar.set_item_text(999, c"none"));
    report("MM_DELETEITEM of an item that is not there: the count unchanged", bar.delete_item(999) == 2);
    report("MM_DELETEITEM: the bar has one item again", bar.delete_item(IDM_ADDED) == 1 && bar.item_count() == 1
           && bar.item_text(IDM_ADDED, &mut buf).is_empty());
}

/// The accelerator table of the resources, as the frame's and by itself.
fn accelerator_checks(anchor: &pm::Anchor, frame: sys::HWND) {
    let loaded = Accelerators::load(anchor, ID_MAIN);
    report("WinLoadAccelTable", loaded.is_some());
    report("WinLoadAccelTable of a table that is not there fails", Accelerators::load(anchor, 999).is_none());
    let Some(table) = loaded else { return };
    report("WinSetAccelTable for the frame, WinQueryAccelTable gives it back",
           table.set_for(anchor, Some(frame)) && Accelerators::of(anchor, Some(frame)) == Some(table));
    let second = Accelerators::load(anchor, ID_MAIN);
    report("a second table, destroyed (WinDestroyAccelTable); the frame keeps its own",
           second.is_some_and(|t| t.handle() != table.handle() && t.destroy()) && Accelerators::of(anchor, Some(frame)) == Some(table));
    let queue_table = Accelerators::load(anchor, ID_MAIN);
    report("the queue's table: none at first, then the one set for it",
           Accelerators::of(anchor, None).is_none()
           && queue_table.is_some_and(|t| t.set_for(anchor, None) && Accelerators::of(anchor, None) == Some(t)));
    report("... destroyed: the queue has none, the frame its own still",
           queue_table.is_some_and(|t| t.destroy()) && Accelerators::of(anchor, None).is_none()
           && Accelerators::of(anchor, Some(frame)) == Some(table));
}

/// A value set, a container's records by index and a notebook's page
/// removed.
fn control_checks(client: sys::HWND) {
    let at = |x, y, cx, cy| Place { x, y, cx, cy };
    let mut buf = [0u8; 32];
    let set = ValueSet::create(client, sys::VS_TEXT | sys::VS_BORDER | sys::WS_VISIBLE, at(10, 10, 120, 60), ID_VALUESET, 2, 3);
    report("WinCreateWindow (value set of 2 rows by 3 columns, its VSCDATA)", set.is_some() && pm::child(client, ID_VALUESET) == set.map(|s| s.0));
    if let Some(set) = set {
        report("VM_SETITEM: texts", set.set_text(1, 1, c"a") && set.set_text(2, 3, c"fig"));
        report("VM_QUERYITEM: the texts read back, cut to a short buffer",
               set.text(1, 1, &mut buf) == b"a" && set.text(2, 3, &mut buf) == b"fig" && set.text(2, 3, &mut buf[..3]) == b"fi"
               && set.text(1, 2, &mut buf).is_empty() && set.text(3, 1, &mut buf).is_empty());
        report("VM_SETITEM past the grid fails", !set.set_text(3, 1, c"x") && !set.set_text(1, 4, c"x"));
        report("VM_SELECTITEM, VM_QUERYSELECTEDITEM", set.select(2, 3) && set.selected() == (2, 3));
        report("VM_SELECTITEM past the grid fails, the selection kept", !set.select(3, 3) && set.selected() == (2, 3));
    }
    let cnr = pm::create_child(client, Class::BuiltIn(sys::WC_CONTAINER), c"", sys::WS_VISIBLE, at(140, 10, 120, 60), ID_CNR)
        .map(Container);
    report("WinCreateWindow (container)", cnr.is_some());
    if let Some(cnr) = cnr {
        cnr.set_view(sys::CV_TEXT);
        report("three records", cnr.push(c"one") && cnr.push(c"two") && cnr.push(c"three") && cnr.count() == 3);
        report("CM_QUERYRECORD (CMA_FIRST, CMA_NEXT): each record's text by its index",
               cnr.text_at(0, &mut buf) == b"one" && cnr.text_at(1, &mut buf) == b"two" && cnr.text_at(2, &mut buf) == b"three");
        report("... nothing past the last", cnr.text_at(3, &mut buf).is_empty());
        report("no record selected at first", cnr.selected(&mut buf).is_none());
        report("CM_SETRECORDEMPHASIS, CM_QUERYRECORDEMPHASIS (CRA_SELECTED)",
               cnr.select(1, true) && cnr.selected(&mut buf) == Some(&b"two"[..]));
        report("... taken away again", cnr.select(1, false) && cnr.selected(&mut buf).is_none());
        report("selecting a record that is not there fails", !cnr.select(3, true));
        report("CM_REMOVERECORD of one record (CMA_FREE)",
               cnr.remove(1) && cnr.count() == 2 && cnr.text_at(1, &mut buf) == b"three" && !cnr.remove(2));
    }
    let book = pm::create_child(client, Class::BuiltIn(sys::WC_NOTEBOOK), c"", sys::WS_VISIBLE, at(270, 10, 200, 120), ID_NOTEBOOK)
        .map(Notebook);
    if let Some(book) = book {
        let pages = (book.push_page(), book.push_page());
        if let (Some(first), Some(second)) = pages {
            report("BKM_SETTABTEXT, BKM_QUERYTABTEXT (its BOOKTEXT), cut to a short buffer",
                   book.set_tab_text(first, c"First") && book.tab_text(first, &mut buf) == b"First"
                   && book.tab_text(first, &mut buf[..4]) == b"Fir" && book.tab_text(second, &mut buf).is_empty());
            report("BKM_QUERYTABTEXT of a page that is not there", book.tab_text(first.wrapping_add(1000), &mut buf).is_empty());
            report("BKM_SETPAGEINFO, BKM_QUERYPAGEINFO (BOOKPAGEINFO at this program's width): a page's data and status line",
                   book.set_page_info(first, 0xDA7A, c"Ready") && book.page_info_of(first, &mut buf) == Some((0xDA7A, &b"Ready"[..]))
                   && book.page_info_of(first, &mut buf[..3]) == Some((0xDA7A, &b"Re"[..]))
                   && book.page_info_of(second, &mut buf) == Some((0, &b""[..])));
            report("BKM_QUERYPAGEINFO of a page that is not there", book.page_info_of(first.wrapping_add(1000), &mut buf).is_none());
            let (pointer, token) = (&raw const HANDLE_TARGET as usize, usize::MAX - 0x1234);
            report("BKM_SETPAGEDATA, BKM_QUERYPAGEDATA: a pointer and a value of this program's width, whole",
                   book.set_page_data(second, pointer) && book.page_data(second) == Some(pointer)
                   && book.set_page_data(second, token) && book.page_data(second) == Some(token)
                   && book.page_info_of(second, &mut buf).map(|(data, _)| data) == Some(token)
                   && book.page_data(first.wrapping_add(1000)).is_none());
            let list = pm::create_child(client, Class::BuiltIn(sys::WC_LISTBOX), c"", 0, at(10, 140, 100, 60), ID_HANDLE_LIST)
                .map(warpine_os2::pm::ListBox);
            report("LM_SETITEMHANDLE, LM_QUERYITEMHANDLE: a pointer and a value of this program's width, whole",
                   list.is_some_and(|list| list.push(c"one") == Some(0) && list.push(c"two") == Some(1)
                       && list.set_item_handle(0, pointer) && list.set_item_handle(1, token)
                       && list.item_handle(0) == pointer && list.item_handle(1) == token && list.item_handle(7) == 0));
            report("BKM_DELETEPAGE (BKA_SINGLE): one page left, the other on top",
                   book.turn_to(first) && book.remove_page(first) && book.page_count() == 1 && book.top_page() == Some(second));
            report("BKM_DELETEPAGE of a page that is gone fails", !book.remove_page(first));
        } else {
            report("BKM_INSERTPAGE twice", false);
        }
    } else {
        report("WinCreateWindow (notebook)", false);
    }
}

/// The clipboard's text, set and read back.
fn clipboard_checks(anchor: &pm::Anchor) {
    let mut buf = [0u8; 64];
    {
        let Some(clip) = Clipboard::open(anchor) else { report("WinOpenClipbrd", false); return };
        report("WinEmptyClipbrd: no text", clip.clear() && clip.text(&mut buf).is_none());
        report("a text with a NUL in it is refused", !clip.set_text(b"a\0b") && clip.text(&mut buf).is_none());
        report("WinSetClipbrdData (CF_TEXT, in giveable shared memory)", clip.set_text(b"copied by Rust"));
        report("WinQueryClipbrdData (CF_TEXT)", clip.text(&mut buf) == Some(&b"copied by Rust"[..]));
        report("a second text replaces the first", clip.set_text(b"again") && clip.text(&mut buf) == Some(&b"again"[..]));
        report("... cut to a short buffer", clip.text(&mut buf[..3]) == Some(&b"aga"[..]));
    }
    // Closed when dropped (which no call shows: Warpine's WinOpenClipbrd
    // never waits): opened again, it holds the text still.
    let again = Clipboard::open(anchor);
    report("opened again, the text still there",
           again.as_ref().is_some_and(|c| c.text(&mut buf) == Some(&b"again"[..])));
    report("the empty text", again.as_ref().is_some_and(|c| c.set_text(b"") && c.text(&mut buf) == Some(&b""[..])));
    if let Some(c) = again { c.clear(); }
}

/// A help instance for the frame.
fn help_checks(anchor: &pm::Anchor, frame: sys::HWND) {
    match Help::create(anchor, c"Rust help", Some(c"RUSTHELP.HLP")) {
        Ok(help) => {
            report("WinCreateHelpInstance (its HELPINIT at the program's width)", help.handle() != 0);
            report("WinAssociateHelpInstance with the frame", help.associate(frame));
            // SAFETY: plain values.
            report("WinQueryHelpInstance of the frame", unsafe { sys::WinQueryHelpInstance(frame) } == help.handle());
            let handle = help.handle();
            drop(help);
            // SAFETY: plain values.
            report("WinDestroyHelpInstance when dropped: the frame has none", unsafe { sys::WinQueryHelpInstance(frame) } != handle);
        }
        Err(_) => report("WinCreateHelpInstance", false),
    }
    report("a help instance without a library", Help::create(anchor, c"Rust help", None).is_ok());
}

/// A DRAGINFO made and read back without a drag.
fn drag_data_checks(client: sys::HWND) {
    let mut buf = [0u8; 64];
    report("no items: no DRAGINFO", drag::Info::new(client, &[]).is_none());
    let second = drag::Item { kind: c"Bitmap,Plain Text", rmf: c"<DRM_OS2FILE,DRF_BITMAP>", container: c"D:\\PICS\\",
                              source_name: c"A.BMP", target_name: c"B.BMP", operations: sys::DO_COPYABLE as u16, id: 8 };
    let Some(info) = drag::Info::new(client, &[offered(), second]) else { report("DrgAllocDraginfo, DrgSetDragitem", false); return };
    report("DrgAllocDraginfo, DrgSetDragitem: two items", info.count() == 2 && is_offered_first(&info));
    report("DrgQueryStrName: each string of the second item",
           info.name(1, drag::Name::Kind, &mut buf) == b"Bitmap,Plain Text"
           && info.name(1, drag::Name::Rmf, &mut buf) == b"<DRM_OS2FILE,DRF_BITMAP>"
           && info.name(1, drag::Name::Container, &mut buf) == b"D:\\PICS\\"
           && info.name(1, drag::Name::Source, &mut buf) == b"A.BMP"
           && info.name(1, drag::Name::Target, &mut buf) == b"B.BMP");
    report("DrgVerifyType: a type among several", info.is_kind(1, c"Plain Text") && info.is_kind(1, c"Bitmap") && !info.is_kind(1, c"Icon"));
    report("DrgVerifyRMF", info.renders(1, c"DRM_OS2FILE", c"DRF_BITMAP") && !info.renders(1, c"DRM_OS2FILE", c"DRF_TEXT"));
    report("the operations allowed", info.operations(0) == (sys::DO_COPYABLE | sys::DO_MOVEABLE) as u16 && info.operations(1) == sys::DO_COPYABLE as u16);
    report("DrgQueryStrName into a short buffer: cut, with room for its NUL", info.name(1, drag::Name::Source, &mut buf[..4]) == b"A.B");
    report("nothing past the last item", info.name(2, drag::Name::Source, &mut buf).is_empty() && info.operations(2) == 0 && !info.is_kind(2, c"Bitmap"));
}

/// The first item of a two-item DRAGINFO is the offered one.
fn is_offered_first(info: &drag::Info) -> bool {
    let mut buf = [0u8; 64];
    info.is_kind(0, DRAG_KIND) && info.name(0, drag::Name::Rmf, &mut buf) == DRAG_RMF.to_bytes()
        && info.name(0, drag::Name::Target, &mut buf) == DRAG_NAME.to_bytes()
}

/// Entry point, called by `warpine-os2-rt::_start`.
/// `memory::Region` at this program's width: ordinary memory in a 32-bit
/// program, the reservation area in a WE one.
fn region_checks() {
    use warpine_os2::memory::Region;
    const PAGE: usize = 4096;
    let Ok(mut region) = Region::reserve(8 * PAGE - 1) else { return report("memory::Region::reserve", false) };
    report("memory::Region::reserve, whole pages", region.len() == 8 * PAGE && region.query(0) == Ok((8 * PAGE, false)));
    let committed = region.commit(PAGE..3 * PAGE);
    report("memory::Region::commit, two pages of it", committed == Ok(()) && region.query(PAGE) == Ok((2 * PAGE, true)));
    let wrote = region.bytes_mut(2 * PAGE - 1..2 * PAGE + 1).map(|b| b.copy_from_slice(b"ab"));
    report("memory::Region::bytes, committed ones only",
           wrote == Ok(()) && region.bytes(2 * PAGE - 2..2 * PAGE + 1) == Ok(&b"\0ab"[..])
               && region.bytes(PAGE - 1..PAGE + 1) == Err(sys::ERROR_ACCESS_DENIED)
               && region.bytes(8 * PAGE..8 * PAGE + 1) == Err(sys::ERROR_INVALID_ADDRESS));
    report("memory::Region::decommit, one run again",
           region.decommit(PAGE..3 * PAGE) == Ok(()) && region.query(0) == Ok((8 * PAGE, false)));
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let Some(anchor) = pm::Anchor::new() else { report("WinInitialize", false); return 1 };
    let Some(queue) = pm::Queue::new(&anchor) else { report("WinCreateMsgQueue", false); return 1 };
    // SAFETY: `client_proc` is a window procedure.
    report("WinRegisterClass", unsafe { anchor.register_class(c"RustPmMore", client_proc, sys::CS_SIZEREDRAW) });
    let Some((frame, client)) = pm::create_std_window_from(c"RustPmMore", c"More of PM from Rust",
                                                            sys::FCF_TITLEBAR | sys::FCF_SHELLPOSITION | sys::FCF_SYSMENU | sys::FCF_SIZEBORDER
                                                                | sys::FCF_MENU, ID_MAIN)
    else { report("WinCreateStdWindow", false); return 1 };
    region_checks();
    menu_checks(frame);
    accelerator_checks(&anchor, frame);
    control_checks(client);
    clipboard_checks(&anchor);
    help_checks(&anchor, frame);
    drag_data_checks(client);
    // SAFETY: plain values; the client is this program's.
    unsafe {
        sys::WinSetFocus(sys::HWND_DESKTOP, client);
        sys::WinStartTimer(anchor.handle(), client, QUIT_TIMER, QUIT_AFTER_MS);
    }
    let popup = Menu::load_popup(ID_POPUP);
    let mut buf = [0u8; 32];
    report("WinLoadMenu of the pop-up menu: two items",
           popup.is_some_and(|p| p.item_count() == 2 && p.item_text(IDM_PASTE, &mut buf) == b"~Paste"));
    report("WinPopupMenu, its Copy item highlighted (PU_SELECTITEM)",
           popup.is_some_and(|p| p.popup(client, 200, 200, Some(IDM_COPY), sys::PU_KEYBOARD | sys::PU_MOUSEBUTTON1)));
    anchor.run(&queue);
    report("Enter in the pop-up menu: one WM_COMMAND for Copy, from a menu", POPUP_COPY.load(Ordering::Relaxed) == 1);
    report("Ctrl+O: one WM_COMMAND for Open, from an accelerator", ACCEL_OPEN.load(Ordering::Relaxed) == 1);
    report("F5: one WM_COMMAND for Copy, from an accelerator", ACCEL_COPY.load(Ordering::Relaxed) == 1);
    report("no other command", OTHER_COMMANDS.load(Ordering::Relaxed) == 0);
    report("WM_BEGINDRAG once, its DRAGINFO made", DRAGS.load(Ordering::Relaxed) == 1 && DRAG_MADE.load(Ordering::Relaxed));
    report("DM_DRAGOVER: the target reads the item through DrgAccessDraginfo",
           OVER.load(Ordering::Relaxed) > 0 && OVER_OK.load(Ordering::Relaxed));
    report("DM_DROP once, the item read again", DROPS.load(Ordering::Relaxed) == 1 && DROP_OK.load(Ordering::Relaxed));
    report("DrgDrag answers the window dropped on", DROPPED_ON_CLIENT.load(Ordering::Relaxed));
    report("the frame's table destroyed: the frame has none",
           Accelerators::of(&anchor, Some(frame)).is_some_and(|t| t.destroy()) && Accelerators::of(&anchor, Some(frame)).is_none());
    report("WinDestroyWindow", pm::destroy(frame));
    drop(queue);
    drop(anchor);
    let _ = warpine_os2::file::write_stdout(b"rust_pm_more: done\r\n");
    FAILURES.load(Ordering::Relaxed)
}
