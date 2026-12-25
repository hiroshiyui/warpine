// SPDX-License-Identifier: GPL-3.0-or-later

//! Vulkan through a process of its own (ADR-0217): no process that runs a
//! guest loads a graphics driver. A guest's process sends its calls
//! ([`proto`], [`client`]) to the session's graphics process ([`server`]),
//! which alone opens the GPU and runs them on the host's driver
//! ([`vulkan`]). A driver that crashes or hangs takes that process with it
//! and no guest: its calls answer `VK_ERROR_DEVICE_LOST`, and the next
//! instance starts a new one.

pub mod client;
pub mod proto;
pub mod server;
pub mod vulkan;
mod wire;

/// `warpine --gpu-server <services dir> <address>`: the session's graphics process.
pub const SERVER_SWITCH: &str = "--gpu-server";
/// `warpine --gpu-check`: what a program finds here, one device a line,
/// confined as a program without drives is.
pub const CHECK_SWITCH: &str = "--gpu-check";
/// `off`: programs get no Vulkan.
pub const GPU_ENV: &str = "WARPINE_GPU";

/// Whether programs may use the GPU (`value` of [`GPU_ENV`]).
pub fn enabled_by(value: Option<&std::ffi::OsStr>) -> bool {
    !crate::sandbox::disabled_by(value)
}

/// `--gpu-check`: the devices the graphics process of the session whose
/// services directory is `dir` finds, or why there are none; the exit code.
pub fn check(dir: &std::path::Path) -> i32 {
    if !enabled_by(std::env::var_os(GPU_ENV).as_deref()) {
        eprintln!("warpine: no Vulkan: {GPU_ENV}=off");
        return 1;
    }
    match client::open(dir).and_then(|link| devices(&link)) {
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

fn devices(link: &client::GpuLink) -> std::io::Result<Vec<String>> {
    use proto::{Call, Reply};
    let failed = |what: &str, reply: Reply| std::io::Error::other(format!("{what}: {reply:?}"));
    let instance = match link.call(Call::CreateInstance(proto::NewInstance { api_version: vulkan::API_CAP, ..Default::default() })) {
        Reply::Handle(h) => h,
        other => return Err(failed("vkCreateInstance", other)),
    };
    let found = match link.call(Call::PhysicalDevices { instance }) {
        Reply::Handles(found) => found,
        other => return Err(failed("vkEnumeratePhysicalDevices", other)),
    };
    let names = found.into_iter().map(|device| match link.call(Call::DeviceProperties { device }) {
        Reply::Bytes(b) => vulkan::describe(&b).ok_or_else(|| std::io::Error::other("no VkPhysicalDeviceProperties")),
        other => Err(failed("vkGetPhysicalDeviceProperties", other)),
    }).collect();
    link.call(Call::DestroyInstance { instance });
    names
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
