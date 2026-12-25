// SPDX-License-Identifier: GPL-3.0-or-later
//
// VULKAN: what the program's side does of descriptors and pipelines
// (ADR-0217). All else of them goes by the tables (`gpu/tables.rs`).
//
// - `vkUpdateDescriptorSetWithTemplate` names memory whose layout only the
//   template tells. The template's entries are kept here, and the update is
//   sent as the `vkUpdateDescriptorSets` it stands for.
// - An update of more descriptors than a message holds goes in parts.
// - `VkPipelineCreationFeedbackCreateInfo` asks for how a pipeline's making
//   went. That is not brought back: each feedback is told to be not valid,
//   as Vulkan lets an implementation do.

use std::mem::offset_of;
use std::sync::Arc;

use ash::vk;

use super::mutex_ext::MutexExt;
use super::vulkan::{result, NATIVE_ARGS};
use super::Loader;
use crate::gpu::layout::{self, Buffer, Call, Memory, Refused, OF_BUFFERS, OF_IMAGES, OF_TEXELS};
use crate::gpu::proto::MAX_CALL;
use crate::gpu::vulkan;

/// A template of a program's.
#[derive(Clone)]
pub struct Template { device: u64, entries: Arc<Vec<vk::DescriptorUpdateTemplateEntry>> }

/// How an update is sent: by the arguments of a `vkUpdateDescriptorSets`,
/// and the memory they point into.
type Send<'a> = &'a mut dyn FnMut([u64; UPDATE_ARGS], &dyn Memory) -> Result<(), Refused>;
const UPDATE_ARGS: usize = 5;

const ENTRY: usize = size_of::<vk::DescriptorUpdateTemplateEntry>();
const WRITE: usize = size_of::<vk::WriteDescriptorSet>();
const INLINE: usize = size_of::<vk::WriteDescriptorSetInlineUniformBlock>();
/// The most entries of a template, and extensions of a structure looked at.
const MAX_ENTRIES: usize = 4096;
const MAX_CHAIN: usize = 32;
/// The most entries of all templates a program has at a time: 16 MB.
const MAX_KEPT: usize = 512 * 1024;
/// The most descriptors one update by a template writes, more than any
/// device has; and the bytes of them that one write has.
const MAX_DESCRIPTORS: u64 = 1 << 24;
const PIECE: usize = MAX_CALL / 4;

fn u32_at(b: &[u8], at: usize) -> Option<u32> { Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?)) }
fn u64_at(b: &[u8], at: usize) -> Option<u64> { Some(u64::from_le_bytes(*b.get(at..)?.first_chunk()?)) }

impl Loader {
    /// `call`, if it is one of those above: RAX.
    pub(super) fn vulkan_pipeline_call(&self, call: &Call, args: &[u64; NATIVE_ARGS], memory: &dyn Memory) -> Option<u64> {
        let state = || self.shared.vulkan.lock_or_recover();
        Some(match call.name {
            "vkCreateDescriptorUpdateTemplate" => {
                let kept: usize = state().templates.values().map(|t| t.entries.len()).sum();
                let entries = read_entries(args[1], memory).filter(|e| kept + e.len() <= MAX_KEPT);
                let Some(entries) = entries else { return Some(result(vk::Result::ERROR_OUT_OF_HOST_MEMORY.as_raw())) };
                self.vulkan_made(call, args, memory, |state, handle, _| {
                    state.templates.insert(handle, Template { device: args[0], entries: Arc::new(entries) });
                    true
                })
            }
            "vkDestroyDescriptorUpdateTemplate" => {
                state().templates.remove(&args[1]);
                self.vulkan_pass(call, args, memory)
            }
            "vkUpdateDescriptorSetWithTemplate" => {
                let template = state().templates.get(&args[2]).cloned();
                let done = template.ok_or(Refused::Unreadable)
                    .and_then(|t| write_by_template(&t.entries, args[0], args[1], args[3], memory, &mut |args, memory| self.vulkan_update(args, memory)));
                if let Err(e) = done { log::warn!("[gpu] {}: {e:?}", call.name); }
                0
            }
            "vkUpdateDescriptorSets" => {
                let all = [args[0], args[1], args[2], args[3], args[4]];
                if let Err(e) = update_in_parts(all, memory, &mut |args, memory| self.vulkan_update(args, memory)) { log::warn!("[gpu] {}: {e:?}", call.name); }
                0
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

    /// Send one `vkUpdateDescriptorSets`.
    fn vulkan_update(&self, args: [u64; UPDATE_ARGS], memory: &dyn Memory) -> Result<(), Refused> {
        let Some(call) = vulkan::ordinal("vkUpdateDescriptorSets").and_then(vulkan::call) else { return Ok(()) };
        let Some(link) = self.vulkan_link_of(call, args[0]) else { return Ok(()) };
        let (data, _) = layout::gather(call, &args, memory)?;
        link.queue(call.ordinal, &data);
        Ok(())
    }

    /// `device` ends, and what this side keeps of its objects.
    pub(super) fn vulkan_forget_device(&self, device: u64) {
        let mut state = self.shared.vulkan.lock_or_recover();
        state.templates.retain(|_, t| t.device != device);
        state.counters.retain(|_, c| c.0 != device);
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

/// `vkUpdateDescriptorSets(device, n, writes, m, copies)` by calls of
/// [`Send`], as many as it takes: a table of descriptors may be larger than
/// a message.
fn update_in_parts(args: [u64; UPDATE_ARGS], memory: &dyn Memory, send: Send) -> Result<(), Refused> {
    match send(args, memory) { Err(Refused::TooLong) => {} done => return done }
    let [device, n, writes, m, copies] = args;
    let (n, m) = (u64::from(n as u32), u64::from(m as u32));
    if n > 0 && m > 0 {
        // All writes come before the copies.
        update_in_parts([device, n, writes, 0, 0], memory, send)?;
        return update_in_parts([device, 0, 0, m, copies], memory, send);
    }
    if n + m > 1 {
        let half = (n + m) / 2;
        let rest = |at: u64, size: usize| at.checked_add(half * size as u64).ok_or(Refused::Unreadable);
        let (first, second) = if n > 0 {
            ([device, half, writes, 0, 0], [device, n - half, rest(writes, WRITE)?, 0, 0])
        } else {
            ([device, 0, 0, half, copies], [device, 0, 0, m - half, rest(copies, size_of::<vk::CopyDescriptorSet>())?])
        };
        update_in_parts(first, memory, send)?;
        return update_in_parts(second, memory, send);
    }
    if n == 0 { return Err(Refused::TooLong); }
    // One write of so many descriptors: as a template of one entry.
    use vk::WriteDescriptorSet as Write;
    let write = memory.read(writes, WRITE).ok_or(Refused::Unreadable)?;
    let word = |at| u32_at(&write, at).unwrap_or(0);
    let kind = word(offset_of!(Write, descriptor_type)) as i32;
    let (stride, member) = names_of(kind).ok_or(Refused::TooLong)?;
    let entry = vk::DescriptorUpdateTemplateEntry {
        dst_binding: word(offset_of!(Write, dst_binding)), dst_array_element: word(offset_of!(Write, dst_array_element)),
        descriptor_count: word(offset_of!(Write, descriptor_count)), descriptor_type: vk::DescriptorType::from_raw(kind), offset: 0, stride,
    };
    let at = |at| u64_at(&write, at).unwrap_or(0);
    write_by_template(&[entry], device, at(offset_of!(Write, dst_set)), at(member), memory, send)
}

/// The size of a descriptor of `kind` in a `VkWriteDescriptorSet`, and the
/// member that names such; `None` for an inline block and what is unknown.
fn names_of(kind: i32) -> Option<(usize, usize)> {
    use vk::WriteDescriptorSet as Write;
    if OF_IMAGES.contains(&kind) { Some((size_of::<vk::DescriptorImageInfo>(), offset_of!(Write, p_image_info))) }
    else if OF_BUFFERS.contains(&kind) { Some((size_of::<vk::DescriptorBufferInfo>(), offset_of!(Write, p_buffer_info))) }
    else if OF_TEXELS.contains(&kind) { Some((size_of::<vk::BufferView>(), offset_of!(Write, p_texel_buffer_view))) }
    else { None }
}

/// One `VkWriteDescriptorSet` to send: itself, the member that names its
/// data, and that.
struct Write { bytes: [u8; WRITE], member: usize, data: Vec<u8> }

/// Send `writes`, which leaves none.
fn send_writes(writes: &mut Vec<Write>, device: u64, send: Send) -> Result<(), Refused> {
    let mut all = vec![0; writes.len() * WRITE];
    for (i, w) in writes.iter_mut().enumerate() {
        let names = if w.data.is_empty() { 0 } else { Buffer::BASE + all.len() as u64 };
        if w.member == offset_of!(vk::WriteDescriptorSet, p_next) {
            // The structure is followed by the data it names.
            w.data[offset_of!(vk::WriteDescriptorSetInlineUniformBlock, p_data)..][..8].copy_from_slice(&(names + INLINE as u64).to_le_bytes());
        }
        all[i * WRITE..][..WRITE].copy_from_slice(&w.bytes);
        all[i * WRITE + w.member..][..8].copy_from_slice(&names.to_le_bytes());
        all.extend_from_slice(&w.data);
        all.resize(all.len().next_multiple_of(8), 0);
    }
    let whole = Buffer::new(all.len());
    whole.write(Buffer::BASE, &all);
    let n = std::mem::take(writes).len() as u64;
    if n == 0 { Ok(()) } else { send([device, n, Buffer::BASE, 0, 0], &whole) }
}

/// Update `set` by `template` with the program's data at `data`, by calls of
/// `send`.
fn write_by_template(template: &[vk::DescriptorUpdateTemplateEntry], device: u64, set: u64, data: u64, memory: &dyn Memory, send: Send) -> Result<(), Refused> {
    use vk::{WriteDescriptorSet as Head, WriteDescriptorSetInlineUniformBlock as Inline};
    let total = template.iter().fold(0u64, |sum, e| sum + u64::from(e.descriptor_count));
    if total > MAX_DESCRIPTORS { return Err(Refused::TooLong); }
    let (mut writes, mut bytes) = (Vec::new(), 0);
    for e in template {
        let kind = e.descriptor_type.as_raw();
        let at = data.checked_add(e.offset as u64).ok_or(Refused::Unreadable)?;
        let inline = e.descriptor_type == vk::DescriptorType::INLINE_UNIFORM_BLOCK;
        let (size, member) = if inline { (1, offset_of!(Head, p_next)) } else { names_of(kind).ok_or(Refused::Unreadable)? };
        let (all, mut done) = (e.descriptor_count, 0);
        if inline && all as usize > PIECE { return Err(Refused::TooLong); }
        loop {
            let n = (all - done).min((PIECE / size) as u32);
            let read = |j: u32, len: usize| (e.stride as u64).checked_mul(u64::from(done + j)).and_then(|o| memory.read(at.checked_add(o)?, len)).ok_or(Refused::Unreadable);
            let mut data = Vec::new();
            if inline {
                // Its data follows the structure that names it; its stride
                // is ignored.
                data.resize(INLINE, 0);
                data[..4].copy_from_slice(&vk::StructureType::WRITE_DESCRIPTOR_SET_INLINE_UNIFORM_BLOCK.as_raw().to_le_bytes());
                data[offset_of!(Inline, data_size)..][..4].copy_from_slice(&n.to_le_bytes());
                data.extend_from_slice(&memory.read(at, n as usize).ok_or(Refused::Unreadable)?);
            } else if n > 0 && e.stride == size {
                data = read(0, n as usize * size)?;
            } else {
                for j in 0..n { data.extend_from_slice(&read(j, size)?); }
            }
            let mut head = [0; WRITE];
            head[..4].copy_from_slice(&vk::StructureType::WRITE_DESCRIPTOR_SET.as_raw().to_le_bytes());
            head[offset_of!(Head, dst_set)..][..8].copy_from_slice(&set.to_le_bytes());
            // (An element past the binding's last is one of the next.)
            for (to, v) in [(offset_of!(Head, dst_binding), e.dst_binding), (offset_of!(Head, dst_array_element), e.dst_array_element.saturating_add(done)),
                            (offset_of!(Head, descriptor_count), n), (offset_of!(Head, descriptor_type), kind as u32)] {
                head[to..to + 4].copy_from_slice(&v.to_le_bytes());
            }
            let more = data.len() + 2 * WRITE;
            if bytes + more > MAX_CALL / 2 { send_writes(&mut writes, device, send)?; bytes = 0; }
            bytes += more;
            writes.push(Write { bytes: head, member, data });
            done += n;
            if done >= all { break; }
        }
    }
    send_writes(&mut writes, device, send)
}

/// Say of each feedback the `n` structures of `size` bytes at `infos` ask
/// for that it is not valid.
fn no_feedback(infos: u64, n: u32, size: usize, memory: &dyn Memory) {
    use vk::{PipelineCreationFeedback as Feedback, PipelineCreationFeedbackCreateInfo as Info};
    let word = |at: u64| memory.read(at, 8).and_then(|b| u64_at(&b, 0));
    // (More than a message holds make no pipelines.)
    for i in 0..u64::from(n).min((MAX_CALL / size) as u64) {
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
        let update = vulkan::call(vulkan::ordinal("vkUpdateDescriptorSets").unwrap()).unwrap();
        let mut sent = Vec::new();
        write_by_template(&template, 1, 5, at(0), &m, &mut |args, m| { sent.push(layout::gather(update, &args, m)?.0); Ok(()) }).unwrap();
        let [data] = &sent[..] else { panic!("in one part") };
        let r = layout::rebuild(update, data, &|_, h| (h < 10).then_some(h * 16)).unwrap();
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
        let refused = |template: &[Entry], data| write_by_template(template, 1, 5, data, &m, &mut |_, _| Ok(())).unwrap_err();
        assert_eq!(refused(&template, at(3900)), Refused::Unreadable, "data that is no memory");
        assert_eq!(refused(&[entry(0, u32::MAX, Type::STORAGE_BUFFER, 0, 0)], at(0)), Refused::TooLong);
        assert_eq!(refused(&[entry(0, 1, Type::from_raw(77), 0, 0)], at(0)), Refused::Unreadable);
    }

    /// The descriptors that reach the driver's side, by set, element and
    /// buffer, and in how many calls.
    fn sent_by(run: impl FnOnce(Send) -> Result<(), Refused>) -> (Vec<(u64, u32, u64)>, usize) {
        let update = vulkan::call(vulkan::ordinal("vkUpdateDescriptorSets").unwrap()).unwrap();
        let (mut all, mut calls) = (Vec::new(), 0);
        run(&mut |args, m| {
            let (data, _) = layout::gather(update, &args, m)?;
            let r = layout::rebuild(update, &data, &|_, h| Some(h)).unwrap();
            calls += 1;
            // SAFETY: what `rebuild` made for the call, `r` alive.
            unsafe {
                if r.args[1] == 0 { return Ok(()); }
                for w in std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<vk::WriteDescriptorSet>(r.args[2] as usize), r.args[1] as usize) {
                    for i in 0..w.descriptor_count {
                        all.push((vk::Handle::as_raw(w.dst_set), w.dst_array_element + i, vk::Handle::as_raw((*w.p_buffer_info.add(i as usize)).buffer)));
                    }
                }
            }
            Ok(())
        }).unwrap();
        (all, calls)
    }

    /// Nothing of an update that is longer than a message is lost: many
    /// writes, one long write, a long entry of a template, and copies.
    #[test]
    fn an_update_longer_than_a_message_goes_in_parts() {
        use vk::{DescriptorType as Type, WriteDescriptorSet as Head};
        const N: usize = 60_000;
        const INFO: usize = size_of::<vk::DescriptorBufferInfo>();
        let m = Buffer::new(N * (WRITE + INFO));
        let info = |i: usize| at(N * WRITE + i * INFO);
        let head = |i: usize, set: u64, n: u32| {
            let mut w = [0; WRITE];
            w[..4].copy_from_slice(&vk::StructureType::WRITE_DESCRIPTOR_SET.as_raw().to_le_bytes());
            w[offset_of!(Head, dst_set)..][..8].copy_from_slice(&set.to_le_bytes());
            w[offset_of!(Head, descriptor_count)..][..4].copy_from_slice(&n.to_le_bytes());
            w[offset_of!(Head, descriptor_type)..][..4].copy_from_slice(&Type::STORAGE_BUFFER.as_raw().to_le_bytes());
            w[offset_of!(Head, p_buffer_info)..][..8].copy_from_slice(&info(i).to_le_bytes());
            m.write(at(i * WRITE), &w);
        };
        for i in 0..N { m.write(info(i), &(i as u64 + 1).to_le_bytes()); head(i, i as u64 + 1, 1); }
        let (all, calls) = sent_by(|send| update_in_parts([1, N as u64, at(0), 0, 0], &m, send));
        assert!(calls > 1 && all.len() == N && all.iter().enumerate().all(|(i, &d)| d == (i as u64 + 1, 0, i as u64 + 1)));

        head(0, 7, N as u32);
        let whole = |(all, calls): (Vec<(u64, u32, u64)>, usize)| calls > 1 && all.len() == N && all.iter().enumerate().all(|(i, &d)| d == (7, i as u32, i as u64 + 1));
        assert!(whole(sent_by(|send| update_in_parts([1, 1, at(0), 0, 0], &m, send))));
        let entry = vk::DescriptorUpdateTemplateEntry { dst_binding: 0, dst_array_element: 0, descriptor_count: N as u32, descriptor_type: Type::STORAGE_BUFFER, offset: 0, stride: INFO };
        assert!(whole(sent_by(|send| write_by_template(&[entry], 1, 7, info(0), &m, send))));

        const COPY: usize = size_of::<vk::CopyDescriptorSet>();
        let copies = Buffer::new(N * COPY);
        for i in 0..N { copies.write(at(i * COPY), &vk::StructureType::COPY_DESCRIPTOR_SET.as_raw().to_le_bytes()); }
        assert!(sent_by(|send| update_in_parts([1, 0, 0, N as u64, at(0)], &copies, send)).1 > 1);
        assert_eq!(update_in_parts([1, u64::from(u32::MAX), at(0), 0, 0], &m, &mut |_, _| Err(Refused::Unreadable)), Err(Refused::Unreadable));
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
