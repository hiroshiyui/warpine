// SPDX-License-Identifier: GPL-3.0-or-later
//! PM structures a program hands Warpine (src/loader/pm_structs.rs): an
//! SWCNTRL, which must write back to bytes that read the same with a title
//! of at most MAXNAMEL bytes and no NUL, and a MATRIXLF's elements, whose
//! fixed ones must be 0, 0, 1 when accepted.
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
    let elements: Vec<i32> = data.chunks_exact(4).map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    match matrix_elements(&elements) {
        Ok(_) => assert!(elements.len() <= MATRIX_ELEMENTS
            && elements.get(2).is_none_or(|&v| v == 0) && elements.get(5).is_none_or(|&v| v == 0)
            && elements.get(8).is_none_or(|&v| v == 1)),
        Err(e) => assert!(e == PMERR_INV_LENGTH_OR_COUNT || e == PMERR_INV_MATRIX_ELEMENT),
    }
});
