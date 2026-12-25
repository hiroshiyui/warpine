// SPDX-License-Identifier: GPL-3.0-or-later
//
// VULKAN: WE programs' Vulkan (ADR-0217), at Warpine's own ordinals
// (`VULKAN_BASE`), linked by name or found by `vkGetInstanceProcAddr`.
//
// The calls run on the host's driver in the program's graphics process
// (`src/gpu`); this module takes a call's arguments from the program by the
// generated tables, sends them and puts what comes back where the program
// wants it. A call without an answer waits for the next one that has one,
// so that a frame's commands take few round trips. What needs no driver is
// answered here: the extensions and layers, and the functions' addresses.
//
// Handles are the graphics process's numbers, those of dispatchable
// objects too (a program only passes them on). Once that process is gone
// every call answers `VK_ERROR_DEVICE_LOST`, until the program makes a new
// instance, whose process gives out other handles.
//
// Warpine's own (unverified): the ordinals; `vkEnumerateInstanceVersion`
// answering 1.0 without a driver; the waits for fences in parts.

use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::constants::{MAGIC_API_BASE, VULKAN_BASE};
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::Loader;
use crate::desktop::transport::Conn;
use crate::gpu::client::{self, GpuLink};
use crate::gpu::layout::{self, Buffer, Call, Kind, Memory, Param, Ret};
use crate::gpu::vulkan;

pub use crate::gpu::vulkan::call;

/// Arguments passed in registers (System V: RDI … R9).
pub const REGISTER_ARGS: usize = 6;
/// The most arguments a call has (`vkCmdWaitEvents`).
pub const NATIVE_ARGS: usize = 11;

/// Where XMM0 is in an XSAVE area, and how far apart these registers are
/// (Intel's manual, volume 1, 13.4.2).
const XMM0: usize = 160;
const XMM_SIZE: usize = 16;

/// The arguments of a call that takes a `float` (System V: each kind in its
/// own registers) from the general registers and an XSAVE area. No such call
/// has any on the stack.
pub fn with_floats(call: &Call, general: &[u64; REGISTER_ARGS], xsave: &[u8]) -> [u64; NATIVE_ARGS] {
    let (mut args, mut general) = ([0; NATIVE_ARGS], general.iter());
    let mut floats = xsave.get(XMM0..).unwrap_or_default().chunks(XMM_SIZE);
    for (arg, param) in args.iter_mut().zip(call.params) {
        *arg = match param {
            Param::Float => floats.next().and_then(|x| x.first_chunk()).map_or(0, |x| u64::from(u32::from_le_bytes(*x))),
            _ => general.next().copied().unwrap_or(0),
        };
    }
    args
}

const VK_SUCCESS: i32 = 0;
const VK_NOT_READY: i32 = 1;
const VK_TIMEOUT: i32 = 2;
const VK_EVENT_SET: i32 = 3;
const VK_INCOMPLETE: i32 = 5;
const VK_ERROR_OUT_OF_HOST_MEMORY: i32 = -1;
const VK_ERROR_INITIALIZATION_FAILED: i32 = -3;
const VK_ERROR_DEVICE_LOST: i32 = -4;
const VK_ERROR_LAYER_NOT_PRESENT: i32 = -6;
/// The `timeout` argument of `vkWaitForFences`, `vkAcquireNextImageKHR` and
/// `vkWaitSemaphores`.
const FENCES_TIMEOUT: usize = 4;
const ACQUIRE_TIMEOUT: usize = 2;
const SEMAPHORES_TIMEOUT: usize = 2;
/// The `flags` argument of `vkGetQueryPoolResults`.
const QUERY_FLAGS: usize = 7;
/// How long the graphics process waits for a fence at a time: meanwhile
/// the program's other threads cannot send it what would signal it.
const FIRST_WAIT: Duration = Duration::from_micros(500);
const LONGEST_WAIT: Duration = Duration::from_millis(4);
/// Held while a graphics process starts, so that a program has one.
static OPENING: std::sync::Mutex<()> = std::sync::Mutex::new(());
/// How often a call that needs no object is made before it fails: once more
/// when the graphics process turns out to be gone.
const TRIES: usize = 2;
/// The functions `vkGetInstanceProcAddr` gives without an instance.
const GLOBAL: &[&str] = &["vkCreateInstance", "vkEnumerateInstanceVersion", "vkEnumerateInstanceExtensionProperties",
                          "vkEnumerateInstanceLayerProperties", "vkGetInstanceProcAddr"];

/// A process's Vulkan.
#[derive(Default)]
pub struct VulkanState {
    link: Option<Arc<GpuLink>>,
    /// Whom a package's process asks for links: its anchor.
    asks: Option<Arc<Conn>>,
    /// The windows of the surfaces, and the swapchains (`vulkan_wsi.rs`).
    pub(super) surfaces: HashMap<u64, u32>,
    pub(super) swapchains: HashMap<u64, Arc<super::vulkan_wsi::Swapchain>>,
    /// The memory that was mapped once (`vulkan_memory.rs`), and how many
    /// bindings were made.
    pub(super) memories: HashMap<u64, Arc<std::sync::Mutex<super::vulkan_memory::Mapped>>>,
    pub(super) bindings: u64,
    /// The timeline semaphores' values at which mapped memory was last
    /// brought up to date, after their devices.
    pub(super) counters: HashMap<u64, (u64, u64)>,
    /// The entries of the descriptor update templates (`vulkan_pipelines.rs`).
    pub(super) templates: HashMap<u64, super::vulkan_pipelines::Template>,
    /// Fences of waits that were given up, with their devices.
    left: Vec<(u64, u64)>,
}

/// The calls that tell of a device's work that ended, and the answer that
/// says it did.
const WAITS: &[(&str, i32)] = &[
    ("vkWaitForFences", VK_SUCCESS), ("vkGetFenceStatus", VK_SUCCESS), ("vkQueueWaitIdle", VK_SUCCESS), ("vkDeviceWaitIdle", VK_SUCCESS),
    ("vkGetEventStatus", VK_EVENT_SET), ("vkWaitSemaphores", VK_SUCCESS), ("vkGetSemaphoreCounterValue", VK_SUCCESS),
];

pub(super) fn result(r: i32) -> u64 { r as i64 as u64 }

/// What a 32-bit program's call answers: `VULKAN` is WE programs'.
pub const NOT_FOR_32_BIT: u32 = VK_ERROR_INITIALIZATION_FAILED as u32;

struct ProgramMemory<'a>(&'a Loader);

impl Memory for ProgramMemory<'_> {
    fn read(&self, at: u64, len: usize) -> Option<Vec<u8>> { self.0.read_bytes_at(GuestPtr::wide(at), len) }
    fn text(&self, at: u64) -> Option<Vec<u8>> {
        let mut text = self.0.string_bytes_at(GuestPtr::wide(at))?;
        text.pop();
        Some(text)
    }
    fn write(&self, at: u64, bytes: &[u8]) -> bool { self.0.write_bytes_at(GuestPtr::wide(at), bytes).is_some() }
}

impl Loader {
    /// Call `ordinal` (a module ordinal) of a WE program: RAX.
    pub(crate) fn vulkan_native(&self, ordinal: u32, args: [u64; NATIVE_ARGS]) -> u64 {
        let Some(call) = call(ordinal) else { return 0 };
        let r = self.vulkan_run_native(call, args);
        if WAITS.iter().any(|&(name, ended)| name == call.name && r == result(ended)) {
            // One that asks for a counter again and again hears nothing new
            // of the device's until that has changed.
            let count = (call.name == "vkGetSemaphoreCounterValue").then(|| ProgramMemory(self).read(args[2], 8)).flatten();
            let state = || self.shared.vulkan.lock_or_recover();
            let count = count.and_then(|b| Some(u64::from_le_bytes(b.try_into().ok()?)));
            if count.is_none() || state().counters.get(&args[1]).map(|c| c.1) != count {
                self.vulkan_after_a_wait();
                if let Some(count) = count { state().counters.insert(args[1], (args[0], count)); }
            }
        }
        r
    }

    fn vulkan_run_native(&self, call: &Call, args: [u64; NATIVE_ARGS]) -> u64 {
        let memory = ProgramMemory(self);
        match call.name {
            "vkGetInstanceProcAddr" | "vkGetDeviceProcAddr" => proc_address(call.name, args[0], &memory, args[1]),
            "vkEnumerateInstanceExtensionProperties" => list_extensions(vulkan::INSTANCE_EXTENSIONS, args[0], [args[1], args[2]], &memory),
            "vkEnumerateDeviceExtensionProperties" => list_extensions(vulkan::DEVICE_EXTENSIONS, args[1], [args[2], args[3]], &memory),
            // There are none: a program's layers would run in the graphics
            // process.
            "vkEnumerateInstanceLayerProperties" => list(&[], [args[0], args[1]], &memory),
            "vkEnumerateDeviceLayerProperties" => list(&[], [args[1], args[2]], &memory),
            "vkCreateInstance" => self.vulkan_first(call, &args, &memory).unwrap_or(result(VK_ERROR_INITIALIZATION_FAILED)),
            "vkEnumerateInstanceVersion" => {
                let asked = self.vulkan_first(call, &args, &memory);
                if asked.is_some_and(|r| r as i64 >= 0) { return result(VK_SUCCESS); }
                let version = ash::vk::API_VERSION_1_0;
                result(if memory.write(args[0], &version.to_le_bytes()) { VK_SUCCESS } else { VK_ERROR_OUT_OF_HOST_MEMORY })
            }
            _ => {
                if let Some(rax) = self.vulkan_window_call(call, &args, &memory) { return rax; }
                if let Some(rax) = self.vulkan_memory_call(call, &args, &memory) { return rax; }
                if let Some(rax) = self.vulkan_pipeline_call(call, &args, &memory) { return rax; }
                match call.name {
                    "vkWaitForFences" => self.vulkan_wait(call, args, FENCES_TIMEOUT, &memory, &|| {}),
                    "vkWaitSemaphores" => self.vulkan_wait(call, args, SEMAPHORES_TIMEOUT, &memory, &|| {}),
                    "vkDestroySemaphore" => {
                        self.shared.vulkan.lock_or_recover().counters.remove(&args[1]);
                        self.vulkan_pass(call, &args, &memory)
                    }
                    "vkQueueWaitIdle" | "vkDeviceWaitIdle" => self.vulkan_idle(call, args[0]),
                    "vkGetQueryPoolResults" => self.vulkan_query_results(call, args, &memory),
                    "vkAcquireNextImageKHR" => {
                        let window = self.vulkan_window_state(args[1]);
                        if window.is_err() { return window.unwrap_or_else(result); }
                        match self.vulkan_wait(call, args, ACQUIRE_TIMEOUT, &memory, &|| self.vulkan_show_late()) {
                            r if r == result(VK_TIMEOUT) && args[ACQUIRE_TIMEOUT] == 0 => result(VK_NOT_READY),
                            r if r == result(VK_SUCCESS) => window.unwrap_or(r),
                            r => r,
                        }
                    }
                    _ => self.vulkan_pass(call, &args, &memory),
                }
            }
        }
    }

    /// Give a package's process its Vulkan before its sandbox closes, in
    /// which it can start no graphics process: by its anchor whenever it
    /// asks, or, without one (no namespaces), by one started now, the only
    /// one it gets.
    pub(crate) fn vulkan_before_the_sandbox(&self) {
        if super::inherit::gpu_kept() { return; }
        let asks = std::env::var(client::ASK_FD_ENV).ok().and_then(|text| super::inherit::inherited_socket(&text));
        match asks {
            Some(fd) => self.shared.vulkan.lock_or_recover().asks = Some(Arc::new(Conn::from_fd(fd))),
            None => { self.vulkan_open_link(true); }
        }
    }

    /// The link to the graphics process for a program's call, unless the
    /// program is kept from it.
    pub(super) fn gpu_link(&self) -> Option<Arc<GpuLink>> {
        if super::inherit::gpu_kept() { return None; }
        self.vulkan_open_link(!super::inherit::guest_read_only())
    }

    /// Make a call that names no object, starting the graphics process if
    /// need be; `None` without one.
    fn vulkan_first(&self, call: &Call, args: &[u64], memory: &dyn Memory) -> Option<u64> {
        for _ in 0..TRIES {
            let link = self.gpu_link()?;
            let r = self.vulkan_run(&link, call, args, memory);
            if !link.lost() { return Some(r); }
        }
        None
    }

    /// The link to the graphics process, opened if there is none or it was
    /// lost. `starts`: whether this process may start one itself, as none
    /// inside a package's sandbox can.
    fn vulkan_open_link(&self, starts: bool) -> Option<Arc<GpuLink>> {
        let _opening = OPENING.lock_or_recover();
        let (link, asks) = {
            let state = self.shared.vulkan.lock_or_recover();
            (state.link.clone(), state.asks.clone())
        };
        if let Some(link) = link.clone().filter(|l| !l.lost()) { return Some(link); }
        let first = link.map_or(1, |l| l.next());
        let opened = match asks {
            Some(asks) => client::open_by_anchor(&asks, first),
            None if starts => client::open(first),
            None => Err(std::io::Error::other("out of this process's reach")),
        };
        match opened {
            Ok(link) => {
                let link = Arc::new(link);
                let mut state = self.shared.vulkan.lock_or_recover();
                // What the one before knew is gone; the memory a program
                // mapped stays its own until it gives it back.
                *state = VulkanState {
                    link: Some(link.clone()), asks: state.asks.take(), memories: std::mem::take(&mut state.memories), ..VulkanState::default()
                };
                Some(link)
            }
            Err(e) => {
                log::warn!("[gpu] no graphics process: {e}");
                None
            }
        }
    }

    /// Run `call` in the process its object is of.
    pub(super) fn vulkan_pass(&self, call: &Call, args: &[u64], memory: &dyn Memory) -> u64 {
        match self.vulkan_link_of(call, args[0]) {
            Some(link) => self.vulkan_run(&link, call, args, memory),
            None => lost(call),
        }
    }

    pub(super) fn vulkan_link_of(&self, call: &Call, object: u64) -> Option<Arc<GpuLink>> {
        self.shared.vulkan.lock_or_recover().link.clone().filter(|l| is_of(call, object, l))
    }

    fn vulkan_run(&self, link: &GpuLink, call: &Call, args: &[u64], memory: &dyn Memory) -> u64 {
        self.vulkan_send(link, call, args, memory, |_, _| true)
    }

    /// Run `call`, which makes one object, its only output, for which
    /// `keep` keeps what this side knows of it; it gets the handle and the
    /// memory that came along, and says whether they are of use.
    pub(super) fn vulkan_made(&self, call: &Call, args: &[u64], memory: &dyn Memory,
                              keep: impl FnOnce(&mut VulkanState, u64, Option<OwnedFd>) -> bool) -> u64 {
        let Some(link) = self.vulkan_link_of(call, args[0]) else { return lost(call) };
        self.vulkan_send(&link, call, args, memory, |outputs, fd| {
            // (After the number of its bytes.)
            let Some(handle) = outputs.get(4..12).and_then(|b| b.try_into().ok()).map(u64::from_le_bytes) else { return false };
            keep(&mut self.shared.vulkan.lock_or_recover(), handle, fd)
        })
    }

    /// Send `call` and put its outputs where the program wants them;
    /// `made` hears of a success before.
    fn vulkan_send(&self, link: &GpuLink, call: &Call, args: &[u64], memory: &dyn Memory,
                   made: impl FnOnce(&[u8], Option<OwnedFd>) -> bool) -> u64 {
        let failed = if call.ret == Ret::Result { result(VK_ERROR_OUT_OF_HOST_MEMORY) } else { 0 };
        let (data, outputs) = match layout::gather(call, args, memory) {
            Ok(sent) => sent,
            Err(e) => {
                log::warn!("[gpu] {}: what it points at: {e:?}", call.name);
                return failed;
            }
        };
        if call.is_silent() {
            // What gives much back does so now: a program may make no
            // other call.
            if call.params.iter().any(|p| matches!(p, Param::Ends(Kind::INSTANCE | Kind::DEVICE | Kind::SWAPCHAIN_KHR))) {
                link.call(call.ordinal, &data);
            } else {
                link.queue(call.ordinal, &data);
            }
            return 0;
        }
        let Some(reply) = link.call_for_reply(call.ordinal, &data) else { return lost(call) };
        if reply.answer.value as i64 >= 0 && !made(&reply.outputs, reply.memory) { return failed; }
        if layout::scatter(&outputs, &reply.outputs, memory).is_none() {
            log::warn!("[gpu] {}: its result cannot be written", call.name);
        }
        reply.answer.value
    }

    /// `call`, which waits for a queue or a device, `object`: by waiting for
    /// a fence of each queue.
    fn vulkan_idle(&self, call: &Call, object: u64) -> u64 {
        let Some(link) = self.vulkan_link_of(call, object) else { return lost(call) };
        self.vulkan_end_left_fences();
        let Some(reply) = link.call_for_reply(vulkan::IDLE.ordinal, &object.to_le_bytes()) else { return lost(call) };
        let handles: Vec<u64> = reply.outputs.as_chunks::<8>().0.iter().map(|b| u64::from_le_bytes(*b)).collect();
        let [device, fences @ ..] = &handles[..] else { return reply.answer.value };
        let named = |name: &str| vulkan::ordinal(name).and_then(vulkan::call);
        let (Some(wait), Some(destroy)) = (named("vkWaitForFences"), named("vkDestroyFence")) else { return lost(call) };
        let mut r = reply.answer.value;
        for &fence in fences {
            let one = Buffer::new(8);
            one.write(Buffer::BASE, &fence.to_le_bytes());
            let mut args = [0; NATIVE_ARGS];
            args[..=FENCES_TIMEOUT].copy_from_slice(&[*device, 1, Buffer::BASE, 1, u64::MAX]);
            let waited = self.vulkan_wait(wait, args, FENCES_TIMEOUT, &one, &|| {});
            // Given up: this call is made again, or the program ends.
            if waited == result(VK_TIMEOUT) {
                let from = fences.iter().position(|&f| f == fence).unwrap_or(0);
                self.shared.vulkan.lock_or_recover().left.extend(fences[from..].iter().map(|&f| (*device, f)));
                return waited;
            }
            if waited != result(VK_SUCCESS) { r = waited; }
            self.vulkan_pass(destroy, &[*device, fence, 0], &one);
        }
        r
    }

    /// End the fences of waits given up that are signalled by now.
    fn vulkan_end_left_fences(&self) {
        let left = std::mem::take(&mut self.shared.vulkan.lock_or_recover().left);
        let named = |name: &str| vulkan::ordinal(name).and_then(vulkan::call);
        let (Some(status), Some(destroy)) = (named("vkGetFenceStatus"), named("vkDestroyFence")) else { return };
        for (device, fence) in left {
            if self.vulkan_pass(status, &[device, fence], &ProgramMemory(self)) == result(VK_NOT_READY) {
                self.shared.vulkan.lock_or_recover().left.push((device, fence));
            } else {
                self.vulkan_pass(destroy, &[device, fence, 0], &ProgramMemory(self));
            }
        }
    }

    /// `vkGetQueryPoolResults`: told to wait, it is asked again until all
    /// are there. (With `PARTIAL` a driver has an answer at once.)
    fn vulkan_query_results(&self, call: &Call, mut args: [u64; NATIVE_ARGS], memory: &dyn Memory) -> u64 {
        use ash::vk::QueryResultFlags as Flags;
        let waits = args[QUERY_FLAGS] & u64::from(Flags::WAIT.as_raw()) != 0;
        if waits { args[QUERY_FLAGS] &= !u64::from((Flags::WAIT | Flags::PARTIAL).as_raw()); }
        let mut pause = FIRST_WAIT;
        loop {
            let r = self.vulkan_pass(call, &args, memory);
            if !waits || r != result(VK_NOT_READY) || self.stop_or_restart() { return r; }
            std::thread::sleep(pause);
            pause = (pause * 2).min(LONGEST_WAIT);
        }
    }

    /// A call that waits, a part of the time after another; its argument
    /// `timeout` says how long. `first` runs before each part. Given up for
    /// a signal, the call is made again after it.
    fn vulkan_wait(&self, call: &Call, mut args: [u64; NATIVE_ARGS], timeout: usize, memory: &dyn Memory, first: &dyn Fn()) -> u64 {
        let end = Instant::now().checked_add(Duration::from_nanos(args[timeout]));
        let mut part = FIRST_WAIT;
        loop {
            let left = end.map_or(LONGEST_WAIT, |e| e.saturating_duration_since(Instant::now()));
            args[timeout] = part.min(left).as_nanos() as u64;
            let began = Instant::now();
            first();
            let r = self.vulkan_pass(call, &args, memory);
            if r != result(VK_TIMEOUT) || left.is_zero() || self.stop_or_restart() { return r; }
            if let Some(link) = self.vulkan_link_of(call, args[0]) { link.give_way(); }
            // For a free image the graphics process does not wait.
            std::thread::sleep(part.min(left).saturating_sub(began.elapsed()));
            part = (part * 2).min(LONGEST_WAIT);
        }
    }
}

/// What `call` answers without a graphics process.
fn lost(call: &Call) -> u64 { if call.ret == Ret::Result { result(VK_ERROR_DEVICE_LOST) } else { 0 } }

/// Whether a call's object, its first argument, is one `link` gave out.
fn is_of(call: &Call, first: u64, link: &GpuLink) -> bool {
    !matches!(call.params.first(), Some(Param::Handle(_) | Param::Ends(_))) || first >= link.first
}

/// The address of the function whose name is at `name`: what a program's
/// import of it is, or 0.
fn proc_address(asked: &str, object: u64, memory: &dyn Memory, name: u64) -> u64 {
    let Some(name) = memory.text(name).and_then(|n| String::from_utf8(n).ok()) else { return 0 };
    // Without an instance only what needs none.
    if asked == "vkGetInstanceProcAddr" && object == 0 && !GLOBAL.contains(&name.as_str()) { return 0; }
    // By a device only what is its own.
    let is_devices = |o: u32| call(o).and_then(|c| c.params.first())
        .is_some_and(|p| matches!(p, Param::Handle(Kind::DEVICE | Kind::QUEUE | Kind::COMMAND_BUFFER) | Param::Ends(Kind::DEVICE)));
    vulkan::ordinal(&name).filter(|&o| asked == "vkGetInstanceProcAddr" || is_devices(o)).map_or(0, |o| MAGIC_API_BASE + u64::from(VULKAN_BASE + o))
}

/// Give a list by Vulkan's two-call idiom: `count` (a `uint32_t *`) says how
/// many there is room for, and is told how many there are or came.
pub(super) fn list(items: &[Vec<u8>], [count, array]: [u64; 2], memory: &dyn Memory) -> u64 {
    let fail = result(VK_ERROR_OUT_OF_HOST_MEMORY);
    let there = items.len();
    let Some(room) = memory.read(count, 4).and_then(|b| b.try_into().ok()).map(u32::from_le_bytes) else { return fail };
    let come = if array == 0 { there } else { there.min(room as usize) };
    if array != 0 && come > 0 && !memory.write(array, &items[..come].concat()) { return fail; }
    if !memory.write(count, &(come as u32).to_le_bytes()) { return fail; }
    result(if come < there { VK_INCOMPLETE } else { VK_SUCCESS })
}

/// `VkExtensionProperties` of `known`; there is no layer to ask of (`layer` not null).
fn list_extensions(known: &[(&std::ffi::CStr, u32)], layer: u64, to: [u64; 2], memory: &dyn Memory) -> u64 {
    if layer != 0 { return result(VK_ERROR_LAYER_NOT_PRESENT); }
    let items: Vec<Vec<u8>> = known.iter().map(|(name, version)| {
        let mut one = name.to_bytes().to_vec();
        one.resize(ash::vk::MAX_EXTENSION_NAME_SIZE, 0);
        one.extend_from_slice(&version.to_le_bytes());
        one
    }).collect();
    list(&items, to, memory)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::layout::Buffer;

    const AT: u64 = Buffer::BASE;

    #[test]
    fn a_list_is_given_by_two_calls() {
        let m = Buffer::new(64);
        let items = [vec![1, 2], vec![3, 4], vec![5, 6]];
        let count = |v: u32| assert!(m.write(AT, &v.to_le_bytes()));
        assert_eq!(list(&items, [AT, 0], &m), 0);
        assert_eq!(m.read(AT, 4).unwrap(), [3, 0, 0, 0]);
        count(2);
        assert_eq!(list(&items, [AT, AT + 8], &m), VK_INCOMPLETE as u64);
        assert_eq!((m.read(AT, 4).unwrap(), m.read(AT + 8, 6).unwrap()), (vec![2, 0, 0, 0], vec![1, 2, 3, 4, 0, 0]));
        count(9);
        assert_eq!(list(&items, [AT, AT + 8], &m), 0);
        assert_eq!(m.read(AT, 4).unwrap(), [3, 0, 0, 0]);
        assert_eq!(list(&items, [1, AT], &m) as i64, i64::from(VK_ERROR_OUT_OF_HOST_MEMORY), "no memory");
    }

    #[test]
    fn functions_are_found_by_name() {
        let m = Buffer::new(64);
        let find = |asked, object, name: &[u8]| { m.write(AT, name); proc_address(asked, object, &m, AT) };
        let at = |name| MAGIC_API_BASE + u64::from(VULKAN_BASE + vulkan::ordinal(name).unwrap());
        assert_eq!(find("vkGetInstanceProcAddr", 0, b"vkCreateInstance\0"), at("vkCreateInstance"));
        assert_eq!(find("vkGetInstanceProcAddr", 0, b"vkCreateDevice\0"), 0, "needs an instance");
        assert_eq!(find("vkGetInstanceProcAddr", 5, b"vkCreateDevice\0"), at("vkCreateDevice"));
        assert_eq!(find("vkGetDeviceProcAddr", 5, b"vkNoSuchThing\0"), 0);
        assert_eq!(find("vkGetDeviceProcAddr", 5, b"vkQueueSubmit\0"), at("vkQueueSubmit"));
        for of_the_instance in [&b"vkCreateInstance\0"[..], b"vkCreateDevice\0", b"vkEnumeratePhysicalDevices\0"] {
            assert_eq!(find("vkGetDeviceProcAddr", 5, of_the_instance), 0);
        }
    }

    /// Floats and the rest are counted apart, each in its own registers.
    #[test]
    fn floats_come_in_their_own_registers() {
        let bias = Call { ordinal: 0, name: "", ret: Ret::Nothing, params: &[Param::Value, Param::Float, Param::Value, Param::Float] };
        let mut xsave = vec![0xEE; 4096];
        xsave[XMM0..XMM0 + 4].copy_from_slice(&1.5f32.to_le_bytes());
        xsave[XMM0 + XMM_SIZE..][..4].copy_from_slice(&(-2f32).to_le_bytes());
        let args = with_floats(&bias, &[7, 8, 9, 10, 11, 12], &xsave);
        assert_eq!(args[..5], [7, u64::from(1.5f32.to_bits()), 8, u64::from((-2f32).to_bits()), 0]);
        assert_eq!(with_floats(&bias, &[7; REGISTER_ARGS], &[])[1], 0, "a backend without them");
    }

    /// Without a link, as after the graphics process ended, a call that
    /// returns a result says the device is lost.
    #[test]
    fn without_a_process_the_device_is_lost() {
        let l = Loader::new_mock();
        let run = |name: &str| l.vulkan_native(vulkan::ordinal(name).unwrap(), [1; NATIVE_ARGS]) as i64;
        assert_eq!(run("vkQueueWaitIdle"), i64::from(VK_ERROR_DEVICE_LOST));
        assert_eq!(run("vkWaitForFences"), i64::from(VK_ERROR_DEVICE_LOST));
        assert_eq!(run("vkDestroyDevice"), 0);
    }

    #[test]
    fn every_call_has_room_for_its_arguments_and_a_row() {
        for c in crate::gpu::tables::CALLS {
            assert!(c.params.len() <= NATIVE_ARGS, "{}", c.name);
            let row = super::super::api_registry::find(VULKAN_BASE + c.ordinal).unwrap_or_else(|| panic!("{} has no row", c.name));
            assert_eq!((row.module, row.name, usize::from(row.argc)), ("VULKAN", c.name, c.params.len()));
        }
    }
}
