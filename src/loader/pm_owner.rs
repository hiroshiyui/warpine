// SPDX-License-Identifier: GPL-3.0-or-later

//! Owner drawing: built-in controls that let their owner draw (list boxes
//! with `LS_OWNERDRAW`, `BS_USERBUTTON` buttons) send it `WM_MEASUREITEM`,
//! `WM_DRAWITEM` with an `OWNERITEM`, or `WM_CONTROL(BN_PAINT)` with a
//! `USERBUTTON`, synchronously, as `WinSendMsg` would.
//!
//! A built-in control paints on the host, often in the middle of another
//! API (a click handled by `WinDispatchMsg`, `WinEndPaint` repainting the
//! controls, `LM_INSERTITEM`), where no guest code can run. So painting
//! does what it can at once — the control's background and border — and
//! queues the owner's part as [`OwnerCall`]s in `WindowManager::owner_calls`.
//! When the API returns to a thread whose message queue the owner belongs to
//! (`vcpu.rs`, after `ApiResult::Normal`, and in the modal dialog loop after
//! a message handled on the host), the calls are made one after the other
//! (`FrameKind::OwnerDraw`), each with its own presentation space on the
//! control, before the API's result reaches the caller.
//!
//! * `WM_MEASUREITEM` (list box): mp1 = list box id, mp2 = item index; the
//!   low word of the result is the item height (0 keeps the system font's), the
//!   high word the width when the list scrolls sideways (`LS_HORZSCROLL`).
//!   Sent when an item is inserted (the reference: "when items are inserted
//!   or deleted"; Warpine sends it on insertion only, and once for a burst
//!   of insertions not yet drawn).
//! * `WM_DRAWITEM` (list box): mp1 = list box id, mp2 = `POWNERITEM` with
//!   the item's index (`idItem`), handle (`hItem`, `LM_SETITEMHANDLE`) and
//!   rectangle. Warpine paints whole items: `fsState` is TRUE for a selected
//!   item and `fsStateOld` FALSE. TRUE = the owner drew the item; if
//!   `fsState` and `fsStateOld` then differ the list box inverts the item to
//!   show the selection (owners that draw the selection themselves set both
//!   to FALSE). FALSE = the list box draws the item's text itself.
//! * `WM_DRAWITEM` (slider, value set): `idItem` = the part (`SDA_*`,
//!   `VDA_ITEM` / `VDA_BACKGROUND`), `hItem` = `MPFROM2SHORT(row, column)`
//!   of a value set item, `rclItem` = the part; TRUE keeps what the owner
//!   drew, FALSE has the control draw the part (`pm_slider.rs`,
//!   `pm_valueset.rs`).
//! * `WM_CONTROL(BN_PAINT)` (user button): mp2 = `PUSERBUTTON`, `fsState` =
//!   `BDS_HILITED` / `BDS_DISABLED` / `BDS_DEFAULT`, `fsStateOld` the state
//!   it was last painted in. The button erases itself to the button face
//!   first; the result is not used (owners return 0 from `WM_CONTROL`).
//!
//! The presentation space: the owner draws in the control's own
//! coordinates (`rclItem` is relative to the control, as in PM). Warpine's
//! GPI draws a window's presentation space in its frame's surface without
//! the window's origin, so an owner call gets a presentation space on a
//! *canvas* instead — a bitmap the size of the control holding a copy of
//! its pels — and what the owner drew there (the item, or the whole user
//! button) is copied back into the control afterwards. This also keeps the
//! owner's drawing inside the item.
//!
//! A thread runs one owner-draw chain at a time: calls queued while the
//! owner draws (its handler sending messages to the control) wait for the
//! running chain, which takes them after the current call.

use super::constants::*;
use super::pm_types::{MenuItem, PsOrigin, WindowManager};
use crate::gui::surface::{Surface, MAX_SURFACE_DIM};
use super::{Loader, MutexExt, Painter};
use crate::gui::surface::{DrawOp, Mix};

/// Most owner calls waiting at once, so that a program whose owner's
/// thread never runs cannot grow the queue without bound: more than twice
/// what clearing the selection of a container's most records, or deleting
/// a notebook's most pages, tells at once.
pub(crate) const MAX_OWNER_CALLS: usize = 1 << 18;
/// Bytes reserved on the guest stack for the structure a call passes.
pub(crate) const OWNER_BLOCK_BYTES: u32 = 64;
/// The largest structure an owner call passes (a `WM_FORMATFRAME`'s
/// `RECTL` and `SWP` array).
pub(crate) const MAX_OWNER_BLOCK_BYTES: u32 = 1024;
/// Tallest list box item an owner can ask for, in pels.
pub(crate) const MAX_ITEM_HEIGHT: i32 = 1024;

/// What an owner is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerCallKind {
    /// `WM_MEASUREITEM` for list box item `index`.
    MeasureList { index: u32 },
    /// `WM_DRAWITEM` for list box item `index`.
    DrawListItem { index: usize },
    /// `WM_CONTROL(BN_PAINT)` for a user button.
    UserButton,
    /// `WM_DRAWITEM` for the `MIS_OWNERDRAW` pull-down item `id` of a menu;
    /// `hilite` `Some(on)` when its highlight changes (`MIA_HILITED` in
    /// `fsAttribute` and the opposite in `fsAttributeOld`).
    DrawMenuItem { id: u16, hilite: Option<bool> },
    /// `WM_MEASUREITEM` for the `MIS_OWNERDRAW` pull-down item `id` of a
    /// menu: the reply (or `rclItem.yTop`) sets its pull-down's row height.
    MeasureMenuItem { id: u16 },
    /// `WM_INITMENU(id, menu)` to the owner of a menu (`pm_menubar.rs`).
    MenuInit { id: u16 },
    /// `WM_MENUSELECT(MPFROM2SHORT(id, post), menu)`; with `post`, the
    /// command message posted when the owner returns TRUE.
    MenuSelect { id: u16, post: Option<(u32, u32, u32)> },
    /// `WM_MENUEND(id, menu)`.
    MenuEnd { id: u16 },
    /// `WM_NEXTMENU(menu, previous)`: the answer is the menu that comes
    /// next (`pm_nextmenu.rs`).
    NextMenu { previous: bool },
    /// Show the pop-up menu `WinPopupMenu` asked for (`pm_sysmenu.rs`),
    /// once its owner had `WM_INITMENU`: no call to the owner.
    ShowPopup,
    /// Send the GUI pop-up menu `control`'s items as they are now, after
    /// an open cascade's `WM_INITMENU` (round five P6): no call to the owner.
    RefreshPopup,
    /// `WM_ERASEBACKGROUND` from a frame to its client `control`
    /// (`pm_paint_style.rs`).
    EraseBackground,
    /// `WM_PAINT` sent at once to `WS_SYNCPAINT` window `control`
    /// (`pm_paint_style.rs`).
    SyncPaint,
    /// `WM_DRAWITEM` for part `part` (`SDA_*`) of an `SLS_OWNERDRAW` slider.
    SliderPart { part: u32 },
    /// `WM_DRAWITEM` for part `part` of a value set (`pm_valueset.rs`).
    ValueSet { part: super::pm_valueset::VsPart },
    /// `WM_DRAWITEM` for the tab of page `page` of a notebook, which has
    /// neither a text nor a bitmap (`pm_notebook.rs`).
    NotebookTab { page: u32 },
    /// `WM_CONTROL(BKN_PAGESELECTEDPENDING)` with a `PAGESELECTNOTIFY`:
    /// the notebook is about to turn from page `cur` to page `new`, which
    /// it does when the owner leaves `ulPageIdNew` non-zero.
    NotebookPending { cur: u32, new: u32 },
    /// `WM_CONTROL(BKN_PAGESELECTED)` with a `PAGESELECTNOTIFY`: the
    /// notebook turned from page `cur` to page `new` (`pm_notebook.rs`).
    NotebookSelected { cur: u32, new: u32 },
    /// `WM_CONTROL(BKN_PAGEDELETED)` with a `DELETENOTIFY` for a deleted
    /// page (its window, data and tab bitmap).
    NotebookDeleted { page: u32, data: u64, bitmap: u32 },
    /// `WM_CONTROL(code)` from a container with a three-ULONG structure
    /// (`NOTIFYRECORDEMPHASIS`, `NOTIFYRECORDENTER`; `pm_container.rs`).
    ContainerNotify { code: u16, block: [u32; 3] },
    /// `WM_CONTROL(MLN_OVERFLOW)` with an `MLEOVERFLOW` (`pm_mle.rs`): a
    /// message's change was refused for overflowing the MLE's limits.
    MleOverflow { block: [u32; 4] },
    /// `WM_DRAWITEM` for the sample of a font dialog with
    /// `FNTS_OWNERDRAWPREVIEW`, to the dialog's owner (`pm_fontdlg.rs`).
    FontPreview,
    /// `WM_CONTROL(code)` (`CN_DROPHELP` / `VN_DROPHELP`) with a
    /// `CNRDRAGINFO` / `VSDRAGINFO` (`pm_drag.rs`); the `DRAGINFO` is let
    /// go of afterwards.
    DropHelp { code: u32, block: [u32; 2] },
    /// `WM_CONTROL(code)` from a container with a plain mp2 (a record:
    /// `CN_EXPANDTREE`, `CN_COLLAPSETREE`).
    ContainerValue { code: u16, mp2: u32 },
    /// `WM_CONTROL(code)` starting a drag: `CN_INITDRAG` with a
    /// `CNRDRAGINIT` (container, record, x, y, cx, cy), or `VN_INITDRAG`
    /// with a `VSDRAGINIT` (value set, x, y, cx, cy, row and column).
    InitDrag { code: u32, block: [u32; 6] },
    /// `WM_CONTROL(code)` from a container with a `CNREDITDATA`
    /// (`CN_BEGINEDIT`, `CN_REALLOCPSZ`, `CN_ENDEDIT`).
    ContainerEdit { code: u16, block: [u32; 7] },
    /// `WM_DRAWITEM` for part `part` (`CMA_ICON` / `CMA_TEXT`) of container
    /// record `rec` (`fi`: its details-view column, else 0): an
    /// `OWNERITEM` whose `hItem` points to a `CNRDRAWITEMINFO` (`pRecord`,
    /// `pFieldInfo`) placed after it (`pm_container.rs`).
    ContainerDrawItem { rec: u32, fi: u32, part: u32 },
    /// `CM_PAINTBACKGROUND` sent to a subclassed `CA_OWNERPAINTBACKGROUND`
    /// container itself, mp1 = an `OWNERBACKGROUND` (hwnd, hps,
    /// rclBackground, idWindow); TRUE: the program painted it, and the
    /// container draws its contents over it (`pm_container.rs`).
    ContainerBackground,
    /// `WM_CONTROL(CSN_QUERYBACKGROUNDCOLOR)` from a circular slider, mp2
    /// NULL: the owner returns the background's colour index
    /// (`pm_circslider.rs`).
    CircSliderBackground,
    /// A subclassed frame lays itself out (`pm_frame.rs`): `count` `None`
    /// asks `WM_QUERYFRAMECTLCOUNT`, `Some(n)` sends `WM_FORMATFRAME` with
    /// room for `n` `SWP`s, which are applied when it returns.
    FrameFormat { count: Option<u16> },
    /// `WM_CONTROLPOINTER` with the pointer `hptr` the control shows; the
    /// pointer the owner returns is shown instead (`pm_pointer.rs`).
    ControlPointer { hptr: u32 },
    /// `WM_CREATE` to the item a notebook's page dialog `control` just made
    /// (`pm_dlgbuild.rs`); then the page's next items.
    DialogItem,
}

impl OwnerCallKind {
    /// A notification: each one is a thing that happened, so two alike are
    /// both told. The other calls ask for a state to be shown or answered,
    /// and one waiting call does for every request.
    fn is_notification(self) -> bool {
        matches!(self, Self::NotebookSelected { .. } | Self::NotebookDeleted { .. } | Self::ContainerNotify { .. }
                     | Self::ContainerValue { .. } | Self::ContainerEdit { .. } | Self::MleOverflow { .. }
                     | Self::InitDrag { .. } | Self::DropHelp { .. })
    }
}

/// The words of an `OWNERITEM` before `hItem`: `hwnd`, `hps`, the four
/// state words, `rclItem` and `idItem`.
pub(crate) const OWNERITEM_HEAD_WORDS: usize = 11;

/// The 32-bit words an `OWNERITEM` takes at a program's width: `hItem`
/// is pointer-sized (ADR-0214), two words in a WE program.
pub(crate) fn owner_item_words(we: bool) -> usize {
    OWNERITEM_HEAD_WORDS + if we { 2 } else { 1 }
}

/// Fields of an `OWNERITEM`, as words of an owner call's block.
const OWNERITEM_ATTR: usize = 3;
const OWNERITEM_ATTR_OLD: usize = 5;
const OWNERITEM_XRIGHT: usize = 8;
const OWNERITEM_YTOP: usize = 9;

/// The items of menu window `menu`, or of the submenu it stands for.
fn m_items(wm: &WindowManager, menu: u32) -> Vec<MenuItem> {
    wm.menu_list(menu).cloned().unwrap_or_default()
}

/// The menu item `id` in `items` (searched through the submenus).
fn find_menu_item(items: &mut [MenuItem], id: u16) -> Option<&mut MenuItem> {
    for item in items {
        if item.id == id {
            return Some(item);
        }
        if let Some(found) = find_menu_item(&mut item.children, id) {
            return Some(found);
        }
    }
    None
}

/// Every item `id` of `items` its owner draws is measured as `size`: of
/// items with one identity only the first is found again, and none may be
/// asked about for ever.
fn measured(items: &mut [MenuItem], id: u16, size: (i32, i32)) {
    for item in items {
        if item.id == id && item.style & MIS_OWNERDRAW != 0 { item.measured = Some(size); }
        measured(&mut item.children, id, size);
    }
}

/// The owner is asked to draw item `id` of `items` at `size`: noted on every
/// one it draws with that identity, as in [`measured`].
fn asked_to_draw(items: &mut [MenuItem], id: u16, size: (i32, i32)) {
    for item in items {
        if item.id == id && item.style & MIS_OWNERDRAW != 0 { item.drawn_at = Some(size); }
        asked_to_draw(&mut item.children, id, size);
    }
}

/// One owner call waiting to be made: `kind` for control `control`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OwnerCall {
    pub control: u32,
    pub kind: OwnerCallKind,
}

/// How to make an owner call.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OwnerSetup {
    /// Call `wnd_proc(owner, msg, mp1, mp2)`. A non-empty `block` is copied
    /// to the guest stack and mp2 points to it; `hps` is the presentation
    /// space made for the call (0 = none).
    Call { wnd_proc: u32, owner: u32, msg: u32, mp1: u32, mp2: u32, block: Vec<u32>, hps: u32 },
    /// No guest procedure to call (a built-in owner) or nothing to do any
    /// more (the control or item is gone): finish as if it returned FALSE.
    Skip,
}

/// What follows an owner-draw chain on the guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnerThen {
    /// Return `result` to the API's caller.
    Return(u32),
    /// Go on with a modal dialog loop (`FrameKind::DlgRunLoop`).
    DlgLoop { dlg_proc: u32, hwnd_dlg: u32, hmq: u32 },
    /// Go on with the call chain thread `tid` parked (`pm_send.rs`): a sent
    /// message is answered once its window's owner has drawn.
    Parked { tid: u32 },
}

/// A running owner-draw chain of the thread of queue `hmq`.
#[derive(Debug)]
pub(crate) struct OwnerChain {
    pub hmq: u32,
    pub then: OwnerThen,
    /// Made inside a call of another owner chain of the thread: only the
    /// items of a page dialog are asked, the rest stays for that chain.
    pub items_only: bool,
}

impl WindowManager {
    /// Queue `call`, unless it is no notification and the same call is
    /// waiting already. Returns whether it was queued.
    pub(crate) fn queue_owner_call(&mut self, call: OwnerCall) -> bool {
        if !call.kind.is_notification() && self.owner_calls.contains(&call) { return false; }
        self.push_owner_call(call)
    }

    /// Queue `call` without a look for the same one: a notification, or a
    /// drawing whose waiting calls were taken out. None for a control that
    /// is gone: another thread may end it while a handler works on it.
    pub(crate) fn push_owner_call(&mut self, call: OwnerCall) -> bool {
        if !self.names_a_live_window(call.control) { return false; }
        if self.owner_calls.len() >= MAX_OWNER_CALLS {
            tracing::warn!("owner calls: {MAX_OWNER_CALLS} wait already, one of window {:#x} is lost", call.control);
            return false;
        }
        self.owner_calls.push_back(call);
        true
    }

    /// Queue the drawing calls `kinds` of `control` in place of those of the
    /// same sort (`same`) still waiting: a repaint draws every part anew.
    pub(crate) fn queue_owner_draws(&mut self, control: u32, same: fn(&OwnerCallKind) -> bool,
                                    kinds: impl IntoIterator<Item = OwnerCallKind>) {
        self.owner_calls.retain(|c| c.control != control || !same(&c.kind));
        for kind in kinds {
            if !self.push_owner_call(OwnerCall { control, kind }) { break; }
        }
    }

    /// Queue a page dialog's next item before every other call, so the page
    /// is whole when its notebook's owner hears of it.
    pub(crate) fn queue_dialog_item(&mut self, dialog: u32) -> bool {
        let call = OwnerCall { control: dialog, kind: OwnerCallKind::DialogItem };
        if self.owner_calls.contains(&call) || self.owner_calls.len() >= MAX_OWNER_CALLS || !self.names_a_live_window(call.control) { return false; }
        self.owner_calls.push_front(call);
        true
    }

    /// The queue of the window that owner calls of `control` go to.
    fn owner_queue(&self, control: u32) -> Option<u32> {
        let owner = self.notify_target(control);
        self.find_hmq_for_hwnd(if owner != 0 { owner } else { control })
    }

    /// Take the next owner call for the thread of queue `hmq`; calls of
    /// controls that are gone are dropped.
    pub(crate) fn next_owner_call(&mut self, hmq: u32) -> Option<OwnerCall> {
        while self.owner_calls.front().is_some_and(|c| !self.is_window(c.control)) { self.owner_calls.pop_front(); }
        let at = self.owner_calls.iter().position(|c| self.is_window(c.control) && self.owner_queue(c.control) == Some(hmq))?;
        self.owner_calls.remove(at)
    }

    /// The next call of owner chain `chain`.
    pub(crate) fn next_call_of(&mut self, chain: &OwnerChain) -> Option<OwnerCall> {
        if !chain.items_only { return self.next_owner_call(chain.hmq); }
        let at = self.dialog_item_waiting(chain.hmq)?;
        self.owner_calls.remove(at)
    }

    /// Where a page dialog's item waits for queue `hmq`: they stand before
    /// every other call ([`Self::queue_dialog_item`]).
    fn dialog_item_waiting(&self, hmq: u32) -> Option<usize> {
        self.owner_calls.iter().take_while(|c| c.kind == OwnerCallKind::DialogItem)
            .position(|c| self.is_window(c.control) && self.owner_queue(c.control) == Some(hmq))
    }

    /// Start an owner chain for queue `hmq` that ends with `then`, if calls
    /// wait for it. While one runs there (the program is in its call) only
    /// for a page dialog's items: the program may load a page in that call
    /// and use its controls at once.
    pub(crate) fn owner_chain(&mut self, hmq: u32, then: OwnerThen) -> Option<Box<OwnerChain>> {
        let items_only = !self.begin_owner_chain(hmq);
        if items_only && (!self.owner_drawing.contains(&hmq) || self.dialog_item_waiting(hmq).is_none()) { return None; }
        Some(Box::new(OwnerChain { hmq, then, items_only }))
    }

    /// Owner chain `chain` has ended.
    pub(crate) fn owner_chain_ended(&mut self, chain: &OwnerChain) {
        if !chain.items_only { self.end_owner_chain(chain.hmq); }
    }

    /// Start an owner-draw chain on the thread of queue `hmq` if calls are
    /// waiting for it and none is running there. Returns whether it started.
    pub(crate) fn begin_owner_chain(&mut self, hmq: u32) -> bool {
        if hmq == 0 || self.owner_drawing.contains(&hmq) {
            return false;
        }
        let waiting = self.owner_calls.iter()
            .any(|c| self.is_window(c.control) && self.owner_queue(c.control) == Some(hmq));
        waiting && self.owner_drawing.insert(hmq)
    }

    /// The chain of queue `hmq` has ended.
    pub(crate) fn end_owner_chain(&mut self, hmq: u32) {
        self.owner_drawing.remove(&hmq);
    }
}

impl Loader {
    /// Start an owner chain for the thread `vcpu_id` (its message queue),
    /// after which its API call returns `result`.
    pub(crate) fn owner_chain_for_thread(&self, vcpu_id: u32, result: u32) -> Option<Box<OwnerChain>> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hmq = wm.thread_queue(vcpu_id)?;
        wm.owner_chain(hmq, OwnerThen::Return(result))
    }

    /// Queue a `WM_DRAWITEM` for each item of list box `hwnd` in `items`,
    /// replacing those still waiting for it (a repaint draws them anew).
    pub(super) fn queue_list_item_draws(&self, hwnd: u32, items: std::ops::Range<usize>) {
        self.shared.window_mgr.lock_or_recover()
            .queue_owner_draws(hwnd, |k| matches!(k, OwnerCallKind::DrawListItem { .. }),
                               items.map(|index| OwnerCallKind::DrawListItem { index }));
    }

    /// A presentation space for an owner call on control `hwnd`: on a
    /// canvas bitmap the size of the control holding a copy of its pels
    /// (see the module comment).
    pub(super) fn owner_ps(&self, hwnd: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let frame = wm.find_frame_for_hwnd(hwnd);
        let (ax, ay, cx, cy) = wm.get_abs_rect_in_frame(hwnd);
        let (w, h) = (cx.clamp(1, MAX_SURFACE_DIM as i32), cy.clamp(1, MAX_SURFACE_DIM as i32));
        let mut canvas = Surface::new(w as u32, h as u32);
        if let Some(surface) = wm.frame_surface(frame) {
            let s = surface.lock_or_recover();
            for y in 0..h {
                let row: Vec<u32> = (0..w).map(|x| s.pel(ax + x, ay + y).unwrap_or(super::CONTROL_FIELD_COLOR)).collect();
                canvas.put_row(y, &row);
            }
        }
        let hbm = wm.create_bitmap(canvas, 24, 1);
        let hps = wm.create_ps(0);
        if let Some(ps) = wm.ps_map.get_mut(&hps) {
            ps.bitmap = hbm;
            ps.origin = PsOrigin::Cached;
        }
        hps
    }

    /// Free the canvas of owner-call presentation space `hps`, first copying
    /// `rect` of it (control coordinates, right and top exclusive; `None` =
    /// nothing) into control `hwnd`.
    fn release_owner_ps(&self, hwnd: u32, hps: u32, rect: Option<(i32, i32, i32, i32)>) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hbm = wm.ps_map.get(&hps).map_or(0, |ps| ps.bitmap);
        wm.remove_ps(hps);
        let Some(canvas) = wm.remove_bitmap(hbm) else { return };
        let Some((l, b, r, t)) = rect else { return };
        let frame = wm.find_frame_for_hwnd(hwnd);
        let (ax, ay, _, _) = wm.get_abs_rect_in_frame(hwnd);
        let rows: Vec<(i32, Vec<u32>)> = {
            let c = canvas.surface.lock_or_recover();
            (b.max(0)..t).filter_map(|y| {
                let row = c.row_pels(y)?;
                let (x0, x1) = (l.clamp(0, row.len() as i32) as usize, r.clamp(0, row.len() as i32) as usize);
                (x0 < x1).then(|| (y, row[x0..x1].to_vec()))
            }).collect()
        };
        let Some(surface) = wm.frame_surface(frame) else { return };
        wm.mark_dirty(frame);
        let mut s = surface.lock_or_recover();
        for (y, row) in rows {
            s.put_span(ax + l.max(0), ay + y, &row);
        }
    }

    /// An `OWNERITEM`'s words at the program's width: `head` (hwnd, hps,
    /// fsState, fsAttribute, fsStateOld, fsAttributeOld, rclItem, idItem)
    /// and `hItem`, the item's handle whole for a WE program (ADR-0214).
    pub(crate) fn owner_item(&self, head: [u32; OWNERITEM_HEAD_WORDS], h_item: u64) -> Vec<u32> {
        let mut block = head.to_vec();
        block.push(h_item as u32);
        if self.is_we() { block.push((h_item >> 32) as u32); }
        block
    }

    /// How to make owner call `call` (see [`OwnerSetup`]).
    pub(crate) fn owner_call_setup(&self, call: &OwnerCall) -> OwnerSetup {
        match call.kind {
            OwnerCallKind::DrawMenuItem { id, hilite } => return self.menu_item_setup(call.control, id, hilite),
            OwnerCallKind::MeasureMenuItem { id } => return self.menu_measure_setup(call.control, id),
            OwnerCallKind::MenuInit { .. } | OwnerCallKind::MenuSelect { .. } | OwnerCallKind::MenuEnd { .. } => {
                return self.menu_notify_setup(call);
            }
            OwnerCallKind::NextMenu { previous } => return self.next_menu_setup(call.control, previous),
            OwnerCallKind::ShowPopup => {
                self.show_pending_popup(call.control);
                return OwnerSetup::Skip;
            }
            OwnerCallKind::RefreshPopup => {
                self.refresh_open_popup(call.control);
                return OwnerSetup::Skip;
            }
            OwnerCallKind::EraseBackground => return self.erase_background_setup(call.control),
            OwnerCallKind::SyncPaint => return self.sync_paint_setup(call.control),
            OwnerCallKind::FrameFormat { count } => return self.frame_format_setup(call.control, count),
            OwnerCallKind::ContainerBackground => return self.container_background_setup(call.control),
            OwnerCallKind::FontPreview => return self.font_preview_setup(call.control),
            OwnerCallKind::DialogItem => return self.dialog_item_setup(call.control),
            _ => {}
        }
        let (owner, wnd_proc, id, style, item) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(w) = wm.get_window(call.control) else { return OwnerSetup::Skip };
            let owner = wm.notify_target(call.control);
            let wnd_proc = wm.get_window(owner).map_or(0, |o| o.pfn_wp);
            let item = match call.kind {
                OwnerCallKind::DrawListItem { index } => w.listbox_items.get(index).map(|_| {
                    (w.listbox_sel.is_selected(index), w.item_handles.get(index).copied().unwrap_or(0))
                }),
                _ => None,
            };
            (owner, wnd_proc, w.id, w.style, item)
        };
        if wnd_proc == 0 || owner == call.control {
            return OwnerSetup::Skip;
        }
        let record_left = self.container_record_left(call.control, call.kind);
        // A drop's help is still asked for, on the container: the owner
        // frees the DRAGINFO.
        if record_left && !matches!(call.kind, OwnerCallKind::DropHelp { .. }) { return OwnerSetup::Skip; }
        match call.kind {
            OwnerCallKind::MeasureList { index } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_MEASUREITEM, mp1: id & 0xFFFF, mp2: index, block: Vec::new(), hps: 0,
            },
            OwnerCallKind::DrawListItem { index } => {
                let (Some((selected, handle)), Some((l, b, r, t))) = (item, self.list_item_rect(call.control, index))
                else { return OwnerSetup::Skip };
                let hps = self.owner_ps(call.control);
                let block = self.owner_item([
                    call.control, hps, selected as u32, 0, 0, 0,
                    l as u32, b as u32, r as u32, t as u32,
                    index as u32,
                ], handle);
                OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: id & 0xFFFF, mp2: 0, block, hps }
            }
            OwnerCallKind::NotebookTab { page } => {
                let Some(((l, b, r, t), page_style)) = self.notebook_tab_to_draw(call.control, page) else { return OwnerSetup::Skip };
                let hps = self.owner_ps(call.control);
                // fsState: the notebook's style flags; fsAttribute: the
                // page's; hItem: the page.
                let block = self.owner_item([call.control, hps, style & 0xFFFF, u32::from(page_style), 0, 0,
                                             l as u32, b as u32, r as u32, t as u32, 0], u64::from(page));
                OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: id & 0xFFFF, mp2: 0, block, hps }
            }
            OwnerCallKind::NotebookPending { cur, new } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROL,
                mp1: (super::pm_notebook::BKN_PAGESELECTEDPENDING << 16) | (id & 0xFFFF), mp2: 0,
                block: vec![call.control, cur, new], hps: 0,
            },
            OwnerCallKind::NotebookSelected { cur, new } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROL,
                mp1: (super::pm_notebook::BKN_PAGESELECTED << 16) | (id & 0xFFFF), mp2: 0,
                block: vec![call.control, cur, new], hps: 0,
            },
            OwnerCallKind::NotebookDeleted { page, data, bitmap } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROL,
                mp1: (super::pm_notebook::BKN_PAGEDELETED << 16) | (id & 0xFFFF), mp2: 0,
                // DELETENOTIFY: ulAppPageData is pointer-sized (ADR-0214),
                // two words in a WE program.
                block: {
                    let mut block = vec![call.control, page, data as u32];
                    if self.is_we() { block.push((data >> 32) as u32); }
                    block.push(bitmap);
                    block
                },
                hps: 0,
            },
            // The container's structures at the program's width (round
            // seven W3, pm_structs.rs): NOTIFYRECORDEMPHASIS' pRecord is
            // its second word, NOTIFYRECORDENTER's its third, NOTIFYSCROLL
            // has none.
            OwnerCallKind::ContainerNotify { code, block } => {
                use super::pm_structs::cnr;
                let ptrs = match u32::from(code) {
                    super::pm_container::CN_EMPHASIS => cnr::SECOND_POINTER,
                    super::pm_container::CN_ENTER => cnr::NOTIFYRECORDENTER,
                    _ => cnr::NONE,
                };
                OwnerSetup::Call {
                    wnd_proc, owner, msg: WM_CONTROL,
                    mp1: (u32::from(code) << 16) | (id & 0xFFFF), mp2: 0,
                    block: self.cnr_block(block.to_vec(), ptrs, false), hps: 0,
                }
            }
            // CNRDRAGINFO (both words pointers) or VSDRAGINFO (pDragInfo).
            OwnerCallKind::DropHelp { code, mut block } => {
                use super::pm_structs::cnr;
                if record_left { block[1] = 0; }
                let ptrs = if code == super::pm_container::CN_DROPHELP { cnr::TWO_POINTERS } else { cnr::FIRST_POINTER };
                OwnerSetup::Call {
                    wnd_proc, owner, msg: WM_CONTROL, mp1: (code << 16) | (id & 0xFFFF), mp2: 0,
                    block: self.cnr_block(block.to_vec(), ptrs, false), hps: 0,
                }
            }
            OwnerCallKind::MleOverflow { block } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROL,
                mp1: (MLN_OVERFLOW << 16) | (id & 0xFFFF), mp2: 0,
                block: block.to_vec(), hps: 0,
            },
            // CNRDRAGINIT's pRecord; a VSDRAGINIT has no pointer.
            OwnerCallKind::InitDrag { code, block } => {
                use super::pm_structs::cnr;
                let container = matches!(code, super::pm_container::CN_INITDRAG | super::pm_container::CN_PICKUP);
                OwnerSetup::Call {
                    wnd_proc, owner, msg: WM_CONTROL,
                    mp1: (code << 16) | (id & 0xFFFF), mp2: 0,
                    block: self.cnr_block(block.to_vec(), if container { cnr::SECOND_POINTER } else { cnr::NONE }, false), hps: 0,
                }
            }
            OwnerCallKind::ContainerEdit { code, block } => {
                let Some(block) = self.edit_note_now(call.control, code, block) else { return OwnerSetup::Skip };
                OwnerSetup::Call {
                    wnd_proc, owner, msg: WM_CONTROL,
                    mp1: (u32::from(code) << 16) | (id & 0xFFFF), mp2: 0,
                    block: self.cnr_block(block.to_vec(), super::pm_structs::cnr::CNREDITDATA, true), hps: 0,
                }
            }
            OwnerCallKind::ControlPointer { hptr } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROLPOINTER, mp1: id & 0xFFFF, mp2: hptr, block: Vec::new(), hps: 0,
            },
            OwnerCallKind::CircSliderBackground => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROL,
                mp1: (CSN_QUERYBACKGROUNDCOLOR << 16) | (id & 0xFFFF), mp2: 0, block: Vec::new(), hps: 0,
            },
            OwnerCallKind::ContainerValue { code, mp2 } => OwnerSetup::Call {
                wnd_proc, owner, msg: WM_CONTROL,
                mp1: (u32::from(code) << 16) | (id & 0xFFFF), mp2, block: Vec::new(), hps: 0,
            },
            OwnerCallKind::ContainerDrawItem { rec, fi, part } => {
                let Some((l, b, r, t)) = self.container_item_rect(call.control, rec, fi, part) else { return OwnerSetup::Skip };
                let attr = self.container_record_attr(call.control, rec);
                let selected = u32::from(attr & super::pm_container::CRA_SELECTED != 0);
                let hps = self.owner_ps(call.control);
                // hItem is set to the CNRDRAWITEMINFO's address when the
                // block is on the stack (vcpu.rs).
                // The CNRDRAWITEMINFO after the OWNERITEM: its two
                // pointers at the program's width.
                let mut block = self.owner_item([call.control, hps, selected, attr, selected, attr,
                                                 l as u32, b as u32, r as u32, t as u32,
                                                 // idItem is 0 in the details view.
                                                 if fi == 0 { part } else { 0 }], 0);
                block.extend(self.cnr_block(vec![rec, fi], super::pm_structs::cnr::TWO_POINTERS, false));
                OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: id & 0xFFFF, mp2: 0, block, hps }
            }
            OwnerCallKind::UserButton => {
                let state = self.user_button_state(call.control, style);
                let old = self.shared.window_mgr.lock_or_recover().get_window_mut(call.control)
                    .map_or(0, |w| std::mem::replace(&mut w.drawn_state, state));
                let hps = self.owner_ps(call.control);
                OwnerSetup::Call {
                    wnd_proc, owner, msg: WM_CONTROL, mp1: (BN_PAINT << 16) | (id & 0xFFFF), mp2: 0,
                    block: vec![call.control, hps, state, old], hps,
                }
            }
            OwnerCallKind::SliderPart { part } => {
                let Some((l, b, r, t)) = self.slider_part_rect(call.control, part) else { return OwnerSetup::Skip };
                let hps = self.owner_ps(call.control);
                // fsState: the slider's style flags.
                let block = self.owner_item([call.control, hps, style & 0xFFFF, 0, 0, 0, l as u32, b as u32, r as u32, t as u32, part], 0);
                OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: id & 0xFFFF, mp2: 0, block, hps }
            }
            OwnerCallKind::ValueSet { part } => {
                let Some((l, b, r, t)) = self.valueset_part_rect(call.control, part) else { return OwnerSetup::Skip };
                let attr = match part {
                    super::pm_valueset::VsPart::Item(at) | super::pm_valueset::VsPart::ItemBackground(at) => {
                        self.valueset_item_attr(call.control, at).unwrap_or(0)
                    }
                    _ => 0,
                };
                let hps = self.owner_ps(call.control);
                // fsState: the value set's style flags; the old state and
                // attributes are reserved (the PM Reference).
                let (id_item, h_item) = part.ids();
                let block = self.owner_item([call.control, hps, style & 0xFFFF, u32::from(attr), 0, 0,
                                             l as u32, b as u32, r as u32, t as u32, id_item], u64::from(h_item));
                OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: id & 0xFFFF, mp2: 0, block, hps }
            }
            OwnerCallKind::DrawMenuItem { .. } | OwnerCallKind::EraseBackground | OwnerCallKind::MeasureMenuItem { .. }
            | OwnerCallKind::MenuInit { .. } | OwnerCallKind::MenuSelect { .. } | OwnerCallKind::MenuEnd { .. }
            | OwnerCallKind::NextMenu { .. } | OwnerCallKind::ShowPopup | OwnerCallKind::RefreshPopup
            | OwnerCallKind::SyncPaint | OwnerCallKind::FrameFormat { .. }
            | OwnerCallKind::ContainerBackground | OwnerCallKind::FontPreview | OwnerCallKind::DialogItem => OwnerSetup::Skip,
        }
    }

    /// `WM_DRAWITEM` for pull-down item `id` of menu `menu`: sent to the
    /// menu's owner — a frame's client for a frame's menu — with a
    /// presentation space on a bitmap the size of the item
    /// (`WindowManager::owner_item_size`),
    /// `rclItem` = the bitmap, `fsAttribute` / `fsAttributeOld` = the item's
    /// `MIA_*` attributes, `idItem` = its id.
    fn menu_item_setup(&self, menu: u32, id: u16, hilite: Option<bool>) -> OwnerSetup {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(items) = wm.menu_list_mut(menu) else { return OwnerSetup::Skip };
        let Some((attr, handle, had)) = find_menu_item(items, id)
            .map(|i| (i.attr as u32, i.handle, i.picture.clone())) else { return OwnerSetup::Skip };
        let owner = wm.notify_target(menu);
        let owner = wm.frame_to_client.get(&owner).copied().unwrap_or(owner);
        let wnd_proc = wm.get_window(owner).map_or(0, |o| o.pfn_wp);
        if wnd_proc == 0 {
            return OwnerSetup::Skip;
        }
        let Some((w, h)) = wm.owner_item_size(menu, id).filter(|&(w, h)| w > 0 && h > 0) else { return OwnerSetup::Skip };
        let mut surface = Surface::new(w as u32, h as u32);
        surface.draw(DrawOp::Box { x1: 0, y1: 0, x2: w - 1, y2: h - 1, color: super::CONTROL_FACE_COLOR,
                                   fill: true, mix: Mix::Overpaint });
        if let Some(items) = wm.menu_list_mut(menu) { asked_to_draw(items, id, (w, h)); }
        // When only the highlight changes, the owner finds what it drew.
        if hilite.is_some() && let Some(p) = had.filter(|p| (p.w, p.h) == (w as u32, h as u32)) {
            for (y, row) in p.pels.chunks_exact(p.w as usize).enumerate() { surface.put_row(h - 1 - y as i32, row); }
        }
        let hbm = wm.create_bitmap(surface, 24, 1);
        let hps = wm.create_ps(0);
        if let Some(ps) = wm.ps_map.get_mut(&hps) {
            ps.bitmap = hbm;
        }
        let hl = MIA_HILITED as u32;
        // A lit item drawn anew: who shows the highlight is asked again.
        let (now, old) = match hilite.or_else(|| wm.menu_item_is_lit(menu, id).then_some(true)) {
            Some(on) => (if on { attr | hl } else { attr & !hl }, if on { attr & !hl } else { attr | hl }),
            None => (attr, attr),
        };
        let menu_id = wm.get_window(menu).map_or(0, |m| m.id);
        drop(wm);
        // hItem: the item's handle (MM_SETITEMHANDLE), whole.
        let block = self.owner_item([menu, hps, now, now, old, old, 0, 0, w as u32, h as u32, id as u32], handle);
        OwnerSetup::Call { wnd_proc, owner, msg: WM_DRAWITEM, mp1: menu_id & 0xFFFF, mp2: 0, block, hps }
    }

    /// A `WM_DRAWITEM` for menu item `id` of `menu` returned `result`: TRUE
    /// keeps what the owner drew in its bitmap as the item's picture, with
    /// what it left to the menu (`block`, its `OWNERITEM`): an attribute it
    /// did not clear, and the highlight while the new and the old
    /// attributes differ ("if you do not alter these two fields, the system
    /// performs its default highlighting operation"). FALSE leaves the item
    /// to be drawn as text, or for a change of the highlight (`hilite`) as
    /// it is. The bitmap and its presentation space go.
    fn menu_item_finish(&self, menu: u32, (id, hilite): (u16, Option<bool>), hps: u32, result: u32, block: &[u32]) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hbm = wm.ps_map.get(&hps).map_or(0, |ps| ps.bitmap);
        wm.remove_ps(hps);
        let drawn = wm.remove_bitmap(hbm).and_then(|b| wm.menu_pictures.take((0, 0), &b.surface.lock_or_recover()));
        let asked = hilite.is_some() || wm.menu_item_is_lit(menu, id);
        let word = |at: usize| block.get(at).map_or(0, |&v| v as u16);
        let (now, old) = (word(OWNERITEM_ATTR), word(OWNERITEM_ATTR_OLD));
        if let Some(items) = wm.menu_list_mut(menu)
            && let Some(item) = find_menu_item(items, id) {
            // Who shows the highlight is known once it has changed.
            let lit = match asked {
                true => (now ^ old) & MIA_HILITED,
                false => item.picture.as_ref().map_or(MIA_HILITED, |p| p.shows & MIA_HILITED),
            };
            let shows = lit | now & (MIA_CHECKED | MIA_FRAMED);
            if result != 0 {
                item.picture = drawn.map(|p| super::pm_types::MenuPicture { shows, ..p });
            } else if hilite.is_none() {
                item.picture = None;
            }
        }
        let frame = wm.notify_target(menu);
        wm.mark_dirty(frame);
        let popup = wm.menu_is_popup(menu);
        drop(wm);
        if popup { self.refresh_open_popup(menu); }
    }

    /// `WM_MEASUREITEM` for menu item `id` of `menu`: mp1 = the menu's id,
    /// mp2 = an `OWNERITEM` with `rclItem` = the default row
    /// (the pull-down's inside × the default height), `idItem` = the item.
    fn menu_measure_setup(&self, menu: u32, id: u16) -> OwnerSetup {
        let wm = self.shared.window_mgr.lock_or_recover();
        let owner = wm.notify_target(menu);
        let owner = wm.frame_to_client.get(&owner).copied().unwrap_or(owner);
        let wnd_proc = wm.get_window(owner).map_or(0, |o| o.pfn_wp);
        let menu_id = wm.get_window(menu).map_or(0, |m| m.id);
        if wnd_proc == 0 { return OwnerSetup::Skip; }
        let Some((w, h)) = wm.owner_item_size(menu, id) else { return OwnerSetup::Skip };
        let mut items = m_items(&wm, menu);
        // hItem: the item's handle, as WM_DRAWITEM's (code review
        // 2026-12-21: a program reading its data there found 0).
        let handle = find_menu_item(&mut items, id).map_or(0, |i| i.handle);
        let block = self.owner_item([menu, 0, 0, 0, 0, 0, 0, 0, w as u32, h as u32, id as u32], handle);
        OwnerSetup::Call { wnd_proc, owner, msg: WM_MEASUREITEM, mp1: menu_id & 0xFFFF, mp2: 0, block, hps: 0 }
    }

    /// The owner measured menu item `id`: the reply's low word is the
    /// height (PM Reference: "returns sHeight"); a reply of 0 takes the
    /// height the owner left in `rclItem.yTop` (the reference's example).
    fn menu_measure_finish(&self, menu: u32, id: u16, result: u32, block: &[u32]) {
        let h = match result as u16 as i16 as i32 {
            h if h > 0 => h,
            _ => block.get(OWNERITEM_YTOP).map_or(0, |&v| v as i32),
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let frame = wm.notify_target(menu);
        // The width: rclItem.xRight as the owner left it ("the height and
        // width of an item", PM Reference).
        let w = block.get(OWNERITEM_XRIGHT).map_or(0, |&v| v as i32);
        let size = (w.clamp(0, MAX_SURFACE_DIM as i32), h.clamp(0, super::menu_layout::MAX_MENU_ROW_H));
        if let Some(items) = wm.menu_list_mut(menu) { measured(items, id, size); }
        wm.fit_menu_bar(frame);
        wm.mark_dirty(frame);
    }

    /// The `BDS_*` state user button `hwnd` (of `style`) is in.
    fn user_button_state(&self, hwnd: u32, style: u32) -> u32 {
        let hilited = self.shared.window_mgr.lock_or_recover().button_highlighted(hwnd);
        let mut state = 0;
        if hilited { state |= BDS_HILITED; }
        if style & WS_DISABLED != 0 { state |= BDS_DISABLED; }
        if style & BS_DEFAULT != 0 { state |= BDS_DEFAULT; }
        state
    }

    /// Owner call `call` of `chain` was left by an exception (ADR-0207
    /// addendum of round thirty-one), or its thread ended in it: finished
    /// as one that could not be made (FALSE: an item the owner was to
    /// draw is drawn by Warpine, a page the owner was asked about does not
    /// turn), its presentation space `hps` freed; the calls still waiting
    /// stay for the thread's next chain, and a modal loop the chain was
    /// to go on with ends.
    pub(crate) fn owner_call_left(&self, chain: &OwnerChain, call: &OwnerCall, hps: u32) {
        // A notebook's owner allows the turn by leaving its structure's
        // third field set: an owner that threw allowed nothing.
        let block: &[u32] = if matches!(call.kind, OwnerCallKind::NotebookPending { .. }) { &[0, 0, 0] } else { &[] };
        self.owner_call_finish(call, hps, 0, block);
        self.shared.window_mgr.lock_or_recover().owner_chain_ended(chain);
        match chain.then {
            OwnerThen::DlgLoop { hwnd_dlg, .. } => self.dialog_left(hwnd_dlg, false),
            OwnerThen::Parked { tid } => if let Some(c) = self.unpark_chain(tid) { self.let_go_chain(&c); },
            OwnerThen::Return(_) => {}
        }
    }

    /// Owner call `call` returned `result`, with `block` (the structure
    /// passed, as the owner left it); `hps` is freed.
    pub(crate) fn owner_call_finish(&self, call: &OwnerCall, hps: u32, result: u32, block: &[u32]) {
        match call.kind {
            OwnerCallKind::DrawMenuItem { id, hilite } => return self.menu_item_finish(call.control, (id, hilite), hps, result, block),
            OwnerCallKind::MeasureMenuItem { id } => return self.menu_measure_finish(call.control, id, result, block),
            OwnerCallKind::MenuSelect { id, post: Some((msg, mp1, mp2)) } => {
                if result != 0 {
                    self.shared.window_mgr.lock_or_recover().single_choice(call.control, id);
                    self.post_menu_command(call.control, msg, mp1, mp2);
                }
                return;
            }
            OwnerCallKind::NextMenu { previous } => return self.enter_next_menu(call.control, previous, result),
            // A menu opens: its bitmaps are shown as they are now.
            OwnerCallKind::MenuInit { .. } => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let root = wm.menu_root(call.control);
                if wm.take_menu_pictures(root) {
                    let frame = wm.find_frame_for_hwnd(root);
                    wm.mark_dirty(frame);
                }
                return;
            }
            OwnerCallKind::MenuSelect { .. } | OwnerCallKind::MenuEnd { .. }
            | OwnerCallKind::ShowPopup | OwnerCallKind::RefreshPopup => return,
            OwnerCallKind::EraseBackground => {
                return self.erase_background_finish(call.control, hps, result, block);
            }
            OwnerCallKind::SyncPaint => return,
            OwnerCallKind::DialogItem => return self.page_item_answered(call.control, u64::from(result)),
            OwnerCallKind::ControlPointer { hptr } => return self.control_pointer_answered(hptr, result),
            OwnerCallKind::FrameFormat { count } => return self.frame_format_finish(call.control, count, result, block),
            // The owner's answer decides whether the page turns.
            OwnerCallKind::NotebookPending { cur, new } => {
                return self.notebook_turn_answered(call.control, cur, new, block);
            }
            // The owner's answer decides whether the edited text is kept.
            OwnerCallKind::ContainerEdit { code, block } if u32::from(code) == super::pm_container::CN_REALLOCPSZ => {
                return self.container_realloc_done(call.control, result, block);
            }
            _ => {}
        }
        // What the owner drew goes into the control: the item it drew, the
        // whole user button.
        let drawn = match call.kind {
            OwnerCallKind::DrawListItem { index } if result != 0 => self.list_item_shown(call.control, index),
            OwnerCallKind::UserButton => self.shared.window_mgr.lock_or_recover()
                .get_window(call.control).map(|w| (0, 0, w.cx, w.cy)),
            OwnerCallKind::SliderPart { part } if result != 0 => self.slider_part_rect(call.control, part),
            OwnerCallKind::ValueSet { part } if result != 0 => self.valueset_part_rect(call.control, part),
            OwnerCallKind::NotebookTab { page } if result != 0 => self.notebook_tab_to_draw(call.control, page).map(|(r, _)| r),
            OwnerCallKind::FontPreview if result != 0 => self.shared.window_mgr.lock_or_recover()
                .get_window(call.control).map(|w| (0, 0, w.cx, w.cy)),
            OwnerCallKind::ContainerDrawItem { rec, fi, part } if result != 0 => {
                self.container_item_rect(call.control, rec, fi, part)
            }
            OwnerCallKind::ContainerBackground if result != 0 => self.shared.window_mgr.lock_or_recover()
                .get_window(call.control).map(|w| (0, 0, w.cx, w.cy)),
            _ => None,
        };
        if hps != 0 {
            self.release_owner_ps(call.control, hps, drawn);
        }
        match call.kind {
            OwnerCallKind::MeasureList { .. } => {
                let (h, width) = (i32::from(result as u16 as i16), i32::from((result >> 16) as u16 as i16));
                let changed = self.shared.window_mgr.lock_or_recover().get_window_mut(call.control).map(|w| {
                    let before = (w.item_height, w.list_view.item_width);
                    if h > 0 { w.item_height = h.min(MAX_ITEM_HEIGHT); }
                    if width > 0 && w.list_view.bar != 0 { w.list_view.item_width = width; }
                    before != (w.item_height, w.list_view.item_width)
                });
                if changed == Some(true) { self.repaint_control(call.control); }
            }
            OwnerCallKind::DrawListItem { index } => {
                let (frame, rect) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    (wm.find_frame_for_hwnd(call.control), wm.get_abs_rect_in_frame(call.control))
                };
                let p = Painter::new(self, frame, call.control);
                if result == 0 {
                    self.paint_list_item(&p, call.control, index, rect);
                } else if block.len() >= 5 && block[2] != block[4]
                    && let Some((l, b, r, t)) = self.list_item_shown(call.control, index)
                {
                    // TRUE with fsState != fsStateOld: the list box shows
                    // the selection by inverting the item.
                    let (ox, oy) = (rect.0, rect.1);
                    p.op(DrawOp::Box { x1: ox + l, y1: oy + b, x2: ox + r - 1, y2: oy + t - 1,
                                       color: 0, fill: true, mix: Mix::Invert });
                }
            }
            OwnerCallKind::SliderPart { part } => self.slider_owner_done(call.control, part, result != 0),
            OwnerCallKind::ValueSet { part } => self.valueset_owner_done(call.control, part, result != 0),
            // FALSE: the container draws the item itself.
            OwnerCallKind::ContainerDrawItem { rec, fi, part } if result == 0 => {
                let (frame, rect) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    (wm.find_frame_for_hwnd(call.control), wm.get_abs_rect_in_frame(call.control))
                };
                let p = Painter::new(self, frame, call.control);
                self.paint_container_item(&p, call.control, rect, rec, fi, part);
            }
            OwnerCallKind::ContainerDrawItem { .. } => {}
            OwnerCallKind::ContainerBackground => self.container_background_done(call.control, result != 0),
            OwnerCallKind::CircSliderBackground => self.circslider_background_answered(call.control, result),
            OwnerCallKind::DropHelp { block, .. } => self.drop_help_default(block[0]),
            OwnerCallKind::UserButton | OwnerCallKind::DrawMenuItem { .. } | OwnerCallKind::MeasureMenuItem { .. }
            | OwnerCallKind::MenuInit { .. } | OwnerCallKind::MenuSelect { .. } | OwnerCallKind::MenuEnd { .. }
            | OwnerCallKind::NextMenu { .. } | OwnerCallKind::ShowPopup | OwnerCallKind::RefreshPopup
            | OwnerCallKind::EraseBackground | OwnerCallKind::SyncPaint
            | OwnerCallKind::NotebookSelected { .. } | OwnerCallKind::NotebookDeleted { .. }
            | OwnerCallKind::NotebookPending { .. } | OwnerCallKind::NotebookTab { .. }
            | OwnerCallKind::ContainerNotify { .. } | OwnerCallKind::ContainerValue { .. }
            | OwnerCallKind::MleOverflow { .. } | OwnerCallKind::FontPreview
            | OwnerCallKind::InitDrag { .. } | OwnerCallKind::ContainerEdit { .. }
            | OwnerCallKind::FrameFormat { .. } | OwnerCallKind::ControlPointer { .. } | OwnerCallKind::DialogItem => {}
        }
    }
}

#[cfg(test)]
impl Loader {
    /// Make the queued owner calls as a guest owner answering `reply(msg)`
    /// would; returns each call made as (owner, msg, mp1, mp2).
    pub(crate) fn drain_owner_calls(&self, reply: impl Fn(u32) -> u32) -> Vec<(u32, u32, u32, u32)> {
        let mut made = Vec::new();
        loop {
            let call = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                match wm.owner_calls.pop_front() { Some(call) => call, None => break }
            };
            match self.owner_call_setup(&call) {
                OwnerSetup::Call { owner, msg, mp1, mp2, block, hps, .. } => {
                    made.push((owner, msg, mp1, mp2));
                    self.owner_call_finish(&call, hps, reply(msg), &block);
                }
                OwnerSetup::Skip => self.owner_call_finish(&call, 0, 0, &[]),
            }
        }
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fx {
        loader: Loader,
        hmq: u32,
        client: u32,
    }

    /// A frame with a client whose window procedure is at 0x5000.
    fn fixture() -> Fx {
        let loader = Loader::new_mock();
        let (hmq, client) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let frame = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            for (h, cx, cy) in [(frame, 400, 300), (client, 400, 280)] {
                let w = wm.get_window_mut(h).unwrap();
                w.cx = cx;
                w.cy = cy;
                w.visible = true;
            }
            wm.get_window_mut(client).unwrap().pfn_wp = 0x5000;
            (hmq, client)
        };
        Fx { loader, hmq, client }
    }

    impl Fx {
        fn control(&self, class: &str, style: u32, (x, y, cx, cy): (i32, i32, i32, i32), id: u32) -> u32 {
            let mut wm = self.loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window(class.into(), self.client, self.hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy, w.style, w.id, w.owner, w.visible) = (x, y, cx, cy, style, id, self.client, true);
            h
        }
        fn send(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
            match self.loader.dispatch_builtin_control(hwnd, msg, mp1, mp2) {
                crate::loader::ApiResult::Normal(v) => v,
                other => panic!("unexpected {other:?}"),
            }
        }
        fn insert(&self, list: u32, text: &str) {
            let addr = 0x0008_0000;
            self.loader.guest_write_bytes(addr, format!("{text}\0").as_bytes()).unwrap();
            self.send(list, LM_INSERTITEM, LIT_END, addr);
        }
        /// Run the waiting owner calls of the client's thread with `reply`
        /// standing in for the window procedure; returns what was sent.
        fn run(&self, reply: impl Fn(&OwnerSetup) -> (u32, Vec<u32>)) -> Vec<(u32, u32, u32, Vec<u32>)> {
            let mut sent = Vec::new();
            assert!(self.loader.shared.window_mgr.lock_or_recover().begin_owner_chain(self.hmq));
            loop {
                let call = self.loader.shared.window_mgr.lock_or_recover().next_owner_call(self.hmq);
                let Some(call) = call else { break };
                let setup = self.loader.owner_call_setup(&call);
                let (result, block) = reply(&setup);
                match &setup {
                    OwnerSetup::Call { owner, msg, mp1, mp2, block: b, hps, .. } => {
                        sent.push((*owner, *msg, *mp1, if b.is_empty() { vec![*mp2] } else { b.clone() }));
                        self.loader.owner_call_finish(&call, *hps, result, &block);
                    }
                    OwnerSetup::Skip => self.loader.owner_call_finish(&call, 0, 0, &[]),
                }
            }
            self.loader.shared.window_mgr.lock_or_recover().end_owner_chain(self.hmq);
            sent
        }
    }

    fn block_of(s: &OwnerSetup) -> Vec<u32> {
        match s { OwnerSetup::Call { block, .. } => block.clone(), OwnerSetup::Skip => Vec::new() }
    }

    /// A space for an owner call takes the device context with it that
    /// `GpiQueryDevice` gave (code review 2026-12-31: one stayed for each
    /// call).
    #[test]
    fn an_owners_space_leaves_no_device_context() {
        const QUERY_DEVICE: u32 = 444;
        let f = fixture();
        let button = f.control("#3", BS_USERBUTTON, (0, 0, 20, 10), 1);
        let left = || f.loader.shared.window_mgr.lock_or_recover().dcs.len();
        let before = left();
        let ended: [&dyn Fn(u32); 2] = [&|hps| f.loader.release_owner_ps(button, hps, None), &|hps| f.loader.menu_item_finish(button, (1, None), hps, 0, &[])];
        for end in ended {
            let hps = f.loader.owner_ps(button);
            assert_ne!(crate::loader::pm_region::testing::gpi(&f.loader, QUERY_DEVICE, &[hps]), 0);
            assert_eq!(left(), before + 1);
            end(hps);
            assert_eq!(left(), before);
        }
    }

    #[test]
    fn an_owner_item_carries_the_handle_at_the_programs_width() {
        let fx = fixture();
        let l = &fx.loader;
        let head = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
        assert_eq!(l.owner_item(head, 0xBEEF), [&head[..], &[0xBEEF]].concat());
        assert_eq!(owner_item_words(false) * 4, 48);
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(l.owner_item(head, 0x80_1234_5678), [&head[..], &[0x1234_5678, 0x80]].concat());
        assert_eq!(owner_item_words(true) * 4, 52);
        // An owner-drawn list's item: the handle the program set, whole.
        let list = fx.control("WC_LISTBOX", LS_OWNERDRAW, (10, 10, 120, 100), 7);
        fx.insert(list, "one");
        assert_eq!(l.with_builtin_message(list, LM_SETITEMHANDLE, 0, 0x80_0000_2000, |a, b| fx.send(list, LM_SETITEMHANDLE, a, b)), Some(1));
        let sent = fx.run(|s| match s {
            OwnerSetup::Call { msg: WM_MEASUREITEM, .. } => (24, Vec::new()),
            s => (1, block_of(s)),
        });
        let draw = sent.iter().find(|s| s.1 == WM_DRAWITEM).expect("drawn");
        assert_eq!(draw.3.len(), 13, "{:?}", draw.3);
        assert_eq!((draw.3[10], draw.3[11], draw.3[12]), (0, 0x2000, 0x80), "idItem, hItem's halves");
    }

    /// An owner-drawn menu item's `OWNERITEM.hItem` is the item's handle
    /// (`MM_SETITEMHANDLE`; it was 0), whole for a WE program (ADR-0214).
    #[test]
    fn an_owner_drawn_menu_items_owner_item_names_its_handle() {
        use crate::loader::MenuItem;
        let fx = fixture();
        let l = &fx.loader;
        let menu = fx.control("#Menu", 0, (0, 0, 100, 20), FID_MENU);
        let item = |handle: u64| MenuItem { id: 5, style: MIS_OWNERDRAW, attr: 0, text: String::new(), children: vec![],
                                           handle, measured: Some((30, 20)), ..Default::default() };
        let draw = OwnerCall { control: menu, kind: OwnerCallKind::DrawMenuItem { id: 5, hilite: None } };
        let block = |handle: u64| {
            l.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().menu_items = vec![item(handle)];
            match l.owner_call_setup(&draw) { OwnerSetup::Call { block, msg: WM_DRAWITEM, .. } => block, other => panic!("{other:?}") }
        };
        let b = block(0xBEEF);
        assert_eq!((b.len(), b[10], b[11]), (12, 5, 0xBEEF), "idItem, hItem");
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let b = block(0x80_0000_6000);
        assert_eq!((b.len(), b[10], b[11], b[12]), (13, 5, 0x6000, 0x80), "hItem's halves");
        // WM_MEASUREITEM names the same handle (code review 2026-12-21).
        let measure = OwnerCall { control: menu, kind: OwnerCallKind::MeasureMenuItem { id: 5 } };
        let b = match l.owner_call_setup(&measure) { OwnerSetup::Call { block, msg: WM_MEASUREITEM, .. } => block, other => panic!("{other:?}") };
        assert_eq!((b[10], b[11], b[12]), (5, 0x6000, 0x80));
    }

    #[test]
    fn inserting_into_an_owner_drawn_list_measures_then_draws_the_visible_items() {
        let fx = fixture();
        let list = fx.control("WC_LISTBOX", LS_OWNERDRAW, (10, 10, 120, 100), 7);
        fx.insert(list, "one");
        fx.insert(list, "two");
        fx.send(list, LM_SETITEMHANDLE, 1, 0xBEEF);
        let sent = fx.run(|s| match s {
            OwnerSetup::Call { msg: WM_MEASUREITEM, .. } => (24, Vec::new()),
            s => (1, block_of(s)),
        });
        assert_eq!(sent[0].1, WM_MEASUREITEM, "measured first");
        assert_eq!((sent[0].0, sent[0].2, sent[0].3[0]), (fx.client, 7, 0));
        let draws: Vec<_> = sent.iter().filter(|s| s.1 == WM_DRAWITEM).collect();
        assert_eq!(draws.len(), 2, "each visible item once, after the measure: {sent:?}");
        let b = &draws[1].3;
        assert_eq!(b[0], list);
        assert_eq!((b[10], b[11]), (1, 0xBEEF), "idItem, hItem");
        assert_eq!(b[9] - b[7], 24, "rclItem is one measured row high");
        assert_eq!(b[6], 1, "rclItem relative to the list box");
        assert_eq!(fx.loader.shared.window_mgr.lock_or_recover().get_window(list).unwrap().item_height, 24);
        // The presentation spaces and their canvases were freed.
        assert!(fx.loader.shared.window_mgr.lock_or_recover().ps_map.is_empty());
        assert!(fx.loader.shared.window_mgr.lock_or_recover().bitmaps.is_empty());
    }

    #[test]
    fn draw_item_reports_the_selection_and_false_draws_the_text() {
        let fx = fixture();
        let list = fx.control("WC_LISTBOX", LS_OWNERDRAW, (10, 10, 120, 100), 7);
        fx.insert(list, "alpha");
        fx.insert(list, "beta");
        fx.run(|s| (0, block_of(s)));
        fx.send(list, LM_SELECTITEM, 1, 1);
        let frame = fx.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(list);
        let surface = fx.loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
        surface.lock_or_recover().record = Some(Vec::new());
        let sent = fx.run(|s| (0, block_of(s)));
        let states: Vec<_> = sent.iter().filter(|s| s.1 == WM_DRAWITEM).map(|s| (s.3[10], s.3[2], s.3[4])).collect();
        assert_eq!(states, vec![(0, 0, 0), (1, 1, 0)]);
        // FALSE: the list box drew the items' text.
        let texts: Vec<String> = surface.lock_or_recover().record.iter().flatten().filter_map(|op| match op {
            DrawOp::Text { text, .. } => Some(text.clone()), _ => None,
        }).collect();
        assert_eq!(texts, vec!["alpha", "beta"]);
    }

    #[test]
    fn true_with_a_changed_state_inverts_the_item_and_equal_states_leave_it() {
        let fx = fixture();
        let list = fx.control("WC_LISTBOX", LS_OWNERDRAW, (10, 10, 120, 100), 7);
        fx.insert(list, "alpha");
        fx.send(list, LM_SELECTITEM, 0, 1);
        let frame = fx.loader.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(list);
        let surface = fx.loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
        let inverts = || surface.lock_or_recover().record.iter().flatten()
            .filter(|op| matches!(op, DrawOp::Box { mix: Mix::Invert, .. })).count();
        surface.lock_or_recover().record = Some(Vec::new());
        fx.run(|s| (1, block_of(s)));
        assert_eq!(inverts(), 1, "fsState TRUE, fsStateOld FALSE: inverted");
        fx.loader.repaint_control(list);
        surface.lock_or_recover().record = Some(Vec::new());
        fx.run(|s| {
            let mut b = block_of(s);
            if b.len() > 4 { b[2] = 0; b[4] = 0; }
            (1, b)
        });
        assert_eq!(inverts(), 0, "the owner drew the selection itself");
    }

    #[test]
    fn user_buttons_send_bn_paint_with_their_state_and_the_old_one() {
        let fx = fixture();
        let button = fx.control("WC_BUTTON", BS_USERBUTTON | BS_DEFAULT, (10, 10, 80, 30), 9);
        fx.loader.repaint_control(button);
        let sent = fx.run(|s| (0, block_of(s)));
        assert_eq!(sent.len(), 1);
        let (owner, msg, mp1, b) = &sent[0];
        assert_eq!((*owner, *msg, *mp1), (fx.client, WM_CONTROL, (BN_PAINT << 16) | 9));
        assert_eq!((b[0], b[2], b[3]), (button, BDS_DEFAULT, 0));
        fx.send(button, BM_SETHILITE, 1, 0);
        let sent = fx.run(|s| (0, block_of(s)));
        assert_eq!((sent[0].3[2], sent[0].3[3]), (BDS_DEFAULT | BDS_HILITED, BDS_DEFAULT));
        fx.send(button, BM_SETHILITE, 0, 0);
        fx.loader.win_enable_window(0, button, false);
        let sent = fx.run(|s| (0, block_of(s)));
        assert_eq!(sent.last().map(|s| s.3[2]), Some(BDS_DEFAULT | BDS_DISABLED));
    }

    #[test]
    fn calls_wait_for_the_owners_thread_and_one_chain_runs_at_a_time() {
        let fx = fixture();
        let button = fx.control("WC_BUTTON", BS_USERBUTTON, (10, 10, 80, 30), 9);
        fx.loader.repaint_control(button);
        let mut wm = fx.loader.shared.window_mgr.lock_or_recover();
        assert!(!wm.begin_owner_chain(fx.hmq + 1), "nothing for another queue");
        assert_eq!(wm.next_owner_call(fx.hmq + 1), None);
        assert!(wm.begin_owner_chain(fx.hmq));
        assert!(!wm.begin_owner_chain(fx.hmq), "already running");
        // Inside its calls only a page dialog's items are asked.
        let then = || OwnerThen::Return(0);
        assert!(wm.owner_chain(fx.hmq, then()).is_none());
        let page = wm.create_window("Own".into(), fx.client, fx.hmq);
        assert!(wm.queue_dialog_item(page) && !wm.queue_dialog_item(page));
        let nested = wm.owner_chain(fx.hmq, then()).expect("a chain for the item");
        assert_eq!(wm.next_call_of(&nested), Some(OwnerCall { control: page, kind: OwnerCallKind::DialogItem }));
        assert_eq!(wm.next_call_of(&nested), None, "the rest stays");
        wm.owner_chain_ended(&nested);
        assert!(!wm.begin_owner_chain(fx.hmq), "the outer chain still runs");
        wm.end_owner_chain(fx.hmq);
        // The same call is queued once; the queue is bounded.
        let call = OwnerCall { control: button, kind: OwnerCallKind::UserButton };
        assert!(!wm.queue_owner_call(call));
        // A notification is told each time.
        let told = OwnerCall { control: button, kind: OwnerCallKind::ContainerValue { code: 1, mp2: 2 } };
        let before = wm.owner_calls.len();
        assert!(wm.queue_owner_call(told) && wm.queue_owner_call(told));
        assert_eq!(wm.owner_calls.len(), before + 2);
        wm.queue_owner_draws(button, |k| matches!(k, OwnerCallKind::DrawListItem { .. }),
                             (0..MAX_OWNER_CALLS + 10).map(|index| OwnerCallKind::DrawListItem { index }));
        assert_eq!(wm.owner_calls.len(), MAX_OWNER_CALLS);
        assert!(!wm.queue_owner_call(told), "a full queue says so");
        // Drawn again: in place of what waited.
        wm.queue_owner_draws(button, |k| matches!(k, OwnerCallKind::DrawListItem { .. }), [OwnerCallKind::DrawListItem { index: 7 }]);
        assert_eq!(wm.owner_calls.len(), before + 3);
        // None for a window that ended while a handler worked on it.
        wm.destroy_window(page);
        let gone = OwnerCall { control: page, kind: OwnerCallKind::UserButton };
        assert!(!wm.queue_owner_call(gone) && !wm.queue_dialog_item(page) && wm.check_invariants().is_ok());
    }

    /// A bar whose owner leaves its items to the menu, and sends the menu
    /// messages of its own while it is asked: it is asked once for each, not
    /// for ever (code review 2027-01-02: `MM_QUERYITEM` did, and so did a
    /// check mark set to what it was). Two items may have one identity.
    #[test]
    fn an_owner_that_looks_at_its_item_is_asked_once() {
        let fx = fixture();
        let l = &fx.loader;
        let menu = fx.control("#Menu", 0, (0, 0, 200, 20), FID_MENU);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let own = |id| MenuItem { id, style: MIS_OWNERDRAW | MIS_TEXT, text: "x".into(), ..Default::default() };
            let frame = wm.get_window(fx.client).unwrap().parent;
            wm.get_window_mut(frame).unwrap().menu_hwnd = menu;
            let m = wm.get_window_mut(menu).unwrap();
            (m.menu_items, m.parent, m.owner) = (vec![own(5), own(6), own(6)], frame, frame);
            wm.ask_about_bar(menu, false);
        }
        const ITEM: u32 = 0x0008_0000;
        l.guest_write_bytes(ITEM + 0x100, b"x\0").unwrap();
        for result in [0, 1] {
            let draws = std::cell::Cell::new(0);
            let sent = fx.run(|s| {
                let OwnerSetup::Call { msg: WM_DRAWITEM, .. } = s else { return (20, vec![0; 12]) };
                draws.set(draws.get() + 1);
                assert!(draws.get() < 10, "it never ends");
                let b = block_of(s);
                let id = b[10];
                assert_eq!(fx.send(menu, MM_QUERYITEM, id, ITEM), 1);
                assert_eq!(fx.send(menu, MM_SETITEMATTR, id, u32::from(MIA_CHECKED)), 1);
                assert_eq!(fx.send(menu, MM_SETITEMHANDLE, id, 0), 1);
                assert_eq!(fx.send(menu, MM_SETITEMTEXT, id, ITEM + 0x100), 1);
                (result, b)
            });
            assert!(sent.iter().any(|s| s.1 == WM_DRAWITEM));
            assert!(draws.get() <= 3, "{} for three items", draws.get());
            // A change does ask, for that item.
            assert_eq!(fx.send(menu, MM_SETITEMATTR, 5, u32::from(MIA_CHECKED) | u32::from(MIA_CHECKED) << 16), 1);
            let waiting: Vec<_> = l.shared.window_mgr.lock_or_recover().owner_calls.iter().map(|c| c.kind).collect();
            assert_eq!(waiting, [OwnerCallKind::DrawMenuItem { id: 5, hilite: None }]);
        }
    }

    /// A pull-down the program shows as a pop-up menu itself: an item in it
    /// that changes is drawn anew, and lit where the pointer is.
    #[test]
    fn an_item_of_a_pull_down_shown_by_itself_is_drawn_anew() {
        let fx = fixture();
        let l = &fx.loader;
        let menu = fx.control("#Menu", 0, (0, 0, 200, 20), FID_MENU);
        let own = MenuItem { id: 11, style: MIS_OWNERDRAW, measured: Some((30, 20)), ..Default::default() };
        let sub = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(menu).unwrap().menu_items = vec![MenuItem { id: 10, style: MIS_SUBMENU, children: vec![own], ..Default::default() }];
            let sub = wm.pulldown_handle(menu, 10).unwrap();
            wm.popup_menu_selected(sub, Some(11));
            sub
        };
        assert_eq!(fx.send(sub, MM_SETITEMATTR, 11, u32::from(MIA_CHECKED) | u32::from(MIA_CHECKED) << 16), 1);
        let wm = l.shared.window_mgr.lock_or_recover();
        let call = OwnerCall { control: sub, kind: OwnerCallKind::DrawMenuItem { id: 11, hilite: None } };
        assert!(wm.owner_calls.contains(&call), "{:?}", wm.owner_calls);
        assert!(wm.menu_item_is_lit(sub, 11));
    }

    /// Who shows an item's highlight: the menu by inverting it while the
    /// owner leaves the two attribute fields apart, else the owner. An item
    /// that is lit when it is drawn anew is asked for lit.
    #[test]
    fn what_the_owner_leaves_of_an_items_state_the_menu_shows() {
        use crate::loader::pm_menubar::{OPEN_ITEM_KEY, HOVER_ROW_KEY};
        let fx = fixture();
        let l = &fx.loader;
        let menu = fx.control("#Menu", 0, (0, 0, 100, 20), FID_MENU);
        let own = MenuItem { id: 11, style: MIS_OWNERDRAW, attr: MIA_CHECKED, measured: Some((30, 20)), ..Default::default() };
        l.shared.window_mgr.lock_or_recover().get_window_mut(menu).unwrap().menu_items =
            vec![MenuItem { id: 10, style: MIS_SUBMENU, children: vec![own], ..Default::default() }];
        // Draw it; `leaves` says what the owner makes of (new, old).
        let draw = |hilite, leaves: &dyn Fn(u16, u16) -> (u16, u16)| {
            let call = OwnerCall { control: menu, kind: OwnerCallKind::DrawMenuItem { id: 11, hilite } };
            let OwnerSetup::Call { mut block, hps, .. } = l.owner_call_setup(&call) else { panic!() };
            let asked = (block[OWNERITEM_ATTR] as u16, block[OWNERITEM_ATTR_OLD] as u16);
            let (now, old) = leaves(asked.0, asked.1);
            (block[OWNERITEM_ATTR], block[OWNERITEM_ATTR_OLD]) = (now.into(), old.into());
            l.owner_call_finish(&call, hps, 1, &block);
            let wm = l.shared.window_mgr.lock_or_recover();
            (asked, wm.get_window(menu).unwrap().menu_items[0].children[0].picture.as_ref().unwrap().shows)
        };
        let (lit, check) = (MIA_HILITED, MIA_CHECKED);
        fn untouched(now: u16, old: u16) -> (u16, u16) { (now, old) }
        assert_eq!(draw(None, &untouched), ((check, check), lit | check), "the menu shows both");
        assert_eq!(draw(Some(true), &untouched), ((check | lit, check), lit | check));
        assert_eq!(draw(Some(true), &|n, _| (n, n)), ((check | lit, check), check), "made equal: the highlight is drawn");
        assert_eq!(draw(None, &untouched), ((check, check), check), "and that is remembered");
        assert_eq!(draw(Some(false), &|_, _| (0, 0)), ((check, check | lit), 0));
        // The pointer is at it.
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let state = &mut wm.get_window_mut(menu).unwrap().control_state;
            state.insert(OPEN_ITEM_KEY, 1);
            state.insert(HOVER_ROW_KEY, 1);
        }
        assert_eq!(draw(None, &|n, _| (n, n)), ((check | lit, check), check), "asked for as lit");
        assert_eq!(draw(None, &untouched), ((check | lit, check), lit | check));
        // While the owner has still to hear of it, it is asked once.
        l.shared.window_mgr.lock_or_recover().queue_owner_call(OwnerCall { control: menu, kind: OwnerCallKind::DrawMenuItem { id: 11, hilite: Some(true) } });
        assert_eq!(draw(None, &untouched).0, (check, check));
    }

    /// A bitmap the owner changes as its menu opens (`WM_INITMENU`) shows
    /// so.
    #[test]
    fn a_menus_bitmaps_are_taken_again_as_it_opens() {
        let fx = fixture();
        let l = &fx.loader;
        let menu = fx.control("#Menu", 0, (0, 0, 100, 20), FID_MENU);
        let hbm = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hbm = wm.create_bitmap(Surface::new(4, 4), 24, 1);
            let shows = MenuItem { id: 11, style: MIS_BITMAP, handle: hbm.into(), ..Default::default() };
            wm.get_window_mut(menu).unwrap().menu_items = vec![MenuItem { id: 10, style: MIS_SUBMENU, children: vec![shows], ..Default::default() }];
            wm.take_menu_pictures(menu);
            hbm
        };
        let pel = || l.shared.window_mgr.lock_or_recover().get_window(menu).unwrap().menu_items[0].children[0].picture.as_ref().map(|p| p.pels[0]);
        let before = pel();
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.bitmaps[&hbm].surface.lock_or_recover().draw(DrawOp::Box { x1: 0, y1: 0, x2: 3, y2: 3, color: 0x12_3456, fill: true, mix: Mix::Overpaint });
        }
        l.owner_call_finish(&OwnerCall { control: menu, kind: OwnerCallKind::MenuInit { id: 10 } }, 0, 0, &[]);
        assert_eq!((before.is_some_and(|p| p != 0x12_3456), pel()), (true, Some(0x12_3456)));
        l.shared.window_mgr.lock_or_recover().delete_bitmap(hbm);
        l.owner_call_finish(&OwnerCall { control: menu, kind: OwnerCallKind::MenuInit { id: 10 } }, 0, 0, &[]);
        assert_eq!(pel(), None, "gone with its bitmap");
    }

    #[test]
    fn owner_drawn_menu_items_are_drawn_into_a_picture_of_the_item() {
        let fx = fixture();
        let (frame, menu) = {
            let mut wm = fx.loader.shared.window_mgr.lock_or_recover();
            let frame = wm.get_window(fx.client).unwrap().parent;
            let menu = wm.create_window("#Menu".into(), frame, 0);
            let item = |id, style| MenuItem { id, style, attr: 0, text: "x".into(), children: vec![], ..Default::default() };
            let mut file = item(10, MIS_SUBMENU);
            file.children = vec![item(11, MIS_OWNERDRAW), item(12, 0)];
            let m = wm.get_window_mut(menu).unwrap();
            (m.menu_items, m.owner, m.id) = (vec![file], frame, FID_MENU);
            (m.cx, m.cy) = (400, menu_bar_height() as i32);
            (frame, menu)
        };
        let _ = frame;
        // Open the pull-down: only the owner-drawn item is queued.
        fx.send(menu, WM_BUTTON1DOWN, (MENU_BAR_ITEM_INSET as u32 + 2) | (2 << 16), 0);
        let sent = fx.run(|s| match s {
            // WM_INITMENU before the pull-down drops: nothing to draw.
            OwnerSetup::Call { msg, .. } if *msg != WM_DRAWITEM => (0, Vec::new()),
            OwnerSetup::Call { hps, .. } => {
                // The owner fills the item black through its PS.
                let target = fx.loader.shared.window_mgr.lock_or_recover().ps_draw_target(*hps).unwrap();
                fx.loader.draw_to(target, DrawOp::Box { x1: 0, y1: 0, x2: 4000, y2: 4000, color: 0,
                                                        fill: true, mix: Mix::Overpaint });
                (1, block_of(s))
            }
            OwnerSetup::Skip => (0, Vec::new()),
        });
        // WM_INITMENU for the bar and for File come first (pm_menubar.rs).
        assert_eq!(sent.iter().map(|s| (s.1, s.2)).collect::<Vec<_>>()[..2], [(WM_INITMENU, FID_MENU), (WM_INITMENU, 10)]);
        let sent: Vec<_> = sent.into_iter().filter(|s| s.1 == WM_DRAWITEM).collect();
        assert_eq!(sent.len(), 1, "{sent:?}");
        let (owner, msg, mp1, b) = &sent[0];
        assert_eq!((*owner, *msg, *mp1), (fx.client, WM_DRAWITEM, FID_MENU));
        assert_eq!((b[0], b[8], b[9], b[10]), (menu, (MENU_DROPDOWN_W - 2) as u32, MENU_DROPDOWN_ITEM_H as u32, 11));
        let wm = fx.loader.shared.window_mgr.lock_or_recover();
        let items = &wm.get_window(menu).unwrap().menu_items[0].children;
        let image = &items[0].picture.as_ref().expect("the owner's picture").pels;
        assert_eq!(image.len(), ((MENU_DROPDOWN_W - 2) * MENU_DROPDOWN_ITEM_H) as usize);
        assert!(image.iter().all(|&p| p == 0));
        assert!(items[1].picture.is_none());
        assert!(wm.bitmaps.is_empty() && wm.ps_map.is_empty(), "bitmap and PS freed");
    }

    #[test]
    fn the_owner_draws_in_control_coordinates_and_only_its_item_reaches_the_control() {
        let fx = fixture();
        let list = fx.control("WC_LISTBOX", LS_OWNERDRAW, (10, 10, 120, 100), 7);
        fx.insert(list, "one");
        fx.insert(list, "two");
        const PAINT: u32 = 0x00_12_34_56;
        fx.run(|s| match s {
            OwnerSetup::Call { msg: WM_DRAWITEM, hps, .. } => {
                // The owner paints far beyond its item.
                let target = fx.loader.shared.window_mgr.lock_or_recover().ps_draw_target(*hps).unwrap();
                fx.loader.draw_to(target, DrawOp::Box { x1: 0, y1: 0, x2: 500, y2: 500, color: PAINT,
                                                        fill: true, mix: Mix::Overpaint });
                (1, block_of(s))
            }
            s => (0, block_of(s)),
        });
        let (frame, (ax, ay, _, _)) = {
            let wm = fx.loader.shared.window_mgr.lock_or_recover();
            (wm.find_frame_for_hwnd(list), wm.get_abs_rect_in_frame(list))
        };
        let surface = fx.loader.shared.window_mgr.lock_or_recover().frame_surface(frame).unwrap();
        let s = surface.lock_or_recover();
        let (l, b, r, t) = fx.loader.list_item_rect(list, 0).unwrap();
        assert_eq!(s.pel(ax + l, ay + b), Some(PAINT), "the item");
        assert_eq!(s.pel(ax + r - 1, ay + t - 1), Some(PAINT));
        assert_ne!(s.pel(ax, ay), Some(PAINT), "the list's border is not the item");
        assert_ne!(s.pel(ax - 1, ay + b), Some(PAINT), "nothing outside the list box");
    }

    #[test]
    fn a_built_in_owner_gets_no_call_and_the_default_drawing_happens() {
        let fx = fixture();
        let list = fx.control("WC_LISTBOX", LS_OWNERDRAW, (10, 10, 120, 100), 7);
        fx.loader.shared.window_mgr.lock_or_recover().get_window_mut(fx.client).unwrap().pfn_wp = 0;
        fx.insert(list, "alpha");
        let sent = fx.run(|s| (0, block_of(s)));
        assert!(sent.is_empty());
    }

    #[test]
    fn owner_drawn_menu_items_are_measured_before_they_are_drawn() {
        let fx = fixture();
        let menu = {
            let mut wm = fx.loader.shared.window_mgr.lock_or_recover();
            let frame = wm.get_window(fx.client).unwrap().parent;
            let menu = wm.create_window("#Menu".into(), frame, 0);
            let item = |id, style| MenuItem { id, style, attr: 0, text: "x".into(), children: vec![], ..Default::default() };
            let mut file = item(10, MIS_SUBMENU);
            file.children = vec![item(11, MIS_OWNERDRAW), item(12, 0)];
            let m = wm.get_window_mut(menu).unwrap();
            (m.menu_items, m.owner, m.id) = (vec![file], frame, FID_MENU);
            (m.cx, m.cy) = (400, menu_bar_height() as i32);
            menu
        };
        fx.send(menu, WM_BUTTON1DOWN, (MENU_BAR_ITEM_INSET as u32 + 2) | (2 << 16), 0);
        // The owner asks for 30-pel rows and draws the item.
        let made = fx.loader.drain_owner_calls(|msg| match msg { WM_MEASUREITEM => 30, WM_DRAWITEM => 1, _ => 0 });
        let order: Vec<u32> = made.iter().map(|m| m.1).filter(|&m| m == WM_MEASUREITEM || m == WM_DRAWITEM).collect();
        assert_eq!(order, vec![WM_MEASUREITEM, WM_DRAWITEM], "measured first");
        let wm = fx.loader.shared.window_mgr.lock_or_recover();
        let file = &wm.get_window(menu).unwrap().menu_items[0];
        let rows = super::super::menu_layout::pulldown_layout(file, crate::gui::font::FontSpec::system()).items;
        assert_eq!(rows.iter().map(|r| r.height()).collect::<Vec<_>>(), [30, 30], "every row of the pull-down is 30 pels");
        let image = &file.children[0].picture.as_ref().expect("drawn").pels;
        assert_eq!(image.len(), ((MENU_DROPDOWN_W - 2) * 30) as usize, "a picture of the measured row");
        drop(wm);
        // Measured once: dropping it again draws without measuring.
        fx.send(menu, WM_BUTTON1DOWN, (MENU_BAR_ITEM_INSET as u32 + 2) | (2 << 16), 0);
        fx.send(menu, WM_BUTTON1DOWN, (MENU_BAR_ITEM_INSET as u32 + 2) | (2 << 16), 0);
        let made = fx.loader.drain_owner_calls(|_| 1);
        assert!(!made.iter().any(|m| m.1 == WM_MEASUREITEM));
    }
}
