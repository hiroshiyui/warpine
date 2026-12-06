// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Extended attributes for 16-bit (OS/2 1.x) programs: `DosOpen2` (95),
//! `DosMkDir2` (185), `DosFindFirst2` (184), `DosEnumAttribute` (204), and
//! the EA levels of `DosQPathInfo` (3), `DosSetPathInfo` and
//! `DosSetFileInfo` (2).
//!
//! After Open Watcom's 16-bit `bsedos.h`: an `EAOP` holds far pointers to
//! a `GEALIST` and an `FEALIST` and an `oError`. The 1.x lists are
//! converted to and from the 32-bit `GEA2LIST` / `FEA2LIST` (`ea_list.rs`)
//! and the 32-bit calls do the work; a 1.x `FEALIST`'s `cbList` on entry is
//! the room for the answer. `DosFindFirst2` level 2 gives `FILEFINDBUF2`
//! (`FILEFINDBUF` with `cbList` before `cchName`), and `DosFindNext` keeps
//! the level its `DosFindFirst2` chose (`SharedState::ne_find_levels`).
//! `DosEnumAttribute` gives `DENA1` entries; `pvFile` points to a USHORT
//! handle or is a path.
//!
//! Warpine's own (unverified): `DosQPathInfo` level 4 (all EAs) and
//! `DosFindFirst2` level 3 are `ERROR_INVALID_LEVEL`; a list that does not
//! parse is `ERROR_EA_LIST_INCONSISTENT` with `oError` set; an answer that
//! does not fit is `ERROR_BUFFER_OVERFLOW`; `DosOpen2` sets the EAs only on
//! a file it created or replaced.

use super::constants::*;
use super::ea_list::{build_dena1, build_fea2_list, build_fea_list16, build_gea2_list, parse_fea2_list,
                     parse_fea_list16, parse_gea_list16, MAX_FEA2_LIST};
use super::mutex_ext::MutexExt;
use super::ne_file16::{NeArgs, DATES_AND_SIZES, S_BUF, S_BUF_LEN, S_OUT1, S_OUT2};

const ERROR_INVALID_LEVEL: u32 = 124;
const ERROR_BUFFER_OVERFLOW: u32 = 111;
/// The 32-bit `EAOP2`: `fpGEA2List`, `fpFEA2List`, `oError`.
const EAOP2_BYTES: u32 = 12;
/// `EAOP` offsets (16-bit): the two far pointers, then `oError`.
const EAOP_GEA: u32 = 0;
const EAOP_FEA: u32 = 4;
const EAOP_ERROR: u32 = 8;
/// `DosOpen2` actions after which the file is new.
const FILE_CREATED: u32 = 2;
const FILE_TRUNCATED: u32 = 3;
/// The `FILEFINDBUF2` level.
const FIL_QUERYEASIZE: u16 = 2;

impl super::Loader {
    /// A far pointer read at `p`, made flat (0:0 is 0).
    fn far_at(&self, p: u32) -> u32 {
        let v = self.guest_read::<u32>(p).unwrap_or(0);
        if v == 0 { 0 } else { self.gdt_entry_base((v >> 16) as u16).wrapping_add(v & 0xFFFF) }
    }

    /// The bytes of the 1.x list at `p` (its `cbList`, bounded).
    fn read_list16(&self, p: u32) -> Option<Vec<u8>> {
        let cb = self.guest_read::<u32>(p)? as usize;
        self.guest_read_bytes(p, cb.clamp(4, MAX_FEA2_LIST))
    }

    /// Run `f` with a block of `size` bytes of the process's memory.
    fn with_block(&self, size: u32, f: impl FnOnce(u32) -> u32) -> u32 {
        let Some(b) = self.shared.mem_mgr.lock_or_recover().alloc(size) else { return ERROR_NOT_ENOUGH_MEMORY };
        let rc = f(b);
        self.shared.mem_mgr.lock_or_recover().free(b);
        rc
    }

    /// Set the EAs of the 16-bit `EAOP` at `eaop` through `set(eaop2)`.
    fn set_eas16(&self, eaop: u32, set: impl FnOnce(u32) -> u32) -> u32 {
        let Some(list) = self.read_list16(self.far_at(eaop + EAOP_FEA)) else { return ERROR_INVALID_PARAMETER };
        let eas = match parse_fea_list16(&list) {
            Ok(eas) => eas,
            Err(at) => { let _ = self.guest_write::<u32>(eaop.wrapping_add(EAOP_ERROR), at); return ERROR_EA_LIST_INCONSISTENT; }
        };
        let fea2 = build_fea2_list(&eas);
        self.with_block(fea2.len() as u32 + EAOP2_BYTES, |b| {
            let eaop2 = b + fea2.len() as u32;
            if self.guest_write_bytes(b, &fea2).is_none()
                || self.guest_write_bytes(eaop2, &[0u32.to_le_bytes(), b.to_le_bytes(), 0u32.to_le_bytes()].concat()).is_none() {
                return ERROR_NOT_ENOUGH_MEMORY;
            }
            set(eaop2)
        })
    }

    /// Query the EAs the 16-bit `EAOP` at `eaop` names through
    /// `query(eaop2)`; the answer as a 1.x `FEALIST`.
    fn query_eas16(&self, eaop: u32, query: impl FnOnce(u32) -> u32) -> u32 {
        let (gea_at, fea_at) = (self.far_at(eaop + EAOP_GEA), self.far_at(eaop + EAOP_FEA));
        let Some(gea) = self.read_list16(gea_at) else { return ERROR_INVALID_PARAMETER };
        let room = self.guest_read::<u32>(fea_at).unwrap_or(0) as usize;
        let names = match parse_gea_list16(&gea) {
            Ok(n) => n,
            Err(at) => { let _ = self.guest_write::<u32>(eaop.wrapping_add(EAOP_ERROR), at); return ERROR_EA_LIST_INCONSISTENT; }
        };
        let gea2 = build_gea2_list(&names);
        let out = MAX_FEA2_LIST as u32;
        self.with_block(gea2.len() as u32 + out + EAOP2_BYTES, |b| {
            let (fea2, eaop2) = (b + gea2.len() as u32, b + gea2.len() as u32 + out);
            let ok = self.guest_write_bytes(b, &gea2).is_some()
                && self.guest_write::<u32>(fea2, out).is_some()
                && self.guest_write_bytes(eaop2, &[b.to_le_bytes(), fea2.to_le_bytes(), 0u32.to_le_bytes()].concat()).is_some();
            if !ok { return ERROR_NOT_ENOUGH_MEMORY; }
            let rc = query(eaop2);
            if rc != NO_ERROR { return rc; }
            let Some(answer) = self.read_list16(fea2) else { return ERROR_INVALID_PARAMETER };
            let list16 = build_fea_list16(&parse_fea2_list(&answer).unwrap_or_default());
            if list16.len() > room { return ERROR_BUFFER_OVERFLOW; }
            if fea_at == 0 || self.guest_write_bytes(fea_at, &list16).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
        })
    }

    /// `DosQPathInfo` level 3: the EAs a `GEALIST` names.
    pub(crate) fn q_path_eas16(&self, name: u32, eaop: u32) -> u32 {
        self.query_eas16(eaop, |eaop2| self.dos_query_path_info(name, FIL_QUERYEASFROMLIST, eaop2, EAOP2_BYTES))
    }

    /// `DosSetPathInfo` / `DosSetFileInfo` level 2: the `FEALIST`'s EAs.
    pub(crate) fn set_path_eas16(&self, name: u32, eaop: u32) -> u32 {
        self.set_eas16(eaop, |eaop2| self.dos_set_path_info(name, 2, eaop2, EAOP2_BYTES, 0))
    }

    pub(crate) fn set_file_eas16(&self, hf: u16, eaop: u32) -> u32 {
        self.set_eas16(eaop, |eaop2| self.dos_set_file_info(u32::from(hf), 2, eaop2, EAOP2_BYTES))
    }

    /// The level `DosFindFirst2` chose for 32-bit directory handle `hdir`.
    pub(crate) fn find_level16(&self, hdir: u32) -> u16 {
        self.shared.ne_find_levels.lock_or_recover().get(&hdir).copied().unwrap_or(1)
    }

    /// After a 32-bit find at level 2 into the scratch buffer: its entry as
    /// a 16-bit `FILEFINDBUF2`.
    pub(crate) fn find_result16_eas(&self, rc: u32, s: u32, p_buf: u32, buf_len: u16, p_count: u32) -> u32 {
        if rc != NO_ERROR {
            self.put16(p_count, 0);
            return rc;
        }
        // FILEFINDBUF4: oNextEntryOffset, dates and sizes, attrFile and
        // cbList ULONGs, cchName, achName.
        let entry = s.wrapping_add(S_BUF).wrapping_add(4);
        let Some(head) = self.guest_read_bytes(entry, DATES_AND_SIZES as usize) else { return ERROR_INVALID_PARAMETER };
        let attr = self.guest_read::<u32>(entry.wrapping_add(DATES_AND_SIZES)).unwrap_or(0) as u16;
        let cb_list = self.guest_read::<u32>(entry.wrapping_add(DATES_AND_SIZES).wrapping_add(4)).unwrap_or(0);
        let cch = self.guest_read::<u8>(entry.wrapping_add(DATES_AND_SIZES).wrapping_add(8)).unwrap_or(0);
        let name = self.guest_read_bytes(entry.wrapping_add(DATES_AND_SIZES).wrapping_add(9), usize::from(cch)).unwrap_or_default();
        let out = [head, attr.to_le_bytes().to_vec(), cb_list.to_le_bytes().to_vec(), vec![cch], name, vec![0]].concat();
        if out.len() > usize::from(buf_len) {
            self.put16(p_count, 0);
            return ERROR_BUFFER_OVERFLOW;
        }
        if self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        self.put16(p_count, 1);
        NO_ERROR
    }

    /// Run one of this module's 16-bit calls; `None` when `ord` is not one.
    pub(crate) fn ne_ea_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosOpen2(PSZ, PHFILE, PUSHORT action, ULONG size, USHORT attr,
            // USHORT flags, USHORT mode, PEAOP, ULONG)
            95 => {
                let (eaop, mode, flags, p_action, p_hf, name) = (a.far(4), a.w(8), a.w(10), a.far(18), a.far(22), a.far(26));
                let opened = self.with_scratch(|s| {
                    let rc = self.dos_open(name, s + S_OUT1, s + S_OUT2, u32::from(flags), u32::from(mode));
                    let (hf, action) = (self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0), self.guest_read::<u32>(s.wrapping_add(S_OUT2)).unwrap_or(0));
                    (rc, hf, action)
                })?;
                let (rc, hf, action) = opened;
                if rc != NO_ERROR { return Some(rc); }
                self.put16(p_hf, hf);
                self.put16(p_action, action);
                if eaop != 0 && (action == FILE_CREATED || action == FILE_TRUNCATED) {
                    let rc = self.set_file_eas16(hf as u16, eaop);
                    if rc != NO_ERROR { let _ = self.dos_close(hf); return Some(rc); }
                }
                NO_ERROR
            }
            // DosMkDir2(PSZ, PEAOP, ULONG)
            185 => {
                let (eaop, name) = (a.far(4), a.far(8));
                match self.dos_create_dir(name) {
                    NO_ERROR if eaop != 0 => self.set_path_eas16(name, eaop),
                    rc => rc,
                }
            }
            // DosFindFirst2(PSZ, PHDIR, USHORT attr, PVOID buf, USHORT cb,
            // PUSHORT count, USHORT level, ULONG)
            184 => {
                let (level, p_count, cb, p_buf, attr, p_hdir, spec) =
                    (a.w(4), a.far(6), a.w(10), a.far(12), a.w(16), a.far(18), a.far(22));
                if level != 1 && level != FIL_QUERYEASIZE { return Some(ERROR_INVALID_LEVEL); }
                let hdir = if p_hdir != 0 { self.guest_read::<u16>(p_hdir).unwrap_or(0xFFFF) } else { 0xFFFF };
                self.with_scratch(|s| {
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT1), if hdir == 0xFFFF { 0xFFFF_FFFF } else { u32::from(hdir) });
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT2), 1);
                    let rc = self.dos_find_first(spec, s + S_OUT1, u32::from(attr), s + S_BUF, S_BUF_LEN, s + S_OUT2, u32::from(level));
                    let got = self.guest_read::<u32>(s.wrapping_add(S_OUT1)).unwrap_or(0);
                    self.put16(p_hdir, got);
                    if rc == NO_ERROR { self.shared.ne_find_levels.lock_or_recover().insert(got, level); }
                    if level == FIL_QUERYEASIZE {
                        self.find_result16_eas(rc, s, p_buf, cb, p_count)
                    } else {
                        self.find_result16(rc, s, p_buf, cb, p_count)
                    }
                })?
            }
            // DosEnumAttribute(USHORT reftype, PVOID file, ULONG entry,
            // PVOID buf, ULONG cb, PULONG count, ULONG level, ULONG)
            204 => {
                let (level, p_count, cb, p_buf, entry, p_file, reftype) =
                    (a.d(4), a.far(8), a.d(12), a.far(16), a.d(20), a.far(24), a.w(28));
                let wanted = self.guest_read::<u32>(p_count).unwrap_or(0);
                self.with_scratch(|s| {
                    // A handle reference points to a USHORT here, a ULONG
                    // in the 32-bit call.
                    let file = if u32::from(reftype) == ENUMEA_REFTYPE_FHANDLE {
                        let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT1), u32::from(self.guest_read::<u16>(p_file).unwrap_or(0)));
                        s + S_OUT1
                    } else {
                        p_file
                    };
                    let _ = self.guest_write::<u32>(s.wrapping_add(S_OUT2), wanted);
                    let rc = self.dos_enum_attribute(u32::from(reftype), file, entry, s + S_BUF, S_BUF_LEN, s + S_OUT2, level);
                    if rc != NO_ERROR { return rc; }
                    // DENA2 entries back to DENA1.
                    let n = self.guest_read::<u32>(s.wrapping_add(S_OUT2)).unwrap_or(0) as usize;
                    let Some(raw) = self.guest_read_bytes(s.wrapping_add(S_BUF), S_BUF_LEN as usize) else { return ERROR_INVALID_PARAMETER };
                    let mut eas = Vec::new();
                    let mut at = 0usize;
                    for _ in 0..n {
                        let Some(h) = raw.get(at..at + 8) else { break };
                        let (next, flags, cb_name) = (u32::from_le_bytes([h[0], h[1], h[2], h[3]]) as usize, h[4], h[5] as usize);
                        let cb_value = u16::from_le_bytes([h[6], h[7]]) as usize;
                        let Some(name) = raw.get(at + 8..at + 8 + cb_name) else { break };
                        eas.push(super::ea_list::Fea2 { flags, name: name.to_vec(), value: vec![0; cb_value] });
                        if next == 0 { break; }
                        at += next;
                    }
                    let (dena, count) = build_dena1(&eas, cb as usize);
                    if p_buf == 0 || self.guest_write_bytes(p_buf, &dena).is_none() { return ERROR_INVALID_PARAMETER; }
                    let _ = self.guest_write::<u32>(p_count, count as u32);
                    NO_ERROR
                })?
            }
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
        for (ord, bytes) in [(95, 30), (185, 12), (184, 26), (204, 30)] {
            assert_eq!(l.ne_api_arg_bytes(ord), bytes, "ordinal {ord}");
        }
        assert_eq!(l.find_level16(42), 1, "a handle DosFindFirst2 did not open: level 1");
    }
}
