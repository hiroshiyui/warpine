// SPDX-License-Identifier: GPL-3.0-or-later
//
//! OS/2 1.x queues (QUECALLS 1–8), the NLS calls `DosCaseMap` (NLS 1),
//! `DosGetCollate` (NLS 2) and `DosGetCtryInfo` (NLS 3), and `DosSetCp`
//! (153) / `DosSetProcCp` (164) for NE programs.
//!
//! Prototypes and structures from Open Watcom's 16-bit `bsedos.h`; the
//! 32-bit calls do the work. Queue handles fit a USHORT; a writer's element
//! is its far pointer made flat (the 32-bit queue copies it), and a reader
//! gets the element in a 16-bit segment of its own (`DosAllocSeg`'s), as a
//! far pointer; `QUEUERESULT` is two USHORTs (process, event code).
//! `COUNTRYCODE` is two USHORTs, and the 16-bit `COUNTRYINFO` has USHORT
//! `country`, `codepage` and `fsDateFmt` before the 32-bit layout's rest.
//!
//! Warpine's own (unverified): a read or peeked element's segment is the
//! reader's to free (`DosFreeSeg`); `DosSetCp` sets the process's code page
//! as `DosSetProcCp` does.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ne_file16::{NeArgs, S_BUF, S_OUT1, S_OUT2};

/// The 16-bit `COUNTRYINFO` (38 bytes) and the 32-bit one (44).
const COUNTRYINFO16: usize = 38;
const COUNTRYINFO32: u32 = 44;
/// The 32-bit layout's fields after its three ULONGs.
const CTRY_REST: usize = 32;

impl super::Loader {
    /// A 16-bit `COUNTRYCODE` at `p` as a 32-bit one at `to` (0 stays 0).
    fn country_code32(&self, p: u32, to: u32) -> u32 {
        if p == 0 { return 0; }
        let (c, cp) = (self.guest_read::<u16>(p).unwrap_or(0), self.guest_read::<u16>(p + 2).unwrap_or(0));
        let _ = self.guest_write::<u32>(to, u32::from(c));
        let _ = self.guest_write::<u32>(to + 4, u32::from(cp));
        to
    }

    /// After a 32-bit queue read or peek into the scratch block (data
    /// pointer at `S_OUT1`, count at `S_OUT2`, `REQUESTDATA` at `S_BUF`,
    /// priority at `S_BUF + 8`): the element in a segment of its own and
    /// the 16-bit results.
    fn queue_result16(&self, s: u32, p_req: u32, p_cb: u32, pp_buf: u32, p_pri: u32) -> u32 {
        let flat = self.guest_read::<u32>(s + S_OUT1).unwrap_or(0);
        let len = self.guest_read::<u32>(s + S_OUT2).unwrap_or(0);
        let data = self.guest_read_bytes(flat, len as usize).unwrap_or_default();
        self.shared.mem_mgr.lock_or_recover().free(flat);
        // The segment for the element (at least one byte).
        let rc = self.dos_alloc_seg16(len.max(1) as u16, s + S_BUF + 12, 0);
        if rc != NO_ERROR { return rc; }
        let sel = self.guest_read::<u16>(s + S_BUF + 12).unwrap_or(0);
        let _ = self.guest_write_bytes(self.gdt_entry_base(sel), &data);
        if pp_buf != 0 { let _ = self.guest_write::<u32>(pp_buf, u32::from(sel) << 16); }
        self.put16(p_cb, len);
        if p_req != 0 {
            let pid = self.guest_read::<u32>(s + S_BUF).unwrap_or(0);
            let event = self.guest_read::<u32>(s + S_BUF + 4).unwrap_or(0);
            let _ = self.guest_write::<u16>(p_req, pid as u16);
            let _ = self.guest_write::<u16>(p_req + 2, event as u16);
        }
        if p_pri != 0 { let _ = self.guest_write::<u8>(p_pri, self.guest_read::<u8>(s + S_BUF + 8).unwrap_or(0)); }
        NO_ERROR
    }

    /// Run QUECALLS ordinal `ord`; `None` when it is not one.
    pub(crate) fn ne_queue_call(&self, ord: u32, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosReadQueue(HQUEUE, PQUEUERESULT, PUSHORT, PULONG, USHORT elem,
            // UCHAR wait, PBYTE pri, HSEM)
            1 => {
                let (p_pri, wait, elem, pp_buf, p_cb, p_req, hq) = (a.far(4), a.w(8), a.w(10), a.far(12), a.far(16), a.far(20), a.w(24));
                self.with_scratch(|s| {
                    let rc = self.dos_read_queue(u32::from(hq), s + S_BUF, s + S_OUT2, s + S_OUT1, u32::from(elem), u32::from(wait & 0xFF), s + S_BUF + 8, 0);
                    if rc != NO_ERROR { return rc; }
                    self.queue_result16(s, p_req, p_cb, pp_buf, p_pri)
                })?
            }
            // DosPurgeQueue(HQUEUE) / DosCloseQueue(HQUEUE)
            2 => { self.dos_purge_queue(u32::from(a.w(0))); NO_ERROR }
            3 => self.dos_close_queue(u32::from(a.w(0))),
            // DosQueryQueue(HQUEUE, PUSHORT)
            4 => {
                let (p, hq) = (a.far(0), a.w(4));
                self.with_scratch(|s| {
                    let rc = self.dos_query_queue(u32::from(hq), s + S_OUT1);
                    if rc == NO_ERROR { self.narrow16(s + S_OUT1, p); }
                    rc
                })?
            }
            // DosPeekQueue(HQUEUE, PQUEUERESULT, PUSHORT, PULONG, PUSHORT elem,
            // UCHAR wait, PBYTE pri, ULONG sem)
            5 => {
                let (p_pri, wait, p_elem, pp_buf, p_cb, p_req, hq) = (a.far(4), a.w(8), a.far(10), a.far(14), a.far(18), a.far(22), a.w(26));
                self.with_scratch(|s| {
                    let after = if p_elem != 0 { self.guest_read::<u16>(p_elem).unwrap_or(0) } else { 0 };
                    let _ = self.guest_write::<u32>(s + S_BUF + 16, u32::from(after));
                    let rc = self.dos_peek_queue(u32::from(hq), s + S_BUF, s + S_OUT2, s + S_OUT1, s + S_BUF + 16, u32::from(wait & 0xFF), s + S_BUF + 8);
                    if rc != NO_ERROR { return rc; }
                    self.narrow16(s + S_BUF + 16, p_elem);
                    self.queue_result16(s, p_req, p_cb, pp_buf, p_pri)
                })?
            }
            // DosWriteQueue(HQUEUE, USHORT req, USHORT cb, PBYTE, UCHAR pri)
            6 => self.dos_write_queue(u32::from(a.w(10)), u32::from(a.w(8)), u32::from(a.w(6)), a.far(2), u32::from(a.w(0) & 0xFF)),
            // DosOpenQueue(PUSHORT ppid, PHQUEUE, PSZ)
            7 => {
                let (name, p_hq, p_pid) = (a.far(0), a.far(4), a.far(8));
                self.with_scratch(|s| {
                    let rc = self.dos_open_queue(s + S_OUT2, s + S_OUT1, name);
                    if rc == NO_ERROR {
                        self.narrow16(s + S_OUT1, p_hq);
                        self.put16(p_pid, self.shared.process_id());
                    }
                    rc
                })?
            }
            // DosCreateQueue(PHQUEUE, USHORT priority, PSZ)
            8 => {
                let (name, prio, p_hq) = (a.far(0), a.w(4), a.far(6));
                self.with_scratch(|s| {
                    let rc = self.dos_create_queue(s + S_OUT1, u32::from(prio), name);
                    if rc == NO_ERROR { self.narrow16(s + S_OUT1, p_hq); }
                    rc
                })?
            }
            _ => return None,
        };
        Some(rc)
    }

    /// Run NLS ordinal `ord` 1–3; `None` for another.
    pub(crate) fn ne_nls_call(&self, ord: u32, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosCaseMap(USHORT len, PCOUNTRYCODE, PCHAR)
            1 => self.dos_map_case(u32::from(a.w(8)), 0, a.far(0)),
            // DosGetCollate(USHORT len, PCOUNTRYCODE, PCHAR, PUSHORT)
            2 => {
                let (p_len, buf, pcc, len) = (a.far(0), a.far(4), a.far(8), a.w(12));
                self.with_scratch(|s| {
                    let cc = self.country_code32(pcc, s + S_BUF);
                    let rc = self.dos_query_collate(u32::from(len), cc, buf, s + S_OUT1);
                    if rc == NO_ERROR { self.narrow16(s + S_OUT1, p_len); }
                    rc
                })?
            }
            // DosGetCtryInfo(USHORT len, PCOUNTRYCODE, PCOUNTRYINFO, PUSHORT)
            3 => {
                let (p_len, pci, pcc, len) = (a.far(0), a.far(4), a.far(8), a.w(12));
                self.with_scratch(|s| {
                    let cc = self.country_code32(pcc, s + S_BUF + 64);
                    let rc = self.dos_query_ctry_info(COUNTRYINFO32, cc, s + S_BUF, s + S_OUT1);
                    if rc != NO_ERROR { return rc; }
                    let Some(info) = self.guest_read_bytes(s + S_BUF, COUNTRYINFO32 as usize) else { return ERROR_INVALID_PARAMETER };
                    let word = |i: usize| (u32::from_le_bytes([info[i], info[i + 1], info[i + 2], info[i + 3]]) as u16).to_le_bytes();
                    let out = [word(0).as_slice(), &word(4), &word(8), &info[12..12 + CTRY_REST]].concat();
                    debug_assert_eq!(out.len(), COUNTRYINFO16);
                    let n = out.len().min(usize::from(len));
                    if pci == 0 || self.guest_write_bytes(pci, &out[..n]).is_none() { return ERROR_INVALID_PARAMETER; }
                    self.put16(p_len, n as u32);
                    if n < out.len() { ERROR_NLS_TABLE_TRUNCATED } else { NO_ERROR }
                })?
            }
            _ => return None,
        };
        Some(rc)
    }

    /// `DosSetCp` (153) / `DosSetProcCp` (164): (USHORT cp, USHORT reserved).
    pub(crate) fn ne_cp_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        match ord {
            153 | 164 => Some(self.dos_set_process_cp(u32::from(a.w(2)))),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn country_info_narrows_its_first_three_fields() {
        let l = super::super::Loader::new_mock();
        l.set_ldt_tile(0x0003_0000, 0xFFFF, false);
        let far = |addr: u32| [(addr & 0xFFFF) as u16, ldt_selector(addr)];
        let (info, len) = (far(0x0003_0100), far(0x0003_0200));
        let words = [len[0], len[1], info[0], info[1], 0, 0, 64];
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        l.guest_write_bytes(0x5000, &bytes).unwrap();
        assert_eq!(l.ne_nls_call(3, &NeArgs { loader: &l, base: 0x5000 }), Some(NO_ERROR));
        assert_eq!(l.guest_read::<u16>(0x0003_0200), Some(COUNTRYINFO16 as u16));
        assert_eq!(l.guest_read::<u16>(0x0003_0100), Some(l.shared.locale.country as u16), "country, a USHORT");
    }
}
