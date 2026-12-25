// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's OpenGL without a window system: EGL, opened by name when a
//! program first makes a context (so Warpine needs it for nothing else),
//! contexts without a surface, and what OpenGL itself has past the calls a
//! program may make (framebuffer objects).

use std::ffi::{c_char, c_void, CStr};
use std::ptr::null;

use super::dispatch::{self, Functions};
use super::tables::{o, CALLS};

const LIBRARY: &CStr = c"libEGL.so.1";

type Handle = *mut c_void;
type Attributes = *const i32;

// Khronos' egl.xml.
const PLATFORM_SURFACELESS: u32 = 0x31DD;
const PLATFORM_DEVICE: u32 = 0x313F;
const OPENGL_API: u32 = 0x30A2;
const EXTENSIONS: i32 = 0x3055;
const NONE: i32 = 0x3038;
const SURFACE_TYPE: i32 = 0x3033;
const PBUFFER_BIT: i32 = 1;
const RENDERABLE_TYPE: i32 = 0x3040;
const OPENGL_BIT: i32 = 8;
const ROBUST_ACCESS: i32 = 0x31B2;
const RESET_STRATEGY: i32 = 0x31BD;
const LOSE_CONTEXT_ON_RESET: i32 = 0x31BF;
const TRUE: i32 = 1;
const MOST_DEVICES: usize = 16;

/// How Mesa calls its OpenGL without a GPU.
const SOFTWARE: &[&str] = &["llvmpipe", "softpipe"];

macro_rules! functions {
    ($name:ident { $($field:ident = $symbol:literal: fn($($arg:ty),*) $(-> $ret:ty)?;)* }) => {
        /// Functions of the host's, each of the type Khronos' registry gives it.
        #[derive(Clone, Copy)]
        pub struct $name { $(pub $field: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)* }
        impl $name {
            /// `None` if one is missing.
            fn load(find: &dyn Fn(&CStr) -> *mut c_void) -> Option<Self> {
                Some(Self { $($field: {
                    let f = find($symbol);
                    if f.is_null() { return None; }
                    // SAFETY: not null, and the function of that name, of
                    // this type.
                    unsafe { std::mem::transmute::<*mut c_void, unsafe extern "C" fn($($arg),*) $(-> $ret)?>(f) }
                },)* })
            }
        }
    };
}

functions!(EglFunctions {
    get_proc_address = c"eglGetProcAddress": fn(*const c_char) -> *mut c_void;
    initialize = c"eglInitialize": fn(Handle, *mut i32, *mut i32) -> u32;
    terminate = c"eglTerminate": fn(Handle) -> u32;
    query_string = c"eglQueryString": fn(Handle, i32) -> *const c_char;
    bind_api = c"eglBindAPI": fn(u32) -> u32;
    choose_config = c"eglChooseConfig": fn(Handle, Attributes, *mut Handle, i32, *mut i32) -> u32;
    create_context = c"eglCreateContext": fn(Handle, Handle, Handle, Attributes) -> Handle;
    destroy_context = c"eglDestroyContext": fn(Handle, Handle) -> u32;
    make_current = c"eglMakeCurrent": fn(Handle, Handle, Handle, Handle) -> u32;
});

functions!(MoreGl {
    gen_framebuffers = c"glGenFramebuffers": fn(i32, *mut u32);
    delete_framebuffers = c"glDeleteFramebuffers": fn(i32, *const u32);
    bind_framebuffer = c"glBindFramebuffer": fn(u32, u32);
    framebuffer_renderbuffer = c"glFramebufferRenderbuffer": fn(u32, u32, u32, u32);
    check_framebuffer = c"glCheckFramebufferStatus": fn(u32) -> u32;
    blit_framebuffer = c"glBlitFramebuffer": fn(i32, i32, i32, i32, i32, i32, i32, i32, u32, u32);
    gen_renderbuffers = c"glGenRenderbuffers": fn(i32, *mut u32);
    delete_renderbuffers = c"glDeleteRenderbuffers": fn(i32, *const u32);
    bind_renderbuffer = c"glBindRenderbuffer": fn(u32, u32);
    renderbuffer_storage = c"glRenderbufferStorage": fn(u32, u32, i32, i32);
    draw_buffers = c"glDrawBuffers": fn(i32, *const u32);
});

/// A context of [`Egl`]'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context(Handle);

/// The host's OpenGL on one display. It is used on one thread and never
/// closed: the process ends with it.
pub struct Egl {
    egl: EglFunctions,
    display: Handle,
    config: Handle,
    gl: Functions,
    pub more: MoreGl,
}

/// Open the host's OpenGL: a GPU's if there is one, else a software one.
pub fn open() -> Option<Egl> {
    // SAFETY: a C string; the library is the host's own, whose
    // initialization it vouches for, and is never unloaded.
    let library = unsafe { libc::dlopen(LIBRARY.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if library.is_null() { return None; }
    // SAFETY: `library` is open, the name a C string.
    let egl = EglFunctions::load(&|name| unsafe { libc::dlsym(library, name.as_ptr()) })?;
    let mut software = None;
    for display in displays(&egl) {
        let Some(found) = Egl::on(egl, display) else { continue };
        let Some(renderer) = found.renderer() else { continue };
        if !SOFTWARE.iter().any(|s| renderer.contains(s)) { return Some(found); }
        software.get_or_insert(found);
    }
    software
}

/// The displays without a window system: the one EGL thinks best, and each
/// device's.
fn displays(egl: &EglFunctions) -> Vec<Handle> {
    let find = |name: &CStr| {
        // SAFETY: a C string.
        unsafe { (egl.get_proc_address)(name.as_ptr()) }
    };
    let (get, devices) = (find(c"eglGetPlatformDisplayEXT"), find(c"eglQueryDevicesEXT"));
    if get.is_null() { return Vec::new(); }
    let mut found = Vec::new();
    // SAFETY: the functions of these names have these types by
    // EGL_EXT_platform_base and EGL_EXT_device_enumeration; the arrays have
    // the room they are said to.
    unsafe {
        let get = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(u32, Handle, Attributes) -> Handle>(get);
        found.push(get(PLATFORM_SURFACELESS, std::ptr::null_mut(), null()));
        if !devices.is_null() {
            let query = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(i32, *mut Handle, *mut i32) -> u32>(devices);
            let (mut list, mut n) = ([std::ptr::null_mut(); MOST_DEVICES], 0);
            if query(MOST_DEVICES as i32, list.as_mut_ptr(), &mut n) != 0 {
                found.extend(list.iter().take(n.max(0) as usize).map(|&d| get(PLATFORM_DEVICE, d, null())));
            }
        }
    }
    found.retain(|d| !d.is_null());
    found
}

impl Egl {
    fn on(egl: EglFunctions, display: Handle) -> Option<Egl> {
        let wanted = [SURFACE_TYPE, PBUFFER_BIT, RENDERABLE_TYPE, OPENGL_BIT, NONE];
        let (mut config, mut n) = (std::ptr::null_mut(), 0);
        // SAFETY: a display EGL gave, initialized first; the lists end with
        // EGL_NONE and the outputs have room for one.
        unsafe {
            if (egl.initialize)(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 { return None; }
            let extensions = text((egl.query_string)(display, EXTENSIONS)).unwrap_or_default();
            let fits = extensions.split(' ').any(|e| e == "EGL_KHR_surfaceless_context")
                && (egl.bind_api)(OPENGL_API) != 0
                && (egl.choose_config)(display, wanted.as_ptr(), &mut config, 1, &mut n) != 0 && n > 0;
            if !fits {
                (egl.terminate)(display);
                return None;
            }
        }
        // (With EGL 1.5 it knows OpenGL's oldest calls too.)
        let find = |name: &CStr| {
            // SAFETY: a C string.
            unsafe { (egl.get_proc_address)(name.as_ptr()) }
        };
        let more = MoreGl::load(&find)?;
        let gl = std::array::from_fn(|i| {
            let name = std::ffi::CString::new(CALLS[i].name).ok()?;
            // SAFETY: a function's address or null, which `None` is.
            unsafe { std::mem::transmute::<*mut c_void, Option<unsafe extern "C" fn()>>(find(&name)) }
        });
        Some(Egl { egl, display, config, gl, more })
    }

    /// What draws; `None` if no context can be made.
    fn renderer(&self) -> Option<String> {
        const RENDERER: u64 = 0x1F01;
        let context = self.context(None)?;
        let name = self.current(Some(context)).then(|| {
            // SAFETY: the context is current; the result is a string of the
            // driver's or null.
            unsafe { text(std::ptr::with_exposed_provenance(self.call(o::glGetString, &[RENDERER]) as usize)) }
        }).flatten();
        self.current(None);
        self.end(context);
        name
    }

    /// A context of OpenGL with all its old calls, sharing its lists and
    /// textures with `share`.
    pub fn context(&self, share: Option<Context>) -> Option<Context> {
        let share = share.map_or(std::ptr::null_mut(), |c| c.0);
        let robust = [ROBUST_ACCESS, TRUE, RESET_STRATEGY, LOSE_CONTEXT_ON_RESET, NONE];
        [&robust[..], &robust[4..]].iter().enumerate().find_map(|(n, attributes)| {
            if n == 1 { log::warn!("[gl] the host's OpenGL has no robust access"); }
            // SAFETY: the display's configuration, a context of its or none,
            // and a list that ends with EGL_NONE.
            let c = unsafe { (self.egl.create_context)(self.display, self.config, share, attributes.as_ptr()) };
            (!c.is_null()).then_some(Context(c))
        })
    }

    /// Make `context` this thread's, or none.
    pub fn current(&self, context: Option<Context>) -> bool {
        let none = std::ptr::null_mut();
        // SAFETY: the display's context or none, and no surface.
        unsafe { (self.egl.make_current)(self.display, none, none, context.map_or(none, |c| c.0)) != 0 }
    }

    /// End `context`, which is not used again.
    pub fn end(&self, context: Context) {
        // SAFETY: the display's context.
        unsafe { (self.egl.destroy_context)(self.display, context.0) };
    }

    /// Make a `gl` call: its result, or 0 when the driver has no such call.
    ///
    /// # Safety
    ///
    /// A context is current, and `args` are the call's, each pointer null or
    /// to memory of the length OpenGL gives it.
    pub unsafe fn call(&self, ordinal: u32, args: &[u64]) -> u64 {
        // SAFETY: the caller's word, and `gl` has the functions of the names.
        unsafe { dispatch::run(ordinal, &self.gl, args) }.unwrap_or(0)
    }
}

/// A string of the driver's.
///
/// # Safety
///
/// `s` is null or a C string.
pub unsafe fn text(s: *const c_char) -> Option<String> {
    if s.is_null() { return None; }
    // SAFETY: the caller's word.
    Some(unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned())
}
