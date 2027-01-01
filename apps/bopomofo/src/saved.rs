// SPDX-License-Identifier: GPL-3.0-or-later
//! The file of what was learned (ADR-0229), without a system call:
//! `src/input/sdk_tests.rs` includes this file and runs it on the host.
//!
//! libchewing's own two formats lie in it behind their lengths and a
//! checksum: its readers believe the counts they find, so a file cut short
//! or damaged must never reach them, or the engine would end at every start.
//!
//! | Bytes | What |
//! |---|---|
//! | 0–3 | `WBP1` |
//! | 4–7 | the CRC-32 of all that follows |
//! | 8–11 | the length of the history |
//! | 12– | the history, then the phrases |
//!
//! Numbers are little-endian.

use alloc::vec::Vec;

pub const MAGIC: &[u8] = b"WBP1";
const SUM_AT: usize = 4;
const LENGTH_AT: usize = 8;
const REST_AT: usize = 12;

/// What was learned: which words were picked, and the user's own phrases,
/// each as libchewing writes it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Learned {
    pub history: Vec<u8>,
    pub phrases: Vec<u8>,
}

/// CRC-32 as ZIP has it.
fn sum(bytes: &[u8]) -> u32 {
    const POLYNOMIAL: u32 = 0xEDB8_8320;
    !bytes.iter().fold(u32::MAX, |sum, &b| {
        (0..8).fold(sum ^ u32::from(b), |s, _| if s & 1 != 0 { s >> 1 ^ POLYNOMIAL } else { s >> 1 })
    })
}

/// The file of `learned`; `None` for more than its lengths can say.
pub fn pack(learned: &Learned) -> Option<Vec<u8>> {
    let length = u32::try_from(learned.history.len()).ok()?;
    let mut file = Vec::with_capacity(REST_AT + learned.history.len() + learned.phrases.len());
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&[0; LENGTH_AT - SUM_AT]);
    file.extend_from_slice(&length.to_le_bytes());
    file.extend_from_slice(&learned.history);
    file.extend_from_slice(&learned.phrases);
    let sum = sum(&file[LENGTH_AT..]);
    file[SUM_AT..LENGTH_AT].copy_from_slice(&sum.to_le_bytes());
    Some(file)
}

/// What was learned, if `file` is whole.
pub fn unpack(file: &[u8]) -> Option<Learned> {
    let word = |at: usize| file.get(at..at + 4)?.try_into().ok().map(u32::from_le_bytes);
    if !file.starts_with(MAGIC) || word(SUM_AT)? != sum(file.get(LENGTH_AT..)?) { return None; }
    let (history, phrases) = file.get(REST_AT..)?.split_at_checked(usize::try_from(word(LENGTH_AT)?).ok()?)?;
    Some(Learned { history: history.into(), phrases: phrases.into() })
}
