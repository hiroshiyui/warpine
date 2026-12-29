// SPDX-License-Identifier: GPL-3.0-or-later

//! A swapchain in the graphics process (ADR-0217). Its images are ordinary
//! ones of the driver's: no window system is asked for anything. Presenting
//! one waits for the program's semaphores and copies the image into a
//! picture shared with the program's process, which draws it into its
//! window: at once, where the driver can write there (`sharing.rs`), else
//! by way of a buffer the host reads. The image is free again then.
//!
//! Nothing here waits for the GPU for long: what it works on may wait for
//! what the program does next. The program's side asks whether a copy has
//! ended ([`Swapchain::finish`]).
//!
//! With `vulkan` and `dispatch` the only part of the process with `unsafe`,
//! for the reasons `vulkan` gives.

use std::collections::HashMap;
use std::os::fd::OwnedFd;

use ash::vk;

use super::memory::mapped;
use super::sharing::Sharing;
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};

/// The formats a window's picture has: its pels are XRGB words.
pub const FORMATS: [vk::Format; 2] = [vk::Format::B8G8R8A8_UNORM, vk::Format::B8G8R8A8_SRGB];
/// What a program may use the images for.
pub const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw() | vk::ImageUsageFlags::TRANSFER_SRC.as_raw()
    | vk::ImageUsageFlags::TRANSFER_DST.as_raw() | vk::ImageUsageFlags::SAMPLED.as_raw()
    | vk::ImageUsageFlags::INPUT_ATTACHMENT.as_raw());
/// How many images one has.
pub const MIN_IMAGES: u32 = 2;
pub const MAX_IMAGES: u32 = 8;
/// The longest one look at the GPU's work takes.
const LONGEST_LOOK_NS: u64 = 10_000_000;

/// What became of the work [`Swapchain::finish`] asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finished {
    /// There is none, or it was no picture's.
    Nothing,
    NotYet,
    /// The shared picture is one that was presented.
    Picture,
}

/// What the GPU does with the buffer and the fence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnderWay {
    Nothing,
    /// Making the images black.
    Clearing,
    /// Copying this image.
    Copying(usize),
}

struct Image {
    image: vk::Image,
    memory: vk::DeviceMemory,
    /// The program has it.
    acquired: bool,
}

pub struct Swapchain {
    images: Vec<Image>,
    extent: vk::Extent2D,
    buffer: vk::Buffer,
    buffer_memory: vk::DeviceMemory,
    /// The buffer's memory here, `width × height` words; null: it is the
    /// picture's.
    mapped: *const u32,
    /// The command buffer that copies, for each queue family that presents.
    copies: HashMap<u32, (vk::CommandPool, vk::CommandBuffer)>,
    fence: vk::Fence,
    picture: SharedPixmap,
    /// The image given last.
    last: usize,
    under_way: UnderWay,
    /// A copy failed.
    broken: bool,
    /// Another took its place: it gives no more images.
    retired: bool,
}

/// Whether a queue family of these flags can present.
pub fn presents(flags: vk::QueueFlags) -> bool {
    flags.intersects(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE | vk::QueueFlags::TRANSFER)
}

/// Whether a program may ask for such a swapchain: what Vulkan's rules and
/// the capabilities of a window's surface (`loader/vulkan_wsi.rs`) say.
fn is_allowed(info: &vk::SwapchainCreateInfoKHR) -> bool {
    let e = info.image_extent;
    info.flags.is_empty() && FORMATS.contains(&info.image_format)
        && (1..=MAX_PIXMAP_DIM).contains(&e.width) && (1..=MAX_PIXMAP_DIM).contains(&e.height)
        && info.image_array_layers == 1 && info.min_image_count <= MAX_IMAGES
        && !info.image_usage.is_empty() && USAGE.contains(info.image_usage)
}

/// How many images such a swapchain has.
fn count(info: &vk::SwapchainCreateInfoKHR) -> u32 { info.min_image_count.max(MIN_IMAGES) }

/// The bytes of `images` pictures of `extent`, of the buffer and of the
/// picture that is shared.
fn bytes(images: usize, extent: vk::Extent2D) -> u64 {
    (images as u64).saturating_add(2).saturating_mul(u64::from(extent.width) * u64::from(extent.height) * 4)
}

/// The first of `memory`'s types among `allowed` with all of `wanted`.
fn memory_type(memory: &vk::PhysicalDeviceMemoryProperties, allowed: u32, wanted: vk::MemoryPropertyFlags) -> Option<u32> {
    memory.memory_types_as_slice().iter().zip(0u32..)
        .find(|(t, i)| allowed & (1 << i) != 0 && t.property_flags.contains(wanted)).map(|(_, i)| i)
}

impl Swapchain {
    /// # Safety
    ///
    /// `physical` is `instance`'s, `device` was made from it, `queue` is one
    /// of its with its family, `sharing` is the device's, and `info` and
    /// the queue families it names are valid.
    pub unsafe fn new(instance: &ash::Instance, physical: vk::PhysicalDevice, device: &ash::Device, queue: (vk::Queue, u32),
                      info: &vk::SwapchainCreateInfoKHR, room: u64, sharing: Option<&Sharing>) -> Result<Swapchain, vk::Result> {
        let refused = vk::Result::ERROR_INITIALIZATION_FAILED;
        if !is_allowed(info) { return Err(refused); }
        if bytes(count(info) as usize, info.image_extent) > room { return Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY); }
        let usage = info.image_usage | vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST;
        // SAFETY: the caller's word.
        let limits = unsafe {
            instance.get_physical_device_image_format_properties(physical, info.image_format, vk::ImageType::TYPE_2D,
                                                                 vk::ImageTiling::OPTIMAL, usage, vk::ImageCreateFlags::empty())
        }.map_err(|_| refused)?;
        let vk::Extent2D { width, height } = info.image_extent;
        if width > limits.max_extent.width || height > limits.max_extent.height { return Err(refused); }
        let picture = SharedPixmap::create(width, height).map_err(|_| vk::Result::ERROR_OUT_OF_HOST_MEMORY)?;
        let mut made = Swapchain {
            images: Vec::new(), extent: info.image_extent, buffer: vk::Buffer::null(), buffer_memory: vk::DeviceMemory::null(),
            mapped: std::ptr::null(), copies: HashMap::new(), fence: vk::Fence::null(), picture, last: 0, under_way: UnderWay::Nothing, broken: false, retired: false,
        };
        // SAFETY: the caller's word.
        let filled = unsafe { made.fill(instance, physical, device, info, usage, sharing).and_then(|()| made.clear(device, queue)) };
        if let Err(e) = filled {
            // SAFETY: only `clear` gives the GPU anything of it, as the
            // last that can fail.
            unsafe { made.destroy(device); }
            return Err(e);
        }
        Ok(made)
    }

    /// # Safety
    ///
    /// As [`Self::new`]'s.
    unsafe fn fill(&mut self, instance: &ash::Instance, physical: vk::PhysicalDevice, device: &ash::Device,
                   info: &vk::SwapchainCreateInfoKHR, usage: vk::ImageUsageFlags, sharing: Option<&Sharing>) -> Result<(), vk::Result> {
        let vk::Extent2D { width, height } = info.image_extent;
        let none = vk::Result::ERROR_OUT_OF_DEVICE_MEMORY;
        let image_info = vk::ImageCreateInfo {
            image_type: vk::ImageType::TYPE_2D, format: info.image_format, extent: vk::Extent3D { width, height, depth: 1 },
            mip_levels: 1, array_layers: 1, samples: vk::SampleCountFlags::TYPE_1, tiling: vk::ImageTiling::OPTIMAL, usage,
            sharing_mode: info.image_sharing_mode, queue_family_index_count: info.queue_family_index_count,
            p_queue_family_indices: info.p_queue_family_indices, ..Default::default()
        };
        // SAFETY: the caller's word for the handles and `info`; what is made
        // here is kept at once, so that `destroy` finds it.
        unsafe {
            let memory = instance.get_physical_device_memory_properties(physical);
            for _ in 0..count(info) {
                let image = device.create_image(&image_info, None)?;
                self.images.push(Image { image, memory: vk::DeviceMemory::null(), acquired: false });
                let needs = device.get_image_memory_requirements(image);
                let kind = memory_type(&memory, needs.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
                    .or_else(|| memory_type(&memory, needs.memory_type_bits, vk::MemoryPropertyFlags::empty())).ok_or(none)?;
                let of = device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind), None)?;
                if let Some(i) = self.images.last_mut() { i.memory = of; }
                device.bind_image_memory(image, of, 0)?;
            }
            let bytes = u64::from(width) * u64::from(height) * 4;
            self.fence = device.create_fence(&vk::FenceCreateInfo::default(), None)?;
            // (The picture outlives them: `destroy` comes first.)
            if let Some(on) = sharing.zip(self.picture.address()).and_then(|(s, at)| s.buffer_on(device, at, bytes)) {
                (self.buffer, self.buffer_memory) = (on.buffer, on.memory);
                return Ok(());
            }
            self.buffer = device.create_buffer(&vk::BufferCreateInfo::default().size(bytes).usage(vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::TRANSFER_SRC), None)?;
            let needs = device.get_buffer_memory_requirements(self.buffer);
            let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
            // Read by the host: cached memory is many times faster.
            let kind = memory_type(&memory, needs.memory_type_bits, host | vk::MemoryPropertyFlags::HOST_CACHED)
                .or_else(|| memory_type(&memory, needs.memory_type_bits, host)).ok_or(none)?;
            self.buffer_memory = device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(needs.size).memory_type_index(kind), None)?;
            device.bind_buffer_memory(self.buffer, self.buffer_memory, 0)?;
            let at = device.map_memory(self.buffer_memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())?;
            self.mapped = mapped(at, usize::try_from(needs.size).map_err(|_| none)?).ok_or(vk::Result::ERROR_MEMORY_MAP_FAILED)?.as_ptr().cast();
        }
        Ok(())
    }

    /// Make every image black: what its memory held before is nobody's to
    /// see. (By copies, which every queue can do.) The program hears that
    /// it has an image by the same queue, so after this.
    ///
    /// # Safety
    ///
    /// `queue` is a live one of `device`'s, with its family; `fill` made
    /// the rest, which nothing uses.
    unsafe fn clear(&mut self, device: &ash::Device, (queue, family): (vk::Queue, u32)) -> Result<(), vk::Result> {
        let pels = self.extent.width as usize * self.extent.height as usize;
        // SAFETY: the buffer has room for them, mapped by `fill`, and the
        // GPU does not use it yet.
        // (A new picture is black.)
        if !self.mapped.is_null() { unsafe { std::ptr::write_bytes(self.mapped.cast_mut(), 0, pels); } }
        // SAFETY: the caller's word.
        unsafe {
            let commands = self.commands(device, family)?;
            device.begin_command_buffer(commands, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            for i in &self.images {
                let barrier = |from: vk::ImageLayout, src: vk::AccessFlags, dst: vk::AccessFlags| vk::ImageMemoryBarrier::default().image(i.image)
                    .src_access_mask(src).dst_access_mask(dst).old_layout(from).new_layout(vk::ImageLayout::GENERAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED).subresource_range(WHOLE);
                let none = vk::DependencyFlags::empty();
                device.cmd_pipeline_barrier(commands, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER, none, &[], &[],
                                            &[barrier(vk::ImageLayout::UNDEFINED, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE)]);
                device.cmd_copy_buffer_to_image(commands, self.buffer, i.image, vk::ImageLayout::GENERAL, &[region(self.extent)]);
                device.cmd_pipeline_barrier(commands, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::ALL_COMMANDS, none, &[], &[],
                                            &[barrier(vk::ImageLayout::GENERAL, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::MEMORY_READ | vk::AccessFlags::MEMORY_WRITE)]);
            }
            device.end_command_buffer(commands)?;
            device.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&[commands])], self.fence)?;
        }
        self.under_way = UnderWay::Clearing;
        Ok(())
    }

    /// The command buffer for queues of `family`.
    ///
    /// # Safety
    ///
    /// `device` is the swapchain's, with a queue of that family.
    unsafe fn commands(&mut self, device: &ash::Device, family: u32) -> Result<vk::CommandBuffer, vk::Result> {
        if let Some((_, commands)) = self.copies.get(&family) {
            return if *commands == vk::CommandBuffer::null() { Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY) } else { Ok(*commands) };
        }
        // SAFETY: the caller's word.
        unsafe {
            let pool = device.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)?;
            self.copies.insert(family, (pool, vk::CommandBuffer::null()));
            let made = device.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool).command_buffer_count(1))?;
            self.copies.insert(family, (pool, made[0]));
            Ok(made[0])
        }
    }

    /// What its pictures take, of any memory.
    pub fn bytes(&self) -> u64 { bytes(self.images.len(), self.extent) }

    /// Give no more images: another takes its place.
    pub fn retire(&mut self) { self.retired = true; }

    pub fn images(&self) -> impl Iterator<Item = vk::Image> { self.images.iter().map(|i| i.image) }

    /// The picture's memory, for the program's process.
    pub fn picture(&self) -> Option<OwnedFd> { self.picture.fd()?.try_clone_to_owned().ok() }

    /// Take a free image: `None` when the program has them all. `semaphore`
    /// and `fence`, either of which may be null, are signalled.
    ///
    /// # Safety
    ///
    /// The handles are valid and `device`'s, and nothing else signals them.
    pub unsafe fn acquire(&mut self, device: &ash::Device, queue: vk::Queue, semaphore: vk::Semaphore, fence: vk::Fence)
                          -> Result<Option<u32>, vk::Result> {
        if self.broken { return Err(vk::Result::ERROR_DEVICE_LOST); }
        if self.retired { return Err(vk::Result::ERROR_OUT_OF_DATE_KHR); }
        let n = self.images.len();
        let Some(i) = (1..=n).map(|k| (self.last + k) % n).find(|&i| !self.images[i].acquired) else { return Ok(None) };
        let semaphores = [semaphore];
        let submit = vk::SubmitInfo::default();
        let submit = if semaphore == vk::Semaphore::null() { submit } else { submit.signal_semaphores(&semaphores) };
        // SAFETY: the caller's word.
        unsafe { device.queue_submit(queue, &[submit], fence)?; }
        self.images[i].acquired = true;
        self.last = i;
        Ok(Some(i as u32))
    }

    /// Whether the GPU still works on a copy, or for `wait` nanoseconds
    /// (not long). One that ended goes into the shared picture, and its
    /// image is free.
    ///
    /// # Safety
    ///
    /// `device` is the swapchain's.
    pub unsafe fn finish(&mut self, device: &ash::Device, wait: u64) -> Result<Finished, vk::Result> {
        if self.broken { return Err(vk::Result::ERROR_DEVICE_LOST); }
        if self.under_way == UnderWay::Nothing { return Ok(Finished::Nothing); }
        // SAFETY: the caller's word; the fence was submitted.
        match unsafe { device.wait_for_fences(&[self.fence], true, wait.min(LONGEST_LOOK_NS)) } {
            Ok(()) => {}
            Err(vk::Result::TIMEOUT) => return Ok(Finished::NotYet),
            Err(e) => {
                self.broken = true;
                return Err(e);
            }
        }
        let UnderWay::Copying(index) = std::mem::replace(&mut self.under_way, UnderWay::Nothing) else { return Ok(Finished::Nothing) };
        self.images[index].acquired = false;
        if self.mapped.is_null() { return Ok(Finished::Picture); }
        let width = self.extent.width as usize;
        for y in 0..self.extent.height as usize {
            // SAFETY: the buffer's memory has `width * height` words, which
            // the GPU has done with.
            let row = unsafe { std::slice::from_raw_parts(self.mapped.add(y * width), width) };
            self.picture.write_row(0, y as i64, row);
        }
        Ok(Finished::Picture)
    }

    /// Have image `index` copied, once `waits` are signalled: [`Self::finish`]
    /// says when that is done. False, with nothing done, while the GPU works
    /// on the one before.
    ///
    /// # Safety
    ///
    /// The handles are valid and `device`'s, `queue` of family `family`,
    /// and what signals `waits` was submitted.
    pub unsafe fn present(&mut self, device: &ash::Device, queue: vk::Queue, family: u32, waits: &[vk::Semaphore], index: u32)
                          -> Result<bool, vk::Result> {
        let index = index as usize;
        let image = self.images.get(index).filter(|i| i.acquired).ok_or(vk::Result::ERROR_VALIDATION_FAILED_EXT)?.image;
        // SAFETY: the caller's word; the image, the buffer and the command
        // buffer are this swapchain's, and no copy is under way.
        unsafe {
            if self.finish(device, 0)? == Finished::NotYet { return Ok(false); }
            let copy = self.commands(device, family)?;
            record(device, copy, image, self.buffer, self.extent)?;
            let stages = vec![vk::PipelineStageFlags::ALL_COMMANDS; waits.len()];
            let copies = [copy];
            let submit = vk::SubmitInfo::default().wait_semaphores(waits).wait_dst_stage_mask(&stages).command_buffers(&copies);
            device.reset_fences(&[self.fence])?;
            device.queue_submit(queue, &[submit], self.fence)?;
        }
        self.under_way = UnderWay::Copying(index);
        Ok(true)
    }

    /// Whether the GPU still has work of the swapchain's own, as far as is
    /// known.
    pub fn is_busy(&self) -> bool { self.under_way != UnderWay::Nothing }

    /// End it.
    ///
    /// # Safety
    ///
    /// It was made by `device`, which uses nothing of it any more; nor does
    /// anything here afterwards.
    pub unsafe fn destroy(&mut self, device: &ash::Device) {
        // SAFETY: the caller's word; a null handle is ignored. Memory that
        // is freed is unmapped.
        unsafe {
            for (_, (pool, _)) in self.copies.drain() { device.destroy_command_pool(pool, None); }
            device.destroy_fence(self.fence, None);
            device.destroy_buffer(self.buffer, None);
            device.free_memory(self.buffer_memory, None);
            for i in self.images.drain(..) {
                device.destroy_image(i.image, None);
                device.free_memory(i.memory, None);
            }
        }
    }
}

/// All of a swapchain's image.
const WHOLE: vk::ImageSubresourceRange =
    vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 };

/// A whole image, and its pels in the buffer.
fn region(extent: vk::Extent2D) -> vk::BufferImageCopy {
    vk::BufferImageCopy::default()
        .image_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
        .image_extent(vk::Extent3D { width: extent.width, height: extent.height, depth: 1 })
}

/// Record the copy of `image` into `buffer`. The program left it in the
/// layout for presenting, which is `GENERAL` here (`layout.rs`).
///
/// # Safety
///
/// The handles are valid, `device`'s, and not in use.
unsafe fn record(device: &ash::Device, copy: vk::CommandBuffer, image: vk::Image, buffer: vk::Buffer, extent: vk::Extent2D) -> Result<(), vk::Result> {
    let written = vk::ImageMemoryBarrier::default().image(image)
        .src_access_mask(vk::AccessFlags::MEMORY_WRITE).dst_access_mask(vk::AccessFlags::TRANSFER_READ)
        .old_layout(vk::ImageLayout::GENERAL).new_layout(vk::ImageLayout::GENERAL)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .subresource_range(WHOLE);
    let read = vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::TRANSFER_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ);
    let none = vk::DependencyFlags::empty();
    // SAFETY: the caller's word.
    unsafe {
        device.begin_command_buffer(copy, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
        device.cmd_pipeline_barrier(copy, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::TRANSFER, none, &[], &[], &[written]);
        device.cmd_copy_image_to_buffer(copy, image, vk::ImageLayout::GENERAL, buffer, &[region(extent)]);
        device.cmd_pipeline_barrier(copy, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::HOST, none, &[read], &[], &[]);
        device.end_command_buffer(copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_swapchain_outside_the_surfaces_capabilities_is_refused() {
        let good = vk::SwapchainCreateInfoKHR {
            image_format: FORMATS[0], image_extent: vk::Extent2D { width: 640, height: 480 }, image_array_layers: 1,
            min_image_count: 3, image_usage: vk::ImageUsageFlags::COLOR_ATTACHMENT, ..Default::default()
        };
        assert!(is_allowed(&good));
        for bad in [
            vk::SwapchainCreateInfoKHR { image_format: vk::Format::R8G8B8A8_UNORM, ..good },
            vk::SwapchainCreateInfoKHR { image_extent: vk::Extent2D { width: 0, height: 480 }, ..good },
            vk::SwapchainCreateInfoKHR { image_extent: vk::Extent2D { width: 640, height: MAX_PIXMAP_DIM + 1 }, ..good },
            vk::SwapchainCreateInfoKHR { image_array_layers: 2, ..good },
            vk::SwapchainCreateInfoKHR { min_image_count: MAX_IMAGES + 1, ..good },
            vk::SwapchainCreateInfoKHR { image_usage: vk::ImageUsageFlags::empty(), ..good },
            vk::SwapchainCreateInfoKHR { image_usage: vk::ImageUsageFlags::STORAGE, ..good },
            vk::SwapchainCreateInfoKHR { flags: vk::SwapchainCreateFlagsKHR::MUTABLE_FORMAT, ..good },
        ] { assert!(!is_allowed(&bad), "{bad:?}"); }
    }

    /// The largest there is, twice (a window that changes its size has two
    /// for a while), and not without end.
    #[test]
    fn a_programs_pictures_are_bounded() {
        let largest = bytes(3, vk::Extent2D { width: MAX_PIXMAP_DIM, height: MAX_PIXMAP_DIM });
        assert_eq!(largest, (5 * 256) << 20);
        assert_eq!(bytes(usize::MAX, vk::Extent2D { width: MAX_PIXMAP_DIM, height: MAX_PIXMAP_DIM }), u64::MAX);
    }

    #[test]
    fn memory_is_of_an_allowed_type_with_what_is_wanted() {
        let mut m = vk::PhysicalDeviceMemoryProperties { memory_type_count: 3, ..Default::default() };
        let (host, cached) = (vk::MemoryPropertyFlags::HOST_VISIBLE, vk::MemoryPropertyFlags::HOST_CACHED);
        m.memory_types[1].property_flags = host;
        m.memory_types[2].property_flags = host | cached;
        assert_eq!(memory_type(&m, 0b111, host), Some(1));
        assert_eq!(memory_type(&m, 0b111, host | cached), Some(2));
        assert_eq!(memory_type(&m, 0b011, host | cached), None);
        assert_eq!(memory_type(&m, 0b101, host), Some(2));
    }
}
