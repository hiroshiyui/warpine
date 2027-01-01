// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 KBDCALLS (Keyboard) API implementations.

use super::vm_backend::VcpuBackend;
use log::{debug, warn};
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::console::KeyInput;
use super::kbd_focus::Access;
use super::key_codes::Key;
use super::kbd_line::{KeyIn, LineEditor};

/// `KBDINFO`'s size, its `cb`.
const KBDINFO_SIZE: u16 = 10;
/// Size of `KBDKEYINFO` (chChar, chScan, fbStatus, bNlsShift, fsState, time).
const KBDKEYINFO_SIZE: usize = 10;
/// Size of a `KBDTRANS`, as far as `KbdXlate` writes it.
const KBDTRANS_WRITTEN: usize = 16;
/// The calls given a keyboard handle, 0 or one of `KbdOpen`'s:
/// KbdSetCustXt, KbdGetCp, KbdCharIn, KbdSetCp, KbdStringIn, KbdGetStatus,
/// KbdSetStatus, KbdGetFocus, KbdFlushBuffer, KbdXlate, KbdFreeFocus,
/// KbdPeek, KbdGetHWID, KbdSetHWID (KbdClose looks itself).
const HANDLE_CALLS: &[u32] = &[1, 3, 4, 5, 9, 10, 11, 12, 13, 14, 18, 22, 24, 25];
/// The calls that read keys or drop them: KbdCharIn, KbdStringIn,
/// KbdFlushBuffer, KbdPeek.
const READS: &[u32] = &[4, 9, 13, 22];
/// The calls whose pages name no error for a detached process: KbdSynch,
/// KbdSetFgnd.
const NO_SESSION_CALLS: &[u32] = &[7, 21];
/// The most bytes `KbdStringIn` reads.
const KBD_STRING_IN_MAX: u32 = 255;
/// `KBDHWID`'s size, the least `cb` `KbdGetHWID` takes ("the minimum input
/// length value allowed is 2"), and the least to set an ID: cb and idKbd.
const KBDHWID_SIZE: u16 = 8;
const KBDHWID_MIN: u16 = 2;
const KBDHWID_ID: u16 = 4;

/// How long a wait for a key (`KbdCharIn`, `DosRead` of the keyboard)
/// sleeps before it looks again at whether to stop: what stops it (the
/// process's end, a signal for thread 1, `DosKillThread`) and every key
/// notify `kbd_cond`, so this is only a safety net. An idle program
/// waiting for a key woke 20 times a second with 50 ms (2026-12-09).
pub(crate) const KEY_WAIT_SAFETY: Duration = Duration::from_secs(1);

impl super::Loader {
    pub(crate) fn handle_kbdcalls(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> super::ApiResult {
        let Ok(regs) = vcpu.get_regs() else { return super::api_dispatch::host_failure() };
        let esp = regs.rsp;
        // An argument past the end of guest memory reads 0, never a host
        // panic (code review 2026-12-03).
        let read_stack = |off: u64| -> u32 { self.guest_read::<u32>((esp.wrapping_add(off)) as u32).unwrap_or(0) };
        super::ApiResult::Normal(self.kbdcalls_with(vcpu_id, ordinal, &read_stack))
    }

    /// The call `ordinal` with its arguments read by `read_stack(offset)`
    /// as Pascal stack slots (the last argument at offset 4): from a
    /// 32-bit caller's stack, or a 16-bit caller's arguments widened
    /// (`far16_sub.rs`).
    pub(crate) fn kbdcalls_with(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> u32 {
        // The handle is the last parameter, at offset 4, of these calls.
        if self.shared.is_detached() && !NO_SESSION_CALLS.contains(&ordinal) { return ERROR_KBD_DETACHED; }
        if HANDLE_CALLS.contains(&ordinal)
            && !self.shared.console_mgr.lock_or_recover().kbd.valid(read_stack(4)) {
            return ERROR_KBD_INVALID_HANDLE;
        }
        let tid = super::threads::tid_of_vcpu(vcpu_id);
        if READS.contains(&ordinal) && self.shared.kbd_focus.is_own_way(read_stack(4) as u16, tid) { return ERROR_KBD_FOCUS_REQUIRED; }

        // KBDCALLS uses Pascal calling convention: last arg at ESP+4.
        match ordinal {
            // Replacing KBD calls is refused (ADR-0220): KbdRegister, and
            // KbdDeRegister, which has nothing to undo.
            8 => ERROR_KBD_REGISTER,
            20 => ERROR_KBD_DEREGISTER,
            // KbdCharIn(pKeyInfo, wait, hkbd) → ESP+4=hkbd, +8=wait, +12=pKeyInfo
            4  => self.kbd_char_in(read_stack(12), read_stack(8), read_stack(4)),
            // KbdGetStatus(pInfo, hkbd) → ESP+4=hkbd, +8=pInfo
            10 => self.kbd_get_status(read_stack(8)),
            // KbdStringIn(pBuf, pLen, wait, hkbd) → ESP+4=hkbd, +8=wait, +12=pLen, +16=pBuf
            9  => self.kbd_string_in(read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // KbdPeek(pKeyInfo, hkbd) → ESP+4=hkbd, +8=pKeyInfo
            22 => self.kbd_peek(read_stack(8), read_stack(4)),
            // KbdFlushBuffer(hkbd) → ESP+4=hkbd
            13 => self.kbd_flush_buffer(read_stack(4)),
            // KbdSetStatus(pInfo, hkbd) → ESP+4=hkbd, +8=pInfo
            11 => self.kbd_set_status(read_stack(8)),
            // KbdGetCp(ulReserved, pidCP, hkbd) → ESP+4=hkbd, +8=pidCP, +12=ulReserved
            3  => self.kbd_get_cp(read_stack(12), read_stack(8)),
            // KbdSetCp(usReserved, idCP, hkbd) → ESP+4=hkbd, +8=idCP, +12=usReserved
            5  => self.kbd_set_cp(read_stack(12), read_stack(8), read_stack(4)),
            // KbdGetHWID(pHwid, hkbd) → ESP+4=hkbd, +8=pHwid
            24 => self.kbd_get_hwid(read_stack(8)),
            // KbdSetHWID(pHwid, hkbd) → ESP+4=hkbd, +8=pHwid
            25 => self.kbd_set_hwid(read_stack(8)),
            // KbdSetCustXt(pTable, hkbd) → ESP+4=hkbd, +8=pTable
            1  => self.kbd_set_cust_xt(read_stack(8), read_stack(4)),
            // KbdSetFgnd(): a priority boost for the keyboard's owner;
            // host threads have no such boost, so nothing to do (unverified).
            21 => { debug!("  KbdSetFgnd"); NO_ERROR },
            // KbdOpen(phkbd) → ESP+4=phkbd
            23 => self.kbd_open(read_stack(4), tid),
            // KbdClose(hkbd) → ESP+4=hkbd
            17 => self.kbd_close(read_stack(4), tid),
            // KbdGetFocus(fWait, hkbd) → ESP+4=hkbd, +8=fWait; KbdFreeFocus(hkbd) → ESP+4=hkbd
            12 => self.kbd_get_focus(read_stack(8), read_stack(4), tid),
            18 => self.kbd_free_focus(read_stack(4)),
            // KbdXlate(pKbdTrans, hkbd) → ESP+4=hkbd, +8=pKbdTrans
            14 => self.kbd_xlate(read_stack(8)),
            // KbdSynch(fWait) → ESP+4=fWait
            7  => { debug!("  KbdSynch"); NO_ERROR },
            _ => { warn!("Warning: Unknown KBDCALLS Ordinal {}", ordinal); NO_ERROR }
        }
    }

    /// Pascal calling convention argument byte count for stack cleanup.
    pub(crate) fn kbdcalls_arg_bytes(&self, ordinal: u32) -> u64 {
        match ordinal {
            4 => 12, 10 => 8, 9 => 16,
            22 => 8, 13 => 4, 11 => 8, 3 => 12, 5 => 12, 24 => 8,
            23 => 4, 17 => 4, 12 => 8, 18 => 4, 7 => 4, 14 => 8,
            25 => 8, 1 => 8, 21 => 0,
            8 => 12, // KbdRegister
            _ => 0,
        }
    }

    /// KbdCharIn (ordinal 4): read a character from the keyboard.
    /// Fills KBDKEYINFO struct: charcode(u8), scancode(u8), status(u8), reserved(u8),
    /// shift state(u16), time(u32) at +6 — total 10 bytes.
    fn kbd_char_in(&self, p_key_info: u32, wait: u32, hkbd: u32) -> u32 {
        let wait = wait & 0xFFFF;
        debug!("  KbdCharIn(wait={})", wait);
        if wait > IO_NOWAIT { return ERROR_KBD_INVALID_IOWAIT; }
        // The record is checked before a key is taken (ADR-0193 rule 6):
        // a key read into a record that cannot be written would be lost.
        if !self.key_info_ok(p_key_info) { return ERROR_KBD_PARAMETER; }
        super::kbd_reading::reads_key(&self.shared);
        let access = self.shared.kbd_focus.access(hkbd as u16);
        if access == Access::Refused || access == Access::Waits && wait == IO_NOWAIT { return ERROR_KBD_FOCUS_REQUIRED; }
        // A cursor position report (`ESC[6n`) comes before any key.
        let reply = if access == Access::Reads { self.shared.console_mgr.lock_or_recover().ansi_reply.pop_front() } else { None };
        if let Some(b) = reply {
            self.write_key(p_key_info, super::key_codes::Key { ch: b, scan: 0, state: 0, time: 0 });
            return NO_ERROR;
        }

        if self.shared.use_sdl_text.load(Ordering::Relaxed) {
            // SDL text mode: block on the keyboard condvar queue.
            let mut queue = self.shared.kbd_queue.lock().unwrap();
            let ki = loop {
                if self.stop_or_restart() { return ERROR_INVALID_FUNCTION; }
                // Another thread may bind the keyboard during the wait.
                let access = self.shared.kbd_focus.access(hkbd as u16);
                if access == Access::Refused { return ERROR_KBD_FOCUS_REQUIRED; }
                if access == Access::Reads && let Some(ki) = super::key_relay::take_key(&self.shared, &mut queue) { break ki; }
                if wait == 1 {
                    // IO_NOWAIT: return immediately with status 0 (no char)
                    self.write_no_key(p_key_info);
                    return NO_ERROR;
                }
                // IO_WAIT: sleep on the condvar, which a key, the process's
                // end, a signal for thread 1 and DosKillThread all notify.
                let (new_queue, _) = self.shared.kbd_cond
                    .wait_timeout(queue, KEY_WAIT_SAFETY)
                    .unwrap();
                queue = new_queue;
            };
            // fbStatus: 0x40 = final ASCII char; 0x02 = secondary conversion
            // (extended/function key).  4OS2's GetKeystroke checks fbStatus & 0x02
            // together with chChar == 0 to distinguish extended keys: when both are
            // true it returns (chScan | 0x100) so arrow keys and F-keys are
            // recognised.  Regular printable keys and backspace keep 0x40.
            self.write_window_key(p_key_info, ki);
            return NO_ERROR;
        }

        // Standard input as data. A key KbdPeek read is the next one.
        self.kbd_char_in_host(p_key_info, wait, hkbd, || {
            let mut console = self.shared.console_mgr.lock_or_recover();
            let peeked = console.kbd.peeked.take();
            peeked.map_or_else(|| console.read_key(), KeyInput::Key)
        })
    }

    /// End the process because a waiting keyboard read found the end of
    /// standard input: no key will ever come, and
    /// waiting is `KbdCharIn`'s contract, so Warpine ends the program as
    /// `DosExit(EXIT_PROCESS, EXIT_CODE_KBD_END_OF_INPUT)` would — its own
    /// choice; the KBD reference lists no end-of-input error.
    fn kbd_end_of_input(&self) -> u32 {
        debug!("  keyboard read at the end of piped input: ending the process");
        // As DosExit(EXIT_PROCESS) would: thread 1 runs the exit list
        // (TC_EXIT) and ends the process; this call, on thread 1, gives up
        // so that it can (another thread gets the error and is stopped).
        super::signals::request_termination(&self.shared, EXIT_CODE_KBD_END_OF_INPUT as u32, TC_EXIT);
        self.shared.kbd_cond.notify_all();
        self.interrupt_restart();
        ERROR_KBD_NO_DEVICE
    }

    /// `KbdCharIn` from the host's standard input (`read` gives a key or
    /// says why it has none).
    fn kbd_char_in_host(&self, p_key_info: u32, wait: u32, hkbd: u32, mut read: impl FnMut() -> KeyInput) -> u32 {
        let since = std::time::Instant::now();
        loop {
            if self.stop_or_restart() { return ERROR_INVALID_FUNCTION; }

            let access = self.shared.kbd_focus.access(hkbd as u16);
            if access == Access::Refused { return ERROR_KBD_FOCUS_REQUIRED; }
            let key = match if access == Access::Reads { read() } else { KeyInput::Empty } {
                // Ctrl+C is a signal, not a character (cooked mode).
                KeyInput::Key(k) if !k.is_ext() && self.keyboard_signal(k.ch) => None,
                KeyInput::Key(k) => Some(k),
                KeyInput::Empty => None,
                // A non-waiting call still just reports "no character".
                KeyInput::End if wait != IO_NOWAIT => return self.kbd_end_of_input(),
                KeyInput::End => None,
            };

            if let Some(key) = key {
                self.write_key(p_key_info, key);
                return NO_ERROR;
            }

            if wait == IO_NOWAIT {
                self.write_no_key(p_key_info);
                return NO_ERROR;
            }

            std::thread::sleep(super::interrupt::pause_between_looks(since));
        }
    }

    /// KbdGetStatus (ordinal 10): the logical keyboard's status
    /// (`KBDINFO`), as `KbdSetStatus` left it.
    fn kbd_get_status(&self, p_status: u32) -> u32 {
        debug!("  KbdGetStatus");
        let Some(cb) = self.guest_read::<u16>(p_status) else { return ERROR_KBD_PARAMETER };
        // "10: only valid value."
        if cb != KBDINFO_SIZE { return ERROR_KBD_INVALID_LENGTH; }
        let k = self.shared.console_mgr.lock_or_recover().kbd.clone();
        let bytes: Vec<u8> = [KBDINFO_SIZE, k.mask, k.turnaround, k.interim, k.shift]
            .iter().flat_map(|v| v.to_le_bytes()).collect();
        if self.guest_write_bytes(p_status, &bytes).is_none() { return ERROR_KBD_PARAMETER; }
        NO_ERROR
    }

    /// Fill a `KBDKEYINFO` with a key from the host's input: fbStatus
    /// `KBDTRF_FINAL_CHAR_IN`, or 0x02 for an extended key, as the SDL
    /// windows report them.
    fn write_key(&self, p: u32, key: Key) { self.write_key_info(p, key, if key.is_ext() { 0x02 } else { 0x40 }); }

    /// Fill a `KBDKEYINFO` with a key of this process's window.
    fn write_window_key(&self, p: u32, ki: super::KbdKeyInfo) {
        let key = Key { ch: ki.ch, scan: ki.scan, state: ki.state, time: ki.time };
        self.write_key_info(p, key, if ki.ch == 0 { 0x02 } else { 0x40 });
    }

    /// Fill a `KBDKEYINFO` for no key: zeros, so fbStatus 0.
    fn write_no_key(&self, p: u32) { self.write_out_bytes(p, &[0; KBDKEYINFO_SIZE]); }

    /// Whether a `KBDKEYINFO` at `p` can take a key.
    fn key_info_ok(&self, p: u32) -> bool { self.guest_output_ok(p, KBDKEYINFO_SIZE) }

    /// Fill a `KBDKEYINFO` (chChar, chScan, fbStatus, bNlsShift, fsState,
    /// time; 10 bytes), checked by [`Self::key_info_ok`] first.
    fn write_key_info(&self, p: u32, key: Key, status: u8) {
        let mut rec = [key.ch, key.scan, status, 0, 0, 0, 0, 0, 0, 0];
        rec[4..6].copy_from_slice(&key.state.to_le_bytes());
        let time = if key.time != 0 { key.time } else { super::stubs::ms_count() };
        rec[6..10].copy_from_slice(&time.to_le_bytes());
        self.write_out_bytes(p, &rec);
    }

    /// KbdPeek (ordinal 22): the next key without taking it; a record of
    /// zeros (fbStatus 0) when none is waiting.
    fn kbd_peek(&self, p_key_info: u32, hkbd: u32) -> u32 {
        debug!("  KbdPeek");
        if !self.key_info_ok(p_key_info) { return ERROR_KBD_PARAMETER; }
        if self.shared.kbd_focus.access(hkbd as u16) != Access::Reads { return ERROR_KBD_FOCUS_REQUIRED; }
        super::kbd_reading::reads_key(&self.shared);
        let reply = self.shared.console_mgr.lock_or_recover().ansi_reply.front().copied();
        if let Some(b) = reply {
            self.write_key(p_key_info, Key { ch: b, scan: 0, state: 0, time: 0 });
            return NO_ERROR;
        }
        if self.shared.use_sdl_text.load(Ordering::Relaxed) {
            let next = super::key_relay::peek_key(&self.shared, &self.shared.kbd_queue.lock().unwrap());
            match next {
                Some(ki) => self.write_window_key(p_key_info, ki),
                None => self.write_no_key(p_key_info),
            }
            return NO_ERROR;
        }
        let mut console = self.shared.console_mgr.lock_or_recover();
        if console.kbd.peeked.is_none()
            && let KeyInput::Key(key) = console.read_key()
            && (key.is_ext() || !self.keyboard_signal(key.ch))
        {
            // The KbdCharIn after it gives the same record.
            console.kbd.peeked = Some(Key { time: if key.time != 0 { key.time } else { super::stubs::ms_count() }, ..key });
        }
        let peeked = console.kbd.peeked;
        drop(console);
        match peeked {
            Some(key) => self.write_key(p_key_info, key),
            None => self.write_no_key(p_key_info),
        }
        NO_ERROR
    }

    /// KbdFlushBuffer (ordinal 13): drop every key typed ahead, once `hkbd`
    /// "has access to the physical keyboard".
    fn kbd_flush_buffer(&self, hkbd: u32) -> u32 {
        debug!("  KbdFlushBuffer");
        if let Some(rc) = self.kbd_focus_refusal(hkbd, true) { return rc; }
        self.shared.kbd_queue.lock().unwrap().clear();
        let mut console = self.shared.console_mgr.lock_or_recover();
        console.kbd.peeked = None;
        console.ansi_reply.clear();
        console.drop_typed_ahead();
        NO_ERROR
    }

    /// KbdSetStatus (ordinal 11): set the echo and input modes, the
    /// turnaround character, the interim and shift states (`KBDINFO`, whose
    /// `fsMask` says what to change). Warpine records them for
    /// `KbdGetStatus`; its reads do not act on them yet.
    fn kbd_set_status(&self, p_info: u32) -> u32 {
        use super::vio_text::{KEYBOARD_ASCII_MODE, KEYBOARD_BINARY_MODE, KEYBOARD_ECHO_OFF, KEYBOARD_ECHO_ON};
        const MODIFY_STATE: u16 = 0x0010;
        const MODIFY_INTERIM: u16 = 0x0020;
        const MODIFY_TURNAROUND: u16 = 0x0040;
        const TWO_BYTE_TURNAROUND: u16 = 0x0080;
        const SHIFT_REPORT: u16 = 0x0100;
        const RESERVED: u16 = 0xFE00;
        let field = |off: u32| self.guest_read::<u16>(p_info.wrapping_add(off));
        let (Some(cb), Some(mask), Some(turn), Some(interim), Some(shift)) =
            (field(0), field(2), field(4), field(6), field(8)) else { return ERROR_KBD_PARAMETER };
        debug!("  KbdSetStatus(mask=0x{mask:04X})");
        if cb != KBDINFO_SIZE { return ERROR_KBD_INVALID_LENGTH; }
        if mask & RESERVED != 0 { return ERROR_KBD_PARAMETER; }
        // "Shift return (bit 8 in sysstate) must be disabled in ASCII mode";
        // Warpine has no record of the shift keys alone in binary mode
        // either (unverified: the error).
        if mask & SHIFT_REPORT != 0 { return ERROR_KBD_INVALID_INPUT_MASK; }
        let echo = mask & (KEYBOARD_ECHO_ON | KEYBOARD_ECHO_OFF);
        let mode = mask & (KEYBOARD_BINARY_MODE | KEYBOARD_ASCII_MODE);
        if echo == KEYBOARD_ECHO_ON | KEYBOARD_ECHO_OFF { return ERROR_KBD_INVALID_ECHO_MASK; }
        if mode == KEYBOARD_BINARY_MODE | KEYBOARD_ASCII_MODE { return ERROR_KBD_INVALID_INPUT_MASK; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        let k = &mut console.kbd;
        if echo != 0 { k.mask = (k.mask & !(KEYBOARD_ECHO_ON | KEYBOARD_ECHO_OFF)) | echo; }
        if mode != 0 { k.mask = (k.mask & !(KEYBOARD_BINARY_MODE | KEYBOARD_ASCII_MODE)) | mode; }
        if mask & MODIFY_STATE != 0 { k.shift = shift; }
        if mask & MODIFY_INTERIM != 0 { k.interim = interim; }
        if mask & MODIFY_TURNAROUND != 0 {
            k.turnaround = if mask & TWO_BYTE_TURNAROUND != 0 { turn } else { turn & 0x00FF };
        }
        NO_ERROR
    }

    /// KbdGetCp (ordinal 3): the keyboard codepage `KbdSetCp` set (0, the
    /// default table, until then).
    fn kbd_get_cp(&self, reserved: u32, p_cp: u32) -> u32 {
        if reserved != 0 { return ERROR_KBD_PARAMETER; }
        let cp = self.shared.console_mgr.lock_or_recover().kbd.codepage;
        debug!("  KbdGetCp -> {cp}");
        match self.guest_write::<u16>(p_cp, cp) {
            Some(()) => NO_ERROR,
            None => ERROR_KBD_PARAMETER,
        }
    }

    /// KbdSetCp (ordinal 5): the keyboard codepage, 0 or one Warpine knows
    /// (`ERROR_KBD_INVALID_CODEPAGE`); "does not affect the display or
    /// process code pages".
    fn kbd_set_cp(&self, reserved: u32, cp: u32, hkbd: u32) -> u32 {
        let (reserved, cp) = (reserved & 0xFFFF, cp & 0xFFFF);
        debug!("  KbdSetCp({cp})");
        if reserved != 0 { return ERROR_KBD_PARAMETER; }
        if cp != 0 && !super::stubs::is_supported_codepage(cp) { return ERROR_KBD_INVALID_CODEPAGE; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        console.kbd.codepage = cp as u16;
        // Back to a system table from KbdSetCustXt's (KBD reference).
        console.kbd.custom_xt.retain(|&(h, _)| h != hkbd as u16);
        NO_ERROR
    }

    /// KbdGetHWID (ordinal 24): the keyboard's hardware ID (`KBDHWID`: cb,
    /// idKbd, two reserved words — EDM/2 calls the first `idSecond`). `cb`
    /// on entry is the room given; Warpine reports an enhanced (101/102-key)
    /// keyboard, ID 0xAB41, until `KbdSetHWID`.
    fn kbd_get_hwid(&self, p_hwid: u32) -> u32 {
        let (id, second) = self.shared.console_mgr.lock_or_recover().kbd.hwid;
        let Some(cb) = self.guest_read::<u16>(p_hwid) else { return ERROR_KBD_PARAMETER };
        debug!("  KbdGetHWID(cb={cb})");
        if cb < KBDHWID_MIN { return ERROR_KBD_PARAMETER; }
        let cb = cb.min(KBDHWID_SIZE);
        let bytes: Vec<u8> = [cb, id, second, 0].iter().take(usize::from(cb / 2)).flat_map(|v| v.to_le_bytes()).collect();
        if self.guest_write_bytes(p_hwid, &bytes).is_none() { return ERROR_KBD_PARAMETER; }
        NO_ERROR
    }

    /// KbdSetHWID (ordinal 25): the hardware ID `KbdGetHWID` reports from
    /// now on. The reference gives only the syntax (EDM/2's legacy page);
    /// Warpine's reading (unverified): `KBDHWID.cb` as `KbdGetHWID` takes
    /// it, idKbd and, when `cb` covers it, the word after it.
    fn kbd_set_hwid(&self, p_hwid: u32) -> u32 {
        let Some(cb) = self.guest_read::<u16>(p_hwid) else { return ERROR_KBD_PARAMETER };
        if cb < KBDHWID_ID { return ERROR_KBD_PARAMETER; }
        let Some(id) = self.guest_read::<u16>(p_hwid.wrapping_add(2)) else { return ERROR_KBD_PARAMETER };
        let Some(second) = (if cb >= 6 { self.guest_read::<u16>(p_hwid.wrapping_add(4)) } else { Some(0) }) else { return ERROR_KBD_PARAMETER };
        debug!("  KbdSetHWID(id=0x{id:04X}, second=0x{second:04X})");
        self.shared.console_mgr.lock_or_recover().kbd.hwid = (id, second);
        NO_ERROR
    }

    /// KbdSetCustXt (ordinal 1): installs a translation table on `hkbd`
    /// only; the table stays in the caller's memory, and `KbdSetCp` puts a
    /// system table back (KBD reference). The table's format is the Set
    /// Code Page IOCTL's (50H), in a reference Warpine does not have:
    /// Warpine records the table but keeps translating with its US layout
    /// (unverified). A null table is `ERROR_KBD_PARAMETER` (Warpine's own).
    fn kbd_set_cust_xt(&self, p_table: u32, hkbd: u32) -> u32 {
        debug!("  KbdSetCustXt(0x{p_table:08X}, hkbd={hkbd})");
        if p_table == 0 || self.guest_read::<u16>(p_table).is_none() { return ERROR_KBD_PARAMETER; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        let h = hkbd as u16;
        console.kbd.custom_xt.retain(|&(x, _)| x != h);
        console.kbd.custom_xt.push((h, p_table));
        NO_ERROR
    }

    /// KbdXlate (ordinal 14): translate the `KBDTRANS` at `p` — its
    /// `chScan` and `fsState` — into `chChar`, with `fbStatus` and
    /// `fsXlate` saying the character is final, by the keyboard layout
    /// (`kbd_layout.rs`, ADR-0139) into the keyboard codepage (`KbdSetCp`'s,
    /// else the process codepage); a key without a character, or one the
    /// codepage lacks, gives 0 and the extended-key status. An unknown scan
    /// code is translated to 0 and not marked final. A dead key takes
    /// several calls (ADR-0139 addendum 2026-12-16): its state is kept in
    /// `fsShift` (`xlatestate1`), which the caller zeroes to start and
    /// leaves between calls, `Layout::xlate_step`.
    fn kbd_xlate(&self, p: u32) -> u32 {
        const KT_CHAR: u32 = 0;
        const KT_SCAN: u32 = 1;
        const KT_STATUS: u32 = 2;
        const KT_STATE: u32 = 4;
        const KT_XLATE: u32 = 12;
        const KT_XLATE_STATE: u32 = 14;
        const KBDTRF_FINAL_CHAR_IN: u8 = 0x40;
        /// fbStatus bit 1: an extended key (`KbdCharIn` sets it too).
        const KBDTRF_EXTENDED: u8 = 0x02;
        /// fsXlate bit 0: the translation is complete.
        const XLATE_COMPLETE: u16 = 0x0001;
        let kbd_cp = self.shared.console_mgr.lock_or_recover().kbd.codepage;
        if !self.guest_output_ok(p, KBDTRANS_WRITTEN) { return ERROR_KBD_PARAMETER; }
        let (Some(scan), Some(state), Some(xlate_state)) = (self.guest_read::<u8>(p.wrapping_add(KT_SCAN)),
            self.guest_read::<u16>(p.wrapping_add(KT_STATE)), self.guest_read::<u16>(p.wrapping_add(KT_XLATE_STATE))) else {
            return ERROR_KBD_PARAMETER;
        };
        let cp = if kbd_cp != 0 { u32::from(kbd_cp) } else { self.shared.active_codepage.load(Ordering::Relaxed) };
        let step = self.shared.keyboard_layout().xlate_step(scan, state, xlate_state);
        let translated = step.ch.map(|c| super::kbd_layout::encode(c, cp).unwrap_or(0));
        debug!("  KbdXlate(scan=0x{scan:02X}, state=0x{state:04X}, from 0x{xlate_state:04X}) -> {translated:?} {step:?}");
        let ch = translated.unwrap_or(0);
        let status = match translated {
            // A dead key: nothing yet.
            Some(0) if !step.complete => 0,
            Some(0) => KBDTRF_FINAL_CHAR_IN | KBDTRF_EXTENDED,
            Some(_) => KBDTRF_FINAL_CHAR_IN,
            None => 0,
        };
        let xlate = if step.complete { XLATE_COMPLETE } else { 0 };
        self.write_out::<u8>(p.wrapping_add(KT_CHAR), ch);
        self.write_out::<u8>(p.wrapping_add(KT_STATUS), status);
        self.write_out::<u16>(p.wrapping_add(KT_XLATE), xlate);
        self.write_out::<u16>(p.wrapping_add(KT_XLATE_STATE), step.state);
        NO_ERROR
    }

    /// KbdStringIn (ordinal 9): read a string from keyboard.
    /// Uses repeated KbdCharIn with echo.
    fn kbd_string_in(&self, p_buf: u32, p_length: u32, wait: u32, hkbd: u32) -> u32 {
        let wait = wait & 0xFFFF;
        debug!("  KbdStringIn(wait={wait})");
        if wait > IO_NOWAIT { return ERROR_KBD_INVALID_IOWAIT; }
        let Some(max_len) = self.guest_read::<u16>(p_length).map(u32::from) else { return ERROR_KBD_PARAMETER };
        // The buffer and the count are checked before keys are taken
        // (ADR-0193 rule 6): keys read into a line that cannot be written
        // would be lost.
        let room = max_len.min(KBD_STRING_IN_MAX) as usize;
        if !self.guest_output_ok(p_length, 4) || (room > 0 && !self.guest_output_ok(p_buf, room)) {
            return ERROR_KBD_PARAMETER;
        }
        if let Some(rc) = self.kbd_focus_refusal(hkbd, wait == IO_WAIT) { return rc; }
        let _read = super::kbd_reading::reads_line(&self.shared, self.line_reading());
        if self.shared.use_sdl_text.load(Ordering::Relaxed) {
            // An SDL window: the keys it queued, by scan code.
            let binary = self.string_in_binary();
            return self.kbd_string_in_keys(p_buf, p_length, max_len, wait, hkbd, || {
                let next = super::key_relay::take_key(&self.shared, &mut self.shared.kbd_queue.lock().unwrap());
                match next {
                    Some(ki) => super::kbd_line::sdl_key(ki.ch, ki.scan, binary).unwrap_or(KeyIn::Empty),
                    None => KeyIn::Empty,
                }
            });
        }

        self.kbd_string_in_host(p_buf, p_length, max_len, wait, hkbd, || self.shared.console_mgr.lock_or_recover().read_key())
    }

    /// How a line is read now, as `KbdSetStatus` set the keyboard: in binary
    /// mode as single keys, with echo off as a password is.
    pub(super) fn line_reading(&self) -> super::kbd_reading::How {
        use super::kbd_reading::How;
        use super::vio_text::{KEYBOARD_BINARY_MODE, KEYBOARD_ECHO_OFF};
        match self.shared.console_mgr.lock_or_recover().kbd.mask {
            m if m & KEYBOARD_ECHO_OFF != 0 => How::Hidden,
            m if m & KEYBOARD_BINARY_MODE != 0 => How::Keys,
            _ => How::Line,
        }
    }

    /// Whether `KbdSetStatus` set binary mode.
    fn string_in_binary(&self) -> bool {
        self.shared.console_mgr.lock_or_recover().kbd.mask & super::vio_text::KEYBOARD_BINARY_MODE != 0
    }

    /// `KbdStringIn` from the host's standard input, its keys read as an SDL window's are (`kbd_line::sdl_key`):
    /// in ASCII mode the editing keys, in binary mode every key, an
    /// extended one as its two bytes.
    fn kbd_string_in_host(&self, p_buf: u32, p_length: u32, max_len: u32, wait: u32, hkbd: u32,
                          mut read: impl FnMut() -> KeyInput) -> u32 {
        let binary = self.string_in_binary();
        self.kbd_string_in_keys(p_buf, p_length, max_len, wait, hkbd, || match read() {
            KeyInput::Key(k) => super::kbd_line::sdl_key(k.ch, k.scan, binary).unwrap_or(KeyIn::Empty),
            KeyInput::Empty => KeyIn::Empty,
            KeyInput::End => KeyIn::End,
        })
    }

    /// `KbdStringIn` over `next` keys, as `KbdSetStatus` set the keyboard
    /// (KBD reference):
    /// - ASCII mode: characters go into the buffer, Backspace takes the last
    ///   one back, the editing keys recall the template — the `cchIn` bytes
    ///   of the buffer on entry (`kbd_line`) — and the turnaround character
    ///   (not stored) or a full buffer ends the call; what is typed is
    ///   echoed when echo is on;
    /// - binary mode: every byte goes into the buffer (an extended key as
    ///   two), nothing is echoed, and only a full buffer ends the call.
    ///
    /// At most 255 bytes. At the end of piped input a partly read line is
    /// returned as if it had ended; with nothing read, a waiting call ends
    /// the process (`kbd_end_of_input`). While another handle has the
    /// keyboard the line gets no keys; once handle `hkbd` has lost it, what
    /// was typed is the line, or the call fails.
    fn kbd_string_in_keys(&self, p_buf: u32, p_length: u32, max_len: u32, wait: u32, hkbd: u32,
                          mut next: impl FnMut() -> KeyIn) -> u32 {
        use super::vio_text::{KEYBOARD_BINARY_MODE, KEYBOARD_ECHO_ON};
        const MAX_STRING_IN: u32 = KBD_STRING_IN_MAX;
        let (binary, echo, turnaround) = {
            let k = &self.shared.console_mgr.lock_or_recover().kbd;
            (k.mask & KEYBOARD_BINARY_MODE != 0, k.mask & KEYBOARD_ECHO_ON != 0, (k.turnaround & 0x00FF) as u8)
        };
        let max_len = max_len.min(MAX_STRING_IN) as usize;
        // The template: the buffer's first cchIn bytes (0: no recall).
        let template_len = (self.guest_read::<u16>(p_length.wrapping_add(2)).unwrap_or(0) as usize).min(max_len);
        let template = if binary || template_len == 0 { Vec::new() } else {
            self.guest_read_bytes(p_buf, template_len).unwrap_or_default()
        };
        let utf8 = self.shared.active_codepage.load(Ordering::Relaxed) == super::codepage::CP_UTF8;
        let mut line = LineEditor::new(template, max_len).utf8(utf8);
        let show = |bytes: &[u8]| {
            if echo && !bytes.is_empty() {
                let cp = self.shared.active_codepage.load(Ordering::Relaxed);
                self.shared.console_mgr.lock_or_recover().echo_typed(bytes, cp);
            }
        };
        let mut last_key = std::time::Instant::now();
        loop {
            if self.shutting_down() || line.full() { break; }
            // A signal: with nothing typed yet the call is made again after
            // it; a partly typed line is returned as it is.
            if self.interrupted() {
                if line.line.is_empty() { self.interrupt_restart(); }
                break;
            }
            let key = match self.shared.kbd_focus.access(hkbd as u16) {
                Access::Reads => next(),
                Access::Waits => KeyIn::Empty,
                Access::Refused if line.line.is_empty() => return ERROR_KBD_FOCUS_REQUIRED,
                Access::Refused => break,
            };
            if !matches!(key, KeyIn::Empty) { last_key = std::time::Instant::now(); }
            match key {
                KeyIn::Byte(b) if self.keyboard_signal(b) => {}
                KeyIn::Byte(b) if binary => { line.line.push(b); }
                KeyIn::Ext(lead, scan) if binary => {
                    line.line.push(lead);
                    if !line.full() { line.line.push(scan); }
                }
                KeyIn::Byte(b) if b == turnaround => break,
                KeyIn::Byte(0x08 | 0x7F) => show(&line.backspace()),
                KeyIn::Byte(b) if b >= 0x20 => show(&line.char(b)),
                KeyIn::Edit(k) => show(&line.edit(k)),
                KeyIn::Byte(_) | KeyIn::Ext(..) => {}
                KeyIn::End if !line.line.is_empty() || wait == IO_NOWAIT => break,
                KeyIn::End => return self.kbd_end_of_input(),
                KeyIn::Empty if wait == IO_NOWAIT => break,
                KeyIn::Empty => std::thread::sleep(super::interrupt::pause_between_looks(last_key)),
            }
        }
        // Checked by kbd_string_in before any key was read.
        self.write_out_bytes(p_buf, &line.line);
        self.write_out::<u16>(p_length.wrapping_add(2), line.line.len() as u16); // cchIn (actual count read)
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, ApiResult, KbdKeyInfo};
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::constants::ERROR_INVALID_FUNCTION;
    use std::sync::atomic::Ordering;
    use super::super::console::{HostInput, KeyInput};
    use super::super::mutex_ext::MutexExt;

    /// Keys from piped bytes, as `VioManager::read_key` reads them.
    fn keys(input: Vec<HostInput>) -> impl FnMut() -> KeyInput {
        let mut input = input.into_iter();
        move || input.next().unwrap_or(HostInput::Empty).key()
    }

    /// Push Pascal-convention args: args[0] at ESP+4, args[1] at ESP+8, …
    fn write_stack(loader: &Loader, esp: u32, args: &[u32]) {
        for (i, &arg) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, arg).unwrap();
        }
    }

    // ── kbdcalls_arg_bytes ───────────────────────────────────────────────────

    /// ADR-0193 rule 6: a KBDKEYINFO that cannot be written fails KbdCharIn
    /// and KbdPeek with ERROR_KBD_PARAMETER before a key is taken, so the
    /// key is still there for the next read.
    #[test]
    fn an_unwritable_key_record_fails_and_keeps_the_key() {
        const BAD: u32 = 0xFFFF_FFF0;
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        loader.shared.kbd_queue.lock().unwrap().push_back(KbdKeyInfo { ch: b'A', scan: 0x1E, state: 0, time: 0 });
        assert_eq!(loader.kbd_char_in(BAD, 0, 0), super::super::constants::ERROR_KBD_PARAMETER);
        assert_eq!(loader.kbd_peek(BAD, 0), super::super::constants::ERROR_KBD_PARAMETER);
        assert_eq!(loader.shared.kbd_queue.lock().unwrap().len(), 1, "the key was not taken");
        // A record that can be written takes it.
        assert_eq!(loader.kbd_char_in(0x2000, 0, 0), 0);
        assert_eq!(loader.guest_read::<u8>(0x2000), Some(b'A'));
        assert!(loader.shared.kbd_queue.lock().unwrap().is_empty());
    }

    #[test]
    fn test_kbdcalls_arg_bytes() {
        let loader = Loader::new_mock();
        assert_eq!(loader.kbdcalls_arg_bytes(4),  12); // KbdCharIn:   3 args × 4
        assert_eq!(loader.kbdcalls_arg_bytes(9),  16); // KbdStringIn: 4 args × 4
        assert_eq!(loader.kbdcalls_arg_bytes(10),  8); // KbdGetStatus: 2 args × 4
        assert_eq!(loader.kbdcalls_arg_bytes(99),  0); // unknown → 0
    }

    // ── KbdGetStatus (ordinal 10) ────────────────────────────────────────────

    #[test]
    fn test_kbd_get_status_writes_kbdinfo_struct() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp = 0x1000u32;
        vcpu.regs.rsp = esp as u64;
        let p_status = 0x2000u32;
        // Pascal: KbdGetStatus(pInfo, hkbd) → ESP+4=hkbd, ESP+8=pInfo
        write_stack(&loader, esp, &[0, p_status]);
        loader.guest_write::<u16>(p_status, 10).unwrap();
        let result = loader.handle_kbdcalls(&mut vcpu, 0, 10);
        assert!(matches!(result, ApiResult::Normal(0)));
        assert_eq!(loader.guest_read::<u16>(p_status),     Some(10));   // cb = struct size
        assert_eq!(loader.guest_read::<u16>(p_status.wrapping_add(2)), Some(0x09)); // fsMask: ASCII, echo on
        assert_eq!(loader.guest_read::<u16>(p_status.wrapping_add(4)), Some(0x0D)); // turn-around: CR
        assert_eq!(loader.guest_read::<u16>(p_status.wrapping_add(6)), Some(0));    // fsInterim
        assert_eq!(loader.guest_read::<u16>(p_status.wrapping_add(8)), Some(0));    // fsState
    }

    // ── KbdCharIn (ordinal 4) — SDL mode ───────────────────────────────────

    #[test]
    fn test_kbd_char_in_nowait_empty_queue_returns_zeroed_struct() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let esp = 0x1000u32;
        vcpu.regs.rsp = esp as u64;
        let p_key_info = 0x2000u32;
        // Pascal: KbdCharIn(pKeyInfo, wait, hkbd) → ESP+4=hkbd, +8=wait(1=NOWAIT), +12=pKeyInfo
        write_stack(&loader, esp, &[0, 1, p_key_info]);
        let result = loader.handle_kbdcalls(&mut vcpu, 0, 4);
        assert!(matches!(result, ApiResult::Normal(0)));
        // All fields zeroed (no char available)
        assert_eq!(loader.guest_read::<u8>(p_key_info),     Some(0)); // ch
        assert_eq!(loader.guest_read::<u8>(p_key_info.wrapping_add(1)), Some(0)); // scan
        assert_eq!(loader.guest_read::<u8>(p_key_info.wrapping_add(2)), Some(0)); // fbStatus
        assert_eq!(loader.guest_read::<u16>(p_key_info.wrapping_add(4)), Some(0)); // state
    }

    /// KbdStringIn in an SDL window reads the keys the window queued (it
    /// read the host's standard input before): F3 recalls the template.
    #[test]
    fn kbd_string_in_reads_an_sdl_windows_keys() {
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let (buf, sib) = (0x0020_0000u32, 0x0020_1000u32);
        loader.guest_write_bytes(buf, b"dir").unwrap();
        loader.guest_write::<u16>(sib, 40).unwrap();
        loader.guest_write::<u16>(sib.wrapping_add(2), 3).unwrap(); // the template: "dir"
        {
            let mut q = loader.shared.kbd_queue.lock().unwrap();
            q.push_back(KbdKeyInfo { ch: 0, scan: 0x3D, state: 0, time: 0 }); // F3
            q.push_back(KbdKeyInfo { ch: b'!', scan: 0x02, state: 0, time: 0 });
            q.push_back(KbdKeyInfo { ch: b'\r', scan: 0x1C, state: 0, time: 0 });
        }
        assert_eq!(loader.kbd_string_in(buf, sib, 0, 0), 0);
        assert_eq!(loader.guest_read::<u16>(sib.wrapping_add(2)), Some(4));
        assert_eq!(loader.guest_read_bytes(buf, 4).unwrap(), b"dir!");
    }

    /// In UTF-8 (ADR-0184 step 3) an SDL window's composed text comes as
    /// its UTF-8 bytes, a key packet each, 0xE0 with scan code 0 a
    /// character byte; KbdStringIn takes a whole character back with
    /// Backspace.
    #[test]
    fn utf8_text_comes_as_key_packets_and_lines_edit_by_character() {
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        loader.shared.active_codepage.store(super::super::codepage::CP_UTF8, Ordering::Relaxed);
        crate::gui::vio_keys::kbd_text_input(&loader.shared, "अ");
        let key = 0x0020_2000u32;
        for b in [0xE0u8, 0xA4, 0x85] {
            assert_eq!(loader.kbd_char_in(key, 0, 0), 0);
            assert_eq!(loader.guest_read::<u8>(key), Some(b));
            assert_eq!(loader.guest_read::<u8>(key.wrapping_add(2)), Some(0x40), "a character, not an extended key");
        }
        let (buf, sib) = (0x0020_0000u32, 0x0020_1000u32);
        loader.guest_write::<u16>(sib, 40).unwrap();
        loader.guest_write::<u16>(sib.wrapping_add(2), 0).unwrap();
        crate::gui::vio_keys::kbd_text_input(&loader.shared, "日é");
        {
            let mut q = loader.shared.kbd_queue.lock().unwrap();
            q.push_back(KbdKeyInfo { ch: 0x08, scan: 0x0E, state: 0, time: 0 });
            q.push_back(KbdKeyInfo { ch: b'x', scan: 0x2D, state: 0, time: 0 });
            q.push_back(KbdKeyInfo { ch: b'\r', scan: 0x1C, state: 0, time: 0 });
        }
        assert_eq!(loader.kbd_string_in(buf, sib, 0, 0), 0);
        assert_eq!(loader.guest_read::<u16>(sib.wrapping_add(2)), Some(4));
        assert_eq!(loader.guest_read_bytes(buf, 4).unwrap(), "日x".as_bytes());
    }

    /// A thread waiting in KbdCharIn returns as soon as the process ends:
    /// the end notifies the wait, which otherwise sleeps up to a second
    /// (an idle program waiting for a key woke 20 times a second).
    #[test]
    fn a_kbd_char_in_waiting_for_a_key_ends_with_the_process() {
        let (tx, rx) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let loader = Loader::new_mock();
            loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
            tx.send(std::sync::Arc::clone(&loader.shared)).unwrap();
            let mut vcpu = MockVcpu::new();
            let esp = 0x1000u32;
            vcpu.regs.rsp = esp as u64;
            write_stack(&loader, esp, &[0, 0, 0x2000]); // IO_WAIT
            loader.handle_kbdcalls(&mut vcpu, 0, 4)
        });
        let shared = rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let asked = std::time::Instant::now();
        crate::loader::signals::request_exit(&shared, 0);
        let result = waiter.join().unwrap();
        assert!(matches!(result, ApiResult::Normal(ERROR_INVALID_FUNCTION)), "ended, no key");
        assert!(asked.elapsed() < std::time::Duration::from_millis(500), "woken, not timed out");
    }

    #[test]
    fn test_kbd_char_in_sdl_prequeued_key_delivered() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        // Pre-queue a key before the call
        {
            let mut q = loader.shared.kbd_queue.lock().unwrap();
            q.push_back(KbdKeyInfo { ch: b'A', scan: 0x1E, state: 0x0020, time: 0 });
        }
        loader.shared.kbd_cond.notify_all();
        let esp = 0x1000u32;
        vcpu.regs.rsp = esp as u64;
        let p_key_info = 0x2000u32;
        // wait=0 (IO_WAIT) — key already in queue so returns immediately
        write_stack(&loader, esp, &[0, 0, p_key_info]);
        let result = loader.handle_kbdcalls(&mut vcpu, 0, 4);
        assert!(matches!(result, ApiResult::Normal(0)));
        assert_eq!(loader.guest_read::<u8>(p_key_info),     Some(b'A')); // ch
        assert_eq!(loader.guest_read::<u8>(p_key_info.wrapping_add(1)), Some(0x1E)); // scan
        assert_eq!(loader.guest_read::<u8>(p_key_info.wrapping_add(2)), Some(0x40)); // fbStatus = final char
        assert_eq!(loader.guest_read::<u16>(p_key_info.wrapping_add(4)), Some(0x0020)); // shift state
    }

    #[test]
    fn test_kbd_char_in_sdl_extended_key_uses_fb_status_02() {
        // Extended keys (ch=0, e.g. arrow keys) must use fbStatus=0x02 so that
        // 4OS2's GetKeystroke loop can detect them via (fbStatus & 2) and return
        // the scan code as (chScan | 0x100) rather than looping forever on ch=0.
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        {
            let mut q = loader.shared.kbd_queue.lock().unwrap();
            // Up-arrow: ch=0, scan=0x48
            q.push_back(KbdKeyInfo { ch: 0, scan: 0x48, state: 0, time: 0 });
        }
        loader.shared.kbd_cond.notify_all();
        let esp = 0x1000u32;
        vcpu.regs.rsp = esp as u64;
        let p_key_info = 0x2000u32;
        write_stack(&loader, esp, &[0, 0, p_key_info]);
        let result = loader.handle_kbdcalls(&mut vcpu, 0, 4);
        assert!(matches!(result, ApiResult::Normal(0)));
        assert_eq!(loader.guest_read::<u8>(p_key_info),     Some(0));    // ch = 0
        assert_eq!(loader.guest_read::<u8>(p_key_info.wrapping_add(1)), Some(0x48)); // scan = Up
        assert_eq!(loader.guest_read::<u8>(p_key_info.wrapping_add(2)), Some(0x02)); // fbStatus = extended
    }

    // ── End of piped input ───────────────────────────────────

    use super::super::constants::{EXIT_CODE_KBD_END_OF_INPUT, IO_NOWAIT, IO_WAIT};

    /// A waiting KbdCharIn at the end of piped input ends the process: as
    /// DosExit(EXIT_PROCESS) would, thread 1 is asked to run the exit list
    /// (TC_EXIT); the call on thread 1 gives up to let it.
    #[test]
    fn test_kbd_char_in_waiting_at_end_of_input_ends_the_process() {
        use super::super::interrupt;
        let loader = Loader::new_mock();
        loader.shared.exit_code.store(99, Ordering::Relaxed);
        let mut reads = keys(vec![HostInput::Empty, HostInput::EndOfInput]);
        interrupt::begin_call(super::super::threads::MAIN_TID, true);
        let rc = loader.kbd_char_in_host(0x2000, IO_WAIT, 0, &mut reads);
        assert!(interrupt::end_call(), "thread 1 goes on to its exit list");
        assert_ne!(rc, 0);
        let mut signals = loader.shared.threads.signals.lock().unwrap();
        assert_eq!(signals.take_termination(),
                   Some((EXIT_CODE_KBD_END_OF_INPUT as u32, super::super::constants::TC_EXIT)));
        drop(signals);
        // With thread 1 gone, the process ends at once.
        let loader = Loader::new_mock();
        loader.shared.threads.table.lock().unwrap().end(super::super::threads::MAIN_TID);
        let rc = loader.kbd_char_in_host(0x2000, IO_WAIT, 0, || KeyInput::End);
        assert_ne!(rc, 0);
        assert!(loader.shared.exit_requested.load(Ordering::Relaxed));
        assert_eq!(loader.shared.exit_code.load(Ordering::Relaxed), EXIT_CODE_KBD_END_OF_INPUT);
    }

    /// Ctrl+C read from the keyboard (here: piped input) is XCPT_SIGNAL_INTR,
    /// not a character.
    #[test]
    fn test_kbd_char_in_ctrl_c_is_a_signal() {
        let loader = Loader::new_mock();
        let p = 0x2000u32;
        let mut reads = keys(vec![HostInput::Byte(0x03), HostInput::Byte(b'x')]);
        assert_eq!(loader.kbd_char_in_host(p, IO_WAIT, 0, &mut reads), 0);
        assert_eq!(loader.guest_read::<u8>(p), Some(b'x'));
        let mut signals = loader.shared.threads.signals.lock().unwrap();
        assert_eq!(signals.take(), Some(super::super::constants::XCPT_SIGNAL_INTR));
    }

    /// A non-waiting KbdCharIn at the end of input reports "no character".
    #[test]
    fn test_kbd_char_in_nowait_at_end_of_input_returns_no_character() {
        let loader = Loader::new_mock();
        let p = 0x2000u32;
        loader.guest_write::<u32>(p, 0xFFFF_FFFF).unwrap();
        let rc = loader.kbd_char_in_host(p, IO_NOWAIT, 0, || KeyInput::End);
        assert_eq!(rc, 0);
        assert_eq!(loader.guest_read::<u32>(p), Some(0), "zeroed KBDKEYINFO");
        assert!(!loader.shared.exit_requested.load(Ordering::Relaxed));
    }

    #[test]
    fn test_kbd_char_in_delivers_a_piped_byte() {
        let loader = Loader::new_mock();
        let p = 0x2000u32;
        let rc = loader.kbd_char_in_host(p, IO_WAIT, 0, || KeyInput::Key(super::super::key_codes::char_key(b'q')));
        assert_eq!(rc, 0);
        assert_eq!(loader.guest_read::<u8>(p), Some(b'q'));
        assert_eq!(loader.guest_read::<u8>(p.wrapping_add(2)), Some(0x40), "final character");
    }

    /// KbdStringIn: a partly read line is returned at the end of input; the
    /// next waiting call ends the process.
    #[test]
    fn test_kbd_string_in_at_end_of_input() {
        let loader = Loader::new_mock();
        let (buf, len) = (0x3000u32, 0x2000u32);
        let mut reads = keys(vec![HostInput::Byte(b'h'), HostInput::Byte(b'i'), HostInput::EndOfInput]);
        assert_eq!(loader.kbd_string_in_host(buf, len, 40, IO_WAIT, 0, &mut reads), 0);
        assert_eq!(loader.guest_read::<u16>(len.wrapping_add(2)), Some(2));
        assert_eq!((loader.guest_read::<u8>(buf), loader.guest_read::<u8>(buf.wrapping_add(1))), (Some(b'h'), Some(b'i')));
        assert!(!loader.shared.exit_requested.load(Ordering::Relaxed));
        // Nothing left, not waiting: an empty line.
        assert_eq!(loader.kbd_string_in_host(buf, len, 40, IO_NOWAIT, 0, || KeyInput::End), 0);
        assert_eq!(loader.guest_read::<u16>(len.wrapping_add(2)), Some(0));
        // Nothing left, waiting: the process ends (thread 1 runs its exit list).
        assert_ne!(loader.kbd_string_in_host(buf, len, 40, IO_WAIT, 0, || KeyInput::End), 0);
        assert!(loader.shared.threads.signals.lock().unwrap().termination_pending());
    }

    /// KbdStringIn follows the keyboard's mode: in ASCII mode Backspace
    /// edits and the turnaround character ends the line (not stored), with
    /// echo to the screen only when echo is on; in binary mode every byte is
    /// stored, nothing echoed, and only a full buffer ends the call.
    #[test]
    fn kbd_string_in_follows_the_keyboard_mode() {
        use super::super::console::HostInput;
        use super::super::vio_text::*;
        let loader = Loader::new_mock();
        let (buf, len) = (0x0020_0000u32, 0x0020_1000u32);
        let feed = |bytes: &[u8]| {
            keys(bytes.iter().map(|&b| HostInput::Byte(b)).collect())
        };
        let screen_row0 = |l: &Loader| l.shared.console_mgr.lock().unwrap().buffer[..4].iter().map(|c| c.0).collect::<String>();
        // ASCII, echo on (the default), turnaround CR.
        let mut r = feed(b"xz\x08y\rrest");
        assert_eq!(loader.kbd_string_in_host(buf, len, 40, IO_WAIT, 0, &mut r), 0);
        assert_eq!(loader.guest_read::<u16>(len.wrapping_add(2)), Some(2));
        assert_eq!(loader.guest_read_bytes(buf, 2).unwrap(), b"xy");
        assert_eq!(screen_row0(&loader), "xy  ", "echoed, the Backspace too");
        // ASCII, echo off, turnaround ';'.
        {
            let mut c = loader.shared.console_mgr.lock().unwrap();
            c.kbd.mask = KEYBOARD_ECHO_OFF | KEYBOARD_ASCII_MODE;
            c.kbd.turnaround = u16::from(b';');
            c.write_tty(b"\x1b[2J", 437);
        }
        let mut r = feed(b"ab;c");
        assert_eq!(loader.kbd_string_in_host(buf, len, 40, IO_WAIT, 0, &mut r), 0);
        assert_eq!(loader.guest_read::<u16>(len.wrapping_add(2)), Some(2));
        assert_eq!(screen_row0(&loader), "    ", "no echo");
        // Binary: raw bytes until the buffer is full, no echo, the
        // turnaround character stored like any byte.
        loader.shared.console_mgr.lock().unwrap().kbd.mask = KEYBOARD_ECHO_ON | KEYBOARD_BINARY_MODE;
        let mut r = feed(b"q\x08;\r\x00more");
        assert_eq!(loader.kbd_string_in_host(buf, len, 5, IO_WAIT, 0, &mut r), 0);
        assert_eq!(loader.guest_read::<u16>(len.wrapping_add(2)), Some(5));
        assert_eq!(loader.guest_read_bytes(buf, 5).unwrap(), b"q\x08;\r\x00");
        assert_eq!(screen_row0(&loader), "    ", "binary mode does not echo");
    }

    /// A signal while KbdStringIn waits: with nothing typed the call is
    /// made again after it; a partly typed line is returned.
    #[test]
    fn test_kbd_string_in_interrupted() {
        use super::super::interrupt;
        use super::super::threads::MAIN_TID;
        let loader = Loader::new_mock();
        loader.dos_set_signal_exception_focus(super::super::constants::SIG_SETFOCUS, 0);
        let (buf, len) = (0x3000u32, 0x2000u32);
        interrupt::begin_call(MAIN_TID, true);
        let mut reads = keys(vec![HostInput::Byte(0x03)]);
        loader.kbd_string_in_host(buf, len, 40, IO_WAIT, 0, &mut reads);
        assert!(interrupt::end_call(), "made again");
        loader.shared.threads.signals.lock().unwrap().take();
        loader.shared.threads.signals.lock().unwrap().acknowledge(super::super::constants::XCPT_SIGNAL_INTR);
        interrupt::begin_call(MAIN_TID, true);
        let mut reads = keys(vec![HostInput::Byte(b'a'), HostInput::Byte(0x03)]);
        assert_eq!(loader.kbd_string_in_host(buf, len, 40, IO_WAIT, 0, &mut reads), 0);
        assert!(!interrupt::end_call(), "a partly typed line is returned");
        assert_eq!(loader.guest_read::<u16>(len.wrapping_add(2)), Some(1));
    }

    /// KbdSetStatus checks KBDINFO's length and masks and keeps what it
    /// sets; KbdGetHWID, KbdSetCp and the handles answer as documented.
    #[test]
    fn kbd_status_codepage_hwid_and_handles() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let p = 0x0020_0000;
        let info = |cb: u16, mask: u16, turn: u16| {
            for (off, v) in [(0u32, cb), (2, mask), (4, turn), (6, 0), (8, 0)] { loader.guest_write::<u16>(p + off, v).unwrap(); }
        };
        info(10, 0x0003, 0);
        assert_eq!(loader.kbd_set_status(p), ERROR_KBD_INVALID_ECHO_MASK);
        info(10, 0x000C, 0);
        assert_eq!(loader.kbd_set_status(p), ERROR_KBD_INVALID_INPUT_MASK);
        info(8, 0x0001, 0);
        assert_eq!(loader.kbd_set_status(p), ERROR_KBD_INVALID_LENGTH);
        info(10, 0x0001 | 0x0040, 0x121B);
        assert_eq!(loader.kbd_set_status(p), NO_ERROR);
        assert_eq!(loader.kbd_get_status(p), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(p.wrapping_add(2)), Some(0x0001 | 0x0008), "echo on, still ASCII");
        assert_eq!(loader.guest_read::<u16>(p.wrapping_add(4)), Some(0x1B), "a one-byte turnaround");

        assert_eq!(loader.kbd_set_cp(0, 12345, 0), ERROR_KBD_INVALID_CODEPAGE);
        assert_eq!(loader.kbd_set_cp(0, 850, 0), NO_ERROR);
        assert_eq!(loader.kbd_get_cp(0, p), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(p), Some(850));
        assert_eq!(loader.kbd_get_cp(1, p), ERROR_KBD_PARAMETER, "the reserved word");

        loader.guest_write::<u16>(p, 2).unwrap();
        assert_eq!(loader.kbd_get_hwid(p), NO_ERROR, "the least length");
        assert_eq!(loader.guest_read::<u16>(p), Some(2));
        loader.guest_write::<u16>(p, 6).unwrap();
        assert_eq!(loader.kbd_get_hwid(p), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(p), Some(6));
        assert_eq!(loader.guest_read::<u16>(p.wrapping_add(2)), Some(0xAB41));
        // KbdSetHWID: what KbdGetHWID reports from then on.
        for (off, v) in [(0, 6u16), (2, 0xAB54), (4, 0x0007)] { loader.guest_write::<u16>(p + off, v).unwrap(); }
        assert_eq!(loader.kbd_set_hwid(p), NO_ERROR);
        loader.guest_write::<u16>(p, 8).unwrap();
        assert_eq!(loader.kbd_get_hwid(p), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(p.wrapping_add(2)), Some(0xAB54));
        assert_eq!(loader.guest_read::<u16>(p.wrapping_add(4)), Some(0x0007));
        loader.guest_write::<u16>(p, 2).unwrap();
        assert_eq!(loader.kbd_set_hwid(p), ERROR_KBD_PARAMETER, "no idKbd");
        // KbdSetCustXt: per handle, until KbdSetCp.
        assert_eq!(loader.kbd_set_cust_xt(0, 0), ERROR_KBD_PARAMETER);
        assert_eq!(loader.kbd_set_cust_xt(p, 0), NO_ERROR);
        assert_eq!(loader.shared.console_mgr.lock_or_recover().kbd.custom_xt, vec![(0, p)]);
        assert_eq!(loader.kbd_set_cp(0, 0, 0), NO_ERROR);
        assert!(loader.shared.console_mgr.lock_or_recover().kbd.custom_xt.is_empty(), "KbdSetCp undoes it");
        assert_eq!(loader.kbdcalls_with(0, 21, &|_| 0), NO_ERROR, "KbdSetFgnd");

        assert_eq!(loader.kbd_open(p, 1), NO_ERROR);
        let h = u32::from(loader.guest_read::<u16>(p).unwrap());
        assert_eq!(loader.kbd_get_focus(IO_WAIT, h, 1), NO_ERROR);
        assert_eq!(loader.kbd_close(h, 1), NO_ERROR);
        assert_eq!(loader.kbd_close(h, 1), ERROR_KBD_INVALID_HANDLE);
    }

    /// KbdPeek leaves the key for KbdCharIn (the SDL key queue).
    #[test]
    fn kbd_peek_leaves_the_key() {
        use super::super::constants::NO_ERROR;
        use super::super::KbdKeyInfo;
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        let p = 0x0020_0000;
        assert_eq!(loader.kbd_peek(p, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(p.wrapping_add(2)), Some(0), "no key: fbStatus 0");
        loader.shared.kbd_queue.lock().unwrap().push_back(KbdKeyInfo { ch: b'q', scan: 0x10, state: 0, time: 0 });
        assert_eq!(loader.kbd_peek(p, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(p), Some(b'q'));
        assert_eq!(loader.guest_read::<u8>(p.wrapping_add(2)), Some(0x40));
        assert_eq!(loader.shared.kbd_queue.lock().unwrap().len(), 1, "still there");
        assert_eq!(loader.kbd_flush_buffer(0), NO_ERROR);
        assert!(loader.shared.kbd_queue.lock().unwrap().is_empty());
    }

    /// A cursor position report (`ESC[6n`) is read before any key typed;
    /// KbdPeek leaves it; KbdFlushBuffer drops it.
    #[test]
    fn a_cursor_report_comes_before_the_keys() {
        use super::super::constants::NO_ERROR;
        use super::super::KbdKeyInfo;
        let loader = Loader::new_mock();
        loader.shared.use_sdl_text.store(true, Ordering::Relaxed);
        loader.shared.kbd_queue.lock().unwrap().push_back(KbdKeyInfo { ch: b'q', scan: 0x10, state: 0, time: 0 });
        loader.shared.console_mgr.lock().unwrap().ansi_reply.extend(b"\x1b[1;2R");
        let p = 0x0020_0000;
        assert_eq!(loader.kbd_peek(p, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(p), Some(0x1B));
        let mut got = Vec::new();
        for _ in 0..6 {
            assert_eq!(loader.kbd_char_in(p, IO_WAIT, 0), NO_ERROR);
            got.push(loader.guest_read::<u8>(p).unwrap());
        }
        assert_eq!(got, b"\x1b[1;2R");
        assert_eq!(loader.kbd_char_in(p, IO_WAIT, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u8>(p), Some(b'q'), "then the key");
        loader.shared.console_mgr.lock().unwrap().ansi_reply.extend(b"\x1b[1;1R");
        assert_eq!(loader.kbd_flush_buffer(0), NO_ERROR);
        assert!(loader.shared.console_mgr.lock().unwrap().ansi_reply.is_empty());
    }

    /// A detached process has no keyboard: every call but KbdSynch and
    /// KbdSetFgnd says so.
    #[test]
    fn a_detached_process_has_no_keyboard() {
        use super::super::constants::ERROR_KBD_DETACHED;
        let loader = Loader::new_mock();
        loader.shared.detached.store(true, std::sync::atomic::Ordering::Relaxed);
        for ordinal in (1..=25).filter(|o| ![2, 6, 15, 16, 19].contains(o)) {
            let refused = loader.kbdcalls_with(0, ordinal, &|_| 0) == ERROR_KBD_DETACHED;
            assert_eq!(refused, ![7, 21].contains(&ordinal), "ordinal {ordinal}");
        }
    }

    /// A keyboard handle is 0 or one of `KbdOpen`'s in every call (ADR-0251:
    /// the reads and KbdGetStatus took any), and a wait flag 0 or 1.
    #[test]
    fn an_unknown_keyboard_handle_or_wait_flag_is_refused() {
        use super::super::constants::*;
        use super::HANDLE_CALLS;
        let loader = Loader::new_mock();
        let call = |ordinal: u32, handle: u32| loader.kbdcalls_with(0, ordinal, &|at| if at == 4 { handle } else { 0 });
        for &ordinal in HANDLE_CALLS.iter().chain(&[17]) {
            assert_eq!(call(ordinal, 0x77), ERROR_KBD_INVALID_HANDLE, "ordinal {ordinal}");
        }
        for ordinal in [1, 3, 4, 9, 10, 11, 14, 22, 23, 24, 25] {
            assert_eq!(call(ordinal, 0), ERROR_KBD_PARAMETER, "a NULL pointer, ordinal {ordinal}");
        }
        for ordinal in [4, 9] {
            assert_eq!(loader.kbdcalls_with(0, ordinal, &|at| if at == 8 { 2 } else { 0 }), ERROR_KBD_INVALID_IOWAIT);
        }
    }

    /// `KbdGetStatus` takes one length, `KbdSetStatus` no reserved bit, no
    /// shift report.
    #[test]
    fn keyboard_status_records_are_checked() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let p = 0x2000;
        loader.guest_write_bytes(p, &[0xEE; 12]).unwrap();
        for cb in [2u16, 9, 11] {
            loader.guest_write::<u16>(p, cb).unwrap();
            assert_eq!(loader.kbd_get_status(p), ERROR_KBD_INVALID_LENGTH, "cb {cb}");
        }
        for (mask, rc) in [(0x0200u16, ERROR_KBD_PARAMETER), (0x0100, ERROR_KBD_INVALID_INPUT_MASK), (0x0104, ERROR_KBD_INVALID_INPUT_MASK)] {
            for (at, v) in [(0, 10), (2, mask), (4, 0), (6, 0), (8, 0)] { loader.guest_write::<u16>(p + at, v).unwrap(); }
            assert_eq!(loader.kbd_set_status(p), rc, "mask {mask:#06x}");
        }
        assert_eq!(loader.kbd_set_cp(1, 850, 0), ERROR_KBD_PARAMETER, "the reserved word");
    }
}
