// SPDX-License-Identifier: GPL-3.0-or-later
//! Dates and times as a locale writes them, and back (ADR-0235): what
//! `UniStrftime` and `UniStrptime` do with a `struct tm`. The conversions
//! are IBM's list, their details POSIX.1-2024's.

use super::chars::{CHAR_TYPES, CT_SPACE};
use super::items::{LOCI_sDateTime, LOCI_sShortDate, LOCI_sTimeFormat};
use super::locale::{Locale, Texts, texts};
use super::transform::Casing;
use crate::settings::locale_names::Aspect;

/// C's `struct tm`, the same in both kinds of programs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tm {
    pub sec: i32,
    pub min: i32,
    pub hour: i32,
    pub mday: i32,
    /// From 0 for January.
    pub mon: i32,
    /// From 1900.
    pub year: i32,
    /// From 0 for Sunday.
    pub wday: i32,
    /// From 0 for January 1.
    pub yday: i32,
    pub isdst: i32,
}

pub const TM_BYTES: usize = 9 * 4;

impl Tm {
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let [sec, min, hour, mday, mon, year, wday, yday, isdst] = bytes.as_chunks::<4>().0.first_chunk::<9>()?.map(i32::from_le_bytes);
        Some(Self { sec, min, hour, mday, mon, year, wday, yday, isdst })
    }
    pub fn to_bytes(self) -> Vec<u8> {
        [self.sec, self.min, self.hour, self.mday, self.mon, self.year, self.wday, self.yday, self.isdst].iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    fn full_year(&self) -> i64 { i64::from(self.year) + YEAR_0 }
}

/// `tm_year`'s 0.
const YEAR_0: i64 = 1900;
/// The two-digit years of the last century begin here.
const FIRST_OF_1900S: i64 = 69;

fn is_leap(year: i64) -> bool { year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) }
fn days_of(year: i64, month: usize) -> i64 { [31, if is_leap(year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month] }

/// The year and week of ISO 8601: a week belongs to the year that has its
/// Thursday.
fn iso_week(tm: &Tm) -> (i64, i64) {
    let year = tm.full_year();
    let from_monday = (i64::from(tm.wday) + 6).rem_euclid(7);
    let week = (i64::from(tm.yday) - from_monday + 10).div_euclid(7);
    let weeks_in = |year: i64| {
        // The weekday December 31 falls on, from 0 for Sunday.
        let last = |y: i64| (y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400)).rem_euclid(7);
        if last(year) == 4 || last(year - 1) == 3 { 53 } else { 52 }
    };
    if week < 1 { (year - 1, weeks_in(year - 1)) } else if week > weeks_in(year) { (year + 1, 1) } else { (year, week) }
}

/// The names of the zone in `TZ`, as `PST8PDT` or `<+09>-9` have them: the
/// usual one and summer's.
pub fn zones(tz: &str) -> (String, String) {
    let name = |text: &str| -> (String, usize) {
        if let Some((name, _)) = text.strip_prefix('<').and_then(|t| t.split_once('>')) { return (name.into(), name.len() + 2); }
        let len = text.bytes().take_while(u8::is_ascii_alphabetic).count();
        (text[..len].into(), len)
    };
    let (usual, len) = name(tz);
    let offset = tz[len..].bytes().take_while(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b':')).count();
    let summer = name(&tz[len + offset..]).0;
    (usual, summer)
}

/// A text of at most `room` units.
struct Out { text: Vec<u16>, room: usize }
impl Out {
    fn put(&mut self, units: &[u16]) -> Option<()> {
        if units.len() > self.room - self.text.len() { return None; }
        self.text.extend(units);
        Some(())
    }
    fn text(&mut self, text: &str) -> Option<()> { self.put(&text.encode_utf16().collect::<Vec<_>>()) }
}

/// What a conversion stands for: others, by the locale or for all.
fn made_of(conversion: u8, locale: &Locale) -> Option<String> {
    let item = |item| locale.item_text(item);
    match conversion {
        b'c' => item(LOCI_sDateTime),
        b'x' => item(LOCI_sShortDate),
        b'X' => item(LOCI_sTimeFormat),
        b'D' => Some("%m/%d/%y".into()),
        b'F' => Some("%Y-%m-%d".into()),
        b'r' => Some("%I:%M:%S%p".into()),
        b'R' => Some("%H:%M".into()),
        b'T' => Some("%H:%M:%S".into()),
        _ => None,
    }
}

const PERCENT: u16 = b'%' as u16;

/// A format taken apart.
enum Part<'a> {
    Text(&'a [u16]),
    /// A conversion, whether with `O` before it, and how it was written.
    Conversion(u8, bool, &'a [u16]),
}

/// The next part of a format, which is not empty.
fn next_part(format: &[u16]) -> (Part<'_>, &[u16]) {
    if format[0] != PERCENT {
        let (text, rest) = format.split_at(format.iter().position(|u| *u == PERCENT).unwrap_or(format.len()));
        return (Part::Text(text), rest);
    }
    let letter = |i: usize| format.get(i).and_then(|u| u8::try_from(*u).ok());
    let modifier = letter(1).filter(|c| matches!(c, b'E' | b'O'));
    let at = if modifier.is_some() { 2 } else { 1 };
    match letter(at) {
        Some(c) => (Part::Conversion(c, modifier == Some(b'O'), &format[..=at]), &format[at + 1..]),
        // A % at the end, or before a character of another script.
        None => (Part::Text(&format[..at]), &format[at..]),
    }
}

/// `UniStrftime`: `format` with `tm`'s time in it, or `None` if that has
/// more than `room` units. A name out of its range is `?`.
pub fn strftime(locale: &Locale, format: &[u16], tm: &Tm, tz: &str, room: usize) -> Option<Vec<u16>> {
    let mut out = Out { text: Vec::new(), room };
    let (usual, summer) = zones(tz);
    let zone = match tm.isdst { 0 => usual, 1.. => summer, _ => String::new() };
    let writer = Writer { locale, texts: texts(locale.of(Aspect::Time)), tm, zone };
    writer.write(format, &mut out)?;
    Some(out.text)
}

struct Writer<'a> { locale: &'a Locale, texts: &'a Texts, tm: &'a Tm, zone: String }

impl Writer<'_> {
    fn write(&self, mut format: &[u16], out: &mut Out) -> Option<()> {
        while !format.is_empty() {
            let (part, rest) = next_part(format);
            match part {
                Part::Text(text) => out.put(text)?,
                Part::Conversion(c, stands_alone, written) => match made_of(c, self.locale) {
                    // Those of a locale have no such ones in them.
                    Some(more) => self.write(&more.encode_utf16().collect::<Vec<_>>(), out)?,
                    None => match self.converted(c, stands_alone) { Some(text) => out.text(&text)?, None => out.put(written)? },
                },
            }
            format = rest;
        }
        Some(())
    }

    fn converted(&self, conversion: u8, stands_alone: bool) -> Option<String> {
        let (tm, texts) = (self.tm, self.texts);
        let named = |names: &[&str], at: i64| usize::try_from(at).ok().and_then(|i| names.get(i)).copied().unwrap_or("?").to_string();
        let day = |names: &[&str; 7]| if (0..7).contains(&tm.wday) { names[(tm.wday as usize + 6) % 7].to_string() } else { "?".into() };
        let two = |n: i64| format!("{n:02}");
        let (yday, wday, hour) = (i64::from(tm.yday), i64::from(tm.wday), i64::from(tm.hour));
        let of_12 = match hour.rem_euclid(12) { 0 => 12, h => h };
        Some(match conversion {
            b'a' => day(&texts.short_days),
            b'A' => day(&texts.days),
            b'b' | b'h' => named(if stands_alone { &texts.short_months } else { &texts.short_months_in_date }, tm.mon.into()),
            b'B' => named(if stands_alone { &texts.months } else { &texts.months_in_date }, tm.mon.into()),
            b'C' => two(tm.full_year().div_euclid(100)),
            b'd' => two(tm.mday.into()),
            b'e' => format!("{:2}", tm.mday),
            b'g' => two(iso_week(tm).0.rem_euclid(100)),
            b'G' => iso_week(tm).0.to_string(),
            b'H' => two(hour),
            b'I' => two(of_12),
            b'j' => format!("{:03}", yday + 1),
            b'm' => two(i64::from(tm.mon) + 1),
            b'M' => two(tm.min.into()),
            b'n' => "\n".into(),
            b'p' => texts.halves[usize::from(hour >= 12)].into(),
            b'S' => two(tm.sec.into()),
            b't' => "\t".into(),
            b'u' => (if wday == 0 { 7 } else { wday }).to_string(),
            b'U' => two((yday + 7 - wday).div_euclid(7)),
            b'V' => two(iso_week(tm).1),
            b'w' => wday.to_string(),
            b'W' => two((yday + 7 - (wday + 6).rem_euclid(7)).div_euclid(7)),
            b'y' => two(tm.full_year().rem_euclid(100)),
            b'Y' => tm.full_year().to_string(),
            b'Z' => self.zone.clone(),
            b'%' => "%".into(),
            _ => return None,
        })
    }
}

/// `UniStrptime`: read `text` by `format` into `tm`; how many units it
/// took, or `None` where the two do not agree. Fields the format does not
/// name stay as they are, but for the days of the week and of the year,
/// which follow from a whole date (**unverified**).
pub fn strptime(locale: &Locale, text: &[u16], format: &[u16], tm: &mut Tm) -> Option<usize> {
    let mut reader = Reader { locale, texts: texts(locale.of(Aspect::Time)), text, at: 0, tm: *tm, seen: Seen::default() };
    reader.read(format)?;
    let taken = reader.at;
    *tm = reader.finished()?;
    Some(taken)
}

/// What a date's fields need of each other, known when all are read.
#[derive(Default)]
struct Seen { century: Option<i64>, short_year: Option<i64>, has_year: bool, is_pm: Option<bool>, has_12_hours: bool, month: bool, day: bool, day_of_year: bool }

struct Reader<'a> { locale: &'a Locale, texts: &'a Texts, text: &'a [u16], at: usize, tm: Tm, seen: Seen }

impl Reader<'_> {
    fn is_space(u: u16) -> bool { CHAR_TYPES.get(u).itype & CT_SPACE != 0 }
    fn skip_spaces(&mut self) { self.at += self.text[self.at..].iter().take_while(|u| Self::is_space(**u)).count(); }

    fn read(&mut self, mut format: &[u16]) -> Option<()> {
        while !format.is_empty() {
            let (part, rest) = next_part(format);
            match part {
                Part::Text(text) => for &u in text {
                    if Self::is_space(u) { self.skip_spaces(); continue; }
                    if self.text.get(self.at) != Some(&u) { return None; }
                    self.at += 1;
                },
                Part::Conversion(c, ..) => match made_of(c, self.locale) {
                    Some(more) => self.read(&more.encode_utf16().collect::<Vec<_>>())?,
                    None => self.convert(c)?,
                },
            }
            format = rest;
        }
        Some(())
    }

    /// A number of at most `digits` digits, spaces before it.
    fn number(&mut self, digits: usize, range: std::ops::RangeInclusive<i64>) -> Option<i64> {
        self.skip_spaces();
        let taken = self.text[self.at..].iter().take(digits).map_while(|u| char::from_u32(u32::from(*u)).and_then(|c| c.to_digit(10)));
        let (count, value) = taken.fold((0, 0), |(n, v), d| (n + 1, v * 10 + i64::from(d)));
        if count == 0 || !range.contains(&value) { return None; }
        self.at += count;
        Some(value)
    }

    /// The place, in its list, of the longest name the text goes on with,
    /// in any case, spaces before it.
    fn name(&mut self, lists: &[&[&str]]) -> Option<usize> {
        self.skip_spaces();
        let same = |name: &str| {
            let mut rest = char::decode_utf16(self.text[self.at..].iter().copied());
            let lower = |c: char| Casing::Unicode.lower(c);
            name.chars().all(|c| matches!(rest.next(), Some(Ok(t)) if lower(t) == lower(c))).then(|| name.encode_utf16().count())
        };
        let (len, place) = lists.iter().flat_map(|names| names.iter().enumerate()).filter_map(|(i, n)| Some((same(n).filter(|len| *len > 0)?, i))).max_by_key(|(len, _)| *len)?;
        self.at += len;
        Some(place)
    }

    fn convert(&mut self, conversion: u8) -> Option<()> {
        let texts = self.texts;
        match conversion {
            b'a' | b'A' => self.tm.wday = (self.name(&[&texts.days, &texts.short_days])? as i32 + 1) % 7,
            b'b' | b'B' | b'h' => {
                self.tm.mon = self.name(&[&texts.months_in_date, &texts.months, &texts.short_months_in_date, &texts.short_months])? as i32;
                self.seen.month = true;
            }
            b'C' => self.seen.century = Some(self.number(2, 0..=99)?),
            b'd' | b'e' => { self.tm.mday = self.number(2, 1..=31)? as i32; self.seen.day = true; }
            b'H' => { self.tm.hour = self.number(2, 0..=23)? as i32; self.seen.has_12_hours = false; }
            b'I' => { self.tm.hour = self.number(2, 1..=12)? as i32 % 12; self.seen.has_12_hours = true; }
            b'j' => { self.tm.yday = self.number(3, 1..=366)? as i32 - 1; self.seen.day_of_year = true; }
            b'm' => { self.tm.mon = self.number(2, 1..=12)? as i32 - 1; self.seen.month = true; }
            b'M' => self.tm.min = self.number(2, 0..=59)? as i32,
            b'n' | b't' => self.skip_spaces(),
            b'p' => self.seen.is_pm = Some(self.name(&[&texts.halves])? == 1),
            b'S' => self.tm.sec = self.number(2, 0..=61)? as i32,
            // Read, but a week alone names no day.
            b'U' | b'W' => { self.number(2, 0..=53)?; }
            b'w' => self.tm.wday = self.number(1, 0..=6)? as i32,
            b'y' => self.seen.short_year = Some(self.number(2, 0..=99)?),
            b'Y' => {
                self.tm.year = (self.number(4, 0..=9999)? - YEAR_0) as i32;
                (self.seen.has_year, self.seen.century, self.seen.short_year) = (true, None, None);
            }
            b'%' => { if self.text.get(self.at) != Some(&PERCENT) { return None; } self.at += 1; }
            _ => return None,
        }
        Some(())
    }

    /// The time, or `None` for a day its year does not have.
    fn finished(self) -> Option<Tm> {
        let (mut tm, seen) = (self.tm, self.seen);
        if seen.has_12_hours && seen.is_pm == Some(true) { tm.hour += 12; }
        let year = match (seen.century, seen.short_year) {
            (Some(c), y) => Some(c * 100 + y.unwrap_or(0)),
            (None, Some(y)) => Some(if y >= FIRST_OF_1900S { YEAR_0 + y } else { YEAR_0 + 100 + y }),
            (None, None) => None,
        };
        if let Some(year) = year { tm.year = (year - YEAR_0) as i32; }
        if !seen.has_year && year.is_none() { return Some(tm); }
        let year = tm.full_year();
        if seen.month && seen.day {
            if i64::from(tm.mday) > days_of(year, tm.mon as usize) { return None; }
            tm.yday = ((0..tm.mon as usize).map(|m| days_of(year, m)).sum::<i64>() + i64::from(tm.mday) - 1) as i32;
        } else if seen.day_of_year {
            let (mut month, mut day) = (0, i64::from(tm.yday));
            while month < 11 && day >= days_of(year, month) { day -= days_of(year, month); month += 1; }
            if day >= days_of(year, month) { return None; }
            (tm.mon, tm.mday) = (month as i32, day as i32 + 1);
        } else { return Some(tm); }
        // January 1 of year 1 was a Monday.
        let before = year - 1;
        let days = before * 365 + before.div_euclid(4) - before.div_euclid(100) + before.div_euclid(400) + i64::from(tm.yday);
        tm.wday = (days + 1).rem_euclid(7) as i32;
        Some(tm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-01-05 09:07:03, a Monday.
    const MONDAY: Tm = Tm { sec: 3, min: 7, hour: 9, mday: 5, mon: 0, year: 126, wday: 1, yday: 4, isdst: 0 };

    fn units(s: &str) -> Vec<u16> { s.encode_utf16().collect() }
    fn written(locale: &str, format: &str, tm: &Tm) -> String {
        String::from_utf16(&strftime(&Locale::named(locale).expect(locale), &units(format), tm, "JST-9", 1000).expect("room")).expect("text")
    }
    fn read(locale: &str, text: &str, format: &str) -> Option<(Tm, usize)> {
        let mut tm = Tm::default();
        strptime(&Locale::named(locale).expect(locale), &units(text), &units(format), &mut tm).map(|n| (tm, n))
    }

    #[test]
    fn dates_of_several_locales() {
        for (locale, format, want) in [
            ("zh_TW", "%A %x %p%I:%M", "星期一 2026/01/05 上午09:07"), ("ja_JP", "%c", "2026年01月05日 09:07:03"), ("de_DE", "%a, %d. %B %Y", "Mo, 05. Januar 2026"),
            ("de_DE", "%x %X", "05.01.2026 09:07:03"), ("pl_PL", "%d %B, %OB", "05 stycznia, styczeń"), ("fi_FI", "%A %d. %B", "maanantai 05. tammikuuta"),
            ("UNIV", "%c|%x|%X", "Mon Jan  5 09:07:03 2026|01/05/26|09:07:03"),
        ] { assert_eq!(written(locale, format, &MONDAY), want, "{locale} {format}"); }
    }

    #[test]
    fn every_conversion() {
        let evening = Tm { hour: 21, ..MONDAY };
        for (format, want) in [
            ("%a%A", "MonMonday"), ("%b%h%B", "JanJanJanuary"), ("%C%y", "2026"), ("%D", "01/05/26"), ("%d|%e", "05| 5"), ("%F", "2026-01-05"), ("%G-%V-%u %g", "2026-02-1 26"),
            ("%H%I%p", "2109PM"), ("%j", "005"), ("%m%M%S", "010703"), ("%n%t%%", "\n\t%"), ("%r", "09:07:03PM"), ("%R", "21:07"), ("%T", "21:07:03"), ("%U%W%w", "01011"),
            ("%Y %Z", "2026 JST"), ("%Ey%Od%Ec", "2605Mon Jan  5 21:07:03 2026"), ("%q%Eq%", "%q%Eq%"), ("%E", "%E"), ("%é%漢", "%é%漢"), ("", ""),
        ] { assert_eq!(written("UNIV", format, &evening), want, "{format}"); }
        assert_eq!(written("UNIV", "%Z", &Tm { isdst: 1, ..MONDAY }), "");
        assert_eq!(written("UNIV", "%I%p%I%p", &Tm { hour: 0, ..MONDAY }), "12AM12AM");
    }

    #[test]
    fn fields_out_of_range_do_no_harm() {
        for n in [i32::MIN, -1, 13, 99, i32::MAX] {
            let tm = Tm { sec: n, min: n, hour: n, mday: n, mon: n, year: n, wday: n, yday: n, isdst: n };
            assert_eq!(written("ja_JP", "%A%b", &tm), "??");
            for c in b' '..=b'~' { written("ja_JP", &format!("%{}", char::from(c)), &tm); }
        }
    }

    /// The weeks of ISO 8601 about the turn of years.
    #[test]
    fn weeks_belong_to_years() {
        let iso = |year, yday, wday| iso_week(&Tm { year: year - 1900, yday, wday, ..Tm::default() });
        assert_eq!([iso(2027, 0, 5), iso(2024, 364, 1), iso(2020, 365, 4), iso(2026, 0, 4), iso(2021, 3, 1)], [(2026, 53), (2025, 1), (2020, 53), (2026, 1), (2021, 1)]);
    }

    #[test]
    fn a_text_fits_or_there_is_none() {
        let locale = Locale::named("ja_JP").expect("Japan");
        let format = units("%Y年");
        assert_eq!(strftime(&locale, &format, &MONDAY, "", 5), Some(units("2026年")));
        assert_eq!(strftime(&locale, &format, &MONDAY, "", 4), None);
    }

    #[test]
    fn zones_of_tz() {
        for (tz, want) in [("PST8PDT", ("PST", "PDT")), ("JST-9", ("JST", "")), ("<+09>-9", ("+09", "")), ("CET-1:00CEST,3,-1,0", ("CET", "CEST")), ("", ("", "")), ("<x", ("", "")), ("é", ("", ""))] {
            assert_eq!(zones(tz), (want.0.into(), want.1.into()), "{tz}");
        }
    }

    #[test]
    fn dates_are_read() {
        let (tm, taken) = read("zh_TW", "2026/01/05 上午 9:07!", "%x %p %I:%M").expect("a date");
        assert_eq!((tm, taken), (Tm { sec: 0, ..MONDAY }, 18));
        let hour = |text, format| read("UNIV", text, format).map(|(tm, _)| tm.hour);
        assert_eq!([hour("pm 12", "%p %I"), hour("12 AM", "%I %p"), hour("11PM", "%I%p"), hour("13 PM", "%H %p"), hour("13", "%I")], [Some(12), Some(0), Some(23), Some(13), None]);
        let year = |text, format| read("UNIV", text, format).map(|(tm, _)| tm.year + 1900);
        assert_eq!([year("69", "%y"), year("68", "%y"), year("1926", "%C%y"), year("20", "%C"), year("2026", "%Y")], [1969, 2068, 1926, 2000, 2026].map(Some));
        assert_eq!(read("de_DE", "MÄRZ mär", "%B %b").map(|(tm, n)| (tm.mon, n)), Some((2, 8)));
        assert_eq!(read("pl_PL", "5 styczeń 2026", "%d %B %Y").map(|(tm, _)| (tm.mon, tm.wday, tm.yday)), Some((0, 1, 4)));
        assert_eq!(read("UNIV", "2024 366", "%Y %j").map(|(tm, _)| (tm.mon, tm.mday, tm.wday)), Some((11, 31, 2)));
        for (text, format) in [("x", "%d"), ("32", "%d"), ("Foo", "%a"), ("a", "b"), ("", "%Y"), ("5", "%Z"), ("5", "%q"), ("1", "%")] { assert_eq!(read("UNIV", text, format), None, "{text} by {format}"); }
        let mut tm = MONDAY;
        assert_eq!(strptime(&Locale::default(), &units("12:x"), &units("%H:%M"), &mut tm), None);
        assert_eq!(tm, MONDAY, "a failure changes nothing");
    }

    /// IBM's example of the call (its day of the week is not October 23's),
    /// and the C library's `%r`, which has a space.
    #[test]
    fn names_may_have_spaces_before_them() {
        let (tm, taken) = read("en_US", "Wednesday Oct 23 03:07:00 PM 1995", "%A %b %d %r %Y").expect("IBM's example");
        assert_eq!((tm, taken), (Tm { sec: 0, min: 7, hour: 15, mday: 23, mon: 9, year: 95, wday: 1, yday: 295, isdst: 0 }, 33));
        assert_eq!(read("UNIV", "09:07:03 AM", "%r").map(|(tm, n)| (tm.hour, n)), Some((9, 11)));
    }

    #[test]
    fn a_day_that_is_not_there_is_no_date() {
        let day = |text, format| read("UNIV", text, format).map(|(tm, _)| (tm.mon, tm.mday));
        assert_eq!([day("2023 366", "%Y %j"), day("2024 366", "%Y %j"), day("2026-02-29", "%F"), day("2024-02-29", "%F"), day("2026-04-31", "%F")], [None, Some((11, 31)), None, Some((1, 29)), None]);
        // Without a year nobody can tell.
        assert_eq!(day("02/29", "%m/%d"), Some((1, 29)));
    }

    /// Every locale reads the date and time it writes.
    #[test]
    fn there_and_back() {
        for name in super::super::locale::list() {
            let locale = Locale::named(&name).expect("a locale");
            for mon in 0..12 {
                let tm = Tm { hour: 15, mon, ..MONDAY };
                for format in ["%c", "%x %X", "%d %B %Y %H:%M:%S", "%OB %d %Y, %r", "%b %d %Y %T"].map(units) {
                    let text = strftime(&locale, &format, &tm, "", 1000).expect("room");
                    let mut back = Tm::default();
                    assert_eq!(strptime(&locale, &text, &format, &mut back), Some(text.len()), "{name}: {}", String::from_utf16_lossy(&text));
                    assert_eq!((back.sec, back.min, back.hour, back.mday, back.mon, back.year), (3, 7, 15, 5, mon, 126), "{name}: {}", String::from_utf16_lossy(&text));
                }
            }
        }
    }
}
