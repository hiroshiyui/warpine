// SPDX-License-Identifier: GPL-3.0-or-later
//
// The capture backend (round eight C10): with `WARPINE_AUDIO_CAPTURE`
// naming a directory, a process plays its voices into WAV files there in
// place of a device, in real time, so `MCI_WAIT`, `DosBeep` and a level
// changed while a sound plays behave as on a device. Headless runs get
// sound this way, and tests compare the samples.
//
// Each voice becomes `<pid>-<voice>.wav` in the voice's own format: the
// samples as a device would get them, scaled by the channel levels of the
// moment and the gain. The header is brought up to date after each chunk,
// so a file is whole however the process ends.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use log::warn;

use super::audio::{channel_factors, scale, AudioCommand, AudioService, Levels, PcmSpec, SampleFormat};

/// The variable naming the capture directory.
pub const CAPTURE_ENV: &str = "WARPINE_AUDIO_CAPTURE";
/// How often the backend moves its voices on.
const TICK: Duration = Duration::from_millis(10);
/// The bytes of a canonical WAV header (RIFF, `fmt ` of 16, `data`).
pub const WAV_HEADER_BYTES: usize = 44;

/// Where captured voices go.
pub trait Sink {
    /// `voice` starts in `spec`.
    fn begin(&mut self, voice: u32, spec: PcmSpec);
    /// The next samples of `voice`, as played.
    fn samples(&mut self, voice: u32, data: &[u8]);
    /// `voice` ended (played out or stopped).
    fn end(&mut self, voice: u32);
}

/// A voice being captured.
struct Voice {
    spec: PcmSpec,
    data: Vec<u8>,
    fed: usize,
    levels: Levels,
    start: Instant,
}

/// Serve `service` until the process ends: play each voice into `sink` in
/// real time. The caller marks it captured first ([`AudioService::capture`]),
/// before any other backend may be made.
pub fn run(service: &AudioService, sink: &mut dyn Sink) -> ! {
    let me = std::thread::current();
    debug_assert!(service.is_captured(), "marked captured before the capture backend starts");
    service.attach(Box::new(move || me.unpark()));
    let mut voices: HashMap<u32, Voice> = HashMap::new();
    loop {
        step(service, sink, &mut voices, Instant::now());
        std::thread::park_timeout(TICK);
    }
}

/// Carry out `service`'s commands, then give `sink` what each voice has
/// played by `now`.
fn step(service: &AudioService, sink: &mut dyn Sink, voices: &mut HashMap<u32, Voice>, now: Instant) {
    for cmd in service.take_commands() {
        match cmd {
            AudioCommand::Play { voice, spec, data, levels } => {
                sink.begin(voice, spec);
                voices.insert(voice, Voice { spec, data, fed: 0, levels, start: now });
            }
            AudioCommand::Stop { voice } => {
                if voices.remove(&voice).is_some() { sink.end(voice); }
            }
            AudioCommand::SetLevels { voice, levels } => {
                if let Some(v) = voices.get_mut(&voice) { v.levels = levels; }
            }
            // The capture backend has no recording device: recordings come
            // from a source file, which needs no commands.
            AudioCommand::Record { .. } | AudioCommand::StopRecord { .. } => {}
        }
    }
    voices.retain(|&voice, v| {
        let frame = v.spec.bytes_per_frame().max(1) as usize;
        let elapsed = now.saturating_duration_since(v.start);
        let due = ((u128::from(v.spec.bytes_per_sec()) * elapsed.as_micros() / 1_000_000) as usize / frame * frame).min(v.data.len());
        if due > v.fed {
            let mut chunk = v.data[v.fed..due].to_vec();
            scale(&mut chunk, v.spec, &channel_factors(v.spec, v.levels, true));
            sink.samples(voice, &chunk);
            v.fed = due;
        }
        let left = v.data.len() - v.fed;
        if left > 0 && service.is_playing(voice) {
            service.update(voice, u32::try_from(left).unwrap_or(u32::MAX));
            true
        } else {
            service.finish(voice);
            sink.end(voice);
            false
        }
    });
}

/// The header of a WAV file of `spec` holding `data_bytes` of samples.
pub fn wav_header(spec: PcmSpec, data_bytes: u32) -> [u8; WAV_HEADER_BYTES] {
    // WAVE_FORMAT_PCM, or WAVE_FORMAT_IEEE_FLOAT for f32.
    let tag: u16 = if spec.format == SampleFormat::F32 { 3 } else { 1 };
    let mut h = [0u8; WAV_HEADER_BYTES];
    let mut put = |at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
    put(0, b"RIFF");
    put(4, &data_bytes.saturating_add(36).to_le_bytes());
    put(8, b"WAVEfmt ");
    put(16, &16u32.to_le_bytes());
    put(20, &tag.to_le_bytes());
    put(22, &u16::from(spec.channels).to_le_bytes());
    put(24, &spec.freq.to_le_bytes());
    put(28, &spec.bytes_per_sec().to_le_bytes());
    put(32, &(spec.bytes_per_frame() as u16).to_le_bytes());
    put(34, &((spec.format.bytes() * 8) as u16).to_le_bytes());
    put(36, b"data");
    put(40, &data_bytes.to_le_bytes());
    h
}

/// Captured voices as WAV files in a directory.
pub struct WavFiles {
    dir: PathBuf,
    pid: u32,
    open: HashMap<u32, (File, PcmSpec, u32)>,
}

impl WavFiles {
    pub fn new(dir: &Path) -> Self {
        WavFiles { dir: dir.to_path_buf(), pid: std::process::id(), open: HashMap::new() }
    }

    /// The file of `voice`.
    pub fn path_of(&self, voice: u32) -> PathBuf {
        self.dir.join(format!("{}-{voice}.wav", self.pid))
    }
}

impl Sink for WavFiles {
    fn begin(&mut self, voice: u32, spec: PcmSpec) {
        let path = self.path_of(voice);
        match File::create(&path).and_then(|mut f| f.write_all(&wav_header(spec, 0)).map(|_| f)) {
            Ok(f) => { self.open.insert(voice, (f, spec, 0)); }
            Err(e) => warn!("[audio] cannot capture into {}: {e}", path.display()),
        }
    }

    fn samples(&mut self, voice: u32, data: &[u8]) {
        let Some((f, spec, len)) = self.open.get_mut(&voice) else { return };
        let grown = u32::try_from(data.len()).ok().and_then(|n| len.checked_add(n));
        let Some(grown) = grown.filter(|&n| n <= u32::MAX - 36) else { return };
        let ok = f.write_all(data).is_ok() && f.seek(SeekFrom::Start(0)).is_ok()
            && f.write_all(&wav_header(*spec, grown)).is_ok() && f.seek(SeekFrom::End(0)).is_ok();
        if ok { *len = grown; } else { warn!("[audio] capture of voice {voice} failed"); self.open.remove(&voice); }
    }

    fn end(&mut self, voice: u32) {
        self.open.remove(&voice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::audio::FULL_LEVELS;

    const STEREO: PcmSpec = PcmSpec { freq: 1000, channels: 2, format: SampleFormat::S16 };

    #[derive(Default)]
    struct Recorder { got: HashMap<u32, Vec<u8>>, ended: Vec<u32> }
    impl Sink for Recorder {
        fn begin(&mut self, voice: u32, _: PcmSpec) { self.got.insert(voice, Vec::new()); }
        fn samples(&mut self, voice: u32, data: &[u8]) { self.got.entry(voice).or_default().extend_from_slice(data); }
        fn end(&mut self, voice: u32) { self.ended.push(voice); }
    }

    fn frames(n: usize, l: i16, r: i16) -> Vec<u8> {
        (0..n).flat_map(|_| [l.to_le_bytes(), r.to_le_bytes()].concat()).collect()
    }

    fn channel(data: &[u8], ch: usize) -> Vec<i16> {
        data.as_chunks::<4>().0.iter().map(|f| i16::from_le_bytes([f[ch * 2], f[ch * 2 + 1]])).collect()
    }

    /// Voices play in real time; a level change applies to what plays
    /// after it; the voice ends when played out.
    #[test]
    fn voices_play_in_time_at_the_levels_of_the_moment() {
        let s = AudioService::default();
        s.capture();
        s.attach(Box::new(|| {}));
        let mut sink = Recorder::default();
        let mut voices = HashMap::new();
        let t0 = Instant::now();
        // One second of 1000 frames.
        let v = s.play(STEREO, frames(1000, 8000, 8000), FULL_LEVELS).unwrap();
        step(&s, &mut sink, &mut voices, t0);
        step(&s, &mut sink, &mut voices, t0 + Duration::from_millis(400));
        assert_eq!(sink.got[&v].len(), 400 * 4, "0.4 s played");
        assert!(s.is_playing(v));
        s.set_levels(v, [50, 100]);
        step(&s, &mut sink, &mut voices, t0 + Duration::from_millis(1500));
        assert!(!s.is_playing(v) && sink.ended == vec![v], "played out");
        let got = &sink.got[&v];
        assert_eq!(got.len(), 1000 * 4);
        let (l, r) = (channel(got, 0), channel(got, 1));
        assert!(l[..400].iter().all(|&x| x == 8000) && l[400..].iter().all(|&x| x == 4000), "the left channel halves");
        assert!(r.iter().all(|&x| x == 8000), "the right stays");
        // The gain applies too: both at half.
        let v = s.play(STEREO, frames(10, 8000, -8000), [50, 50]).unwrap();
        step(&s, &mut sink, &mut voices, t0 + Duration::from_secs(2));
        step(&s, &mut sink, &mut voices, t0 + Duration::from_secs(3));
        assert_eq!(channel(&sink.got[&v], 0), vec![4000; 10]);
        assert_eq!(channel(&sink.got[&v], 1), vec![-4000; 10]);
        // A stopped voice ends at once.
        let v = s.play(STEREO, frames(1000, 1, 1), FULL_LEVELS).unwrap();
        step(&s, &mut sink, &mut voices, t0 + Duration::from_secs(4));
        s.stop(v);
        step(&s, &mut sink, &mut voices, t0 + Duration::from_secs(5));
        assert_eq!(sink.ended.last(), Some(&v));
        assert!(sink.got[&v].is_empty());
    }

    #[test]
    fn wav_files_hold_their_samples_and_header() {
        let dir = std::env::temp_dir().join(format!("warpine-capture-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut w = WavFiles::new(&dir);
        w.begin(7, STEREO);
        w.samples(7, &frames(3, 1, 2));
        w.samples(7, &frames(2, 3, 4));
        w.end(7);
        let bytes = std::fs::read(w.path_of(7)).unwrap();
        assert_eq!(&bytes[..WAV_HEADER_BYTES], &wav_header(STEREO, 20));
        assert_eq!(&bytes[WAV_HEADER_BYTES..], &[frames(3, 1, 2), frames(2, 3, 4)].concat()[..]);
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 1000, "the rate");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
