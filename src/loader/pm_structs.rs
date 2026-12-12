// SPDX-License-Identifier: GPL-3.0-or-later
//! PM structures a program hands Warpine, the parsers alone, without the
//! loader (ADR-0112, ADR-0191 addendum, round three), so the fuzz target
//! `pm_structs` reaches them; the loader reads the bytes, these take them
//! apart:
//!
//! - `SWCNTRL`, a switch-list entry (`WinAddSwitchEntry`,
//!   `WinChangeSwitchEntry`; `pm_switch.rs`);
//! - a `MATRIXLF`'s elements (`GpiSetModelTransformMatrix` …;
//!   `pm_xform.rs`).

/// `MAXNAMEL` (`<pmwin.h>`): longest switch-list title.
pub const MAXNAMEL: usize = 60;
/// Bytes of `SWCNTRL.szSwtitle` (`MAXNAMEL + 4`).
const SWTITLE_BYTES: usize = MAXNAMEL + 4;
// SWCNTRL field offsets (<pmwin.h>, every field 4 bytes but the title).
const SWC_HWND: usize = 0;
const SWC_HWND_ICON: usize = 4;
const SWC_HPROG: usize = 8;
const SWC_PROCESS: usize = 12;
const SWC_SESSION: usize = 16;
const SWC_VISIBILITY: usize = 20;
const SWC_JUMP: usize = 24;
pub(crate) const SWC_TITLE: usize = 28;
pub(crate) const SWC_PROG_TYPE: usize = SWC_TITLE + SWTITLE_BYTES;
/// `sizeof(SWCNTRL)`.
pub const SWCNTRL_SIZE: usize = SWC_PROG_TYPE + 4;

/// An `SWCNTRL`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SwControl {
    pub hwnd: u32,
    pub hwnd_icon: u32,
    pub hprog: u32,
    pub process: u32,
    pub session: u32,
    pub visibility: u32,
    pub jump: u32,
    /// Title bytes in the program's codepage, at most `MAXNAMEL`.
    pub title: Vec<u8>,
    pub prog_type: u32,
}

pub(crate) fn field(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl SwControl {
    /// From the bytes of an `SWCNTRL`; the title ends at its first NUL and
    /// is cut to `MAXNAMEL` bytes.
    pub fn from_bytes(b: &[u8; SWCNTRL_SIZE]) -> SwControl {
        let raw = &b[SWC_TITLE..SWC_TITLE + SWTITLE_BYTES];
        let len = raw.iter().position(|&c| c == 0).unwrap_or(raw.len()).min(MAXNAMEL);
        SwControl {
            hwnd: field(b, SWC_HWND),
            hwnd_icon: field(b, SWC_HWND_ICON),
            hprog: field(b, SWC_HPROG),
            process: field(b, SWC_PROCESS),
            session: field(b, SWC_SESSION),
            visibility: field(b, SWC_VISIBILITY),
            jump: field(b, SWC_JUMP),
            title: raw[..len].to_vec(),
            prog_type: field(b, SWC_PROG_TYPE),
        }
    }

    /// The bytes of an `SWCNTRL` (title NUL-padded).
    pub fn to_bytes(&self) -> [u8; SWCNTRL_SIZE] {
        let mut b = [0u8; SWCNTRL_SIZE];
        for (at, v) in [(SWC_HWND, self.hwnd), (SWC_HWND_ICON, self.hwnd_icon), (SWC_HPROG, self.hprog),
                        (SWC_PROCESS, self.process), (SWC_SESSION, self.session),
                        (SWC_VISIBILITY, self.visibility), (SWC_JUMP, self.jump),
                        (SWC_PROG_TYPE, self.prog_type)] {
            b[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let n = self.title.len().min(MAXNAMEL);
        b[SWC_TITLE..SWC_TITLE + n].copy_from_slice(&self.title[..n]);
        b
    }
}

/// Elements of a `MATRIXLF`.
pub const MATRIX_ELEMENTS: usize = 9;
/// `<pmerr.h>`: a count of matrix elements out of range, and an element
/// that cannot be (elements 3, 6, 9 must be 0, 0, 1).
pub const PMERR_INV_LENGTH_OR_COUNT: u32 = 0x2092;
pub const PMERR_INV_MATRIX_ELEMENT: u32 = 0x209B;

/// The first `elements.len()` elements of a `MATRIXLF` over the identity
/// matrix's: the six that carry meaning (m11, m12, m21, m22, m31, m32),
/// or the `PMERR_*` (GPI Reference).
pub fn matrix_elements(elements: &[i32]) -> Result<[i32; 6], u32> {
    let mut all = [65536, 0, 0, 0, 65536, 0, 0, 0, 1];
    if elements.len() > MATRIX_ELEMENTS { return Err(PMERR_INV_LENGTH_OR_COUNT); }
    all[..elements.len()].copy_from_slice(elements);
    if all[2] != 0 || all[5] != 0 || all[8] != 1 { return Err(PMERR_INV_MATRIX_ELEMENT); }
    Ok([all[0], all[1], all[3], all[4], all[6], all[7]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_entries_round_trip_with_a_bounded_title() {
        let c = SwControl { hwnd: 1, hwnd_icon: 2, hprog: 3, process: 4, session: 5, visibility: 6, jump: 7,
                            title: b"Title".to_vec(), prog_type: 8 };
        assert_eq!(SwControl::from_bytes(&c.to_bytes()), c);
        let mut b = c.to_bytes();
        for x in &mut b[SWC_TITLE..SWC_TITLE + SWTITLE_BYTES] { *x = b'x'; }
        assert_eq!(SwControl::from_bytes(&b).title.len(), MAXNAMEL, "no NUL: cut at MAXNAMEL");
    }

    #[test]
    fn matrix_elements_keep_the_fixed_ones() {
        assert_eq!(matrix_elements(&[]), Ok([65536, 0, 0, 65536, 0, 0]));
        assert_eq!(matrix_elements(&[2, 3, 0, 4, 5, 0, 6, 7, 1]), Ok([2, 3, 4, 5, 6, 7]));
        assert_eq!(matrix_elements(&[2, 3, 9]), Err(PMERR_INV_MATRIX_ELEMENT));
        assert_eq!(matrix_elements(&[0; 10]), Err(PMERR_INV_LENGTH_OR_COUNT));
    }
}
