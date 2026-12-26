// SPDX-License-Identifier: GPL-3.0-or-later
//! LIBUNI's calls that write and read dates (ADR-0235).

use super::{MAX_TEXT, UNIT};
use super::locales::variable;
use crate::loader::guest_ptr::GuestPtr;
use crate::uls::dates::{TM_BYTES, Tm, strftime, strptime};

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

    /// `UniStrptime`: the address of what it did not read, or NULL.
    pub(super) fn uni_strptime(&self, object: u64, text_at: u64, format: GuestPtr, place: GuestPtr) -> u64 {
        let Some(locale) = self.uni_locale(object) else { return 0 };
        let Some((text, format)) = self.uni_text(self.uni_pointer(text_at)).zip(self.uni_text(format)) else { return 0 };
        let Some(mut tm) = self.uni_tm(place) else { return 0 };
        let Some(taken) = strptime(&locale, &text, &format, &mut tm) else { return 0 };
        self.write_bytes_at(place, &tm.to_bytes()).map_or(0, |()| text_at + taken as u64 * UNIT)
    }
}
