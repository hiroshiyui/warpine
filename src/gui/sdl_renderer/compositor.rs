// SPDX-License-Identifier: GPL-3.0-or-later

//! Desktop compositors: how the PM frames get onto the host window.
//!
//! [`SdlRenderer`](super::SdlRenderer) works out *what* to show — frame
//! placements, chrome pixmaps, damage — and hands it to a [`Compositor`] as
//! a [`Scene`]. Two backends exist:
//!
//! * [`SoftwareCompositor`] keeps a desktop-sized pixel buffer, redraws only
//!   the damaged rectangles into it and uploads those to one streaming
//!   texture, on SDL's `software` renderer. Its output is the reference for
//!   the golden-image tests and it is the default on the headless `dummy` /
//!   `offscreen` video drivers.
//! * [`LayeredCompositor`] keeps one texture per frame (client content plus
//!   chrome) and one per open pull-down, re-renders a frame's texture only
//!   when its content or chrome changes, and draws the desktop as textured
//!   quads on whichever SDL renderer the platform offers (OpenGL, Vulkan,
//!   Metal, Direct3D, or SDL_GPU via `SDL_RENDER_DRIVER=gpu`) with vsync.
//!   Moving a window costs no pixel work, and nothing is copied
//!   desktop-wide on the CPU. It is the default on real displays.
//!
//! `WARPINE_COMPOSITOR=software|layered` overrides the choice. GPI drawing
//! stays on the CPU either way (the surfaces in `gui/surface.rs`).

use std::collections::HashSet;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use log::{info, warn};
use sdl3::pixels::{Color, PixelFormat};
use sdl3::render::{BlendMode, Canvas, FRect, Texture, TextureCreator};
use sdl3::video::{Window, WindowContext};
use crate::gui::cursor::CursorMark;
use crate::gui::desktop_events;
use crate::gui::scale;
use sdl3::render::ScaleMode;
use crate::gui::damage::{Damage, Rect, blit_clipped, fill_clipped};
use crate::gui::surface::{MAX_SURFACE_DIM, SharedSurface};
use crate::loader::MutexExt;
use crate::gui::effects::{self, Picture, Pose};
use crate::gui::menu_fade::Fade;
use crate::gui::window_effects::{posed_extent, State};
use super::{ChromeCache, FramePlacement, desktop_bg, draw_placed_frame};

mod remote;
pub(super) use remote::RemoteDesktop;

/// Environment variable that picks the compositor (`software` or `layered`).
pub(crate) const COMPOSITOR_ENV: &str = "WARPINE_COMPOSITOR";

/// SDL's software renderer, by name.
const SOFTWARE_RENDERER: &std::ffi::CStr = c"software";

/// SDL hint asking the renderer to synchronise presents with the display.
const RENDER_VSYNC_HINT: &str = "SDL_RENDER_VSYNC";

/// Largest frame texture, per side. Client surfaces are capped at
/// `MAX_SURFACE_DIM`, so a larger frame would add only chrome; GPUs that
/// cannot hold this much fail texture creation and the frame is skipped.
const MAX_LAYER_DIM: i32 = MAX_SURFACE_DIM as i32;

/// Window title of the desktop.
const DESKTOP_TITLE: &str = "Warpine \u{2014} OS/2 Compatibility Layer";

/// One frame of a [`Scene`].
pub(super) struct SceneFrame<'a> {
    pub placement: &'a FramePlacement,
    pub surface: &'a SharedSurface,
    pub chrome: &'a ChromeCache,
    /// The PM text cursor laid over the client pels (see `gui::cursor`).
    pub cursor: Option<CursorMark>,
    /// Whether the frame casts a shadow (ADR-0195); its open menus always do.
    pub shadow: bool,
    /// Whether the desktop server may animate it as it opens and closes
    /// (ADR-0216); an in-process desktop decides by `pose`.
    pub animated: bool,
    /// Whether it is maximized or an icon, for the server's effects.
    pub state: State,
    /// How it is drawn in a window effect (ADR-0216); `None` outside one.
    /// Only for a compositor that `draws_effects`.
    pub pose: Option<Pose>,
}

impl SceneFrame<'_> {
    /// Everything it paints or shades.
    fn extent(&self) -> Rect {
        match &self.pose {
            Some(pose) => posed_extent(self.placement.frame, pose, self.shadow),
            None => shadowed_extent(self.placement, self.shadow),
        }
    }

    /// Whether it hides all of `r`.
    fn hides(&self, r: &Rect) -> bool {
        self.pose.is_none() && self.placement.opaque && self.placement.frame.contains(r)
    }

    /// Its whole picture at `dp`, as it is drawn outside an effect, for
    /// [`Posed`].
    pub fn picture(&self, dp: f64) -> Picture {
        // On the desktop's own grid: at a fractional scale the pels' cells
        // differ in size with their place.
        let (at, r) = ((self.placement.frame.x0, self.placement.frame.y0), grid_rect(self.placement.frame, dp));
        let (w, h) = (r.width() as usize, r.height() as usize);
        let mut pixels = vec![0u32; w * h];
        let mut fb = self.surface.lock_or_recover();
        if dp == 1.0 {
            let p = self.placement.alone((-at.0, -at.1));
            draw_placed_frame(&mut pixels, w, &p, &fb, self.chrome, p.frame, false);
            if let Some(c) = &self.cursor {
                c.apply(&mut pixels, w, (p.client.x0, p.client.y0), fb.height, cursor_clip(&p));
            }
        } else {
            let p = self.placement.alone((0, 0));
            super::draw_placed_frame_at_scale(&mut pixels, w, dp, at, &p, &mut fb, self.chrome,
                                              self.cursor.as_ref(), p.frame, false);
        }
        Picture { w, h, pixels }
    }
}

/// A window in an effect (ADR-0216), drawn from its picture.
pub(super) struct Posed<'a> {
    pub picture: &'a Picture,
    /// Where the window itself is, or was.
    pub frame: Rect,
    pub pose: Pose,
    pub shadow: bool,
}

impl Posed<'_> {
    /// Draw it, with its shadow, inside pel rectangle `clip` of a desktop
    /// in host pixels at `dp`.
    pub fn draw(&self, buf: &mut [u32], buf_w: usize, dp: f64, clip: Rect) {
        let (at, opacity) = (self.pose.rect(self.frame), self.pose.opacity());
        if self.shadow { crate::gui::shadow::draw_faded(buf, buf_w, dp, (0, 0), &[at], clip, opacity); }
        effects::blend(buf, buf_w, self.picture, grid_rect(at, dp), grid_rect(clip, dp), opacity);
    }
}

/// A closed window fading out (ADR-0216).
pub(super) struct Closed<'a> {
    /// The index of the frame it is drawn right before (their number:
    /// above all).
    pub below: usize,
    /// Its own number, by which its texture is kept.
    pub id: u64,
    pub posed: Posed<'a>,
}

/// Everything frame `p` paints or shades (ADR-0195): the frame, with its
/// shadow when `shadow`, and its open pull-down and cascades with theirs.
pub(super) fn shadowed_extent(p: &FramePlacement, shadow: bool) -> Rect {
    let frame = if shadow { crate::gui::shadow::grown(p.frame) } else { p.frame };
    std::iter::once(p.pulldown).chain(p.cascades).filter(|m| !m.is_empty())
        .fold(frame, |r, m| r.union(&crate::gui::shadow::grown(m)))
}

/// The boxes of a pop-up menu's open levels, its `parts` at `rect`, and
/// how opaque each is, shading as one group.
fn overlay_levels(parts: &[Rect], rect: Rect, fade: Fade) -> Vec<(Rect, u32)> {
    parts.iter().enumerate().map(|(i, p)| (p.offset(rect.x0, rect.y0), fade.of(i))).collect()
}

/// The pop-up menu's shadow (ADR-0195), its open levels as one group,
/// inside pel rectangle `clip` of `buf` (host pixels at `dp`, its top-left
/// pel `origin`).
fn shade_overlay(buf: &mut [u32], buf_w: usize, dp: f64, origin: (i32, i32), o: &Overlay, clip: Rect) {
    crate::gui::shadow::draw_menus(buf, buf_w, dp, origin, &overlay_levels(&o.parts, o.rect, o.fade), clip);
}

/// The texture paths' shadows (ADR-0195): a single box as nine slices of
/// one small picture, a group of boxes (a menu and its cascades) as one
/// picture of its own, kept while it is drawn.
struct Shades {
    slices: Option<ShadowPicture>,
    /// Group pictures by their boxes, relative to the group's extent.
    groups: HashMap<Vec<Rect>, Texture<'static>>,
    used: std::collections::HashSet<Vec<Rect>>,
    dp: f64,
    /// The canvas in pels: boxes are cut to its reach (`shadow::clip_boxes`).
    screen: Rect,
}

impl Shades {
    fn new() -> Shades {
        Shades { slices: None, groups: HashMap::new(), used: Default::default(), dp: 0.0, screen: Rect::EMPTY }
    }

    /// Before drawing a frame at `dp`: the pictures made again for a new
    /// scale, and group pictures not drawn last time dropped.
    fn begin(&mut self, creator: &'static TextureCreator<WindowContext>, dp: f64, (w, h): (u32, u32)) {
        self.screen = Rect::at(0, 0, w.min(i32::MAX as u32) as i32, h.min(i32::MAX as u32) as i32);
        if self.dp != dp || self.slices.is_none() {
            self.slices = ShadowPicture::new(creator, dp);
            self.groups.clear();
            self.dp = dp;
        }
        let used = std::mem::take(&mut self.used);
        self.groups.retain(|k, _| used.contains(k));
    }

    /// Draw the shadow of `boxes`, shading as one group, on `canvas`.
    fn draw(&mut self, canvas: &mut Canvas<Window>, creator: &'static TextureCreator<WindowContext>, boxes: &[Rect]) {
        self.draw_faded(canvas, creator, boxes, effects::OPAQUE);
    }

    /// Draw the shadow of an open menu's levels, their boxes and how opaque
    /// each is ([`crate::gui::shadow::menu_groups`]).
    fn draw_menus(&mut self, canvas: &mut Canvas<Window>, creator: &'static TextureCreator<WindowContext>, levels: &[(Rect, u32)]) {
        for (boxes, opacity) in crate::gui::shadow::menu_groups(levels) { self.draw_faded(canvas, creator, &boxes, opacity); }
    }

    /// [`Self::draw`], as dense as `opacity` (of 255) says.
    fn draw_faded(&mut self, canvas: &mut Canvas<Window>, creator: &'static TextureCreator<WindowContext>, boxes: &[Rect], opacity: u32) {
        // A client's boxes may be any size: only their part within the
        // screen's reach is drawn (code review, round four).
        let boxes = crate::gui::shadow::clip_boxes(boxes, self.screen);
        let boxes = boxes.as_slice();
        match boxes {
            [] => {}
            [b] if !crate::gui::shadow::slice_places(*b).is_empty() => if let Some(s) = &mut self.slices { s.draw(canvas, *b, opacity) },
            _ => {
                let ext = crate::gui::shadow::group_extent(boxes);
                let key: Vec<Rect> = boxes.iter().map(|b| b.offset(-ext.x0, -ext.y0)).collect();
                if !self.groups.contains_key(&key) {
                    let (_, (w, h), px) = crate::gui::shadow::group_picture(&key, self.dp);
                    if w == 0 || h == 0 { return; }
                    let made = creator.create_texture_static(PixelFormat::ARGB8888, w, h).map_err(|e| e.to_string())
                        .and_then(|mut t| {
                            t.set_blend_mode(BlendMode::Blend);
                            t.set_scale_mode(ScaleMode::Nearest);
                            t.update(None, bytemuck::cast_slice(&px), w as usize * 4).map_err(|e| e.to_string())?;
                            Ok(t)
                        });
                    match made {
                        Ok(t) => { self.groups.insert(key.clone(), t); }
                        Err(e) => { warn!("[GUI] no shadow picture for a menu: {e}"); return; }
                    }
                }
                if let Some(t) = self.groups.get_mut(&key) {
                    t.set_alpha_mod(opacity as u8);
                    if let Err(e) = canvas.copy(t, None::<FRect>, frect(ext)) {
                        warn!("[GUI] drawing a menu's shadow failed: {e}");
                    }
                }
                self.used.insert(key);
            }
        }
    }
}

/// Something drawn over all frames: an open pop-up menu, a composition.
pub(super) struct Overlay<'a> {
    /// Where it goes on the desktop: the rectangle holding its parts.
    pub rect: Rect,
    /// What of `rect` shows (`rect`-relative): a pop-up menu and its open
    /// cascades.
    pub parts: Vec<Rect>,
    /// Its pixels, `rect`-sized, top row first.
    pub pixels: &'a [u32],
    /// At a scale, the same drawn in host pixels (HiDPI step 4).
    pub hires: Option<&'a [u32]>,
    /// Changes whenever `pixels` or `rect` do.
    pub generation: u64,
    /// Whether it casts a shadow (a pop-up menu does, ADR-0195; an input
    /// method's composition does not, ADR-0197).
    pub shadow: bool,
    /// How opaque its parts are: a pop-up menu fading in (ADR-0216).
    pub fade: Fade,
    /// Whether its program gets all input while it shows: a menu's does, a
    /// composition's does not.
    pub takes_input: bool,
}

/// What to show: the visible frames back to front, and what changed.
pub(super) struct Scene<'a> {
    pub frames: Vec<SceneFrame<'a>>,
    /// The closed windows still fading out (ADR-0216).
    pub closing: Vec<Closed<'a>>,
    /// Desktop areas whose pixels may differ from the last composite.
    pub damage: &'a Damage,
    /// Frames whose chrome (title, border, menu, pull-down) changed.
    pub chrome_changed: &'a HashSet<u32>,
    /// Everything must be redrawn (start-up, host window resized or
    /// exposed, render device reset).
    pub full: bool,
    /// Drawn over the frames.
    pub overlay: Option<Overlay<'a>>,
}

impl Scene<'_> {
    /// Draw the closed windows that lie right below frame `i`.
    fn draw_closing(&self, i: usize, buf: &mut [u32], buf_w: usize, dp: f64, clip: Rect) {
        for c in self.closing.iter().filter(|c| c.below == i) {
            c.posed.draw(buf, buf_w, dp, clip);
        }
    }
}

/// Puts a [`Scene`] on the desktop window.
pub(super) trait Compositor {
    /// Backend and SDL renderer, for logs.
    fn describe(&self) -> String;
    /// The desktop window.
    fn window(&self) -> &Window;
    /// Desktop size in pixels.
    fn size(&self) -> (u32, u32);
    /// The host window now holds `w` × `h` pels.
    fn resize(&mut self, w: u32, h: u32);
    /// A host event's pointer position in pels (ADR-0159 addendum).
    fn to_pels(&self, e: &mut sdl3::event::Event);
    /// Draw `scene` and present it; returns the time spent uploading and
    /// presenting.
    fn compose(&mut self, scene: &Scene) -> Duration;
    /// The desktop as last composed: `(pixels, width, height)`, pixels
    /// `0x00RRGGBB`, top row first.
    fn snapshot(&mut self) -> (Vec<u32>, u32, u32);
    /// Whether it takes the frames' surface changes itself (to refresh its
    /// copies of them). When it does not, the renderer takes them and
    /// damages only them on a frame that stayed in place.
    fn takes_surface_changes(&self) -> bool { false }
    /// Whether it draws window effects (ADR-0216): the software one, so
    /// far.
    fn draws_effects(&self) -> bool { false }
}

/// Which [`Compositor`] to create.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompositorKind {
    Software,
    Layered,
}

impl CompositorKind {
    /// The backend named by `requested` (the [`COMPOSITOR_ENV`] value), else
    /// `Layered` on a real display and `Software` on the headless drivers,
    /// whose output the golden-image tests compare.
    pub fn choose(requested: Option<&str>, real_display: bool) -> CompositorKind {
        match requested.map(str::trim) {
            Some(s) if s.eq_ignore_ascii_case("software") => CompositorKind::Software,
            Some(s) if s.eq_ignore_ascii_case("layered") => CompositorKind::Layered,
            other => {
                if let Some(s) = other.filter(|s| !s.is_empty()) {
                    warn!("[GUI] {COMPOSITOR_ENV}={s} is not 'software' or 'layered'; using the default");
                }
                if real_display { CompositorKind::Layered } else { CompositorKind::Software }
            }
        }
    }
}

/// The desktop's window for a `w` × `h`-pel desktop: that many pels at the
/// session's scale (ADR-0159 addendum).
fn desktop_window(video: &sdl3::VideoSubsystem, w: u32, h: u32) -> Window {
    let dp = scale::active_dp();
    let (pw, ph) = scale::to_host(w, h, dp);
    let mut builder = video.window(DESKTOP_TITLE, pw, ph);
    builder.position_centered().resizable().high_pixel_density();
    // A login session's desktop fills its display (ADR-0206).
    if crate::login_session::fullscreen() { builder.fullscreen(); }
    let mut window = builder.build().expect("Failed to create desktop SDL window");
    crate::gui::assets::set_window_icon(&mut window);
    // The size is in points: where a point holds several pixels, fewer of
    // them make the same host pixels.
    let k = scale::points_per_pel(dp, window.pixel_density());
    if k != dp {
        let (pw, ph) = scale::to_host(w, h, k);
        if let Err(e) = window.set_size(pw, ph) { warn!("[GUI] cannot size the desktop window ({e})"); }
    }
    window
}

/// The canvas draws a `w` × `h`-pel desktop at the session's scale: its
/// logical size is the desktop's in pels, so the renderer scales every
/// frame up, and pointer positions convert back (ADR-0159 addendum, step
/// 2a). At scale 1 nothing changes.
fn present_in_pels(canvas: &mut Canvas<Window>, w: u32, h: u32) {
    if scale::active_dp() == 1.0 { return; }
    let mode = sdl3::sys::render::SDL_LOGICAL_PRESENTATION_LETTERBOX;
    if let Err(e) = canvas.set_logical_size(w, h, mode) {
        warn!("[GUI] cannot present the desktop at {w}x{h} pels ({e}); unscaled");
    }
}

/// The desktop's size in pels for `canvas`: its window's host pixels at
/// the session's scale; the canvas presents it so.
fn canvas_pels(canvas: &mut Canvas<Window>) -> (u32, u32) {
    // The window's pixels, not the render output's: that is the logical
    // presentation's rectangle once one is set.
    let (hw, hh) = canvas.window().size_in_pixels();
    let (w, h) = scale::to_pels(hw, hh, scale::active_dp());
    present_in_pels(canvas, w, h);
    (w, h)
}

/// A host event's pointer position in pels of `canvas`'s desktop. A finger's
/// stays a part of the window, which `desktop_events::finger` turns into pels.
fn event_to_pels(canvas: &Canvas<Window>, e: &mut sdl3::event::Event) {
    if scale::active_dp() != 1.0 && desktop_events::is_mouse(e) { e.convert_coords(canvas); }
}

/// Create the desktop window and a `kind` compositor for it. A layered
/// compositor falls back to software if no renderer can be created.
pub(super) fn create(video: &sdl3::VideoSubsystem, w: u32, h: u32, kind: CompositorKind)
                     -> Box<dyn Compositor> {
    let compositor: Box<dyn Compositor> = match kind {
        CompositorKind::Software => Box::new(SoftwareCompositor::new(desktop_window(video, w, h))),
        CompositorKind::Layered => {
            sdl3::hint::set(RENDER_VSYNC_HINT, "1");
            // Let SDL pick the best renderer (`SDL_RENDER_DRIVER` overrides).
            match sdl3::render::create_renderer(desktop_window(video, w, h), None) {
                Ok(canvas) => Box::new(LayeredCompositor::new(canvas)),
                Err(e) => {
                    warn!("[GUI] no renderer for the layered compositor ({e}); using software");
                    Box::new(SoftwareCompositor::new(desktop_window(video, w, h)))
                }
            }
        }
    };
    info!("[GUI] compositor: {}", compositor.describe());
    compositor
}

/// Whether a frame failed to reach the display, logged once a process.
static PRESENT_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Show `canvas`'s frame, logging the first failure with SDL's reason, once
/// a process (it was ignored). A driver that cannot reach its device may
/// still report success here and show nothing: NVIDIA's own without its
/// device files did (`ci/check_desktop.sh`'s `pkg-local`, 2026-12-11), and
/// neither this nor reading the renderer's pixels back caught it.
fn present(canvas: &mut Canvas<Window>) {
    if !canvas.present() && !PRESENT_FAILED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        warn!("[GUI] a frame did not reach the display (SDL renderer '{}'): {}",
              canvas.renderer_name, sdl3::get_error());
    }
}

/// A streaming texture of `w` × `h` pixels (XRGB, no blending).
fn xrgb_texture(creator: &'static TextureCreator<WindowContext>, w: u32, h: u32)
                -> Result<Texture<'static>, String> {
    let mut t = creator
        .create_texture_streaming(PixelFormat::ARGB8888, w, h)
        .map_err(|e| e.to_string())?;
    t.set_blend_mode(BlendMode::None);
    // Scaled up sharply at a whole scale, smoothly at a fractional one.
    t.set_scale_mode(if scale::is_whole(scale::active_dp()) { ScaleMode::Nearest } else { ScaleMode::Linear });
    Ok(t)
}

/// Make `pixels` opaque: a texture drawn in a window effect is blended by
/// its alpha, which Warpine's own `0x00RRGGBB` pixels leave 0.
fn make_opaque(pixels: &mut [u32]) {
    for p in pixels { *p |= 0xFF00_0000; }
}

/// [`make_opaque`] for a copy of `pixels`.
fn opaque(pixels: &[u32]) -> Vec<u32> { pixels.iter().map(|p| p | 0xFF00_0000).collect() }

/// Copy `src` (all, without one) of `texture`, whose pixels are opaque, to
/// `dst` of `canvas`, blended with `opacity` (of 255; a menu fading in).
fn copy_faded(canvas: &mut Canvas<Window>, texture: &mut Texture, src: Option<FRect>, dst: FRect, opacity: u32) -> Result<(), sdl3::Error> {
    if opacity >= effects::OPAQUE { return canvas.copy(texture, src, dst); }
    texture.set_blend_mode(BlendMode::Blend);
    texture.set_alpha_mod(opacity as u8);
    let copied = canvas.copy(texture, src, dst);
    texture.set_alpha_mod(effects::OPAQUE as u8);
    texture.set_blend_mode(BlendMode::None);
    copied
}

/// A window in an effect as the texture paths draw it.
#[derive(Debug, Clone, Copy)]
struct PosedTexture {
    /// Where the window itself is, or was.
    frame: Rect,
    pose: Pose,
    shadow: bool,
}

impl PosedTexture {
    /// Draw it on `canvas` from `src`, host pixels at `dp`, of `texture`,
    /// whose pixels are opaque: scaled by the renderer's linear filter,
    /// faded with its shadow. As [`Posed::draw`], within the renderer's
    /// rounding.
    fn draw(&self, canvas: &mut Canvas<Window>, creator: &'static TextureCreator<WindowContext>, shades: &mut Shades,
            texture: &mut Texture, src: Rect) {
        let (at, opacity, dp) = (self.pose.rect(self.frame), self.pose.opacity(), shades.dp);
        if self.shadow { shades.draw_faded(canvas, creator, &[at], opacity); }
        // The same host pixels as the CPU paths'.
        let host = grid_rect(at, dp);
        let to = |i: i32| (f64::from(i) / dp) as f32;
        let dst = FRect::new(to(host.x0), to(host.y0), to(host.width()), to(host.height()));
        let sharp = texture.scale_mode();
        texture.set_scale_mode(ScaleMode::Linear);
        texture.set_blend_mode(BlendMode::Blend);
        texture.set_alpha_mod(opacity as u8);
        if let Err(e) = canvas.copy(texture, frect(src), dst) {
            warn!("[GUI] drawing a window in an effect failed: {e}");
        }
        texture.set_alpha_mod(effects::OPAQUE as u8);
        texture.set_blend_mode(BlendMode::None);
        texture.set_scale_mode(sharp);
    }
}

/// Upload the `src` rectangle of `buf` (rows `buf_w` pixels apart) to the
/// same-sized rectangle at `dst` of `texture`.
///
/// `Texture::update` (`SDL_UpdateTexture`) reads `height` rows of `width`
/// pixels, `buf_w * 4` bytes apart, from the start of the slice it gets, and
/// sdl3-rs does not check that the slice holds them; this function does, and
/// refuses rectangles that do not lie inside `buf`.
fn upload(texture: &mut Texture, dst: (i32, i32), buf: &[u32], buf_w: usize, src: Rect)
          -> Result<(), String> {
    if src.is_empty() { return Ok(()); }
    if dst.0 < 0 || dst.1 < 0 {
        return Err(format!("upload to {dst:?} outside the texture"));
    }
    let Some(span) = upload_span(src, buf.len(), buf_w) else {
        return Err(format!("upload of {src:?} outside the {buf_w}-wide buffer of {} pixels", buf.len()));
    };
    let pixels = &buf[span];
    let area = sdl3::rect::Rect::new(dst.0, dst.1, src.width() as u32, src.height() as u32);
    texture.update(area, bytemuck::cast_slice(pixels), buf_w * 4).map_err(|e| e.to_string())
}

/// The pixels SDL reads to upload the non-empty rectangle `src` of a
/// `buf_w`-wide buffer of `len` pixels: from its first pixel to its last;
/// `None` unless `src` lies inside the buffer.
fn upload_span(src: Rect, len: usize, buf_w: usize) -> Option<std::ops::Range<usize>> {
    let buf_h = len / buf_w.max(1);
    let inside = src.x0 >= 0 && src.y0 >= 0 && !src.is_empty()
        && src.x1 as usize <= buf_w && src.y1 as usize <= buf_h;
    inside.then(|| src.y0 as usize * buf_w + src.x0 as usize
                   ..(src.y1 as usize - 1) * buf_w + src.x1 as usize)
}

/// Copy rectangle `r` (inside the buffer) of `buf` (`buf_w` pels a row)
/// into `out`, row after row.
pub(super) fn copy_rect(buf: &[u32], buf_w: usize, r: Rect, out: &mut Vec<u32>) {
    out.clear();
    for y in r.y0..r.y1 {
        let start = y as usize * buf_w;
        out.extend_from_slice(&buf[start + r.x0 as usize..start + r.x1 as usize]);
    }
}

fn frect(r: Rect) -> FRect {
    FRect::new(r.x0 as f32, r.y0 as f32, r.width() as f32, r.height() as f32)
}

/// The texture paths' shadow (ADR-0195): one small blended ARGB picture of
/// it at the session's scale, drawn as nine slices under each box.
struct ShadowPicture {
    texture: Texture<'static>,
    dp: f64,
}

impl ShadowPicture {
    fn new(creator: &'static TextureCreator<WindowContext>, dp: f64) -> Option<ShadowPicture> {
        let (side, px) = crate::gui::shadow::slices(dp);
        let mut texture = creator.create_texture_static(PixelFormat::ARGB8888, side, side)
            .map_err(|e| warn!("[GUI] no shadow texture: {e}")).ok()?;
        texture.set_blend_mode(BlendMode::Blend);
        texture.set_scale_mode(ScaleMode::Nearest);
        texture.update(None, bytemuck::cast_slice(&px), side as usize * 4)
            .map_err(|e| warn!("[GUI] shadow texture upload failed: {e}")).ok()?;
        Some(ShadowPicture { texture, dp })
    }

    /// Draw box `b`'s shadow on `canvas` (logical pels), as dense as
    /// `opacity` says.
    fn draw(&mut self, canvas: &mut Canvas<Window>, b: Rect, opacity: u32) {
        self.texture.set_alpha_mod(opacity as u8);
        for (src, dst) in crate::gui::shadow::slice_places(b) {
            if let Err(e) = canvas.copy(&self.texture, frect(grid_rect(src, self.dp)), frect(dst)) {
                warn!("[GUI] drawing a shadow failed: {e}");
                return;
            }
        }
    }
}

fn bg_color() -> Color {
    let bg = desktop_bg();
    Color::RGB((bg >> 16) as u8, (bg >> 8) as u8, bg as u8)
}

// ── Software ──────────────────────────────────────────────────────────────

/// CPU compositing into one desktop buffer, uploaded to one texture.
pub(super) struct SoftwareCompositor {
    canvas:  Canvas<Window>,
    /// The canvas's texture factory, kept for the life of the process so the
    /// lifetime-checked texture can be `'static` (no `unsafe_textures`).
    creator: &'static TextureCreator<WindowContext>,
    texture: Texture<'static>,
    buffer:  Vec<u32>,
    width:   u32,
    height:  u32,
    /// At a scale other than 1, the desktop in host pixels, which is
    /// presented in place of `buffer` (ADR-0159).
    host: Option<HostDesk>,
}

impl SoftwareCompositor {
    fn new(window: Window) -> Self {
        // All drawing is done on the CPU; SDL's software renderer avoids a
        // GPU round trip for one full-window texture.
        let canvas = sdl3::render::create_renderer(window, Some(SOFTWARE_RENDERER))
            .expect("Failed to create desktop canvas");
        Self::with_canvas(canvas)
    }

    /// The desktop buffer composed on the CPU and presented through
    /// `canvas`, whichever renderer it is (an accelerated one presents with
    /// vsync).
    fn with_canvas(mut canvas: Canvas<Window>) -> Self {
        let (w, h) = canvas_pels(&mut canvas);
        let creator: &'static TextureCreator<WindowContext> =
            Box::leak(Box::new(canvas.texture_creator()));
        let texture = xrgb_texture(creator, w, h).expect("Failed to create desktop texture");
        let n = (w as usize).saturating_mul(h as usize);
        let host = HostDesk::new(creator, w, h);
        SoftwareCompositor { canvas, creator, texture, buffer: vec![desktop_bg(); n], width: w, height: h, host }
    }

    /// Upload the `damaged` parts of `buffer` to the texture and present.
    /// The texture keeps the rest from earlier frames.
    ///
    /// Uses `Texture::update` (`SDL_UpdateTexture`), which reads each
    /// rectangle straight out of `buffer` with the buffer's row pitch.
    fn present(&mut self, damaged: &[Rect]) {
        let w = self.width as usize;
        for r in damaged {
            let r = r.intersect(&Rect::at(0, 0, self.width as i32, self.height as i32));
            if let Err(e) = upload(&mut self.texture, (r.x0, r.y0), &self.buffer, w, r) {
                log::warn!("desktop texture update failed: {e}");
            }
        }
        if let Err(e) = self.canvas.copy(&self.texture, None::<FRect>, None::<FRect>) {
            log::warn!("canvas copy failed: {e}");
            return;
        }
        present(&mut self.canvas);
    }
}

impl Compositor for SoftwareCompositor {
    fn describe(&self) -> String {
        format!("software (SDL renderer '{}')", self.canvas.renderer_name)
    }

    fn draws_effects(&self) -> bool { true }

    fn window(&self) -> &Window { self.canvas.window() }

    fn to_pels(&self, e: &mut sdl3::event::Event) { event_to_pels(&self.canvas, e) }

    fn size(&self) -> (u32, u32) { (self.width, self.height) }

    fn resize(&mut self, w: u32, h: u32) {
        self.width  = w;
        self.height = h;
        present_in_pels(&mut self.canvas, w, h);
        match xrgb_texture(self.creator, w, h) {
            Ok(t) => self.texture = t,
            // The old texture stays; uploads past it fail and are logged.
            Err(e) => log::warn!("desktop texture of {w} x {h} not made: {e}"),
        }
        self.buffer = vec![desktop_bg(); (w as usize).saturating_mul(h as usize)];
        self.host = HostDesk::new(self.creator, w, h);
    }

    /// Each damaged rectangle is filled with the desktop background and the
    /// frames that reach into it are drawn back to front, skipping frames
    /// an opaque frame above hides there.
    fn compose(&mut self, scene: &Scene) -> Duration {
        if self.host.is_some() { return self.compose_host(scene); }
        let dw = self.width as usize;
        // The pictures of the frames in an effect, each made when first seen.
        let mut pictures: HashMap<usize, Picture> = HashMap::new();
        for &r in scene.damage.rects() {
            fill_clipped(&mut self.buffer, dw, r, r, desktop_bg());
            for (i, f) in scene.frames.iter().enumerate() {
                scene.draw_closing(i, &mut self.buffer, dw, 1.0, r);
                let p = f.placement;
                let visible = f.extent().intersect(&r);
                if visible.is_empty() || scene.frames[i + 1..].iter().any(|q| q.hides(&visible)) {
                    continue;
                }
                if let Some(pose) = f.pose {
                    let picture = &*pictures.entry(i).or_insert_with(|| f.picture(1.0));
                    Posed { picture, frame: p.frame, pose, shadow: f.shadow }.draw(&mut self.buffer, dw, 1.0, r);
                    continue;
                }
                if f.shadow { crate::gui::shadow::draw(&mut self.buffer, dw, 1.0, (0, 0), p.frame, r); }
                // The surface may have been resized since `p` was computed;
                // the blit clips to its current size.
                let fb = f.surface.lock_or_recover();
                draw_placed_frame(&mut self.buffer, dw, p, &fb, f.chrome, r, true);
                if let Some(c) = &f.cursor {
                    c.apply(&mut self.buffer, dw, (p.client.x0, p.client.y0), fb.height,
                            cursor_clip(p).intersect(&r));
                }
            }
            scene.draw_closing(scene.frames.len(), &mut self.buffer, dw, 1.0, r);
            if let Some(o) = &scene.overlay {
                if o.shadow { shade_overlay(&mut self.buffer, dw, 1.0, (0, 0), o, r); }
                draw_overlay(&mut self.buffer, dw, o, r);
            }
        }
        let started = Instant::now();
        self.present(scene.damage.rects());
        started.elapsed()
    }

    /// The desktop in pels: at a scale, the host pixels at the cells'
    /// centres.
    fn snapshot(&mut self) -> (Vec<u32>, u32, u32) {
        match &self.host {
            Some(d) => {
                // `WARPINE_HOST_DUMP=<file>`: the host pixels too, as a PPM
                // (a debugging aid for HiDPI, ADR-0159).
                if let Some(path) = std::env::var_os(super::HOST_DUMP_ENV) {
                    let mut ppm = format!("P6\n{} {}\n255\n", d.w, d.h).into_bytes();
                    ppm.extend(d.buffer.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
                    if let Err(e) = std::fs::write(&path, ppm) { warn!("[desktop] WARPINE_HOST_DUMP: {e}"); }
                }
                (sample_to(&d.buffer, (d.w, d.h), (self.width, self.height)), self.width, self.height)
            }
            None => (self.buffer.clone(), self.width, self.height),
        }
    }
}

impl SoftwareCompositor {
    /// [`Compositor::compose`] at a scale (ADR-0159 steps 2b and 4): each
    /// damaged rectangle's cells filled with the background and the frames
    /// that reach into it drawn at the scale, back to front.
    fn compose_host(&mut self, scene: &Scene) -> Duration {
        let Some(d) = self.host.as_mut() else { return Duration::ZERO };
        let host_screen = Rect::at(0, 0, d.w as i32, d.h as i32);
        let dw = d.w as usize;
        let mut presented = Vec::new();
        let mut pictures: HashMap<usize, Picture> = HashMap::new();
        for &r in scene.damage.rects() {
            let hr = grid_rect(r, d.dp).intersect(&host_screen);
            presented.push(hr);
            fill_clipped(&mut d.buffer, dw, hr, hr, desktop_bg());
            for (i, f) in scene.frames.iter().enumerate() {
                scene.draw_closing(i, &mut d.buffer, dw, d.dp, r);
                let p = f.placement;
                let visible = f.extent().intersect(&r);
                if visible.is_empty() || scene.frames[i + 1..].iter().any(|q| q.hides(&visible)) {
                    continue;
                }
                if let Some(pose) = f.pose {
                    let picture = &*pictures.entry(i).or_insert_with(|| f.picture(d.dp));
                    Posed { picture, frame: p.frame, pose, shadow: f.shadow }.draw(&mut d.buffer, dw, d.dp, r);
                    continue;
                }
                if f.shadow { crate::gui::shadow::draw(&mut d.buffer, dw, d.dp, (0, 0), p.frame, r); }
                let mut fb = f.surface.lock_or_recover();
                super::draw_placed_frame_at_scale(&mut d.buffer, dw, d.dp, (0, 0), p, &mut fb, f.chrome,
                                                  f.cursor.as_ref(), r, true);
            }
            scene.draw_closing(scene.frames.len(), &mut d.buffer, dw, d.dp, r);
            if let Some(o) = &scene.overlay {
                if o.shadow { shade_overlay(&mut d.buffer, dw, d.dp, (0, 0), o, r); }
                draw_overlay_at_scale(&mut d.buffer, dw, d.dp, o, r);
            }
        }
        let started = Instant::now();
        self.present_host(&presented);
        started.elapsed()
    }

    /// Upload the host rectangles `damaged` of the desktop in host pixels
    /// and present it 1:1 on the logical canvas.
    fn present_host(&mut self, damaged: &[Rect]) {
        let Some(d) = self.host.as_mut() else { return };
        let dw = d.w as usize;
        for r in damaged {
            if let Err(e) = upload(&mut d.texture, (r.x0, r.y0), &d.buffer, dw, *r) {
                log::warn!("desktop texture update failed: {e}");
            }
        }
        if let Err(e) = self.canvas.copy(&d.texture, None::<FRect>, None::<FRect>) {
            log::warn!("canvas copy failed: {e}");
            return;
        }
        present(&mut self.canvas);
    }
}

// ── Desktop server ────────────────────────────────────────────────────────

/// A picture a client of the desktop server shows (ADR-0052): its pixmap,
/// where its top-left pel goes, and its painted parts (pixmap coordinates).
pub(crate) struct Placed<'a> {
    /// Its client's slot and its id there.
    pub key: PixmapKey,
    pub pixmap: &'a crate::desktop::pixmap::SharedPixmap,
    pub x: i32,
    pub y: i32,
    pub parts: &'a [crate::desktop::proto::Area],
    /// The shadow it casts (`proto::SHADOW_*`, ADR-0195).
    pub shadow: u8,
    /// Its frame (a pull-down's: its frame's).
    pub frame: u32,
    /// How it is drawn in a window effect (ADR-0216); `None` outside one.
    /// Only an item of one part has one.
    pub pose: Option<Pose>,
    /// How opaque it is (of 255): a menu fading in (ADR-0216).
    pub opacity: u32,
}

/// The slot in the `PixmapKey` of a closed window fading out: no client's
/// (`MAX_HANDLE_SLOTS`), its pixmap being none of a client's any more.
pub(crate) const CLOSED_SLOT: u32 = u32::MAX;
/// And of what the server itself shows over the windows (ADR-0215), a new
/// pixmap for each picture.
pub(crate) const OVERLAY_SLOT: u32 = CLOSED_SLOT - 1;

impl Placed<'_> {
    /// Whether what is behind it shows through.
    fn translucent(&self) -> bool { self.pose.is_some() || self.opacity < effects::OPAQUE }

    /// Its first part, within its pixmap: a client may name any other.
    fn painted(&self) -> Option<Rect> {
        let (w, h) = pixmap_pels(self.pixmap);
        self.parts.first().map(|a| Rect::at(a.x, a.y, a.w, a.h).intersect(&Rect::at(0, 0, w, h))).filter(|r| !r.is_empty())
    }

    /// In an effect: where it is, its pose and whether it casts a shadow.
    fn posed(&self) -> Option<PosedTexture> {
        let (pose, part) = (self.pose?, self.painted()?);
        Some(PosedTexture { frame: part.offset(self.x, self.y), pose,
                            shadow: self.shadow == crate::desktop::proto::SHADOW_WHOLE })
    }

    /// The picture of its first part at `dp`, as the CPU path draws it
    /// outside an effect: on the desktop's grid, from the pixmap's.
    fn picture(&self, dp: f64) -> Picture {
        let Some(part) = self.painted() else { return Picture { w: 0, h: 0, pixels: Vec::new() } };
        let r = grid_rect(part.offset(self.x, self.y), dp);
        let (sx, sy) = (i64::from(grid(part.x0, dp)), i64::from(grid(part.y0, dp)));
        let (w, h) = (r.width().max(0) as usize, r.height().max(0) as usize);
        let mut pixels = vec![desktop_bg(); w * h];
        // The two grids may round apart by a pixel.
        let n = (w as i64).min(i64::from(self.pixmap.width()) - sx).max(0) as usize;
        if n > 0 {
            for (row, y) in pixels.chunks_mut(w).zip(sy..) { self.pixmap.read_row(sx, y, &mut row[..n]); }
        }
        Picture { w, h, pixels }
    }

    /// The desktop boxes casting this item's shadow (ADR-0195), but in an
    /// effect, where [`Posed`] draws it.
    fn shadow_boxes(&self) -> Vec<Rect> {
        use crate::desktop::proto::{SHADOW_PARTS, SHADOW_WHOLE};
        use crate::gui::shadow::Cast;
        if self.pose.is_some() { return Vec::new(); }
        let cast = match self.shadow {
            SHADOW_WHOLE => Cast::Whole, SHADOW_PARTS => Cast::Parts,
            crate::desktop::proto::SHADOW_MENU => Cast::Menu, _ => Cast::None,
        };
        let parts: Vec<Rect> = self.parts.iter().map(|a| Rect::at(a.x, a.y, a.w, a.h).offset(self.x, self.y)).collect();
        cast.boxes(&parts)
    }
}

/// The desktop server's compositor (ADR-0052, ADR-0161): on a real display
/// one texture per pixmap drawn as quads ([`TextureCompositor`]); on the
/// headless drivers, with `WARPINE_COMPOSITOR=software`, or when no
/// accelerated renderer can be made, the software compositor's buffer filled
/// from the pixmaps ([`CpuPixmapCompositor`]), whose output is pel for pel
/// what the software compositor draws in-process (the pictures are rendered
/// by the same `draw_placed_frame`), so the golden-image tests hold.
pub(crate) enum PixmapCompositor {
    Cpu(CpuPixmapCompositor),
    Gpu(TextureCompositor),
}

impl PixmapCompositor {
    /// The desktop server's compositor of `kind`: `Layered` draws the
    /// pixmaps' textures on whichever accelerated renderer SDL offers, with
    /// vsync (falling back to the CPU path when none can be made);
    /// `Software` composites on the CPU, presenting with vsync when `vsync`.
    pub fn new(video: &sdl3::VideoSubsystem, w: u32, h: u32, kind: CompositorKind, vsync: bool) -> Self {
        if kind == CompositorKind::Layered {
            sdl3::hint::set(RENDER_VSYNC_HINT, "1");
            match sdl3::render::create_renderer(desktop_window(video, w, h), None) {
                Ok(canvas) => {
                    let c = TextureCompositor::new(canvas);
                    info!("[desktop] compositor: {}", c.describe());
                    return PixmapCompositor::Gpu(c);
                }
                Err(e) => warn!("[desktop] no renderer for textures ({e}); compositing on the CPU"),
            }
        }
        PixmapCompositor::Cpu(CpuPixmapCompositor::new(video, w, h, vsync))
    }

    pub fn window(&self) -> &Window {
        match self { PixmapCompositor::Cpu(c) => c.0.window(), PixmapCompositor::Gpu(g) => g.canvas.window() }
    }

    pub fn size(&self) -> (u32, u32) {
        match self { PixmapCompositor::Cpu(c) => c.0.size(), PixmapCompositor::Gpu(g) => (g.width, g.height) }
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        match self {
            PixmapCompositor::Cpu(c) => c.resize(w, h),
            PixmapCompositor::Gpu(g) => { g.width = w; g.height = h; present_in_pels(&mut g.canvas, w, h); }
        }
    }

    /// A host event's pointer position in pels (ADR-0159 addendum).
    pub fn to_pels(&self, e: &mut sdl3::event::Event) {
        match self {
            PixmapCompositor::Cpu(c) => event_to_pels(&c.0.canvas, e),
            PixmapCompositor::Gpu(g) => event_to_pels(&g.canvas, e),
        }
    }

    pub fn snapshot(&mut self) -> (Vec<u32>, u32, u32) {
        match self { PixmapCompositor::Cpu(c) => c.snapshot(), PixmapCompositor::Gpu(g) => g.snapshot() }
    }

    /// `area` of pixmap `key` changed (the client's report). The CPU path
    /// reads pixmaps as it composites and needs nothing.
    pub fn changed(&mut self, key: PixmapKey, area: crate::desktop::proto::Area) {
        if let PixmapCompositor::Gpu(g) = self { g.changed(key, Rect::at(area.x, area.y, area.w, area.h)); }
    }

    /// Pixmap `key` is gone, or a new one takes its id.
    pub fn forget(&mut self, key: PixmapKey) {
        if let PixmapCompositor::Gpu(g) = self { g.forget(key); }
    }

    /// Client `slot` and all its pixmaps are gone.
    pub fn forget_client(&mut self, slot: u32) {
        if let PixmapCompositor::Gpu(g) = self { g.forget_client(slot); }
    }

    /// Redraw the `damage`d rectangles from `items` (back to front) and
    /// present them; `full` after a device reset or an exposed window. The
    /// GPU path draws every item again from its texture.
    pub fn compose(&mut self, items: &[Placed], damage: &Damage, full: bool) {
        match self {
            PixmapCompositor::Cpu(c) => c.compose(items, damage),
            PixmapCompositor::Gpu(g) => g.compose(items, full),
        }
    }
}

/// The desktop server's CPU path: the software compositor's buffer, texture
/// and window, filled from the clients' finished frame pictures instead of
/// from surfaces and chrome.
pub(crate) struct CpuPixmapCompositor(SoftwareCompositor);

/// The CPU path's desktop in host pixels at a scale other than 1 (ADR-0159
/// step 2b part 3): the clients' pixmaps hold host pixels, composed here
/// cell by cell and shown 1:1 on the logical canvas; `snapshot` reads the
/// cells' centres back as pels.
struct HostDesk {
    dp: f64,
    buffer: Vec<u32>,
    texture: Texture<'static>,
    w: u32,
    h: u32,
}

impl HostDesk {
    fn new(creator: &'static TextureCreator<WindowContext>, w: u32, h: u32) -> Option<HostDesk> {
        let dp = f64::from(scale::active_dp());
        if dp == 1.0 { return None; }
        let (hw, hh) = (grid(w as i32, dp).max(1) as u32, grid(h as i32, dp).max(1) as u32);
        let mut texture = xrgb_texture(creator, hw, hh).ok()?;
        texture.set_scale_mode(ScaleMode::Nearest);
        Some(HostDesk { dp, buffer: vec![desktop_bg(); hw as usize * hh as usize], texture, w: hw, h: hh })
    }
}

impl CpuPixmapCompositor {
    /// Presented through an accelerated renderer synchronised with the
    /// display when `vsync` (frames not torn, landing on its refreshes);
    /// else, or when no such renderer can be made, through SDL's software
    /// renderer (the headless drivers, whose output the golden pictures
    /// check).
    fn new(video: &sdl3::VideoSubsystem, w: u32, h: u32, vsync: bool) -> Self {
        if vsync {
            sdl3::hint::set(RENDER_VSYNC_HINT, "1");
            match sdl3::render::create_renderer(desktop_window(video, w, h), None) {
                Ok(canvas) => {
                    let c = SoftwareCompositor::with_canvas(canvas);
                    info!("[desktop] compositor: {} with vsync", c.describe());
                    return CpuPixmapCompositor(c);
                }
                Err(e) => warn!("[desktop] no accelerated renderer ({e}); presenting in software"),
            }
        }
        CpuPixmapCompositor(SoftwareCompositor::new(desktop_window(video, w, h)))
    }

    fn resize(&mut self, w: u32, h: u32) {
        self.0.resize(w, h);
    }

    /// The desktop in pels: the host pixels at the cells' centres at a
    /// scale.
    fn snapshot(&mut self) -> (Vec<u32>, u32, u32) {
        self.0.snapshot()
    }

    /// [`Self::compose`] in host pixels.
    fn compose_host(&mut self, items: &[Placed], damage: &Damage) {
        let sw = &mut self.0;
        let Some(d) = sw.host.as_mut() else { return };
        let screen = Rect::at(0, 0, sw.width as i32, sw.height as i32);
        let host_screen = Rect::at(0, 0, d.w as i32, d.h as i32);
        let dw = d.w as usize;
        let mut row = Vec::new();
        // The pictures of the items in an effect, each made when first seen.
        let mut pictures: HashMap<usize, Picture> = HashMap::new();
        let mut presented = Vec::new();
        for &r in damage.rects() {
            let hr = grid_rect(r, d.dp).intersect(&host_screen);
            presented.push(hr);
            let (covered, blits, shadows) = visible_parts(items, r, screen);
            if !covered { fill_clipped(&mut d.buffer, dw, hr, hr, desktop_bg()); }
            for (i, dst) in blits {
                if i >= items.len() {
                    crate::gui::shadow::draw_faded(&mut d.buffer, dw, d.dp, (0, 0), &shadows[i - items.len()].0, dst, shadows[i - items.len()].1);
                    continue;
                }
                let it = &items[i];
                if let Some(p) = it.posed() {
                    let picture = &*pictures.entry(i).or_insert_with(|| it.picture(d.dp));
                    Posed { picture, frame: p.frame, pose: p.pose, shadow: p.shadow }.draw(&mut d.buffer, dw, d.dp, dst);
                    continue;
                }
                let hd = grid_rect(dst, d.dp).intersect(&host_screen);
                // Where the part starts in the pixmap, on its own grid.
                let (sx, sy) = (grid(dst.x0 - it.x, d.dp), grid(dst.y0 - it.y, d.dp));
                let n = (hd.width() as i64).min(i64::from(it.pixmap.width()) - i64::from(sx)).max(0) as usize;
                if n == 0 { continue; }
                row.resize(n, 0);
                for (k, y) in (hd.y0..hd.y1).enumerate() {
                    if it.pixmap.read_row(i64::from(sx), i64::from(sy) + k as i64, &mut row) {
                        let at = y as usize * dw + hd.x0 as usize;
                        put_row(&mut d.buffer[at..at + n], &row, it.opacity);
                    }
                }
            }
        }
        sw.present_host(&presented);
    }

    /// Redraw the `damage`d rectangles from `items` (back to front) and
    /// present them.
    fn compose(&mut self, items: &[Placed], damage: &Damage) {
        if self.0.host.is_some() { return self.compose_host(items, damage); }
        let sw = &mut self.0;
        let dw = sw.width as usize;
        let screen = Rect::at(0, 0, sw.width as i32, sw.height as i32);
        let mut row = Vec::new();
        let mut pictures: HashMap<usize, Picture> = HashMap::new();
        for &r in damage.rects() {
            let (covered, blits, shadows) = visible_parts(items, r, screen);
            if !covered { fill_clipped(&mut sw.buffer, dw, r, r, desktop_bg()); }
            for (i, dst) in blits {
                if i >= items.len() {
                    crate::gui::shadow::draw_faded(&mut sw.buffer, dw, 1.0, (0, 0), &shadows[i - items.len()].0, dst, shadows[i - items.len()].1);
                    continue;
                }
                let it = &items[i];
                if let Some(p) = it.posed() {
                    let picture = &*pictures.entry(i).or_insert_with(|| it.picture(1.0));
                    Posed { picture, frame: p.frame, pose: p.pose, shadow: p.shadow }.draw(&mut sw.buffer, dw, 1.0, dst);
                    continue;
                }
                let n = dst.width() as usize;
                row.resize(n, 0);
                for y in dst.y0..dst.y1 {
                    if it.pixmap.read_row((dst.x0 - it.x) as i64, (y - it.y) as i64, &mut row) {
                        let at = y as usize * dw + dst.x0 as usize;
                        put_row(&mut sw.buffer[at..at + n], &row, it.opacity);
                    }
                }
            }
        }
        sw.present(damage.rects());
    }
}

/// Put a row of an item of `opacity` over `dst`, as long.
fn put_row(dst: &mut [u32], row: &[u32], opacity: u32) {
    if opacity < effects::OPAQUE { effects::fade_row(dst, row, opacity) } else { dst.copy_from_slice(row) }
}

/// A group of boxes shading as one, and how opaque its shadow is.
type Shade = (Vec<Rect>, u32);

/// The shadow groups of `items` (ADR-0195), each drawn just before the
/// item at its index: an item's own, or a frame's open menus right after
/// one another as one group (`SHADOW_MENU`), so overlapping shadows of a
/// menu and its cascade darken no more than one. A menu fading in has more
/// than one ([`crate::gui::shadow::menu_groups`]).
fn shadow_groups(items: &[Placed]) -> Vec<(usize, Shade)> {
    use crate::desktop::proto::SHADOW_MENU;
    let mut out: Vec<(usize, Shade)> = Vec::new();
    let mut i = 0;
    while let Some(it) = items.get(i) {
        let first = i;
        i += 1;
        let boxes = it.shadow_boxes();
        if boxes.is_empty() { continue; }
        if it.shadow != SHADOW_MENU {
            out.push((first, (boxes, effects::OPAQUE)));
            continue;
        }
        let level = |boxes: Vec<Rect>, it: &Placed| boxes.into_iter().map(|b| (b, it.opacity)).collect::<Vec<_>>();
        let mut levels = level(boxes, it);
        while let Some(next) = items.get(i).filter(|n| n.shadow == SHADOW_MENU && n.frame == it.frame) {
            let boxes = next.shadow_boxes();
            if boxes.is_empty() { break; }
            levels.extend(level(boxes, next));
            i += 1;
        }
        out.extend(crate::gui::shadow::menu_groups(&levels).into_iter().map(|g| (first, g)));
    }
    out
}

/// Pel coordinate `i` as host pixels at `dp` (ADR-0159 step 2b part 3):
/// pel `i` covers `grid(i)` up to `grid(i + 1)`, from the top-left, of the
/// desktop and of each pixmap alike.
fn grid(i: i32, dp: f64) -> i32 {
    (f64::from(i) * dp).round().clamp(-1e7, 1e7) as i32
}

/// The most pels whose host pixels at `dp` fit in `max_host`: a frame's
/// texture or pixmap holds host pixels, so its pel size is limited to
/// that (code review 2026-12-09: at dp 2 a frame of 8192 pels asked for
/// 16384 and got no picture). `round(floor(m / dp) · dp) ≤ m`.
fn pels_within(max_host: i32, dp: f64) -> i32 {
    (f64::from(max_host) / dp.max(1.0)).floor() as i32
}

/// The host pixels under pel rectangle `r` at `dp`.
fn grid_rect(r: Rect, dp: f64) -> Rect {
    Rect::new(grid(r.x0, dp), grid(r.y0, dp), grid(r.x1, dp), grid(r.y1, dp))
}

/// A client's pixmap's size in pels: pixmaps hold host pixels at the
/// session's dp, and round(round(n·dp) / dp) = n for dp ≥ 1.
pub(crate) fn pixmap_pels(p: &crate::desktop::pixmap::SharedPixmap) -> (i32, i32) {
    let dp = f64::from(scale::active_dp());
    ((f64::from(p.width()) / dp).round() as i32, (f64::from(p.height()) / dp).round() as i32)
}

/// What to copy into damaged rectangle `r`, back to front: each item's
/// parts inside its pixmap, on the desktop, inside `r` and the screen,
/// leaving out the parts a later one covers entirely (code review
/// 2026-12-03: hundreds of full-screen parts were all copied). `true` when
/// one part covers all of `r`, so the background need not be drawn.
///
/// Shadows (ADR-0195) come just before their item, numbered from
/// `items.len()` into the boxes returned third; they cover nothing, nor
/// does an item in an effect, one part with its shadow, or a menu fading in
/// (ADR-0216).
fn visible_parts(items: &[Placed], r: Rect, screen: Rect) -> (bool, Vec<(usize, Rect)>, Vec<Shade>) {
    let mut all: Vec<(usize, Rect)> = Vec::new();
    let mut shadows = Vec::new();
    let mut groups = shadow_groups(items).into_iter().peekable();
    for (i, it) in items.iter().enumerate() {
        while let Some((_, shade)) = groups.next_if(|(at, _)| *at == i) {
            let dst = crate::gui::shadow::group_extent(&shade.0).intersect(&r).intersect(&screen);
            if !dst.is_empty() {
                all.push((items.len() + shadows.len(), dst));
                shadows.push(shade);
            }
        }
        if let Some(p) = it.posed() {
            let dst = posed_extent(p.frame, &p.pose, p.shadow).intersect(&r).intersect(&screen);
            if !dst.is_empty() { all.push((i, dst)); }
            continue;
        }
        let (pw, ph) = pixmap_pels(it.pixmap);
        let bounds = Rect::at(0, 0, pw, ph);
        for part in it.parts {
            let dst = Rect::at(part.x, part.y, part.w, part.h).intersect(&bounds)
                .offset(it.x, it.y).intersect(&r).intersect(&screen);
            if !dst.is_empty() { all.push((i, dst)); }
        }
    }
    let (covered, out) = parts_left_visible(all, r, |i| items.get(i).is_none_or(Placed::translucent));
    (covered, out, shadows)
}

/// How many of the largest parts in front are checked for covering a part
/// behind them (code review 2026-12-04: checking against every later part
/// cost the square of the part count, which one client can make 4096).
const MAX_COVERS: usize = 16;

/// `parts` (back to front) without those one of the `MAX_COVERS` largest
/// later ones contains, starting at the last one that covers `r`. Linear
/// in the number of parts; a part left in is only drawn over. A
/// `translucent` part (a shadow) covers nothing.
fn parts_left_visible(parts: Vec<(usize, Rect)>, r: Rect, translucent: impl Fn(usize) -> bool) -> (bool, Vec<(usize, Rect)>) {
    let start = parts.iter().rposition(|&(i, d)| !translucent(i) && d.contains(&r));
    let parts = &parts[start.unwrap_or(0)..];
    let area = |d: &Rect| i64::from(d.width()) * i64::from(d.height());
    // The largest parts seen so far (front to back), largest first.
    let mut covers: Vec<Rect> = Vec::with_capacity(MAX_COVERS + 1);
    let mut out = Vec::new();
    for &(i, d) in parts.iter().rev() {
        if covers.iter().any(|c| c.contains(&d)) { continue; }
        out.push((i, d));
        if translucent(i) { continue; }
        let at = covers.partition_point(|c| area(c) >= area(&d));
        if at < MAX_COVERS {
            covers.insert(at, d);
            covers.truncate(MAX_COVERS);
        }
    }
    out.reverse();
    (start.is_some(), out)
}

#[cfg(test)]
mod culling_tests {
    use super::*;

    fn parts_left_visible_opaque(parts: Vec<(usize, Rect)>, r: Rect) -> (bool, Vec<(usize, Rect)>) {
        parts_left_visible(parts, r, |_| false)
    }

    /// A shadow (ADR-0195) is drawn under what is in front of it, but
    /// covers nothing: the parts behind it are still drawn.
    #[test]
    fn shadows_cover_nothing() {
        let r = Rect::at(0, 0, 100, 100);
        let (back, shadow, front) = (r, r, Rect::at(10, 10, 20, 20));
        assert_eq!(parts_left_visible(vec![(0, back), (9, shadow), (1, front)], r, |i| i == 9),
                   (true, vec![(0, back), (9, shadow), (1, front)]));
    }

    #[test]
    fn covered_parts_are_not_drawn() {
        let r = Rect::at(0, 0, 100, 100);
        let small = Rect::at(10, 10, 20, 20);
        let full = r;
        // A full part on top of a small one: only the full one, no background.
        assert_eq!(parts_left_visible_opaque(vec![(0, small), (1, full)], r), (true, vec![(1, full)]));
        // A small part on top of a full one: both.
        assert_eq!(parts_left_visible_opaque(vec![(0, full), (1, small)], r), (true, vec![(0, full), (1, small)]));
        // Many full-screen parts: only the topmost.
        let many: Vec<(usize, Rect)> = (0..4096).map(|i| (i, full)).collect();
        assert_eq!(parts_left_visible_opaque(many, r), (true, vec![(4095, full)]));
        // Nothing covers r: the background is drawn, partial overlaps kept.
        let a = Rect::at(0, 0, 60, 60);
        let b = Rect::at(40, 40, 60, 60);
        assert_eq!(parts_left_visible_opaque(vec![(0, a), (1, b)], r), (false, vec![(0, a), (1, b)]));
        // Many parts none of which contains another: all kept, quickly.
        let wide = Rect::at(0, 0, 5000, 100);
        let strips: Vec<(usize, Rect)> = (0..4096).map(|i| (i, Rect::at(i as i32, 0, 1, 100))).collect();
        let t = std::time::Instant::now();
        assert_eq!(parts_left_visible_opaque(strips, wide), (false, (0..4096).map(|i| (i, Rect::at(i as i32, 0, 1, 100))).collect()));
        assert!(t.elapsed() < std::time::Duration::from_millis(500));
    }
}

/// Draw `o` into a desktop buffer `buf_w` pels wide, only inside `clip`.
fn draw_overlay(buf: &mut [u32], buf_w: usize, o: &Overlay, clip: Rect) {
    let (w, h) = (o.rect.width(), o.rect.height());
    if w == 0 || o.pixels.len() < w as usize * h as usize { return; }
    for (level, part) in o.parts.iter().enumerate() {
        let on_desktop = part.offset(o.rect.x0, o.rect.y0);
        let clip = clip.intersect(&on_desktop);
        match o.fade.of(level) {
            effects::OPAQUE => blit_clipped(buf, buf_w, o.pixels, w as usize, o.rect.x0, o.rect.y0, w, h, clip),
            opacity => effects::fade(buf, buf_w, &o.pixels[..w as usize * h as usize], w as usize, (o.rect.x0, o.rect.y0), clip, opacity),
        }
    }
}

/// [`draw_overlay`] at the scale: the overlay's host pixels (its pels
/// enlarged without them) into `buf`, the desktop in host pixels (rows
/// `buf_w` long), only inside pel rectangle `clip`.
fn draw_overlay_at_scale(buf: &mut [u32], buf_w: usize, dp: f64, o: &Overlay, clip: Rect) {
    let (w, h) = (o.rect.width(), o.rect.height());
    if w <= 0 || o.pixels.len() < w as usize * h as usize { return; }
    let cv = &mut super::Canvas::new(buf, buf_w, dp);
    for (level, part) in o.parts.iter().enumerate() {
        let on_desktop = part.offset(o.rect.x0, o.rect.y0).intersect(&clip);
        let opacity = o.fade.of(level);
        match o.hires {
            // Only a menu fades, and it has its host pixels.
            Some(px) if opacity < effects::OPAQUE => cv.faded_pixels((o.rect.x0, o.rect.y0), px, grid(w, dp).max(1) as usize, on_desktop, opacity),
            Some(px) => cv.host_pixels((o.rect.x0, o.rect.y0), px, grid(w, dp).max(1) as usize, (0, 0), on_desktop),
            None => cv.image(o.rect, o.pixels, on_desktop),
        }
    }
}

/// Where a frame's cursor may show on the desktop: its client area inside
/// the frame border (the border is drawn over the client's bottom rows).
pub(super) fn cursor_clip(p: &FramePlacement) -> Rect {
    let bw = super::frame_border_px(p.frame_flags);
    let f = p.frame;
    p.client.intersect(&Rect::new(f.x0 + bw, f.y0 + bw, f.x1 - bw, f.y1 - bw))
}

// ── Layered ───────────────────────────────────────────────────────────────

/// A frame's texture and what it was rendered from.
struct Layer {
    texture: Texture<'static>,
    /// Frame size the texture holds, in pels (clamped so its host pixels
    /// fit in [`MAX_LAYER_DIM`]).
    size: (i32, i32),
    /// Client surface generation and size it holds.
    generation: u64,
    fb_size: (u32, u32),
    /// The parts of the frame it paints, frame-local (see [`painted_parts`]).
    parts: Vec<Rect>,
    /// The open pull-down's texture and height.
    pulldown: Option<(Texture<'static>, i32)>,
    /// The open cascades' textures and heights, level by level.
    cascades: Vec<Option<(Texture<'static>, i32)>>,
    /// The cursor laid over the texture's client pels.
    cursor: Option<CursorMark>,
}

/// One frame to draw: its texture's top-left on the desktop and where its
/// pull-down goes.
struct DrawItem {
    hwnd: u32,
    origin: (i32, i32),
    pulldown: Rect,
    cascades: [Rect; super::menubar::MAX_CASCADE_DEPTH],
    fade: Fade,
    /// The frame's box when it casts a shadow (ADR-0195).
    shadow: Option<Rect>,
    /// How it is drawn in a window effect (ADR-0216).
    posed: Option<PosedTexture>,
}

/// One closed window to draw: right before the frame at `below` in the
/// draw list, from its own texture.
struct DrawClosed {
    below: usize,
    id: u64,
    posed: PosedTexture,
}

/// One texture per frame, drawn as quads by the SDL renderer.
pub(super) struct LayeredCompositor {
    canvas:  Canvas<Window>,
    creator: &'static TextureCreator<WindowContext>,
    layers:  HashMap<u32, Layer>,
    /// Back to front, from the last `compose`.
    draw_list: Vec<DrawItem>,
    /// The closed windows fading out (ADR-0216), and their pictures'
    /// textures with their sizes, by the windows' numbers.
    closing: Vec<DrawClosed>,
    closed: HashMap<u64, (Texture<'static>, Rect)>,
    /// Frame pixels being rendered, reused between frames.
    scratch: Vec<u32>,
    /// The overlay's texture, where it goes, its parts and the generation
    /// it holds.
    overlay: Option<(Texture<'static>, Rect, Vec<Rect>, u64, bool)>,
    /// How opaque its parts are (ADR-0216).
    overlay_fade: Fade,
    width:   u32,
    height:  u32,
    /// The session's display scale: other than 1, the textures hold host
    /// pixels, drawn at the scale (ADR-0159 steps 2b and 4).
    dp: f64,
    /// The shadows' pictures (ADR-0195).
    shades: Shades,
}

/// The parts of a frame that its pixels cover, as rectangles relative to
/// the desktop like `p`: the whole frame except any part of the client area
/// its surface (`fb_w` × `fb_h`, drawn from the client's top-left) does not
/// reach. Frames below show through that part, as with the software
/// compositor; it exists only while a surface lags a window resize.
fn painted_parts(p: &FramePlacement, fb_w: u32, fb_h: u32) -> Vec<Rect> {
    let c = p.client;
    let covered = Rect::at(c.x0, c.y0, fb_w.min(i32::MAX as u32) as i32,
                           fb_h.min(i32::MAX as u32) as i32).intersect(&c);
    let mut parts = vec![p.frame];
    for hole in c.subtract(&covered) {
        parts = parts.iter().flat_map(|r| r.subtract(&hole)).collect();
    }
    parts
}

/// Where changed client pels go in a frame's texture: `(dst, src)`, the
/// texture rectangle and the same-sized rectangle of the client surface.
/// `changed` is in surface coordinates; the texture is `size` (frame-local).
///
/// The client is drawn from its top-left corner at `p.client`, but the
/// frame border is drawn on top of it (the client reaches the frame's
/// bottom edge), so only the part inside the border ring may be replaced.
fn partial_upload(p: &FramePlacement, changed: Rect, size: (i32, i32)) -> (Rect, Rect) {
    let client = p.client.offset(-p.frame.x0, -p.frame.y0);
    let bw = super::frame_border_px(p.frame_flags);
    let inside_border = Rect::new(bw, bw, size.0 - bw, size.1 - bw);
    let dst = changed.offset(client.x0, client.y0)
        .intersect(&client).intersect(&inside_border).intersect(&Rect::at(0, 0, size.0, size.1));
    (dst, dst.offset(-client.x0, -client.y0))
}

impl FramePlacement {
    /// The same placement moved by `(dx, dy)`, without its pull-down.
    fn moved_without_pulldown(&self, dx: i32, dy: i32) -> FramePlacement {
        FramePlacement {
            hwnd: self.hwnd,
            frame_flags: self.frame_flags,
            frame: self.frame.offset(dx, dy),
            title: self.title.offset(dx, dy),
            menu_bar: self.menu_bar.offset(dx, dy),
            pulldown: Rect::EMPTY,
            cascades: [Rect::EMPTY; super::menubar::MAX_CASCADE_DEPTH],
            fade: Fade::OVER,
            client: self.client.offset(dx, dy),
            opaque: self.opaque,
        }
    }
}

/// Bring a pull-down's or cascade's texture in `slot` up to date with
/// `pd` (re-made when `stale` or its height changed).
fn menu_texture(creator: &'static TextureCreator<WindowContext>, slot: &mut Option<(Texture<'static>, i32)>,
                chrome: &super::ChromeCache, pd: Option<&super::Pulldown>, stale: bool, dp: f64) {
    match pd {
        None => *slot = None,
        Some(pd) if stale || slot.as_ref().is_none_or(|(_, h)| *h != pd.h) => {
            // At a scale, painted in host pixels (ADR-0159 step 4).
            let host = (dp != 1.0).then(|| super::paint_pulldown_at_scale(chrome, pd, dp));
            let (pixels, w, h) = match &host {
                Some((px, hw)) => (&px[..], *hw, px.len() / (*hw).max(1)),
                None => (&pd.pixels[..], pd.w as usize, pd.h as usize),
            };
            *slot = xrgb_texture(creator, w.max(1) as u32, h.max(1) as u32)
                .map_err(|e| warn!("[GUI] no pull-down texture: {e}"))
                .ok()
                .and_then(|mut t| {
                    upload(&mut t, (0, 0), &opaque(pixels), w, Rect::at(0, 0, w as i32, h as i32))
                        .map_err(|e| warn!("[GUI] pull-down upload failed: {e}"))
                        .ok()?;
                    Some((t, pd.h))
                });
        }
        Some(_) => {}
    }
}

impl LayeredCompositor {
    fn new(mut canvas: Canvas<Window>) -> Self {
        let (w, h) = canvas_pels(&mut canvas);
        let creator: &'static TextureCreator<WindowContext> =
            Box::leak(Box::new(canvas.texture_creator()));
        LayeredCompositor { canvas, creator, layers: HashMap::new(), draw_list: Vec::new(), closing: Vec::new(), closed: HashMap::new(), shades: Shades::new(),
                            scratch: Vec::new(), overlay: None, overlay_fade: Fade::OVER, width: w, height: h,
                            dp: f64::from(scale::active_dp()) }
    }

    /// Bring `f`'s textures up to date. A frame that cannot have one has no
    /// layer then, and is not drawn.
    fn update_layer(&mut self, f: &SceneFrame, full: bool, chrome_changed: bool) {
        let p = f.placement;
        let limit = pels_within(MAX_LAYER_DIM, self.dp);
        let (w, h) = (p.frame.width().min(limit), p.frame.height().min(limit));
        if w == 0 || h == 0 {
            self.layers.remove(&p.hwnd);
            return;
        }
        let mut fb = f.surface.lock_or_recover();
        // Same size and chrome: only the client's changed pels need copying.
        let reusable = !full && !chrome_changed && self.layers.get(&p.hwnd)
            .is_some_and(|l| l.size == (w, h) && l.fb_size == (fb.width, fb.height));
        if reusable {
            let layer = self.layers.get_mut(&p.hwnd).expect("checked above");
            let mut changed = Vec::new();
            if layer.generation != fb.generation() {
                changed.extend(fb.take_changes());
                layer.generation = fb.generation();
            }
            // A cursor that appeared, moved or went: its old and new pels.
            if layer.cursor != f.cursor {
                changed.extend([layer.cursor, f.cursor].iter().flatten().map(|c| c.surface_rect(fb.height)));
                layer.cursor = f.cursor;
            }
            for rect in changed {
                let (dst, src) = partial_upload(p, rect, (w, h));
                log::trace!("[GUI] frame {:#x}: partial upload {src:?}", p.hwnd);
                if self.dp != 1.0 {
                    // The client's cells as drawn at the scale.
                    if dst.is_empty() { continue; }
                    let local = p.moved_without_pulldown(-p.frame.x0, -p.frame.y0);
                    let hr = grid_rect(dst, self.dp);
                    let bw = hr.width().max(1) as usize;
                    self.scratch.clear();
                    self.scratch.resize(bw * hr.height().max(0) as usize, desktop_bg());
                    super::draw_placed_frame_at_scale(&mut self.scratch, bw, self.dp, (dst.x0, dst.y0), &local,
                                                      &mut fb, f.chrome, f.cursor.as_ref(), dst, false);
                    make_opaque(&mut self.scratch);
                    if let Err(e) = upload(&mut layer.texture, (hr.x0, hr.y0), &self.scratch, bw,
                                           Rect::at(0, 0, hr.width(), hr.height())) {
                        warn!("[GUI] frame {:#x} texture upload failed: {e}", p.hwnd);
                    }
                    continue;
                }
                copy_rect(&fb.buffer, fb.width as usize, src, &mut self.scratch);
                // The pels under the cursor go up with it laid over them.
                if let Some(c) = f.cursor.as_ref().filter(|c| !c.surface_rect(fb.height).intersect(&src).is_empty()) {
                    c.apply(&mut self.scratch, src.width() as usize, (-src.x0, -src.y0), fb.height,
                            Rect::at(0, 0, src.width(), src.height()));
                }
                make_opaque(&mut self.scratch);
                let result = upload(&mut layer.texture, (dst.x0, dst.y0), &self.scratch, src.width() as usize,
                                    Rect::at(0, 0, src.width(), src.height()));
                if let Err(e) = result {
                    warn!("[GUI] frame {:#x} texture upload failed: {e}", p.hwnd);
                }
            }
            drop(fb);
        } else {
            // Render the frame at the origin, without its pull-down (which
            // has its own texture), and upload all of it.
            let local = p.moved_without_pulldown(-p.frame.x0, -p.frame.y0);
            // The texture's size: pels, or host pixels at a scale.
            let (tw, th) = (grid(w, self.dp).max(1), grid(h, self.dp).max(1));
            self.scratch.clear();
            self.scratch.resize(tw as usize * th as usize, desktop_bg());
            if self.dp != 1.0 {
                super::draw_placed_frame_at_scale(&mut self.scratch, tw as usize, self.dp, (0, 0), &local, &mut fb,
                                                  f.chrome, f.cursor.as_ref(), Rect::at(0, 0, w, h), false);
            } else {
                draw_placed_frame(&mut self.scratch, w as usize, &local, &fb, f.chrome, Rect::at(0, 0, w, h), false);
                if let Some(c) = &f.cursor {
                    c.apply(&mut self.scratch, w as usize, (local.client.x0, local.client.y0), fb.height,
                            cursor_clip(&local));
                }
            }
            let parts: Vec<Rect> = painted_parts(&local, fb.width, fb.height).iter()
                .map(|r| r.intersect(&Rect::at(0, 0, w, h)))
                .filter(|r| !r.is_empty())
                .collect();
            fb.take_changes();
            let (generation, fb_size) = (fb.generation(), (fb.width, fb.height));
            drop(fb);
            let reuse = self.layers.remove(&p.hwnd).filter(|l| l.size == (w, h));
            let mut texture = match reuse.map(|l| Ok(l.texture))
                .unwrap_or_else(|| xrgb_texture(self.creator, tw as u32, th as u32)) {
                Ok(t) => t,
                Err(e) => {
                    warn!("[GUI] no {tw}x{th} texture for frame {:#x}: {e}", p.hwnd);
                    return;
                }
            };
            make_opaque(&mut self.scratch);
            if let Err(e) = upload(&mut texture, (0, 0), &self.scratch, tw as usize, Rect::at(0, 0, tw, th)) {
                warn!("[GUI] frame {:#x} texture upload failed: {e}", p.hwnd);
            }
            self.layers.insert(p.hwnd, Layer { texture, size: (w, h), generation, fb_size,
                                               parts, pulldown: None, cascades: Vec::new(), cursor: f.cursor });
        }
        let stale = !reusable;

        // The pull-down's texture, and its cascade's, follow the chrome.
        let menu = f.chrome.menu.as_ref();
        let pd = menu.and_then(|m| m.pulldown.as_ref());
        let cds: Vec<&super::Pulldown> = menu.map(|m| m.cascade_pd.iter().map(|(_, c)| c).collect()).unwrap_or_default();
        let (creator, dp) = (self.creator, self.dp);
        let Some(layer) = self.layers.get_mut(&p.hwnd) else { return };
        menu_texture(creator, &mut layer.pulldown, f.chrome, pd, stale, dp);
        layer.cascades.resize_with(super::menubar::MAX_CASCADE_DEPTH, || None);
        for (k, slot) in layer.cascades.iter_mut().enumerate() {
            menu_texture(creator, slot, f.chrome, cds.get(k).copied(), stale, dp);
        }
    }

    /// Bring the closed windows' textures up to date: each picture is
    /// uploaded once, and its texture let go with it.
    fn update_closing(&mut self, closing: &[Closed]) {
        self.closed.retain(|id, _| closing.iter().any(|c| c.id == *id));
        self.closing.clear();
        for c in closing {
            let (p, w, h) = (&c.posed, c.posed.picture.w, c.posed.picture.h);
            if w > MAX_LAYER_DIM as usize || h > MAX_LAYER_DIM as usize { continue; }
            if !self.closed.contains_key(&c.id) {
                let whole = Rect::at(0, 0, w as i32, h as i32);
                self.scratch.clear();
                self.scratch.extend_from_slice(&p.picture.pixels);
                make_opaque(&mut self.scratch);
                let made = xrgb_texture(self.creator, w as u32, h as u32)
                    .and_then(|mut t| upload(&mut t, (0, 0), &self.scratch, w, whole).map(|()| t).map_err(|e| e.to_string()));
                match made {
                    Ok(t) => { self.closed.insert(c.id, (t, whole)); }
                    Err(e) => { warn!("[GUI] no texture for a closed window: {e}"); continue; }
                }
            }
            self.closing.push(DrawClosed { below: c.below, id: c.id,
                                           posed: PosedTexture { frame: p.frame, pose: p.pose, shadow: p.shadow } });
        }
    }

    /// Draw the closed windows that lie right below item `i` of the draw
    /// list (its length: above all).
    fn draw_closing(&mut self, i: usize) {
        for c in self.closing.iter().filter(|c| c.below == i) {
            if let Some((t, whole)) = self.closed.get_mut(&c.id) {
                c.posed.draw(&mut self.canvas, self.creator, &mut self.shades, t, *whole);
            }
        }
    }

    /// Draw the desktop from the layers into the back buffer.
    fn draw(&mut self) {
        self.canvas.set_draw_color(bg_color());
        self.canvas.clear();
        self.shades.begin(self.creator, self.dp, (self.width, self.height));
        for i in 0..self.draw_list.len() {
            self.draw_closing(i);
            let item = &self.draw_list[i];
            let Some(layer) = self.layers.get_mut(&item.hwnd) else { continue };
            // One larger than a texture can be is drawn as ever.
            if let Some(posed) = item.posed.filter(|p| layer.size == (p.frame.width(), p.frame.height())) {
                let whole = grid_rect(Rect::at(0, 0, layer.size.0, layer.size.1), self.dp);
                posed.draw(&mut self.canvas, self.creator, &mut self.shades, &mut layer.texture, whole);
                continue;
            }
            if let Some(b) = item.shadow { self.shades.draw(&mut self.canvas, self.creator, &[b]); }
            for &part in &layer.parts {
                let dst = part.offset(item.origin.0, item.origin.1);
                // The part's cells of a texture in host pixels.
                if let Err(e) = self.canvas.copy(&layer.texture, frect(grid_rect(part, self.dp)), frect(dst)) {
                    warn!("[GUI] drawing frame {:#x} failed: {e}", item.hwnd);
                }
            }
            // The open menus' shadow, one group (ADR-0195).
            let boxes = std::iter::once(item.pulldown).chain(item.cascades).enumerate();
            let menus: Vec<_> = std::iter::once(&mut layer.pulldown).chain(&mut layer.cascades).zip(boxes)
                .filter_map(|(t, (level, r))| Some((&mut t.as_mut().filter(|_| !r.is_empty())?.0, r, item.fade.of(level)))).collect();
            let levels: Vec<(Rect, u32)> = menus.iter().map(|(_, r, opacity)| (*r, *opacity)).collect();
            self.shades.draw_menus(&mut self.canvas, self.creator, &levels);
            for (t, rect, opacity) in menus {
                if let Err(e) = copy_faded(&mut self.canvas, t, None, frect(rect), opacity) {
                    warn!("[GUI] drawing a pull-down failed: {e}");
                }
            }
        }
        self.draw_closing(self.draw_list.len());
        if let Some((t, rect, parts, _, shadow)) = &mut self.overlay {
            let levels = overlay_levels(parts, *rect, self.overlay_fade);
            if *shadow { self.shades.draw_menus(&mut self.canvas, self.creator, &levels); }
            for (part, (at, opacity)) in parts.iter().zip(levels) {
                if let Err(e) = copy_faded(&mut self.canvas, t, Some(frect(grid_rect(*part, self.dp))), frect(at), opacity) {
                    warn!("[GUI] drawing a pop-up menu failed: {e}");
                }
            }
        }
    }

    /// Bring the overlay's texture up to date with `o`.
    fn update_overlay(&mut self, o: Option<&Overlay>, full: bool) {
        self.overlay_fade = o.map_or(Fade::OVER, |o| o.fade);
        let Some(o) = o else {
            self.overlay = None;
            return;
        };
        if !full && self.overlay.as_ref().is_some_and(|(_, _, _, g, _)| *g == o.generation) {
            return;
        }
        // At a scale, its host pixels (ADR-0159 step 4).
        let (pixels, w, h) = match o.hires {
            Some(px) if self.dp != 1.0 => (px, grid(o.rect.width(), self.dp), grid(o.rect.height(), self.dp)),
            _ => (o.pixels, o.rect.width(), o.rect.height()),
        };
        self.overlay = (w > 0 && h > 0).then(|| xrgb_texture(self.creator, w as u32, h as u32))
            .and_then(|t| t.map_err(|e| warn!("[GUI] no pop-up menu texture: {e}")).ok())
            .and_then(|mut t| {
                upload(&mut t, (0, 0), &opaque(pixels), w as usize, Rect::at(0, 0, w, h))
                    .map_err(|e| warn!("[GUI] pop-up menu upload failed: {e}"))
                    .ok()?;
                Some((t, o.rect, o.parts.clone(), o.generation, o.shadow))
            });
    }
}

impl Compositor for LayeredCompositor {
    fn takes_surface_changes(&self) -> bool { true }

    fn draws_effects(&self) -> bool { true }

    fn describe(&self) -> String {
        format!("layered (SDL renderer '{}')", self.canvas.renderer_name)
    }

    fn window(&self) -> &Window { self.canvas.window() }

    fn to_pels(&self, e: &mut sdl3::event::Event) { event_to_pels(&self.canvas, e) }

    fn size(&self) -> (u32, u32) { (self.width, self.height) }

    fn resize(&mut self, w: u32, h: u32) {
        self.width = w;
        self.height = h;
        present_in_pels(&mut self.canvas, w, h);
        self.dp = f64::from(scale::active_dp());
    }

    /// Re-renders the textures of frames whose content or chrome changed
    /// (all of them when `scene.full`), then draws every frame. Damage is
    /// not needed beyond that: the renderer redraws the whole back buffer.
    fn compose(&mut self, scene: &Scene) -> Duration {
        if scene.full {
            // Textures may have been lost with the render device.
            self.layers.clear();
            self.closed.clear();
        }
        let mut draw_list = Vec::with_capacity(scene.frames.len());
        for f in &scene.frames {
            let p = f.placement;
            // One without a texture is left in the list, which the closed
            // windows' places count by, and not drawn.
            self.update_layer(f, scene.full, scene.chrome_changed.contains(&p.hwnd));
            draw_list.push(DrawItem { hwnd: p.hwnd, origin: (p.frame.x0, p.frame.y0),
                                      pulldown: p.pulldown, cascades: p.cascades, fade: p.fade,
                                      shadow: f.shadow.then_some(p.frame),
                                      posed: f.pose.map(|pose| PosedTexture { frame: p.frame, pose, shadow: f.shadow }) });
        }
        self.layers.retain(|h, _| scene.frames.iter().any(|f| f.placement.hwnd == *h));
        self.draw_list = draw_list;
        self.update_overlay(scene.overlay.as_ref(), scene.full);
        self.update_closing(&scene.closing);
        let started = Instant::now();
        self.draw();
        present(&mut self.canvas);
        started.elapsed()
    }

    fn snapshot(&mut self) -> (Vec<u32>, u32, u32) {
        // The back buffer is undefined after a present: draw it again and
        // read it before the next present.
        self.draw();
        read_back(&mut self.canvas, self.width, self.height)
    }
}

/// What `canvas`'s back buffer holds, as `(pixels, width, height)`, pixels
/// `0x00RRGGBB`, top row first; the desktop background when it cannot be
/// read (`width` × `height`).
fn read_back(canvas: &mut Canvas<Window>, width: u32, height: u32) -> (Vec<u32>, u32, u32) {
    let read = canvas.read_pixels(None).and_then(|s| s.convert_format(PixelFormat::ARGB8888));
    let s = match read {
        Ok(s) => s,
        Err(e) => {
            warn!("[GUI] cannot read the desktop back: {e}");
            return (vec![desktop_bg(); width as usize * height as usize], width, height);
        }
    };
    let (w, h, pitch) = (s.width(), s.height(), s.pitch() as usize);
    let pixels = s.with_lock(|bytes| {
        let mut out = Vec::with_capacity(w as usize * h as usize);
        for row in bytes.chunks(pitch).take(h as usize) {
            out.extend(row[..w as usize * 4].as_chunks::<4>().0.iter()
                .map(|&p| u32::from_ne_bytes(p) & 0x00FF_FFFF));
        }
        out
    });
    // At a scale the frame is in host pixels: back to the desktop's pels,
    // as the CPU path gives them (code review 2026-12-05).
    if (w, h) != (width, height) && width > 0 && height > 0 {
        return (sample_to(&pixels, (w, h), (width, height)), width, height);
    }
    (pixels, w, h)
}

/// `pixels` (`from` = width, height) sampled to `to`: each target pel takes
/// the source pixel under its centre, so a frame enlarged by a whole scale
/// gives its pels back exactly.
fn sample_to(pixels: &[u32], from: (u32, u32), to: (u32, u32)) -> Vec<u32> {
    let (fw, fh) = (from.0 as u64, from.1 as u64);
    let (tw, th) = (to.0 as u64, to.1 as u64);
    let mut out = Vec::with_capacity((tw * th) as usize);
    for y in 0..th {
        let sy = ((2 * y + 1) * fh / (2 * th)).min(fh.saturating_sub(1));
        for x in 0..tw {
            let sx = ((2 * x + 1) * fw / (2 * tw)).min(fw.saturating_sub(1));
            out.push(pixels.get((sy * fw + sx) as usize).copied().unwrap_or(0));
        }
    }
    out
}

// ── The desktop server on the GPU (ADR-0161) ─────────────────────────────

/// A pixmap of a client of the desktop server: its slot and its id.
pub(crate) type PixmapKey = (u32, u32);

/// What of a pixmap changed since its texture was last brought up to date.
#[derive(Debug, Clone, PartialEq)]
enum Stale {
    /// These areas (pixmap coordinates).
    Areas(Vec<Rect>),
    /// All of it (a new pixmap, too many areas, a device reset).
    All,
}

/// More changed areas than this per pixmap: the whole pixmap is uploaded.
const MAX_STALE_AREAS: usize = 64;

impl Stale {
    fn add(&mut self, r: Rect) {
        if let Stale::Areas(v) = self {
            if v.len() >= MAX_STALE_AREAS { *self = Stale::All; } else { v.push(r); }
        }
    }
}

/// A pixmap's texture, a cache of the pixmap (ADR-0161).
struct PixmapTexture {
    texture: Texture<'static>,
    size: (u32, u32),
    stale: Stale,
    /// The composite it was last drawn in (least recently drawn go first).
    drawn: u64,
}

/// The texture memory budget (ADR-0161): `max(4 × the desktop's pels × 4
/// bytes, 256 MB)`. TODO(unverified): Warpine's bound.
fn texture_budget(w: u32, h: u32) -> u64 {
    const FLOOR: u64 = 256 * 1024 * 1024;
    (4 * u64::from(w) * u64::from(h) * 4).max(FLOOR)
}

/// The keys to drop so the textures fit `budget`: those not drawn in
/// composite `now`, least recently drawn first, until the rest fit.
fn over_budget(textures: &[(PixmapKey, u64, u64)], now: u64, budget: u64) -> Vec<PixmapKey> {
    let mut total: u64 = textures.iter().map(|t| t.1).sum();
    let mut old: Vec<&(PixmapKey, u64, u64)> = textures.iter().filter(|t| t.2 != now).collect();
    old.sort_by_key(|t| t.2);
    let mut out = Vec::new();
    for t in old {
        if total <= budget { break; }
        total -= t.1;
        out.push(t.0);
    }
    out
}

/// One item as last drawn, kept so the desktop can be drawn again for a
/// read-back (`snapshot`).
struct DrawnItem {
    key: PixmapKey,
    x: i32,
    y: i32,
    parts: Vec<Rect>,
    /// The shadow groups drawn just before it (ADR-0195).
    shadows: Vec<Shade>,
    /// How it is drawn in a window effect (ADR-0216).
    posed: Option<PosedTexture>,
    /// How opaque it is.
    opacity: u32,
}

/// The desktop server's GPU path (ADR-0161): one texture per pixmap, kept
/// up to date from the clients' reported changes, the desktop drawn as
/// textured quads. Textures are a cache of the pixmaps, so any can be
/// rebuilt from its pixmap: after a device reset, or after it was dropped
/// to keep within the memory budget.
pub(crate) struct TextureCompositor {
    canvas: Canvas<Window>,
    creator: &'static TextureCreator<WindowContext>,
    textures: HashMap<PixmapKey, PixmapTexture>,
    drawn: Vec<DrawnItem>,
    /// How many composites so far (the textures' `drawn` stamps).
    frame: u64,
    scratch: Vec<u32>,
    width: u32,
    height: u32,
    /// The shadows' pictures (ADR-0195).
    shades: Shades,
}

impl TextureCompositor {
    fn new(mut canvas: Canvas<Window>) -> Self {
        let (w, h) = canvas_pels(&mut canvas);
        let creator: &'static TextureCreator<WindowContext> = Box::leak(Box::new(canvas.texture_creator()));
        TextureCompositor { canvas, creator, textures: HashMap::new(), drawn: Vec::new(), frame: 0, shades: Shades::new(),
                            scratch: Vec::new(), width: w, height: h }
    }

    fn describe(&self) -> String {
        format!("textures per pixmap (SDL renderer '{}')", self.canvas.renderer_name)
    }

    /// `area` of pixmap `key` changed: its texture (if any) uploads it
    /// before it is next drawn.
    fn changed(&mut self, key: PixmapKey, area: Rect) {
        // The client reports pels; the pixmap holds host pixels.
        let area = grid_rect(area, f64::from(scale::active_dp()));
        if let Some(t) = self.textures.get_mut(&key) { t.stale.add(area); }
    }

    /// Pixmap `key` is gone, or another took its id.
    fn forget(&mut self, key: PixmapKey) { self.textures.remove(&key); }

    /// Every pixmap of client `slot` is gone.
    fn forget_client(&mut self, slot: u32) { self.textures.retain(|k, _| k.0 != slot); }

    /// Bring the texture of `it` up to date; false when it cannot be drawn.
    fn refresh(&mut self, it: &Placed) -> bool {
        let (w, h) = (it.pixmap.width(), it.pixmap.height());
        if w as i32 > MAX_LAYER_DIM || h as i32 > MAX_LAYER_DIM { return false; }
        let fresh = !self.textures.get(&it.key).is_some_and(|t| t.size == (w, h));
        if fresh {
            match xrgb_texture(self.creator, w, h) {
                Ok(texture) => {
                    self.textures.insert(it.key, PixmapTexture { texture, size: (w, h), stale: Stale::All, drawn: 0 });
                }
                Err(e) => {
                    warn!("[desktop] no {w}x{h} texture for a pixmap: {e}");
                    return false;
                }
            }
        }
        let t = self.textures.get_mut(&it.key).expect("made above");
        let bounds = Rect::at(0, 0, w as i32, h as i32);
        let areas = match std::mem::replace(&mut t.stale, Stale::Areas(Vec::new())) {
            Stale::All => vec![bounds],
            Stale::Areas(v) => v,
        };
        for a in areas {
            let a = a.intersect(&bounds);
            if a.is_empty() { continue; }
            let n = a.width() as usize;
            self.scratch.clear();
            self.scratch.resize(n * a.height() as usize, desktop_bg());
            for (row, y) in self.scratch.chunks_mut(n).zip(a.y0..a.y1) {
                it.pixmap.read_row(i64::from(a.x0), i64::from(y), row);
            }
            make_opaque(&mut self.scratch);
            if let Err(e) = upload(&mut t.texture, (a.x0, a.y0), &self.scratch, n, Rect::at(0, 0, a.width(), a.height())) {
                warn!("[desktop] pixmap texture upload failed: {e}");
            }
        }
        t.drawn = self.frame;
        true
    }

    /// Draw the items last composed into the back buffer.
    fn draw(&mut self) {
        self.canvas.set_draw_color(bg_color());
        self.canvas.clear();
        let dp = f64::from(scale::active_dp());
        self.shades.begin(self.creator, dp, (self.width, self.height));
        for item in &self.drawn {
            let Some(t) = self.textures.get_mut(&item.key) else { continue };
            for (group, opacity) in &item.shadows { self.shades.draw_faded(&mut self.canvas, self.creator, group, *opacity); }
            if let Some(posed) = &item.posed {
                // As large as its picture: the part within the pixmap.
                let part = posed.frame.offset(-item.x, -item.y);
                posed.draw(&mut self.canvas, self.creator, &mut self.shades, &mut t.texture, grid_rect(part, dp));
                continue;
            }
            for &part in &item.parts {
                // The part's host pixels into its pels on the logical canvas.
                if let Err(e) = copy_faded(&mut self.canvas, &mut t.texture, Some(frect(grid_rect(part, dp))), frect(part.offset(item.x, item.y)), item.opacity) {
                    warn!("[desktop] drawing a pixmap failed: {e}");
                }
            }
        }
    }

    /// Bring the shown pixmaps' textures up to date, draw them back to front
    /// and present. `full`: the render device may have lost every texture.
    fn compose(&mut self, items: &[Placed], full: bool) {
        self.frame += 1;
        if full { self.textures.clear(); }
        let mut drawn = Vec::with_capacity(items.len());
        let mut groups = shadow_groups(items).into_iter().peekable();
        for (i, it) in items.iter().enumerate() {
            let mut shadows = Vec::new();
            while let Some((_, shade)) = groups.next_if(|(at, _)| *at == i) { shadows.push(shade); }
            if self.refresh(it) {
                let parts = it.parts.iter().map(|a| Rect::at(a.x, a.y, a.w, a.h)).collect();
                drawn.push(DrawnItem { key: it.key, x: it.x, y: it.y, parts, shadows, posed: it.posed(), opacity: it.opacity });
            }
        }
        self.drawn = drawn;
        self.draw();
        present(&mut self.canvas);
        // A closed window's texture goes with its effect, and the server's
        // own with its picture: no client drops them.
        self.textures.retain(|k, t| k.0 < OVERLAY_SLOT || t.drawn == self.frame);
        let sizes: Vec<(PixmapKey, u64, u64)> = self.textures.iter()
            .map(|(k, t)| (*k, u64::from(t.size.0) * u64::from(t.size.1) * 4, t.drawn)).collect();
        for k in over_budget(&sizes, self.frame, texture_budget(self.width, self.height)) {
            self.textures.remove(&k);
        }
    }

    fn snapshot(&mut self) -> (Vec<u32>, u32, u32) {
        // The back buffer is undefined after a present: draw it again.
        self.draw();
        read_back(&mut self.canvas, self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::place_frame;
    use crate::loader::{FCF_BORDER, FCF_TITLEBAR};

    /// ADR-0161: the texture budget is four desktops' worth of pels, at
    /// least 256 MB; over it, textures not drawn now go, least recently
    /// drawn first, until the rest fit.
    #[test]
    fn textures_over_the_budget_go_least_recently_drawn_first() {
        assert_eq!(texture_budget(640, 480), 256 * 1024 * 1024, "a small desktop: the floor");
        assert_eq!(texture_budget(7680, 4320), 4 * 7680 * 4320 * 4);
        let t = [((1, 1), 100, 5), ((1, 2), 100, 3), ((2, 1), 100, 9), ((2, 2), 100, 4)];
        assert!(over_budget(&t, 9, 400).is_empty(), "within the budget");
        assert_eq!(over_budget(&t, 9, 250), [(1, 2), (2, 2)], "the oldest first");
        assert_eq!(over_budget(&t, 9, 0), [(1, 2), (2, 2), (1, 1)], "never one drawn now");
    }

    /// A frame's pel size is limited so its host pixels fit (code review
    /// 2026-12-09): the most pels whose grid fits, and one more does not.
    #[test]
    fn frames_at_a_scale_fit_the_largest_texture() {
        for dp in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0, 4.0] {
            let n = pels_within(MAX_LAYER_DIM, dp);
            assert!(grid(n, dp) <= MAX_LAYER_DIM && grid(n + 1, dp) > MAX_LAYER_DIM, "dp {dp}: {n}");
        }
        assert_eq!(pels_within(MAX_LAYER_DIM, 2.0), MAX_LAYER_DIM / 2);
    }

    /// A texture's changed areas accumulate until it is drawn; past
    /// `MAX_STALE_AREAS` the whole pixmap is uploaded instead.
    #[test]
    fn changed_areas_accumulate_then_become_the_whole_pixmap() {
        let mut s = Stale::Areas(Vec::new());
        s.add(Rect::at(1, 2, 3, 4));
        assert_eq!(s, Stale::Areas(vec![Rect::at(1, 2, 3, 4)]));
        for i in 0..MAX_STALE_AREAS as i32 { s.add(Rect::at(i, 0, 1, 1)); }
        assert_eq!(s, Stale::All);
        s.add(Rect::at(0, 0, 1, 1));
        assert_eq!(s, Stale::All, "stays whole");
    }

    /// An item in an effect covers nothing, is drawn with its shadow as one
    /// part, and its whole picture is what is drawn outside an effect.
    #[test]
    fn an_item_in_an_effect_covers_nothing() {
        use crate::desktop::proto::{Area, SHADOW_WHOLE};
        let pix = crate::desktop::pixmap::SharedPixmap::create(50, 40).unwrap();
        for y in 0..40 { pix.write_row(0, y, &(0..50).map(|x| y as u32 * 0x100 + x).collect::<Vec<_>>()); }
        let part = [Area::new(0, 0, 50, 40)];
        let of = |x: i32, pose| Placed { key: (0, 1), pixmap: &pix, x, y: 30, parts: &part, shadow: SHADOW_WHOLE, frame: 1, pose, opacity: effects::OPAQUE };
        let (r, screen) = (Rect::at(30, 30, 50, 40), Rect::at(0, 0, 200, 100));
        let (covered, parts, _) = visible_parts(&[of(30, None), of(30, None)], r, screen);
        assert!(covered && parts == [(1, r)], "at rest it covers what is behind");
        let (covered, parts, shadows) = visible_parts(&[of(30, None), of(30, Some(Pose::WHOLE))], screen, screen);
        assert!(!covered && shadows.len() == 1, "the shadow of the one at rest alone");
        assert_eq!(parts.last(), Some(&(1, posed_extent(r, &Pose::WHOLE, true).intersect(&screen))));
        assert!(parts.contains(&(0, r)), "what is behind is drawn");
        let p = of(30, Some(Pose::WHOLE)).picture(1.0);
        assert_eq!((p.w, p.h, p.pixels[0], p.pixels[39 * 50 + 49]), (50, 40, 0, 39 * 0x100 + 49));
        // A part of a pixmap, one reaching past it, and none at all.
        let (inner, past) = ([Area::new(2, 3, 5, 4)], [Area::new(48, 38, 1 << 24, 1 << 24)]);
        let p = Placed { parts: &inner, ..of(0, Some(Pose::WHOLE)) }.picture(1.0);
        assert_eq!((p.w, p.h, p.pixels[0]), (5, 4, 3 * 0x100 + 2));
        let past = Placed { parts: &past, ..of(0, Some(Pose::WHOLE)) };
        assert_eq!(past.picture(1.0).pixels, [38 * 0x100 + 48, 38 * 0x100 + 49, 39 * 0x100 + 48, 39 * 0x100 + 49], "what the pixmap has");
        assert_eq!(past.posed().unwrap().frame, Rect::at(48, 68, 2, 2));
        assert!(Placed { parts: &[], ..of(0, Some(Pose::WHOLE)) }.posed().is_none());
    }

    /// A menu fading in covers nothing, and the shadow of a menu and its
    /// cascade goes over from the menu's alone to that of both.
    #[test]
    fn a_menu_fading_in_covers_nothing() {
        use crate::desktop::proto::{Area, SHADOW_MENU, SHADOW_NONE};
        let pix = crate::desktop::pixmap::SharedPixmap::create(50, 40).unwrap();
        let part = [Area::new(0, 0, 50, 40)];
        let of = |x: i32, shadow, opacity| Placed { key: (0, 1), pixmap: &pix, x, y: 30, parts: &part, shadow, frame: 1, pose: None, opacity };
        let (a, b, screen) = (Rect::at(30, 30, 50, 40), Rect::at(80, 30, 50, 40), Rect::at(0, 0, 200, 100));
        let items = |cascade| [of(30, SHADOW_NONE, 255), of(80, SHADOW_NONE, 255), of(30, SHADOW_MENU, 255), of(80, SHADOW_MENU, cascade)];
        let (covered, _, shadows) = visible_parts(&items(255), b, screen);
        assert!(covered && shadows == [(vec![a, b], 255)], "at rest one group: {shadows:?}");
        let (covered, parts, shadows) = visible_parts(&items(55), b, screen);
        assert!(covered && parts.contains(&(1, b)) && parts.contains(&(3, b)), "what is behind it is drawn: {parts:?}");
        assert_eq!(shadows, [(vec![a], 200), (vec![a, b], 55)]);
        assert_eq!(visible_parts(&items(0), b, screen).2, [(vec![a], 255)], "nothing jumps as it opens");
    }

    /// Only the overlay's parts (a pop-up menu and its cascades) are drawn,
    /// not the rest of the rectangle holding them.
    #[test]
    fn the_overlay_draws_only_its_parts() {
        let pixels = vec![7u32; 6 * 4];
        let o = Overlay { takes_input: true, hires: None, fade: Fade::OVER, rect: Rect::at(2, 1, 6, 4), parts: vec![Rect::at(0, 0, 2, 4), Rect::at(2, 1, 4, 2)],
                          pixels: &pixels, generation: 1, shadow: true };
        let mut buf = vec![0u32; 10 * 6];
        draw_overlay(&mut buf, 10, &o, Rect::at(0, 0, 10, 6));
        let at = |x: usize, y: usize| buf[y * 10 + x];
        assert_eq!((at(2, 1), at(3, 4)), (7, 7), "the first part");
        assert_eq!((at(4, 2), at(7, 3)), (7, 7), "the second part");
        assert_eq!((at(4, 1), at(7, 4)), (0, 0), "between the parts");
        assert_eq!(at(1, 1), 0, "outside the rectangle");
    }

    #[test]
    fn compositor_kind_from_the_environment_or_the_display() {
        use CompositorKind::*;
        assert_eq!(CompositorKind::choose(None, true), Layered, "real display");
        assert_eq!(CompositorKind::choose(None, false), Software, "headless driver");
        assert_eq!(CompositorKind::choose(Some("software"), true), Software);
        assert_eq!(CompositorKind::choose(Some(" Layered "), false), Layered);
        assert_eq!(CompositorKind::choose(Some("bogus"), false), Software, "unknown: default");
        assert_eq!(CompositorKind::choose(Some(""), true), Layered, "empty: default");
    }

    /// Partial uploads replace client pels only: never the border drawn
    /// over the client's bottom rows, never the title bar.
    #[test]
    fn partial_uploads_stay_inside_the_border() {
        use crate::loader::FCF_SIZEBORDER;
        let p = place_frame(1, 10, 10, 100, 80, (FCF_TITLEBAR | FCF_SIZEBORDER, 0), (crate::loader::constants::chrome_title_height(), None), None, (96, 60), 600);
        let size = (p.frame.width(), p.frame.height());
        let bw = super::super::frame_border_px(FCF_SIZEBORDER);
        let client = p.client.offset(-p.frame.x0, -p.frame.y0);
        assert_eq!(client.y1, size.1, "the client reaches the frame's bottom edge");
        // The whole surface changed: everything but the border ring.
        let (dst, src) = partial_upload(&p, Rect::at(0, 0, 96, 60), size);
        assert_eq!(dst, Rect::new(client.x0, client.y0, client.x1, size.1 - bw));
        assert_eq!(src, dst.offset(-client.x0, -client.y0));
        assert_eq!((dst.width(), dst.height()), (src.width(), src.height()));
        // A change in the surface's bottom rows only: clipped above the border.
        let (dst, _) = partial_upload(&p, Rect::new(0, 58, 96, 60), size);
        assert!(dst.is_empty() || dst.y1 <= size.1 - bw, "{dst:?}");
        // A change in the middle is passed through unchanged.
        let (dst, src) = partial_upload(&p, Rect::new(5, 5, 9, 7), size);
        assert_eq!(src, Rect::new(5, 5, 9, 7));
        assert_eq!(dst, Rect::new(5, 5, 9, 7).offset(client.x0, client.y0));
        assert!(dst.y0 >= p.title.height(), "below the title bar");
    }

    /// The cursor shows on the client inside the border, never on the
    /// title bar or the border drawn over the client's bottom rows.
    #[test]
    fn cursors_are_clipped_to_the_client_inside_the_border() {
        use crate::loader::FCF_SIZEBORDER;
        let p = place_frame(1, 10, 10, 100, 80, (FCF_TITLEBAR | FCF_SIZEBORDER, 0), (crate::loader::constants::chrome_title_height(), None), None, (96, 60), 600);
        let bw = super::super::frame_border_px(FCF_SIZEBORDER);
        let clip = cursor_clip(&p);
        assert_eq!(clip, Rect::new(p.client.x0, p.client.y0, p.client.x1, p.frame.y1 - bw));
        assert!(clip.y0 >= p.title.y1, "below the title bar");
    }

    /// A frame enlarged by a whole scale samples back to its pels exactly.
    #[test]
    fn a_scaled_frame_samples_back_to_its_pels() {
        let pels = vec![1, 2, 3, 4, 5, 6];
        let p = &pels;
        let big: Vec<u32> = (0..4).flat_map(|y| (0..6).map(move |x| p[(y / 2) * 3 + x / 2])).collect();
        assert_eq!(sample_to(&big, (6, 4), (3, 2)), pels);
        assert_eq!(sample_to(&pels, (3, 2), (3, 2)), pels, "the same size: unchanged");
        assert_eq!(sample_to(&[], (0, 0), (2, 1)), vec![0, 0], "nothing to sample");
    }

    #[test]
    fn copy_rect_takes_rows_of_a_rectangle() {
        let buf: Vec<u32> = (0..20).collect(); // 5 x 4
        let mut out = vec![99];
        copy_rect(&buf, 5, Rect::new(1, 1, 3, 3), &mut out);
        assert_eq!(out, vec![6, 7, 11, 12]);
    }

    /// The grid of host pixels (ADR-0159 step 2b part 3): cells tile, and a
    /// pixmap's pel size comes back from its host size for any dp ≥ 1.
    #[test]
    fn pel_cells_tile_and_pixmap_sizes_come_back() {
        for dp in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let mut x = 0;
            for i in 0..50 { assert!(grid(i + 1, dp) >= grid(i, dp) && grid(i, dp) == x.max(grid(i, dp))); x = grid(i + 1, dp); }
            for n in 1..300 {
                let host = grid(n, dp);
                assert_eq!((f64::from(host) / dp).round() as i32, n, "{n} pels at {dp}");
            }
        }
        assert_eq!(grid_rect(Rect::new(1, 2, 3, 5), 1.5), Rect::new(2, 3, 5, 8));
    }

    #[test]
    fn uploads_read_only_inside_the_buffer() {
        // A 10 x 4 buffer.
        assert_eq!(upload_span(Rect::at(0, 0, 10, 4), 40, 10), Some(0..40), "everything");
        assert_eq!(upload_span(Rect::new(2, 1, 5, 3), 40, 10), Some(12..25), "rows 1-2, columns 2-4");
        assert_eq!(upload_span(Rect::new(9, 3, 10, 4), 40, 10), Some(39..40), "last pixel");
        for bad in [Rect::new(-1, 0, 3, 3), Rect::new(0, -1, 3, 3), Rect::new(0, 0, 11, 1),
                    Rect::new(0, 3, 10, 5), Rect::EMPTY] {
            assert_eq!(upload_span(bad, 40, 10), None, "{bad:?}");
        }
        assert_eq!(upload_span(Rect::at(0, 0, 10, 4), 39, 10), None, "a short buffer has 3 full rows");
        assert_eq!(upload_span(Rect::at(0, 0, 1, 1), 0, 0), None, "zero width");
    }

    #[test]
    fn a_covering_surface_paints_the_whole_frame() {
        let p = place_frame(1, 10, 10, 100, 80, (FCF_TITLEBAR | FCF_BORDER, 0), (crate::loader::constants::chrome_title_height(), None), None, (96, 60), 600);
        let (cw, ch) = (p.client.width() as u32, p.client.height() as u32);
        assert_eq!(painted_parts(&p, cw, ch), vec![p.frame]);
        assert_eq!(painted_parts(&p, 500, 500), vec![p.frame], "a larger surface is clipped");
    }

    #[test]
    fn a_small_surface_leaves_the_rest_of_the_client_unpainted() {
        let p = place_frame(1, 10, 10, 100, 80, (FCF_TITLEBAR | FCF_BORDER, 0), (crate::loader::constants::chrome_title_height(), None), None, (40, 20), 600);
        let parts = painted_parts(&p, 40, 20);
        let area = |rs: &[Rect]| rs.iter().map(|r| r.width() as i64 * r.height() as i64).sum::<i64>();
        let client = p.client.width() as i64 * p.client.height() as i64;
        assert_eq!(area(&parts), area(&[p.frame]) - (client - 40 * 20));
        let c = p.client;
        let inside = |x: i32, y: i32| parts.iter().any(|r| r.contains(&Rect::at(x, y, 1, 1)));
        assert!(inside(c.x0, c.y0), "the surface's top-left");
        assert!(inside(c.x0 + 39, c.y0 + 19), "the surface's bottom-right pel");
        assert!(!inside(c.x0 + 40, c.y0), "right of the surface");
        assert!(!inside(c.x0, c.y0 + 20), "below the surface");
        assert!(inside(p.title.x0, p.title.y0), "chrome is always painted");
        for (i, a) in parts.iter().enumerate() {
            for b in &parts[i + 1..] {
                assert!(a.intersect(b).is_empty(), "parts do not overlap");
            }
        }
    }

    #[test]
    fn moving_a_placement_keeps_its_layout_and_drops_the_pulldown() {
        let p = place_frame(1, 10, 10, 100, 80, (FCF_TITLEBAR | FCF_BORDER, 0), (crate::loader::constants::chrome_title_height(), Some(i32::from(crate::loader::constants::menu_bar_height()))), Some((5, 120, 30)), (96, 40), 600);
        assert!(!p.pulldown.is_empty());
        let m = p.moved_without_pulldown(-p.frame.x0, -p.frame.y0);
        assert_eq!((m.frame.x0, m.frame.y0), (0, 0));
        assert_eq!(m.client, p.client.offset(-p.frame.x0, -p.frame.y0));
        assert_eq!(m.menu_bar, p.menu_bar.offset(-p.frame.x0, -p.frame.y0));
        assert!(m.pulldown.is_empty());
    }
}
