// SPDX-License-Identifier: GPL-3.0-or-later
//! The record a desktop server leaves for the next one
//! (`src/desktop/state.rs`, ADR-0224). What decodes must encode and decode
//! to itself.
#![no_main]

use libfuzzer_sys::fuzz_target;

// state.rs names `super::proto`: both at the crate's root.
#[path = "../../src/desktop/proto.rs"]
#[allow(dead_code)]
mod proto;
#[path = "../../src/desktop/state.rs"]
#[allow(dead_code)]
mod state;

/// What proto.rs takes from the rest of Warpine (src/loader/pm_types.rs,
/// src/loader/constants.rs): the same items, with the same values.
mod loader {
    pub mod pm_types {
        pub const HWND_SLOT_SHIFT: u32 = 20;
        pub const MAX_HANDLE_SLOTS: u32 = 1023;
        pub fn handle_slot(hwnd: u32) -> Option<u32> {
            (hwnd >> HWND_SLOT_SHIFT).checked_sub(1).filter(|&s| s < MAX_HANDLE_SLOTS)
        }
    }
    pub mod constants {
        pub const SWP_MOVE: u32 = 0x0002;
        pub const SWP_MINIMIZE: u32 = 0x0400;
        pub const SWP_MAXIMIZE: u32 = 0x0800;
        pub const SWP_RESTORE: u32 = 0x1000;
        pub const SYSCLR_CSYSCOLORS: u32 = 41;
    }
}

fuzz_target!(|data: &[u8]| {
    // Without the magic nothing after it is looked at: put there.
    let mut data = data.to_vec();
    if let Some(m) = data.get_mut(..4) { m.copy_from_slice(&state::SessionState::default().encode()[..4]); }
    let data = &data[..];
    if let Ok(s) = state::SessionState::decode(data) {
        assert_eq!(state::SessionState::decode(&s.encode()), Ok(s), "a record round-trips");
    }
});
