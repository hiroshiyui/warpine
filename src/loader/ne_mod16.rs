// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The 16-bit (OS/2 1.x) module and resource calls of DOSCALLS for NE
//! programs: `DosLoadModule` (44), `DosGetProcAddr` (45), `DosFreeModule`
//! (46), `DosGetModHandle` (47), `DosGetModName` (48), `DosQAppType`
//! (163), `DosGetResource` (155), `DosGetResource2` (207),
//! `DosFreeResource` (208).
//!
//! Prototypes from Open Watcom's 16-bit `bsedos.h`. A 16-bit `HMODULE` is a
//! USHORT: Warpine's module handles (from 0x1000) fit. The built-in modules
//! with 16-bit entry points (DOSCALLS, VIOCALLS, KBDCALLS, MOUCALLS,
//! SESMGR, NLS, MSG) give far pointers into the 16-bit thunk tile:
//! `DosGetProcAddr` takes an ordinal (a `PSZ` whose selector is 0, or
//! `"#n"`) or a 1.x name (`ne_names16.rs`). A program's resources are its
//! NE resource segments (`ne.rs`), registered at load time:
//! `DosGetResource` gives the segment's selector, `DosGetResource2` a far
//! pointer to it.
//!
//! A DLL of the program's own loads with `ne_dll16.rs` (ADR-0136);
//! `DosGetProcAddr` finds its entries by ordinal or exported name.
//!
//! Warpine's own (unverified): a DLL that cannot load is its error
//! (`ERROR_FILE_NOT_FOUND` when it is nowhere), the failing module's name
//! in the failure buffer; an entry point Warpine's 16-bit dispatcher
//! does not run is `ERROR_PROC_NOT_FOUND`, so a program probing for it
//! falls back; `DosFreeModule` of a built-in module succeeds; a resource
//! that is not there is `ERROR_INVALID_PARAMETER`, as the 32-bit call
//! answers 6.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ne_file16::NeArgs;

const ERROR_PROC_NOT_FOUND: u32 = 127;
const ERROR_BAD_LENGTH: u32 = 24;
/// The built-in modules with a 16-bit entry point in the thunk tile.
const MODULES16: [&str; 10] = ["DOSCALLS", "QUECALLS", "VIOCALLS", "KBDCALLS", "MOUCALLS", "SESMGR", "NLS", "MSG", "PMSHAPI", "OS2SM"];

/// The ordinal a `DosGetProcAddr` name asks for: `"#n"`, or a 1.x name.
fn proc_ordinal(module: &str, name: &str) -> Option<u16> {
    match name.strip_prefix('#') {
        Some(n) => n.parse().ok(),
        None => super::ne_names16::ordinal16(module, name),
    }
}

impl super::Loader {
    /// Whether the 16-bit dispatcher runs `module`'s entry point `ordinal`.
    fn ne_knows(&self, module: &str, ordinal: u16) -> bool {
        const NO_ARGUMENTS: [u16; 2] = [3, 6]; // DosEnterCritSec, DosExitCritSec
        let Some(off) = super::ne_exec::thunk_offset_16(module, ordinal) else { return false };
        self.ne_api_arg_bytes(off) != 0 || (module == "DOSCALLS" && NO_ARGUMENTS.contains(&ordinal))
    }

    /// The built-in module with 16-bit entry points that `hmod` names.
    fn module16(&self, hmod: u16) -> Option<&'static str> {
        let dlls = self.shared.dll_mgr.lock_or_recover();
        let dll = dlls.find_by_handle(u32::from(hmod)).filter(|d| d.is_builtin)?;
        MODULES16.into_iter().find(|m| *m == dll.name)
    }

    /// Run 16-bit module or resource call `ord`; `None` when it is not one.
    pub(crate) fn ne_mod_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosLoadModule(PSZ fail, USHORT cb, PSZ name, PHMODULE)
            44 => {
                let (ph, p_name, cb, p_fail) = (a.far(0), a.far(4), a.w(8), a.far(10));
                let name = self.read_guest_string(p_name);
                let upper = name.to_ascii_uppercase();
                let stem = upper.strip_suffix(".DLL").unwrap_or(&upper);
                if !MODULES16.contains(&stem) && module_base(stem).is_none() {
                    // A DLL of the program's own (ne_dll16.rs): its
                    // initialization runs before the call returns.
                    match self.load_module16(&name) {
                        Ok(h) => if self.guest_write::<u16>(ph, h as u16).is_some() { NO_ERROR } else { ERROR_INVALID_PARAMETER },
                        Err((rc, failed)) => {
                            if p_fail != 0 && cb > 0 {
                                let n = failed.len().min(usize::from(cb) - 1);
                                // best effort: the load failed with rc, which is the result; a
                                // name buffer that cannot take the failing name does not change it.
                                let _ = self.guest_write_bytes(p_fail, &[&failed.as_bytes()[..n], &[0]].concat());
                            }
                            rc
                        }
                    }
                } else {
                    self.with_out_block(|b| match self.dos_query_module_handle(p_name, b) {
                        NO_ERROR => { self.narrow16(b, ph); NO_ERROR }
                        e => e,
                    })
                }
            }
            // DosGetProcAddr(HMODULE, PSZ name, PFN FAR *)
            45 => {
                let (ppfn, (name_off, name_sel), hmod) = (a.far(0), (a.w(4), a.w(6)), a.w(8));
                match self.module16(hmod) {
                    // A DLL of the program's own (NE, or 32-bit with
                    // 16-bit entry points): its entries.
                    None => {
                        let found = if name_sel == 0 { self.entry16(u32::from(hmod), Some(name_off), None) } else {
                            let name = self.read_guest_string(a.far(4));
                            match name.strip_prefix('#').map(str::parse::<u16>) {
                                Some(Ok(o)) => self.entry16(u32::from(hmod), Some(o), None),
                                Some(Err(_)) => Err(ERROR_PROC_NOT_FOUND),
                                None => self.entry16(u32::from(hmod), None, Some(&name)),
                            }
                        };
                        match found {
                            Ok(pfn) => if ppfn == 0 || self.guest_write::<u32>(ppfn, pfn).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR },
                            // An ordinal the DLL lacks is not found either.
                            Err(182) => ERROR_PROC_NOT_FOUND,
                            Err(e) => e,
                        }
                    }
                    Some(module) => {
                        let ordinal = if name_sel == 0 { Some(name_off) } else { proc_ordinal(module, &self.read_guest_string(a.far(4))) };
                        match ordinal.filter(|&o| self.ne_knows(module, o)).and_then(|o| super::ne_exec::thunk_offset_16(module, o)) {
                            Some(off) => {
                                let pfn = (u32::from(NE_THUNK_SELECTOR) << 16) | u32::from(off);
                                if ppfn == 0 || self.guest_write::<u32>(ppfn, pfn).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
                            }
                            None => ERROR_PROC_NOT_FOUND,
                        }
                    }
                }
            }
            // DosFreeModule(HMODULE)
            46 => if self.module16(a.w(0)).is_some() { NO_ERROR } else {
                self.free_module16(u32::from(a.w(0))).unwrap_or(ERROR_INVALID_HANDLE)
            },
            // DosGetModHandle(PSZ name, PHMODULE)
            47 => {
                let (ph, p_name) = (a.far(0), a.far(4));
                self.with_out_block(|b| match self.dos_query_module_handle(p_name, b) {
                    NO_ERROR => { self.narrow16(b, ph); NO_ERROR }
                    e => e,
                })
            }
            // DosGetModName(HMODULE, USHORT cb, PCHAR buf)
            48 => {
                let (buf, cb, hmod) = (a.far(0), a.w(4), a.w(6));
                let exe = self.guest_read::<u32>(PIB_BASE + 0x08).unwrap_or(0);
                let h = if u32::from(hmod) == exe { EXE_MODULE_HANDLE } else { u32::from(hmod) };
                match self.module_name(h) {
                    None => ERROR_INVALID_HANDLE,
                    Some(n) if n.len() + 1 > usize::from(cb) => ERROR_BAD_LENGTH,
                    Some(n) => if self.guest_write_bytes(buf, &[n.as_bytes(), &[0]].concat()).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR },
                }
            }
            // DosQAppType(PSZ, PUSHORT)
            163 => {
                let (p_type, p_name) = (a.far(0), a.far(4));
                self.with_out_block(|b| match self.dos_query_app_type(p_name, b) {
                    NO_ERROR => { self.narrow16(b, p_type); NO_ERROR }
                    e => e,
                })
            }
            // DosGetResource(HMODULE, USHORT type, USHORT name, PSEL) /
            // DosGetResource2(…, PULONG): the resource segment.
            155 | 207 => {
                let (out, name, typ, hmod) = (a.far(0), a.w(4), a.w(6), a.w(8));
                let exe = self.guest_read::<u32>(PIB_BASE + 0x08).unwrap_or(0) as u16;
                let module = if hmod == 0 || hmod == exe { super::managers::EXE_RESOURCE_MODULE } else { u32::from(hmod) };
                let found = self.shared.resource_mgr.lock_or_recover().find(module, typ, name);
                match found {
                    None => ERROR_INVALID_PARAMETER,
                    Some((addr, _)) => {
                        let sel = super::infoseg::tile_selector(addr);
                        let ok = if ord == 155 {
                            self.guest_write::<u16>(out, sel).is_some()
                        } else {
                            self.guest_write::<u32>(out, u32::from(sel) << 16).is_some()
                        };
                        if out != 0 && ok { NO_ERROR } else { ERROR_INVALID_PARAMETER }
                    }
                }
            }
            // DosFreeResource(PBYTE)
            208 => NO_ERROR,
            _ => return None,
        };
        Some(rc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedures_by_ordinal_or_name() {
        assert_eq!(proc_ordinal("DOSCALLS", "#94"), Some(94));
        assert_eq!(proc_ordinal("DOSCALLS", "DOSGETPID"), Some(94));
        assert_eq!(proc_ordinal("VIOCALLS", "VioWrtTTY"), Some(19));
        assert_eq!(proc_ordinal("DOSCALLS", "NoSuchCall"), None);
    }

    #[test]
    fn the_dispatcher_knows_its_calls() {
        let l = super::super::Loader::new_mock();
        assert!(l.ne_knows("DOSCALLS", 94), "DosGetPID");
        assert!(l.ne_knows("DOSCALLS", 3), "DosEnterCritSec: no arguments");
        assert!(l.ne_knows("VIOCALLS", 19), "VioWrtTTY");
        assert!(!l.ne_knows("DOSCALLS", 69), "DosPortAccess");
        assert!(l.ne_knows("QUECALLS", 1), "DosReadQueue (ne_que16.rs)");
        assert!(!l.ne_knows("PMWIN", 1), "no 16-bit thunks");
    }
}
