// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's OpenGL ES, on its EGL without a window system
//! (`gl::egl::Host`).

use std::ffi::{c_void, CStr};

use super::super::gl::egl::{self, Config, Context, Handle, Host, NONE, PBUFFER_BIT, RENDERABLE_TYPE, SURFACE_TYPE};
use super::dispatch::{self, Functions};
use super::tables::{o, CALLS};

const OPENGL_ES_API: u32 = 0x30A0;
const ES2_BIT: i32 = 0x0004;
const ES3_BIT: i32 = 0x0040;
const MAJOR_VERSION: i32 = 0x3098;
const MINOR_VERSION: i32 = 0x30FB;

/// The words of a configuration on the link: the bits of red, green, blue,
/// alpha, depth and stencil, the samples of a pel, `EGL_CONFIG_CAVEAT` and
/// `EGL_RENDERABLE_TYPE`.
pub const CONFIG_WORDS: usize = 9;
const ATTRIBUTES: [i32; CONFIG_WORDS] = [0x3024, 0x3023, 0x3022, 0x3021, 0x3025, 0x3026, 0x3031, 0x3027, RENDERABLE_TYPE];
const MOST_CONFIGS: usize = 1024;

/// EGL 1.5's fences.
struct Fences {
    create: unsafe extern "C" fn(Handle, u32, *const isize) -> Handle,
    destroy: unsafe extern "C" fn(Handle, Handle) -> u32,
    wait: unsafe extern "C" fn(Handle, Handle, i32, u64) -> i32,
}

/// A fence of EGL's.
#[derive(Debug, Clone, Copy)]
pub struct Fence(Handle);

/// The host's OpenGL ES.
pub struct Es {
    pub host: Host,
    configs: Vec<(Config, [i32; CONFIG_WORDS])>,
    functions: Functions,
    fences: Option<Fences>,
}

/// Open the host's OpenGL ES; `None` if it has none.
pub fn open() -> Option<Es> { egl::open_on(Es::on, Es::renderer) }

/// Whether a program is offered a configuration: 8 bits a colour, and the
/// usual depths and samples.
fn is_offered(c: &[i32; CONFIG_WORDS]) -> bool {
    let [r, g, b, alpha, depth, stencil, samples, _, renderable] = *c;
    [r, g, b] == [8; 3] && matches!(alpha, 0 | 8) && matches!(depth, 0 | 16 | 24) && matches!(stencil, 0 | 8) && matches!(samples, 0 | 4) && renderable & ES2_BIT != 0
}

impl Es {
    fn on(host: Host) -> Option<Es> {
        if !host.bind(OPENGL_ES_API) { return None; }
        const COLOR_COMPONENT_TYPE: i32 = 0x3339;
        const FLOAT: i32 = 0x333B;
        let mut configs: Vec<(Config, [i32; CONFIG_WORDS])> = Vec::new();
        for c in host.configs(&[SURFACE_TYPE, PBUFFER_BIT, RENDERABLE_TYPE, ES2_BIT, NONE], MOST_CONFIGS) {
            let mut words = ATTRIBUTES.map(|a| host.attribute(c, a).unwrap_or(0));
            words[CONFIG_WORDS - 1] &= ES2_BIT | ES3_BIT;
            let is_float = host.attribute(c, COLOR_COMPONENT_TYPE) == Some(FLOAT);
            if is_offered(&words) && !is_float && !configs.iter().any(|known| known.1 == words) { configs.push((c, words)); }
        }
        if configs.is_empty() { return None; }
        let functions = host.functions(&CALLS);
        Some(Es { fences: Fences::of(&host), host, configs, functions })
    }

    /// What draws; `None` if no context can be made.
    fn renderer(&self) -> Option<String> {
        const RENDERER: u64 = 0x1F01;
        let context = self.context(0, None, (2, 0))?;
        let name = self.host.current(Some(context), None, None).then(|| {
            // SAFETY: the context is current; the result is a string of the
            // driver's or null.
            unsafe { egl::text(std::ptr::with_exposed_provenance(self.call(o::glGetString, &[RENDERER]) as usize)) }
        }).flatten();
        self.host.current(None, None, None);
        self.host.end(context);
        name
    }

    pub fn configs(&self) -> impl Iterator<Item = &[i32; CONFIG_WORDS]> { self.configs.iter().map(|c| &c.1) }

    /// The host's configuration at this place among [`Self::configs`], and
    /// how many samples a pel of it has.
    pub fn config(&self, at: usize) -> Option<(Config, u32)> { self.configs.get(at).map(|c| (c.0, c.1[6].max(1) as u32)) }

    pub fn context(&self, config: usize, share: Option<Context>, (major, minor): (u32, u32)) -> Option<Context> {
        // (OpenGL may have been bound since.)
        if !self.host.bind(OPENGL_ES_API) { return None; }
        self.host.context(self.config(config)?.0, share, &[MAJOR_VERSION, i32::try_from(major).ok()?, MINOR_VERSION, i32::try_from(minor).ok()?])
    }

    /// Make a `gl` call: its result, or 0 when the driver has no such call.
    ///
    /// # Safety
    ///
    /// A context is current, and `args` are the call's, each pointer null or
    /// to memory of the length OpenGL ES gives it.
    pub unsafe fn call(&self, ordinal: u32, args: &[u64]) -> u64 {
        // SAFETY: the caller's word, and `functions` has those of the names.
        unsafe { dispatch::run(ordinal, &self.functions, args) }.unwrap_or(0)
    }

    /// A fence after all the current context was told.
    pub fn fence(&self) -> Option<Fence> {
        const SYNC_FENCE: u32 = 0x30F9;
        // SAFETY: an open display; without attributes.
        let f = unsafe { (self.fences.as_ref()?.create)(self.host.display(), SYNC_FENCE, std::ptr::null()) };
        (!f.is_null()).then_some(Fence(f))
    }

    /// End `fence`, which is not used again.
    pub fn end_fence(&self, fence: Fence) {
        // SAFETY: the display's fence.
        if let Some(f) = &self.fences { unsafe { (f.destroy)(self.host.display(), fence.0) }; }
    }

    /// Wait for `fence`, this many nanoseconds at most: EGL's word for how
    /// it went, 0 for an error.
    pub fn wait(&self, fence: Fence, flushes: bool, nanoseconds: u64) -> u32 {
        // SAFETY: the display's fence.
        self.fences.as_ref().map_or(0, |f| unsafe { (f.wait)(self.host.display(), fence.0, i32::from(flushes), nanoseconds) as u32 })
    }
}

impl Fences {
    /// `None`: an EGL older than 1.5.
    fn of(host: &Host) -> Option<Fences> {
        let find = |name: &CStr| Some(host.function(name)).filter(|f| !f.is_null());
        let [create, destroy, wait] = [c"eglCreateSync", c"eglDestroySync", c"eglClientWaitSync"].map(find);
        // SAFETY: the functions of these names, of the types EGL 1.5 gives
        // them.
        Some(unsafe {
            Fences {
                create: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Handle, u32, *const isize) -> Handle>(create?),
                destroy: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Handle, Handle) -> u32>(destroy?),
                wait: std::mem::transmute::<*mut c_void, unsafe extern "C" fn(Handle, Handle, i32, u64) -> i32>(wait?),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_usual_configurations_are_offered() {
        const BOTH: i32 = ES2_BIT | ES3_BIT;
        assert!(is_offered(&[8, 8, 8, 8, 24, 8, 4, 0x3038, BOTH]) && is_offered(&[8, 8, 8, 0, 0, 0, 0, 0x3038, ES2_BIT]));
        for c in [[10, 10, 10, 2, 24, 8, 0, 0x3038, BOTH], [8, 8, 8, 8, 32, 0, 0, 0x3038, BOTH], [8, 8, 8, 8, 24, 8, 8, 0x3038, BOTH], [8, 8, 8, 8, 24, 8, 0, 0x3038, ES3_BIT]] {
            assert!(!is_offered(&c), "{c:?}");
        }
    }
}
