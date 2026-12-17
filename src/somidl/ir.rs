// SPDX-License-Identifier: GPL-3.0-or-later
//
// The Interface Repository file (ADR-0145): Warpine's own format, written
// by somidl's `ir` emitter (`-s ir` / `-u`) and read by the SDK's
// Interface Repository classes (`sdk/somir/irfile.c`). This module
// builds the records from a parsed IDL file, merges them into an
// existing file, and reads and writes the format.
//
// The file, little-endian:
//
//   header   "WRPIR\x1a\0\0", version (1), record count, the string
//            table's offset and size (6 words with the magic's two)
//   records  each: its size in words (with this one), kind, name, id,
//            defined_in, modifier count, (name, value) per modifier,
//            then the kind's own words (below)
//   strings  NUL-terminated strings; a string is its offset there, and
//            offset 0 is the empty string
//
// The kinds' words, where TC is a TypeCode (its kind, then by kind:
// objref / self a string; string a bound; sequence / array a TC and a
// bound; pointer a TC; foreign two strings and a size; struct a name, a
// count and (name, TC) pairs; union a name, the switch TC, a count and
// (flag, label, name, TC) per member; enum a name, a count, the names):
//
//   module     —
//   interface  base count, base ids, instance data TC
//   attribute  TC, mode (0 normal, 1 readonly)
//   operation  result TC, mode (0 normal, 1 oneway), context count,
//              contexts, exception count, exception ids
//   parameter  TC, mode (0 in, 1 out, 2 inout)
//   typedef    TC
//   constant   TC, value kind (0 integer, 1 string), value
//   exception  TC (a struct of the members)

use super::ast::*;
use std::collections::HashMap;

pub const MAGIC: &[u8; 8] = b"WRPIR\x1a\0\0";
pub const VERSION: u32 = 1;
const HEADER_WORDS: usize = 6;
/// Bounds a reader keeps to (ADR-0145, Warpine's own): a file of at most
/// 16 MB and TypeCodes nested at most 32 deep (as the kernel's).
pub const MAX_FILE: usize = 16 << 20;
pub const MAX_TC_DEPTH: usize = 32;

/// The record kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Module = 1,
    Interface = 2,
    Attribute = 3,
    Operation = 4,
    Parameter = 5,
    TypeDef = 6,
    Constant = 7,
    Exception = 8,
}

impl Kind {
    fn from_u32(v: u32) -> Option<Kind> {
        Some(match v {
            1 => Kind::Module,
            2 => Kind::Interface,
            3 => Kind::Attribute,
            4 => Kind::Operation,
            5 => Kind::Parameter,
            6 => Kind::TypeDef,
            7 => Kind::Constant,
            8 => Kind::Exception,
            _ => return None,
        })
    }
}

/// `TCKind`'s values (the SDK's `somapi.h`, ADR-0128).
pub mod tk {
    pub const VOID: u32 = 1;
    pub const SHORT: u32 = 2;
    pub const LONG: u32 = 3;
    pub const USHORT: u32 = 4;
    pub const ULONG: u32 = 5;
    pub const FLOAT: u32 = 6;
    pub const DOUBLE: u32 = 7;
    pub const BOOLEAN: u32 = 8;
    pub const CHAR: u32 = 9;
    pub const OCTET: u32 = 10;
    pub const ANY: u32 = 11;
    pub const TYPECODE: u32 = 12;
    pub const PRINCIPAL: u32 = 13;
    pub const OBJREF: u32 = 14;
    pub const STRUCT: u32 = 15;
    pub const UNION: u32 = 16;
    pub const ENUM: u32 = 17;
    pub const STRING: u32 = 18;
    pub const SEQUENCE: u32 = 19;
    pub const ARRAY: u32 = 20;
    pub const POINTER: u32 = 21;
    pub const SELF: u32 = 22;
    pub const FOREIGN: u32 = 23;
}

/// A union member's flags, as `TypeCodeNew` takes them.
pub const TCREGULAR_CASE: u32 = 1;
pub const TCDEFAULT_CASE: u32 = 2;

/// A TypeCode, as the file keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tc {
    Basic(u32),
    ObjRef(String),
    SelfRef(String),
    String(u32),
    Sequence(Box<Tc>, u32),
    Array(Box<Tc>, u32),
    Pointer(Box<Tc>),
    Foreign(String, String, u32),
    Struct(String, Vec<(String, Tc)>),
    /// The name, the switch, and each member's flag, label, name and type.
    Union(String, Box<Tc>, Vec<(u32, i32, String, Tc)>),
    Enum(String, Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstVal {
    Int(i32),
    Str(String),
}

/// A record's own data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Data {
    Module,
    Interface { bases: Vec<String>, instance: Tc },
    Attribute { ty: Tc, readonly: bool },
    Operation { result: Tc, oneway: bool, contexts: Vec<String>, raises: Vec<String> },
    Parameter { ty: Tc, mode: u32 },
    TypeDef(Tc),
    Constant(Tc, ConstVal),
    Exception(Tc),
}

impl Data {
    fn kind(&self) -> Kind {
        match self {
            Data::Module => Kind::Module,
            Data::Interface { .. } => Kind::Interface,
            Data::Attribute { .. } => Kind::Attribute,
            Data::Operation { .. } => Kind::Operation,
            Data::Parameter { .. } => Kind::Parameter,
            Data::TypeDef(_) => Kind::TypeDef,
            Data::Constant(..) => Kind::Constant,
            Data::Exception(_) => Kind::Exception,
        }
    }
}

/// One object of the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub name: String,
    /// Its RepositoryId: `::Module::Name`.
    pub id: String,
    /// The id of the object that defines it; empty for a global one.
    pub defined_in: String,
    pub modifiers: Vec<(String, String)>,
    pub data: Data,
}

// ─── Writing and reading ─────────────────────────────────────────────────────

struct Strings {
    bytes: Vec<u8>,
    at: HashMap<String, u32>,
}

impl Strings {
    fn new() -> Strings {
        Strings { bytes: vec![0], at: HashMap::from([(String::new(), 0)]) }
    }
    fn add(&mut self, s: &str) -> u32 {
        if let Some(&o) = self.at.get(s) { return o; }
        let o = self.bytes.len() as u32;
        self.bytes.extend_from_slice(s.as_bytes());
        self.bytes.push(0);
        self.at.insert(s.to_string(), o);
        o
    }
}

fn put_tc(w: &mut Vec<u32>, s: &mut Strings, tc: &Tc) {
    match tc {
        Tc::Basic(k) => w.push(*k),
        Tc::ObjRef(id) => { w.push(tk::OBJREF); w.push(s.add(id)); }
        Tc::SelfRef(n) => { w.push(tk::SELF); w.push(s.add(n)); }
        Tc::String(b) => { w.push(tk::STRING); w.push(*b); }
        Tc::Sequence(t, b) => { w.push(tk::SEQUENCE); put_tc(w, s, t); w.push(*b); }
        Tc::Array(t, n) => { w.push(tk::ARRAY); put_tc(w, s, t); w.push(*n); }
        Tc::Pointer(t) => { w.push(tk::POINTER); put_tc(w, s, t); }
        Tc::Foreign(n, c, size) => { w.push(tk::FOREIGN); w.push(s.add(n)); w.push(s.add(c)); w.push(*size); }
        Tc::Struct(n, m) => {
            w.extend([tk::STRUCT, s.add(n), m.len() as u32]);
            for (name, t) in m { w.push(s.add(name)); put_tc(w, s, t); }
        }
        Tc::Union(n, sw, m) => {
            w.extend([tk::UNION, s.add(n)]);
            put_tc(w, s, sw);
            w.push(m.len() as u32);
            for (flag, label, name, t) in m {
                w.extend([*flag, *label as u32, s.add(name)]);
                put_tc(w, s, t);
            }
        }
        Tc::Enum(n, items) => {
            w.extend([tk::ENUM, s.add(n), items.len() as u32]);
            for i in items { w.push(s.add(i)); }
        }
    }
}

/// The file's bytes for these records.
pub fn write(records: &[Record]) -> Vec<u8> {
    let mut s = Strings::new();
    let mut words: Vec<u32> = Vec::new();
    for r in records {
        let start = words.len();
        words.push(0);
        words.extend([r.data.kind() as u32, s.add(&r.name), s.add(&r.id), s.add(&r.defined_in), r.modifiers.len() as u32]);
        for (n, v) in &r.modifiers { words.push(s.add(n)); words.push(s.add(v)); }
        match &r.data {
            Data::Module => {}
            Data::Interface { bases, instance } => {
                words.push(bases.len() as u32);
                for b in bases { words.push(s.add(b)); }
                put_tc(&mut words, &mut s, instance);
            }
            Data::Attribute { ty, readonly } => { put_tc(&mut words, &mut s, ty); words.push(*readonly as u32); }
            Data::Operation { result, oneway, contexts, raises } => {
                put_tc(&mut words, &mut s, result);
                words.push(*oneway as u32);
                words.push(contexts.len() as u32);
                for c in contexts { words.push(s.add(c)); }
                words.push(raises.len() as u32);
                for e in raises { words.push(s.add(e)); }
            }
            Data::Parameter { ty, mode } => { put_tc(&mut words, &mut s, ty); words.push(*mode); }
            Data::TypeDef(t) | Data::Exception(t) => put_tc(&mut words, &mut s, t),
            Data::Constant(t, v) => {
                put_tc(&mut words, &mut s, t);
                match v {
                    ConstVal::Int(i) => { words.push(0); words.push(*i as u32); }
                    ConstVal::Str(st) => { words.push(1); words.push(s.add(st)); }
                }
            }
        }
        words[start] = (words.len() - start) as u32;
    }
    let strings_at = (HEADER_WORDS + words.len()) * 4;
    let mut out = Vec::with_capacity(strings_at + s.bytes.len());
    out.extend_from_slice(MAGIC);
    for v in [VERSION, records.len() as u32, strings_at as u32, s.bytes.len() as u32] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for w in words { out.extend_from_slice(&w.to_le_bytes()); }
    out.extend_from_slice(&s.bytes);
    out
}

struct Reader<'a> {
    words: &'a [u32],
    at: usize,
    strings: &'a [u8],
}

impl Reader<'_> {
    fn word(&mut self) -> Result<u32, String> {
        let w = *self.words.get(self.at).ok_or("a record runs past its end")?;
        self.at += 1;
        Ok(w)
    }
    fn string(&mut self) -> Result<String, String> {
        let o = self.word()? as usize;
        let rest = self.strings.get(o..).ok_or("a string outside the string table")?;
        let end = rest.iter().position(|&b| b == 0).ok_or("an unterminated string")?;
        String::from_utf8(rest[..end].to_vec()).map_err(|_| "a string that is not UTF-8".to_string())
    }
    /// A count, which cannot exceed the words left (each item takes one).
    fn count(&mut self) -> Result<usize, String> {
        let n = self.word()? as usize;
        if n > self.words.len() - self.at { return Err("a count past the record".into()); }
        Ok(n)
    }
    fn tc(&mut self, depth: usize) -> Result<Tc, String> {
        if depth > MAX_TC_DEPTH { return Err("a TypeCode nested too deep".into()); }
        let k = self.word()?;
        Ok(match k {
            0..=tk::PRINCIPAL => Tc::Basic(k),
            tk::OBJREF => Tc::ObjRef(self.string()?),
            tk::SELF => Tc::SelfRef(self.string()?),
            tk::STRING => Tc::String(self.word()?),
            tk::SEQUENCE => { let t = self.tc(depth + 1)?; Tc::Sequence(Box::new(t), self.word()?) }
            tk::ARRAY => { let t = self.tc(depth + 1)?; Tc::Array(Box::new(t), self.word()?) }
            tk::POINTER => Tc::Pointer(Box::new(self.tc(depth + 1)?)),
            tk::FOREIGN => Tc::Foreign(self.string()?, self.string()?, self.word()?),
            tk::STRUCT => {
                let name = self.string()?;
                let n = self.count()?;
                let mut m = Vec::with_capacity(n);
                for _ in 0..n { m.push((self.string()?, self.tc(depth + 1)?)); }
                Tc::Struct(name, m)
            }
            tk::UNION => {
                let name = self.string()?;
                let sw = self.tc(depth + 1)?;
                let n = self.count()?;
                let mut m = Vec::with_capacity(n);
                for _ in 0..n {
                    let flag = self.word()?;
                    if flag != TCREGULAR_CASE && flag != TCDEFAULT_CASE { return Err("a bad union flag".into()); }
                    m.push((flag, self.word()? as i32, self.string()?, self.tc(depth + 1)?));
                }
                Tc::Union(name, Box::new(sw), m)
            }
            tk::ENUM => {
                let name = self.string()?;
                let n = self.count()?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n { items.push(self.string()?); }
                Tc::Enum(name, items)
            }
            _ => return Err(format!("an unknown TypeCode kind {k}")),
        })
    }
    fn strings(&mut self) -> Result<Vec<String>, String> {
        let n = self.count()?;
        (0..n).map(|_| self.string()).collect()
    }
}

/// The records of a file; an error for anything not well formed.
pub fn read(bytes: &[u8]) -> Result<Vec<Record>, String> {
    if bytes.len() > MAX_FILE { return Err("the file is too large".into()); }
    if bytes.len() < HEADER_WORDS * 4 || &bytes[..8] != MAGIC { return Err("not an interface repository file".into()); }
    let hdr = |i: usize| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    if hdr(2) != VERSION { return Err(format!("version {} is not known", hdr(2))); }
    let (count, strings_at, strings_len) = (hdr(3) as usize, hdr(4) as usize, hdr(5) as usize);
    if strings_at < HEADER_WORDS * 4 || !strings_at.is_multiple_of(4)
        || strings_at.checked_add(strings_len) != Some(bytes.len()) {
        return Err("a bad string table".into());
    }
    let words: Vec<u32> = bytes[HEADER_WORDS * 4..strings_at].as_chunks::<4>().0.iter()
        .map(|c| u32::from_le_bytes(*c)).collect();
    let strings = &bytes[strings_at..];
    let mut records = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        let size = *words.get(at).ok_or("fewer records than the header says")? as usize;
        if size < 6 || at + size > words.len() { return Err("a bad record size".into()); }
        let mut r = Reader { words: &words[at..at + size], at: 1, strings };
        let kind = Kind::from_u32(r.word()?).ok_or("an unknown record kind")?;
        let (name, id, defined_in) = (r.string()?, r.string()?, r.string()?);
        let n = r.count()?;
        let mut modifiers = Vec::with_capacity(n);
        for _ in 0..n { modifiers.push((r.string()?, r.string()?)); }
        let data = match kind {
            Kind::Module => Data::Module,
            Kind::Interface => Data::Interface { bases: r.strings()?, instance: r.tc(0)? },
            Kind::Attribute => Data::Attribute { ty: r.tc(0)?, readonly: r.word()? != 0 },
            Kind::Operation => Data::Operation { result: r.tc(0)?, oneway: r.word()? != 0, contexts: r.strings()?, raises: r.strings()? },
            Kind::Parameter => {
                let ty = r.tc(0)?;
                let mode = r.word()?;
                if mode > 2 { return Err("a bad parameter mode".into()); }
                Data::Parameter { ty, mode }
            }
            Kind::TypeDef => Data::TypeDef(r.tc(0)?),
            Kind::Constant => {
                let t = r.tc(0)?;
                match r.word()? {
                    0 => Data::Constant(t, ConstVal::Int(r.word()? as i32)),
                    1 => Data::Constant(t, ConstVal::Str(r.string()?)),
                    _ => return Err("a bad constant value".into()),
                }
            }
            Kind::Exception => Data::Exception(r.tc(0)?),
        };
        if r.at != size { return Err("a record longer than its data".into()); }
        records.push(Record { name, id, defined_in, modifiers, data });
        at += size;
    }
    if at != words.len() { return Err("data after the last record".into()); }
    Ok(records)
}

/// `old` updated with `new`: records whose ids `new` defines are replaced
/// (in their old place), what an interface defined before and no longer
/// does goes, and the new ones are added at the end. (Modules stay open:
/// another file may add to them.)
pub fn merge(old: Vec<Record>, new: Vec<Record>) -> Vec<Record> {
    let mut by_id: HashMap<String, Record> = new.iter().map(|r| (r.id.clone(), r.clone())).collect();
    let redefined: Vec<String> = new.iter().filter(|r| r.data.kind() == Kind::Interface).map(|r| format!("{}::", r.id)).collect();
    let kept: Vec<Record> = old.into_iter()
        .filter(|r| by_id.contains_key(&r.id) || !redefined.iter().any(|p| r.id.starts_with(p)))
        .collect();
    let mut out: Vec<Record> = kept.into_iter()
        .filter_map(|r| if by_id.contains_key(&r.id) { by_id.remove(&r.id) } else { Some(r) })
        .collect();
    out.extend(new.into_iter().filter(|r| by_id.remove(&r.id).is_some()));
    out
}

// ─── Building the records from IDL ───────────────────────────────────────────

/// What a scoped name can name.
#[derive(Clone)]
enum Named<'a> {
    Interface,
    Alias(&'a Type, &'a [u32], String),
    Struct(&'a [Member], String),
    Union(&'a Type, &'a [UnionCase], String),
    Enum(&'a [String]),
}

struct Builder<'a> {
    names: HashMap<String, Named<'a>>,
    records: Vec<Record>,
    /// Structs and unions being described (for `tk_self`).
    open: Vec<String>,
}

fn join(scope: &str, name: &str) -> String {
    format!("{scope}::{name}")
}

fn mod_text(v: &Option<ModValue>) -> String {
    match v {
        None => String::new(),
        Some(ModValue::Name(n)) => n.to_string(),
        Some(ModValue::Int(i)) => i.to_string(),
        Some(ModValue::Str(s)) => s.clone(),
    }
}

impl<'a> Builder<'a> {
    fn collect(&mut self, defs: &'a [Definition], scope: &str) {
        for d in defs {
            match d {
                Definition::Module { name, defs } => self.collect(defs, &join(scope, name)),
                Definition::Interface(i) => {
                    let id = join(scope, &i.name);
                    self.names.insert(id.clone(), Named::Interface);
                    for item in &i.items {
                        if let InterfaceItem::Type(t) = item { self.collect_type(t, &id); }
                    }
                }
                Definition::Forward(name) => { self.names.entry(join(scope, name)).or_insert(Named::Interface); }
                Definition::Type(t, _) => self.collect_type(t, scope),
            }
        }
    }

    fn collect_type(&mut self, t: &'a TypeDecl, scope: &str) {
        match t {
            TypeDecl::Typedef(m) => for d in &m.names {
                self.names.insert(join(scope, &d.name), Named::Alias(&m.ty, &d.dims, scope.to_string()));
            },
            TypeDecl::Struct { name, members } | TypeDecl::Exception { name, members } => {
                self.names.insert(join(scope, name), Named::Struct(members, scope.to_string()));
            }
            TypeDecl::Union { name, disc, cases } => {
                self.names.insert(join(scope, name), Named::Union(disc, cases, scope.to_string()));
            }
            TypeDecl::Enum { name, items } => { self.names.insert(join(scope, name), Named::Enum(items)); }
            TypeDecl::Const { .. } => {}
        }
    }

    /// The id a name refers to from `scope`: the innermost scope that
    /// defines it, as IDL resolves names.
    fn resolve(&self, n: &ScopedName, scope: &str) -> Option<String> {
        let rest = n.parts.join("::");
        if n.global { return Some(format!("::{rest}")).filter(|id| self.names.contains_key(id)); }
        let mut s = scope.to_string();
        loop {
            let id = join(&s, &rest);
            if self.names.contains_key(&id) { return Some(id); }
            let cut = s.rfind("::")?;
            s.truncate(cut);
        }
    }

    fn tc(&mut self, t: &'a Type, dims: &[u32], scope: &str) -> Tc {
        let base = self.tc_of(t, scope);
        dims.iter().rev().fold(base, |inner, &n| Tc::Array(Box::new(inner), n))
    }

    fn tc_of(&mut self, t: &'a Type, scope: &str) -> Tc {
        match t {
            Type::Void => Tc::Basic(tk::VOID),
            Type::Short => Tc::Basic(tk::SHORT),
            Type::Long => Tc::Basic(tk::LONG),
            Type::UShort => Tc::Basic(tk::USHORT),
            Type::ULong => Tc::Basic(tk::ULONG),
            Type::Float => Tc::Basic(tk::FLOAT),
            Type::Double => Tc::Basic(tk::DOUBLE),
            Type::Char => Tc::Basic(tk::CHAR),
            Type::Boolean => Tc::Basic(tk::BOOLEAN),
            Type::Octet => Tc::Basic(tk::OCTET),
            Type::Any => Tc::Basic(tk::ANY),
            Type::Pointer(t) => Tc::Pointer(Box::new(self.tc_of(t, scope))),
            Type::String(b) => Tc::String(b.unwrap_or(0)),
            Type::Sequence(t, b) => Tc::Sequence(Box::new(self.tc_of(t, scope)), b.unwrap_or(0)),
            Type::Named(n) => self.named_tc(n, scope),
        }
    }

    fn named_tc(&mut self, n: &ScopedName, scope: &str) -> Tc {
        let last = n.parts.last().cloned().unwrap_or_default();
        // The SOM names every class knows without a declaration.
        match last.as_str() {
            "TypeCode" => return Tc::Basic(tk::TYPECODE),
            "Principal" => return Tc::Basic(tk::PRINCIPAL),
            "Object" if n.parts.len() == 1 => return Tc::ObjRef("::SOMObject".into()),
            _ => {}
        }
        let Some(id) = self.resolve(n, scope) else {
            // A type no IDL declares: foreign, of unknown size.
            return Tc::Foreign(n.to_string(), String::new(), 0);
        };
        let named = self.names[&id].clone();
        match named {
            Named::Interface => Tc::ObjRef(id),
            Named::Alias(t, dims, s) => self.tc(t, dims, &s),
            Named::Enum(items) => Tc::Enum(last, items.to_vec()),
            Named::Struct(members, s) => {
                if self.open.contains(&id) { return Tc::SelfRef(last); }
                self.open.push(id.clone());
                let tc = Tc::Struct(last, self.members(members, &s));
                self.open.pop();
                tc
            }
            Named::Union(disc, cases, s) => {
                if self.open.contains(&id) { return Tc::SelfRef(last); }
                self.open.push(id.clone());
                let tc = self.union_tc(last, disc, cases, &s);
                self.open.pop();
                tc
            }
        }
    }

    fn members(&mut self, members: &'a [Member], scope: &str) -> Vec<(String, Tc)> {
        let mut out = Vec::new();
        for m in members {
            for d in &m.names { out.push((d.name.clone(), self.tc(&m.ty, &d.dims, scope))); }
        }
        out
    }

    fn union_tc(&mut self, name: String, disc: &'a Type, cases: &'a [UnionCase], scope: &str) -> Tc {
        let sw = self.tc_of(disc, scope);
        let enum_items = match &sw { Tc::Enum(_, items) => items.clone(), _ => Vec::new() };
        let mut out = Vec::new();
        for c in cases {
            for d in &c.member.names {
                let ty = self.tc(&c.member.ty, &d.dims, scope);
                for l in &c.labels {
                    let (flag, label) = if l == "default" { (TCDEFAULT_CASE, 0) } else { (TCREGULAR_CASE, label_value(l, &enum_items)) };
                    out.push((flag, label, d.name.clone(), ty.clone()));
                }
            }
        }
        Tc::Union(name, Box::new(sw), out)
    }

    fn add(&mut self, name: &str, id: String, defined_in: &str, modifiers: Vec<(String, String)>, data: Data) {
        self.records.push(Record { name: name.into(), id, defined_in: defined_in.into(), modifiers, data });
    }

    fn defs(&mut self, defs: &'a [Definition], scope: &str) {
        for d in defs {
            match d {
                Definition::Module { name, defs } => {
                    let id = join(scope, name);
                    self.add(name, id.clone(), scope, Vec::new(), Data::Module);
                    self.defs(defs, &id);
                }
                Definition::Interface(i) => self.interface(i, scope),
                Definition::Forward(_) => {}
                Definition::Type(t, _) => self.type_decl(t, scope),
            }
        }
    }

    fn type_decl(&mut self, t: &'a TypeDecl, scope: &str) {
        let sn = |name: &str| ScopedName { global: false, parts: vec![name.to_string()] };
        match t {
            TypeDecl::Typedef(m) => for d in &m.names {
                let tc = self.tc(&m.ty, &d.dims, scope);
                self.add(&d.name, join(scope, &d.name), scope, Vec::new(), Data::TypeDef(tc));
            },
            TypeDecl::Struct { name, .. } | TypeDecl::Union { name, .. } | TypeDecl::Enum { name, .. } => {
                let tc = self.named_tc(&sn(name), scope);
                self.add(name, join(scope, name), scope, Vec::new(), Data::TypeDef(tc));
            }
            TypeDecl::Exception { name, .. } => {
                let tc = self.named_tc(&sn(name), scope);
                self.add(name, join(scope, name), scope, Vec::new(), Data::Exception(tc));
            }
            TypeDecl::Const { ty, name, value } => {
                let tc = self.tc_of(ty, scope);
                let v = match value {
                    ConstValue::Int(i) => ConstVal::Int(*i as i32),
                    ConstValue::Str(s) => ConstVal::Str(s.clone()),
                };
                self.add(name, join(scope, name), scope, Vec::new(), Data::Constant(tc, v));
            }
        }
    }

    fn interface(&mut self, i: &'a Interface, scope: &str) {
        let id = join(scope, &i.name);
        let mut class_mods = Vec::new();
        let mut member_mods: HashMap<&str, Vec<(String, String)>> = HashMap::new();
        let mut vars: Vec<&'a Member> = Vec::new();
        for item in &i.items {
            let InterfaceItem::Implementation(impl_items) = item else { continue };
            for it in impl_items {
                match it {
                    ImplItem::ReleaseOrder(names) => class_mods.push(("releaseorder".into(), names.join(","))),
                    ImplItem::ClassModifier { name, value } => class_mods.push((name.clone(), mod_text(value))),
                    ImplItem::MemberModifiers { member, modifiers } => member_mods.entry(member.as_str()).or_default()
                        .extend(modifiers.iter().map(|(n, v)| (n.clone(), mod_text(v)))),
                    ImplItem::InstanceVar(m) => vars.push(m),
                    ImplItem::Passthru { .. } => {}
                }
            }
        }
        let bases = i.parents.iter().map(|p| self.resolve(p, scope).unwrap_or_else(|| p.to_string())).collect();
        let mut fields = Vec::new();
        for m in vars {
            for d in &m.names { fields.push((d.name.clone(), self.tc(&m.ty, &d.dims, &id))); }
        }
        let instance = Tc::Struct(i.name.clone(), fields);
        self.add(&i.name, id.clone(), scope, class_mods, Data::Interface { bases, instance });
        let mods = |n: &str| member_mods.get(n).cloned().unwrap_or_default();
        for item in &i.items {
            match item {
                InterfaceItem::Type(t) => self.type_decl(t, &id),
                InterfaceItem::Attribute(a) => for n in &a.names {
                    let ty = self.tc_of(&a.ty, &id);
                    self.add(n, join(&id, n), &id, mods(n), Data::Attribute { ty: ty.clone(), readonly: a.readonly });
                    // Each attribute's accessors are operations too.
                    let get = format!("_get_{n}");
                    self.add(&get, join(&id, &get), &id, mods(&get),
                             Data::Operation { result: ty.clone(), oneway: false, contexts: Vec::new(), raises: Vec::new() });
                    if !a.readonly {
                        let set = format!("_set_{n}");
                        let op = join(&id, &set);
                        self.add(&set, op.clone(), &id, mods(&set),
                                 Data::Operation { result: Tc::Basic(tk::VOID), oneway: false, contexts: Vec::new(), raises: Vec::new() });
                        self.add(n, join(&op, n), &op, Vec::new(), Data::Parameter { ty, mode: 0 });
                    }
                },
                InterfaceItem::Operation(o) => {
                    let op = join(&id, &o.name);
                    let result = self.tc_of(&o.ret, &id);
                    let raises = o.raises.iter().map(|r| self.resolve(r, &id).unwrap_or_else(|| r.to_string())).collect();
                    self.add(&o.name, op.clone(), &id, mods(&o.name),
                             Data::Operation { result, oneway: o.oneway, contexts: o.context.clone(), raises });
                    for p in &o.params {
                        let ty = self.tc_of(&p.ty, &id);
                        let mode = match p.dir { Direction::In => 0, Direction::Out => 1, Direction::InOut => 2 };
                        self.add(&p.name, join(&op, &p.name), &op, Vec::new(), Data::Parameter { ty, mode });
                    }
                }
                InterfaceItem::Implementation(_) => {}
            }
        }
    }
}

/// A union label's value: an integer, a character, TRUE / FALSE, or an
/// enumerator of the switch's enum (its position).
fn label_value(l: &str, enum_items: &[String]) -> i32 {
    let t = l.trim();
    if let Some(p) = enum_items.iter().position(|i| Some(i.as_str()) == t.rsplit("::").next()) { return p as i32; }
    match t {
        "TRUE" => return 1,
        "FALSE" => return 0,
        _ => {}
    }
    if let Some(c) = t.strip_prefix('\'').and_then(|r| r.strip_suffix('\'')) {
        return c.bytes().next().map_or(0, |b| b as i32);
    }
    let (neg, digits) = match t.strip_prefix('-') { Some(d) => (true, d), None => (false, t) };
    let v = match digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")) {
        Some(h) => i64::from_str_radix(h, 16).unwrap_or(0),
        None => digits.parse::<i64>().unwrap_or(0),
    };
    (if neg { -v } else { v }) as i32
}

/// The repository's records for every definition in `defs` (those of
/// included files too, so the file describes the types it refers to).
pub fn build(defs: &[Definition]) -> Vec<Record> {
    let mut b = Builder { names: HashMap::new(), records: Vec::new(), open: Vec::new() };
    b.collect(defs, "");
    b.defs(defs, "");
    // A definition seen twice (a file included from two places) once.
    let mut seen = std::collections::HashSet::new();
    b.records.retain(|r| seen.insert(r.id.clone()));
    b.records
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn records(text: &str) -> Vec<Record> {
        build(&crate::somidl::parse_in_memory(text.as_bytes()).unwrap())
    }

    fn find<'a>(r: &'a [Record], id: &str) -> &'a Record {
        r.iter().find(|r| r.id == id).unwrap_or_else(|| panic!("no {id}"))
    }

    #[test]
    fn records_from_idl() {
        let r = records("module M {\n\
                         \x20 typedef long Count;\n\
                         \x20 struct node { Count n; sequence<node> next; };\n\
                         \x20 enum Color { red, green };\n\
                         \x20 union U switch (Color) { case red: long a; case green: default: string b; };\n\
                         \x20 const long SIZE = 4;\n\
                         \x20 exception Bad { long code; };\n\
                         \x20 interface I : SOMObject {\n\
                         \x20   attribute string name;\n\
                         \x20   readonly attribute Count n;\n\
                         \x20   oneway void ping(in node a, inout long b, out I c) raises(Bad) context(\"x\");\n\
                         \x20   implementation { majorversion = 1; dllname = \"i.dll\"; ping: method; long x; };\n\
                         \x20 };\n\
                         };\n");
        assert_eq!(find(&r, "::M").data, Data::Module);
        assert_eq!(find(&r, "::M::Count").data, Data::TypeDef(Tc::Basic(tk::LONG)));
        assert_eq!(find(&r, "::M::node").data, Data::TypeDef(Tc::Struct("node".into(), vec![
            ("n".into(), Tc::Basic(tk::LONG)),
            ("next".into(), Tc::Sequence(Box::new(Tc::SelfRef("node".into())), 0)),
        ])));
        let color = Tc::Enum("Color".into(), vec!["red".into(), "green".into()]);
        assert_eq!(find(&r, "::M::U").data, Data::TypeDef(Tc::Union("U".into(), Box::new(color), vec![
            (TCREGULAR_CASE, 0, "a".into(), Tc::Basic(tk::LONG)),
            (TCREGULAR_CASE, 1, "b".into(), Tc::String(0)),
            (TCDEFAULT_CASE, 0, "b".into(), Tc::String(0)),
        ])));
        assert_eq!(find(&r, "::M::SIZE").data, Data::Constant(Tc::Basic(tk::LONG), ConstVal::Int(4)));
        assert!(matches!(find(&r, "::M::Bad").data, Data::Exception(Tc::Struct(..))));
        let i = find(&r, "::M::I");
        assert_eq!(i.defined_in, "::M");
        assert_eq!(i.modifiers, vec![("majorversion".into(), "1".into()), ("dllname".into(), "i.dll".into())]);
        assert_eq!(i.data, Data::Interface {
            bases: vec!["SOMObject".into()],
            instance: Tc::Struct("I".into(), vec![("x".into(), Tc::Basic(tk::LONG))]),
        });
        assert_eq!(find(&r, "::M::I::name").data, Data::Attribute { ty: Tc::String(0), readonly: false });
        assert!(r.iter().any(|x| x.id == "::M::I::_set_name"));
        assert!(!r.iter().any(|x| x.id == "::M::I::_set_n"), "readonly: no _set_");
        let ping = find(&r, "::M::I::ping");
        assert_eq!(ping.modifiers, vec![("method".into(), String::new())]);
        assert_eq!(ping.data, Data::Operation {
            result: Tc::Basic(tk::VOID), oneway: true, contexts: vec!["x".into()], raises: vec!["::M::Bad".into()],
        });
        assert_eq!(find(&r, "::M::I::ping::b").data, Data::Parameter { ty: Tc::Basic(tk::LONG), mode: 2 });
        assert_eq!(find(&r, "::M::I::ping::c").data, Data::Parameter { ty: Tc::ObjRef("::M::I".into()), mode: 1 });
        assert_eq!(find(&r, "::M::I::ping::c").defined_in, "::M::I::ping");
    }

    #[test]
    fn the_file_round_trips_and_merges() {
        let r = records("module M { interface I { void f(in long a); const string S = \"s\"; }; };");
        let bytes = write(&r);
        assert_eq!(&bytes[..8], MAGIC);
        assert_eq!(read(&bytes).unwrap(), r);
        // A record of the same id replaces the old one in place.
        let new = records("module M { interface I { void g(); }; };");
        let merged = merge(r.clone(), new);
        assert_eq!(merged[0].id, "::M");
        assert!(!merged.iter().any(|x| x.id == "::M::I::f"), "what I no longer defines goes");
        assert!(merged.iter().any(|x| x.id == "::M::I::g"), "new ones added");
        assert_eq!(merged.iter().filter(|x| x.id == "::M::I").count(), 1);
    }

    #[test]
    fn bad_files_are_refused() {
        let good = write(&records("interface I { void f(); };"));
        assert!(read(b"nothing").is_err());
        for cut in [10, 30, good.len() - 1] { assert!(read(&good[..cut]).is_err(), "cut at {cut}"); }
        let mut bad = good.clone();
        bad[8] = 9;
        assert!(read(&bad).is_err(), "version");
        let mut bad = good.clone();
        bad[24] = 0xFF;
        assert!(read(&bad).is_err(), "record size");
        // A TypeCode nested past the bound.
        let mut deep = Tc::Basic(tk::LONG);
        for _ in 0..40 { deep = Tc::Pointer(Box::new(deep)); }
        let r = vec![Record { name: "T".into(), id: "::T".into(), defined_in: String::new(), modifiers: Vec::new(), data: Data::TypeDef(deep) }];
        assert!(read(&write(&r)).is_err());
    }

    #[test]
    fn union_labels() {
        let items = vec!["a".to_string(), "b".to_string()];
        assert_eq!(label_value("b", &items), 1);
        assert_eq!(label_value("M::b", &items), 1);
        assert_eq!(label_value("-0x10", &[]), -16);
        assert_eq!(label_value("'A'", &[]), 65);
        assert_eq!(label_value("TRUE", &[]), 1);
    }
}
