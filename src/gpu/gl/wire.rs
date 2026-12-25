// SPDX-License-Identifier: GPL-3.0-or-later

//! What is in OpenGL's messages: values as 32-bit words (a double as two),
//! and data as its length, its bytes and as many zeros as fill the last
//! word. Data that is long goes before its call in parts
//! ([`own::UPLOAD`]), so that no message is longer than the link takes.

use super::tables::o;
use super::{own, sizes, Call, Param, Ty, BASE};

/// Data's length, for a null pointer and for data that went before.
const NULL: u32 = u32::MAX;
const UPLOADED: u32 = u32::MAX - 1;
/// The longest message with data in it, and the parts of the data that would
/// make it longer.
const PIECE: usize = 256 * 1024;
/// The bytes one call's data may have in all.
const MAX_PENDING: usize = 2 * super::sizes::MAX_DATA;
/// How many of the outputs' bytes an answer has, after their number.
pub const ANSWER: usize = 512 * 1024;

/// A message under way.
pub struct Message {
    ordinal: u32,
    bytes: Vec<u8>,
    before: Vec<Vec<u8>>,
}

impl Message {
    /// `ordinal`: a call's, or one of [`own`]'s.
    pub fn new(ordinal: u32) -> Message { Message { ordinal, bytes: Vec::with_capacity(64), before: Vec::new() } }

    /// One of [`own`]'s, whose arguments are words.
    pub fn of_words(ordinal: u32, words: &[u32]) -> Message {
        let mut m = Message::new(ordinal);
        for &w in words { m.word(w); }
        m
    }

    pub fn word(&mut self, w: u32) { self.bytes.extend_from_slice(&w.to_le_bytes()); }

    /// The value `v`, a float by its bits.
    pub fn value(&mut self, ty: Ty, v: u64) {
        if ty.size() == 8 { self.bytes.extend_from_slice(&v.to_le_bytes()) } else { self.word(v as u32) }
    }

    pub fn long(&mut self, v: u64) { self.value(Ty::U64, v); }

    /// `None`: a null pointer.
    pub fn data(&mut self, data: Option<&[u8]>) {
        let Some(data) = data else { return self.word(NULL) };
        if self.bytes.len() + data.len() > PIECE {
            self.word(UPLOADED);
            self.word(data.len() as u32);
            self.before.extend(data.chunks(PIECE).map(<[u8]>::to_vec));
        } else {
            self.word(data.len() as u32);
            self.bytes.extend_from_slice(data);
            self.bytes.resize(self.bytes.len().next_multiple_of(4), 0);
        }
    }

    /// The link's messages: their numbers and arguments, the call's last.
    pub fn parts(self) -> impl Iterator<Item = (u32, Vec<u8>)> {
        self.before.into_iter().map(|d| (BASE + own::UPLOAD, d)).chain([(BASE + self.ordinal, self.bytes)])
    }
}

/// Data as it arrived, where any scalar may lie.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Data {
    words: Vec<u64>,
    pub len: usize,
}

impl Data {
    /// `len` bytes of zeros, with room for `spare` more.
    pub fn zeros(len: usize, spare: usize) -> Data { Data { words: vec![0; (len + spare).div_ceil(8)], len } }
    pub fn bytes(&self) -> &[u8] { &bytemuck::cast_slice(&self.words)[..self.len] }
    pub fn bytes_mut(&mut self) -> &mut [u8] { &mut bytemuck::cast_slice_mut(&mut self.words)[..self.len] }
    pub fn address(&self) -> u64 { self.words.as_ptr().expose_provenance() as u64 }
    pub fn address_mut(&mut self) -> u64 { self.words.as_mut_ptr().expose_provenance() as u64 }
}

/// The arguments of [`super::own::PUT`]: the context, the window, the size,
/// and as many pels.
pub fn picture(r: &mut Reader) -> Option<([u32; 4], Data)> {
    let mut head = [0; 4];
    for w in &mut head { *w = r.word()?; }
    let pels = r.data(0)??;
    let len = u64::from(head[2]).checked_mul(u64::from(head[3]))?.checked_mul(4)?;
    (r.is_done() && pels.len as u64 == len).then_some((head, pels))
}

/// Reads a message's arguments; `None` wherever it is no such message.
pub struct Reader<'a> {
    bytes: &'a [u8],
    /// What went before it.
    pending: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8], pending: &'a [u8]) -> Reader<'a> { Reader { bytes, pending } }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.bytes.split_at_checked(n)?;
        self.bytes = rest;
        Some(taken)
    }

    pub fn word(&mut self) -> Option<u32> { self.take(4)?.try_into().ok().map(u32::from_le_bytes) }

    pub fn words<const N: usize>(&mut self) -> Option<[u32; N]> {
        let mut words = [0; N];
        for w in &mut words { *w = self.word()?; }
        self.is_done().then_some(words)
    }

    pub fn value(&mut self, ty: Ty) -> Option<u64> {
        if ty.size() == 8 { self.take(8)?.try_into().ok().map(u64::from_le_bytes) } else { self.word().map(u64::from) }
    }

    pub fn long(&mut self) -> Option<u64> { self.value(Ty::U64) }

    /// `Some(None)`: a null pointer. `spare`: how many zeros follow it.
    pub fn data(&mut self, spare: usize) -> Option<Option<Data>> {
        let from = match self.word()? {
            NULL => return Some(None),
            UPLOADED => {
                let n = self.word()? as usize;
                let (taken, rest) = self.pending.split_at_checked(n)?;
                self.pending = rest;
                taken
            }
            n => {
                let n = n as usize;
                let taken = self.take(n)?;
                self.take(n.next_multiple_of(4) - n)?;
                taken
            }
        };
        let mut data = Data::zeros(from.len(), spare);
        data.bytes_mut().copy_from_slice(from);
        Some(Some(data))
    }

    /// Whether all of it was read.
    pub fn is_done(&self) -> bool { self.bytes.is_empty() && self.pending.is_empty() }
}

/// Zeros after a call's data: more than any parameter list has, for one the
/// driver knows and the tables do not.
pub const SPARE: usize = 128;

/// The arguments of `c`, each pointer to data null or to as much as the
/// call reads there, and that data. `None` too for a call the program's side
/// answers itself, and for what the driver must not be told: a picture that
/// is needed and not there, an evaluator's strides that reach past its
/// points, an array enabled as if it were a capability.
pub fn arguments(c: &Call, r: &mut Reader) -> Option<(Vec<u64>, Vec<Data>)> {
    if matches!(c.ordinal, o::glDrawArrays | o::glDrawElements | o::glArrayElement | o::glInterleavedArrays | o::glGetPointerv | o::glPushClientAttrib
        | o::glPopClientAttrib | o::glEnableClientState | o::glDisableClientState | o::glPixelStorei | o::glPixelStoref) { return None; }
    // The values first: a length may follow from any of them.
    let mut args = vec![0u64; c.params.len()];
    let mut data = Vec::new();
    for (arg, p) in args.iter_mut().zip(c.params) { if let Param::Value(ty) = p { *arg = r.value(*ty)?; } }
    for (i, p) in c.params.iter().enumerate() {
        let Param::In(..) = p else { continue };
        match r.data(SPARE)? {
            Some(d) if d.len == sizes::bytes(c, i, &args)? => {
                args[i] = d.address();
                data.push(d);
            }
            None if sizes::may_be_null(c.ordinal, &args) => {}
            _ => return None,
        }
    }
    if !sizes::are_points_tight(c.ordinal, &args) { return None; }
    if matches!(c.ordinal, o::glEnable | o::glDisable) && !sizes::can_be_enabled(args[0] as u32) { return None; }
    r.is_done().then_some((args, data))
}

/// Keep a part of the next call's data.
pub fn upload(pending: &mut Vec<u8>, part: &[u8]) -> Option<()> {
    if pending.len() + part.len() > MAX_PENDING { return None; }
    pending.extend_from_slice(part);
    Some(())
}

/// The arrays a vertex may have, as the wire numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind { Vertex, Normal, Color, Index, TexCoord, EdgeFlag }

/// In the order `glArrayElement` gives them: the vertex is last.
pub const KINDS: [Kind; 6] = [Kind::EdgeFlag, Kind::TexCoord, Kind::Color, Kind::Index, Kind::Normal, Kind::Vertex];

/// The bytes of an array's element, if OpenGL has such an array.
pub fn element(kind: Kind, size: u32, ty: u32) -> Option<usize> {
    const UBYTE: u32 = 0x1401;
    const SHORT: u32 = 0x1402;
    const INT: u32 = 0x1404;
    const FLOAT: u32 = 0x1406;
    const DOUBLE: u32 = 0x140A;
    let fits = match kind {
        Kind::Vertex => matches!(size, 2..=4) && matches!(ty, SHORT | INT | FLOAT | DOUBLE),
        Kind::TexCoord => matches!(size, 1..=4) && matches!(ty, SHORT | INT | FLOAT | DOUBLE),
        Kind::Normal => size == 3 && matches!(ty, 0x1400 | SHORT | INT | FLOAT | DOUBLE),
        Kind::Color => matches!(size, 3 | 4) && matches!(ty, 0x1400..=0x1406 | DOUBLE),
        Kind::Index => size == 1 && matches!(ty, UBYTE | SHORT | INT | FLOAT | DOUBLE),
        Kind::EdgeFlag => size == 1 && ty == UBYTE,
    };
    if fits { Some(size as usize * super::sizes::type_size(ty)?) } else { None }
}

/// An array's part that a draw reaches, tightly packed.
pub struct Array {
    pub kind: Kind,
    pub size: u32,
    pub ty: u32,
    pub data: Data,
}

/// [`own::DRAW`]: `vertices` of each array, and which of them are drawn, or
/// all in their order.
pub struct Draw {
    pub mode: u32,
    pub vertices: u32,
    pub indices: Option<Data>,
    pub arrays: Vec<Array>,
}

impl Draw {
    /// `arrays`: the kind, size and type of each, and its data.
    pub fn message(mode: u32, vertices: u32, indices: Option<&[u32]>, arrays: &[(Kind, u32, u32, Vec<u8>)]) -> Message {
        let mut m = Message::of_words(own::DRAW, &[mode, vertices, arrays.len() as u32]);
        m.data(indices.map(bytemuck::cast_slice));
        for (kind, size, ty, data) in arrays {
            for w in [*kind as u32, *size, *ty] { m.word(w); }
            m.data(Some(data));
        }
        m
    }

    /// `None` unless every array is as long as it must be, and every index
    /// one of its vertices.
    pub fn read(r: &mut Reader) -> Option<Draw> {
        let (mode, vertices, n) = (r.word()?, r.word()?, r.word()?);
        let indices = r.data(0)?;
        let is_vertex = |i: &[u8; 4]| u32::from_le_bytes(*i) < vertices;
        if let Some(i) = &indices && !(i.len.is_multiple_of(4) && i.bytes().as_chunks().0.iter().all(is_vertex)) { return None; }
        if i32::try_from(vertices).is_err() || n as usize > KINDS.len() { return None; }
        let mut arrays = Vec::new();
        for _ in 0..n {
            let kind = r.word()?;
            let kind = *KINDS.iter().find(|k| **k as u32 == kind)?;
            let (size, ty) = (r.word()?, r.word()?);
            let data = r.data(0)??;
            if data.len != element(kind, size, ty)?.checked_mul(vertices as usize)? { return None; }
            arrays.push(Array { kind, size, ty, data });
        }
        r.is_done().then_some(Draw { mode, vertices, indices, arrays })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ends of a message: what `write` puts in, `read` gets.
    fn through<T>(m: Message, read: impl FnOnce(&mut Reader) -> Option<T>) -> Option<T> {
        let mut parts: Vec<_> = m.parts().collect();
        let (_, last) = parts.pop().unwrap();
        let mut pending = Vec::new();
        for (ordinal, part) in parts {
            assert!(ordinal == BASE + own::UPLOAD && part.len() <= PIECE);
            upload(&mut pending, &part)?;
        }
        read(&mut Reader::new(&last, &pending))
    }

    #[test]
    fn a_message_comes_back_as_it_was() {
        let long: Vec<u8> = (0..PIECE * 2 + 7).map(|i| i as u8).collect();
        let mut m = Message::new(5);
        m.value(Ty::F64, 1.5f64.to_bits());
        m.data(Some(b"abcde"));
        m.data(Some(&long));
        m.data(None);
        m.data(Some(&long[1..]));
        m.value(Ty::I8, -1i64 as u64);
        through(m, |r| {
            assert_eq!(r.value(Ty::F64), Some(1.5f64.to_bits()));
            assert_eq!(r.data(3)?.unwrap().bytes(), b"abcde");
            assert_eq!(r.data(0)?.unwrap().bytes(), long);
            assert!(!r.is_done() && r.data(0)?.is_none());
            assert_eq!(r.data(0)?.unwrap().bytes(), &long[1..]);
            assert_eq!(r.value(Ty::I8), Some(0xFFFF_FFFF));
            r.is_done().then_some(())
        }).unwrap();
        assert_eq!(Reader::new(&[9, 0, 0, 0, 1], &[]).data(0), None, "longer than what is there");
        assert_eq!(Reader::new(&[0xFE, 0xFF, 0xFF, 0xFF, 4, 0, 0, 0], &[1, 2, 3]).data(0), None);
        assert_eq!(Reader::new(&[1, 0, 0, 0, 7], &[]).data(0), None, "no filling");
    }

    /// However its data is divided, no message is longer than the link takes.
    #[test]
    fn no_message_is_too_long() {
        let part = |kind| (kind, 4, 0x1406, vec![1; 16 * 16_000]);
        let arrays = [Kind::Vertex, Kind::Color, Kind::TexCoord].map(part);
        let draw = || Draw::message(0, 16_000, Some(&[5; 30_000]), &arrays);
        assert!(draw().parts().all(|(_, bytes)| bytes.len() <= 2 * PIECE && bytes.len() <= crate::gpu::proto::MAX_CALL));
        let d = through(draw(), Draw::read).unwrap();
        assert!(d.arrays.iter().all(|a| a.data.bytes() == arrays[0].3) && d.indices.unwrap().len == 120_000);
    }

    /// The driver steps through an evaluator's points by the strides, so
    /// they are part of the length; a bitmap that is not there has no pels.
    #[test]
    fn nothing_reaches_past_its_data() {
        let map1 = |stride: u32, bytes: usize| {
            let mut m = Message::of_words(o::glMap1f, &[0x0D97, 0, 1, stride, 2]);
            m.data(Some(&vec![0; bytes]));
            through(m, |r| arguments(super::super::call(o::glMap1f)?.1, r))
        };
        assert!(map1(3, 24).is_some());
        assert!(map1(1_000_000, 24).is_none() && map1(-3i32 as u32, 24).is_none() && map1(0, 24).is_none());
        let map2 = |u: u32, v: u32| {
            let mut m = Message::of_words(o::glMap2f, &[0x0DB7, 0, 1, u, 2, 0, 1, v, 4]);
            m.data(Some(&[0; 96]));
            through(m, |r| arguments(super::super::call(o::glMap2f)?.1, r))
        };
        assert!(map2(12, 3).is_some());
        assert!(map2(13, 3).is_none() && map2(12, 4).is_none() && map2(3, 12).is_none());
        let bitmap = |w: u32, h: u32| {
            let mut m = Message::of_words(o::glBitmap, &[w, h, 0, 0, 0, 0]);
            m.data(None);
            through(m, |r| arguments(super::super::call(o::glBitmap)?.1, r))
        };
        assert!(bitmap(0, 8).is_some() && bitmap(8, 8).is_none());
    }

    /// A draw that names a vertex it did not send, or fewer of an array
    /// than it has, is no message.
    #[test]
    fn a_draw_has_all_it_reaches() {
        let draw = |vertices, indices: &[u32], size, ty, bytes| {
            through(Draw::message(4, vertices, Some(indices), &[(Kind::Vertex, size, ty, vec![0; bytes])]), Draw::read)
        };
        let d = draw(3, &[2, 1, 0], 3, 0x1406, 36).unwrap();
        assert_eq!((d.mode, d.vertices, d.arrays.len(), d.indices.unwrap().len), (4, 3, 1, 12));
        assert!(draw(3, &[3], 3, 0x1406, 36).is_none(), "an index past the last vertex");
        assert!(draw(3, &[0], 3, 0x1406, 35).is_none() && draw(3, &[0], 5, 0x1406, 60).is_none());
        assert!(draw(3, &[0], 3, 0x1401, 9).is_none(), "vertices of bytes");
        assert!(draw(u32::MAX, &[0], 3, 0x1406, 36).is_none());
    }
}
