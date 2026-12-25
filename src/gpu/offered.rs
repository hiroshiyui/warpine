// SPDX-License-Identifier: GPL-3.0-or-later

//! What a program is told a device can do (ADR-0217), where that is not
//! what the driver says: no newer version than the calls it is offered, no
//! sparse resources, whose call it has not, and of the memory types only
//! those worth mapping.
//!
//! The structures are bytes here, as they go back; those of Vulkan 1.1 and
//! later have the same after their `pNext`.

use std::mem::offset_of;

use ash::vk;

use super::layout::Rebuilt;
use super::vulkan::API_CAP;

fn change(b: &mut [u8], at: usize, f: impl FnOnce(u32) -> u32) {
    if let Some(v) = b.get_mut(at..).and_then(|b| b.first_chunk_mut::<4>()) { *v = f(u32::from_le_bytes(*v)).to_le_bytes(); }
}

/// Put right what the call `name` gave.
pub fn put_right(name: &str, r: &mut Rebuilt) {
    let first: Option<fn(&mut [u8])> = match name {
        "vkGetPhysicalDeviceProperties" => Some(version),
        "vkGetPhysicalDeviceFeatures" => Some(features),
        "vkGetPhysicalDeviceMemoryProperties" => Some(memory_types),
        _ => None,
    };
    if let Some(f) = first && let Some(b) = r.output(0) { f(b); }
    if name == "vkGetPhysicalDeviceQueueFamilyProperties" && let Some(b) = r.output(1) {
        b.chunks_mut(size_of::<vk::QueueFamilyProperties>()).for_each(family);
    }
    r.filled(|s_type, b| match s_type {
        vk::StructureType::PHYSICAL_DEVICE_PROPERTIES_2 => version(b),
        vk::StructureType::PHYSICAL_DEVICE_FEATURES_2 => features(b),
        vk::StructureType::PHYSICAL_DEVICE_MEMORY_PROPERTIES_2 => memory_types(b),
        vk::StructureType::QUEUE_FAMILY_PROPERTIES_2 => family(b),
        _ => {}
    });
}

/// (Of a `VkPhysicalDeviceProperties`.)
fn version(b: &mut [u8]) {
    change(b, offset_of!(vk::PhysicalDeviceProperties, api_version), |v| v.min(API_CAP));
}

fn features(b: &mut [u8]) {
    use vk::PhysicalDeviceFeatures as F;
    for at in (offset_of!(F, sparse_binding)..=offset_of!(F, sparse_residency_aliased)).step_by(4) { change(b, at, |_| vk::FALSE); }
}

fn family(b: &mut [u8]) {
    change(b, offset_of!(vk::QueueFamilyProperties, queue_flags), |f| f & !vk::QueueFlags::SPARSE_BINDING.as_raw());
}

/// Which of `flags` make memory one a program can map.
const HOST: vk::MemoryPropertyFlags = vk::MemoryPropertyFlags::from_raw(
    vk::MemoryPropertyFlags::HOST_VISIBLE.as_raw() | vk::MemoryPropertyFlags::HOST_COHERENT.as_raw() | vk::MemoryPropertyFlags::HOST_CACHED.as_raw());

/// The memory types a program is told, from the driver's: where one is
/// visible, coherent and cached, only such can be mapped. All a program
/// maps is copied, and a processor reads other memory (a GPU's own behind
/// the bus, or uncached) a hundred times slower.
pub fn offer_types(types: &mut [vk::MemoryPropertyFlags]) {
    if !types.iter().any(|t| t.contains(HOST)) { return; }
    for t in types.iter_mut().filter(|t| !t.contains(HOST)) { *t &= !HOST; }
}

fn memory_types(b: &mut [u8]) {
    use vk::{MemoryPropertyFlags as Flags, PhysicalDeviceMemoryProperties as Properties};
    let mut n = 0;
    change(b, offset_of!(Properties, memory_type_count), |v| { n = v; v });
    let at = |i: usize| offset_of!(Properties, memory_types) + i * size_of::<vk::MemoryType>() + offset_of!(vk::MemoryType, property_flags);
    let mut types = vec![Flags::empty(); (n as usize).min(vk::MAX_MEMORY_TYPES)];
    for (i, t) in types.iter_mut().enumerate() { change(b, at(i), |v| { *t = Flags::from_raw(v); v }); }
    offer_types(&mut types);
    for (i, t) in types.iter().enumerate() { change(b, at(i), |_| t.as_raw()); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_offered_memory_that_is_quick_to_read() {
        use vk::MemoryPropertyFlags as F;
        let (local, seen) = (F::DEVICE_LOCAL, F::HOST_VISIBLE | F::HOST_COHERENT);
        let mut desktop = [F::empty(), local, seen, seen | F::HOST_CACHED, local | seen];
        offer_types(&mut desktop);
        assert_eq!(desktop, [F::empty(), local, F::empty(), seen | F::HOST_CACHED, local]);
        // Where there is none, all stay.
        let mut phone = [local, local | seen, local | F::HOST_VISIBLE | F::HOST_CACHED];
        offer_types(&mut phone);
        assert_eq!(phone, [local, local | seen, local | F::HOST_VISIBLE | F::HOST_CACHED]);
    }

    /// The bytes of a structure of `u32`s, and it from them.
    fn told<const N: usize>(f: fn(&mut [u8]), words: [u32; N]) -> [u32; N] {
        let mut words = words;
        f(bytemuck::cast_slice_mut(&mut words));
        words
    }

    #[test]
    fn a_program_is_not_told_what_it_cannot_use() {
        assert_eq!(told(version, [vk::make_api_version(0, 1, 4, 303), 9])[0], API_CAP);
        assert_eq!(told(version, [vk::API_VERSION_1_1, 9]), [vk::API_VERSION_1_1, 9]);
        let f = told(features, [1; size_of::<vk::PhysicalDeviceFeatures>() / 4]);
        let first = offset_of!(vk::PhysicalDeviceFeatures, sparse_binding) / 4;
        assert!(f.iter().enumerate().all(|(i, &v)| (v == 0) == (first..first + 9).contains(&i)), "{f:?}");
        assert_eq!(told(family, [0b1111, 4]), [0b0111, 4]);
        // Two types, the first (visible and coherent) not cached.
        let mut m = [0; size_of::<vk::PhysicalDeviceMemoryProperties>() / 4];
        m[..5].copy_from_slice(&[2, 6, 1, 14, 0]);
        assert_eq!(told(memory_types, m)[..5], [2, 0, 1, 14, 0]);
    }
}
