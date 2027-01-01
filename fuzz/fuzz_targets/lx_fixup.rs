// SPDX-License-Identifier: GPL-3.0-or-later
//! Applying an LX module's fixups (`src/loader/lx_fixup.rs`): a program or
//! DLL file is untrusted input, and its fixup records name the bytes the
//! loader writes (code review 2026-12-08: no target yet). The module is
//! parsed as `lx_parse` does; its objects are placed where the file asks,
//! or each in a 64 KB tile when the bytes say so; imports resolve to
//! made-up thunks. Every write must lie in an object, past no end. WE
//! modules too (`parse_we`), whose 64-bit fixups write 8 bytes.
#![no_main]

use libfuzzer_sys::fuzz_target;

// Through a module whose path is Warpine's src/, as lx_parse.rs: lx.rs's
// `crate::lx` paths and lx_fixup.rs's resolve to the re-export below.
#[path = "../../src"]
#[allow(dead_code)]
mod src {
    pub mod lx;
    #[path = "loader/lx_fixup.rs"]
    pub mod lx_fixup;
}
use src::lx;
use src::lx::header::FixupTarget;
use src::lx_fixup::{apply_fixups, FixupHost};

/// Where made-up import thunks lie, and how many ordinals a module has.
const THUNKS: u32 = 0x0100_0000;
const ORDINALS: u32 = 1024;
/// A tile: where each object goes when the input asks for placed objects.
const TILE: u32 = 0x1_0000;
/// Where the module's thread-local block starts, from FS (a WE module's).
const TLS_START: Option<i32> = Some(-0x1000);
/// A page of an LX object.
const PAGE: u64 = 4096;

struct Host {
    /// Each object's first byte and the end of its memory (its size or
    /// its pages, whichever is more).
    extents: Vec<(u64, u64)>,
}

impl FixupHost for Host {
    fn import(&self, lx: &lx::LxFile, target: &FixupTarget) -> Result<Option<u32>, String> {
        match target {
            FixupTarget::ExternalOrdinal { proc_ordinal, .. } if (1..ORDINALS).contains(proc_ordinal) =>
                Ok(Some(THUNKS + proc_ordinal)),
            FixupTarget::ExternalOrdinal { .. } => Err("no such ordinal".into()),
            FixupTarget::ExternalName { proc_name_offset, .. } =>
                Ok(lx.get_proc_name(*proc_name_offset).filter(|n| !n.is_empty()).map(|n| THUNKS + n.len() as u32)),
            _ => Ok(None),
        }
    }
    fn far16(&self, _lx: &lx::LxFile, _target: &FixupTarget, addr: u32) -> (u16, u16) {
        (addr as u16, ((addr >> 16) << 3 | 7) as u16)
    }
    fn far32(&self, _lx: &lx::LxFile, _target: &FixupTarget, addr: u32) -> (u32, u16) { (addr, 0x0B) }
    fn write(&self, at: u32, bytes: &[u8]) -> bool {
        let (start, end) = (u64::from(at), u64::from(at) + bytes.len() as u64);
        assert!(end <= 1 << 32, "a write past the address space");
        assert!(self.extents.iter().any(|&(base, limit)| start >= base && end <= limit),
                "a write at {at:#x} outside every object");
        true
    }
}

fuzz_target!(|data: &[u8]| {
    // A WE file (ADR-0179) parses with its extension and 8-byte fixups;
    // anything else as LX. Either way every write stays in an object.
    let module = match lx::LxFile::parse_we(std::io::Cursor::new(data)) {
        Ok(m) => m,
        Err(_) => match lx::LxFile::parse(std::io::Cursor::new(data)) {
            Ok(m) => m,
            Err(_) => return,
        },
    };
    // The last byte picks the placement: where the file asks, or tiles.
    let tiled = data.last().is_some_and(|b| b & 1 == 1);
    let bases: Vec<u32> = module.object_table.iter().enumerate()
        .map(|(i, o)| if tiled { TILE.wrapping_mul(i as u32 + 1) } else { o.base_address })
        .collect();
    let extents = module.object_table.iter().zip(&bases).map(|(o, &b)| {
        let pages = u64::from(o.page_count) * PAGE;
        (u64::from(b), u64::from(b) + u64::from(o.size).max(pages))
    }).collect();
    let _ = apply_fixups(&module, &bases, TLS_START, &Host { extents });
});
