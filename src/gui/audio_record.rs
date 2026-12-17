// SPDX-License-Identifier: GPL-3.0-or-later
//
// Recording for `MCI_RECORD` (round nine C3): what a waveaudio device
// records comes from one of two sources, kept by the `AudioService`:
//
// - the host's recording device, through the SDL3 backend of the
//   main-thread loop (`SdlAudio`): a recording stream in the device's
//   format, its samples pushed to the service as they arrive;
// - a WAV file `WARPINE_AUDIO_SOURCE` names, read once before the process
//   confines itself, for headless runs and tests: it plays into the
//   recording in real time, converted to the device's format, and silence
//   follows its end.
//
// A recording is pulled by the MCI device (`take`), so what the program
// sees (`MCI_STATUS` length, `MCI_SAVE`) is what arrived by then. Warpine's
// own (unverified, `doc/unverified.md`): the conversion (nearest sample,
// channels mixed or repeated), the silence after the file, the limits.

use std::sync::Arc;
use std::time::Instant;

use super::audio::{PcmSpec, SampleFormat};

/// The variable naming a WAV file to record from in place of a device.
pub const SOURCE_ENV: &str = "WARPINE_AUDIO_SOURCE";
/// The largest source file read (Warpine's limit, an MCI element's).
pub const MAX_SOURCE_FILE: u64 = 256 << 20;
/// The most bytes one recording keeps (Warpine's limit: about six minutes
/// of CD-quality stereo).
pub const MAX_RECORDING_BYTES: usize = 64 << 20;
/// The most recordings at once in a process (Warpine's limit).
pub const MAX_RECORDINGS: usize = 8;

/// The source file's samples.
#[derive(Debug, PartialEq, Eq)]
pub struct SourceWav {
    pub spec: PcmSpec,
    pub data: Vec<u8>,
}

/// One recording.
pub struct Recording {
    pub spec: PcmSpec,
    /// From the source file: its samples, converted to `spec` as they are
    /// given out, as time passes from `start`.
    pub(super) from_source: Option<Arc<SourceWav>>,
    pub(super) start: Instant,
    /// Bytes given out so far.
    pub(super) given: usize,
    /// From the device: samples pushed and not taken yet.
    pub(super) pushed: Vec<u8>,
}

impl Recording {
    /// A recording from the source file `source`, from `now`.
    pub fn from_source(source: &Arc<SourceWav>, spec: PcmSpec, now: Instant) -> Recording {
        Recording { spec, from_source: Some(Arc::clone(source)), start: now, given: 0, pushed: Vec::new() }
    }

    /// A recording the device's samples are pushed into.
    pub fn from_device(spec: PcmSpec, now: Instant) -> Recording {
        Recording { spec, from_source: None, start: now, given: 0, pushed: Vec::new() }
    }

    /// The samples recorded since the last call, by `now`.
    pub fn take(&mut self, now: Instant) -> Vec<u8> {
        match &self.from_source {
            Some(src) => {
                let frame = self.spec.bytes_per_frame().max(1) as usize;
                let due = (u128::from(self.spec.bytes_per_sec()) * now.saturating_duration_since(self.start).as_millis() / 1000) as usize;
                let due = (due / frame * frame).min(MAX_RECORDING_BYTES / frame * frame);
                if due <= self.given { return Vec::new(); }
                let mut out = convert_range(&src.data, src.spec, self.spec, self.given / frame, due / frame);
                out.resize(due - self.given, silence(self.spec.format));
                self.given = due;
                out
            }
            None => {
                self.given = self.given.saturating_add(self.pushed.len());
                std::mem::take(&mut self.pushed)
            }
        }
    }

    /// The device's next samples; past [`MAX_RECORDING_BYTES`] they are
    /// dropped.
    pub fn push(&mut self, data: &[u8]) {
        let room = MAX_RECORDING_BYTES.saturating_sub(self.given.saturating_add(self.pushed.len()));
        self.pushed.extend_from_slice(&data[..data.len().min(room)]);
    }
}

/// The byte of silence in `format`.
pub fn silence(format: SampleFormat) -> u8 {
    if format == SampleFormat::U8 { 0x80 } else { 0 }
}

/// Sample `ch` of frame `frame` of `data` in `spec`, from -1 to 1.
fn sample(data: &[u8], spec: PcmSpec, frame: usize, ch: usize) -> f32 {
    let size = spec.format.bytes() as usize;
    let at = (frame * spec.channels.max(1) as usize + ch) * size;
    let Some(b) = data.get(at..at + size) else { return 0.0 };
    match spec.format {
        SampleFormat::U8 => (f32::from(b[0]) - 128.0) / 128.0,
        SampleFormat::S16 => f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0,
        SampleFormat::S32 => i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0,
        SampleFormat::F32 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]).clamp(-1.0, 1.0),
    }
}

/// `v` (-1 to 1) as a sample of `format`, appended to `out`.
fn put(out: &mut Vec<u8>, format: SampleFormat, v: f32) {
    let v = v.clamp(-1.0, 1.0);
    match format {
        SampleFormat::U8 => out.push((v * 127.0 + 128.0).round() as u8),
        SampleFormat::S16 => out.extend(((v * 32767.0).round() as i16).to_le_bytes()),
        SampleFormat::S32 => out.extend(((f64::from(v) * 2_147_483_647.0).round() as i32).to_le_bytes()),
        SampleFormat::F32 => out.extend(v.to_le_bytes()),
    }
}

/// `data` in `from` converted to `to`: the nearest source frame for each
/// destination frame, a mono source repeated on every channel, more
/// channels than the destination's mixed. The same bytes when the formats
/// are the same.
pub fn convert(data: &[u8], from: PcmSpec, to: PcmSpec) -> Vec<u8> {
    convert_range(data, from, to, 0, usize::MAX)
}

/// Frames `first` to `end` (not included) of `data` converted to `to`, as
/// [`convert`] does; fewer where the converted data ends sooner.
pub fn convert_range(data: &[u8], from: PcmSpec, to: PcmSpec, first: usize, end: usize) -> Vec<u8> {
    let end = end.min(MAX_RECORDING_BYTES / to.bytes_per_frame().max(1) as usize);
    if from == to {
        let frame = from.bytes_per_frame().max(1) as usize;
        let (a, b) = (first.saturating_mul(frame).min(data.len()), end.saturating_mul(frame).min(data.len()));
        return data[a..b.max(a)].to_vec();
    }
    let frames = data.len() / from.bytes_per_frame().max(1) as usize;
    if from.freq == 0 || to.freq == 0 || frames == 0 { return Vec::new(); }
    let out_frames = ((frames as u128 * u128::from(to.freq)) / u128::from(from.freq)) as usize;
    let end = end.min(out_frames);
    let (fc, tc) = (from.channels.max(1) as usize, to.channels.max(1) as usize);
    let mut out = Vec::with_capacity(end.saturating_sub(first) * to.bytes_per_frame() as usize);
    for f in first..end {
        let src = ((f as u128 * u128::from(from.freq)) / u128::from(to.freq)) as usize;
        for c in 0..tc {
            let v = if fc == tc { sample(data, from, src, c) }
                    else if fc == 1 { sample(data, from, src, 0) }
                    else if tc == 1 { (0..fc).map(|k| sample(data, from, src, k)).sum::<f32>() / fc as f32 }
                    else { sample(data, from, src, c.min(fc - 1)) };
            put(&mut out, to.format, v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const MONO8: PcmSpec = PcmSpec { freq: 8000, channels: 1, format: SampleFormat::U8 };
    const STEREO16: PcmSpec = PcmSpec { freq: 16000, channels: 2, format: SampleFormat::S16 };

    #[test]
    fn a_recording_from_the_source_follows_the_clock_then_goes_silent() {
        let source = SourceWav { spec: MONO8, data: (0..8000u32).map(|i| (i % 251) as u8).collect() };
        let start = Instant::now();
        let source = Arc::new(source);
        let mut r = Recording::from_source(&source, MONO8, start);
        assert!(r.take(start).is_empty(), "nothing yet");
        let half = r.take(start + Duration::from_millis(500));
        assert_eq!(half, source.data[..4000], "half a second of the file, as it is");
        let rest = r.take(start + Duration::from_millis(1500));
        assert_eq!(rest.len(), 8000);
        assert_eq!(rest[..4000], source.data[4000..]);
        assert!(rest[4000..].iter().all(|&b| b == 0x80), "silence after the file");
    }

    #[test]
    fn the_source_is_converted_to_the_devices_format() {
        let data: Vec<u8> = vec![0x80, 0xFF, 0x00, 0x80];
        let out = convert(&data, MONO8, STEREO16);
        assert_eq!(out.len(), 8 * 4, "twice the frames, two channels of two bytes");
        let s = |i: usize| i16::from_le_bytes([out[2 * i], out[2 * i + 1]]);
        assert_eq!((s(0), s(1), s(2), s(3)), (0, 0, 0, 0), "silence, both channels, the frame repeated");
        assert!(s(4) > 32000 && s(5) > 32000, "the loudest sample, mono on both channels");
        assert!(s(8) < -32000);
        let back = convert(&out, STEREO16, MONO8);
        assert_eq!(back.len(), 4, "and back: the channels mixed, every other frame");
        assert!(back.iter().zip(&data).all(|(a, b)| a.abs_diff(*b) <= 1), "within a step: {back:?}");
        assert_eq!(convert(&data, MONO8, MONO8), data, "the same format: the same bytes");
        assert_eq!(convert_range(&data, MONO8, STEREO16, 2, 4), out[8..16], "a range is the same part");
        assert_eq!(convert_range(&data, MONO8, MONO8, 3, 9), data[3..], "a range past the end is cut");
    }

    #[test]
    fn a_devices_recording_is_bounded() {
        let mut r = Recording::from_device(MONO8, Instant::now());
        r.push(&[1, 2, 3]);
        assert_eq!(r.take(Instant::now()), vec![1, 2, 3]);
        assert!(r.take(Instant::now()).is_empty());
        r.given = MAX_RECORDING_BYTES - 1;
        r.push(&[4, 5]);
        assert_eq!(r.take(Instant::now()), vec![4], "past the limit, dropped");
    }
}
