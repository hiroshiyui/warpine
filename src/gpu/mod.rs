// SPDX-License-Identifier: GPL-3.0-or-later

//! Vulkan through a process of its own (ADR-0217): no process that runs a
//! guest loads a graphics driver. A guest's process sends its calls
//! ([`layout`], [`proto`], [`client`]) to its graphics process
//! ([`server`]), which alone opens the GPU and runs them on the host's
//! driver ([`vulkan`]). What each call passes is generated from Khronos'
//! registry ([`tables`], [`dispatch`]). A driver that crashes or hangs takes
//! that process with it and no program: its calls answer
//! `VK_ERROR_DEVICE_LOST`, and its next instance starts a new one.

pub mod changes;
pub mod client;
pub mod dispatch;
pub mod gl;
pub mod gles;
pub mod layout;
pub mod memory;
pub mod offered;
pub mod proto;
pub mod server;
pub mod shared;
pub mod sharing;
pub mod swapchain;
// Some members it names are deprecated, and programs have them.
#[allow(deprecated)]
pub mod tables;
pub mod vulkan;

/// `warpine --gpu-server`: a program's graphics process.
pub const SERVER_SWITCH: &str = "--gpu-server";
/// `warpine --gpu-check`: what a program finds here, one device a line,
/// confined as a program without drives is.
pub const CHECK_SWITCH: &str = "--gpu-check";
/// The most devices [`check`] lists.
const MOST_LISTED: u32 = 32;
/// `off`: programs get no Vulkan.
pub const GPU_ENV: &str = "WARPINE_GPU";

/// Whether programs may use the GPU (`value` of [`GPU_ENV`]).
pub fn enabled_by(value: Option<&std::ffi::OsStr>) -> bool {
    !crate::sandbox::disabled_by(value)
}

/// `--gpu-check`: the devices a graphics process finds, or why there are
/// none; the exit code.
pub fn check() -> i32 {
    if !enabled_by(std::env::var_os(GPU_ENV).as_deref()) {
        eprintln!("warpine: no Vulkan: {GPU_ENV}=off");
        return 1;
    }
    match client::open(1).and_then(|link| devices(&link)) {
        Ok(devices) => {
            for d in &devices { println!("{d}"); }
            i32::from(devices.is_empty())
        }
        Err(e) => {
            eprintln!("warpine: no Vulkan: {e}");
            1
        }
    }
}

/// The devices, by the calls a program would make, whose memory is a
/// buffer here.
fn devices(link: &client::GpuLink) -> std::io::Result<Vec<String>> {
    use layout::{Buffer, Memory};
    let memory = Buffer::new(8192);
    let call = |name: &str, args: &[u64]| -> std::io::Result<()> {
        let gone = || std::io::Error::other(format!("{name}: the graphics process is gone"));
        let call = vulkan::ordinal(name).and_then(vulkan::call).ok_or_else(gone)?;
        let (data, outputs) = layout::gather(call, args, &memory).map_err(|_| gone())?;
        let reply = link.call_for_reply(call.ordinal, &data).ok_or_else(gone)?;
        let value = reply.answer.value as i64;
        if value < 0 { return Err(std::io::Error::other(format!("{name}: VkResult {value}"))); }
        layout::scatter(&outputs, &reply.outputs, &memory).ok_or_else(gone)
    };
    // Where things are in it: a VkInstanceCreateInfo (or a device's
    // properties), a handle, a number, an array of handles.
    let [info, handle, count, list] = [0x1000, 0x2000, 0x2010, 0x2020].map(|a| a + Buffer::BASE - 0x1000);
    let read = |at: u64| memory.read(at, 8).and_then(|b| b.try_into().ok()).map_or(0, u64::from_le_bytes);
    memory.write(info, &(ash::vk::StructureType::INSTANCE_CREATE_INFO.as_raw() as u64).to_le_bytes());
    call("vkCreateInstance", &[info, 0, handle])?;
    let instance = read(handle);
    memory.write(count, &MOST_LISTED.to_le_bytes());
    call("vkEnumeratePhysicalDevices", &[instance, count, list])?;
    let mut found = Vec::new();
    for i in 0..(read(count) as u32).min(MOST_LISTED) {
        call("vkGetPhysicalDeviceProperties", &[read(list + 8 * u64::from(i)), info])?;
        found.extend(memory.read(info, size_of::<ash::vk::PhysicalDeviceProperties>()).and_then(|p| vulkan::describe(&p)));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    #[test]
    fn off_turns_it_off() {
        use std::ffi::OsStr;
        assert!(super::enabled_by(None) && super::enabled_by(Some(OsStr::new("on"))));
        assert!(!super::enabled_by(Some(OsStr::new("off"))));
    }
}
