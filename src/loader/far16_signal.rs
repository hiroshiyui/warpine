// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The two OS/2 1.x signal calls 32-bit programs make through their C
//! library's Far16 thunks (LIBCn's start-up and `kill()`; ADR-0220):
//! `DosSetSigHandler` (DOSCALLS 14) and `DosFlagProcess` (15).
//!
//! After Open Watcom's 16-bit `bsedos.h`: the signals are `SIG_CTRLC` 1,
//! `SIG_KILLPROCESS` 3, `SIG_CTRLBREAK` 4 and the process flags
//! `SIG_PFLG_A`–`C` 5–7; the actions `SIGA_KILL` 0 to `SIGA_ACKNOWLEDGE` 4.
//!
//! Warpine's own (unverified): a handler is recorded and given back as the
//! previous one, but it is 16-bit code and is not called: a 32-bit program
//! gets signals as exceptions (`signals.rs`). A process flag is therefore
//! ignored, its default action, in this process as in another one;
//! `DosFlagProcess` tells whether the process is there.

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::far16::Far16Args;

/// `SIGA_*` actions.
const SIGA_ACCEPT: u16 = 2;
const SIGA_ACKNOWLEDGE: u16 = 4;
/// The 1.x signals: 1 to 7, but 2.
const MAX_SIGNAL16: u16 = 7;
/// The last process flag (`PFLG_C`).
const MAX_FLAG: u16 = 2;
const ERROR_INVALID_FUNCTION_16: u32 = 1;

/// The process's 1.x signal handlers.
#[derive(Debug, Default)]
pub struct Sig16State {
    /// Per signal (index = number): the action and the handler, a far
    /// address (selector, offset).
    actions: [(u16, Option<(u16, u16)>); MAX_SIGNAL16 as usize + 1],
}

impl super::Loader {
    /// Run 16-bit signal call `ord`; `None` when it is not one.
    pub(crate) fn far16_signal_call(&self, ord: u16, a: &Far16Args) -> Option<u32> {
        let rc = match ord {
            // DosSetSigHandler(pfn, PFNSIGHANDLER FAR *pPrev, PUSHORT pAction,
            // USHORT action, USHORT sig)
            14 => {
                let (sig, action, p_action, p_prev, pfn) = (a.w(0), a.w(2), a.far(4), a.far(8), (a.w(14), a.w(12)));
                if sig == 0 || sig > MAX_SIGNAL16 || sig == 2 { return Some(ERROR_INVALID_SIGNAL_NUMBER); }
                if action > SIGA_ACKNOWLEDGE { return Some(ERROR_INVALID_FUNCTION_16); }
                if action == SIGA_ACCEPT && pfn.0 == 0 { return Some(ERROR_INVALID_PARAMETER); }
                // The previous handler and action are written back: checked
                // before the handler changes (ADR-0193 rule 6).
                if (p_prev != 0 && !self.guest_output_ok(p_prev, 4)) || (p_action != 0 && !self.guest_output_ok(p_action, 2)) {
                    return Some(ERROR_INVALID_PARAMETER);
                }
                let mut s = self.shared.sig16.lock_or_recover();
                let (old_action, old) = s.actions[usize::from(sig)];
                if p_prev != 0 {
                    let far = old.map_or(0, |(sel, off)| (u32::from(sel) << 16) | u32::from(off));
                    self.write_out::<u32>(p_prev, far);
                }
                if p_action != 0 { self.write_out::<u16>(p_action, old_action); }
                match action {
                    SIGA_ACKNOWLEDGE => { self.shared.threads.signals.lock_or_recover().acknowledge(u32::from(sig)); }
                    SIGA_ACCEPT => s.actions[usize::from(sig)] = (action, Some(pfn)),
                    _ => s.actions[usize::from(sig)] = (action, None),
                }
                NO_ERROR
            }
            // DosFlagProcess(PID, USHORT action, USHORT flagnum, USHORT arg)
            15 => {
                let (arg, flag, pid) = (a.w(0), a.w(2), u32::from(a.w(6)));
                if flag > MAX_FLAG { return Some(ERROR_INVALID_SIGNAL_NUMBER); }
                if pid == self.shared.process_id() { NO_ERROR } else { self.flag_process(pid, u32::from(flag), arg) }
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
        l.far16_signal_call(ord, &Far16Args { loader: l, base: ARGS }).expect("a signal call")
    }

    #[test]
    fn a_handler_is_recorded_and_given_back() {
        let l = Loader::new_mock();
        // DosSetSigHandler(pfn 87:10, 0, 0, SIGA_ACCEPT, SIG_PFLG_A): the
        // last argument first.
        assert_eq!(call(&l, 14, &[5, SIGA_ACCEPT, 0, 0, 0, 0, 0x10, 0x87]), NO_ERROR);
        assert_eq!(l.shared.sig16.lock_or_recover().actions[5], (SIGA_ACCEPT, Some((0x87, 0x10))));
        assert_eq!(call(&l, 14, &[5, 0, 0, 0, 0, 0, 0, 0]), NO_ERROR);
        assert_eq!(l.shared.sig16.lock_or_recover().actions[5], (0, None));
        assert_eq!(call(&l, 14, &[2, 0, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_SIGNAL_NUMBER);
        assert_eq!(call(&l, 14, &[8, 0, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_SIGNAL_NUMBER);
        assert_eq!(call(&l, 14, &[1, 5, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_FUNCTION_16);
        assert_eq!(call(&l, 14, &[1, SIGA_ACCEPT, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_PARAMETER, "no handler");
    }

    #[test]
    fn a_flag_of_this_process_is_ignored() {
        let l = Loader::new_mock();
        let pid = l.shared.process_id() as u16;
        assert_eq!(call(&l, 15, &[7, 0, 1, pid]), NO_ERROR);
        assert!(!l.shared.threads.signals.lock_or_recover().deliverable(), "nothing for thread 1");
        assert_eq!(call(&l, 15, &[7, 3, 1, pid]), ERROR_INVALID_SIGNAL_NUMBER, "no flag 3");
        assert_eq!(call(&l, 15, &[7, 0, 1, pid ^ 0x4000]), ERROR_INVALID_PROCID);
    }
}
