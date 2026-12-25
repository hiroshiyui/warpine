// SPDX-License-Identifier: GPL-3.0-or-later

//! How much data OpenGL ES' calls name (OpenGL ES 3.2 specification), by the
//! same rules on both sides of the link. Pictures: [`super::pixels`]; what a
//! draw reaches: [`super::draw`].

use super::super::gl::sizes::MAX_DATA;
use super::super::gl::{Call, Len, Param, Ty};
use super::tables::o;

/// Room for what the driver alone knows the length of ([`Len::Few`]).
pub const FEW: usize = 4096;

/// How many values `name` (a `pname`, or a buffer to clear) is given.
fn of_name(name: u64) -> usize {
    // GL_TEXTURE_BORDER_COLOR, GL_COLOR
    if matches!(name as u32, 0x1004 | 0x1800) { 4 } else { 1 }
}

/// The count or size that is argument `i`; a negative one is an error the
/// driver tells of, and names nothing. (One of an unsigned type is never
/// that.)
fn count(c: &Call, i: usize, args: &[u64]) -> Option<usize> {
    let v = *args.get(i)?;
    let v = match c.params.get(i)? { Param::Value(Ty::I64) => v as i64, Param::Value(Ty::U32) => i64::from(v as u32), _ => i64::from(v as u32 as i32) };
    Some(usize::try_from(v).unwrap_or(0))
}

/// The bytes of the data argument `i` of `c` names, or the room it has for
/// an output. `None`: a string's, which ends where it ends, one that a rule
/// of its own tells, or too many.
pub fn bytes(c: &Call, i: usize, args: &[u64]) -> Option<usize> {
    let (ty, len) = match c.params.get(i)? { Param::In(ty, len) | Param::Out(ty, len) => (*ty, *len), _ => return None };
    let n = match len {
        Len::Const(n) => usize::from(n),
        Len::Arg(a) => count(c, a, args)?,
        Len::Name(a) => of_name(*args.get(a)?),
        Len::Times(a, each) => count(c, a, args)?.checked_mul(usize::from(each))?,
        Len::Bytes(a) => count(c, a, args)? / ty.size(),
        Len::Few => FEW / ty.size(),
        Len::TextOf(a) if args.get(a).is_some_and(|&n| n as u32 as i32 >= 0) => count(c, a, args)?,
        Len::Text | Len::TextOf(_) | Len::Rule => return None,
    };
    n.checked_mul(ty.size()).filter(|&n| n <= MAX_DATA)
}

/// Whether argument `i` of `c` is a string up to its zero.
pub fn is_text(c: &Call, i: usize, args: &[u64]) -> bool {
    match c.params.get(i) {
        Some(Param::In(_, Len::Text)) => true,
        Some(Param::In(_, Len::TextOf(a))) => args.get(*a).is_some_and(|&n| (n as u32 as i32) < 0),
        _ => false,
    }
}

/// Whether a call's data may be left out: a buffer's that come later, and
/// a label that is taken away.
pub fn may_be_null(ordinal: u32) -> bool { matches!(ordinal, o::glBufferData | o::glObjectLabel) }

/// Whether the outputs are the driver's to count, by looking what it wrote:
/// the call may be made twice.
pub fn is_asked_twice(c: &Call) -> bool { c.name.starts_with("glGet") && c.ordinal != o::glGetDebugMessageLog }

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{call, pixels, tables};

    #[test]
    fn data_is_as_long_as_opengl_es_says() {
        let of = |ordinal, i, args: &[u64]| bytes(call(ordinal).unwrap().1, i, args);
        assert_eq!(of(o::glUniformMatrix4x3fv, 3, &[0, 2, 0, 0]), Some(2 * 12 * 4));
        assert_eq!(of(o::glUniformMatrix4x3fv, 3, &[0, -1i32 as u32 as u64, 0, 0]), Some(0), "the driver's to refuse");
        assert_eq!(of(o::glBufferData, 2, &[0x8892, 1 << 20, 0, 0]), Some(1 << 20));
        assert_eq!(of(o::glBufferData, 2, &[0x8892, 1 << 32, 0, 0]), None, "a size has 64 bits");
        assert_eq!(of(o::glBufferData, 2, &[0x8892, -5i64 as u64, 0, 0]), Some(0));
        assert_eq!(of(o::glClearBufferfv, 2, &[0x1800, 0, 0]), Some(16));
        assert_eq!(of(o::glClearBufferfv, 2, &[0x1801, 0, 0]), Some(4), "GL_DEPTH");
        assert_eq!(of(o::glGetnUniformfv, 3, &[1, 0, 10, 0]), Some(8), "two whole values fit");
        assert_eq!(of(o::glGetShaderInfoLog, 3, &[1, 100, 0, 0]), Some(100));
        assert_eq!(of(o::glGetIntegerv, 1, &[0, 0]), Some(FEW));
        assert_eq!([of(o::glGetDebugMessageLog, 2, &[9, 0]), of(o::glGetDebugMessageLog, 2, &[1 << 31, 0])], [Some(36), None], "never below 0");
        assert_eq!([of(o::glGetVertexAttribIiv, 2, &[0, 0, 0]), of(o::glGetVertexAttribIuiv, 2, &[0, 0, 0])], [Some(16); 2]);
        assert_eq!(of(o::glObjectLabel, 3, &[0, 0, 7, 0]), Some(7));
        let label = call(o::glObjectLabel).unwrap().1;
        assert!(of(o::glObjectLabel, 3, &[0, 0, u64::MAX, 0]).is_none() && is_text(label, 3, &[0, 0, u64::MAX, 0]) && !is_text(label, 3, &[0, 0, 7, 0]));
    }

    /// Every pointer of every call has a length, or its call has code of its
    /// own for a known reason.
    #[test]
    fn every_length_is_known() {
        for c in &tables::CALLS {
            let has_address = c.params.contains(&Param::Address);
            for i in 0..c.params.len() {
                if !matches!(c.params[i], Param::In(..) | Param::Out(..)) { continue; }
                let known = bytes(c, i, &[1; 12]).is_some() || is_text(c, i, &[u64::MAX; 12]);
                assert!(known || has_address || c.name.starts_with("glDraw") || pixels::picture(c.ordinal, &[1; 12]).is_some(), "{} {i}", c.name);
            }
        }
    }
}
