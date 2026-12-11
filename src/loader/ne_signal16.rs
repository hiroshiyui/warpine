// SPDX-License-Identifier: GPL-3.0-or-later
//
//! OS/2 1.x signals and exit lists for 16-bit programs: `DosSetSigHandler`
//! (14), `DosHoldSignal` (13), `DosSendSignal` (134), `DosFlagProcess`
//! (15) and `DosExitList` (7).
//!
//! After Open Watcom's 16-bit `bsedos.h`: a signal (`SIG_CTRLC` 1,
//! `SIG_KILLPROCESS` 3, `SIG_CTRLBREAK` 4, the process flags
//! `SIG_PFLG_A`–`C` 5–7) goes to thread 1; a handler set with
//! `SIGA_ACCEPT` is called as `VOID PASCAL FAR handler(USHORT sigArg,
//! USHORT sigNum)`, and the signal is held until `SIGA_ACKNOWLEDGE`;
//! `SIGA_IGNORE` drops it, `SIGA_KILL` (the default) ends the process for
//! Ctrl+C, Ctrl+Break and kill, and ignores the flags. An exit-list routine
//! (`EXLST_ADD`) is called at the end of the process as `VOID PASCAL FAR
//! routine(USHORT termCode)` and ends with `DosExitList(EXLST_EXIT)`.
//!
//! The handler call saves thread 1's registers (`Sig16State::saved`) and
//! returns into `SIGNAL_RETURN`, a spot of the thunk tile outside every
//! 16-bit ordinal, where they are put back. An exit-list routine that
//! returns lands on `EXIT_LIST_RETURN` and counts as `EXLST_EXIT`.
//!
//! Warpine's own (unverified): a blocking call thread 1 is in when a signal
//! comes is made again after the handler (not `ERROR_INTERRUPT`); the
//! routines run in the order they were added; `DosExit` in a routine ends
//! it; `DosFlagProcess` flags this process only (another:
//! `ERROR_INVALID_PROCID`) and its argument reaches the handler;
//! `DosSendSignal` sends Ctrl+C or Ctrl+Break as
//! `DosSendSignalException` does.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::ne_file16::NeArgs;
use super::vm_backend::{GuestRegs, VcpuBackend};

/// The thunk-tile spots the handler and exit-list calls return to (no
/// 16-bit DOSCALLS ordinal is this high; the next module starts at 4096).
pub(crate) const SIGNAL_RETURN: u16 = 4094;
pub(crate) const EXIT_LIST_RETURN: u16 = 4095;
/// `SIGA_*` actions.
const SIGA_KILL: u16 = 0;
const SIGA_IGNORE: u16 = 1;
const SIGA_ACCEPT: u16 = 2;
const SIGA_ERROR: u16 = 3;
const SIGA_ACKNOWLEDGE: u16 = 4;
/// `EXLST_*` functions (the low byte of `DosExitList`'s first argument).
const EXLST_ADD: u16 = 1;
const EXLST_REMOVE: u16 = 2;
const EXLST_EXIT: u16 = 3;
/// The 1.x signals: 1 to 7.
const MAX_SIGNAL16: u16 = 7;
const SIG_PFLG_A: u16 = 5;
const ERROR_INVALID_FUNCTION_16: u32 = 1;

/// A far address (selector, offset).
pub(crate) type Far = (u16, u16);

/// Thread 1's registers when a handler was called.
#[derive(Debug, Clone)]
pub(crate) struct Saved {
    regs: GuestRegs,
    cs: u16,
    ds: u16,
    es: u16,
    ss: u16,
}

/// The process's 1.x signal and exit-list state.
#[derive(Debug, Default)]
pub struct Sig16State {
    /// Per signal (index = number): the action and the handler.
    actions: [(u16, Option<Far>); MAX_SIGNAL16 as usize + 1],
    /// `DosHoldSignal` disables less enables.
    hold: u32,
    /// The arguments of the process flags.
    flag_args: [u16; 3],
    saved: Vec<Saved>,
    exit_list: Vec<Far>,
    /// The exit list is running: the routines left, the termination code
    /// and the exit code.
    exiting: Option<(Vec<Far>, u16, u32)>,
}

/// What a 1.x signal does to thread 1 now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Signal16 {
    /// Call the handler: (handler, signal, argument).
    Handler(Far, u16, u16),
    /// The default action: end the process.
    End,
    Nothing,
}

impl Sig16State {
    /// What `signal` does (its handler and action).
    fn on(&mut self, signal: u16) -> Signal16 {
        let (action, handler) = self.actions.get(usize::from(signal)).copied().unwrap_or((SIGA_KILL, None));
        match (action, handler) {
            (SIGA_ACCEPT, Some(h)) => {
                let arg = if signal >= SIG_PFLG_A { self.flag_args[usize::from(signal - SIG_PFLG_A)] } else { signal };
                Signal16::Handler(h, signal, arg)
            }
            (SIGA_IGNORE | SIGA_ERROR, _) => Signal16::Nothing,
            _ if signal >= SIG_PFLG_A => Signal16::Nothing,
            _ => Signal16::End,
        }
    }
}

impl super::Loader {
    /// A signal for thread 1 in 16-bit code: taken unless held.
    pub(crate) fn signal16_action(&self) -> Signal16 {
        let mut s = self.shared.sig16.lock_or_recover();
        if s.hold > 0 || s.exiting.is_some() { return Signal16::Nothing; }
        let threads = &self.shared.threads;
        let signal = {
            let mut signals = threads.signals.lock_or_recover();
            let Some(signal) = signals.take() else {
                threads.signal_pending.store(false, std::sync::atomic::Ordering::Release);
                return Signal16::Nothing;
            };
            if !signals.wants_thread_1() { threads.signal_pending.store(false, std::sync::atomic::Ordering::Release); }
            signal as u16
        };
        let what = s.on(signal);
        if !matches!(what, Signal16::Handler(..)) {
            // Only a handler's signal is held (until SIGA_ACKNOWLEDGE).
            threads.signals.lock_or_recover().acknowledge(u32::from(signal));
        }
        what
    }

    /// Process flag `flag` raised by another process (the listener thread):
    /// posted to thread 1 with its argument, as this process's own
    /// `DosFlagProcess` posts it. A 32-bit program has no process flags,
    /// so it ignores one.
    pub(crate) fn host_flag16(&self, flag: u32) {
        let Some(arg) = super::host_signal::take_flag_arg(flag) else { return };
        if !self.shared.ne_program.load(std::sync::atomic::Ordering::Relaxed) { return; }
        let Ok(f) = u16::try_from(flag) else { return };
        if f > 2 { return; }
        self.shared.sig16.lock_or_recover().flag_args[usize::from(f)] = arg;
        self.post_signal(u32::from(SIG_PFLG_A + f));
    }

    /// Push `words` (lowest address first) below SS:SP and jump to `to`.
    pub(crate) fn call16(&self, vcpu: &mut dyn VcpuBackend, to: Far, words: &[u16]) -> bool {
        let (Ok(mut regs), Ok(mut sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return false };
        let Some(cs) = self.user_code_segment(to.0) else { return false };
        let bytes = 2 * words.len() as u16;
        let sp = regs.rsp as u16;
        if sp < bytes { return false; }
        let new_sp = sp - bytes;
        let frame: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        if self.guest_write_bytes((sregs.ss.base as u32).wrapping_add(u32::from(new_sp)), &frame).is_none() { return false; }
        regs.rsp = u64::from(new_sp);
        regs.rip = u64::from(to.1);
        sregs.cs = cs;
        vcpu.set_regs(&regs).is_ok() && vcpu.set_sregs(&sregs).is_ok()
    }

    /// Call thread 1's handler for `signal` (with `arg`), its registers
    /// saved until it returns to `SIGNAL_RETURN`.
    pub(crate) fn enter_signal16(&self, vcpu: &mut dyn VcpuBackend, handler: Far, signal: u16, arg: u16) -> bool {
        let Some(saved) = self.capture16(vcpu) else { return false };
        // handler(sigArg, sigNum), Pascal: sigNum nearest the return address.
        if !self.call16(vcpu, handler, &[SIGNAL_RETURN, NE_THUNK_SELECTOR, signal, arg]) { return false; }
        self.shared.sig16.lock_or_recover().saved.push(saved);
        true
    }

    /// A handler returned: thread 1's registers back.
    pub(crate) fn leave_signal16(&self, vcpu: &mut dyn VcpuBackend) {
        let Some(saved) = self.shared.sig16.lock_or_recover().saved.pop() else { return };
        self.restore16(vcpu, &saved);
    }

    /// A thread's registers, to come back to with [`Self::restore16`].
    pub(crate) fn capture16(&self, vcpu: &mut dyn VcpuBackend) -> Option<Saved> {
        let (Ok(regs), Ok(sregs)) = (vcpu.get_regs(), vcpu.get_sregs()) else { return None };
        Some(Saved { regs, cs: sregs.cs.selector, ds: sregs.ds.selector, es: sregs.es.selector, ss: sregs.ss.selector })
    }

    /// Registers [`Self::capture16`] kept back, the segments reloaded.
    pub(crate) fn restore16(&self, vcpu: &mut dyn VcpuBackend, saved: &Saved) {
        let _ = vcpu.set_regs(&saved.regs);
        if let Ok(mut sregs) = vcpu.get_sregs() {
            for (seg, sel) in [(&mut sregs.cs, saved.cs), (&mut sregs.ds, saved.ds), (&mut sregs.es, saved.es), (&mut sregs.ss, saved.ss)] {
                if let Some(fresh) = self.gdt_segment(sel) { *seg = fresh; }
            }
            let _ = vcpu.set_sregs(&sregs);
        }
    }

    /// Start the exit list for an ending process (exit code `rc`,
    /// termination code `tc`): false when there is none (or it already
    /// runs).
    pub(crate) fn begin_exit_list16(&self, vcpu: &mut dyn VcpuBackend, rc: u32, tc: u16) -> bool {
        {
            let mut s = self.shared.sig16.lock_or_recover();
            if s.exit_list.is_empty() || s.exiting.is_some() { return false; }
            let routines = s.exit_list.clone();
            s.exiting = Some((routines, tc, rc));
        }
        self.next_exit16(vcpu)
    }

    /// Whether the exit list is running.
    pub(crate) fn exit_list16_running(&self) -> bool {
        self.shared.sig16.lock_or_recover().exiting.is_some()
    }

    /// Call the next exit-list routine; false when none is left (the
    /// process ends with the exit code).
    pub(crate) fn next_exit16(&self, vcpu: &mut dyn VcpuBackend) -> bool {
        let next = {
            let mut s = self.shared.sig16.lock_or_recover();
            let Some((routines, tc, rc)) = s.exiting.as_mut() else { return false };
            if routines.is_empty() { (None, *tc, *rc) } else { (Some(routines.remove(0)), *tc, *rc) }
        };
        match next {
            (Some(routine), tc, _) => {
                if self.call16(vcpu, routine, &[EXIT_LIST_RETURN, NE_THUNK_SELECTOR, tc]) { return true; }
                self.next_exit16(vcpu)
            }
            (None, _, rc) => {
                self.shared.exit_code.store(rc as i32, std::sync::atomic::Ordering::Relaxed);
                self.shared.exit_requested.store(true, std::sync::atomic::Ordering::Relaxed);
                false
            }
        }
    }

    /// Run 16-bit signal or exit-list call `ord`; `None` when it is not one.
    pub(crate) fn ne_signal_call(&self, ord: u16, a: &NeArgs) -> Option<u32> {
        let rc = match ord {
            // DosSetSigHandler(pfn, PFNSIGHANDLER FAR *pPrev, PUSHORT pAction,
            // USHORT action, USHORT sig)
            14 => {
                let (sig, action, p_action, p_prev, pfn) = (a.w(0), a.w(2), a.far(4), a.far(8), (a.w(14), a.w(12)));
                if sig == 0 || sig > MAX_SIGNAL16 || sig == 2 { return Some(ERROR_INVALID_SIGNAL_NUMBER); }
                if action > SIGA_ACKNOWLEDGE { return Some(ERROR_INVALID_FUNCTION_16); }
                let mut s = self.shared.sig16.lock_or_recover();
                let (old_action, old) = s.actions[usize::from(sig)];
                if p_prev != 0 {
                    let far = old.map_or(0, |(sel, off)| (u32::from(sel) << 16) | u32::from(off));
                    let _ = self.guest_write::<u32>(p_prev, far);
                }
                if p_action != 0 { let _ = self.guest_write::<u16>(p_action, old_action); }
                match action {
                    SIGA_ACKNOWLEDGE => { self.shared.threads.signals.lock_or_recover().acknowledge(u32::from(sig)); }
                    SIGA_ACCEPT if pfn.0 == 0 => return Some(ERROR_INVALID_PARAMETER),
                    SIGA_ACCEPT => s.actions[usize::from(sig)] = (action, Some(pfn)),
                    _ => s.actions[usize::from(sig)] = (action, None),
                }
                NO_ERROR
            }
            // DosHoldSignal(USHORT fDisable): 1 holds, 0 releases.
            13 => {
                let mut s = self.shared.sig16.lock_or_recover();
                match a.w(0) {
                    1 => { s.hold += 1; NO_ERROR }
                    0 if s.hold > 0 => { s.hold -= 1; NO_ERROR }
                    0 => NO_ERROR,
                    _ => ERROR_INVALID_FUNCTION_16,
                }
            }
            // DosSendSignal(PID, USHORT sig): Ctrl+C or Ctrl+Break.
            134 => match a.w(0) {
                1 | 4 => self.dos_send_signal_exception(u32::from(a.w(2)), u32::from(a.w(0))),
                _ => ERROR_INVALID_SIGNAL_NUMBER,
            },
            // DosFlagProcess(PID, USHORT action, USHORT flagnum, USHORT arg):
            // this process, or another one through the host (the flag's
            // signal, with its value).
            15 => {
                let (arg, flag, pid) = (a.w(0), a.w(2), u32::from(a.w(6)));
                if flag > 2 { return Some(ERROR_INVALID_SIGNAL_NUMBER); }
                if pid != self.shared.process_id() { return Some(self.flag_process(pid, u32::from(flag), arg)); }
                self.shared.sig16.lock_or_recover().flag_args[usize::from(flag)] = arg;
                self.post_signal(u32::from(SIG_PFLG_A + flag));
                NO_ERROR
            }
            // DosExitList(USHORT fcn, PFNEXITLIST pfn): add or remove (the
            // vCPU loop runs EXLST_EXIT).
            7 => {
                let (pfn, fcn) = ((a.w(2), a.w(0)), a.w(4) & 0xFF);
                let mut s = self.shared.sig16.lock_or_recover();
                match fcn {
                    EXLST_ADD => { if !s.exit_list.contains(&pfn) { s.exit_list.push(pfn); } NO_ERROR }
                    EXLST_REMOVE => match s.exit_list.iter().position(|&r| r == pfn) {
                        Some(i) => { s.exit_list.remove(i); NO_ERROR }
                        None => ERROR_INVALID_FUNCTION_16,
                    },
                    EXLST_EXIT => ERROR_INVALID_FUNCTION_16, // not in an exit list
                    _ => ERROR_INVALID_FUNCTION_16,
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

    const ARGS: u32 = 0x5000;

    fn call(l: &Loader, ord: u16, words: &[u16]) -> u32 {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        l.guest_write_bytes(ARGS, &bytes).unwrap();
        l.ne_signal_call(ord, &NeArgs { loader: l, base: ARGS }).expect("a signal call")
    }

    #[test]
    fn default_actions_handlers_and_ignoring() {
        let mut s = Sig16State::default();
        assert_eq!(s.on(1), Signal16::End, "Ctrl+C ends the process");
        assert_eq!(s.on(SIG_PFLG_A), Signal16::Nothing, "a flag is ignored");
        s.actions[1] = (SIGA_ACCEPT, Some((0x87, 0x10)));
        assert_eq!(s.on(1), Signal16::Handler((0x87, 0x10), 1, 1));
        s.actions[6] = (SIGA_ACCEPT, Some((0x87, 0x20)));
        s.flag_args[1] = 99;
        assert_eq!(s.on(6), Signal16::Handler((0x87, 0x20), 6, 99), "a flag's argument");
        s.actions[4] = (SIGA_IGNORE, None);
        assert_eq!(s.on(4), Signal16::Nothing);
    }

    #[test]
    fn set_sig_handler_hold_and_exit_lists() {
        let l = Loader::new_mock();
        // DosSetSigHandler(pfn, pPrev, pAction, action, sig): sig nearest.
        assert_eq!(call(&l, 14, &[2, SIGA_IGNORE, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_SIGNAL_NUMBER, "SIG_BROKENPIPE");
        assert_eq!(call(&l, 14, &[1, 9, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_FUNCTION_16);
        assert_eq!(call(&l, 14, &[1, SIGA_ACCEPT, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_PARAMETER, "accept without a handler");
        assert_eq!(call(&l, 14, &[1, SIGA_ACCEPT, 0, 0, 0, 0, 0x10, 0x87]), NO_ERROR);
        assert_eq!(l.shared.sig16.lock().unwrap().actions[1], (SIGA_ACCEPT, Some((0x87, 0x10))));
        // DosHoldSignal
        assert_eq!(call(&l, 13, &[1]), NO_ERROR);
        assert_eq!(l.signal16_action(), Signal16::Nothing, "held");
        assert_eq!(call(&l, 13, &[0]), NO_ERROR);
        // DosExitList(fcn, pfn): pfn nearest.
        assert_eq!(call(&l, 7, &[0x30, 0x87, EXLST_ADD]), NO_ERROR);
        assert_eq!(call(&l, 7, &[0x40, 0x87, EXLST_ADD]), NO_ERROR);
        assert_eq!(l.shared.sig16.lock().unwrap().exit_list, vec![(0x87, 0x30), (0x87, 0x40)], "in the order added");
        assert_eq!(call(&l, 7, &[0x30, 0x87, EXLST_REMOVE]), NO_ERROR);
        assert_eq!(call(&l, 7, &[0x30, 0x87, EXLST_REMOVE]), ERROR_INVALID_FUNCTION_16, "not in the list");
        assert_eq!(call(&l, 7, &[0, 0, EXLST_EXIT]), ERROR_INVALID_FUNCTION_16, "not running");
        // DosFlagProcess to another process.
        assert_eq!(call(&l, 15, &[0, 0, 0, l.shared.process_id() as u16 + 1]), ERROR_INVALID_PROCID);
    }

    #[test]
    fn every_call_has_its_argument_bytes_and_the_return_spots_are_free() {
        let l = Loader::new_mock();
        for (ord, bytes) in [(14, 16), (13, 2), (134, 4), (15, 8), (7, 6)] {
            assert_eq!(l.ne_api_arg_bytes(ord), bytes, "ordinal {ord}");
        }
        for spot in [SIGNAL_RETURN, EXIT_LIST_RETURN] {
            assert_eq!(l.ne_api_arg_bytes(spot), 0);
            assert!(u32::from(spot) < KBDCALLS_BASE);
            assert!(!super::super::ne_names16::NAMES16.iter().any(|&(m, o, _)| m == "DOSCALLS" && o == spot));
        }
    }
}
