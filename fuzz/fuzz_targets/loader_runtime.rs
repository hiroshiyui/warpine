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
//! Warpine's range, each module's count as loaded minus freed plus its
//! importers, a module gone when no load of the program reaches it any more
//! (its resources and its pending initialisation with it, the last one
//! loaded first), however modules import each other (ADR-0253), only an
//! initialised one terminated, a load that failed known as such (ADR-0219),
//! the pending ones in load order, each once, and never every loading
//! thread waiting for another. Module names come from the input
//! through `lx_image::module_request`, as `DosLoadModule` shapes them.
#![no_main]

use std::collections::{HashMap, HashSet};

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
    /// The program's loads of it.
    loads: u32,
    /// Its objects: (base, size).
    objects: Vec<(u32, u32)>,
    init: Option<u32>,
    state: State,
    /// The handles of the modules it imports.
    imports: Vec<u32>,
    resources: Vec<(u16, u16)>,
}

/// Where a module's initialisation stands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State { Waiting, Running, Ready, Failed }

/// The modules `roots` reach, they included.
fn reached(model: &[Loaded], roots: Vec<u32>) -> HashSet<u32> {
    let (mut seen, mut next) = (HashSet::new(), roots);
    while let Some(h) = next.pop() {
        let Some(m) = model.iter().find(|m| m.handle == h) else { continue };
        if seen.insert(h) { next.extend(&m.imports); }
    }
    seen
}

/// A load of `handle` less in the model: the modules that go, in order.
fn release(model: &mut Vec<Loaded>, handle: u32) -> Vec<Loaded> {
    model.iter_mut().find(|m| m.handle == handle).expect("it is loaded").loads -= 1;
    let stay = reached(model, model.iter().filter(|m| m.loads > 0).map(|m| m.handle).collect());
    let mut gone: Vec<Loaded> = model.extract_if(.., |m| !stay.contains(&m.handle)).collect();
    gone.reverse();
    gone
}

/// Whether `handle` or a module it imports, however far, failed.
fn uses_failed(model: &[Loaded], handle: u32) -> bool {
    let all = reached(model, vec![handle]);
    model.iter().any(|m| m.state == State::Failed && all.contains(&m.handle))
}

/// Free `handle` in both; what goes agrees.
fn free(dlls: &mut DllManager, res: &mut ResourceManager, model: &mut Vec<Loaded>, handle: u32) {
    let gone = dlls.free_load(handle);
    assert_eq!(gone.is_some(), model.iter().any(|m| m.handle == handle && m.loads > 0), "a load of the program's is given back, and no other use");
    let Some(gone) = gone else { return };
    let want = release(model, handle);
    assert_eq!(gone.len(), want.len());
    for (g, m) in gone.iter().zip(&want) {
        assert_eq!((g.handle, &g.object_bases), (m.handle, &m.objects.iter().map(|o| o.0).collect::<Vec<_>>()));
        assert_eq!(g.terminate, m.init.filter(|_| m.state == State::Ready), "only an initialised module is terminated");
        assert!(dlls.find_by_handle(m.handle).is_none() && dlls.module_path(m.handle).is_none());
        res.remove_module(m.handle);
        for &(t, n) in &m.resources { assert!(res.find(m.handle, t, n).is_none()); }
    }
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

/// A module a load brings.
struct New { name: String, handle: u32, asked: bool, imports: Vec<u32>, importers: u32 }

/// Register `new`, its objects and resources from the input, in both.
fn load_one(input: &mut Input, dlls: &mut DllManager, res: &mut ResourceManager, model: &mut Vec<Loaded>, next_tile: &mut u32, new: New) {
    let New { name, handle, asked, imports, importers } = new;
    let objects: Vec<(u32, u32)> = (0..1 + input.byte() % 3).map(|_| {
        let base = *next_tile;
        *next_tile = next_tile.wrapping_add(TILE).max(FIRST_TILE);
        (base, 1 + (input.word() % TILE))
    }).collect();
    let init = (input.byte() % 2 == 1).then(|| objects[0].0 + input.word() % objects[0].1);
    dlls.register(LoadedDll {
        name: name.clone(), handle, object_bases: objects.iter().map(|o| o.0).collect(),
        object_sizes: objects.iter().map(|o| o.1).collect(),
        exports_by_ordinal: HashMap::new(), exports_by_name: HashMap::new(),
        ref_count: u32::from(asked) + importers, initterm_addr: init, is_builtin: false, imports: imports.clone(),
    });
    dlls.set_module_path(handle, format!("C:\\{name}"));
    if asked { dlls.count_load(handle); }
    if let Some(entry) = init { dlls.add_pending_init(handle, entry); }
    let resources: Vec<(u16, u16)> = (0..input.byte() % 4)
        .map(|_| (u16::from(input.byte()), u16::from(input.byte()))).collect();
    for &(t, n) in &resources { res.add(handle, t, n, objects[0].0, 1); }
    let state = if init.is_some() { State::Waiting } else { State::Ready };
    model.push(Loaded { name, handle, loads: u32::from(asked), objects, init, state, imports, resources });
}

fuzz_target!(|data: &[u8]| {
    let mut input = Input { data, at: 0 };
    let mut dlls = DllManager::new();
    let mut res = ResourceManager::new();
    dlls.exe_objects = vec![(EXE_BASE, EXE_SIZE)];
    let mut model: Vec<Loaded> = Vec::new();
    // The loads whose init calls run: their module and the ones to init.
    let mut running: Vec<(u32, u32, Vec<u32>)> = Vec::new();
    // The threads that wait, for which module.
    let mut waiting: std::collections::BTreeMap<u32, u32> = Default::default();
    let mut next_tile = FIRST_TILE;
    for _ in 0..MAX_STEPS {
        if input.done() { break; }
        match input.byte() % 8 {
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
                    dlls.count_load(m.handle);
                    m.loads += 1;
                    continue;
                }
                // The one asked for, the last, and what comes with it: each
                // imported by the next, and by others in any direction.
                let handles: Vec<u32> = (0..1 + input.byte() % 4).map(|_| dlls.alloc_handle()).collect();
                if model.len() + handles.len() > MAX_LOADED { continue; }
                let all: Vec<u32> = model.iter().map(|m| m.handle).chain(handles.iter().copied()).collect();
                let imported: Vec<Vec<u32>> = (0..handles.len()).map(|k| {
                    let mut imports: Vec<u32> = k.checked_sub(1).map(|k| handles[k]).into_iter().collect();
                    for _ in 0..input.byte() % 4 {
                        let h = all[usize::from(input.byte()) % all.len()];
                        if !imports.contains(&h) { imports.push(h); }
                    }
                    imports
                }).collect();
                for (k, imports) in imported.iter().enumerate() {
                    let (handle, asked) = (handles[k], k + 1 == handles.len());
                    let name = if asked { module.clone() } else { format!("{module}.{handle:X}") };
                    for &h in imports { if !handles.contains(&h) { assert!(dlls.increment_refcount(h)); } }
                    let importers = imported.iter().filter(|i| i.contains(&handle)).count() as u32;
                    load_one(&mut input, &mut dlls, &mut res, &mut model, &mut next_tile,
                             New { name, handle, asked, imports: imports.clone(), importers });
                }
            }
            // Free a module (one loaded, or a handle the input names).
            1 => {
                let pick = input.byte();
                let handle = if !model.is_empty() && pick < 0xF0 { model[usize::from(pick) % model.len()].handle } else { input.word() };
                free(&mut dlls, &mut res, &mut model, handle);
            }
            // The waiting initialisations begin, for a load.
            2 => {
                let root = if model.is_empty() { EXE_MODULE_KEY } else { model[usize::from(input.byte()) % model.len()].handle };
                let tid = u32::from(input.byte() % 4);
                if waiting.contains_key(&tid) || running.iter().any(|(_, r, _)| *r == root) { continue; }
                let want: Vec<(u32, u32)> = model.iter().filter(|m| m.state == State::Waiting)
                    .map(|m| (m.handle, m.init.expect("it has one"))).collect();
                assert_eq!(dlls.begin_inits(tid, root), want, "in load order");
                for m in model.iter_mut().filter(|m| m.state == State::Waiting) { m.state = State::Running; }
                if !want.is_empty() { running.push((tid, root, want.into_iter().map(|(h, _)| h).collect())); }
            }
            // A thread loads one, and waits if it must.
            7 => {
                let tid = u32::from(input.byte() % 4);
                if model.is_empty() { continue; }
                let root = model[usize::from(input.byte()) % model.len()].handle;
                let wait = dlls.must_wait(tid, root);
                assert!(!wait || running.iter().any(|(t, _, _)| *t != tid), "it waits for another thread");
                dlls.set_waiting(tid, wait.then_some(root));
                if wait { waiting.insert(tid, root); } else { waiting.remove(&tid); }
                // A load with no call to make ends no other's.
                assert_eq!(dlls.finish_inits(root, 0, 0), !uses_failed(&model, root));
                assert_eq!(dlls.must_wait(tid, root), wait);
            }
            // They end, the first ones having succeeded.
            6 => {
                if running.is_empty() { continue; }
                let (_, root, inits) = running.remove(usize::from(input.byte()) % running.len());
                let ready = usize::from(input.byte()) % (inits.len() + 1);
                for (i, h) in inits.iter().enumerate() {
                    if let Some(m) = model.iter_mut().find(|m| m.handle == *h) {
                        m.state = if i < ready { State::Ready } else { State::Failed };
                    }
                }
                let want = if root == EXE_MODULE_KEY { ready == inits.len() }
                    else { model.iter().any(|m| m.handle == root) && !uses_failed(&model, root) };
                assert_eq!(dlls.finish_inits(root, inits.len(), ready), want, "whether the load succeeded");
            }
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
                // One that failed, still held, is not found.
                let want = model.iter().find(|m| m.name == module && !uses_failed(&model, m.handle));
                assert_eq!(found, want.map(|m| m.handle));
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
            let importers = model.iter().filter(|i| i.imports.contains(&m.handle)).count() as u32;
            assert_eq!((d.ref_count, d.name.as_str()), (m.loads + importers, m.name.as_str()));
            assert!(dlls.module_path(m.handle).is_some());
        }
        assert_eq!(dlls.has_pending_init(), model.iter().any(|m| m.state == State::Waiting));
        assert!(running.is_empty() || running.iter().any(|(t, _, _)| waiting.get(t).is_none_or(|&r| !dlls.must_wait(*t, r))),
            "one of the initializing threads goes on");
        for m in &model { assert_eq!(dlls.uses_failed(m.handle), uses_failed(&model, m.handle)); }
    }
    // What is left is freed in any order the model holds.
    while let Some(m) = model.iter().find(|m| m.loads > 0) {
        let handle = m.handle;
        free(&mut dlls, &mut res, &mut model, handle);
    }
    assert!(model.is_empty(), "a circle keeps itself");
    assert!(dlls.take_pending_init().is_empty(), "no init left for a freed module");
});
