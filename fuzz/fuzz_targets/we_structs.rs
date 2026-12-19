// SPDX-License-Identifier: GPL-3.0-or-later
//! The structures a WE call converts (src/loader/we_structs.rs, ADR-0213
//! addendum 2026-12-19, round eighteen): the 64-bit bytes are the
//! program's, as are the pointers in them. Whatever they hold, `narrow`
//! gives the 32-bit layout's bytes or refuses the whole: a pointer the
//! address Warpine reaches it at, never a 64-bit address cut to its low
//! half; a length inside the 32-bit structure; a refusal only for bytes
//! that cannot be read or a pointer Warpine does not reach. `widen_back`
//! writes only what the call may write: never a pointer, a length or the
//! padding between members.
#![no_main]

use libfuzzer_sys::fuzz_target;

/// What we_args.rs takes from src/loader/constants.rs (as the `we_args`
/// target gives it).
mod constants {
    pub const WE_POOL_BASE: u32 = 0x4000_0000;
    pub const WE_POOL_SIZE: u32 = 0xB000_0000;
    pub const WE_POOL_END: u32 = WE_POOL_BASE + WE_POOL_SIZE;
    pub const WE_POOL_ALLOC_END: u32 = WE_POOL_END - WE_POOL_SIZE / 512 - 0x3000;
    pub const WE_HIGH_BASE: u64 = 0x1_0000_0000;
}

#[path = "../../src/loader/we_args.rs"]
#[allow(dead_code)]
mod we_args;

#[path = "../../src/loader/we_structs.rs"]
#[allow(dead_code)]
mod we_structs;

use we_args::{lower_address, resource_mark};
use we_structs::*;

/// Where the structures are said to be.
const AT: u32 = 0x0002_0000;
/// The most structures one input converts.
const MAX_COUNT: u8 = 4;

/// Pointers worth meeting beside the input's own: NULL, below 4 GB, the
/// pool's own addresses, the window, past it, a resource's mark plain and
/// sign-extended.
const POINTERS: [u64; 10] = [
    0, 0x2_0000, 0x4000_0000, 0xFFFF_FFFF, 0x1_0000_0000, 0x1_0000_1000, 0x1_B000_0000, 0x80_0000_0000,
    0xFFFF_0005, 0xFFFF_FFFF_FFFF_0005,
];

fn u64_at(b: &[u8], at: u32) -> u64 { u64::from_le_bytes(b[at as usize..at as usize + 8].try_into().unwrap()) }
fn u32_at(b: &[u8], at: u32) -> u32 { u32::from_le_bytes(b[at as usize..at as usize + 4].try_into().unwrap()) }
fn u16_at(b: &[u8], at: u32) -> u16 { u16::from_le_bytes(b[at as usize..at as usize + 2].try_into().unwrap()) }

fuzz_target!(|data: &[u8]| {
    let mut bytes = data.iter().copied();
    let mut byte = || bytes.next().unwrap_or(0);
    let layouts: Vec<&Layout> = LAYOUTS.iter().map(|(_, l)| *l).chain([&PSZ_ITEM, &PSZ_LIST, &WIDE]).collect();
    let layout = layouts[usize::from(byte()) % layouts.len()];
    let n = u32::from(byte() % (MAX_COUNT + 1));
    let pool = byte() & 1 != 0;
    // The bytes the program's memory holds there: one short of what is
    // asked when `short`, so the read fails.
    let short = byte() & 7 == 0;
    let (size64, size32) = (layout.size64 as usize, layout.size32 as usize);
    if size64 == 0 {
        // `WIDE`: read by the handler where it is; nothing to convert.
        assert_eq!(narrow(&|_, _| None, &|_| None, layout, 0, n), Some(Vec::new()));
        widen_back(layout, &mut [], &[]);
        return;
    }
    let mut wide: Vec<u8> = (0..size64 * n as usize).map(|_| byte()).collect();
    // Some pointer members take a pointer worth meeting.
    for one in wide.chunks_exact_mut(size64) {
        for m in layout.members {
            if let Member::Pointer { at64, .. } | Member::PointerOrResource { at64, .. } = *m {
                let pick = usize::from(byte());
                if pick < POINTERS.len() { one[at64 as usize..at64 as usize + 8].copy_from_slice(&POINTERS[pick].to_le_bytes()); }
            }
        }
    }
    let lower = |v: u64| lower_address(pool, v);
    // Read at the address asked, and nowhere else.
    let read = |at: u32, len: usize| {
        assert_eq!(at, AT, "the structures' own address");
        if short && len > 0 { None } else { wide.get(..len).map(<[u8]>::to_vec) }
    };
    let narrowed = narrow(&read, &lower, layout, AT, n);

    // What each pointer member must become, or `None` for one that
    // refuses the whole.
    let pointer = |m: &Member, one: &[u8]| -> Option<Option<u32>> {
        match *m {
            Member::Pointer { at64, .. } => { let p = u64_at(one, at64); Some(if p == 0 { Some(0) } else { lower(p) }) }
            Member::PointerOrResource { at64, .. } => {
                let p = u64_at(one, at64);
                Some(resource_mark(p).or(if p == 0 { Some(0) } else { lower(p) }))
            }
            _ => None,
        }
    };
    let unreachable = wide.chunks_exact(size64).any(|one| layout.members.iter().any(|m| pointer(m, one) == Some(None)));
    let unreadable = short && size64 * n as usize > 0;
    let Some(narrow32) = narrowed else {
        assert!(unreadable || unreachable, "refused only for bytes not read or a pointer not reached");
        return;
    };
    assert!(!unreadable && !unreachable, "bytes not read or a pointer not reached refuse the whole");
    assert_eq!(narrow32.len(), size32 * n as usize, "the 32-bit layout's bytes, as many as asked");
    for (one, out) in wide.chunks_exact(size64).zip(narrow32.chunks_exact(size32)) {
        for m in layout.members {
            let (at64, at32, len64, len32) = m.extent();
            assert!((at64 + len64) as usize <= size64 && (at32 + len32) as usize <= size32, "a member inside both layouts");
            match *m {
                Member::Pointer { .. } | Member::PointerOrResource { .. } => {
                    assert_eq!(Some(Some(u32_at(out, at32))), pointer(m, one), "a pointer as it is reached, never cut short");
                }
                Member::Bytes { len, .. } => {
                    assert_eq!(out[at32 as usize..(at32 + len) as usize], one[at64 as usize..(at64 + len) as usize]);
                }
                Member::Length { .. } => {
                    let (given, got) = (u32_at(one, at64), u32_at(out, at32));
                    assert!(got as usize <= size32, "a length inside the 32-bit structure");
                    assert_eq!(got, narrow_length(layout, given));
                    if given as usize >= size64 { assert_eq!(got as usize, size32, "the whole 64-bit size is the whole 32-bit one"); }
                }
                Member::Length16 { .. } => {
                    let (given, got) = (u16_at(one, at64), u16_at(out, at32));
                    assert!(usize::from(got) <= size32, "a length inside the 32-bit structure");
                    assert_eq!(u32::from(got), narrow_length(layout, u32::from(given)));
                    if usize::from(given) >= size64 { assert_eq!(usize::from(got), size32); }
                }
                Member::Mparam { .. } => assert_eq!(u32_at(out, at32), u64_at(one, at64) as u32, "a message parameter's low half"),
                Member::Out64 { .. } => assert_eq!(u32_at(out, at32), 0, "what the call only writes is not read"),
            }
        }
    }

    // The handler wrote its copy: the input's bytes over it.
    // (Every byte changed once the input has run out.)
    let mut filler = 0u8;
    let written: Vec<u8> = narrow32.iter().map(|b| { filler = filler.wrapping_add(0x3B); b ^ byte() ^ filler }).collect();
    let mut back = wide.clone();
    widen_back(layout, &mut back, &written);
    assert_eq!(back.len(), wide.len());
    for ((before, after), from) in wide.chunks_exact(size64).zip(back.chunks_exact(size64)).zip(written.chunks_exact(size32)) {
        let mut written_bytes = vec![false; size64];
        for m in layout.members {
            let (at64, at32, len64, _) = m.extent();
            match *m {
                Member::Bytes { len, .. } => {
                    assert_eq!(after[at64 as usize..(at64 + len) as usize], from[at32 as usize..(at32 + len) as usize]);
                    written_bytes[at64 as usize..(at64 + len64) as usize].fill(true);
                }
                Member::Mparam { .. } | Member::Out64 { .. } => {
                    assert_eq!(u64_at(after, at64), u64::from(u32_at(from, at32)), "zero-extended");
                    written_bytes[at64 as usize..(at64 + len64) as usize].fill(true);
                }
                Member::Pointer { .. } | Member::PointerOrResource { .. } | Member::Length { .. } | Member::Length16 { .. } => {}
            }
        }
        for (i, was) in before.iter().enumerate().filter(|(i, _)| !written_bytes[*i]) {
            assert_eq!(after[i], *was, "a pointer, a length or padding is never written back");
        }
    }

    // What came back unchanged narrows to the same bytes again.
    let mut same = wide.clone();
    widen_back(layout, &mut same, &narrow32);
    let read = |_: u32, len: usize| same.get(..len).map(<[u8]>::to_vec);
    assert_eq!(narrow(&read, &lower, layout, AT, n).as_deref(), Some(&narrow32[..]), "a round trip");
});
