// SPDX-License-Identifier: GPL-3.0-or-later
//! Users' background choices (ADR-0208): a palette's colour or wallpaper
//! dropped on a window, and the choice kept for the program.
//!
//! - A palette (the Workplace Shell's Color Palette and Wallpaper Palette)
//!   drags one item of Warpine's own rendering mechanism
//!   `<DRM_WRPPRESPARAM,DRF_WRPCOLOR>` or `<DRM_WRPPRESPARAM,DRF_WRPWALLPAPER>`,
//!   its value in the item's source name (`pm_records::parse_palette_item`).
//! - The target's process answers for any window under the pointer, before
//!   its procedure is called, as OS/2's palettes change any window: over it
//!   `DOR_DROP`, on the drop `PP_BACKGROUNDCOLOR` (`PP_FOREGROUNDCOLOR` when
//!   the drop copies, Ctrl held) or `WRP_PP_BACKGROUNDIMAGE` set on the
//!   window, "DEFAULT" removing it, `WM_PRESPARAMCHANGED` posted to the
//!   windows that hear of it and `DM_ENDCONVERSATION` to the source. Only a
//!   `DRAGINFO` of a real drag is honoured (`info_items`).
//! - Without a drag (the palettes' Apply to…, for the keyboard, WCAG 2.1.1)
//!   a palette posts [`WM_WRPAPPLYPALETTE`] to a window: mp1 a string
//!   handle (`DrgAddStrHandle`, the session's) of "FORMAT|VALUE", mp2 1 for
//!   the text's colour; the window's process applies it as a drop.
//! - The choice is kept in the user profile, application
//!   `WrpPM:PresParams`, under the program (its OS/2 path) and the window's
//!   path of class and ID from its top-level window
//!   (`pm_records::encode_presparam_record`); a window made with that path
//!   gets it again, after its own presentation parameters, and once more
//!   when the program has built its top-level window: at its first show
//!   (`WinShowWindow`, `WinSetWindowPos` / `WinSetMultWindowPos` with
//!   `SWP_SHOW`), when a dialog starts (after `WM_INITDLG`), or, for a
//!   window made visible, at the first message dispatched to it, so the
//!   user's choice wins over what the program sets while it builds the
//!   window; what it sets later stands (the user's choice, 2026-12-17).
//!   Windows of one program with the same path (several frames of one
//!   resource) share one choice, so a drop on one is applied to all of them
//!   at once. A package's process keeps its own profile (ADR-0165 step 6).
//! - The sample of a font dialog is the exception: a colour given to it is
//!   the dialog's choice (`pm_fontdlg.rs`, `FNTM_COLORCHANGED`), written
//!   into the program's `FONTDLG` and not kept here.

use std::collections::{HashMap, HashSet};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::pm_drag::{DMFL_TARGETFAIL, DMFL_TARGETSUCCESSFUL, DM_DRAGOVER, DM_DROP, DM_ENDCONVERSATION, DOR_DROP, DOR_NEVERDROP, DO_COPY};
use super::pm_presparam::{PP_BACKGROUNDCOLOR, PP_FOREGROUNDCOLOR, WM_PRESPARAMCHANGED};
use super::pm_records::{encode_presparam_record, parse_palette_item, parse_presparam_record, PaletteItem,
                        DRM_WRPPRESPARAM, RECORD_ATTRIBUTES};
use super::pm_structs::{DIT_SOURCE, DRAGINFO_SIZE};
use super::pm_wallpaper::WRP_PP_BACKGROUNDIMAGE;
use super::{ApiResult, Loader};

/// Apply a palette's item to the window it is posted to (Warpine's own,
/// unverified; `os2/warpine.h`).
pub const WM_WRPAPPLYPALETTE: u32 = 0x0FB8;
/// mp2's bit of [`WM_WRPAPPLYPALETTE`]: a colour for the text.
pub const WRP_PALETTE_FOREGROUND: u32 = 1;

/// The user profile's application of the kept choices.
pub const PRESPARAM_APP: &[u8] = b"WrpPM:PresParams";
/// The deepest window path kept.
const MAX_PATH_DEPTH: usize = 16;
/// The most windows of one program whose choices are kept in the process.
const MAX_KEPT_WINDOWS: usize = 256;
/// The most top-level windows waiting for their first show (then
/// forgotten whole: such a window keeps what it was given when made).
const MAX_PENDING: usize = 4096;

/// The choices kept for this program, read from the profile once.
#[derive(Default)]
pub struct UserPresParams {
    loaded: bool,
    pub(super) windows: HashMap<Vec<u8>, Vec<(u32, Vec<u8>)>>,
    /// Top-level windows given choices when made, waiting to be given
    /// them again once built (their first show); a handle leaves it when
    /// its window is destroyed, so a later window reusing it is new.
    pending: HashSet<u32>,
}

impl Loader {
    /// The palette item of the drag `pdinfo` (its first item), if it is
    /// a palette's.
    pub(crate) fn palette_item(&self, pdinfo: u32) -> Option<PaletteItem> {
        let n = self.info_items(pdinfo)?;
        if n == 0 { return None; }
        let item = pdinfo.checked_add(DRAGINFO_SIZE)?;
        let rmf = self.item_rmf(item)?;
        let (_, format) = rmf.iter().find(|(m, _)| m == DRM_WRPPRESPARAM)?;
        let tid = super::interrupt::current_vcpu().unwrap_or(0);
        let source = self.hstr_bytes(tid, self.item_hstr(item, DIT_SOURCE))?;
        parse_palette_item(format, &source)
    }

    /// `DM_DRAGOVER` / `DM_DROP` of a palette's drag over `hwnd` (any
    /// window); `None` for other drags and messages.
    pub(crate) fn palette_drop_message(&self, hwnd: u32, msg: u32, pdinfo: u32) -> Option<ApiResult> {
        if !matches!(msg, DM_DRAGOVER | DM_DROP) { return None; }
        let Some(item) = self.palette_item(pdinfo) else {
            // Not a palette's: the window's own business.
            return None;
        };
        let header = self.drag_header(pdinfo);
        let copy = header.as_ref().is_some_and(|h| h.operation == DO_COPY);
        if msg == DM_DRAGOVER {
            let wallpaper = matches!(item, PaletteItem::Wallpaper { .. } | PaletteItem::Default { wallpaper: true });
            let usable = !(matches!(item, PaletteItem::Wallpaper { .. }) && copy)
                && !(wallpaper && self.font_sample_dialog(hwnd).is_some());
            return Some(ApiResult::Normal(if usable { DOR_DROP | u32::from(header.map_or(0, |h| h.operation)) << 16 } else { DOR_NEVERDROP }));
        }
        let done = self.apply_palette_item(hwnd, &item, copy);
        if let Some(source) = header.map(|h| h.hwnd_source).filter(|&s| s != 0) {
            self.post_to_window(source, DM_ENDCONVERSATION, 0, if done { DMFL_TARGETSUCCESSFUL } else { DMFL_TARGETFAIL });
        }
        Some(self.palette_answer(hwnd, 0))
    }

    /// `ret`, the answer to a palette's message applied to `hwnd`, after
    /// what a font dialog whose sample it is has to tell its procedure.
    fn palette_answer(&self, hwnd: u32, ret: u32) -> ApiResult {
        match self.font_sample_dialog(hwnd) {
            Some(dialog) => self.std_flush(dialog, ApiResult::Normal(ret)),
            None => ApiResult::Normal(ret),
        }
    }

    /// [`WM_WRPAPPLYPALETTE`] posted to `hwnd` (a frame: to its client):
    /// the item its string handle `hstr` names, applied as a drop; `None`
    /// for other messages.
    pub(crate) fn palette_apply_message(&self, hwnd: u32, msg: u32, hstr: u32, flags: u32) -> Option<ApiResult> {
        if msg != WM_WRPAPPLYPALETTE { return None; }
        let tid = super::interrupt::current_vcpu().unwrap_or(0);
        let item = self.hstr_bytes(tid, hstr).and_then(|text| {
            let at = text.iter().position(|&b| b == b'|')?;
            parse_palette_item(std::str::from_utf8(&text[..at]).ok()?, &text[at + 1..])
        });
        // Posted to a frame: its client, which lies over the frame's colour.
        let target = self.shared.window_mgr.lock_or_recover().find_child_by_id(hwnd, FID_CLIENT).unwrap_or(hwnd);
        let done = item.is_some_and(|i| self.apply_palette_item(target, &i, flags & WRP_PALETTE_FOREGROUND != 0));
        Some(self.palette_answer(target, u32::from(done)))
    }

    /// Apply a palette's `item` to `hwnd` (`foreground`: a colour for the
    /// text) and keep it for the program. Whether it was applied.
    pub(crate) fn apply_palette_item(&self, hwnd: u32, item: &PaletteItem, foreground: bool) -> bool {
        if let Some(dialog) = self.font_sample_dialog(hwnd) { return self.font_dlg_color(dialog, item, foreground); }
        let (id, value) = match item {
            PaletteItem::Color(rgb) => (if foreground { PP_FOREGROUNDCOLOR } else { PP_BACKGROUNDCOLOR }, Some(rgb.to_le_bytes().to_vec())),
            PaletteItem::Wallpaper { mode, scale, path } => {
                let spec = super::wallpaper_codec::WallpaperSpec { mode: *mode, scale: *scale, path: path.clone() };
                (WRP_PP_BACKGROUNDIMAGE, Some(super::wallpaper_codec::encode_value(&spec)))
            }
            PaletteItem::Default { wallpaper: true } => (WRP_PP_BACKGROUNDIMAGE, None),
            PaletteItem::Default { wallpaper: false } => (if foreground { PP_FOREGROUNDCOLOR } else { PP_BACKGROUNDCOLOR }, None),
        };
        if !self.set_window_presparam(hwnd, id, value.as_deref()) { return false; }
        // The program's other windows of the same path share the kept
        // choice: they show it at once too.
        if let Some(path) = self.window_path(hwnd) {
            let handles = self.shared.window_mgr.lock_or_recover().window_handles();
            for h in handles.into_iter().filter(|&h| h != hwnd) {
                if self.window_path(h).as_ref() == Some(&path) { self.set_window_presparam(h, id, value.as_deref()); }
            }
        }
        self.keep_user_presparam(hwnd, id, value);
        true
    }

    /// Set (or, `None`, remove) attribute `id` of `hwnd` as the user's
    /// choice: `WM_PRESPARAMCHANGED` posted to every window that hears of
    /// it, its top-level window repainted.
    fn set_window_presparam(&self, hwnd: u32, id: u32, value: Option<&[u8]>) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window_mut(hwnd) else { return false };
        let changed = match value {
            Some(v) => w.pres_params.set(id, v),
            None => { w.pres_params.remove(id); true }
        };
        if !changed { return false; }
        let told = wm.announce_pres_param(hwnd, id);
        for (h, _) in told { wm.post_msg(h, WM_PRESPARAMCHANGED, id, 0); }
        // Seen at once: its top-level window repaints whole, so a client
        // its frame erases (WM_ERASEBACKGROUND) is filled again too.
        let mut top = hwnd;
        for _ in 0..MAX_PATH_DEPTH {
            match wm.get_window(top).map(|w| w.parent) {
                Some(p) if p != 0 && p != HWND_DESKTOP && wm.get_window(p).is_some() => top = p,
                _ => break,
            }
        }
        wm.invalidate(top, None, true);
        true
    }

    /// The program's name in its kept choices: its OS/2 path, else its
    /// host file's.
    fn program_key(&self) -> Vec<u8> {
        let os2 = self.shared.exe_drive_path.lock_or_recover().clone();
        os2.unwrap_or_else(|| self.shared.exe_name.lock_or_recover().clone()).to_ascii_uppercase().into_bytes()
    }

    /// `hwnd`'s path from its top-level window: each window's class and ID,
    /// "CLASS#ID", joined by "/"; `None` past [`MAX_PATH_DEPTH`].
    pub(crate) fn window_path(&self, hwnd: u32) -> Option<Vec<u8>> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let mut parts = Vec::new();
        let mut h = hwnd;
        for _ in 0..MAX_PATH_DEPTH {
            let w = wm.get_window(h)?;
            parts.push(format!("{}#{}", w.class_name, w.id & 0xFFFF));
            if w.parent == 0 || w.parent == HWND_DESKTOP || wm.get_window(w.parent).is_none() {
                parts.reverse();
                return Some(parts.join("/").into_bytes());
            }
            h = w.parent;
        }
        None
    }

    /// The profile key of `hwnd`'s choices.
    fn presparam_key(&self, hwnd: u32) -> Option<Vec<u8>> {
        let mut key = self.program_key();
        key.push(b'|');
        key.extend(self.window_path(hwnd)?);
        Some(key)
    }

    /// Keep the user's choice of attribute `id` for `hwnd` (`None`: its
    /// default again) in the user profile.
    fn keep_user_presparam(&self, hwnd: u32, id: u32, value: Option<Vec<u8>>) {
        let Some(key) = self.presparam_key(hwnd) else { return };
        let mut params = self.kept_presparams(&key);
        params.retain(|(i, _)| *i != id);
        if let Some(v) = value { params.push((id, v)); }
        let record = (!params.is_empty()).then(|| encode_presparam_record(&params));
        {
            let held = super::pmshapi::take_write_lock(&self.shared.profiles, &self.shared.drive_mgr, HINI_USERPROFILE);
            let profiles = self.shared.profiles.lock_or_recover();
            profiles.holding(held, || {
                let dm = self.shared.drive_mgr.lock_or_recover();
                let _ = profiles.write(&dm, HINI_USERPROFILE, PRESPARAM_APP, Some(&key), record.as_deref());
            });
        }
        let mut kept = self.shared.user_presparams.lock_or_recover();
        if kept.loaded {
            match params.is_empty() {
                true => { kept.windows.remove(&key); }
                false if kept.windows.len() < MAX_KEPT_WINDOWS || kept.windows.contains_key(&key) => { kept.windows.insert(key, params); }
                false => {}
            }
        }
    }

    /// The choices kept under `key`, read from the profile.
    fn kept_presparams(&self, key: &[u8]) -> Vec<(u32, Vec<u8>)> {
        let profiles = self.shared.profiles.lock_or_recover();
        let dm = self.shared.drive_mgr.lock_or_recover();
        profiles.query_value(&dm, HINI_USERPROFILE, PRESPARAM_APP, key).ok()
            .and_then(|v| parse_presparam_record(&v)).unwrap_or_default()
    }

    /// Load this program's kept choices from the profile, once.
    fn load_user_presparams(&self) {
        if self.shared.user_presparams.lock_or_recover().loaded { return; }
        let mut prefix = self.program_key();
        prefix.push(b'|');
        let mut windows = HashMap::new();
        {
            let profiles = self.shared.profiles.lock_or_recover();
            let dm = self.shared.drive_mgr.lock_or_recover();
            let names = profiles.query_names(&dm, HINI_USERPROFILE, Some(PRESPARAM_APP)).unwrap_or_default();
            for key in names.split(|&b| b == 0).filter(|k| !k.is_empty()).map(<[u8]>::to_vec) {
                if !key.starts_with(&prefix) || windows.len() >= MAX_KEPT_WINDOWS { continue; }
                if let Some(params) = profiles.query_value(&dm, HINI_USERPROFILE, PRESPARAM_APP, &key).ok()
                    .and_then(|v| parse_presparam_record(&v)) {
                    windows.insert(key, params);
                }
            }
        }
        let mut kept = self.shared.user_presparams.lock_or_recover();
        kept.windows = windows;
        kept.loaded = true;
    }

    /// A window made: given the user's kept choices for its path and its
    /// children's, after their own presentation parameters; a top-level
    /// one that got any waits to be given them again once built
    /// ([`Self::apply_user_presparams_on_show`]).
    pub(crate) fn apply_user_presparams_on_create(&self, hwnd: u32) {
        if !self.apply_user_presparams(hwnd) { return; }
        let top = self.shared.window_mgr.lock_or_recover().get_window(hwnd)
            .is_some_and(|w| w.parent == 0 || w.parent == HWND_DESKTOP);
        if !top { return; }
        let mut kept = self.shared.user_presparams.lock_or_recover();
        if kept.pending.len() >= MAX_PENDING { kept.pending.clear(); }
        kept.pending.insert(hwnd);
    }

    /// `hwnd` shown, a dialog started, or a message dispatched to `hwnd`:
    /// its top-level window, if it waits (made with kept choices and not
    /// yet given them again), is given them again over what the program
    /// set while building it, and repainted. Visible windows only, but for
    /// `showing` (the window is about to be shown).
    pub(crate) fn apply_user_presparams_on_show(&self, hwnd: u32, showing: bool) {
        if self.shared.user_presparams.lock_or_recover().pending.is_empty() { return; }
        let top = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let mut top = hwnd;
            for _ in 0..MAX_PATH_DEPTH {
                match wm.get_window(top).map(|w| w.parent) {
                    Some(p) if p != 0 && p != HWND_DESKTOP && wm.get_window(p).is_some() => top = p,
                    _ => break,
                }
            }
            match wm.get_window(top) {
                Some(w) if showing || w.visible => top,
                _ => return,
            }
        };
        if !self.shared.user_presparams.lock_or_recover().pending.remove(&top) { return; }
        if self.apply_user_presparams(top) {
            self.shared.window_mgr.lock_or_recover().invalidate(top, None, true);
        }
    }

    /// Windows destroyed: no longer waiting for their first show.
    pub(crate) fn forget_destroyed_user_presparams_windows(&self) {
        let waiting: Vec<u32> = {
            let kept = self.shared.user_presparams.lock_or_recover();
            if kept.pending.is_empty() { return; }
            kept.pending.iter().copied().collect()
        };
        let gone: Vec<u32> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            waiting.into_iter().filter(|&h| !wm.is_window(h)).collect()
        };
        let mut kept = self.shared.user_presparams.lock_or_recover();
        for h in gone { kept.pending.remove(&h); }
    }

    /// Give `hwnd` and the windows inside it the user's kept choices for
    /// their paths, after their own presentation parameters (no
    /// `WM_PRESPARAMCHANGED`, as for a window's own when it is made).
    /// Whether any window got one.
    pub(crate) fn apply_user_presparams(&self, hwnd: u32) -> bool {
        self.load_user_presparams();
        if self.shared.user_presparams.lock_or_recover().windows.is_empty() { return false; }
        let windows: Vec<u32> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let mut out = vec![hwnd];
            let mut i = 0;
            while i < out.len() && out.len() < MAX_KEPT_WINDOWS {
                if let Some(w) = wm.get_window(out[i]) { out.extend(w.children.iter().copied()); }
                i += 1;
            }
            out
        };
        let mut any = false;
        for h in windows {
            // One kept before the sample's colours were the dialog's.
            if self.font_sample_dialog(h).is_some() { continue; }
            let Some(key) = self.presparam_key(h) else { continue };
            let Some(params) = self.shared.user_presparams.lock_or_recover().windows.get(&key).cloned() else { continue };
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if let Some(w) = wm.get_window_mut(h) {
                for (id, v) in &params {
                    if RECORD_ATTRIBUTES.iter().any(|(i, _)| i == id) { w.pres_params.set(*id, v); any = true; }
                }
            }
        }
        any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with a client and a static control in it, on a mock with
    /// drive C, the program at `C:\APP.EXE`.
    fn fixture() -> (Loader, tempfile::TempDir, u32, u32) {
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().expect("tempdir");
        loader.shared.drive_mgr.lock_or_recover().mount(2,
            Box::new(super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).expect("backend")));
        *loader.shared.exe_drive_path.lock_or_recover() = Some("C:\\APP.EXE".into());
        let (frame, ctl) = make_windows(&loader);
        (loader, dir, frame, ctl)
    }

    fn make_windows(loader: &Loader) -> (u32, u32) {
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let frame = wm.create_window("App".into(), 0, 0);
        wm.get_window_mut(frame).unwrap().id = 7;
        let ctl = wm.create_window("WC_STATIC".into(), frame, 0);
        wm.get_window_mut(ctl).unwrap().id = 42;
        (frame, ctl)
    }

    #[test]
    fn a_window_path_names_each_class_and_id() {
        let (loader, _dir, _frame, ctl) = fixture();
        assert_eq!(loader.window_path(ctl), Some(b"App#7/WC_STATIC#42".to_vec()));
    }

    /// A dropped colour is set and kept; the next window of the same path
    /// gets it again; "DEFAULT" removes both.
    #[test]
    fn a_dropped_colour_is_kept_for_the_program_and_applied_again() {
        let (loader, _dir, _frame, ctl) = fixture();
        assert!(loader.apply_palette_item(ctl, &PaletteItem::Color(0x12_3456), false));
        let colour = |h| loader.shared.window_mgr.lock_or_recover().pres_color(h, PP_BACKGROUNDCOLOR, true);
        assert_eq!(colour(ctl), Some(0x12_3456));
        // A new process of the same program: its kept choices load afresh.
        *loader.shared.user_presparams.lock_or_recover() = UserPresParams::default();
        let (frame2, ctl2) = make_windows(&loader);
        loader.apply_user_presparams(frame2);
        assert_eq!(colour(ctl2), Some(0x12_3456), "applied again");
        assert!(loader.apply_palette_item(ctl2, &PaletteItem::Default { wallpaper: false }, false));
        assert_eq!(colour(ctl2), None);
        assert!(loader.kept_presparams(&loader.presparam_key(ctl2).unwrap()).is_empty(), "the record is gone");
    }

    /// A colour the program sets after making the window gives way to the
    /// user's at the first show, once.
    #[test]
    fn the_first_show_gives_the_users_choice_back() {
        let (loader, _dir, frame, _ctl) = fixture();
        assert!(loader.apply_palette_item(frame, &PaletteItem::Color(0x00_8000), false));
        let colour = |h| loader.shared.window_mgr.lock_or_recover().pres_color(h, PP_BACKGROUNDCOLOR, true);
        *loader.shared.user_presparams.lock_or_recover() = UserPresParams::default();
        let (frame2, _) = make_windows(&loader);
        loader.apply_user_presparams_on_create(frame2);
        // The program's own, set after it made the window.
        let program_sets = || loader.shared.window_mgr.lock_or_recover().get_window_mut(frame2).unwrap()
            .pres_params.set(PP_BACKGROUNDCOLOR, &0x00_0080u32.to_le_bytes());
        program_sets();
        loader.apply_user_presparams_on_show(frame2, false);
        assert_eq!(colour(frame2), Some(0x00_0080), "hidden and not being shown: still building");
        loader.apply_user_presparams_on_show(frame2, true);
        assert_eq!(colour(frame2), Some(0x00_8000), "the user's at the first show");
        program_sets();
        loader.apply_user_presparams_on_show(frame2, true);
        assert_eq!(colour(frame2), Some(0x00_0080), "the program's later change stands");
    }

    /// A window made visible (`WS_VISIBLE`) gets the choice back at the
    /// first message dispatched to it or to a window inside it.
    #[test]
    fn a_window_made_visible_gets_the_choice_back_at_its_first_message() {
        let (loader, _dir, frame, _ctl) = fixture();
        assert!(loader.apply_palette_item(frame, &PaletteItem::Color(0x00_8000), false));
        *loader.shared.user_presparams.lock_or_recover() = UserPresParams::default();
        let (frame2, ctl2) = make_windows(&loader);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame2).unwrap().visible = true;
        loader.apply_user_presparams_on_create(frame2);
        loader.shared.window_mgr.lock_or_recover().get_window_mut(frame2).unwrap()
            .pres_params.set(PP_BACKGROUNDCOLOR, &0x00_0080u32.to_le_bytes());
        loader.apply_user_presparams_on_show(ctl2, false);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().pres_color(frame2, PP_BACKGROUNDCOLOR, true), Some(0x00_8000));
    }

    /// A destroyed window no longer waits: a new window given its handle
    /// waits on its own terms, and the table holds no stale handles.
    #[test]
    fn a_destroyed_window_no_longer_waits_for_its_first_show() {
        let (loader, _dir, frame, _ctl) = fixture();
        assert!(loader.apply_palette_item(frame, &PaletteItem::Color(0x00_8000), false));
        *loader.shared.user_presparams.lock_or_recover() = UserPresParams::default();
        let (frame2, _) = make_windows(&loader);
        loader.apply_user_presparams_on_create(frame2);
        assert!(loader.shared.user_presparams.lock_or_recover().pending.contains(&frame2));
        loader.shared.window_mgr.lock_or_recover().destroy_window(frame2);
        loader.forget_destroyed_user_presparams_windows();
        assert!(!loader.shared.user_presparams.lock_or_recover().pending.contains(&frame2));
    }

    /// The program's windows of the same path share one choice: a drop on
    /// one shows on the others at once.
    #[test]
    fn windows_of_the_same_path_share_the_choice() {
        let (loader, _dir, frame, ctl) = fixture();
        let (frame2, ctl2) = make_windows(&loader);
        assert!(loader.apply_palette_item(ctl, &PaletteItem::Color(0x12_3456), false));
        let colour = |h| loader.shared.window_mgr.lock_or_recover().pres_color(h, PP_BACKGROUNDCOLOR, true);
        assert_eq!(colour(ctl2), Some(0x12_3456), "the other frame's control of the same path");
        assert_eq!(colour(frame2), None, "its frame keeps its own");
        assert_eq!(colour(frame), None);
    }

    /// Ctrl (a copying drop) colours the text; a wallpaper is kept as the
    /// attribute's value.
    #[test]
    fn ctrl_colours_the_text_and_a_wallpaper_is_kept_whole() {
        let (loader, _dir, _frame, ctl) = fixture();
        assert!(loader.apply_palette_item(ctl, &PaletteItem::Color(0xFF_0000), true));
        let wm = || loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm().pres_color(ctl, PP_FOREGROUNDCOLOR, true), Some(0xFF_0000));
        let item = PaletteItem::Wallpaper { mode: 1, scale: 1, path: b"C:\\W.PNG".to_vec() };
        assert!(loader.apply_palette_item(ctl, &item, false));
        assert_eq!(loader.wallpaper_of(ctl, true).map(|(s, own)| (s.mode, s.path, own)), Some((1, b"C:\\W.PNG".to_vec(), true)));
        let kept = loader.kept_presparams(&loader.presparam_key(ctl).unwrap());
        assert_eq!(kept.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![PP_FOREGROUNDCOLOR, WRP_PP_BACKGROUNDIMAGE]);
    }

    /// Apply to…: a posted item's string handle applied, a bad one not.
    #[test]
    fn a_posted_palette_item_is_applied() {
        let (loader, _dir, _frame, ctl) = fixture();
        let good = loader.shared.window_mgr.lock_or_recover().drag.strings.add(b"DRF_WRPCOLOR|#00FF00").expect("handle");
        let bad = loader.shared.window_mgr.lock_or_recover().drag.strings.add(b"DRF_WRPCOLOR|green").expect("handle");
        assert!(matches!(loader.palette_apply_message(ctl, WM_WRPAPPLYPALETTE, good, WRP_PALETTE_FOREGROUND), Some(ApiResult::Normal(1))));
        assert_eq!(loader.shared.window_mgr.lock_or_recover().pres_color(ctl, PP_FOREGROUNDCOLOR, true), Some(0x00FF00));
        assert!(matches!(loader.palette_apply_message(ctl, WM_WRPAPPLYPALETTE, bad, 0), Some(ApiResult::Normal(0))));
        assert!(loader.palette_apply_message(ctl, WM_PRESPARAMCHANGED, good, 0).is_none());
    }

    /// A DRAGINFO that is no drag's (a forged DM_DROP) is not a palette's.
    #[test]
    fn a_forged_drop_is_not_a_palettes() {
        let (loader, _dir, _frame, ctl) = fixture();
        assert_eq!(loader.palette_item(0x0040_0000), None);
        assert!(loader.palette_drop_message(ctl, DM_DROP, 0x0040_0000).is_none());
    }
}
