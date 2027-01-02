// SPDX-License-Identifier: GPL-3.0-or-later

//! The graphics process's use of the host's Vulkan (ADR-0217), through
//! `ash`. With [`super::dispatch`], with [`super::memory`] for what is mapped, the only part of it with `unsafe`: a
//! Vulkan call trusts its handles and structures. The handles here come
//! from this module's own table alone, which knows each one's kind and
//! owner; the structures are what [`super::layout`] made from the message.
//! What a program may still do wrong within Vulkan's own rules (an object
//! ended while it is in use, a null pointer that may not be one) is between
//! it and the driver: this process is that program's alone (`server.rs`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::CStr;
use std::mem::offset_of;
use std::os::fd::OwnedFd;
use std::sync::OnceLock;

use ash::vk::{self, Handle as _};
use sha2::{Digest, Sha256};

use super::dispatch::{self, Functions};
use super::layout::{self, Call, Elem, Kind, Many, Param, Rebuilt, Ret};
use super::memory::{DeviceMemory, Pages};
use super::offered;
use super::proto::{Handle, MAX_OUTPUTS};
use super::sharing::{self, How, Sharing};
use super::swapchain::{presents, Finished, Swapchain};
use super::tables;

/// The newest Vulkan programs are offered.
pub const API_CAP: u32 = vk::API_VERSION_1_3;
/// The most objects one client has at a time.
const MAX_OBJECTS: usize = 65_536;
/// The most pipeline caches' data that is known again.
const MAX_CACHES: usize = 65_536;

/// The extensions a program may name, which are Warpine's to give: none of
/// them reaches the driver.
pub const INSTANCE_EXTENSIONS: &[(&CStr, u32)] = &[(c"VK_KHR_surface", 25), (c"VK_WRP_pm_surface", 1)];
/// (Revision 68: the calls for device groups came with 69.)
pub const DEVICE_EXTENSIONS: &[(&CStr, u32)] = &[(c"VK_KHR_swapchain", 68)];

/// `vkCreatePMSurfaceWRP` (ADR-0217), which Khronos' registry lacks. The
/// program's side reads its structure: a window is nothing here.
static CREATE_PM_SURFACE: Call = Call {
    ordinal: 39, name: "vkCreatePMSurfaceWRP", ret: Ret::Result,
    params: &[Param::Handle(Kind::INSTANCE), Param::Nothing, Param::Nothing, Param::Out(Elem::Handle(Kind::SURFACE_KHR), Many::One)],
};
/// One swapchain's part of `vkQueuePresentKHR`: the queue, the semaphores it
/// waits for, the swapchain and its image. `VK_NOT_READY`, with nothing
/// done, while the one before is still copied. Its ordinal is past the module's
/// (`STUB_AREA_SIZE`), so no program can call it.
pub static PRESENT: Call = Call {
    ordinal: 2000, name: "present", ret: Ret::Result,
    params: &[Param::Handle(Kind::QUEUE), Param::Value, Param::In(Elem::Handle(Kind::SEMAPHORE), Many::Argument(1)),
              Param::Handle(Kind::SWAPCHAIN_KHR), Param::Value],
};
/// Whether a swapchain's copy has ended, asked for some nanoseconds:
/// `VK_SUCCESS`, and its picture is there to show; `VK_NOT_READY`, there is
/// none; `VK_TIMEOUT`, not yet. (The swapchain is no handle of the tables':
/// another thread may have ended it, which is no error.)
pub static PRESENTED: Call = Call { ordinal: 2005, name: "presented", ret: Ret::Result, params: &[Param::Value, Param::Value] };
/// A program's mapped memory (`memory.rs`): its size and whether it is
/// coherent, two words, or an error when it cannot be mapped. Shared memory
/// (`sharing.rs`) comes along, each time it is asked for.
pub static MAP_MEMORY: Call = Call {
    ordinal: 2001, name: "map", ret: Ret::Result,
    params: &[Param::Handle(Kind::DEVICE_MEMORY), Param::Out(Elem::Bytes(16), Many::One)],
};
/// What a program changed in it (`changes.rs`).
pub static WRITE_MEMORY: Call = Call {
    ordinal: 2002, name: "write", ret: Ret::Nothing,
    params: &[Param::Handle(Kind::DEVICE_MEMORY), Param::Value, Param::In(Elem::Bytes(1), Many::Argument(1))],
};
/// What a device may have written from an offset to another, or all there
/// is (1). Its outputs
/// are no tables': where that goes on, 8 bytes, and [`DeviceMemory::read`]'s.
pub static READ_MEMORY: Call = Call {
    ordinal: 2003, name: "read", ret: Ret::Result,
    params: &[Param::Handle(Kind::DEVICE_MEMORY), Param::Value, Param::Value, Param::Value],
};
/// Have a fence signalled when a queue, or every queue of a device, has
/// done what it was given: a wait for them that is asked in parts, as what
/// ends it may be the program's to do (a timeline semaphore's signal). Its
/// outputs are the device's handle and the fences', which are the
/// program's side's to destroy, those made before an error too.
pub static IDLE: Call = Call { ordinal: 2004, name: "idle", ret: Ret::Result, params: &[Param::Value] };
/// The most bytes [`READ_MEMORY`] brings.
const MAX_READ: usize = MAX_OUTPUTS - 8;
/// The most bytes of pictures a program's swapchains have together: three
/// of the largest and as much again.
const MAX_SWAPCHAIN_BYTES: u64 = 4 << 30;

/// The host's Vulkan loader library.
const LOADER: &CStr = c"libvulkan.so.1";

/// The host's Vulkan loader, or `None` where there is none.
fn entry() -> Option<&'static ash::Entry> {
    static ENTRY: OnceLock<Option<ash::Entry>> = OnceLock::new();
    ENTRY.get_or_init(|| {
        let found = load();
        if found.is_none() { log::warn!("[gpu] no Vulkan here: {} was not found", LOADER.to_string_lossy()); }
        found
    }).as_ref()
}

fn load() -> Option<ash::Entry> {
    // SAFETY: both names are C strings. The library is the host's own,
    // whose initialization it vouches for, and is never unloaded.
    let get = unsafe {
        let library = libc::dlopen(LOADER.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if library.is_null() { return None; }
        libc::dlsym(library, c"vkGetInstanceProcAddr".as_ptr())
    };
    if get.is_null() { return None; }
    // SAFETY: the loader's `vkGetInstanceProcAddr` has this type by the
    // Vulkan specification, and is not null.
    let get_instance_proc_addr = unsafe { std::mem::transmute::<*mut libc::c_void, vk::PFN_vkGetInstanceProcAddr>(get) };
    // SAFETY: it answers with functions of the types their names have.
    Some(unsafe { ash::Entry::from_static_fn(ash::StaticFn { get_instance_proc_addr }) })
}

/// The calls Khronos' registry does not have.
static OWN_CALLS: [&Call; 7] = [&CREATE_PM_SURFACE, &PRESENT, &MAP_MEMORY, &WRITE_MEMORY, &READ_MEMORY, &IDLE, &PRESENTED];

/// The call at `ordinal`.
pub fn call(ordinal: u32) -> Option<&'static Call> {
    if let Some(own) = OWN_CALLS.iter().find(|c| c.ordinal == ordinal) { return Some(own); }
    tables::CALLS.binary_search_by_key(&ordinal, |c| c.ordinal).ok().map(|i| &tables::CALLS[i])
}

/// The ordinal of `name`.
pub fn ordinal(name: &str) -> Option<u32> {
    if name == CREATE_PM_SURFACE.name { return Some(CREATE_PM_SURFACE.ordinal); }
    tables::CALLS.iter().find(|c| c.name == name).map(|c| c.ordinal)
}

/// What a client's handle stands for.
#[derive(Clone, Copy)]
struct Object {
    kind: Kind,
    /// The driver's handle.
    raw: u64,
    /// What it belongs to; 0 for an instance.
    parent: Handle,
    writes: Writes,
    /// An image that keeps to memory no program maps (`sharing.rs`).
    is_apart: bool,
}

/// Where a device's work may write, of a buffer or an image that is bound.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writes {
    No,
    /// In its own memory.
    Its,
    /// Anywhere after where it is bound: its planes are bound apart.
    After,
}

/// What a device may write to: buffers with one of these usages, and every
/// image.
const WRITTEN: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
    vk::BufferUsageFlags::TRANSFER_DST.as_raw() | vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
    | vk::BufferUsageFlags::STORAGE_TEXEL_BUFFER.as_raw() | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS.as_raw());

/// What this module keeps of what a call made, beside its handle.
#[derive(Default)]
struct Kept {
    pages: Option<Pages>,
    is_apart: bool,
}

/// What a call came to: its result and its outputs.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Done {
    pub value: u64,
    pub outputs: Vec<u8>,
}

/// One client's objects, by the handles it was given.
pub struct Client {
    objects: BTreeMap<Handle, Object>,
    instances: HashMap<Handle, ash::Instance>,
    devices: HashMap<Handle, ash::Device>,
    /// The family of each queue given, by the driver's handle.
    families: HashMap<u64, u32>,
    /// The digests of the pipeline caches' data given to the client.
    caches: HashSet<[u8; 32]>,
    /// A queue of each device and its family, which clears images and
    /// signals that one was taken.
    signalling: HashMap<Handle, (vk::Queue, u32)>,
    swapchains: HashMap<Handle, Swapchain>,
    /// The devices whose driver works in memory of this process's.
    sharing: HashMap<Handle, Sharing>,
    memories: HashMap<Handle, DeviceMemory>,
    next: Handle,
    /// Memory that goes with the next answer: a swapchain's picture, or
    /// what a program maps.
    pub passing: Option<OwnedFd>,
}

/// Whether a handle of `kind` may be null.
fn may_be_null(kind: Kind) -> bool {
    !matches!(kind, Kind::INSTANCE | Kind::PHYSICAL_DEVICE | Kind::DEVICE | Kind::QUEUE | Kind::COMMAND_BUFFER)
}

fn value(r: vk::Result) -> u64 { r.as_raw() as i64 as u64 }

/// `call`'s answer when it did nothing but fail.
fn failed(call: &Call, r: &Rebuilt, e: vk::Result) -> Done {
    Done { value: value(e), outputs: layout::answer(call, r, &mut |_, _| 0) }
}

impl Client {
    /// Past every handle given out so far.
    pub fn next(&self) -> Handle { self.next }

    /// A client whose handles begin at `first`.
    pub fn new(first: Handle) -> Client {
        Client {
            objects: BTreeMap::new(), instances: HashMap::new(), devices: HashMap::new(), families: HashMap::new(), caches: HashSet::new(),
            signalling: HashMap::new(), swapchains: HashMap::new(), sharing: HashMap::new(), memories: HashMap::new(), next: first.max(1), passing: None,
        }
    }

    fn resolve(&self, kind: Kind, handle: Handle) -> Option<u64> {
        if handle == 0 { return may_be_null(kind).then_some(0); }
        self.objects.get(&handle).filter(|o| o.kind == kind).map(|o| o.raw)
    }

    /// As [`Self::resolve`], for one call, whose objects are all of one
    /// device: `device`, once the first of them said which. One of another
    /// is unknown to it. (A surface is an instance's, and nothing of the
    /// driver's.)
    fn of_one_device(&self, device: &std::cell::Cell<Option<Option<Handle>>>, kind: Kind, handle: Handle) -> Option<u64> {
        let raw = self.resolve(kind, handle)?;
        if handle == 0 || kind == Kind::SURFACE_KHR { return Some(raw); }
        let of = self.owner(handle, Kind::DEVICE);
        let first = device.get().unwrap_or(of);
        device.set(Some(first));
        (first == of).then_some(raw)
    }

    /// What `handle` is or belongs to that is of `kind`.
    fn owner(&self, handle: Handle, kind: Kind) -> Option<Handle> {
        let mut at = handle;
        loop {
            let o = self.objects.get(&at)?;
            if o.kind == kind { return Some(at); }
            at = o.parent;
        }
    }

    fn functions(&self, of: Handle) -> Functions<'_> {
        Functions {
            instance: self.owner(of, Kind::INSTANCE).and_then(|i| self.instances.get(&i)),
            device: self.owner(of, Kind::DEVICE).and_then(|d| self.devices.get(&d)),
        }
    }

    /// Run call `ordinal`; `None` when it is no message of that call, or
    /// names no object of the client's: the client goes.
    pub fn run(&mut self, ordinal: u32, arguments: &[u8]) -> Option<Done> {
        let call = call(ordinal)?;
        let device = std::cell::Cell::new(None);
        let mut r = layout::rebuild(call, arguments, &|kind, handle| self.of_one_device(&device, kind, handle))?;
        if ordinal == READ_MEMORY.ordinal {
            let outputs = self.memories.get(&r.named.first()?.1)?.read(r.args[1]..r.args[2], r.args[3] != 0, MAX_READ)?;
            return Some(Done { value: 0, outputs });
        }
        if ordinal == IDLE.ordinal {
            let (handles, result) = self.idle(*r.args.first()?)?;
            return Some(Done { value: value(result), outputs: handles.iter().flat_map(|h| h.to_le_bytes()).collect() });
        }
        // An object of any kind, by a number that says which.
        if matches!(call.name, "vkSetPrivateData" | "vkGetPrivateData") {
            let raw = self.resolve(Kind::from_raw(r.args[1] as i32), r.args[2])?;
            // (A swapchain is none of the driver's.)
            if raw == 0 { return Some(failed(call, &r, vk::Result::ERROR_OUT_OF_HOST_MEMORY)); }
            r.args[2] = raw;
        }
        let of = r.named.first().map_or(0, |n| n.1);
        // A swapchain's images end with it.
        if r.ended.iter().any(|&h| self.is_swapchains(h)) { return None; }
        let makes = call.params.iter().any(|p| matches!(p, Param::Out(Elem::Handle(_), _)));
        if makes && self.objects.len() >= MAX_OBJECTS { return Some(failed(call, &r, vk::Result::ERROR_TOO_MANY_OBJECTS)); }

        let room = (call.name == "vkGetPipelineCacheData").then(|| r.input(2).first().copied()).flatten();

        if call.name == "vkCreatePipelineCache" { self.check_cache(&r); }
        if call.name == "vkAllocateMemory" && self.is_more_than_there_is(of, &r) {
            return Some(failed(call, &r, vk::Result::ERROR_OUT_OF_DEVICE_MEMORY));
        }

        let mut kept = Kept::default();
        let done = match call.name {
            "vkAllocateMemory" => self.allocate(ordinal, of, &r, &mut kept),
            "vkCreateBuffer" | "vkCreateImage" => self.create(call, of, &r, &mut kept),
            "vkGetDeviceBufferMemoryRequirements" | "vkGetDeviceImageMemoryRequirements" => self.ask_device(call, of, &r),
            "vkFlushMappedMemoryRanges" | "vkInvalidateMappedMemoryRanges" if !self.leave_shared_out(&mut r) => Some(0),
            // SAFETY: `rebuild` made the arguments for this call; the handles
            // are of the table's, live, and of the device `functions` has.
            _ => unsafe { dispatch::run(ordinal, self.functions(of), &r.args) },
        };
        let given = done.is_none();
        let mut result = match done {
            Some(value) => value,
            None => match self.by_hand(call, &mut r)? {
                Ok(value) => value,
                Err(e) => return Some(failed(call, &r, e)),
            },
        };
        if let Some(room) = room {
            let has_data = r.args[3] != 0;
            let mut n = 0;
            if let Some(size) = r.output(0).and_then(|o| o.first_chunk_mut()) {
                result = cut_cache(room, has_data, size, result);
                n = u64::from_le_bytes(*size);
            }
            if has_data && self.caches.len() < MAX_CACHES && let Some(data) = r.output(1).and_then(|o| o.get(..usize::try_from(n).ok()?)) {
                self.caches.insert(Sha256::digest(data).into());
            }
        }
        offered::put_right(call.name, &mut r);
        self.keep_apart(call, &mut r);
        let family = match call.name {
            "vkGetDeviceQueue" => Some(r.args[1] as u32),
            "vkGetDeviceQueue2" => Some(r.input_u32(1, offset_of!(vk::DeviceQueueInfo2, queue_family_index))),
            _ => None,
        };
        if let Some(family) = family && let Some(raw) = r.output(0).and_then(|o| o.first_chunk().copied()) {
            self.families.insert(u64::from_le_bytes(raw), family);
        }
        for h in std::mem::take(&mut r.ended) { self.forget(h); }
        // A call that failed made nothing, but of some pipelines one may
        // have failed alone.
        let made = (result as i64) >= 0 || matches!(call.name, "vkCreateGraphicsPipelines" | "vkCreateComputePipelines");
        let outputs = layout::answer(call, &r, &mut |kind, raw| match (made, given) {
            (false, _) => 0,
            // `by_hand` gives the client's own handles.
            (true, true) => raw,
            (true, false) => self.register(kind, raw, &r.named),
        });
        if made { self.note(call, &r, kept); }
        Some(Done { value: result, outputs })
    }

    /// The kinds of memory `device` has.
    fn memory_kinds(&self, device: Handle) -> Option<vk::PhysicalDeviceMemoryProperties> {
        let physical = self.objects.get(&self.objects.get(&device)?.parent)?.raw;
        let instance = self.functions(device).instance?;
        // SAFETY: the device's physical device, of that instance.
        Some(unsafe { instance.get_physical_device_memory_properties(vk::PhysicalDevice::from_raw(physical)) })
    }

    /// Whether `vkAllocateMemory` asks `device` for more than the heap of
    /// that type of memory holds. No driver has to refuse it: lavapipe gives
    /// it, and then the address -1 for where it is mapped.
    fn is_more_than_there_is(&self, device: Handle, r: &Rebuilt) -> bool {
        use vk::MemoryAllocateInfo as Info;
        let size = r.input(1).get(offset_of!(Info, allocation_size) / 8).copied().unwrap_or(0);
        let kind = r.input_u32(1, offset_of!(Info, memory_type_index)) as usize;
        self.memory_kinds(device).is_some_and(|kinds| kinds.memory_types_as_slice().get(kind)
            .and_then(|t| kinds.memory_heaps_as_slice().get(t.heap_index as usize)).is_some_and(|heap| size > heap.size))
    }

    /// `vkAllocateMemory`: of memory this process has, where that can be.
    fn allocate(&self, ordinal: u32, of: Handle, r: &Rebuilt, kept: &mut Kept) -> Option<u64> {
        let info: *mut vk::MemoryAllocateInfo = std::ptr::with_exposed_provenance_mut(r.args[1] as usize);
        // SAFETY: as in `run`.
        let run = || unsafe { dispatch::run(ordinal, self.functions(of), &r.args) };
        if let Some(sharing) = self.sharing.get(&of) && !info.is_null() {
            let held = self.memories.values().filter_map(DeviceMemory::shared).fold((0, 0), |(n, all), bytes| (n + 1, all + bytes));
            // SAFETY: `rebuild` made the structure and all it names, which
            // nobody else has now; the device is live.
            let shared = unsafe { sharing.pages(&*info, held).map(|p| (sharing::importing(info, &p, run), p)) };
            if let Some((done, pages)) = shared && done.is_some_and(|v| v as i64 >= 0) {
                kept.pages = Some(pages);
                return done;
            }
        }
        run()
    }

    /// `vkCreateBuffer` and `vkCreateImage`: for memory that is shared,
    /// where that can be.
    fn create(&self, call: &Call, of: Handle, r: &Rebuilt, kept: &mut Kept) -> Option<u64> {
        // SAFETY: as in `run`.
        let run = || unsafe { dispatch::run(call.ordinal, self.functions(of), &r.args) };
        let is_image = call.name == "vkCreateImage";
        let how = match self.sharing.get(&of) {
            None => How::Plain,
            Some(_) if !is_image => How::Shared,
            Some(s) => self.how(s, of, std::ptr::with_exposed_provenance(r.args[1] as usize)),
        };
        kept.is_apart = how == How::Apart;
        let info: *mut vk::BaseOutStructure = std::ptr::with_exposed_provenance_mut(r.args[1] as usize);
        if how != How::Shared || info.is_null() { return run(); }
        // SAFETY: `rebuild` made the structure and all it names, which
        // nobody else has now.
        let made = unsafe { sharing::for_sharing(info, is_image, run) };
        // (What a driver refuses to make so it may make otherwise.)
        if made.is_some_and(|v| (v as i64) < 0) { run() } else { made }
    }

    /// What a buffer or an image that is not made yet will need: asked for
    /// as [`Self::create`] makes it.
    fn ask_device(&self, call: &Call, of: Handle, r: &Rebuilt) -> Option<u64> {
        // (Where both structures have it: after their `pNext`.)
        const _: () = assert!(offset_of!(vk::DeviceImageMemoryRequirements, p_create_info) == offset_of!(vk::DeviceBufferMemoryRequirements, p_create_info));
        // SAFETY: as in `run`.
        let run = || unsafe { dispatch::run(call.ordinal, self.functions(of), &r.args) };
        let is_image = call.name == "vkGetDeviceImageMemoryRequirements";
        let info = r.input(1).get(offset_of!(vk::DeviceImageMemoryRequirements, p_create_info) / 8).copied().unwrap_or(0) as usize;
        let how = match self.sharing.get(&of) {
            None => How::Plain,
            Some(_) if !is_image => How::Shared,
            Some(s) => self.how(s, of, std::ptr::with_exposed_provenance(info)),
        };
        if how != How::Shared || info == 0 { return run(); }
        // SAFETY: as in `create`.
        unsafe { sharing::for_sharing(std::ptr::with_exposed_provenance_mut(info), is_image, run) }
    }

    /// Take shared memory out of the ranges to flush or invalidate: the
    /// driver does not know it to be mapped, and it is coherent. Whether
    /// any is left.
    fn leave_shared_out(&self, r: &mut Rebuilt) -> bool {
        let shared: Vec<u64> = self.memories.iter().filter(|(_, m)| m.shared().is_some()).filter_map(|(h, _)| Some(self.objects.get(h)?.raw)).collect();
        let at: *mut vk::MappedMemoryRange = std::ptr::with_exposed_provenance_mut(r.args[2] as usize);
        if shared.is_empty() || at.is_null() { return true; }
        // SAFETY: `rebuild` made an array of as many structures there,
        // which nobody else has now.
        let ranges = unsafe { std::slice::from_raw_parts_mut(at, r.args[1] as u32 as usize) };
        let mut n = 0;
        for i in 0..ranges.len() {
            if shared.contains(&ranges[i].memory.as_raw()) { continue; }
            ranges[n] = ranges[i];
            n += 1;
        }
        r.args[1] = n as u64;
        n > 0
    }

    /// How `device` makes an image of `info`, which `rebuild` made or is
    /// null.
    fn how(&self, sharing: &Sharing, device: Handle, info: *const vk::ImageCreateInfo) -> How {
        let physical = self.objects.get(&device).and_then(|d| self.objects.get(&d.parent)).map_or(0, |p| p.raw);
        let Some(instance) = self.functions(device).instance.filter(|_| !info.is_null()) else { return How::Plain };
        // SAFETY: the caller's word; the device's own physical device.
        unsafe { sharing.image(instance, vk::PhysicalDevice::from_raw(physical), &*info) }
    }

    /// Images that are kept apart are offered no memory that is shared.
    fn keep_apart(&self, call: &Call, r: &mut Rebuilt) {
        use vk::{DeviceImageMemoryRequirements as Asked, MemoryRequirements as Needs, MemoryRequirements2 as Needs2};
        let Some(&(_, device)) = r.named.first() else { return };
        let Some(sharing) = self.sharing.get(&device) else { return };
        let is_apart = match call.name {
            "vkGetImageMemoryRequirements" | "vkGetImageMemoryRequirements2" => r.named.get(1).and_then(|n| self.objects.get(&n.1)).is_some_and(|o| o.is_apart),
            "vkGetDeviceImageMemoryRequirements" => {
                let info = r.input(1).get(offset_of!(Asked, p_create_info) / 8).copied().unwrap_or(0);
                self.how(sharing, device, std::ptr::with_exposed_provenance(info as usize)) == How::Apart
            }
            _ => false,
        };
        if !is_apart { return; }
        let change = |b: &mut [u8], at: usize| if let Some(v) = b.get_mut(at..).and_then(|b| b.first_chunk_mut::<4>()) {
            *v = sharing.apart(u32::from_le_bytes(*v)).to_le_bytes();
        };
        if call.name == "vkGetImageMemoryRequirements" {
            if let Some(b) = r.output(0) { change(b, offset_of!(Needs, memory_type_bits)); }
            return;
        }
        // (From after its `pNext`.)
        let at = offset_of!(Needs2, memory_requirements) - 16 + offset_of!(Needs, memory_type_bits);
        r.filled(|s_type, b| if s_type == vk::StructureType::MEMORY_REQUIREMENTS_2 { change(b, at); });
    }

    /// Let a pipeline cache begin with data only when it came from here: a
    /// driver reads what it once compiled nearly unchecked, and a program
    /// could have made it up. Any other begins empty, as with data of
    /// another driver's.
    fn check_cache(&self, r: &Rebuilt) {
        let info: *mut vk::PipelineCacheCreateInfo = std::ptr::with_exposed_provenance_mut(r.args[1] as usize);
        if info.is_null() { return; }
        // SAFETY: `rebuild` made the structure and the data it names, which
        // nobody else has now.
        unsafe {
            let (at, n) = ((*info).p_initial_data.cast::<u8>(), (*info).initial_data_size);
            if at.is_null() || !self.caches.contains(&<[u8; 32]>::from(Sha256::digest(std::slice::from_raw_parts(at, n)))) {
                (*info).p_initial_data = std::ptr::null();
                (*info).initial_data_size = 0;
            }
        }
    }

    /// [`IDLE`] for `of`, a queue or a device. `None`: it is neither.
    fn idle(&mut self, of: Handle) -> Option<(Vec<Handle>, vk::Result)> {
        let device = self.owner(of, Kind::DEVICE)?;
        let queues: Vec<u64> = self.objects.iter().filter(|(h, o)| o.kind == Kind::QUEUE && (**h == of || o.parent == of)).map(|(_, o)| o.raw).collect();
        if of != device && queues.is_empty() { return None; }
        let mut handles = vec![device];
        for queue in queues {
            let d = self.devices.get(&device)?;
            // SAFETY: a live device and a queue of it; one client's calls all
            // run on this thread. The fence is destroyed by its handle, or
            // here when nothing will signal it.
            let made = unsafe {
                d.create_fence(&vk::FenceCreateInfo::default(), None).and_then(|fence| {
                    d.queue_submit(vk::Queue::from_raw(queue), &[], fence).map(|()| fence).inspect_err(|_| d.destroy_fence(fence, None))
                })
            };
            match made {
                Ok(fence) => handles.push(self.add(Kind::FENCE, fence.as_raw(), device)),
                Err(e) => return Some((handles, e)),
            }
        }
        Some((handles, vk::Result::SUCCESS))
    }

    /// Keep what the calls on memory need to know of a call that succeeded.
    fn note(&mut self, call: &Call, r: &Rebuilt, kept: Kept) {
        // (What a call made was registered last.)
        let last = self.next.saturating_sub(1);
        match call.name {
            "vkAllocateMemory" => self.note_memory(last, r, kept.pages),
            // Its sets end with that, and it lives on.
            "vkResetDescriptorPool" => if let Some(&(_, pool)) = r.named.get(1) {
                self.objects.retain(|_, o| o.kind != Kind::DESCRIPTOR_SET || o.parent != pool);
            },
            "vkCreateBuffer" => {
                let usage = r.input_u32(1, offset_of!(vk::BufferCreateInfo, usage));
                if vk::BufferUsageFlags::from_raw(usage).intersects(WRITTEN) { self.writes(last, Writes::Its); }
            }
            "vkCreateImage" => {
                let flags = vk::ImageCreateFlags::from_raw(r.input_u32(1, offset_of!(vk::ImageCreateInfo, flags)));
                if let Some(o) = self.objects.get_mut(&last) { o.is_apart = kept.is_apart; }
                self.writes(last, if flags.contains(vk::ImageCreateFlags::DISJOINT) { Writes::After } else { Writes::Its });
            }
            "vkBindBufferMemory" | "vkBindImageMemory" => self.note_bound(r, &[r.args[3]]),
            // (Both structures have their offset in the same place.)
            "vkBindBufferMemory2" | "vkBindImageMemory2" => {
                let offsets: Vec<u64> = r.input(2).chunks(size_of::<vk::BindBufferMemoryInfo>() / 8)
                    .map(|one| one[offset_of!(vk::BindBufferMemoryInfo, memory_offset) / 8]).collect();
                self.note_bound(r, &offsets);
            }
            _ => {}
        }
    }

    fn writes(&mut self, object: Handle, writes: Writes) {
        if let Some(o) = self.objects.get_mut(&object) { o.writes = writes; }
    }

    fn note_memory(&mut self, handle: Handle, r: &Rebuilt, pages: Option<Pages>) {
        use vk::MemoryAllocateInfo as Info;
        let Some(&Object { kind: Kind::DEVICE_MEMORY, raw, parent, .. }) = self.objects.get(&handle) else { return };
        let (Some(types), Some(device)) = (self.memory_kinds(parent), self.functions(handle).device) else { return };
        let mut flags = types.memory_types.map(|t| t.property_flags);
        offered::offer_types(&mut flags);
        let flags = flags.get(r.input_u32(1, offset_of!(Info, memory_type_index)) as usize).copied().unwrap_or_default();
        let size = r.input(1).get(offset_of!(Info, allocation_size) / 8).copied().unwrap_or(0);
        // SAFETY: the device just allocated it, so large and of that type;
        // `forget` drops this.
        let made = unsafe { DeviceMemory::new(device, vk::DeviceMemory::from_raw(raw), size, flags, pages) };
        self.memories.insert(handle, made);
    }

    /// A call bound buffers or images to memory, at `offsets`.
    fn note_bound(&mut self, r: &Rebuilt, offsets: &[u64]) {
        let bound: Vec<Handle> = r.named.iter().skip(1).map(|n| n.1).collect();
        for (pair, &offset) in bound.chunks(2).zip(offsets) {
            let &[object, memory] = pair else { continue };
            let Some(o) = self.objects.get(&object).copied().filter(|o| o.writes != Writes::No) else { continue };
            let Some(device) = self.functions(object).device else { continue };
            // SAFETY: a live buffer or image of that device; its planes, if
            // it has any, were not made to be bound apart.
            let size = unsafe {
                match (o.writes, o.kind) {
                    (Writes::After, _) => u64::MAX,
                    (_, Kind::BUFFER) => device.get_buffer_memory_requirements(vk::Buffer::from_raw(o.raw)).size,
                    _ => device.get_image_memory_requirements(vk::Image::from_raw(o.raw)).size,
                }
            };
            if let Some(m) = self.memories.get_mut(&memory) { m.is_written(offset..offset.saturating_add(size)); }
        }
    }

    /// The calls that make or end what this module keeps itself. `None`: no
    /// such call.
    fn by_hand(&mut self, call: &Call, r: &mut Rebuilt) -> Option<Result<u64, vk::Result>> {
        Some(match call.name {
            "vkEnumerateInstanceVersion" => {
                let version = match entry().map(loader_version) {
                    Some(Ok(v)) => v.min(API_CAP),
                    Some(Err(e)) => return Some(Err(e)),
                    None => return Some(Err(vk::Result::ERROR_INITIALIZATION_FAILED)),
                };
                r.output(0)?.get_mut(..4)?.copy_from_slice(&version.to_le_bytes());
                Ok(0)
            }
            "vkCreateInstance" => {
                let info: *const vk::InstanceCreateInfo = std::ptr::with_exposed_provenance(r.args[0] as usize);
                if info.is_null() { return None; }
                // SAFETY: `rebuild` made the structure and all it names.
                let made = unsafe { create_instance(&*info) };
                made.map(|i| {
                    let raw = i.handle().as_raw();
                    let handle = self.add(Kind::INSTANCE, raw, 0);
                    self.instances.insert(handle, i);
                    self.hand_back(r, handle)
                })
            }
            "vkCreateDevice" => {
                let info: *const vk::DeviceCreateInfo = std::ptr::with_exposed_provenance(r.args[1] as usize);
                if info.is_null() { return None; }
                let physical = r.named.first()?.1;
                let instance = self.functions(physical).instance?;
                // SAFETY: `rebuild` made the structure and all it names; the
                // physical device is that instance's.
                let made = unsafe { create_device(instance, vk::PhysicalDevice::from_raw(r.args[0]), &*info) };
                made.map(|(d, sharing)| {
                    let raw = d.handle().as_raw();
                    let handle = self.add(Kind::DEVICE, raw, physical);
                    // SAFETY: as above; the device has that queue.
                    if let Some(q) = unsafe { first_queue(&d, &*info) } { self.signalling.insert(handle, q); }
                    self.devices.insert(handle, d);
                    if let Some(s) = sharing { self.sharing.insert(handle, s); }
                    self.hand_back(r, handle)
                })
            }
            // `forget` does the rest.
            "vkDestroyInstance" | "vkDestroyDevice" | "vkDestroySurfaceKHR" | "vkDestroySwapchainKHR" => Ok(0),
            "vkCreatePMSurfaceWRP" => {
                let instance = r.named.first()?.1;
                let handle = self.add(Kind::SURFACE_KHR, 0, instance);
                Ok(self.hand_back(r, handle))
            }
            "vkGetPhysicalDeviceSurfaceSupportKHR" => {
                let instance = self.functions(r.named.first()?.1).instance?;
                // SAFETY: a physical device of that instance's.
                let families = unsafe { instance.get_physical_device_queue_family_properties(vk::PhysicalDevice::from_raw(r.args[0])) };
                let can = families.get(r.args[1] as u32 as usize).is_some_and(|f| presents(f.queue_flags));
                r.output(0)?.get_mut(..4)?.copy_from_slice(&u32::from(can).to_le_bytes());
                Ok(0)
            }
            "vkCreateSwapchainKHR" => {
                let info: *const vk::SwapchainCreateInfoKHR = std::ptr::with_exposed_provenance(r.args[1] as usize);
                if info.is_null() { return None; }
                // The one it takes the place of gives no image any more,
                // whatever comes of this.
                if let Some(old) = r.named.iter().find(|n| n.0 == Kind::SWAPCHAIN_KHR && n.1 != 0)
                    && let Some(s) = self.swapchains.get_mut(&old.1) { s.retire(); }
                let owner = r.named.first()?.1;
                let physical = self.objects.get(&self.objects.get(&owner)?.parent)?.raw;
                let (instance, device) = (self.functions(owner).instance?, self.devices.get(&owner)?);
                let Some(&queue) = self.signalling.get(&owner) else { return Some(Err(vk::Result::ERROR_INITIALIZATION_FAILED)) };
                let room = MAX_SWAPCHAIN_BYTES.saturating_sub(self.swapchains.values().map(Swapchain::bytes).sum());
                // SAFETY: `rebuild` made the structure and all it names; the
                // device was made from that physical device, of that instance.
                let made = unsafe { Swapchain::new(instance, vk::PhysicalDevice::from_raw(physical), device, queue, &*info, room, self.sharing.get(&owner)) };
                made.map(|s| {
                    let handle = self.add(Kind::SWAPCHAIN_KHR, 0, owner);
                    for i in s.images() { self.add(Kind::IMAGE, i.as_raw(), handle); }
                    self.passing = s.picture();
                    self.swapchains.insert(handle, s);
                    self.hand_back(r, handle)
                })
            }
            "vkGetSwapchainImagesKHR" => {
                let swapchain = r.named.get(1)?.1;
                let images: Vec<Handle> = self.objects.iter().filter(|(_, o)| o.kind == Kind::IMAGE && o.parent == swapchain).map(|(h, _)| *h).collect();
                let room = u32::from_le_bytes(*r.output(0)?.first_chunk()?) as usize;
                let come = match r.output(1) {
                    None => images.len(),
                    Some(out) => {
                        let come = images.len().min(room);
                        for (to, h) in out.as_chunks_mut::<8>().0.iter_mut().zip(&images[..come]) { *to = h.to_le_bytes(); }
                        come
                    }
                };
                r.output(0)?.get_mut(..4)?.copy_from_slice(&(come as u32).to_le_bytes());
                Ok(value(if come < images.len() { vk::Result::INCOMPLETE } else { vk::Result::SUCCESS }))
            }
            "vkAcquireNextImageKHR" => {
                let (device, swapchain) = (r.named.first()?.1, r.named.get(1)?.1);
                let (semaphore, fence) = (vk::Semaphore::from_raw(r.args[3]), vk::Fence::from_raw(r.args[4]));
                let Some(&(queue, _)) = self.signalling.get(&device) else { return Some(Err(vk::Result::ERROR_INITIALIZATION_FAILED)) };
                let s = self.swapchains.get_mut(&swapchain)?;
                // SAFETY: live objects of the device's; one client's calls
                // all run on this thread.
                match unsafe { s.acquire(self.devices.get(&device)?, queue, semaphore, fence) } {
                    Ok(Some(i)) => {
                        r.output(0)?.get_mut(..4)?.copy_from_slice(&i.to_le_bytes());
                        Ok(0)
                    }
                    // The program's side waits, if it is to.
                    Ok(None) => Err(vk::Result::TIMEOUT),
                    Err(e) => Err(e),
                }
            }
            "map" => match self.memories.get(&r.named.first()?.1) {
                Some(m) if m.can_be_mapped() => {
                    self.passing = m.share();
                    let said = [m.size, u64::from(m.coherent)];
                    r.output(0)?.get_mut(..16)?.copy_from_slice(bytemuck::cast_slice(&said));
                    Ok(0)
                }
                _ => Err(vk::Result::ERROR_MEMORY_MAP_FAILED),
            },
            "write" => {
                let n = r.args[1] as u32 as usize;
                let changes = bytemuck::cast_slice::<u64, u8>(r.input(2)).get(..n)?;
                self.memories.get(&r.named.first()?.1)?.write(changes)?;
                Ok(0)
            }
            "present" => {
                let device = self.owner(r.named.first()?.1, Kind::DEVICE)?;
                let swapchain = r.named.iter().find(|n| n.0 == Kind::SWAPCHAIN_KHR)?.1;
                let family = *self.families.get(&r.args[0])?;
                let waits: Vec<vk::Semaphore> = r.input(2).iter().take(r.args[1] as u32 as usize).map(|&s| vk::Semaphore::from_raw(s)).collect();
                if waits.contains(&vk::Semaphore::null()) { return None; }
                let s = self.swapchains.get_mut(&swapchain)?;
                // SAFETY: as above; that what signals the semaphores was
                // submitted is the program's to see to, as with any driver.
                unsafe { s.present(self.devices.get(&device)?, vk::Queue::from_raw(r.args[0]), family, &waits, r.args[4] as u32) }
                    .map(|done| value(if done { vk::Result::SUCCESS } else { vk::Result::NOT_READY }))
            }
            "presented" => {
                let Some(s) = self.swapchains.get_mut(&r.args[0]) else { return Some(Ok(value(vk::Result::NOT_READY))) };
                let device = self.devices.get(&self.objects.get(&r.args[0])?.parent)?;
                // SAFETY: the swapchain's device, which is live.
                unsafe { s.finish(device, r.args[1]) }.map(|f| value(match f {
                    Finished::Picture => vk::Result::SUCCESS,
                    Finished::Nothing => vk::Result::NOT_READY,
                    Finished::NotYet => vk::Result::TIMEOUT,
                }))
            }
            _ => return None,
        })
    }

    /// Whether `handle` is an image of a swapchain's.
    fn is_swapchains(&self, handle: Handle) -> bool {
        self.objects.get(&handle).is_some_and(|o| self.objects.get(&o.parent).is_some_and(|p| p.kind == Kind::SWAPCHAIN_KHR))
    }

    /// Give `handle`, made here, back as the call's last output: a number
    /// of the client's already.
    fn hand_back(&self, r: &mut Rebuilt, handle: Handle) -> u64 {
        if let Some(out) = r.output(0) { out[..8].copy_from_slice(&handle.to_le_bytes()); }
        0
    }

    fn add(&mut self, kind: Kind, raw: u64, parent: Handle) -> Handle {
        let handle = self.next;
        self.next += 1;
        self.objects.insert(handle, Object { kind, raw, parent, writes: Writes::No, is_apart: false });
        handle
    }

    /// The handle of an object a call gave, whose arguments named `named`.
    fn register(&mut self, kind: Kind, raw: u64, named: &[(Kind, Handle)]) -> Handle {
        let parent = tables::parent(kind).and_then(|p| named.iter().rev().find(|n| n.0 == p)).or(named.first()).map_or(0, |n| n.1);
        // These are asked for, not made: the same handle each time.
        if matches!(kind, Kind::PHYSICAL_DEVICE | Kind::QUEUE)
            && let Some((h, _)) = self.objects.iter().find(|(_, o)| o.kind == kind && o.raw == raw && o.parent == parent) { return *h; }
        self.add(kind, raw, parent)
    }

    /// Whether `handle` belongs to `to`.
    fn belongs(&self, handle: Handle, to: Handle) -> bool {
        let mut at = handle;
        while let Some(o) = self.objects.get(&at) {
            if o.parent == to { return true; }
            at = o.parent;
        }
        false
    }

    /// Take `handle` and all that belongs to it out of the table; a device
    /// or an instance ends here, with what the program left of it.
    fn forget(&mut self, handle: Handle) {
        let Some(object) = self.objects.get(&handle).copied() else { return };
        // (Most kinds own nothing.)
        let owns = matches!(object.kind, Kind::INSTANCE | Kind::PHYSICAL_DEVICE | Kind::DEVICE | Kind::COMMAND_POOL | Kind::DESCRIPTOR_POOL | Kind::SWAPCHAIN_KHR);
        let mut below: Vec<Handle> = if !owns { Vec::new() } else {
            self.objects.range(handle + 1..).map(|(h, _)| *h).filter(|&h| self.belongs(h, handle)).collect()
        };
        // The youngest first: nothing outlives what it was made from.
        below.reverse();
        match object.kind {
            Kind::DEVICE => {
                let Some(device) = self.devices.remove(&handle) else { return };
                // SAFETY: a live device of this client's, whose calls all
                // run on this thread.
                let _ = unsafe { device.device_wait_idle() };
                self.signalling.remove(&handle);
                self.sharing.remove(&handle);
                for h in &below {
                    let o = self.objects[h];
                    if o.kind == Kind::QUEUE { self.families.remove(&o.raw); }
                    if let Some(mut s) = self.swapchains.remove(h) {
                        // SAFETY: the device's, which is idle.
                        unsafe { s.destroy(&device); }
                    }
                    // (Its images, younger, are still in the table here.)
                    if self.is_swapchains(*h) { continue; }
                    let Some(ender) = dispatch::ender(o.kind) else { continue };
                    let f = Functions { instance: None, device: Some(&device) };
                    // SAFETY: a live object of the device, which is idle;
                    // it leaves the table below.
                    unsafe { dispatch::run(ender, f, &[object.raw, o.raw, 0]); }
                }
                // SAFETY: a live device with nothing left of it.
                unsafe { device.destroy_device(None); }
            }
            Kind::INSTANCE => {
                let devices: Vec<Handle> = below.iter().copied().filter(|h| self.devices.contains_key(h)).collect();
                for d in devices { self.forget(d); }
                let Some(instance) = self.instances.remove(&handle) else { return };
                // SAFETY: a live instance whose devices are gone.
                unsafe { instance.destroy_instance(None); }
            }
            Kind::SWAPCHAIN_KHR => if let Some(mut s) = self.swapchains.remove(&handle) {
                let Some(device) = self.devices.get(&object.parent) else { return };
                // SAFETY: a live swapchain of that live device's. The
                // program has done with its images; the program's side saw
                // to it that what is done here has ended, or gave up.
                unsafe {
                    if s.is_busy() { let _ = device.device_wait_idle(); }
                    s.destroy(device);
                }
            },
            _ => {}
        }
        for h in below.into_iter().chain([handle]) {
            self.objects.remove(&h);
            self.memories.remove(&h);
        }
    }
}

/// Whether every extension of a list is one of `known`.
///
/// # Safety
///
/// `list` names `n` strings, or `n` is 0.
unsafe fn all_known(n: u32, list: *const *const std::ffi::c_char, known: &[(&CStr, u32)]) -> bool {
    if n == 0 || list.is_null() { return n == 0; }
    // SAFETY: the caller's word.
    unsafe { std::slice::from_raw_parts(list, n as usize) }.iter()
        .all(|&name| !name.is_null() && known.iter().any(|k| k.0 == unsafe { CStr::from_ptr(name) }))
}

/// # Safety
///
/// `asked` and all it points at are valid.
unsafe fn create_instance(asked: &vk::InstanceCreateInfo) -> Result<ash::Instance, vk::Result> {
    let entry = entry().ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
    if asked.enabled_layer_count != 0 { return Err(vk::Result::ERROR_LAYER_NOT_PRESENT); }
    // SAFETY: the caller's word, here and below.
    if !unsafe { all_known(asked.enabled_extension_count, asked.pp_enabled_extension_names, INSTANCE_EXTENSIONS) } {
        return Err(vk::Result::ERROR_EXTENSION_NOT_PRESENT);
    }
    let mut application = unsafe { asked.p_application_info.as_ref() }.copied().unwrap_or_default();
    // (A program that names none, or 0, asks for 1.0. It gets 1.1 where
    // there is that: `sharing.rs` needs it.)
    let least = loader_version(entry)?.min(vk::API_VERSION_1_1);
    application.api_version = application.api_version.clamp(least, API_CAP);
    let info = vk::InstanceCreateInfo { p_next: asked.p_next, ..vk::InstanceCreateInfo::default().application_info(&application) };
    // SAFETY: `info`, `application` and the caller's `p_next` chain live for the call.
    unsafe { entry.create_instance(&info, None) }
}

/// The Vulkan of the host's loader.
fn loader_version(entry: &ash::Entry) -> Result<u32, vk::Result> {
    // SAFETY: a call without arguments.
    Ok(unsafe { entry.try_enumerate_instance_version() }?.unwrap_or(vk::API_VERSION_1_0))
}

/// # Safety
///
/// `physical` is one of `instance`'s, `asked` and all it points at valid.
unsafe fn create_device(instance: &ash::Instance, physical: vk::PhysicalDevice, asked: &vk::DeviceCreateInfo) -> Result<(ash::Device, Option<Sharing>), vk::Result> {
    // SAFETY: the caller's word, here and below.
    if !unsafe { all_known(asked.enabled_extension_count, asked.pp_enabled_extension_names, DEVICE_EXTENSIONS) } {
        return Err(vk::Result::ERROR_EXTENSION_NOT_PRESENT);
    }
    // A device's layers are not looked at since Vulkan 1.0.13.
    let shares = entry().is_some_and(|e| loader_version(e).is_ok_and(|v| v >= vk::API_VERSION_1_1)) && unsafe { Sharing::is_offered(instance, physical) };
    let names = [sharing::EXTENSION.as_ptr()];
    let info = vk::DeviceCreateInfo {
        enabled_extension_count: u32::from(shares), pp_enabled_extension_names: names.as_ptr(), ..*asked
    };
    // SAFETY: `info` and the names it points to live for the call; `physical`
    // is the instance's own.
    let device = unsafe { instance.create_device(physical, &info, None) }?;
    // SAFETY: the device was made from this instance and physical device,
    // with the extension `sharing` uses.
    let sharing = shares.then(|| unsafe { Sharing::new(instance, physical, &device) });
    Ok((device, sharing))
}

/// The first queue `device` was made with that any queue call takes, and its family.
///
/// # Safety
///
/// `asked` is what the device was made of.
unsafe fn first_queue(device: &ash::Device, asked: &vk::DeviceCreateInfo) -> Option<(vk::Queue, u32)> {
    if asked.p_queue_create_infos.is_null() { return None; }
    // SAFETY: the caller's word.
    let queues = unsafe { std::slice::from_raw_parts(asked.p_queue_create_infos, asked.queue_create_info_count as usize) };
    let of = queues.iter().find(|q| q.flags.is_empty() && q.queue_count > 0)?;
    // SAFETY: the device was made with a queue of that family.
    Some((unsafe { device.get_device_queue(of.queue_family_index, 0) }, of.queue_family_index))
}

/// A device in words, for `--gpu-check`, from its `VkPhysicalDeviceProperties`.
pub fn describe(properties: &[u8]) -> Option<String> {
    let version = u32::from_le_bytes(properties.get(..4)?.try_into().ok()?);
    let name = properties.get(std::mem::offset_of!(vk::PhysicalDeviceProperties, device_name)..)?.get(..vk::MAX_PHYSICAL_DEVICE_NAME_SIZE)?;
    let name = CStr::from_bytes_until_nul(name).ok()?.to_string_lossy();
    Some(format!("{name}: Vulkan {}.{}.{}", vk::api_version_major(version), vk::api_version_minor(version), vk::api_version_patch(version)))
}

/// A pipeline cache is at most as large as an answer: its `size` says so to
/// a program that asks, and what such a room holds is all of it. (A program
/// that asks until nothing is missing would ask for ever.) The part a driver
/// gives is a cache of its own. The call's result.
fn cut_cache(room: u64, has_data: bool, size: &mut [u8; 8], result: u64) -> u64 {
    let most = layout::MAX_OUT as u64;
    if !has_data { *size = u64::from_le_bytes(*size).min(most).to_le_bytes(); }
    if has_data && room == most && result == value(vk::Result::INCOMPLETE) { value(vk::Result::SUCCESS) } else { result }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_pipeline_cache_is_all_there_once_an_answer_is_full() {
        let (most, incomplete, success) = (layout::MAX_OUT as u64, value(vk::Result::INCOMPLETE), value(vk::Result::SUCCESS));
        let cut = |room, has_data, size: u64, result| {
            let mut size = size.to_le_bytes();
            let r = cut_cache(room, has_data, &mut size, result);
            (u64::from_le_bytes(size), r)
        };
        assert_eq!(cut(0, false, 3 * most, success), (most, success));
        assert_eq!(cut(0, false, 100, success), (100, success));
        assert_eq!(cut(most, true, most - 7, incomplete), (most - 7, success));
        assert_eq!(cut(50, true, 40, incomplete), (40, incomplete), "the program's own room");
    }

    /// A call's objects are of one device; a handle that may be ignored is a
    /// null one when it is another's.
    #[test]
    fn a_handle_of_another_device_is_unknown() {
        let mut c = Client::new(1);
        let instance = c.add(Kind::INSTANCE, 100, 0);
        let (one, two) = (c.add(Kind::DEVICE, 101, instance), c.add(Kind::DEVICE, 102, instance));
        let (mine, others) = (c.add(Kind::PIPELINE, 103, one), c.add(Kind::PIPELINE, 104, two));
        let seen = |known: u64| {
            let device = std::cell::Cell::new(None);
            [one, known].map(|h| c.of_one_device(&device, if h == one { Kind::DEVICE } else { Kind::PIPELINE }, h))
        };
        assert_eq!(seen(mine), [Some(101), Some(103)]);
        assert_eq!(seen(others), [Some(101), None]);
        assert_eq!(seen(0), [Some(101), Some(0)]);
    }

    #[test]
    fn a_handle_the_client_was_not_given_is_refused() {
        let mut c = Client::new(5);
        let mut run = |name: &str, handles: &[u64]| {
            let data: Vec<u8> = handles.iter().flat_map(|h| h.to_le_bytes()).collect();
            c.run(ordinal(name).unwrap(), &data)
        };
        assert_eq!(run("vkDestroyInstance", &[0]), None, "a dispatchable handle is never null");
        assert_eq!(run("vkDestroyInstance", &[5]), None);
        assert_eq!(run("vkQueueWaitIdle", &[1]), None);
        assert_eq!(run("vkDestroyFence", &[1, 0]), None, "no device");
        assert_eq!(c.run(u32::MAX, &[]), None, "no such call");
    }

    #[test]
    fn the_calls_are_found_by_their_ordinals() {
        assert!(tables::CALLS.is_sorted_by_key(|c| c.ordinal));
        for c in tables::CALLS { assert_eq!(call(c.ordinal).map(|f| f.name), Some(c.name)); }
    }
}
