// SPDX-License-Identifier: GPL-3.0-or-later
//! The desktop server's model (`src/desktop/model.rs`, ADR-0191 rule 5):
//! every client's updates and reports change the stacking of the
//! session's frames, and a hostile program that took over its Warpine
//! process could send any. Decoded updates from a few clients, with
//! pointer routing between them, may not panic, and the stacking names
//! each frame once.
#![no_main]

use libfuzzer_sys::fuzz_target;

// model.rs names `super::proto`: both at the crate's root.
#[path = "../../src/desktop/proto.rs"]
#[allow(dead_code)]
mod proto;
#[path = "../../src/desktop/model.rs"]
#[allow(dead_code)]
mod model;

/// What proto.rs takes from the rest of Warpine, as in desktop_proto.rs.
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

use model::DesktopModel;
use proto::ClientMsg;

fuzz_target!(|data: &[u8]| {
    let mut model = DesktopModel::new();
    model.set_screen(1024, 768);
    // Packets behind a length byte and a client byte.
    let mut rest = data;
    while let [len, client, tail @ ..] = rest {
        let n = usize::from(*len).min(tail.len());
        let (packet, next) = tail.split_at(n);
        rest = next;
        let c = u32::from(client % 4);
        // A client owns the frames of its slot (as the server checks).
        let owns = |f: u32| loader::pm_types::handle_slot(f) == Some(c);
        match ClientMsg::decode(packet) {
            Ok(ClientMsg::Update(u)) => { model.update(c, &u, owns); }
            Ok(_) => { model.remove_client(c); }
            Err(_) => {
                let x = i32::from(*client) * 4;
                model.route_pointer(x, x, Some(1), None);
                model.route_pointer(x, x, None, Some(1));
            }
        }
        let stack = model.stacking();
        let mut seen = std::collections::HashSet::new();
        for f in &stack {
            assert!(seen.insert(*f), "frame {f:#x} stacked twice: {stack:x?}");
        }
        let (bar, buttons) = model.minimized_homes();
        assert!(buttons.len() <= proto::MAX_TASKBAR_BUTTONS);
        // A Task Bar named but not drawn yet has no area.
        assert!(bar.is_none_or(|a| !a.is_empty()), "an empty Task Bar as a place for windows");
        if model.session_taskbar() == 0 {
            assert!(bar.is_none() && buttons.is_empty(), "a place for windows without a Task Bar");
        }
    }
});
