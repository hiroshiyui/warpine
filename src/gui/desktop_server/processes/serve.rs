// SPDX-License-Identifier: GPL-3.0-or-later

//! The server's part of the process manager (ADR-0231): its input, the list
//! from the process keeper each second while it is open, what the programs
//! say of their own queues, and ending what the user chose.

use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

use log::warn;

use super::{is_key, Manager, Outcome, State};
use crate::desktop::model::item_damage;
use crate::desktop::proto::{Input, ServerMsg};
use crate::gui::desktop_server::overlays::{Picture, PROCESSES_ID};
use crate::gui::desktop_server::{Client, Incoming, Server, INPUT_STALL};
use crate::gui::message::GuiWake;
use crate::gui::sdl_renderer::compositor::Placed;
use crate::keeper::client::Keeper;
use crate::keeper::proto::{How, Row};
use crate::loader::session_threads::Identity;
use crate::texts::{self, Text};

/// How often the list is read again.
const LOOK_AGAIN: Duration = Duration::from_secs(1);
/// How long a process that was told to end counts as ending.
const ENDING: Duration = Duration::from_secs(10);
/// How soon after an input a program may ask for the window: the user chose
/// it there. Longer than one takes that answers at all.
const CHOSEN_WITHIN: Duration = INPUT_STALL;

const NO_KEEPER: Text = texts::PROCESSES_NO_KEEPER;

/// What the server keeps for it.
pub struct Processes {
    pub manager: Manager,
    /// With its number: what an earlier one said still comes after it.
    keeper: Option<(u32, Keeper)>,
    keepers: u32,
    /// A thread asks for another one.
    starting: bool,
    /// The list was asked for and has not come, and when it is asked for next.
    asked: bool,
    due: Instant,
    ending: HashMap<Identity, Instant>,
    /// The program that got the user's last press or key, and when.
    given: Option<(u32, Instant)>,
    pictures: Vec<Picture>,
    last_id: u32,
}

impl Default for Processes {
    fn default() -> Processes {
        Processes { manager: Manager::default(), keeper: None, keepers: 0, starting: false, asked: false, due: Instant::now(), ending: HashMap::new(), given: None, pictures: Vec::new(), last_id: 0 }
    }
}

impl Processes {
    /// When something is to be done for it.
    pub fn deadline(&self) -> Option<Instant> { (self.manager.window().is_some() && !self.asked && self.keeper.is_some()).then_some(self.due) }

    /// The user's press or key goes to program `slot`.
    pub fn given_to(&mut self, slot: u32) { self.given = Some((slot, Instant::now())); }

    /// Whether the user may just have told program `slot` to show the
    /// window. Only the user opens it: the program is no package's
    /// (`confined`), the active one, and was given a press or key just now.
    fn chosen_in(&self, slot: u32, confined: bool, active: bool, now: Instant) -> bool {
        !confined && active && self.given.is_some_and(|(s, at)| s == slot && now.saturating_duration_since(at) <= CHOSEN_WITHIN)
    }

    pub fn placed(&self) -> impl Iterator<Item = Placed<'_>> { self.pictures.iter().map(Picture::placed) }
}

/// Whether `client` answers, by its input and what it said of its queues.
fn answers(client: &Client) -> bool {
    !client.unresponsive && client.unread < INPUT_STALL && client.unread_asked.is_none_or(|at| at.elapsed() < INPUT_STALL)
}

impl Server {
    /// Take `input` for the process manager, which gets it before any
    /// program: false if it is not its.
    pub fn manage(&mut self, input: &Input) -> bool {
        if let Input::Key { down: true, scancode, mods, repeat, .. } = *input && is_key(scancode, mods) {
            self.processes.manager.took_key(scancode);
            // The two keys with it are no change of the input method, if a
            // program gets them.
            if !self.processes.manager.has_chord() { self.typing.chord_used(); }
            if !repeat { self.show_processes(); }
            return true;
        }
        let was_active = self.processes.manager.is_active();
        let outcome = self.processes.manager.input(input);
        if !was_active && self.processes.manager.is_active() { self.typing.focus_lost(); }
        if outcome == Outcome::Passed { return false; }
        // It has the arrow for a pointer.
        if let Input::Motion { x, y, .. } = *input && self.processes.manager.has_pointer(x, y) && let Some(shape) = self.owners.left() {
            self.pointer.apply(shape);
        }
        match outcome {
            Outcome::Ask(who) => self.ask_to_end(who),
            Outcome::AskToEnd(who) => self.end_process(who, How::Asked),
            Outcome::End(all) => for who in all { self.end_process(who, How::Forced); },
            Outcome::Taken | Outcome::Passed => {}
        }
        true
    }

    /// Open the process manager, or give it the keyboard.
    pub fn show_processes(&mut self) {
        if self.quitting.is_some() { return; }
        let (w, h) = self.comp.size();
        if self.processes.manager.show((w as i32, h as i32)) {
            self.processes.due = Instant::now();
            // What was so when it was last open.
            for c in self.clients.values_mut() { c.unread = Duration::ZERO; }
        }
        self.typing.focus_lost();
        if self.processes.keeper.is_none() && !self.processes.starting {
            // The one there was ended: only the session's package starter
            // has another now, and may take its time.
            let (dir, tx, wake) = (self.dir.clone(), self.tx.clone(), self.wake.clone());
            let ask = move || { if tx.send(Incoming::Keeper(Keeper::start(&dir, true))).is_ok() { wake.wake(); } };
            self.processes.starting = std::thread::Builder::new().name("keeper-start".into()).spawn(ask).is_ok();
        }
    }

    /// Program `slot` says that the user chose the process manager in one
    /// of its system menus.
    pub fn processes_chosen(&mut self, slot: u32) {
        if self.processes.chosen_in(slot, self.is_confined(slot), self.is_active(slot), Instant::now()) { self.show_processes(); }
    }

    /// Hear `keeper` from now on.
    pub fn set_keeper(&mut self, keeper: Option<Keeper>) {
        let p = &mut self.processes;
        p.starting = false;
        p.keepers = p.keepers.wrapping_add(1);
        p.asked = false;
        p.keeper = keeper.filter(|k| hear(k.clone(), p.keepers, self.tx.clone(), self.wake.clone())).map(|k| (p.keepers, k));
        p.due = Instant::now();
        let there = p.keeper.is_some();
        if let Some(w) = p.manager.window_mut().filter(|_| !there) { (w.note, p.manager.dirty) = (Some(NO_KEEPER), true); }
    }

    /// The keeper numbered `n` listed the processes, or has ended.
    pub fn processes_heard(&mut self, n: u32, rows: Option<Vec<Row>>) {
        if self.processes.keeper.as_ref().is_none_or(|(m, _)| *m != n) { return; }
        self.processes.asked = false;
        let Some(rows) = rows else {
            warn!("[desktop] the process keeper has ended");
            self.processes.keeper = None;
            self.processes.manager.dirty = true;
            if let Some(w) = self.processes.manager.window_mut() { w.set_rows(Vec::new(), None, |_| State::Running); w.note = Some(NO_KEEPER); }
            return;
        };
        self.processes.ending.retain(|who, at| at.elapsed() < ENDING && rows.iter().any(|r| r.who == *who));
        let shell = crate::loader::pm_types::handle_slot(self.model.session_taskbar()).and_then(|slot| self.clients.get(&slot)?.process);
        let (clients, ending) = (&self.clients, &self.processes.ending);
        let state = |row: &Row| {
            if ending.contains_key(&row.who) { return State::Ending; }
            if clients.values().any(|c| c.process == Some(row.who) && !answers(c)) { State::NotAnswering } else { State::Running }
        };
        for row in &rows { if state(row) == State::NotAnswering { log::info!("[desktop] {} (process {}) does not answer", row.name, row.os2pid); } }
        if let Some(w) = self.processes.manager.window_mut() {
            w.set_rows(rows, shell, state);
            self.processes.manager.dirty = true;
        }
    }

    /// Ask for the list again when it is time, and each program how long it
    /// has left its messages unread.
    pub fn look_at_processes(&mut self) {
        let now = Instant::now();
        if self.processes.deadline().is_none_or(|due| now < due) { return; }
        self.processes.due = now + LOOK_AGAIN;
        // One that has ended is told by its reader.
        self.processes.asked = self.processes.keeper.as_ref().is_some_and(|(_, k)| k.ask());
        for c in self.clients.values_mut().filter(|c| c.unread_asked.is_none()) {
            c.unread_asked = Some(now);
            c.send(&ServerMsg::UnreadAsk);
        }
    }

    fn ask_to_end(&mut self, who: Identity) {
        // As its windows' Close, for a program with a desktop link.
        if let Some(c) = self.clients.values().find(|c| c.process == Some(who)) { c.send(&ServerMsg::CloseWindows); return; }
        self.end_process(who, How::Asked);
    }

    fn end_process(&mut self, who: Identity, how: How) {
        if self.processes.keeper.as_ref().is_some_and(|(_, k)| k.end(who, how)) { self.processes.ending.insert(who, Instant::now()); }
        self.processes.due = Instant::now();
    }

    /// Draw the window again if it has changed.
    pub fn draw_processes(&mut self) {
        let p = &mut self.processes;
        if !std::mem::take(&mut p.manager.dirty) { return; }
        let mut damage: Vec<_> = p.pictures.drain(..).flat_map(|p| item_damage(&p.item)).collect();
        // Never the number of a picture that was just shown.
        p.last_id = (p.last_id + 2) % (PROCESSES_ID / 2);
        if let Some(w) = p.manager.window() { p.pictures = w.pictures(PROCESSES_ID | p.last_id, &self.sys_colors); }
        damage.extend(p.pictures.iter().flat_map(|p| item_damage(&p.item)));
        self.damage_screen(damage);
    }
}

/// Hear keeper number `n` on a thread of its own until it ends.
fn hear(keeper: Keeper, n: u32, tx: Sender<Incoming>, wake: Arc<GuiWake>) -> bool {
    std::thread::Builder::new().name("process-keeper".into()).spawn(move || loop {
        let rows = keeper.hear().ok();
        let last = rows.is_none();
        if tx.send(Incoming::Processes(n, rows)).is_err() { return; }
        wake.wake();
        if last { return; }
    }).inspect_err(|e| warn!("[desktop] nothing reads the process keeper: {e}")).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program could say at any time that the user chose the window.
    #[test]
    fn a_program_opens_it_only_when_the_user_just_chose_it_there() {
        let mut p = Processes::default();
        let t = Instant::now();
        assert!(!p.chosen_in(1, false, true, t), "it was given nothing");
        p.given = Some((1, t));
        assert!(p.chosen_in(1, false, true, t + CHOSEN_WITHIN));
        assert!(!p.chosen_in(1, false, true, t + CHOSEN_WITHIN + Duration::from_millis(1)), "too long ago");
        assert!(!p.chosen_in(1, true, true, t), "a package's");
        assert!(!p.chosen_in(1, false, false, t), "not the active one");
        assert!(!p.chosen_in(2, false, true, t), "another was given the input");
    }
}
