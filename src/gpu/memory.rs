// SPDX-License-Identifier: GPL-3.0-or-later

//! The driver's memory a program maps (ADR-0217). The program has memory of
//! its own for it; what it writes there comes here at the calls that make it
//! visible to the device, and what the device may have written goes back
//! after those that wait for it.
//!
//! Where the memory is shared (`sharing.rs`) none of that is needed: the
//! program maps it itself.
//!
//! What a host can see of it is mapped here from its allocation to its end,
//! and zeroed first: both sides begin by knowing the same, and no program
//! finds what another left.

use std::ops::Range;
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr::NonNull;

use ash::vk;

use super::changes;
use crate::desktop::pixmap::sealed_memory;

/// Whole pages of a sealed memfd, mapped here.
pub struct Pages {
    at: NonNull<u8>,
    bytes: usize,
    fd: OwnedFd,
}

impl Pages {
    pub fn new(bytes: usize) -> Option<Pages> {
        let fd = sealed_memory(bytes).ok()?;
        // SAFETY: a new shared mapping of a file that is `bytes` long and
        // sealed so; the kernel picks its address.
        let raw = unsafe { libc::mmap(std::ptr::null_mut(), bytes, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        if raw == libc::MAP_FAILED { return None; }
        Some(Pages { at: NonNull::new(raw.cast())?, bytes, fd })
    }

    pub fn at(&self) -> NonNull<u8> { self.at }
    pub fn bytes(&self) -> u64 { self.bytes as u64 }
    /// The memory, for the program's process.
    pub fn fd(&self) -> Option<OwnedFd> { self.fd.try_clone().ok() }
}

impl Drop for Pages {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `new`; its owner freed the driver's
        // memory first, and nobody else has its address.
        unsafe { libc::munmap(self.at.as_ptr().cast(), self.bytes); }
    }
}

/// Where a driver mapped `bytes` of memory, if that much can be there: one
/// may say that all went well and give `MAP_FAILED`, which is not null.
pub fn mapped(at: *mut std::ffi::c_void, bytes: usize) -> Option<NonNull<u8>> {
    let end = at.addr().checked_add(bytes)?;
    NonNull::new(at.cast()).filter(|_| at != libc::MAP_FAILED && isize::try_from(end).is_ok())
}

/// An allocation of a program's.
pub struct DeviceMemory {
    pub size: u64,
    /// Where it is mapped, all of it; `None`: it cannot be.
    host: Option<NonNull<u8>>,
    pub coherent: bool,
    /// What a device may write: where buffers and images a device's work
    /// may write to are bound, or were. Apart, and in order.
    written: Vec<Range<u64>>,
    /// Its memory where it is this process's own, for the program to map.
    pages: Option<Pages>,
}

impl DeviceMemory {
    /// `memory`, `size` bytes of a type with `flags` (as it was offered),
    /// just allocated: `pages`, which are zeros, if there are any.
    ///
    /// # Safety
    ///
    /// `memory` is that, of `device`. What is made here is dropped when the
    /// memory is freed, before anything else of it is called.
    pub unsafe fn new(device: &ash::Device, memory: vk::DeviceMemory, size: u64, flags: vk::MemoryPropertyFlags, pages: Option<Pages>) -> DeviceMemory {
        if let Some(p) = pages { return DeviceMemory { size, host: Some(p.at()), coherent: true, written: Vec::new(), pages: Some(p) }; }
        let coherent = flags.contains(vk::MemoryPropertyFlags::HOST_COHERENT);
        let visible = flags.contains(vk::MemoryPropertyFlags::HOST_VISIBLE);
        // SAFETY: the caller's word: new memory, mapped by nobody, of a type
        // that can be; all of its bytes are ours to write.
        let host = usize::try_from(size).ok().filter(|_| visible).and_then(|bytes| unsafe {
            let at = mapped(device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).ok()?, bytes)?;
            at.write_bytes(0, bytes);
            if !coherent {
                let all = vk::MappedMemoryRange::default().memory(memory).size(vk::WHOLE_SIZE);
                device.flush_mapped_memory_ranges(&[all]).ok()?;
            }
            Some(at)
        });
        DeviceMemory { size, host, coherent, written: Vec::new(), pages: None }
    }

    /// The bytes shared, of memory that is.
    pub fn shared(&self) -> Option<u64> { self.pages.as_ref().map(Pages::bytes) }

    /// The memory for the program to map, if it is shared.
    pub fn share(&self) -> Option<OwnedFd> { self.pages.as_ref()?.fd() }

    pub fn can_be_mapped(&self) -> bool { self.host.is_some() }

    /// Something a device may write to is bound to `range`.
    pub fn is_written(&mut self, range: Range<u64>) {
        let mut range = range.start.min(self.size)..range.end.min(self.size);
        if range.is_empty() { return; }
        self.written.retain(|r| {
            let apart = r.end < range.start || range.end < r.start;
            if !apart { range = range.start.min(r.start)..range.end.max(r.end); }
            apart
        });
        let at = self.written.partition_point(|r| r.start < range.start);
        self.written.insert(at, range);
    }

    /// Write a program's `changes`; `None` when they are none of this memory's.
    pub fn write(&self, changes: &[u8]) -> Option<()> {
        let at = self.host?;
        let runs = changes::read(changes)?;
        if runs.iter().any(|(offset, bytes)| offset.checked_add(bytes.len() as u64).is_none_or(|end| end > self.size)) { return None; }
        for (offset, bytes) in runs {
            // SAFETY: inside the mapping, as just seen, which is `size`
            // bytes long and lives as long as `self`; `bytes` is a message.
            // A device may read or write it meanwhile, as Vulkan allows;
            // nobody here has a reference into it.
            unsafe { at.add(offset as usize).copy_from_nonoverlapping(NonNull::from(bytes).cast(), bytes.len()); }
        }
        Some(())
    }

    /// What a device may have written in `range`. First where the next call
    /// goes on, the range's end when this is all (8 bytes); then, in no
    /// more than `room` bytes, each part's offset (8), length (4) and bytes
    /// ([`parts`]). `is_all`: whatever is in `range`, where the program had
    /// the memory itself and nobody heard of what it wrote.
    pub fn read(&self, range: Range<u64>, is_all: bool, room: usize) -> Option<Vec<u8>> {
        let at = self.host?;
        let mut out = vec![0; NEXT];
        let room = room.saturating_add(NEXT);
        let mut next = range.end;
        let whole = 0..self.size;
        let all = std::slice::from_ref(&whole);
        for r in if is_all { all } else { &self.written } {
            let (start, end) = (r.start.max(range.start), r.end.min(range.end));
            if start >= end { continue; }
            let left = room.saturating_sub(out.len() + PART);
            if left == 0 { next = start; break; }
            let n = usize::try_from(end - start).unwrap_or(usize::MAX).min(left);
            out.extend_from_slice(&start.to_le_bytes());
            out.extend_from_slice(&(n as u32).to_le_bytes());
            let from = out.len();
            out.resize(from + n, 0);
            // SAFETY: as in `write`: `written` lies inside the mapping.
            unsafe { at.add(start as usize).copy_to_nonoverlapping(NonNull::from(&mut out[from..]).cast(), n); }
            if start + (n as u64) < end { next = start + n as u64; break; }
        }
        out[..NEXT].copy_from_slice(&next.to_le_bytes());
        Some(out)
    }
}

/// The bytes that say where [`DeviceMemory::read`] goes on.
const NEXT: usize = 8;
/// The bytes before a part of [`DeviceMemory::read`]'s.
const PART: usize = 12;

/// Where [`DeviceMemory::read`] goes on, and the parts it gave by their
/// offsets.
#[allow(clippy::type_complexity)]
pub fn parts(data: &[u8]) -> Option<(u64, Vec<(u64, &[u8])>)> {
    let (next, mut data) = data.split_first_chunk::<NEXT>()?;
    let mut found = Vec::new();
    while !data.is_empty() {
        let (at, rest) = data.split_first_chunk::<8>()?;
        let (n, rest) = rest.split_first_chunk::<4>()?;
        let (bytes, rest) = rest.split_at_checked(u32::from_le_bytes(*n) as usize)?;
        found.push((u64::from_le_bytes(*at), bytes));
        data = rest;
    }
    Some((u64::from_le_bytes(*next), found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::changes::PAGE;

    /// Memory that is no driver's.
    fn of(bytes: &mut [u8]) -> DeviceMemory {
        DeviceMemory { size: bytes.len() as u64, host: Some(NonNull::from(bytes).cast()), coherent: true, written: Vec::new(), pages: None }
    }

    /// Found in the core dumps of the tests: lavapipe mapped 1 PiB at -1.
    #[test]
    fn memory_is_not_mapped_where_it_cannot_be() {
        let at = std::ptr::without_provenance_mut;
        assert_eq!(mapped(at(0x7000_0000), 4096).map(|p| p.as_ptr().addr()), Some(0x7000_0000));
        assert_eq!(mapped(std::ptr::null_mut(), 4096), None);
        assert_eq!(mapped(libc::MAP_FAILED, 0), None);
        assert_eq!(mapped(libc::MAP_FAILED, 1 << 50), None);
        assert_eq!(mapped(at(0x7000_0000), isize::MAX as usize), None, "past the end of all addresses");
    }

    #[test]
    fn what_a_device_may_write_is_one_list_of_ranges() {
        let mut bytes = vec![0; 1000];
        let mut m = of(&mut bytes);
        for r in [100..200, 400..500, 300..400, 150..160, 990..5000, 2000..3000, 7..7] { m.is_written(r); }
        assert_eq!(m.written, [100..200, 300..500, 990..1000]);
        m.is_written(200..300);
        assert_eq!(m.written, [100..500, 990..1000]);
    }

    #[test]
    fn changes_are_written_inside_the_memory_alone() {
        let mut bytes = vec![0; PAGE + 10];
        let m = of(&mut bytes);
        let mut data = Vec::new();
        let new = std::array::from_fn(|i| u8::from(i < 10) * 5);
        changes::add(PAGE as u64, &[0; PAGE], &new, &mut data);
        assert_eq!(m.write(&data), Some(()));
        assert_eq!(m.write(&data[..data.len() - 1]), None);
        let past = std::array::from_fn(|i| u8::from(i == 10));
        data.clear();
        changes::add(PAGE as u64, &[0; PAGE], &past, &mut data);
        assert_eq!(m.write(&data), None, "past its end");
        assert_eq!(bytes[PAGE - 1..], [0, 5, 5, 5, 5, 5, 5, 5, 5, 5, 5]);
    }

    #[test]
    fn what_a_device_wrote_is_read_a_part_at_a_time() {
        let mut bytes: Vec<u8> = (0..100).collect();
        let mut m = of(&mut bytes);
        assert_eq!(m.read(0..100, false, 50), Some(100u64.to_le_bytes().to_vec()), "nothing");
        m.is_written(10..20);
        m.is_written(50..53);
        let read = |range, room| m.read(range, false, room).map(|data| {
            assert!(data.len() <= NEXT + room && parts(&data[..data.len() - 1]).is_none());
            let (next, parts) = parts(&data).unwrap();
            (next, parts.into_iter().map(|(at, b)| (at, b.len(), b[0])).collect::<Vec<_>>())
        }).unwrap();
        assert_eq!(read(0..100, 50), (100, vec![(10, 10, 10), (50, 3, 50)]));
        assert_eq!(read(0..100, 20), (18, vec![(10, 8, 10)]));
        assert_eq!(read(18..100, 20), (50, vec![(18, 2, 18)]));
        assert_eq!(read(50..100, 20), (100, vec![(50, 3, 50)]));
        assert_eq!(read(0..12, 50), (12, vec![(10, 2, 10)]));
        // All there is, a part at a time too.
        let all = m.read(30..100, true, 40).unwrap();
        assert_eq!(parts(&all).map(|(next, p)| (next, p[0].0, p[0].1.len())), Some((58, 30, 28)));
    }
}
