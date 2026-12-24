// SPDX-License-Identifier: GPL-3.0-or-later
//
// The service manager's decisions (ADR-0186), apart from processes: the
// order services start in, and whether and when an ended one starts again.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use super::svc::{Restart, Service};

/// The first wait before a restart; it doubles with each restart that
/// follows a short run, up to [`MAX_BACKOFF`].
pub const FIRST_BACKOFF: Duration = Duration::from_secs(1);
pub const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A run at least this long starts the waits from [`FIRST_BACKOFF`] again.
pub const STEADY_RUN: Duration = Duration::from_secs(60);
/// The window of a service's `restart-limit`.
pub const LIMIT_WINDOW: Duration = Duration::from_secs(60);

/// The services `wanted` (indices into `all`) and the ones they need
/// (`after`), each after those it names; services named but not
/// described are left out. `Err` names the services of a cycle.
pub fn start_order(all: &[Service], wanted: &[usize]) -> Result<Vec<usize>, Vec<String>> {
    let index: HashMap<&str, usize> = all.iter().enumerate().map(|(i, s)| (s.name.as_str(), i)).collect();
    // Depth-first, marking the services on the current path to find cycles.
    #[derive(Clone, Copy, PartialEq)]
    enum Mark { None, Visiting, Done }
    let mut marks = vec![Mark::None; all.len()];
    let mut order = Vec::new();
    fn visit(i: usize, all: &[Service], index: &HashMap<&str, usize>, marks: &mut [Mark], order: &mut Vec<usize>,
             path: &mut Vec<usize>) -> Result<(), Vec<String>> {
        match marks[i] {
            Mark::Done => return Ok(()),
            Mark::Visiting => {
                let from = path.iter().position(|&p| p == i).unwrap_or(0);
                return Err(path[from..].iter().map(|&p| all[p].name.clone()).collect());
            }
            Mark::None => {}
        }
        marks[i] = Mark::Visiting;
        path.push(i);
        for dep in &all[i].after {
            if let Some(&d) = index.get(dep.as_str()) { visit(d, all, index, marks, order, path)?; }
        }
        path.pop();
        marks[i] = Mark::Done;
        order.push(i);
        Ok(())
    }
    for &w in wanted {
        visit(w, all, &index, &mut marks, &mut order, &mut Vec::new())?;
    }
    Ok(order)
}

/// How a service's process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Its exit code.
    Code(u32),
    /// A signal (a crash, or killed).
    Killed,
    /// Nobody knows: a service taken on from a manager that died, whose
    /// exit code only its parent could read (ADR-0223). It counts as
    /// failed: a service is there to run.
    Unknown,
}

impl Ended {
    pub fn failed(self) -> bool { self != Ended::Code(0) }
}

/// What to do once a service ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Start it again after this wait.
    RestartAfter(Duration),
    /// Leave it stopped: its policy says so.
    Stay,
    /// Leave it failed: it started its `restart-limit` times within a minute.
    GiveUp,
}

/// A service's starts, for its restart policy.
#[derive(Debug, Default)]
pub struct Starts {
    recent: VecDeque<Instant>,
    backoff: Option<Duration>,
}

impl Starts {
    /// It starts at `now`.
    pub fn started(&mut self, now: Instant) {
        self.recent.push_back(now);
    }

    /// It ended at `now` (`ended`) after running `ran`: what its policy says.
    pub fn next(&mut self, service: &Service, ended: Ended, ran: Duration, now: Instant) -> Next {
        let wanted = match service.restart {
            Restart::No => false,
            Restart::OnFailure => ended.failed(),
            Restart::Always => true,
        };
        if !wanted { return Next::Stay; }
        while self.recent.front().is_some_and(|&t| now.duration_since(t) >= LIMIT_WINDOW) { self.recent.pop_front(); }
        if self.recent.len() >= service.restart_limit as usize { return Next::GiveUp; }
        let wait = match self.backoff {
            Some(d) if ran < STEADY_RUN => (d * 2).min(MAX_BACKOFF),
            _ => FIRST_BACKOFF,
        };
        self.backoff = Some(wait);
        Next::RestartAfter(wait)
    }
}

/// When to go back on the bus after it was lost (ADR-0223): at once, but
/// after [`FIRST_BACKOFF`], doubled up to [`MAX_BACKOFF`], when it could not
/// be opened or was lost within [`SHORT_LINK`] twice in a row, so a broker
/// that cannot live is not started in a loop.
#[derive(Debug, Default)]
pub struct Rejoin {
    joined: Option<Instant>,
    /// The link before the last was a short one.
    short: bool,
    backoff: Option<Duration>,
    next: Option<Instant>,
}

/// A link that lasted at least this long is tried again at once.
pub const SHORT_LINK: Duration = Duration::from_secs(10);

impl Rejoin {
    /// Off the bus at `now`: whether to try now.
    pub fn due(&mut self, now: Instant) -> bool {
        if let Some(joined) = self.joined.take() {
            let short = now.duration_since(joined) < SHORT_LINK;
            if !short { self.backoff = None; } else if self.short { self.wait(now); }
            self.short = short;
        }
        self.next.is_none_or(|t| t <= now)
    }

    /// When the next try is due, if one waits.
    pub fn next(&self) -> Option<Instant> { self.next }

    /// The bus was opened at `now`.
    pub fn joined(&mut self, now: Instant) {
        (self.joined, self.next) = (Some(now), None);
    }

    /// It could not be opened, or did not last: the wait before the next try.
    pub fn wait(&mut self, now: Instant) {
        let wait = self.backoff.map_or(FIRST_BACKOFF, |d| (d * 2).min(MAX_BACKOFF));
        (self.backoff, self.next) = (Some(wait), Some(now + wait));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::svc::{parse, Start};

    fn svc(name: &str, after: &[&str]) -> Service {
        let mut s = parse(name, "[service]\nprogram = 'C:\\A.EXE'\n").unwrap();
        s.after = after.iter().map(|a| a.to_string()).collect();
        s.start = Start::Session;
        s
    }

    #[test]
    fn services_start_after_the_ones_they_name() {
        let all = [svc("WEB", &["DB", "CACHE"]), svc("DB", &["DISK"]), svc("CACHE", &[]), svc("DISK", &["NOWHERE"])];
        let order = start_order(&all, &[0, 1, 2, 3]).unwrap();
        let names: Vec<&str> = order.iter().map(|&i| all[i].name.as_str()).collect();
        assert_eq!(names, ["DISK", "DB", "CACHE", "WEB"]);
        // A demand start brings what it needs, nothing else.
        let only: Vec<&str> = start_order(&all, &[1]).unwrap().iter().map(|&i| all[i].name.as_str()).collect();
        assert_eq!(only, ["DISK", "DB"]);
        let cycle = [svc("A", &["B"]), svc("B", &["C"]), svc("C", &["A"]), svc("D", &[])];
        let mut e = start_order(&cycle, &[3, 0]).unwrap_err();
        e.sort();
        assert_eq!(e, ["A", "B", "C"]);
    }

    #[test]
    fn a_lost_bus_is_taken_up_at_once_but_not_in_a_loop() {
        let (t, s) = (Instant::now(), Duration::from_secs);
        let mut r = Rejoin::default();
        assert!(r.due(t), "never on it");
        r.joined(t);
        assert!(r.due(t + SHORT_LINK), "lost after a while: at once");
        r.joined(t + s(19));
        assert!(r.due(t + s(20)), "lost soon, once");
        r.joined(t + s(20));
        assert!(!r.due(t + s(21)), "and again");
        assert!(r.due(t + s(22)));
        // It cannot be opened: 2 s, 4 s, ... and never more than a minute.
        r.wait(t + s(22));
        assert!(!r.due(t + s(23)) && r.due(t + s(24)));
        for _ in 0..9 { r.wait(t + s(24)); }
        assert!(!r.due(t + s(24) + MAX_BACKOFF - s(1)) && r.due(t + s(24) + MAX_BACKOFF));
        // A link that lasted starts the waits over.
        r.joined(t + s(200));
        assert!(r.due(t + s(300)));
        r.wait(t + s(300));
        assert!(r.due(t + s(301)));
    }

    #[test]
    fn restarts_follow_the_policy_with_backoff_and_a_limit() {
        let t = Instant::now();
        let mut s = svc("X", &[]);
        let mut starts = Starts::default();
        s.restart = Restart::No;
        assert_eq!(starts.next(&s, Ended::Killed, Duration::ZERO, t), Next::Stay);
        s.restart = Restart::OnFailure;
        assert_eq!(starts.next(&s, Ended::Code(0), Duration::ZERO, t), Next::Stay, "a clean exit");
        assert_eq!(Starts::default().next(&s, Ended::Unknown, Duration::ZERO, t), Next::RestartAfter(FIRST_BACKOFF), "nobody knows how");
        s.restart_limit = 3;
        let short = Duration::from_millis(10);
        starts.started(t);
        assert_eq!(starts.next(&s, Ended::Code(2), short, t), Next::RestartAfter(Duration::from_secs(1)));
        starts.started(t);
        assert_eq!(starts.next(&s, Ended::Killed, short, t), Next::RestartAfter(Duration::from_secs(2)), "doubled");
        starts.started(t);
        assert_eq!(starts.next(&s, Ended::Code(1), short, t), Next::GiveUp, "three starts within the minute");
        let later = t + LIMIT_WINDOW;
        assert_eq!(starts.next(&s, Ended::Code(1), short, later), Next::RestartAfter(Duration::from_secs(4)), "the window passed");
        starts.started(later);
        assert_eq!(starts.next(&s, Ended::Code(1), STEADY_RUN, later), Next::RestartAfter(FIRST_BACKOFF), "after a long run");
        s.restart = Restart::Always;
        let mut capped = Starts { recent: VecDeque::new(), backoff: Some(MAX_BACKOFF) };
        assert_eq!(capped.next(&s, Ended::Code(0), short, t), Next::RestartAfter(MAX_BACKOFF), "at most a minute");
    }
}
