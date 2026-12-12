// SPDX-License-Identifier: GPL-3.0-or-later
//! The session's shared records read back from other processes, the
//! parsers alone, without the loader (ADR-0112, ADR-0193 rule 8, round
//! three), so the fuzz target `session_records` reaches them:
//!
//! - a named queue's request, as a writer sends it to the owner's socket
//!   (`queue_remote.rs`, ADR-0172);
//! - a thread directory's record (`p-<pid>` / `r-<pid>-<seq>`,
//!   `session_threads.rs`) and the start time in a `/proc/<pid>/stat` line.
//!
//! Everything here comes from another process and is checked as hostile.

/// A named queue's request operations.
pub const OP_WRITE: u8 = 1;
pub const OP_QUERY: u8 = 2;
/// A request's fixed part: the operation, four words, the name's length.
pub const REQUEST_HEAD: usize = 1 + 4 * 4 + 2;
/// Named queues' names begin so (`DosCreateQueue`).
pub const QUEUE_NAME_PREFIX: &str = "\\QUEUES\\";
/// The longest queue name.
pub const MAX_QUEUE_NAME: usize = 260;

/// Whether `name` is a named queue's name: the prefix, something after it,
/// within the bound, on one line.
pub fn valid_queue_name(name: &str) -> bool {
    name.starts_with(QUEUE_NAME_PREFIX) && name.len() > QUEUE_NAME_PREFIX.len() && name.len() <= MAX_QUEUE_NAME
        && !name.contains(['\n', '\r'])
}

/// A request: what a writer asks of an owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueRequest {
    pub op: u8,
    pub event: u32,
    pub len: u32,
    pub addr: u32,
    pub priority: u32,
    pub name: String,
}

impl QueueRequest {
    pub fn encode(&self) -> Vec<u8> {
        let mut b = vec![self.op];
        for v in [self.event, self.len, self.addr, self.priority] { b.extend_from_slice(&v.to_le_bytes()); }
        b.extend_from_slice(&(self.name.len() as u16).to_le_bytes());
        b.extend_from_slice(self.name.as_bytes());
        b
    }

    /// A request read from a writer (checked: it is the other process's).
    pub fn decode(b: &[u8]) -> Option<QueueRequest> {
        if b.len() < REQUEST_HEAD { return None; }
        let word = |i: usize| u32::from_le_bytes([b[1 + 4 * i], b[2 + 4 * i], b[3 + 4 * i], b[4 + 4 * i]]);
        let n = u16::from_le_bytes([b[17], b[18]]) as usize;
        if b.len() != REQUEST_HEAD + n || n > MAX_QUEUE_NAME { return None; }
        let name = std::str::from_utf8(&b[REQUEST_HEAD..]).ok()?.to_string();
        if ![OP_WRITE, OP_QUERY].contains(&b[0]) || !valid_queue_name(&name) { return None; }
        Some(QueueRequest { op: b[0], event: word(0), len: word(1), addr: word(2), priority: word(3), name })
    }
}

/// The longest thread-directory record.
pub const MAX_RECORD: usize = 64;
/// The highest Linux pid (`pid_max`'s ceiling).
pub const PID_MAX: u32 = 4_194_304;

/// A thread-directory record: whose (host pid and start time), how many
/// threads, and the OS/2 process id it stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadRecord {
    pub pid: u32,
    pub start: u64,
    pub threads: u32,
    pub os2pid: u32,
}

impl ThreadRecord {
    pub fn encode(&self) -> String {
        format!("{} {} {} {}\n", self.pid, self.start, self.threads, self.os2pid)
    }

    /// A record read from the directory, within `max_threads` and
    /// `max_process_id` (the session's bounds).
    pub fn decode(bytes: &[u8], max_threads: u32, max_process_id: u32) -> Option<ThreadRecord> {
        if bytes.len() > MAX_RECORD { return None; }
        let text = std::str::from_utf8(bytes).ok()?.strip_suffix('\n')?;
        let mut parts = text.split(' ');
        fn num(s: Option<&str>) -> Option<&str> {
            s.filter(|s| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit()))
        }
        let pid: u32 = num(parts.next())?.parse().ok()?;
        let start: u64 = num(parts.next())?.parse().ok()?;
        let threads: u32 = num(parts.next())?.parse().ok()?;
        let os2pid: u32 = num(parts.next())?.parse().ok()?;
        if parts.next().is_some() || pid == 0 || pid > PID_MAX || threads > max_threads || os2pid > max_process_id {
            return None;
        }
        Some(ThreadRecord { pid, start, threads, os2pid })
    }
}

/// The start time in a `/proc/<pid>/stat` line, `None` for a zombie or a
/// malformed line.
pub fn parse_stat(stat: &[u8]) -> Option<u64> {
    let close = stat.iter().rposition(|&b| b == b')')?;
    let mut fields = stat[close + 1..].split(u8::is_ascii_whitespace).filter(|f| !f.is_empty());
    let state = fields.next()?;
    if matches!(state, b"Z" | b"X" | b"x") { return None; }
    // Fields 4 … 22 of the line; the start time is the 22nd.
    let start = fields.nth(18)?;
    std::str::from_utf8(start).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_requests_round_trip_and_refuse_junk() {
        let r = QueueRequest { op: OP_WRITE, event: 1, len: 2, addr: 3, priority: 4, name: "\\QUEUES\\A".into() };
        assert_eq!(QueueRequest::decode(&r.encode()), Some(r.clone()));
        let mut bad = r.encode();
        bad[0] = 9;
        assert_eq!(QueueRequest::decode(&bad), None, "an unknown operation");
        assert_eq!(QueueRequest::decode(&r.encode()[..REQUEST_HEAD]), None, "cut short");
        let other = QueueRequest { name: "\\PIPE\\A".into(), ..r };
        assert_eq!(QueueRequest::decode(&other.encode()), None, "not a queue's name");
    }

    #[test]
    fn thread_records_round_trip_within_their_bounds() {
        let r = ThreadRecord { pid: 42, start: 1234, threads: 3, os2pid: 7 };
        assert_eq!(ThreadRecord::decode(r.encode().as_bytes(), 4095, 0xFFFF), Some(r));
        assert_eq!(ThreadRecord::decode(b"42 1234 3 7", 4095, 0xFFFF), None, "no newline");
        assert_eq!(ThreadRecord::decode(b"0 1 1 1\n", 4095, 0xFFFF), None, "pid 0");
        assert_eq!(ThreadRecord::decode(b"42 1 5000 1\n", 4095, 0xFFFF), None, "too many threads");
        assert_eq!(ThreadRecord::decode(b"42 1 1 1 9\n", 4095, 0xFFFF), None, "a field more");
        assert_eq!(parse_stat(b"7 (a) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 99 x"), Some(99));
        assert_eq!(parse_stat(b"7 (a) Z 1"), None, "a zombie");
    }
}
