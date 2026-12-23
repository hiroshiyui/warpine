// SPDX-License-Identifier: GPL-3.0-or-later
//
// The service manager's record of what it runs (ADR-0223), so that the next
// manager knows after this one died: `services.running` in the services
// directory, there while something runs or waits to start again.
//
//     manager PID START
//     run PID START NAME
//     again NAME
//
// START is the process's start time (`proc_pid_stat(5)`), which with its
// PID names one process. The file is read as untrusted: bounded, and a line
// that is none of these is left out.

use std::path::Path;

use crate::loader::session_threads::{proc_start_time, Identity};

const RECORD_NAME: &str = "services.running";
/// The largest record read, and the most services taken from it.
const MAX_RECORD: u64 = 64 * 1024;
const MAX_ENTRIES: usize = 512;

/// Process `pid` as it is now; `None` when there is none (or a zombie).
pub fn identity_of(pid: u32) -> Option<Identity> {
    proc_start_time(pid).map(|start| Identity { pid, start })
}

/// Whether the process still runs.
pub fn runs(p: Identity) -> bool { identity_of(p.pid) == Some(p) }

/// A service in the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Its process; `None`: it waits to start again.
    pub process: Option<Identity>,
}

/// A manager's record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub manager: Identity,
    pub services: Vec<Entry>,
}

impl Record {
    fn text(&self) -> String {
        let mut out = format!("manager {} {}\n", self.manager.pid, self.manager.start);
        for e in &self.services {
            out += &match e.process {
                Some(p) => format!("run {} {} {}\n", p.pid, p.start, e.name),
                None => format!("again {}\n", e.name),
            };
        }
        out
    }

    fn parse(text: &str) -> Option<Record> {
        fn process(rest: &str) -> Option<(Identity, &str)> {
            let (pid, rest) = rest.split_once(' ')?;
            let (start, rest) = rest.split_once(' ').unwrap_or((rest, ""));
            Some((Identity { pid: pid.parse().ok()?, start: start.parse().ok()? }, rest))
        }
        let mut lines = text.lines();
        let (manager, _) = process(lines.next()?.strip_prefix("manager ")?)?;
        let services = lines.filter_map(|l| {
            let (name, process) = match l.split_once(' ')? {
                ("run", rest) => process(rest).map(|(p, name)| (name, Some(p)))?,
                ("again", name) => (name, None),
                _ => return None,
            };
            (!name.is_empty()).then(|| Entry { name: name.to_string(), process })
        }).take(MAX_ENTRIES).collect();
        Some(Record { manager, services })
    }

    /// Keep it in services directory `dir`, in place of the one there; no
    /// file when no service is in it.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        let file = dir.join(RECORD_NAME);
        if self.services.is_empty() {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        // Written beside and moved, so that a reader, or the next manager,
        // never finds half of one.
        let new = dir.join(format!("{RECORD_NAME}.new"));
        std::fs::write(&new, self.text())?;
        std::fs::rename(&new, &file)
    }

    /// The record in `dir`, if there is one.
    pub fn load(dir: &Path) -> Option<Record> {
        use std::io::Read;
        use std::os::unix::fs::OpenOptionsExt;
        let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(dir.join(RECORD_NAME)).ok()?;
        if !f.metadata().ok()?.is_file() { return None; }
        let mut text = String::new();
        f.take(MAX_RECORD).read_to_string(&mut text).ok()?;
        Record::parse(&text)
    }
}

/// Whether the manager of services directory `dir` died with services to
/// look after: a new one is wanted.
pub fn left_behind(dir: &Path) -> bool {
    Record::load(dir).is_some_and(|r| !runs(r.manager))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_is_read_as_it_was_kept() {
        let dir = tempfile::tempdir().unwrap();
        let me = identity_of(std::process::id()).expect("this process");
        let mut r = Record { manager: me, services: vec![
            Entry { name: "org.example.app:SYNC".into(), process: Some(Identity { pid: 77, start: 1234 }) },
            Entry { name: "WEB".into(), process: None },
        ] };
        r.save(dir.path()).unwrap();
        assert_eq!(Record::load(dir.path()), Some(r.clone()));
        assert!(!left_behind(dir.path()), "its manager runs");
        // The same PID, started at another time: another process.
        r.manager.start += 1;
        r.save(dir.path()).unwrap();
        assert!(left_behind(dir.path()));
        // Nothing to look after: no record.
        r.services.clear();
        r.save(dir.path()).unwrap();
        assert!(Record::load(dir.path()).is_none() && !left_behind(dir.path()));
        r.save(dir.path()).expect("none there already");
    }

    #[test]
    fn a_damaged_record_gives_what_can_be_read() {
        assert_eq!(Record::parse(""), None);
        assert_eq!(Record::parse("run 1 2 WEB\n"), None, "no manager");
        assert_eq!(Record::parse("manager 1\n"), None);
        let r = Record::parse("manager 1 2\nrun x 2 A\nrun 3 4 \nrun 99999999999 1 B\nagain \nnoise\nagain DB\nrun 3 4 WEB\nru").unwrap();
        assert_eq!(r.services, [Entry { name: "DB".into(), process: None },
                                Entry { name: "WEB".into(), process: Some(Identity { pid: 3, start: 4 }) }]);
        let many = "manager 1 2\n".to_string() + &"again A\n".repeat(MAX_ENTRIES + 9);
        assert_eq!(Record::parse(&many).unwrap().services.len(), MAX_ENTRIES);
    }
}
