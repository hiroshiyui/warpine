// SPDX-License-Identifier: GPL-3.0-or-later
//! Warpine OS/2 runtime support crate.
//!
//! Provides:
//! - `_start` entry point that calls the guest's `os2_main() -> u32`
//! - Panic handler that calls `DosExit(1, 1)`
//! - Global allocator backed by `DosAllocMem` / `DosFreeMem`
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

struct Os2Allocator;

unsafe impl GlobalAlloc for Os2Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut ptr: *mut u8 = core::ptr::null_mut();
        // SAFETY: `ptr` is a valid place for the address DosAllocMem writes.
        let rc = unsafe {
            sys::DosAllocMem(
                (&raw mut ptr).cast(),
                layout.size() as u32,
                0x13, // PAG_READ | PAG_WRITE | PAG_COMMIT
            )
        };
        if rc != 0 {
            core::ptr::null_mut()
        } else {
            ptr
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, _layout: Layout) {
        // SAFETY: `ptr` came from `alloc`, i.e. from DosAllocMem.
        unsafe { sys::DosFreeMem(ptr.cast()) };
    }
}

#[global_allocator]
static ALLOCATOR: Os2Allocator = Os2Allocator;
