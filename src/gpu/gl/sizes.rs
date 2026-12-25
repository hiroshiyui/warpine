// SPDX-License-Identifier: GPL-3.0-or-later

//! How much data OpenGL's calls name (OpenGL 1.1 specification), by the
//! same rules on both sides of the link.

use super::tables::o;
use super::{Call, Len, Param, Ty};

/// The most one piece of data may have: 256 MB.
pub const MAX_DATA: usize = 256 << 20;

pub const BITMAP: u32 = 0x1A00;
const COLOR_INDEX: u32 = 0x1900;

/// How many values `name` (a `pname`, or a state variable) has; 1 for one
/// that is not known.
pub fn of_name(name: u32) -> usize {
    match name {
        // Matrices, and their transposes.
        0x0BA6..=0x0BA8 | 0x84E3..=0x84E6 => 16,
        // GL_CURRENT_COLOR, _TEXTURE_COORDS, _RASTER_COLOR, _RASTER_TEXTURE_COORDS, _RASTER_POSITION
        0x0B00 | 0x0B03 | 0x0B04 | 0x0B06 | 0x0B07
        // GL_LIGHT_MODEL_AMBIENT, GL_FOG_COLOR, GL_ACCUM_CLEAR_VALUE, GL_VIEWPORT, GL_SCISSOR_BOX
        | 0x0B53 | 0x0B66 | 0x0B80 | 0x0BA2 | 0x0C10
        // GL_COLOR_CLEAR_VALUE, GL_COLOR_WRITEMASK, GL_MAP2_GRID_DOMAIN, GL_BLEND_COLOR
        | 0x0C22 | 0x0C23 | 0x0DD2 | 0x8005
        // GL_AMBIENT, _DIFFUSE, _SPECULAR, _POSITION, GL_EMISSION, GL_AMBIENT_AND_DIFFUSE
        | 0x1200..=0x1203 | 0x1600 | 0x1602
        // GL_TEXTURE_BORDER_COLOR, GL_TEXTURE_ENV_COLOR, GL_OBJECT_PLANE, GL_EYE_PLANE
        | 0x1004 | 0x2201 | 0x2501 | 0x2502 => 4,
        // GL_CURRENT_NORMAL, GL_SPOT_DIRECTION, GL_COLOR_INDEXES
        0x0B02 | 0x1204 | 0x1603 => 3,
        // GL_POINT_SIZE_RANGE, GL_LINE_WIDTH_RANGE, GL_POLYGON_MODE, GL_DEPTH_RANGE, GL_MAX_VIEWPORT_DIMS,
        // GL_MAP1_GRID_DOMAIN, GL_MAP2_GRID_SEGMENTS, GL_ALIASED_*_RANGE
        0x0B12 | 0x0B22 | 0x0B40 | 0x0B70 | 0x0D3A | 0x0DD0 | 0x0DD3 | 0x846D | 0x846E => 2,
        _ => 1,
    }
}

/// The values of one pel of `format`.
pub fn components(format: u32) -> Option<usize> {
    Some(match format {
        // GL_COLOR_INDEX, _STENCIL_INDEX, _DEPTH_COMPONENT, _RED, _GREEN, _BLUE, _ALPHA; _LUMINANCE
        0x1900..=0x1906 | 0x1909 => 1,
        0x190A => 2,
        // GL_RGB, GL_BGR
        0x1907 | 0x80E0 => 3,
        // GL_RGBA, GL_BGRA, GL_ABGR_EXT
        0x1908 | 0x80E1 | 0x8000 => 4,
        _ => return None,
    })
}

/// The bytes of a value of `ty`, an enumerant (not [`BITMAP`]).
pub fn type_size(ty: u32) -> Option<usize> {
    Some(match ty {
        0x1400 | 0x1401 => 1,
        0x1402 | 0x1403 => 2,
        0x1404..=0x1406 => 4,
        0x140A => 8,
        _ => return None,
    })
}

/// The bytes of one row of `width` pels, tightly packed.
pub fn row(format: u32, ty: u32, width: usize) -> Option<usize> {
    if ty == BITMAP { return matches!(format, COLOR_INDEX | 0x1901).then(|| width.div_ceil(8)); }
    width.checked_mul(components(format)?)?.checked_mul(type_size(ty).filter(|&s| s < 8)?)
}

/// The bytes of a picture, tightly packed; `None` for a format or type
/// OpenGL 1.1 does not have, or one too large.
pub fn image(format: u32, ty: u32, width: usize, height: usize) -> Option<usize> {
    row(format, ty, width)?.checked_mul(height).filter(|&n| n <= MAX_DATA)
}

/// The values of a control point of an evaluator's `target`.
pub fn control_point(target: u32) -> Option<usize> {
    // The two-dimensional ones are 0x20 further.
    Some(match target & !0x20 {
        0x0D90 | 0x0D98 | 0x0D96 => 4,
        0x0D91 | 0x0D93 => 1,
        0x0D94 => 2,
        0x0D92 | 0x0D95 | 0x0D97 => 3,
        _ => return None,
    })
}

/// The bytes of `n` names of lists of `ty`.
pub fn lists(n: usize, ty: u32) -> Option<usize> {
    let each = match ty { 0x1407 => 2, 0x1408 => 3, 0x1409 => 4, 0x140A => return None, _ => type_size(ty)? };
    n.checked_mul(each)
}

/// Whether a picture may be left out: a bitmap that only moves on, or a
/// texture whose pels come later. `args`: the call's.
pub fn may_be_null(ordinal: u32, args: &[u64]) -> bool {
    let is_empty = || args.iter().take(2).any(|&a| count(a) == 0);
    matches!(ordinal, o::glTexImage1D | o::glTexImage2D) || ordinal == o::glBitmap && is_empty()
}

/// Whether the strides of an evaluator's points say that they are tightly
/// packed, as [`bytes`] reckons them. True for every other call.
pub fn are_points_tight(ordinal: u32, args: &[u64]) -> bool {
    let is = |stride: usize, n: Option<usize>| n.is_some() && args.get(stride).map(|&a| count(a)) == n;
    let point = args.first().and_then(|&t| control_point(t as u32));
    match ordinal {
        o::glMap1f | o::glMap1d => is(3, point),
        o::glMap2f | o::glMap2d => is(7, point) && is(3, point.zip(args.get(8)).and_then(|(n, &order)| n.checked_mul(count(order)))),
        _ => true,
    }
}

/// Whether `glEnable` takes `name`: OpenGL 1.1's, and those of the
/// extensions offered. A driver may take more, among them arrays, whose
/// memory only `gl::wire::Draw` may name.
pub fn can_be_enabled(name: u32) -> bool {
    matches!(name,
        // GL_POINT_SMOOTH, GL_LINE_SMOOTH, _STIPPLE, GL_POLYGON_SMOOTH, _STIPPLE, GL_CULL_FACE
        0x0B10 | 0x0B20 | 0x0B24 | 0x0B41 | 0x0B42 | 0x0B44
        // GL_LIGHTING, GL_COLOR_MATERIAL, GL_FOG, GL_DEPTH_TEST, GL_STENCIL_TEST, GL_NORMALIZE
        | 0x0B50 | 0x0B57 | 0x0B60 | 0x0B71 | 0x0B90 | 0x0BA1
        // GL_ALPHA_TEST, GL_DITHER, GL_BLEND, GL_INDEX_LOGIC_OP, GL_COLOR_LOGIC_OP, GL_SCISSOR_TEST
        | 0x0BC0 | 0x0BD0 | 0x0BE2 | 0x0BF1 | 0x0BF2 | 0x0C11
        // GL_TEXTURE_GEN_*, GL_AUTO_NORMAL, GL_MAP1_*, GL_MAP2_*, GL_TEXTURE_1D, _2D
        | 0x0C60..=0x0C63 | 0x0D80 | 0x0D90..=0x0D98 | 0x0DB0..=0x0DB8 | 0x0DE0 | 0x0DE1
        // GL_POLYGON_OFFSET_*, GL_CLIP_PLANE*, GL_LIGHT*, GL_RESCALE_NORMAL, GL_TEXTURE_CUBE_MAP
        | 0x2A01 | 0x2A02 | 0x8037 | 0x3000..=0x3007 | 0x4000..=0x4007 | 0x803A | 0x8513)
}

/// A count or size among the arguments; a negative one is an error the
/// driver tells of, and names nothing.
pub fn count(a: u64) -> usize { usize::try_from(a as u32 as i32).unwrap_or(0) }

/// The bytes of the data argument `i` of `call` names, sent as [`super`]
/// says: pictures and evaluators' points tightly packed.
pub fn bytes(call: &Call, i: usize, args: &[u64]) -> Option<usize> {
    let (ty, len) = match call.params.get(i)? { Param::In(ty, len) | Param::Out(ty, len) => (*ty, *len), Param::Value(_) | Param::Address => return None };
    let n = match len {
        Len::Const(n) => usize::from(n),
        Len::Arg(a) => count(*args.get(a)?),
        Len::Name(a) => of_name(*args.get(a)? as u32),
        Len::Rule => return by_rule(call.ordinal, ty, args),
        // (OpenGL ES' alone: `gles::sizes`.)
        Len::Times(..) | Len::Bytes(_) | Len::Text | Len::TextOf(_) | Len::Few => return None,
    };
    n.checked_mul(ty.size()).filter(|&n| n <= MAX_DATA)
}

fn by_rule(ordinal: u32, ty: Ty, a: &[u64]) -> Option<usize> {
    let e = |i: usize| a.get(i).map(|&v| v as u32);
    let n = |i: usize| a.get(i).map(|&v| count(v));
    match ordinal {
        o::glBitmap => image(COLOR_INDEX, BITMAP, n(0)?, n(1)?),
        o::glPolygonStipple | o::glGetPolygonStipple => image(COLOR_INDEX, BITMAP, 32, 32),
        o::glDrawPixels => image(e(2)?, e(3)?, n(0)?, n(1)?),
        o::glReadPixels => image(e(4)?, e(5)?, n(2)?, n(3)?),
        o::glTexImage1D => image(e(5)?, e(6)?, n(3)?, 1),
        o::glTexImage2D => image(e(6)?, e(7)?, n(3)?, n(4)?),
        o::glTexSubImage1D => image(e(4)?, e(5)?, n(3)?, 1),
        o::glTexSubImage2D => image(e(6)?, e(7)?, n(4)?, n(5)?),
        o::glCallLists => lists(n(0)?, e(1)?),
        o::glMap1f | o::glMap1d => control_point(e(0)?)?.checked_mul(n(4)?)?.checked_mul(ty.size()),
        o::glMap2f | o::glMap2d => control_point(e(0)?)?.checked_mul(n(4)?)?.checked_mul(n(8)?)?.checked_mul(ty.size()),
        _ => None,
    }.filter(|&n| n <= MAX_DATA)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::call;

    #[test]
    fn data_is_as_long_as_opengl_says() {
        const UBYTE: u64 = 0x1401;
        let of = |ordinal, i, args: &[u64]| bytes(call(ordinal).unwrap().1, i, args);
        assert_eq!(of(o::glVertex3fv, 0, &[0]), Some(12));
        assert_eq!(of(o::glDeleteTextures, 1, &[5, 0]), Some(20));
        assert_eq!(of(o::glDeleteTextures, 1, &[-5i64 as u64, 0]), Some(0), "the driver's to refuse");
        assert_eq!(of(o::glLightfv, 2, &[0x4000, 0x1203, 0]), Some(16));
        assert_eq!(of(o::glLightfv, 2, &[0x4000, 0x1206, 0]), Some(4), "GL_SPOT_CUTOFF");
        assert_eq!(of(o::glGetDoublev, 1, &[0x0BA6, 0]), Some(128));
        assert_eq!(of(o::glTexImage2D, 8, &[0, 0, 3, 5, 7, 0, 0x1907, UBYTE, 0]), Some(105));
        assert_eq!(of(o::glDrawPixels, 4, &[9, 2, 0x1900, u64::from(BITMAP), 0]), Some(4), "two bytes a row");
        assert_eq!(of(o::glDrawPixels, 4, &[9, 2, 0x1907, u64::from(BITMAP), 0]), None, "bits are indices");
        assert_eq!(of(o::glReadPixels, 6, &[0, 0, 1 << 20, 1 << 20, 0x1908, UBYTE, 0]), None, "too large");
        assert_eq!(of(o::glMap2f, 9, &[0x0DB8, 0, 0, 0, 4, 0, 0, 0, 3, 0]), Some(4 * 4 * 3 * 4), "GL_MAP2_VERTEX_4");
        assert_eq!(of(o::glCallLists, 2, &[3, 0x1408, 0]), Some(9), "GL_3_BYTES");
        assert_eq!(of(o::glGetTexImage, 4, &[0; 5]), None, "the server's to tell");
    }

    /// Every length the tables leave to a rule has one, but for those the
    /// two sides tell by hand.
    #[test]
    fn every_length_has_a_rule() {
        let by_hand = ["Pointer", "glInterleavedArrays", "glDrawElements", "glGetMap", "glGetPixelMap", "glGetTexImage"];
        for c in &super::super::tables::CALLS {
            let Some(i) = c.params.iter().position(|p| matches!(p, Param::In(_, Len::Rule) | Param::Out(_, Len::Rule))) else { continue };
            if by_hand.iter().any(|h| c.name.contains(h)) { continue; }
            // A format, a type or a target wherever one may be.
            let tried = [[0x1900, 0x1401], [0x1401, 0x1900], [0x0D91, 1], [1, 0x1401]];
            let found = tried.iter().any(|[even, odd]| {
                let args: Vec<u64> = (0..10).map(|k| if k % 2 == 0 { *even } else { *odd }).collect();
                bytes(c, i, &args).is_some()
            });
            assert!(found, "{}", c.name);
        }
    }
}
