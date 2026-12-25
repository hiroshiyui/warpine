// SPDX-License-Identifier: GPL-3.0-or-later

//! What changed in a program's mapped memory (ADR-0217): the bytes that
//! are not what both sides know, page by page. No byte is sent that the
//! program did not change, since a device may have written it meanwhile.
//!
//! A page's changes are its offset in the memory (8 bytes), how many runs
//! follow (2), and of each run its place in the page and its length (2 and
//! 2) and its bytes.

use std::ops::Range;

/// The bytes compared at a time.
pub const PAGE: usize = 4096;
/// The most bytes [`add`] adds for one page: every other byte changed.
pub const MOST: usize = 10 + PAGE / 2 * 5;

/// The runs in which `new` differs from `old`, as long.
pub fn runs(old: &[u8], new: &[u8]) -> Vec<Range<usize>> {
    fn add(runs: &mut Vec<Range<usize>>, more: Range<usize>) {
        match runs.last_mut() {
            Some(r) if r.end == more.start => r.end = more.end,
            _ => runs.push(more),
        }
    }
    let mut runs = Vec::new();
    for (i, (o, n)) in old.chunks(8).zip(new.chunks(8)).enumerate() {
        if o == n { continue; }
        let at = i * 8;
        // Mostly a word changes whole.
        if o.iter().zip(n).all(|(a, b)| a != b) { add(&mut runs, at..at + n.len()); continue; }
        for b in (0..n.len()).filter(|&b| o[b] != n[b]) { add(&mut runs, at + b..at + b + 1); }
    }
    runs
}

/// Add the page at `offset` to `out`, unless nothing in it changed.
/// Whether anything did.
pub fn add(offset: u64, old: &[u8; PAGE], new: &[u8; PAGE], out: &mut Vec<u8>) -> bool {
    let runs = runs(old, new);
    if runs.is_empty() { return false; }
    out.extend_from_slice(&offset.to_le_bytes());
    out.extend_from_slice(&(runs.len() as u16).to_le_bytes());
    for r in runs {
        out.extend_from_slice(&(r.start as u16).to_le_bytes());
        out.extend_from_slice(&(r.len() as u16).to_le_bytes());
        out.extend_from_slice(&new[r]);
    }
    true
}

/// Each run of `data` and its offset in the memory; `None` when that is
/// nothing [`add`] writes.
pub fn read(mut data: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn u16_of(from: &mut &[u8]) -> Option<u16> {
        let (head, rest) = from.split_first_chunk::<2>()?;
        *from = rest;
        Some(u16::from_le_bytes(*head))
    }
    let mut found = Vec::new();
    while !data.is_empty() {
        let (page, rest) = data.split_first_chunk::<8>()?;
        data = rest;
        for _ in 0..u16_of(&mut data)? {
            let at = u64::from_le_bytes(*page).checked_add(u64::from(u16_of(&mut data)?))?;
            let n = usize::from(u16_of(&mut data)?);
            let (bytes, rest) = data.split_at_checked(n)?;
            data = rest;
            found.push((at, bytes));
        }
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_changed_is_told() {
        let old = [7u8; PAGE];
        let mut new = old;
        let mut out = Vec::new();
        assert!(!add(0, &old, &new, &mut out) && out.is_empty());
        for i in [0, 6, 7, 8, 9, 100, PAGE - 1] { new[i] = 1; }
        assert!(add(8192, &old, &new, &mut out));
        let ones = [1u8; 4];
        assert_eq!(read(&out).unwrap(), [(8192, &ones[..1]), (8198, &ones), (8292, &ones[..1]), (8192 + 4095, &ones[..1])]);
        for n in 1..out.len() { assert!(read(&out[..n]).is_none(), "{n}"); }
        assert_eq!(read(&[]), Some(vec![]));
    }

    #[test]
    fn a_page_is_no_longer_than_it_says() {
        let old = [0u8; PAGE];
        for step in [1, 2, 3] {
            let new = std::array::from_fn(|i| u8::from(i % step == 0));
            let mut out = Vec::new();
            assert!(add(u64::MAX, &old, &new, &mut out) && out.len() <= MOST, "{step}: {}", out.len());
            assert!(step != 2 || out.len() == MOST);
            // (The first run is at that very offset, a later one past it.)
            assert_eq!(read(&out).is_none(), step != 1, "past what an offset says");
        }
    }
}
