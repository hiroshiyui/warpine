// SPDX-License-Identifier: GPL-3.0-or-later

//! What travels on the system message bus (ADR-0166): a message's
//! arguments are one value of one IDL type, described by a [`Type`] (the
//! subset of SOM's TypeCodes the bus carries, ADR-0128) and encoded in
//! CORBA's Common Data Representation (OMG CORBA 2.x, "General Inter-ORB
//! Protocol", "CDR"), little-endian, aligned from the body's start.
//!
//! - **The signature** is the type in Warpine's own compact form ([`encode_type`]):
//!   a tag byte per kind, then its parameters.
//! - **The broker checks** every body against its signature ([`check`])
//!   before forwarding it, so a receiver never decodes a malformed one.
//! - **Bounds.** A type nests at most [`MAX_DEPTH`] deep, a struct or enum
//!   has at most [`MAX_MEMBERS`] members, names are at most [`MAX_NAME`]
//!   bytes; a body is at most [`MAX_BODY`] bytes, so no count in it can
//!   ask for more, and checking it takes at most [`MAX_CHECK_STEPS`] steps
//!   (values with members that take no bytes, `seq<seq<struct{}>>`, would
//!   otherwise cost the broker about 10^9 checks for one message).
//!
//! Shared with the fuzz target `bus_proto` through `#[path]`.

/// The deepest nesting of a type.
pub const MAX_DEPTH: u32 = 32;
/// The most members of one struct or enum.
pub const MAX_MEMBERS: usize = 1024;
/// The longest name in a type (a struct's, a member's).
pub const MAX_NAME: usize = 255;
/// The largest body of one message (ADR-0166: 64 KB per message).
pub const MAX_BODY: usize = 64 * 1024;
/// The most values [`check`] visits in one body: eight per byte, far more
/// than a body of real values needs (each primitive takes a byte or more).
pub const MAX_CHECK_STEPS: usize = 8 * MAX_BODY;

/// An IDL type the bus carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    /// No value (`tk_void`): a call without arguments, a reply without a result.
    Void,
    Boolean,
    Char,
    Octet,
    Short,
    UShort,
    Long,
    ULong,
    Float,
    Double,
    /// A string, at most `bound` bytes (0: unbounded).
    String(u32),
    /// A sequence of the type, at most `bound` elements (0: unbounded).
    Sequence(Box<Type>, u32),
    /// A struct: its name and its members.
    Struct(String, Vec<(String, Type)>),
    /// An enum: its name and its members' names.
    Enum(String, Vec<String>),
}

const TAG_VOID: u8 = 0;
const TAG_BOOLEAN: u8 = 1;
const TAG_CHAR: u8 = 2;
const TAG_OCTET: u8 = 3;
const TAG_SHORT: u8 = 4;
const TAG_USHORT: u8 = 5;
const TAG_LONG: u8 = 6;
const TAG_ULONG: u8 = 7;
const TAG_FLOAT: u8 = 8;
const TAG_DOUBLE: u8 = 9;
const TAG_STRING: u8 = 10;
const TAG_SEQUENCE: u8 = 11;
const TAG_STRUCT: u8 = 12;
const TAG_ENUM: u8 = 13;

/// Append the signature of `t` to `out`.
pub fn encode_type(t: &Type, out: &mut Vec<u8>) {
    let name = |s: &str, out: &mut Vec<u8>| {
        out.push(s.len().min(MAX_NAME) as u8);
        out.extend_from_slice(&s.as_bytes()[..s.len().min(MAX_NAME)]);
    };
    match t {
        Type::Void => out.push(TAG_VOID),
        Type::Boolean => out.push(TAG_BOOLEAN),
        Type::Char => out.push(TAG_CHAR),
        Type::Octet => out.push(TAG_OCTET),
        Type::Short => out.push(TAG_SHORT),
        Type::UShort => out.push(TAG_USHORT),
        Type::Long => out.push(TAG_LONG),
        Type::ULong => out.push(TAG_ULONG),
        Type::Float => out.push(TAG_FLOAT),
        Type::Double => out.push(TAG_DOUBLE),
        Type::String(bound) => { out.push(TAG_STRING); out.extend(bound.to_le_bytes()); }
        Type::Sequence(e, bound) => { out.push(TAG_SEQUENCE); out.extend(bound.to_le_bytes()); encode_type(e, out); }
        Type::Struct(n, members) => {
            out.push(TAG_STRUCT);
            name(n, out);
            out.extend((members.len() as u16).to_le_bytes());
            for (m, t) in members { name(m, out); encode_type(t, out); }
        }
        Type::Enum(n, members) => {
            out.push(TAG_ENUM);
            name(n, out);
            out.extend((members.len() as u16).to_le_bytes());
            for m in members { name(m, out); }
        }
    }
}

/// The type a signature holds, all of it; `None` for one malformed, too
/// deep or too wide, or with bytes left over.
pub fn decode_type(bytes: &[u8]) -> Option<Type> {
    let mut at = 0;
    let t = read_type(bytes, &mut at, 0)?;
    (at == bytes.len()).then_some(t)
}

fn read_type(b: &[u8], at: &mut usize, level: u32) -> Option<Type> {
    if level > MAX_DEPTH { return None; }
    let tag = *b.get(*at)?;
    *at += 1;
    let u32_le = |at: &mut usize| -> Option<u32> {
        let v = u32::from_le_bytes(b.get(*at..*at + 4)?.try_into().ok()?);
        *at += 4;
        Some(v)
    };
    let name = |at: &mut usize| -> Option<String> {
        let len = usize::from(*b.get(*at)?);
        let s = std::str::from_utf8(b.get(*at + 1..*at + 1 + len)?).ok()?.to_string();
        *at += 1 + len;
        Some(s)
    };
    let count = |at: &mut usize| -> Option<usize> {
        let n = usize::from(u16::from_le_bytes(b.get(*at..*at + 2)?.try_into().ok()?));
        *at += 2;
        (n <= MAX_MEMBERS).then_some(n)
    };
    Some(match tag {
        TAG_VOID => Type::Void,
        TAG_BOOLEAN => Type::Boolean,
        TAG_CHAR => Type::Char,
        TAG_OCTET => Type::Octet,
        TAG_SHORT => Type::Short,
        TAG_USHORT => Type::UShort,
        TAG_LONG => Type::Long,
        TAG_ULONG => Type::ULong,
        TAG_FLOAT => Type::Float,
        TAG_DOUBLE => Type::Double,
        TAG_STRING => Type::String(u32_le(at)?),
        TAG_SEQUENCE => {
            let bound = u32_le(at)?;
            Type::Sequence(Box::new(read_type(b, at, level + 1)?), bound)
        }
        TAG_STRUCT => {
            let n = name(at)?;
            let k = count(at)?;
            let mut members = Vec::with_capacity(k.min(64));
            for _ in 0..k { members.push((name(at)?, read_type(b, at, level + 1)?)); }
            Type::Struct(n, members)
        }
        TAG_ENUM => {
            let n = name(at)?;
            let k = count(at)?;
            if k == 0 { return None; }
            let mut members = Vec::with_capacity(k.min(64));
            for _ in 0..k { members.push(name(at)?); }
            Type::Enum(n, members)
        }
        _ => return None,
    })
}

/// A CDR primitive's size and alignment.
fn primitive(t: &Type) -> Option<usize> {
    Some(match t {
        Type::Boolean | Type::Char | Type::Octet => 1,
        Type::Short | Type::UShort => 2,
        Type::Long | Type::ULong | Type::Float | Type::Enum(..) => 4,
        Type::Double => 8,
        _ => return None,
    })
}

/// Whether `body` is one value of `t` in CDR, all of it: every string
/// NUL-terminated within its bound, every sequence within its bound and
/// the body, every boolean 0 or 1, every enum one of its members.
pub fn check(t: &Type, body: &[u8]) -> bool {
    if body.len() > MAX_BODY { return false; }
    let mut at = 0;
    let mut steps = MAX_CHECK_STEPS;
    check_value(t, body, &mut at, 0, &mut steps) && at == body.len()
}

fn align(at: usize, n: usize) -> usize { at.div_ceil(n) * n }

/// Whether a value of `t` takes no bytes at all (void, a struct of such
/// members): a sequence of those holds nothing a count could stand for.
fn takes_no_bytes(t: &Type) -> bool {
    match t {
        Type::Void => true,
        Type::Struct(_, members) => members.iter().all(|(_, m)| takes_no_bytes(m)),
        _ => false,
    }
}

fn check_value(t: &Type, b: &[u8], at: &mut usize, level: u32, steps: &mut usize) -> bool {
    if level > MAX_DEPTH { return false; }
    // Each value visited costs a step; a body that needs more is refused.
    let Some(left) = steps.checked_sub(1) else { return false };
    *steps = left;
    if let Some(n) = primitive(t) {
        let start = align(*at, n);
        let Some(v) = b.get(start..start + n) else { return false };
        let fine = match t {
            Type::Boolean => v[0] <= 1,
            Type::Enum(_, members) => (u32::from_le_bytes(v.try_into().unwrap_or_default()) as usize) < members.len(),
            _ => true,
        };
        *at = start + n;
        return fine;
    }
    match t {
        Type::Void => true,
        Type::String(bound) => {
            let start = align(*at, 4);
            let Some(len) = b.get(start..start + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize) else { return false };
            // The length counts the NUL; the text holds none before it.
            if len == 0 || (*bound != 0 && len - 1 > *bound as usize) { return false; }
            let Some(text) = b.get(start + 4..start + 4 + len) else { return false };
            if text[len - 1] != 0 || text[..len - 1].contains(&0) { return false; }
            *at = start + 4 + len;
            true
        }
        Type::Sequence(e, bound) => {
            let start = align(*at, 4);
            let Some(n) = b.get(start..start + 4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]) as usize) else { return false };
            if *bound != 0 && n > *bound as usize { return false; }
            // Every element takes a byte at least, but one of no bytes: a
            // count the body cannot hold is refused before it is walked.
            if n > b.len() || (n > 0 && takes_no_bytes(e)) { return false; }
            *at = start + 4;
            (0..n).all(|_| check_value(e, b, at, level + 1, steps))
        }
        Type::Struct(_, members) => members.iter().all(|(_, m)| check_value(m, b, at, level + 1, steps)),
        _ => false,
    }
}

/// Writes CDR values, for the host's side of the calls (`bus_api.rs`).
#[derive(Debug, Default)]
pub struct CdrWriter {
    pub bytes: Vec<u8>,
}

impl CdrWriter {
    fn pad(&mut self, n: usize) {
        let to = align(self.bytes.len(), n);
        self.bytes.resize(to, 0);
    }
    pub fn u8(&mut self, v: u8) { self.bytes.push(v); }
    pub fn u16(&mut self, v: u16) { self.pad(2); self.bytes.extend(v.to_le_bytes()); }
    pub fn u32(&mut self, v: u32) { self.pad(4); self.bytes.extend(v.to_le_bytes()); }
    pub fn u64(&mut self, v: u64) { self.pad(8); self.bytes.extend(v.to_le_bytes()); }
    /// A string: its length with the NUL, the bytes, the NUL.
    pub fn string(&mut self, s: &[u8]) {
        self.u32(s.len() as u32 + 1);
        self.bytes.extend_from_slice(s);
        self.bytes.push(0);
    }
}

/// Reads CDR values from a body [`check`] accepted.
#[derive(Debug)]
pub struct CdrReader<'a> {
    bytes: &'a [u8],
    pub at: usize,
}

impl<'a> CdrReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self { CdrReader { bytes, at: 0 } }
    fn take(&mut self, n: usize, al: usize) -> Option<&'a [u8]> {
        let start = align(self.at, al);
        let v = self.bytes.get(start..start + n)?;
        self.at = start + n;
        Some(v)
    }
    pub fn u8(&mut self) -> Option<u8> { self.take(1, 1).map(|v| v[0]) }
    pub fn u16(&mut self) -> Option<u16> { self.take(2, 2).map(|v| u16::from_le_bytes([v[0], v[1]])) }
    pub fn u32(&mut self) -> Option<u32> { self.take(4, 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]])) }
    pub fn u64(&mut self) -> Option<u64> { self.take(8, 8).map(|v| u64::from_le_bytes(v.try_into().unwrap_or_default())) }
    /// A string's bytes, without its NUL.
    pub fn string(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        let text = self.take(len, 1)?;
        text.split_last().map(|(_, s)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point() -> Type {
        Type::Struct("Point".into(), vec![("x".into(), Type::Long), ("name".into(), Type::String(0)),
                                          ("tags".into(), Type::Sequence(Box::new(Type::Short), 4))])
    }

    #[test]
    fn signatures_round_trip_and_bounds_hold() {
        for t in [Type::Void, Type::Double, point(), Type::Enum("Colour".into(), vec!["red".into(), "green".into()])] {
            let mut sig = Vec::new();
            encode_type(&t, &mut sig);
            assert_eq!(decode_type(&sig), Some(t));
        }
        assert_eq!(decode_type(&[TAG_LONG, 0]), None, "bytes left over");
        assert_eq!(decode_type(&[99]), None, "an unknown tag");
        assert_eq!(decode_type(&[TAG_ENUM, 0, 0, 0]), None, "an enum without members");
        let mut deep = vec![];
        for _ in 0..=MAX_DEPTH + 1 { deep.extend([TAG_SEQUENCE, 0, 0, 0, 0]); }
        deep.push(TAG_LONG);
        assert_eq!(decode_type(&deep), None, "too deep");
    }

    #[test]
    fn bodies_are_checked_against_their_type() {
        let mut w = CdrWriter::default();
        w.u32(7);
        w.string(b"origin");
        w.u32(2);
        w.u16(1);
        w.u16(2);
        assert!(check(&point(), &w.bytes));
        let mut r = CdrReader::new(&w.bytes);
        assert_eq!((r.u32(), r.string(), r.u32(), r.u16(), r.u16()), (Some(7), Some(&b"origin"[..]), Some(2), Some(1), Some(2)));
        // Damaged: a short body, a string without its NUL, a sequence past
        // its bound, a count past the body, a boolean of 2, an enum past
        // its members, bytes left over.
        assert!(!check(&point(), &w.bytes[..w.bytes.len() - 1]));
        let mut bad = w.bytes.clone();
        bad[4 + 4 + 6] = b'x';
        assert!(!check(&point(), &bad));
        let mut five = CdrWriter::default();
        five.u32(7);
        five.string(b"o");
        five.u32(5);
        for i in 0..5 { five.u16(i); }
        assert!(!check(&point(), &five.bytes), "past the bound");
        assert!(!check(&Type::Sequence(Box::new(Type::Octet), 0), &u32::MAX.to_le_bytes()));
        assert!(!check(&Type::Boolean, &[2]) && check(&Type::Boolean, &[1]));
        let colour = Type::Enum("C".into(), vec!["a".into()]);
        assert!(check(&colour, &0u32.to_le_bytes()) && !check(&colour, &1u32.to_le_bytes()));
        assert!(!check(&Type::Long, &[0; 5]), "left over");
        assert!(check(&Type::Void, &[]));
        assert!(!check(&Type::Sequence(Box::new(Type::Void), 0), &3u32.to_le_bytes()), "void elements");
    }

    /// A body as large as a message may be, whose elements take no bytes
    /// or many checks each, is refused quickly (review finding 8a).
    #[test]
    fn large_bodies_of_empty_or_wide_values_are_refused_quickly() {
        let empty = Type::Struct("E".into(), vec![]);
        let started = std::time::Instant::now();
        // seq<seq<struct{}>>: 16383 inner sequences each claiming 65535 elements.
        let t = Type::Sequence(Box::new(Type::Sequence(Box::new(empty.clone()), 0)), 0);
        let mut w = CdrWriter::default();
        let inner = (MAX_BODY - 4) / 4;
        w.u32(inner as u32);
        for _ in 0..inner { w.u32(0xFFFF); }
        assert!(w.bytes.len() <= MAX_BODY);
        assert!(!check(&t, &w.bytes), "elements of no bytes");
        // A struct of an octet and 1000 empty structs, 65000 times: one
        // byte each, a thousand checks each.
        let mut members = vec![("o".to_string(), Type::Octet)];
        members.extend((0..1000).map(|i| (format!("e{i}"), empty.clone())));
        let wide = Type::Sequence(Box::new(Type::Struct("W".into(), members)), 0);
        let mut w = CdrWriter::default();
        w.u32(65000);
        w.bytes.resize(4 + 65000, 0);
        assert!(!check(&wide, &w.bytes), "past the step budget");
        assert!(started.elapsed() < std::time::Duration::from_secs(2), "checked in {:?}", started.elapsed());
        // A full body of plain values still passes.
        let mut w = CdrWriter::default();
        w.u32((MAX_BODY - 4) as u32);
        w.bytes.resize(MAX_BODY, 0);
        assert!(check(&Type::Sequence(Box::new(Type::Octet), 0), &w.bytes));
    }
}
