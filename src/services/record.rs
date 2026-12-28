// SPDX-License-Identifier: GPL-3.0-or-later
//
// The service manager's record of what it runs (ADR-0223), so that the next
// manager knows after this one died: `services.running` in the services
// directory, there while something runs or waits to start again.
//
//     manager PID START
//     run PID START NAME
//     last PID START NAME
//     again NAME
//
// START is the process's start time (`proc_pid_stat(5)`), which with its
// PID names one process; `last` is one not started again when it ends. The
// file is read as untrusted (`session_records.rs`): bounded, and a line that
// is none of these is left out.

use std::path::Path;

pub use crate::loader::session_records::{ServiceEntry as Entry, ServiceRecord as Record};
use crate::loader::session_threads::{may_run, proc_start_time, Identity};

const RECORD_NAME: &str = "services.running";
/// The largest record read.
const MAX_RECORD: u64 = 64 * 1024;

/// Process `pid` as it is now; `None` when there is none (or a zombie).
pub fn identity_of(pid: u32) -> Option<Identity> {
    proc_start_time(pid).map(|start| Identity { pid, start })
}

/// Whether the process still runs.
pub fn runs(p: Identity) -> bool { identity_of(p.pid) == Some(p) }

impl Record {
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
        write_new(&new, self.text().as_bytes())?;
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
    Record::load(dir).is_some_and(|r| !may_run(r.manager))
}

/// Write `file` anew in the services folder. The manager is not confined and
/// others write there: what is at that name goes, a link is not followed.
pub fn write_new(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    match std::fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file)?.write_all(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::session_records::MAX_SERVICE_ENTRIES;

    #[test]
    fn a_record_is_read_as_it_was_kept() {
        let dir = tempfile::tempdir().unwrap();
        let me = identity_of(std::process::id()).expect("this process");
        let mut r = Record { manager: me, services: vec![
            Entry { name: "org.example.app:SYNC".into(), process: Some(Identity { pid: 77, start: 1234 }), last: false },
            Entry { name: "STOPPING".into(), process: Some(Identity { pid: 78, start: 9 }), last: true },
            Entry { name: "WEB".into(), process: None, last: false },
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
        assert_eq!(r.services, [Entry { name: "DB".into(), process: None, last: false },
                                Entry { name: "WEB".into(), process: Some(Identity { pid: 3, start: 4 }), last: false }]);
        // A name ending in CR at the end of the text, which a line's end
        // would take: such a record did not read back as itself (fuzzer).
        let r = Record::parse("manager 1 2\nagain DB\nagain W\u{1}B\nrun 3 4 WEB\r").unwrap();
        assert_eq!(Record::parse(&r.text()), Some(r.clone()));
        assert_eq!(r.services.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["DB"]);
        let many = "manager 1 2\n".to_string() + &"again A\n".repeat(MAX_SERVICE_ENTRIES + 9);
        assert_eq!(Record::parse(&many).unwrap().services.len(), MAX_SERVICE_ENTRIES);
    }

    #[test]
    fn a_link_in_the_records_place_is_not_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let (kept, new) = (dir.path().join("kept"), dir.path().join("record.new"));
        std::fs::write(&kept, "the user's").unwrap();
        std::os::unix::fs::symlink(&kept, &new).unwrap();
        write_new(&new, b"record").unwrap();
        assert_eq!((std::fs::read_to_string(&kept).unwrap(), std::fs::read_to_string(&new).unwrap()), ("the user's".into(), "record".into()));
        assert!(new.symlink_metadata().unwrap().is_file());
        write_new(&new, b"again").unwrap();
        assert_eq!(std::fs::read(&new).unwrap(), b"again");
    }
}
