// SPDX-License-Identifier: GPL-3.0-or-later

//! Window tree, window-word, window-text, focus and capture calls:
//! `WinIsWindowVisible`, `WinQueryWindowTextLength`, `WinSetParent`,
//! `WinSetOwner`, `WinQueryWindowPtr`, `WinSetWindowPtr`,
//! `WinSetWindowUShort`, `WinSubclassWindow`, `WinEnableWindow`,
//! `WinSetFocus`, `WinSetCapture`, `WinQueryWindowText` and
//! `WinSetWindowText`.
//!
//! Behaviour follows the PM Reference pages of each call:
//! - `WinIsWindowVisible`: TRUE when the window "and all its parents have
//!   the WS_VISIBLE style bit set on" — the style bits only, not whether the
//!   window is obscured.
//! - `WinQueryWindowTextLength`: the text length "excluding any null
//!   termination character", in the bytes `WinQueryWindowText` would write
//!   (the window queue's codepage).
//! - `WinSetParent`: the new parent "cannot be a descendant of hwnd";
//!   `HWND_DESKTOP` makes a main window, `HWND_OBJECT` an object window.
//! - `WinSetOwner`: NULLHANDLE disowns the window.
//! - `WinQueryWindowPtr` / `WinSetWindowPtr`: the application's window words
//!   ("zero through cbWindowData - 4") or `QWP_PFNWP`, the window procedure.
//!
//! Built-in classes (`WC_*`, frames, dialogs, menus) run in the host. Their
//! window procedure as the guest sees it is `WrpBuiltinWindowProc`
//! (`WARPINE.5`, [`super::Loader::builtin_window_proc`]): `WinSubclassWindow`,
//! `WinQueryWindowPtr(QWP_PFNWP)` and `WinQueryClassInfo` hand it out, a
//! subclass procedure calls it to pass a message on, and setting it back
//! restores the plain built-in window. A subclassed control Warpine
//! repaints is sent `WM_PAINT` through its queue (`repaint_control`, round
//! eight P3); other messages Warpine gives a control directly
//! (`WinDefDlgProc` pressing a button) do not pass through a subclass
//! procedure.
//!
//! Unverified (no source): an `HWND_OBJECT` ancestor makes a window not
//! visible (object windows are never shown); `WinSetParent` with a
//! descendant fails with `PMERR_INVALID_HWND`; `WinSetWindowPtr(QWP_PFNWP)`
//! replaces the window procedure as `WinSubclassWindow` does; the window
//! position stays relative to the new parent (the reference does not say).

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::guest_mem::MAX_WINDOW_TEXT_LEN;
use super::mutex_ext::MutexExt;
use super::pm_structs::{WndParamsLayout, WNDPARAMS_32, WNDPARAMS_WE};
use super::pm_hook::CallStep;
use super::pm_types::WindowManager;
use super::ApiResult;

/// Whether `hwnd` stands for the desktop as a parent: `HWND_DESKTOP`, or 0
/// for windows created before a parent was recorded.
pub(super) fn is_desktop(hwnd: u32) -> bool {
    hwnd == 0 || hwnd == HWND_DESKTOP
}

/// The control data of window `w`, as it was created with: a slider's
/// `SLDCDATA` or a value set's `VSCDATA`; a scroll bar's `SBCDATA` as it
/// stands (all without pointers, so alike at both widths).
fn control_data(w: &super::pm_types::OS2Window) -> Option<Vec<u8>> {
    let data = |size: usize, words: &[u16]| {
        let mut b = (size as u32).to_le_bytes().to_vec();
        b.extend(words.iter().flat_map(|v| v.to_le_bytes()));
        b
    };
    if let Some(s) = &w.slider {
        let [a, b] = s.scales;
        return Some(data(SLDCDATA_SIZE, &[a.increments, a.spacing, b.increments, b.spacing]));
    }
    if w.class_name == super::pm_scrollbar::CLASS_SCROLLBAR { return Some(w.scrollbar.control_data()); }
    w.valueset.as_ref().map(|v| data(VSCDATA_SIZE, &[v.rows, v.cols]))
}

impl WindowManager {
    /// `WinIsWindowVisible`: `hwnd` and every parent up to the desktop have
    /// `WS_VISIBLE` (`OS2Window::visible`). The desktop itself is visible;
    /// an unknown window or one under `HWND_OBJECT` is not.
    pub fn is_window_visible(&self, hwnd: u32) -> bool {
        let mut h = hwnd;
        // A tree is never deeper than the number of windows.
        for _ in 0..=self.windows().count() {
            if is_desktop(h) { return true; }
            match self.get_window(h) {
                Some(w) if w.visible => h = w.parent,
                _ => return false,
            }
        }
        false
    }

    /// `WinIsWindowShowing`: visible, not minimized, neither disabled nor
    /// with its update disabled (by its page), and some of it inside each of
    /// its parents (windows covering it are not considered,
    /// unverified).
    pub fn is_window_showing(&self, hwnd: u32) -> bool {
        if !self.is_window_visible(hwnd) { return false; }
        let Some(w) = self.get_window(hwnd) else { return false };
        if w.style & (WS_MINIMIZED | WS_DISABLED) != 0 || self.is_update_disabled(hwnd) || w.cx <= 0 || w.cy <= 0 { return false; }
        // The window's rectangle in its parent's coordinates, cut by each
        // parent in turn.
        let (mut x0, mut y0, mut x1, mut y1) = (w.x, w.y, w.x + w.cx, w.y + w.cy);
        let mut parent = w.parent;
        for _ in 0..=self.windows().count() {
            if is_desktop(parent) { return x0 < x1 && y0 < y1; }
            let Some(p) = self.get_window(parent) else { return false };
            if p.style & WS_MINIMIZED != 0 { return false; }
            (x0, y0, x1, y1) = (x0.max(0) + p.x, y0.max(0) + p.y, x1.min(p.cx) + p.x, y1.min(p.cy) + p.y);
            if x0 >= x1 || y0 >= y1 { return false; }
            parent = p.parent;
        }
        false
    }

    /// `WinSetParent`: move `hwnd` under `new_parent` (`HWND_DESKTOP`,
    /// `HWND_OBJECT` or a window), on top of its new siblings. A main
    /// window that is a frame or dialog enters the Z-order (raised if
    /// visible); one that stops being a main window leaves it. Returns
    /// `false` when `new_parent` is `hwnd` or one of its descendants, or
    /// either is unknown.
    pub fn set_parent(&mut self, hwnd: u32, new_parent: u32) -> bool {
        let Some(old_parent) = self.get_window(hwnd).map(|w| w.parent) else { return false };
        let to_window = !is_desktop(new_parent) && new_parent != HWND_OBJECT;
        if to_window && (!self.is_window(new_parent) || self.is_same_or_descendant(new_parent, hwnd)) {
            return false;
        }
        if let Some(p) = self.get_window_mut(old_parent) {
            p.children.retain(|&c| c != hwnd);
        }
        if let Some(p) = self.get_window_mut(new_parent) {
            // The end of `children` is the top of the siblings (QW_TOP).
            p.children.push(hwnd);
        }
        let visible = {
            let Some(w) = self.get_window_mut(hwnd) else { return false };
            w.parent = new_parent;
            w.visible
        };
        // A frame's client moved elsewhere is its client no more: messages
        // and the layout of the old frame would follow it.
        if old_parent != new_parent { self.frame_to_client.retain(|&f, &mut c| c != hwnd || f == new_parent); }
        let main_frame = self.is_frame(hwnd) || self.is_dialog(hwnd);
        if main_frame && is_desktop(new_parent) {
            if visible { self.z_push_top(hwnd); }
        } else if self.z_order.contains(&hwnd) {
            self.z_remove(hwnd);
        }
        self.mark_all_dirty();
        true
    }
}

/// How far `WinSetOwner` follows a window's owners.
const MAX_OWNERS: usize = 256;

impl WindowManager {
    /// Show or hide `hwnd`, and with `redraw` have painted what that
    /// changes: the window with its children when it is shown again (also
    /// when its update was disabled, by the page of
    /// `WinEnableWindowUpdate`), what it covered when it is hidden. Returns
    /// whether `WS_VISIBLE` changed.
    pub fn set_shown(&mut self, hwnd: u32, show: bool, redraw: bool) -> bool {
        self.placing(hwnd);
        let was = self.ws_visible(hwnd);
        let seen = self.seen_in_parent(hwnd);
        self.update_disabled.remove(&hwnd);
        if let Some(win) = self.get_window_mut(hwnd) {
            win.visible = show;
        }
        if redraw && show && !was {
            self.invalidate(hwnd, None, true);
        }
        if redraw && !show && let Some((parent, at)) = seen {
            self.uncover(parent, at);
        }
        was != show
    }

    /// What window `hwnd`, whose text `target` shows, tells its owner when
    /// a program changes that text ("the content of the entry field control
    /// has changed", "whenever any text change occurs"): nothing for a
    /// window that is no field, nor for the field of a combination box or
    /// spin button, which tells it itself.
    fn text_change_code(&self, hwnd: u32, target: u32) -> Option<u32> {
        let w = self.get_window(hwnd)?;
        let part = self.get_window(self.notify_target(hwnd)).is_some_and(|o| o.combo.is_some() || o.spin.is_some());
        match w.class_name.as_str() {
            "WC_ENTRYFIELD" if !part => Some(EN_CHANGE),
            "WC_MLE" if !part => Some(MLN_CHANGE),
            _ if target == hwnd => None,
            _ if w.combo.is_some() => Some(CBN_EFCHANGE),
            _ if w.spin.is_some() => Some(SPBN_CHANGE),
            _ => None,
        }
    }

    /// `WinShowWindow(hwnd, show)` on a valid window.
    pub fn show_window(&mut self, hwnd: u32, show: bool) {
        self.set_shown(hwnd, show, true);
        self.mark_dirty(hwnd); // VDR-B4
        self.frame_visibility_changed(hwnd);
        // A new main window made invisible is active from now on, as one
        // made visible is from the start (unverified: Warpine's own; the
        // page of WinShowWindow says nothing).
        if show && self.first_seen(hwnd) { self.activate_frame(hwnd, true); }
    }
}

/// The members of the `WNDPARAMS` a window-parameters call sends
/// ([`super::Loader::ask_params_through_proc`], ADR-0209): `fsStatus`,
/// `cchText` and `pszText` (None: the text copied behind the block).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ParamsRequest {
    pub status: u32,
    pub cch: u32,
    pub psz: Option<GuestPtr>,
}

impl super::Loader {
    /// WinIsWindowVisible(HWND hwnd) -> BOOL
    pub(super) fn win_is_window_visible(&self, tid: u32, hwnd: u32) -> ApiResult {
        let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        ApiResult::Normal((wm.is_window_visible(hwnd) && !wm.is_update_disabled(hwnd)) as u32)
    }

    /// WinQueryWindowTextLength(HWND hwnd) -> LONG: the bytes of the window
    /// text in its queue's codepage, without the terminating null.
    pub(super) fn win_query_window_text_length(&self, tid: u32, hwnd: u32) -> ApiResult {
        // A window with a procedure of the program's answers
        // WM_QUERYWINDOWPARAMS's WPM_CCHTEXT itself (ADR-0209).
        // check only: params_proc looks the window up again, and one gone
        // by then is counted below, where checked_hwnd reports it.
        if self.pm_check_hwnd(tid, hwnd, false)
            && let Some(r) = self.ask_params_through_proc(tid, hwnd, WM_QUERYWINDOWPARAMS, ParamsRequest { status: WPM_CCHTEXT, cch: 0, psz: Some(GuestPtr::narrow(0)) }, &[]) {
            return r;
        }
        let process_cp = self.process_codepage();
        let Some(mut wm) = self.checked_hwnd(tid, hwnd, false) else { return ApiResult::Normal(0) };
        let cp = wm.queue_codepage(hwnd).unwrap_or(process_cp);
        let text = wm.text_asked(hwnd);
        drop(wm);
        ApiResult::Normal(super::codepage::cp_encode(&text, cp).len() as u32)
    }

    /// The procedure `WinSetWindowText`, `WinQueryWindowText` and
    /// `WinQueryWindowTextLength` (and their dialog-item forms) send a
    /// window's parameters through (ADR-0209): the window's own, a program's
    /// class procedure or the one a built-in control or frame was subclassed
    /// with, for a window of a thread of this program (another thread's as
    /// a send across threads, `params_across`, round thirteen P2; a WE
    /// program's with a `WNDPARAMS` of 64 bits, round thirteen W3). None:
    /// Warpine sets or reads the text itself, as before (a built-in window
    /// not subclassed, another program's window).
    pub(crate) fn params_proc(&self, hwnd: u32) -> Option<u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(hwnd)?;
        wm.queue_thread(w.hmq)?;
        Some(wm.own_proc(hwnd)).filter(|&p| p != 0)
    }

    /// This program's `WNDPARAMS`: a WE program's has 8-byte pointers.
    pub(crate) fn wndparams_layout(&self) -> WndParamsLayout {
        if self.is_we() { WNDPARAMS_WE } else { WNDPARAMS_32 }
    }

    /// Whether `hwnd` belongs to another thread of the program than `tid`:
    /// its window parameters are then sent across threads
    /// (`WinInSendMsg` TRUE in its procedure, round thirteen P2; they were
    /// set and read directly).
    fn params_across(&self, tid: u32, hwnd: u32) -> bool {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.get_window(hwnd).and_then(|w| wm.queue_thread(w.hmq)).is_some_and(|t| t != tid)
    }

    /// Send `msg` (WM_SETWINDOWPARAMS / WM_QUERYWINDOWPARAMS) to `hwnd`'s
    /// procedure with a `WNDPARAMS` of Warpine's at the program's width
    /// holding `ask` (its `pszText` None: `text` copied behind it and
    /// pointed to; a WE program's pointer given back as its own address),
    /// as a call chain whose end frees the block and gives the API's result ([`Self::window_params_done`]). None when the window has
    /// no such procedure ([`Self::params_proc`]) or no block could be had:
    /// the caller goes on as before.
    pub(crate) fn ask_params_through_proc(&self, tid: u32, hwnd: u32, msg: u32, ask: ParamsRequest,
                                          text: &[u8]) -> Option<ApiResult> {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let ParamsRequest { status, cch, psz } = ask;
        let proc_addr = self.params_proc(hwnd)?;
        let layout = self.wndparams_layout();
        let text_len = u32::try_from(text.len()).ok()?;
        let size = layout.size.checked_add(text_len)?.checked_add(1)?;
        let block = self.shared.mem_mgr.lock_or_recover().alloc_kept(size)?;
        let psz = psz.unwrap_or(GuestPtr::narrow(block + layout.size));
        // The text's address as the program has it (ADR-0213 stage 5a:
        // its own buffer, wherever it is).
        let mut bytes = layout.block(status, cch, self.mparam_of(psz));
        bytes.extend_from_slice(text);
        bytes.push(0);
        if self.guest_write_bytes(block, &bytes).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(block);
            return None;
        }
        let ask = match msg {
            WM_SETWINDOWPARAMS => super::pm_hook::ParamsAsk::Set,
            _ if status & WPM_TEXT != 0 => super::pm_hook::ParamsAsk::Text { buf: psz, max: cch },
            _ => super::pm_hook::ParamsAsk::Length,
        };
        let step = CallStep::send(proc_addr, hwnd, msg, block, 0);
        let mut chain = CallChain::new(tid, vec![step], false, ChainThen::WindowParams { block, ask });
        chain.inter_thread_send = self.params_across(tid, hwnd);
        Some(self.start_chain(chain))
    }

    /// `WinSetWindowText`'s text sent as WM_SETWINDOWPARAMS (ADR-0209),
    /// in the window's code page; None: set it directly.
    pub(crate) fn set_text_through_proc(&self, tid: u32, hwnd: u32, text: &str) -> Option<ApiResult> {
        self.params_proc(hwnd)?;
        let bytes = super::codepage::cp_encode(text, self.window_codepage(hwnd));
        let cch = u32::try_from(bytes.len()).ok()?;
        self.ask_params_through_proc(tid, hwnd, WM_SETWINDOWPARAMS, ParamsRequest { status: WPM_TEXT, cch, psz: None }, &bytes)
    }

    /// A spin button's or combination box's `field` text sent as
    /// WM_SETWINDOWPARAMS through the field's subclass (round thirteen P2),
    /// the chain's end settling it and giving `result`; None: set it
    /// directly.
    pub(crate) fn set_field_through_proc(&self, tid: u32, field: &super::pm_dialog::FieldText, result: u32) -> Option<ApiResult> {
        self.params_proc(field.entry)?;
        let bytes = super::codepage::cp_encode(&field.text, self.window_codepage(field.entry));
        let cch = u32::try_from(bytes.len()).ok()?;
        let r = self.ask_params_through_proc(tid, field.entry, WM_SETWINDOWPARAMS, ParamsRequest { status: WPM_TEXT, cch, psz: None }, &bytes)?;
        let ApiResult::CallChain(mut chain) = r else { return Some(r) };
        if let super::pm_hook::ChainThen::WindowParams { block, .. } = chain.then {
            chain.then = super::pm_hook::ChainThen::WindowParams { block, ask: super::pm_hook::ParamsAsk::Field {
                entry: field.entry, control: field.control, code: field.code, select_all: field.select_all, result } };
        }
        Some(ApiResult::CallChain(chain))
    }

    /// `WinQueryWindowText`'s WM_QUERYWINDOWPARAMS (ADR-0209): the
    /// program's buffer as `pszText`, emptied first, so a procedure that
    /// writes nothing gives an empty string; None: read it directly.
    pub(crate) fn query_text_through_proc(&self, tid: u32, hwnd: u32, cch_max: usize, buf: GuestPtr) -> Option<ApiResult> {
        self.params_proc(hwnd)?;
        let cch = u32::try_from(cch_max).ok()?;
        if cch == 0 { return Some(ApiResult::Normal(0)); }
        if self.write_bytes_at(buf, &[0]).is_none() { return Some(self.pm_fail(tid, super::constants::PMERR_INVALID_PARAMETERS)); }
        self.ask_params_through_proc(tid, hwnd, WM_QUERYWINDOWPARAMS, ParamsRequest { status: WPM_TEXT, cch, psz: Some(buf) }, &[])
    }

    /// `WinQueryDlgItemShort` on an item with a procedure of the program's:
    /// its text asked for as `WinQueryWindowText` asks, into the block.
    pub(crate) fn query_short_through_proc(&self, tid: u32, hwnd: u32, out: GuestPtr, signed: bool) -> Option<ApiResult> {
        self.params_proc(hwnd)?;
        let r = self.ask_params_through_proc(tid, hwnd, WM_QUERYWINDOWPARAMS,
            ParamsRequest { status: WPM_TEXT, cch: super::pm_winmisc::MAX_SHORT_TEXT as u32, psz: None }, &[0; super::pm_winmisc::MAX_SHORT_TEXT])?;
        let ApiResult::CallChain(mut chain) = r else { return Some(r) };
        if let super::pm_hook::ChainThen::WindowParams { block, .. } = chain.then {
            chain.then = super::pm_hook::ChainThen::WindowParams { block, ask: super::pm_hook::ParamsAsk::Short { out, signed } };
        }
        Some(ApiResult::CallChain(chain))
    }

    /// The end of [`Self::ask_params_through_proc`]'s chain: the block
    /// freed; `WinSetWindowText`'s BOOL the procedure's answer,
    /// `WinQueryWindowText`'s the length of the string in the buffer (made
    /// NUL-terminated within it), `WinQueryWindowTextLength`'s the
    /// `cchText` the procedure gave (TODO(unverified): ADR-0209).
    pub(crate) fn window_params_done(&self, tid: u32, block: u32, ask: super::pm_hook::ParamsAsk, answer: u32) -> u32 {
        use super::pm_hook::ParamsAsk;
        let cch = self.guest_read::<u32>(block + self.wndparams_layout().cch_text).unwrap_or(0);
        // (Behind the block, freed with it.)
        let short = matches!(ask, ParamsAsk::Short { .. })
            .then(|| self.text_bytes_at(GuestPtr::narrow(block + self.wndparams_layout().size), super::pm_winmisc::MAX_SHORT_TEXT));
        self.shared.mem_mgr.lock_or_recover().free(block);
        match ask {
            ParamsAsk::Set => (answer != 0) as u32,
            // A refused change left the field as it was: nothing to show
            // or tell the owner (round thirteen's review).
            ParamsAsk::Field { entry, control, code, select_all, result } => {
                if answer != 0 { self.field_text_settled(entry, control, code, select_all); }
                result
            }
            ParamsAsk::Short { out, signed } => {
                let text = String::from_utf8_lossy(&short.unwrap_or_default()).into_owned();
                self.write_dlg_item_short(tid, &text, out, signed)
            }
            ParamsAsk::Length => cch,
            ParamsAsk::Text { buf, max } => {
                if max == 0 { return 0; }
                // Read up to its NUL, page by page: `max` is the program's
                // word, not a size to read whole.
                let n = self.text_bytes_at(buf, max as usize - 1).len();
                // best effort: a buffer the program cannot write gave nothing.
                if buf.checked_add(n as u64).and_then(|end| self.write_bytes_at(end, &[0])).is_none() { return 0; }
                n as u32
            }
        }
    }

    /// WinDefWindowProc's processing of WM_SETWINDOWPARAMS /
    /// WM_QUERYWINDOWPARAMS (ADR-0209): a window of a program's class keeps
    /// no text. Its set is FALSE and does nothing; its query sets `cchText`,
    /// `cbPresParams` and `cbCtlData` to 0 and is FALSE (the PM Reference's
    /// default processing of both). A frame (WinDefWindowProc is a standard
    /// frame's procedure too) and a built-in window answer as their class
    /// ([`Self::window_params_default`]). None for any other message.
    pub(crate) fn window_params_plain_default(&self, hwnd: u32, msg: u32, mp1: u32) -> Option<u32> {
        if msg != WM_SETWINDOWPARAMS && msg != WM_QUERYWINDOWPARAMS { return None; }
        let class_keeps_text = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.is_frame_window(hwnd)
                || wm.get_window(hwnd).is_some_and(|w| WindowManager::is_builtin_class(&w.class_name))
        };
        if class_keeps_text { return self.window_params_default(hwnd, msg, mp1); }
        if msg == WM_QUERYWINDOWPARAMS && mp1 != 0 {
            let l = self.wndparams_layout();
            for off in [l.cch_text, l.cb_pres_params, l.cb_ctl_data] {
                // An address that overflows is no place (round thirteen's
                // review).
                // (The structure where the program has it.)
                let Some(at) = super::we_exec::message_pointer(1, mp1).checked_add(u64::from(off)) else { continue };
                // best effort: the answer is FALSE whether or not it took.
                let _ = self.write_at::<u32>(at, 0);
            }
        }
        Some(0)
    }

    /// The built-in classes' processing of WM_SETWINDOWPARAMS /
    /// WM_QUERYWINDOWPARAMS (the frame control, WinDefDlgProc's dialog
    /// frames, the controls; ADR-0209, the PM Reference's pages "in Frame
    /// Controls", "in Entry Fields", …): WPM_TEXT sets the text (as
    /// `WinSetWindowText` sets it: a frame's in its title bar, a
    /// combination box's in its field), at most `cchText` bytes, TRUE; the
    /// query gives it, cut to `cchText`, its length for WPM_CCHTEXT, and
    /// sizes of 0 for presentation parameters and control data, each flag
    /// of `fsStatus` cleared as it is answered, TRUE when none is left.
    /// Control data set is not taken (FALSE). None for any other message.
    /// A WE program's `WNDPARAMS` is read at 64 bits (round thirteen W3),
    /// the structure and its `pszText` each where the program has them
    /// (ADR-0213 stage 5b).
    pub(crate) fn window_params_default(&self, hwnd: u32, msg: u32, mp1: u32) -> Option<u32> {
        if msg != WM_SETWINDOWPARAMS && msg != WM_QUERYWINDOWPARAMS { return None; }
        if mp1 == 0 { return Some(0); }
        let l = self.wndparams_layout();
        let params = super::we_exec::message_pointer(1, mp1);
        let Some(status) = self.u32_at(params, 0) else { return Some(0) };
        let cch = self.u32_at(params, u64::from(l.cch_text)).unwrap_or(0);
        let psz = if l.wide {
            let wide = params.checked_add(u64::from(l.psz_text)).and_then(|at| self.read_at::<u64>(at)).unwrap_or(0);
            // One below 4 GB or in the pool's window narrow, as before.
            self.we_lower(wide).map_or(GuestPtr::wide(wide), GuestPtr::narrow)
        } else {
            GuestPtr::narrow(self.u32_at(params, u64::from(l.psz_text)).unwrap_or(0))
        };
        let cp = self.window_codepage(hwnd);
        // A circular slider's page: "the flags are unchanged" by the query,
        // and cleared by the set.
        let dial = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .is_some_and(|w| w.class_name == super::pm_circslider::CLASS_CIRCSLIDER);
        if msg == WM_SETWINDOWPARAMS {
            if status & WPM_TEXT == 0 || status & WPM_CTLDATA != 0 { return Some(0); }
            let n = (cch as usize).min(MAX_WINDOW_TEXT_LEN);
            let Some(bytes) = self.read_bytes_at(psz, n) else { return Some(0) };
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            self.set_window_text(hwnd, super::codepage::cp_decode(&bytes[..end], cp));
            if dial && self.put_u32_at(params, 0, status & !WPM_TEXT).is_none() { return Some(0); }
            return Some(1);
        }
        let text = {
            self.shared.window_mgr.lock_or_recover().text_asked(hwnd)
        };
        let encoded = super::codepage::cp_encode(&text, cp);
        let mut left = status;
        let mut out_cch = None;
        if status & WPM_CCHTEXT != 0 { out_cch = Some(encoded.len() as u32); left &= !WPM_CCHTEXT; }
        if status & WPM_TEXT != 0 && let Some(n) = self.write_text_out(psz, cch as usize, &encoded, cp) {
            out_cch = Some(n);
            left &= !WPM_TEXT;
        }
        // The control data of a slider and a value set, into a buffer of
        // `cbCtlData` bytes: one it does not fit in leaves the flag.
        let ctl = self.shared.window_mgr.lock_or_recover().get_window(hwnd).and_then(control_data).unwrap_or_default();
        if status & WPM_CTLDATA != 0 && !ctl.is_empty() {
            let room = self.u32_at(params, u64::from(l.cb_ctl_data)).unwrap_or(0) as usize;
            let copied = params.checked_add(u64::from(l.cb_ctl_data) + 4).and_then(|at| self.ptr_at(at, 0))
                .filter(|to| !to.is_null() && ctl.len() <= room).and_then(|to| self.write_bytes_at(to, &ctl));
            if copied.is_none() { return Some(0); }
        }
        // No presentation parameters, and no other control data to give:
        // their sizes 0, nothing to copy.
        let mut writes = vec![];
        if let Some(n) = out_cch { writes.push((l.cch_text, n)); }
        if status & WPM_CBPRESPARAMS != 0 { writes.push((l.cb_pres_params, 0)); }
        if status & WPM_CBCTLDATA != 0 { writes.push((l.cb_ctl_data, ctl.len() as u32)); }
        left &= !(WPM_CBPRESPARAMS | WPM_CBCTLDATA | WPM_PRESPARAMS | WPM_CTLDATA);
        for (off, v) in writes {
            if self.put_u32_at(params, u64::from(off), v).is_none() { return Some(0); }
        }
        if !dial && self.put_u32_at(params, 0, left).is_none() { return Some(0); }
        Some((left == 0) as u32)
    }

    /// WinSetParent(HWND hwnd, HWND hwndNewParent, BOOL fRedraw) -> BOOL.
    /// Warpine always redraws (the frames are composited), so `fRedraw`
    /// only matters to PM's device updates.
    pub(super) fn win_set_parent(&self, tid: u32, hwnd: u32, new_parent: u32) -> ApiResult {
        let Some(mut wm) = self.checked_hwnds(tid, &[(hwnd, false), (new_parent, false)]) else { return ApiResult::Normal(0) };
        let moved = wm.set_parent(hwnd, new_parent);
        drop(wm);
        if !moved {
            // A descendant (or the window itself) as the new parent.
            return self.pm_fail(tid, PMERR_INVALID_HWND);
        }
        ApiResult::Normal(1)
    }

    /// WinSetOwner(HWND hwnd, HWND hwndNewOwner) -> BOOL; NULLHANDLE
    /// disowns the window.
    pub(super) fn win_set_owner(&self, tid: u32, hwnd: u32, new_owner: u32) -> ApiResult {
        let Some(mut wm) = self.checked_hwnds(tid, &[(hwnd, false), (new_owner, true)]) else { return ApiResult::Normal(0) };
        // Neither itself nor a window it owns: what is passed on from owner
        // to owner would come round again.
        let mut at = new_owner;
        for _ in 0..MAX_OWNERS {
            if at == 0 { break; }
            if at == hwnd { drop(wm); return self.pm_fail(tid, PMERR_INVALID_HWND); }
            at = wm.get_window(at).map_or(0, |w| w.owner);
        }
        if let Some(w) = wm.get_window_mut(hwnd) {
            w.owner = new_owner;
        }
        ApiResult::Normal(1)
    }

    /// The guest address of the built-in classes' window procedure
    /// (`WrpBuiltinWindowProc`, `WARPINE.5`).
    pub(crate) fn builtin_window_proc(&self) -> u32 {
        self.resolve_import("WARPINE", WRP_BUILTIN_WINDOW_PROC) as u32
    }

    /// Give `hwnd` window procedure `pfn`: `WinSubclassWindow`,
    /// `WinSetWindowPtr(QWP_PFNWP)`. Returns the previous procedure (the
    /// built-in one for a built-in window not subclassed yet); setting the
    /// built-in procedure makes the window plain built-in again. `None` for
    /// a window that is gone.
    pub(crate) fn set_window_proc(&self, hwnd: u32, pfn: u32) -> Option<u32> {
        let builtin = self.builtin_window_proc();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let frame = wm.is_frame(hwnd);
        let w = wm.get_window_mut(hwnd)?;
        let is_builtin = WindowManager::has_hosts_procedure(&w.class_name) || frame;
        let old = if w.pfn_wp == 0 && is_builtin { builtin } else { w.pfn_wp };
        w.pfn_wp = if pfn == builtin && is_builtin && !w.no_procedure { 0 } else { pfn };
        Some(old)
    }

    /// `WrpBuiltinWindowProc(hwnd, msg, mp1, mp2)` (`WARPINE.5`): the
    /// host's procedure of built-in window `hwnd`, as `WinDispatchMsg`
    /// runs it for a window that is not subclassed.
    pub(crate) fn wrp_builtin_window_proc(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        if let Some(r) = self.language_support(hwnd, msg, mp1, mp2) { return r; }
        if msg == super::constants::WM_PAINT && self.paint_builtin_control(hwnd) {
            // Painted: nothing left to paint (a subclass passing WM_PAINT
            // on would otherwise be sent it again and again).
            self.shared.window_mgr.lock_or_recover().validate(hwnd, None, false);
            return ApiResult::Normal(0);
        }
        self.dispatch_builtin_control(hwnd, msg, mp1, mp2)
    }

    /// Whether `index` is valid for `WinQueryWindowPtr` / `WinSetWindowPtr`
    /// on `hwnd`: `QWP_PFNWP`, or a pointer inside the application's window
    /// words (the other reserved negative indices are not pointers).
    /// The guard it was checked under, or `None` with the error recorded.
    fn checked_window_ptr(&self, tid: u32, hwnd: u32, index: i32)
        -> Option<super::mutex_ext::OrderedGuard<'_, WindowManager>> {
        if index == QWP_PFNWP { return self.checked_hwnd(tid, hwnd, false); }
        if index < 0 {
            // check only: nothing follows but the error.
            drop(self.checked_hwnd(tid, hwnd, false)?);
            self.pm_error(tid, PMERR_PARAMETER_OUT_OF_RANGE);
            return None;
        }
        self.checked_window_word(tid, hwnd, index, 4)
    }

    /// WinQueryWindowPtr(HWND hwnd, LONG index) -> PVOID; NULL on error.
    /// The application's words are shared with `WinQueryWindowULong`.
    pub(super) fn win_query_window_ptr(&self, tid: u32, hwnd: u32, index: i32) -> ApiResult {
        let Some(wm) = self.checked_window_ptr(tid, hwnd, index) else { return ApiResult::Normal(0) };
        let Some(w) = wm.get_window(hwnd) else { return ApiResult::Normal(0) };
        let builtin = WindowManager::has_hosts_procedure(&w.class_name) || wm.is_frame(hwnd);
        ApiResult::Normal(if index == QWP_PFNWP {
            if w.pfn_wp == 0 && builtin { self.builtin_window_proc() } else { w.pfn_wp }
        } else {
            // One kept whole, as the program gave it.
            if let Some(va) = w.words.wide(index) { super::we_exec::note_pointer_result(GuestPtr::wide(va)); }
            w.words.long(index)
        })
    }

    /// WinSetWindowPtr(HWND hwnd, LONG index, PVOID p) -> BOOL.
    /// `QWP_PFNWP` replaces the window procedure.
    pub(super) fn win_set_window_ptr(&self, tid: u32, hwnd: u32, index: i32, p: GuestPtr) -> ApiResult {
        let Some(mut wm) = self.checked_window_ptr(tid, hwnd, index) else { return ApiResult::Normal(0) };
        if index == QWP_PFNWP {
            drop(wm);
            // A procedure is code below 4 GB.
            let Some(pfn) = self.low_of(p) else { return self.pm_fail(tid, super::constants::PMERR_INVALID_PARAMETERS) };
            return match self.set_window_proc(hwnd, pfn) {
                Some(_) => ApiResult::Normal(1),
                None => self.pm_fail(tid, PMERR_INVALID_HWND),
            };
        }
        let Some(w) = wm.get_window_mut(hwnd) else { return ApiResult::Normal(0) };
        match p {
            GuestPtr::Narrow(a) => w.words.set_pointer(index, a, None),
            // The word reads its low half (`WinQueryWindowULong`).
            GuestPtr::Wide(va) => w.words.set_pointer(index, va as u32, Some(va)),
        }
        ApiResult::Normal(1)
    }
}

impl super::Loader {
    /// WinSubclassWindow: replace the window's procedure with `pfn_wp` and
    /// return the previous one. The caller is responsible for chaining.
    pub(super) fn win_subclass_window(&self, vcpu_id: u32, hwnd: u32, pfn_wp: u32) -> ApiResult {
        debug!("  [VCPU {}] WinSubclassWindow hwnd={} pfn_wp=0x{:08X}", vcpu_id, hwnd, pfn_wp);
        // check only: set_window_proc takes the lock itself and gives
        // None for a window gone.
        if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
        // A built-in window's previous procedure is the built-in one
        // (WrpBuiltinWindowProc), which the new one chains to.
        ApiResult::Normal(self.set_window_proc(hwnd, pfn_wp).unwrap_or(0))
    }

    /// WinEnableWindow: sets or clears the WS_DISABLED style bit and returns
    /// TRUE: the PM Reference defines the result as "enabled state
    /// successfully updated", not the previous state.
    ///
    /// "If the enable state of hwnd is changing, a WM_ENABLE message is sent
    /// before this function returns"; to another thread's window it is
    /// posted. A window that loses it with the focus in it "loses the focus,
    /// so that no window has the focus".
    pub(super) fn win_enable_window(&self, vcpu_id: u32, hwnd: u32, enable: bool) -> ApiResult {
        debug!("  [VCPU {}] WinEnableWindow hwnd={} enable={}", vcpu_id, hwnd, enable);
        let pfn = {
            let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return ApiResult::Normal(0) };
            let mut repaint = false;
            let mut changed = false;
            if let Some(win) = wm.get_window_mut(hwnd) {
                let before = win.style;
                if enable {
                    win.style &= !WS_DISABLED;
                } else {
                    win.style |= WS_DISABLED;
                }
                // A built-in control redraws itself on WM_ENABLE (a
                // disabled button's label is greyed): Warpine paints
                // them, so it repaints one whose state changed.
                changed = win.style != before;
                repaint = changed && win.class_name.starts_with("WC_");
            }
            if repaint {
                wm.invalidate_window_only(hwnd);
                wm.enable_parts(hwnd);
            }
            if !changed { return ApiResult::Normal(1); }
            let focus = wm.focus_hwnd();
            if !enable && focus != 0 && wm.is_same_or_descendant(focus, hwnd) { wm.put_focus(0); }
            if wm.elsewhere(vcpu_id, hwnd).is_some() {
                wm.post_msg(hwnd, WM_ENABLE, enable as u32, 0);
                return ApiResult::Normal(1);
            }
            wm.own_proc(hwnd)
        };
        if pfn == 0 { return ApiResult::Normal(1); }
        let step = CallStep::send(pfn, hwnd, WM_ENABLE, u32::from(enable), 0);
        self.start_chain(super::pm_hook::CallChain::new(vcpu_id, vec![step], false, super::pm_hook::ChainThen::Return(1)))
    }

    /// WinQueryWindowText: the window's text in its queue's codepage.
    pub(super) fn win_query_window_text(&self, vcpu_id: u32, hwnd: u32, cch_max: usize, buffer_ptr: GuestPtr) -> ApiResult {
        // A window that is none gets the error and an empty string.
        let process_cp = self.process_codepage();
        let (cp, text) = match self.checked_hwnd(vcpu_id, hwnd, false) {
            Some(mut wm) => (wm.queue_codepage(hwnd).unwrap_or(process_cp), wm.text_asked(hwnd)),
            None => (process_cp, String::new()),
        };
        // A window with a procedure of the program's gives its text
        // itself (ADR-0209).
        if let Some(r) = self.query_text_through_proc(vcpu_id, hwnd, cch_max, buffer_ptr) { return r; }
        match self.write_text_out(buffer_ptr, cch_max, &super::codepage::cp_encode(&text, cp), cp) {
            Some(n) => ApiResult::Normal(n),
            None => self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS),
        }
    }

    /// WinSetWindowText: the window's text, read in its queue's codepage.
    pub(super) fn win_set_window_text(&self, vcpu_id: u32, hwnd: u32, psz_text: GuestPtr) -> ApiResult {
        // check only: the text is read from guest memory first;
        // set_window_text looks the window up again under its lock.
        if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
        let (class, style) = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .map_or_else(Default::default, |w| (w.class_name.clone(), w.style));
        let text = self.control_text_at(&class, style, psz_text, self.window_codepage(hwnd));
        // Through the window's procedure, when it has one of the
        // program's (ADR-0209); else set here.
        if let Some(r) = self.set_text_through_proc(vcpu_id, hwnd, &text) { return r; }
        self.set_window_text(hwnd, text);
        ApiResult::Normal(1)
    }

    /// `WinSetWindowText`: the window's text (a frame's in its title bar,
    /// a combination box's or spin button's in its field).
    pub(super) fn set_window_text(&self, hwnd: u32, text: String) {
        // Read before the window manager's lock (ADR-0191 rule 5).
        let process_cp = self.process_codepage();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let target = wm.text_window(hwnd);
        let cp = wm.queue_codepage(target).unwrap_or(process_cp);
        let text = wm.get_window(target).map_or_else(|| text.clone(), |w| super::pm_entry::within_limit(w, &text, cp));
        // A FCF_TASKLIST frame's switch entry follows its title (PM Guide:
        // the Window List shows the frame's title; round five P2).
        // The frame named, not its title bar the text goes to.
        if wm.is_frame_window(hwnd) {
            let cp = wm.queue_codepage(hwnd).unwrap_or(process_cp);
            let bytes = super::codepage::cp_encode(&text, cp);
            wm.switch_list.retitle_frame(hwnd, bytes, text.clone());
        }
        let (mut entry_field, mut shows_it) = (false, false);
        let tells = wm.text_change_code(hwnd, target).filter(|_| wm.get_window(target).is_some_and(|w| w.text != text));
        if let Some(win) = wm.get_window_mut(target) {
            win.text = text;
            entry_field = win.class_name == "WC_ENTRYFIELD";
            if entry_field { win.mle.changed = true; }
            shows_it = win.visible && matches!(win.class_name.as_str(), "WC_STATIC" | "WC_BUTTON");
        }
        // Text and buttons draw themselves again: a dialog's status line
        // kept its first text until something uncovered it (found
        // 2026-12-25 by System Setup's Input page).
        if shows_it { wm.invalidate_window_only(target); }
        wm.mark_dirty(hwnd); // VDR-B4: title bar text changed
        if target != hwnd { wm.mark_dirty(target); }
        drop(wm);
        self.static_text_changed(target);
        // The field of a combination box / spin button shows it, and so
        // does an entry field of its own: its caret and scroll position
        // were the old text's, and it painted that until its next input
        // (found 2026-12-18 by System Setup's Keyboard page).
        if target != hwnd || entry_field {
            self.set_field_text_done(target);
        }
        if let Some(code) = tells { self.shared.window_mgr.lock_or_recover().notify_owner(hwnd, code, hwnd); }
    }

    /// A text output of at most `cch_max` bytes, its NUL included, at
    /// `buf` (ADR-0193 rule 6): `text`, of codepage `cp`, cut to fit after a
    /// whole character and written in one piece.
    /// The bytes copied, NUL not counted; `None` when the buffer cannot
    /// take them. Nothing is written for a buffer of no bytes.
    pub(super) fn write_text_out(&self, buf: GuestPtr, cch_max: usize, text: &[u8], cp: u32) -> Option<u32> {
        if cch_max == 0 { return Some(0); }
        let n = if text.len() < cch_max { text.len() } else { super::codepage::whole_characters(&text[..cch_max - 1], cp) };
        let mut out = text[..n].to_vec();
        out.push(0);
        self.write_bytes_at(buf, &out)?;
        Some(n as u32)
    }

    /// WinSetWindowUShort: a 16-bit window word, or one of the QWS_* values.
    pub(super) fn win_set_window_ushort(&self, vcpu_id: u32, hwnd: u32, index: i32, value: u16) -> ApiResult {
        let Some(mut wm) = self.checked_window_word(vcpu_id, hwnd, index, 2) else { return ApiResult::Normal(0) };
        let wm_is_frame = wm.is_frame_window(hwnd);
        if let Some(win) = wm.get_window_mut(hwnd) {
            // QWS_ID changes the window's identity; a frame's
            // QWS_FLAGS is its state, not changed by a write (Warpine's
            // own, unverified) but for FF_DLGDISMISSED, which "must be
            // reset" before a dismissed dialog runs again (WinDismissDlg).
            if index == QWS_ID { win.id = value as u32; }
            else if index == QWS_FLAGS && wm_is_frame { win.dialog_dismissed = value & FF_DLGDISMISSED != 0; }
            else if index != QWS_FLAGS || !wm_is_frame { win.words.set_short(index, value); }
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    /// A text cut to a buffer ends after a whole character, its NUL after
    /// it: half of one was shown as another by the next that read it.
    #[test]
    fn a_text_is_cut_after_a_whole_character() {
        use super::super::guest_ptr::GuestPtr;
        const AT: u32 = 0x3000;
        let l = super::super::Loader::new_mock();
        for (cp, text, room, whole) in [(932, &b"A\x93\xFA\x96\x7B"[..], 5, 3), (932, b"A\x93\xFA\x96\x7B", 6, 5), (1208, "é日".as_bytes(), 5, 2), (437, b"ABC", 3, 2)] {
            l.guest_write_bytes(AT, &[0xEE; 8]).unwrap();
            assert_eq!(l.write_text_out(GuestPtr::narrow(AT), room, text, cp), Some(whole as u32), "{cp} {room}");
            let mut want = text[..whole].to_vec();
            want.extend([0, 0xEE]);
            assert_eq!(l.guest_read_bytes(AT, whole + 2).unwrap(), want);
        }
    }

    use std::sync::atomic::Ordering;
    use super::super::pm_win::tests::{ORD_WIN_QUERY_WINDOW_USHORT,
        ORD_WIN_SET_WINDOW_USHORT, call_pmwin, minmax_window, window_with_entry, write_stack};
    use super::super::constants::*;
    use super::super::pm_structs::WNDPARAMS_32;
    const WNDPARAMS_BYTES: u32 = WNDPARAMS_32.size;
    const WNDPARAMS_CCH_TEXT: u32 = WNDPARAMS_32.cch_text;
    use super::super::mutex_ext::MutexExt;
    use super::super::pm_error::error_id;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};

    const ORD_WIN_GET_LAST_ERROR: u32 = 753;
    const ORD_WIN_IS_WINDOW_VISIBLE: u32 = 775;
    const ORD_WIN_QUERY_WINDOW: u32 = 834;
    const ORD_WIN_QUERY_WINDOW_PTR: u32 = 839;
    const ORD_WIN_QUERY_WINDOW_TEXT_LENGTH: u32 = 842;
    const ORD_WIN_QUERY_WINDOW_ULONG: u32 = 843;
    const ORD_WIN_SET_OWNER: u32 = 864;
    const ORD_WIN_SET_PARENT: u32 = 865;
    const ORD_WIN_SET_WINDOW_PTR: u32 = 876;

    /// A handle that is no window.
    const BAD_HWND: u32 = 0xDEAD;

    fn call(loader: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
        match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {} returned {:?}", ordinal, other),
        }
    }

    fn last_error(loader: &Loader) -> u32 {
        call(loader, ORD_WIN_GET_LAST_ERROR, &[MOCK_HAB])
    }

    /// A frame on the desktop with a client, a child of the client and a
    /// second frame: (frame, client, child, frame2).
    fn tree(loader: &Loader) -> (u32, u32, u32, u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(850);
        wm.tid_to_hmq.insert(0, hmq);
        wm.register_class("App".into(), 0x1234, 0);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        let child = wm.create_window("App".into(), client, hmq);
        let frame2 = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client2 = wm.create_window("App".into(), frame2, hmq);
        wm.frame_to_client.insert(frame, client);
        wm.frame_to_client.insert(frame2, client2);
        for h in [frame, client, child, frame2, client2] {
            wm.get_window_mut(h).unwrap().visible = true;
        }
        wm.z_push_top(frame);
        wm.z_push_top(frame2);
        (frame, client, child, frame2)
    }

    fn call_result(loader: &Loader, ordinal: u32, args: &[u32]) -> ApiResult {
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rsp = 0x1000;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(0x1004 + i as u32 * 4, a).unwrap();
        }
        loader.handle_pmwin_call(&mut vcpu, 0, ordinal)
    }

    /// The words of a window are bytes of one area for every call; the
    /// procedure is reached by `WinSetWindowULong` too, and a frame's
    /// focus word is the window it remembers.
    #[test]
    fn window_words_are_one_area_whichever_call_reads_them() {
        const SET_LONG: u32 = 878;
        let loader = Loader::new_mock();
        let (frame, client, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().set_class_window_data("App", 8);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_USHORT, &[child, 0, 0x1122]), 1);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_USHORT, &[child, 2, 0x3344]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_ULONG, &[child, 0]), 0x3344_1122);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[child, 4, 0xAABB_CCDD]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_USHORT, &[child, 6]), 0xAABB);
        assert_eq!(call(&loader, SET_LONG, &[child, QWP_PFNWP as u32, 0x5678]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[child, QWP_PFNWP as u32]), 0x5678, "the procedure");
        assert_eq!(call(&loader, SET_LONG, &[frame, QWL_HWNDFOCUSSAVE as u32, client]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().focus_saved, client);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_ULONG, &[frame, QWL_HWNDFOCUSSAVE as u32]), client);
        assert_eq!(call(&loader, SET_LONG, &[frame, QWL_HWNDFOCUSSAVE as u32, BAD_HWND]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_ULONG, &[frame, QWL_HWNDFOCUSSAVE as u32]), 0, "no such window");
    }

    /// No window is its own owner, itself or by those between: a key its
    /// owners pass on would come round again. A client given another
    /// parent is its old frame's client no more.
    #[test]
    fn owners_make_no_circle_and_a_client_moved_away_is_none() {
        let loader = Loader::new_mock();
        let (frame, client, child, frame2) = tree(&loader);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[client, frame]), 1);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[child, client]), 1);
        for (h, owner) in [(frame, frame), (frame, child)] {
            assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[h, owner]), 0);
            assert_eq!(last_error(&loader), error_id(0x8, PMERR_INVALID_HWND));
        }
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[client, frame2, 0]), 1);
        assert!(!loader.shared.window_mgr.lock_or_recover().frame_to_client.contains_key(&frame));
    }

    /// WinSetWindowText, WinQueryWindowText and WinQueryWindowTextLength on
    /// a window with a procedure of the program's send it its parameters
    /// (ADR-0209); the chain's end frees the block and gives the API's
    /// result. Another thread's window gets them as a send across threads
    /// (round thirteen P2: it was read and set directly).
    #[test]
    fn a_windows_text_goes_through_its_procedure() {
        use super::super::pm_hook::{CallStep, ChainEnd};
        let loader = Loader::new_mock();
        let (_, _, child, _) = tree(&loader);
        assert_eq!(loader.params_proc(child), Some(0x1234));
        // Thread 7 asking thread 0's window: across threads.
        let Some(ApiResult::CallChain(across)) = loader.set_text_through_proc(7, child, "Hi") else { panic!("a chain") };
        assert!(across.inter_thread_send, "WinInSendMsg TRUE in its procedure");
        loader.end_chain_state(&across);
        let Some(ApiResult::CallChain(own)) = loader.set_text_through_proc(0, child, "Hi") else { panic!("a chain") };
        assert!(!own.inter_thread_send, "its own thread's");
        loader.end_chain_state(&own);
        let psz = loader.alloc_zeroed(32).unwrap();
        loader.guest_write_bytes(psz, b"Hi\0").unwrap();
        let read3 = |chain: &super::super::pm_hook::CallChain| {
            let Some(CallStep::Guest { proc_addr, args, .. }) = chain.steps.front() else { panic!("no guest step") };
            assert_eq!((*proc_addr, args[0], args[3]), (0x1234, child, 0));
            let block = args[2];
            (args[1], block, [0, 4, 8].map(|o| loader.guest_read::<u32>(block + o).unwrap()))
        };

        // WinSetWindowText: the text behind the block, the procedure's BOOL.
        let ApiResult::CallChain(mut chain) = call_result(&loader, 877, &[child, psz]) else { panic!("no chain") };
        let (msg, block, [status, cch, text]) = read3(&chain);
        assert_eq!((msg, status, cch, text), (WM_SETWINDOWPARAMS, WPM_TEXT, 2, block + WNDPARAMS_BYTES));
        assert_eq!(loader.guest_read_bytes(text, 3).unwrap(), b"Hi\0");
        chain.last = 0;
        assert!(matches!(loader.finish_chain(&chain), ChainEnd::Return(0)), "a refusal is FALSE");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(child).unwrap().text, "", "nothing set by Warpine");

        // WinQueryWindowText: the program's buffer, emptied, its string's length.
        let buf = loader.alloc_zeroed(16).unwrap();
        loader.guest_write_bytes(buf, b"stale").unwrap();
        let ApiResult::CallChain(chain) = call_result(&loader, 841, &[child, 4, buf]) else { panic!("no chain") };
        let (msg, _, [status, cch, text]) = read3(&chain);
        assert_eq!((msg, status, cch, text), (WM_QUERYWINDOWPARAMS, WPM_TEXT, 4, buf));
        assert_eq!(loader.guest_read::<u8>(buf).unwrap(), 0, "emptied first");
        loader.guest_write_bytes(buf, b"abcdef").unwrap(); // a procedure writing past cchText
        assert!(matches!(loader.finish_chain(&chain), ChainEnd::Return(3)));
        assert_eq!(loader.guest_read_bytes(buf, 4).unwrap(), b"abc\0", "cut and ended within the buffer");

        // WinQueryWindowTextLength: the cchText the procedure gave back.
        let ApiResult::CallChain(chain) = call_result(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[child]) else { panic!("no chain") };
        let (msg, block, [status, _, _]) = read3(&chain);
        assert_eq!((msg, status), (WM_QUERYWINDOWPARAMS, WPM_CCHTEXT));
        loader.guest_write::<u32>(block + WNDPARAMS_CCH_TEXT, 42).unwrap();
        assert!(matches!(loader.finish_chain(&chain), ChainEnd::Return(42)));

        // A built-in window, not subclassed: set at once.
        let field = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            wm.create_window("WC_ENTRYFIELD".into(), child, hmq)
        };
        assert_eq!(loader.params_proc(field), None);
        assert!(matches!(call_result(&loader, 877, &[field, psz]), ApiResult::Normal(1)));
    }

    /// A slider and a value set give the data they were made with; a
    /// circular slider's flags stay with the query and go with the set.
    #[test]
    fn control_data_is_given_back() {
        let loader = Loader::new_mock();
        let (_, _, child, _) = tree(&loader);
        let make = |class: &str, ctl: &[u8]| {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.get_window(child).unwrap().hmq;
            let h = wm.create_window(class.into(), child, hmq);
            wm.build_slider_or_valueset(h, ctl);
            h
        };
        let sldc = [12u8, 0, 0, 0, 6, 0, 20, 0, 3, 0, 0, 0];
        let vsc = [8u8, 0, 0, 0, 2, 0, 4, 0];
        let wp = loader.alloc_zeroed(WNDPARAMS_BYTES + 32).unwrap();
        let out = wp + WNDPARAMS_BYTES;
        let ask = |h: u32, status: u32, room: u32, to: u32| {
            for (o, v) in [(0, status), (4, 0), (8, 0), (12, 77), (16, 0), (20, room), (24, to)] { loader.guest_write::<u32>(wp + o, v).unwrap(); }
            let rc = loader.window_params_default(h, WM_QUERYWINDOWPARAMS, wp);
            (rc, loader.guest_read::<u32>(wp).unwrap(), loader.guest_read::<u32>(wp + 20).unwrap())
        };
        for (h, ctl) in [(make("WC_SLIDER", &sldc), &sldc[..]), (make("WC_VALUESET", &vsc), &vsc[..])] {
            let n = ctl.len() as u32;
            assert_eq!(ask(h, WPM_CBCTLDATA, 0, 0), (Some(1), 0, n));
            assert_eq!(ask(h, WPM_CTLDATA | WPM_CBCTLDATA, n, out), (Some(1), 0, n));
            assert_eq!(loader.guest_read_bytes(out, n as usize).unwrap(), ctl);
            assert_eq!(ask(h, WPM_CTLDATA, n - 1, out), (Some(0), WPM_CTLDATA, n - 1), "a buffer too small");
            assert_eq!(ask(h, WPM_CTLDATA, n, 0).0, Some(0), "no buffer");
        }
        // A scroll bar's as it stands: the range, the position, the sizes.
        let bar = make("WC_SCROLLBAR", &[]);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(bar).unwrap().scrollbar =
            super::super::pm_scrollbar::ScrollBarState { pos: 3, first: 1, last: 9, thumb_size: Some((5, 20)), held: None };
        assert_eq!(ask(bar, WPM_CTLDATA | WPM_CBCTLDATA, SBCDATA_SIZE, out), (Some(1), 0, SBCDATA_SIZE));
        assert_eq!(loader.guest_read_bytes(out, SBCDATA_SIZE as usize).unwrap(), [14, 0, 0, 0, 1, 0, 9, 0, 3, 0, 5, 0, 20, 0]);
        let dial = make("WC_CIRCULARSLIDER", &[]);
        assert_eq!(ask(dial, WPM_CCHTEXT, 0, 0), (Some(1), WPM_CCHTEXT, 0));
        loader.guest_write_bytes(out, b"Dial").unwrap();
        for (o, v) in [(0, WPM_TEXT), (4, 4), (8, out)] { loader.guest_write::<u32>(wp + o, v).unwrap(); }
        assert_eq!(loader.window_params_default(dial, WM_SETWINDOWPARAMS, wp), Some(1));
        assert_eq!(loader.guest_read::<u32>(wp).unwrap(), 0);
    }

    /// The default processing (ADR-0209): WM_SETWINDOWPARAMS sets the text
    /// of WPM_TEXT, read at most `cchText` bytes; WM_QUERYWINDOWPARAMS gives
    /// it cut to `cchText`, its length for WPM_CCHTEXT, and no presentation
    /// parameters or control data; any other message is not its own.
    #[test]
    fn window_parameters_default_to_the_windows_text() {
        let loader = Loader::new_mock();
        let (_, _, child, _) = tree(&loader);
        let wp = loader.alloc_zeroed(WNDPARAMS_BYTES + 16).unwrap();
        let text = wp + WNDPARAMS_BYTES;
        let put = |status: u32, cch: u32, psz: u32| {
            for (o, v) in [(0, status), (4, cch), (8, psz), (12, 77), (20, 77)] { loader.guest_write::<u32>(wp + o, v).unwrap(); }
        };
        assert_eq!(loader.window_params_default(child, WM_PAINT, wp), None);
        loader.guest_write_bytes(text, b"Warpine").unwrap();
        put(WPM_TEXT, 4, text);
        assert_eq!(loader.window_params_default(child, WM_SETWINDOWPARAMS, wp), Some(1));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(child).unwrap().text, "Warp", "cchText's bytes");
        put(WPM_CTLDATA, 4, text);
        assert_eq!(loader.window_params_default(child, WM_SETWINDOWPARAMS, wp), Some(0), "no text: nothing to set");

        put(WPM_CCHTEXT | WPM_CBPRESPARAMS | WPM_CBCTLDATA, 0, 0);
        assert_eq!(loader.window_params_default(child, WM_QUERYWINDOWPARAMS, wp), Some(1));
        let got = [4, 12, 20].map(|o| loader.guest_read::<u32>(wp + o).unwrap());
        assert_eq!(got, [4, 0, 0]);
        assert_eq!(loader.guest_read::<u32>(wp).unwrap(), 0, "each flag cleared as it was answered");
        put(WPM_TEXT, 3, text);
        assert_eq!(loader.window_params_default(child, WM_QUERYWINDOWPARAMS, wp), Some(1));
        assert_eq!(loader.guest_read_bytes(text, 3).unwrap(), b"Wa\0");
        assert_eq!(loader.guest_read::<u32>(wp + WNDPARAMS_CCH_TEXT).unwrap(), 2, "the bytes copied");
        assert_eq!(loader.window_params_default(child, WM_QUERYWINDOWPARAMS, 0), Some(0), "no block");
    }

    /// WinDefWindowProc keeps no text for a window of a program's class
    /// (the PM Reference's default processing, ADR-0209): its set is
    /// FALSE, its query FALSE with the sizes 0. A frame answers as the
    /// built-in frame class does, with its title.
    #[test]
    fn a_program_windows_default_keeps_no_text() {
        let loader = Loader::new_mock();
        let (frame, _, child, _) = tree(&loader);
        let wp = loader.alloc_zeroed(WNDPARAMS_BYTES + 8).unwrap();
        let text = wp + WNDPARAMS_BYTES;
        loader.guest_write_bytes(text, b"new\0").unwrap();
        for (o, v) in [(0, WPM_TEXT), (4, 3), (8, text)] { loader.guest_write::<u32>(wp + o, v).unwrap(); }
        assert_eq!(loader.window_params_plain_default(child, WM_SETWINDOWPARAMS, wp), Some(0));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(child).unwrap().text, "");
        for (o, v) in [(0, WPM_CCHTEXT), (4, 9), (12, 9), (20, 9)] { loader.guest_write::<u32>(wp + o, v).unwrap(); }
        assert_eq!(loader.window_params_plain_default(child, WM_QUERYWINDOWPARAMS, wp), Some(0));
        assert_eq!([4, 12, 20].map(|o| loader.guest_read::<u32>(wp + o).unwrap()), [0, 0, 0]);
        assert_eq!(loader.window_params_plain_default(child, WM_PAINT, wp), None);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().text = "Title".into();
        loader.guest_write::<u32>(wp, WPM_CCHTEXT).unwrap();
        assert_eq!(loader.window_params_plain_default(frame, WM_QUERYWINDOWPARAMS, wp), Some(1), "a frame's title");
        // A WE program's WNDPARAMS in the reservation area: the sizes
        // zeroed where it is, at its width (round thirty-four).
        {
            use crate::loader::guest_ptr::GuestPtr;
            let l = &loader;
            l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
            assert!(l.enable_we_pool());
            let mut far = 0u64;
            assert_eq!(l.ext_alloc_mem(0x4000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { far = v; true }), NO_ERROR);
            let lay = l.wndparams_layout();
            l.write_bytes_at(GuestPtr::wide(far), &[9; 64]).unwrap();
            assert_eq!(l.with_builtin_mparams(far, 0, |a, _| l.window_params_plain_default(child, WM_QUERYWINDOWPARAMS, a)), Some(Some(0)));
            for off in [lay.cch_text, lay.cb_pres_params, lay.cb_ctl_data] {
                assert_eq!(l.u32_at(GuestPtr::wide(far), u64::from(off)), Some(0), "{off}");
            }
        }
        assert_eq!(loader.guest_read::<u32>(wp + WNDPARAMS_CCH_TEXT).unwrap(), 5);
    }

    #[test]
    fn a_window_is_visible_only_when_all_its_parents_are() {
        let loader = Loader::new_mock();
        let (frame, client, child, _) = tree(&loader);
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[child]), 1);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().visible = false;
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[child]), 0, "the frame is hidden");
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[client]), 0);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().visible = true;
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().visible = false;
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[child]), 0, "its own bit");
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[client]), 1);
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[BAD_HWND]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    #[test]
    fn text_length_counts_bytes_without_the_null() {
        let loader = Loader::new_mock();
        let (frame, _, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().text = "Grüße".into();
        // A window without a procedure of the program's: counted here, not
        // asked of it (ADR-0209).
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().pfn_wp = 0;
        // CP850: one byte per character.
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[frame]), 5);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[child]), 0, "no text");
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_TEXT_LENGTH, &[BAD_HWND]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    #[test]
    fn set_parent_moves_a_window_in_the_tree_and_the_z_order() {
        let loader = Loader::new_mock();
        let (frame, client, child, frame2) = tree(&loader);
        let client2 = loader.shared.window_mgr.lock_or_recover().frame_to_client[&frame2];
        // A child moves to another client, on top of its new siblings.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[child, client2, 1]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[child, QW_PARENT as u32]), client2);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[client2, QW_TOP as u32]), child);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[client, QW_TOP as u32]), 0, "left the old parent");
        // A frame made a child leaves the Z-order; back on the desktop it is a
        // main window again, raised.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame2, client, 0]), 1);
        assert!(!loader.shared.window_mgr.lock_or_recover().z_order.contains(&frame2));
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame2, HWND_DESKTOP, 1]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().z_order.last(), Some(&frame2));
        // An object window is never visible.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame2, HWND_OBJECT, 1]), 1);
        assert!(!loader.shared.window_mgr.lock_or_recover().z_order.contains(&frame2));
        assert_eq!(call(&loader, ORD_WIN_IS_WINDOW_VISIBLE, &[frame2]), 0);
        // Not under itself or a descendant; not under a bad handle.
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame, client, 1]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame, frame, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[frame, BAD_HWND, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_PARENT, &[BAD_HWND, HWND_DESKTOP, 1]), 0);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[frame, QW_PARENT as u32]), HWND_DESKTOP, "unchanged");
    }

    #[test]
    fn set_owner_changes_and_clears_the_owner() {
        let loader = Loader::new_mock();
        let (frame, _, child, frame2) = tree(&loader);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[frame2, frame]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[frame2, QW_OWNER as u32]), frame);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[frame2, 0]), 1, "disowned");
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW, &[frame2, QW_OWNER as u32]), 0);
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[child, BAD_HWND]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, ORD_WIN_SET_OWNER, &[BAD_HWND, frame]), 0);
    }

    #[test]
    fn window_ptr_shares_the_window_words_and_reaches_the_window_procedure() {
        let loader = Loader::new_mock();
        let (_, client, _, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().set_class_window_data("App", 8);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[client, 4, 0x0012_3400]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[client, 4]), 0x0012_3400);
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_ULONG, &[client, 4]), 0x0012_3400, "same words");
        // QWP_PFNWP: the window procedure.
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[client, QWP_PFNWP as u32]), 0x1234);
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[client, QWP_PFNWP as u32, 0x5678]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(client).unwrap().pfn_wp, 0x5678);
        // Past cbWindowData - 4, or another reserved index: out of range.
        for index in [5i32, 8, QWL_STYLE] {
            assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[client, index as u32]), 0, "{index}");
            assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_PARAMETER_OUT_OF_RANGE));
            assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[client, index as u32, 1]), 0, "{index}");
            assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_PARAMETER_OUT_OF_RANGE));
        }
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[BAD_HWND, 0]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[BAD_HWND, QWP_PFNWP as u32, 1]), 0);
        assert_eq!(last_error(&loader), error_id(SEVERITY_ERROR, PMERR_INVALID_HWND));
    }

    const ORD_WIN_SUBCLASS_WINDOW: u32 = 929;

    /// Subclassing a built-in control hands out the built-in procedure,
    /// which the subclass calls to pass messages on; setting it back makes
    /// the control plain built-in again.
    #[test]
    fn built_in_controls_subclass_onto_their_own_procedure() {
        let loader = Loader::new_mock();
        let (frame, client, _, _) = tree(&loader);
        let builtin = loader.builtin_window_proc();
        assert_ne!(builtin, 0);
        let field = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let f = wm.create_window("WC_ENTRYFIELD".into(), client, hmq);
            let w = wm.get_window_mut(f).unwrap();
            (w.cx, w.cy, w.visible, w.style) = (100, 20, true, WS_VISIBLE | WS_TABSTOP);
            f
        };
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[field, QWP_PFNWP as u32]), builtin, "unsubclassed");
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[field, 0x7000]), builtin, "the old procedure");
        assert_eq!(call(&loader, ORD_WIN_QUERY_WINDOW_PTR, &[field, QWP_PFNWP as u32]), 0x7000);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert!(wm.builtin_control_descendants(client).contains(&field), "still painted and hit as a control");
        }
        // The subclass passes a typed character on: the field takes it.
        loader.set_focus_window(field);
        let r = loader.wrp_builtin_window_proc(field, WM_CHAR, KC_CHAR, u32::from(b'x'));
        assert!(matches!(r, ApiResult::Normal(_)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(field).unwrap().text, "x");
        // Back to the built-in procedure: no procedure of its own again.
        assert_eq!(call(&loader, ORD_WIN_SET_WINDOW_PTR, &[field, QWP_PFNWP as u32, builtin]), 1);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(field).unwrap().pfn_wp, 0);
        // A standard frame (no procedure of its own, as WinCreateStdWindow
        // makes it) is built-in too; an application window is not.
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame).unwrap().pfn_wp = 0;
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[frame, 0x7100]), builtin);
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[client, 0x7200]), 0x1234);
        assert_eq!(call(&loader, ORD_WIN_SUBCLASS_WINDOW, &[client, builtin]), 0x7200);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(client).unwrap().pfn_wp, builtin,
                   "an application window keeps whatever it is given");
    }

    /// WinDefWindowProc sends WM_CHAR on to the window's owner (a key a
    /// control does not use reaches its dialog); without an owner, FALSE.
    #[test]
    fn def_window_proc_passes_keys_to_the_owner() {
        let loader = Loader::new_mock();
        let (_, client, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = client;
        match loader.def_window_proc(0, child, WM_CHAR, KC_CHAR, u32::from(b'q')) {
            ApiResult::Callback { wnd_proc, hwnd, msg, mp2, .. } => {
                assert_eq!((wnd_proc, hwnd, msg, mp2), (0x1234, client, WM_CHAR, u64::from(b'q')));
            }
            other => panic!("{other:?}"),
        }
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = 0;
        assert!(matches!(loader.def_window_proc(0, child, WM_CHAR, KC_CHAR, 0), ApiResult::Normal(0)));
    }

    /// The direct-manipulation messages (WM_BEGINDRAG, WM_ENDDRAG,
    /// WM_CONTEXTMENU) go on to the owner the same way (ADR-0068).
    #[test]
    fn def_window_proc_passes_drags_and_context_menus_to_the_owner() {
        use super::super::pm_drag::{WM_BEGINDRAG, WM_ENDDRAG};
        use super::super::pm_input::WM_CONTEXTMENU;
        let loader = Loader::new_mock();
        let (_, client, child, _) = tree(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = client;
        for msg in [WM_BEGINDRAG, WM_ENDDRAG, WM_CONTEXTMENU] {
            match loader.def_window_proc(0, child, msg, 0x0005_0004, 1) {
                ApiResult::Callback { wnd_proc, hwnd, msg: m, mp1, mp2, .. } => {
                    assert_eq!((wnd_proc, hwnd, m, mp1, mp2), (0x1234, client, msg, 0x0005_0004, 1));
                }
                other => panic!("{other:?}"),
            }
        }
        loader.shared.window_mgr.lock_or_recover().get_window_mut(child).unwrap().owner = 0;
        assert!(matches!(loader.def_window_proc(0, child, WM_CONTEXTMENU, 0, 1), ApiResult::Normal(0)));
    }

    /// Tab reaching a client's WinDefWindowProc from one of its controls
    /// moves the focus into a dialog embedded in it instead of going on to
    /// the owner (ADR-0069); Shift+Tab goes back; other keys go on.
    #[test]
    fn def_window_proc_tabs_into_an_embedded_dialog() {
        use super::super::pm_types::WindowManager;
        let loader = Loader::new_mock();
        let (_, client, _, _) = tree(&loader);
        let (entry, inner) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let mut make = |class: &str, parent: u32| {
                let h = wm.create_window(class.into(), parent, hmq);
                let w = wm.get_window_mut(h).unwrap();
                (w.visible, w.style, w.cx, w.cy, w.owner) = (true, WS_VISIBLE | WS_TABSTOP, 50, 20, parent);
                h
            };
            let entry = make("WC_ENTRYFIELD", client);
            let dlg = make(WindowManager::DIALOG_CLASS, client);
            let inner = make("WC_ENTRYFIELD", dlg);
            wm.start_focus(entry);
            (entry, inner)
        };
        let tab = |vk: u32, shift: u32| (KC_VIRTUALKEY | shift, vk << WM_CHAR_VKEY_SHIFT);
        let (mp1, mp2) = tab(VK_TAB, 0);
        assert!(matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), inner);
        let (mp1, mp2) = tab(VK_BACKTAB, KC_SHIFT);
        loader.shared.window_mgr.lock_or_recover().start_focus(entry);
        assert!(matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().focus_hwnd(), inner, "wraps backwards");
        // A key release, and another key, are not Tab.
        let (mp1, mp2) = tab(VK_TAB, KC_KEYUP);
        assert!(!matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
        let (mp1, mp2) = tab(VK_ENTER, 0);
        assert!(!matches!(loader.def_window_proc(0, client, WM_CHAR, mp1, mp2), ApiResult::Normal(1)));
    }

    /// Focus changes post WM_SETFOCUS to windows with a procedure of their
    /// own: FALSE to the one losing it, TRUE to the one gaining it.
    #[test]
    fn focus_changes_post_wm_setfocus() {
        let loader = Loader::new_mock();
        let (_, client, child, _) = tree(&loader);
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.set_focus(client);
        let hmq = wm.tid_to_hmq[&0];
        wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
        wm.set_focus(child);
        let msgs: Vec<(u32, u32, u32)> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_SETFOCUS).map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
        assert_eq!(msgs, vec![(client, child, 0), (child, client, 1)]);
    }

    /// Window text is converted with the codepage of the window's message
    /// queue, not the process codepage.
    #[test]
    fn test_window_text_uses_the_queue_codepage() {
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let (frame, client, _, entry) = window_with_entry(&loader);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.find_hmq_for_hwnd(client).unwrap();
            wm.get_mq(hmq).unwrap().lock_or_recover().codepage = 932;
        }
        let mut vcpu = MockVcpu::new();
        // "日本" in CP932.
        let (text, buf) = (0x13400u32, 0x13500u32);
        for (i, b) in [0x93u8, 0xFA, 0x96, 0x7B, 0].iter().enumerate() {
            loader.guest_write::<u8>(text + i as u32, *b).unwrap();
        }
        assert_eq!(call_pmwin(&loader, &mut vcpu, 877, &[frame, text]), 1); // WinSetWindowText
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().text, "日本");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 841, &[frame, 16, buf]), 4); // WinQueryWindowText
        assert_eq!(loader.guest_read_bytes(buf, 5).unwrap(), vec![0x93, 0xFA, 0x96, 0x7B, 0]);
        assert_eq!(loader.window_codepage(entry), 932);
        assert_eq!(loader.thread_codepage(0), 932, "the calling thread's queue");
        assert_eq!(loader.thread_codepage(99), 437, "no queue: the process codepage");
        assert_eq!(loader.window_codepage(0xDEAD), 437);
    }

    /// WinQueryWindowText (ordinal 841) must encode the stored UTF-8 window
    /// title back into the guest's active codepage before writing to guest RAM.
    #[test]
    fn test_win_query_window_text_encodes_to_active_codepage() {
        let loader = Loader::new_mock();
        // Store a window with a non-ASCII title (CP850: é = 0x82)
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window("WC_FRAME".to_string(), 0, 1);
            wm.get_window_mut(h).unwrap().text = "caf\u{00E9}".to_string(); // "café"
            h
        };
        // Switch active codepage to CP850
        loader.shared.active_codepage.store(850, Ordering::Relaxed);

        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let buf_ptr: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        // WinQueryWindowText(hwnd, cchMax=16, pchBuffer)
        write_stack(&loader, esp, &[hwnd, 16, buf_ptr]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 841);
        assert!(matches!(result, ApiResult::Normal(4))); // "café" = 4 bytes in CP850

        // CP850: 'c'=0x63, 'a'=0x61, 'f'=0x66, 'é'=0x82
        assert_eq!(loader.guest_read::<u8>(buf_ptr).unwrap(),     b'c');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(1)).unwrap(), b'a');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(2)).unwrap(), b'f');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(3)).unwrap(), 0x82); // é in CP850
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(4)).unwrap(), 0x00); // NUL terminator
    }

    /// WinQueryWindowText with ASCII-only text must still work after the
    /// codepage-encode path (ASCII encodes identically in all supported CPs).
    #[test]
    fn test_win_query_window_text_ascii_roundtrip() {
        let loader = Loader::new_mock();
        let hwnd = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let h = wm.create_window("WC_FRAME".to_string(), 0, 1);
            wm.get_window_mut(h).unwrap().text = "Hello".to_string();
            h
        };
        let mut vcpu = MockVcpu::new();
        let esp: u32     = 0x1000;
        let buf_ptr: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[hwnd, 16, buf_ptr]);
        let result = loader.handle_pmwin_call(&mut vcpu, 0, 841);
        assert!(matches!(result, ApiResult::Normal(5)));
        assert_eq!(&loader.guest_read::<u8>(buf_ptr).unwrap(),     &b'H');
        assert_eq!(&loader.guest_read::<u8>(buf_ptr.wrapping_add(4)).unwrap(), &b'o');
        assert_eq!(loader.guest_read::<u8>(buf_ptr.wrapping_add(5)).unwrap(),   0x00);
    }

    /// QWS_ID is the window's identity (WinSetWindowUShort changes it) and
    /// QWL_HMQ its message queue.
    #[test]
    fn test_window_words_for_identity_and_queue() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client) = minmax_window(&loader);
        let mut vcpu = MockVcpu::new();
        loader.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().id = FID_CLIENT;
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_USHORT, &[client, QWS_ID as u32]), FID_CLIENT);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_SET_WINDOW_USHORT, &[client, QWS_ID as u32, 77]), 1);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_USHORT, &[client, QWS_ID as u32]), 77);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.find_child_by_id(frame, 77), Some(client));
        let hmq = wm.get_window(client).unwrap().hmq;
        drop(wm);
        assert_ne!(hmq, 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_QUERY_WINDOW_ULONG, &[client, QWL_HMQ as u32]), hmq);
    }

    /// WinSetFocus (860) / WinQueryFocus (817): the focus window defaults to
    /// the active frame's client, can be moved to a control and cleared, and
    /// a bad handle is rejected without changing it.
    #[test]
    fn test_win_set_focus_and_query_focus() {
        let loader = Loader::new_mock();
        let (_frame, client, _owner, entry) = window_with_entry(&loader);
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        // WM_SETFOCUS to the windows with a procedure of their own (posted,
        // the calls being made on no thread here; pm_focus.rs).
        let sent = std::cell::RefCell::new(Vec::new());
        let mut call = |ordinal: u32, args: &[u32]| {
            write_stack(&loader, esp, args);
            match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
                ApiResult::Normal(v) => {
                    let wm = loader.shared.window_mgr.lock_or_recover();
                    let mq = wm.get_mq(wm.thread_queue(0).unwrap()).unwrap();
                    sent.borrow_mut().extend(mq.lock_or_recover().messages.drain(..)
                        .filter(|m| m.msg == super::super::constants::WM_SETFOCUS).map(|m| (m.hwnd, m.mp1, m.mp2)));
                    v
                }
                _ => panic!("expected a plain return value"),
            }
        };
        const HWND_DESKTOP: u32 = 1;
        assert_eq!(call(817, &[HWND_DESKTOP]), client, "default focus: the client");
        assert_eq!(call(860, &[HWND_DESKTOP, entry]), 1);
        assert_eq!(call(817, &[HWND_DESKTOP]), entry);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().key_target(), entry);
        assert_eq!(call(860, &[HWND_DESKTOP, 0xDEAD]), 0, "unknown window");
        assert_eq!(call(817, &[HWND_DESKTOP]), entry, "focus unchanged");
        sent.borrow_mut().clear();
        assert_eq!(call(860, &[HWND_DESKTOP, client]), 1);
        assert_eq!(sent.borrow().as_slice(), &[(client, entry, 1)], "the client told it gained the focus from the entry field");
        assert_eq!(call(817, &[HWND_DESKTOP]), client);
        sent.borrow_mut().clear();
        assert_eq!(call(860, &[HWND_DESKTOP, entry]), 1);
        assert_eq!(sent.borrow().as_slice(), &[(client, entry, 0)], "and that it lost it");
        assert_eq!(call(860, &[HWND_DESKTOP, 0]), 1, "NULLHANDLE clears the focus");
        assert_eq!(call(817, &[HWND_DESKTOP]), client);
        // A desktop window as the new focus: no window gets it.
        assert_eq!(call(860, &[HWND_DESKTOP, entry]), 1);
        assert_eq!(call(860, &[HWND_DESKTOP, HWND_DESKTOP]), 1, "the desktop clears the focus");
        assert_eq!(call(817, &[HWND_DESKTOP]), client);
    }

    /// WinSetActiveWindow has WM_ACTIVATE told to the clients of the frames,
    /// each frame named in it: FALSE to the old active frame's
    /// client, then TRUE to the new one's.
    #[test]
    fn test_win_set_active_window_notifies_the_clients() {
        use super::super::constants::{HWND_DESKTOP, WM_ACTIVATE};
        let loader = Loader::new_mock();
        let (frame, client, _owner, _entry) = window_with_entry(&loader);
        let (frame2, client2, hmq) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = *wm.tid_to_hmq.get(&0).unwrap();
            let frame2 = wm.create_window("App".into(), 0, hmq);
            let client2 = wm.create_window("App".into(), frame2, hmq);
            wm.frame_to_client.insert(frame2, client2);
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.clear();
            (frame2, client2, hmq)
        };
        let mut vcpu = MockVcpu::new();
        assert_eq!(call_pmwin(&loader, &mut vcpu, 851, &[HWND_DESKTOP, frame2]), 1);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.focused_hwnd(), frame2);
        let acts: Vec<_> = wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter()
            .filter(|m| m.msg == WM_ACTIVATE).map(|m| (m.hwnd, m.mp1, m.mp2)).collect();
        assert_eq!(acts, vec![(client, 0, frame), (client2, 1, frame2)]);
    }

    /// WinEnableWindow returns TRUE whenever it updates the state, whatever
    /// the state was before (PM Reference: "enabled state successfully
    /// updated"), and FALSE only for a handle that is no window.
    #[test]
    fn test_win_enable_window_returns_success() {
        use super::super::constants::WS_DISABLED;
        let loader = Loader::new_mock();
        let (_frame, _client, _owner, entry) = window_with_entry(&loader);
        let mut vcpu = MockVcpu::new();
        let disabled = || loader.shared.window_mgr.lock_or_recover()
            .get_window(entry).is_some_and(|w| w.style & WS_DISABLED != 0);
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 1]), 1, "already enabled");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 0]), 1);
        assert!(disabled());
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 0]), 1, "already disabled");
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[entry, 1]), 1);
        assert!(!disabled());
        assert_eq!(call_pmwin(&loader, &mut vcpu, 735, &[0xDEAD, 1]), 0, "no window");
    }

    /// A new text set on an entry field is shown from its start with the
    /// caret behind it: the caret, selection and scroll position of the
    /// old text are not kept (it painted the old text until its next
    /// input).
    #[test]
    fn a_text_set_on_an_entry_field_resets_its_caret_and_scroll() {
        let loader = Loader::new_mock();
        let (_frame, _client, _owner, entry) = window_with_entry(&loader);
        if let Some(w) = loader.shared.window_mgr.lock_or_recover().get_window_mut(entry) {
            w.text = "a long old text".into();
            (w.edit_anchor, w.edit_caret, w.edit_scroll) = (0, 15, 9);
        }
        loader.shared.window_mgr.lock_or_recover().dirty.clear();
        loader.set_window_text(entry, "GR".into());
        let wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(entry).unwrap();
        assert_eq!((w.text.as_str(), w.edit_anchor, w.edit_caret, w.edit_scroll), ("GR", 2, 2, 0));
    }

    /// A field whose text the program changes tells its owner, once a real
    /// change; a static text and the field of a combination box do not.
    #[test]
    fn a_changed_text_is_told_to_the_owner() {
        let loader = Loader::new_mock();
        let (_frame, _client, owner, control) = window_with_entry(&loader);
        let told = |class: &str, text: &str| -> Vec<u32> {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            wm.get_window_mut(control).unwrap().class_name = class.into();
            let mq = wm.find_hmq_for_hwnd(owner).and_then(|h| wm.get_mq(h)).unwrap();
            drop(wm);
            mq.lock_or_recover().messages.clear();
            loader.set_window_text(control, text.into());
            mq.lock_or_recover().messages.iter().filter(|m| m.msg == WM_CONTROL && m.hwnd == owner).map(|m| m.mp1 >> 16).collect()
        };
        assert_eq!(told("WC_ENTRYFIELD", "new"), [EN_CHANGE]);
        assert!(told("WC_ENTRYFIELD", "new").is_empty(), "the same text");
        assert_eq!(told("WC_MLE", "other"), [MLN_CHANGE]);
        assert!(told("WC_STATIC", "label").is_empty());
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        wm.get_window_mut(owner).unwrap().combo = Some(Default::default());
        drop(wm);
        assert!(told("WC_ENTRYFIELD", "chosen").is_empty(), "a part of a combination box");
    }

    /// A new text of a static text or a button is drawn; a hidden one's when
    /// it is shown.
    #[test]
    fn a_text_set_on_a_static_or_a_button_is_drawn() {
        let loader = Loader::new_mock();
        let (_frame, _client, _owner, control) = window_with_entry(&loader);
        for (class, visible) in [("WC_STATIC", true), ("WC_BUTTON", true), ("WC_STATIC", false)] {
            {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let w = wm.get_window_mut(control).unwrap();
                w.class_name = class.into();
                w.visible = visible;
                w.update = Default::default();
            }
            loader.set_window_text(control, "Saved.".into());
            assert_eq!(!loader.shared.window_mgr.lock_or_recover().get_window(control).unwrap().update.is_empty(), visible, "{class}");
        }
    }
}
