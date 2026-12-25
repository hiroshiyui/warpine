// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's EGL without a window system ([`Host`]), opened by name when a
//! program first makes a context, so that Warpine needs it for nothing
//! else; OpenGL on it ([`Egl`]): contexts without a surface, and what
//! OpenGL has past the calls a program may make (framebuffer objects).
//! OpenGL ES' is `gles::host`.

use std::ffi::{c_char, c_void, CStr};
use std::ptr::null;

use super::dispatch::{self, Functions};
use super::tables::{o, CALLS};

const LIBRARY: &CStr = c"libEGL.so.1";

pub type Handle = *mut c_void;
type Attributes = *const i32;

// Khronos' egl.xml.
const PLATFORM_SURFACELESS: u32 = 0x31DD;
const PLATFORM_DEVICE: u32 = 0x313F;
const OPENGL_API: u32 = 0x30A2;
const EXTENSIONS: i32 = 0x3055;
pub const NONE: i32 = 0x3038;
pub const SURFACE_TYPE: i32 = 0x3033;
pub const PBUFFER_BIT: i32 = 1;
pub const RENDERABLE_TYPE: i32 = 0x3040;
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
    query_string = c"eglQueryString": fn(Handle, i32) -> *const c_char;
    bind_api = c"eglBindAPI": fn(u32) -> u32;
    choose_config = c"eglChooseConfig": fn(Handle, Attributes, *mut Handle, i32, *mut i32) -> u32;
    create_context = c"eglCreateContext": fn(Handle, Handle, Handle, Attributes) -> Handle;
    destroy_context = c"eglDestroyContext": fn(Handle, Handle) -> u32;
    make_current = c"eglMakeCurrent": fn(Handle, Handle, Handle, Handle) -> u32;
    config_attribute = c"eglGetConfigAttrib": fn(Handle, Handle, i32, *mut i32) -> u32;
    create_pbuffer = c"eglCreatePbufferSurface": fn(Handle, Handle, Attributes) -> Handle;
    destroy_surface = c"eglDestroySurface": fn(Handle, Handle) -> u32;
    error = c"eglGetError": fn() -> i32;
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

/// A configuration of [`Host`]'s, a context, and a surface to draw into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config(Handle);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context(Handle);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface(Handle);

/// The host's EGL on one display. It is used on one thread and never
/// closed: the process ends with it.
#[derive(Clone, Copy)]
pub struct Host { egl: EglFunctions, display: Handle }

/// The host's OpenGL.
pub struct Egl {
    host: Host,
    config: Config,
    gl: Functions,
    pub more: MoreGl,
}

/// Open the host's OpenGL.
pub fn open() -> Option<Egl> { open_on(Egl::on, Egl::renderer) }

/// What `on` makes of a display, of a GPU's if there is one, else of a
/// software one's; `renderer` says what draws there.
pub fn open_on<T>(on: impl Fn(Host) -> Option<T>, renderer: impl Fn(&T) -> Option<String>) -> Option<T> {
    // SAFETY: a C string; the library is the host's own, whose
    // initialization it vouches for, and is never unloaded.
    let library = unsafe { libc::dlopen(LIBRARY.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
    if library.is_null() { return None; }
    // SAFETY: `library` is open, the name a C string.
    let egl = EglFunctions::load(&|name| unsafe { libc::dlsym(library, name.as_ptr()) })?;
    let mut software = None;
    for display in displays(&egl) {
        let Some(found) = Host::on(egl, display).and_then(&on) else { continue };
        let Some(renderer) = renderer(&found) else { continue };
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

impl Host {
    /// (A display that cannot be used stays open: the other API may be on
    /// it.)
    fn on(egl: EglFunctions, display: Handle) -> Option<Host> {
        // SAFETY: a display EGL gave; the string is its own.
        let extensions = unsafe {
            if (egl.initialize)(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 { return None; }
            text((egl.query_string)(display, EXTENSIONS)).unwrap_or_default()
        };
        extensions.split(' ').any(|e| e == "EGL_KHR_surfaceless_context").then_some(Host { egl, display })
    }

    /// Have the contexts made from now on be of `api`.
    pub fn bind(&self, api: u32) -> bool {
        // SAFETY: only a number.
        unsafe { (self.egl.bind_api)(api) != 0 }
    }

    /// The configurations that have what is `wanted`, whose list ends with
    /// [`NONE`]; `most` of them.
    pub fn configs(&self, wanted: &[i32], most: usize) -> Vec<Config> {
        debug_assert!(wanted.last() == Some(&NONE));
        let (mut list, mut n) = (vec![std::ptr::null_mut(); most], 0);
        // SAFETY: an open display, a list that ends, and as much room as is
        // said.
        if unsafe { (self.egl.choose_config)(self.display, wanted.as_ptr(), list.as_mut_ptr(), most as i32, &mut n) } == 0 { return Vec::new(); }
        list.truncate(n.max(0) as usize);
        list.into_iter().map(Config).collect()
    }

    /// What `config`, one of [`Self::configs`], has of `attribute`.
    pub fn attribute(&self, config: Config, attribute: i32) -> Option<i32> {
        let mut v = 0;
        // SAFETY: the display's configuration; room for one value.
        (unsafe { (self.egl.config_attribute)(self.display, config.0, attribute, &mut v) } != 0).then_some(v)
    }

    /// The host's function `name`, or null.
    pub fn function(&self, name: &CStr) -> *mut c_void {
        // SAFETY: a C string.
        unsafe { (self.egl.get_proc_address)(name.as_ptr()) }
    }

    /// The functions of these calls. (EGL 1.5 knows OpenGL's oldest too.)
    pub fn functions<const N: usize>(&self, calls: &[super::Call; N]) -> [Option<unsafe extern "C" fn()>; N] {
        std::array::from_fn(|i| {
            let name = std::ffi::CString::new(calls[i].name).ok()?;
            // SAFETY: a function's address or null, which `None` is.
            unsafe { std::mem::transmute::<*mut c_void, Option<unsafe extern "C" fn()>>(self.function(&name)) }
        })
    }

    /// A context of the bound API with `attributes`, sharing its objects
    /// with `share`; with robust access where there is any.
    pub fn context(&self, config: Config, share: Option<Context>, attributes: &[i32]) -> Option<Context> {
        let share = share.map_or(std::ptr::null_mut(), |c| c.0);
        let robust = [attributes, &[ROBUST_ACCESS, TRUE, RESET_STRATEGY, LOSE_CONTEXT_ON_RESET, NONE]].concat();
        let plain = [attributes, &[NONE]].concat();
        [robust, plain].iter().enumerate().find_map(|(n, attributes)| {
            if n == 1 { log::warn!("[gl] the host's OpenGL has no robust access"); }
            // SAFETY: the display's configuration, a context of its or none,
            // and a list that ends with EGL_NONE.
            let c = unsafe { (self.egl.create_context)(self.display, config.0, share, attributes.as_ptr()) };
            (!c.is_null()).then_some(Context(c))
        })
    }

    /// A surface of this size that is no window, with these attributes more.
    pub fn surface(&self, config: Config, (w, h): (u32, u32), attributes: &[i32]) -> Option<Surface> {
        const WIDTH: i32 = 0x3057;
        const HEIGHT: i32 = 0x3056;
        let list = [&[WIDTH, w as i32, HEIGHT, h as i32], attributes, &[NONE]].concat();
        // SAFETY: the display's configuration, and a list that ends.
        let s = unsafe { (self.egl.create_pbuffer)(self.display, config.0, list.as_ptr()) };
        (!s.is_null()).then_some(Surface(s))
    }

    /// Make `context` this thread's, or none, on what it draws into and
    /// reads from.
    pub fn current(&self, context: Option<Context>, draw: Option<Surface>, read: Option<Surface>) -> bool {
        let none = std::ptr::null_mut();
        let [draw, read] = [draw, read].map(|s| s.map_or(none, |s| s.0));
        // SAFETY: the display's context and surfaces, or none.
        unsafe { (self.egl.make_current)(self.display, draw, read, context.map_or(none, |c| c.0)) != 0 }
    }

    /// Why the last call failed, by EGL's number.
    pub fn error(&self) -> u32 {
        // SAFETY: it has no preconditions.
        unsafe { (self.egl.error)() as u32 }
    }

    /// End `context`, which is not used again.
    pub fn end(&self, context: Context) {
        // SAFETY: the display's context.
        unsafe { (self.egl.destroy_context)(self.display, context.0) };
    }

    /// End `surface`, which is not used again.
    pub fn end_surface(&self, surface: Surface) {
        // SAFETY: the display's surface.
        unsafe { (self.egl.destroy_surface)(self.display, surface.0) };
    }

    pub fn display(&self) -> Handle { self.display }
}

impl Egl {
    fn on(host: Host) -> Option<Egl> {
        if !host.bind(OPENGL_API) { return None; }
        let config = *host.configs(&[SURFACE_TYPE, PBUFFER_BIT, RENDERABLE_TYPE, OPENGL_BIT, NONE], 1).first()?;
        let more = MoreGl::load(&|name| host.function(name))?;
        Some(Egl { host, config, gl: host.functions(&CALLS), more })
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
        if !self.host.bind(OPENGL_API) { return None; }
        self.host.context(self.config, share, &[])
    }

    /// Make `context` this thread's, or none.
    pub fn current(&self, context: Option<Context>) -> bool { self.host.current(context, None, None) }

    /// End `context`, which is not used again.
    pub fn end(&self, context: Context) { self.host.end(context); }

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
