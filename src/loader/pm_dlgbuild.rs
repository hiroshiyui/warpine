// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Making dialogs from their templates: `WinDlgBox`, `WinLoadDlg`,
//! `WinCreateDlg`, a notebook's page dialogs and Warpine's own.
//!
//! The items are made one after the other, and one of the program's own
//! classes gets its `WM_CREATE` as it is made, before the next one exists
//! (round fifty-one; all were made first, so an item's `WM_CREATE` saw the
//! later ones). That is a call into the program, so the dialog is a
//! [`DialogBuild`] meanwhile: [`Loader::next_dialog_step`] makes items until
//! one is to be asked, and goes on once it answered. TRUE leaves the item
//! out of the dialog with its children, which are then not made (Warpine's
//! reading of `WinCreateWindow`'s veto for a template's item).
//!
//! * `WinDlgBox` and its kin ([`Loader::start_dialog`]) ask in a call chain,
//!   then send `WM_INITDLG` before they return.
//! * A notebook's page ([`Loader::load_dialog`]) is loaded in the middle of
//!   the notebook's own work, on the host: its items are asked by owner
//!   calls (`OwnerCallKind::DialogItem`, `pm_owner.rs`), made before the API
//!   returns; its `WM_INITDLG` is queued behind them.
//! * Warpine's own dialogs ([`Loader::create_dialog`]) have no item to ask.

#![forbid(unsafe_code)]

use std::sync::Arc;

use log::{debug, warn};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_dialog::DlgTemplate;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::pm_owner::OwnerSetup;
use super::pm_structs::CreateStruct;
use super::res_templates::DlgItem;
use super::pm_types::{OS2Message, WindowManager};
use super::{ApiResult, Loader};
use crate::lx::header::RT_DIALOG;

/// A dialog item of the program's own class and the `WM_CREATE` it is to
/// get.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogCreate {
    pub hwnd: u32,
    pub wnd_proc: u32,
    pub create: CreateStruct,
}

/// Where the program has the template: its address, the bytes read, and
/// the address whole when it lies in a WE program's reservation area
/// (`base` its stand-in).
#[derive(Debug, Clone, Copy)]
struct Place {
    base: u32,
    size: usize,
    far: Option<u64>,
}

/// A dialog being made (`WindowManager::dialog_builds`, by its window).
#[derive(Debug)]
pub struct DialogBuild {
    items: Arc<[DlgItem]>,
    frame_flags: u32,
    /// Which item the template gives the focus.
    focus: Option<usize>,
    at: Option<Place>,
    hmq: u32,
    embedded: bool,
    /// The windows of the items made so far, 0 for one left out.
    controls: Vec<u32>,
    /// The item asked `WM_CREATE` now.
    asked: Option<DialogCreate>,
    /// A notebook's page: its creation parameters.
    page: Option<u64>,
}

/// What a dialog being made needs next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogStep {
    /// Send this item its `WM_CREATE`.
    Ask(DialogCreate),
    /// All is made: the control given the focus (0: none).
    Done { focus: u32 },
    /// The dialog was destroyed meanwhile.
    Gone,
}

impl WindowManager {
    /// Make the next items of dialog `dialog`, up to one to be asked
    /// `WM_CREATE` or the end. `codepage` reads a menu's template.
    fn make_dialog_items(&mut self, dialog: u32, codepage: u32) -> DialogStep {
        let Some(mut build) = self.dialog_builds.remove(&dialog) else { return DialogStep::Gone };
        if !self.is_window(dialog) { return DialogStep::Gone; }
        let items = Arc::clone(&build.items);
        for item in items.iter().skip(build.controls.len()) {
            let parent = item.parent.map_or(dialog, |i| build.controls[i]);
            // Its parent refused its WM_CREATE, or was destroyed since.
            if !self.is_window(parent) { build.controls.push(0); continue; }
            let (hwnd, ask) = self.make_dialog_item(dialog, parent, item, &build, codepage);
            build.controls.push(hwnd);
            if let Some(create) = ask {
                build.asked = Some(create);
                self.dialog_builds.insert(dialog, build);
                return DialogStep::Ask(create);
            }
        }
        DialogStep::Done { focus: self.finish_dialog_windows(dialog, &build) }
    }

    /// Make item `item` of dialog `dialog`, a child of `parent`: its window,
    /// and its `WM_CREATE` when it is of the program's own class.
    fn make_dialog_item(&mut self, dialog: u32, parent: u32, item: &DlgItem, build: &DialogBuild,
                        codepage: u32) -> (u32, Option<DialogCreate>) {
        use super::res_templates::ItemOffsets;
        use super::constants::{dlg_units_to_px_x as px_x, dlg_units_to_px_y as px_y};
        let mut create_call = None;
        // A WC_MENU item is a menu, from the template in its
        // control data, as WinCreateWindow makes one.
        let is_menu = item.class_name == "WC_MENU";
        let class = if is_menu { "#Menu".to_string() } else { item.class_name.clone() };
        let ch = self.create_window(class, parent, build.hmq);
        if let Some(cwin) = self.get_window_mut(ch) {
            if is_menu {
                cwin.menu_items = super::res_templates::parse_menu_template(
                    &item.ctl_data, codepage, &super::codepage::cp_decode);
            }
            cwin.text = item.text.clone();
            cwin.x = px_x(item.x);
            cwin.y = px_y(item.y);
            cwin.cx = px_x(item.cx);
            cwin.cy = px_y(item.cy);
            cwin.id = item.id as u32;
            cwin.style = item.style;
            cwin.visible = item.style & WS_VISIBLE != 0;
            // Controls notify the dialog.
            cwin.owner = dialog;
            for (id, v) in &item.pres_params { cwin.pres_params.set(*id, v); }
        }
        // The parts of a combination box / spin button, the state
        // of a slider / value set (from the item's control data).
        self.build_combo_or_spin(ch);
        self.build_slider_or_valueset(ch, &item.ctl_data);
        self.build_picture_button(ch, &item.ctl_data);
        self.build_notebook(ch);
        self.build_container(ch);
        // An item of the program's own class: WM_CREATE before the
        // dialog's WM_INITDLG, with pointers into the template
        // where its parts lie inside what was read (round twelve
        // P1; the hwndInsertBehind is Warpine's choice).
        if let Some(Place { base, size, far }) = build.at && let Some(w) = self.get_window(ch).filter(|w| w.pfn_wp != 0) {
            let o = &item.offsets;
            // A template in the reservation area: its parts'
            // addresses whole, as no word holds them.
            let ptr = |off: u16, len: usize| if far.is_some() { 0 } else {
                ItemOffsets::inside(off, len, size).and_then(|off| base.checked_add(u32::from(off))).unwrap_or(0)
            };
            let wide = |off: u16, len: usize| far.and_then(|va| va.checked_add(u64::from(ItemOffsets::inside(off, len, size)?)))
                .unwrap_or(0);
            let create = super::pm_structs::CreateStruct {
                pres_params: ptr(o.pres_params, 4), ctl_data: ptr(o.ctl_data, 2), id: w.id, insert_behind: HWND_TOP,
                owner: w.owner, cy: w.cy, cx: w.cx, y: w.y, x: w.x, style: w.style, text: ptr(o.text, 1),
                class: if o.class_is_atom { 0xFFFF_0000 | u32::from(o.class) } else { ptr(o.class, 1) },
                pres_params_wide: wide(o.pres_params, 4), ctl_data_wide: wide(o.ctl_data, 2), text_wide: wide(o.text, 1),
                class_wide: if o.class_is_atom { 0 } else { wide(o.class, 1) },
                parent,
            };
            create_call = Some(DialogCreate { hwnd: ch, wnd_proc: w.pfn_wp, create });
        }
        (ch, create_call)
    }

    /// The dialog's items are made: its title controls, then its place at
    /// the top, the activation and the focus. The control given the focus.
    fn finish_dialog_windows(&mut self, dialog: u32, build: &DialogBuild) -> u32 {
        if build.embedded {
            // Part of the window it lies in: no Z-order place, activation
            // or focus of its own.
            if self.get_window(dialog).is_some_and(|w| w.visible) { self.invalidate_window_only(dialog); }
            return 0;
        }
        // The title bar, system menu and min / max controls the template's
        // flags ask for (ADR-0142), after the items.
        Loader::add_frame_title_controls(self, dialog, build.frame_flags, build.hmq);
        self.z_push_top(dialog);
        // A new dialog is the active window; z_remove hands activation back
        // to the window underneath when it is dismissed.
        self.focused_hwnd = dialog;
        let preferred = build.focus.map(|i| build.controls[i]).filter(|&h| self.is_window(h));
        // An item that took the focus in its WM_CREATE keeps it.
        let taken = Some(self.focus_hwnd).filter(|&h| h != dialog && self.is_same_or_descendant(h, dialog) && self.can_take_focus(h));
        let focus = taken.or_else(|| self.initial_dialog_focus(dialog, preferred)).unwrap_or(0);
        self.focus_new_dialog(focus);
        // The compositor reads position and size from the window; the
        // surface is allocated on the first draw (sized from cx × cy).
        focus
    }
}

impl Loader {
    /// A notebook page's dialog: create dialog `id_dlg` (RT_DIALOG) of
    /// module `hmod`, its items of the program's own classes asked
    /// `WM_CREATE` by owner calls, and queue WM_INITDLG (mp1 = the control
    /// given the focus, mp2 = `p_create_params`) and WM_PAINT for it.
    /// The dialog's window, 0 without a usable template.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn load_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                   hmod: u32, id_dlg: u32, p_create_params: u64) -> u32 {
        let (hwnd_dlg, _) = self.make_dialog(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, hmod, id_dlg);
        self.load_page_dialog(hwnd_dlg, p_create_params);
        hwnd_dlg
    }

    /// [`Self::load_dialog`] from the `DLGTEMPLATE` at `addr` in guest
    /// memory (its first USHORT is its size, read up to `MAX_DLG_TEMPLATE`
    /// bytes).
    pub(super) fn load_dialog_template(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                                       addr: u32, p_create_params: u64) -> u32 {
        let (hwnd_dlg, _) = self.make_dialog_template(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, addr);
        self.load_page_dialog(hwnd_dlg, p_create_params);
        hwnd_dlg
    }

    fn load_page_dialog(&self, hwnd_dlg: u32, params: u64) {
        match self.shared.window_mgr.lock_or_recover().dialog_builds.get_mut(&hwnd_dlg) {
            Some(build) => build.page = Some(params),
            None => return,
        }
        self.page_step(hwnd_dlg);
    }

    /// Go on with page dialog `dialog`: an owner call for the next item to
    /// be asked, WM_INITDLG queued when there is none left.
    fn page_step(&self, dialog: u32) {
        let (hmq, params) = match self.shared.window_mgr.lock_or_recover().dialog_builds.get(&dialog) {
            Some(build) => (build.hmq, build.page.unwrap_or(0)),
            None => return,
        };
        loop {
            match self.next_dialog_step(dialog) {
                DialogStep::Ask(_) => {
                    if self.shared.window_mgr.lock_or_recover().queue_dialog_item(dialog) { return; }
                    warn!("notebook page {dialog:#x}: too many calls wait, an item gets no WM_CREATE");
                    self.dialog_item_answered(dialog, 0);
                }
                DialogStep::Done { focus } => return self.queue_dialog_start(dialog, hmq, focus, params),
                DialogStep::Gone => return,
            }
        }
    }

    /// The owner call of page dialog `dialog`: WM_CREATE to its item.
    pub(super) fn dialog_item_setup(&self, dialog: u32) -> OwnerSetup {
        let asked = self.shared.window_mgr.lock_or_recover().dialog_builds.get(&dialog).and_then(|b| b.asked);
        match asked.filter(|c| self.shared.window_mgr.lock_or_recover().is_window(c.hwnd)) {
            Some(c) => OwnerSetup::Call { wnd_proc: c.wnd_proc, owner: c.hwnd, msg: WM_CREATE, mp1: c.create.ctl_data, mp2: 0,
                                          block: self.create_words(&c.create), hps: 0 },
            None => OwnerSetup::Skip,
        }
    }

    /// mp1 of [`Self::dialog_item_setup`]'s call as a WE program's
    /// procedure gets it: its control data's own address.
    pub(super) fn dialog_item_ctl_data(&self, dialog: u32) -> u64 {
        let asked = self.shared.window_mgr.lock_or_recover().dialog_builds.get(&dialog).and_then(|b| b.asked);
        asked.map_or(0, |c| if c.create.ctl_data_wide != 0 { c.create.ctl_data_wide } else { self.we_raise(c.create.ctl_data) })
    }

    /// The item of page dialog `dialog` answered (the owner call's end).
    pub(super) fn page_item_answered(&self, dialog: u32, answer: u32) {
        self.dialog_item_answered(dialog, answer);
        self.page_step(dialog);
    }

    /// A `CREATESTRUCT` at the program's width.
    fn create_words(&self, create: &CreateStruct) -> Vec<u32> {
        if self.is_we() { create.words_we(|v| self.we_raise(v)) } else { create.words32().to_vec() }
    }

    /// Create dialog `id_dlg` (RT_DIALOG) of module `hmod`, its first
    /// items not made yet ([`DialogBuild`]): `(hwnd_dlg, hmq)`, a window of 0 when the parent or owner is gone.
    pub(super) fn make_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                   hmod: u32, id_dlg: u32) -> (u32, u32) {
        debug!("  [VCPU {}] load dialog: parent={} owner={} idDlg={} pfnDlgProc=0x{:08X}",
               vcpu_id, hwnd_parent, hwnd_owner, id_dlg, pfn_dlg_proc);
        // A parent or owner that is no window: no dialog (PMERR_INVALID_HWND;
        // it was made under it, a child its parent never listed, round
        // three's PMWIN table).
        // check only: keeps the error order; both are checked again under
        // the lock the dialog is made under (begin_dialog).
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) {
            return (0, 0);
        }
        let codepage = self.thread_codepage(vcpu_id);
        let res = self.shared.resource_mgr.lock_or_recover().find(hmod, RT_DIALOG, id_dlg as u16);
        let read = res
            .and_then(|(addr, size)| self.guest_read_bytes(addr, (size as usize).min(MAX_DLG_TEMPLATE)).map(|d| (addr, d)));
        let at = read.as_ref().map(|(addr, data)| (*addr, data.len()));
        // No dialog without its template: an empty window, which WinDlgBox
        // would wait for with its owner disabled, helps nobody.
        let Some(template) = read.and_then(|(_, data)| super::pm_dialog::parse_dlg_template(&data, codepage)) else {
            warn!("  [VCPU {}] dialog {}: no usable RT_DIALOG resource", vcpu_id, id_dlg);
            self.pm_error(vcpu_id, PMERR_RESOURCE_NOT_FOUND);
            return (0, 0);
        };
        let (hwnd_dlg, hmq) = self.begin_dialog(
            vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, Some(template), at);
        // Its statics' pictures come from the same module (round seven P5).
        if let Some(w) = self.shared.window_mgr.lock_or_recover().get_window_mut(hwnd_dlg) {
            w.resource_module = hmod;
        }
        (hwnd_dlg, hmq)
    }

    /// [`Self::make_dialog`] from the `DLGTEMPLATE` at `addr`.
    pub(super) fn make_dialog_template(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                                       addr: u32) -> (u32, u32) {
        // As make_dialog: no dialog under a parent or owner that is gone.
        // check only: keeps the error order; both are checked again under
        // the lock the dialog is made under (begin_dialog).
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) {
            return (0, 0);
        }
        let codepage = self.thread_codepage(vcpu_id);
        // Where the program has it: `addr` may stand in for a template in
        // the reservation area (a notebook page's, round thirty-four).
        let place = self.alias_ptr(addr);
        let read = self.read_at::<u16>(place)
            .and_then(|cb| self.read_bytes_at(place, (cb as usize).min(MAX_DLG_TEMPLATE)));
        let at = read.as_ref().map(|data| (addr, data.len()));
        let Some(template) = read.and_then(|data| super::pm_dialog::parse_dlg_template(&data, codepage)) else {
            warn!("  [VCPU {}] dialog template at 0x{:08X} not usable", vcpu_id, addr);
            self.pm_error(vcpu_id, PMERR_INVALID_PARAMETERS);
            return (0, 0);
        };
        self.begin_dialog(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, Some(template), at)
    }

    /// `WinDlgBox` / `WinLoadDlg` / `WinCreateDlg`: send the new dialog
    /// WM_INITDLG (mp1 = the control given the focus, mp2 =
    /// `p_create_params`) through its procedure before the call returns,
    /// as the PM Reference has it sent while the dialog is made (round
    /// eight R3; it was queued, so a modeless dialog destroyed at once
    /// never saw it), after its template's items of the program's classes
    /// got WM_CREATE, each as it was made
    /// ([`ChainThen::DialogItemCreated`]). Then
    /// [`ChainThen::DialogStarted`]: WM_PAINT, the focus notification, and
    /// the modal loop (`modal`) or the handle. `made` is
    /// [`Self::make_dialog`]'s.
    pub(super) fn start_dialog(&self, vcpu_id: u32, made: (u32, u32), pfn_dlg_proc: u32,
                               p_create_params: u64, modal: bool) -> ApiResult {
        match self.dialog_chain(vcpu_id, made, pfn_dlg_proc, p_create_params, modal) {
            Some(chain) => self.start_chain(chain),
            None => ApiResult::Normal(if modal { DID_ERROR } else { 0 }),
        }
    }

    /// The next chain of dialog `made.0`: WM_CREATE to its next item of the
    /// program's own class, or WM_INITDLG; `None` when it is gone.
    fn dialog_chain(&self, tid: u32, made: (u32, u32), dlg_proc: u32, params: u64, modal: bool) -> Option<CallChain> {
        let (hwnd_dlg, hmq) = made;
        match self.next_dialog_step(hwnd_dlg) {
            DialogStep::Ask(c) => Some(self.dialog_item_chain(tid, &c, ChainThen::DialogItemCreated { hwnd_dlg, hmq, dlg_proc, modal, params })),
            DialogStep::Done { focus } => Some(self.dialog_init_chain(tid, (hwnd_dlg, hmq, focus), dlg_proc, params, modal)),
            DialogStep::Gone => None,
        }
    }

    /// The chain sending an item WM_CREATE: its control data in mp1, the
    /// CREATESTRUCT in mp2 (round twelve P1; a WE program's at 64 bits,
    /// round thirteen W3).
    fn dialog_item_chain(&self, tid: u32, c: &DialogCreate, then: ChainThen) -> CallChain {
        let mut step = CallStep::send_block(c.wnd_proc, c.hwnd, WM_CREATE, c.create.ctl_data, self.create_words(&c.create));
        // Control data in a template in the reservation area: mp1 whole.
        if c.create.ctl_data_wide != 0 && let CallStep::Guest { whole, .. } = &mut step {
            *whole = vec![(2, c.create.ctl_data_wide)];
        }
        CallChain::new(tid, vec![step], false, then).positional()
    }

    /// An item of dialog `made.0` answered WM_CREATE with `answer`
    /// ([`ChainThen::DialogItemCreated`]): on with the dialog. One a
    /// procedure destroyed gets no WM_INITDLG, as [`Self::dialog_started`]
    /// ends one destroyed by it.
    pub(super) fn dialog_item_created(&self, tid: u32, made: (u32, u32), dlg_proc: u32, params: u64, modal: bool, answer: u32) -> ChainEnd {
        self.dialog_item_answered(made.0, answer);
        match self.dialog_chain(tid, made, dlg_proc, params, modal) {
            Some(next) => ChainEnd::Next(Box::new(next)),
            None => ChainEnd::Return(if modal { DID_ERROR } else { made.0 }),
        }
    }

    /// Make dialog `dialog`'s next items. At the end the user's kept
    /// background choices (ADR-0208) are given to the dialog and its
    /// controls after their own.
    fn next_dialog_step(&self, dialog: u32) -> DialogStep {
        let codepage = self.process_codepage();
        let step = self.shared.window_mgr.lock_or_recover().make_dialog_items(dialog, codepage);
        if matches!(step, DialogStep::Done { .. }) { self.apply_user_presparams_on_create(dialog); }
        step
    }

    /// The item dialog `dialog` asks answered: TRUE discards it with its
    /// children, no more calls into them.
    fn dialog_item_answered(&self, dialog: u32, answer: u32) {
        let item = self.shared.window_mgr.lock_or_recover().dialog_builds.get_mut(&dialog).and_then(|b| b.asked.take());
        if answer != 0 && let Some(c) = item {
            warn!("dialog {dialog:#x}: item {:#x} answered WM_CREATE TRUE, left out of the dialog", c.hwnd);
            self.discard_created_window(c.hwnd);
        }
    }

    /// The chain sending dialog `hwnd_dlg` WM_INITDLG ([`Self::start_dialog`]).
    fn dialog_init_chain(&self, vcpu_id: u32, (hwnd_dlg, hmq, focus): (u32, u32, u32), pfn_dlg_proc: u32,
                         p_create_params: u64, modal: bool) -> CallChain {
        // A WE program's creation parameters above 4 GB were lowered at
        // its call: its dialog procedure gets them as it gave them
        // (ADR-0188 addendum 2).
        let raised = p_create_params;
        let step = CallStep::send_whole(pfn_dlg_proc, hwnd_dlg, WM_INITDLG, u64::from(focus), raised);
        // A modal dialog's owner is disabled before WM_INITDLG, as Warpine
        // did when it queued it (unverified: the PM Reference describes
        // WinDlgBox as WinLoadDlg then WinProcessDlg, without saying when
        // the owner is disabled).
        let owner = if modal {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.begin_modal_dialog(hwnd_dlg, true);
            wm.get_window(hwnd_dlg).map_or(0, |w| w.modal_owner)
        } else { 0 };
        CallChain::new(vcpu_id, vec![step], false,
            ChainThen::DialogStarted { hwnd_dlg, hmq, focus, dlg_proc: pfn_dlg_proc, modal, owner })
    }

    /// A dialog's procedure answered WM_INITDLG ([`Self::start_dialog`]):
    /// its first paint and the focus notification of the control given
    /// the focus, if it still has it (the procedure's answer, TRUE when it
    /// moved the focus itself, is not needed for that); then a modal
    /// dialog's loop, or the handle. A dialog the
    /// procedure destroyed is no loop: `DID_ERROR` for `WinDlgBox`, the
    /// handle (now invalid) for the others, as they returned it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn dialog_started(&self, hwnd_dlg: u32, hmq: u32, focus: u32, dlg_proc: u32, modal: bool,
                                 owner: u32, _answer: u32) -> ChainEnd {
        // Built by WM_INITDLG: the user's kept choices again (ADR-0208).
        self.apply_user_presparams_on_show(hwnd_dlg, true);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.is_window(hwnd_dlg) {
            // The owner a modal dialog disabled is enabled again.
            if owner != 0 && let Some(f) = wm.get_window_mut(owner) { f.style &= !super::constants::WS_DISABLED; }
            return ChainEnd::Return(if modal { DID_ERROR } else { hwnd_dlg });
        }
        wm.invalidate_window_only(hwnd_dlg);
        // The control told it has the focus only if it still has it: a
        // procedure that moved the focus (and returned either answer) had
        // the new window told by that move (code review of round eight).
        if focus != 0 && wm.focus_hwnd == focus { wm.notify_focus(focus, true); }
        if !modal { return ChainEnd::Return(hwnd_dlg); }
        // Modal (its owner disabled by start_dialog): WinDlgBox destroys
        // the dialog before it returns.
        ChainEnd::ModalLoop { dlg_proc, hwnd_dlg, hmq, msg: None }
    }

    /// Queue a new dialog's first messages: WM_INITDLG (mp1 = `focus`, mp2
    /// = `p_create_params`), WM_PAINT, then the focus notification of the
    /// control given the focus (`EN_SETFOCUS`...) to its owner.
    pub(super) fn queue_dialog_start(&self, hwnd_dlg: u32, hmq: u32, focus: u32, p_create_params: u64) {
        // A WE program's creation parameters above 4 GB were lowered at
        // its call: its dialog procedure gets them as it gave them
        // (ADR-0188 addendum 2).
        let raised = p_create_params;
        let wide = super::we_exec::is_wide(raised).then_some([u64::from(focus), raised]);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(mq_arc) = wm.get_mq(hmq) {
            let mut mq = mq_arc.lock_or_recover();
            mq.messages.push_back(OS2Message {
                hwnd: hwnd_dlg, msg: WM_INITDLG, mp1: focus, mp2: self.builtin_mparam(p_create_params).unwrap_or(p_create_params as u32), time: 0, x: 0, y: 0, wide,
            });
            mq.cond.notify_one();
        }
        wm.invalidate_window_only(hwnd_dlg);
        wm.notify_focus(focus, true);
    }

    /// Create a dialog window and its controls from `template` (an empty
    /// dialog when `None`), make it the active window and give the focus to
    /// its first control. Returns `(hwnd_dlg, hmq, focus control or 0)`.
    /// Its items are asked nothing: a dialog of Warpine's own.
    pub(super) fn create_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                     template: Option<DlgTemplate>) -> (u32, u32, u32) {
        let (h, hmq) = self.begin_dialog(vcpu_id, hwnd_parent, hwnd_owner, pfn_dlg_proc, template, None);
        if h == 0 { return (0, 0, 0); }
        match self.next_dialog_step(h) {
            DialogStep::Done { focus } => (h, hmq, focus),
            // Without a place of the template's no item is asked.
            other => { debug_assert!(false, "{other:?}"); (h, hmq, 0) }
        }
    }

    /// Create the window of a dialog, its items still to be made
    /// ([`Self::next_dialog_step`]): `(hwnd_dlg, hmq)`, a window of 0 when
    /// its parent or owner is no window (any more). `at` is the
    /// program's template (`(address, bytes read)`), into which the
    /// pointers of the items' CREATESTRUCTs go; without it no item gets
    /// one.
    fn begin_dialog(&self, vcpu_id: u32, hwnd_parent: u32, hwnd_owner: u32, pfn_dlg_proc: u32,
                    template: Option<DlgTemplate>, at: Option<(u32, usize)>) -> (u32, u32) {
        use super::constants::{dlg_units_to_px_x as px_x, dlg_units_to_px_y as px_y};
        for (id, v) in template.iter().flat_map(|t| t.dialog.pres_params.iter().chain(t.items.iter().flat_map(|i| &i.pres_params))) {
            super::pm_presparam::warm_font(*id, v);
        }
        let at = at.map(|(base, size)| Place { base, size, far: self.alias_address(base) });
        // Another thread may have destroyed them since the caller looked.
        let Some(mut wm) = self.checked_hwnds(vcpu_id, &[(hwnd_parent, true), (hwnd_owner, true)]) else { return (0, 0) };
        let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
        // A dialog whose parent is another window is embedded in it
        // (ADR-0042): a child window placed relative to that parent, as PM
        // places every child. A dialog on the desktop is a frame of its
        // own, placed relative to the desktop.
        let embedded = hwnd_parent != HWND_DESKTOP && hwnd_parent != 0 && wm.get_window(hwnd_parent).is_some();
        let frame = wm.find_frame_for_hwnd(hwnd_parent);
        let (origin_x, origin_y) = if !embedded && wm.is_frame(frame) {
            wm.get_window(frame).map_or((0, 0), |w| (w.x, w.y))
        } else {
            (0, 0)
        };
        let h = wm.create_window(super::pm_types::WindowManager::DIALOG_CLASS.to_string(), hwnd_parent, hmq);
        if let Some(win) = wm.get_window_mut(h) {
            win.pfn_wp = pfn_dlg_proc;
            win.owner = hwnd_owner;
            win.visible = true; // dialogs are shown when created
            if let Some(t) = &template {
                // The compositor draws the chrome the template asks for.
                win.frame_flags = t.frame_flags;
                win.style = t.dialog.style;
                win.text = t.dialog.text.clone();
                win.id = t.dialog.id as u32;
                win.x = origin_x + px_x(t.dialog.x);
                win.y = origin_y + px_y(t.dialog.y);
                win.cx = px_x(t.dialog.cx);
                win.cy = px_y(t.dialog.cy);
                for (id, v) in &t.dialog.pres_params { win.pres_params.set(*id, v); }
                // An embedded dialog is shown when its template says so
                // (a notebook page is shown by the notebook).
                if embedded {
                    win.visible = t.dialog.style & WS_VISIBLE != 0;
                }
            }
        }
        let (items, frame_flags, focus) = template.map_or((Vec::new(), 0, None), |t| (t.items, t.frame_flags, t.focus));
        wm.dialog_builds.insert(h, DialogBuild {
            items: items.into(), frame_flags, focus, at, hmq, embedded, controls: Vec::new(), asked: None, page: None,
        });
        (h, hmq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::pm_dialog::tests::ABOUT_DIALOG;
    use super::super::pm_owner::{OwnerCall, OwnerCallKind};

    const TEMPLATE: u32 = 0x0009_0000;
    const KEEPS: u32 = 0x7000;

    /// A parent or owner that another thread destroyed after the call looked
    /// for it and before the window was made: no window, and no tree with a
    /// child that nothing lists (api_abuse's threads).
    #[test]
    fn nothing_is_made_under_a_window_destroyed_meanwhile() {
        use super::super::constants::{MBID_ERROR, MB_OK};
        let l = Loader::new_mock();
        let gone = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let gone = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            wm.destroy_window(gone);
            gone
        };
        let t = super::super::pm_dialog::parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        assert_eq!(l.create_dialog(0, gone, 0, 0, Some(t.clone())), (0, 0, 0));
        assert_eq!(l.create_dialog(0, HWND_DESKTOP, gone, 0, Some(t)), (0, 0, 0));
        assert_eq!(l.create_menu_window(0, gone, Vec::new()), 0);
        assert!(matches!(l.message_box(0, gone, "a".into(), "b", MB_OK), super::super::ApiResult::Normal(MBID_ERROR)));
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.window_handles().is_empty());
        let hmq = wm.tid_to_hmq[&0];
        let std = super::super::pm_stddlg::create_std_dialog(&mut wm, hmq, gone, 0, "Open", (0, 0), (9, 9), &[]);
        assert_eq!(wm.get_window(std).unwrap().owner, 0);
        assert_eq!(wm.check_invariants(), Ok(()));
    }

    /// A loader whose template is the About dialog's, `change`d; every item
    /// of class `Own` is of the program's.
    fn made(change: impl Fn(&mut DlgTemplate)) -> (Loader, u32) {
        let l = Loader::new_mock();
        l.guest_write_bytes(TEMPLATE, ABOUT_DIALOG).unwrap();
        l.shared.window_mgr.lock_or_recover().register_class("Own".into(), KEEPS, 0);
        let mut t = super::super::pm_dialog::parse_dlg_template(ABOUT_DIALOG, 437).unwrap();
        change(&mut t);
        let (dlg, _) = l.begin_dialog(0, HWND_DESKTOP, 0, 0x6000, Some(t), Some((TEMPLATE, ABOUT_DIALOG.len())));
        (l, dlg)
    }

    fn children(l: &Loader, dlg: u32) -> usize {
        let wm = l.shared.window_mgr.lock_or_recover();
        wm.dialog_items(dlg).into_iter().filter(|&h| wm.get_window(h).is_some_and(|w| w.class_name == "Own")).count()
    }

    #[test]
    fn an_item_is_asked_before_the_next_one_is_made() {
        let (l, dlg) = made(|t| t.items.iter_mut().for_each(|i| i.class_name = "Own".into()));
        let DialogStep::Ask(first) = l.next_dialog_step(dlg) else { panic!("the first item is asked") };
        assert_eq!((children(&l, dlg), first.wnd_proc), (1, KEEPS));
        l.dialog_item_answered(dlg, 0);
        let DialogStep::Ask(second) = l.next_dialog_step(dlg) else { panic!("the second item is asked") };
        assert_eq!(children(&l, dlg), 2);
        l.dialog_item_answered(dlg, 1);
        assert!(!l.shared.window_mgr.lock_or_recover().is_window(second.hwnd), "TRUE leaves it out");
        assert!(matches!(l.next_dialog_step(dlg), DialogStep::Done { .. }));
        assert_eq!(children(&l, dlg), 1);
        assert_eq!(l.next_dialog_step(dlg), DialogStep::Gone, "the build is over");
    }

    #[test]
    fn a_refusing_items_children_are_not_made_and_never_asked() {
        let (l, dlg) = made(|t| {
            t.items.iter_mut().for_each(|i| i.class_name = "Own".into());
            t.items[1].parent = Some(0);
            t.focus = Some(1);
        });
        assert!(matches!(l.next_dialog_step(dlg), DialogStep::Ask(_)));
        l.dialog_item_answered(dlg, 1);
        assert_eq!(l.next_dialog_step(dlg), DialogStep::Done { focus: 0 });
        assert_eq!(children(&l, dlg), 0);
    }

    #[test]
    fn an_item_that_took_the_focus_keeps_it() {
        let (l, dlg) = made(|t| t.items[0].class_name = "Own".into());
        let DialogStep::Ask(item) = l.next_dialog_step(dlg) else { panic!("asked") };
        l.shared.window_mgr.lock_or_recover().set_focus(item.hwnd);
        l.dialog_item_answered(dlg, 0);
        assert_eq!(l.next_dialog_step(dlg), DialogStep::Done { focus: item.hwnd });
        assert_eq!(l.shared.window_mgr.lock_or_recover().focus_hwnd, item.hwnd);
    }

    #[test]
    fn a_dialog_destroyed_by_an_item_is_made_no_further() {
        let (l, dlg) = made(|t| t.items.iter_mut().for_each(|i| i.class_name = "Own".into()));
        assert!(matches!(l.next_dialog_step(dlg), DialogStep::Ask(_)));
        l.discard_created_window(dlg);
        l.dialog_item_answered(dlg, 0);
        assert_eq!(l.next_dialog_step(dlg), DialogStep::Gone);
        assert!(l.shared.window_mgr.lock_or_recover().dialog_builds.is_empty());
    }

    #[test]
    fn a_pages_items_are_asked_by_owner_calls_before_its_wm_initdlg() {
        let (l, dlg) = made(|t| t.items.iter_mut().for_each(|i| i.class_name = "Own".into()));
        l.load_page_dialog(dlg, 0x1234);
        for made in 1..=2 {
            assert_eq!(children(&l, dlg), made);
            assert!(l.shared.window_mgr.lock_or_recover().dialog_builds.contains_key(&dlg), "WM_INITDLG waits");
            let OwnerSetup::Call { msg, wnd_proc, block, .. } = l.dialog_item_setup(dlg) else { panic!("a call") };
            assert_eq!((msg, wnd_proc, block.len()), (WM_CREATE, KEEPS, 13));
            // Taken before it is made (next_owner_call).
            let calls = std::mem::take(&mut l.shared.window_mgr.lock_or_recover().owner_calls);
            assert_eq!(calls, [OwnerCall { control: dlg, kind: OwnerCallKind::DialogItem }]);
            l.page_item_answered(dlg, 0);
        }
        assert!(l.shared.window_mgr.lock_or_recover().dialog_builds.is_empty());
        assert!(matches!(l.dialog_item_setup(dlg), OwnerSetup::Skip));
    }
}
