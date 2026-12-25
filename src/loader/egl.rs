// SPDX-License-Identifier: GPL-3.0-or-later
//
// EGL 1.5 for WE programs (ADR-0217): one display, PM windows and surfaces
// without one, OpenGL ES contexts. The objects are kept here; their
// counterparts are in the program's graphics process (`gpu/gles`).
//
// A context is current to a thread. The graphics process runs all of them on
// one, so it is told whose follows before the calls of another thread than
// the last (`Es::enter`).
//
// When the graphics process is lost, so are its contexts: calls say
// `EGL_CONTEXT_LOST`, and the next `eglInitialize` begins with a new one.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::constants::{EGL_BASE, GLESV2_BASE, MAGIC_API_BASE};
use super::egl_configs::{choose, Config, CONFIG_ID, MOST_PERIODS, NONE};
use super::gles::Client;
use super::gles_map::Mapping;
use super::mutex_ext::MutexExt;
use super::opengl::{ask, kinds_of, outputs, queue, wide_arguments_of, OpenGl, Program, GENERAL};
use super::opengl_pgl::{of_buffers, Present};
use super::Loader;
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};
use crate::gpu::client::GpuLink;
use crate::gpu::gles::host::CONFIG_WORDS;
use crate::gpu::gles::tables::{o, CALLS};
use crate::gpu::gles::{self, message, own, words};

/// The one display.
const DISPLAY: u64 = 1;
const TRUE: u64 = 1;

const EGL_SUCCESS: u32 = 0x3000;
const NOT_INITIALIZED: u32 = 0x3001;
const BAD_ACCESS: u32 = 0x3002;
const BAD_ALLOC: u32 = 0x3003;
const BAD_ATTRIBUTE: u32 = 0x3004;
const BAD_CONFIG: u32 = 0x3005;
const BAD_CONTEXT: u32 = 0x3006;
const BAD_DISPLAY: u32 = 0x3008;
const BAD_MATCH: u32 = 0x3009;
const BAD_NATIVE_PIXMAP: u32 = 0x300A;
const BAD_NATIVE_WINDOW: u32 = 0x300B;
const BAD_PARAMETER: u32 = 0x300C;
const BAD_SURFACE: u32 = 0x300D;
const CONTEXT_LOST: u32 = 0x300E;

const OPENGL_ES_API: u32 = 0x30A0;
const VERSION_TEXT: &str = "1.5 Warpine";
const CLIENT_EXTENSIONS: &str = "EGL_EXT_client_extensions EGL_KHR_client_get_all_proc_addresses";
const DISPLAY_EXTENSIONS: &str = "EGL_KHR_create_context EGL_KHR_get_all_proc_addresses EGL_KHR_gl_colorspace EGL_KHR_surfaceless_context";
/// The most attributes a list has.
const MAX_ATTRIBUTES: usize = 64;
/// How long one question of `eglClientWaitSync`'s waits: other threads'
/// calls run in between.
const FLUSH_COMMANDS_BIT: u32 = 1;
pub(super) const WAIT_SLICE_NS: u64 = 10_000_000;

type Result<T> = std::result::Result<T, u32>;

/// A context, as the program's side has it.
pub(super) struct Context {
    pub(super) link: Arc<GpuLink>,
    config: i32,
    version: (u32, u32),
    /// The first of those it shares its objects with.
    pub(super) family: u32,
    /// It ends once it is current to no thread.
    is_dying: bool,
    pub(super) client: Client,
}

struct Surface {
    link: Arc<GpuLink>,
    config: i32,
    size: (u32, u32),
    is_srgb: bool,
    is_dying: bool,
    window: Option<Window>,
}

/// A surface's window.
struct Window {
    hwnd: u32,
    picture: Arc<SharedPixmap>,
    due: Arc<Mutex<Instant>>,
    /// `eglSwapInterval`.
    periods: u32,
    /// Whether nothing was drawn since the last picture: the surface may
    /// still take the window's size.
    is_fresh: bool,
}

/// A thread's current context, what it draws into and what it reads from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Current { context: u32, draw: u32, read: u32 }

#[derive(Default)]
struct Thread {
    /// The last call's; `None`: it did well.
    error: Option<u32>,
    current: Option<Current>,
}

/// The display once it is initialized.
struct Display { link: Arc<GpuLink>, configs: Vec<Config> }

/// A process' EGL and OpenGL ES.
#[derive(Default)]
pub(super) struct Es {
    display: Option<Display>,
    contexts: HashMap<u32, Context>,
    surfaces: HashMap<u32, Surface>,
    syncs: HashSet<u32>,
    last: u32,
    threads: HashMap<u32, Thread>,
    /// What the graphics process has as current.
    told: Option<Current>,
    /// The mapped buffers, by the family of their context and their names.
    pub(super) mapped: HashMap<(u32, u32), Mapping>,
}

impl Es {
    /// The current context of a thread, whose calls the graphics process
    /// then takes for its.
    pub(super) fn enter(&mut self, vcpu: u32) -> Option<&mut Context> {
        let c = self.threads.get(&vcpu)?.current?;
        let context = self.contexts.get_mut(&c.context)?;
        if self.told != Some(c) {
            queue(&context.link, words(own::CURRENT, &[c.context, c.draw, c.read]));
            self.told = Some(c);
        }
        Some(context)
    }

    fn current(&self, vcpu: u32) -> Option<Current> { self.threads.get(&vcpu)?.current }

    /// A number for a new object.
    fn number(&mut self) -> Result<u32> {
        self.last = self.last.checked_add(1).ok_or(BAD_ALLOC)?;
        Ok(self.last)
    }

    /// The display's, for a call that names it.
    fn display(&self, display: u64) -> Result<&Display> {
        if display != DISPLAY { return Err(BAD_DISPLAY); }
        self.display.as_ref().ok_or(NOT_INITIALIZED)
    }

    fn context_named(&self, id: u64) -> Result<u32> { named(id, |i| self.contexts.get(&i).is_some_and(|c| !c.is_dying)).ok_or(BAD_CONTEXT) }
    fn surface_named(&self, id: u64) -> Result<u32> { named(id, |i| self.surfaces.get(&i).is_some_and(|s| !s.is_dying)).ok_or(BAD_SURFACE) }
    fn sync_named(&self, id: u64) -> Result<u32> { named(id, |i| self.syncs.contains(&i)).ok_or(BAD_PARAMETER) }

    /// Whether another thread than `vcpu` has what `is` says of its own.
    fn is_elsewhere(&self, vcpu: u32, is: impl Fn(&Current) -> bool) -> bool {
        self.threads.iter().any(|(&t, s)| t != vcpu && s.current.as_ref().is_some_and(&is))
    }

    /// End the objects that wait for it and are current to no thread:
    /// the contexts ended, with their families.
    fn sweep(&mut self) -> Vec<u32> {
        let used: Vec<Current> = self.threads.values().filter_map(|t| t.current).collect();
        let contexts: Vec<u32> = self.contexts.iter().filter(|(id, c)| c.is_dying && !used.iter().any(|u| u.context == **id)).map(|c| *c.0).collect();
        let surfaces: Vec<u32> = self.surfaces.iter().filter(|(id, s)| s.is_dying && !used.iter().any(|u| [u.draw, u.read].contains(id))).map(|s| *s.0).collect();
        let mut families = Vec::new();
        for id in contexts {
            let Some(c) = self.contexts.remove(&id) else { continue };
            queue(&c.link, words(own::END_CONTEXT, &[id]));
            if self.told.is_some_and(|t| t.context == id) { self.told = None; }
            if !self.contexts.values().any(|o| o.family == c.family) { families.push(c.family); }
        }
        for id in surfaces {
            let Some(s) = self.surfaces.remove(&id) else { continue };
            queue(&s.link, words(own::END_SURFACE, &[id]));
            if self.told.is_some_and(|t| [t.draw, t.read].contains(&id)) { self.told = None; }
        }
        families
    }

    /// Take a thread's context away, telling the graphics process, which
    /// flushes it then.
    fn release(&mut self, vcpu: u32) {
        let Some(was) = self.threads.get_mut(&vcpu).and_then(|t| t.current.take()) else { return };
        if self.told == Some(was) && let Some(c) = self.contexts.get(&was.context) {
            queue(&c.link, words(own::CURRENT, &[0; 3]));
            self.told = None;
        }
    }

    /// Something will be drawn into the thread's surface: from now on it
    /// keeps its size until the next picture.
    pub(super) fn drawn(&mut self, vcpu: u32) {
        let draw = self.current(vcpu).map_or(0, |c| c.draw);
        if let Some(w) = self.surfaces.get_mut(&draw).and_then(|s| s.window.as_mut()) { w.is_fresh = false; }
    }
}

/// The number a handle is, if `is` says it is one.
fn named(id: u64, is: impl Fn(u32) -> bool) -> Option<u32> { u32::try_from(id).ok().filter(|&i| i != 0 && is(i)) }

/// Whether this version of OpenGL ES is one there can be.
fn is_version(version: (u32, u32)) -> bool { matches!(version, (2, 0) | (3, 0..=2)) }

/// The program's address of the function `name`, or 0.
fn address_of(name: &[u8]) -> u64 {
    let is = |n: &str| n.as_bytes() == name;
    let ordinal = CALLS.iter().find(|c| is(c.name)).map(|c| GLESV2_BASE + c.ordinal)
        .or_else(|| (EGL_BASE..GLESV2_BASE).map_while(|n| super::api_registry::find(n + 1)).find(|e| is(e.name)).map(|e| e.ordinal));
    ordinal.map_or(0, |n| MAGIC_API_BASE + u64::from(n))
}

impl Loader {
    /// Call `ordinal` of EGL's or GLESV2's, by a WE program's thread: RAX.
    pub(super) fn egl_wide(&self, ordinal: u32, vcpu: u32, general: [u64; GENERAL], xsave: impl FnOnce() -> Option<Vec<u8>>, stack: impl Fn(usize) -> Option<u64>) -> u64 {
        if let Some((_, c)) = ordinal.checked_sub(GLESV2_BASE).and_then(gles::call) {
            return wide_arguments_of(&kinds_of(c), general, xsave, stack).map_or(0, |a| self.gles_call(vcpu, c, &a));
        }
        let Some(entry) = super::api_registry::find(ordinal) else { return 0 };
        let Some(args) = wide_arguments_of(&vec![b'i'; usize::from(entry.argc)], general, || None, stack) else { return 0 };
        log::debug!("[egl] {}({args:x?})", entry.name);
        self.egl_call(vcpu, entry.name, &args)
    }

    /// A thread has ended, and its context is current to none.
    pub(super) fn egl_thread_ended(&self, vcpu: u32) {
        let mut state = self.shared.opengl.lock_or_recover();
        if !state.es.threads.contains_key(&vcpu) { return; }
        state.es.release(vcpu);
        state.es.threads.remove(&vcpu);
        self.egl_sweep(&mut state.es);
    }

    fn egl_sweep(&self, es: &mut Es) { for family in es.sweep() { self.gles_forget_mapped(es, |f, _| f == family); } }

    fn egl_call(&self, vcpu: u32, name: &str, a: &[u64]) -> u64 {
        if name == "eglGetError" {
            let mut state = self.shared.opengl.lock_or_recover();
            return state.es.threads.get_mut(&vcpu).and_then(|t| t.error.take()).unwrap_or(EGL_SUCCESS).into();
        }
        let done = match name {
            // These wait, or show a picture, without the lock.
            "eglSwapBuffers" => self.egl_swap(vcpu, a).map(|shown| {
                if let Some(p) = shown { self.opengl_show(&p); }
                TRUE
            }),
            "eglClientWaitSync" => self.egl_wait(a),
            "eglWaitSync" => if a[2] as u32 != 0 { Err(BAD_PARAMETER) } else { self.egl_wait(&[a[0], a[1], FLUSH_COMMANDS_BIT.into(), u64::MAX]).map(|_| TRUE) },
            _ => self.egl_run(vcpu, &mut self.shared.opengl.lock_or_recover(), name, a),
        };
        let mut state = self.shared.opengl.lock_or_recover();
        state.es.threads.entry(vcpu).or_default().error = done.err();
        done.unwrap_or(0)
    }

    #[allow(clippy::too_many_lines)]
    fn egl_run(&self, vcpu: u32, state: &mut OpenGl, name: &str, a: &[u64]) -> Result<u64> {
        let program = Program { loader: self, is_wide: true };
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        let put = |at: u64, v: i32| program.write(at, &v.to_le_bytes());
        let es = &mut state.es;
        Ok(match name {
            "eglGetDisplay" => if a[0] == 0 { DISPLAY } else { 0 },
            // No platform has a name here but the default one.
            "eglGetPlatformDisplay" => return Err(BAD_PARAMETER),
            "eglInitialize" => {
                if a[0] != DISPLAY { return Err(BAD_DISPLAY); }
                self.egl_initialize(es)?;
                const VERSION: [i32; 2] = [1, 5];
                for (at, v) in a[1..3].iter().zip(VERSION) { put(*at, v); }
                TRUE
            }
            "eglTerminate" => {
                if a[0] != DISPLAY { return Err(BAD_DISPLAY); }
                self.egl_terminate(es);
                TRUE
            }
            "eglQueryString" => {
                const VENDOR: u32 = 0x3053;
                const VERSION: u32 = 0x3054;
                const EXTENSIONS: u32 = 0x3055;
                const CLIENT_APIS: u32 = 0x308D;
                let text = match (word(1), a[0]) {
                    (VERSION, 0) => VERSION_TEXT,
                    (EXTENSIONS, 0) => CLIENT_EXTENSIONS,
                    (name, display) => {
                        es.display(display)?;
                        match name { VENDOR => "Warpine", VERSION => VERSION_TEXT, EXTENSIONS => DISPLAY_EXTENSIONS, CLIENT_APIS => "OpenGL_ES", _ => return Err(BAD_PARAMETER) }
                    }
                };
                self.opengl_text(state, text.into())
            }
            "eglGetConfigs" | "eglChooseConfig" => {
                let configs = &es.display(a[0])?.configs;
                let is_choice = name == "eglChooseConfig";
                let [to, room, count] = if is_choice { [a[2], a[3], a[4]] } else { [a[1], a[2], a[3]] };
                if count == 0 { return Err(BAD_PARAMETER); }
                let all = if is_choice { choose(configs, &attributes(program, a[1], false)?).ok_or(BAD_ATTRIBUTE)? } else { (1..=configs.len() as i32).collect() };
                let n = if to == 0 { all.len() } else { all.len().min(usize::try_from(room as u32 as i32).unwrap_or(0)) };
                if to != 0 { program.write(to, &all[..n].iter().flat_map(|&c| (c as u64).to_le_bytes()).collect::<Vec<_>>()); }
                put(count, n as i32);
                TRUE
            }
            "eglGetConfigAttrib" => {
                let (id, config) = config(es.display(a[0])?, a[1])?;
                put(a[3], config.attribute(id, word(2) as i32).ok_or(BAD_ATTRIBUTE)?);
                TRUE
            }
            "eglCreateContext" => self.egl_create_context(es, a, &attributes(program, a[3], false)?)?,
            "eglDestroyContext" => {
                es.display(a[0])?;
                let id = es.context_named(a[1])?;
                if let Some(c) = es.contexts.get_mut(&id) { c.is_dying = true; }
                self.egl_sweep(es);
                TRUE
            }
            "eglCreateWindowSurface" => self.egl_create_surface(es, a, Some(word(2)), &attributes(program, a[3], false)?)?,
            "eglCreatePbufferSurface" => self.egl_create_surface(es, a, None, &attributes(program, a[2], false)?)?,
            "eglCreatePixmapSurface" | "eglCreatePlatformPixmapSurface" => {
                config(es.display(a[0])?, a[1])?;
                return Err(BAD_NATIVE_PIXMAP);
            }
            "eglCopyBuffers" => {
                es.display(a[0])?;
                es.surface_named(a[1])?;
                return Err(BAD_NATIVE_PIXMAP);
            }
            "eglDestroySurface" => {
                es.display(a[0])?;
                let id = es.surface_named(a[1])?;
                if let Some(s) = es.surfaces.get_mut(&id) { s.is_dying = true; }
                self.egl_sweep(es);
                TRUE
            }
            "eglQuerySurface" => {
                es.display(a[0])?;
                let id = es.surface_named(a[1])?;
                self.egl_follow_window(es, id);
                put(a[3], es.surfaces.get(&id).ok_or(BAD_SURFACE)?.attribute(word(2) as i32).ok_or(BAD_ATTRIBUTE)?);
                TRUE
            }
            "eglSurfaceAttrib" => {
                es.display(a[0])?;
                es.surface_named(a[1])?;
                match (word(2), word(3)) {
                    // EGL_SWAP_BEHAVIOR, _MULTISAMPLE_RESOLVE: as they are.
                    (0x3093, 0x3095) | (0x3099, 0x309A) => {}
                    (0x3093, 0x3094) | (0x3099, 0x309B) => return Err(BAD_MATCH),
                    (0x3093 | 0x3099, _) => return Err(BAD_PARAMETER),
                    // EGL_MIPMAP_LEVEL, which no surface here has.
                    (0x3083, _) => {}
                    _ => return Err(BAD_ATTRIBUTE),
                }
                TRUE
            }
            // No surface is a texture.
            "eglBindTexImage" | "eglReleaseTexImage" => {
                es.display(a[0])?;
                es.surface_named(a[1])?;
                return Err(BAD_MATCH);
            }
            "eglMakeCurrent" => {
                self.egl_make_current(es, vcpu, a)?;
                TRUE
            }
            "eglGetCurrentContext" => es.current(vcpu).map_or(0, |c| c.context.into()),
            "eglGetCurrentDisplay" => if es.current(vcpu).is_some() { DISPLAY } else { 0 },
            "eglGetCurrentSurface" => {
                const DRAW: u32 = 0x3059;
                const READ: u32 = 0x305A;
                match word(0) {
                    DRAW => es.current(vcpu).map_or(0, |c| c.draw.into()),
                    READ => es.current(vcpu).map_or(0, |c| c.read.into()),
                    _ => return Err(BAD_PARAMETER),
                }
            }
            "eglQueryContext" => {
                es.display(a[0])?;
                let id = es.context_named(a[1])?;
                let c = es.contexts.get(&id).ok_or(BAD_CONTEXT)?;
                const BACK_BUFFER: i32 = 0x3084;
                put(a[3], match word(2) as i32 {
                    CONFIG_ID => c.config,
                    // EGL_CONTEXT_CLIENT_TYPE, _VERSION, _MINOR_VERSION, EGL_RENDER_BUFFER
                    0x3097 => OPENGL_ES_API as i32,
                    0x3098 => c.version.0 as i32,
                    0x30FB => c.version.1 as i32,
                    0x3086 => if es.threads.values().any(|t| t.current.is_some_and(|u| u.context == id && u.draw != 0)) { BACK_BUFFER } else { NONE },
                    _ => return Err(BAD_ATTRIBUTE),
                });
                TRUE
            }
            "eglSwapInterval" => {
                let draw = es.current(vcpu).ok_or(BAD_CONTEXT)?.draw;
                let s = es.surfaces.get_mut(&draw).ok_or(BAD_SURFACE)?;
                if let Some(w) = &mut s.window { w.periods = (word(1) as i32).clamp(0, MOST_PERIODS) as u32; }
                TRUE
            }
            "eglWaitGL" | "eglWaitClient" => {
                if let Some(c) = es.enter(vcpu) {
                    ask(&c.link, message(o::glFinish));
                    if c.link.lost() { return Err(CONTEXT_LOST); }
                }
                TRUE
            }
            "eglWaitNative" => {
                const CORE_NATIVE_ENGINE: u32 = 0x305B;
                if word(0) != CORE_NATIVE_ENGINE { return Err(BAD_PARAMETER); }
                TRUE
            }
            "eglBindAPI" => if word(0) == OPENGL_ES_API { TRUE } else { return Err(BAD_PARAMETER) },
            "eglQueryAPI" => OPENGL_ES_API.into(),
            "eglReleaseThread" => {
                es.release(vcpu);
                self.egl_sweep(es);
                TRUE
            }
            "eglGetProcAddress" => address_of(&program.text(a[0]).ok_or(BAD_PARAMETER)?),
            "eglCreateSync" => {
                const SYNC_FENCE: u32 = 0x30F9;
                let link = es.display(a[0])?.link.clone();
                if word(1) != SYNC_FENCE || !attributes(program, a[2], true)?.is_empty() { return Err(BAD_ATTRIBUTE); }
                if es.enter(vcpu).is_none() { return Err(BAD_MATCH); }
                let id = es.number()?;
                let reply = ask(&link, words(own::SYNC, &[id])).ok_or(CONTEXT_LOST)?;
                if reply.answer.value == 0 { return Err(BAD_ALLOC); }
                es.syncs.insert(id);
                id.into()
            }
            "eglDestroySync" => {
                let link = es.display(a[0])?.link.clone();
                let id = es.sync_named(a[1])?;
                es.syncs.remove(&id);
                queue(&link, words(own::END_SYNC, &[id]));
                TRUE
            }
            "eglGetSyncAttrib" => {
                let link = es.display(a[0])?.link.clone();
                let id = es.sync_named(a[1])?;
                const CONDITION_SATISFIED: u32 = 0x30F6;
                let v: u64 = match word(2) {
                    // EGL_SYNC_TYPE, _CONDITION, _STATUS
                    0x30F7 => 0x30F9,
                    0x30F8 => 0x30F0,
                    0x30F1 => if wait(&link, id, false, 0)? == CONDITION_SATISFIED { 0x30F2 } else { 0x30F3 },
                    _ => return Err(BAD_ATTRIBUTE),
                };
                if a[3] == 0 { return Err(BAD_PARAMETER); }
                program.write(a[3], &v.to_le_bytes());
                TRUE
            }
            // Pictures shared between APIs, OpenVG's buffers, and windows of
            // a platform with a name: there are none.
            "eglCreateImage" | "eglDestroyImage" | "eglCreatePbufferFromClientBuffer" | "eglCreatePlatformWindowSurface" => {
                es.display(a[0])?;
                return Err(BAD_PARAMETER);
            }
            _ => {
                log::debug!("[STUB] {name}");
                return Err(BAD_PARAMETER);
            }
        })
    }

    /// Open the display; after its process was lost, a new one, of which the
    /// program has no object yet.
    fn egl_initialize(&self, es: &mut Es) -> Result<()> {
        if es.display.as_ref().is_some_and(|d| !d.link.lost()) { return Ok(()); }
        if es.display.take().is_some() || es.contexts.values().any(|c| c.link.lost()) {
            for t in es.threads.values_mut() { t.current = None; }
            es.contexts.clear();
            es.surfaces.clear();
            es.told = None;
            self.gles_forget_mapped(es, |_, _| true);
        }
        es.syncs.clear();
        let link = self.gpu_link().ok_or(NOT_INITIALIZED)?;
        let configs = ask(&link, message(own::OPEN)).and_then(|r| outputs(&link, &r)).ok_or(NOT_INITIALIZED)?;
        let words: Vec<i32> = configs.as_chunks().0.iter().map(|b| i32::from_le_bytes(*b)).collect();
        let configs: Vec<Config> = words.as_chunks::<CONFIG_WORDS>().0.iter().map(|w| Config(*w)).collect();
        if configs.is_empty() {
            log::warn!("[egl] the host has no OpenGL ES");
            return Err(NOT_INITIALIZED);
        }
        es.display = Some(Display { link, configs });
        Ok(())
    }

    /// End the display's objects; those that are current stay until they are
    /// no more.
    fn egl_terminate(&self, es: &mut Es) {
        let Some(d) = es.display.take() else { return };
        for id in es.syncs.drain() { queue(&d.link, words(own::END_SYNC, &[id])); }
        for c in es.contexts.values_mut() { c.is_dying = true; }
        for s in es.surfaces.values_mut() { s.is_dying = true; }
        self.egl_sweep(es);
    }

    fn egl_create_context(&self, es: &mut Es, a: &[u64], attributes: &[(i32, i32)]) -> Result<u64> {
        let d = es.display(a[0])?;
        let (id_of_config, config) = config(d, a[1])?;
        let link = d.link.clone();
        let family = if a[2] == 0 { None } else { Some(es.contexts.get(&es.context_named(a[2])?).ok_or(BAD_CONTEXT)?.family) };
        let mut version = (1, 0);
        for &(name, v) in attributes {
            match name {
                0x3098 => version.0 = v as u32,
                0x30FB => version.1 = v as u32,
                // The debug and robust access bits, and the same as
                // attributes: what they ask for there is always, or the
                // context need not tell more than others.
                0x30FC if v & !0b101 == 0 => {}
                0x31B0 | 0x31B2 if matches!(v, 0 | 1) => {}
                // EGL_NO_RESET_NOTIFICATION, EGL_LOSE_CONTEXT_ON_RESET
                0x31BD | 0x3138 if matches!(v, 0x31BE | 0x31BF) => {}
                _ => return Err(BAD_ATTRIBUTE),
            }
        }
        const RENDERABLE_TYPE: i32 = 0x3040;
        const ES3_BIT: i32 = 0x40;
        let is_3 = config.attribute(id_of_config, RENDERABLE_TYPE).is_some_and(|r| r & ES3_BIT != 0);
        // (Version 1 has no driver here.)
        if !is_version(version) { return Err(BAD_MATCH); }
        if version.0 >= 3 && !is_3 { return Err(BAD_CONFIG); }
        let id = es.number()?;
        let share = if family.is_some() { a[2] as u32 } else { 0 };
        done(&link, own::CONTEXT, &[id, id_of_config as u32 - 1, share, version.0, version.1])?;
        es.contexts.insert(id, Context { link, config: id_of_config, version, family: family.unwrap_or(id), is_dying: false, client: Client::default() });
        Ok(id.into())
    }

    /// A surface for the window `hwnd`, or one without a window.
    fn egl_create_surface(&self, es: &mut Es, a: &[u64], hwnd: Option<u32>, attributes: &[(i32, i32)]) -> Result<u64> {
        let d = es.display(a[0])?;
        let (config, _) = config(d, a[1])?;
        let link = d.link.clone();
        let (mut size, mut is_srgb) = ((0, 0), false);
        for &(name, v) in attributes {
            match (name, v, hwnd.is_some()) {
                (0x3057, v, false) => size.0 = u32::try_from(v).map_err(|_| BAD_PARAMETER)?,
                (0x3056, v, false) => size.1 = u32::try_from(v).map_err(|_| BAD_PARAMETER)?,
                // EGL_LARGEST_PBUFFER, EGL_MIPMAP_TEXTURE; EGL_TEXTURE_FORMAT
                // and _TARGET: none.
                (0x3058 | 0x3082, 0 | 1, false) | (0x3080 | 0x3081, 0x305C, false) => {}
                (0x3080 | 0x3081, _, false) => return Err(BAD_MATCH),
                // EGL_RENDER_BUFFER: the back one; the front one is a wish.
                (0x3086, 0x3084 | 0x3085, true) => {}
                // EGL_GL_COLORSPACE: _SRGB, _LINEAR
                (0x309D, 0x3089, _) => is_srgb = true,
                (0x309D, 0x308A, _) => is_srgb = false,
                _ => return Err(BAD_ATTRIBUTE),
            }
        }
        if let Some(hwnd) = hwnd {
            size = of_buffers(self.window_size(hwnd).ok_or(BAD_NATIVE_WINDOW)?);
            if es.surfaces.values().any(|s| s.window.as_ref().is_some_and(|w| w.hwnd == hwnd)) { return Err(BAD_ALLOC); }
        }
        if size.0 > MAX_PIXMAP_DIM || size.1 > MAX_PIXMAP_DIM { return Err(BAD_ALLOC); }
        let id = es.number()?;
        // (One without pels is allowed, and drawn into by nobody.)
        let reply = done(&link, own::SURFACE, &[id, config as u32 - 1, size.0.max(1), size.1.max(1), u32::from(hwnd.is_some()), u32::from(is_srgb)])?;
        let window = match hwnd {
            Some(hwnd) => {
                let picture = reply.and_then(|fd| SharedPixmap::open(fd, size.0, size.1).ok());
                let Some(picture) = picture else {
                    queue(&link, words(own::END_SURFACE, &[id]));
                    return Err(BAD_ALLOC);
                };
                Some(Window { hwnd, picture: Arc::new(picture), due: Arc::new(Mutex::new(Instant::now())), periods: 1, is_fresh: true })
            }
            None => None,
        };
        es.surfaces.insert(id, Surface { link, config, size, is_srgb, is_dying: false, window });
        Ok(id.into())
    }

    fn egl_make_current(&self, es: &mut Es, vcpu: u32, a: &[u64]) -> Result<()> {
        if a[0] != DISPLAY { return Err(BAD_DISPLAY); }
        if a[3] == 0 {
            if a[1] != 0 || a[2] != 0 { return Err(BAD_MATCH); }
            es.release(vcpu);
            self.egl_sweep(es);
            return Ok(());
        }
        let link = es.display(a[0])?.link.clone();
        let context = es.context_named(a[3])?;
        if (a[1] == 0) != (a[2] == 0) { return Err(BAD_MATCH); }
        let [draw, read] = [a[1], a[2]].map(|s| if s == 0 { Ok(0) } else { es.surface_named(s) });
        let new = Current { context, draw: draw?, read: read? };
        if es.is_elsewhere(vcpu, |c| c.context == context || new.draw != 0 && [new.draw, new.read].iter().any(|s| [c.draw, c.read].contains(s))) { return Err(BAD_ACCESS); }
        for id in [new.draw, new.read] {
            let window = es.surfaces.get(&id).and_then(|s| s.window.as_ref()).map(|w| w.hwnd);
            if window.is_some_and(|w| self.window_size(w).is_none()) { return Err(BAD_NATIVE_WINDOW); }
        }
        if es.current(vcpu) != Some(new) || es.told != Some(new) {
            // (When it fails, the one before stays the thread's.)
            es.told = None;
            done(&link, own::CURRENT, &[context, new.draw, new.read])?;
            es.told = Some(new);
        }
        es.threads.entry(vcpu).or_default().current = Some(new);
        self.egl_sweep(es);
        Ok(())
    }

    /// Give a surface its window's size of now, unless something was drawn
    /// into it since its last picture.
    fn egl_follow_window(&self, es: &mut Es, id: u32) {
        let Some(s) = es.surfaces.get(&id) else { return };
        let Some(w) = s.window.as_ref().filter(|w| w.is_fresh) else { return };
        let Some(size) = self.window_size(w.hwnd).map(of_buffers) else { return };
        if size != s.size && let Err(e) = resize(es, id, size, false) { log::warn!("[egl] a surface cannot follow its window: {e:#x}"); }
    }

    /// The thread's surface follows its window, before it is drawn into.
    pub(super) fn egl_follow_current(&self, es: &mut Es, vcpu: u32) {
        if let Some(c) = es.current(vcpu) { self.egl_follow_window(es, c.draw); }
    }

    /// `eglSwapBuffers`: the picture to be shown, of a surface with a window.
    fn egl_swap(&self, vcpu: u32, a: &[u64]) -> Result<Option<Present>> {
        let mut state = self.shared.opengl.lock_or_recover();
        let es = &mut state.es;
        es.display(a[0])?;
        let id = es.surface_named(a[1])?;
        if es.current(vcpu).is_none_or(|c| c.draw != id) { return Err(BAD_SURFACE); }
        if es.enter(vcpu).is_none_or(|c| c.link.lost()) { return Err(CONTEXT_LOST); }
        let Some(w) = es.surfaces.get(&id).and_then(|s| s.window.as_ref()) else { return Ok(None) };
        let size = of_buffers(self.window_size(w.hwnd).ok_or(BAD_NATIVE_WINDOW)?);
        let due = (w.periods > 0).then(|| (w.due.clone(), w.periods));
        let shown = Present::new(w.hwnd, w.picture.clone(), due);
        resize(es, id, size, true)?;
        Ok(Some(shown))
    }

    /// `eglClientWaitSync`, asked for again and again so that other threads
    /// have their turn.
    fn egl_wait(&self, a: &[u64]) -> Result<u64> {
        const TIMEOUT_EXPIRED: u32 = 0x30F5;
        if a[2] as u32 & !FLUSH_COMMANDS_BIT != 0 { return Err(BAD_PARAMETER); }
        // (`EGL_FOREVER` is the longest there is.)
        let until = Instant::now().checked_add(std::time::Duration::from_nanos(a[3])).filter(|_| a[3] != u64::MAX);
        let mut flushes = a[2] as u32 != 0;
        loop {
            let link = {
                let state = self.shared.opengl.lock_or_recover();
                let link = state.es.display(a[0])?.link.clone();
                let id = state.es.sync_named(a[1])?;
                let left = until.map_or(WAIT_SLICE_NS, |u| u.saturating_duration_since(Instant::now()).as_nanos().min(u128::from(WAIT_SLICE_NS)) as u64);
                let how = wait(&link, id, std::mem::take(&mut flushes), left)?;
                if how != TIMEOUT_EXPIRED || left < WAIT_SLICE_NS { return Ok(how.into()); }
                link
            };
            link.give_way();
        }
    }
}

/// Wait once for a fence: how it went.
fn wait(link: &GpuLink, id: u32, flushes: bool, ns: u64) -> Result<u32> {
    let mut m = words(own::WAIT_SYNC, &[id, u32::from(flushes)]);
    m.long(ns);
    match ask(link, m).ok_or(CONTEXT_LOST)?.answer.value as u32 { 0 => Err(BAD_ALLOC), how => Ok(how) }
}

/// Send one of [`own`]'s messages that answers an error: what came along.
fn done(link: &GpuLink, ordinal: u32, arguments: &[u32]) -> Result<Option<std::os::fd::OwnedFd>> {
    let reply = ask(link, words(ordinal, arguments)).ok_or(CONTEXT_LOST)?;
    match reply.answer.value as u32 { EGL_SUCCESS => Ok(reply.memory), error => Err(error) }
}

/// Bring a window's picture if it is wanted, and give its surface `size`.
fn resize(es: &mut Es, id: u32, size: (u32, u32), brings: bool) -> Result<()> {
    let s = es.surfaces.get_mut(&id).ok_or(BAD_SURFACE)?;
    let memory = done(&s.link, own::SWAP, &[id, size.0, size.1, u32::from(brings)])?;
    let Some(w) = &mut s.window else { return Ok(()) };
    w.is_fresh = true;
    if size == s.size { return Ok(()); }
    w.picture = Arc::new(memory.and_then(|fd| SharedPixmap::open(fd, size.0, size.1).ok()).ok_or(BAD_ALLOC)?);
    s.size = size;
    Ok(())
}

/// A configuration by the handle a program has: its number, and itself.
fn config(d: &Display, handle: u64) -> Result<(i32, Config)> {
    let at = usize::try_from(handle).ok().and_then(|h| h.checked_sub(1)).ok_or(BAD_CONFIG)?;
    Ok((at as i32 + 1, *d.configs.get(at).ok_or(BAD_CONFIG)?))
}

/// The list of attributes at `at`, up to its `EGL_NONE`: of `EGLint`s, or
/// `is_wide` of `EGLAttrib`s.
fn attributes(program: Program, at: u64, is_wide: bool) -> Result<Vec<(i32, i32)>> {
    let mut all = Vec::new();
    if at == 0 { return Ok(all); }
    let size = if is_wide { 8 } else { 4 };
    let value = |i: usize| {
        let bytes = program.read(at.checked_add((i * size) as u64)?, size)?;
        bytes.first_chunk().map(|b| i32::from_le_bytes(*b))
    };
    while all.len() < MAX_ATTRIBUTES {
        let name = value(2 * all.len()).ok_or(BAD_PARAMETER)?;
        if name == NONE { return Ok(all); }
        all.push((name, value(2 * all.len() + 1).ok_or(BAD_PARAMETER)?));
    }
    Err(BAD_ATTRIBUTE)
}

impl Surface {
    /// `eglQuerySurface`.
    fn attribute(&self, name: i32) -> Option<i32> {
        const UNKNOWN: i32 = -1;
        const NO_TEXTURE: i32 = 0x305C;
        Some(match name {
            CONFIG_ID => self.config,
            0x3057 => self.size.0 as i32,
            0x3056 => self.size.1 as i32,
            // EGL_LARGEST_PBUFFER, _MIPMAP_TEXTURE, _MIPMAP_LEVEL
            0x3058 | 0x3082 | 0x3083 => 0,
            // EGL_TEXTURE_FORMAT, _TARGET
            0x3080 | 0x3081 => NO_TEXTURE,
            // EGL_RENDER_BUFFER: EGL_BACK_BUFFER
            0x3086 => 0x3084,
            // EGL_VG_COLORSPACE and _ALPHA_FORMAT: linear, not premultiplied
            0x3087 => 0x308A,
            0x3088 => 0x308B,
            // EGL_HORIZONTAL_RESOLUTION, _VERTICAL_RESOLUTION, _PIXEL_ASPECT_RATIO
            0x3090..=0x3092 => UNKNOWN,
            // EGL_SWAP_BEHAVIOR: EGL_BUFFER_DESTROYED; EGL_MULTISAMPLE_RESOLVE: _DEFAULT
            0x3093 => 0x3095,
            0x3099 => 0x309A,
            // EGL_GL_COLORSPACE
            0x309D => if self.is_srgb { 0x3089 } else { 0x308A },
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const THREAD: u32 = 1;

    /// A display whose graphics process is gone.
    fn lost() -> (Loader, Arc<GpuLink>) {
        let l = Loader::new_mock();
        let link = Arc::new(GpuLink::closed());
        l.shared.opengl.lock_or_recover().es.display = Some(Display { link: link.clone(), configs: vec![Config([8, 8, 8, 8, 24, 8, 0, NONE, 0x44])] });
        (l, link)
    }

    fn context(link: &Arc<GpuLink>) -> Context {
        Context { link: link.clone(), config: 1, version: (2, 0), family: 5, is_dying: false, client: Client::default() }
    }

    #[test]
    fn each_thread_has_its_own_error() {
        let l = Loader::new_mock();
        let error = |t: u32| l.egl_call(t, "eglGetError", &[]) as u32;
        assert_eq!((l.egl_call(1, "eglTerminate", &[7]), l.egl_call(2, "eglDestroyContext", &[DISPLAY, 3])), (0, 0));
        assert_eq!([error(2), error(1), error(1)], [NOT_INITIALIZED, BAD_DISPLAY, EGL_SUCCESS]);
        assert_eq!(l.egl_call(1, "eglTerminate", &[7]) + l.egl_call(1, "eglGetDisplay", &[0]), DISPLAY);
        assert_eq!(error(1), EGL_SUCCESS, "the last call did well");
    }

    #[test]
    fn a_lost_process_says_so() {
        let (l, link) = lost();
        assert_eq!(l.egl_call(THREAD, "eglCreateContext", &[DISPLAY, 1, 0, 0]), 0);
        assert_eq!(l.egl_call(THREAD, "eglGetError", &[]) as u32, BAD_MATCH, "version 1 without attributes");
        l.shared.opengl.lock_or_recover().es.contexts.insert(5, context(&link));
        assert_eq!(l.egl_call(THREAD, "eglMakeCurrent", &[DISPLAY, 0, 0, 5]), 0);
        assert_eq!(l.egl_call(THREAD, "eglGetError", &[]) as u32, CONTEXT_LOST);
    }

    /// What is current outlives its end, and a thread's end its context's.
    #[test]
    fn a_current_context_ends_when_it_is_no_more() {
        let (l, link) = lost();
        {
            let es = &mut l.shared.opengl.lock_or_recover().es;
            es.contexts.insert(5, context(&link));
            es.threads.entry(THREAD).or_default().current = Some(Current { context: 5, draw: 0, read: 0 });
        }
        assert_eq!(l.egl_call(2, "eglMakeCurrent", &[DISPLAY, 0, 0, 5]), 0);
        assert_eq!(l.egl_call(2, "eglGetError", &[]) as u32, BAD_ACCESS);
        assert_eq!(l.egl_call(2, "eglDestroyContext", &[DISPLAY, 5]), TRUE);
        assert_eq!(l.egl_call(2, "eglDestroyContext", &[DISPLAY, 5]), 0, "its name is gone");
        assert_eq!(l.egl_call(THREAD, "eglGetCurrentContext", &[]), 5);
        l.egl_thread_ended(THREAD);
        assert!(l.shared.opengl.lock_or_recover().es.contexts.is_empty());
    }

    #[test]
    fn functions_are_found_by_name() {
        assert_eq!(address_of(b"glClear"), MAGIC_API_BASE + u64::from(GLESV2_BASE + o::glClear));
        assert_eq!(address_of(b"eglChooseConfig"), MAGIC_API_BASE + u64::from(EGL_BASE + 1));
        assert_eq!([address_of(b"glBegin"), address_of(b"")], [0; 2]);
    }
}
