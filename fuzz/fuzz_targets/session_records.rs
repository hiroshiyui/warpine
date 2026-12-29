// SPDX-License-Identifier: GPL-3.0-or-later
//! The session's shared records (src/loader/session_records.rs), which
//! other processes write: a named queue's request on the owner's socket, a
//! thread directory's record, a `/proc/<pid>/stat` line, a shared
//! semaphore's slot (round four), the shared-memory table, the queue table
//! the tree table (round seven K2), the table of related sessions and the service manager's record. What parses must
//! encode back to bytes that parse to the same record, within its bounds.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/session_records.rs"]
#[allow(dead_code)]
mod session_records;

use session_records::*;

const MAX_THREADS: u32 = 4095;
const MAX_PROCESS_ID: u32 = 0xFFFF;
/// The loader's bounds (`shared_arena.rs`): a 32 MB arena, any flag.
const ARENA: ArenaBounds = ArenaBounds { arena_size: 0x0200_0000, flags: u32::MAX, max_pid: MAX_PROCESS_ID };
/// A package ID's longest (`wap::manifest::MAX_ID`).
const MAX_ID: usize = 64;

fuzz_target!(|data: &[u8]| {
    if let Some(r) = QueueRequest::decode(data) {
        assert_eq!(QueueRequest::decode(&r.encode()), Some(r.clone()), "round trip");
        assert!(valid_queue_name(&r.name) && [OP_WRITE, OP_QUERY].contains(&r.op));
    }
    if let Some(r) = ThreadRecord::decode(data, MAX_THREADS, MAX_PROCESS_ID) {
        assert_eq!(ThreadRecord::decode(r.encode().as_bytes(), MAX_THREADS, MAX_PROCESS_ID), Some(r), "round trip");
        assert!(r.pid != 0 && r.pid <= PID_MAX && r.threads <= MAX_THREADS && r.os2pid <= MAX_PROCESS_ID);
    }
    let _ = parse_stat(data);
    // The service manager's record (ADR-0223).
    if let Some(r) = std::str::from_utf8(data).ok().and_then(ServiceRecord::parse) {
        assert_eq!(ServiceRecord::parse(&r.text()), Some(r.clone()), "round trip");
        assert!(r.services.len() <= MAX_SERVICE_ENTRIES && r.services.iter().all(|s| !s.name.is_empty()));
    }
    let _ = parse_stat_parent(data);
    // A slot: the segment's 4 KB, from whatever the input gives (zeros past it).
    let mut slot = [0u8; SLOT_BYTES];
    let n = data.len().min(SLOT_BYTES);
    slot[..n].copy_from_slice(&data[..n]);
    if let Some(s) = Slot::decode(&slot) {
        assert_eq!(Slot::decode(&s.encode()), Some(s.clone()), "slot round trip");
        assert!(!s.openers.is_empty() && s.openers.len() <= MAX_OPENERS);
        if let Some(name) = &s.name { assert!(valid_name(name)); }
    }
    // The shared-memory table: what it keeps encodes to a table that
    // reads back the same, blocks within the arena, apart, named once.
    let t = ArenaTable::decode(data, &ARENA);
    assert_eq!(ArenaTable::decode(&t.encode(), &ARENA), t, "arena table round trip");
    assert!(t.blocks.len() <= MAX_SHARED_BLOCKS);
    for w in t.blocks.windows(2) { assert!(w[0].offset + w[0].size <= w[1].offset, "apart, in order"); }
    for b in &t.blocks {
        assert!(!b.holders.is_empty() && b.holders.len() <= MAX_HOLDERS && b.read_only.iter().all(|p| b.holders.contains(p)));
        if let Some(n) = &b.name { assert!(valid_shmem_name(n)); }
    }
    // The queue table and the tree table.
    let q = parse_queue_table(data, MAX_ID);
    assert_eq!(parse_queue_table(&format_queue_table(&q), MAX_ID), q, "queue table round trip");
    assert!(q.len() <= MAX_TABLE_QUEUES && q.iter().all(|e| valid_queue_name(&e.name) && e.package.len() <= MAX_ID));
    let tree = parse_tree_table(data);
    assert_eq!(parse_tree_table(&format_tree_table(&tree)), tree, "tree table round trip");
    assert!(tree.len() <= MAX_TREE_LINES);
    // The table of related sessions (`sessions.rs`).
    let related = parse_session_table(data);
    let text = format_session_table(&related);
    assert_eq!(parse_session_table(&text), related, "session table round trip");
    assert!(related.len() <= MAX_SESSION_LINES && text.len() <= MAX_SESSION_LINES * MAX_SESSION_LINE);
});
