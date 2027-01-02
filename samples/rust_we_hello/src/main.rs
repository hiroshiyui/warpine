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
#![feature(thread_local)] // nightly's name for the compiler's own (ADR-0248)

// The runtime: `_start`, the panic handler, the allocator (DosAllocMem).
extern crate warpine_os2_rt;
extern crate alloc;

use alloc::vec::Vec;
use core::cell::Cell;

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

/// A variable each thread has of its own (ADR-0248).
#[thread_local]
static COUNT: Cell<u64> = Cell::new(40);

/// A thread that changes its own `COUNT`, and leaves it in `arg`'s word.
unsafe extern "C" fn counter(arg: os2::sys::ULONG_PTR) {
    COUNT.set(COUNT.get() + 2);
    // SAFETY: the creator passes a word it owns and waits for the thread.
    unsafe { (arg as *mut u64).write_volatile(COUNT.get()) };
}

/// The thread's count, from its own first value, and this one's unchanged.
fn thread_has_its_own_count() -> bool {
    let mut seen = 0u64;
    COUNT.set(1);
    // SAFETY: `seen` outlives the thread, which is waited for.
    let ran = unsafe { os2::thread::create(counter, &raw mut seen as usize, 65536) }.and_then(os2::thread::wait).is_ok();
    // SAFETY: the thread that wrote it has ended.
    ran && unsafe { (&raw const seen).read_volatile() } == 42 && COUNT.get() == 1
}

/// A thread whose parameter is a pointer (ADR-0214): the word it names,
/// doubled in place.
unsafe extern "C" fn doubler(arg: os2::sys::ULONG_PTR) {
    let word = arg as *mut u64;
    // SAFETY: the creator passes a word it owns and waits for the thread.
    unsafe { word.write_volatile(word.read_volatile() * 2) };
}

/// A thread given the address of a word in memory asked for with
/// `OBJ_ANY` (past 4 GB where the host gives such memory): whether it
/// found 21 there and left 42.
fn thread_takes_a_pointer() -> bool {
    use os2::sys;
    let mut at: sys::PVOID = core::ptr::null_mut();
    // SAFETY: `at` is a place for the address; the flags ask for a
    // committed, readable and writable page.
    if unsafe { sys::DosAllocMem(&mut at, 4096, sys::PAG_COMMIT | sys::PAG_READ | sys::PAG_WRITE | sys::OBJ_ANY) } != 0 {
        return false;
    }
    let word = at.cast::<u64>();
    // SAFETY: the page is this program's, just allocated.
    unsafe { word.write_volatile(21) };
    // SAFETY: the page outlives the thread, which is waited for.
    let ran = unsafe { os2::thread::create(doubler, word as usize, 65536) }.and_then(os2::thread::wait).is_ok();
    // SAFETY: the thread has ended; the page is still allocated.
    let doubled = unsafe { word.read_volatile() } == 42;
    // SAFETY: `at` is the address DosAllocMem gave.
    let _ = unsafe { sys::DosFreeMem(at) };
    ran && doubled
}

/// `memory::Region` over 5 GB (`WrpAllocMem`, `WrpSetMem`, `WrpQueryMem`):
/// its size, its committed runs and its bytes past the first 4 GB.
fn region_checks() {
    use os2::memory::Region;
    use os2::sys::{ERROR_ACCESS_DENIED, ERROR_INVALID_ADDRESS, ERROR_NOT_ENOUGH_MEMORY};
    const GB: usize = 1 << 30;
    const PAGE: usize = 4096;
    const FAR: usize = 4 * GB + 3 * PAGE;
    check(b"memory::alloc refuses 5 GB, not cut to 1 GB", os2::memory::alloc(5 * GB) == Err(ERROR_NOT_ENOUGH_MEMORY));
    let Ok(mut region) = Region::reserve(5 * GB - 1) else {
        check(b"memory::Region reserves 5 GB", false);
        return;
    };
    check(b"memory::Region reserves 5 GB", region.len() == 5 * GB && region.query(0) == Ok((5 * GB, false)));
    check(b"no bytes before they are committed", region.bytes(FAR..FAR + 1) == Err(ERROR_ACCESS_DENIED));
    let committed = region.commit(FAR..FAR + 2 * PAGE);
    check(b"pages past 4 GB committed, the runs around them told whole",
        committed == Ok(()) && region.query(0) == Ok((FAR, false)) && region.query(FAR) == Ok((2 * PAGE, true)));
    let across = FAR + PAGE - 2..FAR + PAGE + 2;
    let wrote = region.bytes_mut(across.clone()).map(|b| {
        let zeroed = b.iter().all(|&x| x == 0);
        b.copy_from_slice(b"WE64");
        zeroed
    });
    check(b"their bytes, zeroed, then written across two pages",
        wrote == Ok(true) && region.bytes(across) == Ok(&b"WE64"[..]));
    check(b"no bytes past the committed pages, nor past the region",
        region.bytes(FAR..FAR + 2 * PAGE + 1) == Err(ERROR_ACCESS_DENIED)
            && region.bytes_mut(5 * GB - 1..5 * GB + 1).is_err_and(|e| e == ERROR_INVALID_ADDRESS)
            && region.commit(5 * GB..5 * GB + 1) == Err(ERROR_INVALID_ADDRESS));
    check(b"decommitted, one run again",
        region.decommit(FAR..FAR + 2 * PAGE) == Ok(()) && region.query(0) == Ok((5 * GB, false)));
    // Freed when dropped: more than the area holds, one after another.
    drop(region);
    check(b"a dropped region's addresses are free again", (0..40).all(|_| Region::reserve(5 * GB).is_ok()));
}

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
    check(b"thread::create hands a thread a pointer, whole", thread_takes_a_pointer());
    check(b"a #[thread_local] variable is each thread's own", thread_has_its_own_count());
    region_checks();
    let _ = os2::file::write_stdout(b"rust_we_hello: done\r\n");
    7
}
