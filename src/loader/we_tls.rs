// SPDX-License-Identifier: GPL-3.0-or-later
//
// Thread-local storage of WE programs (ADR-0248 addendum 2027-01-01): the
// memory each thread of a version 2 process has at FS, and the place each
// module's thread-local block has in it.
//
// From low to high a thread's area is
//
//   room for DLLs' blocks | the program's block | FS: the fixed words
//
// FS starts a page. A module's block starts at the same distance from FS in
// every thread, since that is all the compilers ask for: a DLL's distance is
// fixed up in its code when it is loaded, and its block is filled in every
// thread there is before the load returns. Warpine reads nothing back from
// these areas: the program can write them.
//
// The sizes and the fixed words are Warpine's own (unverified).

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::we_thread::WE_TIB_OFFSET;
use crate::lx::LxFile;
use crate::lx::we::{WE_VERSION, WE_VERSION_TIB_AT_FS};

/// The least address space below FS, which with FS's page makes 64 KB.
const LEAST_BELOW_FS: u32 = 0x1_0000 - PAGE_SIZE;
/// The least of it that is left for DLLs, whatever the program's block takes.
const DLL_ROOM: u32 = 0x8000;
/// The fixed words at FS: its own address (the psABI), the thread's TIB, and
/// the stack protector's value where GCC and clang look for it. The others
/// below 0x40 are reserved, 0.
const FS_SELF: u32 = 0x00;
const FS_TIB: u32 = 0x08;
const FS_STACK_GUARD: u32 = 0x28;

/// The first contents of a module's block: the object at `from` (in guest
/// memory, read-only), of which `stored` bytes came from the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Contents { from: u32, stored: u32 }

/// A module's block: from `below` bytes below FS, `size` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Block {
    below: u32,
    size: u32,
    /// `None` until the module's objects are in place.
    contents: Option<Contents>,
}

/// A process's thread-local storage.
#[derive(Debug, Default)]
pub struct ThreadLocals {
    /// The version of the WE extension the process runs by; 0 before its
    /// program is loaded, and for a 32-bit one.
    version: u16,
    /// The bytes below FS in each thread's area.
    below_fs: u32,
    /// The stack protector's value.
    stack_guard: u64,
    blocks: Vec<Block>,
    /// Each thread's TIB and FS.
    threads: Vec<(u32, u32)>,
}

/// A module's thread-local block as its file describes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TlsNeed {
    /// The object with its first contents, from 0.
    pub object: usize,
    size: u32,
    align: u32,
    stored: u32,
}

/// What `lx` needs, if it has thread-local variables.
pub fn need_of(lx: &LxFile) -> Option<TlsNeed> {
    let ext = lx.we?;
    let object = (ext.tls_object as usize).checked_sub(1)?;
    let o = lx.object_table.get(object)?;
    (o.size != 0).then(|| TlsNeed {
        object, size: o.size, align: 1 << ext.tls_align_log2,
        stored: o.page_count.saturating_mul(PAGE_SIZE).min(o.size),
    })
}

impl ThreadLocals {
    /// The process runs by `version`, its program needing `program`: where
    /// the program's block starts from FS. `None`: too large.
    fn begin(&mut self, version: u16, program: Option<TlsNeed>) -> Option<Option<i32>> {
        *self = ThreadLocals { version, ..Default::default() };
        if version != WE_VERSION { return Some(None); }
        // Random, its lowest byte 0 so that no string can carry it: the
        // standard library's keys come from the host's `getrandom`.
        use std::hash::BuildHasher;
        self.stack_guard = std::collections::hash_map::RandomState::new().hash_one(version) & !0xFF;
        let own = match program {
            Some(need) => need.size.checked_next_multiple_of(need.align)?,
            None => 0,
        };
        self.below_fs = own.checked_next_multiple_of(PAGE_SIZE)?.checked_add(DLL_ROOM)?.max(LEAST_BELOW_FS);
        let Some(need) = program else { return Some(None) };
        // At the distance the linker counted with.
        self.blocks.push(Block { below: own, size: need.size, contents: None });
        Some(Some(-i32::try_from(own).ok()?))
    }

    /// A place for a DLL's block: the highest free one of each thread's room.
    fn reserve(&mut self, need: TlsNeed) -> Option<u32> {
        let mut candidates: Vec<u32> = self.blocks.iter().map(|b| b.below).chain([0]).collect();
        candidates.sort_unstable();
        let free = |below: u32| below <= self.below_fs
            && self.blocks.iter().all(|b| below - need.size >= b.below || below <= b.below - b.size);
        let below = candidates.into_iter()
            .filter_map(|top| top.checked_add(need.size)?.checked_next_multiple_of(need.align))
            .find(|&below| free(below))?;
        self.blocks.push(Block { below, size: need.size, contents: None });
        Some(below)
    }

    /// The bytes of a thread's whole area.
    fn area_bytes(&self) -> u32 { self.below_fs + PAGE_SIZE }
}

impl super::Loader {
    /// The process's program (or what runs as one, an input method engine)
    /// is `lx`: FS means what its version says, for every thread and DLL.
    /// Where its thread-local block starts from FS.
    pub(crate) fn begin_thread_locals(&self, lx: &LxFile) -> Result<Option<i32>, String> {
        let version = lx.we.map_or(0, |ext| ext.version);
        self.shared.thread_locals.lock_or_recover().begin(version, need_of(lx))
            .ok_or_else(|| "the program's thread-local variables are too large".to_string())
    }

    /// As [`Self::begin_thread_locals`] for an engine, whose own block gets
    /// its place as any DLL's does.
    pub(crate) fn begin_library_thread_locals(&self, lx: &LxFile) {
        let version = lx.we.map_or(0, |ext| ext.version);
        self.shared.thread_locals.lock_or_recover().begin(version, None);
    }

    /// Why a DLL of WE `version` cannot be in this process: FS means one
    /// thing in a process.
    pub(crate) fn other_fs_rule(&self, version: u16) -> Option<&'static str> {
        let process = self.shared.thread_locals.lock_or_recover().version;
        // No program yet: nothing to differ from (the tests' loaders).
        if process == 0 || process == version { return None; }
        Some(if version == WE_VERSION_TIB_AT_FS {
            "was built before thread-local storage (WE version 1): build it again with this SDK, as the program was"
        } else {
            "was built for thread-local storage (WE version 2), and the program before it: build the program again"
        })
    }

    /// A place for DLL `lx`'s block, from FS; `Ok(None)` when it has none,
    /// `Err` when each thread's room is used up.
    pub(crate) fn reserve_thread_local(&self, lx: &LxFile) -> Result<Option<i32>, ()> {
        let Some(need) = need_of(lx) else { return Ok(None) };
        let below = self.shared.thread_locals.lock_or_recover().reserve(need).ok_or(())?;
        Ok(Some(-i32::try_from(below).map_err(|_| ())?))
    }

    /// The module whose block starts at `start` from FS is in place, its
    /// objects at `bases`: its block is filled in every thread there is,
    /// and from now on in each new one. `false`: it cannot be.
    pub(crate) fn fill_thread_local(&self, lx: &LxFile, start: i32, bases: &[u32]) -> bool {
        let Some(need) = need_of(lx) else { return true };
        let Some(&from) = bases.get(need.object) else { return false };
        // Held over the writes: a thread made meanwhile gets this block from
        // its own start, and one ending keeps its memory until they are done.
        let mut locals = self.shared.thread_locals.lock_or_recover();
        let contents = Contents { from, stored: need.stored };
        let Some(block) = locals.blocks.iter_mut().find(|b| b.below == start.unsigned_abs()) else { return false };
        block.contents = Some(contents);
        let block = *block;
        locals.threads.iter().all(|&(_, fs)| self.fill_block(fs, block, contents))
    }

    /// The block at `start` is given back: a load that failed after
    /// `reserve_thread_local`.
    pub(crate) fn release_thread_local(&self, start: Option<i32>) {
        let Some(below) = start.map(i32::unsigned_abs) else { return };
        self.shared.thread_locals.lock_or_recover().blocks.retain(|b| b.below != below);
    }

    /// A module's object at `base` goes: with it the module's block, if it
    /// held that block's first contents.
    pub(crate) fn forget_thread_local(&self, base: u32) {
        self.shared.thread_locals.lock_or_recover().blocks.retain(|b| b.contents.is_none_or(|c| c.from != base));
    }

    fn fill_block(&self, fs: u32, block: Block, contents: Contents) -> bool {
        let at = fs - block.below;
        let Some(mut bytes) = self.guest_read_bytes(contents.from, contents.stored as usize) else { return false };
        bytes.resize(block.size as usize, 0);
        self.guest_write_bytes(at, &bytes).is_some()
    }

    /// The FS of a new thread whose 32-bit TIB is at `tib`: its memory there,
    /// with every loaded module's block, in a version 2 process; else the
    /// window that shows its 64-bit TIB. `None`: no memory.
    pub(crate) fn start_thread_locals(&self, tib: u32) -> Option<u64> {
        let (version, bytes) = {
            let locals = self.shared.thread_locals.lock_or_recover();
            (locals.version, locals.area_bytes())
        };
        if version != WE_VERSION {
            return Some(u64::from(FS_WINDOW) + u64::from(tib & 0xFFF) + u64::from(WE_TIB_OFFSET));
        }
        let area = self.alloc_zeroed_kept(bytes)?;
        let fs = area + (bytes - PAGE_SIZE);
        let mut locals = self.shared.thread_locals.lock_or_recover();
        let filled = self.guest_write::<u64>(fs + FS_SELF, u64::from(fs)).is_some()
            && self.guest_write::<u64>(fs + FS_TIB, u64::from(tib + WE_TIB_OFFSET)).is_some()
            && self.guest_write::<u64>(fs + FS_STACK_GUARD, locals.stack_guard).is_some()
            && locals.blocks.iter().all(|&b| b.contents.is_none_or(|c| self.fill_block(fs, b, c)));
        if !filled {
            drop(locals);
            self.shared.mem_mgr.lock_or_recover().free(area);
            return None;
        }
        locals.threads.push((tib, fs));
        Some(u64::from(fs))
    }

    /// The thread whose TIB is at `tib` has ended: its memory at FS goes.
    pub(crate) fn end_thread_locals(&self, tib: u32) {
        let area = {
            let mut locals = self.shared.thread_locals.lock_or_recover();
            let Some(i) = locals.threads.iter().position(|&(t, _)| t == tib) else { return };
            locals.threads.swap_remove(i).1 - locals.below_fs
        };
        self.shared.mem_mgr.lock_or_recover().free(area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lx::header::ObjectTableEntry;
    use crate::lx::we::WeExtension;

    use crate::loader::Loader;

    /// A module with one object: `size` bytes of thread-local variables, at
    /// most a page of them stored.
    fn module(size: u32, align_log2: u8) -> LxFile {
        LxFile {
            header: Default::default(),
            object_table: vec![ObjectTableEntry { size, page_count: 1, page_map_index: 1, ..Default::default() }],
            page_map: vec![], fixup_page_table: vec![], fixup_records_by_page: vec![], resources: vec![], imported_modules: vec![],
            import_procedure_names: vec![], exports: vec![], nonresident_names: vec![], resident_names: vec![],
            we: Some(WeExtension { tls_object: 1, tls_align_log2: align_log2, ..Default::default() }),
        }
    }

    /// First contents in guest memory: `len` bytes of `fill`.
    fn contents(l: &Loader, len: usize, fill: u8) -> u32 {
        let at = l.alloc_zeroed_kept(PAGE_SIZE).expect("memory");
        l.guest_write_bytes(at, &vec![fill; len]).expect("written");
        at
    }

    /// A loaded DLL's distance from FS.
    fn load(l: &Loader, lx: &LxFile, at: u32) -> i32 {
        let start = l.reserve_thread_local(lx).expect("room").expect("it has variables");
        assert!(l.fill_thread_local(lx, start, &[at]));
        start
    }

    /// A thread's memory: FS a real address whose fixed words say where it
    /// and the TIB are, the program's block right below it.
    #[test]
    fn a_thread_has_its_own_copy_of_the_programs_variables() {
        let l = Loader::new_mock();
        let program = module(24, 4);
        assert_eq!(l.begin_thread_locals(&program), Ok(Some(-32)), "24 bytes, rounded up to their alignment");
        assert!(l.fill_thread_local(&program, -32, &[contents(&l, 24, 0xAB)]));
        let [a, b] = [0x3000u32, 0x4000].map(|tib| (tib, l.start_thread_locals(tib).expect("memory") as u32));
        assert_ne!(a.1, b.1, "each thread's own, not a window");
        for (tib, fs) in [a, b] {
            assert_eq!(fs % PAGE_SIZE, 0);
            assert_eq!(l.guest_read::<u64>(fs), Some(u64::from(fs)));
            assert_eq!(l.guest_read::<u64>(fs + 8), Some(u64::from(tib + WE_TIB_OFFSET)));
            assert_eq!(l.guest_read_bytes(fs - 32, 32), Some([vec![0xAB; 24], vec![0; 8]].concat()));
        }
        let guard = |fs: u32| l.guest_read::<u64>(fs + 0x28).expect("read");
        assert_eq!((guard(a.1), guard(a.1) & 0xFF), (guard(b.1), 0), "one value for the process, no string's");
        assert_ne!(guard(a.1), 0);
    }

    /// A DLL loaded while threads run is filled in each of them, and in
    /// those that start later; its zeros are zeros even where another
    /// DLL's variables were.
    #[test]
    fn a_dll_loaded_later_reaches_every_thread() {
        let l = Loader::new_mock();
        assert_eq!(l.begin_thread_locals(&module(8, 3)), Ok(Some(-8)));
        let early = l.start_thread_locals(0x3000).expect("memory") as u32;
        let (first, second) = (module(16, 3), module(0x1008, 6));
        let first_at = contents(&l, 16, 1);
        assert_eq!(load(&l, &first, first_at), -24, "below the program's");
        let second_at = contents(&l, PAGE_SIZE as usize, 2);
        let start = load(&l, &second, second_at);
        assert_eq!(start % 64, 0);
        assert!(start <= -(24 + 0x1008), "below the first's");
        let late = l.start_thread_locals(0x4000).expect("memory") as u32;
        for fs in [early, late] {
            assert_eq!(l.guest_read_bytes(fs - 24, 16), Some(vec![1; 16]));
            let block = l.guest_read_bytes(fs.wrapping_add_signed(start), 0x1008).expect("read");
            assert!(block[..PAGE_SIZE as usize].iter().all(|&b| b == 2) && block[PAGE_SIZE as usize..].iter().all(|&b| b == 0));
        }
        // Freed, its room is the next one's, whose zeros it does not spoil.
        l.forget_thread_local(first_at);
        l.guest_write_bytes(early - 24, &[9; 16]).expect("written");
        let mut zeros = module(16, 3);
        zeros.object_table[0].page_count = 0;
        assert_eq!(load(&l, &zeros, first_at), -24);
        assert_eq!(l.guest_read_bytes(early - 24, 16), Some(vec![0; 16]));
    }

    /// DLLs get at least 32 KB, past a large block of the program's too;
    /// more is refused, and a failed load gives its place back.
    #[test]
    fn the_room_for_dlls_ends() {
        for program in [8, 0x2_0000] {
            let l = Loader::new_mock();
            l.begin_thread_locals(&module(program, 3)).expect("fits");
            assert_eq!(l.reserve_thread_local(&module(0x10_0000, 3)), Err(()));
            let start = l.reserve_thread_local(&module(DLL_ROOM, 3)).expect("32 KB fit");
            l.release_thread_local(start);
            assert_eq!(l.reserve_thread_local(&module(DLL_ROOM, 3)), Ok(start));
            assert_eq!(l.reserve_thread_local(&module(DLL_ROOM, 3)), Err(()));
        }
    }

    /// An ended thread's memory goes back, and no later load writes there.
    #[test]
    fn an_ended_threads_memory_is_given_back() {
        let l = Loader::new_mock();
        l.begin_thread_locals(&module(8, 3)).expect("fits");
        let at = contents(&l, 16, 7);
        let fs = l.start_thread_locals(0x3000).expect("memory") as u32;
        l.end_thread_locals(0x3000);
        l.end_thread_locals(0x3000);
        load(&l, &module(16, 3), at);
        assert_eq!(l.guest_read_bytes(fs - 24, 16), Some(vec![0; 16]));
        assert_eq!(l.start_thread_locals(0x3000), Some(u64::from(fs)), "the same memory again");
    }

    /// A version 1 process keeps the window, and takes no DLL of version 2;
    /// nor the other way round.
    #[test]
    fn a_process_has_one_rule_for_fs() {
        let mut old = module(8, 3);
        old.we = Some(WeExtension { version: WE_VERSION_TIB_AT_FS, ..Default::default() });
        let l = Loader::new_mock();
        assert_eq!(l.begin_thread_locals(&old), Ok(None));
        assert_eq!(l.start_thread_locals(0x3000), Some(u64::from(FS_WINDOW + WE_TIB_OFFSET)));
        assert!(l.other_fs_rule(WE_VERSION).is_some_and(|why| why.contains("build the program again")));
        assert_eq!(l.other_fs_rule(WE_VERSION_TIB_AT_FS), None);
        l.begin_thread_locals(&module(8, 3)).expect("fits");
        assert!(l.other_fs_rule(WE_VERSION_TIB_AT_FS).is_some_and(|why| why.contains("build it again")));
        assert_eq!(l.other_fs_rule(WE_VERSION), None);
    }
}
