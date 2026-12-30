// SPDX-License-Identifier: GPL-3.0-or-later

//! `DevPostDeviceModes` (PMGPI) and the PDF printer's job properties
//! dialog (ADR-0238): the paper and which way it lies, chosen in a
//! standard dialog of Warpine's (`pm_stddlg.rs`), over the program's
//! active window. OK writes the `DRIVDATA`; Cancel leaves the program's as
//! it was. Its look is Warpine's own.

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_stddlg::*;
use super::pmspl::{DPDM_ERROR, PMERR_DRIVER_NOT_FOUND, PMERR_INV_DRIVER_DATA};
use super::print_forms::{self, Given, JobProps, DRIVDATA_LEN, FORMS};
use super::{ApiResult, Loader};
use crate::texts;

/// `DevPostDeviceModes`' `flOptions` (`<pmdev.h>`): the job properties
/// asked of the user, the printer's own, the defaults without a dialog.
const DPDM_POSTJOBPROP: u32 = 0;
const DPDM_CHANGEPROP: u32 = 1;
const DPDM_QUERYJOBPROP: u32 = 2;
/// `DPDM_NONE`: there is nothing to set.
const DPDM_NONE: u32 = 0;
/// `PMERR_INV_DEVICE_NAME`: the driver has no such device.
const PMERR_INV_DEVICE_NAME: u32 = 0x2061;

/// The dialog's controls, beside `DID_OK` and `DID_CANCEL` (Warpine's own).
const DID_PAPER: u32 = 401;
const DID_PORTRAIT: u32 = 402;
const DID_LANDSCAPE: u32 = 403;
const DID_PAPER_PREFIX: u32 = 404;
const DID_ORIENTATION_GROUPBOX: u32 = 405;

// Layout (Warpine's own).
const CONTENT_W: i32 = 260;
const GROUP_PAD: i32 = 8;
const PAPER_DROP_H: i32 = FORMS.len() as i32 * super::CONTROL_LINE_H + 4;

/// A job properties dialog's state.
#[derive(Debug, Clone)]
pub struct JobDlgState {
    /// The program's `DRIVDATA`, checked when the dialog opened: the call
    /// that opened it waits for its end.
    data: GuestPtr,
    pub committed: bool,
}

/// A paper as the list shows it.
fn shown(form: &'static print_forms::Form) -> String {
    let (cx, cy) = JobProps::upright(form).millimetres();
    format!("{} ({cx} × {cy} mm)", form.name)
}

/// The controls of the dialog and its size.
fn layout() -> ((i32, i32), Vec<StdControl>) {
    let (b, l, e) = (CHROME_BORDER_W, STD_LABEL_H, STD_ENTRY_H);
    let x0 = b + STD_MARGIN;
    let button = |x: i32, y: i32, id: u32, text: texts::Text, style: u32| StdControl::new(
        "WC_BUTTON", text.shown(), (x, y, STD_BUTTON_W, STD_BUTTON_H), id, BS_PUSHBUTTON | WS_TABSTOP | style);
    let buttons_y = b + STD_MARGIN;
    let group_y = buttons_y + STD_BUTTON_H + STD_MARGIN;
    let group_h = e + l + GROUP_PAD;
    let radio_w = (CONTENT_W - 2 * GROUP_PAD) / 2;
    let radio = |i: i32, id: u32, text: texts::Text, style: u32| StdControl::new(
        "WC_BUTTON", text.shown(), (x0 + GROUP_PAD + i * radio_w, group_y + GROUP_PAD / 2, radio_w, e), id, BS_AUTORADIOBUTTON | style);
    let paper_y = group_y + group_h + STD_ROW_GAP;
    let label_y = paper_y + e;
    let cy = label_y + l + STD_MARGIN + chrome_title_height() + b;
    // Creation order = tab order; the group box comes before what it holds.
    let controls = vec![
        StdControl::new("WC_STATIC", texts::JOB_PAPER.shown(), (x0, label_y, CONTENT_W, l), DID_PAPER_PREFIX, SS_TEXT | DT_LEFT | DT_VCENTER),
        // The combination box reaches down over what its list covers.
        StdControl::new("WC_COMBOBOX", "", (x0, paper_y - PAPER_DROP_H, CONTENT_W, e + PAPER_DROP_H), DID_PAPER,
                        CBS_DROPDOWNLIST | WS_TABSTOP | WS_GROUP),
        StdControl::new("WC_STATIC", texts::JOB_ORIENTATION.shown(), (x0, group_y, CONTENT_W, group_h), DID_ORIENTATION_GROUPBOX, SS_GROUPBOX),
        radio(0, DID_PORTRAIT, texts::JOB_PORTRAIT, WS_TABSTOP | WS_GROUP),
        radio(1, DID_LANDSCAPE, texts::JOB_LANDSCAPE, 0),
        button(x0, buttons_y, DID_OK, texts::OK, BS_DEFAULT | WS_GROUP),
        button(x0 + STD_BUTTON_W + STD_BUTTON_GAP, buttons_y, DID_CANCEL, texts::CANCEL, 0),
    ];
    ((2 * x0 + CONTENT_W, cy), controls)
}

impl Loader {
    /// DevPostDeviceModes: job properties of the driver `driver` for its
    /// device `device`, in the `DRIVDATA` at `data`: how long one is with
    /// none given, the defaults, or what the user chooses, beginning with
    /// what is there.
    pub(super) fn dev_post_device_modes(&self, tid: u32, data: GuestPtr, driver: u32, device: u32, options: u32) -> ApiResult {
        let fail = |error: u32| { self.pm_error(tid, error); ApiResult::Normal(DPDM_ERROR as u32) };
        let name = |psz: u32| if psz == 0 { String::new() } else { self.read_guest_string(psz) };
        if !print_forms::is_driver(&name(driver)) { return fail(PMERR_DRIVER_NOT_FOUND); }
        let device = name(device);
        if !device.is_empty() && !device.eq_ignore_ascii_case(print_forms::DEVICE_NAME) { return fail(PMERR_INV_DEVICE_NAME); }
        if options == DPDM_CHANGEPROP { return ApiResult::Normal(DPDM_NONE); }
        if !matches!(options, DPDM_POSTJOBPROP | DPDM_QUERYJOBPROP) { return fail(PMERR_INVALID_PARAMETERS); }
        if data.is_null() { return ApiResult::Normal(DRIVDATA_LEN as u32); }
        if !self.output_ok_at(data, DRIVDATA_LEN) { return fail(PMERR_INVALID_PARAMETERS); }
        if options == DPDM_QUERYJOBPROP {
            return match self.write_bytes_at(data, &self.default_job_props().to_bytes()) {
                Some(()) => ApiResult::Normal(DEV_OK),
                None => fail(PMERR_INVALID_PARAMETERS),
            };
        }
        let props = match self.given_job_props(data) {
            Some(Given::Props(props)) => props,
            Some(Given::Nothing) => self.default_job_props(),
            Some(Given::Foreign) => return fail(PMERR_INV_DRIVER_DATA),
            None => return fail(PMERR_INVALID_PARAMETERS),
        };
        let Some(hmq) = self.shared.window_mgr.lock_or_recover().thread_queue(tid) else { return fail(PMERR_NO_MSG_QUEUE) };
        self.open_job_dialog(hmq, data, &props)
    }

    /// DevQueryDeviceNames: the devices of driver `driver` (their names and
    /// descriptions) and the data types it takes, each with its count: how
    /// many there is room for, 0 to be told how many there are, and how
    /// many were written.
    pub(super) fn dev_query_device_names(&self, driver: u32, devices: (u32, [u32; 2]), types: (u32, [u32; 1])) -> Result<(), u32> {
        let name = if driver == 0 { String::new() } else { self.read_guest_string(driver) };
        // The driver's file may be named.
        let base = name.rsplit(['\\', '/', ':']).next().unwrap_or_default();
        let base = base.split_once('.').filter(|(_, ext)| ext.eq_ignore_ascii_case("DRV")).map_or(base, |(base, _)| base);
        if !print_forms::is_driver(base) { return Err(PMERR_DRIVER_NOT_FOUND); }
        const DEVICES: [[(&str, usize); 2]; 1] = [[(print_forms::DEVICE_NAME, 32), (print_forms::DEVICE_NAME, 64)]];
        const TYPES: [[(&str, usize); 1]; 1] = [[("PM_Q_RAW", 16)]];
        let given = (self.list_room(devices, &DEVICES)?, self.list_room(types, &TYPES)?);
        self.tell_list(devices, &DEVICES, given.0)?;
        self.tell_list(types, &TYPES, given.1)
    }

    /// How many of `list`'s records there is room for at `arrays`, by the
    /// count at `count`.
    fn list_room<const N: usize>(&self, (count, arrays): (u32, [u32; N]), list: &[[(&str, usize); N]]) -> Result<usize, u32> {
        let room = (count != 0).then(|| self.guest_read::<i32>(count)).flatten().ok_or(PMERR_INVALID_PARAMETERS)?;
        let n = usize::try_from(room).map_err(|_| PMERR_INV_LENGTH_OR_COUNT)?.min(list.len());
        let fits = |at: u32, len: usize| at != 0 && self.guest_output_ok(at, len);
        if !fits(count, 4) || n > 0 && !(0..N).all(|a| fits(arrays[a], n * list[0][a].1)) { return Err(PMERR_INVALID_PARAMETERS); }
        Ok(n)
    }

    /// Write the first `n` records of `list`, or with no room for any how
    /// many there are.
    fn tell_list<const N: usize>(&self, (count, arrays): (u32, [u32; N]), list: &[[(&str, usize); N]], n: usize) -> Result<(), u32> {
        for (a, &at) in arrays.iter().enumerate() {
            let bytes: Vec<u8> = list[..n].iter().flat_map(|record| {
                let (text, len) = record[a];
                let mut field = vec![0; len];
                field[..text.len()].copy_from_slice(text.as_bytes());
                field
            }).collect();
            self.tell_bytes(at, &bytes)?;
        }
        self.tell_bytes(count, &(if n == 0 { list.len() } else { n } as u32).to_le_bytes())
    }

    /// Open the dialog for queue `hmq`, `props` shown.
    fn open_job_dialog(&self, hmq: u32, data: GuestPtr, props: &JobProps) -> ApiResult {
        let hwnd = {
            let (size, controls) = layout();
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // The call names no owner: the program's active window is it.
            let active = wm.find_frame_for_hwnd(wm.focused_hwnd());
            let owner = if wm.get_window(active).is_some_and(|w| w.hmq == hmq) { active } else { 0 };
            let pos = place(true, parent_area(&wm, owner), (0, 0), size);
            let hwnd = create_std_dialog(&mut wm, hmq, owner, 0, texts::JOB_TITLE.shown(), pos, size, &controls);
            wm.std_dialogs.insert(hwnd, StdDialog::Job(JobDlgState { data, committed: false }));
            hwnd
        };
        self.std_set_list(hwnd, DID_PAPER, FORMS.iter().map(shown).collect());
        self.std_select_item(hwnd, DID_PAPER, FORMS.iter().position(|f| f == props.form).unwrap_or(0));
        let (chosen, focus) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let focus = wm.find_child_by_id(hwnd, DID_PAPER).map_or(0, |h| wm.focus_window_for(wm.text_window(h)));
            (wm.find_child_by_id(hwnd, if props.landscape { DID_LANDSCAPE } else { DID_PORTRAIT }), focus)
        };
        if let Some(h) = chosen { self.dispatch_builtin_control(h, BM_SETCHECK, 1, 0); }
        self.std_dialog_start(hwnd, hmq, focus, 0, false, 0)
    }

    /// The job properties dialog's processing of one message.
    pub(super) fn job_dlg_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        match (msg, mp1 & 0xFFFF) {
            (WM_COMMAND, id @ (DID_OK | DID_CANCEL)) => self.dismiss_dialog(hwnd, id),
            (WM_CLOSE, _) => self.dismiss_dialog(hwnd, DID_CANCEL),
            _ => return self.def_dlg_proc(hwnd, msg, mp1, mp2),
        }
        ApiResult::Normal(0)
    }

    /// The dialog `hwnd` is dismissed with `result`: OK writes what it shows
    /// into the program's `DRIVDATA`.
    pub(super) fn job_dlg_commit(&self, hwnd: u32, result: u32) {
        let data = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(StdDialog::Job(s)) = wm.std_dialogs.get_mut(hwnd) else { return };
            s.committed = true;
            s.data
        };
        if result != DID_OK { return; }
        let form = self.std_selected(hwnd, DID_PAPER).first().and_then(|&(i, _)| FORMS.get(i)).unwrap_or(&FORMS[0]);
        let props = JobProps { form, landscape: self.std_check_state(hwnd, DID_LANDSCAPE) != 0 };
        if self.write_bytes_at(data, &props.to_bytes()).is_none() {
            log::warn!("  DevPostDeviceModes: the DRIVDATA at {data:x?} was taken away while its dialog was open");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRIVER: u32 = 0x5000;
    const DEVICE: u32 = 0x5040;
    const DATA: u32 = 0x5100;

    /// A loader with the driver's and the device's name in its memory.
    fn named() -> Loader {
        let l = Loader::new_mock();
        l.guest_write_bytes(DRIVER, b"PDF.Warpine PDF Printer\0").unwrap();
        l.guest_write_bytes(DEVICE, b"Warpine PDF Printer\0").unwrap();
        l
    }

    fn post(l: &Loader, data: u32, driver: u32, device: u32, options: u32) -> u32 {
        match l.dev_post_device_modes(0, GuestPtr::narrow(data), driver, device, options) {
            ApiResult::Normal(v) => v,
            _ => panic!("a dialog"),
        }
    }

    fn last_error(l: &Loader) -> u32 { l.shared.pm_errors.take(0) & 0xFFFF }

    #[test]
    fn the_size_and_the_defaults_need_no_dialog() {
        let l = named();
        assert_eq!(post(&l, 0, DRIVER, DEVICE, DPDM_POSTJOBPROP), 48);
        assert_eq!(post(&l, DATA, DRIVER, 0, DPDM_QUERYJOBPROP), DEV_OK);
        // The mock's region is the United States.
        assert_eq!(l.guest_read_bytes(DATA, 48).unwrap(), JobProps::upright(print_forms::Form::named("Letter").unwrap()).to_bytes());
        assert_eq!(post(&l, DATA, DRIVER, DEVICE, DPDM_CHANGEPROP), DPDM_NONE);
    }

    #[test]
    fn what_is_not_the_drivers_fails_with_its_error() {
        let l = named();
        l.guest_write_bytes(DATA, b"PSCRIPT\0").unwrap();
        let error = DPDM_ERROR as u32;
        for (case, call, expected) in [
            ("no driver", (0, 0, 0, DPDM_POSTJOBPROP), PMERR_DRIVER_NOT_FOUND),
            ("another driver", (0, DATA, 0, DPDM_POSTJOBPROP), PMERR_DRIVER_NOT_FOUND),
            ("another device", (0, DRIVER, DATA, DPDM_POSTJOBPROP), PMERR_INV_DEVICE_NAME),
            ("no such option", (0, DRIVER, 0, 3), PMERR_INVALID_PARAMETERS),
            ("no memory", (0xFFFF_FFF0, DRIVER, 0, DPDM_QUERYJOBPROP), PMERR_INVALID_PARAMETERS),
            ("another driver's data", (DATA, DRIVER, 0, DPDM_POSTJOBPROP), PMERR_INV_DRIVER_DATA),
        ] {
            assert_eq!((post(&l, call.0, call.1, call.2, call.3), last_error(&l)), (error, expected), "{case}");
        }
        l.guest_write_bytes(DATA, &[0; 48]).unwrap();
        assert_eq!((post(&l, DATA, DRIVER, 0, DPDM_POSTJOBPROP), last_error(&l)), (error, PMERR_NO_MSG_QUEUE), "no queue, no dialog");
    }

    /// The dialog begins with the program's properties, OK writes what was
    /// chosen, Cancel nothing.
    #[test]
    fn the_dialog_writes_what_was_chosen() {
        let l = named();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
        }
        let a5 = print_forms::Form::named("A5").unwrap();
        let before = JobProps { form: a5, landscape: true }.to_bytes();
        let open = || {
            l.guest_write_bytes(DATA, &before).unwrap();
            match l.dev_post_device_modes(0, GuestPtr::narrow(DATA), DRIVER, DEVICE, DPDM_POSTJOBPROP) {
                ApiResult::DlgRunLoop { hwnd_dlg, .. } => hwnd_dlg,
                _ => panic!("no dialog"),
            }
        };
        let dialog = open();
        assert_eq!(l.std_selected(dialog, DID_PAPER), [(2, "A5 (148 × 210 mm)".to_string())]);
        assert_eq!([DID_PORTRAIT, DID_LANDSCAPE].map(|id| l.std_check_state(dialog, id)), [0, 1]);
        l.std_select_item(dialog, DID_PAPER, 4);
        l.job_dlg_message(dialog, WM_COMMAND, DID_CANCEL, 0);
        assert_eq!(l.guest_read_bytes(DATA, 48).unwrap(), before, "cancelled");
        let dialog = open();
        l.std_select_item(dialog, DID_PAPER, 4);
        l.job_dlg_message(dialog, WM_COMMAND, DID_OK, 0);
        let letter = print_forms::Form::named("Letter").unwrap();
        assert_eq!(l.guest_read_bytes(DATA, 48).unwrap(), JobProps { form: letter, landscape: true }.to_bytes());
        assert_eq!(l.std_dialog_return(dialog, DID_CANCEL), DEV_OK, "DEV_OK, whichever button");
        // Destroyed under the call.
        let dialog = open();
        l.shared.window_mgr.lock_or_recover().destroy_window(dialog);
        assert_eq!(l.std_dialog_return(dialog, DID_CANCEL), DPDM_ERROR as u32);
        assert_eq!(l.guest_read_bytes(DATA, 48).unwrap(), before);
    }

    /// Its texts fit their controls, in each language.
    #[test]
    fn the_texts_have_room() {
        use crate::gui::font::{text_width, FontSpec};
        /// The circle before a radio button's text.
        const BEFORE_TEXT: i32 = 18;
        let width = |t: &str| text_width(t, FontSpec::system());
        for languages in ["en_US", "zh_TW", "ja_JP"] {
            let languages = crate::settings::locale_names::known_languages(languages).unwrap();
            for t in [texts::JOB_PORTRAIT, texts::JOB_LANDSCAPE] {
                assert!(width(t.shown_in(&languages)) + BEFORE_TEXT <= (CONTENT_W - 2 * GROUP_PAD) / 2, "{t:?}");
            }
            for t in [texts::JOB_PAPER, texts::JOB_ORIENTATION] { assert!(width(t.shown_in(&languages)) <= CONTENT_W - 2 * GROUP_PAD, "{t:?}"); }
        }
        assert!(FORMS.iter().all(|f| width(&shown(f)) < CONTENT_W - 30));
    }
}
