// SPDX-License-Identifier: GPL-3.0-or-later
//! What the loader keeps about modules while a program runs (ADR-0112
//! addendum 2026-12-19, round eleven K3): the input is a sequence of
//! operations a program's `DosLoadModule` / `DosFreeModule` calls (and its
//! imports) could make — load a module, load it again, free it, run the
//! pending `_DLL_InitTerm` calls, look up an address, a resource or a
//! module name — applied to `module_table.rs`'s `DllManager` and
//! `ResourceManager` beside a plain model of what should be loaded. After
//! every step the tables agree with the model (the tables, not the
//! search for a module's file, which needs the drives): handles unique and in
//! Warpine's range, each module's count as loaded minus freed, a freed
//! module gone with its resources and its pending initialisation, the
//! pending ones in load order, each once. Module names come from the input
//! through `lx_image::module_request`, as `DosLoadModule` shapes them.
#![no_main]

use std::collections::HashMap;

use libfuzzer_sys::fuzz_target;

#[path = "../../src"]
#[allow(dead_code)]
mod src {
    pub mod lx;
    #[path = "loader/lx_image.rs"]
    pub mod lx_image;
    #[path = "loader/module_table.rs"]
    pub mod module_table;
}
// lx_image.rs names `crate::lx`: the re-export resolves it.
#[allow(unused_imports)]
use src::lx;
use src::lx_image::{module_request, ModuleRequest};
use src::module_table::{DllManager, LoadedDll, ResourceManager, EXE_MODULE_KEY};

/// The first handle `DllManager` gives (its `FIRST_MODULE_HANDLE`).
const FIRST_HANDLE: u32 = 0x1000;
/// The most operations a run makes, and modules loaded at once.
const MAX_STEPS: usize = 512;
const MAX_LOADED: usize = 64;
/// Where the program's own objects lie, and where modules' objects go:
/// each load takes the next 64 KB tile, never one in use.
const EXE_BASE: u32 = 0x0001_0000;
const EXE_SIZE: u32 = 0x8000;
const TILE: u32 = 0x1_0000;
const FIRST_TILE: u32 = 0x0200_0000;

/// A module the model holds.
struct Loaded {
    name: String,
    handle: u32,
    count: u32,
    /// Its objects: (base, size).
    objects: Vec<(u32, u32)>,
    init: Option<u32>,
    resources: Vec<(u16, u16)>,
}

/// The input, read a byte or a word at a time; zeros past its end.
struct Input<'a> { data: &'a [u8], at: usize }

impl Input<'_> {
    fn byte(&mut self) -> u8 {
        let b = self.data.get(self.at).copied().unwrap_or(0);
        self.at += 1;
        b
    }
    fn word(&mut self) -> u32 { u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()]) }
    fn done(&self) -> bool { self.at >= self.data.len() }
    /// A module name: one of a few plain names or paths, or bytes of the
    /// input taken as Latin-1 (any char, controls and separators too).
    fn name(&mut self) -> String {
        const NAMES: &[&str] = &["MYDLL", "mydll.dll", "C:\\APP\\MYDLL.DLL", "OTHER", "C:\\X\\Y\\Z.DLL", "Z", "C:", ".."];
        let k = self.byte();
        if usize::from(k) < NAMES.len() * 16 { return NAMES[usize::from(k) % NAMES.len()].to_string(); }
        // Mostly short; past the 255- and 260-byte limits too, those
        // names one byte repeated.
        let n = self.byte();
        if n >= 0xF0 {
            let c = char::from(self.byte());
            return std::iter::repeat_n(c, 250 + usize::from(n - 0xF0)).collect();
        }
        (0..usize::from(n % 32)).map(|_| char::from(self.byte())).collect()
    }
}

fuzz_target!(|data: &[u8]| {
    let mut input = Input { data, at: 0 };
    let mut dlls = DllManager::new();
    let mut res = ResourceManager::new();
    dlls.exe_objects = vec![(EXE_BASE, EXE_SIZE)];
    let mut model: Vec<Loaded> = Vec::new();
    // The init calls the model expects, in load order.
    let mut pending: Vec<(u32, u32)> = Vec::new();
    let mut next_tile = FIRST_TILE;
    for _ in 0..MAX_STEPS {
        if input.done() { break; }
        match input.byte() % 6 {
            // Load a module by name: again (its count up), or new.
            0 => {
                let name = input.name();
                let Some(request) = module_request(&name) else { continue };
                let module = match request {
                    ModuleRequest::Plain { module, file } => {
                        assert!(file == format!("{module}.DLL") && !module.is_empty() && module == module.to_ascii_uppercase());
                        module
                    }
                    ModuleRequest::Path { module } => {
                        assert!(!module.is_empty() && !module.contains(['\\', '/', ':', '.']));
                        module
                    }
                };
                if let Some(m) = model.iter_mut().find(|m| m.name == module) {
                    assert!(dlls.increment_refcount(m.handle));
                    m.count = m.count.saturating_add(1);
                    continue;
                }
                if model.len() >= MAX_LOADED { continue; }
                let handle = dlls.alloc_handle();
                let objects: Vec<(u32, u32)> = (0..1 + input.byte() % 3).map(|_| {
                    let base = next_tile;
                    next_tile = next_tile.wrapping_add(TILE).max(FIRST_TILE);
                    (base, 1 + (input.word() % TILE))
                }).collect();
                let init = (input.byte() % 2 == 1).then(|| objects[0].0 + input.word() % objects[0].1);
                dlls.register(LoadedDll {
                    name: module.clone(), handle, object_bases: objects.iter().map(|o| o.0).collect(),
                    object_sizes: objects.iter().map(|o| o.1).collect(), object_flags: Vec::new(),
                    exports_by_ordinal: HashMap::new(), exports_by_name: HashMap::new(),
                    ref_count: 1, initterm_addr: init, is_builtin: false,
                });
                dlls.set_module_path(handle, name.clone());
                if let Some(entry) = init { dlls.add_pending_init(handle, entry); pending.push((handle, entry)); }
                let resources: Vec<(u16, u16)> = (0..input.byte() % 4)
                    .map(|_| (u16::from(input.byte()), u16::from(input.byte()))).collect();
                for &(t, n) in &resources { res.add(handle, t, n, objects[0].0, 1); }
                model.push(Loaded { name: module, handle, count: 1, objects, init, resources });
            }
            // Free a module (one loaded, or a handle the input names).
            1 => {
                let pick = input.byte();
                let handle = if !model.is_empty() && pick < 0xF0 { model[usize::from(pick) % model.len()].handle } else { input.word() };
                let freed = dlls.decrement_refcount(handle);
                match model.iter().position(|m| m.handle == handle) {
                    None => assert!(freed.is_none(), "a handle of no module freed one"),
                    Some(i) if model[i].count > 1 => { assert!(freed.is_none()); model[i].count -= 1; }
                    Some(i) => {
                        let m = model.remove(i);
                        let (bases, init) = freed.expect("the last free unloads");
                        assert_eq!(bases, m.objects.iter().map(|o| o.0).collect::<Vec<_>>());
                        assert_eq!(init, m.init);
                        res.remove_module(handle);
                        pending.retain(|&(h, _)| h != handle);
                    }
                }
            }
            // Run the pending initialisations.
            2 => assert_eq!(dlls.take_pending_init(), std::mem::take(&mut pending), "pending inits in load order"),
            // Which module an address lies in.
            3 => {
                let at = if !model.is_empty() && input.byte() < 0xC0 {
                    let m = &model[usize::from(input.byte()) % model.len()];
                    let (b, s) = m.objects[usize::from(input.byte()) % m.objects.len()];
                    b + input.word() % s
                } else { input.word() };
                let want = model.iter().find(|m| m.objects.iter().any(|&(b, s)| at >= b && at - b < s)).map(|m| m.handle)
                    .or_else(|| (at >= EXE_BASE && at - EXE_BASE < EXE_SIZE).then_some(EXE_MODULE_KEY));
                assert_eq!(dlls.module_key_at(at), want);
            }
            // A resource, of a loaded module or another handle.
            4 => {
                let (handle, t, n) = (input.word(), u16::from(input.byte()), u16::from(input.byte()));
                let want = model.iter().find(|m| m.handle == handle && m.resources.contains(&(t, n)));
                assert_eq!(res.find(handle, t, n).is_some(), want.is_some());
            }
            // A module by the name a load gives it (`find_module_file`
            // names a plain one and a path alike by `module_request`'s
            // module), in any case.
            _ => {
                let name = input.name();
                let Some(ModuleRequest::Plain { module, .. } | ModuleRequest::Path { module }) = module_request(&name) else { continue };
                let found = dlls.find_by_name(&module.to_ascii_lowercase()).map(|d| d.handle);
                assert_eq!(found, model.iter().find(|m| m.name == module).map(|m| m.handle));
            }
        }
        // The tables agree with the model.
        let mut handles: Vec<u32> = model.iter().map(|m| m.handle).collect();
        handles.sort_unstable();
        handles.dedup();
        assert_eq!(handles.len(), model.len(), "a handle given twice");
        for m in &model {
            assert!(m.handle >= FIRST_HANDLE);
            let d = dlls.find_by_handle(m.handle).expect("a loaded module is found");
            assert_eq!((d.ref_count, d.name.as_str()), (m.count, m.name.as_str()));
            assert!(dlls.module_path(m.handle).is_some());
        }
        assert_eq!(dlls.has_pending_init(), !pending.is_empty());
    }
    // What is left is freed in any order the model holds.
    for m in model.drain(..) {
        for _ in 1..m.count { assert!(dlls.decrement_refcount(m.handle).is_none()); }
        assert!(dlls.decrement_refcount(m.handle).is_some());
        assert!(dlls.find_by_handle(m.handle).is_none() && dlls.module_path(m.handle).is_none());
        res.remove_module(m.handle);
        for &(t, n) in &m.resources { assert!(res.find(m.handle, t, n).is_none()); }
    }
    assert!(dlls.take_pending_init().is_empty(), "no init left for a freed module");
});
