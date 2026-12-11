// SPDX-License-Identifier: GPL-3.0-or-later
//! A WE program in Rust (Warpine's 64-bit format, ADR-0179 / ADR-0180).
//!
//! Build with:
//!   cargo build \
//!     -Z build-std=core,alloc \
//!     -Z build-std-features=compiler-builtins-mem \
//!     -Z json-target-spec \
//!     --target ../../targets/x86_64-warpine-we.json
//!
//! It prints an ok or FAIL line for what a 64-bit program relies on (the
//! heap too, through the runtime's DosAllocMem allocator; VIO and KBD
//! through the crates' System V declarations, ADR-0180 addendum part 17)
//! and ends with 7 (`test_rust_we_hello`).

#![no_std]
#![no_main]

// The runtime: `_start`, the panic handler, the allocator (DosAllocMem).
extern crate warpine_os2_rt;
extern crate alloc;

use alloc::vec::Vec;

use warpine_os2 as os2;

fn check(what: &[u8], ok: bool) {
    let _ = os2::file::write_stdout(if ok { b"ok   " } else { b"FAIL " });
    let _ = os2::file::write_stdout(what);
    let _ = os2::file::write_stdout(b"\r\n");
}

fn twice(x: u64) -> u64 { 2 * x }
fn thrice(x: u64) -> u64 { 3 * x }
/// Function pointers in data: 8-byte fixups.
static TABLE: [fn(u64) -> u64; 2] = [twice, thrice];

/// Guest entry point, called by `warpine-os2-rt::_start`.
#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    if os2::file::write_stdout(b"Hello from Rust on WE!\r\n").is_err() {
        return 1;
    }
    check(b"pointers are 64-bit", core::mem::size_of::<usize>() == 8);
    check(b"calls through a table of pointers", TABLE[0](21) == 42 && TABLE[1](5) == 15);
    let big = core::hint::black_box(0x1_2345_6789u64);
    check(b"64-bit arithmetic", big * 16 == 0x12_3456_7890 && big >> 32 == 1);
    let squares: Vec<u64> = (1..=1000u64).map(|i| i * i).collect();
    check(b"a Vec on the heap (DosAllocMem)", squares.len() == 1000 && squares.iter().sum::<u64>() == 333_833_500);
    // VIO and KBD: the same reversed declarations as 32-bit programs,
    // called with the System V convention.
    let set = os2::vio::set_cur_pos(3, 7);
    check(b"VioSetCurPos / VioGetCurPos", set == 0 && os2::vio::get_cur_pos() == Ok((3, 7)));
    check(b"VioWrtTTY", os2::vio::write_tty(b"VIO from Rust on WE\r\n") == 0);
    check(b"KbdGetStatus", os2::kbd::status().is_ok_and(|i| i.fsMask != 0));
    let _ = os2::file::write_stdout(b"rust_we_hello: done\r\n");
    7
}
