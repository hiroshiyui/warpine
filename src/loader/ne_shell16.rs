// SPDX-License-Identifier: GPL-3.0-or-later
//
//! OS/2 1.x's shell calls (PMSHAPI) for 16-bit programs: the profile calls
//! (`WinQueryProfileInt` 2 … `WinWriteProfileData` 7 on the user profile,
//! `PrfQueryProfileInt` 32 … `PrfQueryProfile` 43) and the switch list
//! (`WinCreateSwitchEntry` 46, `WinAddSwitchEntry` 48,
//! `WinChangeSwitchEntry` 49, `WinQuerySwitchEntry` 56,
//! `WinQuerySwitchHandle` 57, `WinQuerySwitchList` 67,
//! `WinRemoveSwitchEntry` 68, `WinSwitchToProgram` 69).
//!
//! Prototypes and structures from Open Watcom's 16-bit `pmshl.h`: `HAB`,
//! `HINI`, `HSWITCH` and `HWND` are 32-bit handles (a 32-bit result comes
//! back in DX:AX), strings and buffers far pointers. The 1.x `SWCNTRL`
//! (80 bytes: USHORT process and session, UCHAR visibility and jump, a
//! 61-byte title) and `SWBLOCK` (a USHORT count) are converted to the
//! 32-bit ones, and `PRFPROFILE`'s far pointers made flat; the 32-bit calls
//! (`pmshapi.rs`, `pm_switch.rs`) do the work.
//!
//! Warpine's own (unverified): the old `Win*Profile*` calls use the user
//! profile (`HINI_USERPROFILE`); the program-list calls (whose 32-bit
//! forms are stubs), `WinQueryTaskTitle` and the shell's internal entry
//! points are not served.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::ne_file16::{NeArgs, SCRATCH_BYTES, S_BUF, S_OUT1};
use super::pm_switch::{SwControl, SWCNTRL_SIZE};

/// The 1.x `SWCNTRL`: hwnd, hwndIcon, hprog (ULONGs), idProcess,
/// idSession (USHORTs), uchVisibility, fbJump, szSwtitle[61], fReserved.
const SWCNTRL16: usize = 80;
const SW16_TITLE: usize = 18;
const SW16_TITLE_BYTES: usize = 61;
/// A 1.x `SWENTRY`: the `HSWITCH` and the `SWCNTRL`.
const SWENTRY16: usize = 4 + SWCNTRL16;
/// The 32-bit `SWENTRY`.
const SWENTRY32: usize = 4 + SWCNTRL_SIZE;
/// The 32-bit `SWENTRY`s that fit in the scratch block after `S_BUF` and
/// the `SWBLOCK` count.
const SCRATCH_ROOM: usize = (SCRATCH_BYTES - S_BUF - 4) as usize / SWENTRY32;

/// The PMSHAPI ordinal of OS/2 1.x's `OS2SM` entry point `o` (Open
/// Watcom's 16-bit `os2.lib` imports the switch list from `OS2SM`).
pub(crate) fn os2sm_ordinal(o: u32) -> Option<u32> {
    Some(match o {
        7 => 46,  // WinCreateSwitchEntry
        9 => 48,  // WinAddSwitchEntry
        10 => 49, // WinChangeSwitchEntry
        11 => 56, // WinQuerySwitchEntry
        12 => 57, // WinQuerySwitchHandle
        15 => 67, // WinQuerySwitchList
        16 => 68, // WinRemoveSwitchEntry
        17 => 69, // WinSwitchToProgram
        _ => return None,
    })
}

/// A 1.x `SWCNTRL`'s bytes as the 32-bit structure's fields.
fn swcntrl_from16(b: &[u8]) -> SwControl {
    let l = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    let raw = &b[SW16_TITLE..SW16_TITLE + SW16_TITLE_BYTES];
    let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len()).min(super::pm_switch::MAXNAMEL);
    SwControl {
        hwnd: l(0), hwnd_icon: l(4), hprog: l(8),
        process: u32::from(u16::from_le_bytes([b[12], b[13]])),
        session: u32::from(u16::from_le_bytes([b[14], b[15]])),
        visibility: u32::from(b[16]), jump: u32::from(b[17]),
        title: raw[..len].to_vec(), prog_type: 0,
    }
}

/// The 1.x `SWCNTRL` bytes of `c`.
fn swcntrl_to16(c: &SwControl) -> [u8; SWCNTRL16] {
    let mut b = [0u8; SWCNTRL16];
    b[0..4].copy_from_slice(&c.hwnd.to_le_bytes());
    b[4..8].copy_from_slice(&c.hwnd_icon.to_le_bytes());
    b[8..12].copy_from_slice(&c.hprog.to_le_bytes());
    b[12..14].copy_from_slice(&(c.process as u16).to_le_bytes());
    b[14..16].copy_from_slice(&(c.session as u16).to_le_bytes());
    b[16] = c.visibility as u8;
    b[17] = c.jump as u8;
    let n = c.title.len().min(SW16_TITLE_BYTES - 1);
    b[SW16_TITLE..SW16_TITLE + n].copy_from_slice(&c.title[..n]);
    b
}

/// Size of a 16-bit `PRFPROFILE` (cchUserName, far pszUserName, cchSysName, far pszSysName).
const PRFPROFILE16_SIZE: usize = 16;

impl super::Loader {
    /// The 16-bit `SWCNTRL` at `p` as a 32-bit one at `to`.
    fn swcntrl32_at(&self, p: u32, to: u32) -> bool {
        let Some(b) = self.guest_read_bytes(p, SWCNTRL16) else { return false };
        self.guest_write_bytes(to, &swcntrl_from16(&b).to_bytes()).is_some()
    }

    /// The 32-bit `SWCNTRL` at `from` as a 16-bit one at `p`.
    fn swcntrl16_at(&self, from: u32, p: u32) -> bool {
        let Some(b) = self.guest_read_bytes(from, SWCNTRL_SIZE) else { return false };
        let arr: [u8; SWCNTRL_SIZE] = b.try_into().unwrap_or([0; SWCNTRL_SIZE]);
        self.guest_write_bytes(p, &swcntrl_to16(&SwControl::from_bytes(&arr))).is_some()
    }

    /// `PRFPROFILE` (far pointers) at `p` as the 32-bit one at `to`
    /// (Warpine's scratch block).
    fn prfprofile32_at(&self, p: u32, to: u32) {
        let far = |o: u32| { let v = self.guest_read::<u32>(p.wrapping_add(o)).unwrap_or(0); if v == 0 { 0 } else { self.gdt_entry_base((v >> 16) as u16).wrapping_add(v & 0xFFFF) } };
        let w = [self.guest_read::<u32>(p).unwrap_or(0), far(4), self.guest_read::<u32>(p.wrapping_add(8)).unwrap_or(0), far(12)];
        self.write_out_bytes(to, &w.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>());
    }

    /// Run PMSHAPI ordinal `ord`; `None` when it is not one of these.
    pub(crate) fn ne_shell_call(&self, vcpu_id: u32, ord: u32, a: &NeArgs) -> Option<u32> {
        let tid = super::threads::tid_of_vcpu(vcpu_id);
        let user = HINI_USERPROFILE;
        let narrow = GuestPtr::narrow;
        let rc = match ord {
            2 => self.prf_query_profile_int(tid, user, a.far(6), a.far(2), a.w(0) as i16 as i32 as u32) & 0xFFFF,
            3 => self.prf_query_profile_string(tid, user, a.far(14), a.far(10), a.far(6), narrow(a.far(2)), u32::from(a.w(0))),
            4 => self.prf_write_profile_string(tid, user, a.far(8), a.far(4), a.far(0)),
            5 | 6 => {
                let (p_cb, buf, key, app) = if ord == 5 { (a.far(0), 0, a.far(4), a.far(8)) } else { (a.far(0), a.far(4), a.far(8), a.far(12)) };
                self.with_scratch(|s| {
                    self.write_out::<u32>(s.wrapping_add(S_OUT1), u32::from(self.guest_read::<u16>(p_cb).unwrap_or(0)));
                    let ok = if ord == 5 {
                        self.prf_query_profile_size(tid, user, app, key, s + S_OUT1)
                    } else {
                        self.prf_query_profile_data(tid, user, app, key, narrow(buf), s + S_OUT1)
                    };
                    self.narrow16(s + S_OUT1, p_cb);
                    ok
                })?
            }
            7 => self.prf_write_profile_data(tid, user, a.far(10), a.far(6), narrow(a.far(2)), u32::from(a.w(0))),
            32 => self.prf_query_profile_int(tid, a.d(10), a.far(6), a.far(2), a.w(0) as i16 as i32 as u32) & 0xFFFF,
            33 => self.prf_query_profile_string(tid, a.d(20), a.far(16), a.far(12), a.far(8), narrow(a.far(4)), a.d(0)),
            34 => self.prf_write_profile_string(tid, a.d(12), a.far(8), a.far(4), a.far(0)),
            35 => self.prf_query_profile_size(tid, a.d(12), a.far(8), a.far(4), a.far(0)),
            36 => self.prf_query_profile_data(tid, a.d(16), a.far(12), a.far(8), narrow(a.far(4)), a.far(0)),
            37 => self.prf_write_profile_data(tid, a.d(16), a.far(12), a.far(8), narrow(a.far(4)), a.d(0)),
            38 => self.prf_open_profile(tid, a.d(4), a.far(0)),
            39 => self.prf_close_profile(tid, a.d(0)),
            // PrfReset / PrfQueryProfile(HAB, PPRFPROFILE)
            42 | 43 => {
                let p = a.far(0);
                // The lengths are written back: checked first (ADR-0193
                // rule 6), so the profile is not reset or read for nothing.
                if !self.guest_output_ok(p, PRFPROFILE16_SIZE) { return Some(0); }
                self.with_scratch(|s| {
                    self.prfprofile32_at(p, s + S_BUF);
                    let r = if ord == 42 { self.prf_reset(tid, a.d(4), s + S_BUF) } else { self.prf_query_profile(tid, a.d(4), s + S_BUF) };
                    // The lengths come back.
                    self.write_out::<u32>(p, self.guest_read::<u32>(s.wrapping_add(S_BUF)).unwrap_or(0));
                    self.write_out::<u32>(p.wrapping_add(8), self.guest_read::<u32>(s.wrapping_add(S_BUF).wrapping_add(8)).unwrap_or(0));
                    r
                })?
            }
            // WinCreateSwitchEntry(HAB, PSWCNTRL) / WinAddSwitchEntry(PSWCNTRL)
            46 | 48 => {
                let p = a.far(0);
                self.with_scratch(|s| if self.swcntrl32_at(p, s + S_BUF) { self.win_add_switch_entry(tid, s + S_BUF) } else { 0 })?
            }
            // WinChangeSwitchEntry(HSWITCH, PSWCNTRL)
            49 => {
                let (p, h) = (a.far(0), a.d(4));
                self.with_scratch(|s| if self.swcntrl32_at(p, s + S_BUF) { self.win_change_switch_entry(tid, h, s + S_BUF) } else { 1 })?
            }
            // WinQuerySwitchEntry(HSWITCH, PSWCNTRL)
            56 => {
                let (p, h) = (a.far(0), a.d(4));
                self.with_scratch(|s| {
                    let r = self.win_query_switch_entry(tid, h, s + S_BUF);
                    if r == 0 && !self.swcntrl16_at(s + S_BUF, p) { return 1; }
                    r
                })?
            }
            // WinQuerySwitchHandle(HWND, PID)
            57 => self.win_query_switch_handle(tid, a.d(2), u32::from(a.w(0))),
            // WinQuerySwitchList(HAB, PSWBLOCK, USHORT cb): the count.
            67 => {
                let (cb, p) = (usize::from(a.w(0)), a.far(2));
                // No buffer: the number of entries, as the 32-bit call.
                if p == 0 || cb == 0 { return Some(self.win_query_switch_list(tid, 0, 0)); }
                // The 32-bit list is built in the scratch block first, so
                // no more entries than fit there: a 64 KB buffer would
                // otherwise let 78 KB of entries overrun the 4 KB block
                // (code review 2026-12-04).
                let room = (cb.saturating_sub(2) / SWENTRY16).min(SCRATCH_ROOM);
                // The list's room is checked before it is gathered.
                if p != 0 && !self.guest_output_ok(p, 2 + room * SWENTRY16) { return Some(0); }
                self.with_scratch(|s| {
                    let n = self.win_query_switch_list(tid, s + S_BUF, (4 + room * SWENTRY32) as u32).min(room as u32);
                    let mut out = (n as u16).to_le_bytes().to_vec();
                    for i in 0..n {
                        let e = s.wrapping_add(S_BUF).wrapping_add(4).wrapping_add(i.wrapping_mul(SWENTRY32 as u32));
                        out.extend(self.guest_read::<u32>(e).unwrap_or(0).to_le_bytes());
                        let b = self.guest_read_bytes(e.wrapping_add(4), SWCNTRL_SIZE).unwrap_or_else(|| vec![0; SWCNTRL_SIZE]);
                        let arr: [u8; SWCNTRL_SIZE] = b.try_into().unwrap_or([0; SWCNTRL_SIZE]);
                        out.extend(swcntrl_to16(&SwControl::from_bytes(&arr)));
                    }
                    if p != 0 && out.len() <= cb { self.write_out_bytes(p, &out); }
                    n
                })?
            }
            68 => self.win_remove_switch_entry(tid, a.d(0)),
            69 => self.win_switch_to_program(tid, a.d(0)),
            _ => return None,
        };
        Some(rc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_controls_shrink_to_the_1_x_layout_and_back() {
        let c = SwControl { hwnd: 0x8000_0001, hwnd_icon: 2, hprog: 3, process: 7, session: 9, visibility: 1, jump: 2,
                            title: b"Editor".to_vec(), prog_type: 0 };
        let b = swcntrl_to16(&c);
        assert_eq!(&b[12..18], &[7, 0, 9, 0, 1, 2]);
        assert_eq!(&b[SW16_TITLE..SW16_TITLE + 7], b"Editor\0");
        assert_eq!(swcntrl_from16(&b), c);
        assert_eq!(SWENTRY16, 84);
        assert_eq!(os2sm_ordinal(9), Some(48), "OS2SM's WinAddSwitchEntry");
        assert_eq!(os2sm_ordinal(1), None, "WinInitSessionMgr: internal");
    }

    /// Code review 2026-12-04: the 16-bit WinQuerySwitchList sized the
    /// 32-bit list it builds in the 4 KB scratch block by the caller's
    /// buffer, so a 64 KB buffer and a long switch list wrote far past the
    /// block. It now returns at most what the block holds.
    #[test]
    fn the_16_bit_switch_list_stays_in_the_scratch_block() {
        use super::super::mutex_ext::MutexExt;
        use super::super::pm_switch::SWL_VISIBLE;
        const ARGS: u32 = 0x5000;
        const OUT: u32 = 0x6000;
        const GUARD: usize = 256;
        let l = super::super::Loader::new_mock();
        for i in 0..SCRATCH_ROOM + 20 {
            let ctl = SwControl { title: format!("P{i}").into_bytes(), visibility: SWL_VISIBLE, ..Default::default() };
            l.shared.window_mgr.lock_or_recover().switch_list.add(ctl, false).unwrap();
        }
        let block = l.with_scratch(|s| s).unwrap();
        let after = block + SCRATCH_BYTES;
        l.guest_write_bytes(after, &[0xA5; GUARD]).unwrap();
        // WinQuerySwitchList(hab, PSWBLOCK 0000:OUT, cb 0xFFFF): Pascal, so
        // cb is at +0, the far pointer at +2.
        l.guest_write::<u16>(ARGS, 0xFFFF).unwrap();
        l.guest_write::<u32>(ARGS + 2, OUT).unwrap();
        let n = l.ne_shell_call(0, 67, &NeArgs { loader: &l, base: ARGS }).unwrap();
        assert_eq!(n as usize, SCRATCH_ROOM);
        assert_eq!(l.guest_read::<u16>(OUT), Some(SCRATCH_ROOM as u16));
        assert_eq!(l.guest_read_bytes(after, GUARD).unwrap(), [0xA5; GUARD], "nothing past the block");
        assert_eq!(l.with_scratch(|s| s), Some(block), "the same block came back");
    }

    #[test]
    fn every_call_has_its_argument_bytes() {
        let l = super::super::Loader::new_mock();
        for (ord, bytes) in [(2, 14), (3, 22), (4, 16), (5, 16), (6, 20), (7, 18), (32, 14), (33, 24), (34, 16), (35, 16),
                             (36, 20), (37, 20), (38, 8), (39, 4), (42, 8), (43, 8), (46, 8), (48, 4), (49, 8), (56, 8),
                             (57, 6), (67, 10), (68, 4), (69, 4)] {
            assert_eq!(l.ne_api_arg_bytes((PMSHAPI16_BASE + ord) as u16), bytes, "ordinal {ord}");
        }
    }
}
