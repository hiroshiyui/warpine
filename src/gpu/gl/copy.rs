// SPDX-License-Identifier: GPL-3.0-or-later

//! `pglCopyContext`: state of one context given to another. EGL has no call
//! for it, so the state is asked for and set again, by the groups of
//! `glPushAttrib` (OpenGL 1.1's state tables, section 6.2).
//!
//! Two things have no call that sets them and stay as they are: the current
//! raster position, and which texture is resident.

use super::egl::Egl;
use super::tables::o;
use super::wire::Data;

/// The bits of `glPushAttrib`.
mod group {
    pub const CURRENT: u32 = 0x1;
    pub const POINT: u32 = 0x2;
    pub const LINE: u32 = 0x4;
    pub const POLYGON: u32 = 0x8;
    pub const POLYGON_STIPPLE: u32 = 0x10;
    pub const PIXEL_MODE: u32 = 0x20;
    pub const LIGHTING: u32 = 0x40;
    pub const FOG: u32 = 0x80;
    pub const DEPTH: u32 = 0x100;
    pub const ACCUM: u32 = 0x200;
    pub const STENCIL: u32 = 0x400;
    pub const VIEWPORT: u32 = 0x800;
    pub const TRANSFORM: u32 = 0x1000;
    pub const ENABLE: u32 = 0x2000;
    pub const COLOR: u32 = 0x4000;
    pub const HINT: u32 = 0x8000;
    pub const EVAL: u32 = 0x1_0000;
    pub const LIST: u32 = 0x2_0000;
    pub const TEXTURE: u32 = 0x4_0000;
    pub const SCISSOR: u32 = 0x8_0000;
}

const MATRIX_MODE: u32 = 0x0BA0;
const MODELVIEW: u64 = 0x1700;
const MODELVIEW_MATRIX: u32 = 0x0BA6;
const COLOR_MATERIAL: u32 = 0x0B57;
/// Room for what a query answers.
const ROOM: usize = 256;
const LIGHTS: u32 = 8;
const CLIP_PLANES: u32 = 6;

/// What can be enabled, from each first name to its last, and the group it
/// is in besides `GL_ENABLE_BIT`'s.
const SWITCHES: &[(u32, &[(u32, u32)])] = &[
    (group::POINT, &[(0x0B10, 0x0B10)]),
    (group::LINE, &[(0x0B20, 0x0B20), (0x0B24, 0x0B24)]),
    (group::POLYGON, &[(0x0B41, 0x0B42), (0x0B44, 0x0B44), (0x2A01, 0x2A02), (0x8037, 0x8037)]),
    (group::LIGHTING, &[(0x0B50, 0x0B50), (0x0B57, 0x0B57), (0x4000, 0x4007)]),
    (group::FOG, &[(0x0B60, 0x0B60)]),
    (group::DEPTH, &[(0x0B71, 0x0B71)]),
    (group::STENCIL, &[(0x0B90, 0x0B90)]),
    (group::TRANSFORM, &[(0x0BA1, 0x0BA1), (0x3000, 0x3005)]),
    (group::COLOR, &[(0x0BC0, 0x0BC0), (0x0BD0, 0x0BD0), (0x0BE2, 0x0BE2), (0x0BF1, 0x0BF2)]),
    (group::EVAL, &[(0x0D80, 0x0D80), (0x0D90, 0x0D98), (0x0DB0, 0x0DB8)]),
    (group::TEXTURE, &[(0x0C60, 0x0C63), (0x0DE0, 0x0DE1)]),
    (group::SCISSOR, &[(0x0C11, 0x0C11)]),
];

/// A call that sets state: its values, and what its last argument points to.
struct Step { ordinal: u32, values: Vec<u64>, data: Option<Data> }

/// State asked for, as the calls that set it.
struct Asked<'a> { egl: &'a Egl, steps: Vec<Step> }

/// A context whose state is asked for or set is current on this thread.
impl Asked<'_> {
    /// What the query `ordinal` writes to its last argument.
    fn ask(&self, ordinal: u32, first: &[u32]) -> Data {
        let mut room = Data::zeros(ROOM, 0);
        let mut args: Vec<u64> = first.iter().map(|&v| u64::from(v)).collect();
        args.push(room.address_mut());
        // SAFETY: a context is current; the queries made here give at most
        // 16 values of 8 bytes, or 128 bytes of a stipple.
        unsafe { self.egl.call(ordinal, &args) };
        room
    }

    fn get<const N: usize>(&self, name: u32) -> [f64; N] {
        let room = self.ask(o::glGetDoublev, &[name]);
        std::array::from_fn(|i| room.bytes()[8 * i..].first_chunk().map_or(0.0, |b| f64::from_le_bytes(*b)))
    }

    fn word(&self, name: u32) -> u64 { u64::from(self.ask(o::glGetIntegerv, &[name]).bytes().first_chunk().map_or(0, |b| u32::from_le_bytes(*b))) }

    fn is_on(&self, name: u32) -> bool {
        // SAFETY: a context is current; the argument is a value.
        unsafe { self.egl.call(o::glIsEnabled, &[u64::from(name)]) & 0xFF != 0 }
    }

    fn set(&mut self, ordinal: u32, values: &[u64]) { self.steps.push(Step { ordinal, values: values.to_vec(), data: None }); }
    fn set_data(&mut self, ordinal: u32, values: &[u32], data: Data) { self.steps.push(Step { ordinal, values: values.iter().map(|&v| u64::from(v)).collect(), data: Some(data) }); }

    /// `setter` with the words that `names` have.
    fn words(&mut self, setter: u32, names: &[u32]) {
        let values: Vec<_> = names.iter().map(|&n| self.word(n)).collect();
        self.set(setter, &values);
    }
    /// `setter` with the first `N` values of `name`, as doubles or floats.
    fn doubles<const N: usize>(&mut self, setter: u32, name: u32) { let v = self.get::<N>(name).map(f64::to_bits); self.set(setter, &v); }
    fn floats<const N: usize>(&mut self, setter: u32, name: u32) { let v = self.get::<N>(name).map(|v| u64::from((v as f32).to_bits())); self.set(setter, &v); }
    fn float_vector(&mut self, setter: u32, name: u32) {
        let data = self.ask(o::glGetFloatv, &[name]);
        self.set_data(setter, &[name], data);
    }
    /// What `query` gives of `of` and each name, set by `setter`.
    fn of(&mut self, query: u32, setter: u32, of: u32, names: impl IntoIterator<Item = u32>) {
        for name in names { let data = self.ask(query, &[of, name]); self.set_data(setter, &[of, name], data); }
    }

    fn state(&mut self, mask: u32, shares: bool) {
        let has = |group: u32| mask & group != 0;
        // Set, a tracked material would follow the colour.
        if has(group::LIGHTING) { self.set(o::glDisable, &[u64::from(COLOR_MATERIAL)]); }
        if has(group::CURRENT) {
            self.doubles::<4>(o::glColor4d, 0x0B00);
            self.doubles::<1>(o::glIndexd, 0x0B01);
            self.doubles::<3>(o::glNormal3d, 0x0B02);
            self.doubles::<4>(o::glTexCoord4d, 0x0B03);
            self.words(o::glEdgeFlag, &[0x0B43]);
        }
        if has(group::POINT) { self.floats::<1>(o::glPointSize, 0x0B11); }
        if has(group::LINE) {
            self.floats::<1>(o::glLineWidth, 0x0B21);
            self.words(o::glLineStipple, &[0x0B26, 0x0B25]);
        }
        if has(group::POLYGON) {
            let modes = self.get::<2>(0x0B40);
            for (face, mode) in [0x0404, 0x0405].into_iter().zip(modes) { self.set(o::glPolygonMode, &[face, mode as u64]); }
            self.words(o::glCullFace, &[0x0B45]);
            self.words(o::glFrontFace, &[0x0B46]);
            let offset = [0x8038, 0x2A00].map(|n| u64::from((self.get::<1>(n)[0] as f32).to_bits()));
            self.set(o::glPolygonOffset, &offset);
        }
        if has(group::POLYGON_STIPPLE) {
            let data = self.ask(o::glGetPolygonStipple, &[]);
            self.set_data(o::glPolygonStipple, &[], data);
        }
        if has(group::PIXEL_MODE) {
            for name in (0x0D10..=0x0D1F).filter(|n| !(0x0D16..=0x0D17).contains(n)) {
                let v = self.get::<1>(name)[0] as f32;
                self.set(o::glPixelTransferf, &[u64::from(name), u64::from(v.to_bits())]);
            }
            let zoom = [0x0D16, 0x0D17].map(|n| u64::from((self.get::<1>(n)[0] as f32).to_bits()));
            self.set(o::glPixelZoom, &zoom);
        }
        if has(group::LIGHTING) {
            self.words(o::glShadeModel, &[0x0B54]);
            for name in 0x0B51..=0x0B53 { self.float_vector(o::glLightModelfv, name); }
            self.words(o::glColorMaterial, &[0x0B55, 0x0B56]);
            for light in 0..LIGHTS { self.of(o::glGetLightfv, o::glLightfv, 0x4000 + light, 0x1200..=0x1209); }
            for face in [0x0404, 0x0405] { self.of(o::glGetMaterialfv, o::glMaterialfv, face, [0x1200, 0x1201, 0x1202, 0x1600, 0x1601, 0x1603]); }
        }
        if has(group::FOG) { for name in 0x0B61..=0x0B66 { self.float_vector(o::glFogfv, name); } }
        if has(group::DEPTH) {
            self.words(o::glDepthFunc, &[0x0B74]);
            self.words(o::glDepthMask, &[0x0B72]);
            self.doubles::<1>(o::glClearDepth, 0x0B73);
        }
        if has(group::ACCUM) { self.floats::<4>(o::glClearAccum, 0x0B80); }
        if has(group::STENCIL) {
            self.words(o::glStencilFunc, &[0x0B92, 0x0B97, 0x0B93]);
            self.words(o::glStencilOp, &[0x0B94, 0x0B95, 0x0B96]);
            self.words(o::glClearStencil, &[0x0B91]);
            self.words(o::glStencilMask, &[0x0B98]);
        }
        let areas = [(group::VIEWPORT, o::glViewport, 0x0BA2), (group::SCISSOR, o::glScissor, 0x0C10)];
        for (group, setter, name) in areas {
            if has(group) { let area = self.get::<4>(name).map(|v| u64::from(v as i32 as u32)); self.set(setter, &area); }
        }
        if has(group::VIEWPORT) { self.doubles::<2>(o::glDepthRange, 0x0B70); }
        if has(group::TRANSFORM) {
            for plane in 0x3000..0x3000 + CLIP_PLANES {
                let data = self.ask(o::glGetClipPlane, &[plane]);
                self.set_data(o::glClipPlane, &[plane], data);
            }
        }
        if has(group::COLOR) {
            let reference = u64::from((self.get::<1>(0x0BC2)[0] as f32).to_bits());
            let function = self.word(0x0BC1);
            self.set(o::glAlphaFunc, &[function, reference]);
            self.words(o::glBlendFunc, &[0x0BE1, 0x0BE0]);
            self.words(o::glLogicOp, &[0x0BF0]);
            self.floats::<4>(o::glClearColor, 0x0C22);
            self.floats::<1>(o::glClearIndex, 0x0C20);
            let colors = self.get::<4>(0x0C23).map(|v| u64::from(v != 0.0));
            self.set(o::glColorMask, &colors);
            self.words(o::glIndexMask, &[0x0C21]);
        }
        if has(group::HINT) { for name in 0x0C50..=0x0C54 { let v = self.word(name); self.set(o::glHint, &[u64::from(name), v]); } }
        if has(group::EVAL) {
            let ([a, b], n) = (self.get::<2>(0x0DD0).map(f64::to_bits), self.word(0x0DD1));
            self.set(o::glMapGrid1d, &[n, a, b]);
            let ([a, b, c, d], [n, m]) = (self.get::<4>(0x0DD2).map(f64::to_bits), self.get::<2>(0x0DD3));
            self.set(o::glMapGrid2d, &[n as u64, a, b, m as u64, c, d]);
        }
        if has(group::LIST) { self.words(o::glListBase, &[0x0B32]); }
        if has(group::TEXTURE) {
            for (target, bound) in [(0x0DE0, 0x8068), (0x0DE1, 0x8069)] {
                // (A name says something only where the objects are shared.)
                if shares { let name = self.word(bound); self.set(o::glBindTexture, &[u64::from(target), name]); }
                self.of(o::glGetTexParameterfv, o::glTexParameterfv, target, [0x1004, 0x2800, 0x2801, 0x2802, 0x2803]);
            }
            self.of(o::glGetTexEnvfv, o::glTexEnvfv, 0x2300, [0x2200, 0x2201]);
            for coordinate in 0x2000..=0x2003 { self.of(o::glGetTexGendv, o::glTexGendv, coordinate, 0x2500..=0x2502); }
        }
        for (group, names) in SWITCHES {
            if !has(*group) && !has(group::ENABLE) { continue; }
            for name in names.iter().flat_map(|&(first, last)| first..=last) {
                let ordinal = if self.is_on(name) { o::glEnable } else { o::glDisable };
                self.set(ordinal, &[u64::from(name)]);
            }
        }
        if has(group::TRANSFORM) { self.words(o::glMatrixMode, &[MATRIX_MODE]); }
    }
}

/// The state of a context: the groups `mask` names.
pub struct State(Vec<Step>);

impl State {
    /// Ask the current context for it. `shares`: the one it is for shares
    /// this one's textures.
    pub fn of(egl: &Egl, mask: u32, shares: bool) -> State {
        let mut asked = Asked { egl, steps: Vec::new() };
        asked.state(mask, shares);
        State(asked.steps)
    }

    /// Give it to the current context.
    pub fn give(self, egl: &Egl) {
        // Lights and planes are told in the coordinates they are given in
        // and kept in the eye's: they are set with no matrix between.
        let asked = Asked { egl, steps: Vec::new() };
        let (mode, matrix) = (asked.word(MATRIX_MODE), asked.ask(o::glGetDoublev, &[MODELVIEW_MATRIX]));
        let (chosen, state): (Vec<_>, Vec<_>) = self.0.into_iter().partition(|s| s.ordinal == o::glMatrixMode);
        let mode = chosen.first().map_or(mode, |s| s.values[0]);
        let step = |ordinal, values, data| Step { ordinal, values, data };
        let mut steps = vec![step(o::glMatrixMode, vec![MODELVIEW], None), step(o::glLoadIdentity, vec![], None)];
        steps.extend(state);
        steps.extend([step(o::glLoadMatrixd, vec![], Some(matrix)), step(o::glMatrixMode, vec![mode], None)]);
        for step in &steps {
            let mut args = step.values.clone();
            args.extend(step.data.as_ref().map(Data::address));
            // SAFETY: a context is current; a pointer is to `ROOM` bytes, more
            // than any of these calls reads.
            unsafe { egl.call(step.ordinal, &args) };
        }
    }
}
