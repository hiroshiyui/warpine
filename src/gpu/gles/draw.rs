// SPDX-License-Identifier: GPL-3.0-or-later

//! A draw, with what it reaches of the program's memory: vertex arrays and
//! indices that are in no buffer. The server checks that all of it came
//! along, since the driver reads it by addresses.

use super::super::gl::wire::{Data, Message, Reader};
use super::pixels::value_size;

/// The most vertex attributes a draw brings.
pub const MOST_ATTRIBUTES: usize = 32;

/// How a vertex attribute lies in memory (`glVertexAttribPointer`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Layout {
    pub size: u32,
    pub ty: u32,
    pub is_normalized: bool,
    /// Whether it stays an integer in the shader (`glVertexAttribIPointer`).
    pub is_integer: bool,
    /// As the program gave it.
    pub stride: u32,
}

impl Layout {
    /// The bytes of one element; `None` for a layout OpenGL ES does not
    /// have.
    pub fn element(&self) -> Option<usize> {
        let n = match self.size { 1..=4 => self.size as usize, _ => return None };
        match self.ty {
            // GL_INT_2_10_10_10_REV, GL_UNSIGNED_INT_2_10_10_10_REV
            0x8D9F | 0x8368 => (n == 4 && !self.is_integer).then_some(4),
            // GL_FIXED
            0x140C => (!self.is_integer).then_some(4 * n),
            ty => {
                if self.is_integer && !matches!(ty, 0x1400..=0x1405) { return None; }
                Some(value_size(ty)? * n)
            }
        }
    }
}

/// Where a draw's indices are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Indices<T> {
    /// It has none: `glDrawArrays`.
    None,
    Here(T),
    /// In the bound buffer, from this offset on.
    Buffer(u64),
}

/// What is drawn: `glDrawElementsInstancedBaseVertex`' arguments, or
/// another draw's with fewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Head {
    pub mode: u32,
    /// The first vertex, of a draw without indices.
    pub first: i32,
    pub count: i32,
    pub instances: Option<i32>,
    pub base: Option<i32>,
    /// The indices' type.
    pub ty: u32,
}

/// An attribute's elements from `first` on, tightly packed.
#[derive(Debug, PartialEq, Eq)]
pub struct Array {
    pub index: u32,
    pub layout: Layout,
    pub first: u32,
    pub data: Data,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Draw {
    pub head: Head,
    pub indices: Indices<Data>,
    pub arrays: Vec<Array>,
}

/// The bytes of an index of `ty`.
pub fn index_size(ty: u32) -> Option<usize> { match ty { 0x1401 => Some(1), 0x1403 => Some(2), 0x1405 => Some(4), _ => None } }

/// The least and the greatest of the indices of `ty` in `bytes`; `None`
/// when there is none. `restarts`: whether the greatest there can be begins
/// a primitive anew and names no vertex.
pub fn range(bytes: &[u8], ty: u32, restarts: bool) -> Option<(u32, u32)> {
    fn of(all: impl Iterator<Item = u32>, skipped: Option<u32>) -> Option<(u32, u32)> {
        let (lo, hi) = all.filter(|i| Some(*i) != skipped).fold((u32::MAX, 0), |(lo, hi), i| (lo.min(i), hi.max(i)));
        (lo <= hi).then_some((lo, hi))
    }
    match index_size(ty)? {
        1 => of(bytes.iter().map(|&b| b.into()), restarts.then_some(0xFF)),
        2 => of(bytes.as_chunks().0.iter().map(|b| u16::from_le_bytes(*b).into()), restarts.then_some(0xFFFF)),
        _ => of(bytes.as_chunks().0.iter().map(|b| u32::from_le_bytes(*b)), restarts.then_some(u32::MAX)),
    }
}

/// The elements a draw takes of an attribute: the first and how many.
/// `indices`: the least and greatest index of a draw that has some;
/// `divisor`: how many instances share an element, 0 for one each vertex.
/// `None`: it takes none, or from below 0.
pub fn reach(head: &Head, indices: Option<(u32, u32)>, divisor: u32) -> Option<(u32, u32)> {
    if divisor != 0 {
        let n = u32::try_from(head.instances.unwrap_or(1)).ok()?.div_ceil(divisor);
        return (n > 0).then_some((0, n));
    }
    let (first, last) = match indices {
        Some((lo, hi)) => {
            let base = i64::from(head.base.unwrap_or(0));
            (i64::from(lo) + base, i64::from(hi) + base)
        }
        None => (i64::from(head.first), i64::from(head.first) + i64::from(head.count) - 1),
    };
    let (first, last) = (u32::try_from(first).ok()?, u32::try_from(last).ok()?);
    if first > last { return None; }
    Some((first, (last - first).checked_add(1)?))
}

impl Draw {
    /// `arrays`: each attribute's index, layout and first element, and its
    /// data.
    pub fn message(head: &Head, indices: Indices<&[u8]>, arrays: &[(u32, Layout, u32, Vec<u8>)]) -> Message {
        let of = |v: Option<i32>| [u32::from(v.is_some()), v.unwrap_or(0) as u32];
        let ([is_instanced, instances], [has_base, base]) = (of(head.instances), of(head.base));
        let mut m = super::words(super::own::DRAW, &[head.mode, head.first as u32, head.count as u32, is_instanced, instances, has_base, base, head.ty]);
        match indices {
            Indices::None => m.word(0),
            Indices::Here(data) => { m.word(1); m.data(Some(data)); }
            Indices::Buffer(at) => { m.word(2); m.long(at); }
        }
        m.word(arrays.len() as u32);
        for (index, l, first, data) in arrays {
            for w in [*index, l.size, l.ty, u32::from(l.is_normalized), u32::from(l.is_integer), l.stride, *first] { m.word(w); }
            m.data(Some(data));
        }
        m
    }

    /// `None` unless it is whole: as many indices as are drawn, and each
    /// attribute once and of whole elements.
    pub fn read(r: &mut Reader) -> Option<Draw> {
        let mut w = [0; 8];
        for w in &mut w { *w = r.word()?; }
        let [mode, first, count, is_instanced, instances, has_base, base, ty] = w;
        let head = Head { mode, first: first as i32, count: count as i32, instances: (is_instanced != 0).then_some(instances as i32), base: (has_base != 0).then_some(base as i32), ty };
        let indices = match r.word()? {
            0 => Indices::None,
            1 => {
                let data = r.data(0)??;
                if data.len != usize::try_from(head.count).unwrap_or(0).checked_mul(index_size(ty)?)? { return None; }
                Indices::Here(data)
            }
            2 => Indices::Buffer(r.long()?),
            _ => return None,
        };
        let n = r.word()? as usize;
        if n > MOST_ATTRIBUTES { return None; }
        let mut arrays: Vec<Array> = Vec::new();
        for _ in 0..n {
            let mut w = [0; 7];
            for w in &mut w { *w = r.word()?; }
            let [index, size, ty, is_normalized, is_integer, stride, first] = w;
            let layout = Layout { size, ty, is_normalized: is_normalized != 0, is_integer: is_integer != 0, stride };
            let data = r.data(0)??;
            if !data.len.is_multiple_of(layout.element()?) || arrays.iter().any(|a| a.index == index) || i32::try_from(stride).is_err() { return None; }
            arrays.push(Array { index, layout, first, data });
        }
        r.is_done().then_some(Draw { head, indices, arrays })
    }
}

impl Array {
    /// Whether it has these elements: the first and how many.
    pub fn has(&self, (first, n): (u32, u32)) -> bool {
        let there = self.layout.element().map_or(0, |e| self.data.len / e) as u64;
        first >= self.first && u64::from(first) + u64::from(n) <= u64::from(self.first) + there
    }

    /// Where element 0 would be, had it come along: what the driver, which
    /// reckons from there, is told.
    pub fn origin(&self) -> u64 {
        self.data.address().wrapping_sub(u64::from(self.first).wrapping_mul(self.layout.element().unwrap_or(0) as u64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::gl::{own, wire, BASE};

    const FLOAT: u32 = 0x1406;
    const HEAD: Head = Head { mode: 4, first: 0, count: 3, instances: None, base: None, ty: 0x1403 };

    fn through(m: Message) -> Option<Draw> {
        let mut parts: Vec<_> = m.parts().collect();
        let (_, last) = parts.pop().unwrap();
        let mut pending = Vec::new();
        for (ordinal, part) in parts {
            assert_eq!(ordinal, BASE + own::UPLOAD);
            wire::upload(&mut pending, &part)?;
        }
        Draw::read(&mut Reader::new(&last, &pending))
    }

    #[test]
    fn a_draw_comes_back_as_it_was() {
        let layout = Layout { size: 3, ty: FLOAT, is_normalized: false, is_integer: false, stride: 20 };
        let head = Head { instances: Some(7), base: Some(-2), ..HEAD };
        let d = through(Draw::message(&head, Indices::Here(&[5, 0, 6, 0, 7, 0]), &[(2, layout, 3, vec![1; 36])])).unwrap();
        assert_eq!((d.head, d.arrays[0].index, d.arrays[0].layout, d.arrays[0].first, d.arrays[0].data.len), (head, 2, layout, 3, 36));
        assert!(matches!(&d.indices, Indices::Here(i) if i.bytes() == [5, 0, 6, 0, 7, 0]));
        assert_eq!(through(Draw::message(&HEAD, Indices::Buffer(1 << 33), &[])).unwrap().indices, Indices::Buffer(1 << 33));
        let bad = |head: &Head, indices: &[u8], arrays: &[(u32, Layout, u32, Vec<u8>)]| through(Draw::message(head, Indices::Here(indices), arrays)).is_none();
        assert!(bad(&HEAD, &[5, 0, 6, 0], &[]), "an index too few");
        assert!(bad(&Head { ty: FLOAT, ..HEAD }, &[0; 12], &[]), "indices of floats");
        assert!(bad(&HEAD, &[0; 6], &[(2, layout, 0, vec![1; 35])]), "a part of an element");
        assert!(bad(&HEAD, &[0; 6], &[(2, layout, 0, vec![]), (2, layout, 0, vec![])]), "one twice");
        assert!(bad(&HEAD, &[0; 6], &[(2, Layout { size: 5, ..layout }, 0, vec![])]));
    }

    #[test]
    fn what_a_draw_reaches() {
        assert_eq!(reach(&Head { first: 5, ..HEAD }, None, 0), Some((5, 3)));
        assert_eq!(reach(&Head { first: -1, ..HEAD }, None, 0), None);
        assert_eq!(reach(&Head { count: 0, ..HEAD }, None, 0), None);
        assert_eq!(reach(&Head { first: i32::MAX, count: i32::MAX, ..HEAD }, None, 0), Some((i32::MAX as u32, i32::MAX as u32)));
        assert_eq!(reach(&Head { base: Some(-4), ..HEAD }, Some((4, 9)), 0), Some((0, 6)));
        assert_eq!(reach(&Head { base: Some(-5), ..HEAD }, Some((4, 9)), 0), None, "below 0");
        assert_eq!(reach(&HEAD, Some((0, u32::MAX)), 0), None, "more than can be counted");
        assert_eq!(reach(&Head { instances: Some(7), ..HEAD }, Some((4, 9)), 3), Some((0, 3)));
        assert_eq!(reach(&HEAD, None, 3), Some((0, 1)));
    }

    #[test]
    fn a_restart_is_no_vertex() {
        assert_eq!(range(&[3, 0xFF, 1], 0x1401, true), Some((1, 3)));
        assert_eq!(range(&[3, 0xFF, 1], 0x1401, false), Some((1, 0xFF)));
        assert_eq!((range(&[0xFF; 4], 0x1405, true), range(&[], 0x1403, false), range(&[1], FLOAT, false)), (None, None, None));
        assert_eq!(range(&[1, 2, 0, 1], 0x1403, true), Some((0x100, 0x201)));
    }

    /// The driver is told of no element that did not come along.
    #[test]
    fn an_array_has_its_elements_and_no_more() {
        let layout = Layout { size: 2, ty: FLOAT, ..Layout::default() };
        let a = Array { index: 0, layout, first: 10, data: Data::zeros(24, 0) };
        assert!(a.has((10, 3)) && a.has((12, 1)));
        assert!(!a.has((9, 1)) && !a.has((10, 4)) && !a.has((u32::MAX, u32::MAX)));
        assert_eq!(a.origin().wrapping_add(80), a.data.address());
    }

    #[test]
    fn layouts_are_opengl_es_own() {
        let of = |size, ty, is_integer| Layout { size, ty, is_integer, ..Layout::default() }.element();
        assert_eq!([of(3, 0x1401, false), of(4, 0x8D9F, false), of(2, 0x140C, false), of(3, 0x140B, false), of(4, 0x1405, true)], [Some(3), Some(4), Some(8), Some(6), Some(16)]);
        assert_eq!([of(3, 0x8D9F, false), of(4, FLOAT, true), of(0, FLOAT, false), of(4, 0x140A, false)], [None; 4]);
    }
}
