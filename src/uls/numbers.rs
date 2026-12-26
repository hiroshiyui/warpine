// SPDX-License-Identifier: GPL-3.0-or-later
//! Numbers and amounts of money as a locale writes them (ADR-0235): what
//! `UniStrtod`, `UniStrtol`, `UniStrtoul` and `UniStrfmon` do. IBM's text
//! gives the conversions; POSIX.1-2024's `strfmon` their details.

use super::chars::{CHAR_TYPES, CT_SPACE};
use super::locale::{AGAIN, Conventions, Locale, NONE};

/// The characters of `text` from `at` on, those that are no ASCII as NUL.
fn ascii(text: &[u16], at: usize) -> impl Iterator<Item = u8> + '_ { text[at..].iter().map(|u| u8::try_from(*u).ok().filter(u8::is_ascii).unwrap_or(0)) }

/// How many characters of `text` are space, then a sign; and if it is `-`.
fn beginning(text: &[u16]) -> (usize, bool) {
    let spaces = text.iter().take_while(|u| CHAR_TYPES.get(**u).itype & CT_SPACE != 0).count();
    match ascii(text, spaces).next() { Some(b'-') => (spaces + 1, true), Some(b'+') => (spaces + 1, false), _ => (spaces, false) }
}

/// The number `text` begins with, `point` its decimal sign, and how many
/// characters it takes: 0 of them when there is none. One too large is
/// infinite.
pub fn strtod(text: &[u16], point: &str) -> (f64, usize) {
    let (mut at, is_negative) = beginning(text);
    let digits = |at: usize| ascii(text, at).take_while(u8::is_ascii_digit).count();
    // As Rust reads it.
    let mut number = String::from(if is_negative { "-" } else { "" });
    let take = |number: &mut String, at: &mut usize, n: usize| { number.extend(ascii(text, *at).take(n).map(char::from)); *at += n; };
    let whole = digits(at);
    take(&mut number, &mut at, whole);
    let sign: Vec<u16> = point.encode_utf16().collect();
    let part = if !sign.is_empty() && text[at..].starts_with(&sign) { digits(at + sign.len()) } else { 0 };
    if whole + part == 0 { return (0.0, 0); }
    if text[at..].starts_with(&sign) {
        at += sign.len();
        number.push('.');
        take(&mut number, &mut at, part);
    }
    if ascii(text, at).next().is_some_and(|e| e.eq_ignore_ascii_case(&b'e')) {
        let signed = usize::from(ascii(text, at + 1).next().is_some_and(|c| matches!(c, b'+' | b'-')));
        let n = digits(at + 1 + signed);
        if n > 0 { take(&mut number, &mut at, 1 + signed + n); }
    }
    // It is one by the rules above.
    (number.parse().unwrap_or(0.0), at)
}

/// Is `value` too large, or was it something and became 0?
pub fn is_out_of_range(value: f64, text: &[u16]) -> bool {
    let mantissa = || text.iter().map_while(|u| char::from_u32(u32::from(*u))).take_while(|c| !c.eq_ignore_ascii_case(&'e'));
    value.is_infinite() || value == 0.0 && mantissa().any(|c| ('1'..='9').contains(&c))
}

/// An integer without its sign, `u64::MAX` where it does not fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Integer { pub is_negative: bool, pub amount: u64, pub fits: bool }

pub const BASES: std::ops::RangeInclusive<u32> = 2..=36;

impl Integer {
    /// As a signed integer of `bits`, the nearest one there is, and if that
    /// is the number itself.
    pub fn signed(self, bits: u32) -> (i64, bool) {
        let most = (1u64 << (bits - 1)) - u64::from(!self.is_negative);
        let fits = self.fits && self.amount <= most;
        let amount = self.amount.min(most) as i64;
        (if self.is_negative { amount.wrapping_neg() } else { amount }, fits)
    }
    /// As an unsigned one, a negative one from the top as C has it.
    pub fn unsigned(self, bits: u32) -> (u64, bool) {
        let most = u64::MAX >> (u64::BITS - bits);
        if !self.fits || self.amount > most { return (most, false); }
        (if self.is_negative { self.amount.wrapping_neg() & most } else { self.amount }, true)
    }
}

/// The integer `text` begins with, and how many characters it takes: 0 of
/// them when there is none. `base` is 0 for C's prefixes, or one of
/// [`BASES`].
pub fn strtol(text: &[u16], base: u32) -> (Integer, usize) {
    let (mut at, is_negative) = beginning(text);
    let mut ahead = ascii(text, at);
    let is_zero = ahead.next() == Some(b'0');
    let has_prefix = is_zero && matches!(ahead.next(), Some(b'x' | b'X')) && ahead.next().is_some_and(|c| c.is_ascii_hexdigit());
    let base = match base {
        0 | 16 if has_prefix => { at += 2; 16 }
        0 if is_zero => 8,
        0 => 10,
        base => base,
    };
    let mut all = Integer { is_negative, amount: 0, fits: true };
    let digits = ascii(text, at).map_while(|c| char::from(c).to_digit(base)).inspect(|d| {
        match all.amount.checked_mul(base.into()).and_then(|v| v.checked_add(u64::from(*d))) {
            Some(v) => all.amount = v,
            None => (all.amount, all.fits) = (u64::MAX, false),
        }
    }).count();
    if digits == 0 { (Integer { is_negative: false, amount: 0, fits: true }, 0) } else { (all, at + digits) }
}

/// A `%` conversion of an amount.
#[derive(Default)]
struct Amount {
    fill: u16,
    is_ungrouped: bool,
    /// `+` or `(`, if one was asked for.
    style: Option<u8>,
    is_bare: bool,
    to_the_left: bool,
    width: usize,
    /// The digits before the decimal sign, and after it.
    left: Option<usize>,
    right: Option<usize>,
    is_international: bool,
}

const SPACE: u16 = b' ' as u16;
const PERCENT: u16 = b'%' as u16;
/// No `double` has more digits than that after the point.
const MAX_FRACTION: usize = 1074;
/// Of a locale that does not say how many there are.
const USUAL_FRACTION: usize = 2;

/// The conversion after a `%`, and what follows it; `None` when it is none.
fn conversion(format: &[u16]) -> Option<(Amount, &[u16])> {
    let mut amount = Amount { fill: SPACE, ..Amount::default() };
    let mut at = 0;
    let next = |at: usize| ascii(format, at).next();
    loop {
        match next(at)? {
            b'=' => { at += 1; amount.fill = *format.get(at)?; }
            b'^' => amount.is_ungrouped = true,
            style @ (b'+' | b'(') if amount.style.is_none_or(|s| s == style) => amount.style = Some(style),
            b'!' => amount.is_bare = true,
            b'-' => amount.to_the_left = true,
            _ => break,
        }
        at += 1;
    }
    let number = |at: &mut usize| {
        let digits = ascii(format, *at).take_while(u8::is_ascii_digit);
        let (n, v) = digits.fold((0, 0usize), |(n, v), d| (n + 1, v.saturating_mul(10).saturating_add(usize::from(d - b'0'))));
        *at += n;
        (n > 0).then_some(v)
    };
    amount.width = number(&mut at).unwrap_or(0);
    if next(at)? == b'#' { at += 1; amount.left = Some(number(&mut at)?); }
    if next(at)? == b'.' { at += 1; amount.right = Some(number(&mut at)?); }
    amount.is_international = match next(at)? { b'i' => true, b'n' => false, _ => return None };
    Some((amount, &format[at + 1..]))
}

/// Where the separators stand among `digits` digits, from the last one.
fn separators(grouping: &[i16], digits: usize) -> Vec<usize> {
    let mut places = Vec::new();
    let (mut sizes, mut size, mut at) = (grouping.iter(), 0, 0usize);
    loop {
        match sizes.next() {
            Some(&NONE) => return places,
            Some(&AGAIN) | None => {}
            Some(&n) => size = usize::try_from(n).unwrap_or(0),
        }
        at = at.saturating_add(size);
        if size == 0 || at >= digits { return places; }
        places.push(at);
    }
}

impl Amount {
    /// `value` by the locale's conventions; `None` when it takes more than
    /// `room` characters, or is asked for in a way the locale has not.
    fn written(&self, value: f64, c: &Conventions, room: usize) -> Option<Vec<u16>> {
        // Each of these is a part of the text.
        if [self.width, self.left.unwrap_or(0), self.right.unwrap_or(0)].iter().any(|n| *n > room) { return None; }
        let [int_fraction, fraction, first, spaced, ..] = c.numbers;
        let usual = usize::try_from(if self.is_international { int_fraction } else { fraction }).unwrap_or(USUAL_FRACTION);
        let right = self.right.unwrap_or(usual);
        let plain = format!("{:.*}", right.min(MAX_FRACTION), value.abs());
        let (whole, part) = plain.split_once('.').unwrap_or((&plain, ""));
        let is_grouped = !self.is_ungrouped && !c.mon_thousands_sep.is_empty() && value.is_finite();

        let mut number = String::new();
        let places = if is_grouped { separators(&c.mon_grouping, whole.len()) } else { Vec::new() };
        for (i, digit) in whole.chars().enumerate() {
            if places.contains(&(whole.len() - i)) { number.push_str(&c.mon_thousands_sep); }
            number.push(digit);
        }
        if right > 0 && value.is_finite() {
            number.push_str(if c.mon_decimal_point.is_empty() { &c.decimal_point } else { &c.mon_decimal_point });
            number.push_str(part);
            number.extend(std::iter::repeat_n('0', right - part.len()));
        }
        let mut fill = 0;
        if let Some(left) = self.left.filter(|n| *n > whole.len()) {
            let sep = c.mon_thousands_sep.encode_utf16().count();
            let more = if is_grouped { separators(&c.mon_grouping, left).len() - places.len() } else { 0 };
            fill = left - whole.len() + more * sep;
        }

        // The sign or parentheses, and what stands in their place.
        let is_negative = value.is_sign_negative() && !value.is_nan();
        let has_no_signs = c.positive_sign.is_empty() && c.negative_sign.is_empty();
        let minus = match self.style {
            Some(b'+') if has_no_signs => return None,
            _ if has_no_signs => "-",
            _ => &c.negative_sign,
        };
        let (negative, positive) = if self.style == Some(b'(') { (("(", ")"), ("", "")) } else { ((minus, ""), (c.positive_sign.as_str(), "")) };
        let (mine, other) = if is_negative { (negative, positive) } else { (positive, negative) };
        let len = |s: &str| s.encode_utf16().count();
        // Both forms are as long where columns are asked for.
        let room_for = |mine: &str, other: &str| if self.left.is_some() { len(other).saturating_sub(len(mine)) } else { 0 };

        let (symbol, is_apart) = if self.is_bare { ("", false) }
            // Its fourth character separates it from the amount.
            else if self.is_international { (c.int_curr_symbol.trim_end(), !c.int_curr_symbol.is_empty()) }
            else { (c.currency_symbol.as_str(), spaced > 0) };
        let gap = if is_apart { " " } else { "" };
        let mut out: Vec<u16> = Vec::new();
        let spaces = |out: &mut Vec<u16>, n: usize| out.extend(std::iter::repeat_n(SPACE, n));
        spaces(&mut out, room_for(mine.0, other.0));
        out.extend(mine.0.encode_utf16());
        // A locale that does not say has no symbol either.
        if first != 0 { out.extend(symbol.encode_utf16().chain(gap.encode_utf16())); }
        out.extend(std::iter::repeat_n(self.fill, fill));
        out.extend(number.encode_utf16());
        if first == 0 { out.extend(gap.encode_utf16().chain(symbol.encode_utf16())); }
        out.extend(mine.1.encode_utf16());
        spaces(&mut out, room_for(mine.1, other.1));

        let short = self.width.saturating_sub(out.len());
        if self.to_the_left { spaces(&mut out, short); } else { out.splice(0..0, std::iter::repeat_n(SPACE, short)); }
        Some(out)
    }
}

/// `UniStrfmon`: `format` with the amounts `next` gives, one after the
/// other, or `None`: no more than `room` characters hold it, a conversion
/// is none, or an amount could not be read.
pub fn strfmon(locale: &Locale, mut format: &[u16], next: &mut dyn FnMut() -> Option<f64>, room: usize) -> Option<Vec<u16>> {
    let conventions = locale.conventions();
    let mut out = Vec::new();
    while let Some((&u, rest)) = format.split_first() {
        if u != PERCENT || rest.first() == Some(&PERCENT) {
            out.push(u);
            format = &rest[usize::from(u == PERCENT)..];
        } else {
            let (amount, rest) = conversion(rest)?;
            out.extend(amount.written(next()?, &conventions, room - out.len())?);
            format = rest;
        }
        if out.len() > room { return None; }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
    fn money_in(locale: &str, format: &str, amounts: &[f64], room: usize) -> Option<String> {
        let mut amounts = amounts.iter().copied();
        strfmon(&Locale::named(locale).expect(locale), &units(format), &mut || amounts.next(), room).map(|t| String::from_utf16(&t).expect("text"))
    }
    fn money(locale: &str, format: &str, amount: f64) -> String { money_in(locale, format, &[amount], 1000).expect(format) }

    /// The table of POSIX.1-2024's `strfmon`.
    #[test]
    fn the_examples_of_posix() {
        for (format, want) in [
            ("%n", ["$123.45", "-$123.45", "$3,456.78"]), ("%11n", ["    $123.45", "   -$123.45", "  $3,456.78"]),
            ("%#5n", [" $   123.45", "-$   123.45", " $ 3,456.78"]), ("%=*#5n", [" $***123.45", "-$***123.45", " $*3,456.78"]),
            ("%=0#5n", [" $000123.45", "-$000123.45", " $03,456.78"]), ("%^#5n", [" $  123.45", "-$  123.45", " $ 3456.78"]),
            ("%^#5.0n", [" $  123", "-$  123", " $ 3457"]), ("%^#5.4n", [" $  123.4500", "-$  123.4500", " $ 3456.7810"]),
            ("%(#5n", [" $   123.45 ", "($   123.45)", " $ 3,456.78 "]), ("%!(#5n", ["    123.45 ", "(   123.45)", "  3,456.78 "]),
            ("%-14#5.4n", [" $   123.4500 ", "-$   123.4500 ", " $ 3,456.7810 "]), ("%14#5.4n", ["  $   123.4500", " -$   123.4500", "  $ 3,456.7810"]),
        ] { assert_eq!([123.45, -123.45, 3456.781].map(|v| money("en_US", format, v)), want, "{format}"); }
    }

    #[test]
    fn money_of_several_places() {
        for (locale, format, amount, want) in [
            ("de_DE", "%n", 1234567.891, "1.234.567,89 €"), ("de_DE", "%n", -5.0, "-5,00 €"), ("de_DE", "%i", 5.0, "5,00 EUR"), ("ja_JP", "%n", 1234.5, "¥1,234"),
            ("ja_JP", "%i", 1235.0, "JPY 1,235"), ("zh_TW", "%n", 1234.5, "NT$1,234.50"), ("en_IN", "%n", 12345678.0, "₹1,23,45,678.00"),
            ("en_US", "%(n|%%", -2.5, "($2.50)|%"), ("en_US", "%+n", 1.0, "$1.00"), ("UNIV", "%n", -1234.5, "-1234.50"), ("en_US", "%=é#3n", 1.0, " $éé1.00"),
        ] { assert_eq!(money(locale, format, amount), want, "{locale} {format}"); }
        assert_eq!(money_in("en_US", "%n and %!n", &[1.0, 2.0], 100).as_deref(), Some("$1.00 and 2.00"));
    }

    #[test]
    fn amounts_that_cannot_be_written() {
        for format in ["%", "%#n", "%.n", "%q", "%+(n", "%=", "%漢"] { assert_eq!(money_in("en_US", format, &[1.0], 100), None, "{format}"); }
        assert_eq!(money_in("UNIV", "%+n", &[1.0], 100), None, "no sign is there to tell them apart");
        assert_eq!(money_in("en_US", "%n%n", &[1.0], 100), None, "a second amount that is not there");
        assert_eq!([5, 4].map(|room| money_in("en_US", "%n", &[1.0], room)), [Some("$1.00".into()), None]);
        for format in ["%99999999999999999999n", "%#99999999999999999999n", "%.99999999999999999999n"] { assert_eq!(money_in("en_US", format, &[1.0], 1 << 20), None, "{format}"); }
        assert_eq!(money_in("en_US", "%.2000n", &[1.5], 2003).map(|t| t.len()), Some(2003), "more digits than a double has");
    }

    #[test]
    fn numbers_are_read_by_the_locales_sign() {
        for (text, point, want) in [
            (" 1,5x", ",", (1.5, 4)), ("1.5", ",", (1.0, 1)), ("-.25e1", ".", (-2.5, 6)), ("+3.", ".", (3.0, 3)), ("2e", ".", (2.0, 1)), ("2e+", ".", (2.0, 1)), ("1E-2", ".", (0.01, 4)),
            (".", ".", (0.0, 0)), ("  -", ".", (0.0, 0)), ("", ".", (0.0, 0)), ("５", ".", (0.0, 0)), ("inf", ".", (0.0, 0)), ("\u{3000}7", ".", (7.0, 2)), ("1e999", ".", (f64::INFINITY, 5)),
        ] { assert_eq!(strtod(&units(text), point), want, "{text}"); }
        let out = |text: &str| is_out_of_range(strtod(&units(text), ".").0, &units(text));
        assert_eq!(["1e999", "-1e999", "1e-999", "0e5", "0.000", "3", "1e-300"].map(out), [true, true, true, false, false, false, false]);
    }

    #[test]
    fn integers_in_every_base() {
        let read = |text: &str, base| { let (n, taken) = strtol(&units(text), base); (n.signed(64).0, taken) };
        for (text, base, want) in [
            ("  -42abc", 10, (-42, 5)), ("0x1Fg", 0, (31, 4)), ("0x1F", 16, (31, 4)), ("1F", 16, (31, 2)), ("0xg", 0, (0, 1)), ("017", 0, (15, 3)), ("08", 0, (0, 1)), ("zz", 36, (1295, 2)),
            ("102", 2, (2, 2)), ("", 10, (0, 0)), ("-", 10, (0, 0)), ("x", 10, (0, 0)), ("0x", 16, (0, 1)),
        ] { assert_eq!(read(text, base), want, "{text} in {base}"); }
        let number = |text: &str| strtol(&units(text), 10).0;
        assert_eq!([number("2147483647").signed(32), number("2147483648").signed(32), number("-2147483648").signed(32), number("-2147483649").signed(32)],
                   [(0x7FFF_FFFF, true), (0x7FFF_FFFF, false), (-0x8000_0000, true), (-0x8000_0000, false)]);
        assert_eq!([number("4294967295").unsigned(32), number("4294967296").unsigned(32), number("-1").unsigned(32), number("99999999999999999999").unsigned(64), number("-1").unsigned(64)],
                   [(0xFFFF_FFFF, true), (0xFFFF_FFFF, false), (0xFFFF_FFFF, true), (u64::MAX, false), (u64::MAX, true)]);
        assert_eq!([number("-9223372036854775808").signed(64), number("99999999999999999999").signed(64), number("-99999999999999999999").signed(64)],
                   [(i64::MIN, true), (i64::MAX, false), (i64::MIN, false)]);
        // What has been read before the digit too many is far below the most.
        assert_eq!([number("20000000000000000000").signed(64), number("-20000000000000000000").signed(64), strtol(&units("0x10000000000000000"), 0).0.signed(64)],
                   [(i64::MAX, false), (i64::MIN, false), (i64::MAX, false)]);
    }
}
