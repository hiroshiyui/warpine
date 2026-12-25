// SPDX-License-Identifier: GPL-3.0-or-later
//
// PGL: OpenGL's contexts and PM windows ("OpenGL on OS/2 Warp", ADR-0217).
//
// A context drawing into a window has buffers of the window's size in the
// graphics process. What is shown comes from there as a picture in shared
// memory, and is drawn into the window as any program's picture is.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::opengl::{Context, OpenGl, Program};
use super::Loader;
use crate::desktop::pixmap::{SharedPixmap, MAX_PIXMAP_DIM};
use crate::gpu::client::GpuLink;
use crate::gpu::gl::own;
use crate::gpu::gl::wire::Message;
use crate::gui::pacing;

/// `pglQueryCapability`: no OpenGL, or OpenGL in PM windows.
const NO_OPENGL: u64 = 0;
const OPENGL_IN_PM: u64 = 1;
/// PGL's version.
const PGL_VERSION: [u32; 2] = [1, 0];
/// `pglIsIndirect` of no context.
const NO_CONTEXT: i32 = -1;

/// The most attributes `pglChooseConfig` reads.
const MAX_ATTRIBUTES: usize = 64;
/// The words of a `VISUALCONFIG` before its two pointers.
const CONFIG_WORDS: usize = 20;
/// In the header before what a program may give to `free()`: the SDK's C
/// runtime (`sdk/libc/malloc.c`) then does nothing. Open Watcom's reads the
/// zero right before the pointer as a block that is free already.
const KEPT_MAGIC: u32 = 0x5450_4B57;

const COLOR_BITS: i32 = 8;
const DEPTH_BITS: i32 = 24;
const STENCIL_BITS: i32 = 8;
const ACCUM_BITS: i32 = 16;

/// The configurations: with two buffers, and with one. A configuration's
/// `vid` is its place here, from 1 on.
const DOUBLE_BUFFERED: [bool; 2] = [true, false];

/// A window a context was current on.
pub(super) struct Shown {
    /// The last of them.
    context: u32,
    /// When its next picture is due.
    due: Arc<Mutex<Instant>>,
}

/// A picture to be shown, once OpenGL's lock is given back.
pub(super) struct Present {
    hwnd: u32,
    picture: Arc<SharedPixmap>,
    /// When it may be shown, and for how many of the screen's pictures it
    /// then stays.
    due: Option<(Arc<Mutex<Instant>>, u32)>,
}

impl Present {
    pub(super) fn new(hwnd: u32, picture: Arc<SharedPixmap>, due: Option<(Arc<Mutex<Instant>>, u32)>) -> Present { Present { hwnd, picture, due } }
}

/// A `VISUALCONFIG` whose members before the pointers are these words.
fn config(vid: usize) -> [u32; CONFIG_WORDS] {
    let is_double = u32::from(DOUBLE_BUFFERED[vid - 1]);
    let (c, a) = (COLOR_BITS as u32, ACCUM_BITS as u32);
    [vid as u32, 1, c, c, c, c, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF, a, a, a, a, is_double, 0, 4 * c, DEPTH_BITS as u32, STENCIL_BITS as u32, 0, 0]
}

/// The configurations as they lie in a program's memory from `at` on: each
/// `VISUALCONFIG` after its header, then the list of them.
struct Configs { bytes: Vec<u8>, of: Vec<u32>, list: u32 }

/// The header of the SDK's heap: size, flags, magic, the next one, in a
/// multiple of 16 bytes.
fn header(is_wide: bool) -> Vec<u8> {
    let words: &[u32] = if is_wide { &[0, 0, 0, KEPT_MAGIC, 0, 0, 0, 0] } else { &[0, 0, KEPT_MAGIC, 0] };
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

fn configs(at: u32, is_wide: bool) -> Configs {
    let pointer = |v: u32| if is_wide { u64::from(v).to_le_bytes().to_vec() } else { v.to_le_bytes().to_vec() };
    let (mut bytes, mut of) = (Vec::new(), Vec::new());
    let header = header(is_wide);
    let size = (header.len() + CONFIG_WORDS * 4 + 2 * pointer(0).len()).next_multiple_of(16);
    for vid in 1..=DOUBLE_BUFFERED.len() {
        bytes.extend(&header);
        of.push(at + bytes.len() as u32);
        bytes.extend(config(vid).iter().flat_map(|w| w.to_le_bytes()));
        // `reserved`, and the next one.
        let next = if vid < DOUBLE_BUFFERED.len() { at + (vid * size + header.len()) as u32 } else { 0 };
        bytes.extend(pointer(0));
        bytes.extend(pointer(next));
        bytes.resize(vid * size, 0);
    }
    bytes.extend(&header);
    let list = at + bytes.len() as u32;
    for &c in of.iter().chain([&0]) { bytes.extend(pointer(c)); }
    Configs { bytes, of, list }
}

/// The place of the configuration that fits `attributes` best, if any does.
fn choose(attributes: &[i32]) -> Option<usize> {
    let (mut is_rgba, mut is_double, mut is_single) = (false, false, false);
    let mut rest = attributes.iter().copied();
    while let Some(name) = rest.next().filter(|&a| a != 0) {
        match name {
            1 => {}
            4 => is_rgba = true,
            5 => is_double = true,
            18 => is_single = true,
            // No picture for each eye.
            6 => return None,
            2 | 3 | 7..=17 => {
                let least = rest.next()?;
                let has = match name {
                    // The buffer size is for colour indices only, the level
                    // has to be the one there is.
                    2 => i32::MAX,
                    3 => if least == 0 { 0 } else { return None },
                    8..=11 => COLOR_BITS,
                    12 => DEPTH_BITS,
                    13 => STENCIL_BITS,
                    14..=17 => ACCUM_BITS,
                    _ => 0,
                };
                if least > has { return None; }
            }
            _ => return None,
        }
    }
    if !is_rgba || is_double && is_single { return None; }
    // Either will do for a program that names neither: one buffer, which
    // shows without a swap.
    DOUBLE_BUFFERED.iter().position(|&d| d == is_double)
}

impl Loader {
    pub(super) fn pgl_call(&self, name: &str, a: &[u64], program: Program) -> u64 {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        match name {
            "pglChooseConfig" => {
                let attribute = |i: usize| {
                    let b = program.read(a[1].checked_add(4 * i as u64)?, 4)?;
                    b.first_chunk().map(|b| i32::from_le_bytes(*b))
                };
                let chosen = with_values(&attribute).and_then(|a| choose(&a));
                chosen.map_or(0, |i| self.pgl_configs(program, Some(i)))
            }
            "pglQueryConfigs" => self.pgl_configs(program, None),
            "pglCreateContext" => u64::from(self.pgl_create(program, a[1], word(2), word(3) != 0).unwrap_or(0)),
            "pglDestroyContext" => u64::from(self.pgl_destroy(word(1))),
            "pglMakeCurrent" => u64::from(self.pgl_make_current(word(1), word(2))),
            "pglGetCurrentContext" => self.shared.opengl.lock_or_recover().current.map_or(0, |c| u64::from(c.0)),
            "pglGetCurrentWindow" => self.shared.opengl.lock_or_recover().current.map_or(0, |c| u64::from(c.1)),
            "pglIsIndirect" => {
                let state = self.shared.opengl.lock_or_recover();
                state.contexts.get(&word(1)).map_or(NO_CONTEXT, |c| i32::from(!c.is_direct)) as i64 as u64
            }
            "pglSwapBuffers" => {
                let shown = {
                    let mut state = self.shared.opengl.lock_or_recover();
                    if state.current.is_some_and(|c| c.1 == word(1)) { self.opengl_follow_window(&mut state); }
                    self.opengl_present(&mut state, Some(word(1)))
                };
                if let Some(p) = shown { self.opengl_show(&p); }
                0
            }
            "pglWaitGL" => u64::from(self.pgl_wait_gl()),
            "pglWaitPM" => {
                let shown = self.pgl_wait_pm();
                if let Some(p) = shown { self.opengl_show(&p); }
                0
            }
            "pglGrabFrontBitmap" => {
                let Some((hps, bitmap)) = self.pgl_grab() else { return 0 };
                for (at, v) in a[1..3].iter().zip([hps, bitmap]) { program.write(*at, &v.to_le_bytes()[..]); }
                1
            }
            "pglReleaseFrontBitmap" => u64::from(self.pgl_release()),
            "pglUseFont" => u64::from(self.pgl_use_font(program, a)),
            "pglUsePMBitmapFont" => u64::from(self.pgl_use_font_of_id(word(1), word(2), word(3), word(4))),
            "pglCopyContext" => u64::from(self.pgl_copy(word(1), word(2), word(3))),
            // No context draws colour indices.
            "pglSelectColorIndexPalette" => 0,
            "pglQueryCapability" => if self.pgl_works() { OPENGL_IN_PM } else { NO_OPENGL },
            "pglQueryVersion" => {
                for (at, v) in a[1..3].iter().zip(PGL_VERSION) { program.write(*at, &v.to_le_bytes()); }
                0
            }
            _ => {
                log::debug!("[STUB] {name}");
                0
            }
        }
    }

    /// The configuration `which`, or the list of all, in the program's
    /// memory.
    fn pgl_configs(&self, program: Program, which: Option<usize>) -> u64 {
        let mut state = self.shared.opengl.lock_or_recover();
        let at = match state.configs {
            Some(at) => at,
            None => {
                let Some(at) = self.opengl_keep(&configs(0, program.is_wide).bytes) else { return 0 };
                if self.write_bytes_at(GuestPtr::narrow(at), &configs(at, program.is_wide).bytes).is_none() { return 0 }
                *state.configs.insert(at)
            }
        };
        let all = configs(at, program.is_wide);
        u64::from(which.map_or(all.list, |i| all.of[i]))
    }

    /// A context in the graphics process, or `None`.
    fn pgl_new(&self, link: &Arc<GpuLink>, state: &mut OpenGl, share: u32, is_double: bool, is_direct: bool) -> Option<u32> {
        let id = state.last_context.checked_add(1)?;
        state.last_context = id;
        let context = Context::new(link.clone(), is_double, is_direct);
        let made = context.ask(Message::of_words(own::CREATE, &[id, share, u32::from(is_double)]))?;
        if made.answer.value == 0 { return None; }
        state.contexts.insert(id, context);
        Some(id)
    }

    /// Whether the host can draw: found out by a context that is not kept.
    fn pgl_works(&self) -> bool {
        let mut state = self.shared.opengl.lock_or_recover();
        if state.contexts.values().any(|c| !c.link.lost()) { return true; }
        let Some(link) = self.gpu_link() else { return false };
        let Some(id) = self.pgl_new(&link, &mut state, 0, false, true) else { return false };
        if let Some(c) = state.contexts.remove(&id) { c.queue(Message::of_words(own::DESTROY, &[id])); }
        true
    }

    fn pgl_create(&self, program: Program, visual: u64, share: u32, is_direct: bool) -> Option<u32> {
        let vid = program.read(visual, 4)?.first_chunk().map(|b| u32::from_le_bytes(*b))?;
        let is_double = *DOUBLE_BUFFERED.get((vid as usize).checked_sub(1)?)?;
        let mut state = self.shared.opengl.lock_or_recover();
        let link = if share == 0 { self.gpu_link()? } else { state.contexts.get(&share)?.link.clone() };
        self.pgl_new(&link, &mut state, share, is_double, is_direct)
    }

    /// (A current context stays, though that is no failure.)
    fn pgl_destroy(&self, id: u32) -> bool {
        let mut state = self.shared.opengl.lock_or_recover();
        if state.current.is_some_and(|c| c.0 == id) { return true; }
        let Some(mut c) = state.contexts.remove(&id) else { return false };
        self.pgl_drop_gpi(c.gpi.take());
        c.queue(Message::of_words(own::DESTROY, &[id]));
        state.windows.retain(|_, w| w.context != id);
        true
    }

    fn pgl_make_current(&self, id: u32, hwnd: u32) -> bool {
        let (is_done, shown) = {
            let mut state = self.shared.opengl.lock_or_recover();
            let size = self.window_size(hwnd);
            if id != 0 && (size.is_none() || !state.contexts.contains_key(&id)) { return false; }
            // The one before is flushed.
            let shown = self.opengl_present(&mut state, None);
            self.pgl_forget_windows(&mut state);
            let is_done = match size {
                Some(size) if id != 0 => {
                    // (The graphics process has one current context; another
                    // process is told by its own.)
                    if state.current.is_some_and(|c| c.0 != id) { unbind(&mut state); }
                    bind(&mut state, id, hwnd, size)
                }
                _ => {
                    unbind(&mut state);
                    true
                }
            };
            (is_done, shown)
        };
        if let Some(p) = shown { self.opengl_show(&p); }
        is_done
    }

    /// The buffers of windows that are gone go too.
    fn pgl_forget_windows(&self, state: &mut OpenGl) {
        let gone: Vec<u32> = state.windows.keys().copied().filter(|&w| self.window_size(w).is_none()).collect();
        for hwnd in gone {
            state.windows.remove(&hwnd);
            for c in state.contexts.values_mut() {
                if c.pictures.remove(&hwnd).is_some() { c.queue(Message::of_words(own::FORGET, &[hwnd])); }
            }
        }
    }

    /// Give the current window's buffers its size of now.
    pub(super) fn opengl_follow_window(&self, state: &mut OpenGl) {
        let Some((id, hwnd)) = state.current else { return };
        // (A bitmap the program has grabbed keeps its size.)
        if state.contexts.get(&id).and_then(|c| c.gpi.as_ref()).is_some_and(|g| g.is_grabbed) { return; }
        let has = state.contexts.get(&id).and_then(|c| c.pictures.get(&hwnd)).map(|p| (p.width(), p.height()));
        let Some(size) = self.window_size(hwnd) else { return };
        if has.is_some_and(|has| has != of_buffers(size)) { bind(state, id, hwnd, size); }
    }

    /// Bring what is to be shown: `swapped`'s back buffer, or the front one
    /// of the current window when it is drawn into. `None`: nothing is.
    pub(super) fn opengl_present(&self, state: &mut OpenGl, swapped: Option<u32>) -> Option<Present> {
        let (id, hwnd) = match swapped { Some(hwnd) => (state.windows.get(&hwnd)?.context, hwnd), None => state.current? };
        let context = state.contexts.get(&id)?;
        if if swapped.is_some() { !context.is_double } else { !context.shows_front } { return None; }
        let answer = context.ask(Message::of_words(own::PRESENT, &[id, hwnd, u32::from(swapped.is_none())]))?.answer;
        if answer.value == 0 { return None; }
        let due = swapped.and_then(|w| state.windows.get(&w)).map(|w| (w.due.clone(), 1));
        Some(Present { hwnd, picture: context.pictures.get(&hwnd)?.clone(), due })
    }

    /// Draw a picture into its window, when it is due.
    pub(super) fn opengl_show(&self, p: &Present) {
        if let Some((due, periods)) = &p.due {
            let mut due = due.lock_or_recover();
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            *due = pacing::next_deadline(*due, Instant::now(), pacing::shown_period() * *periods);
        }
        let Some((_, height)) = self.window_size(p.hwnd) else { return };
        let target = self.shared.window_mgr.lock_or_recover().window_draw_target(p.hwnd);
        self.draw_picture(target, &p.picture, height);
    }
}

/// `pglChooseConfig`'s attributes with their values, zeros among them;
/// `None` when the list cannot be read to its end.
fn with_values(attribute: &dyn Fn(usize) -> Option<i32>) -> Option<Vec<i32>> {
    let mut all = Vec::new();
    while all.len() < MAX_ATTRIBUTES {
        let name = attribute(all.len())?;
        if name == 0 { return Some(all); }
        all.push(name);
        if matches!(name, 2 | 3 | 7..=17) { all.push(attribute(all.len())?); }
    }
    None
}

/// The size of the buffers of a window of `size`.
pub(super) fn of_buffers((w, h): (u32, u32)) -> (u32, u32) { (w.clamp(1, MAX_PIXMAP_DIM), h.clamp(1, MAX_PIXMAP_DIM)) }

fn unbind(state: &mut OpenGl) {
    if let Some(c) = state.context() { c.queue(Message::of_words(own::CURRENT, &[0; 4])); }
    state.current = None;
}

/// Make `id` current on `hwnd`; without it, none is.
fn bind(state: &mut OpenGl, id: u32, hwnd: u32, size: (u32, u32)) -> bool {
    let Some(c) = state.contexts.get_mut(&id) else { return false };
    let (w, h) = of_buffers(size);
    let made = c.ask(Message::of_words(own::CURRENT, &[id, hwnd, w, h])).filter(|r| r.answer.value != 0);
    let has_picture = made.is_some_and(|r| {
        if let Some(p) = r.memory.and_then(|fd| SharedPixmap::open(fd, w, h).ok()) { c.pictures.insert(hwnd, Arc::new(p)); }
        c.pictures.get(&hwnd).is_some_and(|p| (p.width(), p.height()) == (w, h))
    });
    if !has_picture {
        c.queue(Message::of_words(own::FORGET, &[hwnd]));
        c.queue(Message::of_words(own::CURRENT, &[0; 4]));
        c.pictures.remove(&hwnd);
        state.current = None;
        return false;
    }
    state.current = Some((id, hwnd));
    let windows: &mut HashMap<u32, Shown> = &mut state.windows;
    windows.entry(hwnd).or_insert_with(|| Shown { context: id, due: Arc::new(Mutex::new(Instant::now())) }).context = id;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configuration_is_chosen_by_its_attributes() {
        // The book's example.
        assert_eq!(choose(&[4, 8, 4, 9, 4, 10, 4, 5]), Some(0));
        assert_eq!(choose(&[4]), Some(1));
        assert_eq!(choose(&[4, 18, 12, 16, 13, 1, 3, 0, 2, 32]), Some(1));
        assert_eq!(choose(&[5]), None, "colour indices");
        assert_eq!(choose(&[4, 5, 18]), None);
        assert_eq!(choose(&[4, 12, 32]), None, "a deeper buffer than there is");
        assert_eq!([choose(&[4, 5, 14, 16, 17, 8]), choose(&[4, 14, 17])], [Some(0), None], "accumulation buffers");
        assert_eq!(choose(&[4, 6]), None, "stereo");
        assert_eq!(choose(&[4, 3, 1]), None, "an overlay");
    }

    #[test]
    fn a_value_of_zero_does_not_end_the_attributes() {
        let list = [4, 12, 0, 5, 0, 99];
        assert_eq!(with_values(&|i| list.get(i).copied()), Some(vec![4, 12, 0, 5]));
        assert_eq!(with_values(&|i| [4, 12].get(i).copied()), None);
        assert_eq!(with_values(&|_| Some(4)), None);
    }

    /// `pgl.h`'s structure at both widths, each found by the list and by the
    /// one before.
    #[test]
    fn configurations_lie_as_pgl_h_has_them() {
        for (is_wide, size) in [(false, 88), (true, 96)] {
            let all = configs(0x1000, is_wide);
            let word = |at: u32| u32::from_le_bytes(*all.bytes[(at - 0x1000) as usize..].first_chunk().unwrap());
            let pointer = if is_wide { 8 } else { 4 };
            assert_eq!([word(all.list), word(all.list + pointer), word(all.list + 2 * pointer)], [all.of[0], all.of[1], 0]);
            assert_eq!([word(all.of[0] + size - pointer), word(all.of[1] + size - pointer)], [all.of[1], 0]);
            assert_eq!([0, 13, 16].map(|i| word(all.of[1] + 4 * i)), [2, 0, 24]);
            let magic = if is_wide { 20 } else { 8 };
            for p in [all.of[0], all.of[1], all.list] { assert_eq!((p % 16, word(p - 4), word(p - magic)), (0, 0, KEPT_MAGIC)); }
        }
    }
}
