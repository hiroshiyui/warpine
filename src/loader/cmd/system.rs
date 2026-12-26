// SPDX-License-Identifier: GPL-3.0-or-later
//
// The built-in CMD.EXE's system commands (IBM's Command Reference):
// DATE and TIME (the session clock, ADR-0039: the host's clock is never
// set), VOL, VERIFY, CHCP and DPATH.
//
// Unverified (Warpine's own): the messages' wording; CHCP accepting every
// code page Warpine converts (OS/2 takes the two prepared by CODEPAGE=);
// a two-digit year being 1980-2079.

use super::*;
use crate::loader::clock::{self, LocalTime};

/// The weekdays as DATE shows them, Sunday first.
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// A date typed in the country's order (`fmt`: 0 month-day-year, 1
/// day-month-year, 2 year-month-day), its parts separated by `/`, `.` or
/// `-`; a two-digit year is 1980-2079. `None` when it is no valid date.
pub fn parse_date(text: &str, fmt: u32) -> Option<(i32, u8, u8)> {
    let parts: Vec<&str> = text.trim().split(['/', '.', '-']).collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty() || p.len() > 4) { return None; }
    let n: Vec<i32> = parts.iter().map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let (y, m, d) = match fmt {
        1 => (n[2], n[1], n[0]),
        2 => (n[0], n[1], n[2]),
        _ => (n[2], n[0], n[1]),
    };
    let y = match y {
        0..=79 => 2000 + y,
        80..=99 => 1900 + y,
        _ => y,
    };
    let lt = LocalTime::new(y, u8::try_from(m).ok()?, u8::try_from(d).ok()?, 0, 0, 0);
    (lt.is_valid() && (clock::MIN_SET_YEAR..=clock::MAX_SET_YEAR).contains(&y)).then_some((y, lt.month, lt.day))
}

/// A time typed as `hh[:mm[:ss[.cc]]]` (`:` or `.` between hours, minutes
/// and seconds): hours, minutes, seconds, hundredths.
pub fn parse_time(text: &str) -> Option<(u8, u8, u8, u8)> {
    let text = text.trim();
    let (hms, cc) = match text.matches(['.', ':']).count() {
        3 => text.rsplit_once(['.', ':']).map(|(a, b)| (a, Some(b)))?,
        _ => (text, None),
    };
    let parts: Vec<&str> = hms.split([':', '.']).collect();
    if parts.is_empty() || parts.len() > 3 || parts.iter().any(|p| p.is_empty() || p.len() > 2) { return None; }
    let n: Vec<u8> = parts.iter().map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let cc: u8 = match cc { Some(c) if !c.is_empty() && c.len() <= 2 => c.parse().ok()?, Some(_) => return None, None => 0 };
    let (h, m, s) = (n[0], n.get(1).copied().unwrap_or(0), n.get(2).copied().unwrap_or(0));
    (h < 24 && m < 60 && s < 60 && cc < 100).then_some((h, m, s, cc))
}

/// A date in the country's order with its separator, the year in full.
pub fn format_date(y: i32, m: u8, d: u8, fmt: u32, sep: char) -> String {
    match fmt {
        1 => format!("{d:02}{sep}{m:02}{sep}{y:04}"),
        2 => format!("{y:04}{sep}{m:02}{sep}{d:02}"),
        _ => format!("{m:02}{sep}{d:02}{sep}{y:04}"),
    }
}

/// How DATE asks for a date in the country's order.
fn date_template(fmt: u32) -> &'static str {
    match fmt { 1 => "dd-mm-yy", 2 => "yy-mm-dd", _ => "mm-dd-yy" }
}

impl CmdShell {
    /// The session clock's local time and its hundredths.
    fn local_now(&self) -> (LocalTime, u8) {
        let ms = self.shared.clock.now_ms();
        let lt = clock::unix_to_local(ms.div_euclid(1000)).unwrap_or_default();
        (lt, (ms.rem_euclid(1000) / 10) as u8)
    }

    /// Move the session clock to `lt` (local) and `cc` hundredths; false
    /// for a time it cannot hold.
    fn set_local(&self, lt: &LocalTime, cc: u8) -> bool {
        // Not in a package's process: the clock is the session's (see
        // `dos_set_date_time`).
        if crate::loader::inherit::guest_read_only() { return false; }
        match clock::local_to_unix(lt) {
            Some(secs) => { self.shared.clock.set_now_ms(secs.saturating_mul(1000) + i64::from(cc) * 10); true }
            None => false,
        }
    }

    /// A line typed after `prompt`; `None` at the end of input.
    fn ask(&mut self, prompt: Text, values: &[(&str, &dyn Display)]) -> Option<String> {
        self.write_text(&self.text(prompt, values), ATTR_NORMAL);
        match self.read_line() {
            ReadResult::Line(l) => { self.write_out(b"\r\n"); Some(l) }
            ReadResult::Eof => { self.write_out(b"\r\n"); None }
        }
    }

    /// `DATE [date]`: show the session's date and ask for a new one, or
    /// set it; the time of day stays.
    pub(super) fn cmd_date(&mut self, text: &str) {
        let (fmt, sep) = { let l = self.shared.locale(); (l.time.date_fmt, l.time.date_sep as char) };
        let mut text = text.trim().to_string();
        if text.is_empty() {
            let (lt, _) = self.local_now();
            let date = format!("{} {}", WEEKDAYS[lt.weekday as usize % 7], format_date(lt.year, lt.month, lt.day, fmt, sep));
            self.say(texts::CMD_DATE_NOW, &[("date", &date)]);
            match self.ask(texts::CMD_DATE_ASK, &[("order", &date_template(fmt))]) {
                Some(l) if !l.trim().is_empty() => text = l,
                _ => return,
            }
        }
        let (now, cc) = self.local_now();
        match parse_date(&text, fmt) {
            Some((y, m, d)) if self.set_local(&LocalTime { year: y, month: m, day: d, ..now }, cc) => {}
            _ => self.fail(texts::CMD_INVALID_DATE, &[]),
        }
    }

    /// `TIME [hh[:mm[:ss[.cc]]]]`: show the session's time and ask for a
    /// new one, or set it; the date stays.
    pub(super) fn cmd_time(&mut self, text: &str) {
        let sep = self.shared.locale().time.time_sep as char;
        let mut text = text.trim().to_string();
        if text.is_empty() {
            let (lt, cc) = self.local_now();
            self.say(texts::CMD_TIME_NOW, &[("time", &format!("{:2}{sep}{:02}{sep}{:02}.{cc:02}", lt.hours, lt.minutes, lt.seconds))]);
            match self.ask(texts::CMD_TIME_ASK, &[]) {
                Some(l) if !l.trim().is_empty() => text = l,
                _ => return,
            }
        }
        let (now, _) = self.local_now();
        match parse_time(&text) {
            Some((h, m, s, cc)) if self.set_local(&LocalTime { hours: h, minutes: m, seconds: s, ..now }, cc) => {}
            _ => self.fail(texts::CMD_INVALID_TIME, &[]),
        }
    }

    /// `VOL [d: ...]`: each drive's label and serial number (the current
    /// drive without one).
    pub(super) fn cmd_vol(&self, args: &[&str]) {
        let current = self.shared.drive_mgr.lock_or_recover().current_disk();
        let drives: Vec<Option<u8>> = if args.is_empty() {
            vec![Some(current)]
        } else {
            args.iter().map(|a| {
                let b = a.as_bytes();
                (b.len() == 2 && b[1] == b':' && b[0].is_ascii_alphabetic()).then(|| b[0].to_ascii_uppercase() - b'A')
            }).collect()
        };
        for drive in drives {
            let Some(drive) = drive else { self.fail(texts::CMD_INVALID_DRIVE_NAMED, &[]); continue };
            let letter = (b'A' + drive) as char;
            let info = {
                let dm = self.shared.drive_mgr.lock_or_recover();
                dm.backend(drive).ok().and_then(|b| b.query_fs_info_volume().ok())
            };
            let Some(info) = info else { self.fail(texts::CMD_DRIVE_NOT_AVAILABLE, &[("drive", &letter)]); continue };
            self.writeln("");
            if info.label.is_empty() {
                self.say(texts::CMD_VOL_NONE, &[("drive", &letter)]);
            } else {
                self.say(texts::CMD_VOL_LABEL, &[("drive", &letter), ("label", &info.label)]);
            }
            self.say(texts::CMD_VOL_SERIAL, &[("number", &format!("{:04X}-{:04X}", info.serial_number >> 16, info.serial_number & 0xFFFF))]);
        }
    }

    /// `LABEL [d:][label]`: set the drive's volume label (the current
    /// drive without one); without a label, show the drive's and ask for
    /// a new one, an empty answer leaving it (the Command Reference's
    /// LABEL; TODO(unverified): its prompts and messages are Warpine's).
    pub(super) fn cmd_label(&mut self, args: &[&str]) {
        let text = args.join(" ");
        let b = text.as_bytes();
        let (drive, rest) = if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
            (b[0].to_ascii_uppercase() - b'A', text[2..].trim_start())
        } else {
            (self.shared.drive_mgr.lock_or_recover().current_disk(), text.as_str())
        };
        let letter = (b'A' + drive) as char;
        let label = if rest.is_empty() {
            let info = {
                let dm = self.shared.drive_mgr.lock_or_recover();
                dm.backend(drive).ok().and_then(|b| b.query_fs_info_volume().ok())
            };
            let Some(info) = info else { self.fail(texts::CMD_DRIVE_NOT_AVAILABLE, &[("drive", &letter)]); return };
            if info.label.is_empty() {
                self.say(texts::CMD_VOL_NONE, &[("drive", &letter)]);
            } else {
                self.say(texts::CMD_VOL_LABEL, &[("drive", &letter), ("label", &info.label)]);
            }
            match self.ask(texts::CMD_LABEL_ASK, &[]) {
                Some(l) if !l.trim().is_empty() => l.trim().to_string(),
                _ => return,
            }
        } else {
            rest.to_string()
        };
        let result = self.shared.drive_mgr.lock_or_recover().set_label(drive, &label);
        match result.map_err(|e| e.0) {
            Ok(()) => {}
            Err(crate::loader::constants::ERROR_LABEL_TOO_LONG) => self.fail(texts::CMD_LABEL_LONG, &[]),
            Err(crate::loader::constants::ERROR_INVALID_NAME) => self.fail(texts::CMD_LABEL_CHARACTERS, &[]),
            Err(crate::loader::constants::ERROR_WRITE_PROTECT) => self.fail(texts::CMD_DRIVE_READ_ONLY, &[("drive", &letter)]),
            Err(crate::loader::constants::ERROR_ACCESS_DENIED) => self.fail(texts::CMD_DENIED, &[]),
            Err(_) => self.fail(texts::CMD_DRIVE_NOT_AVAILABLE, &[("drive", &letter)]),
        }
    }

    /// `VERIFY [ON|OFF]`: show or set the process's verify flag
    /// (`DosQueryVerify` / `DosSetVerify` read the same).
    pub(super) fn cmd_verify(&self, args: &[&str]) {
        use std::sync::atomic::Ordering;
        match args.first().map(|a| a.to_ascii_uppercase()).as_deref() {
            None => {
                let on = self.shared.verify.load(Ordering::Relaxed);
                self.say(if on { texts::CMD_VERIFY_ON } else { texts::CMD_VERIFY_OFF }, &[]);
            }
            Some("ON") if args.len() == 1 => self.shared.verify.store(true, Ordering::Relaxed),
            Some("OFF") if args.len() == 1 => self.shared.verify.store(false, Ordering::Relaxed),
            _ => self.fail(texts::CMD_ON_OR_OFF, &[]),
        }
    }

    /// `CHCP [nnn]`: show or change the process code page, which the
    /// programs it starts inherit.
    pub(super) fn cmd_chcp(&self, args: &[&str]) {
        let Some(arg) = args.first() else {
            let cp = self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed);
            self.say(texts::CMD_CODEPAGE, &[("codepage", &cp)]);
            return;
        };
        match arg.parse::<u32>() {
            Ok(cp) if args.len() == 1 && crate::loader::stubs::set_process_codepage(&self.shared, cp) => {}
            Ok(cp) if args.len() == 1 => self.fail(texts::CMD_NO_CODEPAGE, &[("codepage", &cp)]),
            _ => self.fail(texts::CMD_INVALID_PARAMETER, &[]),
        }
    }

    /// `DPATH [dirs | ;]`: show, set or clear the data file search path.
    pub(super) fn cmd_dpath(&self, text: &str) {
        self.search_path_var("DPATH", texts::CMD_NO_DPATH, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_follow_the_country_order() {
        assert_eq!(parse_date("12-03-26", 0), Some((2026, 12, 3)));
        assert_eq!(parse_date("3.12.2026", 1), Some((2026, 12, 3)));
        assert_eq!(parse_date("2026/12/03", 2), Some((2026, 12, 3)));
        assert_eq!(parse_date("02-29-24", 0), Some((2024, 2, 29)), "a leap day");
        assert_eq!(parse_date("02-29-25", 0), None);
        assert_eq!(parse_date("13-01-26", 0), None, "no 13th month");
        assert_eq!(parse_date("01-01-85", 0), Some((1985, 1, 1)), "80-99: 19xx");
        assert_eq!(parse_date("12-03", 0), None);
        assert_eq!(parse_date("a-b-c", 0), None);
        assert_eq!(format_date(2026, 12, 3, 0, '-'), "12-03-2026");
        assert_eq!(format_date(2026, 12, 3, 1, '.'), "03.12.2026");
        assert_eq!(format_date(2026, 12, 3, 2, '/'), "2026/12/03");
    }

    #[test]
    fn times_take_hours_and_optional_parts() {
        assert_eq!(parse_time("14"), Some((14, 0, 0, 0)));
        assert_eq!(parse_time("14:05"), Some((14, 5, 0, 0)));
        assert_eq!(parse_time("14:05:22"), Some((14, 5, 22, 0)));
        assert_eq!(parse_time("14:05:22.13"), Some((14, 5, 22, 13)));
        assert_eq!(parse_time("14.05.22"), Some((14, 5, 22, 0)));
        assert_eq!(parse_time("24:00"), None);
        assert_eq!(parse_time("12:60"), None);
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("1:2:3:4:5"), None);
    }
}
