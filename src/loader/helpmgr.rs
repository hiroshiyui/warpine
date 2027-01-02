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
use super::help_controls::Command;
use super::help_instance::shows_panel_id;
use super::help_table::{self, HelpItem};
use super::pm_hook::{CallChain, ChainEnd, ChainThen};
use super::mutex_ext::MutexExt;
use super::ApiResult;
use super::pm_helpview::Shows;
use super::pm_types::WindowManager;
use super::translations::{text_bytes, written};
use crate::texts::{self, Text};

/// Window class of help instances.
pub const HELP_INSTANCE_CLASS: &str = "#HelpInstance";

/// Warpine's built-in help libraries: name, bytes (ADR-0143).
const BUILTIN_LIBRARIES: [(&str, &[u8]); 1] = [("WPHELP.HLP", include_bytes!("../../assets/help/wphelp.hlp"))];
/// The largest help library read from a drive.
const MAX_LIBRARY_BYTES: u64 = 16 << 20;
/// The longest panel name read from the program (`HM_PANELNAME`).
pub(super) const MAX_PANEL_NAME: usize = 256;
/// The help window's size (unverified: Warpine's own) and its text's margin.
const HELP_WINDOW_CX: i32 = 440;
const HELP_WINDOW_CY: i32 = 320;
const HELP_WINDOW_MARGIN: i32 = 4;
/// The help window's viewer, and its scroll bar.
const HELP_TEXT_ID: u32 = 1;
pub const HELP_SCROLL_ID: u32 = 2;
/// The help window's search text below the viewer (round six, ADR-0146
/// addendum).
const HELP_FIND_ID: u32 = 3;
/// The commands of the help window's menu bar (round nine P8, replacing
/// round six's row of buttons; Warpine's own IDs): Services: Search,
/// Print; Options: Previous, Contents, Index; Help: Using help.
const HELP_PREV_ID: u32 = 4;
const HELP_SEARCH_ID: u32 = 5;
const HELP_PRINT_ID: u32 = 6;
const HELP_CONTENTS_ID: u32 = 7;
const HELP_INDEX_ID: u32 = 8;
const HELP_USING_ID: u32 = 9;
const HELP_TUTORIAL_ID: u32 = 10;
/// The menu bar's pull-downs' own IDs.
const HELP_SERVICES_MENU_ID: u16 = 0x100;
const HELP_OPTIONS_MENU_ID: u16 = 0x101;
const HELP_HELP_MENU_ID: u16 = 0x102;
/// WPHELP.HLP's "Using help" panel (`assets/help/wphelp.ipf`, res 300).
const USING_HELP_LIBRARY: &str = "WPHELP.HLP";
const USING_HELP_PANEL: u16 = 300;
/// The search text's height (Warpine's own).
const HELP_ROW_CY: i32 = 24;
/// Where Print writes the panel shown, as plain text (Warpine has no
/// printers; Warpine's own choice, unverified).
pub const HELP_PRINT_FILE: &str = "C:\\HELP.TXT";
/// The most search results listed, and the longest search text read.
const MAX_SEARCH_RESULTS: usize = 200;
const MAX_SEARCH_TEXT: usize = 64;
/// Most panel text, in bytes, one Search decodes (Warpine's bound: a
/// hostile library's panels may each decode to megabytes).
const MAX_SEARCH_DECODED: usize = 32 << 20;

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
    /// Which panel or list it is.
    pub shows: Shows,
    /// What its heading says of its window.
    pub window: super::ipf_file::PanelWindow,
}

impl Panel {
    /// A panel of `lines`, its text taken from them.
    fn new(title: Vec<u8>, lines: Vec<super::ipf_file::Line>, codepage: u32, shows: Shows) -> Panel {
        let text = super::ipf_file::lines_text(&lines, super::ipf_file::TextKind::Codepage);
        Panel { title, lines, text, codepage, library: None, shows, window: Default::default() }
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
    let shows = Shows::panel(data, &header, i);
    Ok(Some(Panel { window: entry.window, ..Panel::new(entry.title.clone(), lines, ipf::text_codepage(data), shows) }))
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
    /// Whether the help window's caption has the panel's number.
    pub shows_panel_id: bool,
    /// The panel of its own libraries shown for Using help
    /// (`HM_REPLACE_HELP_FOR_HELP`); 0: Warpine's.
    pub using_help: u16,
    /// The help window's size (`HM_SET_COVERPAGE_SIZE`).
    pub size: (i32, i32),
    /// `HM_SET_ACTIVE_WINDOW`'s window (0: none given; the associated
    /// window is the active one) and the one to place help next to.
    pub active: u32,
    pub relative: u32,
    /// Help tables in the order given: HELPINIT's, then `WinLoadHelpTable`
    /// / `WinCreateHelpTable`.
    pub tables: Vec<HelpTable>,
    /// The communication object (`HM_SET_OBJCOM_WINDOW`), 0: none.
    pub communicator: u32,
    /// `HM_SET_USERDATA`'s value, a WE program's whole (ADR-0214).
    pub user_data: u64,
}

/// Help instances (by window handle) and associations.
#[derive(Debug, Default)]
pub struct HelpRegistry {
    instances: HashMap<u32, HelpInstance>,
    /// Application window → help instance.
    associations: HashMap<u32, u32>,
    /// Help instance → its help window (made on its first panel).
    windows: HashMap<u32, u32>,
    /// The texts the program is making, and who waits for one
    /// (`pm_ddf.rs`).
    pub(super) ddf: super::pm_ddf::DdfTexts,
}

impl HelpRegistry {
    pub fn instance(&self, hwnd_help: u32) -> Option<&HelpInstance> {
        self.instances.get(&hwnd_help)
    }

    pub(super) fn instance_mut(&mut self, hwnd_help: u32) -> Option<&mut HelpInstance> {
        self.instances.get_mut(&hwnd_help)
    }

    /// The instance whose help window `win` is.
    pub(super) fn instance_of(&self, win: u32) -> Option<u32> {
        self.windows.iter().find(|&(_, &w)| w == win).map(|(&help, _)| help)
    }

    pub fn is_instance(&self, hwnd_help: u32) -> bool {
        self.instances.contains_key(&hwnd_help)
    }

    /// The instance associated with `hwnd` itself.
    pub fn associated(&self, hwnd: u32) -> Option<u32> {
        self.associations.get(&hwnd).copied()
    }

    /// Instance `hwnd_help` is `hwnd`'s from now on, 0 for none any more.
    /// Whether it is one.
    pub fn associate(&mut self, hwnd: u32, hwnd_help: u32) -> bool {
        if hwnd_help == 0 { self.associations.remove(&hwnd); return true; }
        let known = self.is_instance(hwnd_help);
        if known { self.associations.insert(hwnd, hwnd_help); }
        known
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
        self.ddf.forget_windows(doomed);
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
        let Some(cb) = self.guest_read::<u32>(phinit.wrapping_add(HELPINIT_CB)).filter(|_| phinit != 0) else {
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
            shows_panel_id: shows_panel_id(self.helpinit_field(phinit, cb, HELPINIT_SHOW_PANEL_ID), false),
            using_help: 0,
            size: (HELP_WINDOW_CX, HELP_WINDOW_CY),
            active: 0,
            relative: 0,
            tables: Vec::new(),
            communicator: 0,
            user_data: 0,
        };
        let table = self.helpinit_field(phinit, cb, HELPINIT_HELP_TABLE);
        if table >> 16 == HELP_TABLE_RESOURCE_MARK {
            let hmod = self.helpinit_field(phinit, cb, HELPINIT_HMOD_HELP_TABLE);
            inst.tables.push(HelpTable::Resource { id: table & 0xFFFF, hmod });
        } else if table != 0 {
            let hmod = self.helpinit_field(phinit, cb, HELPINIT_HMOD_HELP_TABLE);
            inst.tables.push(HelpTable::Memory { at: table, hmod });
        }
        // Success: no error in the structure, written before the instance
        // is made (ADR-0193 rule 6).
        if cb >= HELPINIT_RETURN_CODE + 4 && self.guest_write::<u32>(phinit.wrapping_add(HELPINIT_RETURN_CODE), 0).is_none() {
            self.pm_error(tid, PMERR_INVALID_PARM);
            return 0;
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
        drop(wm);
        self.release_kept_by_destroyed();
        1
    }

    /// WinQueryHelpInstance(hwndApp) → HWND (NULLHANDLE when none).
    pub fn win_query_help_instance(&self, hwnd_app: u32) -> u32 {
        find_help_instance(&self.shared.window_mgr.lock_or_recover(), hwnd_app)
    }

    /// WinAssociateHelpInstance(hwndHelp, hwndApp) → BOOL; NULLHANDLE
    /// removes `hwndApp`'s association.
    pub fn win_associate_help_instance(&self, tid: u32, hwnd_help: u32, hwnd_app: u32) -> u32 {
        if hwnd_app == 0 {
            self.pm_error(tid, PMERR_INVALID_HWND);
            return 0;
        }
        let Some(mut wm) = self.checked_hwnd(tid, hwnd_app, false) else { return 0 };
        if !wm.help.associate(hwnd_app, hwnd_help) {
            drop(wm);
            self.pm_error(tid, PMERR_INVALID_HWND);
            return 0;
        }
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
    /// `HM_HELP_INDEX` shows the index; `help_instance.rs` has those that
    /// show nothing; other messages return 0.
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
            HM_HELP_CONTENTS => match self.help_contents(hwnd_help) {
                Ok(panel) => self.show_help_window(tid, hwnd_help, &panel, 0),
                Err(code) => ok(code),
            },
            HM_HELP_INDEX => match self.help_index(hwnd_help) {
                Ok(panel) => self.show_help_window(tid, hwnd_help, &panel, 0),
                Err(code) => ok(code),
            },
            HM_DISPLAY_HELP => {
                let key = if mp2 & 0xFFFF == HM_PANELNAME {
                    match self.cstr_at(super::we_exec::message_pointer(1, mp1), MAX_PANEL_NAME) {
                        Some(name) if !name.is_empty() => PanelKey::Name(name),
                        _ => return ok(HMERR_PANEL_NOT_FOUND),
                    }
                } else {
                    PanelKey::Number(mp1 as u16)
                };
                match self.help_panel(hwnd_help, &key) {
                    Ok(panel) => self.show_help_window(tid, hwnd_help, &panel, 0),
                    Err(code) => ok(code),
                }
            }
            // For the page shown (its viewer's own message).
            HM_INVALIDATE_DDF_DATA => {
                let view = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.help.help_window(hwnd_help).and_then(|w| wm.help_view_of(w)).unwrap_or(0)
                };
                self.help_invalidate_texts(tid, view, mp1, mp2)
            }
            _ => ok(self.help_instance_simple(hwnd_help, msg, mp1, mp2)),
        }
    }

    fn help_instance_simple(&self, hwnd_help: u32, msg: u32, mp1: u32, mp2: u32) -> u32 {
        match msg {
            HM_DISMISS_WINDOW => {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                match wm.help.help_window(hwnd_help) {
                    Some(win) if wm.get_window(win).is_some_and(|w| w.visible) => { hide_help_window(&mut wm, win); 0 }
                    _ => HMERR_PANEL_NOT_FOUND,
                }
            }
            _ => self.help_instance_setting(hwnd_help, msg, mp1, mp2).unwrap_or(0),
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
        // Through the drive (a host folder, or a package's, ADR-0165), at
        // most the limit: a larger file, or one that grew past it while
        // read, is refused, not read whole (code review 2026-12-04).
        let on_drive = candidates.into_iter().find_map(|c| {
            crate::loader::vfs::read_whole_file_unlocked(&self.shared.drive_mgr, &c, MAX_LIBRARY_BYTES as usize).ok()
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
    /// The program is asked about it (`help_ask.rs`), then `ret` returned.
    fn show_help_window(&self, tid: u32, hwnd_help: u32, panel: &Panel, ret: u32) -> ApiResult {
        let done = ApiResult::Normal(ret);
        let page = self.furnished_page(hwnd_help, self.help_panel_page(panel));
        let is_made = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.help.help_window(hwnd_help).is_some_and(|w| wm.is_window(w))
        };
        let (own_bar, own_keys) = if is_made { (None, None) } else { self.help_own_bar(tid, hwnd_help) };
        let shown = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.gui_tx.is_none() { return done; }
            let Some(hmq) = wm.thread_queue(tid) else { return done };
            let existing = wm.help.help_window(hwnd_help).filter(|&w| wm.is_window(w));
            let is_open = existing.and_then(|w| wm.get_window(w)).is_some_and(|w| w.visible);
            let (win, new) = match existing {
                Some(w) => (w, false),
                None => {
                    let (dw, dh) = desktop_size();
                    let (cx, cy) = wm.help.instance(hwnd_help).map_or((HELP_WINDOW_CX, HELP_WINDOW_CY), |i| i.size);
                    let w = wm.create_window(super::pm_types::WindowManager::DIALOG_CLASS.to_string(), HWND_DESKTOP, hmq);
                    if let Some(f) = wm.get_window_mut(w) {
                        f.frame_flags = FCF_TITLEBAR | FCF_SYSMENU | FCF_DLGBORDER;
                        (f.cx, f.cy) = (cx, cy);
                        f.x = (dw as i32 - cx) / 2;
                        f.y = (dh as i32 - cy) / 2;
                    }
                    // The menu bar below the title bar (round nine P8).
                    let menu = wm.create_window("#Menu".to_string(), w, hmq);
                    let has_tutorial = wm.help.instance(hwnd_help).is_some_and(|i| !i.tutorial.is_empty());
                    let has_own_bar = own_bar.is_some();
                    if let Some(m) = wm.get_window_mut(menu) {
                        m.menu_items = own_bar.unwrap_or_else(|| help_menu_items(has_tutorial));
                        m.id = FID_MENU;
                        m.owner = w;
                    }
                    wm.attach_menu(w, menu);
                    if let Some(table) = own_keys { wm.set_window_accel(w, table); }
                    // The viewer, and a vertical scroll bar at its right
                    // whose notifications reach it through the window.
                    // The search text takes the bottom.
                    let places = help_window_places(&wm, w);
                    let mut m = 0;
                    for (class, id, style) in HELP_WINDOW_PARTS {
                        let c = wm.create_window(class.to_string(), w, hmq);
                        if let Some(part) = wm.get_window_mut(c) {
                            (part.x, part.y, part.cx, part.cy) = places(id);
                            part.id = id;
                            part.style = style | WS_VISIBLE;
                            part.visible = true;
                            part.owner = w;
                        }
                        if id == HELP_TEXT_ID { m = c; }
                    }
                    wm.help_views.insert(m, super::pm_helpview::HelpView { instance: hwnd_help, has_own_bar, ..Default::default() });
                    wm.help.windows.insert(hwnd_help, w);
                    (w, true)
                }
            };
            let mle = wm.find_child_by_id(win, HELP_TEXT_ID).unwrap_or(0);
            if let Some(f) = wm.get_window_mut(win) {
                f.visible = true;
                f.style |= WS_VISIBLE;
            }
            wm.put_help_page(win, mle, page, true);
            wm.z_push_top(win);
            wm.put_active(win);
            // The window that had the focus hears it lost it, and repaints
            // without its caret.
            let old_focus = wm.set_focus(mle);
            wm.mark_dirty(win);
            (win, hmq, mle, new, old_focus, is_open)
        };
        let (win, hmq, mle, new, old_focus, is_open) = shown;
        if old_focus != mle {
            self.repaint_control(old_focus);
        }
        if new {
            self.queue_dialog_start(win, hmq, mle, 0);
        }
        self.help_page_shown(tid, win, mle, is_open, ret)
    }

    /// `panel` as a page of the viewer.
    pub(super) fn help_panel_page(&self, panel: &Panel) -> super::pm_helpview::ViewPage {
        let library = panel.library.as_deref();
        super::pm_helpview::ViewPage {
            title: panel.title.clone(), lines: panel.lines.clone(), codepage: panel.codepage, library: panel.library.clone(),
            fonts: library.map(|l| self.help_library_fonts(l)).unwrap_or_default(),
            images: library.map(|l| self.help_library_images(l, &panel.lines)).unwrap_or_default(),
            shows: panel.shows, window: panel.window, ..Default::default()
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
        let (help, view) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.help.instance_of(hwnd)?, wm.help_view_of(hwnd).unwrap_or(0))
        };
        let tid = super::interrupt::current_vcpu().unwrap_or(0);
        // What a program sends the help window is for its instance.
        if (HM_DISMISS_WINDOW..=HM_SET_USERDATA).contains(&msg) { return Some(self.help_instance_message(tid, help, msg, mp1, mp2)); }
        if msg == WM_HELP { return Some(self.help_on_help(tid, view)); }
        if msg == WM_COMMAND {
            let id = mp1 & 0xFFFF;
            // A choice of the program's own bar may have a button's number.
            let is_choice = matches!(mp2 & 0xFFFF, CMDSRC_MENU | CMDSRC_ACCELERATOR);
            if !is_choice && let Some((res, button)) = self.help_button(view, id) {
                return Some(self.help_button_pressed(tid, view, res, button));
            }
            let has_own_bar = self.shared.window_mgr.lock_or_recover().help_views.get(view).is_some_and(|v| v.has_own_bar);
            if has_own_bar && is_choice { return Some(self.help_own_bar_command(tid, view, id as u16)); }
            if let Some(command) = Command::of_menu(id).filter(|_| !has_own_bar) { return Some(self.help_command(tid, view, command)); }
        }
        if msg != WM_CLOSE && !cancel { return None; }
        if cancel && let Some(r) = self.help_go_back(tid, view, 0) { return Some(r); }
        hide_help_window(&mut self.shared.window_mgr.lock_or_recover(), hwnd);
        Some(ApiResult::Normal(0))
    }
}

impl super::Loader {
    /// A choice of the help window whose viewer is `view`: Previous goes
    /// back without hiding the window, Search lists what matches the search
    /// text, Print writes the panel shown to a file, Contents and Index
    /// show the library's, Using help its own panel, Back and Forward the
    /// panels beside this one.
    pub(super) fn help_command(&self, tid: u32, view: u32, command: Command) -> ApiResult {
        let done = ApiResult::Normal(0);
        let (help, query) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(v) = wm.help_views.get(view) else { return done };
            let win = wm.get_window(view).map_or(0, |w| w.parent);
            let query = wm.find_child_by_id(win, HELP_FIND_ID).and_then(|f| wm.get_window(f))
                .map(|f| f.text.chars().take(MAX_SEARCH_TEXT).collect::<String>()).unwrap_or_default();
            (v.instance, query)
        };
        let panel = match command {
            Command::Previous => return self.help_go_back(tid, view, 0).unwrap_or(done),
            Command::Print => {
                let _ = self.help_print(view);
                return done;
            }
            Command::General => return self.help_instance_message(tid, help, HM_EXT_HELP, 0, 0),
            Command::Keys => return self.help_instance_message(tid, help, HM_KEYS_HELP, 0, 0),
            Command::Tutorial => return self.help_tutorial(tid, view),
            Command::Back | Command::Forward => {
                let page = self.help_neighbour(view, command == Command::Forward)
                    .and_then(|(library, toc)| self.help_page_by_toc(&library, toc));
                return page.map_or(done, |page| self.show_help_page(tid, view, page, 0));
            }
            Command::Search => self.help_search(help, query.trim()),
            Command::Contents => self.help_contents(help),
            Command::Index => self.help_index(help),
            Command::Using => self.help_for_help(help),
        };
        match panel {
            Ok(panel) => self.show_help_window(tid, help, &panel, 0),
            // The user asked, so the program hears of it.
            Err(code) => self.help_notify(tid, self.help_active(help, 0), HM_ERROR, code, 0, 0),
        }
    }

    /// Previous: viewer `view` shows the panel before, then `ret` is
    /// returned; `None` (nothing done) when there is none.
    pub(super) fn help_go_back(&self, tid: u32, view: u32, ret: u32) -> Option<ApiResult> {
        let win = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.help_views.get_mut(view)?.back() { return None; }
            let win = wm.get_window(view).map_or(0, |w| w.parent);
            wm.help_page_changed(win, view);
            win
        };
        Some(self.help_page_shown(tid, win, view, true, ret))
    }

    /// The panel for Using help: the one the program put in its place
    /// (`HM_REPLACE_HELP_FOR_HELP`), else Warpine's.
    fn help_for_help(&self, help: u32) -> Result<Panel, u32> {
        let own = self.shared.window_mgr.lock_or_recover().help.instance(help).map_or(0, |i| i.using_help);
        if own == 0 { using_help_panel() } else { self.help_panel(help, &PanelKey::Number(own)) }
    }

    /// Place the parts of help window `win` after its size changed.
    pub(super) fn lay_out_help_window(&self, win: u32) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let places = help_window_places(&wm, win);
        let parts = HELP_WINDOW_PARTS.into_iter().filter_map(|(_, id, _)| Some((wm.find_child_by_id(win, id)?, places(id))));
        let inset = CHROME_BORDER_W + HELP_WINDOW_MARGIN;
        let (buttons, _) = wm.help_button_places(win, wm.get_window(win).map_or(0, |w| w.cx) - 2 * inset);
        let buttons = buttons.into_iter().map(|(hwnd, [x, y, cx, cy])| (hwnd, (inset + x, inset + y, cx, cy)));
        for (hwnd, (x, y, cx, cy)) in parts.chain(buttons).collect::<Vec<_>>() {
            wm.put_window(&super::pm_frame::Swp { fl: SWP_MOVE | SWP_SIZE, x, y, cx, cy, behind: 0, hwnd }, 0, None);
            wm.invalidate(hwnd, None, false);
        }
        wm.mark_dirty(win);
    }

    /// Search: the panels of instance `help`'s first library that has any
    /// whose title, index entry or text holds `query` (case aside), as a panel of
    /// links; one line saying none matched otherwise.
    fn help_search(&self, help: u32, query: &str) -> Result<Panel, u32> {
        use super::ipf_file as ipf;
        let library = self.shared.window_mgr.lock_or_recover().help.instance(help)
            .map(|i| i.library.clone()).unwrap_or_default();
        let mut codepage = 437;
        for name in library.split_whitespace() {
            let Some(data) = self.help_library(name) else { continue };
            let Ok(header) = ipf::parse_header(&data) else { continue };
            let Ok(toc) = ipf::parse_toc(&data, &header) else { continue };
            let index = ipf::parse_index(&data, &header).unwrap_or_default();
            let dict = ipf::parse_dictionary(&data, &header).unwrap_or_default();
            codepage = ipf::text_codepage(&data);
            let text = |i: usize| ipf::panel_lines(&data, &header, &dict, toc.get(i)?).ok().map(|l| ipf::lines_text(&l, ipf::TextKind::Codepage));
            // A query the library's codepage cannot hold matches nothing:
            // its '?'s would match any '?'.
            let (query_bytes, lost) = super::codepage::cp_encode_counted(query, codepage);
            if lost > 0 { continue; }
            let lines = search_lines(&index, &toc, &query_bytes, codepage, text);
            if lines.is_empty() { continue; }
            let panel = Panel::new(text_bytes(texts::HELP_RESULTS, codepage), lines, codepage, Shows::Results);
            return Ok(Panel { library: Some(name.to_string()), ..panel });
        }
        let none = ipf::Line {
            spans: vec![ipf::Span { text: super::codepage::cp_encode(&texts::fill(texts::HELP_NO_MATCH.written(&|t| written(t, codepage).is_some()), &[("query", &query)]), codepage), ..Default::default() }], ..ipf::Line::default() };
        Ok(Panel::new(text_bytes(texts::HELP_RESULTS, codepage), vec![none], codepage, Shows::Results))
    }

    /// Print: viewer `view`'s panel as plain text, its title first, written
    /// through the drives to the first of `HELP_PRINT_FILE`, `C:\HELP1.TXT`
    /// … `C:\HELP999.TXT` that does not exist yet (code review 2026-12-14:
    /// it replaced a file of the user's).
    fn help_print(&self, view: u32) -> Result<(), super::vfs::Os2Error> {
        use super::vfs::{FileAttribute, OpenFlags, OpenMode, SharingMode};
        let bytes = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(v) = wm.help_views.get(view) else { return Err(super::vfs::Os2Error::INVALID_HANDLE) };
            let text = wm.get_window(view).map(|w| w.text.clone()).unwrap_or_default();
            let title = super::codepage::cp_decode(&v.page.title, v.page.codepage);
            print_text(&title, &text)
        };
        // Opened under the drive manager's lock, written after it (ADR-0168).
        let (handle, target) = {
            let mut dm = self.shared.drive_mgr.lock_or_recover();
            let mut opened = Err(super::vfs::Os2Error::OPEN_FAILED);
            for n in 0..=MAX_HELP_PRINT_FILES {
                let name = help_print_file(n);
                opened = dm.open_file(&name, OpenMode::WriteOnly, SharingMode::DenyNone,
                                      OpenFlags::from_raw(HELP_PRINT_OPEN_FLAGS), FileAttribute::NORMAL);
                match &opened {
                    Err(e) if *e == super::vfs::Os2Error::OPEN_FAILED || *e == super::vfs::Os2Error::FILE_EXISTS => continue,
                    _ => break,
                }
            }
            let (h, _) = opened?;
            let target = dm.io_target(h);
            (h, target)
        };
        let written = target.and_then(|t| t.write(&bytes));
        let _ = self.shared.drive_mgr.lock_or_recover().close_file(handle);
        written.map(|_| ())
    }

    /// Resource `type_id` / `id` of module `hmod`, at most `max` bytes.
    fn help_resource(&self, hmod: u32, type_id: u16, id: u16, max: usize) -> Option<Vec<u8>> {
        let (at, size) = self.shared.resource_mgr.lock_or_recover().find(hmod, type_id, id)?;
        self.guest_read_buffer(at, (size as usize).min(max))
    }

    /// The entries of instance `help`'s tables, in their order, each with
    /// the module its resource subtables are in.
    /// Stand-ins made for their pointers are kept by the instance.
    fn help_items(&self, help: u32) -> Vec<(HelpItem, u32)> {
        super::we_alias::with_keeper(super::we_alias::Keeper::Window(help), || self.help_items_of(help))
    }

    fn help_items_of(&self, help: u32) -> Vec<(HelpItem, u32)> {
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
                    // A WE program's entries are 12 bytes, narrowed (round six W2).
                    let wide = self.is_we();
                    let size = if wide { help_table::HELP_ENTRY_BYTES_64 } else { help_table::HELP_ENTRY_BYTES };
                    // Where the program has it: a table in the reservation
                    // area is kept as its stand-in (ADR-0213 stage 6).
                    let base = self.alias_ptr(at);
                    for n in 0..help_table::MAX_HELP_ENTRIES as u32 {
                        let Some(raw) = n.checked_mul(size as u32).and_then(|o| base.checked_add(u64::from(o)))
                            .and_then(|p| self.read_bytes_at(p, size)) else { break };
                        let e = if wide {
                            let Ok(e64) = <[u8; help_table::HELP_ENTRY_BYTES_64]>::try_from(raw.as_slice()) else { break };
                            match help_table::narrow_entry64(&e64, super::we_exec::resource_mark, |p| self.alias_lower(p)) { Some(e) => e.to_vec(), None => break }
                        } else {
                            raw
                        };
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
                let at = self.alias_ptr(item.subtable);
                let word = |o: usize| at.checked_add(o as u64).and_then(|p| self.read_at::<u16>(p));
                word(0).and_then(|size| {
                    let len = help_table::subtable_len(size, &word);
                    self.read_bytes_at(at, len)
                })
            }
        };
        let Some(data) = data else { return Ok(Vec::new()) };
        help_table::parse_subtable(&data).map_err(|_| HMERR_INVALID_HELPSUBITEM_SIZE)
    }

    /// The window instance `help` serves: `HM_SET_ACTIVE_WINDOW`'s while
    /// it exists, else `app` (the associated window help was asked from),
    /// else the first window associated with it.
    pub(super) fn help_active(&self, help: u32, app: u32) -> u32 {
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

    /// Show panel `panel` of instance `help` and return 0; `Err` with the
    /// `HMERR_*` code for one it has not.
    fn help_show(&self, tid: u32, help: u32, panel: u16) -> Result<ApiResult, u32> {
        let panel = self.help_panel(help, &PanelKey::Number(panel))?;
        Ok(self.show_help_window(tid, help, &panel, 0))
    }

    /// Send `msg` to `active` and return `ret` (the Help Manager's
    /// notifications: their answers are not used).
    pub(super) fn help_notify(&self, tid: u32, active: u32, msg: u32, mp1: u32, mp2: u32, ret: u32) -> ApiResult {
        if active == 0 { return ApiResult::Normal(ret); }
        let steps = self.dde_send_steps(tid, active, msg, mp1, mp2);
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(ret)))
    }

    /// Extended help for `active`: its entry's panel, or (none defined)
    /// `HM_EXT_HELP_UNDEFINED` sent to it.
    fn help_extended(&self, tid: u32, help: u32, active: u32, extended: u16) -> ApiResult {
        if extended == 0 { return self.help_notify(tid, active, HM_EXT_HELP_UNDEFINED, 0, 0, 0); }
        self.help_show(tid, help, extended).unwrap_or_else(|code| self.help_notify(tid, active, HM_ERROR, code, 0, code))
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
            return self.help_show(tid, help, panel).unwrap_or_else(|code| self.help_notify(tid, active, HM_ERROR, code, 0, 0));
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
        if panel == 0 { return ChainEnd::Return(0); }
        self.help_show(chain.tid, help, panel).map_or_else(ChainEnd::Return, chain_end)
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
                spans: vec![ipf::Span { text: e.title.clone(), link: Some(ipf::Link::Panel(i as u16)), ..Default::default() }], ..ipf::Line::default() }).collect();
            let panel = Panel::new(text_bytes(texts::HELP_CONTENTS, ipf::text_codepage(&data)), lines, ipf::text_codepage(&data), Shows::Contents);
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
            let panel = Panel::new(text_bytes(texts::HELP_INDEX, ipf::text_codepage(&data)), index_lines(&entries, &toc), ipf::text_codepage(&data), Shows::Index);
            return Ok(Panel { library: Some(name.to_string()), ..panel });
        }
        Err(error)
    }
}

/// `OPEN_ACTION_CREATE_IF_NEW | OPEN_ACTION_FAIL_IF_EXISTS`: Print never
/// replaces a file.
const HELP_PRINT_OPEN_FLAGS: u32 = 0x10;

/// How many numbered names Print tries after `HELP_PRINT_FILE`.
const MAX_HELP_PRINT_FILES: u32 = 999;

/// Print's `n`th file name: `HELP_PRINT_FILE`, then `C:\HELP<n>.TXT`.
fn help_print_file(n: u32) -> String {
    if n == 0 { HELP_PRINT_FILE.to_string() } else { format!("C:\\HELP{n}.TXT") }
}

/// A panel printed as plain text: its title, a blank line, its text, each
/// line ending in CR LF.
pub fn print_text(title: &str, text: &str) -> Vec<u8> {
    let mut out = format!("{title}\r\n\r\n");
    for line in text.lines() {
        out.push_str(line.trim_end_matches('\r'));
        out.push_str("\r\n");
    }
    out.into_bytes()
}

/// `query`'s search results among a library's headings `toc` and index
/// `index` (codepage text, ASCII letters matched case aside): the visible
/// headings holding it, then the index entries holding it whose panel is
/// not listed yet ("entry - title"), then the visible panels not listed
/// yet whose text (`panel_text` of a heading's number) holds it (round
/// eight P5's full-text search), each a link to its panel; at most
/// `MAX_SEARCH_RESULTS`. Nothing for an empty query. In a DBCS codepage
/// `codepage` a match starts on a character, never on a pair's second
/// byte, and only single-byte characters match case aside (round nine
/// P8).
pub(super) fn search_lines(index: &[super::ipf_file::IndexEntry], toc: &[super::ipf_file::TocEntry], query: &[u8],
                           codepage: u32, panel_text: impl Fn(usize) -> Option<Vec<u8>>) -> Vec<super::ipf_file::Line> {
    use super::ipf_file::{Line, Link, Span};
    if query.is_empty() { return Vec::new(); }
    let holds = |text: &[u8]| holds_text(text, query, codepage);
    let line = |text: Vec<u8>, at: u16| Line { 
        spans: vec![Span { text, link: Some(Link::Panel(at)), ..Default::default() }], ..Line::default() };
    let mut listed = std::collections::HashSet::new();
    let mut lines = Vec::new();
    for (i, t) in toc.iter().enumerate().filter(|(_, t)| !t.hidden && holds(&t.title)) {
        if lines.len() == MAX_SEARCH_RESULTS { return lines; }
        listed.insert(i as u16);
        lines.push(line(t.title.clone(), i as u16));
    }
    for e in index.iter().filter(|e| holds(&e.text)) {
        if lines.len() == MAX_SEARCH_RESULTS { break; }
        if listed.contains(&e.toc) { continue; }
        let Some(t) = toc.get(e.toc as usize) else { continue };
        listed.insert(e.toc);
        lines.push(line([e.text.as_slice(), b" - ", &t.title].concat(), e.toc));
    }
    // Panels' text, at most MAX_SEARCH_DECODED bytes of it in all: a hostile
    // library's panels may each decode to megabytes.
    let mut decoded = 0usize;
    for (i, t) in toc.iter().enumerate() {
        if lines.len() == MAX_SEARCH_RESULTS || decoded >= MAX_SEARCH_DECODED { break; }
        if t.hidden || listed.contains(&(i as u16)) { continue; }
        let Some(text) = panel_text(i) else { continue };
        decoded = decoded.saturating_add(text.len());
        if holds(&text) {
            lines.push(line(t.title.clone(), i as u16));
        }
    }
    lines
}

/// The help window's menu bar (round nine P8; unverified: IPF's viewer's
/// menus, reduced to what Warpine's viewer does): Services (Search,
/// Print), Options (Previous, Contents, Index) and Help (Using help, and
/// Tutorial when the instance names one).
fn help_menu_items(has_tutorial: bool) -> Vec<super::pm_types::MenuItem> {
    use super::pm_types::MenuItem;
    let item = |text: Text, id: u32| MenuItem { id: id as u16, style: MIS_TEXT, text: text.shown().into(), ..Default::default() };
    let submenu = |text: Text, id: u16, children: Vec<MenuItem>| MenuItem {
        id, style: MIS_TEXT | MIS_SUBMENU, text: text.shown().into(), children, ..Default::default()
    };
    let mut help_choices = vec![item(texts::HELP_USING, HELP_USING_ID)];
    if has_tutorial { help_choices.push(item(texts::HELP_TUTORIAL, HELP_TUTORIAL_ID)); }
    vec![
        submenu(texts::HELP_SERVICES, HELP_SERVICES_MENU_ID, vec![item(texts::HELP_SEARCH, HELP_SEARCH_ID), item(texts::HELP_PRINT, HELP_PRINT_ID)]),
        submenu(texts::HELP_OPTIONS, HELP_OPTIONS_MENU_ID, vec![
            item(texts::HELP_PREVIOUS, HELP_PREV_ID), item(texts::HELP_SHOW_CONTENTS, HELP_CONTENTS_ID), item(texts::HELP_SHOW_INDEX, HELP_INDEX_ID),
        ]),
        submenu(texts::HELP_MENU, HELP_HELP_MENU_ID, help_choices),
    ]
}

impl Command {
    /// What the choice `id` of Warpine's own bar does.
    fn of_menu(id: u32) -> Option<Command> {
        Some(match id {
            HELP_PREV_ID => Command::Previous,
            HELP_SEARCH_ID => Command::Search,
            HELP_PRINT_ID => Command::Print,
            HELP_CONTENTS_ID => Command::Contents,
            HELP_INDEX_ID => Command::Index,
            HELP_USING_ID => Command::Using,
            HELP_TUTORIAL_ID => Command::Tutorial,
            _ => return None,
        })
    }
}

/// WPHELP.HLP's "Using help" panel, whatever the instance's libraries.
fn using_help_panel() -> Result<Panel, u32> {
    let data = builtin_library(USING_HELP_LIBRARY).ok_or(HMERR_OPEN_LIB_FILE)?;
    match find_panel(data, &PanelKey::Number(USING_HELP_PANEL))? {
        Some(panel) => Ok(Panel { library: Some(USING_HELP_LIBRARY.to_string()), ..panel }),
        None => Err(HMERR_PANEL_NOT_FOUND),
    }
}

/// Whether `text` holds `query` (both in `codepage`) at a character's
/// start: single-byte characters compared case aside, a DBCS pair byte
/// for byte.
fn holds_text(text: &[u8], query: &[u8], codepage: u32) -> bool {
    let lead = |b: u8| super::locale::is_dbcs_lead_byte(b, codepage);
    // The width of the character starting at `at` of `bytes`.
    let width = |bytes: &[u8], at: usize| if lead(bytes[at]) && at + 1 < bytes.len() { 2 } else { 1 };
    let matches_at = |at: usize| {
        let (mut t, mut q) = (at, 0);
        while q < query.len() {
            if t >= text.len() { return false; }
            let (tw, qw) = (width(text, t), width(query, q));
            if tw != qw { return false; }
            let same = if qw == 1 { text[t].eq_ignore_ascii_case(&query[q]) } else { text[t..t + 2] == query[q..q + 2] };
            if !same { return false; }
            t += tw;
            q += qw;
        }
        true
    };
    let mut at = 0;
    while at + query.len() <= text.len() {
        if matches_at(at) { return true; }
        at += width(text, at);
    }
    false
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
        Line { indent: if e.secondary { 2 } else { 0 }, spans, ..Line::default() }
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

/// The parts of a help window below its menu bar: class, id and style.
const HELP_WINDOW_PARTS: [(&str, u32, u32); 3] = [
    (super::pm_controls::CLASS_ENTRYFIELD, HELP_FIND_ID, ES_MARGIN | ES_AUTOSCROLL | WS_TABSTOP),
    (super::pm_scrollbar::CLASS_SCROLLBAR, HELP_SCROLL_ID, SBS_VERT),
    (super::pm_helpview::HELP_VIEW_CLASS, HELP_TEXT_ID, WS_TABSTOP),
];

/// Where each of [`HELP_WINDOW_PARTS`] goes in help window `win`, by its
/// id: `(x, y, cx, cy)`. The control area's push buttons are below them.
fn help_window_places(wm: &WindowManager, win: u32) -> impl Fn(u32) -> (i32, i32, i32, i32) + use<> {
    let (cx, cy) = wm.get_window(win).map_or((0, 0), |w| (w.cx, w.cy));
    let inset = CHROME_BORDER_W + HELP_WINDOW_MARGIN;
    let bar_w = super::pm_frame::FRAME_SCROLLBAR_W;
    let row = inset + wm.help_button_places(win, cx - 2 * inset).1;
    let row_top = row + HELP_ROW_CY + HELP_WINDOW_MARGIN;
    let text_cy = (cy - inset - row_top - chrome_title_height() - wm.frame_menu_h(win)).max(0);
    move |id| match id {
        HELP_FIND_ID => (inset, row, cx - 2 * inset, HELP_ROW_CY),
        HELP_SCROLL_ID => (cx - inset - bar_w, row_top, bar_w, text_cy),
        _ => (inset, row_top, cx - 2 * inset - bar_w, text_cy),
    }
}

impl WindowManager {
    /// The viewer of help window `win`.
    pub(super) fn help_view_of(&self, win: u32) -> Option<u32> {
        self.find_child_by_id(win, HELP_TEXT_ID)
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
pub(crate) mod tests {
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

    /// A help instance without a library.
    pub(crate) fn an_instance(l: &Loader) -> u32 {
        write_helpinit(l, 44);
        l.guest_write_bytes(LIBRARY_AT, b"\0").unwrap();
        l.win_create_help_instance(TID, MOCK_HAB, HELPINIT_AT)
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
        assert!(inst.shows_panel_id);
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
    /// Window `win` is instance `help`'s help window.
    pub(crate) fn with_help_window(l: &Loader, help: u32, win: u32) {
        l.shared.window_mgr.lock_or_recover().help.windows.insert(help, win);
    }

    pub(crate) fn instance_with(l: &Loader, libs: &[u8]) -> u32 {
        write_helpinit(l, HELPINIT_SIZE);
        let mut name = libs.to_vec();
        name.push(0);
        l.guest_write_bytes(LIBRARY_AT, &name).unwrap();
        // The caption the panel's title alone.
        l.guest_write::<u32>(HELPINIT_AT + HELPINIT_WINDOW_TITLE, 0).unwrap();
        l.guest_write::<u32>(HELPINIT_AT + HELPINIT_SHOW_PANEL_ID, 0).unwrap();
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

    /// Round six (ADR-0146 addendum), from round nine P8 the help window's
    /// menu bar: Previous goes back without hiding the window; Search
    /// lists the panels whose title or index entry holds the search text
    /// (a link each), or says none does; Print writes the panel shown to
    /// C:\HELP.TXT as plain text; Contents, Index and Using help show
    /// those panels.
    #[test]
    fn the_help_windows_menu_goes_back_searches_and_prints() {
        use super::super::ipf_file::Link;
        let l = Loader::new_mock();
        let drive_c = tempfile::tempdir().unwrap();
        l.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(drive_c.path().to_path_buf()).unwrap()));
        let (tx, _rx) = crate::gui::create_gui_channel();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        let help = instance_with(&l, b"WPHELP.HLP");
        assert!(matches!(l.dispatch_builtin_control(help, HM_DISPLAY_HELP, 100, HM_RESOURCEID), ApiResult::Normal(0)));
        let (win, view, find) = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let win = wm.help.help_window(help).unwrap();
            (win, wm.find_child_by_id(win, HELP_TEXT_ID).unwrap(), wm.find_child_by_id(win, HELP_FIND_ID).unwrap())
        };
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let menu = wm.get_window(win).unwrap().menu_hwnd;
            let bar = &wm.get_window(menu).expect("a menu bar").menu_items;
            let ids: Vec<Vec<u32>> = bar.iter().map(|m| m.children.iter().map(|c| c.id as u32).collect()).collect();
            assert_eq!(ids, vec![vec![HELP_SEARCH_ID, HELP_PRINT_ID], vec![HELP_PREV_ID, HELP_CONTENTS_ID, HELP_INDEX_ID],
                                 vec![HELP_USING_ID]], "Services, Options, Help");
            assert!(wm.find_child_by_id(win, HELP_PREV_ID).is_none(), "no row of buttons");
        }
        let title = || l.shared.window_mgr.lock_or_recover().get_window(win).unwrap().text.clone();
        let visible = || l.shared.window_mgr.lock_or_recover().get_window(win).unwrap().visible;
        let key = |vk: u32| l.dispatch_builtin_control(view, WM_CHAR, KC_VIRTUALKEY, vk << 16);
        l.shared.window_mgr.lock_or_recover().help_views.get_mut(view).unwrap().relayout(400);
        key(VK_TAB);
        key(VK_ENTER);
        assert_eq!(title(), "Folders");
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PREV_ID, 0);
        assert_eq!(title(), "Objects");
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PREV_ID, 0);
        assert!(visible() && title() == "Objects", "nothing to go back to: Previous keeps the window");
        // Search.
        let search = |text: &str| {
            l.shared.window_mgr.lock_or_recover().get_window_mut(find).unwrap().text = text.into();
            l.dispatch_builtin_control(win, WM_COMMAND, HELP_SEARCH_ID, 0);
            l.shared.window_mgr.lock_or_recover().help_views.get(view).unwrap().page.lines.clone()
        };
        let found = search("FOLDER");
        assert_eq!(title(), "Search results");
        assert!(found.iter().any(|x| x.spans[0].link == Some(Link::Panel(2))), "the Folders panel, case aside");
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PREV_ID, 0);
        assert_eq!(title(), "Objects", "back from the results");
        // Full text (round eight P5): "picture" is only in the Data files
        // panel's text.
        let body = search("Picture");
        let titles: Vec<Vec<u8>> = body.iter().map(|x| x.spans[0].text.clone()).collect();
        assert_eq!(titles, vec![b"Data files".to_vec()], "found in the panel's text");
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PREV_ID, 0);
        let none = search("no such words");
        assert_eq!(none.len(), 1);
        assert!(none[0].spans[0].link.is_none(), "a line saying none matched");
        // Print.
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PRINT_ID, 0);
        let printed = std::fs::read(drive_c.path().join("HELP.TXT")).expect("HELP.TXT written");
        assert!(printed.starts_with(b"Search results\r\n\r\nNo panel matches"), "{:?}", String::from_utf8_lossy(&printed));
        // Printed again: the first file is kept, the next free name taken.
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PREV_ID, 0);
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_PRINT_ID, 0);
        assert_eq!(std::fs::read(drive_c.path().join("HELP.TXT")).expect("kept"), printed, "HELP.TXT not replaced");
        let again = std::fs::read(drive_c.path().join("HELP1.TXT")).expect("HELP1.TXT written");
        assert!(again.starts_with(b"Objects\r\n"), "{:?}", String::from_utf8_lossy(&again));
        // Contents, Index, Using help.
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_CONTENTS_ID, 0);
        assert_eq!(title(), "Contents");
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_INDEX_ID, 0);
        assert_eq!(title(), "Index");
        l.dispatch_builtin_control(win, WM_COMMAND, HELP_USING_ID, 0);
        assert_eq!(title(), "Using help");
    }

    /// `HM_REPLACE_HELP_FOR_HELP`: Using help shows the program's panel, 0
    /// gives Warpine's back; and what the menu cannot show the active window
    /// hears of (`HM_ERROR`).
    #[test]
    fn using_help_can_be_the_programs_own() {
        let l = Loader::new_mock();
        let (tx, _rx) = crate::gui::create_gui_channel();
        let app = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.create_window("F".into(), HWND_DESKTOP, hmq)
        };
        let help = instance_with(&l, b"WPHELP.HLP");
        assert_eq!(l.win_associate_help_instance(TID, help, app), 1);
        let send = |msg: u32, mp1: u32| l.dispatch_builtin_control(help, msg, mp1, 0);
        assert_eq!(run(&l, send(HM_DISPLAY_HELP, 100), &|_, _, _, _| None), 0);
        let win = l.shared.window_mgr.lock_or_recover().help.help_window(help).unwrap();
        let using = |own: u32| {
            assert!(matches!(send(HM_REPLACE_HELP_FOR_HELP, own), ApiResult::Normal(0)));
            let told = std::cell::RefCell::new(Vec::new());
            run(&l, l.dispatch_builtin_control(win, WM_COMMAND, HELP_USING_ID, 0),
                &|hwnd, msg, mp1, _| { if msg == HM_ERROR { told.borrow_mut().push((hwnd, mp1)); } None });
            (told.into_inner(), l.shared.window_mgr.lock_or_recover().get_window(win).unwrap().text.clone())
        };
        assert_eq!(HM_REPLACE_USING_HELP, HM_REPLACE_HELP_FOR_HELP, "the other name of the message");
        assert_eq!(using(140).1, "Programs");
        assert_eq!(using(0).1, "Using help");
        let (told, title) = using(999);
        assert_eq!(title, "Using help", "nothing else is shown");
        assert_eq!(told, [(app, HMERR_PANEL_NOT_FOUND)]);
    }

    /// Run the calls of `r`. Each message is given to `answer` (window or
    /// procedure, message, parameters); `None`: Warpine's own window takes
    /// it, a program's answers 0.
    pub(crate) fn run(l: &Loader, mut r: ApiResult, answer: &dyn Fn(u32, u32, u32, u32) -> Option<u32>) -> u32 {
        use super::super::pm_hook::CallStep;
        loop {
            let mut chain = match r {
                ApiResult::Normal(v) => return v,
                ApiResult::CallChain(c) => c,
                other => panic!("{other:?}"),
            };
            while let Some(step) = chain.steps.pop_front() {
                let v = match step {
                    CallStep::Guest { proc_addr, args, .. } => answer(proc_addr, args[1], args[2], args[3]).unwrap_or(0),
                    CallStep::Builtin { hwnd, msg, mp1, mp2 } => answer(hwnd, msg, mp1, mp2)
                        .unwrap_or_else(|| run(l, l.dispatch_builtin_control(hwnd, msg, mp1, mp2), answer)),
                    other => panic!("{other:?}"),
                };
                chain.returned(v, false);
            }
            r = match l.finish_chain(&chain) {
                ChainEnd::Next(c) => ApiResult::CallChain(c),
                ChainEnd::Return(v) => ApiResult::Normal(v),
                other => panic!("{other:?}"),
            };
        }
    }

    /// A link of the kind `reftype=inform` posts its number to the window
    /// associated with the instance, or the one of `HM_SET_ACTIVE_WINDOW`.
    #[test]
    fn an_inform_link_is_posted_to_the_active_window() {
        use super::super::ipf_file::{Line, Link, Span};
        use super::super::pm_helpview::ViewPage;
        let l = Loader::new_mock();
        let (tx, _rx) = crate::gui::create_gui_channel();
        let windows: Vec<u32> = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.gui_tx = Some(tx);
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            (0..2).map(|_| wm.create_window("F".into(), HWND_DESKTOP, hmq)).collect()
        };
        let help = instance_with(&l, b"WPHELP.HLP");
        assert_eq!(l.win_associate_help_instance(TID, help, windows[0]), 1);
        assert_eq!(run(&l, l.dispatch_builtin_control(help, HM_DISPLAY_HELP, 100, 0), &|_, _, _, _| None), 0);
        let view = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let view = wm.help.help_window(help).and_then(|w| wm.help_view_of(w)).unwrap();
            let spans = vec![Span { text: b"Tell".to_vec(), link: Some(Link::Inform(7)), ..Default::default() }];
            let v = wm.help_views.get_mut(view).unwrap();
            v.show(ViewPage { lines: vec![Line { spans, ..Line::default() }], codepage: 850, ..Default::default() }, false);
            v.relayout(400);
            view
        };
        let told = || {
            super::super::pm_win::tests::drain_queue(&l);
            l.dispatch_builtin_control(view, WM_CHAR, KC_VIRTUALKEY, VK_TAB << 16);
            l.dispatch_builtin_control(view, WM_CHAR, KC_VIRTUALKEY, VK_ENTER << 16);
            super::super::pm_win::tests::drain_queue(&l).into_iter().filter(|m| m.1 == HM_INFORM).collect::<Vec<_>>()
        };
        assert_eq!(told(), [(windows[0], HM_INFORM, 7, 0)]);
        l.dispatch_builtin_control(help, HM_SET_ACTIVE_WINDOW, windows[1], 0);
        assert_eq!(told(), [(windows[1], HM_INFORM, 7, 0)]);
    }

    /// Round nine P8: in a DBCS library a match starts on a character, and
    /// a pair's bytes match exactly, never case aside.
    #[test]
    fn a_dbcs_search_matches_whole_characters() {
        const SJIS: u32 = 932;
        assert!(holds_text(b"xa", b"A", SJIS), "a single-byte letter, case aside");
        assert!(!holds_text(&[0x82, 0x61], b"a", SJIS), "not a pair's second byte");
        assert!(!holds_text(&[0x82, 0x61], &[0x82, 0x41], SJIS), "a pair's bytes exactly");
        assert!(holds_text(&[b'x', 0x82, 0x61, b'y'], &[0x82, 0x61, b'Y'], SJIS));
        assert!(holds_text(&[0x82, 0x61], b"a", 437), "a single-byte codepage: any byte");
        assert!(!holds_text(b"a", b"ab", SJIS), "longer than the text");
    }

    #[test]
    fn search_lines_match_titles_then_index_entries() {
        use super::super::ipf_file::{IndexEntry, Link, TocEntry};
        let toc = |title: &[u8], hidden: bool| TocEntry { level: 1, hidden, has_children: false, extended: false, window: Default::default(),
                                                          cells: Vec::new(), title: title.to_vec() };
        let toc = vec![toc(b"Folders", false), toc(b"Hidden folder", true), toc(b"Printing", false)];
        let entry = |text: &[u8], at: u16| IndexEntry { primary: true, secondary: false, global: false, toc: at,
                                                        sort_key: None, text: text.to_vec(), synonyms: Vec::new() };
        let index = vec![entry(b"folder views", 0), entry(b"folder printing", 2), entry(b"bad", 99)];
        let lines = search_lines(&index, &toc, b"FOLDER", 437, |_| None);
        let got: Vec<(Vec<u8>, Option<Link>)> = lines.iter().map(|x| (x.spans[0].text.clone(), x.spans[0].link.clone())).collect();
        assert_eq!(got, vec![(b"Folders".to_vec(), Some(Link::Panel(0))),
                             (b"folder printing - Printing".to_vec(), Some(Link::Panel(2)))],
                   "the hidden heading left out, a panel listed once");
        assert!(search_lines(&index, &toc, b"", 437, |_| None).is_empty());
        assert!(search_lines(&index, &toc, b"zz", 437, |_| None).is_empty());
        // Full text: a panel whose text holds it comes after, once; a
        // hidden one never.
        let text = |i: usize| Some(match i { 1 => b"a folder inside".to_vec(), 2 => b"see the spooler".to_vec(), _ => Vec::new() });
        let got: Vec<Vec<u8>> = search_lines(&index, &toc, b"SPOOL", 437, text).iter().map(|x| x.spans[0].text.clone()).collect();
        assert_eq!(got, vec![b"Printing".to_vec()], "found in its text");
        let got: Vec<Vec<u8>> = search_lines(&index, &toc, b"folder", 437, text).iter().map(|x| x.spans[0].text.clone()).collect();
        assert_eq!(got.len(), 2, "the headings and index entries first, nothing twice, the hidden panel left out");
        assert_eq!(print_text("T", "a\nb\r\n"), b"T\r\n\r\na\r\nb\r\n");
    }

    /// A library whose panels each decode to much text: the search stops
    /// after MAX_SEARCH_DECODED bytes rather than decoding them all.
    #[test]
    fn full_text_search_decodes_a_bounded_amount() {
        use super::super::ipf_file::TocEntry;
        let toc: Vec<TocEntry> = (0..1000).map(|_| TocEntry { level: 1, hidden: false, has_children: false, extended: false, window: Default::default(),
                                                             cells: Vec::new(), title: b"T".to_vec() }).collect();
        let decoded = std::cell::Cell::new(0usize);
        let big = |_| { decoded.set(decoded.get() + 1); Some(vec![b'x'; 4 << 20]) };
        assert!(search_lines(&[], &toc, b"needle", 437, big).is_empty());
        assert_eq!(decoded.get(), MAX_SEARCH_DECODED / (4 << 20), "stopped at the bound");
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
        assert!(matches!(l.dispatch_builtin_control(help, HM_DISMISS_WINDOW, 0, 0), ApiResult::Normal(HMERR_PANEL_NOT_FOUND)));
    }

    /// Help requests (ADR-0143 addendum): the active window's help-table
    /// entry (by its window id) in a table in memory or as resources,
    /// the subtable item's panel, HM_HELPSUBITEM_NOT_FOUND then the
    /// extended help, HM_EXT_HELP_UNDEFINED, HM_ERROR without tables.
    /// ADR-0213 stage 6: a WE program's help table in the reservation
    /// area is kept as its stand-in and read where the program has it,
    /// its 12-byte entries and the subtable its 8-byte pointer names.
    #[test]
    fn a_help_table_past_4_gb_is_read_where_it_is() {
        use crate::loader::guest_ptr::GuestPtr;
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let mut at = 0u64;
        assert_eq!(l.ext_alloc_mem(0x2000, PAG_COMMIT | PAG_READ | PAG_WRITE, |v| { at = v; true }), NO_ERROR);
        let help = instance_with(&l, b"WPHELP.HLP");
        let frame = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("F".into(), HWND_DESKTOP, 0);
            wm.get_window_mut(frame).unwrap().id = 7;
            frame
        };
        assert_eq!(l.win_associate_help_instance(TID, help, frame), 1);
        // (idAppWindow, phstHelpSubTable, idExtPanel), then the end; the
        // subtable across two pages.
        let sub = at + 0xFFC;
        let mut table = Vec::new();
        table.extend(7u16.to_le_bytes());
        table.extend(sub.to_le_bytes());
        table.extend(110u16.to_le_bytes());
        table.extend([0u8; 12]);
        l.write_bytes_at(GuestPtr::wide(at), &table).expect("the area");
        let words: Vec<u8> = [3u16, 10, 100, 99, 11, 120, 99, 0].iter().flat_map(|w| w.to_le_bytes()).collect();
        l.write_bytes_at(GuestPtr::wide(sub), &words).expect("the area");
        let stand_in = l.alias_lower(at).expect("a stand-in");
        assert_eq!(l.win_create_help_table(TID, help, stand_in), 1);
        let items = l.help_items(help);
        assert_eq!(items.len(), 1);
        assert_eq!((items[0].0.window, items[0].0.extended), (7, 110));
        assert_eq!(l.alias_address(items[0].0.subtable), Some(sub), "the subtable's pointer, as a stand-in");
        assert_eq!(l.help_subtable(&items[0].0, 0), Ok(vec![(10, 100), (11, 120)]));
        assert!(matches!(l.help_request(TID, frame, -1, 7, 10), ApiResult::Normal(0)), "field 10: panel 100");
    }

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
        assert_eq!(index.title, b"Index");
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
        for msg in [HM_SET_ACTIVE_WINDOW, HM_CONTROL] {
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
