// SPDX-License-Identifier: GPL-3.0-or-later
//! LIBUNI's calls that write and read dates, numbers and money, and that sort
//! texts (ADR-0235).

use super::{MAX_TEXT, UNIT, int};
use super::locales::variable;
use crate::loader::guest_ptr::GuestPtr;
use crate::loader::uconv::{ULS_BADOBJECT, ULS_INVALID, ULS_SUCCESS};
use crate::uls::dates::{TM_BYTES, Tm, strftime, strptime};
use crate::uls::numbers::{BASES, is_out_of_range, strfmon, strtod, strtol};
use crate::uls::sorting::Order;

pub(super) const ULS_RANGE: u32 = 0x0002_0400 | 19;
/// `UniStrfmon`'s, where its text does not fit.
const NOT_WRITTEN: i32 = -1;

impl crate::loader::Loader {
    fn uni_tm(&self, at: GuestPtr) -> Option<Tm> {
        if at.is_null() { return None; }
        self.read_bytes_at(at, TM_BYTES).and_then(|b| Tm::from_bytes(&b))
    }

    /// `UniStrftime`: how many characters it wrote before the NUL, 0 if
    /// `room` does not hold both.
    pub(super) fn uni_strftime(&self, object: u64, out: GuestPtr, room: u64, format: GuestPtr, tm: GuestPtr) -> u64 {
        let Some(locale) = self.uni_locale(object) else { return 0 };
        let Some((format, tm)) = self.uni_text(format).zip(self.uni_tm(tm)) else { return 0 };
        let Some(room) = room.min(MAX_TEXT).checked_sub(1) else { return 0 };
        let tz = variable(&self.own_environment(), "TZ").unwrap_or_default();
        let Some(mut text) = strftime(&locale, &format, &tm, &tz, room as usize) else { return 0 };
        text.push(0);
        if out.is_null() || self.write_bytes_at(out, &super::to_bytes(&text)).is_none() { return 0; }
        text.len() as u64 - 1
    }

    /// `UniStrcoll`: 0 too for what are no two texts and a locale.
    pub(super) fn uni_strcoll(&self, object: u64, a: GuestPtr, b: GuestPtr) -> i32 {
        let Some(order) = self.uni_locale(object).and_then(|l| Order::of(&l)) else { return 0 };
        self.uni_text(a).zip(self.uni_text(b)).map_or(0, |(a, b)| order.compare(&a, &b) as i32)
    }

    /// `UniStrxfrm`: the characters of the key before its NUL, whether `room`
    /// holds both or not.
    pub(super) fn uni_strxfrm(&self, object: u64, out: GuestPtr, text: GuestPtr, room: u64) -> u64 {
        let Some(order) = self.uni_locale(object).and_then(|l| Order::of(&l)) else { return 0 };
        let Some(text) = self.uni_text(text) else { return 0 };
        let mut key = order.key(&text);
        let len = key.len() as u64;
        if out.is_null() || len >= room { return len; }
        key.push(0);
        self.write_bytes_at(out, &super::to_bytes(&key)).map_or(0, |()| len)
    }

    /// `UniStrfmon`: how many characters it wrote before the NUL. The amounts
    /// are `double`'s, from 0 on.
    pub(super) fn uni_strfmon(&self, object: u64, out: GuestPtr, room: u64, format: GuestPtr, double: &dyn Fn(usize) -> Option<f64>) -> u64 {
        let failed = int(NOT_WRITTEN);
        let Some((locale, format)) = self.uni_locale(object).zip(self.uni_text(format)) else { return failed };
        let Some(room) = room.min(MAX_TEXT).checked_sub(1) else { return failed };
        let mut amounts = 0..;
        let Some(mut text) = strfmon(&locale, &format, &mut || double(amounts.next()?), room as usize) else { return failed };
        text.push(0);
        if out.is_null() || self.write_bytes_at(out, &super::to_bytes(&text)).is_none() { return failed; }
        text.len() as u64 - 1
    }

    /// What `UniStrtod` and the two for integers store: the address of what
    /// they did not read, if the program wants it, and the number.
    fn uni_put_number(&self, text_at: u64, taken: usize, end: GuestPtr, result: GuestPtr, number: &[u8], fits: bool) -> u32 {
        let rest = text_at + taken as u64 * UNIT;
        if !end.is_null() && self.uni_put_word(end, rest).is_none() || self.write_bytes_at(result, number).is_none() { return ULS_INVALID; }
        if fits { ULS_SUCCESS } else { ULS_RANGE }
    }

    pub(super) fn uni_strtod(&self, object: u64, text_at: u64, end: GuestPtr, result: GuestPtr) -> u32 {
        let Some(locale) = self.uni_locale(object) else { return ULS_BADOBJECT };
        let Some(text) = self.uni_text(self.uni_pointer(text_at)).filter(|_| !result.is_null()) else { return ULS_INVALID };
        let (value, taken) = strtod(&text, &locale.conventions().decimal_point);
        self.uni_put_number(text_at, taken, end, result, &value.to_le_bytes(), !is_out_of_range(value, &text[..taken]))
    }

    /// `UniStrtol`, or `UniStrtoul` if not `is_signed`: a `long` is as wide
    /// as the program's addresses.
    pub(super) fn uni_strtol(&self, object: u64, text_at: u64, end: GuestPtr, base: u32, result: GuestPtr, is_signed: bool) -> u32 {
        if self.uni_locale(object).is_none() { return ULS_BADOBJECT; }
        if base != 0 && !BASES.contains(&base) || result.is_null() { return ULS_INVALID; }
        let Some(text) = self.uni_text(self.uni_pointer(text_at)) else { return ULS_INVALID };
        let (number, taken) = strtol(&text, base);
        let bytes = self.uni_word_bytes();
        let bits = 8 * bytes as u32;
        let (value, fits) = if is_signed { let (v, fits) = number.signed(bits); (v as u64, fits) } else { number.unsigned(bits) };
        self.uni_put_number(text_at, taken, end, result, &value.to_le_bytes()[..bytes], fits)
    }

    /// `UniStrptime`: the address of what it did not read, or NULL.
    pub(super) fn uni_strptime(&self, object: u64, text_at: u64, format: GuestPtr, place: GuestPtr) -> u64 {
        let Some(locale) = self.uni_locale(object) else { return 0 };
        let Some((text, format)) = self.uni_text(self.uni_pointer(text_at)).zip(self.uni_text(format)) else { return 0 };
        let Some(mut tm) = self.uni_tm(place) else { return 0 };
        let Some(taken) = strptime(&locale, &text, &format, &mut tm) else { return 0 };
        self.write_bytes_at(place, &tm.to_bytes()).map_or(0, |()| text_at + taken as u64 * UNIT)
    }
}
