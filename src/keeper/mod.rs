// SPDX-License-Identifier: GPL-3.0-or-later

//! The process keeper (ADR-0231): `warpine --process-keeper <services dir>
//! <thread dir>`, its standard input the desktop server's link. For the
//! server's process manager it lists the session's processes and ends one.
//!
//! - [`proto`]: what the two say to each other, strictly decoded;
//! - [`scan`]: which processes are the session's, and what is known of them;
//! - [`client`]: the desktop server's side.
//!
//! It is a process of its own because the desktop server is in the sandbox
//! of the program that started it: Landlock lets no process look at one
//! outside its own domain, so the server cannot read which executable
//! another process runs. The package starter, which no program's sandbox
//! holds, starts the keeper. It cannot confine itself the same way for the
//! same reason; it starts nothing and has no sockets of its own (its
//! system-call filter), takes requests from its one link, and ends with it.
//!
//! A process is never ended by its number alone: the keeper opens a pidfd,
//! then looks at what that number is, and signals through the pidfd.

pub mod client;
pub mod proto;
pub mod scan;

use std::path::Path;
use std::time::Instant;

use crate::desktop::transport::Conn;
use proto::{How, Kind, Reply, Request};

pub const KEEPER_SWITCH: &str = "--process-keeper";

/// Serve `link` until the desktop server is gone; the exit code.
pub fn run(link: &Conn, threads: &Path, services: &Path) -> i32 {
    let Some(mut look) = scan::Scan::new(threads, services) else {
        log::warn!("[process keeper] its own executable cannot be told");
        return 1;
    };
    while let Ok(Some((packet, None))) = link.recv() {
        match Request::decode(&packet) {
            Ok(Request::List) => {
                let rows = look.rows(Instant::now());
                for reply in Reply::list(rows) {
                    if link.send(&reply.encode(), None).is_err() { return 0; }
                }
            }
            Ok(Request::End { who, how }) => { end(&look, who, how); }
            Err(e) => { log::warn!("[process keeper] {e}"); return 1; }
        }
    }
    0
}

/// End process `who` as `how` says, if it is a program of the session; true
/// when it was signalled.
fn end(look: &scan::Scan, who: crate::loader::session_threads::Identity, how: How) -> bool {
    // First the pidfd: should the number change hands after this, the
    // signal goes to the process that had it, and that has ended.
    let Some(handle) = crate::loader::host_signal::ProcessHandle::open(who.pid) else { return false };
    if look.kind(who) != Some(Kind::Program) {
        log::warn!("[process keeper] {} is no program of this session: left alone", who.pid);
        return false;
    }
    handle.send(match how { How::Asked => libc::SIGTERM, How::Forced => libc::SIGKILL })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::session_threads::{proc_start_time, Identity};
    use std::process::{Child, Command};

    /// A session of this test's own, whose records name any process.
    pub(super) struct Session { pub dir: tempfile::TempDir }

    impl Session {
        pub fn new() -> Session {
            let dir = tempfile::tempdir().unwrap();
            std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700).create(dir.path().join("threads")).unwrap();
            Session { dir }
        }
        pub fn threads(&self) -> std::path::PathBuf { self.dir.path().join("threads") }
        pub fn record(&self, who: Identity, os2pid: u32) {
            std::fs::write(self.threads().join(format!("p-{}", who.pid)), format!("{} {} 3 {os2pid}\n", who.pid, who.start)).unwrap();
        }
        /// As a session whose Warpine is the executable of `child`.
        pub fn scan(&self, child: &Child) -> scan::Scan {
            scan::Scan::of(&self.threads(), &self.dir.path().join("services"), &format!("/proc/{}/exe", child.id())).unwrap()
        }
    }

    pub(super) fn sleeper(line: &[&str]) -> (Child, Identity) {
        let child = Command::new(line[0]).args(&line[1..]).stdin(std::process::Stdio::piped()).spawn().unwrap();
        // Its executable is another until it has started.
        for _ in 0..500 {
            let exe = std::fs::read_link(format!("/proc/{}/exe", child.id()));
            if exe.is_ok_and(|e| e != std::env::current_exe().unwrap()) { break; }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let who = Identity { pid: child.id(), start: proc_start_time(child.id()).unwrap() };
        (child, who)
    }

    fn runs(child: &mut Child) -> bool { child.try_wait().unwrap().is_none() }

    /// A record is no proof: it may name any process of the user's, and one
    /// that is not Warpine survives it.
    #[test]
    fn only_a_recorded_process_of_warpines_executable_is_ended() {
        let s = Session::new();
        // `sleep` stands for Warpine.
        let (mut own, own_id) = sleeper(&["sleep", "60"]);
        let look = s.scan(&own);
        assert!(!end(&look, own_id, How::Forced), "no record names it");
        s.record(own_id, 7);
        // Another program of the user's, named by a false record.
        let (mut other, other_id) = sleeper(&["sh", "-c", "read x"]);
        s.record(other_id, 8);
        assert!(!end(&look, other_id, How::Forced) && !end(&look, other_id, How::Asked));
        assert!(!end(&look, Identity { start: own_id.start + 1, ..own_id }, How::Forced), "another that had the number");
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(runs(&mut own) && runs(&mut other));
        assert!(end(&look, own_id, How::Forced));
        assert_eq!(std::os::unix::process::ExitStatusExt::signal(&own.wait().unwrap()), Some(libc::SIGKILL));
        assert!(!end(&look, own_id, How::Forced), "it has ended");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    #[test]
    fn the_keeper_answers_its_link_and_ends_with_it() {
        let s = Session::new();
        let (ours, theirs) = Conn::pair().unwrap();
        let (threads, services) = (s.threads(), s.dir.path().join("services"));
        let t = std::thread::spawn(move || run(&theirs, &threads, &services));
        ours.send(&Request::List.encode(), None).unwrap();
        let (packet, _) = ours.recv().unwrap().unwrap();
        assert_eq!(Reply::decode(&packet), Ok(Reply { last: true, rows: Vec::new() }), "an empty list is said too");
        drop(ours);
        assert_eq!(t.join().unwrap(), 0);
        let (ours, theirs) = Conn::pair().unwrap();
        ours.send(b"nonsense", None).unwrap();
        assert_eq!(run(&theirs, &s.threads(), s.dir.path()), 1);
    }
}
