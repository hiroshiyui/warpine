// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The 16-bit (OS/2 1.x) process, thread, time and error calls of DOSCALLS
//! for NE programs: `DosCwait` (2), `DosEnterCritSec` (3),
//! `DosExitCritSec` (6), `DosGetPrty` (9), `DosKillProcess` (10),
//! `DosSetPrty` (11), `DosResumeThread` (26), `DosSuspendThread` (27),
//! `DosSetDateTime` (28), `DosSleep` (32), `DosGetDateTime` (33),
//! `DosBeep` (50), `DosError` (120), `DosMemAvail` (127), `DosErrClass`
//! (139), `DosExecPgm` (144), `DosGetPPID` (156), `DosQSysInfo` (166).
//!
//! Prototypes and structures from Open Watcom's 16-bit `bsedos.h`
//! (`h/os21x`): each is the 32-bit call of the same job with 16-bit
//! arguments (Pascal order: the last argument nearest the return address).
//! `RESULTCODES` holds two USHORTs here, `DATETIME` is the 32-bit layout.
//! The 32-bit calls write ULONGs, so a call's outputs go through a small
//! block of its own (`with_out_block`), copied to the caller's USHORTs —
//! not the shared scratch of `ne_file16.rs`, as `DosCwait` and
//! `DosExecPgm` may wait.
//!
//! Warpine's choices (unverified): `DosGetPrty` reports regular class,
//! level 0 (the class Warpine runs every thread in; `DosSetPrty` is
//! accepted, as `DosSetPriority`, without effect); `DosGetPPID` answers
//! for the calling process only (another pid: `ERROR_INVALID_PROCID`);
//! `DosMemAvail` is the largest block the allocator can still give;
//! `DosQSysInfo` knows index 0, the maximum path length.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ne_file16::NeArgs;

/// `DosGetPrty`'s answer: `PRTYC_REGULAR` (2) in the high byte, level 0.
const REGULAR_PRIORITY_16: u16 = 0x0200;
/// `DosQSysInfo` index 0: the maximum path length.
const Q_MAX_PATH_LENGTH: u16 = 0;
const MAX_PATH_16: u16 = 260;
/// The 32-bit `RESULTCODES` (two ULONGs) and a PID: the outputs block.
const OUT_BLOCK: u32 = 16;

impl super::Loader {
    /// Run `f` with a block of `OUT_BLOCK` bytes for a 32-bit call's
    /// outputs, freed afterwards.
    pub(crate) fn with_out_block(&self, f: impl FnOnce(u32) -> u32) -> u32 {
        let Some(block) = self.shared.mem_mgr.lock_or_recover().alloc(OUT_BLOCK) else {
            return ERROR_NOT_ENOUGH_MEMORY;
        };
        let _ = self.guest_write_bytes(block, &[0; OUT_BLOCK as usize]);
        let rc = f(block);
        self.shared.mem_mgr.lock_or_recover().free(block);
        rc
    }

    /// Copy the ULONG at `from` to the USHORT at `to` (when `to` is given).
    pub(crate) fn narrow16(&self, from: u32, to: u32) {
        if to != 0 {
            let v = self.guest_read::<u32>(from).unwrap_or(0);
            let _ = self.guest_write::<u16>(to, v as u16);
        }
    }

    /// Run 16-bit call `ord` (16-bit DOSCALLS ordinal) of this module;
    /// `None` when it is not one of them.
    pub(crate) fn ne_proc_call(&self, vcpu_id: u32, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosCwait(USHORT action, USHORT option, PRESULTCODES, PPID, PID)
            2 => {
                let (pid, p_pid, p_res, option, action) = (a.w(0), a.far(2), a.far(6), a.w(10), a.w(12));
                self.with_out_block(|b| {
                    let rc = self.dos_wait_child(u32::from(action), u32::from(option), b, b + 8, u32::from(pid));
                    if rc == NO_ERROR {
                        if p_res != 0 {
                            self.narrow16(b, p_res);
                            self.narrow16(b + 4, p_res.wrapping_add(2));
                        }
                        self.narrow16(b + 8, p_pid);
                    }
                    rc
                })
            }
            3 => self.dos_enter_crit_sec(vcpu_id),
            6 => self.dos_exit_crit_sec(vcpu_id),
            // DosGetPrty(USHORT scope, PUSHORT pPrty, USHORT id)
            9 => {
                let p = a.far(2);
                if p == 0 || self.guest_write::<u16>(p, REGULAR_PRIORITY_16).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
            }
            // DosKillProcess(USHORT action, PID)
            10 => self.dos_kill_process(u32::from(a.w(2)), u32::from(a.w(0))),
            // DosSetPrty(USHORT scope, USHORT class, SHORT delta, USHORT id)
            11 => self.dos_set_priority(u32::from(a.w(6)), u32::from(a.w(4)), a.w(2) as i16 as i32 as u32, u32::from(a.w(0))),
            // DosResumeThread(TID) / DosSuspendThread(TID)
            26 => self.dos_resume_thread(u32::from(a.w(0))),
            27 => self.dos_suspend_thread(vcpu_id, u32::from(a.w(0))),
            // DosSetDateTime / DosGetDateTime(PDATETIME): the 32-bit layout.
            28 => self.dos_set_date_time(a.far(0)),
            33 => self.dos_get_date_time(a.far(0)),
            // DosSleep(ULONG)
            32 => self.dos_sleep(a.d(0)),
            // DosBeep(USHORT freq, USHORT duration)
            50 => self.dos_beep(u32::from(a.w(2)), u32::from(a.w(0))),
            // DosError(USHORT)
            120 => self.dos_error(u32::from(a.w(0))),
            // DosMemAvail(PULONG)
            127 => {
                let p = a.far(0);
                let free = self.shared.mem_mgr.lock_or_recover().largest_free();
                if p == 0 || self.guest_write::<u32>(p, free).is_none() { ERROR_INVALID_PARAMETER } else { NO_ERROR }
            }
            // DosErrClass(USHORT code, PUSHORT class, PUSHORT action, PUSHORT locus)
            139 => {
                let (p_locus, p_action, p_class, code) = (a.far(0), a.far(4), a.far(8), a.w(12));
                self.with_out_block(|b| {
                    let rc = self.dos_err_class(u32::from(code), b, b + 4, b + 8);
                    self.narrow16(b, p_class);
                    self.narrow16(b + 4, p_action);
                    self.narrow16(b + 8, p_locus);
                    rc
                })
            }
            // DosExecPgm(PCHAR objname, SHORT cb, USHORT flags, PSZ args,
            // PSZ env, PRESULTCODES, PSZ name)
            144 => {
                let (p_name, p_res, p_env, p_args, flags, cb, p_obj) =
                    (a.far(0), a.far(4), a.far(8), a.far(12), a.w(16), a.w(18), a.far(20));
                self.with_out_block(|b| {
                    let rc = self.dos_exec_pgm(p_obj, u32::from(cb), u32::from(flags), p_args, p_env, b, p_name);
                    if p_res != 0 {
                        self.narrow16(b, p_res);
                        self.narrow16(b + 4, p_res.wrapping_add(2));
                    }
                    rc
                })
            }
            // DosGetPPID(USHORT pid, PUSHORT pPPid)
            156 => {
                let (p, pid) = (a.far(0), u32::from(a.w(4)));
                if pid != self.shared.process_id() {
                    ERROR_INVALID_PROCID
                } else if p == 0 || self.guest_write::<u16>(p, self.shared.parent_process_id() as u16).is_none() {
                    ERROR_INVALID_PARAMETER
                } else {
                    NO_ERROR
                }
            }
            // DosQSysInfo(USHORT index, PBYTE buf, USHORT cb)
            166 => {
                let (cb, p, index) = (a.w(0), a.far(2), a.w(6));
                if index != Q_MAX_PATH_LENGTH {
                    ERROR_INVALID_PARAMETER
                } else if cb < 2 {
                    ERROR_BUFFER_OVERFLOW
                } else if p == 0 || self.guest_write::<u16>(p, MAX_PATH_16).is_none() {
                    ERROR_INVALID_PARAMETER
                } else {
                    NO_ERROR
                }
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

    /// Arguments at `ARGS`, outputs in a data tile reached by a 16:16
    /// pointer (its LDT selector, offset).
    const ARGS: u32 = 0x5000;
    const OUT: u32 = 0x0003_0000;

    fn setup() -> (Loader, impl Fn(u32) -> [u16; 2]) {
        let l = Loader::new_mock();
        l.set_ldt_tile(OUT, 0xFFFF, false);
        (l, |addr: u32| [(addr & 0xFFFF) as u16, ldt_selector(addr)])
    }

    fn call(l: &Loader, ord: u16, words: &[u16]) -> u32 {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        l.guest_write_bytes(ARGS, &bytes).unwrap();
        l.ne_proc_call(0, ord, &NeArgs { loader: l, base: ARGS }).expect("one of this module's calls")
    }

    #[test]
    fn priority_and_system_info() {
        let (l, far) = setup();
        let p = far(OUT);
        // DosGetPrty(scope, pPrty, id): id, pPrty, scope from the top.
        assert_eq!(call(&l, 9, &[0, p[0], p[1], 0]), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(OUT), Some(REGULAR_PRIORITY_16));
        // DosQSysInfo(index, buf, cb): cb, buf, index.
        assert_eq!(call(&l, 166, &[2, p[0], p[1], 0]), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(OUT), Some(MAX_PATH_16));
        assert_eq!(call(&l, 166, &[1, p[0], p[1], 0]), ERROR_BUFFER_OVERFLOW);
        assert_eq!(call(&l, 166, &[2, p[0], p[1], 1]), ERROR_INVALID_PARAMETER, "only index 0");
    }

    #[test]
    fn error_classes_come_back_as_ushorts() {
        let (l, far) = setup();
        let (loc, act, cls) = (far(OUT), far(OUT + 2), far(OUT + 4));
        l.guest_write_bytes(OUT, &[0xFF; 8]).unwrap();
        assert_eq!(call(&l, 139, &[loc[0], loc[1], act[0], act[1], cls[0], cls[1], 2]), NO_ERROR);
        let block = l.shared.mem_mgr.lock().unwrap().alloc(16).unwrap();
        l.dos_err_class(2, block, block + 4, block + 8);
        for (i, off) in [(0u32, 4u32), (1, 2), (2, 0)] {
            assert_eq!(u32::from(l.guest_read::<u16>(OUT + off).unwrap()), l.guest_read::<u32>(block + 4 * i).unwrap());
        }
        assert_eq!(l.guest_read::<u16>(OUT + 6), Some(0xFFFF), "nothing past the three USHORTs");
    }

    #[test]
    fn parent_pid_of_this_process_only() {
        let (l, far) = setup();
        let p = far(OUT);
        let me = l.shared.process_id() as u16;
        assert_eq!(call(&l, 156, &[p[0], p[1], me]), NO_ERROR);
        assert_eq!(l.guest_read::<u16>(OUT), Some(l.shared.parent_process_id() as u16));
        assert_eq!(call(&l, 156, &[p[0], p[1], me.wrapping_add(1)]), ERROR_INVALID_PROCID);
    }

    #[test]
    fn memory_available_and_unknown_ordinals() {
        let (l, far) = setup();
        let p = far(OUT);
        assert_eq!(call(&l, 127, &[p[0], p[1]]), NO_ERROR);
        assert!(l.guest_read::<u32>(OUT).unwrap() > 0x10_0000, "the allocator's free space");
        assert!(l.ne_proc_call(0, 70, &NeArgs { loader: &l, base: ARGS }).is_none(), "DosOpen is ne_file16's");
    }

    #[test]
    fn every_call_has_its_argument_bytes() {
        let l = Loader::new_mock();
        for (ord, bytes) in [(2, 14), (9, 8), (10, 4), (11, 8), (26, 2), (27, 2), (28, 4), (32, 4), (33, 4),
                             (50, 4), (120, 2), (127, 4), (139, 14), (144, 24), (156, 6), (166, 8)] {
            assert_eq!(l.ne_api_arg_bytes(ord), bytes, "ordinal {ord}");
        }
    }
}
