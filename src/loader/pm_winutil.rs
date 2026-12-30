// SPDX-License-Identifier: GPL-3.0-or-later
//
// PMWIN utility calls (ADR-0086): national-language string helpers,
// dialog helpers, presentation spaces for painting, the clipboard's owner,
// viewer and format queries, waits, pointers from bitmaps, error
// information, libraries, user message types and min / max positions. `handle_pmwin_call` hands them here.
// Signatures from Open Watcom's `pmwin.h` and the Toolkit's (ADR-0072).

use super::guest_ptr::GuestPtr;
use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_msgqueue::Got;
use super::pm_types::PsOrigin;
use super::ApiResult;
use crate::gui::surface::{DrawOp, Mix};

/// The longest string the string helpers look at.
const MAX_HELPER_STRING: u32 = 64 * 1024;
/// The most points one WinMapDlgPoints call converts.
const MAX_DLG_POINTS: u32 = 64 * 1024;
/// `sizeof(POINTL)`.
const POINTL_SIZE: u32 = 8;
/// The largest pointer WinCreatePointer makes, in pels each way.
const MAX_POINTER_SIZE: u32 = 256;
/// The most user messages and user data types registered.
const MAX_USER_TYPES: usize = 4096;
/// The most fields of one user data type.
const MAX_USER_TYPE_FIELDS: i32 = 256;
/// The fixed part of an ERRINFO (five ULONGs).
const ERRINFO_SIZE: u32 = 20;
/// White, as a pel of a bitmap's surface.
const RGB_WHITE: u32 = 0x00FF_FFFF;
/// `<pmwin.h>`: WinDrawPointer options, the first user data type.
const DP_HALFTONED: u32 = 0x0001;
const DP_INVERTED: u32 = 0x0002;
/// `WinDrawPointer`: draw the mini icon (`<pmwin.h>` `DP_MINI`; the PM
/// Reference names it `DP_MINIICON`, "Bit map of a mini icon").
pub const DP_MINI: u32 = 0x0004;

/// What `WinDrawPointer` draws of pointer image `img` with options `fs`:
/// its size, its pels (ARGB, top row first; alpha 0 clear, else opaque
/// once drawn) and the larger picture for a display scale. With `DP_MINI`
/// the mini icon `mini`, its own pels at every scale (a program's mini
/// icon may be drawn otherwise than its picture); without one the picture
/// reduced to `MINI_SIZE` (its longer side; Warpine's own, unverified),
/// drawn at a scale from the picture or its larger render.
fn drawn_pointer(img: &crate::gui::pointer::PointerImage, mini: Option<&crate::gui::pointer::PointerImage>, fs: u32)
    -> (u32, u32, Vec<u32>, Option<std::sync::Arc<crate::gui::surface::HostImage>>) {
    use crate::gui::assets::rgba_to_argb;
    use crate::loader::pointer_codec::MINI_SIZE;
    let full = rgba_to_argb(&img.rgba);
    let side = img.width.max(img.height);
    if fs & DP_MINI == 0 || (mini.is_none() && side <= MINI_SIZE) {
        return (img.width, img.height, full, img.hi.clone());
    }
    if let Some(m) = mini {
        return (m.width, m.height, rgba_to_argb(&m.rgba), None);
    }
    // The reduced picture comes from the full one, or its larger render,
    // at a scale: the same picture in more detail.
    let larger = img.hi.clone().unwrap_or_else(|| std::sync::Arc::new(crate::gui::surface::HostImage {
        w: img.width, h: img.height, argb: full.clone(),
    }));
    let (w, h) = ((img.width * MINI_SIZE / side).max(1), (img.height * MINI_SIZE / side).max(1));
    let reduced = crate::gui::surface::resample_argb(&full, (img.width as usize, img.height as usize), (w as usize, h as usize))
        .into_iter().map(|p| if p >> 24 < 0x80 { 0 } else { p }).collect();
    (w, h, reduced, Some(larger))
}
const DTYP_USER: i32 = 16384;
const PMERR_MSGID_TOO_SMALL: u32 = 0x104F;
const PMERR_DATATYPE_TOO_SMALL: u32 = 0x1048;
const PMERR_DATATYPE_NOT_UNIQUE: u32 = 0x1046;
const PMERR_ARRAY_TOO_SMALL: u32 = 0x103E;
const PMERR_INV_CODEPAGE: u32 = 0x2052;
const PMERR_INVALID_SRC_CODEPAGE: u32 = 0x101D;
const PMERR_INVALID_DST_CODEPAGE: u32 = 0x101E;
/// What `WinCpTranslateChar` and `WinCpTranslateString` give for a character
/// the code page lacks.
const PM_SUBSTITUTE_BYTE: u8 = 0xFF;
use super::pm_records::{encode_window_pos, parse_window_pos};

impl super::Loader {
    /// A PMWIN utility call, or `None` when `ordinal` is not one.
    pub(super) fn pmwin_util_call(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> Option<ApiResult> {
        // Argument `k` as a pointer at the program's width (ADR-0213
        // stage 5a, `we_pm.rs`).
        let ptr = |k: usize| super::we_exec::pointer(k, read_stack(4 + 4 * k as u64));
        Some(match ordinal {
            893 => {
                // WinUpper(HAB hab, ULONG idcp, ULONG idcc, PSZ psz) -> ULONG: the string in
                // upper case, in place; its length.
                let (cp, psz) = (self.helper_cp(vcpu_id, read_stack(8)), ptr(3));
                let Some(mut text) = self.string_arg(vcpu_id, psz) else { return Some(ApiResult::Normal(0)) };
                // A string it cannot write is left whole: 0 converted.
                if !text.is_empty() {
                    let writable = self.output_ok_at(psz, text.len());
                    super::stubs::map_case_bytes(&mut text, cp);
                    if !writable || self.write_bytes_at(psz, &text).is_none() {
                        return Some(self.pm_fail(vcpu_id, PMERR_INVALID_STRING_PARM));
                    }
                }
                ApiResult::Normal(text.len() as u32)
            }
            894 => {
                // WinUpperChar(HAB hab, ULONG idcp, ULONG idcc, ULONG c) -> ULONG
                let idcp = read_stack(8);
                if idcp != 0 && !super::codepage::is_known(idcp) { return Some(self.pm_fail(vcpu_id, PMERR_INV_CODEPAGE)); }
                ApiResult::Normal(upper_char(read_stack(16), self.helper_cp(vcpu_id, idcp)))
            }
            791 => {
                // WinNextChar(HAB hab, ULONG idcp, ULONG idcc, PSZ psz) -> PSZ: the next
                // character (a DBCS pair counts as one); the null stays.
                let (cp, psz) = (self.helper_cp(vcpu_id, read_stack(8)), ptr(3));
                self.string_ok(vcpu_id, psz);
                self.pointer_result(self.next_char(psz, cp))
            }
            795 => {
                // WinPrevChar(HAB hab, ULONG idcp, ULONG idcc, PSZ pszStart, PSZ psz) -> PSZ
                let cp = self.helper_cp(vcpu_id, read_stack(8));
                // Both in one string: compared as the program's addresses.
                let (start, at) = (ptr(3), ptr(4));
                if !self.string_ok(vcpu_id, start) || !self.string_ok(vcpu_id, at) { return Some(self.pointer_result(start)); }
                let (first, end) = (self.mparam_of(start), self.mparam_of(at));
                if end <= first { return Some(self.pointer_result(start)); }
                let (mut prev, mut p) = (start, start);
                while self.mparam_of(p) < end && self.mparam_of(p) - first < u64::from(MAX_HELPER_STRING) {
                    prev = p;
                    let next = self.next_char(p, cp);
                    if next == p { break; }
                    p = next;
                }
                self.pointer_result(prev)
            }
            708 => {
                // WinCompareStrings(HAB hab, ULONG idcp, ULONG idcc, PSZ psz1, PSZ psz2,
                // ULONG reserved) -> WCS_EQ / WCS_LT / WCS_GT by the codepage's collating
                // sequence (DosQueryCollate's).
                let cp = self.helper_cp(vcpu_id, read_stack(8));
                let (Some(a), Some(b)) = (self.string_arg(vcpu_id, ptr(3)), self.string_arg(vcpu_id, ptr(4))) else {
                    return Some(ApiResult::Normal(WCS_ERROR));
                };
                let key = |text: &[u8]| super::codepage::collate_key(text, cp);
                ApiResult::Normal(match key(&a).cmp(&key(&b)) {
                    std::cmp::Ordering::Equal => WCS_EQ,
                    std::cmp::Ordering::Less => WCS_LT,
                    std::cmp::Ordering::Greater => WCS_GT,
                })
            }
            711 => {
                // WinCpTranslateChar(HAB hab, ULONG cpSrc, UCHAR chSrc, ULONG cpDst) -> UCHAR
                let (src, ch, dst) = (read_stack(8), read_stack(12) as u8, read_stack(16));
                if !self.codepages_ok(vcpu_id, src, dst) { return Some(ApiResult::Normal(0)); }
                let text = super::codepage::cp_decode(&[ch], src);
                let (out, _) = super::codepage::cp_encode_with(&text, dst, PM_SUBSTITUTE_BYTE);
                ApiResult::Normal(out.first().copied().unwrap_or(0) as u32)
            }
            712 => {
                // WinCpTranslateString(HAB hab, ULONG cpSrc, PSZ pszSrc, ULONG cpDst,
                // ULONG cchDestMax, PSZ pchDest) -> BOOL: at most cchDestMax bytes, the null
                // included. "An error is raised if this is not large enough": what
                // fits is written all the same (Warpine's choice).
                let (src, psz, dst, max, out) = (read_stack(8), ptr(2), read_stack(16), read_stack(20), ptr(5));
                if !self.codepages_ok(vcpu_id, src, dst) { return Some(ApiResult::Normal(0)); }
                let Some(text) = self.string_arg(vcpu_id, psz) else { return Some(ApiResult::Normal(0)) };
                if max == 0 { return Some(self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE)); }
                let text = super::codepage::cp_decode(&text, src);
                let (mut bytes, _) = super::codepage::cp_encode_with(&text, dst, PM_SUBSTITUTE_BYTE);
                let fits = bytes.len() < max as usize;
                if !fits { bytes.truncate(super::codepage::whole_characters(&bytes[..max as usize - 1], dst)); }
                bytes.push(0);
                if out.is_null() || self.write_bytes_at(out, &bytes).is_none() {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_STRING_PARM));
                }
                ApiResult::Normal(self.pm_check(vcpu_id, fits, PMERR_PARAMETER_OUT_OF_RANGE) as u32)
            }
            750 => {
                // WinGetCurrentTime(HAB hab) -> ULONG: milliseconds, on the clock of the
                // messages' time stamps.
                ApiResult::Normal(super::stubs::ms_count())
            }
            922 => {
                // WinCreateDlg(HWND hwndParent, HWND hwndOwner, PFNWP pfnDlgProc,
                // PDLGTEMPLATE pdlgt, PVOID pCreateParams) -> HWND: a modeless dialog from a
                // template in memory.
                let pdlgt = read_stack(16);
                if pdlgt == 0 { return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS)); }
                let pfn_dlg_proc = read_stack(12);
                let made = self.make_dialog_template(vcpu_id, read_stack(4), read_stack(8), pfn_dlg_proc, pdlgt);
                if made.0 == 0 { return Some(ApiResult::Normal(0)); }
                // WM_INITDLG sent before WinCreateDlg returns (round eight R3).
                self.start_dialog(vcpu_id, made, pfn_dlg_proc, self.mparam_of(ptr(4)), false)
            }
            787 => {
                // WinMapDlgPoints(HWND hwndDlg, PPOINTL prgwptl, ULONG cwpt, BOOL fCalcWindowCoords)
                // -> BOOL: dialog units to window coordinates, or back.
                let (hwnd, pts, n, to_window) = (read_stack(4), ptr(1), read_stack(12), read_stack(16) != 0);
                // check only: the points are mapped with the system font's
                // dialog units; the window itself is not used.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return Some(ApiResult::Normal(0)); }
                if n > MAX_DLG_POINTS || (n > 0 && pts.is_null()) { return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS)); }
                // The points are changed in place: all of them checked
                // first (ADR-0193 rule 6).
                if n > 0 && !self.output_ok_at(pts, (n * POINTL_SIZE) as usize) {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS));
                }
                let metrics = crate::gui::font::metrics(crate::gui::font::FontSpec::system());
                for k in 0..n {
                    let Some((at, (x, y))) = pts.checked_add(u64::from(k * POINTL_SIZE)).and_then(|at| Some((at, self.read_pointl_at(at)?))) else {
                        return Some(ApiResult::Normal(0));
                    };
                    let (x, y) = if to_window {
                        (dlg_units_to_px(x, metrics.avg_char_width, DLG_UNITS_PER_CHAR_W),
                         dlg_units_to_px(y, metrics.line_height, DLG_UNITS_PER_CHAR_H))
                    } else {
                        (px_to_dlg_units(x, metrics.avg_char_width, DLG_UNITS_PER_CHAR_W),
                         px_to_dlg_units(y, metrics.line_height, DLG_UNITS_PER_CHAR_H))
                    };
                    // Checked whole above; a page freed meanwhile ends it.
                    if !self.write_pointl_at(at, (x, y)) { return Some(ApiResult::Normal(0)); }
                }
                ApiResult::Normal(1)
            }
            816 => {
                // WinQueryDlgItemTextLength(HWND hwndDlg, ULONG idItem) -> LONG
                let (hwnd, id) = (read_stack(4), read_stack(8));
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return Some(ApiResult::Normal(0)) };
                let item = wm.find_child_by_id(hwnd, id);
                drop(wm);
                match item {
                    Some(h) => self.win_query_window_text_length(vcpu_id, h),
                    None => self.pm_fail(vcpu_id, PMERR_INVALID_HWND),
                }
            }
            914 => {
                // WinGetDlgMsg(HWND hwndDlg, PQMSG pqmsg) -> BOOL: the next message of a
                // dialog's own loop; FALSE once the dialog is dismissed, as WM_QUIT does.
                let (hwnd, pqmsg) = (read_stack(4), read_stack(8));
                // check only: the dialog's messages are read later, each
                // window looked up as its message is taken.
                if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return Some(ApiResult::Normal(0)); }
                if !self.has_msg_queue(vcpu_id) { return Some(self.pm_fail(vcpu_id, PMERR_NO_MSG_QUEUE)); }
                let dismissed = self.shared.window_mgr.lock_or_recover().get_window(hwnd).is_none_or(|w| w.dialog_dismissed);
                if dismissed { return Some(ApiResult::Normal(0)); }
                if !self.qmsg_out_ok(pqmsg) { return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS)); }
                match self.next_message(vcpu_id, pqmsg, 0, 0, 0, PM_REMOVE, true, true) {
                    Some(Got::Sent(s)) => self.run_sent(vcpu_id, s, super::pm_remote::AfterSent::Rerun(ordinal)),
                    Some(Got::HitTest(a)) => self.hit_test_chain(vcpu_id, a, super::pm_remote::AfterSent::Rerun(ordinal)),
                    Some(Got::AutoDispatch(m, wide)) => self.auto_dispatch(vcpu_id, m, wide, ordinal),
                    // No range, so never asked for; handled all the same.
                    Some(Got::CheckFilter) => self.check_filter_chain(vcpu_id, ordinal),
                    Some(Got::LookAgain) => self.start_chain(super::pm_hook::CallChain::new(vcpu_id, Vec::new(), false,
                        super::pm_hook::ChainThen::Again { ordinal })),
                    Some(Got::Message(WM_CHAR)) if let Some(r) = self.accelerator_chain(vcpu_id, pqmsg, false) => r,
                    Some(Got::Message(WM_QUIT)) => {
                        // It dismisses the dialog, and goes back to the
                        // queue for the program's own loop.
                        self.dismiss_dialog(hwnd, DID_CANCEL);
                        let mp = |k: u32| self.guest_read::<u32>(pqmsg.wrapping_add(8 + 4 * k)).unwrap_or(0);
                        let params = (mp(0), mp(1));
                        self.shared.window_mgr.lock_or_recover().post_thread_quit(vcpu_id, params);
                        ApiResult::Normal(0)
                    }
                    Some(Got::Message(_)) => ApiResult::Normal(1),
                    None => ApiResult::Normal(0),
                }
            }
            890 => {
                // WinTrackRect(HWND hwnd, HPS hps, PTRACKINFO pti) -> BOOL: track a rectangle
                // with the pointer or keyboard until accepted (TRUE) or cancelled (pm_track.rs).
                self.win_track_rect(vcpu_id, ordinal, read_stack(0), read_stack(4), read_stack(8), ptr(2))
            }
            882 => {
                // WinShowTrackRect(HWND hwnd, BOOL fShow) -> BOOL: hide or show the outline.
                self.win_show_track_rect(vcpu_id, read_stack(4), read_stack(8) != 0)
            }
            759 => {
                // WinGetScreenPS(HWND hwndDesktop) -> HPS: a presentation space for the
                // whole screen, freed by WinReleasePS.
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return Some(ApiResult::Normal(0)); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let hps = wm.create_ps(HWND_DESKTOP);
                if hps == 0 { drop(wm); return Some(self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY)); }
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.origin = PsOrigin::Cached; }
                ApiResult::Normal(hps)
            }
            749 => {
                // WinGetClipPS(HWND hwnd, HWND hwndClip, ULONG fl) -> HPS: as WinGetPS,
                // leaving out the windows the flags name (WindowManager::style_clip).
                // PSF_LOCKWINDOWUPDATE and PSF_PARENTCLIP change nothing (unverified.md).
                let (hwnd, by, fl) = (read_stack(4), read_stack(8), read_stack(12));
                if fl & !(PSF_LOCKWINDOWUPDATE | PSF_CLIPUPWARDS | PSF_CLIPDOWNWARDS | PSF_CLIPSIBLINGS
                          | PSF_CLIPCHILDREN | PSF_PARENTCLIP) != 0 {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_FLAG));
                }
                // The page: not to be used together.
                if fl & PSF_CLIPUPWARDS != 0 && fl & PSF_CLIPDOWNWARDS != 0 {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_FLAG));
                }
                // Checked and acted on under one lock (ADR-0191 rule 2).
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return Some(ApiResult::Normal(0)); };
                if wm.get_window(hwnd).is_none() { return Some(ApiResult::Normal(0)); }
                let hps = wm.create_ps(hwnd);
                if hps == 0 { drop(wm); return Some(self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY)); }
                let parts = PSF_CLIPUPWARDS | PSF_CLIPDOWNWARDS | PSF_CLIPSIBLINGS | PSF_CLIPCHILDREN;
                if let Some(ps) = wm.ps_map.get_mut(&hps) {
                    ps.origin = PsOrigin::Cached;
                    if fl & parts != 0 { ps.clip_out = Some((fl & parts, by)); }
                }
                ApiResult::Normal(hps)
            }
            767 => {
                // WinInvertRect(HPS hps, PRECTL prcl) -> BOOL: every pel inverted.
                let (hps, prcl) = (read_stack(4), ptr(1));
                self.fill_rectangle(vcpu_id, hps, prcl, 0, Mix::Invert)
            }
            786 => {
                // WinMakeRect(HAB hab, PRECTL pwrc) -> BOOL: a WRECT and a RECTL are the same
                // in 32-bit PM, so nothing changes.
                ApiResult::Normal(!ptr(1).is_null() as u32)
            }
            785 => {
                // WinMakePoints(HAB hab, PPOINTL pwpt, ULONG cwpt) -> BOOL: likewise.
                ApiResult::Normal((!ptr(1).is_null() || read_stack(12) == 0) as u32)
            }
            774 => {
                // WinIsWindowShowing(HWND hwnd) -> BOOL: visible, not minimized, with a
                // part inside its parents (other windows covering it are not considered).
                let hwnd = read_stack(4);
                let Some(wm) = self.checked_hwnd(vcpu_id, hwnd, false) else { return Some(ApiResult::Normal(0)) };
                ApiResult::Normal(wm.is_window_showing(hwnd) as u32)
            }
            855 => {
                // WinSetClipbrdOwner(HAB hab, HWND hwnd) -> BOOL
                let hwnd = read_stack(8);
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return Some(ApiResult::Normal(0)); };
                wm.clipboard_owner = hwnd;
                ApiResult::Normal(1)
            }
            808 => {
                // WinQueryClipbrdOwner(HAB hab) -> HWND
                ApiResult::Normal(self.shared.window_mgr.lock_or_recover().clipboard_owner)
            }
            856 => {
                // WinSetClipbrdViewer(HAB hab, HWND hwnd) -> BOOL: hwnd is posted
                // WM_DRAWCLIPBOARD when the clipboard is closed after a change.
                let hwnd = read_stack(8);
                let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return Some(ApiResult::Normal(0)); };
                wm.clipboard_viewer = hwnd;
                ApiResult::Normal(1)
            }
            809 => {
                // WinQueryClipbrdViewer(HAB hab) -> HWND
                ApiResult::Normal(self.shared.window_mgr.lock_or_recover().clipboard_viewer)
            }
            739 => {
                // WinEnumClipbrdFmts(HAB hab, ULONG fmt) -> ULONG: the format after fmt (0:
                // the first), in ascending order; 0 after the last.
                let after = read_stack(8);
                let wm = self.shared.window_mgr.lock_or_recover();
                ApiResult::Normal(wm.clipboard.keys().copied().filter(|&f| f > after).min().unwrap_or(0))
            }
            807 => {
                // WinQueryClipbrdFmtInfo(HAB hab, ULONG fmt, PULONG prgfFmtInfo) -> BOOL:
                // whether the format is there, and the CFI_* flags it was set with.
                let (fmt, out) = (read_stack(8), ptr(2));
                let wm = self.shared.window_mgr.lock_or_recover();
                if !wm.clipboard.contains_key(&fmt) { return Some(ApiResult::Normal(0)); }
                let info = wm.clipboard_info.get(&fmt).copied().unwrap_or(0);
                drop(wm);
                if !out.is_null() && self.write_at::<u32>(out, info).is_none() {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS));
                }
                ApiResult::Normal(1)
            }
            980 => {
                // WinWaitMuxWaitSem(HMUX hmux, ULONG ulTimeout, PULONG pulUser) -> APIRET:
                // as DosWaitMuxWaitSem, running sent messages (pm_send.rs).
                // The user word's place: written after the wait, by the
                // handler's own length (ADR-0213, `through_low`).
                let hmux = read_stack(4);
                self.win_wait_sem(vcpu_id, 980, read_stack(8), self.sem_waker(hmux),
                    |ms| self.through_low(ptr(2), 4, true, |user| self.dos_wait_mux_wait_sem(vcpu_id, hmux, ms, user)))
            }
            998 => {
                // WinCheckInput(HAB hab) -> BOOL: "the system checked for
                // mouse and keyboard input". A thread that waits in
                // WinGetMsg looks again, and so asks a MsgInputHook.
                self.shared.window_mgr.lock_or_recover().look_for_simulated_input();
                ApiResult::Normal(1)
            }
            771 => {
                // WinIsThreadActive(HAB hab) -> BOOL: the active window is this thread's.
                let wm = self.shared.window_mgr.lock_or_recover();
                let active = wm.active_window();
                let mine = wm.thread_queue(vcpu_id);
                ApiResult::Normal((active != 0 && mine.is_some() && wm.find_hmq_for_hwnd(active) == mine) as u32)
            }
            717 => {
                // WinCreatePointer(HWND hwndDesktop, HBITMAP hbmPointer, BOOL fPointer,
                // LONG xHotspot, LONG yHotspot) -> HPOINTER: from a two-tone bitmap twice
                // the pointer's height (AND mask above, XOR mask below).
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return Some(ApiResult::Normal(0)); }
                let info = [read_stack(12), read_stack(16), read_stack(20), read_stack(8), 0, 0, 0];
                self.create_pointer_from(vcpu_id, info)
            }
            942 => {
                // WinCreatePointerIndirect(HWND hwndDesktop, PPOINTERINFO pptri) -> HPOINTER:
                // the masks, a colour bitmap when hbmColor is given, and the mini icon's
                // masks and colours when hbmMiniPointer is (DP_MINI draws it).
                if !self.check_desktop_arg(vcpu_id, read_stack(4)) { return Some(ApiResult::Normal(0)); }
                let p = ptr(1);
                let mut info = [0u32; 7];
                for (k, v) in info.iter_mut().enumerate() {
                    match self.u32_at(p, 4 * k as u64) {
                        Some(x) if !p.is_null() => *v = x,
                        _ => return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS)),
                    }
                }
                self.create_pointer_from(vcpu_id, info)
            }
            822 => {
                // WinQueryPointerInfo(HPOINTER hptr, PPOINTERINFO pptri) -> BOOL: what it was
                // made from; for other pointers fPointer and the hot spot, no bitmaps.
                let (hptr, p) = (read_stack(4), ptr(1));
                let mgr = self.shared.pointers.lock_or_recover();
                let info = match (mgr.info(hptr), mgr.shape(hptr)) {
                    (Some(i), _) => i,
                    (None, Some(crate::gui::pointer::PointerShape::Image(img))) => {
                        [1, img.hot_x as u32, (img.height as i32 - 1 - img.hot_y) as u32, 0, 0, 0, 0]
                    }
                    (None, Some(_)) => [1, 0, 0, 0, 0, 0, 0],
                    (None, None) => { drop(mgr); return Some(self.pm_fail(vcpu_id, PMERR_INVALID_HPTR)); }
                };
                drop(mgr);
                let bytes: Vec<u8> = info.iter().flat_map(|v| v.to_le_bytes()).collect();
                ApiResult::Normal(self.write_bytes_at(p, &bytes).is_some() as u32)
            }
            732 => {
                // WinDrawPointer(HPS hps, LONG x, LONG y, HPOINTER hptr, ULONG fs) -> BOOL:
                // its image with its lower-left corner at (x, y); DP_HALFTONED every other
                // pel, DP_INVERTED the colours inverted, DP_MINI its mini icon. A system
                // icon (SPTR_FILE, SPTR_PROGRAM …, the Workplace classes' class icons, by
                // their handles) draws its picture; a system pointer draws nothing.
                let (hps, x, y, hptr, fs) = (read_stack(4), read_stack(8) as i32, read_stack(12) as i32, read_stack(16), read_stack(20));
                // Its arguments in their order, the PS first (round four:
                // a missing PS failed with no error, after the pointer's).
                let Some(t) = self.ps_target(hps) else { return Some(self.pm_fail(vcpu_id, PMERR_INV_HPS)) };
                let (shape, mini) = {
                    let mgr = self.shared.pointers.lock_or_recover();
                    (mgr.shape(hptr), mgr.mini(hptr))
                };
                let Some(shape) = shape else { return Some(self.pm_fail(vcpu_id, PMERR_INVALID_HPTR)) };
                if !self.pm_check_flags(vcpu_id, fs, DP_HALFTONED | DP_INVERTED | DP_MINI) { return Some(ApiResult::Normal(0)); }
                let image = match shape {
                    crate::gui::pointer::PointerShape::Image(img) => Some(img),
                    crate::gui::pointer::PointerShape::System(_) => hptr
                        .checked_sub(super::pm_pointer::PointerManager::system_handle(0))
                        .and_then(super::pm_pointer::icon_image)
                        .map(std::sync::Arc::new),
                };
                if let Some(img) = image {
                    let (w, h, top, hi) = drawn_pointer(&img, mini.as_deref(), fs);
                    let argb = top.chunks(w.max(1) as usize).rev().enumerate().flat_map(|(r, row)| {
                        // Rows from the bottom here; the halftone counts
                        // from the top, as before (row + column odd).
                        let row_top = h as usize - 1 - r;
                        row.iter().enumerate().map(move |(c, &p)| {
                            if p >> 24 == 0 || (fs & DP_HALFTONED != 0 && (row_top + c) % 2 == 1) { return 0; }
                            let rgb = if fs & DP_INVERTED != 0 { p ^ 0x00FF_FFFF } else { p };
                            0xFF00_0000 | (rgb & 0x00FF_FFFF)
                        })
                    }).collect();
                    // At a display scale a larger picture is drawn in its
                    // cells (HiDPI step 5); halftoned and inverted
                    // drawings keep the enlarged pels (unverified).
                    let hi = if fs & (DP_HALFTONED | DP_INVERTED) == 0 { hi } else { None };
                    self.draw_ps(&t, DrawOp::BlitAlpha { x, y, w, h, argb, hi });
                }
                ApiResult::Normal(1)
            }
            751 => {
                // WinGetErrorInfo(HAB hab) -> PERRINFO: the thread's last error (taken, as
                // WinGetLastError does), with one message; NULL when there is none.
                let id = self.shared.pm_errors.take(vcpu_id);
                if id == 0 { return Some(ApiResult::Normal(0)); }
                ApiResult::Normal(self.error_info_block(vcpu_id, id).unwrap_or(0))
            }
            748 => {
                // WinFreeErrorInfo(PERRINFO perrinfo) -> BOOL: only a block WinGetErrorInfo gave
                // this thread (PM Reference: FALSE for one not "for the current thread").
                // A block of Warpine's is below 4 GB (or in the pool).
                let p = self.low_of(ptr(0));
                ApiResult::Normal(p.is_some_and(|p| self.free_error_info(vcpu_id, p)) as u32)
            }
            977 => {
                // WinSetErrorInfo(ERRORID errorcode, ULONG fsErrorInfo, ...) -> ERRORID: the
                // thread's last error becomes errorcode (the SEI_* options and the further
                // arguments only concern IBM's debugging aids).
                let id = read_stack(4);
                self.shared.pm_errors.set_id(vcpu_id, id);
                ApiResult::Normal(id)
            }
            777 => {
                // WinLoadLibrary(HAB hab, PSZ pszLibname) -> HLIB: as DosLoadModule, the
                // handle returned (0 on failure).
                self.win_load_library(ptr(1))
            }
            986 => {
                // WinLoadProcedure(HAB hab, HLIB hlib, PSZ pszProcname) -> PFNWP
                let Some(scratch) = self.alloc_zeroed(4) else { return Some(ApiResult::Normal(0)) };
                let rc = self.through_low_all(&[(ptr(2), super::guest_ptr::Span::Str)],
                                              |p| self.dos_query_proc_addr(read_stack(8), 0, p[0], scratch));
                let pfn = if rc == 0 { self.guest_read::<u32>(scratch).unwrap_or(0) } else { 0 };
                self.shared.mem_mgr.lock_or_recover().free(scratch);
                ApiResult::Normal(pfn)
            }
            722 => {
                // WinDeleteLibrary(HAB hab, HLIB hlib) -> BOOL: as DosFreeModule.
                let hlib = read_stack(8);
                match self.dos_free_module(hlib) {
                    ApiResult::Normal(rc) => ApiResult::Normal((rc == 0) as u32),
                    ApiResult::CallChain(mut chain) => {
                        if let super::pm_hook::ChainThen::FreeModule { rc, .. } = &mut chain.then { *rc = 1; }
                        ApiResult::CallChain(chain)
                    }
                    other => other,
                }
            }
            987 => {
                // WinDeleteProcedure(HAB hab, PFNWP wndproc) -> BOOL: nothing to free.
                ApiResult::Normal((read_stack(8) != 0) as u32)
            }
            846 => {
                // WinRegisterUserMsg(HAB hab, ULONG msgid, LONG datatype1, LONG dir1,
                // LONG datatype2, LONG dir2, LONG datatyper) -> BOOL: recorded.
                let msg = read_stack(8);
                if msg < WM_USER { return Some(self.pm_fail(vcpu_id, PMERR_MSGID_TOO_SMALL)); }
                let types = [read_stack(12), read_stack(16), read_stack(20), read_stack(24), read_stack(28)];
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if wm.user_msgs.len() >= MAX_USER_TYPES && !wm.user_msgs.contains_key(&msg) {
                    drop(wm);
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS));
                }
                wm.user_msgs.insert(msg, types);
                ApiResult::Normal(1)
            }
            845 => {
                // WinRegisterUserDatatype(HAB hab, LONG datatype, LONG count, PLONG types)
                // -> BOOL: recorded.
                let (dt, n, p) = (read_stack(8) as i32, read_stack(12) as i32, ptr(3));
                if dt < DTYP_USER { return Some(self.pm_fail(vcpu_id, PMERR_DATATYPE_TOO_SMALL)); }
                if n <= 0 { return Some(self.pm_fail(vcpu_id, PMERR_ARRAY_TOO_SMALL)); }
                if n > MAX_USER_TYPE_FIELDS || p.is_null() {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS));
                }
                let Some(fields) = (0..n as u64).map(|k| self.i32_at(p, k * 4)).collect::<Option<Vec<i32>>>() else {
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS));
                };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if wm.user_datatypes.contains_key(&dt) {
                    drop(wm);
                    return Some(self.pm_fail(vcpu_id, PMERR_DATATYPE_NOT_UNIQUE));
                }
                if wm.user_datatypes.len() >= MAX_USER_TYPES {
                    drop(wm);
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS));
                }
                wm.user_datatypes.insert(dt, fields);
                ApiResult::Normal(1)
            }
            754 => {
                // WinGetMaxPosition(HWND hwnd, PSWP pswp) -> BOOL: where a frame goes when
                // maximized.
                let (hwnd, pswp) = (read_stack(4), ptr(1));
                let wm = self.shared.window_mgr.lock_or_recover();
                let Some(w) = wm.get_window(hwnd).filter(|_| wm.frame_to_client.contains_key(&hwnd)) else {
                    drop(wm);
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_HWND));
                };
                let border = frame_border_width(w.frame_flags);
                let (dw, dh) = desktop_size();
                drop(wm);
                let r = super::pm_minmax::WinRect { x: -border, y: -border, cx: dw as i32 + 2 * border, cy: dh as i32 + 2 * border };
                ApiResult::Normal(self.write_min_max_swp(pswp, hwnd, SWP_MAXIMIZE | SWP_MOVE | SWP_SIZE, r) as u32)
            }
            755 => {
                // WinGetMinPosition(HWND hwnd, PSWP pswp, PPOINTL pptl) -> BOOL: where a
                // frame goes when minimized: at pptl when given, else its remembered or
                // first free icon position.
                let (hwnd, pswp, pptl) = (read_stack(4), ptr(1), ptr(2));
                let wm = self.shared.window_mgr.lock_or_recover();
                if !wm.frame_to_client.contains_key(&hwnd) {
                    drop(wm);
                    return Some(self.pm_fail(vcpu_id, PMERR_INVALID_HWND));
                }
                let remembered = match (wm.word(hwnd, QWS_XMINIMIZE), wm.word(hwnd, QWS_YMINIMIZE)) {
                    (Some(x), Some(y)) if (x, y) != (-1, -1) => Some((x, y)),
                    _ => None,
                };
                let given = (!pptl.is_null()).then(|| (self.i32_at(pptl, 0), self.i32_at(pptl, 4)));
                let (x, y) = match given {
                    Some((Some(x), Some(y))) => (x, y),
                    Some(_) => return Some(ApiResult::Normal(0)),
                    None => remembered.unwrap_or_else(|| wm.icon_position(hwnd)),
                };
                drop(wm);
                let r = super::pm_minmax::WinRect { x, y, cx: MINIMIZED_CX, cy: MINIMIZED_CY };
                ApiResult::Normal(self.write_min_max_swp(pswp, hwnd, SWP_MINIMIZE | SWP_MOVE | SWP_SIZE, r) as u32)
            }
            _ => return None,
        })
    }

    /// WinStoreWindowPos(PSZ pszAppName, PSZ pszKeyName, HWND hwnd) -> BOOL: the
    /// window's position, size and state (and a frame's normal and icon
    /// positions) in the user profile, as Warpine's own record (OS/2's
    /// layout is not public; its presentation parameters are not kept).
    pub fn win_store_window_pos(&self, tid: u32, papp: u32, pkey: u32, hwnd: u32) -> u32 {
        let (app, key) = (self.helper_bytes(papp), self.helper_bytes(pkey));
        if app.is_empty() || key.is_empty() { return self.pm_fail_bool(tid, PMERR_INVALID_PARAMETERS); }
        let Some(wm) = self.checked_hwnd(tid, hwnd, false) else { return 0 };
        let record = {
            let Some(w) = wm.get_window(hwnd) else { return 0 };
            let state = if w.style & WS_MINIMIZED != 0 { 1 } else if w.style & WS_MAXIMIZED != 0 { 2 } else { 0 };
            let word = |i: i32, d: i32| if state == 0 { d } else { wm.word(hwnd, i).unwrap_or(d) };
            let fields = [w.x, w.y, w.cx, w.cy, state,
                          word(QWS_XRESTORE, w.x), word(QWS_YRESTORE, w.y), word(QWS_CXRESTORE, w.cx), word(QWS_CYRESTORE, w.cy),
                          wm.word(hwnd, QWS_XMINIMIZE).unwrap_or(-1), wm.word(hwnd, QWS_YMINIMIZE).unwrap_or(-1)];
            encode_window_pos(&fields)
        };
        // The profile's locks are taken with the window manager let go.
        drop(wm);
        let held = super::pmshapi::take_write_lock(&self.shared.profiles, &self.shared.drive_mgr, HINI_USERPROFILE);
        let profiles = self.shared.profiles.lock_or_recover();
        profiles.holding(held, || {
            let dm = self.shared.drive_mgr.lock_or_recover();
            profiles.write(&dm, HINI_USERPROFILE, &app, Some(&key), Some(&record)).is_ok() as u32
        })
    }

    /// WinRestoreWindowPos(PSZ pszAppName, PSZ pszKeyName, HWND hwnd) -> BOOL: what
    /// WinStoreWindowPos kept, applied: position and size, and a frame's
    /// state (made at once, without asking its client with WM_MINMAXFRAME,
    /// unverified). FALSE when nothing was kept under the names.
    pub fn win_restore_window_pos(&self, tid: u32, papp: u32, pkey: u32, hwnd: u32) -> u32 {
        let (app, key) = (self.helper_bytes(papp), self.helper_bytes(pkey));
        // check only: the record is read from the profile (its own locks)
        // and placed by set_window_pos, which looks the window up again.
        if !self.pm_check_hwnd(tid, hwnd, false) { return 0; }
        let record = {
            let profiles = self.shared.profiles.lock_or_recover();
            let dm = self.shared.drive_mgr.lock_or_recover();
            profiles.query_value(&dm, HINI_USERPROFILE, &app, &key).ok()
        };
        let Some(f) = record.as_deref().and_then(parse_window_pos) else { return 0 };
        let [x, y, cx, cy, state, rx, ry, rcx, rcy, mx, my] = f;
        let op = match state { 1 => SWP_MINIMIZE, 2 => SWP_MAXIMIZE, _ => SWP_RESTORE };
        let is_frame = self.shared.window_mgr.lock_or_recover().frame_to_client.contains_key(&hwnd);
        if !is_frame {
            self.set_window_pos(hwnd, 0, x, y, cx.max(0), cy.max(0), SWP_MOVE | SWP_SIZE);
            return 1;
        }
        let (px, py, pcx, pcy) = if state == 0 { (x, y, cx, cy) } else { (rx, ry, rcx, rcy) };
        // The normal position first; then the state, which returns to it.
        if let Some((o, target)) = self.set_window_pos(hwnd, 0, px, py, pcx.max(0), pcy.max(0), SWP_RESTORE | SWP_MOVE | SWP_SIZE) {
            self.shared.window_mgr.lock_or_recover().finish_minmax(hwnd, o, target);
        }
        if state != 0 {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.set_word(hwnd, QWS_XMINIMIZE, mx);
            wm.set_word(hwnd, QWS_YMINIMIZE, my);
            drop(wm);
            if let Some((o, target)) = self.set_window_pos(hwnd, 0, 0, 0, 0, 0, op) {
                self.shared.window_mgr.lock_or_recover().finish_minmax(hwnd, o, target);
            }
        }
        1
    }

    /// FALSE with PM error `code` (for calls returning a BOOL).
    fn pm_fail_bool(&self, tid: u32, code: u32) -> u32 {
        self.pm_fail_value(tid, code, 0)
    }

    /// Write an SWP: `fl`, the size and position of `r`, `hwnd`.
    fn write_min_max_swp(&self, pswp: GuestPtr, hwnd: u32, fl: u32, r: super::pm_minmax::WinRect) -> bool {
        let words = [fl, r.cy as u32, r.cx as u32, r.y as u32, r.x as u32, 0, hwnd, 0, 0];
        let bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
        !pswp.is_null() && self.write_bytes_at(pswp, &bytes).is_some()
    }

    /// A pointer from POINTERINFO `info` (fPointer, xHotspot, yHotspot,
    /// hbmPointer, hbmColor, …): the masks' bitmap (white pels are 1 bits,
    /// unverified) and, when given, the colour bitmap of the same width
    /// and half the height.
    fn create_pointer_from(&self, vcpu_id: u32, info: [u32; 7]) -> ApiResult {
        let image = match self.pointer_from_bitmaps(info[3], info[4], (info[1], info[2])) {
            Ok(image) => image,
            Err(e) => return self.pm_fail(vcpu_id, e),
        };
        // The mini icon from hbmMiniPointer / hbmMiniColor, when given
        // (POINTERINFO; drawn by WinDrawPointer's DP_MINI). The hot spot is
        // the pointer's, scaled to it (unverified: POINTERINFO has one).
        let mini = match info[5] {
            0 => None,
            hbm => {
                let (w, h) = (image.width.max(1), image.height.max(1));
                let half = |v: u32, n: u32| v.saturating_mul(crate::loader::pointer_codec::MINI_SIZE) / n;
                match self.pointer_from_bitmaps(hbm, info[6], (half(info[1], w), half(info[2], h))) {
                    Ok(m) => Some(m),
                    Err(e) => return self.pm_fail(vcpu_id, e),
                }
            }
        };
        let mut mgr = self.shared.pointers.lock_or_recover();
        let shape = crate::gui::pointer::PointerShape::Image(std::sync::Arc::new(image));
        let Some(hptr) = mgr.create_with_mini(shape, mini, vcpu_id) else {
            drop(mgr);
            return self.pm_fail(vcpu_id, PMERR_HEAP_OUT_OF_MEMORY);
        };
        mgr.set_info(hptr, info);
        ApiResult::Normal(hptr)
    }

    /// A pointer image from mask bitmap `mask_hbm` (the AND mask above the
    /// XOR mask, twice the picture's height) and colour bitmap `color_hbm`
    /// (0 for none), hot spot `(hx, hy)` from the bottom-left; the PM error
    /// when a bitmap is missing or its size does not fit.
    fn pointer_from_bitmaps(&self, mask_hbm: u32, color_hbm: u32, (hx, hy): (u32, u32))
        -> Result<crate::gui::pointer::PointerImage, u32> {
        let pels = |hbm: u32| -> Option<(u32, u32, Vec<u32>)> {
            let wm = self.shared.window_mgr.lock_or_recover();
            let s = wm.bitmaps.get(&hbm)?.surface.lock_or_recover();
            Some((s.width, s.height, s.buffer.clone()))
        };
        let (w, h2, mask) = pels(mask_hbm).ok_or(PMERR_INV_HBITMAP)?;
        let h = h2 / 2;
        if w == 0 || h == 0 || h2 % 2 != 0 || w > MAX_POINTER_SIZE || h > MAX_POINTER_SIZE {
            return Err(PMERR_INVALID_PARAMETERS);
        }
        let color = match color_hbm {
            0 => None,
            hbm => match pels(hbm) {
                Some((cw, ch, c)) if (cw, ch) == (w, h) => Some(c),
                _ => return Err(PMERR_INV_HBITMAP),
            },
        };
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h {
            for col in 0..w {
                let at = |r: u32| (r * w + col) as usize;
                let (and, xor) = (mask[at(row)] & RGB_WHITE != 0, mask[at(h + row)] & RGB_WHITE != 0);
                let px: [u8; 4] = match (and, xor) {
                    (true, false) => [0, 0, 0, 0],
                    // An inverted pel: black (a host cursor cannot invert).
                    (true, true) => [0, 0, 0, 0xFF],
                    (false, _) => {
                        let c = match &color { Some(c) => c[at(row)], None if xor => RGB_WHITE, None => 0 };
                        [(c >> 16) as u8, (c >> 8) as u8, c as u8, 0xFF]
                    }
                };
                rgba.extend(px);
            }
        }
        // The hot spot counts from the bottom-left pel, the image from the top.
        let hot_x = (hx as i32).clamp(0, w as i32 - 1);
        let hot_y = (h as i32 - 1).saturating_sub(hy as i32).clamp(0, h as i32 - 1);
        Ok(crate::gui::pointer::PointerImage { width: w, height: h, hot_x, hot_y, rgba, hi: None })
    }

    /// An ERRINFO block in new memory for error `id`, given to thread
    /// `vcpu_id`: the fixed part, one 16-bit message offset and the
    /// first-level message ([`error_info_message`]); no binary data
    /// (`offBinaryData` 0, unverified).
    fn error_info_block(&self, vcpu_id: u32, id: u32) -> Option<u32> {
        let message = format!("{}\0", error_info_message(id));
        let offs_at = ERRINFO_SIZE;
        let msg_at = offs_at + 4;
        let size = msg_at + message.len() as u32;
        // Warpine's (ADR-0193 rule 3): a program's DosFreeMem of it left
        // its record, and the thread's end then freed whatever the address
        // had become (code review 2026-12-12). Every byte is written below.
        let p = self.alloc_for_warpine(size)?;
        let words = [ERRINFO_SIZE, id, 1, offs_at, 0];
        let mut bytes: Vec<u8> = words.iter().flat_map(|v| v.to_le_bytes()).collect();
        bytes.extend_from_slice(&(msg_at as u16).to_le_bytes());
        bytes.extend_from_slice(&[0, 0]);
        bytes.extend_from_slice(message.as_bytes());
        self.guest_write_bytes(p, &bytes)?;
        self.shared.window_mgr.lock_or_recover().error_infos.insert(p, vcpu_id);
        Some(p)
    }

    /// `WinFreeErrorInfo`: frees block `p` when WinGetErrorInfo gave it to
    /// thread `vcpu_id`; FALSE for any other address or thread.
    fn free_error_info(&self, vcpu_id: u32, p: u32) -> bool {
        let ours = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let ours = wm.error_infos.get(&p) == Some(&vcpu_id);
            if ours { wm.error_infos.remove(&p); }
            ours
        };
        if ours { self.shared.mem_mgr.lock_or_recover().free(p); }
        ours
    }

    /// WinLoadLibrary: DosLoadModule into a scratch word; the handle, after
    /// the module's `_DLL_InitTerm` calls when it has some.
    fn win_load_library(&self, psz: GuestPtr) -> ApiResult {
        let Some(scratch) = self.alloc_zeroed(4) else { return ApiResult::Normal(0) };
        // The name is read before anything runs, so a copy of it serves
        // (ADR-0213: `through_low_all`, the handler's own length).
        let mut loaded = None;
        self.through_low_all(&[(psz, super::guest_ptr::Span::Str)], |p| {
            loaded = Some(self.dos_load_module(0, 0, p[0], scratch));
            NO_ERROR
        });
        // A chain gives the handle itself.
        let handle = self.guest_read::<u32>(scratch).unwrap_or(0);
        self.shared.mem_mgr.lock_or_recover().free(scratch);
        let Some(loaded) = loaded else { return ApiResult::Normal(0) };
        match loaded {
            ApiResult::Normal(rc) => ApiResult::Normal(if rc == 0 { handle } else { 0 }),
            ApiResult::CallChain(mut chain) => {
                match &mut chain.then {
                    super::pm_hook::ChainThen::LoadModule { hmod, .. } => chain.then = super::pm_hook::ChainThen::LoadLibrary { hmod: *hmod },
                    // A failed load's terminations: no handle.
                    super::pm_hook::ChainThen::FreeModule { rc, .. } => *rc = 0,
                    _ => {}
                }
                ApiResult::CallChain(chain)
            }
            other => other,
        }
    }

    /// The codepage of a string helper: `idcp`, or the thread's queue's
    /// when 0.
    fn helper_cp(&self, vcpu_id: u32, idcp: u32) -> u32 {
        if super::codepage::is_known(idcp) { idcp } else { self.thread_codepage(vcpu_id) }
    }
    /// Whether a string can be read at `p`; else `PMERR_INVALID_STRING_PARM`.
    fn string_ok(&self, vcpu_id: u32, p: GuestPtr) -> bool {
        self.pm_check(vcpu_id, !p.is_null() && self.read_bytes_at(p, 1).is_some(), PMERR_INVALID_STRING_PARM)
    }
    /// The string at `p`, when one can be read there (`string_ok`).
    fn string_arg(&self, vcpu_id: u32, p: GuestPtr) -> Option<Vec<u8>> {
        self.string_ok(vcpu_id, p).then(|| self.helper_bytes_at(p))
    }
    /// Whether Warpine knows both code pages of a translation.
    fn codepages_ok(&self, vcpu_id: u32, src: u32, dst: u32) -> bool {
        self.pm_check(vcpu_id, super::codepage::is_known(src), PMERR_INVALID_SRC_CODEPAGE)
            && self.pm_check(vcpu_id, super::codepage::is_known(dst), PMERR_INVALID_DST_CODEPAGE)
    }

    /// The bytes of the string at `p` (without its null), at most
    /// `MAX_HELPER_STRING`.
    fn helper_bytes(&self, p: u32) -> Vec<u8> {
        let mut out = Vec::new();
        if p == 0 { return out; }
        while (out.len() as u32) < MAX_HELPER_STRING {
            match self.guest_read::<u8>(p.wrapping_add(out.len() as u32)) {
                Some(0) | None => break,
                Some(b) => out.push(b),
            }
        }
        out
    }

    /// [`Self::helper_bytes`] at a pointer of the program's width.
    fn helper_bytes_at(&self, p: GuestPtr) -> Vec<u8> {
        if p.is_null() { Vec::new() } else { self.text_bytes_at(p, MAX_HELPER_STRING as usize) }
    }

    /// A call's result that points into a string it was given: the
    /// address below 4 GB, or a WE program's past it noted whole for the
    /// call boundary (`we_exec::note_pointer_result`).
    fn pointer_result(&self, p: GuestPtr) -> ApiResult {
        super::we_exec::note_pointer_result(p);
        ApiResult::Normal(match p {
            GuestPtr::Narrow(at) => at,
            // The low half; the boundary returns the noted whole.
            GuestPtr::Wide(va) => va as u32,
        })
    }

    /// The character after the one at `p`: two bytes for a DBCS lead byte
    /// with its trail byte, a UTF-8 character's, one otherwise; `p` itself
    /// at the null.
    fn next_char(&self, p: GuestPtr, cp: u32) -> GuestPtr {
        let byte = |q: GuestPtr| self.read_bytes_at(q, 1).map(|b| b[0]);
        let on = |n: u64| p.checked_add(n).unwrap_or(p);
        match byte(p) {
            Some(0) | None => p,
            Some(b) if cp == super::codepage::CP_UTF8 && b >= 0xC0 =>
                on((1..4).take_while(|&n| byte(on(n)).is_some_and(|t| t & 0xC0 == 0x80)).last().unwrap_or(0) + 1),
            Some(b) if super::locale::is_dbcs_lead_byte(b, cp) && byte(on(1)).is_some_and(|t| t != 0) => on(2),
            Some(_) => on(1),
        }
    }
}

/// A character in upper case: a byte, or (in a DBCS codepage) a pair with
/// the lead byte low and the trail byte high (unverified).
fn upper_char(c: u32, cp: u32) -> u32 {
    if c <= 0xFF { return super::codepage::cp_map_case_upper(c as u8, cp) as u32; }
    let (lead, trail) = ((c & 0xFF) as u8, ((c >> 8) & 0xFF) as u8);
    let ch = super::codepage::decode_dbcs(lead, trail, cp);
    let mut upper = ch.to_uppercase();
    let (Some(u), None) = (upper.next(), upper.next()) else { return c };
    let bytes = super::codepage::cp_encode(&u.to_string(), cp);
    match bytes.as_slice() {
        [l, t] => (*l as u32) | ((*t as u32) << 8),
        _ => c,
    }
}

/// Dialog units to pels: `units` × `per_char_px` / `units_per_char`, rounded.
fn dlg_units_to_px(units: i32, per_char_px: i32, units_per_char: i32) -> i32 {
    saturate_i32((units as i64 * per_char_px as i64 + units_per_char as i64 / 2).div_euclid(units_per_char as i64))
}

/// `v` cut to the `i32` range (rather than its low 32 bits).
fn saturate_i32(v: i64) -> i32 {
    v.clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

/// Pels to dialog units, rounded.
fn px_to_dlg_units(px: i32, per_char_px: i32, units_per_char: i32) -> i32 {
    if per_char_px <= 0 { return 0; }
    saturate_i32((px as i64 * units_per_char as i64 + per_char_px as i64 / 2).div_euclid(per_char_px as i64))
}

/// The product identifier of `ERRINFO`'s first-level messages: Warpine's
/// own (unverified; IBM's messages and identifiers are not public).
const ERRINFO_PRODUCT: &str = "WRP";

/// `ERRINFO`'s first-level message for error `id`, in the PM Reference's
/// form `xxxnnnns`: the product identifier, a four-digit message number
/// (the `PMERR_*` code, the error id's low word, in hex as `<pmerr.h>`
/// writes it) and the severity letter of its high word (`W`, `E`, `S`,
/// `U`; `E` for any other value). Warpine's own numbering (unverified).
pub(crate) fn error_info_message(id: u32) -> String {
    let severity = match id >> 16 {
        SEVERITY_WARNING => 'W',
        SEVERITY_SEVERE => 'S',
        SEVERITY_UNRECOVERABLE => 'U',
        _ => 'E',
    };
    format!("{ERRINFO_PRODUCT}{:04X}{severity}", id & 0xFFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ERRINFO's first level is `xxxnnnns` (PM Reference, ERRINFO's
    /// `offaoffszMsg`): Warpine's product id, the PMERR code, the severity.
    #[test]
    fn error_info_messages_follow_the_documented_form() {
        assert_eq!(error_info_message((SEVERITY_ERROR << 16) | PMERR_INVALID_HWND), "WRP1001E");
        assert_eq!(error_info_message((SEVERITY_WARNING << 16) | 0x1234), "WRP1234W");
        assert_eq!(error_info_message((SEVERITY_SEVERE << 16) | 0xABCD), "WRPABCDS");
        assert_eq!(error_info_message((SEVERITY_UNRECOVERABLE << 16) | 1), "WRP0001U");
        assert_eq!(error_info_message(0x12345), "WRP2345E", "an unknown severity");
    }

    /// WinNextChar goes over a whole character, in UTF-8 too (round
    /// fifty-eight: it stopped inside one).
    #[test]
    fn the_next_character_is_a_whole_one() {
        let l = crate::loader::Loader::new_mock();
        let next = |text: &[u8], cp| {
            l.guest_write_bytes(0x3000, text).unwrap();
            match l.next_char(GuestPtr::narrow(0x3000), cp) { GuestPtr::Narrow(at) => at - 0x3000, wide => panic!("{wide:?}") }
        };
        for (text, cp, n) in [("日a\0".as_bytes(), 1208, 3), ("é\0".as_bytes(), 1208, 2), (b"a\0", 1208, 1), (b"\0", 1208, 0), ("😀😀\0".as_bytes(), 1208, 4),
                              (b"\xE6\x97\0", 1208, 2), (b"\xE6\0", 1208, 1), (b"\x97\x97\0", 1208, 1), (b"\x93\xFAa\0", 932, 2), (b"\x93\xFA\0", 850, 1)] {
            assert_eq!(next(text, cp), n, "{text:?} in {cp}");
        }
    }

    /// Code review 2026-12-12: the program could DosFreeMem the block, and
    /// the thread's end then freed whatever the address had become.
    #[test]
    fn an_error_info_block_is_kept_from_dos_free_mem() {
        use crate::loader::{Loader, mutex_ext::MutexExt};
        let l = Loader::new_mock();
        let p = l.error_info_block(3, PMERR_INVALID_HWND).expect("a block");
        assert_eq!(l.dos_free_mem(p), crate::loader::ERROR_INVALID_ADDRESS);
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(p).is_some(), "still Warpine's");
    }

    /// The block holds the fixed part, one offset and the message; only the
    /// thread it was given to frees it, and only once.
    #[test]
    fn error_info_blocks_belong_to_their_thread() {
        let l = super::super::Loader::new_mock();
        let id = (SEVERITY_ERROR << 16) | PMERR_INVALID_HWND;
        let p = l.error_info_block(1, id).unwrap();
        let words: Vec<u32> = (0..5).map(|i| l.guest_read::<u32>(p + 4 * i).unwrap()).collect();
        assert_eq!(&words[..4], &[ERRINFO_SIZE, id, 1, ERRINFO_SIZE]);
        let msg_at = l.guest_read::<u16>(p + words[3]).unwrap() as u32;
        assert_eq!(l.guest_read_bytes(p + msg_at, 9).unwrap(), b"WRP1001E\0");
        assert!(!l.free_error_info(2, p), "another thread's block");
        assert!(!l.free_error_info(1, p + 4), "not a block");
        assert!(l.free_error_info(1, p));
        assert!(!l.free_error_info(1, p), "freed already");
    }

    #[test]
    fn dialog_units_convert_both_ways() {
        assert_eq!(dlg_units_to_px(8, 7, 4), 14);
        assert_eq!(px_to_dlg_units(14, 7, 4), 8);
        assert_eq!(dlg_units_to_px(-4, 16, 8), -8);
        assert_eq!(px_to_dlg_units(5, 0, 4), 0, "no metrics, no units");
    }

    /// Code review 2026-12-04: dialog units of a large value were cut to
    /// their low 32 bits (a sign flip); they saturate now.
    #[test]
    fn dialog_unit_conversions_saturate() {
        assert_eq!(dlg_units_to_px(i32::MAX, 16, 8), i32::MAX);
        assert_eq!(dlg_units_to_px(i32::MIN, 16, 8), i32::MIN);
        assert_eq!(px_to_dlg_units(i32::MAX, 1, 8), i32::MAX);
    }

    fn call(l: &super::super::Loader, ordinal: u32, args: &[u32]) -> u32 {
        use super::super::vm_backend::mock::MockVcpu;
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rsp = 0x1000;
        for (i, &a) in args.iter().enumerate() {
            l.guest_write::<u32>(0x1004 + i as u32 * 4, a).unwrap();
        }
        match l.handle_pmwin_call(&mut vcpu, 0, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {ordinal} returned {other:?}"),
        }
    }

    /// Code review 2026-12-04: WinDrawPointer added the program's (x, y)
    /// to each pel's place and WinCreatePointer subtracted its hot spot
    /// from the height, both overflowing (a panic in debug builds) near
    /// the ends of the range; WinMapDlgPoints added to its array address.
    /// They saturate or wrap now.
    #[test]
    fn pointer_and_dialog_point_arithmetic_does_not_overflow() {
        use super::super::pm_region::testing::setup;
        let (l, hwnd, hps) = setup();
        // A 2×4 mask bitmap (a 2×2 pointer).
        let hbm = l.shared.window_mgr.lock_or_recover()
            .create_bitmap(crate::gui::surface::Surface::new(2, 4), 1, 1);
        let hptr = call(&l, 717, &[HWND_DESKTOP, hbm, 1, 0, i32::MIN as u32]);
        assert_ne!(hptr, 0, "WinCreatePointer with a hot spot at i32::MIN");
        assert_eq!(call(&l, 732, &[hps, i32::MAX as u32, i32::MAX as u32, hptr, 0]), 1, "WinDrawPointer at the edge");
        assert_eq!(call(&l, 732, &[hps, i32::MIN as u32, i32::MIN as u32, hptr, 0]), 1);
        // WinMapDlgPoints over the end of the address space fails cleanly.
        assert_eq!(call(&l, 787, &[hwnd, u32::MAX - 3, 2, 1]), 0);
    }

    /// ADR-0193 rule 6 (round five): a PM call whose output cannot be
    /// written fails with a PM error and changes nothing: the window's
    /// position and text queries, a clip region not set, and a message not
    /// taken from the queue by WinGetMsg (it is still there for the next
    /// read). The output is in Warpine's protected memory (the thunks).
    #[test]
    fn pm_calls_with_an_unwritable_output_fail_and_change_nothing() {
        use super::super::pm_region::testing::{gpi, last_error, region, setup, win};
        const RO: u32 = super::super::constants::MAGIC_API_BASE as u32;
        let (l, hwnd, hps) = setup();
        assert_eq!(win(&l, 837, &[hwnd, RO]), 0, "WinQueryWindowPos");
        assert_eq!(last_error(&l), PMERR_PARAMETER_OUT_OF_RANGE);
        assert_eq!(win(&l, 840, &[hwnd, RO]), 0, "WinQueryWindowRect");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        assert_eq!(win(&l, 841, &[hwnd, 16, RO]), 0, "WinQueryWindowText");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        // GpiSetClipRegion: the clip stays as it was.
        let rgn = region(&l, hps, &[(0, 0, 10, 10)]);
        assert_ne!(gpi(&l, 516, &[hps, rgn, RO]), 1, "an unwritable old-region place fails the call");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        assert_eq!(gpi(&l, 436, &[hps]), 0, "no clip region was set (GpiQueryClipRegion)");
        // WinGetMsg into an unwritable QMSG leaves the message queued.
        const MSG: u32 = 0x1234;
        assert_eq!(win(&l, 919, &[hwnd, MSG, 1, 2]), 1, "WinPostMsg");
        assert_eq!(win(&l, 915, &[0, RO, 0, 0, 0]), 0, "WinGetMsg");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        const QMSG: u32 = 0x3000;
        assert_eq!(win(&l, 918, &[0, QMSG, 0, 0, 0, PM_REMOVE]), 1, "WinPeekMsg finds it still there");
        assert_eq!(l.guest_read::<u32>(QMSG + 4), Some(MSG));
    }

    /// ADR-0193 rule 6 (round five): GPI queries into an unwritable
    /// output fail with PMERR_INVALID_PARAMETERS instead of TRUE.
    #[test]
    fn gpi_queries_with_an_unwritable_output_fail() {
        use super::super::pm_region::testing::{gpi, last_error, setup};
        const RO: u32 = super::super::constants::MAGIC_API_BASE as u32;
        let (l, _, hps) = setup();
        assert_eq!(gpi(&l, 441, &[hps, RO]), 0, "GpiQueryCurrentPosition");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        assert_eq!(gpi(&l, 453, &[hps, 64, RO]), 0, "GpiQueryFontMetrics");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        // GpiQueryFonts writes neither output when one is unwritable.
        const REQ: u32 = 0x3000;
        l.guest_write::<i32>(REQ, 5).unwrap();
        // Public fonts asked for, so there are records to write (ADR-0205:
        // the result is GPI_ALTERROR on an error, the count of fonts not
        // returned otherwise).
        const QF_PUBLIC: u32 = 1;
        assert_eq!(gpi(&l, 586, &[hps, QF_PUBLIC, 0, REQ, 64, RO]), GPI_ALTERROR as u32, "GpiQueryFonts");
        assert_eq!(last_error(&l), PMERR_INVALID_PARAMETERS);
        assert_eq!(l.guest_read::<i32>(REQ), Some(5), "its count untouched");
        assert_eq!(gpi(&l, 453, &[hps, 64, 0x3100]), 1, "a writable one still works");
    }

    /// DP_MINI (PM Reference: "Bit map of a mini icon"): a pointer made
    /// with mini bitmaps draws them; one without draws its picture reduced
    /// to 16 pels; a mini bitmap that is no bitmap fails the creation.
    #[test]
    fn dp_mini_draws_the_mini_icon_or_the_picture_reduced() {
        use super::super::pm_region::testing::{pel, setup};
        let (l, _, hps) = setup();
        let bitmap = |w: u32, h: u32, color: u32| {
            let mut s = crate::gui::surface::Surface::new(w, h);
            s.buffer.fill(color);
            l.shared.window_mgr.lock_or_recover().create_bitmap(s, 24, 1)
        };
        // Masks of zeros: every pel opaque, black, or the colour bitmap's.
        let (mask, mini_mask, mini_red) = (bitmap(4, 8, 0), bitmap(2, 4, 0), bitmap(2, 2, 0x00FF_0000));
        const INFO: u32 = 0x2000;
        let put_info = |info: [u32; 7]| for (k, v) in info.into_iter().enumerate() {
            l.guest_write::<u32>(INFO + 4 * k as u32, v).unwrap();
        };
        put_info([1, 0, 0, mask, 0, mini_mask, mini_red]);
        let hptr = call(&l, 942, &[HWND_DESKTOP, INFO]);
        assert_ne!(hptr, 0, "WinCreatePointerIndirect with a mini icon");
        let bg = pel(&l, hps, 150, 80);
        assert_eq!(call(&l, 732, &[hps, 10, 10, hptr, DP_MINI]), 1);
        let red = pel(&l, hps, 10, 10);
        assert_ne!(red, bg, "the mini icon is drawn");
        assert_eq!(pel(&l, hps, 11, 11), red);
        assert_eq!(pel(&l, hps, 12, 10), bg, "two pels wide, the mini icon's size");
        assert_eq!(call(&l, 732, &[hps, 40, 10, hptr, 0]), 1);
        let black = pel(&l, hps, 43, 13);
        assert_ne!(black, red, "without DP_MINI the picture itself, four pels wide");
        // Without a mini icon: a 32-pel picture drawn 16 pels wide.
        let big = call(&l, 717, &[HWND_DESKTOP, bitmap(32, 64, 0), 1, 0, 0]);
        assert_eq!(call(&l, 732, &[hps, 60, 10, big, DP_MINI]), 1);
        assert_eq!(pel(&l, hps, 75, 25), black);
        assert_eq!((pel(&l, hps, 76, 10), pel(&l, hps, 60, 26)), (bg, bg), "16 pels, not 32");
        // A mini bitmap that is none fails the call.
        put_info([1, 0, 0, mask, 0, 0xDEAD, 0]);
        assert_eq!(call(&l, 942, &[HWND_DESKTOP, INFO]), 0);
    }

    /// WinDrawPointer of a system icon by its handle (no copy), as the
    /// Workplace classes draw their class icons: the object icons draw
    /// their pictures, a system pointer nothing (a program object without
    /// an icon of its own was a blank LaunchPad button, 2026-12-14).
    #[test]
    fn system_object_icons_draw_by_their_handles() {
        use super::super::pm_region::testing::setup;
        let (l, hwnd, hps) = setup();
        let surface = l.shared.window_mgr.lock_or_recover().frame_surface(hwnd).expect("a surface");
        let pels = || {
            let s = surface.lock_or_recover();
            (0..s.width as i32).flat_map(|x| (0..s.height as i32).map(move |y| (x, y))).map(|(x, y)| s.pel(x, y)).collect::<Vec<_>>()
        };
        let drawn = |sptr: u32| {
            let before = pels();
            let hptr = call(&l, 828, &[HWND_DESKTOP, sptr, 0]);
            assert_ne!(hptr, 0, "SPTR {sptr} has a handle");
            assert_eq!(call(&l, 732, &[hps, 10, 10, hptr, 0]), 1, "WinDrawPointer SPTR {sptr}");
            before.iter().zip(&pels()).filter(|(a, b)| a != b).count()
        };
        for sptr in [SPTR_PROGRAM, SPTR_FILE, SPTR_FOLDER, SPTR_MULTFILE, SPTR_APPICON] {
            assert!(drawn(sptr) > 0, "SPTR {sptr} draws its picture");
        }
        assert_eq!(drawn(SPTR_ARROW), 0, "a system pointer draws nothing");
    }

    /// HiDPI step 5: WinDrawPointer of a system icon carries its 64-pel
    /// render: the pels are the 32-pel icon's, while a surface at 2 draws
    /// the render in its host pixels (detail inside the cells).
    #[test]
    fn system_icons_carry_their_larger_render_to_a_scaled_surface() {
        use super::super::pm_region::testing::setup;
        let (l, hwnd, hps) = setup();
        let surface = l.shared.window_mgr.lock_or_recover().frame_surface(hwnd).expect("a surface");
        surface.lock_or_recover().set_dp(2.0);
        let hptr = call(&l, 828, &[HWND_DESKTOP, SPTR_ICONINFORMATION, 1]);
        assert_ne!(hptr, 0, "a copy of the information icon");
        assert_eq!(call(&l, 732, &[hps, 10, 10, hptr, 0]), 1);
        let mut s = surface.lock_or_recover();
        let icon = crate::gui::assets::icon(SPTR_ICONINFORMATION).expect("the icon");
        let n = crate::gui::assets::ICON_SIZE as i32;
        let pel_at = |c: i32, r: i32| icon[(r * n + c) as usize];
        let (c, r) = (0..n * n).map(|i| (i % n, i / n)).find(|&(c, r)| pel_at(c, r).is_some()).expect("an opaque pel");
        let origin = s.pel(0, 0).is_some();
        assert!(origin, "the surface has pels");
        // The PS's origin may differ from the surface's: find the icon's pel
        // there by comparing the whole picture's opaque pels.
        let shown = (0..s.width as i32).flat_map(|x| (0..s.height as i32).map(move |y| (x, y)))
            .filter(|&(x, y)| s.pel(x, y) == pel_at(c, r)).count();
        assert!(shown > 0, "the icon's pels are drawn");
        let h = s.hires().expect("a copy");
        let inside = (0..h.height as usize).map(|y| (0..h.width as usize / 2).filter(|&k| {
            let i = y * h.width as usize + 2 * k;
            h.buffer[i] != h.buffer[i + 1]
        }).count()).sum::<usize>();
        assert!(inside > 20, "the render's detail inside the cells: {inside}");
    }

    /// Code review 2026-12-08: geometry from a profile record
    /// (`WinRestoreWindowPos`) or another caller reached the window
    /// unbounded, so `x + cx` overflowed; `set_window_pos` bounds it.
    #[test]
    fn window_geometry_is_bounded_where_it_is_set() {
        use super::super::constants::MAX_WINDOW_COORD as M;
        use super::super::pm_region::testing::setup;
        let (l, hwnd, _) = setup();
        l.set_window_pos(hwnd, 0, i32::MAX, i32::MIN, i32::MAX, -5, SWP_MOVE | SWP_SIZE);
        let w = l.shared.window_mgr.lock_or_recover().get_window(hwnd).map(|w| (w.x, w.y, w.cx, w.cy));
        assert_eq!(w, Some((M, -M, M, 0)));
    }

    #[test]
    fn characters_go_to_upper_case() {
        assert_eq!(upper_char(b'a' as u32, 850), b'A' as u32);
        assert_eq!(upper_char(0x82, 850), 0x90, "é to É in codepage 850");
        assert_eq!(upper_char(b'1' as u32, 437), b'1' as u32);
    }
}
