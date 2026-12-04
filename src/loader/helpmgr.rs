// SPDX-License-Identifier: GPL-3.0-or-later
//
// HELPMGR: the Help Manager calls and a first help window (ADR-0143).
//
// Programs create a help instance at start-up, associate it with their
// main window and load a help table; many refuse to start when that
// fails. Warpine accepts all of it and keeps the records — the HELPINIT
// fields, help tables, associations. A help instance is a hidden object
// window. Its procedure shows a panel for `HM_DISPLAY_HELP` (by number or
// name, from the instance's help libraries) as plain text in a read-only
// window, and hides that window for `HM_DISMISS_WINDOW`. The window's
// viewer (`pm_helpview.rs`, ADR-0146 phase 2) draws the panel's styles and
// follows its links; the contents and the index link to their panels.
//
// Help libraries (unverified order): each name of HELPINIT's blank-separated
// list as given (a bare name in the current directory), then in each
// directory of the process's `HELP` variable, then Warpine's built-in
// libraries (`WPHELP.HLP`, compiled from `assets/help/wphelp.ipf`).
//
// Behaviour follows the IBM PM Reference: `WinCreateHelpInstance` returns
// the instance's window handle (NULLHANDLE on error), `WinAssociateHelpInstance`
// with NULLHANDLE removes the association, and `WinQueryHelpInstance`
// traces the parent chain, then the owner chain, until it finds an
// associated window.

use std::collections::{HashMap, HashSet};

use super::constants::*;
use super::help_table::{self, HelpItem};
use super::pm_hook::{CallChain, ChainEnd, ChainThen};
use super::mutex_ext::MutexExt;
use super::ApiResult;
use super::pm_types::WindowManager;

/// Window class of help instances.
pub const HELP_INSTANCE_CLASS: &str = "#HelpInstance";

/// Warpine's built-in help libraries: name, bytes (ADR-0143).
const BUILTIN_LIBRARIES: [(&str, &[u8]); 1] = [("WPHELP.HLP", include_bytes!("../../assets/help/wphelp.hlp"))];
/// The largest help library read from a drive.
const MAX_LIBRARY_BYTES: u64 = 16 << 20;
/// The longest panel name read from the program (`HM_PANELNAME`).
const MAX_PANEL_NAME: usize = 256;
/// The help window's size (unverified: Warpine's own) and its text's margin.
const HELP_WINDOW_CX: i32 = 440;
const HELP_WINDOW_CY: i32 = 320;
const HELP_WINDOW_MARGIN: i32 = 4;
/// The help window's viewer, and its scroll bar.
const HELP_TEXT_ID: u32 = 1;
pub const HELP_SCROLL_ID: u32 = 2;
/// The contents window's title (unverified: Warpine's own).
const HELP_CONTENTS_TITLE: &[u8] = b"Contents";
const HELP_INDEX_TITLE: &[u8] = b"Index";

/// Which panel `HM_DISPLAY_HELP` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelKey {
    /// `HM_RESOURCEID`: its `res=` number.
    Number(u16),
    /// `HM_PANELNAME`: its `name=` (or `id=`) name.
    Name(Vec<u8>),
}

/// A panel found in a library: its title, formatted lines and their plain
/// text (codepage text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panel {
    pub title: Vec<u8>,
    pub lines: Vec<super::ipf_file::Line>,
    pub text: Vec<u8>,
    /// The codepage title and text are in (the library's NLS table).
    pub codepage: u32,
    /// The library it came from, whose panels its links name.
    pub library: Option<String>,
}

impl Panel {
    /// A panel of `lines`, its text taken from them.
    fn new(title: Vec<u8>, lines: Vec<super::ipf_file::Line>, codepage: u32) -> Panel {
        let text = super::ipf_file::lines_text(&lines);
        Panel { title, lines, text, codepage, library: None }
    }
}

/// Panel `key` of the help library in `data`: `Ok(None)` when the library
/// has no such panel, `Err(HMERR_INVALID_LIB_FILE)` when it is not one.
pub fn find_panel(data: &[u8], key: &PanelKey) -> Result<Option<Panel>, u32> {
    use super::ipf_file as ipf;
    let bad = |_| HMERR_INVALID_LIB_FILE;
    let header = ipf::parse_header(data).map_err(bad)?;
    let dict = ipf::parse_dictionary(data, &header).map_err(bad)?;
    let toc_index = match key {
        PanelKey::Number(n) => ipf::find_panel_number(data, &header, *n),
        PanelKey::Name(name) => ipf::find_panel_name(data, &header, &dict, name),
    }.map_err(bad)?;
    let Some(i) = toc_index else { return Ok(None) };
    let toc = ipf::parse_toc(data, &header).map_err(bad)?;
    let entry = toc.get(i as usize).ok_or(HMERR_INVALID_LIB_FILE)?;
    // Its formatted lines (ADR-0146).
    let lines = ipf::panel_lines(data, &header, &dict, entry).map_err(bad)?;
    Ok(Some(Panel::new(entry.title.clone(), lines, ipf::text_codepage(data))))
}

/// Built-in help library `name` (compared without case), if Warpine has it.
pub fn builtin_library(name: &str) -> Option<&'static [u8]> {
    BUILTIN_LIBRARIES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, b)| *b)
}

// HELPINIT field offsets (<pmhelp.h>, 2-byte packed; every field 4 bytes).
const HELPINIT_CB: u32 = 0;
const HELPINIT_RETURN_CODE: u32 = 4;
const HELPINIT_TUTORIAL_NAME: u32 = 8;
const HELPINIT_HELP_TABLE: u32 = 12;
const HELPINIT_HMOD_HELP_TABLE: u32 = 16;
const HELPINIT_HMOD_ACCEL_ACTION_BAR: u32 = 20;
const HELPINIT_ID_ACCEL_TABLE: u32 = 24;
const HELPINIT_ID_ACTION_BAR: u32 = 28;
const HELPINIT_WINDOW_TITLE: u32 = 32;
const HELPINIT_SHOW_PANEL_ID: u32 = 36;
const HELPINIT_LIBRARY_NAME: u32 = 40;
/// `sizeof(HELPINIT)`.
pub const HELPINIT_SIZE: u32 = 44;

/// High word of a `phtHelpTable` that names a help-table resource
/// (`MAKELONG(id, 0xFFFF)`) instead of pointing at a `HELPTABLE`.
const HELP_TABLE_RESOURCE_MARK: u32 = 0xFFFF;

/// A help table given to an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpTable {
    /// A `HELPTABLE` resource (`RT_HELPTABLE`) of module `hmod`.
    Resource { id: u32, hmod: u32 },
    /// A `HELPTABLE` in the program's memory; subtables it names as
    /// resources are in module `hmod`.
    Memory { at: u32, hmod: u32 },
}

/// What `WinCreateHelpInstance` was given (the readable HELPINIT fields).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HelpInstance {
    pub tutorial: String,
    pub window_title: String,
    pub library: String,
    pub hmod_accel_action_bar: u32,
    pub id_accel_table: u32,
    pub id_action_bar: u32,
    pub show_panel_id: u32,
    /// `HM_SET_ACTIVE_WINDOW`'s window (0: none given; the associated
    /// window is the active one) and the one to place help next to.
    pub active: u32,
    pub relative: u32,
    /// Help tables in the order given: HELPINIT's, then `WinLoadHelpTable`
    /// / `WinCreateHelpTable`.
    pub tables: Vec<HelpTable>,
}

/// Help instances (by window handle) and associations.
#[derive(Debug, Default)]
pub struct HelpRegistry {
    instances: HashMap<u32, HelpInstance>,
    /// Application window → help instance.
    associations: HashMap<u32, u32>,
    /// Help instance → its help window (made on its first panel).
    windows: HashMap<u32, u32>,
}

impl HelpRegistry {
    pub fn instance(&self, hwnd_help: u32) -> Option<&HelpInstance> {
        self.instances.get(&hwnd_help)
    }

    pub fn is_instance(&self, hwnd_help: u32) -> bool {
        self.instances.contains_key(&hwnd_help)
    }

    /// The instance associated with `hwnd` itself.
    pub fn associated(&self, hwnd: u32) -> Option<u32> {
        self.associations.get(&hwnd).copied()
    }

    /// The first application window associated with instance `hwnd_help`.
    pub fn associated_window(&self, hwnd_help: u32) -> Option<u32> {
        self.associations.iter().filter(|&(_, &h)| h == hwnd_help).map(|(&app, _)| app).min()
    }

    /// Whether `hwnd` is a help instance's help window.
    pub fn is_help_window(&self, hwnd: u32) -> bool {
        self.windows.values().any(|&w| w == hwnd)
    }

    /// Instance `hwnd_help`'s help window, if it has one.
    pub fn help_window(&self, hwnd_help: u32) -> Option<u32> {
        self.windows.get(&hwnd_help).copied()
    }

    /// Drop instances, associations and help windows of destroyed windows.
    pub fn forget_windows(&mut self, doomed: &[u32]) {
        for h in doomed {
            self.instances.remove(h);
        }
        self.associations.retain(|app, help| !doomed.contains(app) && !doomed.contains(help));
        self.windows.retain(|help, win| !doomed.contains(help) && !doomed.contains(win));
    }
}

/// `WinQueryHelpInstance`: the instance associated with `hwnd`, its
/// parent chain, then its owner chain (and the owners' parent chains).
pub fn find_help_instance(wm: &WindowManager, hwnd: u32) -> u32 {
    find_help_association(wm, hwnd).map_or(0, |(_, help)| help)
}

/// The window associated with a help instance that `hwnd` reaches as
/// [`find_help_instance`] searches, and that instance.
pub fn find_help_association(wm: &WindowManager, hwnd: u32) -> Option<(u32, u32)> {
    let mut seen = HashSet::new();
    let mut next = vec![hwnd];
    while let Some(start) = next.pop() {
        let mut h = start;
        while h != 0 && h != HWND_DESKTOP && seen.insert(h) {
            if let Some(help) = wm.help.associated(h) {
                return Some((h, help));
            }
            let Some(w) = wm.get_window(h) else { break };
            if w.owner != 0 && w.owner != HWND_DESKTOP {
                next.insert(0, w.owner);
            }
            h = w.parent;
        }
    }
    None
}

impl super::Loader {
    /// HELPINIT field `offset`, or 0 when the structure is shorter.
    fn helpinit_field(&self, phinit: u32, cb: u32, offset: u32) -> u32 {
        if offset + 4 > cb { return 0; }
        self.guest_read::<u32>(phinit.wrapping_add(offset)).unwrap_or(0)
    }

    fn helpinit_string(&self, phinit: u32, cb: u32, offset: u32) -> String {
        match self.helpinit_field(phinit, cb, offset) {
            0 => String::new(),
            p => self.read_guest_string(p),
        }
    }

    /// WinCreateHelpInstance(hab, phinit) → HWND of the instance.
    pub fn win_create_help_instance(&self, tid: u32, _hab: u32, phinit: u32) -> u32 {
        let Some(cb) = self.guest_read::<u32>(phinit + HELPINIT_CB).filter(|_| phinit != 0) else {
            self.pm_error(tid, PMERR_INVALID_PARM);
            return 0;
        };
        let cb = cb.min(HELPINIT_SIZE);
        let mut inst = HelpInstance {
            tutorial: self.helpinit_string(phinit, cb, HELPINIT_TUTORIAL_NAME),
            window_title: self.helpinit_string(phinit, cb, HELPINIT_WINDOW_TITLE),
            library: self.helpinit_string(phinit, cb, HELPINIT_LIBRARY_NAME),
            hmod_accel_action_bar: self.helpinit_field(phinit, cb, HELPINIT_HMOD_ACCEL_ACTION_BAR),
            id_accel_table: self.helpinit_field(phinit, cb, HELPINIT_ID_ACCEL_TABLE),
            id_action_bar: self.helpinit_field(phinit, cb, HELPINIT_ID_ACTION_BAR),
            show_panel_id: self.helpinit_field(phinit, cb, HELPINIT_SHOW_PANEL_ID),
            active: 0,
            relative: 0,
            tables: Vec::new(),
        };
        let table = self.helpinit_field(phinit, cb, HELPINIT_HELP_TABLE);
        if table >> 16 == HELP_TABLE_RESOURCE_MARK {
            let hmod = self.helpinit_field(phinit, cb, HELPINIT_HMOD_HELP_TABLE);
            inst.tables.push(HelpTable::Resource { id: table & 0xFFFF, hmod });
        } else if table != 0 {
            let hmod = self.helpinit_field(phinit, cb, HELPINIT_HMOD_HELP_TABLE);
            inst.tables.push(HelpTable::Memory { at: table, hmod });
        }
        // Success: no error in the structure.
        if cb >= HELPINIT_RETURN_CODE + 4 {
            let _ = self.guest_write::<u32>(phinit + HELPINIT_RETURN_CODE, 0);
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hmq = wm.thread_queue(tid).unwrap_or(0);
        let hwnd = wm.create_window(HELP_INSTANCE_CLASS.to_string(), HWND_OBJECT, hmq);
        wm.help.instances.insert(hwnd, inst);
        hwnd
    }

    /// WinDestroyHelpInstance(hwndHelp) → BOOL.
    pub fn win_destroy_help_instance(&self, tid: u32, hwnd_help: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.help.is_instance(hwnd_help) {
            drop(wm);
            self.pm_error(tid, PMERR_INVALID_HWND);
            return 0;
        }
        if let Some(win) = wm.help.help_window(hwnd_help) {
            wm.destroy_window(win);
        }
        wm.destroy_window(hwnd_help);
        wm.help.forget_windows(&[hwnd_help]);
        1
    }

    /// WinQueryHelpInstance(hwndApp) → HWND (NULLHANDLE when none).
    pub fn win_query_help_instance(&self, hwnd_app: u32) -> u32 {
        find_help_instance(&self.shared.window_mgr.lock_or_recover(), hwnd_app)
    }

    /// WinAssociateHelpInstance(hwndHelp, hwndApp) → BOOL; NULLHANDLE
    /// removes `hwndApp`'s association.
    pub fn win_associate_help_instance(&self, tid: u32, hwnd_help: u32, hwnd_app: u32) -> u32 {
        if hwnd_app == 0 || !self.pm_check_hwnd(tid, hwnd_app, false) {
            if hwnd_app == 0 { self.pm_error(tid, PMERR_INVALID_HWND); }
            return 0;
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if hwnd_help == 0 {
            wm.help.associations.remove(&hwnd_app);
            return 1;
        }
        if !wm.help.is_instance(hwnd_help) {
            drop(wm);
            self.pm_error(tid, PMERR_INVALID_HWND);
            return 0;
        }
        wm.help.associations.insert(hwnd_app, hwnd_help);
        1
    }

    /// Add a help table to instance `hwnd_help`.
    fn add_help_table(&self, tid: u32, hwnd_help: u32, table: HelpTable) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        match wm.help.instances.get_mut(&hwnd_help) {
            Some(inst) => { inst.tables.push(table); 1 }
            None => {
                drop(wm);
                self.pm_error(tid, PMERR_INVALID_HWND);
                0
            }
        }
    }

    /// WinLoadHelpTable(hwndHelp, idHelpTable, hmod) → BOOL.
    pub fn win_load_help_table(&self, tid: u32, hwnd_help: u32, id: u32, hmod: u32) -> u32 {
        self.add_help_table(tid, hwnd_help, HelpTable::Resource { id, hmod })
    }

    /// WinCreateHelpTable(hwndHelp, phtHelpTable) → BOOL.
    pub fn win_create_help_table(&self, tid: u32, hwnd_help: u32, pht: u32) -> u32 {
        if pht == 0 {
            self.pm_error(tid, PMERR_INVALID_PARM);
            return 0;
        }
        self.add_help_table(tid, hwnd_help, HelpTable::Memory { at: pht, hmod: 0 })
    }
}

impl super::Loader {
    /// A help instance's procedure: `HM_DISPLAY_HELP` shows a panel (0, or
    /// an `HMERR_*` code), `HM_DISMISS_WINDOW` hides the help window,
    /// `HM_SET_ACTIVE_WINDOW` names the window help is for, `HM_EXT_HELP`
    /// / `HM_KEYS_HELP` / `HM_HELP_CONTENTS` show those panels,
    /// `HM_HELP_INDEX` shows the index; other messages return 0.
    pub(super) fn help_instance_message(&self, tid: u32, hwnd_help: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let ok = ApiResult::Normal;
        match msg {
            HM_SET_ACTIVE_WINDOW => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(inst) = wm.help.instances.get_mut(&hwnd_help) {
                    inst.active = mp1;
                    inst.relative = if mp1 == 0 { 0 } else { mp2 };
                }
                ok(0)
            }
            HM_EXT_HELP => {
                let active = self.help_active(hwnd_help, 0);
                match self.help_item(hwnd_help, active) {
                    Ok((item, _)) => self.help_extended(tid, hwnd_help, active, item.extended),
                    Err(code) => ok(code),
                }
            }
            HM_KEYS_HELP => {
                let active = self.help_active(hwnd_help, 0);
                if active == 0 { return ok(HMERR_HELPITEM_NOT_FOUND); }
                let steps = self.dde_send_steps(tid, active, HM_QUERY_KEYS_HELP, 0, 0);
                self.start_chain(CallChain::new(tid, steps, false, ChainThen::HelpKeys { help: hwnd_help }))
            }
            HM_HELP_CONTENTS => ok(match self.help_contents(hwnd_help) {
                Ok(panel) => { self.show_help_window(tid, hwnd_help, &panel); 0 }
                Err(code) => code,
            }),
            HM_HELP_INDEX => ok(match self.help_index(hwnd_help) {
                Ok(panel) => { self.show_help_window(tid, hwnd_help, &panel); 0 }
                Err(code) => code,
            }),
            _ => ok(self.help_instance_simple(tid, hwnd_help, msg, mp1, mp2)),
        }
    }

    fn help_instance_simple(&self, tid: u32, hwnd_help: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
        match msg {
            HM_DISPLAY_HELP => {
                let key = if mp2 & 0xFFFF == HM_PANELNAME {
                    match self.guest_cstr(mp1, MAX_PANEL_NAME) {
                        Some(name) if !name.is_empty() => PanelKey::Name(name),
                        _ => return HMERR_PANEL_NOT_FOUND,
                    }
                } else {
                    PanelKey::Number(mp1 as u16)
                };
                match self.help_panel(hwnd_help, &key) {
                    Ok(panel) => { self.show_help_window(tid, hwnd_help, &panel); 0 }
                    Err(code) => code,
                }
            }
            HM_DISMISS_WINDOW => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(win) = wm.help.help_window(hwnd_help) {
                    hide_help_window(&mut wm, win);
                }
                0
            }
            _ => 0,
        }
    }

    /// Panel `key` from instance `hwnd_help`'s libraries, in their order:
    /// the first that has it; else `HMERR_PANEL_NOT_FOUND` when a library
    /// was read, `HMERR_INVALID_LIB_FILE` when one was not a help library,
    /// `HMERR_OPEN_LIB_FILE` when none was found.
    pub(super) fn help_panel(&self, hwnd_help: u32, key: &PanelKey) -> Result<Panel, u32> {
        let library = self.shared.window_mgr.lock_or_recover().help.instance(hwnd_help)
            .map(|i| i.library.clone()).unwrap_or_default();
        let mut error = HMERR_OPEN_LIB_FILE;
        for name in library.split_whitespace() {
            let Some(data) = self.help_library(name) else { continue };
            match find_panel(&data, key) {
                Ok(Some(panel)) => return Ok(Panel { library: Some(name.to_string()), ..panel }),
                Ok(None) => error = HMERR_PANEL_NOT_FOUND,
                Err(e) => if error == HMERR_OPEN_LIB_FILE { error = e },
            }
        }
        Err(error)
    }

    /// Help library `name`'s bytes: as given, on the `HELP` path, then
    /// built in.
    pub(super) fn help_library(&self, name: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
        let mut candidates = vec![name.to_string()];
        if !name.contains(['\\', '/', ':']) {
            let help = self.env_value("HELP").unwrap_or_default();
            candidates.extend(help.split(';').map(str::trim).filter(|d| !d.is_empty())
                .map(|d| format!("{}\\{name}", d.trim_end_matches(['\\', '/']))));
        }
        let on_drive = candidates.into_iter().find_map(|c| {
            let host = self.shared.drive_mgr.lock_or_recover().resolve_to_host_path(&c)?;
            let file = std::fs::File::open(&host).ok()?;
            if !file.metadata().ok()?.is_file() { return None; }
            // Read at most one byte past the limit, from the file checked:
            // one that grew since is refused, not read whole (code review
            // 2026-12-04).
            let mut data = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(file, MAX_LIBRARY_BYTES + 1), &mut data).ok()?;
            (data.len() as u64 <= MAX_LIBRARY_BYTES).then_some(data)
        });
        match on_drive {
            Some(data) => Some(data.into()),
            None => {
                let base = name.rsplit(['\\', '/', ':']).next().unwrap_or(name);
                builtin_library(base).map(Into::into)
            }
        }
    }

    /// Show `panel` in instance `hwnd_help`'s help window, made on first
    /// use: a window on the desktop with the panel's title as its caption
    /// and the panel in its viewer (`pm_helpview.rs`; nothing without a PM
    /// desktop). A panel shown over another keeps that one to go back to.
    fn show_help_window(&self, tid: u32, hwnd_help: u32, panel: &Panel) {
        let cp = panel.codepage;
        let caption = super::codepage::cp_decode(&panel.title, cp);
        let fonts = panel.library.as_deref().map(|l| self.help_library_fonts(l)).unwrap_or_default();
        let page = super::pm_helpview::ViewPage {
            title: panel.title.clone(), lines: panel.lines.clone(), codepage: cp, library: panel.library.clone(), top: 0,
            fonts,
        };
        let shown = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.gui_tx.is_none() { return; }
            let Some(hmq) = wm.thread_queue(tid) else { return };
            let existing = wm.help.help_window(hwnd_help).filter(|&w| wm.is_window(w));
            let (win, new) = match existing {
                Some(w) => (w, false),
                None => {
                    let (dw, dh) = desktop_size();
                    let w = wm.create_window(super::pm_types::WindowManager::DIALOG_CLASS.to_string(), HWND_DESKTOP, hmq);
                    if let Some(f) = wm.get_window_mut(w) {
                        f.frame_flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER;
                        (f.cx, f.cy) = (HELP_WINDOW_CX, HELP_WINDOW_CY);
                        f.x = (dw as i32 - HELP_WINDOW_CX) / 2;
                        f.y = (dh as i32 - HELP_WINDOW_CY) / 2;
                    }
                    let inset = CHROME_BORDER_W + HELP_WINDOW_MARGIN;
                    // The viewer, and a vertical scroll bar at its right
                    // whose notifications reach it through the window.
                    let text_cy = HELP_WINDOW_CY - 2 * inset - CHROME_TITLE_H;
                    let bar_w = super::pm_frame::FRAME_SCROLLBAR_W;
                    let sb = wm.create_window(super::pm_scrollbar::CLASS_SCROLLBAR.to_string(), w, hmq);
                    if let Some(c) = wm.get_window_mut(sb) {
                        (c.x, c.y) = (HELP_WINDOW_CX - inset - bar_w, inset);
                        (c.cx, c.cy) = (bar_w, text_cy);
                        c.id = HELP_SCROLL_ID;
                        c.style = SBS_VERT | WS_VISIBLE;
                        c.visible = true;
                        c.owner = w;
                    }
                    let m = wm.create_window(super::pm_helpview::HELP_VIEW_CLASS.to_string(), w, hmq);
                    if let Some(c) = wm.get_window_mut(m) {
                        (c.x, c.y) = (inset, inset);
                        c.cx = HELP_WINDOW_CX - 2 * inset - bar_w;
                        c.cy = text_cy;
                        c.id = HELP_TEXT_ID;
                        c.style = WS_VISIBLE | WS_TABSTOP;
                        c.visible = true;
                        c.owner = w;
                    }
                    wm.help_views.insert(m, super::pm_helpview::HelpView { instance: hwnd_help, ..Default::default() });
                    wm.help.windows.insert(hwnd_help, w);
                    (w, true)
                }
            };
            let mle = wm.find_child_by_id(win, HELP_TEXT_ID).unwrap_or(0);
            if let Some(f) = wm.get_window_mut(win) {
                f.text = caption;
                f.visible = true;
                f.style |= WS_VISIBLE;
            }
            // The panel's plain text stays the viewer's window text.
            if let Some(c) = wm.get_window_mut(mle) {
                c.text = super::codepage::cp_decode(&panel.text, cp);
            }
            if let Some(v) = wm.help_views.get_mut(mle) {
                v.show(page, true);
            }
            wm.invalidate(mle, None, false);
            wm.z_push_top(win);
            wm.focused_hwnd = win;
            // The window that had the focus hears it lost it, and repaints
            // without its caret.
            let old_focus = wm.set_focus(mle);
            wm.mark_dirty(win);
            (win, hmq, mle, new, old_focus)
        };
        let (win, hmq, mle, new, old_focus) = shown;
        if old_focus != mle {
            self.repaint_control(old_focus);
        }
        if new {
            self.queue_dialog_start(win, hmq, mle, 0);
        }
    }

    /// A message for a help window (a dialog without a procedure): closing
    /// it hides it; Esc (`WM_COMMAND(DID_CANCEL)`) goes back to the page
    /// shown before, or hides it when there is none (unverified: IPF's
    /// viewer has a Previous action on Esc). `None` for other windows and
    /// messages.
    pub(super) fn help_window_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<ApiResult> {
        let cancel = msg == WM_COMMAND && mp1 & 0xFFFF == DID_CANCEL;
        // The scroll bar's notifications scroll the viewer.
        if msg == WM_VSCROLL && mp1 & 0xFFFF == HELP_SCROLL_ID {
            let view = {
                let wm = self.shared.window_mgr.lock_or_recover();
                if !wm.help.is_help_window(hwnd) { return None; }
                wm.find_child_by_id(hwnd, HELP_TEXT_ID).unwrap_or(0)
            };
            self.help_view_message(view, WM_VSCROLL, mp1, mp2);
            return Some(ApiResult::Normal(0));
        }
        if msg != WM_CLOSE && !cancel { return None; }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.help.is_help_window(hwnd) { return None; }
        if cancel {
            let view = wm.find_child_by_id(hwnd, HELP_TEXT_ID).unwrap_or(0);
            let back = wm.help_views.get_mut(view).map(|v| {
                let ok = v.back();
                (ok, super::codepage::cp_decode(&v.page.title, v.page.codepage))
            });
            if let Some((true, caption)) = back {
                if let Some(w) = wm.get_window_mut(hwnd) { w.text = caption; }
                wm.invalidate(view, None, false);
                wm.mark_dirty(hwnd);
                return Some(ApiResult::Normal(0));
            }
        }
        hide_help_window(&mut wm, hwnd);
        Some(ApiResult::Normal(0))
    }
}

impl super::Loader {
    /// Resource `type_id` / `id` of module `hmod`, at most `max` bytes.
    fn help_resource(&self, hmod: u32, type_id: u16, id: u16, max: usize) -> Option<Vec<u8>> {
        let (at, size) = self.shared.resource_mgr.lock_or_recover().find(hmod, type_id, id)?;
        self.guest_read_buffer(at, (size as usize).min(max))
    }

    /// The entries of instance `help`'s tables, in their order, each with
    /// the module its resource subtables are in.
    fn help_items(&self, help: u32) -> Vec<(HelpItem, u32)> {
        let tables = self.shared.window_mgr.lock_or_recover().help.instance(help).map(|i| i.tables.clone()).unwrap_or_default();
        let mut out = Vec::new();
        for t in tables {
            match t {
                HelpTable::Resource { id, hmod } => {
                    let max = help_table::MAX_HELP_ENTRIES * help_table::HELP_ENTRY_BYTES;
                    if let Some(data) = self.help_resource(hmod, help_table::RT_HELPTABLE, id as u16, max) {
                        out.extend(help_table::parse_table(&data).into_iter().map(|i| (i, hmod)));
                    }
                }
                HelpTable::Memory { at, hmod } => {
                    let mut data = Vec::new();
                    for n in 0..help_table::MAX_HELP_ENTRIES as u32 {
                        let Some(e) = at.checked_add(n * help_table::HELP_ENTRY_BYTES as u32)
                            .and_then(|p| self.guest_read_buffer(p, help_table::HELP_ENTRY_BYTES)) else { break };
                        let end = e[0] == 0 && e[1] == 0;
                        data.extend_from_slice(&e);
                        if end { break; }
                    }
                    out.extend(help_table::parse_table(&data).into_iter().map(|i| (i, hmod)));
                }
            }
        }
        out
    }

    /// An entry's subtable: its (field, panel) pairs, or an `HMERR_*` code.
    fn help_subtable(&self, item: &HelpItem, hmod: u32) -> Result<Vec<(u16, u16)>, u32> {
        let data = match item.subtable_resource() {
            Some(id) => self.help_resource(hmod, help_table::RT_HELPSUBTABLE, id, help_table::MAX_SUBTABLE_BYTES),
            None if item.subtable == 0 => None,
            None => {
                let at = item.subtable;
                let word = |o: usize| at.checked_add(o as u32).and_then(|p| self.guest_read::<u16>(p));
                word(0).and_then(|size| {
                    let len = help_table::subtable_len(size, &word);
                    self.guest_read_buffer(at, len)
                })
            }
        };
        let Some(data) = data else { return Ok(Vec::new()) };
        help_table::parse_subtable(&data).map_err(|_| HMERR_INVALID_HELPSUBITEM_SIZE)
    }

    /// The window instance `help` serves: `HM_SET_ACTIVE_WINDOW`'s while
    /// it exists, else `app` (the associated window help was asked from),
    /// else the first window associated with it.
    fn help_active(&self, help: u32, app: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        let set = wm.help.instance(help).map_or(0, |i| i.active);
        if set != 0 && wm.is_window(set) { return set; }
        if app != 0 { return app; }
        wm.help.associations.iter().filter(|&(_, &h)| h == help).map(|(&a, _)| a).min().unwrap_or(0)
    }

    /// The help-table entry for window `active` (by its window id), with
    /// its module; `HMERR_HELPTABLE_UNDEFINE` without tables,
    /// `HMERR_HELPITEM_NOT_FOUND` without such an entry.
    fn help_item(&self, help: u32, active: u32) -> Result<(HelpItem, u32), u32> {
        let items = self.help_items(help);
        if items.is_empty() { return Err(HMERR_HELPTABLE_UNDEFINE); }
        let id = self.shared.window_mgr.lock_or_recover().get_window(active).map_or(0, |w| w.id) as u16;
        items.into_iter().find(|(i, _)| i.window == id).ok_or(HMERR_HELPITEM_NOT_FOUND)
    }

    /// Show panel `panel` of instance `help`: 0, or the `HMERR_*` code.
    fn help_show(&self, tid: u32, help: u32, panel: u16) -> u32 {
        match self.help_panel(help, &PanelKey::Number(panel)) {
            Ok(p) => { self.show_help_window(tid, help, &p); 0 }
            Err(code) => code,
        }
    }

    /// Send `msg` to `active` and return `ret` (the Help Manager's
    /// notifications: their answers are not used).
    fn help_notify(&self, tid: u32, active: u32, msg: u32, mp1: u32, mp2: u32, ret: u32) -> ApiResult {
        if active == 0 { return ApiResult::Normal(ret); }
        let steps = self.dde_send_steps(tid, active, msg, mp1, mp2);
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(ret)))
    }

    /// Extended help for `active`: its entry's panel, or (none defined)
    /// `HM_EXT_HELP_UNDEFINED` sent to it.
    fn help_extended(&self, tid: u32, help: u32, active: u32, extended: u16) -> ApiResult {
        if extended == 0 { return self.help_notify(tid, active, HM_EXT_HELP_UNDEFINED, 0, 0, 0); }
        match self.help_show(tid, help, extended) {
            0 => ApiResult::Normal(0),
            code => self.help_notify(tid, active, HM_ERROR, code, 0, code),
        }
    }

    /// A help request (F1, a Help item or button: `WM_HELP` reaching a
    /// frame, after the `HK_HELP` hooks, ADR-0143 addendum): the help
    /// instance `hwnd` reaches, its active window's help-table entry, the
    /// subtable item of `sub` (the focus window's or menu item's id) and
    /// its panel. An item not found is reported with
    /// `HM_HELPSUBITEM_NOT_FOUND`; FALSE from it shows the extended help.
    /// Problems go to the active window as `HM_ERROR`.
    pub(crate) fn help_request(&self, tid: u32, hwnd: u32, mode: i32, topic: u32, sub: u32) -> ApiResult {
        let found = find_help_association(&self.shared.window_mgr.lock_or_recover(), hwnd);
        let Some((app, help)) = found else { return ApiResult::Normal(0) };
        let active = self.help_active(help, app);
        let (item, hmod) = match self.help_item(help, active) {
            Ok(found) => found,
            Err(code) => return self.help_notify(tid, active, HM_ERROR, code, 0, 0),
        };
        let items = match self.help_subtable(&item, hmod) {
            Ok(items) => items,
            Err(code) => return self.help_notify(tid, active, HM_ERROR, code, 0, 0),
        };
        if let Some(&(_, panel)) = items.iter().find(|&&(field, _)| field == sub as u16) {
            return match self.help_show(tid, help, panel) {
                0 => ApiResult::Normal(0),
                code => self.help_notify(tid, active, HM_ERROR, code, 0, 0),
            };
        }
        let mp2 = (topic & 0xFFFF) | (sub << 16);
        let steps = self.dde_send_steps(tid, active, HM_HELPSUBITEM_NOT_FOUND, mode as u16 as u32, mp2);
        self.start_chain(CallChain::new(tid, steps, false,
                                        ChainThen::HelpSubitemNotFound { help, active, extended: item.extended }))
    }

    /// `HM_HELPSUBITEM_NOT_FOUND` was answered (the chain's result): FALSE
    /// shows the extended help.
    pub(crate) fn help_subitem_answered(&self, chain: &CallChain, help: u32, active: u32, extended: u16) -> ChainEnd {
        if chain.last != 0 { return ChainEnd::Return(0); }
        chain_end(self.help_extended(chain.tid, help, active, extended))
    }

    /// `HM_QUERY_KEYS_HELP` was answered with the keys-help panel (0: do
    /// nothing).
    pub(crate) fn help_keys_answered(&self, chain: &CallChain, help: u32) -> ChainEnd {
        let panel = chain.last as u16;
        ChainEnd::Return(if panel == 0 { 0 } else { self.help_show(chain.tid, help, panel) })
    }

    /// The contents of instance `help`'s first library that has one: its
    /// visible headings, indented by level, as a panel.
    fn help_contents(&self, help: u32) -> Result<Panel, u32> {
        use super::ipf_file as ipf;
        let library = self.shared.window_mgr.lock_or_recover().help.instance(help)
            .map(|i| i.library.clone()).unwrap_or_default();
        let mut error = HMERR_OPEN_LIB_FILE;
        for name in library.split_whitespace() {
            let Some(data) = self.help_library(name) else { continue };
            let toc = ipf::parse_header(&data).and_then(|h| ipf::parse_toc(&data, &h));
            let Ok(toc) = toc else { error = HMERR_INVALID_LIB_FILE; continue };
            if toc.is_empty() { error = HMERR_CONTENT_NOT_FOUND; continue; }
            // Each heading links to its panel.
            let lines = toc.iter().enumerate().filter(|(_, e)| !e.hidden).map(|(i, e)| ipf::Line {
                indent: e.level.saturating_sub(1).saturating_mul(2),
                spans: vec![ipf::Span { text: e.title.clone(), link: Some(ipf::Link::Panel(i as u16)), ..Default::default() }],
            }).collect();
            let panel = Panel::new(HELP_CONTENTS_TITLE.to_vec(), lines, ipf::text_codepage(&data));
            return Ok(Panel { library: Some(name.to_string()), ..panel });
        }
        Err(error)
    }

    /// The index of instance `help`'s first library that has one, as a
    /// panel: each entry with its panel's title, `:i2.` entries indented
    /// under their `:i1.`, in the file's order (wipfc writes it sorted).
    fn help_index(&self, help: u32) -> Result<Panel, u32> {
        use super::ipf_file as ipf;
        let library = self.shared.window_mgr.lock_or_recover().help.instance(help)
            .map(|i| i.library.clone()).unwrap_or_default();
        let mut error = HMERR_OPEN_LIB_FILE;
        for name in library.split_whitespace() {
            let Some(data) = self.help_library(name) else { continue };
            let parsed = ipf::parse_header(&data)
                .and_then(|h| Ok((ipf::parse_toc(&data, &h)?, ipf::parse_index(&data, &h)?)));
            let Ok((toc, index)) = parsed else { error = HMERR_INVALID_LIB_FILE; continue };
            let entries: Vec<_> = index.iter().filter(|e| e.primary || e.secondary).collect();
            if entries.is_empty() { error = HMERR_INDEX_NOT_FOUND; continue; }
            let panel = Panel::new(HELP_INDEX_TITLE.to_vec(), index_lines(&entries, &toc), ipf::text_codepage(&data));
            return Ok(Panel { library: Some(name.to_string()), ..panel });
        }
        Err(error)
    }
}

/// The index's lines: one per entry, `:i2.` entries indented, each a link
/// to its panel and followed by the panel's title when that differs from
/// the entry.
fn index_lines(entries: &[&super::ipf_file::IndexEntry], toc: &[super::ipf_file::TocEntry]) -> Vec<super::ipf_file::Line> {
    use super::ipf_file::{Line, Link, Span};
    entries.iter().map(|e| {
        let mut spans = vec![Span { text: e.text.clone(), link: Some(Link::Panel(e.toc)), ..Default::default() }];
        if let Some(t) = toc.get(e.toc as usize).filter(|t| !t.title.eq_ignore_ascii_case(&e.text)) {
            spans.push(Span { text: [b" - ".as_slice(), &t.title].concat(), ..Default::default() });
        }
        Line { indent: if e.secondary { 2 } else { 0 }, spans }
    }).collect()
}

/// A call's result as the end of a chain.
pub(crate) fn chain_end(r: ApiResult) -> ChainEnd {
    match r {
        ApiResult::CallChain(c) => ChainEnd::Next(c),
        ApiResult::Normal(v) => ChainEnd::Return(v),
        other => { log::warn!("help: unexpected {other:?}"); ChainEnd::Return(0) }
    }
}

/// Hide help window `win`.
fn hide_help_window(wm: &mut WindowManager, win: u32) {
    if let Some(w) = wm.get_window_mut(win) {
        w.visible = false;
        w.style &= !WS_VISIBLE;
    }
    wm.mark_dirty(win);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::vm_backend::mock::MockVcpu;
    use crate::loader::{ApiResult, Loader};

    const TID: u32 = 1;
    const HELPINIT_AT: u32 = 0x0010_0000;
    const TITLE_AT: u32 = 0x0010_1000;
    const LIBRARY_AT: u32 = 0x0010_1100;
    const RES_HELP_TABLE: u32 = 1000;
    const HMOD: u32 = 0x55;

    fn write_helpinit(l: &Loader, cb: u32) {
        l.guest_write_bytes(TITLE_AT, b"My Help\0").unwrap();
        l.guest_write_bytes(LIBRARY_AT, b"MYAPP.HLP\0").unwrap();
        let fields = [cb, 0xDEAD, 0, (HELP_TABLE_RESOURCE_MARK << 16) | RES_HELP_TABLE, HMOD,
                      0, 0, 0, TITLE_AT, 1, LIBRARY_AT];
        for (i, f) in fields.iter().enumerate() {
            l.guest_write::<u32>(HELPINIT_AT + 4 * i as u32, *f).unwrap();
        }
    }

    fn last_error(l: &Loader) -> u32 {
        l.shared.pm_errors.take(TID) & 0xFFFF
    }

    #[test]
    fn create_records_the_helpinit_fields() {
        let l = Loader::new_mock();
        write_helpinit(&l, HELPINIT_SIZE);
        let h = l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT);
        assert_ne!(h, 0);
        assert_eq!(l.guest_read::<u32>(HELPINIT_AT + HELPINIT_RETURN_CODE), Some(0));
        let wm = l.shared.window_mgr.lock_or_recover();
        let inst = wm.help.instance(h).unwrap();
        assert_eq!(inst.window_title, "My Help");
        assert_eq!(inst.library, "MYAPP.HLP");
        assert_eq!(inst.show_panel_id, 1);
        assert_eq!(inst.tables, vec![HelpTable::Resource { id: RES_HELP_TABLE, hmod: HMOD }]);
        assert!(wm.is_window(h), "the instance is a window");
    }

    #[test]
    fn a_short_helpinit_reads_only_its_fields() {
        let l = Loader::new_mock();
        write_helpinit(&l, HELPINIT_HELP_TABLE);
        let h = l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT);
        let wm = l.shared.window_mgr.lock_or_recover();
        let inst = wm.help.instance(h).unwrap();
        assert!(inst.window_title.is_empty() && inst.tables.is_empty());
        drop(wm);
        assert_eq!(l.win_create_help_instance(TID, MOCK_HAB, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
        assert_eq!(l.win_create_help_instance(TID, MOCK_HAB, 0xFFFF_FFFE), 0);
    }

    #[test]
    fn associations_follow_parents_and_owners() {
        let l = Loader::new_mock();
        write_helpinit(&l, HELPINIT_SIZE);
        let help = l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT);
        let (frame, child, owned) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("F".into(), HWND_DESKTOP, 0);
            let child = wm.create_window("C".into(), frame, 0);
            let owned = wm.create_window("O".into(), HWND_DESKTOP, 0);
            wm.get_window_mut(owned).unwrap().owner = child;
            (frame, child, owned)
        };
        assert_eq!(l.win_query_help_instance(child), 0);
        assert_eq!(l.win_associate_help_instance(TID, help, frame), 1);
        assert_eq!(l.win_query_help_instance(frame), help);
        assert_eq!(l.win_query_help_instance(child), help, "parent chain");
        assert_eq!(l.win_query_help_instance(owned), help, "owner chain");
        // NULLHANDLE removes the association.
        assert_eq!(l.win_associate_help_instance(TID, 0, frame), 1);
        assert_eq!(l.win_query_help_instance(child), 0);
        // Bad handles.
        assert_eq!(l.win_associate_help_instance(TID, frame, frame), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_HWND);
        assert_eq!(l.win_associate_help_instance(TID, help, 0xBAD), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_HWND);
        // Destroying the window drops its association.
        l.win_associate_help_instance(TID, help, frame);
        l.shared.window_mgr.lock_or_recover().destroy_window(frame);
        assert_eq!(l.shared.window_mgr.lock_or_recover().help.associated(frame), None);
    }

    #[test]
    fn help_tables_and_destruction() {
        let l = Loader::new_mock();
        write_helpinit(&l, HELPINIT_SIZE);
        let help = l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT);
        assert_eq!(l.win_load_help_table(TID, help, 7, 0), 1);
        assert_eq!(l.win_create_help_table(TID, help, 0x2000), 1);
        assert_eq!(l.win_create_help_table(TID, help, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_PARM);
        assert_eq!(l.shared.window_mgr.lock_or_recover().help.instance(help).unwrap().tables.len(), 3);
        assert_eq!(l.win_load_help_table(TID, 0xBAD, 7, 0), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_HWND);
        assert_eq!(l.win_destroy_help_instance(TID, help), 1);
        assert!(!l.shared.window_mgr.lock_or_recover().is_window(help));
        assert_eq!(l.win_destroy_help_instance(TID, help), 0);
        assert_eq!(last_error(&l), PMERR_INVALID_HWND);
        assert_eq!(l.win_load_help_table(TID, help, 7, 0), 0);
    }

    /// Warpine's WPHELP.HLP (compiled from assets/help/wphelp.ipf): panels
    /// by number and by name, without case.
    #[test]
    fn the_builtin_library_finds_panels_by_number_and_name() {
        let lib = builtin_library("wphelp.hlp").unwrap();
        let folders = find_panel(lib, &PanelKey::Number(120)).unwrap().unwrap();
        assert_eq!(folders.title, b"Folders");
        assert!(String::from_utf8_lossy(&folders.text).starts_with("A folder holds other objects."));
        let desk = find_panel(lib, &PanelKey::Name(b"wpdesktop".to_vec())).unwrap().unwrap();
        assert_eq!(desk.title, b"Desktop");
        for (n, title) in [(100, "Objects"), (110, "Data files"), (130, "Desktop"), (140, "Programs")] {
            assert_eq!(find_panel(lib, &PanelKey::Number(n)).unwrap().unwrap().title, title.as_bytes());
        }
        assert_eq!(find_panel(lib, &PanelKey::Number(999)).unwrap(), None);
        assert_eq!(find_panel(b"not a help file", &PanelKey::Number(1)), Err(HMERR_INVALID_LIB_FILE));
        assert!(builtin_library("OTHER.HLP").is_none());
    }

    #[test]
    fn the_builtin_library_has_the_settings_pages_panels() {
        // ADR-0144: libwps's WRP_WPS_HELP_PAGE_* (sdk/wps/wpsint.h).
        let lib = builtin_library("WPHELP.HLP").unwrap();
        for (n, title) in [(200, "General page"), (210, "Window page"), (220, "Program page"), (230, "Sort page"), (240, "File pages"), (250, "Details page (drives)")] {
            assert_eq!(find_panel(lib, &PanelKey::Number(n)).unwrap().unwrap().title, title.as_bytes());
        }
        let sort = find_panel(lib, &PanelKey::Name(b"WPSettingsSort".to_vec())).unwrap().unwrap();
        assert!(String::from_utf8_lossy(&sort.text).starts_with("The Sort page chooses"));
    }

    /// An instance with library list `libs`.
    fn instance_with(l: &Loader, libs: &[u8]) -> u32 {
        write_helpinit(l, HELPINIT_SIZE);
        let mut name = libs.to_vec();
        name.push(0);
        l.guest_write_bytes(LIBRARY_AT, &name).unwrap();
        l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT)
    }

    /// HM_DISPLAY_HELP's answers: 0 for a panel found (no window without a
    /// PM desktop), else the HMERR_* code; libraries in their order.
    /// The help window's viewer shows the panel's lines; its links (Tab,
    /// Enter) show the panel they name, the window's title following, and
    /// Esc goes back. The contents and the index link to their panels.
    #[test]
    fn the_viewer_follows_links_and_goes_back() {
        use super::super::ipf_file::Link;
        use super::super::pm_helpview::HELP_VIEW_CLASS;
        let l = Loader::new_mock();
        let (tx, _rx) = crate::gui::create_gui_channel();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            // dispatch_builtin_control runs as the vCPU-less thread 0.
            wm.tid_to_hmq.insert(0, hmq);
        }
        let help = instance_with(&l, b"WPHELP.HLP");
        let objects = l.help_panel(help, &PanelKey::Number(100)).unwrap();
        assert_eq!(objects.library.as_deref(), Some("WPHELP.HLP"));
        let links: Vec<Link> = objects.lines.iter().flat_map(|x| &x.spans).filter_map(|s| s.link.clone()).collect();
        assert_eq!(links, vec![Link::Panel(2), Link::Panel(1)], "Folders and Data files, by TOC index");
        assert!(matches!(l.dispatch_builtin_control(help, HM_DISPLAY_HELP, 100, HM_RESOURCEID), ApiResult::Normal(0)));
        let (win, view) = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let win = wm.help.help_window(help).unwrap();
            (win, wm.find_child_by_id(win, HELP_TEXT_ID).unwrap())
        };
        let title = || l.shared.window_mgr.lock_or_recover().get_window(win).unwrap().text.clone();
        assert_eq!(l.shared.window_mgr.lock_or_recover().get_window(view).unwrap().class_name, HELP_VIEW_CLASS);
        assert_eq!(title(), "Objects");
        let key = |vk: u32| l.dispatch_builtin_control(view, WM_CHAR, KC_VIRTUALKEY, vk << 16);
        // Laid out at the first paint; here directly.
        l.shared.window_mgr.lock_or_recover().help_views.get_mut(view).unwrap().relayout(400);
        key(VK_TAB);
        key(VK_ENTER);
        assert_eq!(title(), "Folders");
        // Esc reaches the help window as DID_CANCEL.
        l.dispatch_builtin_control(win, WM_COMMAND, DID_CANCEL, 0);
        assert_eq!(title(), "Objects");
        let page_title = l.shared.window_mgr.lock_or_recover().help_views.get(view).unwrap().page.title.clone();
        assert_eq!(page_title, b"Objects", "back to the first panel");
        l.dispatch_builtin_control(win, WM_COMMAND, DID_CANCEL, 0);
        assert!(!l.shared.window_mgr.lock_or_recover().get_window(win).unwrap().visible, "nothing to go back to: hidden");
        // The contents: each heading a link to its panel.
        let contents = l.help_contents(help).unwrap();
        assert_eq!(contents.lines[2].spans[0].link, Some(Link::Panel(2)));
        assert_eq!(contents.library.as_deref(), Some("WPHELP.HLP"));
        let index = l.help_index(help).unwrap();
        assert!(index.lines.iter().all(|x| matches!(x.spans[0].link, Some(Link::Panel(_)))));
    }

    #[test]
    fn display_help_finds_panels_in_the_instance_libraries() {
        const NAME_AT: u32 = 0x0010_2000;
        let l = Loader::new_mock();
        let display = |help, mp1, mp2| l.dispatch_builtin_control(help, HM_DISPLAY_HELP, mp1, mp2);
        let help = instance_with(&l, b"MISSING.HLP WPHELP.HLP");
        assert!(matches!(display(help, 100, HM_RESOURCEID), ApiResult::Normal(0)));
        assert!(matches!(display(help, 999, HM_RESOURCEID), ApiResult::Normal(HMERR_PANEL_NOT_FOUND)));
        l.guest_write_bytes(NAME_AT, b"WPFolder\0").unwrap();
        assert!(matches!(display(help, NAME_AT, HM_PANELNAME), ApiResult::Normal(0)));
        assert_eq!(l.help_panel(help, &PanelKey::Name(b"WPFOLDER".to_vec())).unwrap().title, b"Folders");
        assert!(matches!(display(help, 0, HM_PANELNAME), ApiResult::Normal(HMERR_PANEL_NOT_FOUND)));
        let none = instance_with(&l, b"MISSING.HLP");
        assert!(matches!(display(none, 100, HM_RESOURCEID), ApiResult::Normal(HMERR_OPEN_LIB_FILE)));
        assert!(matches!(l.dispatch_builtin_control(help, HM_DISMISS_WINDOW, 0, 0), ApiResult::Normal(0)));
    }

    /// Help requests (ADR-0143 addendum): the active window's help-table
    /// entry (by its window id) in a table in memory or as resources,
    /// the subtable item's panel, HM_HELPSUBITEM_NOT_FOUND then the
    /// extended help, HM_EXT_HELP_UNDEFINED, HM_ERROR without tables.
    #[test]
    fn help_requests_follow_the_help_tables() {
        use super::super::pm_hook::CallStep;
        const TABLE_AT: u32 = 0x0010_3000;
        const SUB_AT: u32 = 0x0010_3100;
        let l = Loader::new_mock();
        let help = instance_with(&l, b"WPHELP.HLP");
        let (frame, other) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("F".into(), HWND_DESKTOP, 0);
            wm.get_window_mut(frame).unwrap().id = 7;
            let other = wm.create_window("F".into(), HWND_DESKTOP, 0);
            wm.get_window_mut(other).unwrap().id = 8;
            (frame, other)
        };
        assert_eq!(l.win_associate_help_instance(TID, help, frame), 1);
        assert_eq!(l.win_associate_help_instance(TID, help, other), 1);
        // No table yet: HM_ERROR(HMERR_HELPTABLE_UNDEFINE) to the window.
        let sent = |r: ApiResult| match r {
            ApiResult::CallChain(c) => match c.steps.front() {
                Some(CallStep::Builtin { hwnd, msg, mp1, mp2 }) => (*hwnd, *msg, *mp1, *mp2),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        assert_eq!(sent(l.help_request(TID, frame, -1, 7, 10)), (frame, HM_ERROR, HMERR_HELPTABLE_UNDEFINE, 0));
        // A table in memory: window 7, its subtable, extended panel 101.
        let words = |at: u32, w: &[u16]| for (i, v) in w.iter().enumerate() { l.guest_write::<u16>(at + 2 * i as u32, *v).unwrap(); };
        words(SUB_AT, &[3, 10, 100, 99, 11, 120, 99, 0]);
        words(TABLE_AT, &[7, (SUB_AT & 0xFFFF) as u16, (SUB_AT >> 16) as u16, 110, 0, 0, 0, 0]);
        assert_eq!(l.win_create_help_table(TID, help, TABLE_AT), 1);
        assert!(matches!(l.help_request(TID, frame, -1, 7, 10), ApiResult::Normal(0)), "field 10: panel 100");
        // Field 12 is not in it: HM_HELPSUBITEM_NOT_FOUND(mode, topic | sub << 16).
        let r = l.help_request(TID, frame, -1, 7, 12);
        assert_eq!(sent(r), (frame, HM_HELPSUBITEM_NOT_FOUND, 0xFFFF, 7 | 12 << 16));
        let ApiResult::CallChain(mut c) = l.help_request(TID, frame, -1, 7, 12) else { panic!() };
        c.steps.clear();
        c.returned(0, false);
        assert!(matches!(l.finish_chain(&c), ChainEnd::Return(0)), "FALSE: the extended panel 110 shown");
        c.returned(1, false);
        assert!(matches!(l.finish_chain(&c), ChainEnd::Return(0)), "TRUE: handled");
        // Window 8 has no entry; once active, HM_EXT_HELP reports it.
        assert_eq!(sent(l.help_request(TID, other, -1, 8, 10)), (other, HM_ERROR, HMERR_HELPITEM_NOT_FOUND, 0));
        let msg = |m, p1, p2| l.dispatch_builtin_control(help, m, p1, p2);
        assert!(matches!(msg(HM_SET_ACTIVE_WINDOW, other, other), ApiResult::Normal(0)));
        assert!(matches!(msg(HM_EXT_HELP, 0, 0), ApiResult::Normal(HMERR_HELPITEM_NOT_FOUND)));
        assert!(matches!(msg(HM_SET_ACTIVE_WINDOW, frame, frame), ApiResult::Normal(0)));
        assert!(matches!(msg(HM_EXT_HELP, 0, 0), ApiResult::Normal(0)), "frame's extended panel");
        // Resource tables: window 7's extended panel is 0 there.
        {
            let mut res = l.shared.resource_mgr.lock_or_recover();
            words(0x0010_3200, &[7, 30, 0xFFFF, 0, 0]);
            words(0x0010_3300, &[2, 10, 130, 0]);
            res.add(0, help_table::RT_HELPTABLE, 40, 0x0010_3200, 10);
            res.add(0, help_table::RT_HELPSUBTABLE, 30, 0x0010_3300, 8);
        }
        let solo = instance_with(&l, b"WPHELP.HLP");
        assert_eq!(l.win_load_help_table(TID, solo, 40, 0), 1);
        let third = l.shared.window_mgr.lock_or_recover().create_window("F".into(), HWND_DESKTOP, 0);
        l.shared.window_mgr.lock_or_recover().get_window_mut(third).unwrap().id = 7;
        assert_eq!(l.win_associate_help_instance(TID, solo, third), 1);
        assert!(matches!(l.help_request(TID, third, -1, 7, 10), ApiResult::Normal(0)));
        assert_eq!(sent(l.dispatch_builtin_control(solo, HM_EXT_HELP, 0, 0)), (third, HM_EXT_HELP_UNDEFINED, 0, 0));
        // Keys help asks the active window; contents and index.
        assert_eq!(sent(l.dispatch_builtin_control(solo, HM_KEYS_HELP, 0, 0)), (third, HM_QUERY_KEYS_HELP, 0, 0));
        assert!(matches!(l.dispatch_builtin_control(solo, HM_HELP_CONTENTS, 0, 0), ApiResult::Normal(0)));
        assert_eq!(l.help_contents(solo).unwrap().text.split(|&b| b == b'\n').next().unwrap(), b"Objects\r");
        assert!(matches!(l.dispatch_builtin_control(solo, HM_HELP_INDEX, 0, 0), ApiResult::Normal(0)));
        let index = l.help_index(solo).unwrap();
        assert_eq!(index.title, HELP_INDEX_TITLE);
        let lines: Vec<&[u8]> = index.text.split(|&b| b == b'\n').collect();
        assert_eq!(lines[0], b"data files\r", "wipfc sorts it");
        assert!(lines.contains(&&b"  views - Folders\r"[..]), ":i2 entries are indented");
        assert!(lines.contains(&&b"objects\r"[..]), "a title equal to the entry is not repeated");
    }

    /// A library on a drive: as given, then on the HELP path; it comes
    /// before a built-in one of the same name.
    #[test]
    fn libraries_are_found_on_the_drives_and_the_help_path() {
        use crate::loader::vfs::DriveConfig;
        use crate::loader::vfs_hostdir::HostDirBackend;
        const ENV: u32 = 0x0010_3000;
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(tmp.path().join("HELP")).unwrap();
        // A copy of the built-in library under another name, and a bad
        // "WPHELP.HLP" that shadows the built-in one.
        std::fs::write(tmp.path().join("HELP/MINE.HLP"), builtin_library("WPHELP.HLP").unwrap()).unwrap();
        std::fs::write(tmp.path().join("HELP/WPHELP.HLP"), b"junk").unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        let key = PanelKey::Number(140);
        let as_given = instance_with(&l, b"C:\\HELP\\MINE.HLP");
        assert_eq!(l.help_panel(as_given, &key).unwrap().title, b"Programs");
        let bare = instance_with(&l, b"MINE.HLP");
        assert_eq!(l.help_panel(bare, &key), Err(HMERR_OPEN_LIB_FILE), "not on a HELP path yet");
        l.guest_write_bytes(ENV, b"HELP=C:\\NOPE;C:\\HELP\\\0\0").unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_PCHENV_OFFSET, ENV).unwrap();
        assert_eq!(l.help_panel(bare, &key).unwrap().title, b"Programs");
        let shadowed = instance_with(&l, b"WPHELP.HLP");
        assert_eq!(l.help_panel(shadowed, &key), Err(HMERR_INVALID_LIB_FILE), "the drive's file comes first");
    }

    #[test]
    fn hm_messages_sent_to_an_instance_are_accepted() {
        let l = Loader::new_mock();
        write_helpinit(&l, HELPINIT_SIZE);
        let help = l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT);
        for msg in [HM_DISMISS_WINDOW, HM_SET_ACTIVE_WINDOW, HM_CONTROL] {
            match l.dispatch_builtin_control(help, msg, 1, 2) {
                ApiResult::Normal(0) => {}
                other => panic!("{msg:#x}: {other:?}"),
            }
        }
        assert_eq!(last_error(&l), 0);
    }

    #[test]
    fn calls_are_dispatched_through_the_registry() {
        let l = Loader::new_mock();
        write_helpinit(&l, HELPINIT_SIZE);
        let call = |ordinal: u32, args: &[u32]| {
            let mut a = [0u32; 10];
            a[..args.len()].copy_from_slice(args);
            let entry = crate::loader::api_registry::find(HELPMGR_BASE + ordinal).unwrap();
            match (entry.handler)(&l, &mut MockVcpu::new(), TID, a) {
                ApiResult::Normal(v) => v,
                other => panic!("{other:?}"),
            }
        };
        let frame = l.shared.window_mgr.lock_or_recover().create_window("F".into(), HWND_DESKTOP, 0);
        let help = call(51, &[MOCK_HAB, HELPINIT_AT]);
        assert_ne!(help, 0);
        assert_eq!(call(54, &[help, frame]), 1);
        assert_eq!(call(53, &[frame]), help);
        assert_eq!(call(55, &[help, 1, 0]), 1);
        assert_eq!(call(56, &[help, 0x2000]), 1);
        assert_eq!(call(52, &[help]), 1);
        assert_eq!(call(53, &[frame]), 0);
    }
}
