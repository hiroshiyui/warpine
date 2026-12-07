// SPDX-License-Identifier: GPL-3.0-or-later
//
// D-Bus messages (ADR-0171): the wire format of the host's session bus, as
// the D-Bus Specification gives it
// (https://dbus.freedesktop.org/doc/dbus-specification.html, "Message
// Protocol"): a fixed header (endianness, type, flags, version, body
// length, serial), the header fields as an array of (byte, variant), then
// the body, 8-aligned, each value aligned to its type from the message's
// start.
//
// Warpine writes little-endian method calls with the few types it needs;
// it reads any message the specification allows, in either byte order, as
// a tree of `Value`s, within limits (`MAX_MESSAGE`, `MAX_DEPTH`): what it
// reads comes from the host's bus, and is fuzzed (`hostbus_message`).

use std::fmt;

/// The largest message read: the specification allows 128 MiB; a
/// notification's replies are tiny.
pub const MAX_MESSAGE: usize = 4 << 20;
/// How deeply containers nest: the specification's 32 arrays and 32
/// structs together.
pub const MAX_DEPTH: u32 = 64;
/// The fixed header's length, before the header fields' array length.
pub const FIXED_HEADER: usize = 12;

/// Message types.
pub const METHOD_CALL: u8 = 1;
pub const METHOD_RETURN: u8 = 2;
pub const ERROR: u8 = 3;
pub const SIGNAL: u8 = 4;

/// Header field codes.
const FIELD_PATH: u8 = 1;
const FIELD_INTERFACE: u8 = 2;
const FIELD_MEMBER: u8 = 3;
const FIELD_ERROR_NAME: u8 = 4;
const FIELD_REPLY_SERIAL: u8 = 5;
const FIELD_DESTINATION: u8 = 6;
const FIELD_SENDER: u8 = 7;
const FIELD_SIGNATURE: u8 = 8;

const PROTOCOL_VERSION: u8 = 1;
const LITTLE: u8 = b'l';
const BIG: u8 = b'B';

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.0) }
}

impl std::error::Error for Error {}

fn bad<T>(what: &str) -> Result<T, Error> { Err(Error(what.to_string())) }

/// A value read from a message.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    Double(f64),
    Str(String),
    ObjectPath(String),
    Signature(String),
    /// A Unix descriptor's index (`h`); Warpine passes none.
    Fd(u32),
    Array(Vec<Value>),
    Struct(Vec<Value>),
    DictEntry(Box<Value>, Box<Value>),
    Variant(Box<Value>),
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self { Value::Str(s) | Value::ObjectPath(s) | Value::Signature(s) => Some(s), _ => None }
    }
    pub fn as_u32(&self) -> Option<u32> {
        match self { Value::U32(v) => Some(*v), _ => None }
    }
}

/// The alignment of the type starting `sig`.
fn alignment(code: u8) -> usize {
    match code {
        b'y' | b'g' | b'v' => 1,
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b's' | b'o' | b'a' | b'h' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 1,
    }
}

/// The length of the single complete type at the start of `sig`, checked.
pub fn complete_type(sig: &[u8], depth: u32) -> Result<usize, Error> {
    if depth > MAX_DEPTH { return bad("the signature nests too deeply"); }
    match sig.first() {
        None => bad("a type is missing"),
        Some(b'y' | b'b' | b'n' | b'q' | b'i' | b'u' | b'x' | b't' | b'd' | b's' | b'o' | b'g' | b'v' | b'h') => Ok(1),
        Some(b'a') => {
            if sig.get(1) == Some(&b'{') {
                // A dict entry: a basic key, a value, then '}'.
                let key = sig.get(2).copied().unwrap_or(0);
                if !b"ybnqiuxtdsogh".contains(&key) { return bad("a dict entry's key is no basic type"); }
                let value = complete_type(&sig[3..], depth + 1)?;
                if sig.get(3 + value) != Some(&b'}') { return bad("a dict entry is not closed"); }
                Ok(4 + value)
            } else {
                Ok(1 + complete_type(&sig[1..], depth + 1)?)
            }
        }
        Some(b'(') => {
            let mut at = 1;
            while sig.get(at) != Some(&b')') {
                if at >= sig.len() { return bad("a struct is not closed"); }
                at += complete_type(&sig[at..], depth + 1)?;
            }
            if at == 1 { return bad("an empty struct"); }
            Ok(at + 1)
        }
        Some(_) => bad("an unknown type code"),
    }
}

/// Check that `sig` is a list of complete types (at most 255 bytes).
pub fn check_signature(sig: &[u8]) -> Result<(), Error> {
    if sig.len() > 255 { return bad("a signature longer than 255 bytes"); }
    let mut at = 0;
    while at < sig.len() { at += complete_type(&sig[at..], 0)?; }
    Ok(())
}

/// Reads values from a whole message; positions count from its start.
struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
    big: bool,
}

impl<'a> Reader<'a> {
    fn align(&mut self, n: usize) -> Result<(), Error> {
        let to = self.pos.div_ceil(n) * n;
        if to > self.buf.len() { return bad("the message ends inside padding"); }
        if self.buf[self.pos..to].iter().any(|&b| b != 0) { return bad("padding that is not zero"); }
        self.pos = to;
        Ok(())
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).filter(|&e| e <= self.buf.len()).ok_or_else(|| Error("the message ends early".into()))?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.align(N)?;
        let mut b: [u8; N] = self.take(N)?.try_into().map_err(|_| Error("short".into()))?;
        if self.big { b.reverse(); }
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, Error> { Ok(u32::from_le_bytes(self.fixed::<4>()?)) }
    fn text(&mut self, len: usize) -> Result<String, Error> {
        let bytes = self.take(len)?;
        if self.take(1)? != [0] { return bad("a string not ended by NUL"); }
        if bytes.contains(&0) { return bad("a string holding NUL"); }
        String::from_utf8(bytes.to_vec()).map_err(|_| Error("a string that is not UTF-8".into()))
    }
    fn signature(&mut self) -> Result<String, Error> {
        let len = self.take(1)?[0] as usize;
        let s = self.text(len)?;
        check_signature(s.as_bytes())?;
        Ok(s)
    }

    /// One value of the complete type `sig`.
    fn value(&mut self, sig: &[u8], depth: u32) -> Result<Value, Error> {
        if depth > MAX_DEPTH { return bad("values nest too deeply"); }
        Ok(match sig[0] {
            b'y' => Value::Byte(self.take(1)?[0]),
            b'b' => match self.u32()? { 0 => Value::Bool(false), 1 => Value::Bool(true), _ => return bad("a boolean neither 0 nor 1") },
            b'n' => Value::I16(i16::from_le_bytes(self.fixed::<2>()?)),
            b'q' => Value::U16(u16::from_le_bytes(self.fixed::<2>()?)),
            b'i' => Value::I32(i32::from_le_bytes(self.fixed::<4>()?)),
            b'u' => Value::U32(self.u32()?),
            b'h' => Value::Fd(self.u32()?),
            b'x' => Value::I64(i64::from_le_bytes(self.fixed::<8>()?)),
            b't' => Value::U64(u64::from_le_bytes(self.fixed::<8>()?)),
            b'd' => Value::Double(f64::from_le_bytes(self.fixed::<8>()?)),
            b's' => { let n = self.u32()? as usize; Value::Str(self.text(n)?) }
            b'o' => { let n = self.u32()? as usize; Value::ObjectPath(self.text(n)?) }
            b'g' => Value::Signature(self.signature()?),
            b'v' => {
                let inner = self.signature()?;
                if inner.is_empty() || complete_type(inner.as_bytes(), depth + 1)? != inner.len() {
                    return bad("a variant's signature is not one complete type");
                }
                Value::Variant(Box::new(self.value(inner.as_bytes(), depth + 1)?))
            }
            b'a' => {
                let len = self.u32()? as usize;
                if len > 64 << 20 { return bad("an array longer than 64 MiB"); }
                let elem = &sig[1..];
                self.align(alignment(elem[0]))?;
                let end = self.pos.checked_add(len).filter(|&e| e <= self.buf.len()).ok_or_else(|| Error("an array past the message's end".into()))?;
                let mut items = Vec::new();
                while self.pos < end {
                    items.push(if elem[0] == b'{' { self.entry(elem, depth + 1)? } else { self.value(elem, depth + 1)? });
                }
                if self.pos != end { return bad("an array's elements overrun its length"); }
                Value::Array(items)
            }
            b'(' => {
                self.align(8)?;
                let mut at = 1;
                let mut fields = Vec::new();
                while sig[at] != b')' {
                    let n = complete_type(&sig[at..], depth + 1)?;
                    fields.push(self.value(&sig[at..at + n], depth + 1)?);
                    at += n;
                }
                Value::Struct(fields)
            }
            _ => return bad("an unknown type code"),
        })
    }

    /// A dict entry `{kv}`.
    fn entry(&mut self, sig: &[u8], depth: u32) -> Result<Value, Error> {
        self.align(8)?;
        let key = self.value(&sig[1..2], depth + 1)?;
        let n = complete_type(&sig[2..], depth + 1)?;
        let value = self.value(&sig[2..2 + n], depth + 1)?;
        Ok(Value::DictEntry(Box::new(key), Box::new(value)))
    }
}

/// A message read.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    pub kind: u8,
    pub flags: u8,
    pub serial: u32,
    pub reply_serial: Option<u32>,
    pub path: Option<String>,
    pub interface: Option<String>,
    pub member: Option<String>,
    pub error_name: Option<String>,
    pub destination: Option<String>,
    pub sender: Option<String>,
    pub signature: String,
    pub body: Vec<Value>,
}

/// How long the message starting `head` (at least 16 bytes) is in all;
/// an error for a header that is wrong already, or one too long.
pub fn message_length(head: &[u8]) -> Result<usize, Error> {
    if head.len() < FIXED_HEADER + 4 { return bad("a header shorter than 16 bytes"); }
    let big = match head[0] { LITTLE => false, BIG => true, _ => return bad("an unknown byte order") };
    let word = |at: usize| {
        let b: [u8; 4] = head[at..at + 4].try_into().unwrap_or_default();
        if big { u32::from_be_bytes(b) } else { u32::from_le_bytes(b) }
    };
    let (body, fields) = (word(4) as usize, word(12) as usize);
    let total = (FIXED_HEADER + 4).checked_add(fields).map(|n| n.div_ceil(8) * 8).and_then(|n| n.checked_add(body));
    match total {
        Some(n) if n <= MAX_MESSAGE => Ok(n),
        _ => bad("a message longer than Warpine reads"),
    }
}

/// Read the whole message `buf`.
pub fn decode(buf: &[u8]) -> Result<Message, Error> {
    let total = message_length(buf)?;
    if buf.len() != total { return bad("the message's length differs from its header's"); }
    let mut r = Reader { buf, pos: 0, big: buf[0] == BIG };
    r.pos = 1;
    let mut m = Message { kind: r.take(1)?[0], flags: r.take(1)?[0], ..Message::default() };
    if r.take(1)?[0] != PROTOCOL_VERSION { return bad("an unknown protocol version"); }
    if !(METHOD_CALL..=SIGNAL).contains(&m.kind) { return bad("an unknown message type"); }
    let body_len = r.u32()? as usize;
    m.serial = r.u32()?;
    if m.serial == 0 { return bad("a serial of 0"); }
    let Value::Array(fields) = r.value(b"a(yv)", 0)? else { return bad("no header fields") };
    for f in fields {
        let Value::Struct(f) = f else { continue };
        let (Some(Value::Byte(code)), Some(Value::Variant(v))) = (f.first(), f.get(1)) else { continue };
        let text = v.as_str().map(str::to_string);
        match *code {
            FIELD_PATH => m.path = text,
            FIELD_INTERFACE => m.interface = text,
            FIELD_MEMBER => m.member = text,
            FIELD_ERROR_NAME => m.error_name = text,
            FIELD_REPLY_SERIAL => m.reply_serial = v.as_u32(),
            FIELD_DESTINATION => m.destination = text,
            FIELD_SENDER => m.sender = text,
            FIELD_SIGNATURE => m.signature = text.unwrap_or_default(),
            _ => {}
        }
    }
    r.align(8)?;
    if r.pos + body_len != buf.len() { return bad("the body's length differs from the header's"); }
    let sig = m.signature.clone();
    check_signature(sig.as_bytes())?;
    let mut at = 0;
    while at < sig.len() {
        let n = complete_type(&sig.as_bytes()[at..], 0)?;
        m.body.push(r.value(&sig.as_bytes()[at..at + n], 0)?);
        at += n;
    }
    if r.pos != buf.len() { return bad("bytes after the body's values"); }
    match m.kind {
        METHOD_CALL if m.path.is_none() || m.member.is_none() => bad("a call without a path or member"),
        METHOD_RETURN | ERROR if m.reply_serial.is_none() => bad("a reply without a reply serial"),
        ERROR if m.error_name.is_none() => bad("an error without a name"),
        SIGNAL if m.path.is_none() || m.member.is_none() || m.interface.is_none() => bad("a signal without a path, interface or member"),
        _ => Ok(m),
    }
}

/// Writes little-endian values; positions count from where it began,
/// which must be 8-aligned in the message (a body is).
#[derive(Default)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn align(&mut self, n: usize) {
        let to = self.buf.len().div_ceil(n) * n;
        self.buf.resize(to, 0);
    }
    pub fn byte(&mut self, v: u8) { self.buf.push(v); }
    pub fn bool(&mut self, v: bool) { self.u32(v as u32); }
    pub fn u32(&mut self, v: u32) { self.align(4); self.buf.extend_from_slice(&v.to_le_bytes()); }
    pub fn i32(&mut self, v: i32) { self.align(4); self.buf.extend_from_slice(&v.to_le_bytes()); }
    /// A string (`s`) or object path (`o`); NUL bytes are dropped.
    pub fn string(&mut self, s: &str) {
        let bytes: Vec<u8> = s.bytes().filter(|&b| b != 0).collect();
        self.u32(bytes.len() as u32);
        self.buf.extend_from_slice(&bytes);
        self.buf.push(0);
    }
    pub fn signature(&mut self, s: &str) {
        self.buf.push(s.len() as u8);
        self.buf.extend_from_slice(s.as_bytes());
        self.buf.push(0);
    }
    /// An array of elements aligned to `elem_align`, written by `f`.
    pub fn array(&mut self, elem_align: usize, f: impl FnOnce(&mut Writer)) {
        self.u32(0);
        let at = self.buf.len() - 4;
        self.align(elem_align);
        let start = self.buf.len();
        f(self);
        let len = (self.buf.len() - start) as u32;
        self.buf[at..at + 4].copy_from_slice(&len.to_le_bytes());
    }
    /// A struct or dict entry's start.
    pub fn open_struct(&mut self) { self.align(8); }
    /// A variant of signature `sig`, its value written by `f`.
    pub fn variant(&mut self, sig: &str, f: impl FnOnce(&mut Writer)) {
        self.signature(sig);
        f(self);
    }
}

/// A method call, little-endian: serial, destination, path, interface,
/// member, the body's signature and the body (written from an 8-aligned
/// start, as `Writer` does).
pub struct Call<'a> {
    pub serial: u32,
    pub destination: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
    pub member: &'a str,
    pub signature: &'a str,
    pub body: &'a [u8],
}

impl Call<'_> {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.byte(LITTLE);
        w.byte(METHOD_CALL);
        w.byte(0);
        w.byte(PROTOCOL_VERSION);
        w.u32(self.body.len() as u32);
        w.u32(self.serial);
        let text_field = |w: &mut Writer, code: u8, sig: &str, v: &str| {
            w.open_struct();
            w.byte(code);
            w.variant(sig, |w| if sig == "g" { w.signature(v) } else { w.string(v) });
        };
        w.array(8, |w| {
            text_field(w, FIELD_PATH, "o", self.path);
            text_field(w, FIELD_DESTINATION, "s", self.destination);
            text_field(w, FIELD_INTERFACE, "s", self.interface);
            text_field(w, FIELD_MEMBER, "s", self.member);
            if !self.signature.is_empty() { text_field(w, FIELD_SIGNATURE, "g", self.signature); }
        });
        w.align(8);
        w.buf.extend_from_slice(self.body);
        w.buf
    }
}

#[cfg(test)]
pub(crate) use tests::reply as test_reply;

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian reply as a bus would send it, for tests.
    pub(crate) fn reply(kind: u8, serial: u32, reply_to: u32, error: Option<&str>, sig: &str, body: &[u8]) -> Vec<u8> {
        let mut w = Writer::default();
        w.byte(LITTLE);
        w.byte(kind);
        w.byte(0);
        w.byte(PROTOCOL_VERSION);
        w.u32(body.len() as u32);
        w.u32(serial);
        w.array(8, |w| {
            w.open_struct();
            w.byte(FIELD_REPLY_SERIAL);
            w.variant("u", |w| w.u32(reply_to));
            if let Some(e) = error {
                w.open_struct();
                w.byte(FIELD_ERROR_NAME);
                w.variant("s", |w| w.string(e));
            }
            if !sig.is_empty() {
                w.open_struct();
                w.byte(FIELD_SIGNATURE);
                w.variant("g", |w| w.signature(sig));
            }
        });
        w.align(8);
        w.buf.extend_from_slice(body);
        w.buf
    }

    #[test]
    fn a_call_reads_back_as_written() {
        let mut body = Writer::default();
        body.string("Warpine");
        body.u32(0);
        body.array(4, |w| { w.string("a"); w.string("bc"); });
        body.array(8, |w| {
            w.open_struct();
            w.string("urgency");
            w.variant("y", |w| w.byte(1));
        });
        body.i32(8000);
        let bytes = Call { serial: 7, destination: "org.example.D", path: "/org/example", interface: "org.example.I",
                           member: "Do", signature: "suasa{sv}i", body: &body.buf }.encode();
        assert_eq!(message_length(&bytes[..16]), Ok(bytes.len()));
        let m = decode(&bytes).expect("decode");
        assert_eq!((m.kind, m.serial), (METHOD_CALL, 7));
        assert_eq!((m.path.as_deref(), m.member.as_deref(), m.destination.as_deref()), (Some("/org/example"), Some("Do"), Some("org.example.D")));
        assert_eq!(m.body, vec![
            Value::Str("Warpine".into()), Value::U32(0),
            Value::Array(vec![Value::Str("a".into()), Value::Str("bc".into())]),
            Value::Array(vec![Value::DictEntry(Box::new(Value::Str("urgency".into())), Box::new(Value::Variant(Box::new(Value::Byte(1)))))]),
            Value::I32(8000),
        ]);
    }

    #[test]
    fn replies_are_read_in_either_byte_order() {
        let mut body = Writer::default();
        body.u32(7);
        let m = decode(&reply(METHOD_RETURN, 3, 1, None, "u", &body.buf)).expect("little-endian");
        assert_eq!((m.kind, m.reply_serial, m.body), (METHOD_RETURN, Some(1), vec![Value::U32(7)]));
        // The same, big-endian, by hand: the fixed header, the reply
        // serial (u) and signature (g) fields, then the body.
        let mut big = vec![b'B', METHOD_RETURN, 0, 1, 0, 0, 0, 4, 0, 0, 0, 3, 0, 0, 0, 15,
                           FIELD_REPLY_SERIAL, 1, b'u', 0, 0, 0, 0, 1,
                           FIELD_SIGNATURE, 1, b'g', 0, 1, b'u', 0, 0];
        big.extend_from_slice(&7u32.to_be_bytes());
        let m = decode(&big).expect("big-endian");
        assert_eq!((m.serial, m.reply_serial, m.body), (3, Some(1), vec![Value::U32(7)]));
        let e = decode(&reply(ERROR, 4, 2, Some("org.freedesktop.DBus.Error.ServiceUnknown"), "", &[])).expect("an error");
        assert_eq!(e.error_name.as_deref(), Some("org.freedesktop.DBus.Error.ServiceUnknown"));
    }

    #[test]
    fn what_breaks_the_format_is_refused() {
        let good = reply(METHOD_RETURN, 3, 1, None, "u", &7u32.to_le_bytes());
        assert!(decode(&good).is_ok());
        let broken = |f: &dyn Fn(&mut Vec<u8>)| { let mut b = good.clone(); f(&mut b); decode(&b).is_err() };
        assert!(broken(&|b| b[0] = b'x'), "byte order");
        assert!(broken(&|b| b[3] = 2), "version");
        assert!(broken(&|b| b[1] = 9), "type");
        assert!(broken(&|b| b[8..12].copy_from_slice(&0u32.to_le_bytes())), "serial 0");
        assert!(broken(&|b| { b.push(0); }), "a byte too many");
        assert!(broken(&|b| { b.pop(); }), "a byte too few");
        assert!(broken(&|b| b[4..8].copy_from_slice(&u32::MAX.to_le_bytes())), "a huge body");
        // Signatures that do not parse, or nest too deeply.
        assert!(decode(&reply(METHOD_RETURN, 3, 1, None, "", &[])).is_ok());
        assert!(check_signature(b"a{vs}").is_err() && check_signature(b"(").is_err() && check_signature(b"()").is_err());
        assert!(check_signature(b"a{sv}(ii)as").is_ok());
        let deep = "a".repeat(70) + "y";
        assert!(check_signature(deep.as_bytes()).is_err(), "too deep");
    }
}
