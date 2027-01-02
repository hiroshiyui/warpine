// SPDX-License-Identifier: GPL-3.0-or-later
//
// `MCI_RECORD` and `MCI_SAVE` for the waveaudio device (round nine C3),
// after IBM's *Multimedia Programming Reference* and Open Watcom's
// `mcios2.h` (`MCI_RECORD` 14, `MCI_SAVE` 16, `MCI_RECORD_PARMS`:
// `hwndCallback`, `ulFrom`, `ulTo`; `MCI_SAVE_PARMS`: `hwndCallback`,
// `pszFileName`; `MCI_TO` 0x08, `MCI_RECORD_INSERT` 0x100,
// `MCI_RECORD_OVERWRITE` 0x200, `MCI_SAVE_FILE` 0x100, `MCI_MODE_RECORD` 5).
//
// A recording goes into the device's samples, in its format, from
// `ulFrom` (`MCI_FROM`) or the current position, up to `ulTo` (`MCI_TO`)
// or until `MCI_STOP`; the samples come from the `AudioService`
// (`gui/audio_record.rs`: the host's recording device, or the file
// `WARPINE_AUDIO_SOURCE` names), pulled as the program asks about the
// device. `MCI_SAVE` writes the samples to a WAV file through the drives.
//
// Warpine's own (unverified, `doc/unverified.md`): inserting by default;
// a recording without `MCI_TO` ending at `audio_record::MAX_RECORDING_BYTES`;
// `MCI_SAVE` without a file name saving to the device's element, and a
// saved file becoming the element; a device that cannot record answering
// `MCIERR_UNSUPPORTED_FUNCTION`.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use log::{debug, warn};

use super::mmpm::*;
use super::mutex_ext::MutexExt;
use crate::gui::audio::AudioService;
use crate::gui::audio_record::MAX_RECORDING_BYTES;

/// `ulTo` in `MCI_RECORD_PARMS` is valid.
pub const MCI_TO: u32 = 0x0000_0008;
/// Recorded samples go in between the ones there (the default).
pub const MCI_RECORD_INSERT: u32 = 0x0000_0100;
/// Recorded samples replace the ones there.
pub const MCI_RECORD_OVERWRITE: u32 = 0x0000_0200;
/// `pszFileName` in `MCI_SAVE_PARMS` is valid.
pub const MCI_SAVE_FILE: u32 = 0x0000_0100;
/// `MCI_STATUS_MODE`'s value while recording.
pub const MCI_MODE_RECORD: u32 = 5;

// MCI_RECORD_PARMS / MCI_SAVE_PARMS offsets.
const RECORD_PARMS_FROM: u32 = 4;
const RECORD_PARMS_TO: u32 = 8;
const SAVE_PARMS_FILE: u32 = 4;

/// How often a wait for a recording's end looks at it.
const RECORD_POLL: Duration = Duration::from_millis(20);

/// A recording going into a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceRecording {
    /// The service's recording.
    pub id: u32,
    /// Where the next samples go, in bytes.
    pub at: usize,
    /// In between the samples there, or over them.
    pub insert: bool,
    /// The bytes still to record.
    pub left: usize,
}

/// Put what `rec` recorded since the last pull into `dev`'s samples; at its
/// end (`last`, or nothing left to record) the recording stops. Whether it
/// ended.
pub fn pull(dev: &mut MciDevice, audio: &AudioService, last: bool) -> bool {
    let Some(mut rec) = dev.recording else { return true };
    // A recording the backend dropped (it failed) ends here.
    let (mut data, gone) = if last { (audio.stop_recording(rec.id), true) } else {
        match audio.take_recorded(rec.id) { Some(d) => (d, false), None => (Vec::new(), true) }
    };
    let at = rec.at.min(dev.pcm.len());
    // A device's samples stay within MAX_RECORDING_BYTES, however often
    // it records: what would pass it is not kept, and the recording ends.
    let room = if rec.insert { MAX_RECORDING_BYTES.saturating_sub(dev.pcm.len()) }
               else { (dev.pcm.len() - at).saturating_add(MAX_RECORDING_BYTES.saturating_sub(dev.pcm.len())) };
    rec.left = rec.left.min(room);
    data.truncate(rec.left);
    if rec.insert {
        dev.pcm.splice(at..at, data.iter().copied());
    } else {
        let over = data.len().min(dev.pcm.len() - at);
        dev.pcm[at..at + over].copy_from_slice(&data[..over]);
        dev.pcm.extend_from_slice(&data[over..]);
    }
    rec.at = at + data.len();
    rec.left -= data.len();
    dev.current_position = u32::try_from(rec.at).unwrap_or(u32::MAX);
    let ended = gone || rec.left == 0;
    if ended {
        if !gone { audio.stop_recording(rec.id); }
        dev.recording = None;
        dev.mode = MciMode::Stopped;
    } else {
        dev.recording = Some(rec);
    }
    ended
}

/// The bytes of `ms` milliseconds at `spec`'s rate, in whole frames.
fn ms_bytes(ms: u32, spec: crate::gui::audio::PcmSpec) -> usize {
    let frame = spec.bytes_per_frame().max(1) as u64;
    (u64::from(spec.bytes_per_sec()) * u64::from(ms) / 1000 / frame * frame) as usize
}

/// Names tried for the new file of an MCI_SAVE.
const MAX_SAVE_NAMES: u32 = 1000;

/// A WAV file of `pcm` in `spec`.
pub fn wav_file(spec: crate::gui::audio::PcmSpec, pcm: &[u8]) -> Vec<u8> {
    let mut out = crate::gui::audio_capture::wav_header(spec, u32::try_from(pcm.len()).unwrap_or(u32::MAX)).to_vec();
    out.extend_from_slice(pcm);
    out
}

/// How a recording was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordRequest {
    pub from_ms: Option<u32>,
    pub to_ms: Option<u32>,
    pub insert: bool,
    pub wait: bool,
    pub notify: bool,
}

impl super::Loader {
    /// MCI_RECORD (14): record into the device, from `ulFrom` to `ulTo`.
    pub(crate) fn mci_record(&self, device_id: u32, param1: u32, param2: u32, user_parm: u16) -> u32 {
        if param1 & MCI_RECORD_INSERT != 0 && param1 & MCI_RECORD_OVERWRITE != 0 { return MCIERR_INVALID_FLAG; }
        let read = |flag: u32, off: u32| -> Result<Option<u32>, u32> {
            if param1 & flag == 0 { return Ok(None); }
            if param2 == 0 { return Err(MCIERR_MISSING_PARAMETER); }
            self.guest_read::<u32>(param2.wrapping_add(off)).map(Some).ok_or(MCIERR_INVALID_BUFFER)
        };
        let (from_ms, to_ms) = match (read(MCI_FROM, RECORD_PARMS_FROM), read(MCI_TO, RECORD_PARMS_TO)) {
            (Ok(f), Ok(t)) => (f, t),
            (Err(e), _) | (_, Err(e)) => return e,
        };
        let hwnd = if param2 != 0 { self.guest_read::<u32>(param2).unwrap_or(0) } else { 0 };
        let req = RecordRequest { from_ms, to_ms, insert: param1 & MCI_RECORD_OVERWRITE == 0,
                                  wait: param1 & MCI_WAIT != 0, notify: param1 & MCI_NOTIFY != 0 };
        self.mci_record_with(device_id, req, hwnd, user_parm)
    }

    /// Start recording into `device_id` as `req` asks; with `wait` until it
    /// ends, with `notify` `MM_MCINOTIFY` to `hwnd` then.
    pub(crate) fn mci_record_with(&self, device_id: u32, req: RecordRequest, hwnd: u32, user_parm: u16) -> u32 {
        let audio = &self.shared.audio;
        let mut mgr = self.shared.mmpm_mgr.lock_or_recover();
        let Some(dev) = mgr.devices.get_mut(&(device_id as u16)) else { return MCIERR_INVALID_DEVICE_ID };
        // An earlier recording ends here, and playback stops.
        super::mmpm::end_activity(dev, audio);
        let spec = dev.spec;
        if !audio.can_record() {
            warn!("mciRecord: nothing to record from (no recording device or {})", crate::gui::audio_record::SOURCE_ENV);
            return MCIERR_UNSUPPORTED_FUNCTION;
        }
        let at = req.from_ms.map_or(dev.current_position as usize, |ms| ms_bytes(ms, spec)).min(dev.pcm.len());
        let cap = MAX_RECORDING_BYTES / spec.bytes_per_frame().max(1) as usize * spec.bytes_per_frame().max(1) as usize;
        let left = match req.to_ms {
            Some(to) => match ms_bytes(to, spec).checked_sub(at) {
                Some(n) if n > 0 => n.min(cap),
                _ => return MCIERR_OUTOFRANGE,
            },
            None => cap,
        };
        let Some(id) = audio.start_recording(spec) else { return MCIERR_CANNOT_LOAD_DRIVER };
        dev.recording = Some(DeviceRecording { id, at, insert: req.insert, left });
        dev.mode = MciMode::Recording;
        dev.notify_hwnd = hwnd;
        debug!("mciRecord: device {device_id} recording {id} at byte {at}, {left} bytes at most");
        let cancel = Arc::new(AtomicBool::new(false));
        dev.notify_cancel = Some(Arc::clone(&cancel));
        drop(mgr);
        let notify = req.notify && hwnd != 0;
        if req.wait {
            let code = record_until_end(&self.shared, device_id, id, &cancel, &|| self.interrupted() || self.shutting_down());
            if notify && let Some(code) = code {
                post_notify(&self.shared, hwnd, code, user_parm, device_id, MCI_RECORD);
            }
        } else if notify {
            let shared = Arc::clone(&self.shared);
            let watcher = std::thread::Builder::new().spawn(move || {
                if let Some(code) = record_until_end(&shared, device_id, id, &cancel, &|| false) {
                    post_notify(&shared, hwnd, code, user_parm, device_id, MCI_RECORD);
                }
            });
            if let Err(e) = watcher { warn!("mciRecord: no thread for its notification: {e}"); }
        }
        MCIERR_SUCCESS
    }

    /// MCI_SAVE (16): write the device's samples to `pszFileName`
    /// (`MCI_SAVE_FILE`) or its element, as a WAV file.
    pub(crate) fn mci_save(&self, device_id: u32, param1: u32, param2: u32, user_parm: u16) -> u32 {
        let file = if param1 & MCI_SAVE_FILE != 0 {
            if param2 == 0 { return MCIERR_MISSING_PARAMETER; }
            let Some(p) = self.guest_read::<u32>(param2.wrapping_add(SAVE_PARMS_FILE)) else { return MCIERR_INVALID_BUFFER };
            let name = self.read_guest_string(p);
            if name.is_empty() { return MCIERR_MISSING_PARAMETER; }
            Some(name)
        } else { None };
        let rc = self.mci_save_to(device_id, file.as_deref());
        // MCI_NOTIFY: the save is done when the call returns.
        if rc == MCIERR_SUCCESS && param1 & MCI_NOTIFY != 0 && param2 != 0
            && let Some(hwnd) = self.guest_read::<u32>(param2).filter(|&h| h != 0) {
            post_notify(&self.shared, hwnd, MCI_NOTIFY_SUCCESSFUL, user_parm, device_id, MCI_SAVE);
        }
        rc
    }

    /// Write `device_id`'s samples to `file`, else its element.
    pub(crate) fn mci_save_to(&self, device_id: u32, file: Option<&str>) -> u32 {
        let (name, bytes) = {
            let mut mgr = self.shared.mmpm_mgr.lock_or_recover();
            let Some(dev) = mgr.devices.get_mut(&(device_id as u16)) else { return MCIERR_INVALID_DEVICE_ID };
            if dev.recording.is_some() { pull(dev, &self.shared.audio, false); }
            let name = file.map(str::to_owned).unwrap_or_else(|| dev.element_name.clone());
            if name.is_empty() { return MCIERR_MISSING_PARAMETER; }
            (name, wav_file(dev.spec, &dev.pcm))
        };
        if let Err(e) = self.save_file_via_vfs(&name, &bytes) {
            warn!("mciSave: cannot write '{name}': {e}");
            return MCIERR_FILE_NOT_FOUND;
        }
        if let Some(dev) = self.shared.mmpm_mgr.lock_or_recover().devices.get_mut(&(device_id as u16)) {
            dev.element_name = name;
        }
        MCIERR_SUCCESS
    }

    /// Write `bytes` to the OS/2 file `os2_path`. They go into a new file
    /// beside it, which then takes its name: a full disk leaves the old
    /// file as it was. Where no file can be made beside it (a package's
    /// grant of this file alone), it is written itself.
    fn save_file_via_vfs(&self, os2_path: &str, bytes: &[u8]) -> Result<(), String> {
        let folder = &os2_path[..os2_path.rfind(['\\', '/', ':']).map_or(0, |i| i + 1)];
        let free = |n: &u32| {
            let name = format!("{folder}MCI{n:05}.TMP");
            self.shared.drive_mgr.lock_or_recover().query_path_info(&name, 1).is_err().then_some(name)
        };
        let Some(temporary) = (0..MAX_SAVE_NAMES).find_map(|n| free(&n)) else { return self.write_file_via_vfs(os2_path, bytes) };
        if let Err(e) = self.write_file_via_vfs(&temporary, bytes) {
            let made = self.shared.drive_mgr.lock_or_recover().delete_file(&temporary).is_ok();
            return if made { Err(e) } else { self.write_file_via_vfs(os2_path, bytes) };
        }
        let dm = self.shared.drive_mgr.lock_or_recover();
        let replaced = if dm.query_path_info(os2_path, 1).is_ok() { dm.delete_file(os2_path) } else { Ok(()) };
        replaced.and_then(|()| dm.rename_file(&temporary, os2_path)).map_err(|e| {
            // Best effort: what could not be put in place goes again.
            let _ = dm.delete_file(&temporary);
            format!("{e:?}")
        })
    }

    /// Write `bytes` to the OS/2 file `os2_path` through the drives, as a
    /// program's `DosOpen` would (made or replaced), the drive manager's
    /// lock held only to open and close it.
    fn write_file_via_vfs(&self, os2_path: &str, bytes: &[u8]) -> Result<(), String> {
        use super::vfs::{ExistAction, NewAction, OpenFlags, OpenMode, SharingMode};
        use std::io::Write;
        let flags = OpenFlags { exist_action: ExistAction::Replace, new_action: NewAction::Create };
        let mut host = super::vfs::open_host_file(&self.shared.drive_mgr, os2_path, OpenMode::WriteOnly, SharingMode::DenyReadWrite, flags)
            .map_err(|e| format!("{e:?}"))?.ok_or_else(|| "not a file".to_string())?;
        host.write_all(bytes).map_err(|e| e.to_string())
    }
}

/// Follow recording `id` of `device_id` until it ends, pulling it in:
/// the notify code, or `None` when `give_up` said to leave it going.
fn record_until_end(shared: &Arc<super::SharedState>, device_id: u32, id: u32, cancel: &AtomicBool,
                    give_up: &dyn Fn() -> bool) -> Option<u32> {
    loop {
        {
            let mut mgr = shared.mmpm_mgr.lock_or_recover();
            let Some(dev) = mgr.devices.get_mut(&(device_id as u16)) else { return Some(MCI_NOTIFY_ABORTED) };
            if cancel.load(Ordering::Relaxed) { return Some(MCI_NOTIFY_SUPERSEDED); }
            if dev.recording.map(|r| r.id) != Some(id) { return Some(MCI_NOTIFY_SUPERSEDED); }
            if pull(dev, &shared.audio, false) {
                dev.notify_cancel = None;
                return Some(MCI_NOTIFY_SUCCESSFUL);
            }
        }
        if give_up() { return None; }
        std::thread::sleep(RECORD_POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::audio::{PcmSpec, SampleFormat};

    const SPEC: PcmSpec = PcmSpec { freq: 1000, channels: 1, format: SampleFormat::U8 };

    fn device(pcm: Vec<u8>) -> MciDevice {
        MciDevice::new("waveaudio", "", "", SPEC, pcm)
    }

    fn with_source(samples: Vec<u8>) -> AudioService {
        let audio = AudioService::default();
        audio.set_source(crate::gui::audio_record::SourceWav { spec: SPEC, data: samples });
        audio
    }

    #[test]
    fn a_recording_is_inserted_or_written_over() {
        let audio = with_source(vec![9; 1000]);
        let mut dev = device(vec![1, 2, 3, 4]);
        let id = audio.start_recording(SPEC).unwrap();
        dev.recording = Some(DeviceRecording { id, at: 2, insert: true, left: 3 });
        std::thread::sleep(Duration::from_millis(10));
        let ended = pull(&mut dev, &audio, false);
        assert!(ended, "3 bytes at 1000 per second are there by now");
        assert_eq!(dev.pcm, vec![1, 2, 9, 9, 9, 3, 4], "inserted at byte 2");
        assert_eq!(dev.current_position, 5);
        assert_eq!(dev.mode, MciMode::Stopped);
        assert!(!audio.recording(), "the service's recording ended too");
        let id = audio.start_recording(SPEC).unwrap();
        dev.recording = Some(DeviceRecording { id, at: 5, insert: false, left: 4 });
        std::thread::sleep(Duration::from_millis(10));
        assert!(pull(&mut dev, &audio, false));
        assert_eq!(dev.pcm, vec![1, 2, 9, 9, 9, 9, 9, 9, 9], "written over, then on past the end");
    }

    #[test]
    fn a_stopped_recording_keeps_what_it_has() {
        let audio = with_source(vec![7; 1000]);
        let mut dev = device(Vec::new());
        let id = audio.start_recording(SPEC).unwrap();
        dev.recording = Some(DeviceRecording { id, at: 0, insert: true, left: 1000 });
        std::thread::sleep(Duration::from_millis(30));
        assert!(pull(&mut dev, &audio, true), "the last pull ends it");
        assert!((20..1000).contains(&dev.pcm.len()), "about 30 ms of samples: {}", dev.pcm.len());
        assert!(dev.pcm.iter().all(|&b| b == 7));
        assert!(dev.recording.is_none());
    }

    #[test]
    fn a_failed_recording_ends_its_devices() {
        let audio = AudioService::default();
        audio.set_device_records(true);
        audio.attach(Box::new(|| {}));
        let mut dev = device(Vec::new());
        let id = audio.start_recording(SPEC).expect("a device recording");
        dev.recording = Some(DeviceRecording { id, at: 0, insert: true, left: 100 });
        audio.push_recorded(id, &[3, 4]);
        assert!(!pull(&mut dev, &audio, false));
        audio.recording_failed(id);
        assert!(pull(&mut dev, &audio, false), "the backend failed it: it ends");
        assert_eq!((dev.pcm.as_slice(), dev.mode), (&[3u8, 4][..], MciMode::Stopped));
    }

    #[test]
    fn a_devices_samples_stay_bounded() {
        let audio = with_source(vec![5; 1000]);
        let mut dev = device(vec![0; MAX_RECORDING_BYTES - 2]);
        let id = audio.start_recording(SPEC).unwrap();
        dev.recording = Some(DeviceRecording { id, at: 0, insert: true, left: 100 });
        std::thread::sleep(Duration::from_millis(10));
        assert!(pull(&mut dev, &audio, false), "full: the recording ends");
        assert_eq!(dev.pcm.len(), MAX_RECORDING_BYTES);
        assert_eq!(dev.pcm[..2], [5, 5], "what fitted was inserted");
    }

    /// A save takes the old file's place only once it is whole, and leaves
    /// nothing beside it.
    #[test]
    fn a_save_replaces_the_file_when_it_is_written() {
        let loader = super::super::Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("A.WAV"), b"old").unwrap();
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(crate::loader::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        }
        assert_eq!(loader.save_file_via_vfs("C:\\A.WAV", b"new"), Ok(()));
        assert_eq!(std::fs::read(dir.path().join("A.WAV")).unwrap(), b"new");
        assert_eq!(loader.save_file_via_vfs("C:\\B.WAV", b"made"), Ok(()));
        let mut names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(names, ["A.WAV", "B.WAV"]);
        assert!(loader.save_file_via_vfs("C:\\NONE\\B.WAV", b"made").is_err());
    }

    #[test]
    fn a_saved_file_is_a_wav_of_the_samples() {
        let wav = wav_file(SPEC, &[1, 2, 3]);
        assert_eq!(super::super::wav::parse_wav(&wav), Ok((SPEC, vec![1, 2, 3])));
        assert_eq!(ms_bytes(500, PcmSpec { freq: 8000, channels: 2, format: SampleFormat::S16 }), 16000);
        assert_eq!(ms_bytes(1, PcmSpec { freq: 1000, channels: 2, format: SampleFormat::S16 }), 4);
    }
}
