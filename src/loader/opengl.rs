// SPDX-License-Identifier: GPL-3.0-or-later
//
// OPENGL: OpenGL 1.1 for programs of both widths (ADR-0217). PGL is in
// `opengl_pgl.rs`, GLU in `opengl_glu.rs`; the drawing is done in the
// program's graphics process (`gpu/gl`).
//
// What OpenGL calls client state is kept here, since it is about the
// program's memory: its arrays, how it lays out pictures, and where
// feedback and hits go. A call that names memory is sent with what is there
// now; one that has no answer waits for the next that has one.
//
// A process has one current context, for all its threads, as PGL has it.
// The calls run one after the other under `OpenGl`'s lock.

use std::collections::HashMap;
use std::sync::Arc;

use super::constants::OPENGL_BASE;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::opengl_glu::Quadric;
use super::opengl_pgl::Shown;
use super::pm_hook::CallChain;
use super::{ApiResult, Loader};
use crate::desktop::pixmap::SharedPixmap;
use crate::gpu::client::{GpuLink, Reply};
use crate::gpu::gl::pixels::Store;
use crate::gpu::gl::sizes::{self, BITMAP, MAX_DATA};
use crate::gpu::gl::tables::{o, CALLS};
use crate::gpu::gl::wire::{self, Draw, Kind, Message, KINDS};
use crate::gpu::gl::{self, own, Call, Param, Ty};

pub(super) const INVALID_ENUM: u32 = 0x0500;
pub(super) const INVALID_VALUE: u32 = 0x0501;
const STACK_OVERFLOW: u32 = 0x0503;
const STACK_UNDERFLOW: u32 = 0x0504;
pub(super) const OUT_OF_MEMORY: u32 = 0x0505;

/// The most arguments a call has (`gluLookAt`'s and `gluProject`'s 9,
/// `glMap2d`'s 10, `glCopyImageSubData`'s 15).
const MAX_ARGS: usize = 16;
/// The integer registers and the floating point ones of a WE call.
pub(super) const GENERAL: usize = 6;
pub(super) const XMMS: usize = 8;
/// XMM0 in an XSAVE area, and the bytes of each.
const XMM0: usize = 160;
const XMM_SIZE: usize = 16;

/// `GL_VERTEX_ARRAY`, which the others follow in this order.
const VERTEX_ARRAY: u32 = 0x8074;
const IN_ORDER: [Kind; 6] = [Kind::Vertex, Kind::Normal, Kind::Color, Kind::Index, Kind::TexCoord, Kind::EdgeFlag];
/// `GL_VERTEX_ARRAY_POINTER`, in the same order.
const VERTEX_ARRAY_POINTER: u32 = 0x808E;
const FEEDBACK_BUFFER_POINTER: u32 = 0x0DF0;
const SELECTION_BUFFER_POINTER: u32 = 0x0DF3;
const FEEDBACK: u32 = 0x1C01;
const COLOR_INDEX: u32 = 0x1900;
const UNSIGNED_BYTE: u32 = 0x1401;
const FLOAT: u32 = 0x1406;
const CLIENT_PIXEL_STORE_BIT: u32 = 1;
const CLIENT_VERTEX_ARRAY_BIT: u32 = 2;
const MAX_CLIENT_ATTRIB_STACK: usize = 16;
/// `GL_POINTS` to `GL_POLYGON`.
const MODES: u32 = 10;

/// One of a vertex' arrays (`glVertexPointer`, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Array {
    is_on: bool,
    size: u32,
    ty: u32,
    stride: u32,
    at: u64,
}

/// A context's client state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ClientState {
    /// In the order of [`IN_ORDER`].
    arrays: [Array; 6],
    pub(super) pack: Store,
    pub(super) unpack: Store,
}

impl Default for ClientState {
    fn default() -> ClientState {
        let array = |size, ty| Array { is_on: false, size, ty, stride: 0, at: 0 };
        ClientState { arrays: [array(4, FLOAT), array(3, FLOAT), array(4, FLOAT), array(1, FLOAT), array(4, FLOAT), array(1, UNSIGNED_BYTE)],
                      pack: Store::default(), unpack: Store::default() }
    }
}

/// Send a message that has no answer.
pub(super) fn queue(link: &GpuLink, m: Message) { for (n, bytes) in m.parts() { link.queue(n, &bytes); } }

/// Send a message and hear its answer; `None` once the process is gone.
pub(super) fn ask(link: &GpuLink, m: Message) -> Option<Reply> {
    let mut answer = None;
    let mut parts = m.parts().peekable();
    while let Some((n, bytes)) = parts.next() {
        if parts.peek().is_some() { link.queue(n, &bytes) } else { answer = link.call_for_reply(n, &bytes); }
    }
    answer
}

/// The outputs of an answer, those that did not fit into it too.
pub(super) fn outputs(link: &GpuLink, reply: &Reply) -> Option<Vec<u8>> {
    let (total, first) = reply.outputs.split_first_chunk()?;
    let total = u32::from_le_bytes(*total) as usize;
    let mut all = first.to_vec();
    while all.len() < total {
        let more = ask(link, Message::of_words(own::FETCH, &[all.len() as u32]))?.outputs;
        if more.is_empty() { return None; }
        all.extend(more);
    }
    Some(all)
}

/// A context, as the program's side has it.
pub(super) struct Context {
    pub(super) link: Arc<GpuLink>,
    pub(super) client: ClientState,
    /// What `glPushClientAttrib` kept: which parts, and the state.
    kept: Vec<(u32, ClientState)>,
    /// An error of this side's, told before the driver's.
    error: u32,
    /// Where feedback and hits go.
    feedback: u64,
    selection: u64,
    pub(super) is_double: bool,
    pub(super) is_direct: bool,
    /// Whether it ever drew into the front buffer, which is shown when the
    /// program flushes.
    pub(super) shows_front: bool,
    /// Between `glBegin` and `glEnd`.
    pub(super) is_begun: bool,
    /// Its windows' pictures, by which they are shown.
    pub(super) pictures: HashMap<u32, Arc<SharedPixmap>>,
    /// Where GPI draws into its front buffer, once it did.
    pub(super) gpi: Option<super::pgl_gpi::Gpi>,
}

impl Context {
    pub(super) fn new(link: Arc<GpuLink>, is_double: bool, is_direct: bool) -> Context {
        Context { link, client: ClientState::default(), kept: Vec::new(), error: 0, feedback: 0, selection: 0, is_double, is_direct, shows_front: !is_double, is_begun: false, pictures: HashMap::new(), gpi: None }
    }

    /// Note an error, unless there is one already.
    pub(super) fn fail(&mut self, error: u32) { if self.error == 0 { self.error = error; } }

    /// Send a message that has no answer.
    pub(super) fn queue(&self, m: Message) { queue(&self.link, m); }

    /// A call whose arguments are values, with no answer.
    pub(super) fn values(&self, ordinal: u32, values: &[u64]) {
        let Some((_, c)) = gl::call(ordinal) else { return };
        let mut m = Message::new(ordinal);
        for (p, &v) in c.params.iter().zip(values) { if let Param::Value(ty) = p { m.value(*ty, v); } }
        self.queue(m);
    }

    /// Send a message and hear its answer; `None` once the process is gone.
    pub(super) fn ask(&self, m: Message) -> Option<Reply> { ask(&self.link, m) }

    /// The outputs of an answer, those that did not fit into it too.
    pub(super) fn outputs(&self, reply: &Reply) -> Option<Vec<u8>> { outputs(&self.link, reply) }

    /// `glGetIntegerv` of one value of the driver's.
    pub(super) fn integer(&self, name: u32) -> Option<i32> {
        let reply = self.ask(Message::of_words(o::glGetIntegerv, &[name]))?;
        self.outputs(&reply)?.first_chunk().map(|b| i32::from_le_bytes(*b))
    }
}

/// A process' OpenGL.
#[derive(Default)]
pub struct OpenGl {
    pub(super) contexts: HashMap<u32, Context>,
    pub(super) last_context: u32,
    /// The current context and its window.
    pub(super) current: Option<(u32, u32)>,
    /// The windows a context was ever current on.
    pub(super) windows: HashMap<u32, Shown>,
    pub(super) quadrics: HashMap<u32, Quadric>,
    pub(super) last_quadric: u32,
    pub(super) glu: super::glu_calls::Objects,
    /// The visual configurations, and the strings given, in the program's
    /// memory.
    pub(super) configs: Option<u32>,
    strings: HashMap<Vec<u8>, u32>,
    /// EGL's and OpenGL ES', whose messages go the same way: under this lock
    /// each arrives whole.
    pub(super) es: super::egl::Es,
}

impl OpenGl {
    pub(super) fn context(&mut self) -> Option<&mut Context> { self.contexts.get_mut(&self.current?.0) }
}

/// The kinds of a call's arguments, one a letter: `i`nteger, `f`loat,
/// `d`ouble, `p`ointer. GLU's and PGL's by their headers.
const OTHERS: &[(&str, &str)] = &[
    ("pglChooseConfig", "ip"), ("pglQueryConfigs", "i"), ("pglCreateContext", "ipii"), ("pglMakeCurrent", "iii"), ("pglDestroyContext", "ii"),
    ("pglIsIndirect", "ii"), ("pglGetCurrentContext", "i"), ("pglGetCurrentWindow", "i"),
    ("pglSwapBuffers", "ii"), ("pglQueryCapability", "i"), ("pglQueryVersion", "ipp"),
    ("pglWaitGL", "i"), ("pglWaitPM", "i"), ("pglGrabFrontBitmap", "ipp"), ("pglReleaseFrontBitmap", "i"),
    ("pglUseFont", "iipiiii"), ("pglUsePMBitmapFont", "iiiii"), ("pglCopyContext", "iiii"), ("pglSelectColorIndexPalette", "iii"),
    ("gluLookAt", "ddddddddd"), ("gluPerspective", "dddd"), ("gluOrtho2D", "dddd"), ("gluPickMatrix", "ddddp"), ("gluProject", "dddpppppp"),
    ("gluUnProject", "dddpppppp"), ("gluErrorString", "i"), ("gluGetString", "i"), ("gluScaleImage", "iiiipiiip"), ("gluBuild1DMipmaps", "iiiiip"),
    ("gluBuild2DMipmaps", "iiiiiip"), ("gluNewQuadric", ""), ("gluDeleteQuadric", "p"), ("gluQuadricDrawStyle", "pi"), ("gluQuadricNormals", "pi"),
    ("gluQuadricOrientation", "pi"), ("gluQuadricTexture", "pi"), ("gluSphere", "pdii"), ("gluCylinder", "pdddii"), ("gluDisk", "pddii"),
    ("gluPartialDisk", "pddiidd"), ("gluQuadricCallback", "pip"),
    ("gluNewTess", ""), ("gluDeleteTess", "p"), ("gluTessCallback", "pip"), ("gluTessProperty", "pid"), ("gluGetTessProperty", "pip"),
    ("gluTessNormal", "pddd"), ("gluTessBeginPolygon", "pp"), ("gluTessBeginContour", "p"), ("gluTessVertex", "ppp"), ("gluTessEndContour", "p"),
    ("gluTessEndPolygon", "p"), ("gluBeginPolygon", "p"), ("gluNextContour", "pi"), ("gluEndPolygon", "p"),
    ("gluNewNurbsRenderer", ""), ("gluDeleteNurbsRenderer", "p"), ("gluNurbsCallback", "pip"), ("gluNurbsProperty", "pif"), ("gluGetNurbsProperty", "pip"),
    ("gluLoadSamplingMatrices", "pppp"), ("gluBeginCurve", "p"), ("gluEndCurve", "p"), ("gluNurbsCurve", "pipipii"), ("gluBeginSurface", "p"),
    ("gluEndSurface", "p"), ("gluNurbsSurface", "pipipiipiii"), ("gluBeginTrim", "p"), ("gluEndTrim", "p"), ("gluPwlCurve", "pipii"),
];

/// A `gl` call, or the name of one of GLU's or PGL's and its arguments.
enum Asked { Gl(&'static Call), Other(&'static str, &'static str) }

fn asked(ordinal: u32) -> Option<Asked> {
    if let Some((_, c)) = gl::call(ordinal) { return Some(Asked::Gl(c)); }
    let name = super::api_registry::find(OPENGL_BASE + ordinal)?.name;
    Some(Asked::Other(name, OTHERS.iter().find(|x| x.0 == name).map_or("", |x| x.1)))
}

impl Asked {
    /// Each argument's kind, as in [`OTHERS`].
    fn kinds(&self) -> Vec<u8> {
        match self {
            Asked::Other(_, kinds) => kinds.as_bytes().to_vec(),
            Asked::Gl(c) => kinds_of(c),
        }
    }
}

/// The kinds of a `gl` call's arguments, as in [`OTHERS`].
pub(super) fn kinds_of(c: &Call) -> Vec<u8> {
    c.params.iter().map(|p| match p {
        Param::Value(Ty::F32) => b'f',
        Param::Value(Ty::F64) => b'd',
        Param::Value(_) => b'i',
        _ => b'p',
    }).collect()
}

/// [`wide_arguments`] with the floating point registers asked for when a
/// call has such arguments.
pub(super) fn wide_arguments_of(kinds: &[u8], general: [u64; GENERAL], xsave: impl FnOnce() -> Option<Vec<u8>>, stack: impl Fn(usize) -> Option<u64>) -> Option<Vec<u64>> {
    let has_floats = kinds.iter().any(|k| matches!(k, b'f' | b'd'));
    let xsave = if has_floats { xsave().unwrap_or_default() } else { Vec::new() };
    wide_arguments(kinds, general, xsave.get(XMM0..).unwrap_or_default(), stack).map(|a| a[..kinds.len()].to_vec())
}

/// The floating point argument in register `i` (of [`XMMS`]) by what
/// `save_fpu_state` gave.
pub(super) fn register_double(xsave: &[u8], i: usize) -> Option<f64> {
    if i >= XMMS { return None; }
    xsave.get(XMM0 + i * XMM_SIZE..)?.first_chunk().map(|b| f64::from_le_bytes(*b))
}

/// The arguments on a 32-bit program's `stack`: a double takes two words.
fn narrow_arguments(kinds: &[u8], stack: &[u8]) -> Option<[u64; MAX_ARGS]> {
    let (mut args, mut rest) = ([0; MAX_ARGS], stack);
    for (arg, kind) in args.iter_mut().zip(kinds) {
        let (taken, after) = rest.split_at_checked(if *kind == b'd' { 8 } else { 4 })?;
        let mut word = [0; 8];
        word[..taken.len()].copy_from_slice(taken);
        (*arg, rest) = (u64::from_le_bytes(word), after);
    }
    Some(args)
}

/// The arguments of a WE call: the first six integers and eight floating
/// point ones are in registers, the rest on the stack in their order.
fn wide_arguments(kinds: &[u8], general: [u64; GENERAL], xmm: &[u8], stack: impl Fn(usize) -> Option<u64>) -> Option<[u64; MAX_ARGS]> {
    let mut general = general.into_iter();
    let mut floats = xmm.as_chunks::<XMM_SIZE>().0.iter().take(XMMS).map(|x| x.first_chunk().map_or(0, |b| u64::from_le_bytes(*b)));
    let (mut args, mut on_stack) = ([0; MAX_ARGS], 0..);
    for (arg, kind) in args.iter_mut().zip(kinds) {
        let register = if matches!(kind, b'f' | b'd') { floats.next() } else { general.next() };
        let v = match register { Some(v) => v, None => stack(on_stack.next()?)? };
        *arg = if *kind == b'f' { v & 0xFFFF_FFFF } else { v };
    }
    Some(args)
}

impl Loader {
    /// Call `ordinal` of a 32-bit program, whose return address is at `esp`.
    pub(super) fn opengl_narrow(&self, ordinal: u32, esp: u32) -> ApiResult {
        let Some(asked) = asked(ordinal) else { return ApiResult::Normal(0) };
        let kinds = asked.kinds();
        let bytes: usize = kinds.iter().map(|k| if *k == b'd' { 8 } else { 4 }).sum();
        let stack = if bytes == 0 { Some(Vec::new()) } else { self.read_bytes_at(GuestPtr::narrow(esp.wrapping_add(4)), bytes) };
        let Some(args) = stack.and_then(|s| narrow_arguments(&kinds, &s)) else { return ApiResult::Normal(0) };
        match self.opengl_run(ordinal, &asked, &args[..kinds.len()], false) {
            Ok(v) => ApiResult::Normal(v as u32),
            Err(chain) => ApiResult::CallChain(chain),
        }
    }

    /// Call `ordinal` of a WE program: RAX. `xsave`: its floating point
    /// registers, asked for when the call has such arguments.
    pub(super) fn opengl_wide(&self, ordinal: u32, general: [u64; GENERAL], xsave: impl FnOnce() -> Option<Vec<u8>>, stack: impl Fn(usize) -> Option<u64>) -> Result<u64, Box<CallChain>> {
        let Some(asked) = asked(ordinal) else { return Ok(0) };
        let kinds = asked.kinds();
        wide_arguments_of(&kinds, general, xsave, stack).map_or(Ok(0), |args| self.opengl_run(ordinal, &asked, &args, true))
    }

    /// What the call gives, or the calls into the program it makes first,
    /// after which it gives nothing.
    fn opengl_run(&self, ordinal: u32, asked: &Asked, args: &[u64], is_wide: bool) -> Result<u64, Box<CallChain>> {
        let program = Program { loader: self, is_wide };
        match asked {
            Asked::Gl(c) => {
                log::trace!("[gl] {}({args:x?})", c.name);
                let shown = {
                    let mut state = self.shared.opengl.lock_or_recover();
                    if matches!(ordinal, o::glViewport | o::glFlush | o::glFinish) { self.opengl_follow_window(&mut state); }
                    if matches!(ordinal, o::glFlush | o::glFinish) && let Some(p) = self.opengl_present(&mut state, None) { p } else {
                        return Ok(self.opengl_call(&mut state, c, args, program));
                    }
                };
                self.opengl_show(&shown);
                Ok(0)
            }
            Asked::Other(name, _) => {
                log::debug!("[gl] {name}({args:x?})");
                if name.starts_with("pgl") { return Ok(self.pgl_call(name, args, program)); }
                let (value, chain) = self.glu_call(name, args, program);
                chain.map_or(Ok(value), |c| Err(Box::new(c)))
            }
        }
    }

    /// `text` in the program's memory, for as long as it runs.
    pub(super) fn opengl_text(&self, state: &mut OpenGl, text: Vec<u8>) -> u64 {
        if let Some(&at) = state.strings.get(&text) { return u64::from(at); }
        let mut bytes = text.clone();
        bytes.push(0);
        let Some(at) = self.opengl_keep(&bytes) else { return 0 };
        state.strings.insert(text, at);
        u64::from(at)
    }

    /// `bytes` in memory of Warpine's in the program.
    pub(super) fn opengl_keep(&self, bytes: &[u8]) -> Option<u32> {
        let at = self.alloc_for_warpine(bytes.len() as u32)?;
        self.write_bytes_at(GuestPtr::narrow(at), bytes).map(|()| at)
    }

    /// A `gl` call; without a current context it does nothing.
    fn opengl_call(&self, state: &mut OpenGl, c: &'static Call, a: &[u64], program: Program) -> u64 {
        if c.ordinal == o::glGetString {
            let Some(cx) = state.context() else { return 0 };
            let text = cx.ask(Message::of_words(c.ordinal, &[a[0] as u32])).filter(|r| r.answer.value != 0).and_then(|r| cx.outputs(&r));
            return text.map_or(0, |t| self.opengl_text(state, t));
        }
        let Some(cx) = state.context() else { return 0 };
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        match c.ordinal {
            o::glGetError => {
                if cx.error != 0 { return u64::from(std::mem::take(&mut cx.error)); }
                return cx.ask(Message::new(c.ordinal)).map_or(0, |r| r.answer.value);
            }
            o::glVertexPointer => cx.set_array(Kind::Vertex, word(0), word(1), word(2), a[3]),
            o::glNormalPointer => cx.set_array(Kind::Normal, 3, word(0), word(1), a[2]),
            o::glColorPointer => cx.set_array(Kind::Color, word(0), word(1), word(2), a[3]),
            o::glIndexPointer => cx.set_array(Kind::Index, 1, word(0), word(1), a[2]),
            o::glTexCoordPointer => cx.set_array(Kind::TexCoord, word(0), word(1), word(2), a[3]),
            o::glEdgeFlagPointer => cx.set_array(Kind::EdgeFlag, 1, UNSIGNED_BYTE, word(0), a[1]),
            o::glInterleavedArrays => cx.set_interleaved(word(0), word(1), a[2]),
            o::glEnableClientState | o::glDisableClientState => match cx.client.arrays.get_mut(word(0).wrapping_sub(VERTEX_ARRAY) as usize) {
                Some(array) => array.is_on = c.ordinal == o::glEnableClientState,
                None => cx.fail(INVALID_ENUM),
            },
            o::glIsEnabled if (VERTEX_ARRAY..VERTEX_ARRAY + 6).contains(&word(0)) => return u64::from(cx.client.arrays[(word(0) - VERTEX_ARRAY) as usize].is_on),
            o::glGetPointerv => {
                let Some(at) = cx.pointer(word(0)) else { cx.fail(INVALID_ENUM); return 0 };
                program.write(a[1], &at.to_le_bytes()[..if program.is_wide { 8 } else { 4 }]);
            }
            o::glPixelStorei => cx.pixel_store(word(0), i64::from(word(1) as i32)),
            o::glPixelStoref => cx.pixel_store(word(0), f32::from_bits(word(1)).round() as i64),
            o::glPushClientAttrib => {
                if cx.kept.len() >= MAX_CLIENT_ATTRIB_STACK { cx.fail(STACK_OVERFLOW) } else { cx.kept.push((word(0), cx.client.clone())) }
            }
            o::glPopClientAttrib => match cx.kept.pop() {
                None => cx.fail(STACK_UNDERFLOW),
                Some((parts, was)) => {
                    if parts & CLIENT_PIXEL_STORE_BIT != 0 { (cx.client.pack, cx.client.unpack) = (was.pack, was.unpack); }
                    if parts & CLIENT_VERTEX_ARRAY_BIT != 0 { cx.client.arrays = was.arrays; }
                }
            },
            o::glEnable | o::glDisable if !sizes::can_be_enabled(word(0)) => cx.fail(INVALID_ENUM),
            o::glArrayElement => cx.array_element(word(0), program),
            o::glDrawArrays => {
                let (first, n) = (word(1) as i32, word(2) as i32);
                if word(0) >= MODES { cx.fail(INVALID_ENUM) } else if first < 0 || n < 0 { cx.fail(INVALID_VALUE) } else {
                    cx.draw(word(0), first as u32, n as u32, None, program);
                }
            }
            o::glDrawElements => cx.draw_elements(word(0), word(1) as i32, word(2), a[3], program),
            o::glSelectBuffer | o::glFeedbackBuffer => {
                const VALUE: usize = 4;
                if sizes::count(a[0]) > MAX_DATA / VALUE { cx.fail(OUT_OF_MEMORY); return 0; }
                let mut m = Message::new(c.ordinal);
                for (p, &v) in c.params.iter().zip(a) { if let Param::Value(ty) = p { m.value(*ty, v); } }
                // (While one is written to, the driver takes no other.)
                if cx.ask(m).is_some_and(|r| r.answer.value != 0) {
                    *(if c.ordinal == o::glSelectBuffer { &mut cx.selection } else { &mut cx.feedback }) = a[a.len() - 1];
                }
            }
            o::glRenderMode => {
                let Some(reply) = cx.ask(Message::of_words(c.ordinal, &[word(0)])) else { return 0 };
                if let Some((was, left)) = cx.outputs(&reply).as_deref().and_then(<[u8]>::split_first_chunk::<4>) {
                    program.write(if u32::from_le_bytes(*was) == FEEDBACK { cx.feedback } else { cx.selection }, left);
                }
                return reply.answer.value;
            }
            _ => {
                if matches!(c.ordinal, o::glBegin | o::glEnd) { cx.is_begun = c.ordinal == o::glBegin; }
                if c.ordinal == o::glDrawBuffer && !matches!(word(0), 0 | 0x0402 | 0x0405) { cx.shows_front = true; }
                if let Some(ty) = gl::server::answers_in(c.ordinal) && let Some(v) = cx.own_value(word(0)) {
                    program.write(a[1], &as_type(v, ty));
                    return 0;
                }
                return cx.send(c, a, program);
            }
        }
        0
    }
}

/// The program that calls: its memory.
#[derive(Clone, Copy)]
pub(super) struct Program<'a> {
    pub(super) loader: &'a Loader,
    pub(super) is_wide: bool,
}

impl Program<'_> {
    pub(super) fn at(&self, address: u64) -> GuestPtr { if self.is_wide { GuestPtr::wide(address) } else { GuestPtr::narrow(address as u32) } }

    /// (Nothing is read of a null pointer, however little is asked for.)
    pub(super) fn read(&self, address: u64, len: usize) -> Option<Vec<u8>> {
        if len > MAX_DATA || address == 0 { return None; }
        if len == 0 { return Some(Vec::new()); }
        self.loader.read_bytes_at(self.at(address), len)
    }

    /// The string at `address`, without its zero.
    pub(super) fn text(&self, address: u64) -> Option<Vec<u8>> {
        const PIECE: u64 = 256;
        let mut all = Vec::new();
        while all.len() < MAX_DATA {
            let at = address.checked_add(all.len() as u64)?;
            // (Not into the next page, which may be no memory.)
            let piece = self.read(at, (PIECE - at % PIECE) as usize)?;
            if let Some(end) = piece.iter().position(|&b| b == 0) {
                all.extend(&piece[..end]);
                return Some(all);
            }
            all.extend(piece);
        }
        None
    }

    /// The `n` pointers at `address`.
    pub(super) fn pointers(&self, address: u64, n: usize) -> Option<Vec<u64>> {
        let bytes = self.read(address, n.checked_mul(8)?)?;
        Some(bytes.as_chunks().0.iter().map(|b| u64::from_le_bytes(*b)).collect())
    }

    /// (A null pointer takes nothing.)
    pub(super) fn write(&self, address: u64, bytes: &[u8]) {
        if address == 0 || bytes.is_empty() { return; }
        if self.loader.write_bytes_at(self.at(address), bytes).is_none() { log::warn!("[gl] {} bytes cannot be written at {address:#x}", bytes.len()); }
    }
}

/// `v` as `glGet` gives it in `ty`.
fn as_type(v: u32, ty: Ty) -> Vec<u8> {
    match ty {
        Ty::U8 => vec![u8::from(v != 0)],
        Ty::F32 => (v as f32).to_le_bytes().to_vec(),
        Ty::F64 => f64::from(v).to_le_bytes().to_vec(),
        _ => v.to_le_bytes().to_vec(),
    }
}

/// The `gl` call that gives one element of an array to a vertex.
fn element_call(kind: Kind, size: u32, ty: u32) -> Option<&'static Call> {
    let letter = match ty { 0x1400 => "b", UNSIGNED_BYTE => "ub", 0x1402 => "s", 0x1403 => "us", 0x1404 => "i", 0x1405 => "ui", FLOAT => "f", 0x140A => "d", _ => return None };
    let name = match kind {
        Kind::Vertex => format!("glVertex{size}{letter}v"),
        Kind::Normal => format!("glNormal3{letter}v"),
        Kind::Color => format!("glColor{size}{letter}v"),
        Kind::Index => format!("glIndex{letter}v"),
        Kind::TexCoord => format!("glTexCoord{size}{letter}v"),
        Kind::EdgeFlag => "glEdgeFlagv".into(),
    };
    CALLS.iter().find(|c| c.name == name)
}

/// A picture's format, type, width and height among a call's arguments,
/// and its pointer's place.
fn picture_of(ordinal: u32, a: &[u64]) -> Option<([u32; 4], usize)> {
    let of = |i: usize| a.get(i).map_or(0, |&v| v as u32);
    Some(match ordinal {
        o::glBitmap => ([COLOR_INDEX, BITMAP, of(0), of(1)], 6),
        o::glPolygonStipple | o::glGetPolygonStipple => ([COLOR_INDEX, BITMAP, 32, 32], 0),
        o::glDrawPixels => ([of(2), of(3), of(0), of(1)], 4),
        o::glReadPixels => ([of(4), of(5), of(2), of(3)], 6),
        o::glTexImage1D => ([of(5), of(6), of(3), 1], 7),
        o::glTexImage2D => ([of(6), of(7), of(3), of(4)], 8),
        o::glTexSubImage1D => ([of(4), of(5), of(3), 1], 6),
        o::glTexSubImage2D => ([of(6), of(7), of(4), of(5)], 8),
        _ => return None,
    })
}

impl Context {
    /// Send a call as the tables have it, with what its pointers name.
    fn send(&mut self, c: &'static Call, a: &[u64], program: Program) -> u64 {
        let picture = picture_of(c.ordinal, a);
        let place = match picture {
            Some(([format, ty, w, h], _)) => {
                let (Some(width), Some(height)) = (size(w), size(h)) else { self.fail(INVALID_VALUE); return 0 };
                let store = if c.params.iter().any(|p| matches!(p, Param::Out(..))) { self.client.pack } else { self.client.unpack };
                let Some(place) = store.place(format, ty, width, height) else {
                    let is_known = sizes::image(format, ty, 1, 1).is_some();
                    self.fail(if is_known { OUT_OF_MEMORY } else { INVALID_ENUM });
                    return 0;
                };
                Some((store, place, width))
            }
            None => None,
        };
        let mut m = Message::new(c.ordinal);
        let points = matches!(c.ordinal, o::glMap1f | o::glMap1d | o::glMap2f | o::glMap2d);
        let mut args = a.to_vec();
        let points = if points { match self.points(c, &mut args, program) { Some(p) => Some(p), None => return 0 } } else { None };
        // The values are first in every call but `glPolygonStipple`, which
        // has none, and `glAreTexturesResident`, whose data is last.
        for (p, &v) in c.params.iter().zip(&args) { if let Param::Value(ty) = p { m.value(*ty, v); } }
        for (i, p) in c.params.iter().enumerate() {
            let Param::In(..) = p else { continue };
            if let Some(points) = &points { m.data(Some(points)); continue; }
            if let Some((store, place, _)) = &place {
                if a[i] == 0 {
                    if !sizes::may_be_null(c.ordinal, &args) { return self.unreadable(c); }
                    m.data(None);
                    continue;
                }
                let Some(span) = program.read(a[i].wrapping_add(place.start as u64), place.span()) else { return self.unreadable(c) };
                if place.is_whole() && !store.swap_bytes { m.data(Some(&span)) } else { m.data(Some(&store.unpack(place, &span))) }
                continue;
            }
            let Some(n) = sizes::bytes(c, i, &args) else {
                self.fail(INVALID_ENUM);
                return 0;
            };
            let Some(data) = program.read(a[i], n) else { return self.unreadable(c) };
            m.data(Some(&data));
        }
        if c.is_silent() && c.ordinal != o::glFinish {
            self.queue(m);
            return 0;
        }
        let Some(reply) = self.ask(m) else { return 0 };
        let Some(i) = c.params.iter().position(|p| matches!(p, Param::Out(..))) else { return reply.answer.value };
        // (The answer says which are not resident only when not all are.)
        if c.ordinal == o::glAreTexturesResident && reply.answer.value != 0 { return reply.answer.value; }
        let Some(outputs) = self.outputs(&reply) else { return 0 };
        if c.ordinal == o::glGetTexImage {
            self.put_level(a, &outputs, program);
        } else if let Some((store, place, width)) = place {
            put_picture(&store, &place, width, &outputs, a[i], program);
        } else {
            program.write(a[i], &outputs);
        }
        reply.answer.value
    }

    /// A pointer that is no memory: the call is not made.
    fn unreadable(&self, c: &Call) -> u64 {
        log::warn!("[gl] {}: what it points at cannot be read", c.name);
        0
    }

    /// `glGetTexImage`'s answer: the level's width, height and picture.
    fn put_level(&self, a: &[u64], outputs: &[u8], program: Program) {
        let Some((head, tight)) = outputs.split_first_chunk::<8>() else { return };
        let [w, h] = [0, 4].map(|i| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]) as usize);
        self.put(a[2] as u32, a[3] as u32, w, h, tight, a[4], program);
    }

    /// Give the program a picture, tightly packed here, at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn put(&self, format: u32, ty: u32, w: usize, h: usize, tight: &[u8], at: u64, program: Program) {
        let store = self.client.pack;
        if let Some(place) = store.place(format, ty, w, h) { put_picture(&store, &place, w, tight, at, program); }
    }

    /// An evaluator's control points, tightly packed; `args` then says so.
    fn points(&mut self, c: &Call, args: &mut [u64], program: Program) -> Option<Vec<u8>> {
        let bytes = match c.params.last()? { Param::In(ty, _) => ty.size(), _ => return None };
        let Some(values) = sizes::control_point(args[0] as u32) else { self.fail(INVALID_ENUM); return None };
        // The strides' and orders' places.
        let dimensions: &[(usize, usize)] = if c.params.len() > 6 { &[(3, 4), (7, 8)] } else { &[(3, 4)] };
        const MAX_ORDER: usize = 1024;
        let mut steps = [(0, 1); 2];
        for (step, &(stride, order)) in steps.iter_mut().zip(dimensions) {
            let (s, n) = (sizes::count(args[stride]), sizes::count(args[order]));
            if s < values || n == 0 || n > MAX_ORDER { self.fail(INVALID_VALUE); return None; }
            *step = (s, n);
        }
        let ([(us, un), (vs, vn)], at) = (steps, *args.last()?);
        let mut all = Vec::with_capacity(un * vn * values * bytes);
        for u in 0..un {
            for v in 0..vn {
                let Some(point) = program.read(at.wrapping_add(((u * us + v * vs) * bytes) as u64), values * bytes) else { self.unreadable(c); return None };
                all.extend(point);
            }
        }
        // Along v they follow each other, along u a whole row.
        if dimensions.len() == 2 { (args[3], args[7]) = ((vn * values) as u64, values as u64) } else { args[3] = values as u64 }
        Some(all)
    }

    fn set_array(&mut self, kind: Kind, size: u32, ty: u32, stride: u32, at: u64) {
        if wire::element(kind, size, ty).is_none() || stride as i32 >= 0 && stride > i32::MAX as u32 {
            // A size that would do with another type, or none.
            let any = [UNSIGNED_BYTE, FLOAT].iter().any(|&t| wire::element(kind, size, t).is_some());
            return self.fail(if any { INVALID_ENUM } else { INVALID_VALUE });
        }
        if (stride as i32) < 0 { return self.fail(INVALID_VALUE); }
        let array = &mut self.client.arrays[place(kind)];
        *array = Array { is_on: array.is_on, size, ty, stride, at };
    }

    /// `glInterleavedArrays`, by the specification's table 2.5.
    fn set_interleaved(&mut self, format: u32, stride: u32, at: u64) {
        const F: u32 = 4;
        // The size of the texture coordinates, the colour (its type and
        // size), the normal, and the vertex.
        let (texture, color, normal, vertex) = match format {
            0x2A20 => (0, None, false, 2),
            0x2A21 => (0, None, false, 3),
            0x2A22 => (0, Some((UNSIGNED_BYTE, 4)), false, 2),
            0x2A23 => (0, Some((UNSIGNED_BYTE, 4)), false, 3),
            0x2A24 => (0, Some((FLOAT, 3)), false, 3),
            0x2A25 => (0, None, true, 3),
            0x2A26 => (0, Some((FLOAT, 4)), true, 3),
            0x2A27 => (2, None, false, 3),
            0x2A28 => (4, None, false, 4),
            0x2A29 => (2, Some((UNSIGNED_BYTE, 4)), false, 3),
            0x2A2A => (2, Some((FLOAT, 3)), false, 3),
            0x2A2B => (2, None, true, 3),
            0x2A2C => (2, Some((FLOAT, 4)), true, 3),
            0x2A2D => (4, Some((FLOAT, 4)), true, 4),
            _ => return self.fail(INVALID_ENUM),
        };
        if (stride as i32) < 0 { return self.fail(INVALID_VALUE); }
        let parts = [
            (Kind::TexCoord, texture, FLOAT, texture * F),
            (Kind::Color, color.map_or(0, |c| c.1), color.map_or(0, |c| c.0), color.map_or(0, |(ty, n)| if ty == UNSIGNED_BYTE { F } else { n * F })),
            (Kind::Normal, if normal { 3 } else { 0 }, FLOAT, if normal { 3 * F } else { 0 }),
            (Kind::Vertex, vertex, FLOAT, vertex * F),
        ];
        let whole: u32 = parts.iter().map(|p| p.3).sum();
        let stride = if stride == 0 { whole } else { stride };
        for kind in [Kind::EdgeFlag, Kind::Index] { self.client.arrays[place(kind)].is_on = false; }
        let mut at = at;
        for (kind, size, ty, bytes) in parts {
            let array = &mut self.client.arrays[place(kind)];
            if size == 0 { array.is_on = false; continue; }
            *array = Array { is_on: true, size, ty, stride, at };
            at = at.wrapping_add(u64::from(bytes));
        }
    }

    fn pointer(&self, name: u32) -> Option<u64> {
        match name {
            FEEDBACK_BUFFER_POINTER => Some(self.feedback),
            SELECTION_BUFFER_POINTER => Some(self.selection),
            _ => self.client.arrays.get(name.wrapping_sub(VERTEX_ARRAY_POINTER) as usize).map(|a| a.at),
        }
    }

    fn pixel_store(&mut self, name: u32, value: i64) {
        // GL_UNPACK_SWAP_BYTES to _ALIGNMENT, and GL_PACK_'s.
        let store = match name { 0x0CF0..=0x0CF5 => &mut self.client.unpack, 0x0D00..=0x0D05 => &mut self.client.pack, _ => return self.fail(INVALID_ENUM) };
        let size = i32::try_from(value).ok().and_then(|v| u32::try_from(v).ok());
        match (name & 0xF, size) {
            (0, _) => store.swap_bytes = value != 0,
            (1, _) => store.lsb_first = value != 0,
            (2, Some(v)) => store.row_length = v,
            (3, Some(v)) => store.skip_rows = v,
            (4, Some(v)) => store.skip_pixels = v,
            (5, Some(v @ (1 | 2 | 4 | 8))) => store.alignment = v,
            _ => self.fail(INVALID_VALUE),
        }
    }

    /// A state variable that this side has.
    fn own_value(&self, name: u32) -> Option<u32> {
        let of = |s: &Store, i: u32| Some([u32::from(s.swap_bytes), u32::from(s.lsb_first), s.row_length, s.skip_rows, s.skip_pixels, s.alignment][i as usize]);
        let a = |k: Kind| &self.client.arrays[place(k)];
        match name {
            0x0CF0..=0x0CF5 => of(&self.client.unpack, name - 0x0CF0),
            0x0D00..=0x0D05 => of(&self.client.pack, name - 0x0D00),
            0x0BB1 => Some(self.kept.len() as u32),
            0x0D3B => Some(MAX_CLIENT_ATTRIB_STACK as u32),
            0x8074..=0x8079 => Some(u32::from(self.client.arrays[(name - VERTEX_ARRAY) as usize].is_on)),
            0x807A => Some(a(Kind::Vertex).size),
            0x807B => Some(a(Kind::Vertex).ty),
            0x807C => Some(a(Kind::Vertex).stride),
            0x807E => Some(a(Kind::Normal).ty),
            0x807F => Some(a(Kind::Normal).stride),
            0x8081 => Some(a(Kind::Color).size),
            0x8082 => Some(a(Kind::Color).ty),
            0x8083 => Some(a(Kind::Color).stride),
            0x8085 => Some(a(Kind::Index).ty),
            0x8086 => Some(a(Kind::Index).stride),
            0x8088 => Some(a(Kind::TexCoord).size),
            0x8089 => Some(a(Kind::TexCoord).ty),
            0x808A => Some(a(Kind::TexCoord).stride),
            0x808C => Some(a(Kind::EdgeFlag).stride),
            _ => None,
        }
    }

    /// `glArrayElement`: a call for each array, the vertex' last.
    fn array_element(&mut self, i: u32, program: Program) {
        if (i as i32) < 0 { return self.fail(INVALID_VALUE); }
        for kind in KINDS {
            let array = self.client.arrays[place(kind)];
            if !array.is_on { continue; }
            let (Some(c), Some(data)) = (element_call(kind, array.size, array.ty), array.read(kind, i, 1, program)) else { continue };
            let mut m = Message::new(c.ordinal);
            m.data(Some(&data));
            self.queue(m);
        }
    }

    /// Draw `n` vertices from `first` on, or those of `indices`, which are
    /// told from `first` on.
    fn draw(&mut self, mode: u32, first: u32, n: u32, indices: Option<&[u32]>, program: Program) {
        // (Without a vertex array there is nothing to draw.)
        if n == 0 || !self.client.arrays[place(Kind::Vertex)].is_on { return; }
        let mut arrays = Vec::new();
        for (kind, array) in IN_ORDER.iter().zip(self.client.arrays).filter(|(_, a)| a.is_on) {
            let Some(data) = array.read(*kind, first, n, program) else {
                log::warn!("[gl] a draw's {kind:?} array cannot be read");
                return;
            };
            arrays.push((*kind, array.size, array.ty, data));
        }
        let of_indices = indices.map_or(0, std::mem::size_of_val);
        if arrays.iter().map(|a| a.3.len()).sum::<usize>() + of_indices > MAX_DATA { return self.fail(OUT_OF_MEMORY); }
        self.queue(Draw::message(mode, n, indices, &arrays));
    }

    fn draw_elements(&mut self, mode: u32, n: i32, ty: u32, at: u64, program: Program) {
        let Ok(count) = usize::try_from(n) else { return self.fail(INVALID_VALUE) };
        let size = match ty { UNSIGNED_BYTE => 1, 0x1403 => 2, 0x1405 => 4, _ => return self.fail(INVALID_ENUM) };
        if mode >= MODES { return self.fail(INVALID_ENUM); }
        if count == 0 { return; }
        let Some(bytes) = count.checked_mul(size).and_then(|n| program.read(at, n)) else {
            log::warn!("[gl] glDrawElements: its indices cannot be read");
            return;
        };
        let mut indices: Vec<u32> = bytes.chunks_exact(size).map(|b| b.iter().rev().fold(0, |v, &b| v << 8 | u32::from(b))).collect();
        let (first, last) = indices.iter().fold((u32::MAX, 0), |(lo, hi), &i| (lo.min(i), hi.max(i)));
        for i in &mut indices { *i -= first; }
        // (An index that is no vertex of the program's cannot be read.)
        let Some(vertices) = (last - first).checked_add(1) else { return self.fail(OUT_OF_MEMORY) };
        self.draw(mode, first, vertices, Some(&indices), program);
    }
}

/// An array's place in [`IN_ORDER`].
fn place(kind: Kind) -> usize { IN_ORDER.iter().position(|&k| k == kind).unwrap_or(0) }

/// A width or height; `None` for a negative one.
fn size(v: u32) -> Option<usize> { i32::try_from(v).ok().map(|v| v as usize) }

/// Write a picture where the program's `glPixelStore` has it, and nothing
/// beside it.
fn put_picture(store: &Store, place: &crate::gpu::gl::pixels::Place, width: usize, tight: &[u8], at: u64, program: Program) {
    if at == 0 || tight.is_empty() { return; }
    let at = at.wrapping_add(place.start as u64);
    if place.is_whole() && !store.swap_bytes { return program.write(at, tight); }
    let Some(mut span) = program.read(at, place.span()) else {
        log::warn!("[gl] a picture cannot be written at {at:#x}");
        return;
    };
    store.pack(place, width, tight, &mut span);
    program.write(at, &span);
}

impl Array {
    /// `n` elements from `first` on, tightly packed.
    fn read(&self, kind: Kind, first: u32, n: u32, program: Program) -> Option<Vec<u8>> {
        let element = wire::element(kind, self.size, self.ty)?;
        let stride = if self.stride == 0 { element } else { self.stride as usize };
        let at = self.at.checked_add((first as u64).checked_mul(stride as u64)?)?;
        let span = (n as usize).checked_sub(1)?.checked_mul(stride)?.checked_add(element)?;
        let there = program.read(at, span)?;
        // (Elements may overlap: a stride may be shorter than they are.)
        Some(if stride == element { there } else { (0..n as usize).flat_map(|i| &there[i * stride..][..element]).copied().collect() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every call's arguments take as much of a 32-bit program's stack as
    /// its row in the registry says.
    #[test]
    fn arguments_are_as_the_registry_has_them() {
        for e in super::super::api_registry::all().iter().filter(|e| e.module == "OPENGL") {
            let asked = asked(e.ordinal - OPENGL_BASE).unwrap();
            if let Asked::Other(name, _) = asked && !OTHERS.iter().any(|x| x.0 == name) { continue; }
            let kinds = asked.kinds();
            assert!(kinds.len() <= MAX_ARGS, "{}", e.name);
            assert_eq!(kinds.iter().map(|k| if *k == b'd' { 2 } else { 1 }).sum::<usize>(), usize::from(e.argc), "{}", e.name);
        }
        for (name, _) in OTHERS { assert!(super::super::api_registry::find_by_module_and_name("OPENGL", name).is_some(), "{name}"); }
    }

    #[test]
    fn arguments_are_read_at_both_widths() {
        let stack: Vec<u8> = [&7u32.to_le_bytes()[..], &1.5f64.to_le_bytes(), &2.5f32.to_le_bytes()].concat();
        let args = narrow_arguments(b"idf", &stack).unwrap();
        assert_eq!(args[..3], [7, 1.5f64.to_bits(), u64::from(2.5f32.to_bits())]);
        assert!(narrow_arguments(b"idfi", &stack).is_none());

        // Nine doubles and seven integers: the last of each on the stack, in
        // the order of the arguments.
        let xmm: Vec<u8> = (0..8).flat_map(|i| [f64::from(i).to_bits(), u64::MAX]).flat_map(u64::to_le_bytes).collect();
        let on_stack = [8.0f64.to_bits(), 16];
        let args = wide_arguments(b"dddddddddp", [10; 6], &xmm, |i| on_stack.get(i).copied()).unwrap();
        assert_eq!((args[7], args[8], args[9]), (7.0f64.to_bits(), 8.0f64.to_bits(), 10));
        let args = wide_arguments(b"iiiiiii", [10, 11, 12, 13, 14, 15], &[], |i| on_stack.get(i + 1).copied()).unwrap();
        assert_eq!(args[5..7], [15, 16]);
        assert_eq!(wide_arguments(b"f", [0; 6], &[0xFF; 16], |_| None).unwrap()[0], 0xFFFF_FFFF);
    }

    /// A context whose process is gone: what it is asked shows in what it
    /// keeps.
    fn context() -> Context { Context::new(Arc::new(GpuLink::closed()), true, true) }

    #[test]
    fn client_state_is_kept_here() {
        let mut c = context();
        c.pixel_store(0x0CF5, 3);
        assert_eq!((c.error, c.own_value(0x0CF5)), (INVALID_VALUE, Some(4)));
        c.pixel_store(0x0CF5, 1);
        c.pixel_store(0x0D02, 17);
        c.pixel_store(0x0D01, 5);
        assert_eq!([0x0CF5, 0x0D05, 0x0D02, 0x0D01].map(|n| c.own_value(n)), [Some(1), Some(4), Some(17), Some(1)]);
        c.error = 0;
        c.set_array(Kind::Vertex, 5, FLOAT, 0, 1);
        assert_eq!(std::mem::take(&mut c.error), INVALID_VALUE);
        c.set_array(Kind::Vertex, 3, UNSIGNED_BYTE, 0, 1);
        assert_eq!(std::mem::take(&mut c.error), INVALID_ENUM);
        c.set_array(Kind::Color, 4, UNSIGNED_BYTE, u32::MAX, 1);
        assert_eq!(std::mem::take(&mut c.error), INVALID_VALUE);
        c.set_interleaved(0x2A2C, 0, 1000); // GL_T2F_C4F_N3F_V3F
        assert_eq!(c.client.arrays[place(Kind::Normal)], Array { is_on: true, size: 3, ty: FLOAT, stride: 48, at: 1024 });
        assert_eq!([0x8090, 0x808E, 0x8092].map(|n| c.pointer(n)), [Some(1008), Some(1036), Some(1000)]);
        assert!(!c.client.arrays[place(Kind::EdgeFlag)].is_on && c.error == 0);
        c.set_interleaved(0x2A29, 0, 0); // GL_T2F_C4UB_V3F
        assert_eq!((c.client.arrays[0].at, c.client.arrays[0].stride), (12, 24));
    }

    #[test]
    fn every_array_has_its_calls() {
        for (kind, sizes) in [(Kind::Vertex, 2..=4), (Kind::Normal, 3..=3), (Kind::Color, 3..=4), (Kind::Index, 1..=1), (Kind::TexCoord, 1..=4), (Kind::EdgeFlag, 1..=1)] {
            for size in sizes {
                for ty in (0x1400..=0x1406).chain([0x140A]).filter(|&ty| wire::element(kind, size, ty).is_some()) {
                    let c = element_call(kind, size, ty).unwrap_or_else(|| panic!("{kind:?} {size} {ty:#x}"));
                    assert_eq!(sizes::bytes(c, 0, &[0]), wire::element(kind, size, ty), "{}", c.name);
                }
            }
        }
    }
}
