// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The PDF printer's papers and its job properties (ADR-0238): the forms
//! `DevQueryHardcopyCaps` tells, and the `DRIVDATA` a program carries from
//! `DevPostDeviceModes` or a queue's record to `DevOpenDC`. Pure, so the
//! fuzz target `print_forms` reads it through `#[path]`.
//!
//! Warpine's own (unverified): the list, its order, and what the general
//! data holds.

/// The printer's resolution, pels an inch (ADR-0202).
pub const PRINTER_DPI: u32 = 96;
/// Tenths of a millimetre in an inch.
const TENTHS_PER_INCH: u32 = 254;

/// The driver's name, its device's, and both as a queue's record has them.
pub const DRIVER_NAME: &str = "PDF";
pub const DEVICE_NAME: &str = "Warpine PDF Printer";
pub const DRIVER_AND_DEVICE: &str = "PDF.Warpine PDF Printer";

/// A paper, upright: its name and its sides in tenths of a millimetre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    /// Its number in a [`DRIVDATA`](JobProps::to_bytes), which a program
    /// may keep: never given another meaning.
    pub id: u16,
    /// Its name; a setting's word is this in small letters.
    pub name: &'static str,
    width: u32,
    height: u32,
}

/// The papers, in the order they are listed.
pub const FORMS: [Form; 7] = [
    Form { id: 1, name: "A3", width: 2970, height: 4200 },
    Form { id: 2, name: "A4", width: 2100, height: 2970 },
    Form { id: 3, name: "A5", width: 1480, height: 2100 },
    Form { id: 4, name: "B5", width: 1820, height: 2570 },
    Form { id: 5, name: "Letter", width: 2159, height: 2794 },
    Form { id: 6, name: "Legal", width: 2159, height: 3556 },
    Form { id: 7, name: "Tabloid", width: 2794, height: 4318 },
];

impl Form {
    /// The form `name` names, case aside.
    pub fn named(name: &str) -> Option<&'static Form> { FORMS.iter().find(|f| f.name.eq_ignore_ascii_case(name.trim())) }

    fn of_id(id: u16) -> Option<&'static Form> { FORMS.iter().find(|f| f.id == id) }
}

/// A job's properties: its paper, and whether it lies on its side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobProps {
    pub form: &'static Form,
    pub landscape: bool,
}

/// `DRIVDATA`'s fixed part (`<pmdev.h>`): `cb`, `lVersion` and
/// `szDeviceName`; the general data follows.
const CB: usize = 0;
const VERSION: usize = 4;
const DEVICE: usize = 8;
const GENERAL: usize = 40;
const DEVICE_LEN: usize = GENERAL - DEVICE;
/// Warpine's general data: a mark, the form's number, the orientation.
const MARK: &[u8; 4] = b"WPDF";
const FORM: usize = GENERAL + 4;
const ORIENTATION: usize = GENERAL + 6;
/// The whole of it.
pub const DRIVDATA_LEN: usize = GENERAL + 8;
const DRIVDATA_VERSION: u32 = 1;
const PORTRAIT: u16 = 0;
const LANDSCAPE: u16 = 1;

/// What a program's `DRIVDATA` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// Nothing but zeroes after its length: a buffer just made.
    Nothing,
    Props(JobProps),
    /// Another driver's data, or no job properties at all.
    Foreign,
}

impl JobProps {
    pub fn upright(form: &'static Form) -> Self { Self { form, landscape: false } }

    /// The page's sides in tenths of a millimetre, as it lies.
    fn sides(&self) -> (u32, u32) { if self.landscape { (self.form.height, self.form.width) } else { (self.form.width, self.form.height) } }

    /// The page's size in pels.
    pub fn pels(&self) -> (u32, u32) {
        let pels = |tenths: u32| (tenths * PRINTER_DPI + TENTHS_PER_INCH / 2) / TENTHS_PER_INCH;
        let (w, h) = self.sides();
        (pels(w), pels(h))
    }

    /// The page's size in whole millimetres.
    pub fn millimetres(&self) -> (u32, u32) {
        let (w, h) = self.sides();
        ((w + 5) / 10, (h + 5) / 10)
    }

    /// The `DRIVDATA` that says so.
    pub fn to_bytes(self) -> [u8; DRIVDATA_LEN] {
        let mut b = [0u8; DRIVDATA_LEN];
        b[CB..CB + 4].copy_from_slice(&(DRIVDATA_LEN as u32).to_le_bytes());
        b[VERSION..VERSION + 4].copy_from_slice(&DRIVDATA_VERSION.to_le_bytes());
        b[DEVICE..DEVICE + DEVICE_NAME.len()].copy_from_slice(DEVICE_NAME.as_bytes());
        b[GENERAL..GENERAL + MARK.len()].copy_from_slice(MARK);
        b[FORM..FORM + 2].copy_from_slice(&self.form.id.to_le_bytes());
        b[ORIENTATION..ORIENTATION + 2].copy_from_slice(&(if self.landscape { LANDSCAPE } else { PORTRAIT }).to_le_bytes());
        b
    }
}

/// What the `DRIVDATA` in `b` (its first [`DRIVDATA_LEN`] bytes, or fewer
/// when the program has no more) says. Its `cb` counts too: general data
/// past it is not the program's word.
pub fn given(b: &[u8]) -> Given {
    let u32_at = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let u16_at = |at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    if b.get(VERSION..).is_none_or(|rest| rest.iter().all(|&x| x == 0)) { return Given::Nothing; }
    let read = || {
        if (u32_at(CB)? as usize) < DRIVDATA_LEN || u32_at(VERSION)? != DRIVDATA_VERSION { return None; }
        let device = b.get(DEVICE..DEVICE + DEVICE_LEN)?;
        let device = &device[..device.iter().position(|&c| c == 0)?];
        if !device.is_empty() && device != DEVICE_NAME.as_bytes() { return None; }
        if b.get(GENERAL..FORM)? != MARK { return None; }
        let landscape = match u16_at(ORIENTATION)? { PORTRAIT => false, LANDSCAPE => true, _ => return None };
        Some(JobProps { form: Form::of_id(u16_at(FORM)?)?, landscape })
    };
    read().map_or(Given::Foreign, Given::Props)
}

/// Whether `driver` (`PDF`, or `PDF.Warpine PDF Printer`) names this driver.
pub fn is_driver(driver: &str) -> bool {
    let (name, device) = driver.split_once('.').unwrap_or((driver, ""));
    name.eq_ignore_ascii_case(DRIVER_NAME) && (device.is_empty() || device.eq_ignore_ascii_case(DEVICE_NAME))
}

/// The form of a user whose setting says `setting` and whose region writes
/// on A4 or not.
pub fn default_form(setting: Option<&str>, on_a4: bool) -> &'static Form {
    let own = setting.and_then(Form::named);
    own.unwrap_or_else(|| Form::named(if on_a4 { "A4" } else { "Letter" }).unwrap_or(&FORMS[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(name: &str) -> &'static Form { Form::named(name).expect(name) }

    #[test]
    fn a_page_is_its_paper_at_96_pels_an_inch() {
        // ADR-0202's A4 page, and the sizes in inches times 96.
        for (name, pels, mm) in [("A4", (794, 1123), (210, 297)), ("letter", (816, 1056), (216, 279)),
                                 ("LEGAL", (816, 1344), (216, 356)), ("Tabloid", (1056, 1632), (279, 432)), ("A3", (1123, 1587), (297, 420))] {
            let upright = JobProps::upright(form(name));
            assert_eq!((upright.pels(), upright.millimetres()), (pels, mm), "{name}");
            let lying = JobProps { landscape: true, ..upright };
            assert_eq!((lying.pels(), lying.millimetres()), ((pels.1, pels.0), (mm.1, mm.0)), "{name} on its side");
        }
        assert_eq!(Form::named("A0"), None);
    }

    /// The numbers a program may have kept: a change here breaks its files.
    #[test]
    fn a_forms_number_never_changes() {
        let ids: Vec<(u16, &str)> = FORMS.iter().map(|f| (f.id, f.name)).collect();
        assert_eq!(ids, [(1, "A3"), (2, "A4"), (3, "A5"), (4, "B5"), (5, "Letter"), (6, "Legal"), (7, "Tabloid")]);
    }

    #[test]
    fn job_properties_survive_their_drivdata() {
        for f in &FORMS {
            for landscape in [false, true] {
                let p = JobProps { form: f, landscape };
                assert_eq!(given(&p.to_bytes()), Given::Props(p));
            }
        }
        let b = JobProps::upright(form("A5")).to_bytes();
        assert_eq!((&b[..8], &b[8..28], b[39]), (&[48, 0, 0, 0, 1, 0, 0, 0][..], &b"Warpine PDF Printer\0"[..], 0));
    }

    #[test]
    fn other_drivdata_is_foreign_and_an_empty_one_nothing() {
        let good = JobProps::upright(form("A4")).to_bytes();
        let with = |at: usize, v: u8| { let mut b = good; b[at] = v; given(&b) };
        assert_eq!(with(CB, 47), Given::Foreign, "shorter than its data");
        assert_ne!(with(CB, 200), Given::Foreign, "a longer buffer");
        assert_eq!(with(VERSION, 2), Given::Foreign);
        assert_eq!(with(DEVICE, b'w'), Given::Foreign, "another device");
        assert_eq!(with(GENERAL, b'X'), Given::Foreign);
        assert_eq!(with(FORM, 0), Given::Foreign, "no such form");
        assert_eq!(with(FORM, 8), Given::Foreign);
        assert_eq!(with(ORIENTATION, 2), Given::Foreign);
        assert_eq!(given(&good[..44]), Given::Foreign, "cut");
        let mut unnamed = good;
        unnamed[DEVICE..GENERAL].fill(0);
        assert_eq!(given(&unnamed), Given::Props(JobProps::upright(form("A4"))), "no device named");
        unnamed[DEVICE..GENERAL].fill(b'x');
        assert_eq!(given(&unnamed), Given::Foreign, "a name without an end");
        let mut empty = [0u8; DRIVDATA_LEN];
        empty[CB] = 48;
        assert_eq!((given(&empty), given(&[]), given(&[9, 0, 0, 0])), (Given::Nothing, Given::Nothing, Given::Nothing));
    }

    #[test]
    fn the_driver_is_named_with_or_without_its_device() {
        for ours in ["PDF", "pdf", "PDF.Warpine PDF Printer", "PDF."] { assert!(is_driver(ours), "{ours}"); }
        for other in ["", "PSCRIPT", "PSCRIPT.Warpine PDF Printer", "PDF.LaserJet", "PDFX"] { assert!(!is_driver(other), "{other}"); }
        assert_eq!(DRIVER_AND_DEVICE, format!("{DRIVER_NAME}.{DEVICE_NAME}"));
    }

    #[test]
    fn the_paper_is_the_settings_then_the_regions() {
        assert_eq!(default_form(None, true).name, "A4");
        assert_eq!(default_form(None, false).name, "Letter");
        assert_eq!(default_form(Some("a5"), false).name, "A5");
        assert_eq!(default_form(Some("foolscap"), true).name, "A4", "no paper Warpine has");
    }
}
