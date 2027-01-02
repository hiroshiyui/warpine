// SPDX-License-Identifier: GPL-3.0-or-later
//! What a program shows and hands on, from Rust (round eighty), one source
//! for 32-bit (LX) and 64-bit (WE) programs over `warpine-os2`'s `pm`
//! module: a container with columns and one that is a tree, icons in both;
//! pictures and a format of the program's own on the clipboard; text in a
//! font of its choice; a bitmap drawn in memory; and an item that a drag's
//! source renders for its target.
//!
//! Its checks at the start need no user. Then the test's script takes a
//! picture and drags with button 2 inside the client: this program is both
//! source and target. Then it starts itself again (the argument "target"),
//! and the script drags from the first program's window to the second's,
//! which lets go of what it was told of after each message, and tells the
//! first when it has each item. An ok / FAIL line for each step, in both
//! programs, and "rust_pm_data: done".
//!
//! Build: as `rust_pm_more`, without resources.

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::{OnceCell, RefCell};
use core::ffi::CStr;
use core::sync::atomic::{AtomicU32, Ordering};
use warpine_os2::pm::drag::{Info, Item, Rendered, Request, Transfer};
use warpine_os2::pm::gpi::{self, Bitmap, Font, Memory};
use warpine_os2::pm::{self, Cell, Class, Clipboard, Column, ColumnKind, Container, Content, Format, Place, Row};
use warpine_os2::sys;

/// A fallback: the program ends by itself if the script never drags.
const QUIT_TIMER: sys::ULONG = 1;
const QUIT_AFTER_MS: sys::ULONG = 30_000;
/// The argument of the program started as the other's target.
const TARGET: &[u8] = b"target";

const RMF: &CStr = c"<DRM_SHAREDMEM,DRF_TEXT>";
const TO: &CStr = c"RENDERED.TXT";
/// The items dragged: the source renders the first, and leaves the second
/// to the target.
const RENDERED_ID: u32 = 21;
const NATIVE_ID: u32 = 22;

static FAILURES: AtomicU32 = AtomicU32::new(0);
static PREPARED: AtomicU32 = AtomicU32::new(0);
static ASKED: AtomicU32 = AtomicU32::new(0);
static NATIVE: AtomicU32 = AtomicU32::new(0);
static COMPLETED: AtomicU32 = AtomicU32::new(0);
static ENDED: AtomicU32 = AtomicU32::new(0);
static ENDED_WELL: AtomicU32 = AtomicU32::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);
static DRAGS: AtomicU32 = AtomicU32::new(0);

/// What the program's one thread keeps between messages.
struct Kept {
    waiting: RefCell<Option<Transfer>>,
    picture: RefCell<Option<Bitmap>>,
    anchor: OnceCell<pm::Anchor>,
}
// SAFETY: the program has one thread.
unsafe impl Sync for Kept {}
static KEPT: Kept = Kept { waiting: RefCell::new(None), picture: RefCell::new(None), anchor: OnceCell::new() };

fn report(what: &str, ok: bool) {
    let _ = warpine_os2::file::write_stdout(if ok { b"rust_pm_data: ok " } else { b"rust_pm_data: FAIL " });
    let _ = warpine_os2::file::write_stdout(what.as_bytes());
    let _ = warpine_os2::file::write_stdout(b"\r\n");
    if !ok { FAILURES.fetch_add(1, Ordering::Relaxed); }
}

fn count(n: &AtomicU32) { n.fetch_add(1, Ordering::Relaxed); }
fn counted(n: &AtomicU32) -> u32 { n.load(Ordering::Relaxed) }

fn item(id: u32) -> Item<'static> {
    Item { kind: c"Plain Text", rmf: RMF, container: c"C:\\", source_name: c"A.TXT", target_name: c"A.TXT", operations: sys::DO_COPYABLE as u16, id }
}

/// The source's side: what the target asks for, which is this window at
/// first, and then the other program's.
fn asked(request: &Request, target: sys::HWND) -> bool {
    let (mut rmf, mut to) = ([0; 64], [0; 64]);
    (request.target() == target) == (counted(&DRAGS) == 1) && request.operation() == sys::DO_COPY as u16 && request.rmf(&mut rmf) == RMF.to_bytes() && request.to(&mut to) == TO.to_bytes()
}

/// The target's side of the drop: ask for both items. What the source has
/// counted is seen here when it is this program.
fn dropped(target: sys::HWND, info: Info) {
    count(&DROPPED);
    let within = info.source() == target;
    let seen = |n: &AtomicU32| !within || counted(n) == 1;
    let info = Rc::new(info);
    let ask = |i| Transfer::new(target, &info, i, RMF, TO, sys::DO_COPY as u16);
    let Some(first) = ask(0) else { return report("DrgAllocDragtransfer", false) };
    report("no transfer of an item that is not there", ask(2).is_none());
    report("DM_RENDERPREPARE: the source is ready", first.prepare() && seen(&PREPARED));
    report("DM_RENDER: the source will render the first item", first.render() && seen(&ASKED) && !first.is_native());
    *KEPT.waiting.borrow_mut() = Some(first);
    if let Some(second) = ask(1) {
        report("DM_RENDER: it leaves the second one to the target (DMFL_NATIVERENDER)", !second.render() && second.is_native());
        second.end(true);
        report("DM_ENDCONVERSATION: the source knows", seen(&ENDED_WELL));
    }
}

unsafe extern "C" fn client_proc(hwnd: sys::HWND, msg: sys::ULONG, mp1: sys::MPARAM, mp2: sys::MPARAM) -> sys::MRESULT {
    match msg {
        sys::WM_PAINT => {
            pm::paint(hwnd, |hps, rect| {
                pm::fill(hps, rect, sys::CLR_WHITE as i32);
                gpi::set_color(hps, sys::CLR_DARKBLUE as i32);
                gpi::with_font(hps, &Font { bold: true, ..Font::new(c"IBM Plex Serif", 28) }, |hps| {
                    pm::text_at(hps, 12, 16, b"Plex Serif ");
                    let x = 12 + gpi::text_width(hps, b"Plex Serif ").unwrap_or(0);
                    gpi::with_font(hps, &Font { italic: true, underlined: true, ..Font::new(c"IBM Plex Sans", 20) }, |hps| pm::text_at(hps, x, 16, b"and Sans"));
                });
                if let Some(picture) = &*KEPT.picture.borrow() { picture.draw(hps, 400, 10); }
            });
            core::ptr::null_mut()
        }
        sys::WM_BEGINDRAG => {
            let Some(info) = Info::new(hwnd, &[item(RENDERED_ID), item(NATIVE_ID)]) else {
                report("DrgAllocDraginfo", false);
                return pm::mp_from_long(1);
            };
            // SAFETY: plain values; the system's file pointer.
            let icon = unsafe { sys::WinQuerySysPointer(sys::HWND_DESKTOP, sys::SPTR_FILE as i32, 0) };
            count(&DRAGS);
            let to = info.drag(hwnd, icon);
            // The DRAGINFO stays until the target has said that it is done
            // with each item: it sends that, and posts nothing.
            if let (Some(_), Some(anchor)) = (to, KEPT.anchor.get()) { anchor.run_until(|| counted(&ENDED) == counted(&DRAGS) * info.count()); }
            report("the drag is still the source's", info.count() == 2 && info.source() == hwnd);
            if counted(&DRAGS) == 1 {
                report("dropped on its own window", to == Some(hwnd));
                report("DosExecPgm: the second program", start_target());
            } else {
                report("dropped on the other program's window", to.is_some_and(|w| w != hwnd));
                pm::post(hwnd, sys::WM_QUIT);
            }
            pm::mp_from_long(1)
        }
        sys::DM_DRAGOVER => {
            // SAFETY: DM_DRAGOVER's first parameter, while it is handled.
            let ok = unsafe { Info::access(mp1) }.is_some_and(|info| info.renders(1, c"DRM_SHAREDMEM", c"DRF_TEXT") && info.renders(0, c"DRM_SHAREDMEM", c"DRF_TEXT"));
            pm::mp_from_2short(if ok { sys::DOR_DROP } else { sys::DOR_NEVERDROP } as u16, sys::DO_COPY as u16)
        }
        sys::DM_DROP => {
            // SAFETY: DM_DROP's first parameter; kept for as long as a
            // Transfer the source agreed to.
            if let Some(info) = unsafe { Info::accept(mp1) } { dropped(hwnd, info); }
            core::ptr::null_mut()
        }
        sys::DM_RENDERPREPARE => {
            // SAFETY: the message's first parameter, while it is handled.
            let ok = unsafe { Request::access(mp1) }.is_some_and(|r| r.item_id() == RENDERED_ID && asked(&r, hwnd));
            if ok { count(&PREPARED); }
            pm::mp_from_long(ok.into())
        }
        sys::DM_RENDER => {
            // SAFETY: as above; completed here.
            let Some(request) = (unsafe { Request::access(mp1) }).filter(|r| asked(r, hwnd)) else { return core::ptr::null_mut() };
            if request.item_id() == NATIVE_ID {
                count(&NATIVE);
                request.leave_to_target();
                return core::ptr::null_mut();
            }
            count(&ASKED);
            pm::mp_from_long(request.complete(Rendered::Done).into())
        }
        sys::DM_RENDERCOMPLETE => {
            if Rendered::from_mp(mp2) == Rendered::Done && let Some(first) = KEPT.waiting.borrow_mut().take_if(|t| t.is_named_by(mp1)) {
                count(&COMPLETED);
                first.end(true);
                if is_target() { pm::post(hwnd, sys::WM_QUIT); }
            }
            core::ptr::null_mut()
        }
        sys::DM_ENDCONVERSATION => {
            count(&ENDED);
            if [RENDERED_ID, NATIVE_ID].contains(&pm::long_from_mp(mp1)) && pm::long_from_mp(mp2) == sys::DMFL_TARGETSUCCESSFUL { count(&ENDED_WELL); }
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

/// Whether this is the second program, the first one's target.
fn is_target() -> bool { warpine_os2::process::args().first().is_some_and(|a| a == TARGET) }

/// Start this program again, as the target of a drag.
fn start_target() -> bool {
    let Ok(program) = warpine_os2::process::program_file() else { return false };
    // Its name, a NUL, its arguments and two NULs.
    let command = [&program[..], b"\0", TARGET, b"\0\0"].concat();
    // SAFETY: RESULTCODES is plain data, valid zeroed.
    let mut results: sys::RESULTCODES = unsafe { core::mem::zeroed() };
    // SAFETY: NUL-terminated names, as the call wants them, and a place for
    // the results; no name of an object that failed is asked for.
    unsafe {
        sys::DosExecPgm(core::ptr::null_mut(), 0, sys::EXEC_ASYNC, command.as_ptr().cast(), core::ptr::null(), &mut results, command.as_ptr().cast()) == 0
    }
}

/// A picture of the system's, for the records.
fn icon(which: u32) -> sys::HPOINTER {
    // SAFETY: plain values; a pointer of the system's, not a copy.
    unsafe { sys::WinQuerySysPointer(sys::HWND_DESKTOP, which as i32, 0) }
}

fn container(client: sys::HWND, id: u32, at: Place) -> Option<Container> {
    pm::create_child(client, Class::BuiltIn(sys::WC_CONTAINER), c"", sys::WS_VISIBLE | sys::CCS_SINGLESEL, at, id).map(Container)
}

/// A container with a column of each kind.
fn details_checks(client: sys::HWND) {
    let Some(cnr) = container(client, 10, Place { x: 10, y: 60, cx: 380, cy: 130 }) else { return report("WinCreateWindow (container)", false) };
    let column = |title, kind, style| Column { title, kind, style };
    let columns = [column(c"", ColumnKind::Icon, sys::CFA_CENTER), column(c"Name", ColumnKind::Text, sys::CFA_LEFT | sys::CFA_SEPARATOR), column(c"Size", ColumnKind::Number, sys::CFA_RIGHT | sys::CFA_SEPARATOR),
                   column(c"Date", ColumnKind::Date, sys::CFA_RIGHT), column(c"Time", ColumnKind::Time, sys::CFA_RIGHT)];
    report("no columns: refused", !cnr.set_columns(&[]));
    report("CM_INSERTDETAILFIELDINFO: a column of each kind", cnr.set_columns(&columns));
    report("a second set of columns is refused", !cnr.set_columns(&columns[..1]));
    let cells = |file: &'static CStr, size, day| [Cell::Icon(icon(sys::SPTR_FILE)), Cell::Text(file), Cell::Number(size), Cell::Date { year: 2026, month: 12, day }, Cell::Time { hours: 9, minutes: 5, seconds: 7 }];
    let first = cnr.insert(None, &Row { text: c"first", cells: &cells(c"README", 1234, 24), ..Row::default() });
    let second = cnr.insert(None, &Row { text: c"second", cells: &cells(c"LICENSE", 35149, 27)[..3], ..Row::default() });
    report("CM_ALLOCRECORD, CM_INSERTRECORD: two rows", first.is_some() && second.is_some() && cnr.count() == 2);
    report("a cell of another kind than its column: refused", cnr.insert(None, &Row { text: c"x", cells: &[Cell::Number(7)], ..Row::default() }).is_none() && cnr.count() == 2);
    report("more cells than columns: refused", cnr.insert(None, &Row { text: c"x", cells: &[cells(c"a", 1, 1), cells(c"a", 1, 1)].concat(), ..Row::default() }).is_none());
    if let (Some(first), Some(second)) = (first, second) {
        report("each cell read back", (0..5).all(|i| cnr.cell(first, i) == Some(cells(c"README", 1234, 24)[i])) && cnr.cell(first, 5).is_none());
        report("cells left out are empty", cnr.cell(second, 2) == Some(Cell::Number(35149)) && cnr.cell(second, 3) == Some(Cell::Date { year: 0, month: 0, day: 0 }));
        report("CM_INVALIDATERECORD: a cell changed, but not to another kind",
               cnr.set_cell(second, 3, Cell::Date { year: 2026, month: 12, day: 27 }) && cnr.cell(second, 3) == Some(Cell::Date { year: 2026, month: 12, day: 27 })
               && cnr.set_cell(second, 4, Cell::Time { hours: 23, minutes: 59, seconds: 1 }) && !cnr.set_cell(second, 1, Cell::Number(1)) && !cnr.set_cell(second, 9, Cell::Number(1)));
    }
    let small = pm::create_child(client, Class::BuiltIn(sys::WC_CONTAINER), c"", sys::CCS_MINIRECORDCORE, Place { x: 0, y: 0, cx: 9, cy: 9 }, 13).map(Container);
    report("CCS_MINIRECORDCORE: no record without a place for its text", small.is_some_and(|c| c.insert(None, &Row { text: c"x", ..Row::default() }).is_none() && !c.push(c"x") && pm::destroy(c.0)));
    report("the details view with titles", cnr.set_view(sys::CV_DETAIL | sys::CA_DETAILSVIEWTITLES) && cnr.view() & sys::CV_DETAIL != 0);
}

/// A container that is a tree, and as icons.
fn tree_checks(client: sys::HWND) {
    let Some(cnr) = container(client, 11, Place { x: 400, y: 60, cx: 190, cy: 130 }) else { return report("WinCreateWindow (container)", false) };
    let row = |text, which| Row { text, icon: icon(which), ..Row::default() };
    let Some(folder) = cnr.insert(None, &row(c"Folder", sys::SPTR_FOLDER)) else { return report("a record at the top", false) };
    let inner = cnr.insert(Some(folder), &row(c"Inner", sys::SPTR_FOLDER));
    let leaf = inner.and_then(|i| cnr.insert(Some(i), &row(c"Leaf", sys::SPTR_FILE)));
    let other = cnr.insert(None, &row(c"Other", sys::SPTR_FILE));
    let (Some(inner), Some(leaf), Some(other)) = (inner, leaf, other) else { return report("records below others", false) };
    let mut buf = [0; 16];
    report("CM_QUERYRECORD: the first at the top, the next, below, and above",
           cnr.first() == Some(folder) && cnr.next(folder) == Some(other) && cnr.next(other).is_none() && cnr.first_child(folder) == Some(inner)
           && cnr.first_child(inner) == Some(leaf) && cnr.first_child(leaf).is_none() && cnr.parent(leaf) == Some(inner) && cnr.parent(folder).is_none());
    report("a record's text, by the record", cnr.text_of(leaf, &mut buf) == b"Leaf");
    cnr.set_title(c"A tree");
    report("CMA_CNRTITLE, CMA_TREEICON, CV_TREE", cnr.set_tree_icons(icon(sys::SPTR_FOLDER), icon(sys::SPTR_PROGRAM), 16, 12) && cnr.set_view(sys::CV_TREE | sys::CV_ICON | sys::CA_TREELINE | sys::CA_CONTAINERTITLE));
    report("CM_EXPANDTREE, CM_COLLAPSETREE", cnr.expand(folder, true) && cnr.expand(inner, true) && cnr.is(inner, sys::CRA_EXPANDED) && cnr.expand(inner, false) && !cnr.is(inner, sys::CRA_EXPANDED));
    let gone = cnr.insert(None, &row(c"Gone", sys::SPTR_FILE));
    report("CM_REMOVERECORD: it names nothing any more",
           gone.is_some_and(|g| cnr.remove_record(g) && !cnr.remove_record(g) && cnr.text_of(g, &mut buf).is_empty() && !cnr.expand(g, true) && cnr.next(g).is_none() && cnr.insert(Some(g), &row(c"x", sys::SPTR_FILE)).is_none()));
    let went = container(client, 14, Place { x: 0, y: 0, cx: 9, cy: 9 });
    let inside = went.and_then(|c| c.insert(None, &row(c"Inside", sys::SPTR_FILE)));
    report("a container that is destroyed: neither it nor its record answers",
           went.zip(inside).is_some_and(|(c, r)| c.text_of(r, &mut buf) == b"Inside" && pm::destroy(c.0) && c.text_of(r, &mut buf).is_empty() && !c.is(r, sys::CRA_CURSORED)
                                        && !c.remove_record(r) && c.first().is_none() && c.insert(None, &row(c"x", sys::SPTR_FILE)).is_none()));
    let icons = container(client, 12, Place { x: 10, y: 200, cx: 380, cy: 90 });
    report("CV_ICON, CM_ARRANGE", icons.is_some_and(|c| c.set_view(sys::CV_ICON) && c.insert(None, &row(c"One", sys::SPTR_FILE)).is_some() && c.insert(None, &row(c"Two", sys::SPTR_FOLDER)).is_some() && c.arrange()));
}

/// The pels of a small picture: red grows to the right, green upwards.
fn picture(cx: u32, cy: u32) -> Vec<[u8; 3]> { (0..cy).flat_map(|y| (0..cx).map(move |x| [(x * 255 / cx) as u8, (y * 255 / cy) as u8, 128])).collect() }

fn drawing_checks(anchor: &pm::Anchor) {
    let Some(memory) = Memory::new(anchor) else { return report("DevOpenDC, GpiCreatePS (memory)", false) };
    let (cx, cy) = (61, 40);
    let pels = picture(cx, cy);
    let Some(bitmap) = Bitmap::new(&memory, cx, cy, Some(&pels)) else { return report("GpiCreateBitmap", false) };
    report("GpiCreateBitmap: a size and pels that do not fit are refused", Bitmap::new(&memory, 0, 4, None).is_none() && Bitmap::new(&memory, 3, 3, Some(&pels)).is_none());
    report("GpiQueryBitmapInfoHeader, GpiQueryBitmapBits: its pels", bitmap.size() == Some((cx, cy)) && bitmap.pels(&memory).as_ref() == Some(&pels));
    // Drawn on: white, a black line of text in two fonts.
    let width = |font: &Font| memory.with(&bitmap, |hps| gpi::with_font(hps, font, |hps| gpi::text_width(hps, b"mmmm"))).flatten().flatten();
    let (small, large) = (width(&Font::new(c"IBM Plex Sans", 12)), width(&Font::new(c"IBM Plex Sans", 24)));
    report("GpiCreateLogFont, GpiQueryTextBox: twice the height is wider", small.zip(large).is_some_and(|(s, l)| s > 0 && l > s * 3 / 2));
    let nested = memory.with(&bitmap, |hps| {
        let plain = gpi::text_width(hps, b"mmmm");
        let within = gpi::with_font(hps, &Font::new(c"IBM Plex Sans", 24), |hps| {
            gpi::with_font(hps, &Font::new(c"IBM Plex Sans", 12), |hps| gpi::text_width(hps, b"mmmm")).flatten() == small && gpi::text_width(hps, b"mmmm") == large
        });
        within == Some(true) && gpi::text_width(hps, b"mmmm") == plain
    });
    report("one font within another, and the one before again", nested == Some(true));
    report("a font's name that is too long", memory.with(&bitmap, |hps| gpi::with_font(hps, &Font::new(c"A family whose name has more letters", 12), |_| ())) == Some(None));
    let black = Bitmap::new(&memory, 9, 9, None);
    let drawn = black.as_ref().and_then(|b| memory.with(b, |hps| { gpi::set_color(hps, sys::CLR_RED as i32); gpi::move_to(hps, 0, 0); gpi::box_to(hps, 8, 8, true) }).and_then(|_| b.pels(&memory)));
    report("drawn into a bitmap in memory", drawn.is_some_and(|p| p.len() == 81 && p.iter().all(|p| *p == [255, 0, 0])));
    // One bitmap within another, and what is drawn next goes on the first.
    let (one, two) = (Bitmap::new(&memory, 9, 9, None), Bitmap::new(&memory, 9, 9, None));
    let nested = one.as_ref().zip(two.as_ref()).and_then(|(one, two)| {
        memory.with(one, |hps| {
            let inner = two.pels(&memory);
            gpi::set_color(hps, sys::CLR_RED as i32);
            gpi::move_to(hps, 0, 0);
            inner.is_some() && gpi::box_to(hps, 8, 8, true)
        })?;
        one.pels(&memory).zip(two.pels(&memory))
    });
    report("one bitmap within another, and the one before again", nested.is_some_and(|(one, two)| one.iter().all(|p| *p == [255, 0, 0]) && two.iter().all(|p| *p == [0, 0, 0])));
    *KEPT.picture.borrow_mut() = Some(bitmap);
}

fn clipboard_checks(anchor: &pm::Anchor) {
    let Some(memory) = Memory::new(anchor) else { return };
    let (Some(ours), Some(other)) = (Format::named(c"Warpine Rust sample"), Format::named(c"Warpine Rust sample 2")) else { return report("WinAddAtom", false) };
    report("a format has one number for its name", ours != other && Format::named(c"Warpine Rust sample") == Some(ours));
    let Some(clip) = Clipboard::open(anchor) else { return report("WinOpenClipbrd", false) };
    let pels = picture(7, 5);
    let Some(bitmap) = Bitmap::new(&memory, 7, 5, Some(&pels)) else { return };
    let mut data = [0xAA; 6000];
    data[..4].copy_from_slice(&5999u32.to_le_bytes());
    report("three forms of one thing: a text, a picture, the program's own", clip.set([Content::Text(b"three"), Content::Bitmap(bitmap), Content::Own(ours, &data)]));
    let mut buf = [0; 6000];
    report("... the text", clip.text(&mut buf) == Some(&b"three"[..]));
    report("... the picture, a copy", clip.bitmap(anchor).and_then(|b| b.pels(&memory)).as_ref() == Some(&pels) && clip.bitmap(anchor).is_some());
    report("... its own format, across a page", clip.own(ours, &mut buf) == Some(&data[..]) && clip.own(ours, &mut buf[..9]) == Some(&data[..9]));
    report("... nothing in a format that is not there", clip.own(other, &mut buf).is_none());
    report("... no longer than its memory", clip.own(ours, &mut [0; 20000]).is_some_and(|d| d.len() == 8192));
    report("nine forms are too many: the clipboard is empty", !clip.set((0..9).map(|_| Content::Text(b"x"))) && clip.text(&mut buf).is_none());
    report("a text alone takes the place of all", clip.set([Content::Own(ours, b"abc")]) && clip.set_text(b"last") && clip.own(ours, &mut buf).is_none() && clip.bitmap(anchor).is_none());
    report("\"#1\" is no name of a format's", Format::named(c"#1").is_none());
    let _ = clip.set([Content::Own(ours, b"kept"), Content::Text(b"both")]);
    drop(clip);
    report("a format of the program's own, after closing and opening", Clipboard::open(anchor).is_some_and(|c| c.own(ours, &mut buf[..4]) == Some(b"kept") && c.clear()));
}

/// The second program: a window that takes what the first one drags to it.
fn target_program(anchor: &pm::Anchor, queue: &pm::Queue) -> u32 {
    let Some((frame, client)) = pm::create_std_window(c"RustPmData", c"The target", sys::FCF_TITLEBAR | sys::FCF_SHELLPOSITION | sys::FCF_SIZEBORDER)
    else { report("the target's WinCreateStdWindow", false); return 1 };
    // SAFETY: plain values; the windows are this program's.
    unsafe {
        sys::WinSetWindowPos(frame, sys::HWND_TOP as sys::HWND, 700, 400, 280, 200, sys::SWP_MOVE | sys::SWP_SIZE | sys::SWP_SHOW | sys::SWP_ZORDER);
        sys::WinStartTimer(anchor.handle(), client, QUIT_TIMER, QUIT_AFTER_MS);
    }
    anchor.run(queue);
    report("the target: one drop, one rendering completed", counted(&DROPPED) == 1 && counted(&COMPLETED) == 1 && KEPT.waiting.borrow().is_none());
    pm::destroy(frame);
    FAILURES.load(Ordering::Relaxed)
}

/// Entry point, called by `warpine-os2-rt::_start`.
#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    if let Some(anchor) = pm::Anchor::new() { let _ = KEPT.anchor.set(anchor); }
    let Some(anchor) = KEPT.anchor.get() else { report("WinInitialize", false); return 1 };
    let Some(queue) = pm::Queue::new(anchor) else { report("WinCreateMsgQueue", false); return 1 };
    // SAFETY: `client_proc` is a window procedure.
    report("WinRegisterClass", unsafe { anchor.register_class(c"RustPmData", client_proc, sys::CS_SIZEREDRAW) });
    if is_target() { return target_program(anchor, &queue); }
    let Some((frame, client)) = pm::create_std_window(c"RustPmData", c"Rows, trees and pictures from Rust", sys::FCF_TITLEBAR | sys::FCF_SHELLPOSITION | sys::FCF_SYSMENU | sys::FCF_SIZEBORDER)
    else { report("WinCreateStdWindow", false); return 1 };
    drawing_checks(anchor);
    details_checks(client);
    tree_checks(client);
    clipboard_checks(anchor);
    // SAFETY: plain values; the windows are this program's.
    unsafe {
        sys::WinInvalidateRect(client, core::ptr::null_mut(), 0);
        sys::WinSetFocus(sys::HWND_DESKTOP, client);
        sys::WinStartTimer(anchor.handle(), client, QUIT_TIMER, QUIT_AFTER_MS);
    }
    anchor.run(&queue);
    report("DM_DROP once", counted(&DROPPED) == 1);
    report("DM_RENDER for each item of both drags", counted(&ASKED) == 2 && counted(&NATIVE) == 2);
    report("DM_RENDERCOMPLETE names the transfer that waits", counted(&COMPLETED) == 1 && KEPT.waiting.borrow().is_none());
    report("DM_ENDCONVERSATION for each item, all taken", counted(&ENDED) == 4 && counted(&ENDED_WELL) == 4);
    *KEPT.picture.borrow_mut() = None;
    report("WinDestroyWindow", pm::destroy(frame));
    drop(queue);
    let _ = warpine_os2::file::write_stdout(b"rust_pm_data: done\r\n");
    FAILURES.load(Ordering::Relaxed)
}
