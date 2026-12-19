// SPDX-License-Identifier: GPL-3.0-or-later
//! A WE call's arguments as the program passes them
//! (src/loader/we_args.rs, ADR-0213 addendum 2026-12-19): registers, stack
//! slots and a row's masks the input chooses. What the handlers get must
//! be what the masks say: a pointer the address Warpine reaches it at,
//! never a 64-bit address cut to its low half, never the pool's own
//! addresses; a NULL-only argument NULL; and a refusal names the argument
//! that earned it.
#![no_main]

use libfuzzer_sys::fuzz_target;

/// What we_args.rs takes from src/loader/constants.rs: the same items,
/// with the same values (the pool's allocatable end as constants.rs
/// derives it). The module is included at the root, so its `super::` is
/// the root too.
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

use constants::*;
use we_args::*;

/// Stack slots the input may give.
const STACK_SLOTS: usize = 12;

/// The values worth meeting: the bounds of every range `lower_address`
/// tells apart, beside the input's own.
const EDGES: [u64; 12] = [
    0, 1, WE_POOL_BASE as u64 - 1, WE_POOL_BASE as u64, WE_POOL_END as u64 - 1, WE_POOL_END as u64, u32::MAX as u64,
    WE_HIGH_BASE, WE_HIGH_BASE + (WE_POOL_ALLOC_END - WE_POOL_BASE) as u64 - 1,
    WE_HIGH_BASE + (WE_POOL_ALLOC_END - WE_POOL_BASE) as u64, 0x80_0000_0000, u64::MAX,
];

/// A pointer `lower_address` took is memory Warpine reaches for the
/// program, and one it refused is none.
fn check_lowered(pool: bool, va: u64) {
    match lower_address(pool, va) {
        Some(low) if va <= u64::from(u32::MAX) => {
            assert_eq!(u64::from(low), va, "below 4 GB as it is");
            assert!(!(pool && (WE_POOL_BASE..WE_POOL_END).contains(&low)), "never the pool's own addresses");
        }
        Some(low) => {
            assert!(pool, "past 4 GB only with the pool");
            assert!((WE_POOL_BASE..WE_POOL_ALLOC_END).contains(&low), "the pool's allocatable part: its tables are out of reach");
            assert_eq!(u64::from(low - WE_POOL_BASE) + WE_HIGH_BASE, va, "the window's address, exactly");
        }
        None => assert!(va > u64::from(u32::MAX) || pool, "a 32-bit address is refused only at the pool's own"),
    }
}

fuzz_target!(|data: &[u8]| {
    let mut bytes = data.iter().copied();
    let mut byte = || bytes.next().unwrap_or(0);
    let argc = usize::from(byte() % 20);
    let mut mask = || u16::from_le_bytes([byte(), byte()]);
    let (pointers, null_only, narrow) = (mask(), mask(), mask());
    let pool = byte() & 1 != 0;
    let slots = usize::from(byte()) % (STACK_SLOTS + 1);
    // A value: one of the edges, or the input's own eight bytes.
    let mut value = || {
        let pick = byte();
        if usize::from(pick) < EDGES.len() { EDGES[usize::from(pick)] } else { u64::from_le_bytes(std::array::from_fn(|_| byte())) }
    };
    let registers: [u64; REGISTER_ARGS] = std::array::from_fn(|_| value());
    let stack_values: Vec<u64> = (0..slots).map(|_| value()).collect();
    let stack = |i: usize| stack_values.get(i).copied();
    let arg = |i: usize| if i < REGISTER_ARGS { Some(registers[i]) } else { stack(i - REGISTER_ARGS) };
    let lower = |v: u64| lower_address(pool, v);
    for v in registers.iter().chain(&stack_values) { check_lowered(pool, *v); }

    let taken = argc.min(MAX_ARGS);
    match we_args(argc, pointers, null_only, registers, stack, &lower) {
        Ok(args) => {
            for (i, &word) in args.iter().enumerate() {
                if i >= taken { assert_eq!(word, 0, "no argument past the call's"); continue; }
                let v = arg(i).expect("an argument taken was read");
                if null_only & (1 << i) != 0 { assert_eq!(v, 0, "a NULL-only argument"); }
                if pointers & (1 << i) != 0 && v != 0 {
                    assert_eq!(Some(word), lower(v), "a pointer as it is reached, never cut short");
                } else {
                    assert_eq!(word, v as u32, "a value's low half");
                }
            }
        }
        Err(ArgError::StackUnreadable(i)) => assert!(i < taken && arg(i).is_none(), "a slot that is not there"),
        Err(ArgError::LayoutNotYet(i)) => assert!(i < taken && null_only & (1 << i) != 0 && arg(i).is_some_and(|v| v != 0)),
        Err(ArgError::PointerAbove4Gb(i)) => {
            assert!(i < taken && pointers & (1 << i) != 0, "a pointer argument");
            assert!(arg(i).is_some_and(|v| v != 0 && lower(v).is_none()), "one Warpine does not reach");
        }
    }
    match narrow_values_fit(argc, narrow, registers, stack) {
        Ok(()) => for i in (0..taken).filter(|i| narrow & (1 << i) != 0) {
            assert!(arg(i).is_some_and(|v| v <= u64::from(u32::MAX)), "a narrow value fits");
        },
        Err(ArgError::PointerAbove4Gb(i)) => assert!(narrow & (1 << i) != 0 && arg(i).is_some_and(|v| v > u64::from(u32::MAX))),
        Err(ArgError::StackUnreadable(i)) => assert!(narrow & (1 << i) != 0 && arg(i).is_none()),
        Err(e) => panic!("no such refusal of a narrow value: {e:?}"),
    }
    // somInitMIClass: its pointers lowered or the call refused, its values'
    // low halves; the other special calls take nothing.
    if let Some(a) = som_special_args(SOM_INIT_MI_CLASS, registers, stack, &lower) {
        let ptr = |v: u64| if v == 0 { Some(0) } else { lower(v) };
        assert_eq!(Some(a[0]), ptr(registers[0]));
        assert_eq!(Some(a[2]), ptr(registers[2]));
        assert_eq!(Some(a[5]), stack(2).and_then(ptr));
        assert_eq!(a[1], registers[1] as u32);
        assert!(a[11..].iter().all(|&w| w == 0));
    }
    assert_eq!(som_special_args("WrpSomMethodError", registers, stack, &lower), Some([0; MAX_ARGS]));
    assert_eq!(registry_args([7; MAX_ARGS]), [7; REGISTRY_ARGS]);
    for v in registers {
        if let Some(mark) = resource_mark(v) { assert!(mark >> 16 == 0xFFFF && mark == v as u32); }
        assert_eq!(is_canonical(v), (v as i64) << 16 >> 16 == v as i64);
    }
});
