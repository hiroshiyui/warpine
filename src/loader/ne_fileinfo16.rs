// SPDX-License-Identifier: GPL-3.0-or-later
//
//! More 16-bit (OS/2 1.x) file calls of DOSCALLS for NE programs: handles
//! (`DosDupHandle` 61, `DosBufReset` 56, `DosQFHandState` 73,
//! `DosSetFHandState` 82, `DosSetMaxFH` 85), verify (`DosQVerify` 78,
//! `DosSetVerify` 86), information (`DosQFSInfo` 76, `DosSetFSInfo` 97,
//! `DosQPathInfo` 98, `DosSetPathInfo` 104, `DosSetFileInfo` 83,
//! `DosSetFileMode` 84), `DosFileLocks` (62), `DosMakePipe` (16), and the
//! name calls `DosCopy` (201), `DosEditName` (191), `DosSearchPath` (151),
//! `DosScanEnv` (152).
//!
//! Prototypes and structures from Open Watcom's 16-bit `bsedos.h`; each is
//! the 32-bit call of the same job through `ne_file16.rs`'s scratch block:
//! USHORT handles and modes narrowed, `FILESTATUS` (a USHORT `attrFile`)
//! widened to `FILESTATUS3` and back; `FSALLOCATE`, `FSINFO` and
//! `FILELOCK` have the 32-bit layouts. `DosScanEnv` gives a far pointer
//! into the environment segment.
//!
//! Warpine's own (unverified): `DosQPathInfo` serves levels 1 (file
//! status), 2 (with the EA size) and 5 (the full name); the EA levels come
//! with the EA calls; `DosSetFSInfo` (the volume label) is
//! `ERROR_ACCESS_DENIED`; `DosBufReset(0xFFFF)` flushes every handle.

use super::constants::*;
use super::ne_file16::{NeArgs, DATES_AND_SIZES, FILESTATUS16, S_BUF, S_BUF_LEN, S_OUT1, S_OUT2};

const ERROR_INVALID_LEVEL: u32 = 124;
const ERROR_BUFFER_OVERFLOW: u32 = 111;
/// The 32-bit `FILESTATUS3` (`attrFile` ULONG).
const FILESTATUS3: u32 = 24;
/// `FILESTATUS2` (16-bit): `FILESTATUS` and `cbList`.
const FILESTATUS2_16: u32 = FILESTATUS16 + 4;
/// `DosQPathInfo` levels.
const FIL_STANDARD: u16 = 1;
const FIL_QUERYEASIZE: u16 = 2;
const FIL_QUERYFULLNAME: u16 = 5;

/// A 16-bit handle where 0xFFFF means "all" or "new".
fn handle32(h: u16) -> u32 {
    if h == 0xFFFF { 0xFFFF_FFFF } else { u32::from(h) }
}

impl super::Loader {
    /// A 16-bit `FILESTATUS` at `src` as a `FILESTATUS3` at `dst`.
    fn filestatus3(&self, src: u32, dst: u32) -> bool {
        let Some(head) = self.guest_read_bytes(src, DATES_AND_SIZES as usize) else { return false };
        let attr = self.guest_read::<u16>(src.wrapping_add(DATES_AND_SIZES)).unwrap_or(0);
        self.guest_write_bytes(dst, &[head, u32::from(attr).to_le_bytes().to_vec()].concat()).is_some()
    }

    /// `DosQPathInfo(PSZ, level, buf, cb, reserved)`.
    fn q_path_info16(&self, name: u32, level: u16, buf: u32, cb: u16) -> u32 {
        match level {
            FIL_STANDARD | FIL_QUERYEASIZE => {
                let need = if level == FIL_STANDARD { FILESTATUS16 } else { FILESTATUS2_16 };
                if u32::from(cb) < need { return ERROR_BUFFER_OVERFLOW; }
                self.with_scratch(|s| {
                    let rc = self.dos_query_path_info(name, u32::from(level), s + S_BUF, S_BUF_LEN);
                    if rc != NO_ERROR { return rc; }
                    let rc = self.filestatus16(s + S_BUF, buf);
                    if level == FIL_QUERYEASIZE && rc == NO_ERROR {
                        let cb_list = self.guest_read::<u32>(s.wrapping_add(S_BUF).wrapping_add(FILESTATUS3)).unwrap_or(0);
                        let _ = self.guest_write::<u32>(buf.wrapping_add(FILESTATUS16), cb_list);
                    }
                    rc
                }).unwrap_or(ERROR_NOT_ENOUGH_MEMORY)
            }
            FIL_QUERYFULLNAME => self.dos_query_path_info(name, 5, buf, u32::from(cb)),
            // The EAs a GEALIST names (ne_ea16.rs).
            3 => self.q_path_eas16(name, buf),
            _ => ERROR_INVALID_LEVEL,
        }
    }

    /// `DosSetPathInfo` / `DosSetFileInfo` level 1: a 16-bit `FILESTATUS`.
    fn set_info16(&self, level: u16, buf: u32, cb: u16, set: impl FnOnce(u32) -> u32) -> u32 {
        if level != FIL_STANDARD { return ERROR_INVALID_LEVEL; }
        if u32::from(cb) < FILESTATUS16 { return ERROR_BUFFER_OVERFLOW; }
        self.with_scratch(|s| {
            if !self.filestatus3(buf, s + S_BUF) { return ERROR_INVALID_PARAMETER; }
            set(s + S_BUF)
        }).unwrap_or(ERROR_NOT_ENOUGH_MEMORY)
    }

    /// Run one of this module's 16-bit calls; `None` when `ord` is not one.
    pub(crate) fn ne_fileinfo_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosDupHandle(HFILE, PHFILE): *pNew 0xFFFF for a new handle.
            61 => {
                let (p_new, hf) = (a.far(0), a.w(4));
                let wanted = if p_new != 0 { self.guest_read::<u16>(p_new).unwrap_or(0xFFFF) } else { 0xFFFF };
                self.with_scratch(|s| {
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT1), handle32(wanted));
                    let rc = self.dos_dup_handle(u32::from(hf), s + S_OUT1);
                    if rc == NO_ERROR { self.narrow16(s + S_OUT1, p_new); }
                    rc
                })?
            }
            // DosBufReset(HFILE)
            56 => self.dos_reset_buffer(handle32(a.w(0))),
            // DosQFHandState(HFILE, PUSHORT)
            73 => {
                let (p, hf) = (a.far(0), a.w(4));
                self.with_scratch(|s| {
                    let rc = self.dos_query_fh_state(u32::from(hf), s + S_OUT1);
                    if rc == NO_ERROR { self.narrow16(s + S_OUT1, p); }
                    rc
                })?
            }
            // DosSetFHandState(HFILE, USHORT)
            82 => self.dos_set_fh_state(u32::from(a.w(2)), u32::from(a.w(0))),
            // DosSetMaxFH(USHORT)
            85 => self.dos_set_max_fh(u32::from(a.w(0))),
            // DosQVerify(PUSHORT) / DosSetVerify(USHORT)
            78 => {
                let p = a.far(0);
                self.with_scratch(|s| {
                    let rc = self.dos_query_verify(s + S_OUT1);
                    if rc == NO_ERROR { self.narrow16(s + S_OUT1, p); }
                    rc
                })?
            }
            86 => self.dos_set_verify(u32::from(a.w(0))),
            // DosQFSInfo(USHORT drive, USHORT level, PBYTE, USHORT): the
            // 32-bit FSALLOCATE / FSINFO layouts.
            76 => self.dos_query_fs_info(u32::from(a.w(8)), u32::from(a.w(6)), a.far(2), u32::from(a.w(0))),
            // DosSetFSInfo: the volume label cannot be set.
            97 => ERROR_ACCESS_DENIED,
            // DosQPathInfo(PSZ, USHORT level, PBYTE, USHORT cb, ULONG)
            98 => self.q_path_info16(a.far(12), a.w(10), a.far(6), a.w(4)),
            // DosSetPathInfo(PSZ, USHORT level, PBYTE, USHORT cb, USHORT flags, ULONG)
            104 => {
                let (flags, cb, buf, level, name) = (a.w(4), a.w(6), a.far(8), a.w(12), a.far(14));
                if level == 2 { return Some(self.set_path_eas16(name, buf)); }
                self.set_info16(level, buf, cb, |info| self.dos_set_path_info(name, 1, info, FILESTATUS3, u32::from(flags)))
            }
            // DosSetFileInfo(HFILE, USHORT level, PBYTE, USHORT cb)
            83 => {
                let (cb, buf, level, hf) = (a.w(0), a.far(2), a.w(6), a.w(8));
                if level == 2 { return Some(self.set_file_eas16(hf, buf)); }
                self.set_info16(level, buf, cb, |info| self.dos_set_file_info(u32::from(hf), 1, info, FILESTATUS3))
            }
            // DosSetFileMode(PSZ, USHORT attr, ULONG)
            84 => {
                let (attr, name) = (a.w(4), a.far(6));
                self.with_scratch(|s| {
                    let rc = self.dos_query_path_info(name, 1, s + S_BUF, S_BUF_LEN);
                    if rc != NO_ERROR { return rc; }
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_BUF).wrapping_add(DATES_AND_SIZES), u32::from(attr));
                    self.dos_set_path_info(name, 1, s + S_BUF, FILESTATUS3, 0)
                })?
            }
            // DosFileLocks(HFILE, PLONG unlock, PLONG lock): FILELOCKs.
            62 => self.dos_set_file_locks(u32::from(a.w(8)), a.far(4), a.far(0), 0, 0),
            // DosMakePipe(PHFILE read, PHFILE write, USHORT size)
            16 => {
                let (size, p_write, p_read) = (a.w(0), a.far(2), a.far(6));
                self.with_scratch(|s| {
                    let rc = self.dos_create_pipe(s + S_OUT1, s + S_OUT2, u32::from(size));
                    if rc == NO_ERROR {
                        self.narrow16(s + S_OUT1, p_read);
                        self.narrow16(s + S_OUT2, p_write);
                    }
                    rc
                })?
            }
            // DosCopy(PSZ src, PSZ dst, USHORT opt, ULONG)
            201 => self.dos_copy(a.far(10), a.far(6), u32::from(a.w(4))),
            // DosEditName(USHORT level, PSZ src, PSZ edit, PBYTE target, USHORT cb)
            191 => self.dos_edit_name(u32::from(a.w(14)), a.far(10), a.far(6), a.far(2), u32::from(a.w(0))),
            // DosSearchPath(USHORT ctrl, PSZ path, PSZ name, PBYTE buf, USHORT cb)
            151 => self.dos_search_path(u32::from(a.w(14)), a.far(10), a.far(6), a.far(2), u32::from(a.w(0))),
            // DosScanEnv(PSZ name, PSZ FAR *value): a far pointer into the
            // environment segment.
            152 => {
                let (pp, name) = (a.far(0), a.far(4));
                self.with_scratch(|s| {
                    let rc = self.dos_scan_env(name, s + S_OUT1);
                    if rc != NO_ERROR { return rc; }
                    let flat = self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0);
                    let far = (u32::from(super::infoseg::tile_selector(flat & !(TILE_SIZE - 1))) << 16) | (flat & (TILE_SIZE - 1));
                    if pp == 0 || self.guest_write::<u32>(pp, far).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
                })?
            }
            _ => return None,
        };
        Some(rc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    #[test]
    fn file_status_widens_its_attribute() {
        let l = Loader::new_mock();
        let fs16: Vec<u8> = [(1..=20).collect::<Vec<u8>>(), 0x21u16.to_le_bytes().to_vec()].concat();
        l.guest_write_bytes(0x6000, &fs16).unwrap();
        assert!(l.filestatus3(0x6000, 0x7000));
        assert_eq!(l.guest_read_bytes(0x7000, 20).unwrap(), (1..=20).collect::<Vec<u8>>());
        assert_eq!(l.guest_read::<u32>(0x7000 + 20), Some(0x21));
        assert_eq!(handle32(0xFFFF), 0xFFFF_FFFF);
        assert_eq!(handle32(3), 3);
    }

    #[test]
    fn every_call_has_its_argument_bytes() {
        let l = Loader::new_mock();
        for (ord, bytes) in [(61, 6), (56, 2), (73, 6), (82, 4), (85, 2), (78, 4), (86, 2), (76, 10), (97, 10),
                             (98, 16), (104, 18), (83, 10), (84, 10), (62, 10), (16, 10), (201, 14), (191, 16),
                             (151, 16), (152, 8)] {
            assert_eq!(l.ne_api_arg_bytes(ord), bytes, "ordinal {ord}");
        }
    }
}
