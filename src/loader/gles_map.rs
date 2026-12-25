// SPDX-License-Identifier: GPL-3.0-or-later
//
// OpenGL ES' mapped buffers (`glMapBufferRange`). The driver maps a buffer
// in the graphics process, where no program reaches it: the program has
// memory of its own meanwhile, which is filled with what the buffer has when
// it is mapped and sent when it is flushed or unmapped.

use super::egl::Es;
use super::gles::{INVALID_VALUE, OUT_OF_MEMORY};
use super::opengl::{outputs, Program};
use super::vulkan_memory::Shadow;
use super::Loader;
use crate::gpu::gl::sizes::MAX_DATA;
use crate::gpu::gl::Call;
use crate::gpu::gles::tables::o;
use crate::gpu::gles::message;

const READ_BIT: u32 = 1;
const WRITE_BIT: u32 = 2;
const INVALIDATE_RANGE_BIT: u32 = 4;
const INVALIDATE_BUFFER_BIT: u32 = 8;
const FLUSH_EXPLICIT_BIT: u32 = 0x10;
const UNSYNCHRONIZED_BIT: u32 = 0x20;

/// A buffer while it is mapped.
pub(super) struct Mapping { shadow: Shadow, len: u64, access: u32 }

/// How the driver is to map for a program that asks for `access`, and
/// whether what the buffer has is wanted: what a program writes only a part
/// of keeps the rest.
fn access_for(access: u32) -> (u32, bool) {
    if access & READ_BIT != 0 { return (access, true); }
    if access & WRITE_BIT == 0 || access & (INVALIDATE_RANGE_BIT | INVALIDATE_BUFFER_BIT) != 0 { return (access, false); }
    (access & !UNSYNCHRONIZED_BIT | READ_BIT, true)
}

impl Loader {
    /// `glMapBufferRange`, `glFlushMappedBufferRange`, `glUnmapBuffer` and
    /// `glGetBufferPointerv`.
    pub(super) fn gles_mapping(&self, es: &mut Es, vcpu: u32, c: &Call, a: &[u64]) -> u64 {
        let program = Program { loader: self, is_wide: true };
        let Some(cx) = es.enter(vcpu) else { return 0 };
        let target = a[0] as u32;
        let key = (cx.family, cx.client.bound(target));
        match c.ordinal {
            o::glMapBufferRange => {
                let (at, len, access) = (a[1], a[2], a[3] as u32);
                if (len as i64) > MAX_DATA as i64 { cx.fail(OUT_OF_MEMORY); return 0; }
                let (as_told, wants) = access_for(access);
                let mut m = message(c.ordinal);
                m.word(target);
                m.long(at);
                m.long(len);
                for w in [as_told, u32::from(wants)] { m.word(w); }
                let Some(reply) = cx.ask(m).filter(|r| r.answer.value != 0) else { return 0 };
                let there = if wants { outputs(&cx.link, &reply).unwrap_or_default() } else { Vec::new() };
                let Some(shadow) = self.vulkan_shadow(0, 0..len) else {
                    let mut m = message(o::glUnmapBuffer);
                    m.word(target);
                    m.data(None);
                    cx.queue(m);
                    cx.fail(OUT_OF_MEMORY);
                    return 0;
                };
                program.write(shadow.at, &there);
                let address = shadow.at;
                if let Some(old) = es.mapped.insert(key, Mapping { shadow, len, access }) { self.vulkan_free_shadow(&old.shadow); }
                address
            }
            o::glFlushMappedBufferRange => {
                let mapping = es.mapped.get(&key).map(|m| (m.shadow.at, m.len));
                let Some(cx) = es.enter(vcpu) else { return 0 };
                let (at, len) = (a[1], a[2]);
                let mut m = message(c.ordinal);
                m.word(target);
                m.long(at);
                match mapping {
                    Some((from, whole)) => {
                        if (at | len) as i64 <= -1 || at.checked_add(len).is_none_or(|end| end > whole) { cx.fail(INVALID_VALUE); return 0; }
                        let data = if len == 0 { Some(Vec::new()) } else { program.read(from + at, len as usize) };
                        let Some(data) = data else { return cx.unreadable(c) };
                        m.data(Some(&data));
                    }
                    // (The driver says what is wrong.)
                    None => m.data(None),
                }
                cx.queue(m);
                0
            }
            o::glUnmapBuffer => {
                let mapping = es.mapped.remove(&key);
                let Some(cx) = es.enter(vcpu) else { return 0 };
                let is_written = |m: &&Mapping| m.access & (WRITE_BIT | FLUSH_EXPLICIT_BIT) == WRITE_BIT;
                let data = mapping.as_ref().filter(is_written).and_then(|m| program.read(m.shadow.at, m.len as usize));
                let mut m = message(c.ordinal);
                m.word(target);
                m.data(data.as_deref());
                let answer = cx.ask(m).map_or(0, |r| r.answer.value);
                if let Some(m) = mapping { self.vulkan_free_shadow(&m.shadow); }
                answer
            }
            _ => {
                const BUFFER_MAP_POINTER: u32 = 0x88BD;
                if a[1] as u32 != BUFFER_MAP_POINTER || key.1 == 0 {
                    // (As the driver would say: no such name, no buffer.)
                    cx.fail(if key.1 == 0 { super::gles::INVALID_OPERATION } else { super::gles::INVALID_ENUM });
                    return 0;
                }
                let at = es.mapped.get(&key).map_or(0, |m| m.shadow.at);
                program.write(a[2], &at.to_le_bytes());
                0
            }
        }
    }

    /// Free the memory of mapped buffers that are no more: by their family
    /// and name.
    pub(super) fn gles_forget_mapped(&self, es: &mut Es, ends: impl Fn(u32, u32) -> bool) {
        es.mapped.retain(|&(family, buffer), m| {
            let is_kept = !ends(family, buffer);
            if !is_kept { self.vulkan_free_shadow(&m.shadow); }
            is_kept
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_written_stays() {
        assert_eq!(access_for(READ_BIT | WRITE_BIT), (READ_BIT | WRITE_BIT, true));
        assert_eq!(access_for(WRITE_BIT), (READ_BIT | WRITE_BIT, true));
        assert_eq!(access_for(WRITE_BIT | UNSYNCHRONIZED_BIT), (READ_BIT | WRITE_BIT, true), "both together are an error");
        assert_eq!(access_for(WRITE_BIT | FLUSH_EXPLICIT_BIT), (READ_BIT | WRITE_BIT | FLUSH_EXPLICIT_BIT, true), "flushed is more than written");
        for given_up in [INVALIDATE_RANGE_BIT, INVALIDATE_BUFFER_BIT, FLUSH_EXPLICIT_BIT | INVALIDATE_RANGE_BIT] { assert_eq!(access_for(WRITE_BIT | given_up), (WRITE_BIT | given_up, false)); }
        assert_eq!(access_for(READ_BIT | UNSYNCHRONIZED_BIT), (READ_BIT | UNSYNCHRONIZED_BIT, true), "the driver's to refuse");
        assert_eq!(access_for(0), (0, false));
    }
}
