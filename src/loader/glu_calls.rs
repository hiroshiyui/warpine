// SPDX-License-Identifier: GPL-3.0-or-later
//
// GLU's tessellator and NURBS objects as programs have them (ADR-0217), and
// what calls into the program: a polygon's triangles, new corners, errors.
//
// A polygon is made into triangles once it is whole. What the program is to
// hear of it is a job: a call chain makes some of its calls, comes back
// here, and makes the next, until all are made. A new corner's data is the
// program's answer to one of them.

use super::glu_nurbs::{self as nurbs, Curve, Display, Draw, Knots, Sampling, Surface, Trim, View};
use super::glu_tess::{self as tess, Rule, Tessellated, V3};
use super::mutex_ext::MutexExt;
use super::opengl::{Context, OpenGl, Program};
use super::opengl_glu::{product, GLU_INVALID_ENUM, GLU_INVALID_VALUE, GLU_OUT_OF_MEMORY};
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::Loader;
use crate::gpu::gl::sizes::MAX_DATA;
use crate::gpu::gl::tables::o;
use crate::gpu::gl::wire::Message;
use crate::gpu::gl::Ty;

/// A call into the program: its procedure and arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Call { pub at: u32, pub args: Vec<u64> }

// ── The tessellator ─────────────────────────────────────────────────────────

/// `GLU_TESS_BEGIN` and those after it: what is called for what.
const FIRST_CALLBACK: u32 = 100_100;
const BEGIN: usize = 0;
const VERTEX: usize = 1;
const END: usize = 2;
const ERROR: usize = 3;
const EDGE_FLAG: usize = 4;
const COMBINE: usize = 5;
/// The same with the polygon's data come this much later.
const WITH_DATA: usize = 6;
/// `GLU_ERROR`, a quadric's and a NURBS object's only one.
pub(super) const GLU_ERROR: u32 = FIRST_CALLBACK + ERROR as u32;

const WINDING_RULE: u32 = 100_140;
const BOUNDARY_ONLY: u32 = 100_141;
const TOLERANCE: u32 = 100_142;
const WINDING_ODD: u32 = 100_130;
const RULES: [Rule; 5] = [Rule::Odd, Rule::NonZero, Rule::Positive, Rule::Negative, Rule::AbsGeqTwo];

const MISSING_BEGIN_POLYGON: u32 = 100_151;
const MISSING_BEGIN_CONTOUR: u32 = 100_152;
const MISSING_END_POLYGON: u32 = 100_153;
const MISSING_END_CONTOUR: u32 = 100_154;
const COORD_TOO_LARGE: u32 = 100_155;
const NEED_COMBINE: u32 = 100_156;
const MAX_COORD: f64 = 1.0e150;

const GL_LINE_LOOP: u64 = 2;
const GL_TRIANGLES: u64 = 4;

/// The most corners of a polygon.
const MAX_CORNERS: usize = 1 << 17;
/// About how many calls one chain makes.
const BATCH: usize = 1024;

/// How far a polygon is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Begun { #[default] Nothing, Polygon, Contour }

/// A `GLUtesselator`.
#[derive(Clone, Debug)]
pub(super) struct Tess {
    callbacks: [u32; 2 * WITH_DATA],
    rule: Rule,
    is_outline: bool,
    tolerance: f64,
    normal: V3,
    begun: Begun,
    /// The polygon's data, its corners and theirs, and its contours.
    data: u64,
    corners: Vec<V3>,
    datas: Vec<u64>,
    contours: Vec<Vec<usize>>,
    is_too_large: bool,
}

/// What the program is still to hear of a polygon.
pub(super) struct Job {
    of: Tess,
    out: Tessellated,
    /// How many of its triangles or outlines were told.
    told: usize,
    last_flag: Option<bool>,
    /// Memory for `GLU_TESS_COMBINE`'s arguments, and whether it was called
    /// last, whose answer is there.
    block: u32,
    is_asked: bool,
}

/// Where in that memory they are: a corner's place, whom it is made of, how
/// much of each, and where its data goes.
const DATA_AT: u32 = 24;
const PARTS_AT: u32 = DATA_AT + 32;
const ANSWER_AT: u32 = PARTS_AT + 16;
const BLOCK_BYTES: u32 = ANSWER_AT + 8;

impl Tess {
    fn new() -> Tess {
        Tess { callbacks: [0; 2 * WITH_DATA], rule: Rule::Odd, is_outline: false, tolerance: 0.0, normal: [0.0; 3], begun: Begun::Nothing,
               data: 0, corners: Vec::new(), datas: Vec::new(), contours: Vec::new(), is_too_large: false }
    }

    /// The call of callback `which` with `args`, and the polygon's data
    /// after them if it wants that; `None` without one.
    fn call(&self, which: usize, args: &[u64]) -> Option<Call> {
        match [self.callbacks[which + WITH_DATA], self.callbacks[which]] {
            [0, 0] => None,
            [0, at] => Some(Call { at, args: args.to_vec() }),
            [at, _] => Some(Call { at, args: [args, &[self.data]].concat() }),
        }
    }

    fn fail(&self, error: u32, calls: &mut Vec<Call>) { calls.extend(self.call(ERROR, &[u64::from(error)])); }

    /// Come to where `to` is right, by the calls that were left out: each is
    /// an error, and made for the program. `true`: a polygon ended so.
    fn come_to(&mut self, to: Begun, calls: &mut Vec<Call>) {
        while self.begun != to {
            match (self.begun, to) {
                (Begun::Nothing, _) => { self.fail(MISSING_BEGIN_POLYGON, calls); self.begin(0); }
                (Begun::Polygon, Begun::Contour) => { self.fail(MISSING_BEGIN_CONTOUR, calls); self.begin_contour(); }
                (Begun::Polygon, _) => { self.fail(MISSING_END_POLYGON, calls); self.begun = Begun::Nothing; }
                (Begun::Contour, _) => { self.fail(MISSING_END_CONTOUR, calls); self.begun = Begun::Polygon; }
            }
        }
    }

    fn begin(&mut self, data: u64) {
        (self.data, self.begun, self.is_too_large) = (data, Begun::Polygon, false);
        self.corners.clear();
        self.datas.clear();
        self.contours.clear();
    }

    fn begin_contour(&mut self) {
        self.begun = Begun::Contour;
        if self.contours.len() >= MAX_CORNERS { self.is_too_large = true; return; }
        self.contours.push(Vec::new());
    }

    fn vertex(&mut self, at: V3, data: u64, calls: &mut Vec<Call>) {
        if self.corners.len() >= MAX_CORNERS { self.is_too_large = true; return; }
        if at.iter().any(|v| v.is_nan() || v.abs() > MAX_COORD) { self.fail(COORD_TOO_LARGE, calls); }
        if let Some(c) = self.contours.last_mut() { c.push(self.corners.len()); }
        self.corners.push(at.map(|v| if v.is_nan() { 0.0 } else { v.clamp(-MAX_COORD, MAX_COORD) }));
        self.datas.push(data);
    }

    fn property(&mut self, which: u32, v: f64) -> Result<(), u32> {
        match which {
            WINDING_RULE => {
                let rule = RULES.iter().enumerate().find(|r| f64::from(WINDING_ODD + r.0 as u32) == v);
                self.rule = *rule.ok_or(GLU_INVALID_VALUE)?.1;
            }
            BOUNDARY_ONLY => self.is_outline = v != 0.0,
            TOLERANCE if (0.0..=1.0).contains(&v) => self.tolerance = v,
            TOLERANCE => return Err(GLU_INVALID_VALUE),
            _ => return Err(GLU_INVALID_ENUM),
        }
        Ok(())
    }

    fn property_of(&self, which: u32) -> Option<f64> {
        Some(match which {
            WINDING_RULE => f64::from(WINDING_ODD + RULES.iter().position(|&r| r == self.rule)? as u32),
            BOUNDARY_ONLY => f64::from(u8::from(self.is_outline)),
            TOLERANCE => self.tolerance,
            _ => return None,
        })
    }
}

impl Job {
    /// The next of the calls that tell the triangles or the outlines.
    fn tell(&mut self) -> Vec<Call> {
        let mut calls = Vec::new();
        let corner = |c: usize| self.of.datas.get(c).copied().unwrap_or(0);
        let total = self.out.triangles.len();
        if total > 0 && self.told == 0 { calls.extend(self.of.call(BEGIN, &[GL_TRIANGLES])); }
        while self.told < total && calls.len() < BATCH {
            for &(c, flag) in &self.out.triangles[self.told] {
                if self.last_flag != Some(flag) {
                    calls.extend(self.of.call(EDGE_FLAG, &[u64::from(flag)]));
                    self.last_flag = Some(flag);
                }
                calls.extend(self.of.call(VERTEX, &[corner(c)]));
            }
            self.told += 1;
            if self.told == total { calls.extend(self.of.call(END, &[])); }
        }
        while total == 0 && self.told < self.out.loops.len() && calls.len() < BATCH {
            calls.extend(self.of.call(BEGIN, &[GL_LINE_LOOP]));
            for &c in &self.out.loops[self.told] { calls.extend(self.of.call(VERTEX, &[corner(c)])); }
            calls.extend(self.of.call(END, &[]));
            self.told += 1;
        }
        calls
    }

    fn is_told(&self) -> bool { self.told >= self.out.triangles.len().max(self.out.loops.len()) }
}

// ── The calls ───────────────────────────────────────────────────────────────

/// The objects of GLU's that call into the program.
#[derive(Default)]
pub(super) struct Objects {
    last: u32,
    tess: std::collections::HashMap<u32, Tess>,
    nurbs: std::collections::HashMap<u32, Nurbs>,
    jobs: std::collections::HashMap<u32, Job>,
}

impl Objects {
    fn is_full(&self) -> bool { self.tess.len() + self.nurbs.len() >= MAX_OBJECTS }
}

/// The program's procedure at `at`.
pub(super) fn procedure(name: &str, at: u64) -> u32 {
    // (No code of a program's is past 4 GB.)
    u32::try_from(at).unwrap_or_else(|_| { log::warn!("[gl] {name}: no procedure at {at:#x}"); 0 })
}

impl Loader {
    /// `calls` into the program one after the other, and then what is next
    /// of `job` (0: nothing); `None` without a call.
    pub(super) fn glu_chain(&self, calls: Vec<Call>, job: u32) -> Option<CallChain> {
        if calls.is_empty() { return None; }
        let steps = calls.into_iter().map(|c| CallStep::hook_values(c.at, &c.args)).collect();
        let then = if job == 0 { ChainThen::Return(0) } else { ChainThen::GluJob { job } };
        Some(CallChain::new(super::interrupt::current_vcpu().unwrap_or(0), steps, false, then))
    }

    /// A call of the tessellator's: its value, and what the program hears.
    pub(super) fn glu_tess_call(&self, name: &str, a: &[u64], program: Program) -> (u64, Option<CallChain>) {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        let real = |i: usize| a.get(i).map_or(0.0, |&v| f64::from_bits(v));
        let mut calls = Vec::new();
        let ended = {
            let mut state = self.shared.opengl.lock_or_recover();
            let glu = &mut state.glu;
            if name == "gluNewTess" {
                if glu.is_full() { return (0, None); }
                glu.last = glu.last.wrapping_add(1).max(1);
                glu.tess.insert(glu.last, Tess::new());
                return (u64::from(glu.last), None);
            }
            if name == "gluDeleteTess" { glu.tess.remove(&word(0)); return (0, None); }
            let Some(t) = glu.tess.get_mut(&word(0)) else { return (0, None) };
            match name {
                "gluTessCallback" => match t.callbacks.get_mut(word(1).wrapping_sub(FIRST_CALLBACK) as usize) {
                    Some(c) => *c = procedure(name, a[2]),
                    None => t.fail(GLU_INVALID_ENUM, &mut calls),
                },
                "gluTessProperty" => if let Err(e) = t.property(word(1), real(2)) { t.fail(e, &mut calls); },
                "gluGetTessProperty" => match t.property_of(word(1)) {
                    Some(v) => program.write(a[2], &v.to_le_bytes()),
                    None => t.fail(GLU_INVALID_ENUM, &mut calls),
                },
                "gluTessNormal" => t.normal = [real(1), real(2), real(3)],
                "gluTessBeginPolygon" => { t.come_to(Begun::Nothing, &mut calls); t.begin(a[1]); }
                "gluTessBeginContour" => { t.come_to(Begun::Polygon, &mut calls); t.begin_contour(); }
                "gluTessVertex" => {
                    t.come_to(Begun::Contour, &mut calls);
                    match program.read(a[1], 24) {
                        Some(b) => t.vertex(std::array::from_fn(|i| b[8 * i..].first_chunk().map_or(0.0, |b| f64::from_le_bytes(*b))), a[2], &mut calls),
                        None => t.fail(GLU_INVALID_VALUE, &mut calls),
                    }
                }
                "gluTessEndContour" => { t.come_to(Begun::Contour, &mut calls); t.begun = Begun::Polygon; }
                // Version 1.1's, with a contour begun by the polygon.
                "gluBeginPolygon" => { t.come_to(Begun::Nothing, &mut calls); t.begin(0); t.begin_contour(); }
                "gluNextContour" => { t.come_to(Begun::Contour, &mut calls); t.begin_contour(); }
                "gluEndPolygon" => { t.come_to(Begun::Contour, &mut calls); t.begun = Begun::Polygon; }
                "gluTessEndPolygon" => t.come_to(Begun::Polygon, &mut calls),
                _ => log::debug!("[STUB] {name}"),
            }
            if !matches!(name, "gluTessEndPolygon" | "gluEndPolygon") { return (0, self.glu_chain(calls, 0)); }
            t.begun = Begun::Nothing;
            let ended = t.clone();
            (t.corners, t.datas, t.contours) = Default::default();
            ended
        };
        // (Which may take a while: without the lock.)
        (0, self.glu_begin_job(ended, calls))
    }

    /// Tessellate `t`, whose program first hears `calls`.
    fn glu_begin_job(&self, t: Tess, mut calls: Vec<Call>) -> Option<CallChain> {
        let is_deep = self.shared.opengl.lock_or_recover().glu.jobs.len() >= MAX_JOBS;
        let out = if t.is_too_large || is_deep { Err(tess::TooMuch) } else { tess::tessellate(&t.corners, &t.contours, t.normal, t.rule, t.tolerance, t.is_outline) };
        let Ok(out) = out else {
            t.fail(GLU_OUT_OF_MEMORY, &mut calls);
            return self.glu_chain(calls, 0);
        };
        let has_block = t.call(COMBINE, &[]).is_some() && !out.made.is_empty();
        let block = if has_block { self.alloc_zeroed(BLOCK_BYTES) } else { Some(0) };
        let Some(block) = block else {
            t.fail(GLU_OUT_OF_MEMORY, &mut calls);
            return self.glu_chain(calls, 0);
        };
        let job = {
            let mut state = self.shared.opengl.lock_or_recover();
            let glu = &mut state.glu;
            glu.last = glu.last.wrapping_add(1).max(1);
            glu.jobs.insert(glu.last, Job { of: t, out, told: 0, last_flag: None, block, is_asked: false });
            glu.last
        };
        if !calls.is_empty() { return self.glu_chain(calls, job); }
        self.glu_go_on(job)
    }

    /// The next calls of `job`; `None`: it is done.
    fn glu_go_on(&self, job: u32) -> Option<CallChain> {
        let mut state = self.shared.opengl.lock_or_recover();
        let j = state.glu.jobs.get_mut(&job)?;
        let given = j.of.corners.len();
        while let Some(m) = j.out.made.get(j.of.datas.len() - given) {
            let data = m.of.map(|c| c.map_or(0, |c| j.of.datas[c]));
            // Where its data goes is one of the arguments, whatever they are.
            let args = [0, DATA_AT, PARTS_AT, ANSWER_AT].map(|at| u64::from(j.block + at));
            if let Some(c) = j.of.call(COMBINE, &args) {
                let width = if self.is_we() { 8 } else { 4 };
                let mut bytes: Vec<u8> = m.at.iter().flat_map(|v| v.to_le_bytes()).collect();
                for d in data { bytes.extend(&d.to_le_bytes()[..width]); }
                bytes.resize(PARTS_AT as usize, 0);
                for p in m.parts { bytes.extend(p.to_le_bytes()); }
                bytes.resize(BLOCK_BYTES as usize, 0);
                let program = Program { loader: self, is_wide: false };
                program.write(u64::from(j.block), &bytes);
                j.is_asked = true;
                return self.glu_chain(vec![c], job);
            }
            if m.is_needed { return self.glu_give_up(&mut state, job); }
            j.of.datas.push(data[0]);
        }
        loop {
            let calls = j.tell();
            if !calls.is_empty() { return self.glu_chain(calls, job); }
            if j.is_told() { break; }
        }
        self.glu_drop(&mut state, job);
        None
    }

    /// `job` cannot go on: a corner has no data.
    fn glu_give_up(&self, state: &mut OpenGl, job: u32) -> Option<CallChain> {
        let mut calls = Vec::new();
        if let Some(j) = state.glu.jobs.get(&job) { j.of.fail(NEED_COMBINE, &mut calls); }
        self.glu_drop(state, job);
        self.glu_chain(calls, 0)
    }

    fn glu_drop(&self, state: &mut OpenGl, job: u32) {
        if let Some(j) = state.glu.jobs.remove(&job) && j.block != 0 { self.shared.mem_mgr.lock_or_recover().free(j.block); }
    }

    /// The program left a call of `job`'s by an exception: it hears no more.
    pub(crate) fn glu_job_left(&self, job: u32) { self.glu_drop(&mut self.shared.opengl.lock_or_recover(), job); }

    /// The calls made last for `job` are done.
    pub(crate) fn glu_job_done(&self, job: u32) -> ChainEnd {
        let mut state = self.shared.opengl.lock_or_recover();
        let mut next = None;
        let mut is_over = false;
        if let Some(j) = state.glu.jobs.get_mut(&job) {
            let at = j.of.datas.len() - j.of.corners.len();
            if std::mem::take(&mut j.is_asked) && let Some(m) = j.out.made.get(at) {
                let n = if self.is_we() { 8 } else { 4 };
                let program = Program { loader: self, is_wide: false };
                let mut word = [0; 8];
                if let Some(b) = program.read(u64::from(j.block + ANSWER_AT), n) { word[..n].copy_from_slice(&b); }
                match u64::from_le_bytes(word) {
                    0 if m.is_needed => is_over = true,
                    0 => j.of.datas.push(m.of[0].map_or(0, |c| j.of.datas[c])),
                    data => j.of.datas.push(data),
                }
            }
        }
        if is_over { next = self.glu_give_up(&mut state, job); } else {
            drop(state);
            next = next.or_else(|| self.glu_go_on(job));
        }
        next.map_or(ChainEnd::Return(0), |c| ChainEnd::Next(Box::new(c)))
    }
}

// ── NURBS ───────────────────────────────────────────────────────────────────

const AUTO_LOAD_MATRIX: u32 = 100_200;
const CULLING: u32 = 100_201;
const PARAMETRIC_TOLERANCE: u32 = 100_202;
const SAMPLING_TOLERANCE: u32 = 100_203;
const DISPLAY_MODE: u32 = 100_204;
const SAMPLING_METHOD: u32 = 100_205;
const U_STEP: u32 = 100_206;
const V_STEP: u32 = 100_207;
const TRIM_2: u32 = 100_210;
const TRIM_3: u32 = 100_211;
const PATH_LENGTH: u32 = 100_215;
const PARAMETRIC_ERROR: u32 = 100_216;
const DOMAIN_DISTANCE: u32 = 100_217;
const FILL: u32 = 100_012;
const OUTLINE_POLYGON: u32 = 100_240;
const OUTLINE_PATCH: u32 = 100_241;

const MODELVIEW_MATRIX: u32 = 0x0BA6;
const PROJECTION_MATRIX: u32 = 0x0BA7;
const VIEWPORT: u32 = 0x0BA2;
const MAX_EVAL_ORDER: u32 = 0x0D30;
const EVAL_BIT: u64 = 0x0001_0000;
/// The most maps of one curve or surface: one of each type there is.
const MAX_MAPS: usize = 9;
/// The most tessellators and NURBS renderers a program has, and the most
/// polygons being told, one from a callback of another's.
const MAX_OBJECTS: usize = 256;
const MAX_JOBS: usize = 64;

/// A `GLUnurbs`.
pub(super) struct Nurbs {
    on_error: u32,
    method: u32,
    path: f64,
    off: f64,
    steps: [f64; 2],
    display: u32,
    is_culled: bool,
    /// The matrices and the viewport told, unless OpenGL's are taken.
    view: Option<View>,
    /// The curve or surface begun, its trimming curves, and the one of them
    /// begun.
    curve: Option<Vec<Curve>>,
    surface: Option<Vec<Surface>>,
    trims: Vec<Trim>,
    trim: Option<Trim>,
    /// One with an error is not drawn.
    is_wrong: bool,
}

impl Nurbs {
    fn new() -> Nurbs {
        Nurbs { on_error: 0, method: PATH_LENGTH, path: 50.0, off: 0.5, steps: [100.0; 2], display: FILL, is_culled: false, view: None,
                curve: None, surface: None, trims: Vec::new(), trim: None, is_wrong: false }
    }

    fn sampling(&self) -> Sampling {
        match self.method {
            PARAMETRIC_ERROR => Sampling::Error(self.off),
            DOMAIN_DISTANCE => Sampling::Domain(self.steps[0], self.steps[1]),
            _ => Sampling::Path(self.path),
        }
    }

    fn property(&mut self, which: u32, v: f64) -> Result<(), u32> {
        let name = v as u32;
        match which {
            AUTO_LOAD_MATRIX if v != 0.0 => self.view = None,
            AUTO_LOAD_MATRIX => { self.view.get_or_insert(View { whole: IDENTITY, size: [1.0; 2] }); }
            CULLING => self.is_culled = v != 0.0,
            SAMPLING_TOLERANCE if v > 0.0 => self.path = v,
            PARAMETRIC_TOLERANCE if v > 0.0 => self.off = v,
            U_STEP if v > 0.0 => self.steps[0] = v,
            V_STEP if v > 0.0 => self.steps[1] = v,
            SAMPLING_METHOD if (PATH_LENGTH..=DOMAIN_DISTANCE).contains(&name) => self.method = name,
            DISPLAY_MODE if matches!(name, FILL | OUTLINE_POLYGON | OUTLINE_PATCH) => self.display = name,
            _ => return Err(nurbs::BAD_PROPERTY),
        }
        Ok(())
    }

    fn property_of(&self, which: u32) -> Option<f64> {
        Some(match which {
            AUTO_LOAD_MATRIX => f64::from(u8::from(self.view.is_none())),
            CULLING => f64::from(u8::from(self.is_culled)),
            SAMPLING_TOLERANCE => self.path,
            PARAMETRIC_TOLERANCE => self.off,
            U_STEP => self.steps[0],
            V_STEP => self.steps[1],
            SAMPLING_METHOD => f64::from(self.method),
            DISPLAY_MODE => f64::from(self.display),
            _ => return None,
        })
    }

    fn add_trim(&mut self, points: Trim) -> Result<(), u32> {
        let trim = self.trim.as_mut().ok_or(nurbs::NO_TRIM_BEGUN)?;
        if trim.len() + points.len() + self.trims.iter().map(Vec::len).sum::<usize>() > nurbs::MAX_TRIM_POINTS { return Err(nurbs::BAD_TRIM); }
        trim.extend(points);
        Ok(())
    }

    /// What is drawn of the curve or surface that ends.
    fn ended(&mut self, view: Option<View>, most: usize) -> Result<Vec<Draw>, u32> {
        let (curve, surface, trims) = (self.curve.take(), self.surface.take(), std::mem::take(&mut self.trims));
        if self.trim.take().is_some() { return Err(nurbs::TRIM_NOT_ENDED); }
        if std::mem::take(&mut self.is_wrong) { return Ok(Vec::new()); }
        let view = self.view.or(view).unwrap_or(View { whole: IDENTITY, size: [1.0; 2] });
        let display = match self.display { OUTLINE_POLYGON => Display::Polygons, OUTLINE_PATCH => Display::Patches, _ => Display::Fill };
        if let Some(maps) = curve {
            if maps.iter().any(|m| m.knots.order() > most) { return Err(nurbs::UNSUPPORTED_ORDER); }
            return nurbs::curve(&maps, self.sampling(), &view, self.is_culled);
        }
        let maps = surface.unwrap_or_default();
        if maps.iter().any(|m| m.u.order().max(m.v.order()) > most) { return Err(nurbs::UNSUPPORTED_ORDER); }
        nurbs::surface(&maps, &trims, self.sampling(), &view, display, self.is_culled)
    }
}

const IDENTITY: [f64; 16] = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

fn floats(program: Program, at: u64, n: usize) -> Option<Vec<f32>> {
    Some(program.read(at, n.checked_mul(4)?)?.as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect())
}

fn knots(program: Program, order: i32, n: i32, at: u64) -> Result<Knots, u32> {
    let n = usize::try_from(n).ok().filter(|&n| n > 0).ok_or(nurbs::TOO_FEW_KNOTS)?;
    if n > nurbs::MAX_POINTS { return Err(nurbs::NO_MEMORY); }
    Knots::new(order, &floats(program, at, n).ok_or(nurbs::NO_MEMORY)?)
}

/// Points of `size` values at `at`: for each number of them how many and how
/// many values from one to the next, the first ones farthest apart.
fn points(program: Program, at: u64, counts: &[(usize, i32)], size: usize) -> Option<Vec<Vec<f64>>> {
    let mut places = vec![0usize];
    for &(n, stride) in counts {
        let stride = usize::try_from(stride).ok()?;
        if places.len().checked_mul(n)? > nurbs::MAX_POINTS { return None; }
        places = places.iter().flat_map(|p| (0..n).map(move |i| i.checked_mul(stride)?.checked_add(*p))).collect::<Option<_>>()?;
    }
    let last = places.iter().max()?.checked_add(size).filter(|n| n.checked_mul(4).is_some_and(|b| b <= MAX_DATA))?;
    let all = floats(program, at, last)?;
    let one = |p: usize| all[p..p + size].iter().map(|&v| f64::from(v)).collect::<Vec<_>>();
    let all: Vec<Vec<f64>> = places.into_iter().map(one).collect();
    all.iter().flatten().all(|v| v.is_finite()).then_some(all)
}

impl Context {
    fn draw_nurbs(&self, all: &[Draw]) {
        if all.is_empty() { return; }
        let float = |v: f64| u64::from((v as f32).to_bits());
        self.values(o::glPushAttrib, &[EVAL_BIT]);
        let mut on = Vec::new();
        for d in all {
            let (ty, m) = match d {
                Draw::Map1 { ty, u, order, points } => {
                    let mut m = Message::of_words(o::glMap1f, &[*ty]);
                    for v in u { m.value(Ty::F32, float(*v)); }
                    for v in [points.len() / order, *order] { m.word(v as u32); }
                    m.data(Some(bytemuck::cast_slice(points)));
                    (*ty, m)
                }
                Draw::Map2 { ty, u, v, orders, points } => {
                    let mut m = Message::of_words(o::glMap2f, &[*ty]);
                    let size = points.len() / (orders[0] * orders[1]);
                    for (range, stride, order) in [(u, size * orders[1], orders[0]), (v, size, orders[1])] {
                        for v in range { m.value(Ty::F32, float(*v)); }
                        for v in [stride, order] { m.word(v as u32); }
                    }
                    m.data(Some(bytemuck::cast_slice(points)));
                    (*ty, m)
                }
                Draw::Begin(mode) => { self.values(o::glBegin, &[u64::from(*mode)]); continue; }
                Draw::Eval1(u) => { self.values(o::glEvalCoord1f, &[float(*u)]); continue; }
                Draw::Eval2(u, v) => { self.values(o::glEvalCoord2f, &[float(*u), float(*v)]); continue; }
                Draw::End => { self.values(o::glEnd, &[]); continue; }
            };
            self.queue(m);
            if !on.contains(&ty) { self.values(o::glEnable, &[u64::from(ty)]); on.push(ty); }
        }
        self.values(o::glPopAttrib, &[]);
    }

    /// OpenGL's matrices and viewport of now.
    fn view(&self) -> Option<View> {
        let of = |ordinal, name| self.outputs(&self.ask(Message::of_words(ordinal, &[name]))?);
        let matrix = |name| -> Option<[f64; 16]> {
            let all: Vec<f64> = of(o::glGetDoublev, name)?.as_chunks().0.iter().take(16).map(|b| f64::from_le_bytes(*b)).collect();
            all.try_into().ok()
        };
        let area: Vec<i32> = of(o::glGetIntegerv, VIEWPORT)?.as_chunks().0.iter().map(|b| i32::from_le_bytes(*b)).collect();
        Some(View { whole: product(&matrix(PROJECTION_MATRIX)?, &matrix(MODELVIEW_MATRIX)?), size: [f64::from(*area.get(2)?), f64::from(*area.get(3)?)] })
    }
}

impl Loader {
    pub(super) fn glu_nurbs_call(&self, name: &str, a: &[u64], program: Program) -> (u64, Option<CallChain>) {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        let mut state = self.shared.opengl.lock_or_recover();
        let state = &mut *state;
        if name == "gluNewNurbsRenderer" {
            if state.glu.is_full() { return (0, None); }
            state.glu.last = state.glu.last.wrapping_add(1).max(1);
            state.glu.nurbs.insert(state.glu.last, Nurbs::new());
            return (u64::from(state.glu.last), None);
        }
        if name == "gluDeleteNurbsRenderer" { state.glu.nurbs.remove(&word(0)); return (0, None); }
        let context = state.current.and_then(|c| state.contexts.get(&c.0));
        let Some(n) = state.glu.nurbs.get_mut(&word(0)) else { return (0, None) };
        let done = n.call(name, a, program, context);
        let mut calls = Vec::new();
        if let Err(e) = done {
            log::debug!("[gl] {name}: {}", nurbs::error_text(e).unwrap_or("an error"));
            n.is_wrong = n.curve.is_some() || n.surface.is_some();
            if n.on_error != 0 { calls.push(Call { at: n.on_error, args: vec![u64::from(e)] }); }
        }
        (0, self.glu_chain(calls, 0))
    }
}

impl Nurbs {
    fn call(&mut self, name: &str, a: &[u64], program: Program, context: Option<&Context>) -> Result<(), u32> {
        let word = |i: usize| a.get(i).map_or(0, |&v| v as u32);
        match name {
            "gluNurbsCallback" if word(1) == GLU_ERROR => self.on_error = procedure(name, a[2]),
            "gluNurbsCallback" => return Err(GLU_INVALID_ENUM),
            "gluNurbsProperty" => self.property(word(1), f64::from(f32::from_bits(word(2))))?,
            "gluGetNurbsProperty" => {
                let v = self.property_of(word(1)).ok_or(nurbs::BAD_PROPERTY)?;
                program.write(a[2], &(v as f32).to_le_bytes());
            }
            // (Taken only while `GLU_AUTO_LOAD_MATRIX` is off.)
            "gluLoadSamplingMatrices" => if self.view.is_some() {
                let matrix = |i: usize| -> Option<[f64; 16]> { floats(program, a[i], 16)?.iter().map(|&v| f64::from(v)).collect::<Vec<_>>().try_into().ok() };
                let area = super::opengl_glu::viewport(program, a[3]);
                let (Some(model), Some(projection), Some(area)) = (matrix(1), matrix(2), area) else { return Err(nurbs::NO_MEMORY) };
                self.view = Some(View { whole: product(&projection, &model), size: [f64::from(area[2]), f64::from(area[3])] });
            },
            "gluBeginCurve" => {
                if self.curve.is_some() || self.surface.is_some() { return Err(nurbs::IN_CURVE); }
                (self.curve, self.is_wrong) = (Some(Vec::new()), false);
            }
            "gluBeginSurface" => {
                if self.curve.is_some() || self.surface.is_some() { return Err(nurbs::IN_CURVE); }
                (self.surface, self.is_wrong) = (Some(Vec::new()), false);
                self.trims.clear();
            }
            "gluEndCurve" if self.curve.is_none() => return Err(nurbs::NO_CURVE_BEGUN),
            "gluEndSurface" if self.surface.is_none() => return Err(nurbs::NO_SURFACE_BEGUN),
            "gluEndCurve" | "gluEndSurface" => self.end(context)?,
            "gluBeginTrim" if self.surface.is_none() => return Err(nurbs::TRIM_OUTSIDE),
            "gluBeginTrim" if self.trim.is_some() => return Err(nurbs::TRIM_NOT_ENDED),
            "gluBeginTrim" => self.trim = Some(Vec::new()),
            "gluEndTrim" => {
                let trim = self.trim.take().ok_or(nurbs::NO_TRIM_BEGUN)?;
                if trim.is_empty() { return Err(nurbs::BAD_TRIM); }
                self.trims.push(trim);
            }
            "gluPwlCurve" => {
                let size = match word(4) { TRIM_2 => 2, TRIM_3 => 3, _ => return Err(nurbs::NOT_A_TRIM) };
                if self.trim.is_none() { return Err(nurbs::PWL_IS_NO_CURVE); }
                let n = usize::try_from(word(1) as i32).ok().filter(|&n| n > 0).ok_or(nurbs::BAD_TRIM)?;
                let points = points(program, a[2], &[(n, word(3) as i32)], size).ok_or(nurbs::NO_MEMORY)?;
                self.add_trim(points.iter().map(|p| nurbs::flat(p)).collect::<Option<_>>().ok_or(nurbs::BAD_TRIM)?)?;
            }
            "gluNurbsCurve" => {
                let ty = word(6);
                let knots = knots(program, word(5) as i32, word(1) as i32, a[2])?;
                let size = match (ty, self.trim.is_some()) {
                    (TRIM_2, true) => 2,
                    (TRIM_3, true) => 3,
                    (_, true) => return Err(nurbs::NOT_A_TRIM),
                    _ => nurbs::values(ty, false).ok_or(nurbs::BAD_TYPE)?,
                };
                let points = points(program, a[4], &[(knots.points(), word(3) as i32)], size).ok_or(nurbs::NO_MEMORY)?;
                if self.trim.is_some() { return self.add_trim(nurbs::trim_points(&knots, &points)?); }
                // One outside of a curve is a curve.
                let is_alone = self.curve.is_none();
                if is_alone && self.surface.is_some() { return Err(nurbs::TRIM_OUTSIDE); }
                let all = self.curve.get_or_insert_default();
                all.retain(|m| m.ty != ty);
                if all.iter().map(|m| m.points.len()).sum::<usize>() + points.len() > nurbs::MAX_POINTS { return Err(nurbs::NO_MEMORY); }
                if all.len() < MAX_MAPS { all.push(Curve { ty, knots, points }); }
                if is_alone { self.end(context)?; }
            }
            "gluNurbsSurface" => {
                let ty = word(10);
                let (u, v) = (knots(program, word(8) as i32, word(1) as i32, a[2])?, knots(program, word(9) as i32, word(3) as i32, a[4])?);
                let size = nurbs::values(ty, true).ok_or(nurbs::BAD_TYPE)?;
                let points = points(program, a[7], &[(u.points(), word(5) as i32), (v.points(), word(6) as i32)], size).ok_or(nurbs::NO_MEMORY)?;
                let is_alone = self.surface.is_none();
                if is_alone && self.curve.is_some() { return Err(nurbs::IN_CURVE); }
                let all = self.surface.get_or_insert_default();
                all.retain(|m| m.ty != ty);
                if all.iter().map(|m| m.points.len()).sum::<usize>() + points.len() > nurbs::MAX_POINTS { return Err(nurbs::NO_MEMORY); }
                if all.len() < MAX_MAPS { all.push(Surface { ty, u, v, points }); }
                if is_alone { self.end(context)?; }
            }
            _ => log::debug!("[STUB] {name}"),
        }
        Ok(())
    }

    fn end(&mut self, context: Option<&Context>) -> Result<(), u32> {
        let Some(c) = context else {
            (self.curve, self.surface, self.trim) = (None, None, None);
            return Ok(());
        };
        let view = if self.view.is_none() { c.view() } else { None };
        let most = c.integer(MAX_EVAL_ORDER).map_or(8, |v| v.max(0) as usize);
        c.draw_nurbs(&self.ended(view, most)?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(calls: &[Call]) -> Vec<(u32, Vec<u64>)> { calls.iter().map(|c| (c.at, c.args.clone())).collect() }

    #[test]
    fn calls_left_out_are_made_and_told() {
        let mut t = Tess::new();
        t.callbacks[ERROR] = 9;
        let mut calls = Vec::new();
        t.come_to(Begun::Contour, &mut calls);
        t.vertex([1.0, 2.0, 1e200], 5, &mut calls);
        t.come_to(Begun::Nothing, &mut calls);
        let errors = [MISSING_BEGIN_POLYGON, MISSING_BEGIN_CONTOUR, COORD_TOO_LARGE, MISSING_END_CONTOUR, MISSING_END_POLYGON];
        assert_eq!(heard(&calls), errors.map(|e| (9, vec![u64::from(e)])));
        assert_eq!((t.corners[0][2], t.contours.len(), t.begun), (MAX_COORD, 1, Begun::Nothing));
        // The one with the polygon's data is called in its place.
        t.callbacks[ERROR + WITH_DATA] = 10;
        t.begin(0x1_2345_6789);
        assert_eq!(t.call(ERROR, &[1]), Some(Call { at: 10, args: vec![1, 0x1_2345_6789] }));
        assert_eq!(t.call(VERTEX, &[1]), None);
    }

    /// Contours without corners are counted too, and so are objects.
    #[test]
    fn what_a_program_makes_has_an_end() {
        let mut t = Tess::new();
        t.begin(0);
        for _ in 0..=MAX_CORNERS { t.begin_contour(); }
        assert!(t.is_too_large && t.contours.len() == MAX_CORNERS);
        let l = Loader::new_mock();
        let program = || Program { loader: &l, is_wide: false };
        let new = |i: usize| if i.is_multiple_of(2) { l.glu_tess_call("gluNewTess", &[], program()).0 } else { l.glu_nurbs_call("gluNewNurbsRenderer", &[], program()).0 };
        let all: Vec<u64> = (0..=MAX_OBJECTS).map(new).collect();
        assert!(all[..MAX_OBJECTS].iter().all(|&o| o != 0) && all[MAX_OBJECTS] == 0);
        l.glu_tess_call("gluDeleteTess", &all[..1], program());
        assert!(new(1) != 0);
    }

    #[test]
    fn properties_are_kept_and_checked() {
        let mut t = Tess::new();
        assert_eq!([t.property(WINDING_RULE, 100_134.0), t.property(BOUNDARY_ONLY, 1.0), t.property(TOLERANCE, 0.25)], [Ok(()); 3]);
        assert_eq!([t.property(WINDING_RULE, 100_135.0), t.property(TOLERANCE, 2.0), t.property(1, 1.0)], [Err(GLU_INVALID_VALUE), Err(GLU_INVALID_VALUE), Err(GLU_INVALID_ENUM)]);
        assert_eq!([WINDING_RULE, BOUNDARY_ONLY, TOLERANCE, 1].map(|p| t.property_of(p)), [Some(100_134.0), Some(1.0), Some(0.25), None]);
        let mut n = Nurbs::new();
        let defaults = [(AUTO_LOAD_MATRIX, 1.0), (CULLING, 0.0), (SAMPLING_TOLERANCE, 50.0), (PARAMETRIC_TOLERANCE, 0.5), (DISPLAY_MODE, 100_012.0),
                        (SAMPLING_METHOD, 100_215.0), (U_STEP, 100.0), (V_STEP, 100.0)];
        for (p, v) in defaults { assert_eq!(n.property_of(p), Some(v)); }
        assert_eq!([n.property(SAMPLING_METHOD, 100_217.0), n.property(U_STEP, 7.0), n.property(U_STEP, 0.0)], [Ok(()), Ok(()), Err(nurbs::BAD_PROPERTY)]);
        assert_eq!(n.sampling(), Sampling::Domain(7.0, 100.0));
    }

    /// Every call of a job is made once, in batches; edges are told of only
    /// when the last was another kind.
    #[test]
    fn a_job_tells_all_its_triangles() {
        let mut of = Tess::new();
        (of.callbacks[BEGIN], of.callbacks[VERTEX], of.callbacks[END], of.callbacks[EDGE_FLAG]) = (1, 2, 3, 4);
        of.datas = vec![70, 71, 72];
        let triangles = vec![[(0, true), (1, true), (2, false)]; BATCH];
        let mut job = Job { of, out: Tessellated { triangles, ..Tessellated::default() }, told: 0, last_flag: None, block: 0, is_asked: false };
        let mut all = Vec::new();
        while !job.is_told() {
            let some = job.tell();
            assert!(!some.is_empty() && some.len() < BATCH + 8);
            all.extend(some);
        }
        assert_eq!(heard(&all[..7]), [(1, vec![4]), (4, vec![1]), (2, vec![70]), (2, vec![71]), (4, vec![0]), (2, vec![72]), (4, vec![1])]);
        assert_eq!((all.iter().filter(|c| c.at == 2).count(), all.last().unwrap().at, all.iter().filter(|c| c.at == 3).count()), (3 * BATCH, 3, 1));
        assert!(job.tell().is_empty());
    }
}
