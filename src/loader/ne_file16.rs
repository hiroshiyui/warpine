// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The 16-bit (OS/2 1.x) file calls of DOSCALLS for NE programs: `DosOpen`
//! (70), `DosRead` (137), `DosClose` (59), `DosChgFilePtr` (58),
//! `DosQFileInfo` (74), `DosDelete` (60), `DosMkDir` (66), `DosRmDir` (80),
//! `DosChDir` (57), `DosQCurDir` (71), `DosQCurDisk` (72), `DosSelectDisk`
//! (81), `DosNewSize` (68), `DosMove` (67), `DosQFileMode` (75),
//! `DosFindFirst` (64), `DosFindNext` (65), `DosFindClose` (63).
//!
//! Prototypes and structures from Open Watcom's 16-bit `bsedos.h`
//! (`h/os21x`), behaviour from EDM/2's pages for them: each is the 32-bit
//! call of the same job (`doscalls.rs`) with 16-bit arguments — USHORT
//! handles, counts and attributes, 16:16 pointers (the dispatcher makes
//! them flat). The 32-bit calls write ULONGs, so they write into a scratch
//! block Warpine allocates in the process's memory (one per call running,
//! from `ne_scratch`), and the
//! results are copied to the caller's USHORTs; `FILESTATUS` and
//! `FILEFINDBUF` lose their ULONG `attrFile` (and the find buffer its
//! `oNextEntryOffset`).
//!
//! Warpine's choices (unverified): `DosFindFirst` / `DosFindNext` return one
//! entry per call (`*pSearchCount` = 1), which the API allows ("the
//! number found"); `DosQFileInfo` serves level 1 only
//! (`ERROR_INVALID_LEVEL` otherwise); a buffer too small for one entry or
//! the `FILESTATUS` is `ERROR_BUFFER_OVERFLOW`.

use super::constants::*;
use super::mutex_ext::MutexExt;

/// `HDIR_CREATE` in a 16-bit `HDIR`.
const HDIR_CREATE_16: u16 = 0xFFFF;
/// Bytes of the scratch block: the 32-bit outputs and one 32-bit find
/// entry (`FILEFINDBUF3`, at most 296 bytes).
pub(crate) const SCRATCH_BYTES: u32 = 4096;
/// Where in the scratch block: three ULONG outputs, then a buffer.
pub(crate) const S_OUT1: u32 = 0;
pub(crate) const S_OUT2: u32 = 4;
const S_OUT3: u32 = 8;
pub(crate) const S_BUF: u32 = 16;
pub(crate) const S_BUF_LEN: u32 = 1024;
/// `FILESTATUS` (16-bit): dates and times (12), `cbFile`, `cbFileAlloc`,
/// `attrFile` USHORT.
pub(crate) const FILESTATUS16: u32 = 22;
/// The 32-bit `FILESTATUS3` / `FILEFINDBUF3` before their `attrFile`.
pub(crate) const DATES_AND_SIZES: u32 = 20;
const ERROR_BUFFER_OVERFLOW: u32 = 111;
const ERROR_INVALID_LEVEL: u32 = 124;

/// The arguments of a 16-bit Pascal call at `base` (just above the return
/// address): words, doublewords, and far pointers made flat.
pub(crate) struct NeArgs<'a> {
    pub(crate) loader: &'a super::Loader,
    pub(crate) base: u32,
}

impl NeArgs<'_> {
    pub(crate) fn w(&self, off: u32) -> u16 { self.loader.guest_read::<u16>(self.base.wrapping_add(off)).unwrap_or(0) }
    pub(crate) fn d(&self, off: u32) -> u32 { self.loader.guest_read::<u32>(self.base.wrapping_add(off)).unwrap_or(0) }
    /// A far pointer (offset, then selector); 0:0 is 0.
    pub(crate) fn far(&self, off: u32) -> u32 {
        let (o, s) = (u32::from(self.w(off)), self.w(off + 2));
        if s == 0 && o == 0 { 0 } else { self.loader.gdt_entry_base(s).wrapping_add(o) }
    }
}

impl super::Loader {
    /// A scratch block for 32-bit outputs, the call's own while it runs:
    /// taken from the process's free blocks (allocated when none is free)
    /// and given back after. No lock is held during the call, which may
    /// wait (DosRead on a pipe, DosReadQueue): code review 2026-12-03 found
    /// one shared block's lock held across such a wait, stopping every
    /// other 16-bit file call and deadlocking a reader and its writer.
    pub(crate) fn with_scratch<R>(&self, f: impl FnOnce(u32) -> R) -> Option<R> {
        let free = self.shared.ne_scratch.lock_or_recover().pop();
        let block = match free {
            Some(b) => b,
            // Warpine's own (ADR-0193 rule 3), out of DosFreeMem's reach.
            None => self.shared.mem_mgr.lock_or_recover().alloc_kept(SCRATCH_BYTES)?,
        };
        let r = f(block);
        self.shared.ne_scratch.lock_or_recover().push(block);
        Some(r)
    }

    pub(crate) fn put16(&self, p: u32, v: u32) {
        if p != 0 { let _ = self.guest_write::<u16>(p, v as u16); }
    }

    /// Run 16-bit file call `ord` (16-bit DOSCALLS ordinal); `None` when it
    /// is not one of them.
    pub(crate) fn ne_file_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosChDir(PSZ, ULONG)
            57 => self.dos_set_current_dir(a.far(4)),
            // DosChgFilePtr(HFILE, LONG, USHORT, PULONG)
            58 => self.dos_set_file_ptr(u32::from(a.w(10)), a.d(6) as i32, u32::from(a.w(4)), a.far(0)),
            // DosClose(HFILE)
            59 => self.dos_close(u32::from(a.w(0))),
            // DosDelete(PSZ, ULONG)
            60 => self.dos_delete(a.far(4)),
            // DosFindClose(HDIR)
            63 => {
                self.shared.ne_find_levels.lock_or_recover().remove(&hdir32(a.w(0)));
                self.dos_find_close(hdir32(a.w(0)))
            }
            // DosFindFirst(PSZ, PHDIR, USHORT, PFILEFINDBUF, USHORT, PUSHORT, ULONG)
            64 => {
                let (p_count, buf_len, p_buf, attr, p_hdir, spec) = (a.far(4), a.w(8), a.far(10), a.w(14), a.far(16), a.far(20));
                let hdir = if p_hdir != 0 { self.guest_read::<u16>(p_hdir).unwrap_or(HDIR_CREATE_16) } else { HDIR_CREATE_16 };
                self.with_scratch(|s| {
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT1), hdir32(hdir));
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT2), 1);
                    let rc = self.dos_find_first(spec, s + S_OUT1, u32::from(attr), s + S_BUF, S_BUF_LEN, s + S_OUT2, 1);
                    let got = self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0);
                    self.put16(p_hdir, got);
                    self.find_result16(rc, s, p_buf, buf_len, p_count)
                })?
            }
            // DosFindNext(HDIR, PFILEFINDBUF, USHORT, PUSHORT)
            65 => {
                let (p_count, buf_len, p_buf, hdir) = (a.far(0), a.w(4), a.far(6), a.w(10));
                self.with_scratch(|s| {
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT2), 1);
                    let rc = self.dos_find_next(hdir32(hdir), s + S_BUF, S_BUF_LEN, s + S_OUT2);
                    // The layout DosFindFirst2 chose (ne_ea16.rs).
                    if self.find_level16(hdir32(hdir)) == 2 {
                        self.find_result16_eas(rc, s, p_buf, buf_len, p_count)
                    } else {
                        self.find_result16(rc, s, p_buf, buf_len, p_count)
                    }
                })?
            }
            // DosMkDir(PSZ, ULONG)
            66 => self.dos_create_dir(a.far(4)),
            // DosMove(PSZ, PSZ, ULONG)
            67 => self.dos_move(a.far(8), a.far(4)),
            // DosNewSize(HFILE, ULONG)
            68 => self.dos_set_file_size(u32::from(a.w(4)), a.d(0)),
            // DosOpen(PSZ, PHFILE, PUSHORT, ULONG, USHORT, USHORT, USHORT, ULONG)
            70 => {
                let (mode, flag, p_action, p_hf, name) = (a.w(4), a.w(6), a.far(14), a.far(18), a.far(22));
                self.with_scratch(|s| {
                    let rc = self.dos_open(name, s + S_OUT1, s + S_OUT2, u32::from(flag), u32::from(mode));
                    if rc == NO_ERROR {
                        self.put16(p_hf, self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0));
                        self.put16(p_action, self.guest_read::<u32>(s.wrapping_add(S_OUT2)).unwrap_or(0));
                    }
                    rc
                })?
            }
            // DosQCurDir(USHORT, PBYTE, PUSHORT)
            71 => {
                let (p_len, p_buf, drive) = (a.far(0), a.far(4), a.w(8));
                let len = if p_len != 0 { self.guest_read::<u16>(p_len).unwrap_or(0) } else { 0 };
                self.with_scratch(|s| {
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT1), u32::from(len));
                    let rc = self.dos_query_current_dir(u32::from(drive), p_buf, s + S_OUT1);
                    self.put16(p_len, self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0));
                    rc
                })?
            }
            // DosQCurDisk(PUSHORT, PULONG)
            72 => {
                let (p_map, p_drive) = (a.far(0), a.far(4));
                self.with_scratch(|s| {
                    let rc = self.dos_query_current_disk(s + S_OUT1, p_map);
                    self.put16(p_drive, self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0));
                    rc
                })?
            }
            // DosQFileInfo(HFILE, USHORT, PBYTE, USHORT)
            74 => {
                let (size, p_buf, level, hf) = (a.w(0), a.far(2), a.w(6), a.w(8));
                if level != 1 { return Some(ERROR_INVALID_LEVEL); }
                if u32::from(size) < FILESTATUS16 { return Some(ERROR_BUFFER_OVERFLOW); }
                self.with_scratch(|s| {
                    let rc = self.dos_query_file_info(u32::from(hf), 1, s + S_BUF, S_BUF_LEN);
                    if rc == NO_ERROR { self.filestatus16(s + S_BUF, p_buf) } else { rc }
                })?
            }
            // DosQFileMode(PSZ, PUSHORT, ULONG)
            75 => {
                let (p_attr, name) = (a.far(4), a.far(8));
                self.with_scratch(|s| {
                    let rc = self.dos_query_path_info(name, 1, s + S_BUF, S_BUF_LEN);
                    if rc == NO_ERROR {
                        self.put16(p_attr, self.guest_read::<u32>(s.wrapping_add(S_BUF).wrapping_add(DATES_AND_SIZES)).unwrap_or(0));
                    }
                    rc
                })?
            }
            // DosRmDir(PSZ, ULONG)
            80 => self.dos_delete_dir(a.far(4)),
            // DosSelectDisk(USHORT)
            81 => self.dos_set_default_disk(u32::from(a.w(0))),
            // DosRead(HFILE, PVOID, USHORT, PUSHORT)
            137 => {
                let (p_actual, cb, p_buf, hf) = (a.far(0), a.w(4), a.far(6), a.w(10));
                self.with_scratch(|s| {
                    let rc = self.dos_read(u32::from(hf), p_buf, u32::from(cb), s + S_OUT3);
                    self.put16(p_actual, self.guest_read::<u32>(s.wrapping_add(S_OUT3)).unwrap_or(0));
                    rc
                })?
            }
            _ => return None,
        };
        Some(rc)
    }

    /// A 32-bit `FILESTATUS3` at `src` as a 16-bit `FILESTATUS` at `dst`.
    pub(crate) fn filestatus16(&self, src: u32, dst: u32) -> u32 {
        let Some(head) = self.guest_read_bytes(src, DATES_AND_SIZES as usize) else { return ERROR_INVALID_PARAMETER };
        let attr = self.guest_read::<u32>(src.wrapping_add(DATES_AND_SIZES)).unwrap_or(0) as u16;
        let mut out = head;
        out.extend_from_slice(&attr.to_le_bytes());
        if self.guest_write_bytes(dst, &out).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
    }

    /// After a 32-bit find into the scratch buffer: its one entry as a
    /// 16-bit `FILEFINDBUF` (no `oNextEntryOffset`, USHORT `attrFile`,
    /// then `cchName` and the name with its NUL), and the count.
    pub(crate) fn find_result16(&self, rc: u32, s: u32, p_buf: u32, buf_len: u16, p_count: u32) -> u32 {
        if rc != NO_ERROR {
            self.put16(p_count, 0);
            return rc;
        }
        // FILEFINDBUF3: oNextEntryOffset, dates and sizes, attrFile ULONG,
        // cchName, achName.
        let entry = s.wrapping_add(S_BUF).wrapping_add(4);
        let Some(head) = self.guest_read_bytes(entry, DATES_AND_SIZES as usize) else { return ERROR_INVALID_PARAMETER };
        let attr = self.guest_read::<u32>(entry.wrapping_add(DATES_AND_SIZES)).unwrap_or(0) as u16;
        let cch = self.guest_read::<u8>(entry.wrapping_add(DATES_AND_SIZES).wrapping_add(4)).unwrap_or(0);
        let name = self.guest_read_bytes(entry.wrapping_add(DATES_AND_SIZES).wrapping_add(5), usize::from(cch)).unwrap_or_default();
        let mut out = head;
        out.extend_from_slice(&attr.to_le_bytes());
        out.push(cch);
        out.extend_from_slice(&name);
        out.push(0);
        if out.len() > usize::from(buf_len) {
            self.put16(p_count, 0);
            return ERROR_BUFFER_OVERFLOW;
        }
        if self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        self.put16(p_count, 1);
        NO_ERROR
    }
}

/// A 16-bit `HDIR` as the 32-bit calls take it (`HDIR_CREATE` widened).
fn hdir32(h: u16) -> u32 {
    if h == HDIR_CREATE_16 { 0xFFFF_FFFF } else { u32::from(h) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 32-bit FILEFINDBUF3 becomes a 16-bit FILEFINDBUF: no
    /// oNextEntryOffset, a USHORT attrFile, the name and its NUL; a buffer
    /// too small is ERROR_BUFFER_OVERFLOW with a count of 0.
    #[test]
    fn find_entries_and_file_status_shrink_to_16_bit() {
        let l = super::super::Loader::new_mock();
        let s: u32 = 0x4000;
        let entry: Vec<u8> = [0u32.to_le_bytes().to_vec(), (1..=12).collect(), 300u32.to_le_bytes().to_vec(),
            4096u32.to_le_bytes().to_vec(), 0x20u32.to_le_bytes().to_vec(), vec![5], b"A.TXT".to_vec()].concat();
        l.guest_write_bytes(s.wrapping_add(S_BUF), &entry).unwrap();
        let (buf, count) = (0x6000, 0x6800);
        assert_eq!(l.find_result16(NO_ERROR, s, buf, 64, count), NO_ERROR);
        let out = l.guest_read_bytes(buf, 30).unwrap();
        assert_eq!(&out[..12], &(1..=12).collect::<Vec<u8>>()[..], "dates and times");
        assert_eq!(&out[12..16], &300u32.to_le_bytes(), "cbFile");
        assert_eq!(&out[20..22], &0x20u16.to_le_bytes(), "attrFile, a USHORT");
        assert_eq!(out[22], 5, "cchName");
        assert_eq!(&out[23..29], b"A.TXT\0");
        assert_eq!(l.guest_read::<u16>(count), Some(1));
        assert_eq!(l.find_result16(NO_ERROR, s, buf, 20, count), ERROR_BUFFER_OVERFLOW);
        assert_eq!(l.guest_read::<u16>(count), Some(0));
        assert_eq!(l.find_result16(18, s, buf, 64, count), 18, "ERROR_NO_MORE_FILES passes through");
        // FILESTATUS3 (attrFile ULONG) → FILESTATUS (USHORT).
        l.guest_write_bytes(s.wrapping_add(S_BUF), &entry[4..28]).unwrap();
        assert_eq!(l.filestatus16(s + S_BUF, 0x7000), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(0x7000 + 20), Some(0x20));
        assert_eq!(l.guest_read::<u32>(0x7000 + 12), Some(300));
    }

    #[test]
    fn hdir_create_widens() {
        assert_eq!(hdir32(0xFFFF), 0xFFFF_FFFF);
        assert_eq!(hdir32(1), 1);
        assert_eq!(hdir32(0x1234), 0x1234);
    }
}
