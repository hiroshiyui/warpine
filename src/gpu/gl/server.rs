// SPDX-License-Identifier: GPL-3.0-or-later

//! OpenGL in a program's graphics process: its contexts, and the calls on
//! the host's driver.
//!
//! **A window's buffers** are renderbuffers of its size here: a front one,
//! a back one if the context has two, and one for depth and stencil. The
//! program draws into a framebuffer object of them, which it cannot tell
//! from a window's own framebuffer: it has no call for framebuffer objects,
//! and the names of its buffers are translated ([`buffer_of`]).
//!
//! **A second context** of ours shares each family of contexts' objects
//! ([`Family`]). It makes the buffers and brings their pictures, so that no
//! state of the program's changes that, nor the other way round.
//!
//! The program is not trusted: a message that is none ends the link
//! (`None`). What OpenGL itself refuses is the driver's to refuse, as for
//! any program.

use std::collections::HashMap;
use std::rc::Rc;

use super::accum::{self, Accum};
use super::copy::State;
use super::egl::{self, Context as HostContext, Egl};
use super::sizes::{self, MAX_DATA};
use super::tables::o;
use super::wire::{self, Data, Draw, Kind, Reader, ANSWER, SPARE};
use super::{call, own, Call, Param, Ret, Ty};
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};
use crate::gpu::gles;
use crate::gpu::vulkan::Done;

/// The most contexts a program has, and the pels of all its windows' buffers.
const MAX_CONTEXTS: usize = 256;
const MAX_PELS: u64 = 1 << 28;
/// The pels of its accumulation buffers, 8 bytes each (Warpine's own bound).
const MAX_ACCUM_PELS: u64 = 1 << 26;
/// Room for what `glGet` answers of a name that is not known.
const GET_ROOM: usize = 4096;

const FRAMEBUFFER: u32 = 0x8D40;
const READ_FRAMEBUFFER: u32 = 0x8CA8;
const DRAW_FRAMEBUFFER: u32 = 0x8CA9;
const RENDERBUFFER: u32 = 0x8D41;
const FRONT: u32 = 0x8CE0;
const BACK: u32 = FRONT + 1;
const DEPTH_STENCIL_ATTACHMENT: u32 = 0x821A;
const RGBA8: u32 = 0x8058;
const DEPTH24_STENCIL8: u32 = 0x88F0;
const COLOR_BUFFER_BIT: u32 = 0x4000;
const ALL_BUFFERS: u64 = 0x4000 | 0x0100 | 0x0400;
const NEAREST: u32 = 0x2600;
const BGRA: u64 = 0x80E1;
const UNSIGNED_INT_8_8_8_8_REV: u64 = 0x8367;
const DRAW_BUFFER: u32 = 0x0C01;
const READ_BUFFER: u32 = 0x0C02;
const DOUBLEBUFFER: u32 = 0x0C32;
/// `GL_DRAW_BUFFER0`, and the second one's.
const DRAW_BUFFER0: u32 = 0x8825;
const UNPACK_ALIGNMENT: u64 = 0x0CF5;
const PACK_ALIGNMENT: u64 = 0x0D05;
const VERSION: u32 = 0x1F02;
const EXTENSIONS: u32 = 0x1F03;
const FEEDBACK: u32 = 0x1C01;
const SELECT: u32 = 0x1C02;
const RENDER_MODE: u32 = 0x0C40;
const LIST_INDEX: u32 = 0x0B33;
/// (Never 0, where a query is answered at all.)
const MAX_TEXTURE_SIZE: u32 = 0x0D33;
const RENDER: i32 = 0x1C00;
const SCISSOR_TEST: u64 = 0x0C11;
const SCISSOR_BOX: u32 = 0x0C10;
const COLOR_WRITEMASK: u32 = 0x0C23;
const ACCUM_BUFFER_BIT: u32 = 0x0200;
const ACCUM_CLEAR_VALUE: u32 = 0x0B80;
/// `GL_ACCUM_RED_BITS` to `GL_ACCUM_ALPHA_BITS`.
const ACCUM_BITS: std::ops::RangeInclusive<u32> = 0x0D58..=0x0D5B;
const RGBA: u64 = 0x1908;
const UNSIGNED_BYTE: u64 = 0x1401;
/// The groups of `glPushAttrib` that choose buffers.
const PIXEL_MODE_BIT: u32 = 0x20;
const DRAWING_BIT: u32 = 0x4000;
const INVALID_VALUE: u32 = 0x0501;
const INVALID_OPERATION: u32 = 0x0502;
const INVALID_ENUM: u32 = 0x0500;
const OUT_OF_MEMORY: u32 = 0x0505;
const FEEDBACK_BUFFER_POINTER: u64 = 0x0DF0;
const SELECTION_BUFFER_POINTER: u64 = 0x0DF3;

/// OpenGL's version, as `glGetString` begins; what is offered.
const OFFERED: &str = "1.1.0 Warpine";
/// Extensions that add no call: those of the host's in this list are the
/// program's.
const KNOWN_EXTENSIONS: &[&str] = &[
    "GL_ARB_depth_texture", "GL_ARB_shadow", "GL_ARB_texture_border_clamp", "GL_ARB_texture_cube_map", "GL_ARB_texture_env_add",
    "GL_ARB_texture_env_combine", "GL_ARB_texture_env_crossbar", "GL_ARB_texture_env_dot3", "GL_ARB_texture_mirrored_repeat",
    "GL_ARB_texture_non_power_of_two", "GL_EXT_abgr", "GL_EXT_bgra", "GL_EXT_rescale_normal", "GL_EXT_separate_specular_color",
    "GL_EXT_texture_env_add", "GL_EXT_texture_env_combine", "GL_EXT_texture_filter_anisotropic", "GL_EXT_texture_lod_bias",
    "GL_NV_texgen_reflection", "GL_SGIS_generate_mipmap", "GL_SGIS_texture_edge_clamp",
];

/// The buffers of a window, for one context.
struct Frame {
    framebuffer: u32,
    /// Front, back, and depth with stencil.
    buffers: [u32; 3],
    picture: SharedPixmap,
    /// Made when something is first put into it.
    accum: Option<Accum>,
}

impl Frame {
    fn size(&self) -> (u32, u32) { (self.picture.width(), self.picture.height()) }
}

/// Contexts that share their objects, and ours among them.
struct Family {
    context: HostContext,
    /// What the pictures are read and copied through.
    framebuffers: [u32; 2],
}

struct Context {
    host: HostContext,
    family: Rc<Family>,
    is_double: bool,
    frames: HashMap<u32, Frame>,
    window: Option<u32>,
    /// Whether it was current before: its viewport is the window's then.
    is_old: bool,
    /// The buffers to draw into and read, copied before it had a window.
    chosen: Option<[u32; 3]>,
    /// Where the driver puts what it feeds back and what was hit. The one
    /// before is kept until the driver has the new one.
    feedback: Data,
    selection: Data,
    /// An error of a call that has been told apart from those before it,
    /// until the program asks.
    error: u32,
}

/// A program's OpenGL.
#[derive(Default)]
pub struct Server {
    /// The host's, once asked for; `Some(None)`: it has none.
    egl: Option<Option<Egl>>,
    contexts: HashMap<u32, Context>,
    current: Option<u32>,
    /// Data of the next call's that came before it.
    pending: Vec<u8>,
    /// The last call's outputs, when they are longer than an answer.
    outputs: Vec<u8>,
    /// OpenGL ES, and whether the last call was one of its: then its context
    /// is the host's current one.
    es: super::super::gles::server::Server,
    is_es: bool,
    /// A picture whose memory goes with the next answer.
    pub passing: Option<std::os::fd::OwnedFd>,
}

/// The attachment that is the program's buffer `name`, one or two of them,
/// for a context with two buffers or one; `None`: the driver refuses it.
fn buffers_of(name: u32, is_double: bool) -> Option<&'static [u32]> {
    Some(match name {
        0 => &[0],
        // GL_FRONT_LEFT, GL_FRONT
        0x0400 | 0x0404 => &[FRONT],
        // GL_BACK_LEFT, GL_BACK
        0x0402 | 0x0405 if is_double => &[BACK],
        // GL_LEFT, GL_FRONT_AND_BACK
        0x0406 | 0x0408 => if is_double { &[FRONT, BACK] } else { &[FRONT] },
        _ => return None,
    })
}

/// The program's name of the buffers drawn into, of the driver's two.
fn name_of(first: u32, second: u32) -> u32 {
    match (first, second) {
        (0, 0) => 0,
        (FRONT, 0) => 0x0404,
        (BACK, 0) => 0x0405,
        _ => 0x0408,
    }
}

/// How many words of a selection buffer `hits` records take.
fn selected(hits: i32, words: &[u32]) -> usize {
    let mut n = 0;
    for _ in 0..hits.max(0) {
        let Some(&names) = words.get(n) else { break };
        n = n.saturating_add(3 + names as usize);
    }
    if hits < 0 { words.len() } else { n.min(words.len()) }
}

/// The buffers a new context draws into, two at most, and reads.
fn first_buffers(is_double: bool) -> [u32; 3] { let one = if is_double { BACK } else { FRONT }; [one, 0, one] }

impl Server {
    /// Make the message `ordinal` (less [`super::BASE`]) says.
    pub fn run(&mut self, ordinal: u32, bytes: &[u8]) -> Option<Done> {
        if ordinal == own::UPLOAD { return wire::upload(&mut self.pending, bytes).map(|()| Done::default()); }
        let pending = std::mem::take(&mut self.pending);
        if let Some(ordinal) = ordinal.checked_sub(gles::FIRST) {
            if !std::mem::replace(&mut self.is_es, true) { self.es.restore(); }
            let (value, outputs) = self.es.run(ordinal, bytes, &pending)?;
            self.passing = self.es.passing.take();
            return Some(self.answer(value, outputs));
        }
        if ordinal != own::FETCH && std::mem::take(&mut self.is_es) { self.restore(); }
        let mut r = Reader::new(bytes, &pending);
        let value = match ordinal {
            own::CREATE => { let [id, share, double] = r.words()?; u64::from(self.create(id, share, double != 0)?) }
            own::DESTROY => { let [id] = r.words()?; self.destroy(id); 0 }
            own::CURRENT => { let [id, window, w, h] = r.words()?; u64::from(self.make_current(id, window, w, h)?) }
            own::FORGET => { let [window] = r.words()?; self.forget(window); 0 }
            own::PRESENT => { let [id, window, front] = r.words()?; u64::from(self.present(id, window, front != 0)) }
            own::PUT => {
                let ([id, window, w, h], pels) = wire::picture(&mut r)?;
                self.put(id, window, (w, h), &pels);
                0
            }
            own::COPY => { let [from, to, mask] = r.words()?; u64::from(self.copy_state(from, to, mask)) }
            own::FETCH => {
                let [from] = r.words()?;
                let rest = self.outputs.get(from as usize..)?;
                return Some(Done { value: 0, outputs: rest[..rest.len().min(ANSWER)].to_vec() });
            }
            own::DRAW => { let draw = Draw::read(&mut r)?; self.draw(&draw); 0 }
            _ => return self.call(call(ordinal)?.1, &mut r),
        };
        Some(Done { value, outputs: Vec::new() })
    }

    fn egl(&self) -> Option<&Egl> { self.egl.as_ref()?.as_ref() }

    /// A `gl` call whose arguments are values: 0 without a context.
    fn gl(&self, ordinal: u32, values: &[u64]) -> u64 {
        debug_assert!(call(ordinal).is_some_and(|(_, c)| c.params.iter().all(|p| matches!(p, Param::Value(_))) && c.params.len() == values.len()));
        // SAFETY: a context of this thread's is current (`current` is one,
        // or ours for a while), and no argument is a pointer.
        self.egl().map_or(0, |e| unsafe { e.call(ordinal, values) })
    }

    /// The integer `name` of the current context's state.
    fn integer(&self, name: u32) -> i32 {
        let mut room = Data::zeros(GET_ROOM, 0);
        // SAFETY: as in `gl`; the room is more than any value takes.
        if let Some(e) = self.egl() { unsafe { e.call(o::glGetIntegerv, &[u64::from(name), room.address_mut()]) }; }
        room.bytes().first_chunk().map_or(0, |b| i32::from_le_bytes(*b))
    }

    /// Make the current context the host's again, after ours.
    fn restore(&self) {
        let host = self.current.and_then(|c| self.contexts.get(&c)).map(|c| c.host);
        if let Some(e) = self.egl() { e.current(host); }
    }

    /// Have all that the current context was told done.
    fn finish(&self) { if self.current.is_some() { self.gl(o::glFinish, &[]); } }

    fn create(&mut self, id: u32, share: u32, is_double: bool) -> Option<bool> {
        if id == 0 || self.contexts.contains_key(&id) { return None; }
        let share = if share == 0 { None } else { Some(self.contexts.get(&share)?) };
        let family = share.map(|c| c.family.clone());
        if self.contexts.len() >= MAX_CONTEXTS { return Some(false); }
        // (Looking for it makes contexts current.)
        if self.egl.is_none() { self.egl = Some(egl::open()); }
        let made = self.egl().and_then(|e| {
            let family = match family {
                Some(f) => f,
                None => {
                    let context = e.context(None)?;
                    e.current(Some(context));
                    let mut framebuffers = [0; 2];
                    // SAFETY: the context is current; room for two.
                    unsafe { (e.more.gen_framebuffers)(2, framebuffers.as_mut_ptr()) };
                    Rc::new(Family { context, framebuffers })
                }
            };
            let Some(host) = e.context(Some(family.context)) else {
                e.current(None);
                if Rc::strong_count(&family) == 1 { e.end(family.context); }
                return None;
            };
            // Pictures are tightly packed from the context's first call on:
            // every length is reckoned so.
            e.current(Some(host));
            // SAFETY: the context is current, and the arguments are values.
            for alignment in [PACK_ALIGNMENT, UNPACK_ALIGNMENT] { unsafe { e.call(o::glPixelStorei, &[alignment, 1]) }; }
            Some(Context {
                host, family, is_double, frames: HashMap::new(), window: None, is_old: false, chosen: None,
                feedback: Data::default(), selection: Data::default(), error: 0,
            })
        });
        self.restore();
        let is_made = made.is_some();
        if let Some(c) = made { self.contexts.insert(id, c); }
        Some(is_made)
    }

    fn destroy(&mut self, id: u32) {
        if self.current == Some(id) { self.current = None; }
        let Some(c) = self.contexts.remove(&id) else { return };
        if let Some(e) = self.egl() {
            e.current(Some(c.family.context));
            for f in c.frames.values() {
                // SAFETY: our context is current, whose buffers these are.
                unsafe { (e.more.delete_renderbuffers)(3, f.buffers.as_ptr()) };
            }
            e.current(None);
            e.end(c.host);
            if Rc::strong_count(&c.family) == 1 { e.end(c.family.context); }
        }
        self.restore();
    }

    /// `window` is gone, and its buffers with it.
    fn forget(&mut self, window: u32) {
        let mut gone = Vec::new();
        for c in self.contexts.values_mut() {
            if c.window == Some(window) { c.window = None; }
            gone.extend(c.frames.remove(&window).map(|f| (c.host, f)));
        }
        if gone.is_empty() { return; }
        self.finish();
        if let Some(e) = self.egl() {
            for (host, f) in gone {
                e.current(Some(host));
                // SAFETY: the context is current whose framebuffer it is,
                // and which shares the buffers.
                unsafe {
                    (e.more.delete_framebuffers)(1, &f.framebuffer);
                    (e.more.delete_renderbuffers)(3, f.buffers.as_ptr());
                }
            }
        }
        self.restore();
    }

    /// The pels of every window's buffers.
    fn pels(&self) -> u64 { self.contexts.values().flat_map(|c| c.frames.values()).map(|f| u64::from(f.size().0) * u64::from(f.size().1)).sum() }

    /// `None`: no such context.
    fn make_current(&mut self, id: u32, window: u32, w: u32, h: u32) -> Option<bool> {
        self.finish();
        if id == 0 {
            self.current = None;
            self.restore();
            return Some(true);
        }
        let c = self.contexts.get(&id)?;
        let size = (w.clamp(1, MAX_PIXMAP_DIM), h.clamp(1, MAX_PIXMAP_DIM));
        // The buffers it draws into are named to its new window's too.
        let was = c.window.filter(|w| c.frames.contains_key(w));
        if self.current != Some(id) {
            self.current = Some(id);
            self.restore();
        }
        // What chooses the buffers would become part of an open list.
        if was != Some(window) && self.integer(LIST_INDEX) != 0 { return Some(self.leave()); }
        let chosen = was.map(|_| [DRAW_BUFFER0, DRAW_BUFFER0 + 1, READ_BUFFER].map(|n| self.integer(n) as u32));
        if self.contexts.get(&id)?.frames.get(&window).is_none_or(|f| f.size() != size) && !self.make_frame(id, window, size) {
            return Some(self.leave());
        }
        let c = self.contexts.get_mut(&id)?;
        c.window = Some(window);
        let is_new = !std::mem::replace(&mut c.is_old, true);
        let framebuffer = c.frames.get(&window)?.framebuffer;
        // The same framebuffer has its choice still.
        if was == Some(window) { return Some(true); }
        let copied = c.chosen.take();
        let [draw, second, read] = chosen.or(copied).unwrap_or(first_buffers(c.is_double));
        if let Some(e) = self.egl() {
            // SAFETY: the context is current, and the framebuffer its own.
            unsafe {
                (e.more.bind_framebuffer)(FRAMEBUFFER, framebuffer);
                (e.more.draw_buffers)(2, [draw, second].as_ptr());
            }
        }
        self.gl(o::glReadBuffer, &[u64::from(read)]);
        if is_new {
            for area in [o::glViewport, o::glScissor] { self.gl(area, &[0, 0, u64::from(size.0), u64::from(size.1)]); }
        }
        Some(true)
    }

    /// No context is current, since the one asked for cannot be: false.
    fn leave(&mut self) -> bool {
        self.current = None;
        self.restore();
        false
    }

    /// The driver's first error, if there is one; it has none then.
    fn take_error(&self) -> u32 {
        // (A driver may keep one for each of its parts, and one whose
        // context is lost tells so for ever.)
        const MOST: usize = 8;
        let mut first = 0;
        for _ in 0..MOST {
            let e = self.gl(o::glGetError, &[]) as u32;
            if e == 0 { break; }
            if first == 0 { first = e; }
        }
        first
    }

    /// Note an error for the program, unless it has one to hear of.
    fn fail(&mut self, error: u32) {
        if let Some(c) = self.current.and_then(|c| self.contexts.get_mut(&c)) && c.error == 0 { c.error = error; }
    }

    /// Make the buffers of `window` for the current context `id`, or give
    /// them another size. They are empty.
    fn make_frame(&mut self, id: u32, window: u32, (w, h): (u32, u32)) -> bool {
        if self.pels() + u64::from(w) * u64::from(h) > MAX_PELS { return false; }
        let Ok(picture) = SharedPixmap::create(w, h) else { return false };
        let (Some(c), Some(e)) = (self.contexts.get(&id), self.egl()) else { return false };
        let (mut framebuffer, mut buffers) = c.frames.get(&window).map_or((0, [0; 3]), |f| (f.framebuffer, f.buffers));
        let attachments = [FRONT, BACK, DEPTH_STENCIL_ATTACHMENT];
        e.current(Some(c.family.context));
        // SAFETY: our context is current; the arrays are as long as is said,
        // and the names its own.
        let is_whole = unsafe {
            if framebuffer == 0 { (e.more.gen_renderbuffers)(3, buffers.as_mut_ptr()); }
            for (&b, format) in buffers.iter().zip([RGBA8, RGBA8, DEPTH24_STENCIL8]) {
                (e.more.bind_renderbuffer)(RENDERBUFFER, b);
                // (Without a back buffer of its own the context has a
                // smallest one.)
                let (w, h) = if b == buffers[1] && !c.is_double { (1, 1) } else { (w as i32, h as i32) };
                (e.more.renderbuffer_storage)(RENDERBUFFER, format, w, h);
            }
            // What the memory held before is nobody's to see.
            (e.more.bind_framebuffer)(FRAMEBUFFER, c.family.framebuffers[0]);
            (e.more.framebuffer_renderbuffer)(FRAMEBUFFER, DEPTH_STENCIL_ATTACHMENT, RENDERBUFFER, buffers[2]);
            for &b in &buffers[..if c.is_double { 2 } else { 1 }] {
                (e.more.framebuffer_renderbuffer)(FRAMEBUFFER, FRONT, RENDERBUFFER, b);
                self.gl(o::glClear, &[ALL_BUFFERS]);
            }
            (e.more.framebuffer_renderbuffer)(FRAMEBUFFER, DEPTH_STENCIL_ATTACHMENT, RENDERBUFFER, 0);
            self.gl(o::glFinish, &[]);
            // The program's context has them by a framebuffer of its own.
            e.current(Some(c.host));
            if framebuffer == 0 { (e.more.gen_framebuffers)(1, &mut framebuffer); }
            (e.more.bind_framebuffer)(FRAMEBUFFER, framebuffer);
            for (&b, attachment) in buffers.iter().zip(attachments) {
                let b = if attachment == BACK && !c.is_double { 0 } else { b };
                (e.more.framebuffer_renderbuffer)(FRAMEBUFFER, attachment, RENDERBUFFER, b);
            }
            const COMPLETE: u32 = 0x8CD5;
            (e.more.check_framebuffer)(FRAMEBUFFER) == COMPLETE
        };
        let shared = picture.fd().and_then(|fd| fd.try_clone_to_owned().ok()).filter(|_| is_whole);
        if let Some(c) = self.contexts.get_mut(&id) { c.frames.insert(window, Frame { framebuffer, buffers, picture, accum: None }); }
        if shared.is_none() { self.forget(window); }
        self.passing = shared;
        self.passing.is_some()
    }

    /// Bring the picture of context `id`'s `window` into its memory: the
    /// front buffer's, or the back one's, which becomes the front one's.
    fn present(&mut self, id: u32, window: u32, is_front: bool) -> bool {
        self.finish();
        let (Some(c), Some(e)) = (self.contexts.get(&id), self.egl()) else { return false };
        let Some(f) = c.frames.get(&window) else { return false };
        if !is_front && !c.is_double { return false; }
        let (w, h) = f.size();
        let mut pels = vec![0u32; w as usize * h as usize];
        e.current(Some(c.family.context));
        // SAFETY: our context is current, whose names these are; `pels` has
        // room for the whole picture, 4 bytes a pel.
        unsafe {
            (e.more.bind_framebuffer)(READ_FRAMEBUFFER, c.family.framebuffers[0]);
            (e.more.framebuffer_renderbuffer)(READ_FRAMEBUFFER, FRONT, RENDERBUFFER, f.buffers[usize::from(!is_front)]);
            e.call(o::glReadPixels, &[0, 0, u64::from(w), u64::from(h), BGRA, UNSIGNED_INT_8_8_8_8_REV, pels.as_mut_ptr().expose_provenance() as u64]);
            if !is_front {
                (e.more.bind_framebuffer)(DRAW_FRAMEBUFFER, c.family.framebuffers[1]);
                (e.more.framebuffer_renderbuffer)(DRAW_FRAMEBUFFER, FRONT, RENDERBUFFER, f.buffers[0]);
                let (w, h) = (w as i32, h as i32);
                (e.more.blit_framebuffer)(0, 0, w, h, 0, 0, w, h, COLOR_BUFFER_BIT, NEAREST);
                self.gl(o::glFinish, &[]);
            }
        }
        self.restore();
        // OpenGL's first row is the lowest one.
        pels.chunks(w as usize).rev().enumerate().all(|(y, row)| f.picture.write_row(0, y as i64, row))
    }

    /// Do `f` with our context current for the family of context `id`; the
    /// buffer `from` is read from there and `to` drawn into, all of it.
    fn on_buffers<T>(&self, id: u32, from: u32, to: u32, f: impl FnOnce(&Egl) -> T) -> Option<T> {
        self.finish();
        let (c, e) = (self.contexts.get(&id)?, self.egl()?);
        e.current(Some(c.family.context));
        // SAFETY: our context is current, whose names these are.
        unsafe {
            for (target, ours, buffer) in [(READ_FRAMEBUFFER, 0, from), (DRAW_FRAMEBUFFER, 1, to)] {
                (e.more.bind_framebuffer)(target, c.family.framebuffers[ours]);
                (e.more.framebuffer_renderbuffer)(target, FRONT, RENDERBUFFER, buffer);
            }
        }
        let done = f(e);
        self.gl(o::glFinish, &[]);
        self.restore();
        Some(done)
    }

    /// Draw the picture `at` into `area` of the buffer drawn into, tightly
    /// packed and as long as the area: with our context current.
    fn draw_picture(&self, e: &Egl, [x, y, w, h]: accum::Area, format: u64, ty: u64, at: u64) {
        self.gl(o::glViewport, &[x, y, w, h].map(u64::from));
        let corner = u64::from((-1.0f32).to_bits());
        self.gl(o::glRasterPos2f, &[corner, corner]);
        // SAFETY: our context is current, and the picture's length the
        // caller's word.
        unsafe { e.call(o::glDrawPixels, &[u64::from(w), u64::from(h), format, ty, at]) };
    }

    /// `pglWaitPM`: what GPI made of the front buffer of context `id`'s
    /// `window`, BGRA, the lowest row first, back into it.
    fn put(&self, id: u32, window: u32, size: (u32, u32), pels: &Data) {
        let Some(f) = self.contexts.get(&id).and_then(|c| c.frames.get(&window)).filter(|f| f.size() == size) else { return };
        self.on_buffers(id, 0, f.buffers[0], |e| self.draw_picture(e, [0, 0, size.0, size.1], BGRA, UNSIGNED_INT_8_8_8_8_REV, pels.address()));
    }

    /// `pglCopyContext`; false: there is no such context, or the state of
    /// one cannot be asked for or set now.
    fn copy_state(&mut self, from: u32, to: u32, mask: u32) -> bool {
        self.finish();
        let is_copied = (|| {
            let (a, b, e) = (self.contexts.get(&from)?, self.contexts.get(&to)?, self.egl()?);
            let shares = Rc::ptr_eq(&a.family, &b.family);
            let names = [DRAW_BUFFER0, DRAW_BUFFER0 + 1, READ_BUFFER];
            e.current(Some(b.host));
            // (Between glBegin and glEnd, of a list too, nothing is answered.)
            let is_ready = || self.integer(MAX_TEXTURE_SIZE) != 0 && self.integer(LIST_INDEX) == 0;
            if !is_ready() { return None; }
            e.current(Some(a.host));
            if !is_ready() { return None; }
            let state = State::of(e, mask, shares);
            // (Contexts with one buffer and with two have not the same.)
            let chosen = if a.is_double != b.is_double { None } else if a.window.is_some() { Some(names.map(|n| self.integer(n) as u32)) } else { a.chosen };
            e.current(Some(b.host));
            let before = self.take_error();
            state.give(e);
            if let Some([draw, second, read]) = chosen.filter(|_| b.window.is_some()) {
                // SAFETY: the context is current; two names, as is said.
                if mask & DRAWING_BIT != 0 { unsafe { (e.more.draw_buffers)(2, [draw, second].as_ptr()) }; }
                if mask & PIXEL_MODE_BIT != 0 { self.gl(o::glReadBuffer, &[u64::from(read)]); }
            }
            self.take_error();
            Some((before, chosen.filter(|_| b.window.is_none())))
        })();
        self.restore();
        let Some((before, chosen)) = is_copied else { return false };
        let Some(c) = self.contexts.get_mut(&to) else { return false };
        if c.error == 0 { c.error = before; }
        // One that had no window yet takes them with its first.
        if let Some([draw, second, read]) = chosen {
            let of = c.chosen.get_or_insert(first_buffers(c.is_double));
            if mask & DRAWING_BIT != 0 { [of[0], of[1]] = [draw, second]; }
            if mask & PIXEL_MODE_BIT != 0 { of[2] = read; }
        }
        true
    }

    /// Four values of the current context's state.
    fn four(&self, name: u32) -> [f32; 4] {
        let mut room = Data::zeros(GET_ROOM, 0);
        // SAFETY: as in `gl`; the room is more than any value takes.
        if let Some(e) = self.egl() { unsafe { e.call(o::glGetFloatv, &[u64::from(name), room.address_mut()]) }; }
        std::array::from_fn(|i| room.bytes()[4 * i..].first_chunk().map_or(0.0, |b| f32::from_le_bytes(*b)))
    }

    /// What of the current window accumulation changes: its context, the
    /// window, and the part inside the scissor box.
    fn accumulated(&self) -> Option<(u32, u32, accum::Area)> {
        let id = self.current?;
        let c = self.contexts.get(&id)?;
        let window = c.window?;
        let size = c.frames.get(&window)?.size();
        let all = [0, 0, size.0 as i32, size.1 as i32];
        let area = if self.gl(o::glIsEnabled, &[SCISSOR_TEST]) & 0xFF != 0 { self.four(SCISSOR_BOX).map(|v| v as i32) } else { all };
        Some((id, window, accum::within(area, size)))
    }

    /// The accumulation buffer of a window, made if there is room for it.
    fn accum(&mut self, id: u32, window: u32) -> Option<&mut Accum> {
        let taken: u64 = self.contexts.values().flat_map(|c| c.frames.values()).filter(|f| f.accum.is_some())
            .map(|f| u64::from(f.size().0) * u64::from(f.size().1)).sum();
        let f = self.contexts.get_mut(&id)?.frames.get_mut(&window)?;
        let size = f.size();
        if f.accum.is_none() && taken + u64::from(size.0) * u64::from(size.1) > MAX_ACCUM_PELS { return None; }
        Some(f.accum.get_or_insert_with(|| Accum::new(size)))
    }

    /// `glClear` of the accumulation buffer.
    fn clear_accum(&mut self) {
        let Some((id, window, area)) = self.accumulated() else { return };
        let to = self.four(ACCUM_CLEAR_VALUE);
        // (One that is not there is zeros.)
        if to == [0.0; 4] && self.contexts.get(&id).and_then(|c| c.frames.get(&window)).is_some_and(|f| f.accum.is_none()) { return; }
        match self.accum(id, window) { Some(a) => a.clear(area, to), None => self.fail(OUT_OF_MEMORY) }
    }

    /// `glAccum`: an error, if it is one.
    fn accumulate(&mut self, op: u32, value: f32) -> Result<(), u32> {
        const ACCUM: u32 = 0x0100;
        const LOAD: u32 = 0x0101;
        const RETURN: u32 = 0x0102;
        const MULT: u32 = 0x0103;
        const ADD: u32 = 0x0104;
        if !(ACCUM..=ADD).contains(&op) { return Err(INVALID_ENUM); }
        // The driver cannot keep it in a list: it has no such buffer.
        if self.integer(LIST_INDEX) != 0 { return Err(INVALID_OPERATION); }
        let Some((id, window, area)) = self.accumulated() else { return Ok(()) };
        let [x, y, w, h] = area.map(u64::from);
        let pels = (w * h) as usize;
        let buffers = self.contexts.get(&id).and_then(|c| c.frames.get(&window)).map_or([0; 3], |f| f.buffers);
        let buffer = |name: u32| match name { FRONT => buffers[0], BACK => buffers[1], _ => 0 };
        if matches!(op, ACCUM | LOAD) {
            let from = buffer(self.integer(READ_BUFFER) as u32);
            if from == 0 { return Err(INVALID_OPERATION); }
            let mut picture = Data::zeros(pels * 4, SPARE);
            let to = picture.address_mut();
            if pels != 0 {
                // SAFETY: our context is current; a pel is 4 bytes, packed.
                self.on_buffers(id, from, 0, |e| unsafe { e.call(o::glReadPixels, &[x, y, w, h, RGBA, UNSIGNED_BYTE, to]) });
            }
            self.accum(id, window).ok_or(OUT_OF_MEMORY)?.take(area, bytemuck::cast_slice(picture.bytes()), value, op == ACCUM);
            return Ok(());
        }
        if op == RETURN {
            let into = [DRAW_BUFFER0, DRAW_BUFFER0 + 1].map(|n| buffer(self.integer(n) as u32));
            let mask = self.four(COLOR_WRITEMASK).map(|v| u64::from(v != 0.0));
            let shown = self.accum(id, window).ok_or(OUT_OF_MEMORY)?.picture(area, value);
            for to in into.into_iter().filter(|&b| b != 0 && pels != 0) {
                self.on_buffers(id, 0, to, |e| {
                    self.gl(o::glColorMask, &mask);
                    self.draw_picture(e, area, RGBA, UNSIGNED_BYTE, shown.as_ptr().expose_provenance() as u64);
                    self.gl(o::glColorMask, &[1; 4]);
                });
            }
            return Ok(());
        }
        let a = self.accum(id, window).ok_or(OUT_OF_MEMORY)?;
        if op == MULT { a.multiply(area, value) } else { a.add(area, value) }
        Ok(())
    }

    /// Draw arrays: those sent, and no other.
    fn draw(&mut self, draw: &Draw) {
        const ARRAYS: [(Kind, u64); 6] = [(Kind::Vertex, 0x8074), (Kind::Normal, 0x8075), (Kind::Color, 0x8076), (Kind::Index, 0x8077),
                                          (Kind::TexCoord, 0x8078), (Kind::EdgeFlag, 0x8079)];
        const UNSIGNED_INT: u64 = 0x1405;
        let Some(e) = self.egl().filter(|_| self.current.is_some()) else { return };
        let array = |kind: Kind| ARRAYS.iter().find(|a| a.0 == kind).map_or(0, |a| a.1);
        // SAFETY: a context is current. Each array has all the draw's
        // vertices, tightly packed, and every index is one of them
        // (`Draw::read`); all outlive the draw, after which none is used.
        unsafe {
            for a in &draw.arrays {
                let (size, ty, data) = (u64::from(a.size), u64::from(a.ty), a.data.address());
                match a.kind {
                    Kind::Vertex => e.call(o::glVertexPointer, &[size, ty, 0, data]),
                    Kind::Normal => e.call(o::glNormalPointer, &[ty, 0, data]),
                    Kind::Color => e.call(o::glColorPointer, &[size, ty, 0, data]),
                    Kind::Index => e.call(o::glIndexPointer, &[ty, 0, data]),
                    Kind::TexCoord => e.call(o::glTexCoordPointer, &[size, ty, 0, data]),
                    Kind::EdgeFlag => e.call(o::glEdgeFlagPointer, &[0, data]),
                };
                e.call(o::glEnableClientState, &[array(a.kind)]);
            }
            match &draw.indices {
                None => e.call(o::glDrawArrays, &[u64::from(draw.mode), 0, u64::from(draw.vertices)]),
                Some(i) => e.call(o::glDrawElements, &[u64::from(draw.mode), (i.len / 4) as u64, UNSIGNED_INT, i.address()]),
            };
            for a in &draw.arrays { e.call(o::glDisableClientState, &[array(a.kind)]); }
        }
    }

    /// A `gl` call. One the program's side answers itself is no message.
    fn call(&mut self, c: &'static Call, r: &mut Reader) -> Option<Done> {
        let (mut args, data) = wire::arguments(c, r)?;
        if self.current.is_none() || self.egl().is_none() { return Some(Done::default()); }
        let words: Vec<u32> = args.iter().map(|&a| a as u32).collect();
        let name = |i: usize| words.get(i).copied().unwrap_or(0);
        match c.ordinal {
            o::glDrawBuffer | o::glReadBuffer => {
                let is_double = self.contexts.get(&self.current?)?.is_double;
                match buffers_of(name(0), is_double) {
                    Some([one]) => { self.gl(c.ordinal, &[u64::from(*one)]); }
                    Some(both) if c.ordinal == o::glDrawBuffer => {
                        // SAFETY: a context is current; as many as there are.
                        unsafe { (self.egl()?.more.draw_buffers)(both.len() as i32, both.as_ptr()) };
                    }
                    // GL_LEFT is read from in front; the rest is refused.
                    Some(_) if name(0) == 0x0406 => { self.gl(c.ordinal, &[u64::from(FRONT)]); }
                    _ => { self.gl(c.ordinal, &args); }
                }
                return Some(Done::default());
            }
            o::glAccum => {
                if let Err(error) = self.accumulate(name(0), f32::from_bits(name(1))) { self.fail(error); }
                return Some(Done::default());
            }
            o::glClear if name(0) & ACCUM_BUFFER_BIT != 0 && self.integer(LIST_INDEX) == 0 => {
                if u64::from(name(0) & !ACCUM_BUFFER_BIT) & !ALL_BUFFERS != 0 { self.fail(INVALID_VALUE); return Some(Done::default()); }
                if self.integer(RENDER_MODE) == RENDER { self.clear_accum(); }
                self.gl(c.ordinal, &[u64::from(name(0) & !ACCUM_BUFFER_BIT)]);
                return Some(Done::default());
            }
            o::glSelectBuffer | o::glFeedbackBuffer => return self.set_buffer(c.ordinal, &args),
            o::glRenderMode => return Some(self.render_mode(name(0))),
            o::glGetError => {
                let kept = self.current.and_then(|c| self.contexts.get_mut(&c)).map_or(0, |c| std::mem::take(&mut c.error));
                return Some(Done { value: if kept != 0 { u64::from(kept) } else { self.gl(c.ordinal, &[]) }, outputs: Vec::new() });
            }
            o::glGetString => {
                let text = self.string(name(0));
                return Some(self.answer(u64::from(text.is_some()), text.unwrap_or_default().into_bytes()));
            }
            _ => {}
        }
        let mut outputs = Vec::new();
        if let Some((i, &Param::Out(ty, len))) = c.params.iter().enumerate().find(|(_, p)| matches!(p, Param::Out(..))) {
            // Whether this call fails is told by its own error.
            let before = self.take_error();
            self.fail(before);
            let (head, n) = match c.ordinal {
                o::glGetMapfv | o::glGetMapdv | o::glGetMapiv => (vec![], self.map_values(name(0), name(1)) * ty.size()),
                o::glGetPixelMapfv | o::glGetPixelMapuiv | o::glGetPixelMapusv => {
                    // GL_PIXEL_MAP_I_TO_I_SIZE is 0x40 past GL_PIXEL_MAP_I_TO_I.
                    let known = (0x0C70..=0x0C79).contains(&name(0));
                    (vec![], if known { self.integer(name(0) + 0x40).max(0) as usize * ty.size() } else { 0 })
                }
                o::glGetTexImage => {
                    let (w, h) = self.level_size(name(0), name(1));
                    let Some(n) = sizes::image(name(2), name(3), w, h) else {
                        self.fail(if sizes::image(name(2), name(3), 1, 1).is_some() { OUT_OF_MEMORY } else { INVALID_ENUM });
                        return Some(Done::default());
                    };
                    ([w as u32, h as u32].iter().flat_map(|v| v.to_le_bytes()).collect(), n)
                }
                _ => (vec![], sizes::bytes(c, i, &args)?),
            };
            let mut room = Data::zeros(n, if matches!(len, super::Len::Name(_)) { GET_ROOM } else { SPARE });
            // (All of them reside, unless it says which do not.)
            if c.ordinal == o::glAreTexturesResident { room.bytes_mut().fill(1); }
            args[i] = room.address_mut();
            // SAFETY: a context is current; every pointer is null or to as
            // much as OpenGL reads or writes there, and more.
            let value = unsafe { self.egl()?.call(c.ordinal, &args) };
            // One that fails changes nothing of the program's.
            let error = self.take_error();
            if error != 0 {
                self.fail(error);
                return Some(self.answer(0, Vec::new()));
            }
            if let Some(own) = self.own_state(c.ordinal, name(0)) { room = own; }
            outputs.extend(head);
            outputs.extend_from_slice(room.bytes());
            return Some(self.answer(value, outputs));
        }
        // SAFETY: as above.
        let value = unsafe { self.egl()?.call(c.ordinal, &args) };
        drop(data);
        Some(Done { value: if c.ret == Ret::Nothing { 0 } else { value }, outputs })
    }

    /// An answer with outputs: their number, and as many as it takes; the
    /// rest is fetched.
    fn answer(&mut self, value: u64, outputs: Vec<u8>) -> Done {
        let mut first = (outputs.len() as u32).to_le_bytes().to_vec();
        first.extend_from_slice(&outputs[..outputs.len().min(ANSWER)]);
        self.outputs = if outputs.len() > ANSWER { outputs } else { Vec::new() };
        Done { value, outputs: first }
    }

    /// What `glGet` (`ordinal`) tells of the buffers, which are not what
    /// the driver has.
    fn own_state(&self, ordinal: u32, name: u32) -> Option<Data> {
        let value = match name {
            DRAW_BUFFER => name_of(self.integer(DRAW_BUFFER0) as u32, self.integer(DRAW_BUFFER0 + 1) as u32),
            READ_BUFFER => name_of(self.integer(READ_BUFFER) as u32, 0),
            n if ACCUM_BITS.contains(&n) => accum::BITS,
            DOUBLEBUFFER => u32::from(self.contexts.get(&self.current?)?.is_double),
            _ => return None,
        };
        let bytes = match ordinal {
            o::glGetBooleanv => vec![u8::from(value != 0)],
            o::glGetIntegerv => value.to_le_bytes().to_vec(),
            o::glGetFloatv => (value as f32).to_le_bytes().to_vec(),
            o::glGetDoublev => f64::from(value).to_le_bytes().to_vec(),
            _ => return None,
        };
        let mut own = Data::zeros(bytes.len(), 0);
        own.bytes_mut().copy_from_slice(&bytes);
        Some(own)
    }

    /// How many values `glGetMap` gives of `query` of `target`.
    fn map_values(&self, target: u32, query: u32) -> usize {
        const COEFF: u32 = 0x0A00;
        const ORDER: u32 = 0x0A01;
        const DOMAIN: u32 = 0x0A02;
        let Some(point) = sizes::control_point(target) else { return 0 };
        let dimensions = if target & 0x20 != 0 { 2 } else { 1 };
        match query {
            ORDER => dimensions,
            DOMAIN => 2 * dimensions,
            COEFF => {
                let mut order = [1i32; 4];
                // SAFETY: a context is current; at most two values come.
                if let Some(e) = self.egl() { unsafe { e.call(o::glGetMapiv, &[u64::from(target), u64::from(ORDER), order.as_mut_ptr().expose_provenance() as u64]) }; }
                order[..dimensions].iter().map(|&n| n.max(0) as usize).product::<usize>().saturating_mul(point).min(MAX_DATA / 8)
            }
            _ => 0,
        }
    }

    /// The size of a texture's level, its border with it.
    fn level_size(&self, target: u32, level: u32) -> (usize, usize) {
        const TEXTURE_1D: u32 = 0x0DE0;
        let of = |name: u64| {
            let mut v = [0i32; 4];
            // SAFETY: a context is current; one value comes.
            if let Some(e) = self.egl() { unsafe { e.call(o::glGetTexLevelParameteriv, &[u64::from(target), u64::from(level), name, v.as_mut_ptr().expose_provenance() as u64]) }; }
            v[0].max(0) as usize
        };
        (of(0x1000), if target == TEXTURE_1D { of(0x1000).min(1) } else { of(0x1001) })
    }

    /// `glSelectBuffer` or `glFeedbackBuffer`, with memory of ours: `args`
    /// are the size and, for the second, the kind.
    fn set_buffer(&mut self, ordinal: u32, args: &[u64]) -> Option<Done> {
        let is_selection = ordinal == o::glSelectBuffer;
        let n = sizes::count(args[0]).checked_mul(4).filter(|&n| n <= MAX_DATA)?;
        let mut room = Data::zeros(n, 8);
        let to = room.address_mut();
        let mut args = args.to_vec();
        *args.last_mut()? = to;
        let mut kept = 0u64;
        let pointer = if is_selection { SELECTION_BUFFER_POINTER } else { FEEDBACK_BUFFER_POINTER };
        // SAFETY: a context is current. The driver writes to `room` until it
        // has another, and it is dropped only then, or with the context.
        unsafe {
            self.egl()?.call(ordinal, &args);
            self.egl()?.call(o::glGetPointerv, &[pointer, (&raw mut kept).expose_provenance() as u64]);
        }
        if kept == to {
            let c = self.contexts.get_mut(&self.current?)?;
            if is_selection { c.selection = room } else { c.feedback = room }
        }
        // Whether it was taken: else the program's is the one before still.
        Some(Done { value: u64::from(kept == to), outputs: Vec::new() })
    }

    /// `glRenderMode`: its result, the mode that ends, and what that left.
    fn render_mode(&mut self, mode: u32) -> Done {
        let was = self.integer(RENDER_MODE) as u32;
        let value = self.gl(o::glRenderMode, &[u64::from(mode)]);
        let n = value as u32 as i32;
        let c = self.current.and_then(|c| self.contexts.get(&c));
        // (It stays as it is when the driver refuses the new mode.)
        let has_ended = self.integer(RENDER_MODE) as u32 == mode;
        let left = match (was, c) {
            (FEEDBACK, Some(c)) if has_ended => {
                let all = c.feedback.bytes();
                all[..if n < 0 { all.len() } else { (n as usize * 4).min(all.len()) }].to_vec()
            }
            (SELECT, Some(c)) if has_ended => {
                let all = c.selection.bytes();
                let words: Vec<u32> = all.as_chunks().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
                all[..selected(n, &words) * 4].to_vec()
            }
            _ => Vec::new(),
        };
        self.answer(value, [&was.to_le_bytes()[..], &left].concat())
    }

    fn string(&self, name: u32) -> Option<String> {
        // SAFETY: a context is current; the result is null or a string of
        // the driver's.
        let host = unsafe { egl::text(std::ptr::with_exposed_provenance(self.egl()?.call(o::glGetString, &[u64::from(name)]) as usize)) }?;
        Some(match name {
            VERSION => format!("{OFFERED} (on {host})"),
            EXTENSIONS => KNOWN_EXTENSIONS.iter().filter(|k| host.split(' ').any(|e| e == **k)).copied().collect::<Vec<_>>().join(" "),
            _ => host,
        })
    }
}

/// The type `glGet`'s calls answer in.
pub fn answers_in(ordinal: u32) -> Option<Ty> {
    match ordinal {
        o::glGetBooleanv => Some(Ty::U8),
        o::glGetIntegerv => Some(Ty::I32),
        o::glGetFloatv => Some(Ty::F32),
        o::glGetDoublev => Some(Ty::F64),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::BASE;
    use super::super::wire::Message;

    #[test]
    fn a_programs_buffers_are_attachments() {
        assert_eq!(buffers_of(0x0405, true), Some(&[BACK][..]));
        assert_eq!(buffers_of(0x0405, false), None, "a single buffer has no back");
        assert_eq!(buffers_of(0x0408, true), Some(&[FRONT, BACK][..]));
        assert_eq!(buffers_of(0x0409, true), None, "GL_AUX0");
        assert_eq!([name_of(FRONT, 0), name_of(BACK, 0), name_of(FRONT, BACK), name_of(0, 0)], [0x0404, 0x0405, 0x0408, 0]);
    }

    #[test]
    fn hits_are_as_long_as_their_names() {
        let words = [1, 9, 9, 7, 0, 9, 9, 5, 5, 5];
        assert_eq!([selected(2, &words), selected(0, &words), selected(-1, &words)], [7, 0, 10]);
        assert_eq!(selected(3, &[u32::MAX, 0]), 2, "a damaged one");
    }

    /// What is no message ends the link; a call without a context does
    /// nothing. None of it needs a driver.
    #[test]
    fn a_broken_message_ends_the_link() {
        let mut s = Server::default();
        let mut run = |m: Message| m.parts().map(|(n, bytes)| s.run(n - BASE, &bytes)).last().unwrap();
        assert!(run(Message::of_words(o::glEnable, &[0x0B50])).is_some());
        assert!(run(Message::of_words(o::glEnable, &[0x8074])).is_none(), "an array whose memory nobody sent");
        assert!(run(Message::of_words(o::glEnable, &[])).is_none(), "an argument too few");
        assert!(run(Message::of_words(o::glEnable, &[1, 2])).is_none(), "one too many");
        assert!(run(Message::of_words(1023, &[])).is_none() && run(Message::of_words(own::CURRENT, &[7, 0, 1, 1])).is_none());
        assert!(run(Message::of_words(own::CREATE, &[1, 9, 0])).is_none(), "shared with nobody");
        assert!(run(Message::of_words(own::FETCH, &[1])).is_none() && run(Message::of_words(o::glPixelStorei, &[0x0CF2, 9])).is_none());
        let mut m = Message::new(o::glVertex3fv);
        m.data(Some(&[0; 8]));
        assert!(run(m).is_none(), "a value too few");
        let mut m = Message::new(o::glVertex3fv);
        m.data(Some(&[0; 12]));
        assert!(run(m).is_some());
        let front = |w: u32, bytes: usize| {
            let mut m = Message::of_words(own::PUT, &[1, 2, w, 2]);
            m.data(Some(&vec![0; bytes]));
            m
        };
        assert!(run(front(2, 16)).is_some() && run(front(2, 15)).is_none() && run(front(u32::MAX, 16)).is_none());
        assert!(run(Message::of_words(own::COPY, &[1, 2, u32::MAX])).is_some_and(|d| d.value == 0));
        // Pels that come later are a texture's, not those to draw now.
        let picture = |ordinal, words: &[u32]| {
            let mut m = Message::of_words(ordinal, words);
            m.data(None);
            m
        };
        assert!(run(picture(o::glTexImage1D, &[0x0DE0, 0, 3, 2, 0, 0x1907, 0x1401])).is_some());
        assert!(run(picture(o::glDrawPixels, &[2, 2, 0x1907, 0x1401])).is_none());
    }
}
