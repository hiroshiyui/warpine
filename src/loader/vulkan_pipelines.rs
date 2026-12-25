// SPDX-License-Identifier: GPL-3.0-or-later
//
// VULKAN: what the program's side does of descriptors and pipelines
// (ADR-0217). All else of them goes by the tables (`gpu/tables.rs`).
//
// - `vkUpdateDescriptorSetWithTemplate` names memory whose layout only the
//   template tells. The template's entries are kept here, and the update is
//   sent as the `vkUpdateDescriptorSets` it stands for.
// - `VkPipelineCreationFeedbackCreateInfo` asks for how a pipeline's making
//   went. That is not brought back: each feedback is told to be not valid,
//   as Vulkan lets an implementation do.

use std::mem::offset_of;
use std::sync::Arc;

use ash::vk;

use super::mutex_ext::MutexExt;
use super::vulkan::{result, NATIVE_ARGS};
use super::Loader;
use crate::gpu::layout::{Buffer, Call, Memory, OF_BUFFERS, OF_IMAGES, OF_TEXELS};
use crate::gpu::proto::MAX_CALL;
use crate::gpu::vulkan;

/// A template's entries.
pub type Template = Arc<Vec<vk::DescriptorUpdateTemplateEntry>>;

const ENTRY: usize = size_of::<vk::DescriptorUpdateTemplateEntry>();
const WRITE: usize = size_of::<vk::WriteDescriptorSet>();
const INLINE: usize = size_of::<vk::WriteDescriptorSetInlineUniformBlock>();
/// The most entries of a template, and extensions of a structure looked at.
const MAX_ENTRIES: usize = 4096;
const MAX_CHAIN: usize = 32;

fn u32_at(b: &[u8], at: usize) -> Option<u32> { Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?)) }
fn u64_at(b: &[u8], at: usize) -> Option<u64> { Some(u64::from_le_bytes(*b.get(at..)?.first_chunk()?)) }

impl Loader {
    /// `call`, if it is one of those above: RAX.
    pub(super) fn vulkan_pipeline_call(&self, call: &Call, args: &[u64; NATIVE_ARGS], memory: &dyn Memory) -> Option<u64> {
        let state = || self.shared.vulkan.lock_or_recover();
        Some(match call.name {
            "vkCreateDescriptorUpdateTemplate" => {
                let Some(entries) = read_entries(args[1], memory) else { return Some(result(vk::Result::ERROR_OUT_OF_HOST_MEMORY.as_raw())) };
                self.vulkan_made(call, args, memory, |state, handle, _| {
                    state.templates.insert(handle, Arc::new(entries));
                    true
                })
            }
            "vkDestroyDescriptorUpdateTemplate" => {
                state().templates.remove(&args[1]);
                self.vulkan_pass(call, args, memory)
            }
            "vkUpdateDescriptorSetWithTemplate" => {
                let template = state().templates.get(&args[2]).cloned();
                let writes = template.and_then(|t| Some((writes_of(&t, args[1], args[3], memory)?, t.len())));
                let Some((writes, n)) = writes else {
                    log::warn!("[gpu] {}: no such template, or its data cannot be read", call.name);
                    return Some(0);
                };
                let update = vulkan::ordinal("vkUpdateDescriptorSets").and_then(vulkan::call)?;
                self.vulkan_pass(update, &[args[0], n as u64, Buffer::BASE, 0, 0], &writes)
            }
            "vkCreateComputePipelines" => {
                no_feedback(args[3], args[2] as u32, size_of::<vk::ComputePipelineCreateInfo>(), memory);
                return None;
            }
            "vkCreateGraphicsPipelines" => {
                no_feedback(args[3], args[2] as u32, size_of::<vk::GraphicsPipelineCreateInfo>(), memory);
                return None;
            }
            _ => return None,
        })
    }
}

/// The entries of the `VkDescriptorUpdateTemplateCreateInfo` at `info`.
fn read_entries(info: u64, memory: &dyn Memory) -> Option<Vec<vk::DescriptorUpdateTemplateEntry>> {
    use vk::{DescriptorUpdateTemplateCreateInfo as Info, DescriptorUpdateTemplateEntry as Entry};
    let info = memory.read(info, size_of::<Info>())?;
    let n = u32_at(&info, offset_of!(Info, descriptor_update_entry_count))? as usize;
    if n > MAX_ENTRIES { return None; }
    let entries = memory.read(u64_at(&info, offset_of!(Info, p_descriptor_update_entries))?, n * ENTRY)?;
    entries.chunks(ENTRY).map(|e| Some(Entry {
        dst_binding: u32_at(e, offset_of!(Entry, dst_binding))?,
        dst_array_element: u32_at(e, offset_of!(Entry, dst_array_element))?,
        descriptor_count: u32_at(e, offset_of!(Entry, descriptor_count))?,
        descriptor_type: vk::DescriptorType::from_raw(u32_at(e, offset_of!(Entry, descriptor_type))? as i32),
        offset: usize::try_from(u64_at(e, offset_of!(Entry, offset))?).ok()?,
        stride: usize::try_from(u64_at(e, offset_of!(Entry, stride))?).ok()?,
    })).collect()
}

/// The `VkWriteDescriptorSet`s, one an entry, that update `set` by `template`
/// with the program's data at `data`: they, and then what they name.
fn writes_of(template: &[vk::DescriptorUpdateTemplateEntry], set: u64, data: u64, memory: &dyn Memory) -> Option<Buffer> {
    use vk::{WriteDescriptorSet as Write, WriteDescriptorSetInlineUniformBlock as Inline};
    let mut all = vec![0; template.len() * WRITE];
    for (i, e) in template.iter().enumerate() {
        let n = e.descriptor_count as usize;
        let kind = e.descriptor_type.as_raw();
        let at = data.checked_add(e.offset as u64)?;
        let (size, member) = if OF_IMAGES.contains(&kind) { (size_of::<vk::DescriptorImageInfo>(), offset_of!(Write, p_image_info)) }
            else if OF_BUFFERS.contains(&kind) { (size_of::<vk::DescriptorBufferInfo>(), offset_of!(Write, p_buffer_info)) }
            else if OF_TEXELS.contains(&kind) { (size_of::<vk::BufferView>(), offset_of!(Write, p_texel_buffer_view)) }
            else if e.descriptor_type == vk::DescriptorType::INLINE_UNIFORM_BLOCK { (1, offset_of!(Write, p_next)) }
            else { return None };
        if n.checked_mul(size)?.checked_add(all.len())? > MAX_CALL { return None; }
        let mut names = Buffer::BASE + all.len() as u64;
        if size == 1 {
            // Its data follows the structure that names it; its stride is
            // ignored.
            let mut block = [0; INLINE];
            block[..4].copy_from_slice(&vk::StructureType::WRITE_DESCRIPTOR_SET_INLINE_UNIFORM_BLOCK.as_raw().to_le_bytes());
            block[offset_of!(Inline, data_size)..][..4].copy_from_slice(&e.descriptor_count.to_le_bytes());
            block[offset_of!(Inline, p_data)..][..8].copy_from_slice(&(names + INLINE as u64).to_le_bytes());
            all.extend_from_slice(&block);
            all.extend_from_slice(&memory.read(at, n)?);
            all.resize(all.len().next_multiple_of(8), 0);
        } else if n == 0 {
            names = 0;
        } else if e.stride == size {
            all.extend_from_slice(&memory.read(at, n * size)?);
        } else {
            for j in 0..n { all.extend_from_slice(&memory.read(at.checked_add((e.stride as u64).checked_mul(j as u64)?)?, size)?); }
        }
        let write = &mut all[i * WRITE..][..WRITE];
        write[..4].copy_from_slice(&vk::StructureType::WRITE_DESCRIPTOR_SET.as_raw().to_le_bytes());
        write[offset_of!(Write, dst_set)..][..8].copy_from_slice(&set.to_le_bytes());
        for (to, v) in [(offset_of!(Write, dst_binding), e.dst_binding), (offset_of!(Write, dst_array_element), e.dst_array_element),
                        (offset_of!(Write, descriptor_count), e.descriptor_count), (offset_of!(Write, descriptor_type), kind as u32)] {
            write[to..to + 4].copy_from_slice(&v.to_le_bytes());
        }
        write[member..member + 8].copy_from_slice(&names.to_le_bytes());
    }
    let whole = Buffer::new(all.len());
    whole.write(Buffer::BASE, &all).then_some(whole)
}

/// Say of each feedback the `n` structures of `size` bytes at `infos` ask
/// for that it is not valid.
fn no_feedback(infos: u64, n: u32, size: usize, memory: &dyn Memory) {
    use vk::{PipelineCreationFeedback as Feedback, PipelineCreationFeedbackCreateInfo as Info};
    let word = |at: u64| memory.read(at, 8).and_then(|b| u64_at(&b, 0));
    for i in 0..u64::from(n).min(MAX_ENTRIES as u64) {
        let mut next = infos.checked_add(i * size as u64 + 8).and_then(word).unwrap_or(0);
        for _ in 0..MAX_CHAIN {
            if next == 0 { break; }
            let Some(head) = memory.read(next, 16) else { break };
            if u32_at(&head, 0) == Some(vk::StructureType::PIPELINE_CREATION_FEEDBACK_CREATE_INFO.as_raw() as u32)
                && let Some(info) = memory.read(next, size_of::<Info>()) {
                let get = |at| u64_at(&info, at).unwrap_or(0);
                let whole = get(offset_of!(Info, p_pipeline_creation_feedback));
                let stages = get(offset_of!(Info, p_pipeline_stage_creation_feedbacks));
                let count = u32_at(&info, offset_of!(Info, pipeline_stage_creation_feedback_count)).unwrap_or(0).min(MAX_CHAIN as u32);
                let each = |i: u32| stages.saturating_add(u64::from(i) * size_of::<Feedback>() as u64);
                for at in std::iter::once(whole).chain((0..count).map(each)) { memory.write(at, &[0; 4]); }
            }
            next = u64_at(&head, 8).unwrap_or(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::layout;

    fn at(offset: usize) -> u64 { Buffer::BASE + offset as u64 }

    /// A template with a stride, texel views, an inline block and an empty
    /// entry makes writes the tables take, with the program's handles.
    #[test]
    fn a_template_makes_the_writes_it_stands_for() {
        use vk::{DescriptorType as Type, DescriptorUpdateTemplateEntry as Entry};
        let entry = |binding, n, descriptor_type, offset, stride| Entry { dst_binding: binding, dst_array_element: 1, descriptor_count: n, descriptor_type, offset, stride };
        let m = Buffer::new(4096);
        for (i, h) in [7u64, 8].iter().enumerate() { m.write(at(16 + i * 40), &h.to_le_bytes()); }
        m.write(at(200), &9u64.to_le_bytes());
        m.write(at(300), b"twelve bytes");
        let template = [entry(0, 2, Type::STORAGE_BUFFER, 16, 40), entry(3, 1, Type::UNIFORM_TEXEL_BUFFER, 200, 0),
                        entry(4, 12, Type::INLINE_UNIFORM_BLOCK, 300, 0), entry(5, 0, Type::SAMPLER, 9999, 0)];
        let writes = writes_of(&template, 5, at(0), &m).unwrap();
        let update = vulkan::call(vulkan::ordinal("vkUpdateDescriptorSets").unwrap()).unwrap();
        let (data, _) = layout::gather(update, &[1, 4, Buffer::BASE, 0, 0], &writes).unwrap();
        let r = layout::rebuild(update, &data, &|_, h| (h < 10).then_some(h * 16)).unwrap();
        assert_eq!(r.named.iter().map(|n| n.1).filter(|&h| h != 0).collect::<Vec<_>>(), [1, 5, 7, 8, 5, 9, 5, 5]);
        // SAFETY: what `rebuild` made for the call, `r` alive.
        unsafe {
            let w = std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<vk::WriteDescriptorSet>(r.args[2] as usize), 4);
            assert_eq!((w[0].descriptor_count, w[0].dst_array_element, w[1].dst_binding), (2, 1, 3));
            assert_eq!(vk::Handle::as_raw((*w[0].p_buffer_info.add(1)).buffer), 128);
            let block = &*w[2].p_next.cast::<vk::WriteDescriptorSetInlineUniformBlock>();
            assert_eq!(std::slice::from_raw_parts(block.p_data.cast::<u8>(), block.data_size as usize), b"twelve bytes");
            assert!(w[3].p_image_info.is_null());
        }
        assert!(writes_of(&template, 5, at(3900), &m).is_none(), "data that is no memory");
        assert!(writes_of(&[entry(0, u32::MAX, Type::STORAGE_BUFFER, 0, 0)], 5, at(0), &m).is_none(), "more than a call holds");
        assert!(writes_of(&[entry(0, 1, Type::from_raw(77), 0, 0)], 5, at(0), &m).is_none());
    }

    #[test]
    fn a_feedback_is_told_to_be_not_valid() {
        use vk::PipelineCreationFeedbackCreateInfo as Info;
        let m = Buffer::new(1024);
        let size = size_of::<vk::ComputePipelineCreateInfo>();
        // The second of two has it.
        m.write(at(size + 8), &at(300).to_le_bytes());
        m.write(at(300), &vk::StructureType::PIPELINE_CREATION_FEEDBACK_CREATE_INFO.as_raw().to_le_bytes());
        m.write(at(300 + offset_of!(Info, p_pipeline_creation_feedback)), &at(400).to_le_bytes());
        m.write(at(300 + offset_of!(Info, pipeline_stage_creation_feedback_count)), &2u32.to_le_bytes());
        m.write(at(300 + offset_of!(Info, p_pipeline_stage_creation_feedbacks)), &at(500).to_le_bytes());
        m.write(at(400), &[0xEE; 200]);
        no_feedback(at(0), 2, size, &m);
        assert_eq!([400, 404, 500, 516, 532].map(|o| m.read(at(o), 1).unwrap()[0]), [0, 0xEE, 0, 0, 0xEE]);
    }
}
