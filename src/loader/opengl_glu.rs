// SPDX-License-Identifier: GPL-3.0-or-later
//
// GLU by "The OpenGL Graphics System Utility Library" (version 1.3, 1998):
// matrices, pictures of other sizes with their mipmaps, and quadrics. What
// it draws it draws with `gl` calls, so it goes into display lists as the
// program's own does. Its tessellator and NURBS are in `glu_calls.rs`.

use std::f64::consts::PI;

use super::mutex_ext::MutexExt;
use super::opengl::{Context, Program};
use super::Loader;
use crate::gpu::gl::sizes::{self, BITMAP, MAX_DATA};
use crate::gpu::gl::tables::o;
use crate::gpu::gl::wire::Message;

const GLU_VERSION: u32 = 100_800;
const GLU_EXTENSIONS: u32 = 100_801;
pub(super) const GLU_INVALID_ENUM: u32 = 100_900;
pub(super) const GLU_INVALID_VALUE: u32 = 100_901;
pub(super) const GLU_OUT_OF_MEMORY: u32 = 100_902;
const GLU_INCOMPATIBLE: u32 = 100_903;

const POINT: u32 = 100_010;
const LINE: u32 = 100_011;
const FILL: u32 = 100_012;
const SILHOUETTE: u32 = 100_013;
const SMOOTH: u32 = 100_000;
const FLAT: u32 = 100_001;
const NONE: u32 = 100_002;
const OUTSIDE: u32 = 100_020;
const INSIDE: u32 = 100_021;

const GL_POINTS: u64 = 0;
const GL_LINE_LOOP: u64 = 2;
const GL_LINE_STRIP: u64 = 3;
const GL_QUADS: u64 = 7;
const GL_QUAD_STRIP: u64 = 8;

const MAX_TEXTURE_SIZE: u32 = 0x0D33;
const COLOR_INDEX: u32 = 0x1900;
const DEPTH_COMPONENT: u32 = 0x1902;
const UNSIGNED_BYTE: u32 = 0x1401;

/// The most vertices of one quadric: more, and its call would not end.
const MAX_VERTICES: usize = 1 << 22;

type Matrix = [f64; 16];
type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }
fn cross(a: V3, b: V3) -> V3 { [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]] }
/// (A vector of no length stays as it is.)
fn unit(v: V3) -> V3 {
    let length = v.iter().map(|c| c * c).sum::<f64>().sqrt();
    if length == 0.0 { v } else { v.map(|c| c / length) }
}

/// `gluPerspective`'s matrix, by columns as all are here; `None` when it
/// has none.
fn perspective(fovy: f64, aspect: f64, near: f64, far: f64) -> Option<Matrix> {
    let half = (fovy / 2.0).to_radians();
    if near == far || half.sin() == 0.0 || aspect == 0.0 { return None; }
    let f = half.cos() / half.sin();
    let mut m = [0.0; 16];
    (m[0], m[5], m[10]) = (f / aspect, f, (far + near) / (near - far));
    (m[11], m[14]) = (-1.0, 2.0 * far * near / (near - far));
    Some(m)
}

/// `gluLookAt`'s, without the move to the eye.
fn look_at(eye: V3, center: V3, up: V3) -> Matrix {
    let f = unit(sub(center, eye));
    let s = unit(cross(f, up));
    let u = cross(s, f);
    [s[0], u[0], -f[0], 0.0, s[1], u[1], -f[1], 0.0, s[2], u[2], -f[2], 0.0, 0.0, 0.0, 0.0, 1.0]
}

pub(super) fn product(a: &Matrix, b: &Matrix) -> Matrix { std::array::from_fn(|i| (0..4).map(|k| a[k * 4 + i % 4] * b[i / 4 * 4 + k]).sum()) }

fn apply(m: &Matrix, v: [f64; 4]) -> [f64; 4] { std::array::from_fn(|i| (0..4).map(|k| m[k * 4 + i] * v[k]).sum()) }

/// By elimination, the largest pivot first; `None` for a matrix without one.
fn inverse(m: &Matrix) -> Option<Matrix> {
    let mut rows: [[f64; 8]; 4] = std::array::from_fn(|r| std::array::from_fn(|c| if c < 4 { m[c * 4 + r] } else { f64::from(u8::from(c - 4 == r)) }));
    for c in 0..4 {
        let pivot = (c..4).max_by(|&a, &b| rows[a][c].abs().total_cmp(&rows[b][c].abs()))?;
        rows.swap(c, pivot);
        let p = rows[c][c];
        if p == 0.0 || !p.is_finite() { return None; }
        rows[c] = rows[c].map(|v| v / p);
        let row = rows[c];
        for (r, other) in rows.iter_mut().enumerate() {
            if r == c { continue; }
            let k = other[c];
            for (v, p) in other.iter_mut().zip(row) { *v -= k * p; }
        }
    }
    Some(std::array::from_fn(|i| rows[i % 4][4 + i / 4]))
}

fn project(at: V3, model: &Matrix, proj: &Matrix, view: [i32; 4]) -> Option<V3> {
    let v = apply(proj, apply(model, [at[0], at[1], at[2], 1.0]));
    if v[3] == 0.0 { return None; }
    let [x, y, w, h] = view.map(f64::from);
    let [a, b, c] = [0, 1, 2].map(|i| (v[i] / v[3] + 1.0) / 2.0);
    Some([x + w * a, y + h * b, c])
}

fn unproject(win: V3, model: &Matrix, proj: &Matrix, view: [i32; 4]) -> Option<V3> {
    let [x, y, w, h] = view.map(f64::from);
    let at = [(win[0] - x) / w, (win[1] - y) / h, win[2]].map(|v| v * 2.0 - 1.0);
    let v = apply(&inverse(&product(proj, model))?, [at[0], at[1], at[2], 1.0]);
    if v[3] == 0.0 { None } else { Some([v[0] / v[3], v[1] / v[3], v[2] / v[3]]) }
}

/// The text of an error of OpenGL's or GLU's.
fn error_text(error: u32) -> Option<&'static str> {
    Some(match error {
        0 => "no error",
        0x0500 | GLU_INVALID_ENUM => "invalid enumerant",
        0x0501 | GLU_INVALID_VALUE => "invalid value",
        0x0502 => "invalid operation",
        0x0503 => "stack overflow",
        0x0504 => "stack underflow",
        0x0505 | GLU_OUT_OF_MEMORY => "out of memory",
        GLU_INCOMPATIBLE => "incompatible gl version",
        100_151 => "gluTessBeginPolygon is missing",
        100_152 => "gluTessBeginContour is missing",
        100_153 => "gluTessEndPolygon is missing",
        100_154 => "gluTessEndContour is missing",
        100_155 => "a coordinate that is too large",
        100_156 => "contours that cross need a combine callback",
        100_157 | 100_158 => "a tessellation error",
        _ => return super::glu_nurbs::error_text(error),
    })
}

// ── Pictures ────────────────────────────────────────────────────────────────

/// A picture's values: colours and depth from 0 (or -1) to 1, indices as
/// they are.
struct Picture { w: usize, h: usize, n: usize, values: Vec<f32> }

/// Whether a format's values are numbers that name something.
fn is_index(format: u32) -> bool { matches!(format, COLOR_INDEX | 0x1901) }

fn decode(format: u32, ty: u32, w: usize, h: usize, tight: &[u8]) -> Option<Picture> {
    let n = sizes::components(format)?;
    if ty == BITMAP {
        let row = w.div_ceil(8);
        let values = (0..w * h).map(|i| f32::from(tight[i / w * row + i % w / 8] >> (7 - i % w % 8) & 1)).collect();
        return Some(Picture { w, h, n, values });
    }
    let as_is = is_index(format);
    // Signed values are taken by the 1.1 specification's table 2.6.
    let part = |v: f64, bits: i32, signed: bool| {
        let all = 2f64.powi(bits) - 1.0;
        (if as_is { v } else if signed { (2.0 * v + 1.0) / all } else { v / all }) as f32
    };
    let values = tight.chunks_exact(sizes::type_size(ty)?).map(|b| {
        let whole = b.iter().rev().fold(0u32, |v, &b| v << 8 | u32::from(b));
        match ty {
            0x1400 => part(f64::from(whole as i8), 8, true),
            UNSIGNED_BYTE => part(f64::from(whole), 8, false),
            0x1402 => part(f64::from(whole as i16), 16, true),
            0x1403 => part(f64::from(whole), 16, false),
            0x1404 => part(f64::from(whole as i32), 32, true),
            0x1405 => part(f64::from(whole), 32, false),
            _ => f32::from_bits(whole),
        }
    }).collect();
    Some(Picture { w, h, n, values })
}

fn encode(p: &Picture, format: u32, ty: u32) -> Vec<u8> {
    if ty == BITMAP {
        let mut out = vec![0u8; p.w.div_ceil(8) * p.h];
        for (i, v) in p.values.iter().enumerate() {
            if v.round() as i64 & 1 != 0 { out[i / p.w * p.w.div_ceil(8) + i % p.w / 8] |= 0x80 >> (i % p.w % 8); }
        }
        return out;
    }
    let as_is = is_index(format);
    let part = |v: f32, bits: i32, signed: bool| {
        let all = 2f64.powi(bits) - 1.0;
        let v = f64::from(v);
        (if as_is { v } else if signed { (v * all - 1.0) / 2.0 } else { v * all }).round()
    };
    // (`as` keeps within the type.)
    let one = |v: f32| match ty {
        0x1400 => (part(v, 8, true) as i8).to_le_bytes().to_vec(),
        UNSIGNED_BYTE => vec![part(v, 8, false) as u8],
        0x1402 => (part(v, 16, true) as i16).to_le_bytes().to_vec(),
        0x1403 => (part(v, 16, false) as u16).to_le_bytes().to_vec(),
        0x1404 => (part(v, 32, true) as i32).to_le_bytes().to_vec(),
        0x1405 => (part(v, 32, false) as u32).to_le_bytes().to_vec(),
        _ => v.to_le_bytes().to_vec(),
    };
    p.values.iter().flat_map(|&v| one(v)).collect()
}

/// What of `from` pels in a row makes up each of `to`: the first, and the
/// parts of it and those after it. Fewer pels are the average of those they
/// cover, more pels lie between their neighbours.
fn weights(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let step = from as f64 / to as f64;
    (0..to).map(|i| {
        if step >= 1.0 {
            let (a, b) = (i as f64 * step, (i + 1) as f64 * step);
            let last = (b.ceil() as usize).min(from);
            let first = (a as usize).min(last - 1);
            (first, (first..last).map(|p| (((p + 1) as f64).min(b) - (p as f64).max(a)).max(0.0) as f32 / step as f32).collect())
        } else {
            let at = ((i as f64 + 0.5) * step - 0.5).clamp(0.0, (from - 1) as f64);
            let first = (at as usize).min(from.saturating_sub(2));
            let part = (at - first as f64) as f32;
            (first, if from == 1 { vec![1.0] } else { vec![1.0 - part, part] })
        }
    }).collect()
}

impl Picture {
    fn scaled(&self, w: usize, h: usize) -> Picture {
        let n = self.n;
        let mut wide = vec![0f32; w * self.h * n];
        let columns = weights(self.w, w);
        for (to, from) in wide.chunks_exact_mut(w * n).zip(self.values.chunks_exact(self.w * n)) {
            for (pel, (first, parts)) in to.chunks_exact_mut(n).zip(&columns) {
                for (part, one) in parts.iter().zip(from[first * n..].chunks_exact(n)) {
                    for (v, f) in pel.iter_mut().zip(one) { *v += part * f; }
                }
            }
        }
        let mut values = vec![0f32; w * h * n];
        for (to, (first, parts)) in values.chunks_exact_mut(w * n).zip(weights(self.h, h)) {
            for (part, row) in parts.iter().zip(wide[first * w * n..].chunks_exact(w * n)) {
                for (v, f) in to.iter_mut().zip(row) { *v += part * f; }
            }
        }
        Picture { w, h, n, values }
    }
}

/// The nearest power of two: from half-way on, the higher one.
fn nearest_power(n: usize) -> usize {
    let low = 1 << n.ilog2();
    if n - low >= low.div_ceil(2) && n != low { low * 2 } else { low }
}

// ── Quadrics ────────────────────────────────────────────────────────────────

/// A `GLUquadric`: how it is drawn.
pub(super) struct Quadric { style: u32, normals: u32, orientation: u32, texture: bool, /** Its `GLU_ERROR`. */ on_error: u32 }

/// One vertex, or a facet's middle.
#[derive(Clone, Copy, Debug)]
struct Point { at: V3, normal: V3, texture: [f64; 2] }

/// A quadric's surface: `slices` around, `stacks` along, seen from outside
/// with the slices to the left and the stacks up.
struct Surface<'a> {
    slices: usize,
    stacks: usize,
    /// The point at a slice and a stack, whole ones or between them.
    point: &'a dyn Fn(f64, f64) -> Point,
    /// Whether the last slice is the first again.
    is_round: bool,
    /// Whether its stacks lie in a plane, or its slices too: a silhouette
    /// leaves out what is between facets of one plane.
    is_straight: bool,
    is_flat: bool,
}

/// What a quadric is drawn with.
enum Emit { Begin(u64), End, Normal(V3), Texture([f64; 2]), Vertex(V3) }

impl Quadric {
    pub(super) fn new() -> Quadric { Quadric { style: FILL, normals: SMOOTH, orientation: OUTSIDE, texture: false, on_error: 0 } }

    fn draw(&self, s: &Surface, emit: &mut dyn FnMut(Emit)) {
        let sign = if self.orientation == INSIDE { -1.0 } else { 1.0 };
        let normal = |emit: &mut dyn FnMut(Emit), p: Point| emit(Emit::Normal(p.normal.map(|c| c * sign)));
        let vertex = |emit: &mut dyn FnMut(Emit), i: usize, j: usize, own_normal: bool| {
            let p = (s.point)(i as f64, j as f64);
            if own_normal && self.normals != NONE { normal(emit, p); }
            if self.texture { emit(Emit::Texture(p.texture)); }
            emit(Emit::Vertex(p.at));
        };
        let (around, along) = (if s.is_round { s.slices } else { s.slices + 1 }, s.stacks + 1);
        match self.style {
            FILL => for j in 0..s.stacks {
                // From inside, a facet's sides are the other way round.
                let pair = if self.orientation == INSIDE { [j + 1, j] } else { [j, j + 1] };
                if self.normals == FLAT {
                    emit(Emit::Begin(GL_QUADS));
                    for i in 0..s.slices {
                        normal(emit, (s.point)(i as f64 + 0.5, j as f64 + 0.5));
                        for (i, j) in [(i, pair[0]), (i, pair[1]), (i + 1, pair[1]), (i + 1, pair[0])] { vertex(emit, i, j, false); }
                    }
                } else {
                    emit(Emit::Begin(GL_QUAD_STRIP));
                    for i in 0..=s.slices { for j in pair { vertex(emit, i, j, true); } }
                }
                emit(Emit::End);
            },
            POINT => {
                emit(Emit::Begin(GL_POINTS));
                for j in 0..along { for i in 0..around { vertex(emit, i, j, true); } }
                emit(Emit::End);
            }
            _ => {
                let is_silhouette = self.style == SILHOUETTE;
                for j in (0..along).filter(|&j| !(is_silhouette && s.is_straight) || j == 0 || j == s.stacks) {
                    emit(Emit::Begin(if s.is_round { GL_LINE_LOOP } else { GL_LINE_STRIP }));
                    for i in 0..around { vertex(emit, i, j, true); }
                    emit(Emit::End);
                }
                let is_edge = |i: usize| !s.is_round && (i == 0 || i == s.slices);
                for i in (0..around).filter(|&i| !(is_silhouette && s.is_flat) || is_edge(i)) {
                    emit(Emit::Begin(GL_LINE_STRIP));
                    for j in 0..along { vertex(emit, i, j, true); }
                    emit(Emit::End);
                }
            }
        }
    }
}

/// `part` of the way round, from +y by +x.
fn round(part: f64) -> (f64, f64) { (2.0 * PI * part).sin_cos() }

fn sphere(radius: f64, slices: usize, stacks: usize) -> impl Fn(f64, f64) -> Point {
    move |i, j| {
        let (s, t) = (i / slices as f64, j / stacks as f64);
        let ((x, y), (out, down)) = (round(s), (PI * t).sin_cos());
        let normal = [x * out, y * out, -down];
        Point { at: normal.map(|c| c * radius), normal, texture: [s, t] }
    }
}

fn cylinder(base: f64, top: f64, height: f64, slices: usize, stacks: usize) -> impl Fn(f64, f64) -> Point {
    move |i, j| {
        let (s, t) = (i / slices as f64, j / stacks as f64);
        let ((x, y), r) = (round(s), base + (top - base) * t);
        Point { at: [x * r, y * r, height * t], normal: unit([x * height, y * height, base - top]), texture: [s, t] }
    }
}

/// Its stacks go inwards.
fn disk(inner: f64, outer: f64, slices: usize, loops: usize, start: f64, sweep: f64) -> impl Fn(f64, f64) -> Point {
    move |i, j| {
        let (x, y) = round((start + sweep * i / slices as f64) / 360.0);
        let r = outer - (outer - inner) * j / loops as f64;
        let of = |c: f64| if outer == 0.0 { 0.5 } else { (c * r / outer + 1.0) / 2.0 };
        Point { at: [x * r, y * r, 0.0], normal: [0.0, 0.0, 1.0], texture: [of(x), of(y)] }
    }
}

// ── The calls ───────────────────────────────────────────────────────────────

impl Loader {
    /// A call of GLU's: its value, or the calls into the program it makes.
    pub(super) fn glu_call(&self, name: &str, a: &[u64], program: Program) -> (u64, Option<super::pm_hook::CallChain>) {
        if name.contains("Tess") || name.ends_with("Polygon") || name == "gluNextContour" { return self.glu_tess_call(name, a, program); }
        const OF_NURBS: [&str; 5] = ["Nurbs", "Curve", "Surface", "Trim", "Sampling"];
        if OF_NURBS.iter().any(|n| name.contains(n)) { return self.glu_nurbs_call(name, a, program); }
        match self.glu_drawn(name, a, program) {
            Ok(v) => (v, None),
            // A quadric's error is told by its callback.
            Err(error) => {
                let at = self.shared.opengl.lock_or_recover().quadrics.get(&(a[0] as u32)).map_or(0, |q| q.on_error);
                let calls = if at == 0 { Vec::new() } else { vec![super::glu_calls::Call { at, args: vec![u64::from(error)] }] };
                (0, self.glu_chain(calls, 0))
            }
        }
    }

    fn glu_drawn(&self, name: &str, a: &[u64], program: Program) -> Result<u64, u32> {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        let count = |i: usize| i32::try_from(word(i)).ok().map(|v| v as usize).filter(|&v| v > 0);
        let real = |i: usize| a.get(i).map_or(0.0, |&v| f64::from_bits(v));
        let v3 = |i: usize| [real(i), real(i + 1), real(i + 2)];
        let mut state = self.shared.opengl.lock_or_recover();
        match name {
            "gluErrorString" | "gluGetString" => {
                let text = match (name, word(0)) {
                    ("gluGetString", GLU_VERSION) => Some("1.2 Warpine"),
                    ("gluGetString", GLU_EXTENSIONS) => Some(""),
                    ("gluErrorString", error) => error_text(error),
                    _ => None,
                };
                return Ok(text.map_or(0, |t| self.opengl_text(&mut state, t.into())));
            }
            "gluNewQuadric" => {
                state.last_quadric = state.last_quadric.wrapping_add(1).max(1);
                let id = state.last_quadric;
                state.quadrics.insert(id, Quadric::new());
                return Ok(u64::from(id));
            }
            "gluDeleteQuadric" => { state.quadrics.remove(&word(0)); }
            "gluQuadricDrawStyle" | "gluQuadricNormals" | "gluQuadricOrientation" | "gluQuadricTexture" => {
                let Some(q) = state.quadrics.get_mut(&word(0)) else { return Ok(0) };
                match (name, word(1)) {
                    ("gluQuadricDrawStyle", v @ (POINT | LINE | FILL | SILHOUETTE)) => q.style = v,
                    ("gluQuadricNormals", v @ SMOOTH..=NONE) => q.normals = v,
                    ("gluQuadricOrientation", v @ OUTSIDE..=INSIDE) => q.orientation = v,
                    ("gluQuadricTexture", v) => q.texture = v & 0xFF != 0,
                    _ => return Err(GLU_INVALID_ENUM),
                }
            }
            "gluQuadricCallback" => {
                let Some(q) = state.quadrics.get_mut(&word(0)) else { return Ok(0) };
                if word(1) != super::glu_calls::GLU_ERROR { return Err(GLU_INVALID_ENUM); }
                q.on_error = super::glu_calls::procedure(name, a[2]);
            }
            "gluSphere" | "gluCylinder" | "gluDisk" | "gluPartialDisk" => {
                let s = if name == "gluCylinder" { 4 } else if name == "gluSphere" { 2 } else { 3 };
                let (Some(slices), Some(stacks)) = (count(s).filter(|&n| n >= 2), count(s + 1)) else { return Err(GLU_INVALID_VALUE) };
                if slices.checked_mul(stacks).is_none_or(|n| n > MAX_VERTICES) { return Err(GLU_OUT_OF_MEMORY); }
                let (point, is_round, is_flat): (Box<dyn Fn(f64, f64) -> Point>, _, _) = match name {
                    "gluSphere" => {
                        if real(1) < 0.0 { return Err(GLU_INVALID_VALUE); }
                        (Box::new(sphere(real(1), slices, stacks)), true, false)
                    }
                    "gluCylinder" => {
                        if real(1) < 0.0 || real(2) < 0.0 || real(3) < 0.0 { return Err(GLU_INVALID_VALUE); }
                        (Box::new(cylinder(real(1), real(2), real(3), slices, stacks)), true, false)
                    }
                    _ => {
                        if real(1) < 0.0 || real(2) <= 0.0 || real(1) > real(2) { return Err(GLU_INVALID_VALUE); }
                        let (start, sweep) = if name == "gluDisk" { (0.0, 360.0) } else { (real(5), real(6).clamp(-360.0, 360.0)) };
                        // A sweep the other way is one from its end.
                        let (start, sweep) = if sweep < 0.0 { (start + sweep, -sweep) } else { (start, sweep) };
                        (Box::new(disk(real(1), real(2), slices, stacks, start, sweep)), sweep == 360.0, true)
                    }
                };
                let surface = Surface { slices, stacks, point: &*point, is_round, is_straight: name != "gluSphere", is_flat };
                let state = &mut *state;
                let Some(q) = state.quadrics.get(&word(0)) else { return Ok(0) };
                let Some(c) = state.current.and_then(|c| state.contexts.get(&c.0)) else { return Ok(0) };
                let floats = |v: &[f64]| -> Vec<u64> { v.iter().map(|&v| u64::from((v as f32).to_bits())).collect() };
                q.draw(&surface, &mut |e| match e {
                    Emit::Begin(mode) => c.values(o::glBegin, &[mode]),
                    Emit::End => c.values(o::glEnd, &[]),
                    Emit::Normal(v) => c.values(o::glNormal3f, &floats(&v)),
                    Emit::Texture(v) => c.values(o::glTexCoord2f, &floats(&v)),
                    Emit::Vertex(v) => c.values(o::glVertex3f, &floats(&v)),
                });
            }
            "gluProject" | "gluUnProject" => {
                let matrix = |i: usize| -> Option<Matrix> {
                    let all: Vec<f64> = program.read(a[i], 128)?.as_chunks().0.iter().map(|b| f64::from_le_bytes(*b)).collect();
                    all.try_into().ok()
                };
                let view = viewport(program, a[5]);
                let (Some(model), Some(proj), Some(view)) = (matrix(3), matrix(4), view) else { return Ok(0) };
                let of = if name == "gluProject" { project } else { unproject };
                let Some(at) = of(v3(0), &model, &proj, view) else { return Ok(0) };
                for (to, v) in a[6..9].iter().zip(at) { program.write(*to, &v.to_le_bytes()); }
                return Ok(1);
            }
            _ => {
                let Some(c) = state.context() else { return Ok(0) };
                match name {
                    "gluPerspective" => if let Some(m) = perspective(real(0), real(1), real(2), real(3)) { c.multiply(&m); },
                    "gluOrtho2D" => c.values(o::glOrtho, &[a[0], a[1], a[2], a[3], (-1.0f64).to_bits(), 1.0f64.to_bits()]),
                    "gluLookAt" => {
                        c.multiply(&look_at(v3(0), v3(3), v3(6)));
                        c.values(o::glTranslated, &v3(0).map(|v| (-v).to_bits()));
                    }
                    "gluPickMatrix" => {
                        let Some(view) = viewport(program, a[4]) else { return Ok(0) };
                        let [x, y, w, h] = view.map(f64::from);
                        let (dx, dy) = (real(2), real(3));
                        if dx <= 0.0 || dy <= 0.0 { return Ok(0); }
                        let by = [(w - 2.0 * (real(0) - x)) / dx, (h - 2.0 * (real(1) - y)) / dy, 0.0];
                        c.values(o::glTranslated, &by.map(f64::to_bits));
                        c.values(o::glScaled, &[w / dx, h / dy, 1.0].map(f64::to_bits));
                    }
                    "gluScaleImage" => {
                        let (Some(w), Some(h), Some(to_w), Some(to_h)) = (count(1), count(2), count(5), count(6)) else { return Ok(u64::from(GLU_INVALID_VALUE)) };
                        let from = match c.picture(word(0), word(3), w, h, a[4], program) { Ok(p) => p, Err(e) => return Ok(u64::from(e)) };
                        // Its place is known to be one before it is made.
                        // (So must the one between: the rows are as wide as in the
                        // new picture, and as many as in the old.)
                        if let Err(e) = c.check(word(0), word(7), to_w, to_h).and_then(|()| c.check(word(0), word(7), to_w, h)) { return Ok(u64::from(e)); }
                        let tight = encode(&from.scaled(to_w, to_h), word(0), word(7));
                        c.put(word(0), word(7), to_w, to_h, &tight, a[8], program);
                    }
                    "gluBuild1DMipmaps" => {
                        let Some(w) = count(2) else { return Ok(u64::from(GLU_INVALID_VALUE)) };
                        return Ok(c.mipmaps(true, [word(0), word(1), word(3), word(4)], w, 1, a[5], program));
                    }
                    "gluBuild2DMipmaps" => {
                        let (Some(w), Some(h)) = (count(2), count(3)) else { return Ok(u64::from(GLU_INVALID_VALUE)) };
                        return Ok(c.mipmaps(false, [word(0), word(1), word(4), word(5)], w, h, a[6], program));
                    }
                    _ => log::debug!("[STUB] {name}"),
                }
            }
        }
        Ok(0)
    }
}

pub(super) fn viewport(program: Program, at: u64) -> Option<[i32; 4]> {
    let all: Vec<i32> = program.read(at, 16)?.as_chunks().0.iter().map(|b| i32::from_le_bytes(*b)).collect();
    all.try_into().ok()
}

impl Context {
    fn multiply(&self, m: &Matrix) {
        let mut message = Message::new(o::glMultMatrixd);
        message.data(Some(bytemuck::cast_slice(m)));
        self.queue(message);
    }

    /// Whether a picture may be of this format, type and size; its error.
    fn check(&self, format: u32, ty: u32, w: usize, h: usize) -> Result<(), u32> {
        if sizes::image(format, ty, 1, 1).is_none() { return Err(GLU_INVALID_ENUM); }
        let values = sizes::components(format).and_then(|n| n.checked_mul(w)?.checked_mul(h)?.checked_mul(size_of::<f32>()));
        if values.is_none_or(|n| n > MAX_DATA) { return Err(GLU_OUT_OF_MEMORY); }
        Ok(())
    }

    /// The program's picture at `at`, as its `glPixelStore` has it.
    fn picture(&self, format: u32, ty: u32, w: usize, h: usize, at: u64, program: Program) -> Result<Picture, u32> {
        self.check(format, ty, w, h)?;
        let store = self.client.unpack;
        let place = store.place(format, ty, w, h).ok_or(GLU_OUT_OF_MEMORY)?;
        let span = program.read(at.wrapping_add(place.start as u64), place.span()).ok_or(GLU_INVALID_VALUE)?;
        decode(format, ty, w, h, &store.unpack(&place, &span)).ok_or(GLU_INVALID_ENUM)
    }

    /// `gluBuild1DMipmaps` (`is_row`) and `gluBuild2DMipmaps`: `how` is the target, the
    /// components, the format and the type. 0, or an error.
    fn mipmaps(&self, is_row: bool, how: [u32; 4], w: usize, h: usize, at: u64, program: Program) -> u64 {
        let [target, components, format, ty] = how;
        if is_index(format) && format != COLOR_INDEX || format == DEPTH_COMPONENT { return u64::from(GLU_INVALID_ENUM); }
        let from = match self.picture(format, ty, w, h, at, program) { Ok(p) => p, Err(e) => return u64::from(e) };
        let most = self.integer(MAX_TEXTURE_SIZE).map_or(1, |v| v.max(1) as usize);
        let (mut w, mut h) = (nearest_power(w).min(most), nearest_power(h).min(most));
        // Bits become bytes, which can be between two.
        let ty = if ty == BITMAP { UNSIGNED_BYTE } else { ty };
        let mut level = 0;
        let mut now = if (w, h) == (from.w, from.h) { from } else { from.scaled(w, h) };
        loop {
            let mut m = if is_row {
                Message::of_words(o::glTexImage1D, &[target, level, components, w as u32, 0, format, ty])
            } else {
                Message::of_words(o::glTexImage2D, &[target, level, components, w as u32, h as u32, 0, format, ty])
            };
            m.data(Some(&encode(&now, format, ty)));
            self.queue(m);
            if (w, h) == (1, 1) { return 0; }
            (w, h, level) = ((w / 2).max(1), (h / 2).max(1), level + 1);
            now = now.scaled(w, h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::opengl::{INVALID_ENUM, INVALID_VALUE, OUT_OF_MEMORY};

    fn near(a: &[f64], b: &[f64]) -> bool { a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9) }

    #[test]
    fn a_point_is_projected_and_back() {
        let proj = perspective(90.0, 2.0, 1.0, 10.0).unwrap();
        assert!(near(&project([0.0, 0.0, -1.0], &IDENTITY, &proj, [0, 0, 200, 100]).unwrap(), &[100.0, 50.0, 0.0]));
        assert!(near(&project([20.0, 10.0, -10.0], &IDENTITY, &proj, [0, 0, 200, 100]).unwrap(), &[200.0, 100.0, 1.0]));
        let model = look_at([0.0, 0.0, 5.0], [1.0, 0.0, 5.0], [0.0, 0.0, 1.0]);
        assert!(near(&apply(&model, [1.0, 0.0, 0.0, 1.0]), &[0.0, 0.0, -1.0, 1.0]), "what is ahead");
        assert!(near(&apply(&model, [0.0, 0.0, 1.0, 1.0]), &[0.0, 1.0, 0.0, 1.0]), "what is above");
        let view = [10, 20, 300, 200];
        let win = project([4.0, 0.5, -0.25], &model, &proj, view).unwrap();
        assert!(near(&unproject(win, &model, &proj, view).unwrap(), &[4.0, 0.5, -0.25]));
        assert!(unproject(win, &[0.0; 16], &proj, view).is_none() && perspective(90.0, 1.0, 1.0, 1.0).is_none());
    }

    const IDENTITY: Matrix = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

    #[test]
    fn errors_have_their_texts() {
        for (gl, glu) in [(INVALID_ENUM, GLU_INVALID_ENUM), (INVALID_VALUE, GLU_INVALID_VALUE), (OUT_OF_MEMORY, GLU_OUT_OF_MEMORY)] {
            assert!(error_text(gl).is_some() && error_text(gl) == error_text(glu));
        }
        assert!(error_text(1).is_none());
    }

    #[test]
    fn pictures_are_averaged_and_spread() {
        let of = |w, h, values: &[f32]| Picture { w, h, n: 1, values: values.to_vec() };
        assert_eq!(of(4, 2, &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]).scaled(2, 1).values, [2.5, 4.5]);
        let third = of(3, 1, &[3.0, 6.0, 9.0]).scaled(2, 1).values;
        assert!((third[0] - 4.0).abs() < 1e-5 && (third[1] - 8.0).abs() < 1e-5, "{third:?}");
        assert_eq!(of(2, 1, &[0.0, 1.0]).scaled(4, 1).values, [0.0, 0.25, 0.75, 1.0]);
        assert_eq!(of(1, 1, &[5.0]).scaled(2, 2).values, [5.0; 4]);
        assert_eq!([1, 2, 3, 5, 6, 7, 100].map(nearest_power), [1, 2, 4, 4, 8, 8, 128]);
        for ty in 0x1400..=0x1406 {
            let bytes: Vec<u8> = if ty == 0x1406 { [0.5f32, 1.0].iter().flat_map(|v| v.to_le_bytes()).collect() } else { vec![1, 0, 0, 0, 100, 0, 0, 0] };
            let n = bytes.len() / sizes::type_size(ty).unwrap();
            let there = decode(0x1909, ty, n, 1, &bytes).unwrap();
            assert_eq!(encode(&there, 0x1909, ty), bytes, "{ty:#x}");
            assert_eq!(encode(&decode(COLOR_INDEX, ty, n, 1, &bytes).unwrap(), COLOR_INDEX, ty), bytes, "{ty:#x}");
        }
        let bits = decode(COLOR_INDEX, BITMAP, 9, 2, &[0x81, 0x80, 0, 0]).unwrap();
        assert_eq!(bits.values[..10], [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0]);
        assert_eq!(encode(&bits, COLOR_INDEX, BITMAP), [0x81, 0x80, 0, 0]);
    }

    /// Every facet of every quadric faces where its normals point: outside,
    /// or inside when it is told so.
    #[test]
    fn facets_face_their_normals() {
        type Shape = Box<dyn Fn(f64, f64) -> Point>;
        let shapes: [(Shape, bool); 4] = [
            (Box::new(sphere(2.0, 8, 4)), false), (Box::new(cylinder(2.0, 1.0, 3.0, 8, 4)), false),
            (Box::new(disk(0.5, 2.0, 8, 4, 0.0, 360.0)), true), (Box::new(disk(0.0, 2.0, 8, 4, 30.0, 90.0)), true)];
        for (n, (point, is_flat)) in shapes.iter().enumerate() {
            for (orientation, normals) in [(OUTSIDE, SMOOTH), (INSIDE, SMOOTH), (OUTSIDE, FLAT), (INSIDE, FLAT)] {
                let s = Surface { slices: 8, stacks: 4, point, is_round: n != 3, is_straight: n != 0, is_flat: *is_flat };
                let (mut mode, mut normal, mut facet, mut facets) = (0, [0.0; 3], Vec::new(), 0);
                Quadric { orientation, normals, ..Quadric::new() }.draw(&s, &mut |e| match e {
                    Emit::Begin(m) => (mode, facet) = (m, Vec::new()),
                    Emit::Normal(v) => normal = v,
                    Emit::Vertex(v) => {
                        facet.push(v);
                        if facet.len() < 4 { return; }
                        let q: Vec<V3> = if mode == GL_QUADS { std::mem::take(&mut facet) } else {
                            let q = vec![facet[0], facet[1], facet[3], facet[2]];
                            facet.drain(..2);
                            q
                        };
                        // (The diagonals: a corner may have no width.)
                        let face = cross(sub(q[2], q[0]), sub(q[3], q[1]));
                        let dot: f64 = face.iter().zip(normal).map(|(a, b)| a * b).sum();
                        assert!(dot > 1e-6, "shape {n}, orientation {orientation}, normals {normals}: {dot}");
                        facets += 1;
                    }
                    _ => {}
                });
                assert_eq!(facets, 32);
            }
        }
    }

    #[test]
    fn a_silhouette_leaves_out_what_is_in_a_plane() {
        let point = disk(0.5, 2.0, 8, 4, 0.0, 90.0);
        let lines = |style, is_round| {
            let mut n = 0;
            let s = Surface { slices: 8, stacks: 4, point: &point, is_round, is_straight: true, is_flat: true };
            Quadric { style, ..Quadric::new() }.draw(&s, &mut |e| if let Emit::Begin(_) = e { n += 1 });
            n
        };
        assert_eq!([lines(LINE, true), lines(LINE, false), lines(SILHOUETTE, true), lines(SILHOUETTE, false)], [13, 14, 2, 4]);
    }
}
