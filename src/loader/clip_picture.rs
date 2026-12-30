// SPDX-License-Identifier: GPL-3.0-or-later

//! A bitmap on its way through the clipboard (ADR-0249, decision 5): its
//! width, height, bits a pel and planes as four 32-bit words, then its pels
//! (`0x00RRGGBB`), the bottom row first. Another program wrote them, so
//! nothing of them is taken for granted.

/// The bytes before the pels.
pub const HEADER_LEN: usize = 4 * size_of::<u32>();

/// What the first bytes say of the picture behind them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub cx: u32,
    pub cy: u32,
    pub bit_count: u16,
    pub planes: u16,
}

fn words(bytes: &[u8]) -> impl Iterator<Item = u32> {
    bytes.as_chunks::<4>().0.iter().map(|&w| u32::from_le_bytes(w))
}

/// A picture of rows `rows`, each `cx` pels.
pub fn encode(h: Header, rows: impl Iterator<Item = Vec<u32>>) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + h.cx as usize * h.cy as usize * size_of::<u32>());
    for v in [h.cx, h.cy, h.bit_count.into(), h.planes.into()] { out.extend(v.to_le_bytes()); }
    for pel in rows.flatten() { out.extend(pel.to_le_bytes()); }
    out
}

/// The picture's header, and its rows from the bottom; `None` when `bytes`
/// are not exactly one picture.
pub fn decode(bytes: &[u8]) -> Option<(Header, impl Iterator<Item = Vec<u32>>)> {
    let (head, pels) = bytes.split_at_checked(HEADER_LEN)?;
    let [cx, cy, bit_count, planes] = words(head).collect::<Vec<_>>()[..] else { return None };
    let size = u64::from(cx).checked_mul(cy.into())?.checked_mul(size_of::<u32>() as u64)?;
    if size == 0 || size != pels.len() as u64 { return None; }
    let h = Header { cx, cy, bit_count: bit_count.try_into().ok()?, planes: planes.try_into().ok()? };
    Some((h, pels.chunks(cx as usize * size_of::<u32>()).map(|row| words(row).collect())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_goes_there_and_back_and_bad_bytes_are_none() {
        let h = Header { cx: 3, cy: 2, bit_count: 24, planes: 1 };
        let rows = [vec![1, 2, 3], vec![4, 5, 0xFF_FFFF]];
        let bytes = encode(h, rows.iter().cloned());
        let (back, there) = decode(&bytes).expect("a picture");
        assert_eq!((back, there.collect::<Vec<_>>()), (h, rows.to_vec()));
        for len in 0..bytes.len() { assert!(decode(&bytes[..len]).is_none(), "{len} bytes"); }
        let mut wide = bytes.clone();
        wide[..8].fill(0xFF);
        assert!(decode(&wide).is_none(), "a size past 64 bits");
        wide[..8].fill(0);
        assert!(decode(&wide[..HEADER_LEN]).is_none(), "no pels");
        let mut deep = bytes;
        deep[10] = 1;
        assert!(decode(&deep).is_none(), "65560 bits a pel");
    }
}
