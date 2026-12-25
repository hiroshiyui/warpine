// SPDX-License-Identifier: GPL-3.0-or-later
//
// The memory a WE program maps with Vulkan (ADR-0217). The driver's is in
// the graphics process; the program gets memory of its own, its *shadow*,
// and the two are made alike where Vulkan has one side see what the other
// did:
//
// - what the program wrote goes there before a submission, a host's signal
//   (`vkSetEvent`, `vkSignalSemaphore`), `vkFlushMappedMemoryRanges` and
//   `vkUnmapMemory`;
// - what a device may have written comes here after a wait that ended (for
//   a fence, a queue, a device, a semaphore, an event) and with
//   `vkInvalidateMappedMemoryRanges` and `vkMapMemory`.
//
// Where the driver works in memory both processes can map, the program maps
// that itself, past 4 GB, and nothing is copied (`gpu/sharing.rs`). The rest
// is for a driver that cannot, a program without memory past 4 GB, and
// allocations past what is shared.
//
// `known` is what both sides had when they were last alike. What differs
// from it was changed, by the program here or by a device there, and that
// alone is copied, byte by byte: two that write side by side do not undo
// each other's work. Pages the program never touched have no memory yet and
// are passed over.

use std::collections::BTreeMap;
use std::mem::offset_of;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use ash::vk;

use super::constants::{NO_ERROR, OBJ_ANY, PAG_COMMIT, PAG_READ, PAG_WRITE, WE_EXT_AREA};
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::vulkan::{result, NATIVE_ARGS};
use super::we_ext::SharedBlock;
use super::Loader;
use crate::gpu::changes::{self, PAGE};
use crate::gpu::client::GpuLink;
use crate::gpu::layout::{Buffer, Call, Memory as ProgramMemory};
use crate::gpu::memory::parts;
use crate::gpu::proto::MAX_CALL;
use crate::gpu::vulkan;

const PAGE_BYTES: u64 = PAGE as u64;
/// How much of the program's memory is looked at together.
const WINDOW: usize = 256 * PAGE;
/// The bytes of a call that writes changes, beside them.
const WRITE_HEAD: usize = 17;
/// The most bytes of changes one call sends.
const FULL: usize = MAX_CALL / 4;
/// The most ranges one flush names.
const MAX_RANGES: u32 = 65_536;

/// Where a shadow is.
enum Block {
    /// The reservation area, at this offset.
    Area(u64),
    /// The pool, or below 4 GB: `DosFreeMem`'s address.
    Pool(u32),
    /// No shadow at all: the memory itself.
    Shared(SharedBlock),
}

/// Memory while it is mapped.
pub(super) struct Shadow {
    block: Block,
    /// The program's address of offset `from` of the memory, a page's
    /// beginning.
    pub(super) at: u64,
    from: u64,
    /// What is mapped of the memory.
    range: Range<u64>,
}

/// An allocation the program mapped once.
pub(super) struct Mapped {
    device: u64,
    size: u64,
    coherent: bool,
    /// It comes along when it is asked for.
    is_shared: bool,
    shadow: Option<Shadow>,
    /// What both sides had last, by page; one that is not here is zeros.
    known: BTreeMap<u64, Box<[u8; PAGE]>>,
    /// Nothing was bound here that a device may write, when this many
    /// bindings had been made.
    unwritten_at: Option<u64>,
}

fn u64_at(b: &[u8], at: usize) -> u64 { b.get(at..at + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes) }

/// The end of `size` bytes at `offset` of a memory of `whole` bytes.
fn end_of(offset: u64, size: u64, whole: u64) -> Option<u64> {
    let end = if size == vk::WHOLE_SIZE { whole } else { offset.checked_add(size)? };
    (offset < end && end <= whole).then_some(end)
}

impl Mapped {
    /// Whether the program has the memory itself.
    fn is_itself(&self) -> bool { self.shadow.as_ref().is_some_and(|s| matches!(s.block, Block::Shared(_))) }

    /// Take `new`, page `page`'s bytes as they are here: what changed goes
    /// into `out`.
    fn learn(&mut self, page: u64, new: &[u8; PAGE], out: &mut Vec<u8>) {
        const ZEROS: &[u8; PAGE] = &[0; PAGE];
        let old = self.known.get(&page).map_or(ZEROS, |p| p);
        if changes::add(page * PAGE_BYTES, old, new, out) { self.known.insert(page, Box::new(*new)); }
    }

    /// Take `bytes` at `offset` as they are there: the runs that changed.
    fn hear<'a>(&mut self, offset: u64, bytes: &'a [u8]) -> Vec<(u64, &'a [u8])> {
        let mut changed = Vec::new();
        let mut done = 0;
        while done < bytes.len() {
            let at = offset + done as u64;
            let (page, within) = (at / PAGE_BYTES, (at % PAGE_BYTES) as usize);
            let new = &bytes[done..(done + PAGE - within).min(bytes.len())];
            done += new.len();
            let known = self.known.get(&page);
            if known.map_or_else(|| new.iter().all(|&b| b == 0), |k| k[within..within + new.len()] == *new) { continue; }
            let known = &mut self.known.entry(page).or_insert_with(|| Box::new([0; PAGE]))[within..within + new.len()];
            for run in changes::runs(known, new) {
                known[run.clone()].copy_from_slice(&new[run.clone()]);
                changed.push((at + run.start as u64, &new[run]));
            }
        }
        changed
    }
}

impl Loader {
    /// The calls on memory; `None` for any other.
    pub(super) fn vulkan_memory_call(&self, call: &Call, args: &[u64; NATIVE_ARGS], memory: &dyn ProgramMemory) -> Option<u64> {
        let pass = || self.vulkan_pass(call, args, memory);
        Some(match call.name {
            "vkMapMemory" => self.vulkan_map(args, memory).unwrap_or_else(|e| result(e.as_raw())),
            "vkUnmapMemory" => { self.vulkan_unmap(args[1]); 0 }
            "vkFreeMemory" => {
                self.vulkan_forget_memory(|h, _| h == args[1]);
                pass()
            }
            "vkDestroyDevice" => {
                self.vulkan_forget_memory(|_, m| m.device == args[0]);
                self.vulkan_forget_device(args[0]);
                pass()
            }
            "vkFlushMappedMemoryRanges" => {
                let Some(ranges) = mapped_ranges(args[1] as u32, args[2], memory) else { return Some(no_memory()) };
                let is_done = self.vulkan_are_coherent(&ranges);
                for (handle, offset, size) in ranges { self.vulkan_push(handle, offset, size); }
                if is_done { 0 } else { pass() }
            }
            "vkInvalidateMappedMemoryRanges" => {
                let Some(ranges) = mapped_ranges(args[1] as u32, args[2], memory) else { return Some(no_memory()) };
                let r = if self.vulkan_are_coherent(&ranges) { 0 } else { pass() };
                if r as i64 >= 0 { for (handle, offset, size) in ranges { self.vulkan_fetch(handle, offset, size); } }
                r
            }
            "vkQueueSubmit" | "vkQueueSubmit2" | "vkSetEvent" | "vkSignalSemaphore" => {
                for handle in self.vulkan_coherent() { self.vulkan_push(handle, 0, vk::WHOLE_SIZE); }
                pass()
            }
            "vkBindBufferMemory" | "vkBindImageMemory" | "vkBindBufferMemory2" | "vkBindImageMemory2" => {
                let r = pass();
                self.shared.vulkan.lock_or_recover().bindings += 1;
                r
            }
            _ => return None,
        })
    }

    /// After a wait that ended: what the device wrote, in memory that needs
    /// no invalidation, and into windows.
    pub(super) fn vulkan_after_a_wait(&self) {
        self.vulkan_show_late();
        for handle in self.vulkan_coherent() { self.vulkan_fetch(handle, 0, vk::WHOLE_SIZE); }
    }

    /// The memory that is mapped and coherent.
    fn vulkan_coherent(&self) -> Vec<u64> {
        let all: Vec<_> = self.shared.vulkan.lock_or_recover().memories.iter().map(|(h, m)| (*h, m.clone())).collect();
        all.into_iter().filter(|(_, m)| { let m = m.lock_or_recover(); m.coherent && m.shadow.is_some() && !m.is_itself() }).map(|(h, _)| h).collect()
    }

    /// Whether all of these are mapped and coherent: the driver has nothing
    /// to do for them, and does not know shared memory to be mapped.
    fn vulkan_are_coherent(&self, ranges: &[(u64, u64, u64)]) -> bool {
        ranges.iter().all(|r| self.vulkan_memory(r.0).is_some_and(|m| { let m = m.lock_or_recover(); m.coherent && m.shadow.is_some() }))
    }

    fn vulkan_memory(&self, handle: u64) -> Option<Arc<Mutex<Mapped>>> { self.shared.vulkan.lock_or_recover().memories.get(&handle).cloned() }

    /// `vkMapMemory(device, memory, offset, size, flags, ppData)`.
    fn vulkan_map(&self, args: &[u64; NATIVE_ARGS], program: &dyn ProgramMemory) -> Result<u64, vk::Result> {
        let &[device, handle, offset, size, _, to, ..] = args;
        let failed = vk::Result::ERROR_MEMORY_MAP_FAILED;
        let known = self.vulkan_memory(handle);
        let mut file = None;
        let mapped = match known.filter(|m| !m.lock_or_recover().is_shared) {
            Some(m) => m,
            None => {
                let answer = Buffer::new(16);
                let r = self.vulkan_made(&vulkan::MAP_MEMORY, &[handle, Buffer::BASE], &answer, |_, _, fd| { file = fd; true });
                if (r as i64) < 0 { return Err(vk::Result::from_raw(r as i32)); }
                let said = answer.read(Buffer::BASE, 16).unwrap_or_default();
                let m = Mapped { device, size: u64_at(&said, 0), coherent: u64_at(&said, 8) != 0, is_shared: file.is_some(), shadow: None, known: BTreeMap::new(), unwritten_at: None };
                self.shared.vulkan.lock_or_recover().memories.entry(handle).or_insert_with(|| Arc::new(Mutex::new(m))).clone()
            }
        };
        {
            let mut m = mapped.lock_or_recover();
            // (Mapping it twice is the program's error.)
            let end = end_of(offset, size, m.size).filter(|_| m.shadow.is_none()).ok_or(failed)?;
            let from = offset / PAGE_BYTES * PAGE_BYTES;
            let itself = file.and_then(|f| self.ext_alloc_shared(end - from, &f, from));
            let itself = itself.map(|b| Shadow { block: Block::Shared(b), at: WE_EXT_AREA + b.off, from, range: offset..end });
            let is_itself = itself.is_some();
            let shadow = itself.or_else(|| self.vulkan_shadow(from, offset..end)).ok_or(failed)?;
            // (What the program had written to the memory itself, `known`
            // does not have: it is brought below, as a device's.)
            if m.is_shared { m.unwritten_at = None; }
            for (page, bytes) in m.known.range(from / PAGE_BYTES..end.div_ceil(PAGE_BYTES)).filter(|_| !is_itself) {
                let _ = self.write_bytes_at(GuestPtr::wide(shadow.at + (page * PAGE_BYTES - from)), &bytes[..]);
            }
            let at = shadow.at + (offset - from);
            m.shadow = Some(shadow);
            if !program.write(to, &at.to_le_bytes()) {
                if let Some(s) = m.shadow.take() { self.vulkan_free_shadow(&s); }
                return Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY);
            }
        }
        self.vulkan_fetch(handle, 0, vk::WHOLE_SIZE);
        Ok(result(0))
    }

    /// Memory of the program's for `range`, from `from` on: past 4 GB if it
    /// can be, where pages without memory yet are told apart.
    pub(super) fn vulkan_shadow(&self, from: u64, range: Range<u64>) -> Option<Shadow> {
        // Whole pages, so that `known`'s go in whole.
        let bytes = (range.end - from).checked_next_multiple_of(PAGE_BYTES)?;
        let flags = PAG_COMMIT | PAG_READ | PAG_WRITE;
        let mut at = 0;
        let mut found = |a: u64| { at = a; true };
        if self.ext_alloc_mem(bytes, flags, &mut found) == NO_ERROR {
            return Some(Shadow { block: Block::Area(self.ext_offset(at)?), at, from, range });
        }
        let mut low = 0;
        let rc = self.alloc_mem_with(u32::try_from(bytes).ok()?, flags | OBJ_ANY, |a| { low = a; true });
        (rc == NO_ERROR).then(|| Shadow { block: Block::Pool(low), at: self.we_raise(low), from, range })
    }

    pub(super) fn vulkan_free_shadow(&self, s: &Shadow) {
        let rc = match s.block { Block::Shared(b) => self.ext_free_shared(b), Block::Area(off) => self.ext_free_mem(off), Block::Pool(low) => self.dos_free_mem(low) };
        // (A program may have freed it itself.)
        if rc != NO_ERROR { log::debug!("[gpu] mapped memory at {:#x} is not freed: {rc}", s.at); }
    }

    fn vulkan_unmap(&self, handle: u64) {
        self.vulkan_push(handle, 0, vk::WHOLE_SIZE);
        let shadow = self.vulkan_memory(handle).and_then(|m| m.lock_or_recover().shadow.take());
        if let Some(s) = shadow { self.vulkan_free_shadow(&s); }
    }

    /// The allocations that end, with their shadows.
    fn vulkan_forget_memory(&self, ends: impl Fn(u64, &Mapped) -> bool) {
        let all: Vec<_> = self.shared.vulkan.lock_or_recover().memories.iter().map(|(h, m)| (*h, m.clone())).collect();
        for (handle, m) in all {
            let mut m = m.lock_or_recover();
            if !ends(handle, &m) { continue; }
            if let Some(s) = m.shadow.take() { self.vulkan_free_shadow(&s); }
            self.shared.vulkan.lock_or_recover().memories.remove(&handle);
        }
    }

    /// Send what the program changed in `size` bytes at `offset` of a
    /// mapped memory (its pages, whole).
    fn vulkan_push(&self, handle: u64, offset: u64, size: u64) {
        let Some(m) = self.vulkan_memory(handle) else { return };
        let mut m = m.lock_or_recover();
        if m.is_itself() { return; }
        let Some(link) = self.vulkan_link_of(&vulkan::WRITE_MEMORY, handle) else { return };
        let Some((at, from, range)) = m.shadow.as_ref().map(|s| (s.at, s.from, s.range.clone())) else { return };
        let end = if size == vk::WHOLE_SIZE { range.end } else { offset.saturating_add(size).min(range.end) };
        let mut window = offset.max(from) / PAGE_BYTES * PAGE_BYTES;
        let mut data = head(handle);
        while window < end {
            let n = ((end - window).div_ceil(PAGE_BYTES) * PAGE_BYTES).min(WINDOW as u64) as usize;
            for (off, bytes) in self.vulkan_touched(at + (window - from), n) {
                for (i, page) in bytes.as_chunks::<PAGE>().0.iter().enumerate() {
                    let page_at = window + off + (i * PAGE) as u64;
                    let mut page = *page;
                    // What is past the memory's end is nobody's.
                    if let Some(rest) = page.get_mut(usize::try_from(m.size - page_at).unwrap_or(PAGE)..) { rest.fill(0); }
                    m.learn(page_at / PAGE_BYTES, &page, &mut data);
                    if data.len() + changes::MOST > FULL { send(&link, &mut data); }
                }
            }
            window += n as u64;
        }
        send(&link, &mut data);
    }

    /// `n` bytes of the program's at `at`, whole pages, without those that
    /// have no memory yet: each part's offset and bytes. A part the
    /// program took back itself is none.
    fn vulkan_touched(&self, at: u64, n: usize) -> Vec<(u64, Vec<u8>)> {
        match self.ext_offset(at) {
            Some(off) => self.ext_touched(off, n).unwrap_or_default(),
            None => self.read_bytes_at(GuestPtr::wide(at), n).map(|b| vec![(0, b)]).unwrap_or_default(),
        }
    }

    /// Bring what a device wrote in `size` bytes at `offset` of a mapped
    /// memory.
    fn vulkan_fetch(&self, handle: u64, offset: u64, size: u64) {
        let Some(m) = self.vulkan_memory(handle) else { return };
        let mut m = m.lock_or_recover();
        let bindings = self.shared.vulkan.lock_or_recover().bindings;
        if m.is_itself() || m.unwritten_at == Some(bindings) { return; }
        let Some((at, base, range)) = m.shadow.as_ref().map(|s| (s.at, s.from, s.range.clone())) else { return };
        let end = if size == vk::WHOLE_SIZE { range.end } else { offset.saturating_add(size).min(range.end) };
        let (start, mut next) = (offset.max(range.start), offset.max(range.start));
        let mut nothing = true;
        let Some(link) = self.vulkan_link_of(&vulkan::READ_MEMORY, handle) else { return };
        while next < end {
            let asked: Vec<u8> = [handle, next, end].iter().flat_map(|v| v.to_le_bytes()).collect();
            let Some(reply) = link.call_for_reply(vulkan::READ_MEMORY.ordinal, &asked) else { return };
            let Some((goes_on, parts)) = parts(&reply.outputs) else { return };
            for (offset, bytes) in parts {
                nothing = false;
                if offset < start || offset.checked_add(bytes.len() as u64).is_none_or(|e| e > end) { return; }
                for (to, run) in m.hear(offset, bytes) {
                    if self.write_bytes_at(GuestPtr::wide(at + (to - base)), run).is_none() { log::debug!("[gpu] mapped memory the program took back"); }
                }
            }
            if goes_on <= next { return; }
            next = goes_on;
        }
        if nothing && start == 0 && end == m.size { m.unwritten_at = Some(bindings); }
    }
}

fn no_memory() -> u64 { result(vk::Result::ERROR_OUT_OF_HOST_MEMORY.as_raw()) }

/// The `VkMappedMemoryRange`s at `at`: memory, offset and size.
fn mapped_ranges(n: u32, at: u64, memory: &dyn ProgramMemory) -> Option<Vec<(u64, u64, u64)>> {
    use vk::MappedMemoryRange as R;
    if n > MAX_RANGES { return None; }
    let bytes = memory.read(at, n as usize * size_of::<R>())?;
    Some(bytes.chunks(size_of::<R>()).map(|r| (u64_at(r, offset_of!(R, memory)), u64_at(r, offset_of!(R, offset)), u64_at(r, offset_of!(R, size)))).collect())
}

/// The arguments of [`vulkan::WRITE_MEMORY`] before the changes, as
/// `layout::gather` has them; [`send`] fills in how long those are.
fn head(handle: u64) -> Vec<u8> {
    let mut data = handle.to_le_bytes().to_vec();
    data.resize(WRITE_HEAD, 0);
    data[WRITE_HEAD - 1] = 1;
    data
}

/// Send `data`, a [`head`] and changes, before the next call; they are
/// gone from it then.
fn send(link: &GpuLink, data: &mut Vec<u8>) {
    if !measured(data) { return; }
    link.queue(vulkan::WRITE_MEMORY.ordinal, data);
    data.truncate(WRITE_HEAD);
}

/// Fill in the length; false for no changes.
fn measured(data: &mut [u8]) -> bool {
    let n = data.len() - WRITE_HEAD;
    data[8..16].copy_from_slice(&(n as u64).to_le_bytes());
    n > 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapped(size: u64) -> Mapped {
        Mapped { device: 1, size, coherent: true, is_shared: false, shadow: None, known: BTreeMap::new(), unwritten_at: None }
    }

    /// Each side hears of what the other changed, once, and of nothing it
    /// changed itself.
    #[test]
    fn what_changed_is_told_once() {
        let mut m = mapped(3 * PAGE_BYTES);
        let mut out = Vec::new();
        m.learn(1, &[0; PAGE], &mut out);
        assert!(out.is_empty() && m.known.is_empty(), "zeros are known");
        let mut page = [0; PAGE];
        page[10] = 1;
        m.learn(1, &page, &mut out);
        assert_eq!(changes::read(&out).unwrap(), [(PAGE_BYTES + 10, &[1u8][..])]);
        out.clear();
        m.learn(1, &page, &mut out);
        assert!(out.is_empty());
        // A device wrote around it, over two pages.
        let mut there = vec![0; 2 * PAGE - 8];
        there[2] = 1;
        there[3] = 7;
        there[4] = 7;
        there[PAGE - 8] = 9;
        assert_eq!(m.hear(PAGE_BYTES + 8, &there), [(PAGE_BYTES + 11, &[7, 7][..]), (2 * PAGE_BYTES, &[9])]);
        assert!(m.hear(PAGE_BYTES + 8, &there).is_empty());
        page[11] = 7;
        page[12] = 7;
        m.learn(1, &page, &mut out);
        assert!(out.is_empty(), "what came is not sent back");
        // Back to zero is a change like any.
        page[10] = 0;
        m.learn(1, &page, &mut out);
        assert_eq!(changes::read(&out).unwrap(), [(PAGE_BYTES + 10, &[0u8][..])]);
    }

    #[test]
    fn the_changes_go_as_the_tables_say() {
        let program = Buffer::new(64);
        program.write(Buffer::BASE, b"changes");
        let (data, _) = crate::gpu::layout::gather(&vulkan::WRITE_MEMORY, &[5, 7, Buffer::BASE], &program).unwrap();
        let mut ours = head(5);
        assert!(!measured(&mut ours));
        ours.extend_from_slice(b"changes");
        assert!(measured(&mut ours));
        assert_eq!(ours, data);
    }

    #[test]
    fn a_range_lies_inside_the_memory() {
        assert_eq!(end_of(0, vk::WHOLE_SIZE, 100), Some(100));
        assert_eq!(end_of(99, vk::WHOLE_SIZE, 100), Some(100));
        assert_eq!(end_of(10, 90, 100), Some(100));
        for (offset, size) in [(100, vk::WHOLE_SIZE), (10, 91), (10, 0), (u64::MAX, 2), (200, vk::WHOLE_SIZE)] {
            assert_eq!(end_of(offset, size, 100), None, "{offset} {size}");
        }
    }

    /// The program's memory for a mapping: only pages it touched are looked
    /// at, and what it took back is none; it is given back.
    #[test]
    fn a_shadow_is_the_programs_memory() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(l.enable_we_pool());
        let s = l.vulkan_shadow(PAGE_BYTES, PAGE_BYTES + 100..9 * PAGE_BYTES).expect("memory");
        assert!(matches!(s.block, Block::Area(_)) && s.at.is_multiple_of(PAGE_BYTES));
        assert!(l.vulkan_touched(s.at, 8 * PAGE).is_empty());
        assert!(l.write_bytes_at(GuestPtr::wide(s.at + 5 * PAGE_BYTES + 1), &[3]).is_some());
        let touched = l.vulkan_touched(s.at, 8 * PAGE);
        assert_eq!(touched.iter().map(|(at, b)| (*at, b.len(), b[1])).collect::<Vec<_>>(), [(5 * PAGE_BYTES, PAGE, 3)]);
        l.vulkan_free_shadow(&s);
        assert!(l.vulkan_touched(s.at, 8 * PAGE).is_empty());
        l.vulkan_free_shadow(&s);
        // Without the area, a block of the pool's or below it.
        let l = Loader::new_mock();
        let s = l.vulkan_shadow(0, 0..PAGE_BYTES).expect("memory");
        assert!(matches!(s.block, Block::Pool(_)));
        l.vulkan_free_shadow(&s);
    }
}
