// SPDX-License-Identifier: GPL-3.0-or-later
//! LIBUNI.DLL: the locale half of Universal Language Support (ADR-0234).
//! What the calls answer is `crate::uls`'; here are their arguments, the
//! objects a program holds and the memory it is given.
//!
//! One table and one handler serve both kinds of programs: every argument
//! is a 64-bit word, a pointer or a `size_t` is taken at the program's
//! width, and the result is widened the same way.
//!
//! A string that cannot be read, or has no end within [`MAX_TEXT`], gives
//! the call's failure: NULL, 0 or `ULS_INVALID`. OS/2 would end the program.

mod formats;
mod locales;

use std::collections::HashMap;

use super::MutexExt;
use super::constants::LIBUNI_BASE;
use super::guest_ptr::GuestPtr;
use super::uconv::{ULS_BADOBJECT, ULS_BUFFERFULL, ULS_INVALID, ULS_NOMEMORY, ULS_SUCCESS};
use crate::uls::chars::{Attribute, CHAR_TYPES, CHAR_TYPE_BYTES, Kind, numeric_value};
use crate::settings::locale_names::Aspect;
use crate::uls::locale::{Locale, country_name, language_name};
use crate::uls::transform::{Casing, Transform, each_char};
use locales::Given;

const ULS_NOTIMPLEMENTED: u32 = 0x0002_0400 | 12;
const ULS_NOMATCH: u32 = 0x0002_0400 | 17;
const ULS_UNSUPPORTED: u32 = 0x0002_0400 | 20;

/// The most arguments a call has.
pub(super) const ARGS: usize = 6;
/// The longest string a call reads, in `UniChar`s.
const MAX_TEXT: u64 = 16 * 1024 * 1024;
/// The longest list of attribute names, or name of a transform.
const MAX_NAMES: u64 = 1024;
/// How much of an array is read or written at once, in `UniChar`s.
const CHUNK: usize = 2048;
const UNIT: u64 = 2;
/// The objects a program may hold at once.
const MAX_OBJECTS: usize = 64 * 1024;
/// The first object's handle: past the pool's end, as `NO_MEMORY`, so that
/// one used as a pointer is no memory.
const FIRST_OBJECT: u32 = 0xF900_0000;
const _: () = assert!(FIRST_OBJECT > super::guest_ptr::NO_MEMORY);

enum Object {
    Attributes(Attribute),
    Transform(Transform),
    Locale(Box<Locale>),
}

/// What LIBUNI keeps for a program.
#[derive(Default)]
pub struct LibUni {
    objects: HashMap<u32, Object>,
    made: u32,
    /// Where the program has the table of character types, once it asked.
    char_types: Option<u32>,
    /// The blocks it was given and has not given back.
    given: HashMap<u32, Given>,
}

impl LibUni {
    fn keep(&mut self, object: Object) -> Option<u32> {
        if self.objects.len() >= MAX_OBJECTS { return None; }
        loop {
            let handle = FIRST_OBJECT + self.made;
            self.made = (self.made + 1) % (MAX_OBJECTS as u32 * 2);
            if let std::collections::hash_map::Entry::Vacant(place) = self.objects.entry(handle) {
                place.insert(object);
                return Some(handle);
            }
        }
    }

    fn attributes(&self, handle: u64) -> Option<Attribute> {
        match self.objects.get(&u32::try_from(handle).ok()?)? { Object::Attributes(a) => Some(*a), _ => None }
    }
    fn transform(&self, handle: u64) -> Option<Transform> {
        match self.objects.get(&u32::try_from(handle).ok()?)? { Object::Transform(t) => Some(*t), _ => None }
    }
}

/// `UniChar`s of the program's, and why there are no more of them.
struct Units {
    text: Vec<u16>,
    end: End,
}
#[derive(Debug, PartialEq, Eq)]
enum End { Nul, Full, Unreadable }

/// An `int` result, a negative one whole in a WE program's register.
fn int(v: i32) -> u64 { i64::from(v) as u64 }
fn code(v: u32) -> u64 { u64::from(v) }
fn flag(v: bool) -> u64 { u64::from(v) }

/// `strcmp`'s answer for what two strings hold.
fn compared(a: &[u16], b: &[u16]) -> i32 {
    let at = |s: &[u16], i: usize| i32::from(s.get(i).copied().unwrap_or(0));
    (0..a.len().max(b.len())).map(|i| at(a, i) - at(b, i)).find(|d| *d != 0).unwrap_or(0)
}

fn to_bytes(units: &[u16]) -> Vec<u8> { units.iter().flat_map(|u| u.to_le_bytes()).collect() }

/// The calls not built that give a return code: the four for a user's own
/// locales (ADR-0235).
const UNBUILT_WITH_A_CODE: [u32; 4] = [152, 153, 154, 155];

/// What a call at `ordinal` (in the stub area) that nobody built gives: 0,
/// a failure for one that gives a count or a pointer, but a success for one
/// of LIBUNI's with a return code.
pub(super) fn unbuilt(ordinal: u32) -> u32 {
    let has_code = ordinal.checked_sub(LIBUNI_BASE).is_some_and(|n| UNBUILT_WITH_A_CODE.contains(&n));
    if has_code { ULS_NOTIMPLEMENTED } else { 0 }
}

/// The characters of `set`, to be asked for one by one.
struct CharSet(Vec<u16>);
impl CharSet {
    fn new(mut set: Vec<u16>) -> Self {
        set.sort_unstable();
        set.dedup();
        Self(set)
    }
    fn has(&self, u: &u16) -> bool { self.0.binary_search(u).is_ok() }
}

/// Where `part` begins in `text`, in time that grows with their lengths
/// only (Knuth, Morris and Pratt's search): the program chooses both.
fn find_part(text: &[u16], part: &[u16]) -> Option<usize> {
    if part.len() > text.len() { return None; }
    // For each beginning of `part`, how much of its end is a beginning too.
    if part.is_empty() { return Some(0); }
    let mut again = vec![0u32; part.len()];
    let step = |again: &[u32], mut matched: usize, u: u16| {
        while matched > 0 && part[matched] != u { matched = again[matched - 1] as usize; }
        matched + usize::from(part[matched] == u)
    };
    let mut matched = 0;
    for i in 1..part.len() {
        matched = step(&again, matched, part[i]);
        again[i] = matched as u32;
    }
    matched = 0;
    for (i, &u) in text.iter().enumerate() {
        matched = step(&again, matched, u);
        if matched == part.len() { return Some(i + 1 - part.len()); }
    }
    None
}

impl super::Loader {
    /// LIBUNI's call at `ordinal` (in the stub area) with its arguments as
    /// the program passed them. `double` gives those that follow them, which
    /// one call takes.
    pub(super) fn libuni(&self, ordinal: u32, args: [u64; ARGS], double: &dyn Fn(usize) -> Option<f64>) -> u64 {
        let Some(entry) = super::api_registry::find(ordinal) else { return 0 };
        tracing::debug!("LIBUNI.{} {}({:x?})", ordinal - LIBUNI_BASE, entry.name, &args[..usize::from(entry.argc)]);
        self.uni_call(entry.name, args, double).unwrap_or(0)
    }

    /// `None` for a name that is no row's.
    fn uni_call(&self, name: &str, a: [u64; ARGS], double: &dyn Fn(usize) -> Option<f64>) -> Option<u64> {
        let p = |i: usize| self.uni_pointer(a[i]);
        let unit = |i: usize| a[i] as u16;
        let size = |i: usize| if self.is_we() { a[i] } else { a[i] & u64::from(u32::MAX) };
        let has = |attribute: &str| flag(self.uni_casing(a[0]).is_some() && Attribute::named(attribute).is_some_and(|x| x.is_of(unit(1))));
        Some(match name {
            "UniQueryAlnum" => has("alnum"),
            "UniQueryAlpha" => has("alpha"),
            "UniQueryBlank" => has("blank"),
            "UniQueryCntrl" => has("cntrl"),
            "UniQueryDigit" => has("digit"),
            "UniQueryGraph" => has("graph"),
            "UniQueryLower" => has("lower"),
            "UniQueryPrint" => has("print"),
            "UniQueryPunct" => has("punct"),
            "UniQuerySpace" => has("space"),
            "UniQueryUpper" => has("upper"),
            "UniQueryXdigit" => has("xdigit"),
            "UniQueryChar" => flag(Attribute::from_number(a[1] as u32).is_of(unit(0))),
            "UniQueryAttr" => self.uni_name(p(0)).and_then(|n| Attribute::named(&n)).map_or(0, |x| code(x.number())),
            "UniQueryNumericValue" => int(numeric_value(unit(0)).unwrap_or(-1)),
            "UniQueryCharType" => self.uni_char_types().map_or(0, |at| code(at) + u64::from(CHAR_TYPES.index(unit(0))) * CHAR_TYPE_BYTES as u64),
            "UniQueryCharTypeTable" => {
                if let Some(at) = self.uni_char_types() {
                    self.write_out_at(p(0), CHAR_TYPES.types.len() as u32);
                    if !p(1).is_null() { let _ = self.uni_put_pointer(p(1), at); }
                }
                code(ULS_SUCCESS)
            }
            "UniQueryStringType" => code(self.uni_string_type(p(0), a[1] as i32, p(2), a[3] as u32)),
            "UniCreateAttrObject" => code(self.uni_create(a[0], p(1), p(2), |names, _| Attribute::of_names(names).map(Object::Attributes))),
            "UniQueryCharAttr" => flag(self.uni_state().attributes(a[0]).is_some_and(|x| x.is_of(unit(1)))),
            "UniScanForAttr" => code(self.uni_scan(a[0], p(1), size(2), a[3] as u32 != 0, p(4))),
            "UniFreeAttrObject" => code(self.uni_free_object(a[0], |o| matches!(o, Object::Attributes(_)))),

            "UniTolower" => code(Casing::Unicode.lower_unit(unit(0)).into()),
            "UniToupper" => code(Casing::Unicode.upper_unit(unit(0)).into()),
            "UniTransLower" => code(self.uni_casing(a[0]).map_or(unit(1), |x| x.lower_unit(unit(1))).into()),
            "UniTransUpper" => code(self.uni_casing(a[0]).map_or(unit(1), |x| x.upper_unit(unit(1))).into()),
            "UniStrlwr" => self.uni_change(a[0], |c| Casing::Unicode.lower(c)),
            "UniStrupr" => self.uni_change(a[0], |c| Casing::Unicode.upper(c)),
            "UniStrcmpi" => int(self.uni_compare_caseless(a[0], p(1), p(2), MAX_TEXT)),
            "UniStrncmpi" => int(self.uni_compare_caseless(a[0], p(1), p(2), size(3))),
            "UniCreateTransformObject" => code(self.uni_create(a[0], p(1), p(2), |name, casing| Transform::named(name, casing).map(Object::Transform))),
            "UniTransformStr" => code(self.uni_transform(a[0], [p(1), p(2), p(3), p(4)])),
            "UniFreeTransformObject" => code(self.uni_free_object(a[0], |o| matches!(o, Object::Transform(_)))),

            "UniCreateLocaleObject" => code(self.uni_create_locale(a[0] as u32, p(1), p(2))),
            "UniQueryLocaleObject" => code(self.uni_query_locale(a[0], a[1] as i32, a[2] as u32, p(3))),
            "UniFreeLocaleObject" => code(self.uni_free_object(a[0], |o| matches!(o, Object::Locale(_)))),
            "UniFreeMem" => code(self.uni_take_back(a[0], Given::Memory)),
            "UniQueryLocaleInfo" => code(self.uni_info(a[0], p(1))),
            "UniFreeLocaleInfo" => code(self.uni_take_back(a[0], Given::Info)),
            "UniQueryLocaleItem" => code(self.uni_item(a[0], a[1] as u32, p(2))),
            "UniQueryLocaleValue" => code(self.uni_value(a[0], a[1] as u32, p(2))),
            "UniQueryLocaleList" => code(self.uni_locale_list(a[0] as u32, p(1), a[2] as i32)),
            "UniLocaleStrToToken" => code(self.uni_token_of(a[0] as u32, p(1), p(2))),
            "UniLocaleTokenToStr" => code(self.uni_token_name(a[0] as u32, a[1] as u32, p(2))),
            "UniMapCtryToLocale" => code(self.uni_locale_of_country(a[0] as u32, p(1), size(2))),
            "UniQueryLanguageName" => code(self.uni_called(p(0), p(1), p(2), language_name)),
            "UniQueryCountryName" => code(self.uni_called(p(0), p(1), p(2), country_name)),

            "UniStrftime" => self.uni_strftime(a[0], p(1), size(2), p(3), p(4)),
            "UniStrcoll" => int(self.uni_strcoll(a[0], p(1), p(2))),
            "UniStrxfrm" => self.uni_strxfrm(a[0], p(1), p(2), size(3)),
            "UniStrfmon" => self.uni_strfmon(a[0], p(1), size(2), p(3), double),
            "UniStrtod" => code(self.uni_strtod(a[0], a[1], p(2), p(3))),
            "UniStrtol" => code(self.uni_strtol(a[0], a[1], p(2), a[3] as u32, p(4), true)),
            "UniStrtoul" => code(self.uni_strtol(a[0], a[1], p(2), a[3] as u32, p(4), false)),
            "UniStrptime" => self.uni_strptime(a[0], a[1], p(2), p(3)),

            "UniStrlen" => self.uni_text(p(0)).map_or(0, |t| t.len() as u64),
            "UniStrcpy" => self.uni_text(p(1)).map_or(0, |t| self.uni_store(a[0], 0, t, true)),
            "UniStrcat" => self.uni_text(p(0)).zip(self.uni_text(p(1))).map_or(0, |(to, t)| self.uni_store(a[0], to.len(), t, true)),
            "UniStrncat" => self.uni_text(p(0)).zip(self.uni_part(p(1), size(2))).map_or(0, |(to, t)| self.uni_store(a[0], to.len(), t.text, true)),
            "UniStrncpy" => self.uni_copy_part(a[0], p(1), size(2)),
            "UniStrcmp" => int(self.uni_part(p(0), MAX_TEXT).zip(self.uni_part(p(1), MAX_TEXT)).map_or(0, |(x, y)| compared(&x.text, &y.text))),
            "UniStrncmp" => int(self.uni_part(p(0), size(2)).zip(self.uni_part(p(1), size(2))).map_or(0, |(x, y)| compared(&x.text, &y.text))),
            "UniStrchr" | "UniStrrchr" => self.uni_find(a[0], |t| {
                if unit(1) == 0 { return Some(t.len()); }
                let is = |u: &u16| *u == unit(1);
                if name == "UniStrchr" { t.iter().position(is) } else { t.iter().rposition(is) }
            }),
            "UniStrpbrk" => self.uni_text(p(1)).map(CharSet::new).map_or(0, |set| self.uni_find(a[0], |t| t.iter().position(|u| set.has(u)))),
            "UniStrstr" => self.uni_text(p(1)).map_or(0, |part| self.uni_find(a[0], |t| find_part(t, &part))),
            "UniStrspn" | "UniStrcspn" => self.uni_text(p(0)).zip(self.uni_text(p(1)).map(CharSet::new))
                .map_or(0, |(t, set)| t.iter().take_while(|u| set.has(u) == (name == "UniStrspn")).count() as u64),
            "UniStrtok" => self.uni_text(p(1)).map(CharSet::new).map_or(0, |set| self.uni_token(a[0], &set)),
            _ => return None,
        })
    }

    fn uni_state(&self) -> std::sync::MutexGuard<'_, LibUni> { self.shared.libuni.lock_or_recover() }

    // ── The program's memory ─────────────────────────────────────────────

    fn uni_pointer(&self, v: u64) -> GuestPtr {
        if self.is_we() { GuestPtr::wide(v) } else { GuestPtr::narrow(v as u32) }
    }

    /// Store an address, or a `size_t`, at the program's width.
    #[must_use = "a failed write must fail the call"]
    fn uni_put_word(&self, place: GuestPtr, v: u64) -> Option<()> {
        if self.is_we() { self.write_at::<u64>(place, v) } else { self.write_at::<u32>(place, v as u32) }
    }
    #[must_use = "a failed write must fail the call"]
    fn uni_put_pointer(&self, place: GuestPtr, at: u32) -> Option<()> { self.uni_put_word(place, u64::from(at)) }
    fn uni_word_bytes(&self) -> usize { if self.is_we() { 8 } else { 4 } }

    /// The `UniChar`s at `p`: `max` of them, or as many as there are before
    /// a NUL if `to_nul`, a page at a time so that a string beside memory
    /// that is not the program's is read as far as it goes.
    fn uni_units(&self, p: GuestPtr, max: u64, to_nul: bool) -> Units {
        let mut text: Vec<u16> = Vec::new();
        let max = max.min(MAX_TEXT) as usize;
        while text.len() < max {
            let Some(at) = p.checked_add(text.len() as u64 * UNIT) else { return Units { text, end: End::Unreadable } };
            // One that lies across two pages is read whole.
            let units = (at.page_left() / UNIT as usize).clamp(1, max - text.len());
            let Some(bytes) = self.read_bytes_at(at, units * UNIT as usize) else { return Units { text, end: End::Unreadable } };
            let read = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b));
            let before = text.len();
            if to_nul { text.extend(read.take_while(|u| *u != 0)); } else { text.extend(read); }
            if text.len() - before < units { return Units { text, end: End::Nul }; }
        }
        Units { text, end: End::Full }
    }

    /// A whole string, without its NUL.
    fn uni_text(&self, p: GuestPtr) -> Option<Vec<u16>> {
        if p.is_null() { return None; }
        let units = self.uni_units(p, MAX_TEXT, true);
        (units.end == End::Nul).then_some(units.text)
    }

    /// The text of a call that has its size too: `size` characters, or with
    /// -1 those before the NUL.
    fn uni_sized(&self, p: GuestPtr, size: i32) -> Option<Vec<u16>> {
        if size == -1 { return self.uni_text(p); }
        let size = u64::try_from(size).ok().filter(|n| *n <= MAX_TEXT && !p.is_null())?;
        let units = self.uni_units(p, size, false);
        (units.end == End::Full).then_some(units.text)
    }

    /// A string or its first `max` characters. What cannot be read ends it,
    /// unless that is its beginning.
    fn uni_part(&self, p: GuestPtr, max: u64) -> Option<Units> {
        if max == 0 { return Some(Units { text: Vec::new(), end: End::Full }); }
        if p.is_null() { return None; }
        let units = self.uni_units(p, max, true);
        (units.end != End::Unreadable || !units.text.is_empty()).then_some(units)
    }

    /// A short name.
    fn uni_name(&self, p: GuestPtr) -> Option<String> {
        if p.is_null() { return None; }
        let units = self.uni_units(p, MAX_NAMES, true);
        (units.end == End::Nul).then(|| String::from_utf16_lossy(&units.text))
    }

    /// Write `units` (and a NUL) `after` characters past `to`, a string
    /// the call gives back.
    fn uni_store(&self, to: u64, after: usize, mut units: Vec<u16>, nul: bool) -> u64 {
        if nul { units.push(0); }
        let at = self.uni_pointer(to);
        if at.is_null() { return 0; }
        at.checked_add(after as u64 * UNIT).and_then(|at| self.write_bytes_at(at, &to_bytes(&units))).map_or(0, |()| to)
    }

    /// `UniStrncpy`: the characters, then NULs up to `n`.
    fn uni_copy_part(&self, to: u64, from: GuestPtr, n: u64) -> u64 {
        let Some(units) = self.uni_part(from, n) else { return 0 };
        if units.end == End::Unreadable || (units.end == End::Full && (units.text.len() as u64) < n) { return 0; }
        let mut done = units.text.len() as u64;
        if self.uni_store(to, 0, units.text, false) == 0 { return 0; }
        while done < n {
            let count = (n - done).min(CHUNK as u64);
            let zeros = vec![0u8; (count * UNIT) as usize];
            let at = done.checked_mul(UNIT).and_then(|b| self.uni_pointer(to).checked_add(b));
            if at.and_then(|at| self.write_bytes_at(at, &zeros)).is_none() { return 0; }
            done += count;
        }
        to
    }

    /// The address of what `find` finds in the string at `s`, or NULL.
    fn uni_find(&self, s: u64, find: impl FnOnce(&[u16]) -> Option<usize>) -> u64 {
        self.uni_text(self.uni_pointer(s)).and_then(|t| find(&t)).map_or(0, |i| s + i as u64 * UNIT)
    }

    /// `UniStrtok`, which knows one string only: its first token, ended.
    fn uni_token(&self, s: u64, separators: &CharSet) -> u64 {
        let Some(text) = self.uni_text(self.uni_pointer(s)) else { return 0 };
        let Some(start) = text.iter().position(|u| !separators.has(u)) else { return 0 };
        if let Some(len) = text[start..].iter().position(|u| separators.has(u))
            && self.uni_store(s, start + len, vec![0], false) == 0 { return 0; }
        s + start as u64 * UNIT
    }

    /// Change the characters of the string at `s` where it is.
    fn uni_change(&self, s: u64, f: impl Fn(char) -> char) -> u64 {
        self.uni_text(self.uni_pointer(s)).map_or(0, |t| self.uni_store(s, 0, each_char(&t, f), false))
    }

    // ── Objects ──────────────────────────────────────────────────────────

    /// How the locale object `locale` changes case; `None` when it is none.
    fn uni_casing(&self, locale: u64) -> Option<Casing> {
        self.uni_locale(locale).map(|l| Casing::of_language(l.of(Aspect::Characters).language()))
    }

    /// Make an object of the name at `name`, its handle put at `place`.
    fn uni_create(&self, locale: u64, name: GuestPtr, place: GuestPtr, make: impl FnOnce(&str, Casing) -> Option<Object>) -> u32 {
        let Some(casing) = self.uni_casing(locale) else { return ULS_BADOBJECT };
        if place.is_null() || !self.output_ok_at(place, self.uni_word_bytes()) { return ULS_INVALID; }
        let Some(name) = self.uni_name(name) else { return ULS_INVALID };
        make(&name, casing).map_or(ULS_UNSUPPORTED, |object| self.uni_keep(object, place))
    }

    /// Keep `object`, its handle put at `place`.
    fn uni_keep(&self, object: Object, place: GuestPtr) -> u32 {
        let Some(handle) = self.uni_state().keep(object) else { return ULS_NOMEMORY };
        if self.uni_put_pointer(place, handle).is_none() {
            // Another thread took the page away: nobody knows the handle.
            self.uni_state().objects.remove(&handle);
            return ULS_INVALID;
        }
        ULS_SUCCESS
    }

    fn uni_free_object(&self, handle: u64, is_one: impl Fn(&Object) -> bool) -> u32 {
        let mut state = self.uni_state();
        let Some(handle) = u32::try_from(handle).ok().filter(|h| state.objects.get(h).is_some_and(is_one)) else { return ULS_BADOBJECT };
        state.objects.remove(&handle);
        ULS_SUCCESS
    }

    // ── Characters ───────────────────────────────────────────────────────

    /// The table of character types in the program's memory, the same for
    /// as long as it runs.
    fn uni_char_types(&self) -> Option<u32> {
        let mut state = self.uni_state();
        if state.char_types.is_none() {
            let table: Vec<u8> = CHAR_TYPES.types.iter().flat_map(|t| t.to_bytes()).collect();
            state.char_types = self.uni_give(&table);
        }
        state.char_types
    }

    /// `bytes` in memory of Warpine's in the program.
    fn uni_give(&self, bytes: &[u8]) -> Option<u32> {
        let at = self.alloc_for_warpine(bytes.len() as u32)?;
        if self.guest_write_bytes(at, bytes).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(at);
            return None;
        }
        Some(at)
    }

    /// `UniQueryStringType`: a word for each of `size` characters, or, with
    /// a size of -1, for each before the NUL.
    fn uni_string_type(&self, text: GuestPtr, size: i32, out: GuestPtr, kind: u32) -> u32 {
        let Some(kind) = Kind::of(kind) else { return ULS_INVALID };
        let Some(units) = self.uni_sized(text, size) else { return ULS_INVALID };
        if out.is_null() || !self.room_ok_at(out, (units.len() as u64 * UNIT) as u32) { return ULS_INVALID; }
        let words: Vec<u16> = units.iter().map(|&u| kind.word(u)).collect();
        self.write_bytes_at(out, &to_bytes(&words)).map_or(ULS_INVALID, |()| ULS_SUCCESS)
    }

    /// `UniScanForAttr`: the first of `count` characters that has all the
    /// attributes, or with `inverse` none of them.
    fn uni_scan(&self, handle: u64, text: GuestPtr, count: u64, inverse: bool, offset: GuestPtr) -> u32 {
        let Some(attributes) = self.uni_state().attributes(handle) else { return ULS_BADOBJECT };
        if text.is_null() || offset.is_null() { return ULS_INVALID; }
        let mut at = 0;
        while at < count {
            let Some(from) = at.checked_mul(UNIT).and_then(|b| text.checked_add(b)) else { return ULS_INVALID };
            let units = self.uni_units(from, (count - at).min(CHUNK as u64), false);
            let found = units.text.iter().position(|&u| if inverse { attributes.is_nothing_of(u) } else { attributes.is_of(u) });
            if let Some(i) = found {
                return self.uni_put_word(offset, at + i as u64).map_or(ULS_INVALID, |()| ULS_SUCCESS);
            }
            if units.end == End::Unreadable { return ULS_INVALID; }
            at += units.text.len() as u64;
        }
        ULS_NOMATCH
    }

    // ── Case and transforms ──────────────────────────────────────────────

    fn uni_compare_caseless(&self, locale: u64, x: GuestPtr, y: GuestPtr, n: u64) -> i32 {
        let Some(casing) = self.uni_casing(locale) else { return 0 };
        let lower = |t: Units| each_char(&t.text, |c| casing.lower(c));
        self.uni_part(x, n).zip(self.uni_part(y, n)).map_or(0, |(x, y)| compared(&lower(x), &lower(y)))
    }

    /// `UniTransformStr(xform, in, inSize, out, outSize)`. A size of -1 is
    /// a string to its NUL, whose copy then gets one if there is room; it
    /// is not counted. Where the room ends, the text stops at a whole
    /// character, and the sizes say how far it got (**unverified**).
    fn uni_transform(&self, handle: u64, [text, in_size, out, out_size]: [GuestPtr; 4]) -> u32 {
        let Some(transform) = self.uni_state().transform(handle) else { return ULS_UNSUPPORTED };
        let int_bytes = std::mem::size_of::<i32>();
        if !self.output_ok_at(in_size, int_bytes) || !self.output_ok_at(out_size, int_bytes) { return ULS_INVALID; }
        let (Some(size), Some(room)) = (self.read_at::<i32>(in_size), self.read_at::<i32>(out_size).and_then(|r| usize::try_from(r).ok())) else { return ULS_INVALID };
        // The buffer may be smaller than its size says, as long as what
        // the text becomes fits: only its beginning can be asked for here.
        if room > 0 && !self.output_ok_at(out, UNIT as usize) { return ULS_INVALID; }
        let Some(units) = self.uni_sized(text, size) else { return ULS_INVALID };
        let done = transform.apply(&units, room);
        let mut bytes = to_bytes(&done.text);
        if size == -1 && done.text.len() < room { bytes.extend([0; UNIT as usize]); }
        if (!bytes.is_empty() && self.write_bytes_at(out, &bytes).is_none())
            || self.write_at(in_size, done.taken as i32).is_none()
            || self.write_at(out_size, done.text.len() as i32).is_none() { return ULS_INVALID; }
        if done.taken < units.len() { ULS_BUFFERFULL } else { ULS_SUCCESS }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::formats::ULS_RANGE;
    use crate::loader::Loader;

    /// A program's memory, a call at a time.
    struct Program { l: Loader, at: u32 }

    impl Program {
        fn new() -> Self {
            let l = Loader::new_mock();
            let at = l.alloc_zeroed(0x4000).expect("memory");
            Self { l, at }
        }
        /// `text` with its NUL, 0x100 bytes past the last one.
        fn put(&mut self, text: &str) -> u64 {
            let mut units: Vec<u16> = text.encode_utf16().collect();
            units.push(0);
            self.put_units(&units)
        }
        fn put_units(&mut self, units: &[u16]) -> u64 {
            let at = self.at;
            self.at += 0x100;
            self.l.guest_write_bytes(at, &to_bytes(units)).expect("room");
            u64::from(at)
        }
        fn call(&self, name: &str, args: &[u64]) -> u64 {
            let mut a = [0; ARGS];
            a[..args.len()].copy_from_slice(args);
            self.l.uni_call(name, a, &|_| None).expect(name)
        }
        fn text(&self, at: u64) -> String { String::from_utf16_lossy(&self.l.uni_text(GuestPtr::narrow(at as u32)).expect("a string")) }
        fn word(&self, at: u64) -> u32 { self.l.guest_read::<u32>(at as u32).expect("a word") }
    }

    #[test]
    fn every_row_has_a_call() {
        let l = Loader::new_mock();
        let rows: Vec<_> = (0..1024).filter_map(|n| super::super::api_registry::find(LIBUNI_BASE + n)).collect();
        assert!(rows.len() >= 61, "{}", rows.len());
        for row in rows {
            assert!(l.uni_call(row.name, [0; ARGS], &|_| None).is_some(), "{} has no arm", row.name);
            assert!(usize::from(row.argc) <= ARGS);
        }
        assert_eq!(l.uni_call("UniMakeKey", [0; ARGS], &|_| None), None);
    }

    #[test]
    fn strings_as_the_c_library_has_them() {
        let mut p = Program::new();
        let (s, part, set) = (p.put("Grüße aus 台北"), p.put("aus"), p.put("üß"));
        assert_eq!(p.call("UniStrlen", &[s]), 12);
        assert_eq!(p.call("UniStrchr", &[s, u64::from(b'e')]), s + 8);
        assert_eq!(p.call("UniStrchr", &[s, 0]), s + 24, "the NUL is part of it");
        assert_eq!(p.call("UniStrrchr", &[s, u64::from(b' ')]), s + 18);
        assert_eq!(p.call("UniStrchr", &[s, u64::from(b'x')]), 0);
        assert_eq!(p.call("UniStrstr", &[s, part]), s + 12);
        assert_eq!(p.call("UniStrstr", &[part, s]), 0);
        assert_eq!(p.call("UniStrpbrk", &[s, set]), s + 4);
        assert_eq!(p.call("UniStrcspn", &[s, set]), 2);
        assert_eq!(p.call("UniStrspn", &[s, s]), 12);
        let to = p.put("");
        assert_eq!(p.call("UniStrcpy", &[to, part]), to);
        assert_eq!(p.call("UniStrcat", &[to, set]), to);
        assert_eq!(p.call("UniStrncat", &[to, s, 2]), to);
        assert_eq!(p.text(to), "ausüßGr");
        assert_eq!(p.call("UniStrncpy", &[to, s, 2]), to);
        assert_eq!(p.text(to), "GrsüßGr", "no NUL was written");
        assert_eq!(p.call("UniStrncpy", &[to, part, 7]), to);
        assert_eq!(p.l.guest_read_bytes(to as u32, 14).expect("read"), [b'a', 0, b'u', 0, b's', 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn strings_compare() {
        let mut p = Program::new();
        let (a, b, c) = (p.put("Äpfel"), p.put("äPFEL"), p.put("äpfel1"));
        assert_eq!(p.call("UniStrcmp", &[a, a]), 0);
        assert!((p.call("UniStrcmp", &[a, b]) as i32) < 0);
        assert!((p.call("UniStrcmp", &[c, b]) as i32) > 0);
        assert_eq!(p.call("UniStrcmpi", &[0, a, b]), 0);
        assert!((p.call("UniStrcmpi", &[0, a, c]) as i32) < 0);
        assert_eq!(p.call("UniStrncmpi", &[0, a, c, 5]), 0);
        assert_eq!(p.call("UniStrncmp", &[b, c, 1]), 0);
        assert_eq!(p.call("UniStrncmp", &[b, c, 0]), 0);
    }

    /// A string beside memory that is no program's: what comes before the
    /// end is used where the C library would not read on.
    #[test]
    fn strings_beside_the_end_of_memory() {
        let mut p = Program::new();
        let abc = p.put("abc");
        let page = p.l.alloc_zeroed(0x1000).expect("a page");
        let end = u64::from(page) + 0x1000;
        // The mock lets the page after it be read: the string runs into
        // zeros and ends there.
        let s = end - 4;
        p.l.guest_write_bytes(s as u32, &to_bytes(&[u16::from(b'a'), u16::from(b'x')])).expect("in the page");
        assert!((p.call("UniStrncmp", &[s, abc, 9]) as i32) > 0);
        assert_eq!(p.call("UniStrncpy", &[abc, s, 2]), abc);
        assert_eq!(p.text(abc), "axc");
        for name in ["UniStrlen", "UniStrupr", "UniStrchr", "UniStrtok"] {
            assert_eq!(p.call(name, &[0, 0]), 0, "{name} of NULL");
            assert_eq!(p.call(name, &[0xFFFF_FFF0, 0]), 0, "{name} of no memory");
        }
        assert_eq!(p.call("UniStrcpy", &[0, abc]), 0);

        // Before memory of Warpine's own, which no call reads for a program.
        let s = u64::from(crate::loader::constants::DYNAMIC_ALLOC_END) - 4;
        p.l.guest_write_bytes(s as u32, &to_bytes(&[u16::from(b'a'), u16::from(b'z')])).expect("before it");
        assert_eq!(p.l.uni_units(GuestPtr::narrow(s as u32), 9, true).end, End::Unreadable);
        assert!((p.call("UniStrncmp", &[s, abc, 9]) as i32) > 0, "they differ before it");
        assert_eq!(p.call("UniStrncmp", &[s, s, 2]), 0);
        assert_eq!(p.call("UniStrlen", &[s]), 0, "it has no end");
        assert_eq!(p.call("UniStrncpy", &[abc, s, 3]), 0);
        assert_eq!(p.text(abc), "axc", "nothing was copied");
    }

    /// A NULL place or text fails the call and writes nothing at address 0.
    #[test]
    fn null_is_no_place() {
        let mut p = Program::new();
        let (name, text, out, place) = (p.put("de_DE"), p.put("abc"), p.put("---"), p.put(""));
        assert_eq!(p.call("UniLocaleStrToToken", &[UCS, name, 0]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniQueryLocaleValue", &[0, crate::uls::items::LOCI_iCountry.into(), 0]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniQueryStringType", &[text, 3, 0, 1]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniQueryStringType", &[0, 3, out, 1]), u64::from(ULS_INVALID));
        assert_eq!(p.text(out), "---");
        let upper = p.put("upper");
        assert_eq!(p.call("UniCreateTransformObject", &[0, upper, place]), 0);
        let object = p.word(place).into();
        let sizes = p.put_units(&[3, 0, 0, 0, 9, 0]);
        assert_eq!(p.call("UniTransformStr", &[object, text, sizes, 0, sizes + 8]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniTransformStr", &[object, 0, sizes, out, sizes + 8]), u64::from(ULS_INVALID));
        assert_eq!((p.text(out).as_str(), p.word(sizes), p.word(sizes + 8)), ("---", 3, 9));
        // Without room there is nothing to write.
        let sizes = p.put_units(&[3, 0, 0, 0, 0, 0]);
        assert_eq!(p.call("UniTransformStr", &[object, text, sizes, 0, sizes + 8]), u64::from(ULS_BUFFERFULL));
    }

    /// The same source and destination, one inside the other.
    #[test]
    fn strings_may_overlap() {
        let mut p = Program::new();
        let s = p.put("abcdef");
        assert_eq!(p.call("UniStrcpy", &[s, s + 4]), s);
        assert_eq!(p.text(s), "cdef");
        assert_eq!(p.call("UniStrncpy", &[s + 2, s, 3]), s + 2);
        assert_eq!(p.text(s), "ccde");
    }

    /// Long texts take time in proportion to their length.
    #[test]
    fn a_long_search_ends_soon() {
        let mut p = Program::new();
        const LEN: usize = 1024 * 1024;
        let long = |p: &mut Program, units: &mut dyn Iterator<Item = u16>| {
            let mut units: Vec<u16> = units.collect();
            units.push(0);
            let at = p.l.alloc_zeroed(units.len() as u32 * 2).expect("memory");
            p.l.guest_write_bytes(at, &to_bytes(&units)).expect("room");
            u64::from(at)
        };
        let a = u16::from(b'a');
        let text = long(&mut p, &mut std::iter::repeat_n(a, LEN));
        let part = long(&mut p, &mut std::iter::repeat_n(a, LEN / 2).chain([u16::from(b'b')]));
        // Every letter of the set is looked at before the one that is there.
        let set = long(&mut p, &mut (0..LEN).map(|i| 0x4E00 + (i % 0x5000) as u16).chain([a]));
        let begun = std::time::Instant::now();
        assert_eq!(p.call("UniStrstr", &[text, part]), 0);
        assert_eq!(p.call("UniStrspn", &[text, set]), LEN as u64);
        assert!(begun.elapsed().as_secs() < 20, "{:?}", begun.elapsed());
        let (s, part) = (p.put("aabaabaaab"), p.put("aabaaa"));
        assert_eq!(p.call("UniStrstr", &[s, part]), s + 6);
    }

    /// What a WE program gets: places and pointers of 8 bytes.
    #[test]
    fn a_we_programs_words_are_whole() {
        let mut p = Program::new();
        p.l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let whole = |p: &Program, at: u64| p.l.guest_read::<u64>(at as u32).expect("a word");
        let dirty = [0xFFFF_u16; 8];
        let (place, name) = (p.put_units(&dirty), p.put("en_IN"));
        assert_eq!(p.call("UniCreateLocaleObject", &[UCS, name, place]), 0);
        let india = whole(&p, place);
        assert_eq!(p.l.uni_locale(india).expect("its handle").name(None), "en_IN");
        assert_eq!(p.call("UniQueryLocaleInfo", &[india, place]), 0);
        let info = whole(&p, place);
        // Ten pointers, ten shorts, room to the next eighth byte, four pointers.
        for (at, want) in [(0, "."), (32, "₹"), (72, "-"), (104, "DB"), (128, ")")] {
            let text = whole(&p, info + at);
            assert_eq!(p.text(text), want, "at {at}");
        }
        assert_eq!(p.l.guest_read::<u16>(info as u32 + 80), Some(2));
        assert_eq!(p.call("UniFreeLocaleInfo", &[info]), 0);

        let (names, text) = (p.put("digit"), p.put("ab1"));
        assert_eq!(p.call("UniCreateAttrObject", &[0, names, place]), 0);
        let object = whole(&p, place);
        p.l.guest_write_bytes(place as u32, &to_bytes(&dirty)).expect("room");
        assert_eq!(p.call("UniScanForAttr", &[object, text, 3, 0, place]), 0);
        assert_eq!(whole(&p, place), 2, "a size_t");
        let (x, y) = (p.put("a"), p.put("b"));
        assert_eq!(p.call("UniStrcmp", &[x, y]), u64::MAX, "an int less than 0");
        let past = |at: u64| at + (1 << 32);
        assert_eq!(p.call("UniStrlen", &[past(x)]), 0, "no address is cut to its low half");
        assert_eq!(p.call("UniFreeAttrObject", &[past(object)]), u64::from(ULS_BADOBJECT));
    }

    /// Of several threads that free one block, one does.
    #[test]
    fn a_block_is_freed_once() {
        let mut p = Program::new();
        let place = p.put("");
        for _ in 0..50 {
            assert_eq!(p.call("UniQueryLocaleItem", &[0, 1, place]), 0);
            let at = u64::from(p.word(place));
            let p = &p;
            let freed = std::thread::scope(|s| {
                let all = [(); 4].map(|()| s.spawn(move || p.call("UniFreeMem", &[at])));
                all.into_iter().map(|t| t.join().expect("a thread")).filter(|rc| *rc == 0).count()
            });
            assert_eq!(freed, 1);
        }
    }

    #[test]
    fn a_token_is_ended() {
        let mut p = Program::new();
        let (s, sep, none) = (p.put(";; eins, zwei"), p.put(";, "), p.put(" ;"));
        let token = p.call("UniStrtok", &[s, sep]);
        assert_eq!((token, p.text(token).as_str()), (s + 6, "eins"));
        assert_eq!(p.call("UniStrtok", &[none, sep]), 0);
        assert_eq!(p.text(token), "eins");
    }

    #[test]
    fn characters_and_attributes() {
        let mut p = Program::new();
        assert_eq!(["UniQueryUpper", "UniQueryLower", "UniQueryXdigit"].map(|n| p.call(n, &[0, u64::from(b'A')])), [1, 0, 1]);
        assert_eq!(p.call("UniQueryAlpha", &[5, u64::from(b'A')]), 0, "no locale object");
        assert_eq!(p.call("UniQueryAlpha", &[0, 0xABCD_0041]), 1, "a UniChar is the low half");
        assert_eq!(p.call("UniQueryNumericValue", &[u64::from(b'z')]), u64::MAX);
        let (names, bad, place) = (p.put("alpha xdigit"), p.put("alpha _latin"), p.put(""));
        let one = p.put("upper");
        assert_eq!(p.call("UniQueryChar", &[u64::from(b'A'), p.call("UniQueryAttr", &[one])]), 1);
        assert_eq!(p.call("UniQueryAttr", &[bad]), 0);
        assert_eq!(p.call("UniCreateAttrObject", &[0, names, place]), 0);
        let object = u64::from(p.word(place));
        assert_eq!((*b"cg1").map(|c| p.call("UniQueryCharAttr", &[object, u64::from(c)])), [1, 0, 0]);
        let (text, offset) = (p.put("12 xyc9"), p.put(""));
        assert_eq!(p.call("UniScanForAttr", &[object, text, 7, 0, offset]), 0);
        assert_eq!(p.word(offset), 5);
        assert_eq!(p.call("UniScanForAttr", &[object, text, 7, 1, offset]), 0);
        assert_eq!(p.word(offset), 2, "neither letter nor digit");
        assert_eq!(p.call("UniScanForAttr", &[object, text, 5, 0, offset]), u64::from(ULS_NOMATCH));
        assert_eq!(p.call("UniCreateAttrObject", &[0, bad, place]), u64::from(ULS_UNSUPPORTED));
        assert_eq!(p.call("UniCreateAttrObject", &[9, names, place]), u64::from(ULS_BADOBJECT));
        assert_eq!(p.call("UniCreateAttrObject", &[0, names, 0]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniFreeTransformObject", &[object]), u64::from(ULS_BADOBJECT));
        assert_eq!([(); 2].map(|()| p.call("UniFreeAttrObject", &[object])), [0, u64::from(ULS_BADOBJECT)]);
        assert_eq!(p.call("UniScanForAttr", &[object, text, 7, 0, offset]), u64::from(ULS_BADOBJECT));
    }

    #[test]
    fn the_table_of_types() {
        let mut p = Program::new();
        let (count, table) = (p.put(""), p.put(""));
        assert_eq!(p.call("UniQueryCharTypeTable", &[count, table]), 0);
        assert_eq!(p.word(count) as usize, CHAR_TYPES.types.len());
        let (text, out) = (p.put("A漢"), p.put(""));
        assert_eq!(p.call("UniQueryStringType", &[text, 2, out, 6]), 0);
        for (i, c) in "A漢".chars().enumerate() {
            let index = p.l.guest_read::<u16>(out as u32 + 2 * i as u32).expect("an index");
            let at = u64::from(p.word(table)) + u64::from(index) * 8;
            assert_eq!(p.call("UniQueryCharType", &[u64::from(u32::from(c))]), at);
            assert_eq!(p.l.guest_read_bytes(at as u32, 8).expect("a type"), CHAR_TYPES.get(u32::from(c) as u16).to_bytes());
        }
        assert_eq!(p.call("UniQueryStringType", &[text, u64::from(u32::MAX), out, 1]), 0, "to the NUL");
        for (size, kind) in [(2, 0), (2, 10), (0xFFFF_FFFE, 1), (0x7FFF_FFFF, 1)] {
            assert_eq!(p.call("UniQueryStringType", &[text, size, out, kind]), u64::from(ULS_INVALID), "{size:#x} {kind}");
        }
    }

    #[test]
    fn case_and_transforms() {
        let mut p = Program::new();
        assert_eq!(p.call("UniToupper", &[0xE9]), 0xC9);
        assert_eq!(p.call("UniTransLower", &[0, 0xC9]), 0xE9);
        assert_eq!(p.call("UniTransLower", &[7, 0xC9]), 0xC9, "no locale object");
        let s = p.put("os2 größe");
        assert_eq!(p.call("UniStrupr", &[s]), s);
        assert_eq!(p.text(s), "OS2 GRÖßE");
        let (kana, place, text, out) = (p.put("kana"), p.put(""), p.put("ガギ"), p.put("--------"));
        assert_eq!(p.call("UniCreateTransformObject", &[0, kana, place]), 0);
        let object = u64::from(p.word(place));
        let sizes = p.put_units(&[0xFFFF, 0xFFFF, 0, 0, 8, 0]);
        assert_eq!(p.call("UniTransformStr", &[object, text, sizes, out, sizes + 8]), 0);
        assert_eq!((p.text(out).as_str(), p.word(sizes), p.word(sizes + 8)), ("ｶﾞｷﾞ", 2, 4));
        let sizes = p.put_units(&[2, 0, 0, 0, 3, 0]);
        assert_eq!(p.call("UniTransformStr", &[object, text, sizes, out, sizes + 8]), u64::from(ULS_BUFFERFULL));
        assert_eq!((p.word(sizes), p.word(sizes + 8)), (1, 2), "one letter with its mark");
        assert_eq!(p.call("UniTransformStr", &[place, text, sizes, out, sizes + 8]), u64::from(ULS_UNSUPPORTED));
        assert_eq!(p.call("UniCreateTransformObject", &[0, text, place]), u64::from(ULS_UNSUPPORTED));
    }

    #[test]
    fn objects_are_bounded_and_handles_come_round() {
        let mut state = LibUni::default();
        let make = || Object::Transform(Transform::Compose);
        let first = state.keep(make()).expect("one");
        for _ in 1..MAX_OBJECTS { state.keep(make()).expect("another"); }
        assert_eq!(state.keep(make()), None);
        state.objects.remove(&(first + 1));
        let next = state.keep(make()).expect("room again");
        assert_ne!(next, first + 1, "a handle is not used again at once");
    }

    const UCS: u64 = 3;
    const MBS: u64 = 2;
    const TOKEN: u64 = 1;

    impl Program {
        /// The locale object of a name.
        fn locale(&mut self, name: &str) -> u64 {
            let (name, place) = (self.put(name), self.put(""));
            assert_eq!(self.call("UniCreateLocaleObject", &[UCS, name, place]), 0);
            u64::from(self.word(place))
        }
        fn item(&mut self, locale: u64, item: u32) -> String {
            let place = self.put("");
            assert_eq!(self.call("UniQueryLocaleItem", &[locale, item.into(), place]), 0);
            let at = u64::from(self.word(place));
            let text = self.text(at);
            assert_eq!([(); 2].map(|()| self.call("UniFreeMem", &[at])), [0, u64::from(ULS_BADOBJECT)]);
            text
        }
    }

    #[test]
    fn locale_objects() {
        use crate::uls::items::*;
        let mut p = Program::new();
        let japan = p.locale("ja_JP");
        assert_eq!([LOCI_sMonthName1, LOCI_sCurrency, LOCI_iCountry, LOCI_xLocaleToken, LOCI_sName | LOCI_NOUSEROVERRIDE].map(|i| p.item(japan, i)), ["1月", "¥", "81", "504a616a", "ja_JP"]);
        assert_eq!(p.item(0, LOCI_sMonthName1), "January", "NULL is UNIV");
        let place = p.put("");
        assert_eq!(p.call("UniQueryLocaleValue", &[japan, LOCI_iCountry.into(), place]), 0);
        assert_eq!(p.word(place), 81);
        assert_eq!(p.call("UniQueryLocaleValue", &[japan, LOCI_sName.into(), place]), 0);
        assert_eq!(p.word(place), 0);
        assert_eq!(p.call("UniQueryLocaleValue", &[japan, 137, place]), u64::from(ULS_BADOBJECT));
        assert_eq!(p.call("UniQueryLocaleItem", &[japan, 137, place]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniQueryLocaleItem", &[japan + 1, 1, place]), u64::from(ULS_BADOBJECT));
        assert_eq!(p.call("UniQueryLocaleItem", &[japan, 1, 0]), u64::from(ULS_INVALID));
        for (name, want) in [("eo_EO", ULS_UNSUPPORTED), ("?", ULS_INVALID)] {
            let name = p.put(name);
            assert_eq!(p.call("UniCreateLocaleObject", &[UCS, name, place]), u64::from(want));
        }
        assert_eq!(p.call("UniCreateLocaleObject", &[MBS, 0xFFFF_FFF0, place]), u64::from(ULS_INVALID), "no memory is not the empty name");
        assert_eq!(p.call("UniCreateLocaleObject", &[4, place, place]), u64::from(ULS_INVALID));
        assert_eq!([(); 2].map(|()| p.call("UniFreeLocaleObject", &[japan])), [0, u64::from(ULS_BADOBJECT)]);
    }

    /// The letters of Turkish need its locale.
    #[test]
    fn a_locale_decides_the_case() {
        let mut p = Program::new();
        let turkish = p.locale("tr_TR");
        let i = u64::from(b'i');
        assert_eq!((p.call("UniTransUpper", &[turkish, i]), p.call("UniTransUpper", &[0, i])), (0x130, 0x49));
        let (upper, place, text, out, sizes) = (p.put("upper"), p.put(""), p.put("ki"), p.put("----"), p.put_units(&[2, 0, 0, 0, 9, 0]));
        assert_eq!(p.call("UniCreateTransformObject", &[turkish, upper, place]), 0);
        assert_eq!(p.call("UniTransformStr", &[p.word(place).into(), text, sizes, out, sizes + 8]), 0);
        assert_eq!(p.text(out), "Kİ--");
    }

    #[test]
    fn locales_have_names_and_tokens() {
        let mut p = Program::new();
        let mixed = "ja_JP ja_JP ja_JP ja_JP ja_JP zh_TW";
        let (object, place) = (p.locale(mixed), p.put(""));
        let all = u64::MAX;
        assert_eq!(p.call("UniQueryLocaleObject", &[object, all, UCS, place]), 0);
        assert_eq!(p.text(p.word(place).into()), mixed);
        assert_eq!(p.call("UniQueryLocaleObject", &[object, 5, MBS, place]), 0);
        assert_eq!(p.l.guest_read_bytes(p.word(place), 6).expect("a name"), b"zh_TW\0");
        assert_eq!(p.call("UniQueryLocaleObject", &[object, all, TOKEN, place]), u64::from(ULS_UNSUPPORTED));
        assert_eq!(p.call("UniQueryLocaleObject", &[object, 0, TOKEN, place]), 0);
        let token = p.word(place);
        assert_eq!(p.word(token.into()).to_le_bytes(), *b"jaJP");
        assert_eq!(p.call("UniCreateLocaleObject", &[TOKEN, token.into(), place]), 0);
        for (category, kind) in [(6, UCS), (-2i64 as u64, UCS), (0, 0), (0, 4)] { assert_eq!(p.call("UniQueryLocaleObject", &[object, category, kind, place]), u64::from(ULS_INVALID)); }
        // The mock's environment says nothing: the session's locale.
        assert_eq!(p.call("UniQueryLocaleObject", &[0, all, UCS, place]), 0);
        assert_eq!(p.text(p.word(place).into()), "en_US");

        let german = p.put("de-DE");
        assert_eq!(p.call("UniLocaleStrToToken", &[UCS, german, place]), 0);
        let token = p.word(place);
        assert_eq!(p.call("UniLocaleTokenToStr", &[token.into(), UCS, place]), 0);
        assert_eq!(p.text(p.word(place).into()), "de_DE");
        assert_eq!(p.call("UniLocaleTokenToStr", &[1, UCS, place]), u64::from(ULS_INVALID));
    }

    #[test]
    fn a_locales_conventions() {
        let mut p = Program::new();
        let (india, place) = (p.locale("en_IN"), p.put(""));
        assert_eq!(p.call("UniQueryLocaleInfo", &[india, place]), 0);
        let info = u64::from(p.word(place));
        let member = |i: u64| u64::from(p.word(info + 4 * i));
        assert_eq!([0, 1, 3, 4, 9, 15, 18].map(|i| p.text(member(i))), [".", ",", "INR ", "₹", "-", "DB", ")"]);
        assert_eq!(p.l.guest_read_bytes(member(2) as u32, 6).expect("groups"), [3, 0, 2, 0, 0, 0]);
        assert_eq!(p.l.guest_read_bytes(info as u32 + 40, 20).expect("numbers").as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect::<Vec<_>>(), [2, 2, 1, 0, 1, 0, 1, 1, 0, 0]);
        assert_eq!(p.call("UniFreeMem", &[info]), u64::from(ULS_BADOBJECT), "it has a call of its own");
        assert_eq!([(); 2].map(|()| p.call("UniFreeLocaleInfo", &[info])), [0, u64::from(ULS_BADOBJECT)]);
        assert_eq!(p.call("UniFreeMem", &[place]), u64::from(ULS_BADOBJECT), "the program's own memory");
    }

    #[test]
    fn dates_go_out_and_come_in() {
        let mut p = Program::new();
        let locale = p.locale("de_DE");
        // 2026-01-05 09:07:03, a Monday.
        let monday = p.put("");
        for (i, field) in [3u32, 7, 9, 5, 0, 126, 1, 4, 0].into_iter().enumerate() { p.l.guest_write(monday as u32 + 4 * i as u32, field).expect("room"); }
        let (format, out) = (p.put("%A, %d. %B %Y"), p.put(""));
        const TEXT: &str = "Montag, 05. Januar 2026";
        assert_eq!(p.call("UniStrftime", &[locale, out, 100, format, monday]), 23);
        assert_eq!(p.text(out), TEXT);
        // 23 characters and the NUL have to fit.
        assert_eq!([24, 23, 1, 0].map(|room| p.call("UniStrftime", &[locale, out, room, format, monday])), [23, 0, 0, 0]);
        for args in [[locale, 0, 100, format, monday], [locale, out, 100, 0, monday], [locale, out, 100, format, 0], [9, out, 100, format, monday]] {
            assert_eq!(p.call("UniStrftime", &args), 0, "{args:?}");
        }
        let (text, tm) = (p.put(&format!("{TEXT} und mehr")), p.put(""));
        assert_eq!(p.call("UniStrptime", &[locale, text, format, tm]), text + 46);
        assert_eq!([3, 4, 5, 6, 7].map(|i| p.word(tm + 4 * i)), [5, 0, 126, 1, 4]);
        for args in [[locale, format, format, tm], [locale, 0, format, tm], [locale, text, 0, tm], [locale, text, format, 0], [9, text, format, tm]] {
            assert_eq!(p.call("UniStrptime", &args), 0, "{args:?}");
        }
    }

    #[test]
    fn numbers_are_read_at_the_programs_width() {
        let mut p = Program::new();
        let german = p.locale("de_DE");
        let (text, end, result) = (p.put(" 1.234,5 Euro"), p.put("------"), p.put("------"));
        assert_eq!(p.call("UniStrtod", &[german, text, end, result]), 0);
        // No separators of thousands, as in C.
        assert_eq!((p.l.guest_read::<f64>(result as u32), p.word(end)), (Some(1.0), text as u32 + 4));
        assert_eq!(p.call("UniStrtod", &[german, text + 6, 0, result]), 0);
        assert_eq!(p.l.guest_read::<f64>(result as u32), Some(234.5));
        let huge = p.put("-1e999");
        assert_eq!((p.call("UniStrtod", &[0, huge, 0, result]), p.l.guest_read::<f64>(result as u32)), (ULS_RANGE.into(), Some(f64::NEG_INFINITY)));
        let bad = |p: &Program, args: &[u64]| ["UniStrtol", "UniStrtoul"].map(|name| p.call(name, args) as u32);
        assert_eq!(bad(&p, &[9, text, end, 10, result]), [ULS_BADOBJECT; 2]);
        for args in [[0, text, end, 10, 0], [0, 0, end, 10, result], [0, text, end, 1, result], [0, text, end, 37, result], [0, text, end, u64::from(u32::MAX), result]] {
            assert_eq!(bad(&p, &args), [ULS_INVALID; 2], "{args:x?}");
        }

        let number = p.put("-3000000000");
        assert_eq!((p.call("UniStrtol", &[0, number, end, 10, result]), p.word(result), p.word(result + 4)), (ULS_RANGE.into(), 0x8000_0000, 0xFFF0_0000), "a long is 4 bytes, the rest the infinity's");
        assert_eq!((p.call("UniStrtoul", &[0, number, end, 10, result]), p.word(result)), (0, 3_000_000_000u32.wrapping_neg()));
        p.l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!((p.call("UniStrtol", &[0, number, end, 10, result]), p.l.guest_read::<i64>(result as u32)), (0, Some(-3_000_000_000)), "and 8 in WE");
        assert_eq!(p.l.guest_read::<u64>(end as u32), Some(number + 22));
    }

    #[test]
    fn money_takes_as_many_amounts_as_asked() {
        let mut p = Program::new();
        let (taiwan, format, out) = (p.locale("zh_TW"), p.put("%n + %n"), p.put(""));
        let of = |p: &Program, room: u64, amounts: &[f64]| p.l.uni_call("UniStrfmon", [taiwan, out, room, format, 0, 0], &|i| amounts.get(i).copied());
        let both = [1.0, -2.5];
        assert_eq!(of(&p, 100, &both), Some(18));
        assert_eq!(p.text(out), "NT$1.00 + -NT$2.50");
        let failed = Some(u64::MAX);
        assert_eq!([of(&p, 100, &both[..1]), of(&p, 0, &both), of(&p, 18, &both), of(&p, 19, &both)], [failed, failed, failed, Some(18)]);
    }

    #[test]
    fn texts_are_sorted_by_the_language() {
        let mut p = Program::new();
        let (swedish, german) = (p.locale("sv_SE"), p.locale("de_DE"));
        let (a, z, key, other) = (p.put("Äpfel"), p.put("Zug"), p.put(""), p.put(""));
        let sign = |v: u64| (v as i32).signum();
        assert_eq!([swedish, german, 0].map(|l| sign(p.call("UniStrcoll", &[l, a, z]))), [1, -1, -1]);
        assert_eq!([[9, a, z], [0, 0, z], [0, a, a]].map(|args| p.call("UniStrcoll", &args)), [0; 3]);

        let len = p.call("UniStrxfrm", &[swedish, 0, a, 0]);
        assert!(len > 0);
        // No room for the NUL: how much there has to be, and nothing written.
        assert_eq!((p.call("UniStrxfrm", &[swedish, key, a, len]), p.text(key)), (len, String::new()));
        assert_eq!((p.call("UniStrxfrm", &[swedish, key, a, len + 1]), p.call("UniStrlen", &[key])), (len, len));
        assert!(p.call("UniStrxfrm", &[swedish, other, z, 0x80]) > 0);
        assert_eq!(sign(p.call("UniStrcmp", &[key, other])), 1);
        assert_eq!([[9, 0, a, 0], [0, 0, 0, 0]].map(|args| p.call("UniStrxfrm", &args)), [0; 2]);
    }

    #[test]
    fn lists_and_names() {
        let mut p = Program::new();
        let out = u64::from(p.l.alloc_zeroed(0x1000).expect("a page"));
        assert_eq!(p.call("UniMapCtryToLocale", &[88, out, 6]), 0);
        assert_eq!(p.text(out), "zh_TW");
        assert_eq!(p.call("UniMapCtryToLocale", &[88, out, 5]), u64::from(ULS_BUFFERFULL));
        assert_eq!(p.call("UniMapCtryToLocale", &[5, out, 8]), u64::from(ULS_INVALID));
        assert_eq!(p.call("UniQueryLocaleList", &[1, out, 2048]), 0);
        let (mut at, mut names) = (out, Vec::new());
        loop {
            let name = p.text(at);
            if name.is_empty() { break; }
            at += (name.len() as u64 + 1) * 2;
            names.push(name);
        }
        assert_eq!(names, crate::uls::locale::list());
        assert_eq!(p.call("UniQueryLocaleList", &[2, out, 1]), 0, "none of the user's own");
        assert_eq!(p.text(out), "");
        for (which, room, want) in [(3, 100, ULS_BUFFERFULL), (1, u64::MAX, ULS_BUFFERFULL), (0, 2048, ULS_INVALID), (4, 2048, ULS_INVALID)] {
            assert_eq!(p.call("UniQueryLocaleList", &[which, out, room]), u64::from(want));
        }
        let (ja, tw, no, place) = (p.put("ja"), p.put("TW"), p.put("!"), p.put(""));
        assert_eq!(p.call("UniQueryCountryName", &[tw, ja, place]), 0);
        assert_eq!(p.text(p.word(place).into()), "台湾");
        assert_eq!(p.call("UniQueryLanguageName", &[ja, ja, place]), 0);
        assert_eq!(p.text(p.word(place).into()), "日本語");
        assert_eq!(p.call("UniQueryLanguageName", &[no, ja, place]), u64::from(ULS_INVALID));
    }

    /// The program's memory is used up to the last page.
    #[test]
    fn a_full_memory_gives_no_locale_texts() {
        let mut p = Program::new();
        let (german, place) = (p.locale("de_DE"), p.put(""));
        let ask = |p: &Program| [p.call("UniQueryLocaleItem", &[german, 1, place]), p.call("UniQueryLocaleInfo", &[german, place]),
                                 p.call("UniQueryLocaleObject", &[german, 1, UCS, place])];
        assert_eq!(ask(&p), [0; 3]);
        let mut size = 1 << 30;
        while size >= 4096 { if p.l.alloc_for_warpine(size).is_none() { size /= 2; } }
        assert_eq!(ask(&p), [u64::from(ULS_NOMEMORY); 3]);
    }
}
