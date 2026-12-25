// SPDX-License-Identifier: GPL-3.0-or-later

//! OpenGL ES in a program's graphics process: its contexts and surfaces,
//! and the calls on the host's driver.
//!
//! **A context is current to a thread** of the program's. Here one thread
//! runs them all: the program's side tells which one follows before the
//! calls of another ([`own::CURRENT`]).
//!
//! **A window's picture** is read through a context of ours for each
//! configuration, so that no state of the program's changes it, nor the
//! other way round.
//!
//! The program is not trusted: a message that is none ends the link
//! (`None`). What OpenGL ES itself refuses is the driver's to refuse, but
//! for what it would take on trust: that an address is one, that a buffer
//! is bound where an offset is given, and that a draw's arrays are as long
//! as it reaches. Those fail the call here (`GL_INVALID_OPERATION`).

use std::collections::HashMap;

use super::super::gl::egl::{self, Context as HostContext, Surface as HostSurface};
use super::super::gl::sizes::MAX_DATA;
use super::super::gl::wire::{Data, Reader, SPARE};
use super::super::gl::{Call, Param, Ret, Ty};
use super::draw::{self, Draw, Indices};
use super::host::{self, Es, Fence, CONFIG_WORDS};
use super::pixels::{self, Store, UNPACK};
use super::sizes;
use super::tables::o;
use super::{call, own, NO_RANGE};
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};

/// The most objects of EGL's a program has, and the pels of all its
/// surfaces, each as often as it has samples.
const MAX_CONTEXTS: usize = 256;
const MAX_SURFACES: usize = 1024;
const MAX_SYNCS: usize = 65_536;
const MAX_PELS: u64 = 1 << 28;
/// The longest one message waits: what a program waits for longer, it asks
/// again and again for.
const LONGEST_WAIT_NS: u64 = 100_000_000;

/// EGL's errors.
const EGL_SUCCESS: u32 = 0x3000;
const BAD_ALLOC: u32 = 0x3003;
const EGL_CONTEXT_LOST: u32 = 0x300E;

const INVALID_ENUM: u32 = 0x0500;
const INVALID_VALUE: u32 = 0x0501;
const INVALID_OPERATION: u32 = 0x0502;
const VERSION: u32 = 0x1F02;
const EXTENSIONS: u32 = 0x1F03;
const NUM_EXTENSIONS: u32 = 0x821D;
const NUM_PROGRAM_BINARY_FORMATS: u32 = 0x87FE;
const NUM_SHADER_BINARY_FORMATS: u32 = 0x8DF9;
const PROGRAM_BINARY_FORMATS: u32 = 0x87FF;
const SHADER_BINARY_FORMATS: u32 = 0x8DF8;
const ARRAY_BUFFER: u32 = 0x8892;
const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const ARRAY_BUFFER_BINDING: u32 = 0x8894;
const ELEMENT_ARRAY_BUFFER_BINDING: u32 = 0x8895;
const VERTEX_ARRAY_BINDING: u32 = 0x85B5;
const PIXEL_PACK_BUFFER_BINDING: u32 = 0x88ED;
const PIXEL_UNPACK_BUFFER_BINDING: u32 = 0x88EF;
const DRAW_INDIRECT_BUFFER_BINDING: u32 = 0x8F43;
const DISPATCH_INDIRECT_BUFFER_BINDING: u32 = 0x90EF;
const MAX_VERTEX_ATTRIBS: u32 = 0x8869;
const PRIMITIVE_RESTART_FIXED_INDEX: u32 = 0x8D69;
const VERTEX_ATTRIB_ARRAY_ENABLED: u32 = 0x8622;
const VERTEX_ATTRIB_ARRAY_POINTER: u32 = 0x8645;
const VERTEX_ATTRIB_ARRAY_BUFFER_BINDING: u32 = 0x889F;
const VERTEX_ATTRIB_ARRAY_DIVISOR: u32 = 0x88FE;
const BUFFER_MAPPED: u32 = 0x88BC;
const BUFFER_MAP_POINTER: u32 = 0x88BD;
const BUFFER_MAP_LENGTH: u32 = 0x9120;
const BUFFER_ACCESS_FLAGS: u32 = 0x911F;
const MAP_READ_BIT: u32 = 1;
const MAP_WRITE_BIT: u32 = 2;
const RGBA: u64 = 0x1908;
const UNSIGNED_BYTE: u64 = 0x1401;
/// OpenGL ES 3.0, from which on there are the objects its state tells of.
const VERSION_3: u32 = 3;

/// What `glGetError` says once the driver has lost its context.
pub const CONTEXT_LOST: u32 = 0x0507;

/// Extensions that add no call: those of the host's in this list are the
/// program's.
const KNOWN_EXTENSIONS: &[&str] = &[
    "GL_EXT_blend_minmax", "GL_EXT_color_buffer_float", "GL_EXT_color_buffer_half_float", "GL_EXT_float_blend", "GL_EXT_sRGB",
    "GL_EXT_shader_texture_lod", "GL_EXT_shadow_samplers", "GL_EXT_texture_compression_bptc", "GL_EXT_texture_compression_dxt1",
    "GL_EXT_texture_compression_rgtc", "GL_EXT_texture_compression_s3tc", "GL_EXT_texture_filter_anisotropic", "GL_EXT_texture_format_BGRA8888",
    "GL_EXT_texture_norm16", "GL_EXT_texture_rg", "GL_EXT_texture_type_2_10_10_10_REV", "GL_KHR_texture_compression_astc_ldr",
    "GL_OES_compressed_ETC1_RGB8_texture", "GL_OES_depth24", "GL_OES_depth_texture", "GL_OES_element_index_uint", "GL_OES_fbo_render_mipmap",
    "GL_OES_packed_depth_stencil", "GL_OES_rgb8_rgba8", "GL_OES_standard_derivatives", "GL_OES_texture_float", "GL_OES_texture_float_linear",
    "GL_OES_texture_half_float", "GL_OES_texture_half_float_linear", "GL_OES_texture_npot", "GL_OES_vertex_half_float",
];

struct Context {
    host: HostContext,
    /// Whom it shares its objects with: a number of ours, never used again
    /// (a client's own may be).
    family: u64,
    /// The driver's version, of the major number; 0 until it was asked.
    version: u32,
    /// An error of ours, told before the driver's.
    error: u32,
    /// Whether every array that is on is in a buffer, as far as is known.
    has_buffers: bool,
}

struct Surface {
    host: HostSurface,
    config: usize,
    size: (u32, u32),
    is_srgb: bool,
    /// A window's.
    picture: Option<SharedPixmap>,
}

/// A program's OpenGL ES.
#[derive(Default)]
pub struct Server {
    /// The host's, once asked for; `Some(None)`: it has none.
    es: Option<Option<Es>>,
    contexts: HashMap<u32, Context>,
    surfaces: HashMap<u32, Surface>,
    /// The current context, what it draws into and what it reads from.
    current: Option<[u32; 3]>,
    /// `glFenceSync`'s, by their numbers: whose family's they are, and the
    /// driver's own.
    syncs: HashMap<u64, (u64, u64)>,
    last_family: u64,
    last_sync: u64,
    fences: HashMap<u32, Fence>,
    /// Ours, for reading pictures, by their configuration's place.
    readers: HashMap<usize, HostContext>,
    /// A picture whose memory goes with the next answer.
    pub passing: Option<std::os::fd::OwnedFd>,
}

/// What an argument that is an offset or a pointer came as.
enum Source { Null, Here(Data), Buffer(u64) }

impl Source {
    fn read(r: &mut Reader) -> Option<Source> {
        Some(match r.word()? { 0 => Source::Null, 1 => Source::Here(r.data(SPARE)??), 2 => Source::Buffer(r.long()?), _ => return None })
    }
}

/// An answer: its value and outputs.
type Answer = (u64, Vec<u8>);

fn value(v: u64) -> Option<Answer> { Some((v, Vec::new())) }

/// The names in `data`, `n` of them, each with its zero.
fn names(data: &Data, n: usize) -> Option<Vec<u64>> {
    let mut at = Vec::new();
    let mut from = 0;
    for name in data.bytes().split_inclusive(|&b| b == 0) {
        if name.last() != Some(&0) { return None; }
        at.push(data.address() + from);
        from += name.len() as u64;
    }
    (at.len() == n).then_some(at)
}

/// How many bytes the driver wrote of what held 0 before the first call
/// and 0xFF before the second.
fn written(first: &[u8], second: &[u8]) -> usize { first.iter().zip(second).rposition(|(&a, &b)| (a, b) != (0, 0xFF)).map_or(0, |i| i + 1) }

/// Outputs one after the other, each with its length.
fn outputs(all: &[&[u8]]) -> Vec<u8> { all.iter().flat_map(|o| [&(o.len() as u32).to_le_bytes()[..], o].concat()).collect() }

impl Server {
    /// Make the message `ordinal` (less [`super::FIRST`]) says.
    pub fn run(&mut self, ordinal: u32, bytes: &[u8], pending: &[u8]) -> Option<Answer> {
        let r = &mut Reader::new(bytes, pending);
        match ordinal {
            own::OPEN => { r.words::<0>()?; Some(self.open()) }
            own::CONTEXT => { let [id, config, share, major, minor] = r.words()?; value(self.make_context(id, config as usize, share, (major, minor))?.into()) }
            own::END_CONTEXT => { let [id] = r.words()?; self.end_context(id); value(0) }
            own::SURFACE => { let [id, config, w, h, is_window, is_srgb] = r.words()?; value(self.make_surface(id, config as usize, (w, h), is_window != 0, is_srgb != 0)?.into()) }
            own::END_SURFACE => { let [id] = r.words()?; self.end_surface(id); value(0) }
            own::CURRENT => value(self.make_current(r.words()?)?.into()),
            own::SWAP => { let [id, w, h, brings] = r.words()?; value(self.swap(id, (w, h), brings != 0)?.into()) }
            own::DRAW => { let d = Draw::read(r)?; self.draw(&d); value(0) }
            own::RANGE => {
                let at = r.long()?;
                let [count, ty] = r.words()?;
                let n = (count as usize).checked_mul(draw::index_size(ty)?)?;
                value(self.range(at, n, ty).map_or(NO_RANGE, |(lo, hi)| u64::from(hi) << 32 | u64::from(lo)))
            }
            own::SYNC => {
                let [id] = r.words()?;
                if self.fences.contains_key(&id) { return None; }
                let made = self.es().filter(|_| self.current.is_some() && self.fences.len() < MAX_SYNCS).and_then(Es::fence);
                value(made.is_some_and(|f| self.fences.insert(id, f).is_none()).into())
            }
            own::END_SYNC => {
                let [id] = r.words()?;
                if let Some(f) = self.fences.remove(&id) && let Some(e) = self.es() { e.end_fence(f); }
                value(0)
            }
            own::WAIT_SYNC => {
                let (id, flushes, ns) = (r.word()?, r.word()?, r.long()?);
                let fence = *self.fences.get(&id).filter(|_| r.is_done())?;
                value(self.es()?.wait(fence, flushes != 0, ns.min(LONGEST_WAIT_NS)).into())
            }
            _ => self.call(call(ordinal)?.1, r),
        }
    }

    fn es(&self) -> Option<&Es> { self.es.as_ref()?.as_ref() }

    fn context(&self) -> Option<&Context> { self.contexts.get(&self.current?[0]) }
    fn context_mut(&mut self) -> Option<&mut Context> { self.contexts.get_mut(&self.current?[0]) }

    /// A `gl` call whose arguments are values, or pointers to memory of
    /// ours: 0 without a context.
    ///
    /// # Safety
    ///
    /// Each pointer is null or to memory of the length OpenGL ES gives it,
    /// but for those the driver only keeps.
    unsafe fn gl(&self, ordinal: u32, args: &[u64]) -> u64 {
        // SAFETY: the current context, or ours for a while, is this
        // thread's; the rest is the caller's word.
        self.es().map_or(0, |e| unsafe { e.call(ordinal, args) })
    }

    /// The first value a query (`ordinal`) of the driver's gives, whose
    /// last argument is where it goes.
    fn asked(&self, ordinal: u32, args: &[u64]) -> u64 {
        let mut room = Data::zeros(sizes::FEW, 0);
        let args = [args, &[room.address_mut()]].concat();
        // SAFETY: the room is more than any value takes.
        unsafe { self.gl(ordinal, &args) };
        room.bytes().first_chunk().map_or(0, |b| u64::from_le_bytes(*b))
    }

    fn integer(&self, name: u32) -> u32 { self.asked(o::glGetIntegerv, &[name.into()]) as u32 }

    /// A binding that only version 3 has.
    fn binding_3(&self, name: u32) -> u32 { if self.context().is_some_and(|c| c.version >= VERSION_3) { self.integer(name) } else { 0 } }

    /// Note an error for the program, unless it has one to hear of.
    fn fail(&mut self, error: u32) {
        if let Some(c) = self.context_mut() && c.error == 0 { c.error = error; }
    }

    /// Make the current context the host's again, after ours or OpenGL's.
    pub fn restore(&self) -> bool {
        let Some(e) = self.es() else { return true };
        let [context, draw, read] = self.current.unwrap_or_default();
        let surface = |id: u32| self.surfaces.get(&id).map(|s| s.host);
        e.host.current(self.contexts.get(&context).map(|c| c.host), surface(draw), surface(read))
    }

    fn open(&mut self) -> Answer {
        // (Looking for it makes contexts current.)
        if self.es.is_none() { self.es = Some(host::open()); }
        self.restore();
        let words: Vec<u8> = self.es().iter().flat_map(|e| e.configs()).flatten().flat_map(|w| w.to_le_bytes()).collect();
        ((words.len() / (4 * CONFIG_WORDS)) as u64, words)
    }

    /// EGL's error; `None`: such a context cannot be asked for.
    fn make_context(&mut self, id: u32, config: usize, share: u32, version: (u32, u32)) -> Option<u32> {
        if id == 0 || self.contexts.contains_key(&id) { return None; }
        let shared = if share == 0 { None } else { Some(self.contexts.get(&share)?) };
        let (family, shared) = shared.map_or((self.last_family + 1, None), |c| (c.family, Some(c.host)));
        let e = self.es()?;
        e.config(config)?;
        if self.contexts.len() >= MAX_CONTEXTS { return Some(BAD_ALLOC); }
        let Some(host) = e.context(config, shared, version) else { return Some(failure(e)) };
        self.last_family = self.last_family.max(family);
        self.contexts.insert(id, Context { host, family, version: 0, error: 0, has_buffers: false });
        Some(EGL_SUCCESS)
    }

    fn end_context(&mut self, id: u32) {
        if self.current.is_some_and(|c| c[0] == id) { self.current = None; self.restore(); }
        let Some(c) = self.contexts.remove(&id) else { return };
        // The driver's fences go with the last context that has them.
        if !self.contexts.values().any(|o| o.family == c.family) { self.syncs.retain(|_, s| s.0 != c.family); }
        if let Some(e) = self.es() { e.host.end(c.host); }
    }

    /// The pels of every surface, as often as each has samples.
    fn pels(&self) -> u64 {
        self.surfaces.values().map(|s| u64::from(s.size.0) * u64::from(s.size.1) * u64::from(self.es().and_then(|e| e.config(s.config)).map_or(1, |c| c.1))).sum()
    }

    /// A surface of the host's, empty.
    fn new_surface(&self, config: usize, (w, h): (u32, u32), is_srgb: bool) -> Result<HostSurface, u32> {
        const GL_COLORSPACE: i32 = 0x309D;
        const COLORSPACE_SRGB: i32 = 0x3089;
        let e = self.es().ok_or(BAD_ALLOC)?;
        let (handle, samples) = e.config(config).ok_or(BAD_ALLOC)?;
        if self.pels() + u64::from(w) * u64::from(h) * u64::from(samples) > MAX_PELS { return Err(BAD_ALLOC); }
        e.host.surface(handle, (w, h), if is_srgb { &[GL_COLORSPACE, COLORSPACE_SRGB] } else { &[] }).ok_or_else(|| failure(e))
    }

    /// EGL's error; `None`: such a surface cannot be asked for.
    fn make_surface(&mut self, id: u32, config: usize, size: (u32, u32), is_window: bool, is_srgb: bool) -> Option<u32> {
        if id == 0 || self.surfaces.contains_key(&id) || !is_size(size) { return None; }
        self.es()?.config(config)?;
        if self.surfaces.len() >= MAX_SURFACES { return Some(BAD_ALLOC); }
        let host = match self.new_surface(config, size, is_srgb) { Ok(s) => s, Err(e) => return Some(e) };
        let mut s = Surface { host, config, size, is_srgb, picture: None };
        if is_window && !self.give_picture(&mut s) {
            self.es()?.host.end_surface(host);
            return Some(BAD_ALLOC);
        }
        self.surfaces.insert(id, s);
        Some(EGL_SUCCESS)
    }

    /// Memory for a window's picture, which goes to the program too.
    fn give_picture(&mut self, s: &mut Surface) -> bool {
        s.picture = SharedPixmap::create(s.size.0, s.size.1).ok();
        self.passing = s.picture.as_ref().and_then(|p| p.fd()?.try_clone_to_owned().ok());
        self.passing.is_some()
    }

    fn end_surface(&mut self, id: u32) {
        if self.current.is_some_and(|c| c[1..].contains(&id)) { self.current = None; self.restore(); }
        if let Some(s) = self.surfaces.remove(&id) && let Some(e) = self.es() { e.host.end_surface(s.host); }
    }

    /// EGL's error; `None`: one of them is none of the program's.
    fn make_current(&mut self, all: [u32; 3]) -> Option<u32> {
        let [context, draw, read] = all;
        let is_known = |id: u32| id == 0 || self.surfaces.contains_key(&id);
        if context != 0 && !self.contexts.contains_key(&context) || !is_known(draw) || !is_known(read) { return None; }
        self.current = (context != 0).then_some(all);
        if !self.restore() {
            let error = self.es().map_or(BAD_ALLOC, failure);
            self.current = None;
            self.restore();
            return Some(error);
        }
        if self.context().is_some_and(|c| c.version == 0) {
            // (`GL_MAJOR_VERSION` is version 3's own: "OpenGL ES 3.2 …".)
            let text = self.string(VERSION).unwrap_or_default();
            let version = text.split(' ').nth(2).and_then(|v| v.split('.').next()?.parse().ok()).unwrap_or(2);
            if let Some(c) = self.context_mut() { c.version = version; }
        }
        Some(EGL_SUCCESS)
    }

    /// Bring the picture of the window's surface `id` if it is wanted, then
    /// follow the window's size. EGL's error; `None`: it is no window's.
    fn swap(&mut self, id: u32, size: (u32, u32), brings: bool) -> Option<u32> {
        if !is_size(size) { return None; }
        let s = self.surfaces.get(&id)?;
        let (config, old, is_srgb, was) = (s.config, s.host, s.is_srgb, s.size);
        s.picture.as_ref()?;
        if brings {
            // SAFETY: a call without arguments.
            if self.current.is_some() { unsafe { self.gl(o::glFinish, &[]) }; }
            // (Our context may be lost with the device: a new one is not.)
            let is_read = self.read_picture(id) || self.end_reader(id) && self.read_picture(id);
            self.restore();
            if !is_read {
                // (A context that is lost says so for ever.)
                let error = self.take_error();
                self.fail(error);
                return Some(if error == CONTEXT_LOST { EGL_CONTEXT_LOST } else { BAD_ALLOC });
            }
        }
        if size == was { return Some(EGL_SUCCESS); }
        let new = match self.new_surface(config, size, is_srgb) { Ok(n) => n, Err(e) => return Some(e) };
        let mut s = Surface { host: new, config, size, is_srgb, picture: None };
        if !self.give_picture(&mut s) {
            self.es()?.host.end_surface(new);
            return Some(BAD_ALLOC);
        }
        self.surfaces.insert(id, s);
        self.restore();
        self.es()?.host.end_surface(old);
        Some(EGL_SUCCESS)
    }

    /// End the context of ours that reads the surface `id`; whether there
    /// was one.
    fn end_reader(&mut self, id: u32) -> bool {
        let reader = self.surfaces.get(&id).and_then(|s| self.readers.remove(&s.config));
        self.restore();
        if let Some(c) = reader && let Some(e) = self.es() { e.host.end(c); }
        reader.is_some()
    }

    /// Read a surface through a context of ours, which is then current.
    fn read_picture(&mut self, id: u32) -> bool {
        let Some(s) = self.surfaces.get(&id) else { return false };
        let (config, host, (w, h)) = (s.config, s.host, s.size);
        if !self.readers.contains_key(&config) {
            let Some(c) = self.es().and_then(|e| e.context(config, None, (2, 0))) else { return false };
            self.readers.insert(config, c);
        }
        let Some(e) = self.es() else { return false };
        if !e.host.current(self.readers.get(&config).copied(), Some(host), Some(host)) { return false; }
        let mut pels = vec![0u32; w as usize * h as usize];
        // SAFETY: our context is current, whose pictures are tightly packed
        // at 4 bytes a pel, and `pels` has room for this one.
        let error = unsafe {
            e.call(o::glReadPixels, &[0, 0, w.into(), h.into(), RGBA, UNSIGNED_BYTE, pels.as_mut_ptr().expose_provenance() as u64]);
            e.call(o::glGetError, &[])
        };
        let Some(picture) = self.surfaces.get(&id).and_then(|s| s.picture.as_ref()) else { return false };
        // Red is the first byte there and the third here.
        for p in &mut pels { *p = p.swap_bytes().rotate_right(8); }
        // OpenGL's first row is the lowest one.
        error == 0 && pels.chunks(w as usize).rev().enumerate().all(|(y, row)| picture.write_row(0, y as i64, row))
    }

    /// The indices' least and greatest in the bound buffer.
    fn range(&self, at: u64, n: usize, ty: u32) -> Option<(u32, u32)> {
        if self.current.is_none() || self.integer(ELEMENT_ARRAY_BUFFER_BINDING) == 0 || n == 0 || i64::try_from(at).is_err() { return None; }
        let target = u64::from(ELEMENT_ARRAY_BUFFER);
        // SAFETY: values. What it gives is read while it is mapped, as long
        // as was asked for.
        unsafe {
            let p = self.gl(o::glMapBufferRange, &[target, at, n as u64, MAP_READ_BIT.into()]);
            if p == 0 {
                self.gl(o::glGetError, &[]);
                return None;
            }
            let indices = std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(p as usize), n);
            let range = draw::range(indices, ty, self.restarts());
            self.gl(o::glUnmapBuffer, &[target]);
            range
        }
    }

    fn restarts(&self) -> bool {
        // SAFETY: a value.
        self.context().is_some_and(|c| c.version >= VERSION_3) && unsafe { self.gl(o::glIsEnabled, &[PRIMITIVE_RESTART_FIXED_INDEX.into()]) } as u8 != 0
    }

    fn attribute(&self, i: u32, name: u32) -> u32 { self.asked(o::glGetVertexAttribiv, &[i.into(), name.into()]) as u32 }

    /// The attributes that are on, in no buffer and none of `brought`: their
    /// address is one nobody vouches for. A program may leave one on that
    /// its shaders do not use, so a draw is made without them.
    fn loose(&mut self, brought: &[draw::Array]) -> Vec<u32> {
        if brought.is_empty() && self.context().is_some_and(|c| c.has_buffers) { return Vec::new(); }
        let is_loose = |i: &u32| !brought.iter().any(|a| a.index == *i)
            && self.attribute(*i, VERTEX_ATTRIB_ARRAY_ENABLED) != 0 && self.attribute(*i, VERTEX_ATTRIB_ARRAY_BUFFER_BINDING) == 0;
        let loose: Vec<u32> = (0..self.integer(MAX_VERTEX_ATTRIBS)).filter(is_loose).collect();
        if let Some(c) = self.context_mut() { c.has_buffers = loose.is_empty() && brought.is_empty(); }
        loose
    }

    /// Make a draw while the attributes `loose` are off.
    fn without(&self, loose: &[u32], draw: impl FnOnce()) {
        let switch = |ordinal: u32| for &i in loose {
            // SAFETY: a value.
            unsafe { self.gl(ordinal, &[i.into()]) };
        };
        switch(o::glDisableVertexAttribArray);
        // (One that would not go off is still looked for.)
        if loose.iter().all(|&i| self.attribute(i, VERTEX_ATTRIB_ARRAY_ENABLED) == 0) { draw(); }
        switch(o::glEnableVertexAttribArray);
    }

    fn draw(&mut self, d: &Draw) {
        if self.current.is_none() || self.es().is_none() { return; }
        if !d.arrays.is_empty() && self.binding_3(VERTEX_ARRAY_BINDING) != 0 { return self.fail(INVALID_OPERATION); }
        let bound = self.integer(ARRAY_BUFFER_BINDING);
        // SAFETY: a context is current. What the driver is told here is not
        // read before the draw, which is made only when each array has every
        // element it reaches and the driver took its address, and the
        // indices are there (`can_draw`), both looked at once all is as the
        // draw finds it. They outlive the draw, after which none is told any
        // more: null and no stride are always taken.
        let can = unsafe {
            if !d.arrays.is_empty() { self.gl(o::glBindBuffer, &[ARRAY_BUFFER.into(), 0]); }
            let taken = d.arrays.iter().all(|a| {
                self.point(a, 0, a.origin());
                a.origin() == self.asked(o::glGetVertexAttribPointerv, &[a.index.into(), VERTEX_ATTRIB_ARRAY_POINTER.into()])
            });
            let loose = self.loose(&d.arrays);
            let can = taken && self.can_draw(d);
            if can { self.without(&loose, || self.draw_now(d)); }
            for a in &d.arrays {
                self.point(a, 0, 0);
                self.point(a, a.layout.stride, 0);
            }
            if !d.arrays.is_empty() { self.gl(o::glBindBuffer, &[ARRAY_BUFFER.into(), bound.into()]); }
            can
        };
        if !can { self.fail(INVALID_OPERATION); }
    }

    /// Tell the driver of an attribute's array.
    ///
    /// # Safety
    ///
    /// No draw reads at `address` what is not there.
    unsafe fn point(&self, a: &draw::Array, stride: u32, address: u64) {
        let l = &a.layout;
        let [index, size, ty, stride] = [a.index, l.size, l.ty, stride].map(u64::from);
        // SAFETY: the driver only keeps the address.
        unsafe {
            if l.is_integer { self.gl(o::glVertexAttribIPointer, &[index, size, ty, stride, address]) } else {
                self.gl(o::glVertexAttribPointer, &[index, size, ty, l.is_normalized.into(), stride, address])
            };
        }
    }

    /// Whether the draw's indices are where it says, and its arrays as long
    /// as it reaches.
    fn can_draw(&self, d: &Draw) -> bool {
        let is_bound = self.integer(ELEMENT_ARRAY_BUFFER_BINDING) != 0;
        if match d.indices { Indices::None => false, Indices::Here(_) => is_bound, Indices::Buffer(_) => !is_bound } { return false; }
        if d.arrays.is_empty() { return true; }
        let range = match &d.indices {
            Indices::None => None,
            Indices::Here(i) => draw::range(i.bytes(), d.head.ty, self.restarts()),
            Indices::Buffer(at) => {
                let n = usize::try_from(d.head.count).ok().zip(draw::index_size(d.head.ty)).and_then(|(n, size)| n.checked_mul(size));
                n.and_then(|n| self.range(*at, n, d.head.ty))
            }
        };
        // (Without a vertex there is nothing to draw, nor to read.)
        if !matches!(d.indices, Indices::None) && range.is_none() { return false; }
        let has_divisors = self.context().is_some_and(|c| c.version >= VERSION_3);
        d.arrays.iter().all(|a| {
            let divisor = if has_divisors { self.attribute(a.index, VERTEX_ATTRIB_ARRAY_DIVISOR) } else { 0 };
            draw::reach(&d.head, range, divisor).is_some_and(|r| a.has(r))
        })
    }

    /// # Safety
    ///
    /// As [`Self::draw`] has it.
    unsafe fn draw_now(&self, d: &Draw) {
        let h = &d.head;
        let [mode, first, count, ty] = [h.mode, h.first as u32, h.count as u32, h.ty].map(u64::from);
        let indices = match &d.indices { Indices::None => None, Indices::Here(i) => Some(i.address()), Indices::Buffer(at) => Some(*at) };
        let instances = h.instances.map(|n| u64::from(n as u32));
        let base = h.base.map(|n| u64::from(n as u32));
        // SAFETY: the caller's word.
        unsafe {
            match (indices, instances, base) {
                (None, None, _) => self.gl(o::glDrawArrays, &[mode, first, count]),
                (None, Some(n), _) => self.gl(o::glDrawArraysInstanced, &[mode, first, count, n]),
                (Some(i), None, None) => self.gl(o::glDrawElements, &[mode, count, ty, i]),
                (Some(i), Some(n), None) => self.gl(o::glDrawElementsInstanced, &[mode, count, ty, i, n]),
                (Some(i), None, Some(b)) => self.gl(o::glDrawElementsBaseVertex, &[mode, count, ty, i, b]),
                (Some(i), Some(n), Some(b)) => self.gl(o::glDrawElementsInstancedBaseVertex, &[mode, count, ty, i, n, b]),
            };
        }
    }

    /// A `gl` call. Its values are first in the message, then what its
    /// pointers name, in their order.
    fn call(&mut self, c: &'static Call, r: &mut Reader) -> Option<Answer> {
        if let Some(done) = self.call_by_hand(c, r) { return done; }
        if c.params.contains(&Param::Address) { return None; }
        let mut args = vec![0u64; c.params.len()];
        for (arg, p) in args.iter_mut().zip(c.params) { if let Param::Value(ty) = p { *arg = r.value(*ty)?; } }
        let mut data = Vec::new();
        for (i, p) in c.params.iter().enumerate() {
            let Param::In(..) = p else { continue };
            match r.data(SPARE)? {
                // (What follows a string is zeros.)
                Some(d) if sizes::is_text(c, i, &args) || d.len == sizes::bytes(c, i, &args)? => { args[i] = d.address(); data.push(d); }
                None if sizes::may_be_null(c.ordinal) => {}
                _ => return None,
            }
        }
        let mut rooms = Vec::new();
        for (i, p) in c.params.iter().enumerate() {
            if let Param::Out(..) = p && r.word()? != 0 { rooms.push((i, sizes::bytes(c, i, &args)?)); }
        }
        if c.ordinal == o::glGetActiveUniformBlockiv && self.current.is_some() && let Some(room) = rooms.first_mut() {
            // (One value for each of its uniforms.)
            const ACTIVE_UNIFORMS: u64 = 0x8A42;
            let n = self.asked(c.ordinal, &[args[0], args[1], ACTIVE_UNIFORMS]) as u32;
            room.1 = room.1.max(usize::try_from(n as i32).unwrap_or(0).checked_mul(4)?);
        }
        if !r.is_done() || rooms.iter().map(|r| r.1).sum::<usize>() > 2 * MAX_DATA { return None; }
        if self.current.is_none() || self.es().is_none() { return value(0); }
        self.note(c.ordinal);
        self.made(c, args, rooms)
    }

    /// Forget what a call changes of what is known.
    fn note(&mut self, ordinal: u32) {
        let changes = matches!(ordinal, o::glEnableVertexAttribArray | o::glVertexAttribPointer | o::glVertexAttribIPointer | o::glBindVertexArray
            | o::glDeleteVertexArrays | o::glDeleteBuffers | o::glBindVertexBuffer | o::glVertexAttribBinding);
        if changes && let Some(c) = self.context_mut() { c.has_buffers = false; }
    }

    /// Make a call whose inputs are there: `rooms` are the outputs asked
    /// for, each with its length.
    fn made(&mut self, c: &'static Call, mut args: Vec<u64>, rooms: Vec<(usize, usize)>) -> Option<Answer> {
        let mut run = |fill: u8| {
            let mut all: Vec<Data> = rooms.iter().map(|&(_, n)| Data::zeros(n, SPARE)).collect();
            for (d, &(i, _)) in all.iter_mut().zip(&rooms) {
                d.bytes_mut().fill(fill);
                args[i] = d.address_mut();
            }
            // SAFETY: a context is current (`call`, `call_by_hand`); every
            // pointer is null or to as much as OpenGL ES reads or writes
            // there, and more.
            (unsafe { self.gl(c.ordinal, &args) }, all)
        };
        let (mut v, mut all) = run(0);
        let mut lens: Vec<usize> = all.iter().map(|d| d.len).collect();
        if sizes::is_asked_twice(c) && !rooms.is_empty() {
            let again = run(0xFF);
            for ((n, a), b) in lens.iter_mut().zip(&all).zip(&again.1) { *n = written(a.bytes(), b.bytes()); }
            (v, all) = again;
        }
        // (None of them is offered: `own_state` says so.)
        if answers_in(c.ordinal).is_some() && matches!(args[0] as u32, PROGRAM_BINARY_FORMATS | SHADER_BINARY_FORMATS) { lens.fill(0); }
        if c.ordinal == o::glGetDebugMessageLog { self.count_log(&rooms, v, &all, &mut lens); }
        if let Some(d) = all.first_mut() { self.own_state(c.ordinal, args[0] as u32, d); }
        let parts: Vec<&[u8]> = all.iter().zip(&lens).map(|(d, &n)| &d.bytes()[..n]).collect();
        Some((if c.ret == Ret::Nothing { 0 } else { v }, outputs(&parts)))
    }

    /// `glGetDebugMessageLog`, whose messages are gone once told: as many of
    /// each output as it says, and of the text all there is room for up to
    /// the last one's end.
    fn count_log(&self, rooms: &[(usize, usize)], n: u64, all: &[Data], lens: &mut [usize]) {
        const TEXT: usize = 7;
        for ((&(i, room), len), d) in rooms.iter().zip(lens).zip(all) {
            *len = if i == TEXT { d.bytes().iter().rposition(|&b| b != 0).map_or(0, |at| at + 2).max(n as usize) } else { n as usize * 4 }.min(room);
        }
    }

    /// Put what is ours into `d`, the answer of a query for `name`.
    fn own_state(&self, ordinal: u32, name: u32, d: &mut Data) {
        let n = match name {
            NUM_EXTENSIONS => self.extensions().len(),
            NUM_PROGRAM_BINARY_FORMATS | NUM_SHADER_BINARY_FORMATS => 0,
            _ => return,
        };
        match ordinal {
            o::glGetIntegerv | o::glGetInteger64v => d.bytes_mut()[..4].copy_from_slice(&(n as u32).to_le_bytes()),
            o::glGetFloatv => d.bytes_mut()[..4].copy_from_slice(&(n as f32).to_le_bytes()),
            _ => {}
        }
    }

    /// The calls no table tells all about; `None`: it is none of them.
    #[allow(clippy::too_many_lines)]
    fn call_by_hand(&mut self, c: &'static Call, r: &mut Reader) -> Option<Option<Answer>> {
        let is_ready = self.current.is_some() && self.es().is_some();
        // What is read of the message, or it is none.
        macro_rules! take { ($e:expr) => { match $e { Some(v) => v, None => return Some(None) } }; }
        macro_rules! begin { () => { if !r.is_done() { return Some(None); } if !is_ready { return Some(value(0)); } }; }
        Some(match c.ordinal {
            o::glGetError => {
                begin!();
                let kept = self.context_mut().map_or(0, |c| std::mem::take(&mut c.error));
                // SAFETY: a call without arguments.
                value(if kept != 0 { kept.into() } else { unsafe { self.gl(c.ordinal, &[]) } })
            }
            o::glGetString => {
                let name = take!(r.word());
                begin!();
                let text = if name == EXTENSIONS { Some(self.extensions().join(" ")) } else { self.string(name) };
                Some((text.is_some().into(), text.unwrap_or_default().into_bytes()))
            }
            o::glGetStringi => {
                let [name, i] = take!(r.words());
                begin!();
                let text = self.extensions().get(i as usize).filter(|_| name == EXTENSIONS).cloned();
                if text.is_none() { self.fail(if name == EXTENSIONS { INVALID_VALUE } else { INVALID_ENUM }); }
                Some((text.is_some().into(), text.unwrap_or_default().into_bytes()))
            }
            // Only what `store` knows: a driver has more, by extensions no
            // program is told of, and a picture would lie elsewhere.
            o::glPixelStorei => {
                let [name, v] = take!(r.words());
                begin!();
                let is_3 = self.context().is_some_and(|c| c.version >= VERSION_3);
                let is_known = [UNPACK, pixels::PACK].iter().any(|names| names.iter().enumerate().any(|(i, &n)| n == name && n != 0 && (is_3 || i == pixels::ALIGNMENT)));
                // SAFETY: values.
                if is_known { unsafe { self.gl(c.ordinal, &[name.into(), v.into()]) }; } else { self.fail(INVALID_ENUM); }
                value(0)
            }
            // What a driver compiled it reads again nearly unchecked, and a
            // program could have made it up: there are no formats.
            o::glProgramBinary | o::glShaderBinary | o::glGetProgramBinary => {
                if !is_ready { return Some(value(0)); }
                self.fail(if c.ordinal == o::glGetProgramBinary { INVALID_OPERATION } else { INVALID_ENUM });
                value(0)
            }
            o::glVertexAttribPointer | o::glVertexAttribIPointer => {
                let mut args = vec![0; c.params.len() - 1];
                for (a, p) in args.iter_mut().zip(c.params) { if let Param::Value(ty) = p { *a = take!(r.value(*ty)); } }
                let pointer = take!(r.long());
                begin!();
                self.note(c.ordinal);
                // An offset, or nothing: an array of the program's memory
                // comes with each draw.
                let is_offset = self.integer(ARRAY_BUFFER_BINDING) != 0;
                if !is_offset && pointer != 0 && self.binding_3(VERTEX_ARRAY_BINDING) != 0 {
                    self.fail(INVALID_OPERATION);
                    return Some(value(0));
                }
                args.push(if is_offset { pointer } else { 0 });
                // SAFETY: the driver only keeps the offset, and no draw is
                // made with an array that has none (`loose`).
                unsafe { self.gl(c.ordinal, &args) };
                value(0)
            }
            o::glGetVertexAttribPointerv => {
                let [i, name] = take!(r.words());
                begin!();
                self.made(c, vec![i.into(), name.into(), 0], vec![(2, 8)])
            }
            o::glDrawArraysIndirect | o::glDrawElementsIndirect => {
                let mut args = vec![0; c.params.len() - 1];
                for a in &mut args { *a = take!(r.word()).into(); }
                args.push(take!(r.long()));
                begin!();
                let has_indices = c.ordinal == o::glDrawArraysIndirect || self.integer(ELEMENT_ARRAY_BUFFER_BINDING) != 0;
                self.indirect(c, &args, DRAW_INDIRECT_BUFFER_BINDING, has_indices && self.binding_3(VERTEX_ARRAY_BINDING) != 0)
            }
            o::glDispatchComputeIndirect => {
                let at = take!(r.long());
                begin!();
                self.indirect(c, &[at], DISPATCH_INDIRECT_BUFFER_BINDING, true)
            }
            o::glTexImage2D | o::glTexSubImage2D | o::glTexImage3D | o::glTexSubImage3D | o::glCompressedTexImage2D | o::glCompressedTexSubImage2D
            | o::glCompressedTexImage3D | o::glCompressedTexSubImage3D => {
                let mut args = vec![0; c.params.len()];
                for (a, p) in args.iter_mut().zip(c.params) { if let Param::Value(ty) = p { *a = take!(r.value(*ty)); } }
                let source = take!(Source::read(r));
                begin!();
                let last = args.len() - 1;
                let Some(address) = self.picture_address(c, &args, &source) else {
                    self.fail(INVALID_OPERATION);
                    return Some(value(0));
                };
                args[last] = address;
                // SAFETY: a context is current, and the picture lies there
                // as the driver's state says, or at an offset of a buffer.
                unsafe { self.gl(c.ordinal, &args) };
                value(0)
            }
            o::glReadPixels | o::glReadnPixels => {
                let mut args = vec![0; c.params.len()];
                for (a, p) in args.iter_mut().zip(c.params) { if let Param::Value(ty) = p { *a = take!(r.value(*ty)); } }
                let source = take!(Source::read(r));
                begin!();
                self.read_pixels(c, args, &source)
            }
            o::glShaderSource | o::glCreateShaderProgramv => {
                let first = take!(r.word());
                let text = take!(take!(r.data(SPARE)));
                begin!();
                let (text_at, len) = ([text.address()], [text.len as i32]);
                let [text_at, len] = [text_at.as_ptr().expose_provenance(), len.as_ptr().expose_provenance()].map(|p| p as u64);
                let args = [first.into(), 1, text_at, len];
                // SAFETY: a context is current; one string of this length,
                // with a zero after it.
                value(unsafe { self.gl(c.ordinal, if c.ordinal == o::glShaderSource { &args } else { &args[..3] }) })
            }
            o::glTransformFeedbackVaryings | o::glGetUniformIndices => {
                let [program, n] = [take!(r.word()), take!(r.word())];
                let is_query = c.ordinal == o::glGetUniformIndices;
                let mode = if is_query { 0 } else { take!(r.word()) };
                let all = take!(take!(r.data(SPARE)));
                let at = take!(names(&all, n as usize));
                begin!();
                let at = at.as_ptr().expose_provenance() as u64;
                if is_query { return Some(self.made(c, vec![program.into(), n.into(), at, 0], vec![(3, n as usize * 4)])); }
                // SAFETY: a context is current; as many strings as is said.
                unsafe { self.gl(c.ordinal, &[program.into(), n.into(), at, mode.into()]) };
                value(0)
            }
            o::glMapBufferRange => {
                let (target, at, n, access, wants) = (take!(r.word()), take!(r.long()), take!(r.long()), take!(r.word()), take!(r.word()));
                begin!();
                self.map(target, at, n, access, wants != 0)
            }
            o::glUnmapBuffer | o::glFlushMappedBufferRange => {
                let is_flush = c.ordinal == o::glFlushMappedBufferRange;
                let target = take!(r.word());
                let at = if is_flush { take!(r.long()) } else { 0 };
                let data = take!(r.data(0));
                begin!();
                if let Some(d) = &data && !self.put(target, at, d) { self.fail(INVALID_OPERATION); }
                // SAFETY: values.
                value(unsafe {
                    if is_flush { self.gl(c.ordinal, &[target.into(), at, data.map_or(0, |d| d.len as u64)]) } else { self.gl(c.ordinal, &[target.into()]) }
                })
            }
            o::glFenceSync => {
                let [condition, flags] = take!(r.words());
                begin!();
                if self.syncs.len() >= MAX_SYNCS { return Some(value(0)); }
                // SAFETY: values.
                let raw = unsafe { self.gl(c.ordinal, &[condition.into(), flags.into()]) };
                if raw == 0 { return Some(value(0)); }
                self.last_sync += 1;
                let family = self.context().map_or(0, |c| c.family);
                self.syncs.insert(self.last_sync, (family, raw));
                value(self.last_sync)
            }
            o::glIsSync | o::glDeleteSync | o::glClientWaitSync | o::glWaitSync | o::glGetSynciv | o::glObjectPtrLabel | o::glGetObjectPtrLabel => return Some(self.sync(c, r, is_ready)),
            _ => return None,
        })
    }

    /// A call with one of `glFenceSync`'s, which it names by its number.
    fn sync(&mut self, c: &'static Call, r: &mut Reader, is_ready: bool) -> Option<Answer> {
        let id = r.long()?;
        let mut args = vec![0u64; c.params.len()];
        for (a, p) in args.iter_mut().zip(c.params) { if let Param::Value(ty) = p { *a = r.value(*ty)?; } }
        let mut label = None;
        let mut rooms = Vec::new();
        for (i, p) in c.params.iter().enumerate() {
            match p {
                Param::In(..) => label = r.data(SPARE)?.map(|d| (i, d)),
                Param::Out(..) if r.word()? != 0 => rooms.push((i, sizes::bytes(c, i, &args)?)),
                _ => {}
            }
        }
        if let Some((i, d)) = &label {
            if !sizes::is_text(c, *i, &args) && d.len != sizes::bytes(c, *i, &args)? { return None; }
            args[*i] = d.address();
        }
        if !r.is_done() { return None; }
        if !is_ready { return value(0); }
        let family = self.context()?.family;
        let raw = self.syncs.get(&id).filter(|s| s.0 == family).map(|s| s.1);
        let Some(raw) = raw else {
            if c.ordinal != o::glIsSync && !(c.ordinal == o::glDeleteSync && id == 0) { self.fail(INVALID_VALUE); }
            const WAIT_FAILED: u64 = 0x911D;
            return value(if c.ordinal == o::glClientWaitSync { WAIT_FAILED } else { 0 });
        };
        args[0] = raw;
        if c.ordinal == o::glClientWaitSync { args[2] = args[2].min(LONGEST_WAIT_NS); }
        if c.ordinal == o::glDeleteSync { self.syncs.remove(&id); }
        self.made(c, args, rooms)
    }

    /// A call that takes its arguments from the buffer bound at `binding`.
    fn indirect(&mut self, c: &Call, args: &[u64], binding: u32, is_whole: bool) -> Option<Answer> {
        if self.binding_3(binding) == 0 || !is_whole {
            self.fail(INVALID_OPERATION);
        } else {
            let loose = self.loose(&[]);
            // SAFETY: a context is current; the last argument is an offset
            // of the bound buffer, and every array that is on is in one.
            self.without(&loose, || unsafe { self.gl(c.ordinal, args); });
        }
        value(0)
    }

    /// Where the driver finds the picture of a texture's call; `None` when
    /// it is not as long as it must be, or not where it is said to be.
    fn picture_address(&self, c: &Call, args: &[u64], source: &Source) -> Option<u64> {
        let is_bound = self.binding_3(PIXEL_UNPACK_BUFFER_BINDING) != 0;
        match source {
            Source::Buffer(at) => is_bound.then_some(*at),
            Source::Null => (!is_bound && matches!(c.ordinal, o::glTexImage2D | o::glTexImage3D)).then_some(0),
            Source::Here(_) if is_bound => None,
            Source::Here(d) => match pixels::picture(c.ordinal, args) {
                Some((p, _)) => {
                    let place = p.place(&self.store(UNPACK))?;
                    (d.len == place.bytes()).then(|| d.address().wrapping_sub(place.start as u64))
                }
                // GL's own `imageSize`, before the pointer.
                None => (d.len as u64 == args[args.len() - 2] as u32 as u64).then(|| d.address()),
            },
        }
    }

    /// How the driver has pictures lie.
    fn store(&self, names: [u32; 6]) -> Store {
        let is_3 = self.context().is_some_and(|c| c.version >= VERSION_3);
        Store::of(std::array::from_fn(|i| if names[i] != 0 && (is_3 || i == pixels::ALIGNMENT) { self.integer(names[i]) } else { 0 }))
    }

    /// `glReadPixels` and `glReadnPixels`, into the bound buffer or to the
    /// program: from the picture's first pel to its last.
    fn read_pixels(&mut self, c: &'static Call, mut args: Vec<u64>, source: &Source) -> Option<Answer> {
        let last = args.len() - 1;
        let is_bound = self.binding_3(PIXEL_PACK_BUFFER_BINDING) != 0;
        if let Source::Buffer(at) = source && is_bound {
            args[last] = *at;
            // SAFETY: a context is current; an offset of the bound buffer.
            unsafe { self.gl(c.ordinal, &args) };
            return value(0);
        }
        let place = pixels::picture(c.ordinal, &args).and_then(|(p, _)| p.place(&self.store(pixels::PACK)));
        let (Some(place), Source::Null, false) = (place, source, is_bound) else {
            self.fail(INVALID_OPERATION);
            return value(0);
        };
        // Whether this call fails is told by its own error.
        let before = self.take_error();
        self.fail(before);
        let mut room = Data::zeros(place.bytes(), SPARE);
        args[last] = room.address_mut().wrapping_sub(place.start as u64);
        // SAFETY: a context is current; the driver writes the picture's rows
        // where its state says, all of them in the room.
        unsafe { self.gl(c.ordinal, &args) };
        let error = self.take_error();
        self.fail(error);
        if error != 0 { value(0) } else { Some((1, room.bytes().to_vec())) }
    }

    /// The driver's first error, if there is one; it has none then.
    fn take_error(&self) -> u32 {
        // (A driver may keep one for each of its parts, and one whose
        // context is lost tells so for ever.)
        const MOST: usize = 8;
        let mut first = 0;
        if self.current.is_none() { return first; }
        for _ in 0..MOST {
            // SAFETY: a call without arguments.
            let e = unsafe { self.gl(o::glGetError, &[]) } as u32;
            if e == 0 { break; }
            if first == 0 { first = e; }
        }
        first
    }

    /// `glMapBufferRange`: whether it was, and what is there if that is
    /// wanted. The driver has it mapped until it is unmapped.
    fn map(&mut self, target: u32, at: u64, n: u64, access: u32, wants: bool) -> Option<Answer> {
        if usize::try_from(n).is_ok_and(|n| n > MAX_DATA) && (n as i64) > 0 {
            const OUT_OF_MEMORY: u32 = 0x0505;
            self.fail(OUT_OF_MEMORY);
            return value(0);
        }
        // SAFETY: values.
        let p = unsafe { self.gl(o::glMapBufferRange, &[target.into(), at, n, access.into()]) };
        if p == 0 { return value(0); }
        if !wants || access & MAP_READ_BIT == 0 { return value(1); }
        // SAFETY: the driver mapped so many bytes there for reading.
        let there = unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(p as usize), n as usize) };
        Some((1, there.to_vec()))
    }

    /// Write into the mapped buffer of `target`, from `at` of what is mapped
    /// on; false where that is not mapped for writing.
    fn put(&self, target: u32, at: u64, data: &Data) -> bool {
        let of = |name: u32| self.asked(o::glGetBufferParameteri64v, &[target.into(), name.into()]);
        if of(BUFFER_MAPPED) == 0 || of(BUFFER_ACCESS_FLAGS) as u32 & MAP_WRITE_BIT == 0 { return false; }
        if at.checked_add(data.len as u64).is_none_or(|end| end > of(BUFFER_MAP_LENGTH)) { return false; }
        let p = self.asked(o::glGetBufferPointerv, &[target.into(), BUFFER_MAP_POINTER.into()]);
        if p == 0 { return false; }
        // SAFETY: the driver has that many bytes mapped there for writing,
        // and nobody else on this thread has them.
        unsafe { std::ptr::copy_nonoverlapping(data.bytes().as_ptr(), std::ptr::with_exposed_provenance_mut::<u8>(p as usize + at as usize), data.len) };
        true
    }

    /// The driver's string.
    fn string(&self, name: u32) -> Option<String> {
        // SAFETY: a context is current; the result is null or a string of
        // the driver's.
        unsafe { egl::text(std::ptr::with_exposed_provenance(self.gl(o::glGetString, &[name.into()]) as usize)) }
    }

    /// The extensions a program sees.
    fn extensions(&self) -> Vec<String> {
        let host = self.string(EXTENSIONS).unwrap_or_default();
        KNOWN_EXTENSIONS.iter().filter(|k| host.split(' ').any(|e| e == **k)).map(|k| k.to_string()).collect()
    }
}

/// Why the host's EGL refused, never that it did not.
fn failure(e: &Es) -> u32 { match e.host.error() { EGL_SUCCESS => BAD_ALLOC, error => error } }

/// Whether a surface may have this size.
fn is_size((w, h): (u32, u32)) -> bool { (1..=MAX_PIXMAP_DIM).contains(&w) && (1..=MAX_PIXMAP_DIM).contains(&h) }

/// The type `glGet`'s calls answer in.
pub fn answers_in(ordinal: u32) -> Option<Ty> {
    match ordinal {
        o::glGetBooleanv => Some(Ty::U8),
        o::glGetIntegerv => Some(Ty::I32),
        o::glGetInteger64v => Some(Ty::I64),
        o::glGetFloatv => Some(Ty::F32),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::gl::wire::Message;
    use super::super::super::gl::BASE;
    use super::super::{message, words, FIRST};

    #[test]
    fn what_the_driver_wrote_is_told_from_what_was_there() {
        assert_eq!(written(&[1, 0, 0, 0, 0, 0], &[1, 0, 0, 0, 0xFF, 0xFF]), 4, "zeros are written too");
        assert_eq!(written(&[0; 4], &[0xFF; 4]), 0);
        assert_eq!(written(&[0xFF, 7], &[0xFF, 9]), 2, "a clock went on");
    }

    #[test]
    fn as_many_names_as_are_told() {
        let mut d = Data::zeros(6, 0);
        d.bytes_mut().copy_from_slice(b"ab\0c\0\0");
        let at = names(&d, 3).unwrap();
        assert_eq!([at[1] - at[0], at[2] - at[0]], [3, 5]);
        assert!(names(&d, 2).is_none() && names(&Data::zeros(0, 0), 1).is_none());
        d.bytes_mut()[5] = b'x';
        assert!(names(&d, 3).is_none(), "one without an end");
    }

    /// What is no message ends the link; a call without a context does
    /// nothing. None of it needs a driver.
    #[test]
    fn a_broken_message_ends_the_link() {
        let mut s = Server::default();
        let mut run = |m: Message| m.parts().map(|(n, bytes)| s.run(n - BASE - FIRST, &bytes, &[])).last().unwrap();
        assert!(run(words(o::glEnable, &[0x0B71])).is_some() && run(words(o::glEnable, &[])).is_none() && run(words(o::glEnable, &[1, 2])).is_none());
        assert!(run(words(999, &[])).is_none() && run(words(own::CURRENT, &[7, 0, 0])).is_none());
        assert!(run(words(own::CURRENT, &[0, 3, 0])).is_none(), "a surface of nobody's");
        assert!(run(words(own::CONTEXT, &[1, 0, 9, 2, 0])).is_none() && run(words(own::SURFACE, &[1, 0, 0, 5, 1, 0])).is_none());
        assert!(run(words(own::SWAP, &[1, 5, 5, 1])).is_none() && run(words(own::WAIT_SYNC, &[1, 0, 0, 0])).is_none());
        // Calls the program's side answers, for they tell addresses.
        for c in [o::glGetBufferPointerv, o::glGetPointerv, o::glDebugMessageCallback] { assert!(run(words(c, &[1, 2, 3, 4])).is_none()); }
        let data = |ordinal, first: &[u32], n: usize| {
            let mut m = words(ordinal, first);
            m.data(Some(&vec![0; n]));
            m
        };
        assert!(run(data(o::glUniform4fv, &[0, 2], 32)).is_some() && run(data(o::glUniform4fv, &[0, 2], 31)).is_none());
        assert!(run(data(o::glShaderSource, &[5], 9)).is_some() && run(data(o::glTransformFeedbackVaryings, &[5, 2, 0], 1)).is_none());
        let mut m = message(o::glGetIntegerv);
        for w in [0x0BA2, 1] { m.word(w); }
        assert!(run(m).is_some());
        assert!(run(words(o::glGetIntegerv, &[0x0BA2])).is_none(), "an output nobody spoke of");
    }

    /// What a client that means harm tries on a driver: no array of a draw
    /// is known to it afterwards, no state but the server's own is set, and
    /// a context's number used again brings no fence of another's back.
    /// Without a driver there is nothing to try.
    #[test]
    fn a_driver_is_left_no_address() {
        const FLOAT: u32 = 0x1406;
        let mut s = Server::default();
        let run = |s: &mut Server, m: Message| m.parts().map(|(n, bytes)| s.run(n - BASE - FIRST, &bytes, &[])).last().unwrap().unwrap().0;
        if run(&mut s, words(own::OPEN, &[])) == 0 { return eprintln!("skipping: no OpenGL ES here"); }
        let made = |s: &mut Server, m: Message| assert_eq!(run(s, m), u64::from(EGL_SUCCESS));
        made(&mut s, words(own::CONTEXT, &[1, 0, 0, 3, 0]));
        made(&mut s, words(own::CONTEXT, &[2, 0, 1, 3, 0]));
        made(&mut s, words(own::SURFACE, &[1, 0, 16, 16, 0, 0]));
        made(&mut s, words(own::CURRENT, &[1, 1, 1]));

        // Attribute 0 is in a buffer, and known to be.
        run(&mut s, words(o::glBindBuffer, &[ARRAY_BUFFER, 7]));
        let mut m = words(o::glVertexAttribPointer, &[0, 2, FLOAT, 0, 0]);
        m.long(0);
        run(&mut s, m);
        run(&mut s, words(o::glEnableVertexAttribArray, &[0]));
        let head = draw::Head { mode: 4, first: 0, count: 3, instances: None, base: None, ty: 0 };
        run(&mut s, Draw::message(&head, Indices::None, &[]));
        assert!(s.context().unwrap().has_buffers && s.loose(&[]).is_empty());
        // Then a draw brings it, with a stride no driver of version 3.1 on
        // takes, and too short for the next.
        let layout = draw::Layout { size: 2, ty: FLOAT, stride: 1 << 20, ..draw::Layout::default() };
        run(&mut s, Draw::message(&head, Indices::None, &[(0, layout, 0, vec![0; 24])]));
        let address = |s: &Server| s.asked(o::glGetVertexAttribPointerv, &[0, VERTEX_ATTRIB_ARRAY_POINTER.into()]);
        assert_eq!((address(&s), s.context().unwrap().has_buffers, s.loose(&[])), (0, false, vec![0]));
        s.take_error();
        run(&mut s, Draw::message(&head, Indices::None, &[(0, layout, 0, vec![0; 16])]));
        assert_eq!((address(&s), run(&mut s, words(o::glGetError, &[]))), (0, INVALID_OPERATION.into()));
        // Another still on is off for a draw only.
        run(&mut s, Draw::message(&head, Indices::None, &[]));
        assert_eq!(s.attribute(0, VERTEX_ATTRIB_ARRAY_ENABLED), 1);

        s.take_error();
        run(&mut s, words(o::glPixelStorei, &[0x93A4, 1]));
        assert_eq!(run(&mut s, words(o::glGetError, &[])), u64::from(INVALID_ENUM));
        run(&mut s, words(o::glPixelStorei, &[0x0CF5, 1]));
        assert_eq!(run(&mut s, words(o::glGetError, &[])), 0);

        made(&mut s, words(own::CURRENT, &[2, 1, 1]));
        assert_eq!(run(&mut s, words(o::glFenceSync, &[0x9117, 0])), 1);
        run(&mut s, words(own::END_CONTEXT, &[1]));
        made(&mut s, words(own::CONTEXT, &[1, 0, 0, 3, 0]));
        assert_ne!(s.contexts[&1].family, s.contexts[&2].family);
        run(&mut s, words(own::END_CONTEXT, &[2]));
        assert!(s.syncs.is_empty());
    }

    #[test]
    fn a_pel_of_opengls_is_one_of_ours() {
        let p = u32::from_le_bytes([0x11, 0x22, 0x33, 0x44]);
        assert_eq!(p.swap_bytes().rotate_right(8), 0x4411_2233);
    }
}
