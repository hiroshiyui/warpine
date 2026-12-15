// SPDX-License-Identifier: GPL-3.0-or-later
//! PM structures a program hands Warpine (src/loader/pm_structs.rs): an
//! SWCNTRL, which must write back to bytes that read the same with a title
//! of at most MAXNAMEL bytes and no NUL; a MATRIXLF's elements, whose
//! fixed ones must be 0, 0, 1 when accepted; a DRAGINFO header and
//! DRAGITEM, which round-trip, the header's item count always inside its
//! block and MAX_DRAG_ITEMS; and a container's record or FIELDINFO chain
//! (walk_chain, round six) over a fuzzed memory image, whose accepted
//! chains are exactly the count asked, each item once, in memory and as
//! large as asked, with links of 4 bytes or of a WE program's 8 (round
//! seven W3); and a container structure's words widened to a WE program's
//! width, which narrow back to the same words.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/pm_structs.rs"]
#[allow(dead_code)]
mod pm_structs;

use pm_structs::*;

fuzz_target!(|data: &[u8]| {
    if let Ok(b) = <&[u8; SWCNTRL_SIZE]>::try_from(data.get(..SWCNTRL_SIZE).unwrap_or(&[])) {
        let c = SwControl::from_bytes(b);
        assert!(c.title.len() <= MAXNAMEL && !c.title.contains(&0), "the title within its bound");
        assert_eq!(SwControl::from_bytes(&c.to_bytes()), c, "round trip");
    }
    if let Ok(b) = <&[u8; DRAGINFO_SIZE as usize]>::try_from(data.get(..DRAGINFO_SIZE as usize).unwrap_or(&[])) {
        let h = DragInfoHeader::from_bytes(b);
        assert_eq!(&h.to_bytes(), b, "a header's round trip");
        let block = data.len() as u32;
        if let Some(n) = h.items_within(block) {
            assert!(n >= 1 && n <= MAX_DRAG_ITEMS && n == u32::from(h.cditem));
            assert!(u64::from(DRAGINFO_SIZE) + u64::from(n) * u64::from(DRAGITEM_SIZE) <= u64::from(block));
            for i in 0..n {
                let at = (DRAGINFO_SIZE + i * DRAGITEM_SIZE) as usize;
                let raw: &[u8; DRAGITEM_SIZE as usize] = data[at..at + DRAGITEM_SIZE as usize].try_into().unwrap();
                assert_eq!(&DragItem::from_bytes(raw).to_bytes(), raw, "an item's round trip");
            }
        }
    }
    // A chain: count (2 bytes), link offset, minimum cb, start (2 bytes),
    // then the memory image, placed at BASE.
    if data.len() >= 6 {
        const BASE: u32 = 0x1000;
        const MAX: usize = 4096;
        let n = u32::from(u16::from_le_bytes([data[0], data[1]]));
        let (next, min_cb) = (u32::from(data[2]), u32::from(data[3]));
        let first = BASE.wrapping_add(u32::from(u16::from_le_bytes([data[4], data[5]])));
        let mem = &data[6..];
        let word = |a: u32| -> Option<u32> {
            let o = a.checked_sub(BASE)? as usize;
            mem.get(o..o.checked_add(4)?).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        // A WE program's 8-byte link: lowered when its upper half is 0.
        let link64 = |a: u32| -> Option<u32> {
            let o = a.checked_sub(BASE)? as usize;
            let b = mem.get(o..o.checked_add(8)?)?;
            let v = u64::from_le_bytes(b.try_into().ok()?);
            u32::try_from(v).ok()
        };
        let wide = n & 1 == 1;
        let walked = if wide { walk_chain(word, link64, first, n, next, min_cb, MAX) } else { walk_chain(word, word, first, n, next, min_cb, MAX) };
        if let Ok(items) = walked {
            assert_eq!(items.len() as u32, n, "exactly the count asked");
            let distinct: std::collections::HashSet<u32> = items.iter().copied().collect();
            assert_eq!(distinct.len(), items.len(), "each item once");
            for &a in &items {
                assert!(word(a).is_some_and(|cb| cb >= min_cb), "in memory and as large as asked");
            }
        }
    }
    // A container structure (its pointer words picked by the first byte)
    // widened and narrowed back; a narrowing of the raw words that
    // succeeds gives exactly n words.
    if let Some((&pick, rest)) = data.split_first() {
        const KINDS: [&[usize]; 15] = [cnr::TREEMOVE, cnr::FIRST_POINTER, cnr::RECORDCORE, cnr::FIELDINFO, cnr::CNRINFO, cnr::RECORDINSERT, cnr::FIELDINFOINSERT,
            cnr::SEARCHSTRING, cnr::QUERYRECORDRECT, cnr::CNREDITDATA, cnr::TWO_POINTERS, cnr::SECOND_POINTER,
            cnr::NOTIFYRECORDENTER, cnr::GRIDINFO, cnr::NONE];
        let ptrs = KINDS[pick as usize % KINDS.len()];
        let words: Vec<u32> = rest.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).take(64).collect();
        let raise = |v: u32| u64::from(v) + 0x1_0000_0000;
        let lower = |v: u64| v.checked_sub(0x1_0000_0000).and_then(|v| u32::try_from(v).ok());
        let widened = widen_words(&words, ptrs, raise);
        assert_eq!(narrow_words(&widened, words.len(), ptrs, lower).as_deref(), Some(&words[..]), "round trip");
        if let Some(n) = narrow_words(&words, words.len() / 2, ptrs, |v| u32::try_from(v).ok()) {
            assert_eq!(n.len(), words.len() / 2);
        }
        for &p in ptrs {
            let off = (p as u32) * 4;
            assert_eq!(wide_offset(off + 4, ptrs, true), wide_offset(off, ptrs, true) + 8, "a pointer takes 8 bytes");
        }
    }
    let elements: Vec<i32> = data.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    match matrix_elements(&elements) {
        Ok(_) => assert!(elements.len() <= MATRIX_ELEMENTS
            && elements.get(2).is_none_or(|&v| v == 0) && elements.get(5).is_none_or(|&v| v == 0)
            && elements.get(8).is_none_or(|&v| v == 1)),
        Err(e) => assert!(e == PMERR_INV_LENGTH_OR_COUNT || e == PMERR_INV_MATRIX_ELEMENT),
    }
});
