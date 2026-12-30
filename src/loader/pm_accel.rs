// SPDX-License-Identifier: GPL-3.0-or-later

//! Accelerator tables made by the application: `WinCreateAccelTable`,
//! `WinDestroyAccelTable`, `WinCopyAccelTable` and `WinQueryAccelTable`;
//! and their use: `WinSetAccelTable` and `WinTranslateAccel`.
//! Tables live in `WindowManager::accel_tables` beside the ones loaded
//! from `RT_ACCELTABLE` resources (`WinLoadAccelTable`, `FCF_ACCELTABLE`)
//! and are translated the same way (`pm_dialog::accel_matches`).
//!
//! Behaviour follows the PM Reference pages and `<pmwin.h>` (`ACCELTABLE`:
//! `cAccel`, `codepage`, then `ACCEL { fs, key, cmd }`, packed to 2):
//! - `WinCreateAccelTable` makes a table from an `ACCELTABLE` in memory.
//! - `WinCopyAccelTable` copies a table out as an `ACCELTABLE`, at most
//!   `cbCopyMax` bytes; with a NULL buffer it returns the size it needs.
//! - `WinQueryAccelTable` returns the table set for a window
//!   (`NULLHANDLE` = the queue's).
//!
//! Unverified (Warpine's own choices): an unreadable `ACCELTABLE` fails
//! with `PMERR_PARAMETER_OUT_OF_RANGE`; `WinCopyAccelTable` copies the
//! first `cbCopyMax` bytes of the table as it would be laid out (a partial
//! entry is cut, `cAccel` stays the full count); destroying a table that is
//! set for windows takes it from them; a process holds at most
//! `MAX_ACCEL_TABLES` tables (`PMERR_HEAP_OUT_OF_MEMORY` beyond), whose
//! handles wrap and skip the ones in use.

use log::debug;

use super::guest_ptr::GuestPtr;
use super::constants::*;
use super::pm_hook::{QMSG64_WORDS, QMSG_WORDS};
use super::mutex_ext::MutexExt;
use super::pm_dialog::{parse_accel_table, ACCEL_SIZE, AT_HEADER_SIZE};
use super::pm_types::{AccelEntry, WindowManager};
use super::{ApiResult, Loader};
use crate::lx::header::RT_ACCELTABLE;

/// Lay out `entries` as an `ACCELTABLE` of `codepage`.
pub fn serialize_accel_table(entries: &[AccelEntry], codepage: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(AT_HEADER_SIZE + entries.len() * ACCEL_SIZE);
    out.extend_from_slice(&(entries.len().min(u16::MAX as usize) as u16).to_le_bytes());
    out.extend_from_slice(&codepage.to_le_bytes());
    for e in entries.iter().take(u16::MAX as usize) {
        for v in [e.flags, e.key, e.cmd] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    out
}

impl WindowManager {
    /// Register a table of `codepage` and return its handle; 0 when the
    /// process holds `MAX_ACCEL_TABLES` already.
    pub fn create_accel_table(&mut self, entries: Vec<AccelEntry>, codepage: u16) -> u32 {
        let h = self.add_accel_table(entries);
        if h != 0 { self.accel_codepages.insert(h, codepage); }
        h
    }

    /// Destroy table `haccel`, taking it from the windows it was set for.
    /// False when there is no such table.
    pub fn destroy_accel_table(&mut self, haccel: u32) -> bool {
        if self.accel_tables.remove(&haccel).is_none() { return false; }
        self.accel_codepages.remove(&haccel);
        self.window_accel.retain(|_, h| *h != haccel);
        self.queue_accel.retain(|_, h| *h != haccel);
        true
    }

    /// Table `haccel` laid out as an `ACCELTABLE`.
    pub fn accel_table_bytes(&self, haccel: u32) -> Option<Vec<u8>> {
        let entries = self.accel_tables.get(&haccel)?;
        Some(serialize_accel_table(entries, self.accel_codepages.get(&haccel).copied().unwrap_or(0)))
    }

    /// The table set for `hwnd` by `WinSetAccelTable` (0 = the queue's), or 0.
    pub fn window_accel_table(&self, hwnd: u32) -> u32 {
        self.window_accel.get(&hwnd).copied().unwrap_or(0)
    }

    /// The table set for queue `hmq`, or 0.
    pub fn queue_accel_table(&self, hmq: u32) -> u32 {
        self.queue_accel.get(&hmq).copied().unwrap_or(0)
    }
}

impl Loader {
    /// Read the `ACCELTABLE` at `ptr`: its entries and codepage.
    fn read_accel_table(&self, ptr: GuestPtr) -> Option<(Vec<AccelEntry>, u16)> {
        if ptr.is_null() { return None; }
        let count = self.read_at::<u16>(ptr)? as usize;
        let codepage = self.read_at::<u16>(ptr.checked_add(2)?)?;
        // cAccel is a USHORT: at most 64K entries of 6 bytes.
        let data = self.read_bytes_at(ptr, AT_HEADER_SIZE + count * ACCEL_SIZE)?;
        Some((parse_accel_table(&data), codepage))
    }

    /// `WinCreateAccelTable(hab, pAccelTable)` → HACCEL.
    pub(super) fn win_create_accel_table(&self, tid: u32, pacct: GuestPtr) -> ApiResult {
        let Some((entries, codepage)) = self.read_accel_table(pacct) else {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        };
        let h = self.shared.window_mgr.lock_or_recover().create_accel_table(entries, codepage);
        if h == 0 { return self.pm_fail(tid, PMERR_HEAP_OUT_OF_MEMORY); }
        ApiResult::Normal(h)
    }

    /// `WinDestroyAccelTable(haccel)` → BOOL.
    pub(super) fn win_destroy_accel_table(&self, tid: u32, haccel: u32) -> ApiResult {
        if !self.shared.window_mgr.lock_or_recover().destroy_accel_table(haccel) {
            return self.pm_fail(tid, PMERR_INVALID_HACCEL);
        }
        ApiResult::Normal(1)
    }

    /// `WinCopyAccelTable(haccel, pAccelTable, cbCopyMax)` → bytes copied,
    /// or with a NULL `pAccelTable` the size of the table.
    pub(super) fn win_copy_accel_table(&self, tid: u32, haccel: u32, pacct: GuestPtr, cb_max: u32) -> ApiResult {
        let Some(bytes) = self.shared.window_mgr.lock_or_recover().accel_table_bytes(haccel) else {
            return self.pm_fail(tid, PMERR_INVALID_HACCEL);
        };
        if pacct.is_null() { return ApiResult::Normal(bytes.len() as u32); }
        let n = bytes.len().min(cb_max as usize);
        if self.write_bytes_at(pacct, &bytes[..n]).is_none() {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        }
        ApiResult::Normal(n as u32)
    }

    /// `WinQueryAccelTable(hab, hwnd)` → HACCEL (0 when none is set).
    pub(super) fn win_query_accel_table(&self, tid: u32, hwnd: u32) -> ApiResult {
        let Some(wm) = self.checked_hwnd(tid, hwnd, true) else { return ApiResult::Normal(0) };
        ApiResult::Normal(if hwnd == 0 { wm.thread_queue(tid).map_or(0, |q| wm.queue_accel_table(q)) } else { wm.window_accel_table(hwnd) })
    }
}

impl Loader {
    /// WinSetAccelTable: a window's accelerator table, or none.
    pub(super) fn win_set_accel_table(&self, vcpu_id: u32, haccel: u32, hwnd: u32) -> ApiResult {
        debug!("  [VCPU {}] WinSetAccelTable haccel={} hwnd={}", vcpu_id, haccel, hwnd);
        // Checked and acted on under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(vcpu_id, hwnd, true) else { return ApiResult::Normal(0); };
        if haccel != 0 && wm.accel_table(haccel).is_none() {
            drop(wm);
            return self.pm_fail(vcpu_id, PMERR_INVALID_HACCEL);
        }
        if hwnd != 0 {
            wm.set_window_accel(hwnd, haccel);
            return ApiResult::Normal(1);
        }
        // The queue's of the calling thread.
        let Some(hmq) = wm.thread_queue(vcpu_id) else {
            drop(wm);
            return self.pm_fail(vcpu_id, PMERR_NO_MSG_QUEUE);
        };
        wm.set_queue_accel(hmq, haccel);
        ApiResult::Normal(1)
    }

    /// The message accelerator `entry` stands for, in frame `frame`: its
    /// command, or `WM_NULL` when the menu item with that command is
    /// disabled (`WinTranslateAccel`).
    pub(super) fn accel_command(&self, frame: u32, entry: &AccelEntry) -> (u32, u32, u32) {
        let (msg, mp1, mp2) = super::pm_dialog::accel_message(entry);
        let menu = self.frame_menu_bar(frame);
        let wm = self.shared.window_mgr.lock_or_recover();
        let disabled = if msg == WM_SYSCOMMAND {
            wm.system_menu_attr(frame, mp1) & MIA_DISABLED != 0
        } else {
            menu.and_then(|m| wm.get_window(m)).is_some_and(|m| has_disabled_item(&m.menu_items, mp1 & 0xFFFF, false))
        };
        if disabled { (WM_NULL, 0, 0) } else { (msg, mp1, mp2) }
    }

    /// The windows that are asked `WM_TRANSLATEACCEL` for a key of `hwnd`,
    /// with their procedures: those of the program's among the window, its
    /// parents and the frame they lie in ("passed to its parent, which
    /// passes it to its parent, until a frame window is reached"). And
    /// whether the frame is among them, whose procedure then has the word.
    fn accel_askers(&self, hwnd: u32) -> (Vec<(u32, u32)>, bool) {
        let wm = self.shared.window_mgr.lock_or_recover();
        let frame = wm.find_frame_for_hwnd(hwnd);
        let (mut asked, mut at) = (Vec::new(), hwnd);
        for _ in 0..MAX_ASKED_PARENTS {
            let Some(w) = wm.get_window(at) else { break };
            let pfn = wm.own_proc(at);
            if pfn != 0 { asked.push((pfn, at)); }
            if at == frame { return (asked, pfn != 0); }
            at = w.parent;
        }
        (asked, false)
    }

    /// Whether key message `msg` is put to the program's windows before
    /// Warpine looks for an accelerator: not while a menu has the keys.
    pub(super) fn asks_for_accelerator(&self, msg: &super::pm_types::OS2Message) -> bool {
        if msg.msg != WM_CHAR { return false; }
        let frame = self.shared.window_mgr.lock_or_recover().find_frame_for_hwnd(msg.hwnd);
        self.frame_menu_bar(frame).is_none_or(|m| self.menu_mode(m).is_none()) && !self.accel_askers(msg.hwnd).0.is_empty()
    }

    /// The key message in the `QMSG` at `pqmsg`, read by `WinGetMsg` or
    /// `WinPeekMsg` (`peek`) on thread `tid`, put to its windows as
    /// `WM_TRANSLATEACCEL`: the first that answers TRUE has translated or
    /// kept it. `None` when no procedure of the program is to be asked.
    pub(super) fn accelerator_chain(&self, tid: u32, pqmsg: u32, peek: bool) -> Option<ApiResult> {
        use super::pm_hook::{CallChain, CallStep, ChainThen};
        let msg = self.read_qmsg(pqmsg);
        if !self.asks_for_accelerator(&msg) { return None; }
        let (asked, frame_too) = self.accel_askers(msg.hwnd);
        let steps = asked.into_iter().map(|(pfn, hwnd)| CallStep::ask_qmsg(pfn, hwnd, WM_TRANSLATEACCEL, pqmsg)).collect();
        Some(self.start_chain(CallChain::new(tid, steps, false, ChainThen::Accelerator { pqmsg, peek, frame_too })))
    }

    /// `WinDefWindowProc` for a frame's accelerator messages: `None` for
    /// another message or window. `WM_TRANSLATEACCEL` translates the
    /// `QMSG` at `mp1` by the frame's, the queue's and the system's tables.
    pub(super) fn accel_default(&self, tid: u32, hwnd: u32, msg: u32, mp1: u32) -> Option<ApiResult> {
        use super::guest_ptr::GuestPtr;
        if !matches!(msg, WM_TRANSLATEACCEL | WM_QUERYACCELTABLE | WM_SETACCELTABLE) { return None; }
        if !self.shared.window_mgr.lock_or_recover().is_frame(hwnd) { return Some(ApiResult::Normal(0)); }
        match msg {
            WM_QUERYACCELTABLE => return Some(self.win_query_accel_table(tid, hwnd)),
            WM_SETACCELTABLE => return Some(self.win_set_accel_table(tid, mp1, hwnd)),
            _ => {}
        }
        // At the program's width: hwnd, msg, then mp1 and mp2.
        let at: GuestPtr = super::we_exec::message_pointer(1, mp1);
        let words = if self.is_we() { QMSG64_WORDS } else { QMSG_WORDS };
        let read = self.read_bytes_at(at, words * 4)?;
        let mut w: Vec<u32> = read.as_chunks().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        let (a, b) = if self.is_we() { (2, 4) } else { (2, 3) };
        if w[1] != WM_CHAR { return Some(ApiResult::Normal(0)); }
        let Some(m) = self.translate_accelerator(w[0], w[a], w[b]) else { return Some(ApiResult::Normal(0)) };
        if self.is_we() { (w[3], w[5]) = (0, 0); }
        (w[0], w[1], w[a], w[b]) = (m.hwnd, m.msg, m.mp1, m.mp2);
        let out: Vec<u8> = w.iter().flat_map(|v| v.to_le_bytes()).collect();
        Some(ApiResult::Normal(self.write_bytes_at(at, &out).is_some() as u32))
    }

    /// WinTranslateAccel: a WM_CHAR in *pqmsg that is a key of table `haccel`
    /// becomes the command it stands for, addressed to `hwnd`.
    pub(super) fn win_translate_accel(&self, vcpu_id: u32, hwnd: u32, haccel: u32, pqmsg: u32) -> ApiResult {
        // check only: the message is read from guest memory and its
        // command written there; the window itself is not used.
        if !self.pm_check_hwnd(vcpu_id, hwnd, false) { return ApiResult::Normal(0); }
        if pqmsg == 0 { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS); }
        // NULLHANDLE: the current tables, the window's, then the queue's.
        if haccel != 0 && self.shared.window_mgr.lock_or_recover().accel_table(haccel).is_none() { return self.pm_fail(vcpu_id, PMERR_INVALID_HACCEL); }
        if self.guest_read::<u32>(pqmsg.wrapping_add(4)) != Some(WM_CHAR) { return ApiResult::Normal(0); }
        let mp1 = self.guest_read::<u32>(pqmsg.wrapping_add(8)).unwrap_or(0);
        let mp2 = self.guest_read::<u32>(pqmsg.wrapping_add(12)).unwrap_or(0);
        let (entry, frame) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let tables = if haccel != 0 { [wm.accel_table(haccel), None] } else {
                [wm.accel_table_of(hwnd), wm.thread_queue(vcpu_id).and_then(|q| wm.accel_table_of_queue(q))]
            };
            (tables.into_iter().flatten().flat_map(|t| t.iter()).find(|e| super::pm_dialog::accel_matches(e, mp1, mp2)).cloned(),
             wm.find_frame_for_hwnd(hwnd))
        };
        let Some(entry) = entry else { return ApiResult::Normal(0) };
        let (msg, mp1, mp2) = self.accel_command(frame, &entry);
        // The QMSG's hwnd, msg, mp1 and mp2, rewritten in one piece.
        let out: Vec<u8> = [hwnd, msg, mp1, mp2].iter().flat_map(|v| v.to_le_bytes()).collect();
        if self.guest_write_bytes(pqmsg, &out).is_none() {
            return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
        }
        ApiResult::Normal(1)
    }

    /// Load accelerator table `id` (RT_ACCELTABLE) of module `hmod` and
    /// return its handle, or `None` without such a resource.
    pub(super) fn load_accel_table(&self, hmod: u32, id: u32) -> Option<u32> {
        let (addr, size) = self.shared.resource_mgr.lock_or_recover().find(hmod, RT_ACCELTABLE, id as u16)?;
        let data = self.guest_read_bytes(addr, size as usize)?;
        let entries = super::pm_dialog::parse_accel_table(&data);
        debug!("  WinLoadAccelTable id={}: {} entries", id, entries.len());
        // ACCELTABLE.codepage follows cAccel.
        let codepage = data.get(2..4).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]));
        Some(self.shared.window_mgr.lock_or_recover().create_accel_table(entries, codepage))
    }
}

/// How many windows above the one with the focus are asked
/// `WM_TRANSLATEACCEL` at most.
const MAX_ASKED_PARENTS: usize = 64;

/// Whether the item with command `id` in `items`, submenus included, is
/// disabled, itself or by a submenu it lies in (`under`).
fn has_disabled_item(items: &[super::pm_types::MenuItem], id: u32, under: bool) -> bool {
    items.iter().any(|i| {
        let off = under || i.attr & MIA_DISABLED != 0;
        (off && u32::from(i.id) == id) || has_disabled_item(&i.children, id, off)
    })
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{ORD_WIN_TRANSLATE_ACCEL, call_pmwin, f3_press, minmax_window, read_qmsg};
    use super::*;
    use super::super::pm_error::error_id;
    use super::super::vm_backend::mock::MockVcpu;

    const ORD_WIN_COPY_ACCEL_TABLE: u32 = 709;
    const ORD_WIN_CREATE_ACCEL_TABLE: u32 = 713;
    const ORD_WIN_DESTROY_ACCEL_TABLE: u32 = 723;
    const ORD_WIN_GET_LAST_ERROR: u32 = 753;
    const ORD_WIN_QUERY_ACCEL_TABLE: u32 = 798;
    const ORD_WIN_SET_ACCEL_TABLE: u32 = 850;
    const BUF: u32 = 0x2000;
    const OUT: u32 = 0x3000;

    fn call(loader: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
        match loader.handle_pmwin_call(&mut vcpu, 0, ordinal) {
            ApiResult::Normal(v) => v,
            other => panic!("PMWIN ordinal {} returned {:?}", ordinal, other),
        }
    }

    fn table() -> Vec<AccelEntry> {
        vec![
            AccelEntry { flags: AF_VIRTUALKEY, key: VK_F3 as u16, cmd: 300 },
            AccelEntry { flags: AF_CHAR | AF_CONTROL, key: b'S' as u16, cmd: 301 },
        ]
    }

    #[test]
    fn serialized_tables_parse_back() {
        let bytes = serialize_accel_table(&table(), 850);
        assert_eq!(bytes.len(), AT_HEADER_SIZE + 2 * ACCEL_SIZE);
        assert_eq!(&bytes[..4], &[2, 0, 0x52, 0x03]);
        assert_eq!(parse_accel_table(&bytes), table());
    }

    #[test]
    fn create_copy_query_and_destroy() {
        let loader = Loader::new_mock();
        call(&loader, super::super::pm_win::tests::ORD_WIN_CREATE_MSG_QUEUE, &[MOCK_HAB, 0]);
        loader.guest_write_bytes(BUF, &serialize_accel_table(&table(), 437)).unwrap();
        let h = call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]);
        assert_ne!(h, 0);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().accel_table(h), Some(&table()));
        // The size, then a full and a cut copy.
        let size = (AT_HEADER_SIZE + 2 * ACCEL_SIZE) as u32;
        assert_eq!(call(&loader, ORD_WIN_COPY_ACCEL_TABLE, &[h, 0, 0]), size);
        assert_eq!(call(&loader, ORD_WIN_COPY_ACCEL_TABLE, &[h, OUT, 1000]), size);
        assert_eq!(loader.guest_read_bytes(OUT, size as usize).unwrap(), serialize_accel_table(&table(), 437));
        loader.guest_write_bytes(OUT, &[0xEE; 16]).unwrap();
        assert_eq!(call(&loader, ORD_WIN_COPY_ACCEL_TABLE, &[h, OUT, 6]), 6);
        assert_eq!(loader.guest_read::<u8>(OUT + 6), Some(0xEE), "nothing past cbCopyMax");
        // Set for the queue and queried back; destroying takes it away.
        assert_eq!(call(&loader, ORD_WIN_SET_ACCEL_TABLE, &[MOCK_HAB, h, 0]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_ACCEL_TABLE, &[MOCK_HAB, 0]), h);
        assert_eq!(call(&loader, ORD_WIN_DESTROY_ACCEL_TABLE, &[h]), 1);
        assert_eq!(call(&loader, ORD_WIN_QUERY_ACCEL_TABLE, &[MOCK_HAB, 0]), 0);
        assert_eq!(call(&loader, ORD_WIN_DESTROY_ACCEL_TABLE, &[h]), 0);
        assert_eq!(call(&loader, ORD_WIN_GET_LAST_ERROR, &[MOCK_HAB]), error_id(SEVERITY_ERROR, PMERR_INVALID_HACCEL));
        assert_eq!(call(&loader, ORD_WIN_COPY_ACCEL_TABLE, &[h, 0, 0]), 0);
    }

    /// Code review 2026-12-04: tables were never bounded and their handle
    /// counter overflowed. A process now holds at most MAX_ACCEL_TABLES;
    /// handles wrap past u32::MAX and skip the ones in use.
    #[test]
    fn tables_are_bounded_and_handles_wrap_past_those_in_use() {
        use super::super::pm_types::MAX_ACCEL_TABLES;
        let loader = Loader::new_mock();
        loader.guest_write_bytes(BUF, &serialize_accel_table(&table(), 437)).unwrap();
        let first = call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]);
        for _ in 1..MAX_ACCEL_TABLES {
            assert_ne!(call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]), 0);
        }
        assert_eq!(call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]), 0, "full");
        assert_eq!(call(&loader, ORD_WIN_GET_LAST_ERROR, &[MOCK_HAB]), error_id(SEVERITY_ERROR, PMERR_HEAP_OUT_OF_MEMORY));
        assert_eq!(call(&loader, ORD_WIN_DESTROY_ACCEL_TABLE, &[first + 1]), 1);
        // The counter at the top: the next handle is u32::MAX, then it
        // wraps and skips `first`, still in use.
        loader.shared.window_mgr.lock_or_recover().next_haccel = u32::MAX;
        assert_eq!(call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]), u32::MAX);
        assert_eq!(call(&loader, ORD_WIN_DESTROY_ACCEL_TABLE, &[first + 2]), 1);
        assert_eq!(call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]), first + 1, "wrapped past `first`");
    }

    #[test]
    fn hostile_tables_fail_safely() {
        let loader = Loader::new_mock();
        assert_eq!(call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, 0]), 0);
        assert_eq!(call(&loader, ORD_WIN_GET_LAST_ERROR, &[MOCK_HAB]),
                   error_id(SEVERITY_ERROR, PMERR_PARAMETER_OUT_OF_RANGE));
        // A count running past the end of guest memory.
        let near_end = loader.shared.guest_mem.size() as u32 - 8;
        loader.guest_write::<u16>(near_end, 0xFFFF).unwrap();
        assert_eq!(call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, near_end]), 0);
        // An empty table is a table.
        loader.guest_write_bytes(BUF, &[0, 0, 0, 0]).unwrap();
        let h = call(&loader, ORD_WIN_CREATE_ACCEL_TABLE, &[MOCK_HAB, BUF]);
        assert_ne!(h, 0);
        assert_eq!(call(&loader, ORD_WIN_COPY_ACCEL_TABLE, &[h, 0, 0]), AT_HEADER_SIZE as u32);
        // A copy to an unwritable buffer fails.
        assert_eq!(call(&loader, ORD_WIN_COPY_ACCEL_TABLE, &[h, 0xFFFF_FFFE, 100]), 0);
        assert_eq!(call(&loader, ORD_WIN_QUERY_ACCEL_TABLE, &[MOCK_HAB, 0xDEAD]), 0);
    }

    /// WinTranslateAccel uses the table it is given and the window it names.
    #[test]
    fn test_win_translate_accel_rewrites_the_message() {
        use super::super::constants::*;
        use super::super::pm_types::AccelEntry;
        let loader = Loader::new_mock();
        let haccel = loader.shared.window_mgr.lock_or_recover()
            .add_accel_table(vec![AccelEntry { flags: AF_VIRTUALKEY | AF_HELP, key: VK_F3 as u16, cmd: 5 }]);
        let (mp1, mp2) = f3_press();
        let pqmsg = 0x13200;
        for (o, v) in [(0, 0x55), (4, WM_CHAR), (8, mp1), (12, mp2)] {
            loader.guest_write::<u32>(pqmsg + o, v).unwrap();
        }
        let mut vcpu = MockVcpu::new();
        // A window of the session (round three: a window that is none fails).
        let (_, w) = minmax_window(&loader);
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, 0x66, haccel, pqmsg]), 0,
                   "no such window");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, w, haccel + 1, pqmsg]), 0,
                   "unknown table");
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, w, haccel, pqmsg]), 1);
        assert_eq!(read_qmsg(&loader, pqmsg), (w, WM_HELP, 5, CMDSRC_ACCELERATOR));
        assert_eq!(call_pmwin(&loader, &mut vcpu, ORD_WIN_TRANSLATE_ACCEL, &[0, w, haccel, pqmsg]), 0,
                   "no longer a WM_CHAR");
    }
}
