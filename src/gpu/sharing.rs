// SPDX-License-Identifier: GPL-3.0-or-later

//! Memory of the graphics process's own that the driver works in and the
//! program maps (ADR-0217, stage 5): a sealed memfd, which
//! `VK_EXT_external_memory_host` makes a device's memory. Nothing is copied
//! between the two processes then, for mapped memory and for a window's
//! picture. Where a driver has not the extension, or refuses, all is as
//! before: memory of the driver's, and copies (`memory.rs`).
//!
//! Memory a program maps must be coherent to be shared. What it binds to
//! such memory has to be made for it, which this module sees to: buffers
//! always are; of images those a program may read by itself (linear ones),
//! and all where every memory type is one a program can map. The other
//! images keep to the device's own memory, where a driver may lay them out
//! as it likes best.

use std::ffi::{c_void, CStr};
use std::os::fd::{AsRawFd, OwnedFd};
use std::ptr::NonNull;

use ash::vk;

use super::offered;
use crate::desktop::pixmap::sealed_memory;

/// Set: nothing is shared (tests, which look at the copies).
pub const COPIES_ENV: &str = "WARPINE_GPU_COPIES";
/// The extension, which the program does not hear of.
pub const EXTENSION: &CStr = ash::ext::external_memory_host::NAME;
/// The most allocations of a program's that are shared, each of which has a
/// descriptor here, and their bytes.
const MAX_SHARED: usize = 512;
const MAX_SHARED_BYTES: u64 = 4 << 30;
/// The largest alignment a driver may ask for: a mapping's own.
const PAGE: u64 = 4096;
const HOST: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT;
/// What a program may use a buffer for that is bound to shared memory.
const BUFFERS: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::TRANSFER_SRC.as_raw() | vk::BufferUsageFlags::TRANSFER_DST.as_raw()
    | vk::BufferUsageFlags::UNIFORM_BUFFER.as_raw() | vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
    | vk::BufferUsageFlags::INDEX_BUFFER.as_raw() | vk::BufferUsageFlags::VERTEX_BUFFER.as_raw()
    | vk::BufferUsageFlags::INDIRECT_BUFFER.as_raw());
const COHERENT: vk::MemoryPropertyFlags = vk::MemoryPropertyFlags::from_raw(
    vk::MemoryPropertyFlags::HOST_VISIBLE.as_raw() | vk::MemoryPropertyFlags::HOST_COHERENT.as_raw());

/// Whole pages of a sealed memfd, mapped here.
pub struct Pages {
    at: NonNull<u8>,
    bytes: usize,
    fd: OwnedFd,
}

impl Pages {
    fn new(bytes: usize) -> Option<Pages> {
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

/// How an image is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// For shared memory as well.
    Shared,
    /// Not for shared memory: it is offered none of a type that is.
    Apart,
    /// As the program asks: no other memory would do, and the driver does
    /// not say it could be shared.
    Plain,
}

/// A device's way to it.
pub struct Sharing {
    device: vk::Device,
    properties_at: vk::PFN_vkGetMemoryHostPointerPropertiesEXT,
    /// The memory types' flags, as a program is offered them.
    types: Vec<vk::MemoryPropertyFlags>,
}

/// What is bound to memory imported by [`Sharing`].
pub struct Bound {
    pub buffer: vk::Buffer,
    pub memory: vk::DeviceMemory,
}

impl Sharing {
    /// Whether a device made from `physical` can have [`EXTENSION`] and use it.
    ///
    /// # Safety
    ///
    /// `physical` is `instance`'s, which was made for Vulkan 1.1 or later.
    pub unsafe fn is_offered(instance: &ash::Instance, physical: vk::PhysicalDevice) -> bool {
        if std::env::var_os(COPIES_ENV).is_some() { return false; }
        // SAFETY: the caller's word, here and below; the structures are
        // whole, and chained as Vulkan says.
        unsafe {
            if instance.get_physical_device_properties(physical).api_version < vk::API_VERSION_1_1 { return false; }
            let Ok(all) = instance.enumerate_device_extension_properties(physical) else { return false };
            if !all.iter().any(|e| e.extension_name_as_c_str() == Ok(EXTENSION)) { return false; }
            let mut host = vk::PhysicalDeviceExternalMemoryHostPropertiesEXT::default();
            instance.get_physical_device_properties2(physical, &mut vk::PhysicalDeviceProperties2::default().push_next(&mut host));
            if host.min_imported_host_pointer_alignment > PAGE { return false; }
            let mut buffers = vk::ExternalBufferProperties::default();
            instance.get_physical_device_external_buffer_properties(
                physical, &vk::PhysicalDeviceExternalBufferInfo::default().usage(BUFFERS).handle_type(HOST), &mut buffers);
            is_importable(&buffers.external_memory_properties)
        }
    }

    /// # Safety
    ///
    /// `device` was made from `physical` of `instance`'s with [`EXTENSION`].
    pub unsafe fn new(instance: &ash::Instance, physical: vk::PhysicalDevice, device: &ash::Device) -> Sharing {
        // SAFETY: the caller's word.
        let all = unsafe { instance.get_physical_device_memory_properties(physical) };
        let mut types: Vec<_> = all.memory_types_as_slice().iter().map(|t| t.property_flags).collect();
        offered::offer_types(&mut types);
        let properties_at = ash::ext::external_memory_host::Device::new(instance, device).fp().get_memory_host_pointer_properties_ext;
        Sharing { device: device.handle(), properties_at, types }
    }

    /// The memory types the pages at `at` can be.
    ///
    /// # Safety
    ///
    /// The device is live and `at` the beginning of a mapping.
    unsafe fn types_at(&self, at: NonNull<u8>) -> u32 {
        let mut found = vk::MemoryHostPointerPropertiesEXT::default();
        // SAFETY: the caller's word; the function is the device's.
        let r = unsafe { (self.properties_at)(self.device, HOST, at.as_ptr().cast::<c_void>(), &mut found) };
        if r == vk::Result::SUCCESS { found.memory_type_bits } else { 0 }
    }

    /// Pages for the allocation `info`, of `held` that a program has
    /// already and their bytes; `None`: it is the driver's to give.
    ///
    /// # Safety
    ///
    /// The device is live, `info` valid with all it points at.
    pub unsafe fn pages(&self, info: &vk::MemoryAllocateInfo, held: (usize, u64)) -> Option<Pages> {
        let kind = info.memory_type_index;
        if !self.types.get(kind as usize)?.contains(COHERENT) || held.0 >= MAX_SHARED { return None; }
        let bytes = info.allocation_size.checked_next_multiple_of(PAGE).filter(|&b| b > 0 && held.1.saturating_add(b) <= MAX_SHARED_BYTES)?;
        let mut next = info.p_next.cast::<vk::BaseInStructure>();
        // SAFETY: the caller's word: each begins with its type and the next.
        while let Some(more) = unsafe { next.as_ref() } {
            // (Memory for one buffer or image alone, say, is not imported.)
            if more.s_type != vk::StructureType::MEMORY_ALLOCATE_FLAGS_INFO { return None; }
            next = more.p_next;
        }
        let pages = Pages::new(usize::try_from(bytes).ok()?)?;
        // SAFETY: the caller's word, and the beginning of a mapping.
        (unsafe { self.types_at(pages.at) } & 1u32.checked_shl(kind)? != 0).then_some(pages)
    }

    /// How an image is to be made.
    ///
    /// # Safety
    ///
    /// The device was made from `physical` of `instance`'s; `info` is valid.
    pub unsafe fn image(&self, instance: &ash::Instance, physical: vk::PhysicalDevice, info: &vk::ImageCreateInfo) -> How {
        if info.tiling != vk::ImageTiling::LINEAR && self.unseen() != 0 { return How::Apart; }
        // (One with contents from the start may not be bound to it.)
        if info.initial_layout != vk::ImageLayout::UNDEFINED { return How::Plain; }
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(HOST);
        let asked = vk::PhysicalDeviceImageFormatInfo2::default().format(info.format).ty(info.image_type).tiling(info.tiling)
            .usage(info.usage).flags(info.flags).push_next(&mut external);
        let mut can = vk::ExternalImageFormatProperties::default();
        // SAFETY: the caller's word; the structures are whole.
        let r = unsafe { instance.get_physical_device_image_format_properties2(physical, &asked, &mut vk::ImageFormatProperties2::default().push_next(&mut can)) };
        if r.is_ok() && is_importable(&can.external_memory_properties) { How::Shared } else { How::Plain }
    }

    /// The memory types a program cannot map, which are never shared.
    fn unseen(&self) -> u32 {
        self.types.iter().zip(0u32..).filter(|(t, _)| !t.contains(vk::MemoryPropertyFlags::HOST_VISIBLE)).fold(0, |all, (_, i)| all | 1 << i)
    }

    /// The memory types an image made [`How::Apart`] is offered, from the
    /// driver's.
    pub fn apart(&self, types: u32) -> u32 { if types & self.unseen() != 0 { types & self.unseen() } else { types } }

    /// A buffer to copy pictures to and from, `bytes` long, on the memory
    /// at `at`; `None` when the driver would not.
    ///
    /// # Safety
    ///
    /// `device` is the one this is of. At `at` begins a mapping of `bytes`
    /// bytes that outlives both, whose last page is the caller's too.
    pub unsafe fn buffer_on(&self, device: &ash::Device, at: NonNull<u8>, bytes: u64) -> Option<Bound> {
        let mut external = vk::ExternalMemoryBufferCreateInfo::default().handle_types(HOST);
        let info = vk::BufferCreateInfo::default().size(bytes).usage(vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC).push_next(&mut external);
        let size = bytes.checked_next_multiple_of(PAGE)?;
        // SAFETY: the caller's word; what fails half way is ended here.
        unsafe {
            let buffer = device.create_buffer(&info, None).ok()?;
            let bound = (|| {
                let needs = device.get_buffer_memory_requirements(buffer);
                let can = needs.memory_type_bits & self.types_at(at);
                let of = |wanted: vk::MemoryPropertyFlags| self.types.iter().zip(0u32..).find(|(t, i)| can & (1 << i) != 0 && t.contains(wanted)).map(|(_, i)| i);
                let kind = of(COHERENT | vk::MemoryPropertyFlags::HOST_CACHED).or_else(|| of(COHERENT)).filter(|_| needs.size <= size)?;
                let mut import = vk::ImportMemoryHostPointerInfoEXT::default().handle_type(HOST).host_pointer(at.as_ptr().cast());
                let info = vk::MemoryAllocateInfo::default().allocation_size(size).memory_type_index(kind).push_next(&mut import);
                let memory = device.allocate_memory(&info, None).ok()?;
                if device.bind_buffer_memory(buffer, memory, 0).is_err() {
                    device.free_memory(memory, None);
                    return None;
                }
                Some(Bound { buffer, memory })
            })();
            if bound.is_none() { device.destroy_buffer(buffer, None); }
            bound
        }
    }
}

fn is_importable(p: &vk::ExternalMemoryProperties) -> bool {
    // (One that must have memory of its own is not made on shared memory.)
    p.external_memory_features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
        && !p.external_memory_features.contains(vk::ExternalMemoryFeatureFlags::DEDICATED_ONLY)
}

/// Do `call` with `pages` in place of the driver's memory in `info`.
///
/// # Safety
///
/// `info` is valid, with all it points at, and nobody else's.
pub unsafe fn importing<T>(info: *mut vk::MemoryAllocateInfo, pages: &Pages, call: impl FnOnce() -> T) -> T {
    // SAFETY: the caller's word; `import` lives until `info` is as it was.
    unsafe {
        let was = *info;
        let import = vk::ImportMemoryHostPointerInfoEXT { p_next: was.p_next, ..vk::ImportMemoryHostPointerInfoEXT::default().handle_type(HOST).host_pointer(pages.at.as_ptr().cast()) };
        (*info).p_next = (&raw const import).cast();
        (*info).allocation_size = pages.bytes();
        let result = call();
        *info = was;
        result
    }
}

/// Do `call`, which makes a buffer (or an image) from `info`, for shared
/// memory.
///
/// # Safety
///
/// `info` is a valid `VkBufferCreateInfo` (`VkImageCreateInfo`), with all it
/// points at, and nobody else's.
pub unsafe fn for_sharing<T>(info: *mut vk::BaseOutStructure, is_image: bool, call: impl FnOnce() -> T) -> T {
    // SAFETY: as in `importing`. The two structures have the same members.
    unsafe {
        let was = (*info).p_next;
        let mut external = vk::ExternalMemoryBufferCreateInfo { p_next: was.cast_const().cast(), ..vk::ExternalMemoryBufferCreateInfo::default().handle_types(HOST) };
        if is_image { external.s_type = vk::StructureType::EXTERNAL_MEMORY_IMAGE_CREATE_INFO; }
        (*info).p_next = (&raw mut external).cast();
        let result = call();
        (*info).p_next = was;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device of these types whose pages can be any.
    fn sharing(types: &[vk::MemoryPropertyFlags]) -> Sharing {
        unsafe extern "system" fn any(_: vk::Device, _: vk::ExternalMemoryHandleTypeFlags, _: *const c_void, found: *mut vk::MemoryHostPointerPropertiesEXT<'_>) -> vk::Result {
            // SAFETY: `types_at` gives a structure.
            unsafe { (*found).memory_type_bits = 0b11; }
            vk::Result::SUCCESS
        }
        Sharing { device: vk::Device::null(), properties_at: any, types: types.to_vec() }
    }

    const LOCAL: vk::MemoryPropertyFlags = vk::MemoryPropertyFlags::DEVICE_LOCAL;

    #[test]
    fn memory_is_shared_when_a_program_can_map_it() {
        let s = sharing(&[LOCAL, COHERENT, COHERENT]);
        let info = |size, kind| vk::MemoryAllocateInfo::default().allocation_size(size).memory_type_index(kind);
        // SAFETY: `any` uses no device; the structures are whole.
        let bytes = |info: &vk::MemoryAllocateInfo, held| unsafe { s.pages(info, held) }.map(|p| p.bytes());
        assert_eq!(bytes(&info(5000, 1), (0, 0)), Some(8192));
        assert_eq!(bytes(&info(5000, 0), (0, 0)), None, "no program maps it");
        assert_eq!(bytes(&info(5000, 2), (0, 0)), None, "the pages cannot be of that type");
        assert_eq!(bytes(&info(5000, 9), (0, 0)), None, "no such type");
        assert_eq!(bytes(&info(u64::MAX, 1), (0, 0)), None);
        assert_eq!(bytes(&info(5000, 1), (MAX_SHARED, 0)), None);
        assert_eq!(bytes(&info(4096, 1), (1, MAX_SHARED_BYTES - 4096)), Some(4096));
        assert_eq!(bytes(&info(4097, 1), (1, MAX_SHARED_BYTES - 4096)), None);
        let mut address = vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS);
        assert_eq!(bytes(&info(4096, 1).push_next(&mut address), (0, 0)), Some(4096));
        let mut alone = vk::MemoryDedicatedAllocateInfo::default();
        assert_eq!(bytes(&info(4096, 1).push_next(&mut alone), (0, 0)), None);
    }

    #[test]
    fn images_keep_to_the_devices_own_memory_where_there_is_some() {
        let s = sharing(&[LOCAL, COHERENT, LOCAL]);
        assert_eq!([s.apart(0b111), s.apart(0b010), s.apart(0b011)], [0b101, 0b010, 0b001]);
        assert_eq!(sharing(&[LOCAL | COHERENT]).apart(1), 1);
    }

    /// A structure is as it was after the call, which saw one more.
    #[test]
    fn a_structure_is_lent() {
        let mut info = vk::MemoryAllocateInfo::default().allocation_size(100);
        let pages = Pages::new(4096).unwrap();
        let at = &raw mut info;
        // SAFETY: a structure of this test's.
        let seen = unsafe { importing(at, &pages, || ((*at).allocation_size, (*(*at).p_next.cast::<vk::BaseInStructure>()).s_type)) };
        assert_eq!(seen, (4096, vk::StructureType::IMPORT_MEMORY_HOST_POINTER_INFO_EXT));
        assert!(info.allocation_size == 100 && info.p_next.is_null());
    }
}
