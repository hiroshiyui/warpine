// SPDX-License-Identifier: GPL-3.0-or-later

//! The graphics process's use of the host's Vulkan (ADR-0217), through
//! `ash`. The only part of it with `unsafe`: a Vulkan call trusts its
//! handles and structures. The handles here come from this module's own
//! table alone, which knows each one's kind; the structures are built here
//! from checked messages. What a program may still do wrong within
//! Vulkan's own rules is between it and the driver, in this process, which
//! holds nothing of a guest's.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::sync::OnceLock;

use ash::vk;

use super::proto::{Call, Handle, NewInstance, Reply};

/// The newest Vulkan programs are offered.
pub const API_CAP: u32 = vk::API_VERSION_1_3;
/// The most objects one client has at a time.
const MAX_OBJECTS: usize = 65_536;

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

/// What a client's handle stands for.
enum Object {
    Instance(ash::Instance),
    PhysicalDevice { instance: Handle, device: vk::PhysicalDevice },
}

/// One client's objects, by the handles it was given.
#[derive(Default)]
pub struct Client {
    objects: BTreeMap<Handle, Object>,
    last: Handle,
}

fn failed(e: vk::Result) -> Reply { Reply::Result(e.as_raw()) }

/// The bytes of a structure Vulkan filled.
fn bytes_of<T: Copy>(v: &T) -> Reply {
    // SAFETY: `v` is a live value of `size_of::<T>()` bytes. The callers
    // pass Vulkan's plain output structures, filled over zeroed memory
    // (`Default`), so their padding is initialized too.
    Reply::Bytes(unsafe { std::slice::from_raw_parts(std::ptr::from_ref(v).cast::<u8>(), size_of::<T>()) }.to_vec())
}

impl Client {
    fn add(&mut self, object: Object) -> Handle {
        self.last += 1;
        self.objects.insert(self.last, object);
        self.last
    }

    fn instance(&self, handle: Handle) -> Option<&ash::Instance> {
        match self.objects.get(&handle)? { Object::Instance(i) => Some(i), _ => None }
    }

    /// A physical device, with its instance.
    fn physical(&self, handle: Handle) -> Option<(&ash::Instance, vk::PhysicalDevice)> {
        match self.objects.get(&handle)? {
            Object::PhysicalDevice { instance, device } => Some((self.instance(*instance)?, *device)),
            _ => None,
        }
    }

    /// Run `call`; `None` when it names no object of the client's.
    pub fn run(&mut self, call: Call) -> Option<Reply> {
        let makes = matches!(call, Call::CreateInstance(_) | Call::PhysicalDevices { .. });
        if makes && self.objects.len() >= MAX_OBJECTS { return Some(failed(vk::Result::ERROR_TOO_MANY_OBJECTS)); }
        Some(match call {
            Call::InstanceVersion => {
                let Some(entry) = entry() else { return Some(failed(vk::Result::ERROR_INITIALIZATION_FAILED)) };
                // SAFETY: a call without arguments of the program's.
                match unsafe { entry.try_enumerate_instance_version() } {
                    Ok(v) => Reply::Number(v.unwrap_or(vk::API_VERSION_1_0).min(API_CAP)),
                    Err(e) => failed(e),
                }
            }
            Call::CreateInstance(new) => match create_instance(&new) {
                Ok(i) => Reply::Handle(self.add(Object::Instance(i))),
                Err(e) => failed(e),
            },
            Call::DestroyInstance { instance } => {
                self.instance(instance)?;
                self.destroy_instance(instance);
                Reply::Result(0)
            }
            Call::PhysicalDevices { instance } => {
                // SAFETY: a live instance of this client's.
                match unsafe { self.instance(instance)?.enumerate_physical_devices() } {
                    Ok(found) => Reply::Handles(found.into_iter().map(|d| self.physical_handle(instance, d)).collect()),
                    Err(e) => failed(e),
                }
            }
            Call::DeviceProperties { device } => {
                let (instance, device) = self.physical(device)?;
                // SAFETY: a physical device of that live instance.
                bytes_of(&unsafe { instance.get_physical_device_properties(device) })
            }
        })
    }

    /// The handle of `device`: the same one each time it is asked for.
    fn physical_handle(&mut self, of: Handle, found: vk::PhysicalDevice) -> Handle {
        let known = self.objects.iter().find(|(_, o)| matches!(o, Object::PhysicalDevice { instance, device } if *instance == of && *device == found));
        match known { Some((h, _)) => *h, None => self.add(Object::PhysicalDevice { instance: of, device: found }) }
    }

    /// Destroy an instance and forget its physical devices, which are its.
    fn destroy_instance(&mut self, handle: Handle) {
        self.objects.retain(|_, o| !matches!(o, Object::PhysicalDevice { instance, .. } if *instance == handle));
        if let Some(Object::Instance(i)) = self.objects.remove(&handle) {
            // SAFETY: a live instance, taken out of the table: nothing
            // names it, or what it held, again.
            unsafe { i.destroy_instance(None); }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let instances: Vec<Handle> = self.objects.iter().filter(|(_, o)| matches!(o, Object::Instance(_))).map(|(h, _)| *h).collect();
        for i in instances { self.destroy_instance(i); }
    }
}

fn create_instance(new: &NewInstance) -> Result<ash::Instance, vk::Result> {
    let entry = entry().ok_or(vk::Result::ERROR_INITIALIZATION_FAILED)?;
    let text = |t: &Option<String>| t.as_ref().map(|t| CString::new(t.replace('\0', "")).unwrap_or_default());
    let (application, engine) = (text(&new.application), text(&new.engine));
    let mut info = vk::ApplicationInfo::default().application_version(new.application_version).engine_version(new.engine_version)
        .api_version(new.api_version.min(API_CAP));
    if let Some(name) = &application { info = info.application_name(name); }
    if let Some(name) = &engine { info = info.engine_name(name); }
    let create = vk::InstanceCreateInfo::default().application_info(&info);
    // SAFETY: the structures and the texts they point at live past the call.
    unsafe { entry.create_instance(&create, None) }
}

/// A device in words, for `--gpu-check`, from its `VkPhysicalDeviceProperties`.
pub fn describe(properties: &[u8]) -> Option<String> {
    let version = u32::from_le_bytes(properties.get(..4)?.try_into().ok()?);
    let name = properties.get(std::mem::offset_of!(vk::PhysicalDeviceProperties, device_name)..)?.get(..vk::MAX_PHYSICAL_DEVICE_NAME_SIZE)?;
    let name = CStr::from_bytes_until_nul(name).ok()?.to_string_lossy();
    Some(format!("{name}: Vulkan {}.{}.{}", vk::api_version_major(version), vk::api_version_minor(version), vk::api_version_patch(version)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_the_client_was_not_given_is_refused() {
        let mut c = Client::default();
        assert_eq!(c.run(Call::DestroyInstance { instance: 0 }), None);
        assert_eq!(c.run(Call::PhysicalDevices { instance: 1 }), None);
        assert_eq!(c.run(Call::DeviceProperties { device: u64::MAX }), None);
    }
}
