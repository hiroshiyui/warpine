// SPDX-License-Identifier: GPL-3.0-or-later
//! Sessions (SESMGR): `DosStartSession` (37), `DosSelectSession` (38),
//! `DosSetSession` (39) and `DosStopSession` (40), after the Control
//! Program Reference (ADR-0247).
//!
//! A session is what the Window List shows: a program with its window or
//! windows, and the programs it runs with `DosExecPgm`. Its number is the
//! process id of its first program. Each program knows its own
//! (`WARPINE_SESSION_ID`), and its Window List entries carry it.
//!
//! - **Independent sessions** are started and then let go.
//! - **Related ones** belong to the process that started them: only it
//!   selects, sets and stops them, they end when it does
//!   (`spawn_following`), and it hears of their end through a queue. A
//!   thread for each waits for that end.
//! - **What other processes must know** is a table in the login session's
//!   directory ([`SESSION_TABLE`]): who descends from whom (a program may
//!   bring its descendants forward, and itself while one is in front),
//!   whom the user may not choose, and whom the user gets instead.
//!
//! Warpine's own choices (`doc/unverified.md`): a relation ends with the
//! process that made it, not with its session; a program without a window
//! yet, or without a desktop at all, counts as in front, as does everybody
//! while no window is active.

use std::process::Child;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use log::{debug, warn};

use super::child_start::{NewChild, NotStarted};
use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::host_signal::{request_signal, HostRequest, ProcessHandle};
use super::inherit::{self, ERROR_NO_PROC_SLOTS};
use super::mutex_ext::MutexExt;
use super::pm_startapp::{bounded_swp, StartOptions, SAF_BACKGROUND, SAF_MAXIMIZED, SAF_MINIMIZED, START_ENV, START_INVISIBLE, START_KEEP_WINDOW};
use super::pm_switch::SWL_VISIBLE;
use super::pm_types::handle_slot;
use super::signals::{KILL_GRACE, KILL_GRACE_PARENT_MARGIN};
use super::session_records::{format_session_table, parse_session_table, Identity, SessionLine, MAX_SESSION_LINE, MAX_SESSION_LINES};
use super::SharedState;
use crate::desktop::client::DesktopLink;
use crate::desktop::proto::{WinCall, WinReply, SERVER_ADDRESS};

/// The number of a program's session (Warpine's own variable); a program
/// without one is the first of its own.
pub const SESSION_ID_ENV: &str = "WARPINE_SESSION_ID";
/// The login session's table of related sessions.
pub const SESSION_TABLE: &str = "sessions";
const MAX_SESSION_TABLE: usize = MAX_SESSION_LINES * MAX_SESSION_LINE;

// STARTDATA's and STATUSDATA's values (`<bsedos.h>`, INCL_DOSSESMGR).
const SSF_RELATED_CHILD: u16 = 1;
const SSF_FGBG_BACK: u16 = 1;
const SSF_INHERTOPT_PARENT: u16 = 1;
const SSF_TYPE_PM: u16 = 3;
const SSF_CONTROL_INVISIBLE: u16 = 0x0001;
const SSF_CONTROL_MAXIMIZE: u16 = 0x0002;
const SSF_CONTROL_MINIMIZE: u16 = 0x0004;
const SSF_CONTROL_NOAUTOCLOSE: u16 = 0x0008;
const SSF_CONTROL_SETPOS: u16 = 0x8000;
const SSF_CONTROL_ALL: u16 = SSF_CONTROL_INVISIBLE | SSF_CONTROL_MAXIMIZE | SSF_CONTROL_MINIMIZE | SSF_CONTROL_NOAUTOCLOSE | SSF_CONTROL_SETPOS;
/// `SelectInd` / `BondInd`: unchanged, yes (selectable, bond), no.
const SET_SESSION_UNCHANGED: u16 = 0;
const SET_SESSION_YES: u16 = 1;
const SET_SESSION_NO: u16 = 2;
const STOP_SESSION_SPECIFIED: u32 = 0;
const STOP_SESSION_ALL: u32 = 1;

/// The longest title, without its NUL.
const MAX_TITLE: usize = 60;
/// The most `PgmName` and `PgmInputs` have together.
const MAX_COMMAND: usize = 1024;
/// The longest file name.
const MAX_FILE_NAME: usize = 260;
/// The command processor: what starts when no program is named.
const SHELL: &[u8] = b"CMD.EXE";
/// What the termination queue gets: `{USHORT session, USHORT result}`.
const ENDED_BYTES: u32 = 4;
/// The request code with it.
const REQUEST_ENDED: u32 = 0;
/// The result of a session's program that ended without one (killed).
const KILLED_RC: u32 = 1;
/// How often a session's end is looked for, and in how many of these steps
/// a selected session's window.
const WATCH_STEP: Duration = Duration::from_millis(50);
const SELECT_STEPS: u32 = 4;
/// How many steps the desktop has to say that nothing is in front any more.
const FRONT_STEPS: u32 = 10;

/// Where `STARTDATA`'s members are at one width of pointers. `lengths` are
/// the ones a program may state: to the end of `TermQ`, `InheritOpt`,
/// `SessionType`, `InitYSize`, or the whole.
struct Layout {
    lengths: [u16; 5],
    title: usize, name: usize, inputs: usize, queue: usize, environment: usize,
    inherit: usize, kind: usize, icon: usize, program: usize, control: usize, place: usize, reserved: usize,
    object: usize, object_len: usize,
}
const RELATED: usize = 2;
const FG_BG: usize = 4;
const TRACE: usize = 6;
const NARROW: Layout = Layout {
    lengths: [24, 30, 32, 50, 60],
    title: 8, name: 12, inputs: 16, queue: 20, environment: 24, inherit: 28, kind: 30, icon: 32, program: 36, control: 40,
    place: 42, reserved: 50, object: 52, object_len: 56,
};
const WIDE: Layout = Layout {
    lengths: [40, 50, 52, 74, 88],
    title: 8, name: 16, inputs: 24, queue: 32, environment: 40, inherit: 48, kind: 50, icon: 52, program: 60, control: 64,
    place: 66, reserved: 74, object: 76, object_len: 84,
};
const MAX_STARTDATA: usize = 88;

/// What `STARTDATA` asks for, checked.
#[derive(Debug)]
struct Start {
    related: bool,
    background: bool,
    title: Option<Vec<u8>>,
    name: Option<Vec<u8>>,
    inputs: Option<Vec<u8>>,
    queue: Option<Vec<u8>>,
    environment: Option<Vec<Vec<u8>>>,
    inherits: bool,
    icon: Option<Vec<u8>>,
    program: u32,
    control: u16,
    /// `InitXPos`, `InitYPos`, `InitXSize`, `InitYSize`.
    place: [u16; 4],
    object: GuestPtr,
    object_len: u32,
}

/// A session this process started as its child.
struct ChildSession {
    line: SessionLine,
    /// `None` on a host without pidfds (before Linux 5.3).
    process: Option<Arc<ProcessHandle>>,
    /// This process's memory for what the queue gets at its end, set aside
    /// at its start: the end can then always be told.
    block: u32,
    /// `DosSelectSession` found no window of it yet.
    selected: bool,
}

/// The sessions this process started (`SharedState::sessions`).
#[derive(Default)]
pub struct SessionTable {
    children: Vec<ChildSession>,
    /// The termination queue, by this process's handle.
    queue: Option<u32>,
    /// How many independent ones still run.
    independent: usize,
    /// How many related ones have ended and are not yet told of.
    ending: usize,
}

impl SessionTable {
    /// How many of them still run.
    pub fn running(&self) -> usize { self.children.len() + self.independent + self.ending }

    fn child(&mut self, id: u32) -> Option<&mut ChildSession> { self.children.iter_mut().find(|c| c.line.session == id) }

    fn lines(&self) -> Vec<SessionLine> { self.children.iter().map(|c| c.line).collect() }
}

/// Session `id`, or, while the sessions it leads to are bonded, the last of
/// them: whom the user gets for choosing it.
fn bonded(lines: &[SessionLine], id: u32) -> u32 {
    let mut at = id;
    // A session has one parent, but the table is other processes' too: no
    // more steps than lines.
    for _ in lines {
        match lines.iter().find(|l| l.parent_session == at && l.bond) { Some(l) => at = l.session, None => break }
    }
    at
}

/// Session `id` and all that descend from it.
fn family(lines: &[SessionLine], id: u32) -> Vec<u32> {
    let mut all = vec![id];
    let mut at = 0;
    while let Some(&parent) = all.get(at) {
        for l in lines.iter().filter(|l| l.parent_session == parent) {
            if !all.contains(&l.session) { all.push(l.session); }
        }
        at += 1;
    }
    all
}

/// Whether `active`, the active window, is one of the sessions `ours`: it
/// may be one that is not among the `listed` ones, but another window of
/// its program is.
fn in_front(ours: &[u32], listed: &[(u32, u32)], active: u32) -> bool {
    let program = handle_slot(active);
    listed.iter().any(|(session, hwnd)| ours.contains(session) && (*hwnd == active || program.is_some() && handle_slot(*hwnd) == program))
}

/// A detached process is in no session, and has none (`EXEC_BACKGROUND`).
pub fn started_detached() -> bool { std::env::var_os(super::signals::DETACHED_ENV).is_some() }

impl SharedState {
    /// Whether this process is detached: it has no session, and so no
    /// screen, keyboard or mouse.
    pub fn is_detached(&self) -> bool { self.detached.load(std::sync::atomic::Ordering::Relaxed) }

    /// The number of this process's session.
    pub fn session_id(&self) -> u32 {
        inherit::parse_process_id(std::env::var_os(SESSION_ID_ENV).as_deref()).unwrap_or_else(|| self.process_id())
    }

    /// Run `f` on the table of related sessions as it is now, other
    /// processes' lines and this one's; `None` when it cannot be read.
    fn with_session_table<R>(&self, f: impl FnOnce(&super::session_threads::SessionTables<'_>, Vec<SessionLine>) -> R) -> Option<R> {
        let slots = self.thread_slots.lock_or_recover();
        let t = slots.session()?.tables().ok()?;
        let read = t.read(SESSION_TABLE, MAX_SESSION_TABLE).inspect_err(|e| debug!("the table of sessions cannot be read: {e}")).ok()?;
        let me = t.me();
        let mut lines = read.map(|b| parse_session_table(&b)).unwrap_or_default();
        lines.retain(|l| l.parent != me && t.is_alive(l.child));
        lines.extend(self.sessions.lock_or_recover().lines());
        Some(f(&t, lines))
    }

    /// The related sessions of the login session (of this process alone
    /// when the table cannot be read).
    pub(crate) fn session_lines(&self) -> Vec<SessionLine> {
        self.with_session_table(|_, lines| lines).unwrap_or_else(|| self.sessions.lock_or_recover().lines())
    }

    /// Whether `id` is a session a program started, or that of one that
    /// started some.
    pub(super) fn is_related_session(&self, id: u32) -> bool {
        self.session_lines().iter().any(|l| l.session == id || l.parent_session == id)
    }

    /// Tell the login session what changed in this process's children.
    fn publish_sessions(&self) {
        // A table that cannot be read is left as it is, as it is others' too.
        let _ = self.with_session_table(|t, mut lines| {
            let over = lines.len().saturating_sub(MAX_SESSION_LINES);
            lines.drain(..over);
            if let Err(e) = t.write(SESSION_TABLE, &format_session_table(&lines)) { warn!("the table of sessions cannot be written: {e}"); }
        });
    }

    /// Run `f` on the login session's desktop, when there is one: over this
    /// process's own link, or, for a text program that has none, one for
    /// the occasion.
    fn on_desktop<R>(&self, f: impl FnOnce(&DesktopLink) -> R) -> Option<R> {
        if let Some(link) = self.desktop_link.get() { return Some(f(link)); }
        if !crate::desktop::client::server_wanted() { return None; }
        let dir = self.npipes.lock_or_recover().services_dir()?;
        let link = DesktopLink::handshake(crate::desktop::transport::Conn::connect(&dir).ok()?).ok()?;
        if inherit::guest_read_only() { link.confine(); }
        Some(f(&link))
    }

    /// The Window List: each visible entry's session and window.
    fn listed_windows(&self) -> Vec<(u32, u32)> {
        let session = self.on_desktop(|link| match link.call(SERVER_ADDRESS, WinCall::SwitchList) {
            Some(WinReply::Switches(entries)) => entries.into_iter().filter(|e| e.visibility & SWL_VISIBLE != 0).map(|e| (e.session, e.hwnd)).collect(),
            _ => Vec::new(),
        });
        session.unwrap_or_else(|| self.window_mgr.lock_or_recover().switch_list.list()
            .filter(|(_, c)| c.visibility & SWL_VISIBLE != 0).map(|(_, c)| (c.session, c.hwnd)).collect())
    }

    fn window_of_session(&self, id: u32) -> Option<u32> {
        self.listed_windows().into_iter().find(|&(session, hwnd)| session == id && hwnd != 0).map(|(_, hwnd)| hwnd)
    }

    /// Whether this process may put a session in front: its own session or
    /// one that descends from it is there now, or nobody's.
    fn holds_front(&self, lines: &[SessionLine]) -> bool {
        // A program without a desktop link runs in another's window, or in none.
        if self.desktop_link.get().is_none() { return true; }
        let (active, has_windows, background) = {
            let wm = self.window_mgr.lock_or_recover();
            if wm.focused_hwnd() != 0 { return true; }
            (wm.session_active, !wm.frame_to_client.is_empty(), wm.start_options.as_ref().is_some_and(|s| s.options & SAF_BACKGROUND != 0))
        };
        if active == 0 || !has_windows && !background { return true; }
        in_front(&family(lines, self.session_id()), &self.listed_windows(), active)
    }

    /// Put session `id`'s window in front; false when it has none listed.
    fn bring_session_forward(&self, id: u32) -> bool {
        let Some(hwnd) = self.window_of_session(id) else { return false };
        if self.desktop_link.get().is_some() { return super::pm_switch::host_switch_to(self, hwnd); }
        self.on_desktop(|link| super::pm_switch::show_and_activate(link, hwnd)).unwrap_or(false)
    }

    /// The window the user gets for choosing `hwnd` of session `id` in the
    /// Window List: the session's it is bonded to, if any. `None`: it is
    /// not to be chosen.
    pub(crate) fn window_for_user(&self, id: u32, hwnd: u32) -> Option<u32> {
        let lines = self.session_lines();
        if lines.iter().any(|l| l.session == id && !l.selectable) { return None; }
        let gets = bonded(&lines, id);
        if gets == id { return Some(hwnd); }
        self.window_of_session(gets).or(Some(hwnd))
    }

    /// The sessions the user may not choose, which the Window List leaves out.
    pub(crate) fn sessions_not_listed(&self) -> Vec<u32> {
        self.session_lines().iter().filter(|l| !l.selectable).map(|l| l.session).collect()
    }

    /// Whether child session `id` is this process's; else the error.
    fn own_session_child(&self, id: u32) -> Result<(), u32> {
        if self.sessions.lock_or_recover().child(id).is_some() { return Ok(()); }
        // Another process's session, or one that is nobody's child. A
        // package's process hears only of its own package's (ADR-0169).
        let other = if super::inherit::guest_read_only() { self.reachable_process(id).is_some() } else { self.session_lines().iter().any(|l| l.session == id)
            || self.with_session_table(|t, _| t.live_processes().is_ok_and(|live| live.contains(&id))).unwrap_or(false) };
        Err(if other { ERROR_SMG_PROCESS_NOT_PARENT } else { ERROR_SMG_INVALID_SESSION_ID })
    }
}

impl super::Loader {
    /// `DosStartSession(psd, pidSession, ppid)`.
    pub(crate) fn dos_start_session(&self, psd: GuestPtr, pid_session: GuestPtr, ppid: GuestPtr) -> u32 {
        if self.shared.is_detached() { return ERROR_SMG_INVALID_CALL; }
        if psd.is_null() { return ERROR_INVALID_PARAMETER; }
        let start = match self.read_start_data(psd) { Ok(start) => start, Err(code) => return code };
        // Written for a related session only.
        if start.related && (pid_session.is_null() || ppid.is_null() || !self.place_ok_at(pid_session, 4) || !self.place_ok_at(ppid, 4)) { return ERROR_INVALID_PARAMETER; }
        if !start.object.is_null() && start.object_len > 0 && !self.room_ok_at(start.object, start.object_len) { return ERROR_INVALID_PARAMETER; }
        match self.start_session(start) {
            Ok((session, code)) => {
                if let Some(id) = session {
                    self.write_out_at::<u32>(pid_session, id);
                    self.write_out_at::<u32>(ppid, id);
                }
                code
            }
            Err(code) => code,
        }
    }

    /// The `STARTDATA` at `psd`, or the error of its first wrong member.
    fn read_start_data(&self, psd: GuestPtr) -> Result<Start, u32> {
        let at = if self.is_we() { &WIDE } else { &NARROW };
        let length = self.read_at::<u16>(psd).ok_or(ERROR_INVALID_PARAMETER)?;
        if !at.lengths.contains(&length) { return Err(ERROR_SMG_INVALID_DATA_LENGTH); }
        let mut data = [0u8; MAX_STARTDATA];
        let given = self.read_bytes_at(psd, usize::from(length)).ok_or(ERROR_INVALID_PARAMETER)?;
        data[..given.len()].copy_from_slice(&given);
        let word = |o: usize| u16::from_le_bytes([data[o], data[o + 1]]);
        let long = |o: usize| u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
        let pointer = |o: usize| if self.is_we() { GuestPtr::wide(u64::from(long(o)) | u64::from(long(o + 4)) << 32) } else { GuestPtr::narrow(long(o)) };
        // A string; an empty one counts as none.
        let text = |o: usize, max: usize| {
            let p = pointer(o);
            if p.is_null() { return Ok(None); }
            self.cstr_at(p, max).map(|s| Some(s).filter(|s| !s.is_empty())).ok_or(ERROR_INVALID_PARAMETER)
        };
        if word(RELATED) > SSF_RELATED_CHILD { return Err(ERROR_SMG_INVALID_RELATED_OPT); }
        if word(FG_BG) > SSF_FGBG_BACK { return Err(ERROR_SMG_INVALID_START_MODE); }
        // Tracing is for `DosDebug`, which debugs nothing yet.
        if word(TRACE) != 0 { return Err(ERROR_SMG_INVALID_TRACE_OPTION); }
        if word(at.inherit) > SSF_INHERTOPT_PARENT { return Err(ERROR_SMG_INVALID_INHERIT_OPT); }
        if word(at.kind) > SSF_TYPE_PM { return Err(ERROR_SMG_INVALID_PROGRAM_TYPE); }
        if word(at.control) & !SSF_CONTROL_ALL != 0 { return Err(ERROR_SMG_INVALID_PGM_CONTROL); }
        if word(at.reserved) != 0 { return Err(ERROR_INVALID_PARAMETER); }
        let related = word(RELATED) == SSF_RELATED_CHILD;
        let (name, inputs) = (text(at.name, MAX_COMMAND)?, text(at.inputs, MAX_COMMAND)?);
        if name.as_ref().map_or(0, Vec::len) + inputs.as_ref().map_or(0, Vec::len) > MAX_COMMAND { return Err(ERROR_INVALID_PARAMETER); }
        let environment = pointer(at.environment);
        let environment = if environment.is_null() { None } else {
            let strings = match self.low_of(environment) {
                Some(low) => self.whole_env_block(low),
                None => match environment { GuestPtr::Wide(va) => self.we_read_strings(va, false).map(|b| inherit::split_env(&b)), GuestPtr::Narrow(_) => None },
            };
            Some(strings.ok_or(ERROR_BAD_ENVIRONMENT)?)
        };
        Ok(Start {
            related, background: word(FG_BG) == SSF_FGBG_BACK,
            title: text(at.title, MAX_TITLE)?, name, inputs,
            queue: if related { text(at.queue, MAX_FILE_NAME)? } else { None },
            environment, inherits: word(at.inherit) == SSF_INHERTOPT_PARENT,
            icon: text(at.icon, super::pm_records::MAX_START_ICON)?, program: long(at.program), control: word(at.control),
            place: [0, 2, 4, 6].map(|o| word(at.place + o)),
            object: pointer(at.object), object_len: long(at.object_len),
        })
    }

    /// Start it: the number of a related session, and `NO_ERROR` or the
    /// warning that it did not get in front.
    fn start_session(&self, start: Start) -> Result<(Option<u32>, u32), u32> {
        let lines = self.shared.session_lines();
        let queue = match (&start.queue, start.related) {
            (Some(name), true) => Some(self.termination_queue(name)?),
            _ => None,
        };
        // One process of a session has its children (Control Program Reference).
        let own = self.shared.sessions.lock_or_recover().lines();
        if start.related && lines.iter().any(|l| l.parent_session == self.shared.session_id() && !own.contains(l)) { return Err(ERROR_SMG_PROCESS_NOT_PARENT); }
        // Which program: the one named, the one of the program object, the shell.
        let object = if start.name.is_none() && start.program != 0 {
            Some(self.workplace().program_fields(start.program).filter(|f| !f.exe.is_empty()).ok_or(ERROR_FILE_NOT_FOUND)?)
        } else { None };
        let name = start.name.clone().or_else(|| object.as_ref().map(|o| o.exe.clone())).unwrap_or_else(|| SHELL.to_vec());
        let inputs = start.inputs.clone().or_else(|| object.as_ref().map(|o| o.params.clone())).unwrap_or_default();
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let shown = super::codepage::cp_decode(&name, cp);
        let failed = |code: u32| { self.report_failing_name_at(start.object, start.object_len, &shown); code };
        let program = self.program_to_run(&shown).map_err(failed)?;
        let title = start.title.clone().or_else(|| object.as_ref().map(|o| o.title.clone()).filter(|t| !t.is_empty()));
        let background = start.background || !self.shared.holds_front(&lines);

        let mut new = NewChild::admit(&self.shared).map_err(|e| match e {
            NotStarted::NoWarpine(_) => ERROR_FILE_NOT_FOUND,
            NotStarted::Limit(_) => ERROR_NO_PROC_SLOTS,
        })?;
        let id = new.pid;
        new.takes_files = program.takes_files();
        program.command_arg(&mut new.cmd);
        new.begin_session();
        let environment = match &start.environment {
            Some(strings) => strings.clone(),
            None if start.inherits => self.shared.locale().for_new_program(self.own_environment()),
            None => self.shared.initial_environment(),
        };
        let mut block = inherit::join_env(&environment);
        block.pop(); // the strings with their NULs; the reader adds the end
        new.cmd.env(inherit::ENV_ENV, inherit::escape(&block)).env(inherit::ARG0_ENV, inherit::escape(&name))
            .env(inherit::ARGS_ENV, inherit::escape(&inputs));
        // A text program's window has the program's name when it is given no title.
        let window = title.as_ref().map_or_else(|| shown.rsplit(['\\', '/', ':']).next().unwrap_or(&shown).to_string(), |t| super::codepage::cp_decode(t, cp));
        new.cmd.env(crate::gui::vio_window::SESSION_TITLE_ENV, window);
        new.cmd.env(START_ENV, self.start_options(&start, title, background).encode());
        // Kept open until it has started.
        let handles = if start.inherits {
            let cwd = inherit::cwd_strings(&self.shared.drive_mgr.lock_or_recover(), None);
            new.cmd.env(inherit::CWD_ENV, inherit::escape(&cwd));
            let handles = self.session_handles(new.takes_files);
            handles.apply(&mut new.cmd);
            Some(handles)
        } else { None };

        debug!("  DosStartSession: {shown} as session {id}, related: {}, background: {background}", start.related);
        let spawned = if start.related { self.start_child_session(new, queue) } else { self.start_independent_session(new) };
        drop(handles);
        spawned.map_err(failed)?;
        Ok((start.related.then_some(id), if background && !start.background { ERROR_SMG_START_IN_BACKGROUND } else { NO_ERROR }))
    }

    /// What the program's first window takes.
    fn start_options(&self, start: &Start, title: Option<Vec<u8>>, background: bool) -> StartOptions {
        let mut options = if background { SAF_BACKGROUND } else { 0 };
        for (control, option) in [(SSF_CONTROL_MAXIMIZE, SAF_MAXIMIZED), (SSF_CONTROL_MINIMIZE, SAF_MINIMIZED),
                                  (SSF_CONTROL_INVISIBLE, START_INVISIBLE), (SSF_CONTROL_NOAUTOCLOSE, START_KEEP_WINDOW)] {
            if start.control & control != 0 { options |= option; }
        }
        let [x, y, cx, cy] = start.place.map(i64::from);
        let swp = (start.control & SSF_CONTROL_SETPOS != 0).then(|| bounded_swp(SWP_SIZE | SWP_MOVE, x, y, cx, cy));
        StartOptions { options, swp, title, icon: start.icon.clone().map(|i| self.qualified_icon(i)) }
    }

    /// This process's handle of the queue `name`, which it must have made.
    fn termination_queue(&self, name: &[u8]) -> Result<u32, u32> {
        let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
        let name = super::codepage::cp_decode(name, cp);
        if let Some(hq) = self.shared.queue_mgr.lock_or_recover().find_by_name(&name) { return Ok(hq); }
        Err(if self.find_remote_queue(&name.to_ascii_uppercase()).is_some() { ERROR_QUE_PROC_NOT_OWNED } else { ERROR_QUE_NAME_NOT_EXIST })
    }

    /// Spawn an independent session's program; a thread reaps it.
    fn start_independent_session(&self, mut new: NewChild) -> Result<(), u32> {
        let shared = Arc::clone(&self.shared);
        let started = watcher(move |mut child: Child| {
            let host = child.id();
            if let Ok(status) = child.wait() { let _ = shared.child_exit_code(host, status); }
            let mut sessions = shared.sessions.lock_or_recover();
            sessions.independent = sessions.independent.saturating_sub(1);
        })?;
        let child = new.spawn().map_err(|e| start_failed(&e))?;
        self.shared.sessions.lock_or_recover().independent += 1;
        let _ = started.send(child);
        Ok(())
    }

    /// Spawn a related session's program, which ends when this process does.
    fn start_child_session(&self, mut new: NewChild, queue: Option<u32>) -> Result<(), u32> {
        let id = new.pid;
        let loader = super::Loader { vm: Arc::clone(&self.vm), shared: Arc::clone(&self.shared) };
        let started = watcher(move |child: Child| loader.watch_child_session(child, id))?;
        let mut block = 0;
        let rc = self.alloc_mem_with(ENDED_BYTES, PAG_COMMIT | PAG_READ | PAG_WRITE, |addr| { block = addr; true });
        if rc != NO_ERROR { return Err(rc); }
        let end = request_signal(HostRequest::KillTree).unwrap_or(libc::SIGTERM);
        let child = new.spawn_following(end).map_err(|e| { self.dos_free_mem(block); start_failed(&e) })?;
        let parent = self.shared.thread_slots.lock_or_recover().session().and_then(|s| s.tables().ok()).map(|t| t.me())
            .unwrap_or_else(|| identity(std::process::id()));
        let line = SessionLine {
            parent, parent_session: self.shared.session_id(), child: identity(child.id()), session: id, selectable: true, bond: false,
        };
        {
            let mut sessions = self.shared.sessions.lock_or_recover();
            sessions.children.push(ChildSession { line, process: ProcessHandle::open(child.id()).map(Arc::new), block, selected: false });
            if queue.is_some() { sessions.queue = queue; }
        }
        self.shared.publish_sessions();
        let _ = started.send(child);
        Ok(())
    }

    /// Child session `id`'s thread: until its program ends.
    fn watch_child_session(&self, mut child: Child, id: u32) {
        let host = child.id();
        let mut step = 0u32;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break self.shared.child_exit_code(host, status),
                Ok(None) => {}
                Err(e) => { warn!("session {id} cannot be waited for: {e}"); break None; }
            }
            step = step.wrapping_add(1);
            if step.is_multiple_of(SELECT_STEPS) { self.shared.select_when_shown(id); }
            std::thread::sleep(WATCH_STEP);
        };
        self.child_session_ended(id, code.unwrap_or(KILLED_RC));
    }

    /// Child session `id` ended with `code`: the queue hears of it, and
    /// this process's session comes to the front if the child was there.
    fn child_session_ended(&self, id: u32, code: u32) {
        let (block, queue) = {
            let mut sessions = self.shared.sessions.lock_or_recover();
            let Some(at) = sessions.children.iter().position(|c| c.line.session == id) else { return };
            let child = sessions.children.remove(at);
            sessions.ending += 1;
            // Once the last has ended, the next start names its queue again.
            let queue = if sessions.children.is_empty() { sessions.queue.take() } else { sessions.queue };
            (child.block, queue)
        };
        self.shared.publish_sessions();
        debug!("  session {id} ended: {code}");
        let mut ended = (id as u16).to_le_bytes().to_vec();
        ended.extend_from_slice(&(code as u16).to_le_bytes());
        let told = queue.is_some_and(|hq| self.guest_write_bytes(block, &ended).is_some()
            && self.write_queue(hq, REQUEST_ENDED, ENDED_BYTES, u64::from(block), 0) == NO_ERROR);
        if !told { self.dos_free_mem(block); }
        self.shared.sessions.lock_or_recover().ending -= 1;
        self.shared.follow_child_session();
    }

    /// `DosSelectSession(idSession)`: a child session, or with 0 its own.
    pub fn dos_select_session(&self, id: u32) -> u32 {
        if self.shared.is_detached() { return ERROR_SMG_INVALID_CALL; }
        self.shared.select_session(id)
    }

    /// `DosSetSession(idSession, psd)`: whether the user may choose child
    /// session `id`, and gets it for choosing this one.
    pub(crate) fn dos_set_session(&self, id: u32, psd: GuestPtr) -> u32 {
        if self.shared.is_detached() { return ERROR_SMG_INVALID_CALL; }
        match self.set_session(id, psd) { Ok(()) => NO_ERROR, Err(code) => code }
    }

    fn set_session(&self, id: u32, psd: GuestPtr) -> Result<(), u32> {
        if psd.is_null() { return Err(ERROR_INVALID_PARAMETER); }
        let length = self.read_at::<u16>(psd).ok_or(ERROR_INVALID_PARAMETER)?;
        // `Length` alone, with SelectInd, with BondInd too.
        if !matches!(length, 2 | 4 | 6) { return Err(ERROR_SMG_INVALID_DATA_LENGTH); }
        let member = |at: u16| if length <= at { Ok(SET_SESSION_UNCHANGED) } else {
            psd.checked_add(u64::from(at)).and_then(|p| self.read_at::<u16>(p)).ok_or(ERROR_INVALID_PARAMETER)
        };
        let (select, bond) = (member(2)?, member(4)?);
        if select > SET_SESSION_NO { return Err(ERROR_SMG_INVALID_SELECT_OPT); }
        if bond > SET_SESSION_NO { return Err(ERROR_SMG_INVALID_BOND_OPTION); }
        self.shared.own_session_child(id)?;
        {
            let mut sessions = self.shared.sessions.lock_or_recover();
            // It may have ended meanwhile.
            if sessions.child(id).is_none() { return Err(ERROR_SMG_INVALID_SESSION_ID); }
            // One child is bonded at a time.
            if bond == SET_SESSION_YES { for c in &mut sessions.children { c.line.bond = false; } }
            if let Some(child) = sessions.child(id) {
                if select != SET_SESSION_UNCHANGED { child.line.selectable = select == SET_SESSION_YES; }
                if bond != SET_SESSION_UNCHANGED { child.line.bond = bond == SET_SESSION_YES; }
            }
        }
        self.shared.publish_sessions();
        Ok(())
    }

    /// `DosStopSession(scope, idSession)`: ask one child session's programs
    /// to end, or all children's. It does not wait for them.
    pub fn dos_stop_session(&self, scope: u32, id: u32) -> u32 {
        if self.shared.is_detached() { return ERROR_SMG_INVALID_CALL; }
        match scope {
            STOP_SESSION_SPECIFIED => if let Err(code) = self.shared.own_session_child(id) { return code; },
            STOP_SESSION_ALL => {}
            _ => return ERROR_SMG_INVALID_STOP_OPTION,
        }
        let stopped: Vec<_> = {
            let mut sessions = self.shared.sessions.lock_or_recover();
            sessions.children.iter_mut().filter(|c| scope == STOP_SESSION_ALL || c.line.session == id)
                .map(|c| { c.line.bond = false; c.process.clone() }).collect()
        };
        self.shared.publish_sessions();
        for process in stopped {
            // One that has ended meanwhile is as asked.
            match process { Some(p) => stop_program(p), None => warn!("  DosStopSession: this host gives no handle of a process") }
        }
        NO_ERROR
    }
}

/// Ask `program` and what it started to end, on a thread of its own, as one
/// that has just started takes a while to hear it; end it if it does not.
fn stop_program(program: Arc<ProcessHandle>) {
    let asked = Arc::clone(&program);
    let spawned = std::thread::Builder::new().name("os2-session-stop".into()).spawn(move || {
        asked.end_tree();
        if !asked.wait_exit(KILL_GRACE + KILL_GRACE_PARENT_MARGIN) { asked.send(libc::SIGKILL); }
    });
    if let Err(e) = spawned {
        warn!("  DosStopSession: no thread to wait for the program: {e}");
        program.end_tree();
    }
}

impl SharedState {
    fn select_session(&self, id: u32) -> u32 {
        let lines = self.session_lines();
        let target = if id == 0 { self.session_id() } else {
            if let Err(code) = self.own_session_child(id) { return code; }
            // The child's own bond counts, this process's do not.
            bonded(&lines, id)
        };
        if !self.holds_front(&lines) { return ERROR_SMG_NO_TARGET_WINDOW; }
        let shown = self.bring_session_forward(target);
        // One without a window yet gets in front when it has one.
        if let Some(child) = self.sessions.lock_or_recover().child(id) { child.selected = !shown; }
        if shown { NO_ERROR } else { ERROR_SMG_NO_TARGET_WINDOW }
    }

    /// Bring child session `id` forward if it was selected before it had a
    /// window and has one now, unless the front was lost meanwhile.
    fn select_when_shown(&self, id: u32) {
        if !self.sessions.lock_or_recover().child(id).is_some_and(|c| c.selected) { return; }
        if self.holds_front(&self.session_lines()) && !self.bring_session_forward(id) { return; }
        if let Some(child) = self.sessions.lock_or_recover().child(id) { child.selected = false; }
    }

    /// A child session has ended: when it was in front, this process's
    /// session is now, unless another window took its place.
    fn follow_child_session(&self) {
        // The desktop leaves nothing in front when the program there ends;
        // it takes a moment to say so.
        for _ in 0..FRONT_STEPS {
            {
                let wm = self.window_mgr.lock_or_recover();
                if wm.focused_hwnd() != 0 { return; }
                if wm.session_active == 0 && self.desktop_link.get().is_some() { break; }
            }
            if self.desktop_link.get().is_none() { return; }
            std::thread::sleep(WATCH_STEP);
        }
        if self.window_mgr.lock_or_recover().session_active == 0 { self.bring_session_forward(self.session_id()); }
    }
}

/// A thread that gets the child it is to watch once that has started: made
/// first, so that no session starts that nobody watches.
fn watcher(watch: impl FnOnce(Child) + Send + 'static) -> Result<mpsc::Sender<Child>, u32> {
    let (tx, rx) = mpsc::channel::<Child>();
    std::thread::Builder::new().name("session".into()).spawn(move || if let Ok(child) = rx.recv() { watch(child) })
        .map_err(|e| { warn!("  DosStartSession: no thread to watch it: {e}"); ERROR_NOT_ENOUGH_MEMORY })?;
    Ok(tx)
}

fn start_failed(e: &std::io::Error) -> u32 {
    warn!("  DosStartSession: spawn failed: {e}");
    super::process::start_error(e)
}

/// Process `pid`, which has not been reaped.
fn identity(pid: u32) -> Identity { Identity { pid, start: super::session_threads::proc_start_time(pid).unwrap_or(0) } }

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    fn line(parent_session: u32, session: u32, bond: bool) -> SessionLine {
        SessionLine { parent: Identity { pid: 1, start: 1 }, parent_session, child: Identity { pid: session, start: 1 }, session, selectable: true, bond }
    }

    #[test]
    fn a_bond_leads_to_the_last_and_ends_in_a_circle() {
        let lines = [line(5, 6, true), line(6, 7, true), line(5, 8, false), line(8, 9, false)];
        assert_eq!([5, 6, 7, 8, 40].map(|id| bonded(&lines, id)), [7, 7, 7, 8, 40]);
        // Other processes write the table.
        let circle = [line(5, 6, true), line(6, 5, true)];
        assert!([5, 6].contains(&bonded(&circle, 5)));
        assert_eq!(family(&circle, 5), [5, 6]);
    }

    /// Who may bring a session forward: the program in front, and the one
    /// whose descendant is there. Any other's start answers 457.
    #[test]
    fn only_the_session_in_front_or_its_forebear_changes_the_front() {
        let lines = [line(5, 6, false), line(6, 7, false), line(8, 9, false)];
        // A handle has its program above its lower 20 bits.
        let listed = [(5, 0x10_1000), (7, 0x20_1000), (9, 0x30_1000)];
        let front = |id, active| in_front(&family(&lines, id), &listed, active);
        assert_eq!([5, 6, 7, 8, 9].map(|id| front(id, 0x20_1000)), [true, true, true, false, false]);
        assert_eq!([5, 9].map(|id| front(id, 0x30_1005)), [false, true], "a window that is not listed");
        assert!(!front(5, 0x90_1000), "a program that is not listed at all");
    }

    #[test]
    fn sessions_count_as_programs_that_were_started() {
        let loader = Loader::new_mock();
        assert!(NewChild::admit(&loader.shared).is_ok());
        loader.shared.sessions.lock_or_recover().independent = inherit::MAX_LIVE_CHILDREN;
        assert!(matches!(NewChild::admit(&loader.shared), Err(NotStarted::Limit(_))));
    }

    #[test]
    fn a_session_is_numbered_by_its_first_program() {
        let loader = Loader::new_mock();
        assert_eq!(loader.shared.session_id(), loader.shared.process_id());
    }

    #[test]
    fn a_wrong_status_is_named_before_the_session_is_looked_for() {
        let loader = Loader::new_mock();
        let at = loader.shared.mem_mgr.lock_or_recover().alloc(4096).expect("memory");
        let set = |words: [u16; 3]| {
            for (i, w) in (0u32..).zip(words) { loader.guest_write::<u16>(at + i * 2, w).expect("in memory"); }
            loader.dos_set_session(77, GuestPtr::narrow(at))
        };
        assert_eq!(set([3, 0, 0]), ERROR_SMG_INVALID_DATA_LENGTH);
        assert_eq!(set([6, 3, 0]), ERROR_SMG_INVALID_SELECT_OPT);
        assert_eq!(set([6, 0, 3]), ERROR_SMG_INVALID_BOND_OPTION);
        assert_eq!(set([2, 3, 3]), ERROR_SMG_INVALID_SESSION_ID, "what is behind the length is not looked at");
        assert_eq!(loader.dos_set_session(77, GuestPtr::narrow(0)), ERROR_INVALID_PARAMETER);
        assert_eq!(loader.dos_stop_session(2, 0), ERROR_SMG_INVALID_STOP_OPTION);
        assert_eq!(loader.dos_stop_session(STOP_SESSION_SPECIFIED, 77), ERROR_SMG_INVALID_SESSION_ID);
        assert_eq!(loader.dos_stop_session(STOP_SESSION_ALL, 77), NO_ERROR, "no child: nothing to do");
    }
}
