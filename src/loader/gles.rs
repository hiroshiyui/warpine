// SPDX-License-Identifier: GPL-3.0-or-later
//
// GLESV2: OpenGL ES 2.0 to 3.2 for WE programs (ADR-0217), on the contexts
// of `egl.rs`. The driver, in the program's graphics process, has all of a
// context's state; what is about the program's memory is followed here too:
// which buffers are bound (an argument is an offset then, not a pointer),
// how pictures lie, and the arrays that are in no buffer
// (`gles_arrays.rs`). Mapped buffers: `gles_map.rs`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::egl::{Context, WAIT_SLICE_NS};
use super::mutex_ext::MutexExt;
use super::opengl::{ask, outputs, queue, OpenGl, Program};
use super::Loader;
use crate::gpu::client::Reply;
use crate::gpu::gl::sizes::MAX_DATA;
use crate::gpu::gl::wire::Message;
use crate::gpu::gl::{Call, Param, Ret};
use crate::gpu::gles::draw::{Layout, MOST_ATTRIBUTES};
use crate::gpu::gles::pixels::{self, Store};
use crate::gpu::gles::server::CONTEXT_LOST;
use crate::gpu::gles::sizes;
use crate::gpu::gles::tables::o;
use crate::gpu::gles::message;

pub(super) const INVALID_ENUM: u32 = 0x0500;
pub(super) const INVALID_VALUE: u32 = 0x0501;
pub(super) const INVALID_OPERATION: u32 = 0x0502;
pub(super) const OUT_OF_MEMORY: u32 = 0x0505;
const UNKNOWN_CONTEXT_RESET: u64 = 0x8255;

const ARRAY_BUFFER: u32 = 0x8892;
const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const PIXEL_PACK_BUFFER: u32 = 0x88EB;
const PIXEL_UNPACK_BUFFER: u32 = 0x88EC;
const PRIMITIVE_RESTART_FIXED_INDEX: u32 = 0x8D69;

/// A vertex attribute of the vertex array 0, the only one whose arrays may
/// be in the program's memory.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Attribute {
    pub(super) is_on: bool,
    pub(super) divisor: u32,
    pub(super) layout: Option<Layout>,
    /// The buffer it is in, or 0, and its address or offset there.
    pub(super) buffer: u32,
    pub(super) at: u64,
}

/// What is followed of a context's state.
#[derive(Default)]
pub(super) struct Client {
    /// The bound buffers by target; the elements' are in `elements`.
    buffers: HashMap<u32, u32>,
    pub(super) vertex_array: u32,
    /// The elements' buffer of each vertex array there is but 0, and 0's.
    vertex_arrays: HashMap<u32, u32>,
    elements: u32,
    pub(super) attributes: [Attribute; MOST_ATTRIBUTES],
    pack: Store,
    unpack: Store,
    pub(super) restarts: bool,
    /// An error of this side's, told before the driver's.
    error: u32,
    /// Whether `glGetError` said that the context is lost: only once, for a
    /// program that asks until there is none.
    told_lost: bool,
    /// `glDebugMessageCallback`'s, which is kept and never called.
    callback: [u64; 2],
}

impl Client {
    pub(super) fn bound(&self, target: u32) -> u32 {
        if target == ELEMENT_ARRAY_BUFFER { *self.vertex_arrays.get(&self.vertex_array).unwrap_or(&self.elements) } else { self.buffers.get(&target).copied().unwrap_or(0) }
    }

    fn bind(&mut self, target: u32, buffer: u32) {
        if target != ELEMENT_ARRAY_BUFFER { self.buffers.insert(target, buffer); return; }
        *self.vertex_arrays.get_mut(&self.vertex_array).unwrap_or(&mut self.elements) = buffer;
    }

    /// `buffer` is deleted: what it is bound to here has none any more.
    fn forget_buffer(&mut self, buffer: u32) {
        if buffer == 0 { return; }
        self.buffers.retain(|_, b| *b != buffer);
        if self.bound(ELEMENT_ARRAY_BUFFER) == buffer { self.bind(ELEMENT_ARRAY_BUFFER, 0); }
        if self.vertex_array == 0 { for a in self.attributes.iter_mut().filter(|a| a.buffer == buffer) { a.buffer = 0; } }
    }
}

/// `n` names at `at`.
fn names(program: Program, n: u64, at: u64) -> Vec<u32> {
    let n = usize::try_from(n as u32 as i32).unwrap_or(0);
    let bytes = n.checked_mul(4).and_then(|n| program.read(at, n)).unwrap_or_default();
    bytes.as_chunks().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
}

/// Where a picture's call finds it, as the server reads it.
enum Source { Null, Here(Vec<u8>), Buffer(u64) }

impl Source {
    fn put(&self, m: &mut Message) {
        match self {
            Source::Null => m.word(0),
            Source::Here(d) => { m.word(1); m.data(Some(d)); }
            Source::Buffer(at) => { m.word(2); m.long(*at); }
        }
    }
}

impl Context {
    /// Note an error, unless there is one already.
    pub(super) fn fail(&mut self, error: u32) { if self.client.error == 0 { self.client.error = error; } }

    pub(super) fn queue(&self, m: Message) { queue(&self.link, m); }

    pub(super) fn ask(&self, m: Message) -> Option<Reply> { ask(&self.link, m) }

    /// Send a message and get its outputs, each with its length.
    fn ask_for(&self, m: Message) -> Option<(u64, Vec<Vec<u8>>)> {
        let reply = self.ask(m)?;
        let bytes = outputs(&self.link, &reply)?;
        let (mut all, mut rest) = (Vec::new(), &bytes[..]);
        while let Some((n, after)) = rest.split_first_chunk() {
            let (taken, after) = after.split_at_checked(u32::from_le_bytes(*n) as usize)?;
            all.push(taken.to_vec());
            rest = after;
        }
        Some((reply.answer.value, all))
    }

    /// A pointer that is no memory: the call is not made.
    pub(super) fn unreadable(&mut self, c: &Call) -> u64 {
        log::warn!("[gles] {}: what it points at cannot be read", c.name);
        self.fail(INVALID_OPERATION);
        0
    }

    /// Send a call by its table: its values, what it reads, and which of
    /// its outputs are wanted, which are then written. `known`: inputs that
    /// were read already; a handle ([`Param::Address`]) goes first.
    fn send(&mut self, c: &'static Call, a: &[u64], known: Option<&[u8]>, program: Program) -> u64 {
        let mut m = message(c.ordinal);
        for (p, &v) in c.params.iter().zip(a) { if *p == Param::Address { m.long(v); } }
        for (p, &v) in c.params.iter().zip(a) { if let Param::Value(ty) = p { m.value(*ty, v); } }
        for (i, p) in c.params.iter().enumerate() {
            let Param::In(..) = p else { continue };
            if let Some(d) = known { m.data(Some(d)); continue; }
            if a[i] == 0 && sizes::may_be_null(c.ordinal) { m.data(None); continue; }
            let data = if sizes::is_text(c, i, a) { program.text(a[i]) } else {
                match sizes::bytes(c, i, a) {
                    None => { self.fail(OUT_OF_MEMORY); return 0; }
                    Some(0) => Some(Vec::new()),
                    Some(n) => program.read(a[i], n),
                }
            };
            let Some(data) = data else { return self.unreadable(c) };
            m.data(Some(&data));
        }
        let mut wanted = Vec::new();
        for (i, p) in c.params.iter().enumerate() {
            let Param::Out(..) = p else { continue };
            if a[i] != 0 && sizes::bytes(c, i, a).is_none() { self.fail(OUT_OF_MEMORY); return 0; }
            m.word(u32::from(a[i] != 0));
            if a[i] != 0 { wanted.push(a[i]); }
        }
        if c.ret == Ret::Nothing && wanted.is_empty() && c.ordinal != o::glFinish {
            self.queue(m);
            return 0;
        }
        let Some((v, all)) = self.ask_for(m) else { return 0 };
        for (at, bytes) in wanted.iter().zip(&all) { program.write(*at, bytes); }
        v
    }

    /// The picture of a texture's call: in the bound buffer, or read from
    /// where `glPixelStorei` says. `None`: it fails.
    fn picture(&mut self, c: &Call, a: &[u64], program: Program) -> Option<Source> {
        let at = *a.last()?;
        if self.client.bound(PIXEL_UNPACK_BUFFER) != 0 { return Some(Source::Buffer(at)); }
        if at == 0 { return Some(Source::Null); }
        let (start, len) = match pixels::picture(c.ordinal, a) {
            Some((p, _)) => match p.place(&self.client.unpack) {
                Some(place) => (place.start, place.bytes()),
                None => { self.fail(if pixels::pel(p.format, p.ty).is_none() { INVALID_ENUM } else { INVALID_VALUE }); return None; }
            },
            None => (0, usize::try_from(a[a.len() - 2] as u32 as i32).unwrap_or(0)),
        };
        let Some(data) = program.read(at.wrapping_add(start as u64), len) else { self.unreadable(c); return None };
        Some(Source::Here(data))
    }

    /// `glReadPixels`: only the picture's rows are written, not what lies
    /// between them.
    fn read_pixels(&mut self, c: &Call, a: &[u64], program: Program) {
        let at = a[a.len() - 1];
        let mut m = message(c.ordinal);
        for (p, &v) in c.params.iter().zip(a) { if let Param::Value(ty) = p { m.value(*ty, v); } }
        if self.client.bound(PIXEL_PACK_BUFFER) != 0 {
            Source::Buffer(at).put(&mut m);
            return self.queue(m);
        }
        let Some((p, _)) = pixels::picture(c.ordinal, a) else { return };
        let Some(place) = p.place(&self.client.pack) else {
            return self.fail(if pixels::pel(p.format, p.ty).is_none() { INVALID_ENUM } else { INVALID_VALUE });
        };
        Source::Null.put(&mut m);
        let Some(reply) = self.ask(m).filter(|r| r.answer.value != 0) else { return };
        let Some(bytes) = outputs(&self.link, &reply) else { return };
        for row in place.rows() {
            let Some(pels) = bytes.get(row.clone()) else { return };
            program.write(at.wrapping_add((place.start + row.start) as u64), pels);
        }
    }

    /// Follow a call that is sent as it is.
    fn follow(&mut self, c: &Call, a: &[u64], program: Program) {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        let is_default = self.client.vertex_array == 0;
        let attribute = word(0) as usize;
        match c.ordinal {
            o::glBindBuffer | o::glBindBufferBase | o::glBindBufferRange => {
                self.client.bind(word(0), word(if c.ordinal == o::glBindBuffer { 1 } else { 2 }));
            }
            o::glDeleteBuffers => for b in names(program, a[0], a[1]) { self.client.forget_buffer(b); },
            o::glBindVertexArray if word(0) == 0 || self.client.vertex_arrays.contains_key(&word(0)) => self.client.vertex_array = word(0),
            o::glDeleteVertexArrays => for v in names(program, a[0], a[1]) {
                self.client.vertex_arrays.remove(&v);
                if self.client.vertex_array == v { self.client.vertex_array = 0; }
            },
            o::glEnableVertexAttribArray | o::glDisableVertexAttribArray if is_default => {
                if let Some(a) = self.client.attributes.get_mut(attribute) { a.is_on = c.ordinal == o::glEnableVertexAttribArray; }
            }
            o::glVertexAttribDivisor if is_default => if let Some(a) = self.client.attributes.get_mut(attribute) { a.divisor = word(1); },
            o::glEnable | o::glDisable if word(0) == PRIMITIVE_RESTART_FIXED_INDEX => self.client.restarts = c.ordinal == o::glEnable,
            o::glPixelStorei => {
                self.client.pack.set(&pixels::PACK, word(0), word(1) as i32);
                self.client.unpack.set(&pixels::UNPACK, word(0), word(1) as i32);
            }
            _ => {}
        }
    }

    /// `glVertexAttribPointer` and `glVertexAttribIPointer`.
    fn point(&mut self, c: &Call, a: &[u64]) {
        let is_integer = c.ordinal == o::glVertexAttribIPointer;
        let [size, ty, stride] = [a[1], a[2], a[a.len() - 2]].map(|v| v as u32);
        let layout = Layout { size, ty, stride, is_integer, is_normalized: !is_integer && a[3] as u8 != 0 };
        let at = a[a.len() - 1];
        let mut m = message(c.ordinal);
        for (p, &v) in c.params.iter().zip(a) { if let Param::Value(ty) = p { m.value(*ty, v); } }
        m.long(at);
        self.queue(m);
        if self.client.vertex_array != 0 || layout.element().is_none() || (stride as i32) < 0 { return; }
        let buffer = self.client.bound(ARRAY_BUFFER);
        if let Some(a) = self.client.attributes.get_mut(a[0] as u32 as usize) { (a.layout, a.buffer, a.at) = (Some(layout), buffer, at); }
    }

    /// `glShaderSource`'s strings, one after the other; `lengths` may be
    /// null, and any of them below 0.
    fn strings(&self, n: usize, at: u64, lengths: u64, program: Program) -> Option<Vec<u8>> {
        if n == 0 { return Some(Vec::new()); }
        // (As many as can be read, before room is made for them.)
        let strings = program.pointers(at, n)?;
        let lengths = if lengths == 0 { vec![-1i32; n] } else { names(program, n as u64, lengths).into_iter().map(|v| v as i32).collect() };
        if lengths.len() != n { return None; }
        let mut all = Vec::new();
        for (at, len) in strings.into_iter().zip(lengths) {
            all.extend(match usize::try_from(len) { Err(_) => program.text(at)?, Ok(0) => Vec::new(), Ok(len) => program.read(at, len)? });
            if all.len() > MAX_DATA { return None; }
        }
        Some(all)
    }

    /// What a call answers once the driver is gone, where a program might
    /// wait for ever otherwise (`GL_KHR_robustness`).
    fn lost_answer(&mut self, c: &Call, a: &[u64], program: Program) -> u64 {
        const SYNC_STATUS: u64 = 0x9114;
        const SIGNALED: u32 = 0x9119;
        const QUERY_RESULT_AVAILABLE: u64 = 0x8867;
        const WAIT_FAILED: u64 = 0x911D;
        if c.ordinal == o::glGetError { return if std::mem::replace(&mut self.client.told_lost, true) { 0 } else { CONTEXT_LOST.into() }; }
        self.client.told_lost = false;
        match c.ordinal {
            o::glGetGraphicsResetStatus => return UNKNOWN_CONTEXT_RESET,
            o::glClientWaitSync => return WAIT_FAILED,
            o::glGetSynciv if a[1] as u32 as u64 == SYNC_STATUS => program.write(a[4], &SIGNALED.to_le_bytes()),
            o::glGetQueryObjectuiv if a[1] as u32 as u64 == QUERY_RESULT_AVAILABLE => program.write(a[2], &1u32.to_le_bytes()),
            _ => {}
        }
        0
    }
}

impl Loader {
    /// A `gl` call of a thread's; without a current context it does nothing.
    pub(super) fn gles_call(&self, vcpu: u32, c: &'static Call, a: &[u64]) -> u64 {
        log::trace!("[gles] {}({a:x?})", c.name);
        if c.ordinal == o::glClientWaitSync { return self.gles_wait(vcpu, c, a); }
        self.gles_run(vcpu, c, a)
    }

    /// `glClientWaitSync`, asked for again and again so that other threads
    /// have their turn.
    fn gles_wait(&self, vcpu: u32, c: &'static Call, a: &[u64]) -> u64 {
        const TIMEOUT_EXPIRED: u64 = 0x911B;
        let until = Instant::now().checked_add(Duration::from_nanos(a[2]));
        let mut flags = a[1];
        loop {
            let left = until.map_or(WAIT_SLICE_NS, |u| u.saturating_duration_since(Instant::now()).as_nanos().min(u128::from(WAIT_SLICE_NS)) as u64);
            let how = self.gles_run(vcpu, c, &[a[0], flags, left]);
            if how as u32 as u64 != TIMEOUT_EXPIRED || left < WAIT_SLICE_NS { return how; }
            flags = 0;
            let link = self.shared.opengl.lock_or_recover().es.enter(vcpu).map(|cx| cx.link.clone());
            if let Some(link) = link { link.give_way(); }
        }
    }

    fn gles_run(&self, vcpu: u32, c: &'static Call, a: &[u64]) -> u64 {
        let program = Program { loader: self, is_wide: true };
        let state: &mut OpenGl = &mut self.shared.opengl.lock_or_recover();
        let is_drawing = c.name.starts_with("glDraw") && c.ordinal != o::glDrawBuffers || c.name.starts_with("glClearBuffer") || matches!(c.ordinal, o::glClear | o::glBlitFramebuffer);
        if is_drawing || c.ordinal == o::glViewport { self.egl_follow_current(&mut state.es, vcpu); }
        if is_drawing { state.es.drawn(vcpu); }
        let Some(cx) = state.es.enter(vcpu) else { return 0 };
        if cx.link.lost() { return cx.lost_answer(c, a, program); }
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        match c.ordinal {
            o::glGetError => {
                if cx.client.error != 0 { return u64::from(std::mem::take(&mut cx.client.error)); }
                let answer = cx.ask(message(c.ordinal)).map(|r| r.answer.value);
                return answer.unwrap_or_else(|| cx.lost_answer(c, a, program));
            }
            o::glGetString | o::glGetStringi => {
                let mut m = message(c.ordinal);
                for i in 0..a.len() { m.word(word(i)); }
                let text = cx.ask(m).filter(|r| r.answer.value != 0).and_then(|r| outputs(&cx.link, &r));
                return text.map_or(0, |t| self.opengl_text(state, t));
            }
            o::glVertexAttribPointer | o::glVertexAttribIPointer => cx.point(c, a),
            o::glGetVertexAttribPointerv => {
                let ours = cx.client.attributes.get(word(0) as usize).filter(|x| cx.client.vertex_array == 0 && x.buffer == 0);
                const VERTEX_ATTRIB_ARRAY_POINTER: u32 = 0x8645;
                match ours.filter(|_| word(1) == VERTEX_ATTRIB_ARRAY_POINTER) {
                    Some(x) => program.write(a[2], &x.at.to_le_bytes()),
                    None => {
                        let mut m = message(c.ordinal);
                        for w in [word(0), word(1)] { m.word(w); }
                        if let Some((_, all)) = cx.ask_for(m) && let Some(v) = all.first() { program.write(a[2], v); }
                    }
                }
            }
            o::glGetPointerv => {
                // GL_DEBUG_CALLBACK_FUNCTION, GL_DEBUG_CALLBACK_USER_PARAM
                match cx.client.callback.get(word(0).wrapping_sub(0x8244) as usize) { Some(v) => program.write(a[1], &v.to_le_bytes()), None => cx.fail(INVALID_ENUM) }
            }
            o::glDebugMessageCallback => cx.client.callback = [a[0], a[1]],
            o::glDrawArrays | o::glDrawArraysInstanced | o::glDrawElements | o::glDrawElementsInstanced | o::glDrawRangeElements
            | o::glDrawElementsBaseVertex | o::glDrawRangeElementsBaseVertex | o::glDrawElementsInstancedBaseVertex => cx.draw(c, a, program),
            o::glDrawArraysIndirect | o::glDrawElementsIndirect | o::glDispatchComputeIndirect => {
                let (at, values) = (a[a.len() - 1], &a[..a.len() - 1]);
                let mut m = message(c.ordinal);
                for &v in values { m.word(v as u32); }
                m.long(at);
                cx.queue(m);
            }
            o::glTexImage2D | o::glTexSubImage2D | o::glTexImage3D | o::glTexSubImage3D | o::glCompressedTexImage2D | o::glCompressedTexSubImage2D
            | o::glCompressedTexImage3D | o::glCompressedTexSubImage3D => {
                let Some(source) = cx.picture(c, a, program) else { return 0 };
                let mut m = message(c.ordinal);
                for (p, &v) in c.params.iter().zip(a) { if let Param::Value(ty) = p { m.value(*ty, v); } }
                source.put(&mut m);
                cx.queue(m);
            }
            o::glReadPixels | o::glReadnPixels => cx.read_pixels(c, a, program),
            o::glShaderSource | o::glCreateShaderProgramv => {
                let Ok(n) = usize::try_from(word(1) as i32) else { cx.fail(INVALID_VALUE); return 0 };
                let lengths = if c.ordinal == o::glShaderSource { a[3] } else { 0 };
                let Some(text) = cx.strings(n, a[2], lengths, program) else { return cx.unreadable(c) };
                let mut m = message(c.ordinal);
                m.word(word(0));
                m.data(Some(&text));
                if c.ordinal == o::glShaderSource { cx.queue(m) } else { return cx.ask(m).map_or(0, |r| r.answer.value); }
            }
            o::glTransformFeedbackVaryings | o::glGetUniformIndices => {
                let Ok(n) = usize::try_from(word(1) as i32) else { cx.fail(INVALID_VALUE); return 0 };
                let all = if n == 0 { Some(Vec::new()) } else { program.pointers(a[2], n) };
                let names = all.and_then(|all| {
                    let mut names = Vec::new();
                    for at in all {
                        names.extend(program.text(at)?);
                        names.push(0);
                        if names.len() > MAX_DATA { return None; }
                    }
                    Some(names)
                });
                let Some(names) = names else { return cx.unreadable(c) };
                let mut m = message(c.ordinal);
                for w in [word(0), n as u32] { m.word(w); }
                let is_query = c.ordinal == o::glGetUniformIndices;
                if !is_query { m.word(word(3)); }
                m.data(Some(&names));
                if !is_query { cx.queue(m); } else if let Some((_, all)) = cx.ask_for(m) && let Some(v) = all.first() { program.write(a[3], v); }
            }
            o::glMapBufferRange | o::glUnmapBuffer | o::glFlushMappedBufferRange | o::glGetBufferPointerv => return self.gles_mapping(&mut state.es, vcpu, c, a),
            o::glGenVertexArrays => {
                cx.send(c, a, None, program);
                for v in names(program, a[0], a[1]) { cx.client.vertex_arrays.insert(v, 0); }
            }
            _ => {
                // (The names that end are read once: what is followed is
                // what is sent.)
                cx.follow(c, a, program);
                let v = cx.send(c, a, None, program);
                let ended = if c.ordinal == o::glDeleteBuffers { names(program, a[0], a[1]) } else { Vec::new() };
                // A new store ends a buffer's mapping too.
                let renewed = (c.ordinal == o::glBufferData).then(|| cx.client.bound(word(0)));
                let family = cx.family;
                if !ended.is_empty() || renewed.is_some() { self.gles_forget_mapped(&mut state.es, |f, b| f == family && (ended.contains(&b) || renewed == Some(b))); }
                return v;
            }
        }
        0
    }
}
