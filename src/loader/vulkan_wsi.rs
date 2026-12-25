// SPDX-License-Identifier: GPL-3.0-or-later
//
// Vulkan in windows (ADR-0217): `VK_WRP_pm_surface`, Warpine's own
// extension, makes a surface of a PM window; `VK_KHR_surface` and
// `VK_KHR_swapchain` work on it as on any other.
//
// The window is known here alone: what a surface can do is answered from
// its size, and the graphics process has only a number for it. A swapchain's
// images are over there. Presenting one brings its picture into memory both
// share, which is drawn into the window's surface as any drawing is, so
// every compositor shows it.
//
// Presenting with FIFO keeps the display's rhythm: a picture goes into the
// window no sooner than a frame after the one before it. A window whose size
// is no longer the swapchain's shows it from the top left, and the program
// hears `VK_SUBOPTIMAL_KHR`.

use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use ash::vk;

use super::mutex_ext::MutexExt;
use super::pm_types::DrawTarget;
use super::vulkan::{list, result, NATIVE_ARGS};
use super::Loader;
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};
use crate::gpu::layout::{Buffer, Call, Memory};
use crate::gpu::swapchain::{FORMATS, MAX_IMAGES, MIN_IMAGES, USAGE};
use crate::gpu::vulkan;
use crate::gui::pacing;
use crate::gui::surface::DrawOp;

/// `VK_STRUCTURE_TYPE_PM_SURFACE_CREATE_INFO_WRP` (`wrpvk.h`): Warpine's
/// own, as extension 1000 of Khronos' numbering would have it.
const PM_SURFACE_CREATE_INFO: u32 = 1_000_999_000;
/// `VkPMSurfaceCreateInfoWRP`: `sType`, `pNext`, `flags`, `hwnd`.
const PM_SURFACE_INFO_BYTES: usize = 24;
const PM_SURFACE_INFO_HWND: usize = 20;
/// The most swapchains one call presents to.
const MAX_PRESENTED: u32 = 64;
/// How long `vkQueuePresentKHR` waits for its picture to be drawn.
const PATIENCE: Duration = Duration::from_secs(1);
/// How long the one before it, or the end of a swapchain, is waited for at
/// a time.
const LONGEST_FRAME: Duration = Duration::from_secs(10);
/// One look at the GPU's work.
const LOOK: Duration = Duration::from_millis(4);

/// A swapchain, as the program's side has it.
pub struct Swapchain {
    hwnd: u32,
    picture: SharedPixmap,
    /// Its pictures keep the display's rhythm (`VK_PRESENT_MODE_FIFO_KHR`).
    paced: bool,
    /// When the next picture is due.
    due: Mutex<Instant>,
    /// Held while its picture is read and shown: the driver writes the
    /// next one into the same memory.
    showing: Mutex<()>,
    /// Presented, and not in the window yet.
    is_late: AtomicBool,
}

fn u32_at(b: &[u8], at: usize) -> u32 { b.get(at..at + 4).and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes) }
fn u64_at(b: &[u8], at: usize) -> u64 { b.get(at..at + 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes) }
fn code(r: vk::Result) -> u64 { result(r.as_raw()) }

impl Loader {
    /// The calls of surfaces and swapchains; `None` for any other.
    pub(super) fn vulkan_window_call(&self, call: &Call, args: &[u64; NATIVE_ARGS], memory: &dyn Memory) -> Option<u64> {
        let state = || self.shared.vulkan.lock_or_recover();
        Some(match call.name {
            "vkCreatePMSurfaceWRP" => self.vulkan_make_surface(call, args, memory),
            "vkDestroySurfaceKHR" => {
                state().surfaces.remove(&args[1]);
                self.vulkan_pass(call, args, memory)
            }
            "vkGetPhysicalDeviceSurfaceCapabilitiesKHR" => {
                let Some((w, h)) = self.vulkan_surface_size(args[1]) else { return Some(code(vk::Result::ERROR_SURFACE_LOST_KHR)) };
                let said: Vec<u8> = capabilities(w, h).iter().flat_map(|v| v.to_le_bytes()).collect();
                code(if memory.write(args[2], &said) { vk::Result::SUCCESS } else { vk::Result::ERROR_OUT_OF_HOST_MEMORY })
            }
            "vkGetPhysicalDeviceSurfaceFormatsKHR" | "vkGetPhysicalDeviceSurfacePresentModesKHR" => {
                if self.vulkan_surface_size(args[1]).is_none() { return Some(code(vk::Result::ERROR_SURFACE_LOST_KHR)); }
                let items: Vec<Vec<u8>> = if call.name.contains("Formats") {
                    FORMATS.iter().map(|f| [f.as_raw(), vk::ColorSpaceKHR::SRGB_NONLINEAR.as_raw()].iter().flat_map(|v| v.to_le_bytes()).collect()).collect()
                } else {
                    [vk::PresentModeKHR::FIFO, vk::PresentModeKHR::IMMEDIATE].iter().map(|m| m.as_raw().to_le_bytes().to_vec()).collect()
                };
                list(&items, [args[2], args[3]], memory)
            }
            "vkCreateSwapchainKHR" => self.vulkan_make_swapchain(call, args, memory),
            "vkDestroySwapchainKHR" => {
                // The graphics process would wait for a copy itself, and
                // no other call could end what that waits for.
                let swapchain = state().swapchains.get(&args[1]).cloned();
                if let Some(s) = swapchain { let _ = self.vulkan_finish(args[1], &s, LONGEST_FRAME); }
                state().swapchains.remove(&args[1]);
                self.vulkan_pass(call, args, memory)
            }
            "vkQueuePresentKHR" => self.vulkan_present(args[0], args[1], memory),
            _ => return None,
        })
    }

    /// The size of a surface's window; `None` once that is gone.
    fn vulkan_surface_size(&self, surface: u64) -> Option<(u32, u32)> {
        let hwnd = *self.shared.vulkan.lock_or_recover().surfaces.get(&surface)?;
        self.window_size(hwnd)
    }

    /// What taking an image of a swapchain says of its window: `VkResult`s.
    pub(super) fn vulkan_window_state(&self, swapchain: u64) -> Result<u64, i32> {
        let Some(s) = self.shared.vulkan.lock_or_recover().swapchains.get(&swapchain).cloned() else { return Ok(result(0)) };
        match self.window_size(s.hwnd) {
            None => Err(vk::Result::ERROR_SURFACE_LOST_KHR.as_raw()),
            Some(size) if size == (s.picture.width(), s.picture.height()) => Ok(result(0)),
            Some(_) => Ok(code(vk::Result::SUBOPTIMAL_KHR)),
        }
    }

    pub(super) fn window_size(&self, hwnd: u32) -> Option<(u32, u32)> {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.get_window(hwnd).map(|w| (w.cx.max(0) as u32, w.cy.max(0) as u32))
    }

    fn vulkan_make_surface(&self, call: &Call, args: &[u64; NATIVE_ARGS], memory: &dyn Memory) -> u64 {
        let info = memory.read(args[1], PM_SURFACE_INFO_BYTES).filter(|i| u32_at(i, 0) == PM_SURFACE_CREATE_INFO);
        let hwnd = info.map_or(0, |i| u32_at(&i, PM_SURFACE_INFO_HWND));
        if self.window_size(hwnd).is_none() { return code(vk::Result::ERROR_INITIALIZATION_FAILED); }
        self.vulkan_made(call, args, memory, |state, handle, _| {
            state.surfaces.insert(handle, hwnd);
            true
        })
    }

    fn vulkan_make_swapchain(&self, call: &Call, args: &[u64; NATIVE_ARGS], memory: &dyn Memory) -> u64 {
        use vk::SwapchainCreateInfoKHR as Info;
        let Some(info) = memory.read(args[1], size_of::<Info>()) else { return code(vk::Result::ERROR_OUT_OF_HOST_MEMORY) };
        let surface = u64_at(&info, offset_of!(Info, surface));
        let Some(hwnd) = self.shared.vulkan.lock_or_recover().surfaces.get(&surface).copied() else {
            return code(vk::Result::ERROR_SURFACE_LOST_KHR);
        };
        let extent = offset_of!(Info, image_extent);
        let (w, h) = (u32_at(&info, extent), u32_at(&info, extent + 4));
        let paced = u32_at(&info, offset_of!(Info, present_mode)) != vk::PresentModeKHR::IMMEDIATE.as_raw() as u32;
        self.vulkan_made(call, args, memory, |state, handle, fd| {
            let Some(picture) = fd.and_then(|fd| SharedPixmap::open(fd, w, h).ok()) else { return false };
            state.swapchains.insert(handle, Arc::new(Swapchain { hwnd, picture, paced, due: Mutex::new(Instant::now()), showing: Mutex::new(()), is_late: AtomicBool::new(false) }));
            true
        })
    }

    /// `vkQueuePresentKHR`: each swapchain by a call of its own, the first
    /// of which waits for the semaphores.
    fn vulkan_present(&self, queue: u64, info: u64, memory: &dyn Memory) -> u64 {
        use vk::PresentInfoKHR as Info;
        let no_memory = code(vk::Result::ERROR_OUT_OF_HOST_MEMORY);
        let Some(info) = memory.read(info, size_of::<Info>()) else { return no_memory };
        if u32_at(&info, 0) != vk::StructureType::PRESENT_INFO_KHR.as_raw() as u32 { return no_memory; }
        let n = u32_at(&info, offset_of!(Info, swapchain_count));
        if n > MAX_PRESENTED { return no_memory; }
        let array = |at: usize, size: usize| memory.read(u64_at(&info, at), n as usize * size);
        let (Some(swapchains), Some(images)) = (array(offset_of!(Info, p_swapchains), 8), array(offset_of!(Info, p_image_indices), 4)) else {
            return no_memory;
        };
        let mut waits = (u64::from(u32_at(&info, offset_of!(Info, wait_semaphore_count))), u64_at(&info, offset_of!(Info, p_wait_semaphores)));
        let mut results = Vec::new();
        for i in 0..n as usize {
            let handle = u64_at(&swapchains, i * 8);
            let args = [queue, waits.0, waits.1, handle, u64::from(u32_at(&images, i * 4))];
            waits = (0, 0);
            let swapchain = self.shared.vulkan.lock_or_recover().swapchains.get(&handle).cloned();
            let present = || {
                let _shown = swapchain.as_ref().map(|s| s.showing.lock_or_recover());
                self.vulkan_pass(&vulkan::PRESENT, &args, memory) as i64 as i32
            };
            let mut r = present();
            // The one before is still copied.
            while r == vk::Result::NOT_READY.as_raw() && let Some(s) = &swapchain {
                if let Err(e) = self.vulkan_finish(handle, s, LONGEST_FRAME) { r = e.as_raw(); break; }
                if i == 0 && self.stop_or_restart() { return code(vk::Result::NOT_READY); }
                // (Those before it are presented: not made again.)
                if self.interrupted() { r = vk::Result::ERROR_OUT_OF_DATE_KHR.as_raw(); break; }
                r = present();
            }
            // The first waits for the semaphores: without it none of the
            // others knows its picture to be drawn.
            if i == 0 && r < 0 {
                results = vec![vk::Result::from_raw(r); n as usize];
                break;
            }
            results.push(match swapchain {
                Some(s) if r >= 0 => self.vulkan_presented(handle, &s),
                _ if r < 0 => vk::Result::from_raw(r),
                _ => vk::Result::ERROR_DEVICE_LOST,
            });
        }
        let to = u64_at(&info, offset_of!(Info, p_results));
        if to != 0 {
            let said: Vec<u8> = results.iter().flat_map(|r| r.as_raw().to_le_bytes()).collect();
            if !memory.write(to, &said) { return no_memory; }
        }
        // An error before VK_SUBOPTIMAL_KHR, that before success.
        code(results.iter().find(|r| r.as_raw() < 0).or_else(|| results.iter().find(|r| r.as_raw() > 0)).copied().unwrap_or(vk::Result::SUCCESS))
    }

    /// See a picture just presented into its window, when it is not long
    /// about it: what it waits for may be the program's next call. Then it
    /// gets there later ([`Self::vulkan_show_late`]).
    fn vulkan_presented(&self, handle: u64, s: &Swapchain) -> vk::Result {
        s.is_late.store(true, Ordering::Release);
        match self.vulkan_finish(handle, s, PATIENCE) {
            Ok(Some(shown)) => shown,
            Err(e) => e,
            Ok(None) => match self.window_size(s.hwnd) {
                None => vk::Result::ERROR_SURFACE_LOST_KHR,
                Some(size) if size == (s.picture.width(), s.picture.height()) => vk::Result::SUCCESS,
                Some(_) => vk::Result::SUBOPTIMAL_KHR,
            },
        }
    }

    /// Show the pictures presented earlier that are there by now.
    pub(super) fn vulkan_show_late(&self) {
        let late: Vec<_> = self.shared.vulkan.lock_or_recover().swapchains.iter()
            .filter(|(_, s)| s.is_late.load(Ordering::Acquire)).map(|(h, s)| (*h, s.clone())).collect();
        for (handle, s) in late { let _ = self.vulkan_finish(handle, &s, Duration::ZERO); }
    }

    /// Wait until the GPU has copied what was presented to `s`, `patience`
    /// at most, a part of the time after another, and show it. `None`: it
    /// has not, or there was nothing to show. Without patience another
    /// thread that sees to it already is not waited for either: it may wait
    /// for what this one does next.
    fn vulkan_finish(&self, handle: u64, s: &Swapchain, patience: Duration) -> Result<Option<vk::Result>, vk::Result> {
        let began = Instant::now();
        loop {
            let part = LOOK.min(patience.saturating_sub(began.elapsed()));
            let shown = match s.showing.try_lock() {
                Ok(shown) => shown,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) if patience.is_zero() => return Ok(None),
                Err(TryLockError::WouldBlock) => s.showing.lock_or_recover(),
            };
            let r = self.vulkan_pass(&vulkan::PRESENTED, &[handle, part.as_nanos() as u64], &Buffer::new(0));
            match vk::Result::from_raw(r as i32) {
                vk::Result::SUCCESS => {
                    s.is_late.store(false, Ordering::Release);
                    return Ok(Some(self.vulkan_show(s)));
                }
                vk::Result::NOT_READY => {
                    s.is_late.store(false, Ordering::Release);
                    return Ok(None);
                }
                vk::Result::TIMEOUT => {}
                e => return Err(e),
            }
            drop(shown);
            if began.elapsed() >= patience || self.interrupted() || self.shutting_down() { return Ok(None); }
            if let Some(link) = self.vulkan_link_of(&vulkan::PRESENTED, handle) { link.give_way(); }
        }
    }

    /// Draw a swapchain's picture into its window, when it is due.
    fn vulkan_show(&self, s: &Swapchain) -> vk::Result {
        if s.paced {
            let mut due = s.due.lock_or_recover();
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            *due = pacing::next_deadline(*due, Instant::now(), pacing::shown_period());
        }
        let Some((w, h)) = self.window_size(s.hwnd) else { return vk::Result::ERROR_SURFACE_LOST_KHR };
        let target = self.shared.window_mgr.lock_or_recover().window_draw_target(s.hwnd);
        self.draw_picture(target, &s.picture, h);
        if (w, h) == (s.picture.width(), s.picture.height()) { vk::Result::SUCCESS } else { vk::Result::SUBOPTIMAL_KHR }
    }

    /// Draw `picture`, its top row first, at the top left of `target`,
    /// which is `height` pels high.
    pub(super) fn draw_picture(&self, target: DrawTarget, picture: &SharedPixmap, height: u32) {
        let (w, h) = (picture.width(), picture.height());
        let Ok(y) = i32::try_from(i64::from(height) - i64::from(h)) else { return };
        let mut pels = vec![0u32; w as usize * h as usize];
        if !pels.chunks_mut(w as usize).zip(0..).all(|(row, top)| picture.read_row(0, top, row)) { return; }
        self.draw_to(target, DrawOp::Pels { x: 0, y, w, h, pels });
    }
}

/// `VkSurfaceCapabilitiesKHR` of a window of this size, its 13 members.
fn capabilities(w: u32, h: u32) -> [u32; 13] {
    let identity = vk::SurfaceTransformFlagsKHR::IDENTITY.as_raw();
    let (w, h) = (w.min(MAX_PIXMAP_DIM), h.min(MAX_PIXMAP_DIM));
    [MIN_IMAGES, MAX_IMAGES, w, h, w, h, w, h, 1, identity, identity, vk::CompositeAlphaFlagsKHR::OPAQUE.as_raw(), USAGE.as_raw()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_capabilities_are_the_structures_members() {
        assert_eq!(size_of_val(&capabilities(1, 1)), size_of::<vk::SurfaceCapabilitiesKHR>());
        let c = capabilities(640, 480);
        let at = |offset: usize| c[offset / 4];
        use vk::SurfaceCapabilitiesKHR as C;
        assert_eq!((at(offset_of!(C, current_extent)), at(offset_of!(C, current_extent) + 4)), (640, 480));
        assert_eq!(at(offset_of!(C, max_image_count)), MAX_IMAGES);
        assert_eq!(at(offset_of!(C, supported_usage_flags)), USAGE.as_raw());
        assert_eq!(at(offset_of!(C, supported_composite_alpha)), vk::CompositeAlphaFlagsKHR::OPAQUE.as_raw());
    }

    /// A thread that looks whether a picture is there goes on at once while
    /// another waits for that picture.
    #[test]
    fn a_look_does_not_wait_for_another_threads_wait() {
        let l = Loader::new_mock();
        let s = Swapchain {
            hwnd: 1, picture: SharedPixmap::create(1, 1).unwrap(), paced: false,
            due: Mutex::new(Instant::now()), showing: Mutex::new(()), is_late: AtomicBool::new(true),
        };
        std::thread::scope(|scope| {
            let held = s.showing.lock_or_recover();
            let look = scope.spawn(|| l.vulkan_finish(1, &s, Duration::ZERO));
            let began = Instant::now();
            while !look.is_finished() && began.elapsed() < Duration::from_secs(5) { std::thread::sleep(Duration::from_millis(1)); }
            let is_free = look.is_finished();
            drop(held);
            assert!(is_free && matches!(look.join().unwrap(), Ok(None)));
        });
        assert!(s.is_late.load(Ordering::Acquire), "looked at again after the next wait");
    }

    /// The picture's top row is the target's top one, whatever is higher.
    #[test]
    fn a_picture_is_drawn_from_the_top_left() {
        use crate::gui::surface::Surface;
        let l = Loader::new_mock();
        let picture = SharedPixmap::create(2, 2).unwrap();
        assert!(picture.write_row(0, 0, &[0xFF00_0001, 2]) && picture.write_row(0, 1, &[3, 4]));
        for height in [3u32, 2, 1] {
            let (hbm, surface) = {
                let mut wm = l.shared.window_mgr.lock_or_recover();
                let hbm = wm.create_bitmap(Surface::new(3, height), 24, 1);
                (hbm, wm.bitmaps[&hbm].surface.clone())
            };
            l.draw_picture(DrawTarget::Bitmap(hbm), &picture, height);
            let s = surface.lock().unwrap();
            let top = height as i32 - 1;
            assert_eq!((s.pel(0, top), s.pel(1, top)), (Some(1), Some(2)), "{height}");
            if height > 1 { assert_eq!((s.pel(0, top - 1), s.pel(1, top - 1)), (Some(3), Some(4)), "{height}"); }
        }
    }
}
