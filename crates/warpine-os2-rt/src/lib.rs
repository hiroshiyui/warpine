// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine OS/2 runtime support crate.
//!
//! Provides:
//! - `_start` entry point that calls the guest's `os2_main() -> u32`
//! - Panic handler that calls `DosExit(1, 1)`
//! - Global allocator: size classes over `DosAllocMem` blocks, large ones their own `DosAllocMem`
//!
//! Guest binaries must define:
//! ```rust,ignore
//! #[unsafe(no_mangle)]
//! pub extern "C" fn os2_main() -> u32 { ... }
//! ```

#![no_std]

use core::alloc::{GlobalAlloc, Layout};

use warpine_os2_sys as sys;

// ── Entry point ──────────────────────────────────────────────────────────────

unsafe extern "C" {
    /// The guest application entry point — must be defined by the binary crate.
    fn os2_main() -> u32;
}

/// LX entry point.  Called by the OS/2 loader after all DLL INITTERMs complete.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn _start() -> ! {
    // SAFETY: the binary crate defines `os2_main` with this signature; the
    // loader calls `_start` once, on thread 1.
    let code = unsafe { os2_main() };
    // SAFETY: DosExit takes plain values; EXIT_PROCESS ends the process,
    // so it does not return.
    unsafe { sys::DosExit(sys::EXIT_PROCESS, code) };
    loop {}
}

// ── Panic handler ────────────────────────────────────────────────────────────

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // Exit with code 1 on panic; we cannot print without allocation.
    // SAFETY: as in `_start`.
    unsafe { sys::DosExit(sys::EXIT_PROCESS, 1) };
    loop {}
}

// ── Global allocator ─────────────────────────────────────────────────────────
//
// ADR-0148 addendum 2026-12-16 (Warpine's own, unverified): allocations of
// up to 32 KB come from size classes (powers of two from 16 bytes), each
// with a free list, carved 64 KB at a time from 1 MB blocks of
// `DosAllocMem`; larger ones get a `DosAllocMem` of their own. Freed small
// pieces go back to their class's list. One spin lock guards the lists,
// as a program may allocate from several threads. (Every allocation had a
// `DosAllocMem` of its own, a page at least.)

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

/// The smallest and largest class, as shifts.
const MIN_SHIFT: u32 = 4;
const MAX_SHIFT: u32 = 15;
const CLASSES: usize = (MAX_SHIFT - MIN_SHIFT + 1) as usize;
/// A class's pieces are carved a slab at a time, slabs from a block.
const SLAB: usize = 64 * 1024;
const BLOCK: usize = 1024 * 1024;
/// `DosAllocMem`'s flags and the alignment of what it returns.
const PAG_READ_WRITE_COMMIT: u32 = 0x13;
const ALLOC_ALIGN: usize = 64 * 1024;

struct Heap {
    /// Each class's free pieces, linked through their first word.
    free: [*mut u8; CLASSES],
    /// What is left of the current block.
    next: *mut u8,
    end: *mut u8,
}

struct Os2Allocator {
    lock: AtomicBool,
    heap: UnsafeCell<Heap>,
}

// SAFETY: `heap` is only reached with `lock` held.
unsafe impl Sync for Os2Allocator {}

/// `size` bytes from the system, or null.
fn system_alloc(size: usize) -> *mut u8 {
    let Ok(size) = u32::try_from(size) else { return core::ptr::null_mut() };
    let mut ptr: *mut u8 = core::ptr::null_mut();
    // SAFETY: `ptr` is a valid place for the address DosAllocMem writes.
    let rc = unsafe { sys::DosAllocMem((&raw mut ptr).cast(), size, PAG_READ_WRITE_COMMIT) };
    if rc != 0 { core::ptr::null_mut() } else { ptr }
}

/// The class of `layout`, or `None` for a large one.
fn class_of(layout: Layout) -> Option<usize> {
    let size = layout.size().max(layout.align()).max(1 << MIN_SHIFT);
    if size > 1 << MAX_SHIFT { return None; }
    Some((size.next_power_of_two().trailing_zeros() - MIN_SHIFT) as usize)
}

impl Os2Allocator {
    fn with_heap<T>(&self, f: impl FnOnce(&mut Heap) -> T) -> T {
        while self.lock.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
            core::hint::spin_loop();
        }
        // SAFETY: the lock is held, so this is the only reference.
        let out = f(unsafe { &mut *self.heap.get() });
        self.lock.store(false, Ordering::Release);
        out
    }
}

impl Heap {
    /// A free piece of class `class`, carving a new slab when none is left.
    fn take(&mut self, class: usize) -> *mut u8 {
        if self.free[class].is_null() && !self.carve(class) { return core::ptr::null_mut(); }
        let piece = self.free[class];
        // SAFETY: a free piece holds the next one's address in its first
        // word, written by `give` or `carve`.
        self.free[class] = unsafe { piece.cast::<*mut u8>().read() };
        piece
    }

    /// A piece of class `class` back on its list.
    fn give(&mut self, class: usize, piece: *mut u8) {
        // SAFETY: the piece is at least 16 bytes, aligned to its class, and
        // no longer used by the program.
        unsafe { piece.cast::<*mut u8>().write(self.free[class]) };
        self.free[class] = piece;
    }

    /// A slab of the current block (a new block when it is used up) cut
    /// into class `class`'s pieces.
    fn carve(&mut self, class: usize) -> bool {
        if self.next == self.end {
            let block = system_alloc(BLOCK);
            if block.is_null() { return false; }
            self.next = block;
            // SAFETY: the block is BLOCK bytes long.
            self.end = unsafe { block.add(BLOCK) };
        }
        let slab = self.next;
        // SAFETY: blocks are whole slabs (BLOCK a multiple of SLAB).
        self.next = unsafe { slab.add(SLAB) };
        let size = 1usize << (class as u32 + MIN_SHIFT);
        for i in (0..SLAB / size).rev() {
            // SAFETY: piece `i` lies inside the slab.
            self.give(class, unsafe { slab.add(i * size) });
        }
        true
    }
}

// SAFETY: a block is the heap's own, at least as large and aligned as
// its layout asks (`class_of`), and nobody else's until it is freed.
unsafe impl GlobalAlloc for Os2Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match class_of(layout) {
            Some(class) => self.with_heap(|h| h.take(class)),
            None if layout.align() <= ALLOC_ALIGN => system_alloc(layout.size()),
            None => core::ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        match class_of(layout) {
            Some(class) => self.with_heap(|h| h.give(class, ptr)),
            // SAFETY: `ptr` came from `alloc`'s large path, DosAllocMem.
            None => { unsafe { sys::DosFreeMem(ptr.cast()) }; }
        }
    }
}

#[global_allocator]
static ALLOCATOR: Os2Allocator = Os2Allocator {
    lock: AtomicBool::new(false),
    heap: UnsafeCell::new(Heap { free: [core::ptr::null_mut(); CLASSES], next: core::ptr::null_mut(), end: core::ptr::null_mut() }),
};
