// SPDX-License-Identifier: GPL-3.0-or-later
//! The whole of what the loader does with a module's bytes before any of
//! its code runs (ADR-0112 addendum 2026-12-13): a program or DLL file is
//! untrusted input. An LX or WE file is parsed, its program entry and
//! objects checked as `Loader::load` checks them (`lx_image.rs`), each
//! object's pages read (as stored, zeroed or EXEPACK-expanded) into a mock
//! memory at the object's place (where the file asks when its objects fit
//! the program area, else a 64 KB tile each), its fixups applied there
//! (`lx_fixup.rs`) and the modules it depends on worked out. Every byte
//! written lies in an object; nothing panics.
#![no_main]

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;

use libfuzzer_sys::fuzz_target;

// Through a module whose path is Warpine's src/, as lx_fixup.rs: the
// modules' `crate::lx` path resolves to the re-export.
#[path = "../../src"]
#[allow(dead_code)]
mod src {
    pub mod lx;
    #[path = "loader/lx_fixup.rs"]
    pub mod lx_fixup;
    #[path = "loader/lx_image.rs"]
    pub mod lx_image;
}
use src::lx;
use src::lx::header::FixupTarget;
use src::lx_fixup::{apply_fixups, FixupHost};
use src::lx_image::{self as image, OBJ_RESOURCE, PAGE_SIZE};

/// Where made-up import thunks lie, and how many ordinals a module has.
const THUNKS: u32 = 0x0100_0000;
const ORDINALS: u32 = 1024;
/// Where the module's thread-local block starts, from FS (a WE module's).
const TLS_START: Option<i32> = Some(-0x1000);
/// A tile of guest memory.
const TILE_SIZE: u32 = 0x1_0000;
/// The most objects or segments placed in tiles (the program area's).
const MAX_TILES: usize = 240;
/// The most pages of memory a run writes (bounds the mock memory).
const MAX_PAGES: usize = 4096;
/// The modules the thunks serve (a few, for the dependency walk).
const BUILTIN: &[&str] = &["DOSCALLS", "PMWIN", "PMGPI", "VIOCALLS", "KBDCALLS", "MOUCALLS"];

/// A sparse guest memory of pages, and the spans writes may reach.
struct Memory {
    pages: RefCell<HashMap<u32, Box<[u8; PAGE_SIZE as usize]>>>,
    extents: Vec<(u64, u64)>,
}

impl Memory {
    fn new(extents: Vec<(u64, u64)>) -> Memory { Memory { pages: RefCell::new(HashMap::new()), extents } }

    /// Write `bytes` at `at`, which must lie in a span; bounded in pages.
    fn write(&self, at: u32, bytes: &[u8]) {
        let (start, end) = (u64::from(at), u64::from(at) + bytes.len() as u64);
        assert!(end <= 1 << 32, "a write past the address space");
        assert!(self.extents.iter().any(|&(base, limit)| start >= base && end <= limit),
                "a write at {at:#x} (+{}) outside every object", bytes.len());
        // A page span at a time.
        let mut pages = self.pages.borrow_mut();
        let mut done = 0usize;
        while done < bytes.len() {
            let a = at.wrapping_add(done as u32);
            let (page, off) = (a / PAGE_SIZE, (a % PAGE_SIZE) as usize);
            let n = (PAGE_SIZE as usize - off).min(bytes.len() - done);
            if !pages.contains_key(&page) && pages.len() >= MAX_PAGES { return; }
            pages.entry(page).or_insert_with(|| Box::new([0; PAGE_SIZE as usize]))[off..off + n]
                .copy_from_slice(&bytes[done..done + n]);
            done += n;
        }
    }
}

impl FixupHost for Memory {
    fn import(&self, lx: &lx::LxFile, target: &FixupTarget) -> Result<Option<u32>, String> {
        match target {
            FixupTarget::ExternalOrdinal { proc_ordinal, .. } if (1..ORDINALS).contains(&u32::from(*proc_ordinal)) =>
                Ok(Some(THUNKS + u32::from(*proc_ordinal))),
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
    fn write(&self, at: u32, bytes: &[u8]) -> bool { Memory::write(self, at, bytes); true }
}

/// An LX or WE module as `Loader::load` / `load_dll` treat its bytes.
fn load_lx(data: &[u8], module: &lx::LxFile) {
    let _ = image::check_program_entry(module);
    // Where the file asks, when its (non-resource) objects fit the
    // program area as a program's must; else a tile each, as a DLL's.
    let placed: Vec<(u32, u32, u32)> = module.object_table.iter().filter(|o| o.flags & OBJ_RESOURCE == 0)
        .map(|o| (o.base_address, o.size, o.page_count)).collect();
    let as_asked = image::check_exe_objects(&placed).is_ok();
    if !as_asked && module.object_table.len() > MAX_TILES { return; }
    let bases: Vec<u32> = module.object_table.iter().enumerate()
        .map(|(i, o)| if as_asked && o.flags & OBJ_RESOURCE == 0 { o.base_address } else { TILE_SIZE.wrapping_mul(i as u32 + 1) })
        .collect();
    let extents: Vec<(u64, u64)> = module.object_table.iter().zip(&bases)
        .map(|(o, &b)| (u64::from(b), u64::from(b) + u64::from(image::object_extent(o)))).collect();
    let memory = Memory::new(extents);
    let mut file = Cursor::new(data);
    for (i, &base) in bases.iter().enumerate() {
        let extent = image::object_extent(&module.object_table[i]);
        for (at, pm) in image::object_pages(module, i) {
            assert!(at < extent, "a page past its object's extent");
            if let Ok(Some(page)) = image::page_bytes(&mut file, module, pm) {
                assert!(page.len() <= PAGE_SIZE as usize, "a page longer than a page");
                memory.write(base.wrapping_add(at), &page);
            }
        }
    }
    let _ = apply_fixups(module, &bases, TLS_START, &memory);
    let deps = image::modules_to_load(&module.imported_modules, |m| BUILTIN.contains(&m));
    for (k, d) in deps.iter().enumerate() {
        assert!(!BUILTIN.contains(&d.as_str()) && deps[..k].iter().all(|e| e != d), "a module listed twice or built in");
        let _ = image::is_plain_module_name(d);
        let _ = image::module_request(d);
    }
    // Every resource the loader would enter lies inside its object
    // (round eleven K3): a module that passes the check reads none past it.
    if image::check_resources(module).is_ok() {
        for r in &module.resources {
            let o = &module.object_table[usize::from(r.object_num) - 1];
            let room = u64::from(o.size).max(u64::from(o.page_count) * u64::from(PAGE_SIZE));
            assert!(u64::from(r.offset) + u64::from(r.size) <= room, "a resource past its object passed");
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if let Ok(m) = lx::LxFile::parse_we(Cursor::new(data)) { load_lx(data, &m); }
    if let Ok(m) = lx::LxFile::parse(Cursor::new(data)) { load_lx(data, &m); }
});
