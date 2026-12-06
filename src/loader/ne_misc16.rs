// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The rest of OS/2 1.x's file and device calls for NE programs:
//! `DosReadAsync` (149) / `DosWriteAsync` (150), suballocation (`DosSubSet`
//! 146, `DosSubAlloc` 147, `DosSubFree` 148), `DosFileIO` (186),
//! `DosDevIOCtl` (53) / `DosDevIOCtl2` (99), `DosDevConfig` (52),
//! `DosPhysicalDisk` (129), `DosQFSAttach` (182), `DosFSAttach` (181),
//! `DosFSCtl` (183), `DosSetVec` (89), `DosR2StackRealloc` (160).
//!
//! Prototypes from Open Watcom's 16-bit `bsedos.h`; the 32-bit calls do the
//! work. A suballocated segment is a 32-bit pool at the segment's base
//! (`suballoc.rs`; `DosSubSet` flag 1 initialises, 0 grows); offsets are
//! from the segment's start. `DosQFSAttach` answers with the 1.x
//! `FSQBUFFER` (each name with its length before it).
//!
//! Warpine's own (unverified): `DosReadAsync` / `DosWriteAsync` do the I/O
//! at once, then store the error and count and clear the RAM semaphore;
//! `DosDevIOCtl` answers as the 32-bit call does; `DosPhysicalDisk`
//! function 1 counts 0 partitionable disks, other functions
//! `ERROR_INVALID_FUNCTION`; `DosFSAttach` and `DosFSCtl` are
//! `ERROR_NOT_SUPPORTED` (Warpine's drives are host directories); `DosSetVec`
//! records the routine and returns the previous one but never calls it;
//! `DosR2StackRealloc` succeeds (no ring-2 code runs).

use super::constants::*;
use super::fileio16::{parse_file_io, FileIoCmd};
use super::mutex_ext::MutexExt;
use super::ne_file16::{NeArgs, S_BUF, S_BUF_LEN, S_OUT1};

const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_BUFFER_OVERFLOW: u32 = 111;
/// `DosPhysicalDisk` function 1: the number of partitionable disks.
const INFO_COUNT_PARTITIONABLE_DISKS: u16 = 1;
/// `DosSubSet`'s flag: 1 initialises the segment, 0 grows it.
const SUBSET_INIT: u16 = 1;
/// A `DosFileIO` command list at most.
const MAX_FILE_IO: usize = 64 * 1024;

impl super::Loader {
    /// A segment's base for suballocation (`None`: no such selector).
    fn seg_base16(&self, sel: u16) -> Option<u32> {
        self.gdt_segment(sel).map(|s| s.base as u32)
    }

    /// `DosReadAsync` / `DosWriteAsync`: the I/O now, then the RAM
    /// semaphore cleared.
    fn async_io16(&self, write: bool, a: &NeArgs) -> u32 {
        let (p_count, cb, buf, p_err, hsem, hf) = (a.far(0), a.w(4), a.far(6), a.far(10), a.d(14), a.w(18));
        let rc = self.with_scratch(|s| {
            let rc = if write {
                self.dos_write(u32::from(hf), buf, u32::from(cb), s + S_OUT1)
            } else {
                self.dos_read(u32::from(hf), buf, u32::from(cb), s + S_OUT1)
            };
            self.narrow16(s + S_OUT1, p_count);
            rc
        }).unwrap_or(ERROR_NOT_ENOUGH_MEMORY);
        if p_err != 0 { let _ = self.guest_write::<u16>(p_err, rc as u16); }
        // The RAM semaphore (a far pointer) is clear once the I/O is done.
        let (sel, off) = ((hsem >> 16) as u16, hsem & 0xFFFF);
        if sel & !3 != 0 {
            let _ = self.guest_write::<u32>(self.gdt_entry_base(sel).wrapping_add(off), 0);
            self.shared.sem16.notify();
        }
        NO_ERROR
    }

    /// `DosFileIO(HFILE, PBYTE cmds, USHORT cb, PLONG pErrOffset)`.
    fn file_io16(&self, hf: u16, cmds: u32, cb: u16, p_err: u32) -> u32 {
        let Some(list) = self.guest_read_bytes(cmds, usize::from(cb).min(MAX_FILE_IO)) else { return ERROR_INVALID_PARAMETER };
        let parsed = match parse_file_io(&list) {
            Ok(c) => c,
            Err(at) => { let _ = self.guest_write::<u32>(p_err, at as u32); return ERROR_INVALID_PARAMETER; }
        };
        let hf = u32::from(hf);
        for (at, cmd) in parsed {
            let rc = self.with_scratch(|s| match &cmd {
                FileIoCmd::Lock { timeout, ranges } => {
                    for &(_, start, len) in ranges {
                        let lock = [start.to_le_bytes(), len.to_le_bytes()].concat();
                        let _ = self.guest_write_bytes(s.wrapping_add(S_BUF), &[[0u8; 8].as_slice(), &lock].concat());
                        let rc = self.dos_set_file_locks(hf, s + S_BUF, s + S_BUF + 8, *timeout, 0);
                        if rc != NO_ERROR { return rc; }
                    }
                    NO_ERROR
                }
                FileIoCmd::Unlock { ranges } => {
                    for &(start, len) in ranges {
                        let unlock = [start.to_le_bytes(), len.to_le_bytes()].concat();
                        let _ = self.guest_write_bytes(s.wrapping_add(S_BUF), &[unlock.as_slice(), &[0u8; 8]].concat());
                        let rc = self.dos_set_file_locks(hf, s + S_BUF, s + S_BUF + 8, 0, 0);
                        if rc != NO_ERROR { return rc; }
                    }
                    NO_ERROR
                }
                FileIoCmd::Seek { method, distance, new_position_at } => {
                    let rc = self.dos_set_file_ptr(hf, *distance, u32::from(*method), s + S_OUT1);
                    let pos = self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0);
                    let _ = self.guest_write::<u32>(cmds.wrapping_add(*new_position_at as u32), pos);
                    rc
                }
                FileIoCmd::Read { buffer, len, actual_at } | FileIoCmd::Write { buffer, len, actual_at } => {
                    let flat = self.gdt_entry_base((buffer >> 16) as u16).wrapping_add(buffer & 0xFFFF);
                    let rc = if matches!(cmd, FileIoCmd::Write { .. }) {
                        self.dos_write(hf, flat, u32::from(*len), s + S_OUT1)
                    } else {
                        self.dos_read(hf, flat, u32::from(*len), s + S_OUT1)
                    };
                    self.narrow16(s + S_OUT1, cmds + *actual_at as u32);
                    rc
                }
            }).unwrap_or(ERROR_NOT_ENOUGH_MEMORY);
            if rc != NO_ERROR {
                let _ = self.guest_write::<u32>(p_err, at as u32);
                return rc;
            }
        }
        NO_ERROR
    }

    /// `DosQFSAttach(PSZ dev, USHORT ordinal, USHORT level, PBYTE buf,
    /// PUSHORT pcb, ULONG)`: the 32-bit `FSQBUFFER2` as a 1.x `FSQBUFFER`.
    fn q_fs_attach16(&self, a: &NeArgs) -> u32 {
        let (p_cb, buf, level, ordinal, dev) = (a.far(4), a.far(8), a.w(12), a.w(14), a.far(16));
        let room = self.guest_read::<u16>(p_cb).unwrap_or(0);
        self.with_scratch(|s| {
            let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT1), S_BUF_LEN);
            let rc = self.dos_query_fs_attach(dev, u32::from(ordinal), u32::from(level), s + S_BUF, s + S_OUT1);
            if rc != NO_ERROR { return rc; }
            let r = |o: u32| self.guest_read::<u16>(s.wrapping_add(S_BUF).wrapping_add(o)).unwrap_or(0);
            let (kind, cb_name, cb_fsd, cb_data) = (r(0), r(2), r(4), r(6));
            let name_at = s.wrapping_add(S_BUF).wrapping_add(8);
            let fsd_at = name_at + u32::from(cb_name) + 1;
            let data_at = fsd_at + u32::from(cb_fsd) + 1;
            let bytes = |at: u32, n: u16| self.guest_read_bytes(at, usize::from(n)).unwrap_or_default();
            let out = [kind.to_le_bytes().to_vec(), cb_name.to_le_bytes().to_vec(), bytes(name_at, cb_name), vec![0],
                       cb_fsd.to_le_bytes().to_vec(), bytes(fsd_at, cb_fsd), vec![0],
                       cb_data.to_le_bytes().to_vec(), bytes(data_at, cb_data)].concat();
            let _ = self.guest_write::<u16>(p_cb, out.len() as u16);
            if out.len() > usize::from(room) { return ERROR_BUFFER_OVERFLOW; }
            if self.guest_write_bytes(buf, &out).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
        }).unwrap_or(ERROR_NOT_ENOUGH_MEMORY)
    }

    /// Run one of this module's 16-bit calls; `None` when `ord` is not one.
    pub(crate) fn ne_misc_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            149 => self.async_io16(false, a),
            150 => self.async_io16(true, a),
            // DosSubSet(SEL, USHORT flags, USHORT size): 0 is 65536 bytes.
            146 => {
                let (size, flags, sel) = (a.w(0), a.w(2), a.w(4));
                let Some(base) = self.seg_base16(sel) else { return Some(ERROR_INVALID_PARAMETER) };
                let size = if size == 0 { TILE_SIZE } else { u32::from(size) };
                self.dos_sub_set_mem(base, if flags == SUBSET_INIT { DOSSUB_INIT } else { DOSSUB_GROW }, size)
            }
            // DosSubAlloc(SEL, PUSHORT offset, USHORT size)
            147 => {
                let (size, p_off, sel) = (a.w(0), a.far(2), a.w(6));
                let Some(base) = self.seg_base16(sel) else { return Some(ERROR_INVALID_PARAMETER) };
                self.with_scratch(|s| {
                    let rc = self.dos_sub_alloc_mem(base, s + S_OUT1, u32::from(size));
                    if rc == NO_ERROR {
                        let block = self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(base);
                        self.put16(p_off, block.wrapping_sub(base));
                    }
                    rc
                })?
            }
            // DosSubFree(SEL, USHORT offset, USHORT size)
            148 => {
                let (size, off, sel) = (a.w(0), a.w(2), a.w(4));
                let Some(base) = self.seg_base16(sel) else { return Some(ERROR_INVALID_PARAMETER) };
                self.dos_sub_free_mem(base, base + u32::from(off), u32::from(size))
            }
            // DosFileIO(HFILE, PBYTE, USHORT, PLONG)
            186 => self.file_io16(a.w(10), a.far(6), a.w(4), a.far(0)),
            // DosDevIOCtl(PVOID data, PVOID parm, USHORT func, USHORT cat, HFILE)
            53 => self.dos_dev_ioctl(u32::from(a.w(0)), u32::from(a.w(2)), u32::from(a.w(4)), a.far(6), 0, 0, a.far(10), 0, 0),
            // DosDevIOCtl2(PVOID data, USHORT cbdata, PVOID parm, USHORT cbparm, USHORT func, USHORT cat, HFILE)
            99 => self.dos_dev_ioctl(u32::from(a.w(0)), u32::from(a.w(2)), u32::from(a.w(4)), a.far(8), u32::from(a.w(6)), 0,
                                     a.far(14), u32::from(a.w(12)), 0),
            // DosDevConfig(PVOID info, USHORT item, USHORT reserved)
            52 => self.dos_dev_config(a.far(4), u32::from(a.w(2))),
            // DosPhysicalDisk(USHORT func, PBYTE data, USHORT cbdata, PBYTE parm, USHORT cbparm)
            129 => {
                let (cb_data, data, func) = (a.w(6), a.far(8), a.w(12));
                if func != INFO_COUNT_PARTITIONABLE_DISKS {
                    ERROR_INVALID_FUNCTION
                } else if cb_data < 2 || self.guest_write::<u16>(data, 0).is_none() {
                    ERROR_INVALID_PARAMETER
                } else {
                    NO_ERROR
                }
            }
            182 => self.q_fs_attach16(a),
            181 | 183 => ERROR_NOT_SUPPORTED,
            // DosSetVec(USHORT vec, PFN routine, PFN FAR *prev)
            89 => {
                let (p_prev, routine, vec) = (a.far(0), a.d(4), a.w(8));
                let mut vectors = self.shared.ne_vectors.lock_or_recover();
                let prev = vectors.insert(vec, routine).unwrap_or(0);
                if p_prev != 0 { let _ = self.guest_write::<u32>(p_prev, prev); }
                NO_ERROR
            }
            // DosR2StackRealloc(USHORT)
            160 => NO_ERROR,
            _ => return None,
        };
        Some(rc)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_call_has_its_argument_bytes() {
        let l = super::super::Loader::new_mock();
        for (ord, bytes) in [(149, 20), (150, 20), (146, 6), (147, 8), (148, 6), (186, 12), (53, 14), (99, 18), (52, 8),
                             (129, 14), (182, 20), (181, 20), (183, 34), (89, 10), (160, 2)] {
            assert_eq!(l.ne_api_arg_bytes(ord), bytes, "ordinal {ord}");
        }
    }
}
