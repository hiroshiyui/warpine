// SPDX-License-Identifier: GPL-3.0-or-later
//! LIBUNI's calls about locales (ADR-0234 decisions 2 to 4): the objects,
//! their names and tokens, and their items, put into memory the program
//! gives back with `UniFreeMem` or `UniFreeLocaleInfo`.

use super::super::codepage::cp_encode;
use super::*;
use crate::settings::locale_names::{Aspect, LocaleName};
use crate::uls::items::LOCI_NOUSEROVERRIDE;
use crate::uls::locale::{self, CATEGORIES, Item, Locale, NoLocale};

/// How a locale is told: `UNI_TOKEN_POINTER` and its like.
const UNI_TOKEN_POINTER: u32 = 1;
const UNI_MBS_STRING_POINTER: u32 = 2;
const UNI_UCS_STRING_POINTER: u32 = 3;
/// `UniQueryLocaleList`'s flags.
const UNI_SYSTEM_LOCALES: u32 = 1;
const UNI_USER_LOCALES: u32 = 2;
/// The category of all categories.
const LC_ALL: i32 = -1;

/// What a program has of memory LIBUNI gave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// `UniFreeMem`'s.
    Memory,
    /// A `UniLconv`, `UniFreeLocaleInfo`'s.
    Info,
}

fn code_of(e: NoLocale) -> u32 { match e { NoLocale::Malformed => ULS_INVALID, NoLocale::Unknown => ULS_UNSUPPORTED } }

fn with_nul(text: &str) -> Vec<u16> { text.encode_utf16().chain([0]).collect() }

/// Variable `name` of a program's environment.
pub(super) fn variable(env: &[Vec<u8>], name: &str) -> Option<String> {
    env.iter().find_map(|entry| {
        let at = entry.iter().position(|b| *b == b'=')?;
        entry[..at].eq_ignore_ascii_case(name.as_bytes()).then(|| String::from_utf8_lossy(&entry[at + 1..]).into_owned())
    })
}

impl crate::loader::Loader {
    /// The locales the program's environment says, the user's for the rest
    /// (ADR-0233).
    pub(super) fn uni_environment(&self) -> Locale {
        let env = self.own_environment();
        let var = |name: &str| variable(&env, name);
        let session = self.shared.locale();
        Locale::of_environment(&var, |aspect| session.name(aspect).clone())
    }

    /// The locale of an object, UNIV of NULL; `None` when it is no object.
    pub(super) fn uni_locale(&self, object: u64) -> Option<Locale> {
        if object == 0 { return Some(Locale::default()); }
        match self.uni_state().objects.get(&u32::try_from(object).ok()?)? { Object::Locale(l) => Some((**l).clone()), _ => None }
    }

    /// The name at `spec`, in one of the two kinds of strings.
    fn uni_locale_text(&self, kind: u32, spec: GuestPtr) -> Option<String> {
        match kind {
            UNI_UCS_STRING_POINTER => self.uni_name(spec),
            // What cannot be read is no name, not the empty one.
            UNI_MBS_STRING_POINTER => self.read_at::<u8>(spec).map(|_| self.string_cp_at(spec, self.process_codepage())),
            _ => None,
        }
    }

    pub(super) fn uni_create_locale(&self, kind: u32, spec: GuestPtr, place: GuestPtr) -> u32 {
        if place.is_null() || !self.output_ok_at(place, self.uni_word_bytes()) { return ULS_INVALID; }
        if !(UNI_TOKEN_POINTER..=UNI_UCS_STRING_POINTER).contains(&kind) { return ULS_INVALID; }
        let locale = if spec.is_null() {
            Ok(Locale::default())
        } else if kind == UNI_TOKEN_POINTER {
            self.read_at::<u32>(spec).ok_or(NoLocale::Malformed).and_then(Locale::of_token)
        } else {
            match self.uni_locale_text(kind, spec) {
                Some(name) if name.is_empty() => Ok(self.uni_environment()),
                name => name.ok_or(NoLocale::Malformed).and_then(|n| Locale::named(&n)),
            }
        };
        match locale { Ok(locale) => self.uni_keep(Object::Locale(Box::new(locale)), place), Err(e) => code_of(e) }
    }

    /// `UniQueryLocaleObject`; a NULL object is the environment's here, as
    /// IBM says.
    pub(super) fn uni_query_locale(&self, object: u64, category: i32, kind: u32, place: GuestPtr) -> u32 {
        let category = match category {
            LC_ALL => None,
            n => match usize::try_from(n).ok().and_then(|n| CATEGORIES.get(n)) { Some(a) => Some(*a), None => return ULS_INVALID },
        };
        let Some(locale) = (if object == 0 { Some(self.uni_environment()) } else { self.uni_locale(object) }) else { return ULS_INVALID };
        if kind == UNI_TOKEN_POINTER {
            let Some(token) = locale.token(category) else { return ULS_UNSUPPORTED };
            return self.uni_hand_out(&token.to_le_bytes(), place);
        }
        self.uni_hand_out_name(&locale.name(category), kind, place)
    }

    fn uni_hand_out_name(&self, name: &str, kind: u32, place: GuestPtr) -> u32 {
        match kind {
            UNI_UCS_STRING_POINTER => self.uni_hand_out_text(name, place),
            UNI_MBS_STRING_POINTER => {
                let mut bytes = cp_encode(name, self.process_codepage());
                bytes.push(0);
                self.uni_hand_out(&bytes, place)
            }
            _ => ULS_INVALID,
        }
    }

    pub(super) fn uni_hand_out_text(&self, text: &str, place: GuestPtr) -> u32 { self.uni_hand_out(&to_bytes(&with_nul(text)), place) }

    /// Give the program `bytes`, their address at `place`.
    fn uni_hand_out(&self, bytes: &[u8], place: GuestPtr) -> u32 {
        if place.is_null() || !self.output_ok_at(place, self.uni_word_bytes()) { return ULS_INVALID; }
        let Some(at) = self.uni_give(bytes) else { return ULS_NOMEMORY };
        self.uni_tell(at, Given::Memory, place)
    }

    /// Tell the program at `place` of the block at `at`, now its own.
    fn uni_tell(&self, at: u32, what: Given, place: GuestPtr) -> u32 {
        self.uni_state().given.insert(at, what);
        if self.uni_put_pointer(place, at).is_none() {
            // Another thread took the page away: nobody knows the block.
            self.uni_take_back(at.into(), what);
            return ULS_INVALID;
        }
        ULS_SUCCESS
    }

    /// Take back what LIBUNI gave, and nothing else.
    pub(super) fn uni_take_back(&self, at: u64, what: Given) -> u32 {
        let mut state = self.uni_state();
        let Some(at) = u32::try_from(at).ok().filter(|at| state.given.get(at) == Some(&what)) else { return ULS_BADOBJECT };
        state.given.remove(&at);
        drop(state);
        self.shared.mem_mgr.lock_or_recover().free(at);
        ULS_SUCCESS
    }

    pub(super) fn uni_token_of(&self, kind: u32, name: GuestPtr, place: GuestPtr) -> u32 {
        if place.is_null() { return ULS_INVALID; }
        let Some(name) = self.uni_locale_text(kind, name) else { return ULS_INVALID };
        match Locale::named(&name) {
            Ok(locale) => locale.token(None).map_or(ULS_UNSUPPORTED, |t| self.write_at(place, t).map_or(ULS_INVALID, |()| ULS_SUCCESS)),
            Err(e) => code_of(e),
        }
    }

    pub(super) fn uni_token_name(&self, token: u32, kind: u32, place: GuestPtr) -> u32 {
        Locale::of_token(token).map_or(ULS_INVALID, |l| self.uni_hand_out_name(&l.name(None), kind, place))
    }

    pub(super) fn uni_item(&self, object: u64, item: u32, place: GuestPtr) -> u32 {
        let Some(locale) = self.uni_locale(object) else { return ULS_BADOBJECT };
        locale.item_text(item & !LOCI_NOUSEROVERRIDE).map_or(ULS_INVALID, |text| self.uni_hand_out_text(&text, place))
    }

    /// `UniQueryLocaleValue`: 0 for an item that is a text.
    pub(super) fn uni_value(&self, object: u64, item: u32, place: GuestPtr) -> u32 {
        let value = match self.uni_locale(object).and_then(|l| l.item(item & !LOCI_NOUSEROVERRIDE)) {
            Some(Item::Number(n)) => n,
            Some(Item::Text(_)) => 0,
            None => return ULS_BADOBJECT,
        };
        if place.is_null() { return ULS_INVALID; }
        self.write_at(place, value).map_or(ULS_INVALID, |()| ULS_SUCCESS)
    }

    /// `UniQueryLocaleInfo`: a `UniLconv` at the program's width, what it
    /// points at behind it.
    pub(super) fn uni_info(&self, object: u64, place: GuestPtr) -> u32 {
        let Some(locale) = self.uni_locale(object) else { return ULS_BADOBJECT };
        if place.is_null() || !self.output_ok_at(place, self.uni_word_bytes()) { return ULS_INVALID; }
        let c = locale.conventions();
        let shorts = |g: &[i16]| g.iter().map(|n| *n as u16).collect::<Vec<_>>();
        // The members in their order: ten pointers, ten shorts, four pointers.
        let first = [with_nul(&c.decimal_point), with_nul(&c.thousands_sep), shorts(&c.grouping), with_nul(&c.int_curr_symbol), with_nul(&c.currency_symbol),
                     with_nul(&c.mon_decimal_point), with_nul(&c.mon_thousands_sep), shorts(&c.mon_grouping), with_nul(&c.positive_sign), with_nul(&c.negative_sign)];
        let last = c.signs.map(with_nul);
        let word = self.uni_word_bytes();
        let numbers = (first.len() * word, c.numbers.len() + 1);
        let after = (numbers.0 + numbers.1 * UNIT as usize).next_multiple_of(word);
        let size = after + last.len() * word;
        let texts: Vec<u8> = first.iter().chain(&last).flat_map(|t| to_bytes(t)).collect();
        let Some(at) = self.alloc_for_warpine((size + texts.len()) as u32) else { return ULS_NOMEMORY };

        let mut info = vec![0u8; size];
        for (i, n) in c.numbers.iter().enumerate() { info[numbers.0 + i * 2..][..2].copy_from_slice(&n.to_le_bytes()); }
        let mut text_at = at + size as u32;
        let places = (0..first.len()).map(|i| i * word).chain((0..last.len()).map(|i| after + i * word));
        for (member, text) in places.zip(first.iter().chain(&last)) {
            info[member..][..4].copy_from_slice(&text_at.to_le_bytes());
            text_at += text.len() as u32 * UNIT as u32;
        }
        info.extend(texts);
        if self.guest_write_bytes(at, &info).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(at);
            return ULS_NOMEMORY;
        }
        self.uni_tell(at, Given::Info, place)
    }

    /// `UniMapCtryToLocale`.
    pub(super) fn uni_locale_of_country(&self, country: u32, out: GuestPtr, room: u64) -> u32 {
        locale::of_country(country).map_or(ULS_INVALID, |name| self.uni_fill(&with_nul(&name), out, room))
    }

    fn uni_fill(&self, units: &[u16], out: GuestPtr, room: u64) -> u32 {
        if out.is_null() { return ULS_INVALID; }
        if units.len() as u64 > room { return ULS_BUFFERFULL; }
        self.write_bytes_at(out, &to_bytes(units)).map_or(ULS_INVALID, |()| ULS_SUCCESS)
    }

    /// `UniQueryLocaleList`: the names one after the other, each with its
    /// NUL, and an empty one at the end (**unverified**). A user has none of
    /// their own yet.
    pub(super) fn uni_locale_list(&self, which: u32, out: GuestPtr, room: i32) -> u32 {
        if which == 0 || which & !(UNI_SYSTEM_LOCALES | UNI_USER_LOCALES) != 0 { return ULS_INVALID; }
        let mut units: Vec<u16> = if which & UNI_SYSTEM_LOCALES != 0 { locale::list().iter().flat_map(|n| with_nul(n)).collect() } else { Vec::new() };
        units.push(0);
        self.uni_fill(&units, out, u64::try_from(room).unwrap_or(0))
    }

    /// `UniQueryLanguageName` and `UniQueryCountryName`, by `name`.
    pub(super) fn uni_called(&self, code: GuestPtr, isolang: GuestPtr, place: GuestPtr, name: fn(&str, &str, &LocaleName) -> Option<&'static str>) -> u32 {
        let Some((code, isolang)) = self.uni_name(code).zip(self.uni_name(isolang)) else { return ULS_INVALID };
        let own = self.uni_environment();
        name(&code, &isolang, own.of(Aspect::Messages)).map_or(ULS_INVALID, |text| self.uni_hand_out_text(text, place))
    }
}
