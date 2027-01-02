// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop server's model of the session's desktop (ADR-0052): which
//! client shows which pictures, in which order, which frame is active, and
//! which client an input event goes to. Pure logic, without SDL or sockets,
//! so the rules can be tested on their own.
//!
//! - **Stacking.** Frames of all clients are stacked in one order, back to
//!   front. A client's own frames keep the order it reports (its Z-order);
//!   a frame it names as raised goes to the top of the whole desktop, one it
//!   names as lowered to the bottom, and a new frame appears on top.
//! - **Activation.** One frame of the session is active. A client reports
//!   its own active frame with every update and acknowledgement, and in a
//!   `Report` call when it changes (ADR-0108). Each report has a number;
//!   when a *newer* report names a frame, the frame becomes the session's
//!   active one, goes to the top, and the client that held activation
//!   before is told to give it up (`Deactivate`, with the number of the
//!   report that made it active). Older and repeated reports are ignored,
//!   so a client that has not yet seen its `Deactivate` cannot take
//!   activation back by repeating itself, while one that activates its
//!   frame again on purpose sends a newer report and does.
//! - **Input targets.** An open pop-up menu's client gets all input. A
//!   client holding the pointer (a pressed button, or a capture it asked
//!   for) gets the pointer; otherwise the pointer goes to the client whose
//!   picture is topmost under it. Keys go to the client of the active frame.
//! - **Confined clients** (a package's processes, ADR-0165 addendum; code
//!   review of c390ac8f). Activation is not theirs to declare: a confined
//!   client's report of an active frame counts only while it holds
//!   activation already, when the last press or key of the user went to
//!   it, or when it answers an activating call another program had the
//!   server send it (`activation_asked`), or, once, when its first report
//!   of an active frame comes within [`STARTUP_ACTIVATION`] of its `Hello`
//!   and no press or key of the user went to another client since
//!   (`connected`): a package's first window is active as it starts, as
//!   any program's is. A report that does not count is
//!   answered with `Deactivate`, so the client gives the frame up again.
//!   A confined client takes the pointer (a capture, an overlay) only while
//!   it is active or holds a button, and loses both once neither holds
//!   (`revoke_confined`). Unconfined clients keep the rules above.
//! - **Desktop frames** (ADR-0190). A frame a client names as its desktop
//!   (the Workplace Shell's, `WrpSetDesktopWindow`) stays below every
//!   other frame of the session, also while it is active; a confined
//!   client names none.

use std::collections::HashMap;

/// Most places one client's frames take in the stack (ADR-0156): the
/// frames of its updates (at most `MAX_ITEMS`) and those reports announce.
pub const MAX_CLIENT_FRAMES: usize = 1024;

use super::proto::{shadow_grown, Activation, Area, Item, Update, EFFECT_NONE, SHADOW_MENU, SHADOW_PARTS, SHADOW_WHOLE};

/// How long after its `Hello` a confined client's first report of an
/// active frame counts without the user's input (module comment).
pub const STARTUP_ACTIVATION: std::time::Duration = std::time::Duration::from_secs(5);

/// A client, by its slot.
pub type ClientId = u32;

/// One frame in the desktop stacking order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stacked {
    client: ClientId,
    frame: u32,
}

/// What a change to the model asks the server to do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Effects {
    /// Tell client `.0` that its frame `.1` is no longer active, frame `.2`
    /// is; `.3` is the number of the client's report that made `.1` active.
    pub deactivate: Option<(ClientId, u32, u32, u32)>,
    /// Desktop areas to redraw.
    pub damage: Vec<Area>,
    /// A confined client lost the pointer capture it held: the host
    /// pointer is to be let go.
    pub capture_lost: bool,
}

/// One picture as drawn, for damage tracking.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Drawn {
    client: ClientId,
    item: Item,
    /// Its frame's place in the stacking order.
    depth: usize,
}

/// The session's desktop.
#[derive(Debug, Default)]
pub struct DesktopModel {
    stack: Vec<Stacked>,
    items: HashMap<ClientId, Vec<Item>>,
    overlay: Option<(ClientId, Item)>,
    /// Whether it takes all input (`Update::overlay_takes_input`).
    overlay_takes_input: bool,
    /// The client whose overlay the user took the input from: it takes none
    /// until the client has shown itself without one.
    overlay_let_go: Option<ClientId>,
    /// The desktop's size, once the server set it: an overlay must show on
    /// it to take the session's input.
    screen: Option<(i32, i32)>,
    active: Option<(ClientId, u32)>,
    /// The client whose frame was active last, while it is connected:
    /// Ctrl+Esc goes to it when no frame is active (round nine C4).
    last_active: Option<ClientId>,
    /// Each client's newest report of its active frame.
    reported: HashMap<ClientId, Activation>,
    /// Frames a client raised in a `Report` before any update showed them
    /// (ADR-0108): they hold their place in the stack until they are drawn.
    announced: std::collections::HashSet<(ClientId, u32)>,
    /// Clients of the server before this one that have not shown their
    /// frames yet (ADR-0224): the places they hold are the record's.
    returning: std::collections::HashSet<ClientId>,
    /// Client holding the pointer: buttons held, or a capture.
    held_by: Option<ClientId>,
    buttons: u32,
    capture: Option<ClientId>,
    /// Package processes' clients: held to the rules of the module comment.
    confined: std::collections::HashSet<ClientId>,
    /// The client the user's last press or key went to (`None`: none, or
    /// the desktop under no picture).
    input_owner: Option<ClientId>,
    /// Confined clients another program asked to activate a frame, through
    /// the server, since the user's last press or key.
    asked: std::collections::HashSet<ClientId>,
    /// Clients whose first report of an active frame may still count by
    /// itself, until when (`connected`).
    starting: HashMap<ClientId, std::time::Instant>,
    /// Each client's desktop frame (`Update::desktop`, ADR-0190): below
    /// every client's other frames, whatever raises it.
    desktops: HashMap<ClientId, u32>,
    /// Each client's Task Bar frame (`Update::taskbar`, ADR-0192): above
    /// every other client's frames.
    taskbars: HashMap<ClientId, u32>,
    /// Each client's Task Bar strip (`Update::taskbar_strip`).
    strips: HashMap<ClientId, u32>,
    /// The buttons on it (`Update::taskbar_buttons`).
    buttons_on_bar: HashMap<ClientId, Vec<(u32, Area)>>,
    /// A program's system-modal message box (`MB_SYSTEMMODAL`, round six):
    /// while its frame is drawn, the session's input goes to that program
    /// only ([`Self::system_modal`]). Never a confined client's.
    system_modal: Option<(ClientId, u32, u32)>,
    /// The clients whose hold the user ended: they get none any more.
    let_go: std::collections::HashSet<ClientId>,
    /// The one of them that has not been told.
    newly_let_go: Option<ClientId>,
    /// The client that asked last for the pointer while another had it.
    wants_capture: Option<ClientId>,
}

/// Desktop extent of an item: its painted parts, moved to its place.
pub fn item_extent(it: &Item) -> Vec<Area> {
    it.parts.iter().filter(|p| !p.is_empty())
        .map(|p| Area::new(it.x.saturating_add(p.x), it.y.saturating_add(p.y), p.w, p.h))
        .collect()
}

/// What a change of item `it` damages: its extent and, when it casts one,
/// its shadow (ADR-0195). Not for hit tests: the shadow is no part of it.
pub fn item_damage(it: &Item) -> Vec<Area> {
    let parts = item_extent(it);
    match it.shadow {
        SHADOW_WHOLE | SHADOW_MENU => parts.iter().copied().reduce(|a, b| {
            let (x0, y0) = (a.x.min(b.x), a.y.min(b.y));
            let (x1, y1) = ((a.x + a.w).max(b.x + b.w), (a.y + a.h).max(b.y + b.h));
            Area::new(x0, y0, x1 - x0, y1 - y0)
        }).map(shadow_grown).into_iter().collect(),
        SHADOW_PARTS => parts.into_iter().map(shadow_grown).collect(),
        _ => parts,
    }
}

impl DesktopModel {
    pub fn new() -> DesktopModel {
        DesktopModel::default()
    }

    /// Take the stacking (`frames`, bottom first) and the active frame from
    /// a server that died (ADR-0224): each frame holds its place until its
    /// client shows what it has now.
    pub fn restore(&mut self, frames: &[u32], active: u32) {
        use crate::loader::pm_types::handle_slot;
        for &frame in frames {
            let Some(client) = handle_slot(frame) else { continue };
            self.stack.push(Stacked { client, frame });
            self.announced.insert((client, frame));
            self.returning.insert(client);
        }
        if let Some(c) = handle_slot(active) {
            self.active = Some((c, active));
            self.last_active = Some(c);
        }
    }

    /// Whether client `c` had frames with the server before this one and
    /// has not shown them here yet.
    pub fn is_returning(&self, c: ClientId) -> bool { self.returning.contains(&c) }

    /// The pictures to draw, back to front, with their clients: each
    /// frame's items in its client's order, then the pop-up menu. A
    /// system-modal box lies over all of them, the Task Bar and other
    /// programs' menus too; only its own program's menu over it.
    pub fn draw_list(&self) -> Vec<(ClientId, &Item)> {
        let modal = self.modal_frame();
        let mut out = Vec::new();
        let of = |c: ClientId, frame: u32| self.items.get(&c).into_iter().flatten().filter(move |it| it.frame == frame).map(move |it| (c, it));
        for s in self.stack.iter().filter(|s| Some((s.client, s.frame)) != modal) { out.extend(of(s.client, s.frame)); }
        let overlay = self.overlay.iter().map(|(c, it)| (*c, it));
        let (over, under): (Vec<_>, Vec<_>) = overlay.partition(|(c, _)| modal.is_none_or(|(m, _)| *c == m));
        out.extend(under);
        if let Some((c, frame)) = modal { out.extend(of(c, frame)); }
        out.extend(over);
        out
    }

    fn drawn(&self) -> Vec<Drawn> {
        let depth: HashMap<(ClientId, u32), usize> =
            self.stack.iter().enumerate().map(|(i, s)| ((s.client, s.frame), i)).collect();
        let modal = self.modal_frame();
        let mut out: Vec<Drawn> = self.draw_list().into_iter().map(|(client, item)| {
            // The system-modal box lies over every frame.
            let d = if Some((client, item.frame)) == modal { usize::MAX } else {
                depth.get(&(client, item.frame)).copied().unwrap_or(usize::MAX)
            };
            Drawn { client, item: item.clone(), depth: d }
        }).collect();
        // The overlay's depth is "on top".
        if let (Some(last), Some(_)) = (out.last_mut(), &self.overlay) {
            last.depth = usize::MAX;
        }
        out
    }

    /// Apply client `c`'s update. `owns(frame)` tells whether a frame
    /// handle belongs to `c` (its slot prefix); items for other frames are
    /// dropped.
    pub fn update(&mut self, c: ClientId, u: &Update, owns: impl Fn(u32) -> bool) -> Effects {
        let before = self.drawn();
        let items: Vec<Item> = u.items.iter().filter(|it| owns(it.frame)).cloned().collect();
        // The client's frames, in its order (first appearance).
        let mut order: Vec<u32> = Vec::new();
        for it in &items {
            if !order.contains(&it.frame) { order.push(it.frame); }
        }
        // Frames gone; new frames on top. A frame a report announced keeps
        // the place it took then, drawn or not yet.
        for &f in &order { self.announced.remove(&(c, f)); }
        if self.returning.remove(&c) { self.announced.retain(|&(ac, _)| ac != c); }
        let announced = &self.announced;
        self.stack.retain(|s| s.client != c || order.contains(&s.frame) || announced.contains(&(c, s.frame)));
        for &f in &order {
            if !self.stack.iter().any(|s| s.client == c && s.frame == f) {
                self.stack.push(Stacked { client: c, frame: f });
            }
        }
        // Raised frames go to the top of the desktop, lowered ones to the
        // bottom; first, so that the client's order then fills the slots
        // its frames hold around them.
        for &f in u.raised.iter().filter(|&&f| owns(f)) {
            if let Some(i) = self.stack.iter().position(|s| s.client == c && s.frame == f) {
                let s = self.stack.remove(i);
                self.stack.push(s);
            }
        }
        for &f in u.lowered.iter().filter(|&&f| owns(f)) {
            if let Some(i) = self.stack.iter().position(|s| s.client == c && s.frame == f) {
                let s = self.stack.remove(i);
                self.stack.insert(0, s);
            }
        }
        // The client's frames keep its order, in the slots they hold.
        let slots: Vec<usize> = self.stack.iter().enumerate()
            .filter(|(_, s)| s.client == c && order.contains(&s.frame)).map(|(i, _)| i).collect();
        for (slot, &f) in slots.iter().zip(order.iter()) {
            self.stack[*slot] = Stacked { client: c, frame: f };
        }
        self.items.insert(c, items);
        if u.desktop != 0 && owns(u.desktop) && !self.confined.contains(&c) {
            self.desktops.insert(c, u.desktop);
        } else {
            self.desktops.remove(&c);
        }
        if u.taskbar != 0 && owns(u.taskbar) && !self.confined.contains(&c) {
            self.taskbars.insert(c, u.taskbar);
            self.strips.insert(c, u.taskbar_strip);
            self.buttons_on_bar.insert(c, u.taskbar_buttons.clone());
        } else {
            self.taskbars.remove(&c);
            self.strips.remove(&c);
            self.buttons_on_bar.remove(&c);
        }
        let mut fx = self.report_active(c, u.active, &owns);
        self.settle_desktops();
        self.settle_taskbars();
        // A menu's overlay takes all input, so one counts only while some of it
        // shows on the desktop (code review 2026-12-03: an invisible one
        // took every key typed in the session), and, from a confined
        // client, only while it may take the pointer (code review of
        // c390ac8f: a package's overlay took every input of the session).
        let shows = |o: &Item| item_extent(o).iter().any(|a| self.screen.is_none_or(|(w, h)| {
            a.x < w && a.y < h && a.x.saturating_add(a.w) > 0 && a.y.saturating_add(a.h) > 0
        }));
        // With no frame active, the client the user's last key went to
        // (Ctrl+Esc, `window_list_key_target`) may show its window list
        // too (round nine C4).
        let entitled = self.may_take_pointer(c) || (self.active.is_none() && self.input_owner == Some(c));
        let overlay = u.overlay.as_ref().filter(|o| shows(o) && entitled);
        if overlay.is_some() { self.overlay_takes_input = u.overlay_takes_input; }
        if u.overlay.is_none() && self.overlay_let_go == Some(c) { self.overlay_let_go = None; }
        self.overlay = match (self.overlay.take(), overlay) {
            // No frame's, whatever it says: one that named a frame of the
            // client was drawn in that frame's effect (review of round
            // fifty-three c).
            (_, Some(o)) if owns(o.frame) || o.frame == 0 => Some((c, Item { frame: 0, effect: EFFECT_NONE, ..o.clone() })),
            (Some((oc, _)), _) if oc == c => None,
            (other, _) => other,
        };
        fx.capture_lost |= self.revoke_pointer();
        fx.damage = changed_extents(&before, &self.drawn());
        // Damaged pels of the client's pixmaps, wherever they are shown;
        // the draw list made once per update (code review 2026-12-04: once
        // per damaged area let one client stall the server).
        if !u.damage.is_empty() {
            let shown: Vec<(u32, i32, i32)> = self.draw_list().into_iter()
                .filter(|(cl, _)| *cl == c).map(|(_, it)| (it.pixmap, it.x, it.y)).collect();
            for (pixmap, area) in &u.damage {
                for &(_, x, y) in shown.iter().filter(|(p, _, _)| p == pixmap) {
                    fx.damage.push(Area::new(x.saturating_add(area.x), y.saturating_add(area.y), area.w, area.h));
                }
            }
        }
        fx
    }

    /// Client `c` acknowledged input with `active` as its active frame.
    pub fn acknowledged(&mut self, c: ClientId, active: Activation, owns: impl Fn(u32) -> bool) -> Effects {
        let before = self.drawn();
        let mut fx = self.report_active(c, active, &owns);
        self.settle_desktops();
        self.settle_taskbars();
        fx.capture_lost |= self.revoke_pointer();
        fx.damage = changed_extents(&before, &self.drawn());
        fx
    }

    /// Client `c` reported its active frame and the frames an API call
    /// raised or lowered (`Report`, ADR-0108): in that order, before what
    /// the client does next. A raised frame no update has shown yet takes
    /// its place now, so that its first update does not put it on top.
    pub fn reported(&mut self, c: ClientId, active: Activation, raised: &[u32], lowered: &[u32],
                    owns: impl Fn(u32) -> bool) -> Effects {
        let before = self.drawn();
        for &f in raised.iter().filter(|&&f| owns(f)) {
            match self.stack.iter().position(|s| s.client == c && s.frame == f) {
                Some(i) => { let s = self.stack.remove(i); self.stack.push(s); }
                // At most MAX_CLIENT_FRAMES places per client (ADR-0156;
                // code review 2026-12-03: reports of ever new frames grew
                // the stack without end).
                None if self.stack.iter().filter(|s| s.client == c).count() < MAX_CLIENT_FRAMES => {
                    self.stack.push(Stacked { client: c, frame: f });
                    self.announced.insert((c, f));
                }
                None => {}
            }
        }
        for &f in lowered.iter().filter(|&&f| owns(f)) {
            if let Some(i) = self.stack.iter().position(|s| s.client == c && s.frame == f) {
                let s = self.stack.remove(i);
                self.stack.insert(0, s);
            }
        }
        let mut fx = self.report_active(c, active, &owns);
        self.settle_desktops();
        self.settle_taskbars();
        fx.capture_lost |= self.revoke_pointer();
        fx.damage = changed_extents(&before, &self.drawn());
        fx
    }

    /// Desktop frames to the bottom of the stack, in the order they had,
    /// the other frames above them in theirs.
    fn settle_desktops(&mut self) {
        if self.desktops.is_empty() { return; }
        let is_desktop = |s: &Stacked| self.desktops.get(&s.client) == Some(&s.frame);
        let (mut below, above): (Vec<Stacked>, Vec<Stacked>) = self.stack.iter().partition(|s| is_desktop(s));
        below.extend(above);
        self.stack = below;
    }

    /// The session's work area (ADR-0192): the screen less the strip of
    /// the Task Bar of the lowest-numbered client that has one, in desktop
    /// coordinates (top-left origin): `(x, y, width, height)`. `None`
    /// before the screen's size is known.
    pub fn work_area(&self) -> Option<(i32, i32, u32, u32)> {
        let (w, h) = self.screen?;
        let strip = self.strips.iter().filter(|(_, s)| **s & 0xFFFF != 0).min_by_key(|(c, _)| **c).map(|(_, s)| *s);
        let Some(strip) = strip else { return Some((0, 0, w as u32, h as u32)) };
        let (edge, t) = (strip >> 16, (strip & 0xFFFF) as i32);
        let (x, y, cw, ch) = match edge {
            0 => (0, t.min(h), w, (h - t).max(0)),
            1 => (0, 0, w, (h - t).max(0)),
            2 => (t.min(w), 0, (w - t).max(0), h),
            _ => (0, 0, (w - t).max(0), h),
        };
        Some((x, y, cw as u32, ch as u32))
    }

    /// The frame of the Task Bar that gives the work area (the
    /// lowest-numbered client's with a strip), or 0: where Ctrl+Esc's
    /// window list goes (ADR-0192).
    pub fn session_taskbar(&self) -> u32 {
        self.strips.iter().filter(|(_, s)| **s & 0xFFFF != 0).min_by_key(|(c, _)| **c)
            .and_then(|(c, _)| self.taskbars.get(c)).copied().unwrap_or(0)
    }

    /// Where minimized windows go to and come from (ADR-0216): the area that
    /// Task Bar is drawn in (`None` while nothing of it is), and its
    /// client's buttons on it.
    pub fn minimized_homes(&self) -> (Option<Area>, &[(u32, Area)]) {
        let bar = self.session_taskbar();
        let Some(c) = self.taskbars.iter().filter(|(_, f)| bar != 0 && **f == bar).map(|(c, _)| *c).min() else { return (None, &[]) };
        let drawn = self.items.get(&c).and_then(|items| items.iter().find(|it| it.frame == bar)).and_then(|it| item_extent(it).first().copied());
        (drawn, self.buttons_on_bar.get(&c).map_or(&[], Vec::as_slice))
    }

    /// Task Bar frames to the top of the stack, in the order they had,
    /// the other frames below them in theirs (ADR-0192).
    fn settle_taskbars(&mut self) {
        if self.taskbars.is_empty() { return; }
        let is_bar = |s: &Stacked| self.taskbars.get(&s.client) == Some(&s.frame);
        let (on_top, mut below): (Vec<Stacked>, Vec<Stacked>) = self.stack.iter().partition(|s| is_bar(s));
        below.extend(on_top);
        self.stack = below;
    }

    fn report_active(&mut self, c: ClientId, active: Activation, owns: &impl Fn(u32) -> bool) -> Effects {
        let mut fx = Effects::default();
        let active = if owns(active.frame) { active } else { Activation { frame: 0, ..active } };
        if self.reported.get(&c).is_some_and(|prev| !active.is_newer_than(prev)) {
            return fx;
        }
        let first = self.reported.insert(c, active).is_none();
        // Active with the server before this one already (ADR-0224): no
        // change, so its place in the stack stays too.
        if first && active.frame != 0 && self.active == Some((c, active.frame)) { return fx; }
        // The first report of an active frame uses up the start's grant.
        let starting = active.frame != 0 && self.starting.remove(&c)
            .is_some_and(|until| std::time::Instant::now() < until);
        if active.frame != 0 && !starting && !self.may_activate(c) {
            // Not the confined client's to take: it gives the frame up.
            let now = self.active.map_or(0, |(_, f)| f);
            fx.deactivate = Some((c, active.frame, now, active.seq));
            return fx;
        }
        if active.frame != 0 {
            self.asked.remove(&c);
            if let Some((pc, pf)) = self.active
                && pc != c {
                let seq = self.reported.get(&pc).map_or(0, |a| a.seq);
                fx.deactivate = Some((pc, pf, active.frame, seq));
            }
            self.active = Some((c, active.frame));
            self.last_active = Some(c);
            // The active window is on top: the client raised it, and a
            // report may come before its next update says so.
            self.raise_in_client_order(c, active.frame);
        } else if self.active.is_some_and(|(ac, _)| ac == c) {
            self.active = None;
        }
        fx
    }

    /// Raise client `c`'s frame `f` over every other client's, as an
    /// update naming it raised does: `c`'s frames keep their own order in
    /// the slots they then hold.
    fn raise_in_client_order(&mut self, c: ClientId, f: u32) {
        let Some(i) = self.stack.iter().position(|s| s.client == c && s.frame == f) else { return };
        let order: Vec<u32> = self.stack.iter().filter(|s| s.client == c).map(|s| s.frame).collect();
        let s = self.stack.remove(i);
        self.stack.push(s);
        let slots: Vec<usize> = self.stack.iter().enumerate().filter(|(_, s)| s.client == c).map(|(i, _)| i).collect();
        for (slot, &frame) in slots.iter().zip(order.iter()) {
            self.stack[*slot] = Stacked { client: c, frame };
        }
    }

    /// Client `c` is gone: its pictures go, and what it held.
    pub fn remove_client(&mut self, c: ClientId) -> Effects {
        let before = self.drawn();
        self.stack.retain(|s| s.client != c);
        self.desktops.remove(&c);
        self.taskbars.remove(&c);
        self.strips.remove(&c);
        self.buttons_on_bar.remove(&c);
        self.items.remove(&c);
        self.reported.remove(&c);
        self.announced.retain(|&(ac, _)| ac != c);
        if self.overlay.as_ref().is_some_and(|(oc, _)| *oc == c) { self.overlay = None; }
        if self.active.is_some_and(|(ac, _)| ac == c) { self.active = None; }
        if self.last_active == Some(c) { self.last_active = None; }
        if self.held_by == Some(c) { self.held_by = None; self.buttons = 0; }
        if self.wants_capture == Some(c) { self.wants_capture = None; }
        if self.capture == Some(c) { self.hand_capture_on(); }
        if self.newly_let_go == Some(c) { self.newly_let_go = None; }
        if self.overlay_let_go == Some(c) { self.overlay_let_go = None; }
        self.confined.remove(&c);
        self.returning.remove(&c);
        self.asked.remove(&c);
        self.starting.remove(&c);
        if self.input_owner == Some(c) { self.input_owner = None; }
        // A program gone (or crashed) holds the session's input no longer.
        if self.system_modal.is_some_and(|(m, ..)| m == c) { self.system_modal = None; }
        self.let_go.remove(&c);
        let capture_lost = self.revoke_pointer();
        Effects { deactivate: None, damage: changed_extents(&before, &self.drawn()), capture_lost }
    }

    /// `window` of client `c`'s `frame` is the system-modal window (0: none
    /// is any more). Refused (false) for a confined client: a package's
    /// process must not take the whole session's input; and for one whose
    /// hold the user ended, which could take it again at once. The window
    /// stays modal within its own program.
    pub fn set_system_modal(&mut self, c: ClientId, frame: u32, window: u32) -> bool {
        if frame != 0 {
            if self.confined.contains(&c) || self.let_go.contains(&c) { return false; }
            self.system_modal = Some((c, frame, window));
        } else if self.system_modal.is_some_and(|(m, ..)| m == c) {
            self.system_modal = None;
        }
        true
    }

    /// The client whose system-modal box holds the session's input now:
    /// only while that box's frame is drawn, so a box that went without a
    /// word (its program stalled, its frame destroyed) holds nothing.
    pub fn system_modal(&self) -> Option<ClientId> { self.modal_frame().map(|(c, _)| c) }

    /// That client and the box's frame: what the server draws over the
    /// darkened desktop.
    pub fn modal_frame(&self) -> Option<(ClientId, u32)> {
        let (c, frame, _) = self.system_modal?;
        self.items.get(&c)?.iter().any(|i| i.frame == frame).then_some((c, frame))
    }

    /// The system-modal window that holds the session's input, 0 for none.
    pub fn modal_window(&self) -> u32 {
        self.modal_frame().and(self.system_modal).map_or(0, |(_, _, window)| window)
    }

    /// The user let go of the system-modal box's hold on the session
    /// (`Ctrl+Alt+Esc`, Warpine's own escape, code review 2026-12-14: any
    /// program outside a package could hold the session's input for good);
    /// its box stays modal within its own program. Whether one was held.
    pub fn release_system_modal(&mut self) -> bool {
        let held = self.system_modal();
        self.system_modal = None;
        self.let_go.extend(held);
        self.newly_let_go = held.or(self.newly_let_go);
        held.is_some()
    }

    /// Client `c` is a process whose hold the user ended on an earlier
    /// connection.
    pub fn keep_from_holding(&mut self, c: ClientId) { self.let_go.insert(c); }

    /// The client to be told that the user ended its hold.
    pub fn take_newly_let_go(&mut self) -> Option<ClientId> { self.newly_let_go.take() }

    /// The user takes the pointer from the program that has captured it
    /// (`Ctrl+Alt+Esc`): one that hangs would keep it. Whose it was.
    pub fn release_capture(&mut self) -> Option<ClientId> {
        let held = self.capture?;
        self.hand_capture_on();
        Some(held)
    }

    /// The user takes the input back from an overlay that takes all of it
    /// (Ctrl+Alt+Esc): the client that showed it, if one did.
    pub fn release_overlay(&mut self) -> Option<ClientId> {
        let held = self.input_overlay()?;
        self.overlay_let_go = Some(held);
        Some(held)
    }

    /// The clients the user is at work in: the active one, and the one the
    /// last press or key went to.
    pub fn in_use(&self) -> impl Iterator<Item = ClientId> {
        self.active.map(|(c, _)| c).into_iter().chain(self.input_owner)
    }

    /// The capture's holder has it no more: it goes to the client that asked
    /// meanwhile, and was told that it has it, if it may still take it.
    fn hand_capture_on(&mut self) {
        self.capture = self.wants_capture.take().filter(|&c| self.may_take_pointer(c));
    }

    /// Where a pointer event at `(x, y)` goes while client `m`'s
    /// system-modal box holds the session: `m`, when its own overlay,
    /// capture or held button has the pointer, or its picture is under it;
    /// `None` (dropped) otherwise. Other clients' holds count for nothing
    /// meanwhile (code review 2026-12-14: a program holding a button or a
    /// capture as the box came up took every pointer event, the box's own
    /// clicks too).
    pub fn modal_pointer_target(&self, m: ClientId, x: i32, y: i32) -> Option<ClientId> {
        let mine = |c: Option<ClientId>| c == Some(m);
        let target = if mine(self.input_overlay()) || mine(self.capture) || mine(self.held_by) {
            Some(m)
        } else {
            self.client_at(x, y)
        };
        target.filter(|&c| c == m)
    }

    /// A pointer button `button` went up (`down` false) or down while the
    /// system-modal box held the session and the event was dropped: a
    /// release is still counted, so a button held before the box does not
    /// stay held after it (code review 2026-12-14).
    pub fn dropped_button(&mut self, button: u8, down: bool) {
        if down { return; }
        self.buttons &= !(1 << (button & 31));
        if self.buttons == 0 { self.held_by = None; }
    }

    /// Client `c` is a package's process (module comment), for good.
    pub fn confine(&mut self, c: ClientId) {
        self.confined.insert(c);
        if self.system_modal.is_some_and(|(m, ..)| m == c) { self.system_modal = None; }
        // A desktop or Task Bar it named before is no longer its (code
        // review 2026-12-12); the stack and work area follow at once.
        self.buttons_on_bar.remove(&c);
        let had = self.desktops.remove(&c).is_some() | self.taskbars.remove(&c).is_some() | self.strips.remove(&c).is_some();
        if had { self.settle_desktops(); self.settle_taskbars(); }
    }

    /// Client `c` said `Hello`: its first report of an active frame counts
    /// by itself until `until`, unless the user's press or key goes to
    /// another client first (module comment).
    pub fn connected(&mut self, c: ClientId, until: std::time::Instant) {
        self.starting.insert(c, until);
    }

    /// Another program asked confined client `c`, through the server, to
    /// activate one of its frames (`WinSetActiveWindow`, `SWP_ACTIVATE`,
    /// the switch list): its next report of an active frame counts.
    pub fn activation_asked(&mut self, c: ClientId) {
        if self.confined.contains(&c) { self.asked.insert(c); }
    }

    /// The user's key went to client `target`.
    pub fn key_routed(&mut self, target: Option<ClientId>) {
        self.user_input(target);
    }

    fn user_input(&mut self, target: Option<ClientId>) {
        self.input_owner = target;
        // The user's choice overtakes what other programs asked for, and
        // the start of any client but the one it went to.
        self.asked.clear();
        self.starting.retain(|&c, _| Some(c) == target);
    }

    /// Whether client `c` may make one of its frames the session's active
    /// one now (module comment).
    fn may_activate(&self, c: ClientId) -> bool {
        !self.confined.contains(&c)
            || self.active.is_some_and(|(ac, _)| ac == c)
            || self.input_owner == Some(c)
            || self.asked.contains(&c)
    }

    /// Whether client `c` may take the session's pointer (a capture, a
    /// warp, an overlay): it has the active frame or holds a button (code
    /// review 2026-12-08: any client took the capture, and with it every
    /// pointer event of the session).
    pub fn may_take_pointer(&self, c: ClientId) -> bool {
        self.active.is_some_and(|(ac, _)| ac == c) || self.held_by == Some(c)
    }

    /// Take the capture and the overlay from a confined client that may no
    /// longer take the pointer; whether the capture went.
    fn revoke_pointer(&mut self) -> bool {
        let lapsed = |m: &Self, c: ClientId| m.confined.contains(&c) && !m.may_take_pointer(c);
        if let Some((oc, _)) = self.overlay && lapsed(self, oc) { self.overlay = None; }
        match self.capture {
            Some(cc) if lapsed(self, cc) => { self.hand_capture_on(); true }
            _ => false,
        }
    }

    /// Take what a confined client may no longer hold (`revoke_pointer`),
    /// after input was routed: the damage, and whether the capture went.
    pub fn revoke_confined(&mut self) -> Effects {
        // (After every input event: nothing is compared for nothing.)
        let holds = self.overlay.iter().map(|(c, _)| *c).chain(self.capture).any(|c| self.confined.contains(&c));
        if !holds { return Effects::default(); }
        let before = self.drawn();
        let capture_lost = self.revoke_pointer();
        Effects { deactivate: None, damage: changed_extents(&before, &self.drawn()), capture_lost }
    }

    /// The client whose picture is topmost at desktop point `(x, y)`.
    pub fn client_at(&self, x: i32, y: i32) -> Option<ClientId> {
        self.draw_list().into_iter().rev()
            .find(|(_, it)| item_extent(it).iter().any(|a| a.contains(x, y)))
            .map(|(c, _)| c)
    }

    /// The frame whose picture is topmost at desktop point `(x, y)` (a
    /// pull-down counts as its frame's).
    pub fn frame_at(&self, x: i32, y: i32) -> Option<u32> {
        self.draw_list().into_iter().rev()
            .find(|(_, it)| item_extent(it).iter().any(|a| a.contains(x, y)))
            .map(|(_, it)| it.frame)
    }

    /// Where a pointer event at `(x, y)` goes. A press (`press` = the SDL
    /// button number) makes that client hold the pointer until every
    /// button is up again (`release`).
    pub fn route_pointer(&mut self, x: i32, y: i32, press: Option<u8>, release: Option<u8>) -> Option<ClientId> {
        let target = self.pointer_target(x, y);
        if let Some(b) = press {
            self.buttons |= 1 << (b & 31);
            if self.held_by.is_none() { self.held_by = target; }
            self.user_input(target);
        }
        if let Some(b) = release {
            self.buttons &= !(1 << (b & 31));
            if self.buttons == 0 { self.held_by = None; }
        }
        target
    }

    /// Where a pointer event at `(x, y)` would go now, without routing it:
    /// the overlay's client, the capture, the client a held button belongs
    /// to, or the one under the pointer.
    pub fn pointer_target(&self, x: i32, y: i32) -> Option<ClientId> {
        self.input_overlay()
            .or(self.capture)
            .or(self.held_by)
            .or_else(|| self.client_at(x, y))
    }

    /// Whether one client gets the pointer's input wherever the pointer is.
    pub fn pointer_taken(&self) -> bool {
        self.input_overlay().or(self.capture).or(self.held_by).is_some()
    }

    /// Whether an open menu lies over part of `area`.
    pub fn menu_over(&self, area: &Area) -> bool {
        let meets = |at: i32, len: i32, other: i32, other_len: i32|
            i64::from(at) < i64::from(other) + i64::from(other_len) && i64::from(other) < i64::from(at) + i64::from(len);
        self.input_overlay().is_some() && self.overlay.as_ref().is_some_and(|(_, it)| item_extent(it).iter()
            .any(|a| meets(a.x, a.w, area.x, area.w) && meets(a.y, a.h, area.y, area.h)))
    }

    /// Where a key or typed text goes.
    pub fn key_target(&self) -> Option<ClientId> {
        self.input_overlay().or(self.active.map(|(c, _)| c))
    }

    /// The client whose overlay takes all input. What an input method
    /// composes takes none (review of round fifty-five: a click on another
    /// program while composing went to the composing one, and was lost).
    fn input_overlay(&self) -> Option<ClientId> {
        self.overlay.as_ref().filter(|_| self.overlay_takes_input).map(|(c, _)| *c).filter(|&c| self.overlay_let_go != Some(c))
    }

    /// Where Ctrl+Esc goes: the key target, else (no frame active, as when
    /// the only window was hidden) the session's Task Bar's client, else
    /// the client that was active last, so a window list opens that can
    /// bring a hidden window back (round nine C4).
    pub fn window_list_key_target(&self) -> Option<ClientId> {
        let bar = self.session_taskbar();
        let bar_client = (bar != 0).then(|| self.taskbars.iter().find(|(_, f)| **f == bar).map(|(c, _)| *c)).flatten();
        self.key_target().or(bar_client).or(self.last_active)
    }

    /// The desktop is `w` × `h` pels.
    pub fn set_screen(&mut self, w: u32, h: u32) {
        self.screen = Some((w.min(i32::MAX as u32) as i32, h.min(i32::MAX as u32) as i32));
    }

    /// The client holding the pointer capture.
    pub fn capture(&self) -> Option<ClientId> { self.capture }

    /// The client a held button belongs to.
    pub fn held_by(&self) -> Option<ClientId> { self.held_by }

    /// The buttons held, as SDL's mouse state has them (button 1 is bit 0).
    pub fn held_buttons(&self) -> u32 { self.buttons >> 1 }

    /// Client `c` asks to keep (or let go of) the pointer: whether it had
    /// it and let go. Another client's capture stays (the PM Reference's
    /// WinSetCapture: "to prevent applications from removing the capture
    /// from other windows or threads"), and `c` gets it after that one.
    pub fn set_capture(&mut self, c: ClientId, on: bool) -> bool {
        match self.capture {
            None if on => { self.capture = Some(c); false }
            Some(holder) if holder == c && !on => { self.hand_capture_on(); true }
            Some(holder) if holder != c => {
                if on { self.wants_capture = Some(c); } else if self.wants_capture == Some(c) { self.wants_capture = None; }
                false
            }
            _ => false,
        }
    }

    /// The session's active frame.
    pub fn active(&self) -> Option<(ClientId, u32)> {
        self.active
    }

    /// Clients with pictures on the desktop.
    pub fn clients(&self) -> impl Iterator<Item = &ClientId> {
        self.items.keys()
    }

    /// The frames of all clients, top first.
    pub fn stacking(&self) -> Vec<u32> {
        self.stack.iter().rev().map(|s| s.frame).collect()
    }
}

/// Desktop areas covered by pictures that appeared, went, moved, changed or
/// changed depth between `before` and `after`.
fn changed_extents(before: &[Drawn], after: &[Drawn]) -> Vec<Area> {
    use std::collections::HashSet;
    let mut out = Vec::new();
    // A client may show hundreds of pictures, and there may be hundreds of
    // clients: no list is searched for each picture of the other.
    let (were, are): (HashSet<&Drawn>, HashSet<&Drawn>) = (before.iter().collect(), after.iter().collect());
    for d in before.iter().filter(|d| !are.contains(d)) {
        out.extend(item_damage(&d.item));
    }
    for d in after.iter().filter(|d| !were.contains(d)) {
        out.extend(item_damage(&d.item));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(frame: u32, x: i32) -> Item {
        Item { effect: 0, shadow: 0, frame, pixmap: frame, x, y: 0, parts: vec![Area::new(0, 0, 100, 100)] }
    }

    /// An update whose report of the active frame is the client's first.
    fn upd(active: u32, raised: &[u32], items: Vec<Item>) -> Update {
        upd_n(act(active, 1), raised, items)
    }

    fn upd_n(active: Activation, raised: &[u32], items: Vec<Item>) -> Update {
        Update { active, raised: raised.to_vec(), lowered: vec![], items, damage: vec![], overlay: None, overlay_takes_input: true, desktop: 0, taskbar: 0, taskbar_strip: 0, taskbar_buttons: vec![] }
    }

    fn act(frame: u32, seq: u32) -> Activation {
        Activation { frame, seq }
    }

    /// Client c owns frames with c in their high bits, as slots do.
    fn owner(c: ClientId) -> impl Fn(u32) -> bool {
        move |f| f >> 20 == c
    }

    fn order(m: &DesktopModel) -> Vec<u32> {
        m.draw_list().iter().map(|(_, it)| it.frame).collect()
    }

    const A1: u32 = 1 << 20 | 1;
    const A2: u32 = 1 << 20 | 2;
    const B1: u32 = 2 << 20 | 1;

    /// A system-modal box lies over every other frame and program's menu,
    /// also one raised later; its own program's menu lies over it. A
    /// package's process gets no such box.
    #[test]
    fn a_system_modal_box_lies_over_everything() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0), item(A2, 0)]), owner(1));
        m.update(2, &upd(B1, &[B1], vec![item(B1, 0)]), owner(2));
        assert_eq!((order(&m), m.modal_frame()), (vec![A1, A2, B1], None));
        assert!(m.set_system_modal(1, A2, A2));
        assert_eq!((order(&m), m.modal_frame()), (vec![A1, B1, A2], Some((1, A2))));
        assert_eq!(m.client_at(10, 10), Some(1), "a click goes to what is seen");
        // A menu, drawn as no frame's.
        let menu = |c: u32| Item { frame: c << 20 | 9, ..item(0, 0) };
        let shows = |m: &mut DesktopModel, c: u32, items: Vec<Item>| {
            m.update(c, &Update { overlay: Some(menu(c)), overlay_takes_input: false, ..upd(items[0].frame, &[], items) }, owner(c));
        };
        shows(&mut m, 2, vec![item(B1, 0)]);
        assert_eq!(order(&m), vec![A1, B1, 0, A2], "another program's menu lies under it");
        m.update(2, &upd(B1, &[], vec![item(B1, 0)]), owner(2));
        // A menu shows for the active program.
        m.update(1, &upd_n(act(A2, 2), &[], vec![item(A1, 0), item(A2, 0)]), owner(1));
        shows(&mut m, 1, vec![item(A1, 0), item(A2, 0)]);
        assert_eq!(order(&m).last(), Some(&0), "its own over it");
        assert!(m.set_system_modal(1, 0, 0));
        assert!(m.modal_frame().is_none());
        m.confine(2);
        assert!(!m.set_system_modal(2, B1, B1) && m.modal_frame().is_none(), "a package's");
    }

    /// The frames of a server that died take their places again whichever
    /// client comes back first, and the active one stays active (ADR-0224).
    #[test]
    fn a_restored_stack_holds_each_frames_place() {
        // As the server knows a frame's client (`handle_slot`).
        let slot = |c: ClientId| move |f: u32| f >> 20 == c + 1;
        let mut m = DesktopModel::new();
        m.confine(0);
        m.restore(&[A1, B1, A2], A2);
        assert_eq!((order(&m), m.active()), (vec![], Some((0, A2))), "nothing drawn yet");
        m.update(1, &upd_n(act(0, 40), &[], vec![item(B1, 20)]), slot(1));
        assert_eq!(m.active(), Some((0, A2)));
        // A2 went while no server ran; the package's active frame counts.
        let u = upd_n(act(A1, 7), &[], vec![item(A1, 0)]);
        m.update(0, &u, slot(0));
        assert_eq!((order(&m), m.stacking().len(), m.active()), (vec![B1, A1], 2, Some((0, A1))), "newly active: on top");
        let mut m = DesktopModel::new();
        m.restore(&[A1, B1, A2], A2);
        m.update(0, &upd(A2, &[], vec![item(A1, 0), item(A2, 0)]), slot(0));
        m.update(1, &upd_n(act(0, 1), &[], vec![item(B1, 0)]), slot(1));
        assert_eq!(order(&m), vec![A1, B1, A2]);
        // Active, but not on top: it does not jump up as its client returns.
        let mut m = DesktopModel::new();
        m.restore(&[A1, B1], A1);
        m.update(1, &upd_n(act(0, 1), &[], vec![item(B1, 0)]), slot(1));
        m.update(0, &upd(A1, &[], vec![item(A1, 0)]), slot(0));
        assert_eq!((order(&m), m.active()), (vec![A1, B1], Some((0, A1))));
        m.remove_client(0);
        assert_eq!(m.stacking(), vec![B1]);
    }

    #[test]
    fn frames_of_clients_interleave_and_raised_frames_go_on_top() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0), item(A2, 50)]), owner(1));
        m.update(2, &upd(B1, &[], vec![item(B1, 20)]), owner(2));
        assert_eq!(order(&m), vec![A1, A2, B1], "a new frame appears on top");
        m.update(1, &upd(A1, &[A1], vec![item(A2, 50), item(A1, 0)]), owner(1));
        assert_eq!(order(&m), vec![A2, B1, A1]);
        // A client reordering its frames keeps the slots they hold.
        m.update(1, &upd(A1, &[], vec![item(A1, 0), item(A2, 50)]), owner(1));
        assert_eq!(order(&m), vec![A1, B1, A2]);
        // A lowered frame goes below every other client's.
        let mut u = upd(A1, &[], vec![item(A2, 50), item(A1, 0)]);
        u.lowered = vec![A2, B1];
        m.update(1, &u, owner(1));
        assert_eq!(order(&m), vec![A2, A1, B1], "B1 is not client 1's to lower");
        m.update(1, &upd(A1, &[], vec![item(A1, 0), item(A2, 50)]), owner(1));
        // A frame that is gone leaves the stack.
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        assert_eq!(order(&m), vec![A1, B1]);
    }

    /// A client's desktop frame (ADR-0190) stays below every client's
    /// frames, also when it is activated, raised or reported raised; a
    /// confined client's, or another client's frame, is no desktop.
    /// The work area is the screen less the Task Bar's strip, and the
    /// whole screen again once the bar goes.
    #[test]
    fn the_work_area_leaves_the_taskbar_strip_free() {
        let mut m = DesktopModel::new();
        assert_eq!(m.work_area(), None, "no screen yet");
        m.set_screen(640, 480);
        assert_eq!(m.work_area(), Some((0, 0, 640, 480)));
        let mut u = upd(A1, &[], vec![item(A1, 0)]);
        u.taskbar = A1;
        u.taskbar_strip = 24; // the top edge, 24 pels
        m.update(1, &u, owner(1));
        assert_eq!(m.work_area(), Some((0, 24, 640, 456)));
        assert_eq!(m.session_taskbar(), A1, "Ctrl+Esc's window list goes to it");
        // Minimized windows go to its buttons (ADR-0216); a client without
        // a Task Bar places none.
        u.taskbar_buttons = vec![(B1, Area::new(5, 2, 9, 8))];
        m.update(1, &u, owner(1));
        let mut other = upd(B1, &[], vec![item(B1, 0)]);
        other.taskbar_buttons = vec![(B1, Area::new(50, 2, 9, 8))];
        m.update(2, &other, owner(2));
        let (bar, buttons) = m.minimized_homes();
        assert!(bar.is_some());
        assert_eq!(buttons, [(B1, Area::new(5, 2, 9, 8))]);
        m.remove_client(2);
        // One named but not drawn yet has no area to go to (found by the
        // fuzz target, whose check took it for impossible).
        let drawn = std::mem::take(&mut u.items);
        m.update(1, &u, owner(1));
        assert_eq!(m.session_taskbar(), A1);
        assert_eq!(m.minimized_homes().0, None);
        u.items = drawn;
        u.taskbar_strip = (1 << 16) | 30; // the bottom
        m.update(1, &u, owner(1));
        assert_eq!(m.work_area(), Some((0, 0, 640, 450)));
        m.remove_client(1);
        assert_eq!(m.work_area(), Some((0, 0, 640, 480)));
        assert_eq!(m.session_taskbar(), 0, "no bar, no window list there");
        assert_eq!(m.minimized_homes(), (None, &[][..]));
    }

    /// A client's Task Bar frame (ADR-0192) stays above every client's
    /// frames, also when another client raises one; a confined client
    /// names none.
    #[test]
    fn a_taskbar_frame_stays_above_every_frame() {
        let mut m = DesktopModel::new();
        let mut u = upd(A1, &[A1], vec![item(A1, 0), item(A2, 50)]);
        u.taskbar = A1;
        m.update(1, &u, owner(1));
        m.update(2, &upd(B1, &[B1], vec![item(B1, 20)]), owner(2));
        assert_eq!(order(&m).last(), Some(&A1), "on top of B1, raised after it");
        m.reported(2, act(B1, 3), &[B1], &[], owner(2));
        assert_eq!(order(&m).last(), Some(&A1), "a report raising another");
        let mut c = DesktopModel::new();
        c.confine(1);
        let mut w = upd(0, &[], vec![item(A1, 0)]);
        w.taskbar = A1;
        c.update(1, &w, owner(1));
        c.update(2, &upd(B1, &[B1], vec![item(B1, 20)]), owner(2));
        assert_eq!(order(&c).last(), Some(&B1), "a confined client's bar is no bar");
        // Confined after it named one: the bar and its strip go too.
        let mut d = DesktopModel::new();
        d.set_screen(640, 480);
        let mut v = upd(A1, &[A1], vec![item(A1, 0)]);
        v.taskbar = A1;
        v.taskbar_strip = 24;
        d.update(1, &v, owner(1));
        assert_eq!(d.work_area(), Some((0, 24, 640, 456)));
        d.confine(1);
        assert_eq!(d.work_area(), Some((0, 0, 640, 480)), "no strip once confined");
        assert_eq!(d.session_taskbar(), 0);
        assert_eq!(d.minimized_homes(), (None, &[][..]), "nor a place for windows");
    }

    #[test]
    fn a_desktop_frame_stays_below_every_frame() {
        let mut m = DesktopModel::new();
        m.update(2, &upd(B1, &[], vec![item(B1, 20)]), owner(2));
        let mut u = upd(A1, &[A1], vec![item(A1, 0), item(A2, 50)]);
        u.desktop = A1;
        m.update(1, &u, owner(1));
        assert_eq!(order(&m), vec![A1, B1, A2], "the desktop under B1 though it is client 1's active frame");
        assert_eq!(m.active(), Some((1, A1)), "it may still be active");
        u.active = act(A1, 2);
        u.raised = vec![A1];
        m.update(1, &u, owner(1));
        assert_eq!(order(&m), vec![A1, B1, A2]);
        m.reported(1, act(A1, 3), &[A1], &[], owner(1));
        assert_eq!(order(&m), vec![A1, B1, A2], "a report raising it");
        m.update(2, &upd(B1, &[B1], vec![item(B1, 20)]), owner(2));
        assert_eq!(order(&m), vec![A1, A2, B1]);
        // Another client's frame is not client 1's to name.
        let mut v = upd(B1, &[], vec![item(B1, 20)]);
        v.desktop = A2;
        m.update(2, &v, owner(2));
        assert_eq!(order(&m)[0], A1);
        // A confined client names none.
        let mut c = DesktopModel::new();
        c.confine(1);
        c.update(2, &upd(B1, &[], vec![item(B1, 20)]), owner(2));
        let mut w = upd(0, &[], vec![item(A1, 0)]);
        w.desktop = A1;
        c.update(1, &w, owner(1));
        assert_eq!(order(&c), vec![B1, A1]);
    }

    #[test]
    fn a_client_cannot_show_or_raise_another_clients_frames() {
        let mut m = DesktopModel::new();
        m.update(2, &upd(B1, &[], vec![item(B1, 0)]), owner(2));
        m.update(1, &upd(B1, &[B1], vec![item(A1, 0), item(B1, 0)]), owner(1));
        assert_eq!(m.draw_list().iter().map(|(c, it)| (*c, it.frame)).collect::<Vec<_>>(),
                   vec![(2, B1), (1, A1)]);
        assert_eq!(m.active(), Some((2, B1)), "B1 named by client 1 is no report of client 1");
    }

    #[test]
    fn activation_moves_on_a_newer_report_only() {
        let mut m = DesktopModel::new();
        assert_eq!(m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1)).deactivate, None);
        assert_eq!(m.active(), Some((1, A1)));
        let fx = m.update(2, &upd(B1, &[], vec![item(B1, 200)]), owner(2));
        assert_eq!(fx.deactivate, Some((1, A1, B1, 1)), "with the number of client 1's report");
        assert_eq!(m.key_target(), Some(2));
        // Client 1 still repeats its report before it has seen Deactivate:
        // no change.
        assert_eq!(m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1)).deactivate, None);
        assert_eq!(m.active(), Some((2, B1)));
        // Then 0; later a click activates A1 again (a newer report).
        m.acknowledged(1, act(0, 2), owner(1));
        assert_eq!(m.acknowledged(1, act(A1, 3), owner(1)).deactivate, Some((2, B1, A1, 1)));
        assert_eq!(m.key_target(), Some(1));
        // An older report, overtaken by a newer one, changes nothing.
        assert_eq!(m.acknowledged(1, act(0, 2), owner(1)).deactivate, None);
        assert_eq!(m.active(), Some((1, A1)));
        // The active client reporting no active frame leaves none.
        m.acknowledged(1, act(0, 4), owner(1));
        assert_eq!(m.active(), None);
    }

    /// ADR-0108: a client that activates the frame it last reported again,
    /// before it has seen the server's Deactivate, takes activation back
    /// with a newer report; the Deactivate it then reads names the older
    /// report, so the client can tell that it is stale.
    /// ADR-0156: reports announcing ever new frames stop at
    /// MAX_CLIENT_FRAMES places for the client.
    #[test]
    fn reported_frames_are_bounded_per_client() {
        let mut m = DesktopModel::new();
        let frames: Vec<u32> = (1..=(MAX_CLIENT_FRAMES as u32 + 100)).map(|i| 1 << 20 | i).collect();
        for chunk in frames.chunks(64) {
            m.reported(1, act(0, 0), chunk, &[], owner(1));
        }
        assert_eq!(m.stack.iter().filter(|s| s.client == 1).count(), MAX_CLIENT_FRAMES);
        assert!(m.announced.len() <= MAX_CLIENT_FRAMES);
        m.remove_client(1);
        assert!(m.stack.is_empty() && m.announced.is_empty());
    }

    #[test]
    fn activating_the_same_frame_again_is_a_newer_report() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        assert_eq!(m.update(2, &upd(B1, &[], vec![item(B1, 200)]), owner(2)).deactivate, Some((1, A1, B1, 1)));
        assert_eq!(order(&m), vec![A1, B1]);
        let fx = m.reported(1, act(A1, 2), &[], &[], owner(1));
        assert_eq!(fx.deactivate, Some((2, B1, A1, 1)));
        assert_eq!(m.active(), Some((1, A1)));
        assert_eq!(order(&m), vec![B1, A1], "the active frame goes on top");
        assert!(!fx.damage.is_empty(), "its picture moved up");
        // Client 2 repeats its report: still client 1's.
        assert_eq!(m.update(2, &upd(B1, &[], vec![item(B1, 200)]), owner(2)).deactivate, None);
        assert_eq!(m.active(), Some((1, A1)));
        // Report numbers wrap around.
        m.reported(2, act(B1, 0x7FFF_FFFF), &[], &[], owner(2));
        assert_eq!(m.active(), Some((2, B1)));
        m.reported(2, act(B1, 0xFFFF_FFFE), &[], &[], owner(2));
        m.reported(2, act(0, 0), &[], &[], owner(2));
        assert_eq!(m.active(), None, "0 comes after 0xFFFF_FFFE");
    }

    /// ADR-0108: a frame raised in a report before its first update keeps
    /// the place it took then. Client 2 shows B1 and reports it; client 1
    /// then activates A1; client 2's first update, late, must not put B1
    /// back on top.
    #[test]
    fn a_frame_announced_by_a_report_keeps_its_place_at_its_first_update() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        let fx = m.reported(2, act(B1, 1), &[B1], &[], owner(2));
        assert_eq!(fx.deactivate, Some((1, A1, B1, 1)));
        assert_eq!(m.stacking(), vec![B1, A1], "B1 placed (top first) before it is drawn");
        m.reported(1, act(A1, 2), &[A1], &[], owner(1));
        assert_eq!(m.stacking(), vec![A1, B1]);
        m.update(2, &upd_n(act(B1, 1), &[], vec![item(B1, 200)]), owner(2));
        assert_eq!(m.stacking(), vec![A1, B1], "the late first update leaves B1 below");
        assert_eq!(m.active(), Some((1, A1)));
        // Lowered by a report: to the bottom.
        m.reported(1, act(A1, 2), &[], &[A1], owner(1));
        assert_eq!(m.stacking(), vec![B1, A1]);
    }

    #[test]
    fn the_pointer_goes_to_the_topmost_picture_or_the_client_holding_it() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        m.update(2, &upd(B1, &[], vec![item(B1, 50)]), owner(2));
        assert_eq!(m.route_pointer(10, 10, None, None), Some(1));
        assert_eq!(m.route_pointer(60, 10, None, None), Some(2), "B1 lies over A1 there");
        assert_eq!(m.route_pointer(500, 10, None, None), None);
        // A press on A holds the pointer for A until the button is up.
        assert_eq!(m.pointer_target(10, 10), Some(1));
        assert_eq!(m.pointer_target(60, 10), Some(2), "looking routes nothing");
        assert_eq!(m.route_pointer(10, 10, Some(1), None), Some(1));
        assert_eq!(m.pointer_target(60, 10), Some(1), "the held button's client");
        assert_eq!(m.route_pointer(60, 10, None, None), Some(1));
        assert_eq!(m.route_pointer(60, 10, None, Some(1)), Some(1));
        assert_eq!(m.route_pointer(60, 10, None, None), Some(2));
        // A capture keeps it without a button, and from another client.
        assert!(!m.set_capture(1, true) && !m.set_capture(2, true) && !m.set_capture(2, false));
        assert_eq!(m.capture(), Some(1));
        assert_eq!(m.route_pointer(60, 10, None, None), Some(1));
        m.set_capture(1, false);
        assert_eq!(m.route_pointer(60, 10, None, None), Some(2));
        // One that asked meanwhile was told that it has it: it gets it once
        // the holder lets go, ends, or loses it to the user, if it is still
        // the active program.
        let active = m.active().expect("a frame is active").0;
        let other = 3 - active;
        assert!(!m.set_capture(other, true) && !m.set_capture(active, true));
        assert!(m.set_capture(other, false));
        assert_eq!(m.capture(), Some(active));
        assert!(m.set_capture(active, false) && !m.set_capture(active, true) && !m.set_capture(other, true));
        assert_eq!((m.release_capture(), m.capture()), (Some(active), None), "the other one is not active");
        m.set_capture(other, true);
        m.set_capture(active, true);
        m.set_capture(active, false);
        assert_eq!((m.release_capture(), m.capture(), m.release_capture()), (Some(other), None, None), "it had let go");
        m.set_capture(other, true);
        m.set_capture(active, true);
        m.remove_client(other);
        assert_eq!(m.capture(), Some(active));
    }

    #[test]
    fn the_frame_at_a_point_is_the_topmost_picture_there() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        m.update(2, &upd(B1, &[], vec![item(B1, 50)]), owner(2));
        assert_eq!(m.frame_at(10, 10), Some(A1));
        assert_eq!(m.frame_at(60, 10), Some(B1), "B1 lies over A1 there");
        assert_eq!(m.frame_at(5000, 10), None);
    }

    #[test]
    fn a_popup_menu_takes_all_input() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        let mut u = upd(B1, &[], vec![item(B1, 50)]);
        u.overlay = Some(Item { effect: 0, shadow: 0, frame: 0, pixmap: 9, x: 300, y: 300, parts: vec![Area::new(0, 0, 10, 10)] });
        m.update(2, &u, owner(2));
        assert_eq!(m.route_pointer(10, 10, None, None), Some(2));
        m.acknowledged(1, act(0, 2), owner(1));
        assert_eq!(m.key_target(), Some(2));
        assert_eq!(order(&m).last(), Some(&0), "drawn last");
        m.update(2, &upd(B1, &[], vec![item(B1, 50)]), owner(2));
        assert_eq!(m.route_pointer(10, 10, None, None), Some(1));
    }

    /// Ctrl+Alt+Esc: an overlay that took all input takes none until its
    /// client has shown itself without one.
    #[test]
    fn the_user_takes_the_input_back_from_an_overlay() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        assert_eq!(m.release_overlay(), None, "none shown");
        let mut u = upd(B1, &[], vec![item(B1, 50)]);
        u.overlay = Some(popup(300));
        m.update(2, &u, owner(2));
        assert_eq!((m.pointer_target(10, 10), m.release_overlay()), (Some(2), Some(2)));
        assert_eq!(m.pointer_target(10, 10), Some(1), "the client under the pointer");
        m.update(2, &u, owner(2));
        assert_eq!((m.pointer_target(10, 10), m.release_overlay()), (Some(1), None), "shown again at once");
        m.update(2, &Update { overlay: None, ..u.clone() }, owner(2));
        m.update(2, &u, owner(2));
        assert_eq!(m.pointer_target(10, 10), Some(2), "another menu");
    }

    #[test]
    fn a_composition_shows_on_top_and_takes_no_input() {
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        let mut u = upd(B1, &[], vec![item(B1, 50)]);
        u.overlay = Some(popup(300));
        u.overlay_takes_input = false;
        m.update(2, &u, owner(2));
        m.acknowledged(1, act(A1, 2), owner(1));
        assert_eq!((m.pointer_target(10, 10), m.key_target()), (Some(1), Some(1)), "the client under the pointer, the active one");
        assert_eq!(order(&m).last(), Some(&0), "drawn last");
    }

    #[test]
    fn an_overlay_is_no_frame_s() {
        use crate::desktop::proto::EFFECT_ZOOM;
        let mut m = DesktopModel::new();
        let mut u = upd(A1, &[], vec![item(A1, 0), item(A1 + 1, 10)]);
        u.overlay = Some(Item { frame: A1, effect: EFFECT_ZOOM, ..popup(300) });
        m.update(1, &u, owner(1));
        let list = m.draw_list();
        assert_eq!(list.last().map(|(_, it)| (it.pixmap, it.frame, it.effect)), Some((9, 0, EFFECT_NONE)));
        assert_eq!(list.iter().filter(|(_, it)| it.frame == A1).count(), 1);
    }

    #[test]
    fn an_overlay_that_does_not_show_takes_no_input() {
        let mut m = DesktopModel::new();
        m.set_screen(640, 480);
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        for parts in [vec![], vec![Area::new(0, 0, 0, 10)]] {
            let mut u = upd(B1, &[], vec![item(B1, 50)]);
            u.overlay = Some(Item { effect: 0, shadow: 0, frame: 0, pixmap: 9, x: 300, y: 300, parts });
            m.update(2, &u, owner(2));
            assert_eq!(m.route_pointer(10, 10, None, None), Some(1), "no part to show");
        }
        let mut u = upd(B1, &[], vec![item(B1, 50)]);
        u.overlay = Some(Item { effect: 0, shadow: 0, frame: 0, pixmap: 9, x: 5000, y: -5000, parts: vec![Area::new(0, 0, 10, 10)] });
        m.update(2, &u, owner(2));
        assert_eq!(m.route_pointer(10, 10, None, None), Some(1), "off the desktop");
        u.overlay = Some(Item { effect: 0, shadow: 0, frame: 0, pixmap: 9, x: 630, y: 470, parts: vec![Area::new(0, 0, 100, 100)] });
        m.update(2, &u, owner(2));
        assert_eq!(m.route_pointer(10, 10, None, None), Some(2), "partly on the desktop");
    }

    fn popup(at: i32) -> Item {
        Item { effect: 0, shadow: 0, frame: 0, pixmap: 9, x: at, y: at, parts: vec![Area::new(0, 0, 10, 10)] }
    }

    /// Code review of c390ac8f: a confined client's report of an active
    /// frame counts only after the user's press or key went to it, or when
    /// another program asked it to activate; otherwise it is told to give
    /// the frame up. Unconfined clients keep declaring it.
    #[test]
    fn a_confined_client_takes_activation_only_from_the_user_or_when_asked() {
        let mut m = DesktopModel::new();
        m.confine(2);
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        let fx = m.update(2, &upd(B1, &[], vec![item(B1, 200)]), owner(2));
        assert_eq!(fx.deactivate, Some((2, B1, A1, 1)), "refused: B1 is given up for A1");
        assert_eq!(m.active(), Some((1, A1)));
        assert_eq!(m.key_target(), Some(1));
        // The user clicks B1: client 2's acknowledgement then counts.
        assert_eq!(m.route_pointer(210, 10, Some(1), None), Some(2));
        m.route_pointer(210, 10, None, Some(1));
        assert_eq!(m.acknowledged(2, act(B1, 2), owner(2)).deactivate, Some((1, A1, B1, 1)));
        assert_eq!(m.active(), Some((2, B1)));
        // Client 1 takes it back by itself (unconfined); the user's last
        // press having gone to client 2, it may take it again.
        m.acknowledged(1, act(A1, 2), owner(1));
        assert_eq!(m.active(), Some((1, A1)));
        m.acknowledged(2, act(B1, 3), owner(2));
        assert_eq!(m.active(), Some((2, B1)));
        // The user clicks A1: client 2 may no longer take activation.
        m.route_pointer(10, 10, Some(1), None);
        m.route_pointer(10, 10, None, Some(1));
        m.acknowledged(1, act(A1, 3), owner(1));
        assert_eq!(m.acknowledged(2, act(B1, 4), owner(2)).deactivate, Some((2, B1, A1, 4)));
        assert_eq!(m.active(), Some((1, A1)));
        // Another program asks it to activate (the switch list): it may,
        // once.
        m.activation_asked(2);
        m.reported(2, act(B1, 5), &[], &[], owner(2));
        assert_eq!(m.active(), Some((2, B1)));
        m.acknowledged(1, act(A1, 4), owner(1));
        assert_eq!(m.reported(2, act(B1, 6), &[], &[], owner(2)).deactivate, Some((2, B1, A1, 6)), "used up");
        // A key goes to the active client: that counts as the user's input.
        m.key_routed(Some(1));
        m.activation_asked(1);
        assert!(m.asked.is_empty(), "unconfined clients need no asking");
    }

    /// Round nine C4: with no frame active (the only window hidden),
    /// Ctrl+Esc goes to the client that was active last, and its window
    /// list, an overlay, shows while the user's key went to it.
    #[test]
    fn with_no_frame_active_the_window_list_key_goes_to_the_last_active_client() {
        let mut m = DesktopModel::new();
        m.set_screen(640, 480);
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        assert_eq!(m.window_list_key_target(), Some(1), "the key target while active");
        m.update(1, &upd_n(act(0, 2), &[], vec![]), owner(1));
        assert_eq!((m.active(), m.key_target()), (None, None), "hidden: nothing active");
        assert_eq!(m.window_list_key_target(), Some(1), "the client active last");
        let mut u = upd_n(act(0, 2), &[], vec![]);
        u.overlay = Some(popup(300));
        m.update(1, &u, owner(1));
        assert_eq!(m.key_target(), None, "an overlay without the user's key is not taken");
        m.key_routed(m.window_list_key_target());
        m.update(1, &u, owner(1));
        assert_eq!(m.key_target(), Some(1), "after Ctrl+Esc went to it, its window list shows");
        m.remove_client(1);
        assert_eq!(m.window_list_key_target(), None, "a client gone is no target");
    }

    /// Code review of c390ac8f: a confined client's overlay and capture
    /// take the session's input only while it is active or holds a button,
    /// and go once neither holds.
    #[test]
    fn a_confined_clients_overlay_and_capture_last_while_it_may_take_the_pointer() {
        let mut m = DesktopModel::new();
        m.set_screen(640, 480);
        m.confine(2);
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        let mut u = upd_n(act(0, 1), &[], vec![item(B1, 200)]);
        u.overlay = Some(popup(300));
        m.update(2, &u, owner(2));
        assert_eq!(m.key_target(), Some(1), "the overlay of an inactive confined client is ignored");
        assert_eq!(m.route_pointer(10, 10, None, None), Some(1));
        assert!(m.draw_list().iter().all(|(_, it)| it.frame != 0), "nor drawn");
        // Held button: its pop-up shows and takes the input.
        m.route_pointer(210, 10, Some(3), None);
        m.update(2, &u, owner(2));
        assert_eq!(m.key_target(), Some(2));
        m.set_capture(2, true);
        // The button goes up and the client is not active: both go.
        m.route_pointer(210, 10, None, Some(3));
        let fx = m.revoke_confined();
        assert!(fx.capture_lost && !fx.damage.is_empty());
        assert_eq!((m.capture(), m.key_target()), (None, Some(1)));
        // Active by the user's click: they stay, until another client
        // takes activation.
        m.route_pointer(210, 10, Some(1), None);
        m.route_pointer(210, 10, None, Some(1));
        let mut u = upd_n(act(B1, 2), &[], vec![item(B1, 200)]);
        u.overlay = Some(popup(300));
        m.update(2, &u, owner(2));
        m.set_capture(2, true);
        assert_eq!((m.active(), m.key_target()), (Some((2, B1)), Some(2)));
        assert!(!m.revoke_confined().capture_lost);
        let fx = m.acknowledged(1, act(A1, 2), owner(1));
        assert!(fx.capture_lost && !fx.damage.is_empty());
        assert_eq!((m.capture(), m.key_target()), (None, Some(1)));
        // An unconfined client's capture outlives its activation.
        m.set_capture(1, true);
        m.acknowledged(1, act(0, 3), owner(1));
        assert_eq!(m.capture(), Some(1));
    }

    /// A confined client's first report of an active frame counts by
    /// itself when it comes within STARTUP_ACTIVATION of its Hello and no
    /// press or key went to another client since; once only.
    #[test]
    fn a_confined_client_may_activate_its_first_window_as_it_starts() {
        use std::time::{Duration, Instant};
        let later = Instant::now() + STARTUP_ACTIVATION;
        let mut m = DesktopModel::new();
        m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        m.connected(2, later);
        m.confine(2);
        assert_eq!(m.update(2, &upd(B1, &[], vec![item(B1, 200)]), owner(2)).deactivate, Some((1, A1, B1, 1)));
        assert_eq!(m.active(), Some((2, B1)), "its first window is active");
        m.acknowledged(1, act(A1, 2), owner(1));
        assert_eq!(m.acknowledged(2, act(B1, 2), owner(2)).deactivate, Some((2, B1, A1, 2)), "once only");
        // Input to another client since its Hello: refused.
        m.connected(3, later);
        m.confine(3);
        m.key_routed(Some(1));
        let c1 = 3 << 20 | 1;
        assert_eq!(m.update(3, &upd(c1, &[], vec![item(c1, 400)]), owner(3)).deactivate, Some((3, c1, A1, 1)));
        // Input to the client itself keeps it (and counts anyway).
        m.connected(4, later);
        m.confine(4);
        let d1 = 4 << 20 | 1;
        m.update(4, &upd_n(act(0, 1), &[], vec![item(d1, 600)]), owner(4));
        m.route_pointer(610, 10, Some(1), None);
        m.route_pointer(610, 10, None, Some(1));
        m.acknowledged(4, act(d1, 2), owner(4));
        assert_eq!(m.active(), Some((4, d1)));
        // The window has passed: refused.
        m.connected(5, Instant::now() - Duration::from_millis(1));
        m.confine(5);
        m.key_routed(Some(4));
        let e1 = 5 << 20 | 1;
        assert_eq!(m.update(5, &upd(e1, &[], vec![item(e1, 800)]), owner(5)).deactivate, Some((5, e1, d1, 1)));
        assert_eq!(m.active(), Some((4, d1)));
    }

    #[test]
    fn damage_covers_what_moved_appeared_or_went() {
        let mut m = DesktopModel::new();
        let fx = m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1));
        assert_eq!(fx.damage, vec![Area::new(0, 0, 100, 100)]);
        // Unchanged: nothing.
        assert!(m.update(1, &upd(A1, &[], vec![item(A1, 0)]), owner(1)).damage.is_empty());
        // Moved: old and new place.
        let fx = m.update(1, &upd(A1, &[], vec![item(A1, 10)]), owner(1));
        assert_eq!(fx.damage, vec![Area::new(0, 0, 100, 100), Area::new(10, 0, 100, 100)]);
        // Pixmap damage shows where the pixmap is shown.
        let mut u = upd(A1, &[], vec![item(A1, 10)]);
        u.damage = vec![(A1, Area::new(1, 2, 3, 4))];
        assert_eq!(m.update(1, &u, owner(1)).damage, vec![Area::new(11, 2, 3, 4)]);
        // A client that goes takes its pictures along.
        assert_eq!(m.remove_client(1).damage, vec![Area::new(10, 0, 100, 100)]);
        assert!(m.draw_list().is_empty());
    }
}
