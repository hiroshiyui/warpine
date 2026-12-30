// SPDX-License-Identifier: GPL-3.0-or-later

//! The attributes of the primitives (PMGPI, ADR-0250): one table a
//! presentation space, which every `GpiSet*` / `GpiQuery*` attribute call,
//! the attribute bundles and their defaults work on.
//!
//! - Each kind of primitive ([`Prim`]) has its own colour, background
//!   colour, mix and background mix. `GpiSetColor`, `GpiSetBackColor`,
//!   `GpiSetMix` and `GpiSetBackMix` set those of all five; `GpiSetAttrs`
//!   and `GpiSetDefAttrs` those of one. The single queries tell the
//!   character's (the *GPI Reference*).
//! - An attribute is at its default until it is set, and again when a call
//!   sets the value that stands for it (`CLR_DEFAULT`, `LINETYPE_DEFAULT`,
//!   an angle of (0, 0) …). A query then tells that value, and
//!   `GpiSetDefAttrs` changes what is drawn at once.
//! - A bundle takes no such value: the defaults mask is the way
//!   (`PMERR_INV_*_ATTR`: "the default value was explicitly specified with
//!   GpiSetAttrs instead of using the defaults mask").

use std::collections::BTreeMap;

use super::constants::*;
use super::pm_drawctl::Old;
use super::pm_element::{Element, Push};
use super::mutex_ext::MutexExt;
use super::pm_shapes::ArcParams;
use super::pm_text::{
    char_box_width_milli, TextAttrs, CHDIRN_BOTTOMTOP, CHDIRN_DEFAULT, CHDIRN_ERROR, CHDIRN_LEFTRIGHT, CM_DEFAULT, CM_ERROR, CM_MODE1, CM_MODE3,
    PMERR_INV_CHAR_ALIGN_ATTR, PMERR_INV_CHAR_ANGLE_ATTR, PMERR_INV_CHAR_DIRECTION_ATTR, PMERR_INV_CHAR_MODE_ATTR,
    PMERR_INV_CHAR_SHEAR_ATTR, TA_NORMAL_HORIZ, TA_NORMAL_VERT, TA_STANDARD_HORIZ, TA_STANDARD_VERT,
};
use super::pm_types::PresentationSpace;
use super::Loader;
use crate::gui::surface::Mix;

/// The kinds of primitives, each with its own colours and mixes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Prim { Line, Char, Marker, Area, Image }

impl Prim {
    pub const ALL: [Prim; 5] = [Prim::Line, Prim::Char, Prim::Marker, Prim::Area, Prim::Image];

    /// The one `PRIM_*` names.
    fn of(prim: u32) -> Option<Prim> {
        Some(match prim {
            PRIM_LINE => Prim::Line,
            PRIM_CHAR => Prim::Char,
            PRIM_MARKER => Prim::Marker,
            PRIM_AREA => Prim::Area,
            PRIM_IMAGE => Prim::Image,
            _ => return None,
        })
    }
}

/// One attribute of a presentation space.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Attr {
    Color(Prim),
    BackColor(Prim),
    Mix(Prim),
    BackMix(Prim),
    LineWidth,
    GeomWidth,
    LineType,
    LineEnd,
    LineJoin,
    CharSet,
    /// FIXED (16.16) width and height, as `GpiSetCharBox` takes them.
    CharBox,
    CharMode,
    CharAngle,
    CharShear,
    CharDirection,
    /// `TA_*`, the horizontal one or'ed with the vertical one.
    CharAlign,
    CharExtra,
    CharBreakExtra,
    MarkerSet,
    MarkerSymbol,
    /// FIXED, as the character box.
    MarkerBox,
    PatternSet,
    Pattern,
    RefPoint,
    /// No bundle holds it: `GpiSetArcParams`, `GpiSetDefArcParams`.
    ArcParams,
}

/// The value of an attribute.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Value {
    One(u32),
    Two(i32, i32),
    Arc(ArcParams),
}

impl Value {
    fn one(self) -> u32 {
        match self { Value::One(v) => v, _ => 0 }
    }

    fn two(self) -> (i32, i32) {
        match self { Value::Two(x, y) => (x, y), _ => (0, 0) }
    }
}

/// A change of one attribute: `None` puts it at its default.
pub type Change = (Attr, Option<Value>);

/// The attributes of a presentation space: those set, and the defaults
/// `GpiSetDefAttrs` and `GpiSetDefArcParams` set. What is in neither is at
/// its initial default.
#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Attrs {
    set: BTreeMap<Attr, Value>,
    defaults: BTreeMap<Attr, Value>,
}

impl Attrs {
    /// The value set, `None` when it is at its default.
    pub fn set_value(&self, attr: Attr) -> Option<Value> {
        self.set.get(&attr).copied()
    }

    /// The default in force.
    pub fn default_value(&self, attr: Attr) -> Value {
        self.defaults.get(&attr).copied().unwrap_or_else(|| initial(attr))
    }

    /// What is drawn with.
    pub fn value(&self, attr: Attr) -> Value {
        self.set_value(attr).unwrap_or_else(|| self.default_value(attr))
    }

    pub fn change(&mut self, (attr, value): Change) {
        match value {
            Some(v) => { self.set.insert(attr, v); }
            None => { self.set.remove(&attr); }
        }
    }

    pub fn set_default(&mut self, attr: Attr, value: Value) {
        self.defaults.insert(attr, value);
    }

    /// Every attribute at its default, which stays as it is.
    pub fn reset(&mut self) {
        self.set.clear();
    }

    /// What a query of the single attribute tells: at the default, the
    /// value that stands for it, where the reference has one.
    fn told(&self, attr: Attr) -> Value {
        self.set_value(attr).unwrap_or_else(|| match attr {
            // GpiQueryCharShear: "(0,1) is returned".
            Attr::CharShear => Value::Two(0, 1),
            // GpiQueryLineWidthGeom: "zero is returned".
            Attr::GeomWidth => Value::One(0),
            // GpiQueryPatternRefPoint: "(0,0) is returned".
            Attr::RefPoint => Value::Two(0, 0),
            _ => stands_for_default(attr).unwrap_or_else(|| self.default_value(attr)),
        })
    }
}

/// The default a new presentation space has.
fn initial(attr: Attr) -> Value {
    match attr {
        Attr::Color(_) => Value::One(CLR_DEFAULT as u32),
        Attr::BackColor(_) => Value::One(CLR_BACKGROUND),
        Attr::Mix(_) => Value::One(FM_OVERPAINT),
        Attr::BackMix(_) => Value::One(BM_LEAVEALONE),
        Attr::LineWidth => Value::One(LINEWIDTH_NORMAL),
        Attr::GeomWidth => Value::One(1),
        Attr::LineType => Value::One(LINETYPE_SOLID),
        Attr::LineEnd => Value::One(LINEEND_FLAT),
        Attr::LineJoin => Value::One(LINEJOIN_BEVEL),
        Attr::CharMode => Value::One(CM_MODE1),
        Attr::CharAngle => Value::Two(1, 0),
        Attr::CharShear => Value::Two(0, 1),
        Attr::CharDirection => Value::One(CHDIRN_LEFTRIGHT),
        Attr::CharAlign => Value::One(TA_NORMAL_HORIZ | TA_NORMAL_VERT),
        Attr::MarkerSymbol => Value::One(MARKSYM_CROSS),
        Attr::Pattern => Value::One(PATSYM_SOLID),
        Attr::CharSet | Attr::MarkerSet | Attr::PatternSet | Attr::CharExtra | Attr::CharBreakExtra => Value::One(0),
        // Boxes: of the font's own, and the markers' own size.
        Attr::CharBox | Attr::MarkerBox | Attr::RefPoint => Value::Two(0, 0),
        Attr::ArcParams => Value::Arc(ArcParams::default()),
    }
}

/// The value with which a `GpiSet*` call asks for the default (`*_DEFAULT`),
/// `None` where the reference has none.
fn stands_for_default(attr: Attr) -> Option<Value> {
    Some(match attr {
        Attr::Color(_) | Attr::BackColor(_) => Value::One(CLR_DEFAULT as u32),
        Attr::CharAngle | Attr::CharShear => Value::Two(0, 0),
        Attr::Mix(_) => Value::One(FM_DEFAULT),
        Attr::BackMix(_) => Value::One(BM_DEFAULT),
        Attr::LineWidth => Value::One(LINEWIDTH_DEFAULT),
        Attr::LineType => Value::One(LINETYPE_DEFAULT),
        Attr::LineEnd => Value::One(LINEEND_DEFAULT),
        Attr::LineJoin => Value::One(LINEJOIN_DEFAULT),
        Attr::CharMode => Value::One(CM_DEFAULT),
        Attr::CharDirection => Value::One(CHDIRN_DEFAULT),
        Attr::Pattern => Value::One(PATSYM_DEFAULT),
        Attr::MarkerSymbol => Value::One(MARKSYM_DEFAULT),
        Attr::CharSet | Attr::MarkerSet | Attr::PatternSet => Value::One(LCID_DEFAULT),
        Attr::GeomWidth | Attr::CharBox | Attr::MarkerBox | Attr::CharAlign | Attr::CharExtra | Attr::CharBreakExtra
        | Attr::RefPoint | Attr::ArcParams => return None,
    })
}

/// The error of a value `attr` does not take.
fn invalid(attr: Attr) -> u32 {
    match attr {
        Attr::Color(_) => PMERR_INV_COLOR_ATTR,
        Attr::BackColor(_) => PMERR_INV_BACKGROUND_COL_ATTR,
        Attr::Mix(_) => PMERR_INV_MIX_ATTR,
        Attr::BackMix(_) => PMERR_INV_BACKGROUND_MIX_ATTR,
        Attr::LineWidth => PMERR_INV_LINE_WIDTH_ATTR,
        Attr::GeomWidth => PMERR_INV_GEOM_LINE_WIDTH_ATTR,
        Attr::LineType => PMERR_INV_LINE_TYPE_ATTR,
        Attr::LineEnd => PMERR_INV_LINE_END_ATTR,
        Attr::LineJoin => PMERR_INV_LINE_JOIN_ATTR,
        Attr::CharSet => PMERR_INV_CHAR_SET_ATTR,
        Attr::CharMode => PMERR_INV_CHAR_MODE_ATTR,
        Attr::CharAngle => PMERR_INV_CHAR_ANGLE_ATTR,
        Attr::CharShear => PMERR_INV_CHAR_SHEAR_ATTR,
        Attr::CharDirection => PMERR_INV_CHAR_DIRECTION_ATTR,
        Attr::CharAlign => PMERR_INV_CHAR_ALIGN_ATTR,
        Attr::MarkerSet => PMERR_INV_MARKER_SET_ATTR,
        Attr::MarkerSymbol => PMERR_INV_MARKER_SYMBOL_ATTR,
        Attr::PatternSet => PMERR_INV_PATTERN_SET_ATTR,
        Attr::Pattern => PMERR_INV_PATTERN_ATTR,
        Attr::CharBox | Attr::MarkerBox | Attr::CharExtra | Attr::CharBreakExtra | Attr::RefPoint | Attr::ArcParams =>
            PMERR_INV_COORDINATE,
    }
}

impl PresentationSpace {
    /// Whether `attr` takes `value` here; one that stands for the default
    /// is not among them.
    pub fn check_attr(&self, attr: Attr, value: Value) -> Result<(), u32> {
        let fits = match (attr, value) {
            _ if stands_for_default(attr) == Some(value) => false,
            // "An attempt to set a negative color value, other than one for
            // which a constant is defined".
            (Attr::Color(_) | Attr::BackColor(_), Value::One(v)) =>
                v as i32 >= CLR_TRUE.min(CLR_FALSE) || self.sys_colors.get(v as i32).is_some(),
            (Attr::Mix(_), Value::One(v)) => Mix::from_fm(v).is_some(),
            (Attr::BackMix(_), Value::One(v)) =>
                Mix::from_fm(v).is_some() || v == BM_SRCTRANSPARENT || v == BM_DESTTRANSPARENT,
            (Attr::LineWidth | Attr::GeomWidth, Value::One(v)) => v as i32 >= 0,
            (Attr::LineType, Value::One(v)) => v <= LINETYPE_ALTERNATE,
            (Attr::LineEnd, Value::One(v)) => v <= LINEEND_ROUND,
            (Attr::LineJoin, Value::One(v)) => v <= LINEJOIN_MITRE,
            (Attr::CharMode, Value::One(v)) => v <= CM_MODE3,
            (Attr::CharDirection, Value::One(v)) => v <= CHDIRN_BOTTOMTOP,
            (Attr::CharAlign, Value::One(v)) => align_parts(v).is_some(),
            // The vertical strokes cannot run horizontally.
            (Attr::CharShear, Value::Two(_, y)) => y != 0,
            (Attr::CharSet | Attr::MarkerSet | Attr::PatternSet, Value::One(v)) => v <= LCID_LAST,
            (Attr::MarkerSymbol, Value::One(v)) => v <= MAX_SYMBOL,
            (Attr::Pattern, Value::One(v)) => super::pm_shapes::pattern_rows(v).is_some(),
            _ => true,
        };
        if fits { Ok(()) } else { Err(invalid(attr)) }
    }

    /// Whether the set of symbols `value` names for `attr` is there, when
    /// it is drawn with (a segment may be built before its fonts are).
    fn check_set(&self, attr: Attr, value: Value) -> Result<(), u32> {
        let there = match (attr, value) {
            (Attr::MarkerSet, Value::One(v)) => self.log_fonts.contains_key(&v),
            // A font's characters are no pattern yet.
            (Attr::PatternSet, Value::One(v)) => self.bitmap_ids.contains_key(&v),
            // TODO(unverified): a character set no font has is taken, and
            // the system font drawn with.
            _ => true,
        };
        if there { Ok(()) } else { Err(invalid(attr)) }
    }

    /// The change a `GpiSet*` call asks for with `value`.
    fn asked(&self, attr: Attr, value: Value) -> Result<Change, u32> {
        if stands_for_default(attr) == Some(value) { return Ok((attr, None)); }
        self.check_attr(attr, value).map(|()| (attr, Some(value)))
    }

    /// The value drawn with, resolved against the colour table (0x00RRGGBB).
    pub fn color(&self, prim: Prim) -> u32 {
        self.drawn_color(Attr::Color(prim))
    }

    pub fn back_color(&self, prim: Prim) -> u32 {
        self.drawn_color(Attr::BackColor(prim))
    }

    fn drawn_color(&self, attr: Attr) -> u32 {
        self.resolve_color(self.attrs.value(attr).one())
    }

    pub fn mix(&self, prim: Prim) -> Mix {
        if self.draw.dynamic { return Mix::Xor; }
        Mix::from_fm(self.attr(Attr::Mix(prim))).unwrap_or(Mix::Overpaint)
    }

    /// The mix of the background, `None` where it leaves it alone (the
    /// transparent mixes of bitmaps too).
    pub fn back_mix(&self, prim: Prim) -> Option<Mix> {
        if self.draw.dynamic { return None; }
        match self.attr(Attr::BackMix(prim)) {
            BM_LEAVEALONE | BM_SRCTRANSPARENT | BM_DESTTRANSPARENT => None,
            m => Mix::from_fm(m),
        }
    }

    /// The value of an attribute that is one number.
    pub fn attr(&self, attr: Attr) -> u32 {
        self.attrs.value(attr).one()
    }

    /// The value of an attribute that is a pair.
    pub fn attr_pair(&self, attr: Attr) -> (i32, i32) {
        self.attrs.value(attr).two()
    }

    pub fn arc_params(&self) -> ArcParams {
        match self.attrs.value(Attr::ArcParams) { Value::Arc(a) => a, _ => ArcParams::default() }
    }

    /// The character box in whole world units; (0, 0) for the font's own.
    pub fn char_box(&self) -> (i32, i32) {
        let (cx, cy) = self.attr_pair(Attr::CharBox);
        (cx >> 16, cy >> 16)
    }

    /// The attributes of the characters' layout.
    pub fn text(&self) -> TextAttrs {
        let (cx, cy) = self.attr_pair(Attr::CharBox);
        TextAttrs {
            angle: self.attr_pair(Attr::CharAngle),
            shear: self.attr_pair(Attr::CharShear),
            direction: self.attr(Attr::CharDirection),
            char_extra: self.attr(Attr::CharExtra) as i32,
            break_extra: self.attr(Attr::CharBreakExtra) as i32,
            align: align_parts(self.attr(Attr::CharAlign)).unwrap_or((TA_NORMAL_HORIZ, TA_NORMAL_VERT)),
            mode: self.attr(Attr::CharMode),
            width_milli: char_box_width_milli(cx, cy),
        }
    }
}

/// The `(horizontal, vertical)` parts of a text alignment; `None` when one
/// is not a `TA_*`.
fn align_parts(v: u32) -> Option<(u32, u32)> {
    let (h, vt) = (v & 0xFF, v & 0xFF00);
    ((TA_NORMAL_HORIZ..=TA_STANDARD_HORIZ).contains(&h) && (TA_NORMAL_VERT..=TA_STANDARD_VERT).contains(&vt)
        && v >> 16 == 0).then_some((h, vt))
}

// ── The bundles ──────────────────────────────────────────────────────────────

/// How a bundle holds an attribute.
#[derive(Clone, Copy)]
enum Field { Short, Long, Pair }

/// The attributes of a kind of primitive by their bits, at their offsets in
/// its bundle (`<pmgpi.h>`): the order the bundles have.
fn bundle(prim: Prim) -> Vec<(u32, Attr, u32, Field)> {
    use Field::*;
    // Every bundle starts with lColor, lBackColor, usMixMode, usBackMixMode,
    // whose bits are the same in each.
    let mut all = vec![
        (LBB_COLOR, Attr::Color(prim), 0, Long), (LBB_BACK_COLOR, Attr::BackColor(prim), 4, Long),
        (LBB_MIX_MODE, Attr::Mix(prim), 8, Short), (LBB_BACK_MIX_MODE, Attr::BackMix(prim), 10, Short),
    ];
    let own: &[(u32, Attr, u32, Field)] = match prim {
        Prim::Line => &[
            (LBB_WIDTH, Attr::LineWidth, 12, Long), (LBB_GEOM_WIDTH, Attr::GeomWidth, 16, Long),
            (LBB_TYPE, Attr::LineType, 20, Short), (LBB_END, Attr::LineEnd, 22, Short), (LBB_JOIN, Attr::LineJoin, 24, Short),
        ],
        Prim::Char => &[
            (CBB_SET, Attr::CharSet, 12, Short), (CBB_MODE, Attr::CharMode, 14, Short), (CBB_BOX, Attr::CharBox, 16, Pair),
            (CBB_ANGLE, Attr::CharAngle, 24, Pair), (CBB_SHEAR, Attr::CharShear, 32, Pair),
            (CBB_DIRECTION, Attr::CharDirection, 40, Short), (CBB_TEXT_ALIGN, Attr::CharAlign, 42, Short),
            (CBB_EXTRA, Attr::CharExtra, 44, Long), (CBB_BREAK_EXTRA, Attr::CharBreakExtra, 48, Long),
        ],
        Prim::Marker => &[
            (MBB_SET, Attr::MarkerSet, 12, Short), (MBB_SYMBOL, Attr::MarkerSymbol, 14, Short),
            (MBB_BOX, Attr::MarkerBox, 16, Pair),
        ],
        Prim::Area => &[
            (ABB_SET, Attr::PatternSet, 12, Short), (ABB_SYMBOL, Attr::Pattern, 14, Short),
            (ABB_REF_POINT, Attr::RefPoint, 16, Pair),
        ],
        Prim::Image => &[],
    };
    all.extend_from_slice(own);
    all
}

/// The attributes of `prim` that `mask` names, or the error of the pair.
fn named(prim: u32, mask: u32) -> Result<Vec<(u32, Attr, u32, Field)>, u32> {
    let Some(prim) = Prim::of(prim) else { return Err(PMERR_INV_PRIMITIVE_TYPE) };
    let all = bundle(prim);
    let known = all.iter().fold(0, |bits, &(bit, ..)| bits | bit);
    if mask & !known != 0 { return Err(PMERR_UNSUPPORTED_ATTR); }
    Ok(all.into_iter().filter(|&(bit, ..)| mask & bit != 0).collect())
}

impl Loader {
    /// The attribute calls by ordinal; `None` for other ordinals.
    pub(super) fn handle_attr_call(&self, tid: u32, ordinal: u32, arg: &dyn Fn(u64) -> u32) -> Option<u32> {
        let hps = arg(4);
        // The parts the calls share: set an attribute of every kind of
        // primitive, or one, to a number; set one to a pair; tell one.
        let all = |attr: fn(Prim) -> Attr| self.ask_attrs(tid, hps, &Prim::ALL.map(attr), Value::One(arg(8)));
        let set = |attr| self.ask_attrs(tid, hps, &[attr], Value::One(arg(8)));
        let set_pair = |attr| match (arg(8) != 0).then(|| self.read_pointl(arg(8))).flatten() {
            Some((x, y)) => self.ask_attrs(tid, hps, &[attr], Value::Two(x, y)),
            None => self.attr_fail(tid, PMERR_INV_COORDINATE),
        };
        let tell = |attr, error: i32| self.told(tid, hps, attr).map_or(error as u32, Value::one);
        let tell_at = |attr| self.told(tid, hps, attr).map_or(GPI_ERROR, |v| {
            let bytes = match v {
                Value::One(v) => v.to_le_bytes().to_vec(),
                Value::Two(x, y) => longs(&[x, y]),
                Value::Arc(a) => longs(&[a.p, a.q, a.r, a.s]),
            };
            self.attr_tells(tid, arg(8), &bytes)
        });
        Some(match ordinal {
            517 => {
                // GpiSetColor(HPS hps, LONG lColor) → BOOL
                all(Attr::Color)
            }
            504 => {
                // GpiSetBackColor(HPS hps, LONG lColor) → BOOL
                all(Attr::BackColor)
            }
            537 => {
                // GpiSetMix(HPS hps, LONG lMixMode) → BOOL
                all(Attr::Mix)
            }
            505 => {
                // GpiSetBackMix(HPS hps, LONG lMixMode) → BOOL
                all(Attr::BackMix)
            }
            437 => {
                // GpiQueryColor(HPS hps) → LONG: the character's, as the three below
                tell(Attr::Color(Prim::Char), CLR_ERROR)
            }
            424 => {
                // GpiQueryBackColor(HPS hps) → LONG
                tell(Attr::BackColor(Prim::Char), CLR_ERROR)
            }
            467 => {
                // GpiQueryMix(HPS hps) → LONG
                tell(Attr::Mix(Prim::Char), GPI_ALTERROR)
            }
            425 => {
                // GpiQueryBackMix(HPS hps) → LONG
                tell(Attr::BackMix(Prim::Char), GPI_ALTERROR)
            }
            530 => {
                // GpiSetLineType(HPS hps, LONG lLineType) → BOOL
                set(Attr::LineType)
            }
            459 => {
                // GpiQueryLineType(HPS hps) → LONG
                tell(Attr::LineType, LINETYPE_ERROR)
            }
            531 => {
                // GpiSetLineWidth(HPS hps, FIXED fxLineWidth) → BOOL
                set(Attr::LineWidth)
            }
            460 => {
                // GpiQueryLineWidth(HPS hps) → FIXED
                tell(Attr::LineWidth, LINEWIDTH_ERROR)
            }
            532 => {
                // GpiSetLineWidthGeom(HPS hps, LONG lLineWidth) → BOOL
                set(Attr::GeomWidth)
            }
            461 => {
                // GpiQueryLineWidthGeom(HPS hps) → LONG
                tell(Attr::GeomWidth, LINEWIDTHGEOM_ERROR)
            }
            528 => {
                // GpiSetLineEnd(HPS hps, LONG lLineEnd) → BOOL
                set(Attr::LineEnd)
            }
            457 => {
                // GpiQueryLineEnd(HPS hps) → LONG
                tell(Attr::LineEnd, LINEEND_ERROR)
            }
            529 => {
                // GpiSetLineJoin(HPS hps, LONG lLineJoin) → BOOL
                set(Attr::LineJoin)
            }
            458 => {
                // GpiQueryLineJoin(HPS hps) → LONG
                tell(Attr::LineJoin, LINEJOIN_ERROR)
            }
            513 => {
                // GpiSetCharSet(HPS hps, LONG llcid) → BOOL
                set(Attr::CharSet)
            }
            510 => {
                // GpiSetCharBox(HPS hps, PSIZEF psizfxBox) → BOOL
                set_pair(Attr::CharBox)
            }
            430 => {
                // GpiQueryCharBox(HPS hps, PSIZEF psizfxSize) → BOOL
                match self.told(tid, hps, Attr::CharBox) {
                    Some(v) => {
                        let (cx, cy) = self.char_box_told(hps, v.two());
                        self.attr_tells(tid, arg(8), &longs(&[cx, cy]))
                    }
                    None => GPI_ERROR,
                }
            }
            433 => {
                // GpiQueryCharSet(HPS hps) → LONG
                tell(Attr::CharSet, GPI_ALTERROR)
            }
            533 => {
                // GpiSetMarker(HPS hps, LONG lSymbol) → BOOL
                set(Attr::MarkerSymbol)
            }
            462 => {
                // GpiQueryMarker(HPS hps) → LONG
                tell(Attr::MarkerSymbol, GPI_ALTERROR)
            }
            535 => {
                // GpiSetMarkerSet(HPS hps, LONG lSet) → BOOL
                set(Attr::MarkerSet)
            }
            464 => {
                // GpiQueryMarkerSet(HPS hps) → LONG
                tell(Attr::MarkerSet, GPI_ALTERROR)
            }
            534 => {
                // GpiSetMarkerBox(HPS hps, PSIZEF psizfxSize) → BOOL
                set_pair(Attr::MarkerBox)
            }
            463 => {
                // GpiQueryMarkerBox(HPS hps, PSIZEF psizfxSize) → BOOL
                match self.told(tid, hps, Attr::MarkerBox).map(Value::two) {
                    Some((0, 0)) => {
                        let pels = (super::pm_marker::DEFAULT_MARKER_PELS << 16) as i32;
                        self.attr_tells(tid, arg(8), &longs(&[pels, pels]))
                    }
                    Some((cx, cy)) => self.attr_tells(tid, arg(8), &longs(&[cx, cy])),
                    None => GPI_ERROR,
                }
            }
            512 => {
                // GpiSetCharMode(HPS hps, LONG lMode) → BOOL
                set(Attr::CharMode)
            }
            432 => {
                // GpiQueryCharMode(HPS hps) → LONG
                tell(Attr::CharMode, CM_ERROR)
            }
            509 => {
                // GpiSetCharAngle(HPS hps, PGRADIENTL pgradlAngle) → BOOL
                set_pair(Attr::CharAngle)
            }
            429 => {
                // GpiQueryCharAngle(HPS hps, PGRADIENTL pgradlAngle) → BOOL
                tell_at(Attr::CharAngle)
            }
            514 => {
                // GpiSetCharShear(HPS hps, PPOINTL pptlAngle) → BOOL
                set_pair(Attr::CharShear)
            }
            434 => {
                // GpiQueryCharShear(HPS hps, PPOINTL pptlShear) → BOOL
                tell_at(Attr::CharShear)
            }
            511 => {
                // GpiSetCharDirection(HPS hps, LONG lDirection) → BOOL
                set(Attr::CharDirection)
            }
            431 => {
                // GpiQueryCharDirection(HPS hps) → LONG
                tell(Attr::CharDirection, CHDIRN_ERROR)
            }
            614 => {
                // GpiSetCharExtra(HPS hps, FIXED Extra) → BOOL
                set(Attr::CharExtra)
            }
            613 => {
                // GpiQueryCharExtra(HPS hps, PFIXED Extra) → BOOL
                tell_at(Attr::CharExtra)
            }
            616 => {
                // GpiSetCharBreakExtra(HPS hps, FIXED BreakExtra) → BOOL
                set(Attr::CharBreakExtra)
            }
            615 => {
                // GpiQueryCharBreakExtra(HPS hps, PFIXED BreakExtra) → BOOL
                tell_at(Attr::CharBreakExtra)
            }
            541 => {
                // GpiSetPattern(HPS hps, LONG lPatternSymbol) → BOOL
                set(Attr::Pattern)
            }
            473 => {
                // GpiQueryPattern(HPS hps) → LONG
                tell(Attr::Pattern, PATSYM_ERROR)
            }
            543 => {
                // GpiSetPatternSet(HPS hps, LONG lSet) → BOOL: the PATSYM_* symbols,
                // or a tagged bitmap, whose lower-left 8 × 8 pels are the pattern
                set(Attr::PatternSet)
            }
            475 => {
                // GpiQueryPatternSet(HPS hps) → LONG
                tell(Attr::PatternSet, GPI_ALTERROR)
            }
            542 => {
                // GpiSetPatternRefPoint(HPS hps, PPOINTL pptlRefPoint) → BOOL
                set_pair(Attr::RefPoint)
            }
            474 => {
                // GpiQueryPatternRefPoint(HPS hps, PPOINTL pptlRefPoint) → BOOL
                tell_at(Attr::RefPoint)
            }
            649 => {
                // GpiSetTextAlignment(HPS hps, LONG lHoriz, LONG lVert) → BOOL
                let (h, v) = (arg(8), arg(12));
                if h > 0xFF || v & 0xFF != 0 { return Some(self.attr_fail(tid, PMERR_INV_CHAR_ALIGN_ATTR)); }
                self.ask_attrs(tid, hps, &[Attr::CharAlign], Value::One(h | v))
            }
            648 => {
                // GpiQueryTextAlignment(HPS hps, PLONG plHoriz, PLONG plVert) → BOOL
                let Some(v) = self.told(tid, hps, Attr::CharAlign) else { return Some(GPI_ERROR) };
                let (h, vert) = (v.one() & 0xFF, v.one() & 0xFF00);
                // Both or neither (ADR-0193 rule 6).
                let ok = arg(8) != 0 && arg(12) != 0 && self.guest_output_ok(arg(8), 4) && self.guest_output_ok(arg(12), 4)
                    && self.guest_write::<u32>(arg(8), h).is_some() && self.guest_write::<u32>(arg(12), vert).is_some();
                self.attr_wrote(tid, ok)
            }
            502 => {
                // GpiSetArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                match self.read_arc_params(arg(8)) {
                    Some(a) => self.ask_attrs(tid, hps, &[Attr::ArcParams], Value::Arc(a)),
                    None => self.attr_fail(tid, PMERR_INV_COORDINATE),
                }
            }
            422 => {
                // GpiQueryArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                tell_at(Attr::ArcParams)
            }
            570 => {
                // GpiSetDefArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                let Some(a) = self.read_arc_params(arg(8)) else { return Some(self.attr_fail(tid, PMERR_INV_COORDINATE)) };
                self.with_ps(tid, hps, |ps| { ps.attrs.set_default(Attr::ArcParams, Value::Arc(a)); Ok(GPI_OK) })
            }
            567 => {
                // GpiQueryDefArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                let found = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.attrs.default_value(Attr::ArcParams));
                let Some(Value::Arc(a)) = found else { return Some(self.attr_fail(tid, PMERR_INV_HPS)) };
                self.attr_tells(tid, arg(8), &longs(&[a.p, a.q, a.r, a.s]))
            }
            588 => {
                // GpiSetAttrs(HPS hps, LONG lPrimType, ULONG flAttrMask, ULONG flDefMask, PBUNDLE ppbunAttrs) → BOOL
                self.gpi_set_attrs(tid, hps, arg(8), arg(12), arg(16), arg(20))
            }
            591 => {
                // GpiSetDefAttrs(HPS hps, LONG lPrimType, ULONG flAttrMask, PBUNDLE ppbunAttrs) → BOOL
                self.gpi_set_def_attrs(tid, hps, arg(8), arg(12), arg(16))
            }
            590 => {
                // GpiQueryDefAttrs(HPS hps, LONG lPrimType, ULONG flAttrMask, PBUNDLE ppbunAttrs) → BOOL
                self.gpi_query_def_attrs(tid, hps, arg(8), arg(12), arg(16))
            }
            583 => {
                // GpiQueryAttrs(HPS hps, LONG lPrimType, ULONG flAttrMask, PBUNDLE ppbunAttrs) → LONG
                self.gpi_query_attrs(tid, hps, arg(8), arg(12), arg(16))
            }
            _ => return None,
        })
    }

    /// Record `code` and return FALSE / `GPI_ERROR`.
    fn attr_fail(&self, tid: u32, code: u32) -> u32 {
        self.pm_fail_value(tid, code, GPI_ERROR)
    }

    /// The end of a query that wrote its answer, or could not.
    fn attr_wrote(&self, tid: u32, ok: bool) -> u32 {
        if ok { GPI_OK } else { self.attr_fail(tid, PMERR_INVALID_PARAMETERS) }
    }

    /// Write a query's answer at `ptr`.
    fn attr_tells(&self, tid: u32, ptr: u32, bytes: &[u8]) -> u32 {
        self.attr_wrote(tid, ptr != 0 && self.guest_write_bytes(ptr, bytes).is_some())
    }

    /// Run `f` on the presentation space; an unknown one, or `f`'s error, is
    /// recorded and answered with `GPI_ERROR`.
    pub(super) fn with_ps(&self, tid: u32, hps: u32, f: impl FnOnce(&mut PresentationSpace) -> Result<u32, u32>) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let done = wm.ps_map.get_mut(&hps).map_or(Err(PMERR_INV_HPS), f);
        drop(wm);
        done.unwrap_or_else(|code| self.attr_fail(tid, code))
    }

    /// A `GpiSet*` call that gives `attrs` the one `value`.
    fn ask_attrs(&self, tid: u32, hps: u32, attrs: &[Attr], value: Value) -> u32 {
        let changes = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map_or(Err(PMERR_INV_HPS), |ps|
            Ok((attrs.iter().map(|&a| ps.asked(a, value)).collect::<Result<Vec<_>, _>>()?, ps.preserved(Push::Together))));
        match changes {
            Ok((changes, push)) => self.element(tid, hps, Element::Attrs { changes, push }),
            Err(code) => self.attr_fail(tid, code),
        }
    }

    /// Change attributes: all of them, or none when a set of symbols is
    /// not there. The old values are preserved as `push` says.
    pub(super) fn change_attrs(&self, hps: u32, changes: &[Change], push: Push) -> Result<(), u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        for &(attr, value) in changes {
            if let Some(v) = value { ps.check_set(attr, v)?; }
        }
        let old = |&(attr, _): &Change| Old::Attr(attr, ps.attrs.set_value(attr));
        match push {
            Push::No => {}
            Push::Together => ps.draw.push([changes.iter().map(old).collect()])?,
            Push::Each => ps.draw.push(changes.iter().map(|c| vec![old(c)]))?,
        }
        for &c in changes { ps.attrs.change(c); }
        Ok(())
    }

    /// What a query of `attr` tells; an unknown presentation space is
    /// recorded.
    fn told(&self, tid: u32, hps: u32, attr: Attr) -> Option<Value> {
        let v = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.attrs.told(attr));
        if v.is_none() { self.pm_error(tid, PMERR_INV_HPS); }
        v
    }

    /// The character box a query tells: the font's own stands for its
    /// lEmInc × lEmHeight, which the PM Reference makes equal to the box
    /// (`GpiSetCharBox`'s remarks; unverified as the default).
    fn char_box_told(&self, hps: u32, set: (i32, i32)) -> (i32, i32) {
        if set != (0, 0) { return set; }
        let m = crate::gui::font::metrics(self.ps_font(hps));
        (m.max_char_width << 16, m.line_height << 16)
    }

    /// ARCPARAMS: LONG lP, lQ, lR, lS.
    fn read_arc_params(&self, ptr: u32) -> Option<ArcParams> {
        if ptr == 0 { return None; }
        let read = |i: u32| self.guest_read::<i32>(ptr.wrapping_add(4 * i));
        Some(ArcParams { p: read(0)?, q: read(1)?, r: read(2)?, s: read(3)? })
    }

    fn read_field(&self, field: Field, at: u32) -> Option<Value> {
        Some(match field {
            Field::Short => Value::One(u32::from(self.guest_read::<u16>(at)?)),
            Field::Long => Value::One(self.guest_read::<u32>(at)?),
            Field::Pair => { let (x, y) = self.read_pointl(at)?; Value::Two(x, y) }
        })
    }

    /// Write `values` into the bundle at `at`: all of them, or none when
    /// one has no place (ADR-0193 rule 6).
    fn write_fields(&self, at: u32, values: &[(u32, Field, Value)]) -> bool {
        let bytes: Vec<(u32, Vec<u8>)> = values.iter().map(|&(off, field, v)| (at.wrapping_add(off), match field {
            Field::Short => (v.one() as u16).to_le_bytes().to_vec(),
            Field::Long => v.one().to_le_bytes().to_vec(),
            Field::Pair => longs(&[v.two().0, v.two().1]),
        })).collect();
        bytes.iter().all(|(at, b)| self.guest_output_ok(*at, b.len()))
            && bytes.iter().all(|(at, b)| self.guest_write_bytes(*at, b).is_some())
    }

    /// GpiSetAttrs: read and checked before anything is set.
    fn gpi_set_attrs(&self, tid: u32, hps: u32, prim: u32, mask: u32, defaults: u32, bundle: u32) -> u32 {
        let fields = match named(prim, mask) { Ok(f) => f, Err(e) => return self.attr_fail(tid, e) };
        let read: Option<Vec<Change>> = fields.iter().map(|&(bit, attr, off, field)| {
            if defaults & bit != 0 { return Some((attr, None)); }
            Some((attr, Some(self.read_field(field, bundle.wrapping_add(off))?)))
        }).collect();
        let Some(changes) = read else { return self.attr_fail(tid, PMERR_INV_COORDINATE) };
        // In an area (*GpiBeginArea*): what lines have, and of the others
        // the colour and mix they are drawn in.
        let in_areas = prim == PRIM_LINE || fields.iter().all(|(_, attr, ..)| matches!(attr, Attr::Color(_) | Attr::Mix(_)));
        let checked = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map_or(Err(PMERR_INV_HPS), |ps| {
            if ps.in_area() && !in_areas { return Err(PMERR_INV_IN_AREA); }
            changes.iter().try_for_each(|&(attr, value)| value.map_or(Ok(()), |v| ps.check_attr(attr, v)))?;
            Ok(ps.preserved(Push::Each))
        });
        match checked {
            Ok(push) => self.element(tid, hps, Element::Attrs { changes, push }),
            Err(code) => self.attr_fail(tid, code),
        }
    }

    /// GpiSetDefAttrs: an attribute at its default follows at once.
    fn gpi_set_def_attrs(&self, tid: u32, hps: u32, prim: u32, mask: u32, bundle: u32) -> u32 {
        let fields = match named(prim, mask) { Ok(f) => f, Err(e) => return self.attr_fail(tid, e) };
        let read: Option<Vec<(Attr, Value)>> = fields.iter()
            .map(|&(_, attr, off, field)| Some((attr, self.read_field(field, bundle.wrapping_add(off))?))).collect();
        let Some(values) = read else { return self.attr_fail(tid, PMERR_INV_COORDINATE) };
        self.with_ps(tid, hps, |ps| {
            for &(attr, v) in &values { ps.check_attr(attr, v)?; ps.check_set(attr, v)?; }
            for (attr, v) in values { ps.attrs.set_default(attr, v); }
            Ok(GPI_OK)
        })
    }

    fn gpi_query_def_attrs(&self, tid: u32, hps: u32, prim: u32, mask: u32, bundle: u32) -> u32 {
        let fields = match named(prim, mask) { Ok(f) => f, Err(e) => return self.attr_fail(tid, e) };
        let values: Option<Vec<(u32, Field, Value)>> = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
            .map(|ps| fields.iter().map(|&(_, attr, off, field)| (off, field, ps.attrs.default_value(attr))).collect());
        let Some(values) = values else { return self.attr_fail(tid, PMERR_INV_HPS) };
        self.attr_wrote(tid, self.write_fields(bundle, &values))
    }

    /// GpiQueryAttrs: the values set, and the mask of those at their
    /// default, whose places get the value in force ("undefined").
    fn gpi_query_attrs(&self, tid: u32, hps: u32, prim: u32, mask: u32, bundle: u32) -> u32 {
        let fail = |code| self.pm_fail_value(tid, code, GPI_ALTERROR as u32);
        let fields = match named(prim, mask) { Ok(f) => f, Err(e) => return fail(e) };
        let found = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| {
            let values: Vec<(u32, Field, Value)> =
                fields.iter().map(|&(_, attr, off, field)| (off, field, ps.attrs.value(attr))).collect();
            let at_default = fields.iter().filter(|&&(_, attr, ..)| ps.attrs.set_value(attr).is_none())
                .fold(0, |bits, &(bit, ..)| bits | bit);
            (values, at_default)
        });
        let Some((values, at_default)) = found else { return fail(PMERR_INV_HPS) };
        if self.write_fields(bundle, &values) { at_default } else { fail(PMERR_INVALID_PARAMETERS) }
    }
}

/// LONGs as guest memory holds them.
fn longs(values: &[i32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

#[cfg(test)]
mod tests {
    use super::super::constants::*;
    use super::super::mutex_ext::MutexExt;
    use super::super::pm_region::testing::*;
    use super::{Attr, Prim};
    use crate::gui::surface::DrawOp;

    // PMGPI ordinals (doc/os2_ordinals.md).
    const RESET_PS: u32 = 498;
    const SAVE_PS: u32 = 501;
    const RESTORE_PS: u32 = 499;
    const SET_ATTRS: u32 = 588;
    const QUERY_ATTRS: u32 = 583;
    const SET_COLOR: u32 = 517;
    const QUERY_COLOR: u32 = 437;
    const QUERY_MIX: u32 = 467;
    const QUERY_LINE_TYPE: u32 = 459;

    const BUN: u32 = 0x5100;
    const PT: u32 = 0x5000;
    const ONE: i32 = 0x1_0000;

    /// The colour `hps` draws `prim` in.
    fn drawn(l: &super::Loader, hps: u32, prim: Prim) -> u32 {
        l.shared.window_mgr.lock_or_recover().ps_map[&hps].color(prim)
    }

    /// GpiSetDefAttrs / GpiQueryDefAttrs: an attribute at the default
    /// follows a new default, a set one stays; GpiResetPS and GpiSetAttrs'
    /// default mask use the new default, which a query tells as
    /// CLR_DEFAULT; an invalid value changes nothing.
    #[test]
    fn default_attributes() {
        const SET_DEF_ATTRS: u32 = 591;
        const QUERY_DEF_ATTRS: u32 = 590;
        let (l, _, hps) = setup();
        l.guest_write::<i32>(BUN, CLR_BLUE as i32).unwrap();
        assert_eq!(gpi(&l, SET_DEF_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, BUN]), 1);
        assert_eq!(drawn(&l, hps, Prim::Line), 0x0000_00FF, "the current colour was at the default");
        assert_eq!(drawn(&l, hps, Prim::Char), 0, "the characters' has its own");
        assert_eq!(gpi(&l, SET_COLOR, &[hps, CLR_RED]), 1);
        l.guest_write::<i32>(BUN, CLR_GREEN as i32).unwrap();
        assert_eq!(gpi(&l, SET_DEF_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, BUN]), 1);
        assert_eq!(drawn(&l, hps, Prim::Line), 0x00FF_0000, "a set colour stays");
        l.guest_write::<i32>(BUN, 0).unwrap();
        assert_eq!(gpi(&l, QUERY_DEF_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, BUN]), 1);
        assert_eq!(l.guest_read::<i32>(BUN), Some(CLR_GREEN as i32));
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, LBB_COLOR, 0]), 1);
        assert_eq!(drawn(&l, hps, Prim::Line), 0x0000_FF00, "GpiSetAttrs' default mask: the new default");
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_RED, "the characters' stays");
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, BUN]), LBB_COLOR, "reported as default");
        gpi(&l, SET_COLOR, &[hps, CLR_RED]);
        assert_eq!(gpi(&l, RESET_PS, &[hps, GRES_ATTRS]), 1);
        assert_eq!(drawn(&l, hps, Prim::Line), 0x0000_FF00, "GpiResetPS: the default");
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_DEFAULT as u32);
        // An invalid line type: nothing changes, the colour default neither.
        const CLR_PINK: i32 = 3;
        l.guest_write::<i32>(BUN, CLR_PINK).unwrap();
        l.guest_write::<u16>(BUN + 20, 99).unwrap();
        assert_eq!(gpi(&l, SET_DEF_ATTRS, &[hps, PRIM_LINE, LBB_COLOR | LBB_TYPE, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_INV_LINE_TYPE_ATTR);
        assert_eq!(gpi(&l, QUERY_DEF_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, BUN]), 1);
        assert_eq!(l.guest_read::<i32>(BUN), Some(CLR_GREEN as i32));
        assert_eq!(gpi(&l, SET_DEF_ATTRS, &[hps, 99, LBB_COLOR, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_INV_PRIMITIVE_TYPE);
    }

    #[test]
    fn set_and_query_attribute_bundles() {
        let (l, _, hps) = setup();
        // LINEBUNDLE: colour, mix, type.
        l.guest_write::<u32>(BUN, CLR_BLUE).unwrap();
        l.guest_write::<u16>(BUN + 8, FM_XOR as u16).unwrap();
        l.guest_write::<u16>(BUN + 20, LINETYPE_DASHDOT as u16).unwrap();
        let mask = LBB_COLOR | LBB_MIX_MODE | LBB_TYPE;
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_LINE, mask, 0, BUN]), 1);
        assert_eq!(drawn(&l, hps, Prim::Line), 0x0000_00FF);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_DEFAULT as u32, "the character's, which nobody set");
        assert_eq!(gpi(&l, QUERY_MIX, &[hps]), FM_DEFAULT);
        assert_eq!(gpi(&l, QUERY_LINE_TYPE, &[hps]), LINETYPE_DASHDOT);
        // Query: none of them default, the background colour is.
        for i in 0..8 { l.guest_write::<u32>(BUN + 4 * i, 0).unwrap(); }
        let defs = gpi(&l, QUERY_ATTRS, &[hps, PRIM_LINE, mask | LBB_BACK_COLOR | LBB_END, BUN]);
        assert_eq!(defs, LBB_BACK_COLOR | LBB_END);
        assert_eq!(l.guest_read::<u32>(BUN).unwrap(), CLR_BLUE);
        assert_eq!(l.guest_read::<u16>(BUN + 20).unwrap(), LINETYPE_DASHDOT as u16);
        // The default mask resets without reading the bundle.
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_LINE, LBB_COLOR | LBB_TYPE, LBB_COLOR | LBB_TYPE, 0]), 1);
        assert_eq!(drawn(&l, hps, Prim::Line), 0);
        assert_eq!(gpi(&l, QUERY_LINE_TYPE, &[hps]), LINETYPE_DEFAULT);
        // AREABUNDLE: pattern and reference point.
        l.guest_write::<u16>(BUN + 14, PATSYM_HALFTONE as u16).unwrap();
        put_points(&l, BUN + 16, &[(3, 4)]);
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_AREA, ABB_SYMBOL | ABB_REF_POINT, 0, BUN]), 1);
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            let ps = &wm.ps_map[&hps];
            assert_eq!((ps.attr(Attr::Pattern), ps.attr_pair(Attr::RefPoint)), (PATSYM_HALFTONE, (3, 4)));
        }
        // CHARBUNDLE: set and box.
        l.guest_write::<u16>(BUN + 12, 5).unwrap();
        put_points(&l, BUN + 16, &[(20 * ONE, 30 * ONE), (1, 2)]);
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_CHAR, CBB_SET | CBB_BOX | CBB_ANGLE, 0, BUN]), 1);
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, PRIM_CHAR, CBB_BOX, BUN]), 0);
        assert_eq!(l.guest_read::<i32>(BUN + 20).unwrap(), 30 * ONE);
        // Errors leave everything unchanged.
        l.guest_write::<u16>(BUN + 8, 99).unwrap();
        l.guest_write::<u32>(BUN, CLR_RED).unwrap();
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_IMAGE, IBB_COLOR | IBB_MIX_MODE, 0, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_INV_MIX_ATTR);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_DEFAULT as u32, "nothing was set");
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, 9, 1, 0, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_INV_PRIMITIVE_TYPE);
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_IMAGE, 0x10, 0, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_UNSUPPORTED_ATTR);
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, 0, 1, BUN]), GPI_ALTERROR as u32);
        assert_eq!(gpi(&l, QUERY_ATTRS, &[0xBAD, PRIM_LINE, 1, BUN]), GPI_ALTERROR as u32);
        // A bundle off the end of guest memory.
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_LINE, LBB_COLOR, 0, u32::MAX - 1]), 0);
    }

    #[test]
    fn character_bundle_text_attributes_both_ways() {
        use super::super::pm_text::*;
        let (l, _, hps) = setup();
        let text = |l: &super::super::Loader| l.shared.window_mgr.lock_or_recover().ps_map[&hps].text();
        let all = CBB_MODE | CBB_ANGLE | CBB_SHEAR | CBB_DIRECTION | CBB_TEXT_ALIGN | CBB_EXTRA | CBB_BREAK_EXTRA;
        // A fresh presentation space reports every one as default.
        for i in 0..13 { l.guest_write::<u32>(BUN + 4 * i, 0xDEAD_BEEF).unwrap(); }
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, PRIM_CHAR, all, BUN]), all);
        assert_eq!(l.guest_read::<u16>(BUN + 14).unwrap(), CM_MODE1 as u16);
        assert_eq!(l.guest_read::<i32>(BUN + 24).unwrap(), 1);
        assert_eq!(l.guest_read::<i32>(BUN + 28).unwrap(), 0);
        assert_eq!(l.guest_read::<i32>(BUN + 36).unwrap(), 1, "shear (0, 1)");
        assert_eq!(l.guest_read::<u16>(BUN + 40).unwrap(), CHDIRN_LEFTRIGHT as u16);
        assert_eq!(l.guest_read::<u16>(BUN + 42).unwrap(), (TA_NORMAL_HORIZ | TA_NORMAL_VERT) as u16);
        assert_eq!(l.guest_read::<i32>(BUN + 44).unwrap(), 0);
        // Set every one.
        l.guest_write::<u16>(BUN + 14, CM_MODE3 as u16).unwrap();
        put_points(&l, BUN + 24, &[(1, 1), (1, 2)]);
        l.guest_write::<u16>(BUN + 40, CHDIRN_TOPBOTTOM as u16).unwrap();
        l.guest_write::<u16>(BUN + 42, (TA_CENTER | TA_HALF) as u16).unwrap();
        l.guest_write::<i32>(BUN + 44, 3 << 16).unwrap();
        l.guest_write::<i32>(BUN + 48, -(2 << 16)).unwrap();
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_CHAR, all, 0, BUN]), 1);
        let t = text(&l);
        assert_eq!((t.mode, t.angle, t.shear, t.direction), (CM_MODE3, (1, 1), (1, 2), CHDIRN_TOPBOTTOM));
        assert_eq!((t.align, t.char_extra, t.break_extra), ((TA_CENTER, TA_HALF), 3 << 16, -(2 << 16)));
        // The query reads them back and no bit is default.
        for i in 0..13 { l.guest_write::<u32>(BUN + 4 * i, 0).unwrap(); }
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, PRIM_CHAR, all, BUN]), 0);
        assert_eq!(l.guest_read::<u16>(BUN + 14).unwrap(), CM_MODE3 as u16);
        assert_eq!((l.guest_read::<i32>(BUN + 24).unwrap(), l.guest_read::<i32>(BUN + 36).unwrap()), (1, 2));
        assert_eq!(l.guest_read::<u16>(BUN + 42).unwrap(), (TA_CENTER | TA_HALF) as u16);
        assert_eq!(l.guest_read::<i32>(BUN + 48).unwrap(), -(2 << 16));
        // The single-attribute calls see the bundle's values.
        assert_eq!(gpi(&l, 431, &[hps]), CHDIRN_TOPBOTTOM, "GpiQueryCharDirection");
        assert_eq!(gpi(&l, 432, &[hps]), CM_MODE3, "GpiQueryCharMode");
        // Invalid values fail as the GpiSetChar* calls do, changing nothing.
        let bad: [(u32, u32, u32, u32); 4] = [
            (CBB_SHEAR, 36, 0, PMERR_INV_CHAR_SHEAR_ATTR),
            (CBB_MODE, 14, 4, PMERR_INV_CHAR_MODE_ATTR),
            (CBB_DIRECTION, 40, 5, PMERR_INV_CHAR_DIRECTION_ATTR),
            (CBB_TEXT_ALIGN, 42, 0x0706, PMERR_INV_CHAR_ALIGN_ATTR),
        ];
        for (bit, off, v, err) in bad {
            let before = text(&l);
            if bit == CBB_SHEAR { l.guest_write::<i32>(BUN + off, v as i32).unwrap(); }
            else { l.guest_write::<u16>(BUN + off, v as u16).unwrap(); }
            assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_CHAR, bit | CBB_EXTRA, 0, BUN]), 0);
            assert_eq!(last_error(&l), err);
            assert_eq!(text(&l), before);
        }
        // The values that stand for the defaults are no values of a bundle:
        // its default mask resets.
        for i in 0..13 { l.guest_write::<u32>(BUN + 4 * i, 0).unwrap(); }
        for (bit, err) in [(CBB_MODE, PMERR_INV_CHAR_MODE_ATTR), (CBB_ANGLE, PMERR_INV_CHAR_ANGLE_ATTR),
                           (CBB_DIRECTION, PMERR_INV_CHAR_DIRECTION_ATTR), (CBB_TEXT_ALIGN, PMERR_INV_CHAR_ALIGN_ATTR),
                           (CBB_SET, PMERR_INV_CHAR_SET_ATTR), (CBB_MIX_MODE, PMERR_INV_MIX_ATTR)] {
            assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_CHAR, bit, 0, BUN]), 0, "bit {bit:X}");
            assert_eq!(last_error(&l), err);
        }
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_CHAR, all, all, 0]), 1);
        assert_eq!(text(&l), TextAttrs::default());
    }


    /// Each kind of primitive has its colours and mixes: a bundle's reach
    /// its own only, the single calls all of them, and what is drawn takes
    /// its own.
    #[test]
    fn every_primitive_has_its_own_colours() {
        const BOX: u32 = 356;
        let (l, _, hps) = setup();
        let surface = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let target = wm.ps_draw_target(hps).unwrap();
            wm.target_surface(target).unwrap()
        };
        surface.lock_or_recover().record = Some(Vec::new());
        assert_eq!(gpi(&l, SET_COLOR, &[hps, CLR_RED]), 1);
        assert!(Prim::ALL.iter().all(|&p| drawn(&l, hps, p) == 0x00FF_0000), "GpiSetColor sets every one");
        l.guest_write::<u32>(BUN, CLR_BLUE).unwrap();
        l.guest_write::<u16>(BUN + 8, FM_XOR as u16).unwrap();
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_AREA, ABB_COLOR | ABB_MIX_MODE, 0, BUN]), 1);
        assert_eq!(gpi(&l, QUERY_COLOR, &[hps]), CLR_RED);
        put_points(&l, PT, &[(20, 20)]);
        assert_eq!(gpi(&l, BOX, &[hps, DRO_OUTLINEFILL, PT, 0, 0]), 1);
        let drawn: Vec<(bool, u32, crate::gui::surface::Mix)> = surface.lock_or_recover().record.take().unwrap().iter()
            .filter_map(|op| match op { DrawOp::Box { fill, color, mix, .. } => Some((*fill, *color, *mix)), _ => None }).collect();
        use crate::gui::surface::Mix;
        assert_eq!(drawn, [(true, 0x0000_00FF, Mix::Xor), (false, 0x00FF_0000, Mix::Overpaint)],
                   "the inside takes the area's, the outline the line's");
    }

    /// What stands for a default is told by a query and taken by a call;
    /// a value a call does not take changes nothing.
    #[test]
    fn defaults_and_refused_values_of_the_single_calls() {
        // (set, query, the default told, a value, one refused, its error)
        let calls: [(u32, u32, u32, u32, u32, u32); 12] = [
            (517, 437, CLR_DEFAULT as u32, CLR_GREEN, -100i32 as u32, PMERR_INV_COLOR_ATTR),
            (504, 424, CLR_DEFAULT as u32, CLR_GREEN, CLR_ERROR as u32, PMERR_INV_BACKGROUND_COL_ATTR),
            (537, 467, FM_DEFAULT, FM_XOR, 18, PMERR_INV_MIX_ATTR),
            (505, 425, BM_DEFAULT, BM_DESTTRANSPARENT, 20, PMERR_INV_BACKGROUND_MIX_ATTR),
            (530, 459, LINETYPE_DEFAULT, LINETYPE_DOT, 10, PMERR_INV_LINE_TYPE_ATTR),
            (531, 460, LINEWIDTH_DEFAULT, LINEWIDTH_THICK, -1i32 as u32, PMERR_INV_LINE_WIDTH_ATTR),
            (532, 461, 0, 7, -1i32 as u32, PMERR_INV_GEOM_LINE_WIDTH_ATTR),
            (528, 457, LINEEND_DEFAULT, LINEEND_ROUND, 4, PMERR_INV_LINE_END_ATTR),
            (529, 458, LINEJOIN_DEFAULT, LINEJOIN_MITRE, 4, PMERR_INV_LINE_JOIN_ATTR),
            (511, 431, 0, 4, 5, super::PMERR_INV_CHAR_DIRECTION_ATTR),
            (512, 432, 0, 3, 4, super::PMERR_INV_CHAR_MODE_ATTR),
            (541, 473, PATSYM_DEFAULT, PATSYM_DIAG1, 200, PMERR_INV_PATTERN_ATTR),
        ];
        let (l, _, hps) = setup();
        for (set, query, default, value, bad, error) in calls {
            assert_eq!(gpi(&l, query, &[hps]), default, "{query}: a new presentation space's");
            assert_eq!(gpi(&l, set, &[hps, value]), 1, "{set}");
            assert_eq!(gpi(&l, query, &[hps]), value);
            assert_eq!(gpi(&l, set, &[hps, bad]), 0, "{set}");
            assert_eq!(last_error(&l), error, "{set}");
            assert_eq!(gpi(&l, query, &[hps]), value, "{set}: changed nothing");
            if set != 532 {
                assert_eq!(gpi(&l, set, &[hps, default]), 1, "{set}");
                assert_eq!(gpi(&l, query, &[hps]), default);
            }
        }
        // A system colour is a value; GpiSetBackColor's default is the
        // background, not black.
        assert_eq!(gpi(&l, 504, &[hps, SYSCLR_WINDOW as u32]), 1);
        assert_eq!(gpi(&l, 504, &[hps, CLR_DEFAULT as u32]), 1);
        assert_eq!(l.shared.window_mgr.lock_or_recover().ps_map[&hps].back_color(Prim::Char), 0x00FF_FFFF);
        // The pairs: (0, 0) asks for the default, a query tells (0, 0), and
        // the shear's (0, 1).
        for (set, query, told) in [(509, 429, (0, 0)), (514, 434, (0, 1))] {
            put_points(&l, PT, &[(3, 2)]);
            assert_eq!(gpi(&l, set, &[hps, PT]), 1);
            put_points(&l, PT, &[(0, 0)]);
            assert_eq!(gpi(&l, set, &[hps, PT]), 1, "{set}");
            put_points(&l, PT, &[(9, 9)]);
            assert_eq!(gpi(&l, query, &[hps, PT]), 1);
            assert_eq!((l.guest_read::<i32>(PT).unwrap(), l.guest_read::<i32>(PT + 4).unwrap()), told);
        }
    }

    /// Save and restore, the marker's and the pattern set's fields.
    #[test]
    fn every_attribute_of_a_bundle_is_kept() {
        let (l, _, hps) = setup();
        l.guest_write::<u16>(BUN + 14, 5).unwrap();
        put_points(&l, BUN + 16, &[(8 * ONE, 9 * ONE)]);
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_MARKER, MBB_SYMBOL | MBB_BOX, 0, BUN]), 1);
        assert_eq!(gpi(&l, SAVE_PS, &[hps]), 1);
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_MARKER, MBB_SYMBOL | MBB_BOX, MBB_SYMBOL | MBB_BOX, 0]), 1);
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, PRIM_MARKER, MBB_SYMBOL | MBB_BOX, BUN]), MBB_SYMBOL | MBB_BOX);
        assert_eq!(gpi(&l, RESTORE_PS, &[hps, 1]), 1);
        assert_eq!(gpi(&l, QUERY_ATTRS, &[hps, PRIM_MARKER, MBB_SYMBOL | MBB_BOX, BUN]), 0);
        assert_eq!(l.guest_read::<u16>(BUN + 14).unwrap(), 5);
        assert_eq!(l.guest_read::<i32>(BUN + 20).unwrap(), 9 * ONE);
        // Sets nobody has.
        l.guest_write::<u16>(BUN + 12, 7).unwrap();
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_MARKER, MBB_SET, 0, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_INV_MARKER_SET_ATTR);
        assert_eq!(gpi(&l, SET_ATTRS, &[hps, PRIM_AREA, ABB_SET, 0, BUN]), 0);
        assert_eq!(last_error(&l), PMERR_INV_PATTERN_SET_ATTR);
    }
}
