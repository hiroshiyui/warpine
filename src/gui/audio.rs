// SPDX-License-Identifier: GPL-3.0-or-later
//
// Audio output for MMPM/2 and DosBeep.
//
// SDL3 audio belongs to the main thread: in the safe sdl3-rs API the `Sdl`
// context is created there and `AudioSubsystem` / `AudioStream` are neither
// `Send` nor `Sync`. The guest's API threads therefore do not touch SDL.
// They hand PCM data to the `AudioService` in `SharedState` and get back a
// voice number; the main-thread loop (`run_pm_loop`) owns an
// `SdlAudio` that drains the commands into SDL audio streams and reports how
// much of each voice is still queued. Callers that must block (`MCI_WAIT`,
// DosBeep) or post a completion message (`MCI_NOTIFY`) wait on the service.
//
// Without a main-thread loop (`WARPINE_HEADLESS=1`, where the vCPU runs on
// the main thread) no backend is attached and `play` returns `None`, unless
// `WARPINE_AUDIO_CAPTURE` names a directory: then `audio_capture.rs` plays
// every voice in real time into a WAV file there, in place of a device
// (round eight C10, for headless runs and tests).
//
// A voice carries its channels' levels (MCI_SET_AUDIO_LEFT / _RIGHT): the
// louder is its gain, the other scaled down to it. The backends feed a
// voice's data in chunks of [`FEED_AHEAD`], each scaled at the levels of
// the moment, so a level changed while it plays is heard within that.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use log::warn;

use crate::loader::mutex_ext::MutexExt;

/// PCM sample formats (little-endian).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat { U8, S16, S32, F32 }

impl SampleFormat {
    pub fn bytes(self) -> u32 {
        match self { SampleFormat::U8 => 1, SampleFormat::S16 => 2, SampleFormat::S32 | SampleFormat::F32 => 4 }
    }
}

/// The format of a block of PCM data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PcmSpec {
    pub freq: u32,
    pub channels: u8,
    pub format: SampleFormat,
}

impl PcmSpec {
    pub fn bytes_per_frame(&self) -> u32 {
        self.format.bytes() * self.channels.max(1) as u32
    }

    pub fn bytes_per_sec(&self) -> u32 {
        self.freq.saturating_mul(self.bytes_per_frame())
    }
}

/// The levels (0–100) of a voice's left and right channels.
pub type Levels = [u8; 2];
/// Both channels at full level: as recorded.
pub const FULL_LEVELS: Levels = [100, 100];

/// How much of a voice a backend queues ahead of what plays: a level
/// change is heard within it (Warpine's choice).
pub const FEED_AHEAD: Duration = Duration::from_millis(200);

/// A request from an API thread to the main-thread audio backend.
#[derive(Debug, PartialEq)]
pub enum AudioCommand {
    Play { voice: u32, spec: PcmSpec, data: Vec<u8>, levels: Levels },
    Stop { voice: u32 },
    SetLevels { voice: u32, levels: Levels },
    /// Start recording `recording` from the host's device in `spec`
    /// (round nine C3, `audio_record.rs`).
    Record { recording: u32, spec: PcmSpec },
    /// Stop recording `recording`.
    StopRecord { recording: u32 },
}

/// The gain for channel levels: the louder channel's.
pub fn gain(levels: Levels) -> f32 {
    f32::from(levels[0].max(levels[1])) / 100.0
}

/// Each channel's factor for `levels`: the first two relative to the
/// louder one (the gain plays that one at its level), the others 1; mono
/// data, or the same level on both channels, all 1. Times the gain when
/// `with_gain` (a backend without a stream gain of its own).
pub fn channel_factors(spec: PcmSpec, levels: Levels, with_gain: bool) -> Vec<f32> {
    let loud = levels[0].max(levels[1]);
    let g = if with_gain { gain(levels) } else { 1.0 };
    (0..usize::from(spec.channels.max(1))).map(|ch| {
        let balance = if spec.channels >= 2 && ch < 2 && loud > 0 { f32::from(levels[ch]) / f32::from(loud) } else { 1.0 };
        balance * g
    }).collect()
}

/// Scale each frame's channels of `pcm` by `factors` (one a channel).
pub fn scale(pcm: &mut [u8], spec: PcmSpec, factors: &[f32]) {
    if factors.iter().all(|&k| k == 1.0) { return; }
    let size = spec.format.bytes() as usize;
    let frame = size * usize::from(spec.channels.max(1));
    for f in pcm.chunks_exact_mut(frame) {
        for (ch, &k) in factors.iter().enumerate() {
            let b = &mut f[ch * size..(ch + 1) * size];
            match spec.format {
                // Unsigned, silence at 128.
                SampleFormat::U8 => b[0] = (128.0 + (f32::from(b[0]) - 128.0) * k).round().clamp(0.0, 255.0) as u8,
                SampleFormat::S16 => {
                    let v = f32::from(i16::from_le_bytes([b[0], b[1]])) * k;
                    b.copy_from_slice(&(v.round() as i16).to_le_bytes());
                }
                SampleFormat::S32 => {
                    let v = f64::from(i32::from_le_bytes([b[0], b[1], b[2], b[3]])) * f64::from(k);
                    b.copy_from_slice(&(v.round() as i32).to_le_bytes());
                }
                SampleFormat::F32 => {
                    let v = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) * k;
                    b.copy_from_slice(&v.to_le_bytes());
                }
            }
        }
    }
}

/// `pcm` with its first two channels scaled to `levels` relative to the
/// louder one: the left and right channels of MCI_SET_AUDIO_LEFT / _RIGHT.
pub fn balanced(mut pcm: Vec<u8>, spec: PcmSpec, levels: Levels) -> Vec<u8> {
    scale(&mut pcm, spec, &channel_factors(spec, levels, false));
    pcm
}

/// The next chunk of a voice's `data` from `fed` on: at most `ahead`'s
/// worth, whole frames.
pub fn next_chunk(data: &[u8], fed: usize, spec: PcmSpec, ahead: Duration) -> &[u8] {
    let frame = spec.bytes_per_frame().max(1) as usize;
    let want = ((spec.bytes_per_sec() as u128 * ahead.as_millis() / 1000) as usize / frame).max(1) * frame;
    let rest = data.get(fed..).unwrap_or(&[]);
    &rest[..want.min(rest.len())]
}

/// How a wait for a voice ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitEnd { Finished, Cancelled, TimedOut }

/// Most voices playing at once. Each opens an SDL playback device, and a
/// guest can start voices in a loop (`WinAlarm`, `DosBeep` from many
/// threads, `mciPlay`); a voice beyond this is refused (`play` returns
/// `None`, as without audio). Warpine's choice.
pub const MAX_VOICES: usize = 32;

/// Most commands waiting for the backend; `play` is refused beyond it, so
/// a backend that does not pump (a stalled main loop) cannot let the
/// queue, and the PCM data it holds, grow without bound. Room for each
/// voice's start, a volume change and its stop. Warpine's choice.
pub const MAX_QUEUED_COMMANDS: usize = 4 * MAX_VOICES;

/// How often a waiter re-checks its cancel flag.
const CANCEL_POLL: Duration = Duration::from_millis(50);

pub type WakeFn = Box<dyn Fn() + Send + Sync>;

/// The thread-safe side of audio output; see the module comment.
#[derive(Default)]
pub struct AudioService {
    commands: Mutex<VecDeque<AudioCommand>>,
    /// Voice → bytes still queued. A voice that is not here has finished
    /// (or was stopped).
    voices: Mutex<HashMap<u32, u32>>,
    finished: Condvar,
    next_voice: AtomicU32,
    attached: AtomicBool,
    /// No sound for this process, whatever backend attaches: a package
    /// without the `sound` grant, or a process it started (ADR-0165
    /// addendum).
    refused: AtomicBool,
    /// Voices go to the capture backend (`audio_capture.rs`), not a device.
    captured: AtomicBool,
    wake: Mutex<Option<WakeFn>>,
    /// The file recordings come from in place of a device
    /// (`WARPINE_AUDIO_SOURCE`, round nine C3).
    source: Mutex<Option<std::sync::Arc<super::audio_record::SourceWav>>>,
    /// The backend has a recording device.
    device_records: AtomicBool,
    /// The recordings going on (`audio_record.rs`).
    recordings: Mutex<HashMap<u32, super::audio_record::Recording>>,
    next_recording: AtomicU32,
}

impl AudioService {
    /// A backend is now serving commands; `wake` interrupts its loop's wait.
    pub fn attach(&self, wake: WakeFn) {
        *self.wake.lock_or_recover() = Some(wake);
        self.attached.store(true, Ordering::Release);
    }

    /// The backend is gone: every voice ends.
    pub fn detach(&self) {
        self.attached.store(false, Ordering::Release);
        *self.wake.lock_or_recover() = None;
        self.voices.lock_or_recover().clear();
        self.commands.lock_or_recover().clear();
        self.finished.notify_all();
    }

    /// Whether this process's sound is refused ([`AudioService::refuse`]).
    pub fn is_refused(&self) -> bool {
        self.refused.load(Ordering::Acquire)
    }

    /// Whether the capture backend serves this process.
    pub fn is_captured(&self) -> bool {
        self.captured.load(Ordering::Acquire)
    }

    /// The capture backend takes the voices: no device backend attaches.
    pub fn capture(&self) {
        self.captured.store(true, Ordering::Release);
    }

    /// Whether a backend is attached, and sound is not refused.
    pub fn available(&self) -> bool {
        self.attached.load(Ordering::Acquire) && !self.refused.load(Ordering::Acquire)
    }

    /// From now on this process plays nothing, as without a backend
    /// (ADR-0165 addendum); the voices playing end.
    pub fn refuse(&self) {
        self.refused.store(true, Ordering::Release);
        self.voices.lock_or_recover().clear();
        self.finished.notify_all();
    }

    // ── Recording (round nine C3) ────────────────────────────────────────────

    /// Recordings come from `source` in place of a device.
    pub fn set_source(&self, source: super::audio_record::SourceWav) {
        *self.source.lock_or_recover() = Some(std::sync::Arc::new(source));
    }

    /// The backend has (or no longer has) a recording device.
    pub fn set_device_records(&self, records: bool) {
        self.device_records.store(records, Ordering::Release);
    }

    /// Whether this process can record: sound is not refused, and a source
    /// file or a backend's recording device is there.
    pub fn can_record(&self) -> bool {
        !self.is_refused() && (self.source.lock_or_recover().is_some()
            || (self.device_records.load(Ordering::Acquire) && self.available()))
    }

    /// Start a recording in `spec`: its number, or `None` when this
    /// process cannot record or [`super::audio_record::MAX_RECORDINGS`] go
    /// on already.
    pub fn start_recording(&self, spec: PcmSpec) -> Option<u32> {
        use super::audio_record::{Recording, MAX_RECORDINGS};
        if !self.can_record() || spec.bytes_per_frame() == 0 { return None; }
        let source = self.source.lock_or_recover().clone();
        let mut recordings = self.recordings.lock_or_recover();
        if recordings.len() >= MAX_RECORDINGS { return None; }
        let id = self.next_recording.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let now = Instant::now();
        match source {
            Some(src) => { recordings.insert(id, Recording::from_source(&src, spec, now)); }
            None => {
                let mut commands = self.commands.lock_or_recover();
                if commands.len() >= MAX_QUEUED_COMMANDS { return None; }
                recordings.insert(id, Recording::from_device(spec, now));
                commands.push_back(AudioCommand::Record { recording: id, spec });
                drop((commands, recordings));
                self.wake();
            }
        }
        Some(id)
    }

    /// What `recording` recorded since the last call; `None` once it is
    /// not going on (stopped, or failed in the backend).
    pub fn take_recorded(&self, recording: u32) -> Option<Vec<u8>> {
        self.recordings.lock_or_recover().get_mut(&recording).map(|r| r.take(Instant::now()))
    }

    /// End `recording`: the rest it recorded.
    pub fn stop_recording(&self, recording: u32) -> Vec<u8> {
        let Some(mut r) = self.recordings.lock_or_recover().remove(&recording) else { return Vec::new() };
        let rest = r.take(Instant::now());
        if r.from_source.is_none() {
            self.commands.lock_or_recover().push_back(AudioCommand::StopRecord { recording });
            self.wake();
        }
        rest
    }

    /// The backend's next samples of `recording`.
    pub fn push_recorded(&self, recording: u32, data: &[u8]) {
        if let Some(r) = self.recordings.lock_or_recover().get_mut(&recording) { r.push(data); }
    }

    /// The backend could not record `recording`: it ends, its device
    /// keeping what it has ([`AudioService::take_recorded`] gives `None`).
    pub fn recording_failed(&self, recording: u32) {
        log::warn!("[audio] recording {recording} failed");
        self.recordings.lock_or_recover().remove(&recording);
    }

    /// Whether a recording goes on (the backend should keep pumping).
    pub fn recording(&self) -> bool {
        !self.recordings.lock_or_recover().is_empty()
    }

    /// Interrupt the backend's loop: commands are waiting.
    fn wake(&self) {
        if let Some(wake) = &*self.wake.lock_or_recover() {
            wake();
        }
    }

    /// Queue `data` for playback; the voice that plays it, or `None` when
    /// there is no backend or no data, or when [`MAX_VOICES`] play or
    /// [`MAX_QUEUED_COMMANDS`] wait already.
    pub fn play(&self, spec: PcmSpec, data: Vec<u8>, levels: Levels) -> Option<u32> {
        if !self.available() || data.is_empty() { return None; }
        // Lock order: voices, then commands (as in `stop`).
        let mut voices = self.voices.lock_or_recover();
        let mut commands = self.commands.lock_or_recover();
        if voices.len() >= MAX_VOICES || commands.len() >= MAX_QUEUED_COMMANDS {
            warn!("[audio] {} voices playing, {} commands queued: a new voice is refused",
                  voices.len(), commands.len());
            return None;
        }
        let voice = self.next_voice.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        voices.insert(voice, data.len() as u32);
        commands.push_back(AudioCommand::Play { voice, spec, data, levels });
        drop((commands, voices));
        self.wake();
        Some(voice)
    }

    /// Stop `voice` at once. A voice the backend has not started yet is
    /// taken out of the queue instead, and one that is no longer playing
    /// needs no command (the backend drops the streams of voices that have
    /// ended): stopping voices in a loop does not grow the queue.
    pub fn stop(&self, voice: u32) {
        let mut voices = self.voices.lock_or_recover();
        let was_playing = voices.remove(&voice).is_some();
        let mut commands = self.commands.lock_or_recover();
        let before = commands.len();
        commands.retain(|c| !matches!(c, AudioCommand::Play { voice: v, .. } | AudioCommand::SetLevels { voice: v, .. }
                                      if *v == voice));
        let started = commands.len() == before;
        let send = was_playing && started;
        if send {
            commands.push_back(AudioCommand::Stop { voice });
        }
        drop((commands, voices));
        self.finished.notify_all();
        if send { self.wake(); }
    }

    /// Change the channel levels of a playing voice: its gain at once, the
    /// balance from the next chunk the backend feeds. A change still queued
    /// for the voice is updated instead of another queued.
    pub fn set_levels(&self, voice: u32, levels: Levels) {
        if !self.is_playing(voice) { return; }
        let mut commands = self.commands.lock_or_recover();
        let pending = commands.iter_mut().find_map(|c| match c {
            AudioCommand::SetLevels { voice: v, levels: l } if *v == voice => Some(l),
            _ => None,
        });
        match pending {
            Some(l) => *l = levels,
            None => {
                commands.push_back(AudioCommand::SetLevels { voice, levels });
                drop(commands);
                self.wake();
            }
        }
    }

    pub fn is_playing(&self, voice: u32) -> bool {
        self.voices.lock_or_recover().contains_key(&voice)
    }

    /// The bytes of `voice` not played yet; `None` when it has ended.
    pub fn queued(&self, voice: u32) -> Option<u32> {
        self.voices.lock_or_recover().get(&voice).copied()
    }

    /// Wait until `voice` finishes, `cancel` is set or `timeout` passes.
    pub fn wait(&self, voice: u32, cancel: Option<&AtomicBool>, timeout: Duration) -> WaitEnd {
        let deadline = Instant::now() + timeout;
        let mut voices = self.voices.lock_or_recover();
        loop {
            // Who cancels also stops the voice: a voice gone so has not finished.
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) { return WaitEnd::Cancelled; }
            if !voices.contains_key(&voice) { return WaitEnd::Finished; }
            let now = Instant::now();
            if now >= deadline { return WaitEnd::TimedOut; }
            let step = (deadline - now).min(CANCEL_POLL);
            voices = self.finished.wait_timeout(voices, step)
                .unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    // ── Backend side ─────────────────────────────────────────────────────────

    /// Take the queued commands.
    pub fn take_commands(&self) -> Vec<AudioCommand> {
        self.commands.lock_or_recover().drain(..).collect()
    }

    /// Record how many bytes of `voice` are still queued.
    pub fn update(&self, voice: u32, queued: u32) {
        if let Some(q) = self.voices.lock_or_recover().get_mut(&voice) {
            *q = queued;
        }
    }

    /// `voice` has finished playing (or could not be played).
    pub fn finish(&self, voice: u32) {
        self.voices.lock_or_recover().remove(&voice);
        self.finished.notify_all();
    }

    /// Whether any voice is playing or a recording goes on (the backend
    /// should keep pumping).
    pub fn active(&self) -> bool {
        !self.voices.lock_or_recover().is_empty() || self.recording()
    }
}

/// How long the main loop may wait between pumps while audio plays, so
/// completion is noticed promptly.
pub const AUDIO_PUMP_INTERVAL: Duration = Duration::from_millis(10);

/// The SDL3 audio backend, owned by the main-thread loop.
pub struct SdlAudio {
    audio: Option<sdl3::AudioSubsystem>,
    streams: HashMap<u32, SdlVoice>,
    /// The recording streams (round nine C3).
    recorders: HashMap<u32, sdl3::audio::AudioStreamOwner>,
}

/// A voice an SDL stream plays: its data, how much was fed, at what levels.
struct SdlVoice {
    stream: sdl3::audio::AudioStreamOwner,
    spec: PcmSpec,
    data: Vec<u8>,
    fed: usize,
    levels: Levels,
}

impl SdlVoice {
    /// Queue up to [`FEED_AHEAD`] more, balanced at the levels of now;
    /// flush once everything is in. The bytes still to play.
    fn feed(&mut self) -> Result<u32, sdl3::Error> {
        let ahead = (u128::from(self.spec.bytes_per_sec()) * FEED_AHEAD.as_millis() / 1000) as usize;
        let mut queued = self.stream.queued_bytes()?.max(0) as usize;
        while queued < ahead && self.fed < self.data.len() {
            let chunk = next_chunk(&self.data, self.fed, self.spec, FEED_AHEAD);
            let n = chunk.len();
            let mut chunk = chunk.to_vec();
            scale(&mut chunk, self.spec, &channel_factors(self.spec, self.levels, false));
            self.stream.put_data(&chunk)?;
            self.fed += n;
            queued += n;
            if self.fed >= self.data.len() { self.stream.flush()?; }
        }
        Ok(u32::try_from(queued + (self.data.len() - self.fed)).unwrap_or(u32::MAX))
    }
}

impl SdlAudio {
    /// Open the audio subsystem. Without audio (no device, unusable
    /// `SDL_AUDIO_DRIVER`) playback requests later fail gracefully. A
    /// process whose sound `service` refuses (a package without the `sound`
    /// grant) opens none, so no audio driver reaches for the host's sound
    /// server or devices (ADR-0169 step 4: its namespace holds neither);
    /// nor does one whose voices the capture backend takes.
    pub fn new(sdl: &sdl3::Sdl, service: &AudioService) -> Self {
        if service.is_refused() || service.is_captured() {
            log::info!("[audio] sound is not granted or is captured: no SDL audio");
            return SdlAudio { audio: None, streams: HashMap::new(), recorders: HashMap::new() };
        }
        let audio = sdl.audio()
            .map_err(|e| warn!("[audio] SDL audio unavailable ({e}); MMPM/2 and DosBeep are silent"))
            .ok();
        if let Some(a) = &audio { log::info!("[audio] SDL audio driver {}", a.current_audio_driver()); }
        SdlAudio { audio, streams: HashMap::new(), recorders: HashMap::new() }
    }

    /// Start serving `service`: from now on `play` succeeds, and `wake`
    /// interrupts the owning loop's wait when a command arrives. Attaching
    /// again (the output handed to another loop when a VIO session switches
    /// displays) replaces the wake-up.
    pub fn attach(&mut self, service: &AudioService, wake: WakeFn) {
        if let Some(audio) = &self.audio {
            // A package's processes record nothing: its `sound` grant is
            // for playback, and the host's microphone is not in it (code
            // review of round nine group C).
            let may_record = !crate::loader::inherit::guest_read_only();
            service.set_device_records(may_record && audio.audio_recording_device_ids().is_ok_and(|ids| !ids.is_empty()));
            service.attach(wake);
        }
    }

    /// Carry out queued commands, feed each voice and report its progress.
    pub fn pump(&mut self, service: &AudioService) {
        let Some(audio) = &self.audio else { return };
        for cmd in service.take_commands() {
            match cmd {
                AudioCommand::Play { voice, spec, data, levels } => {
                    match open_stream(audio, spec, gain(levels)) {
                        Ok(stream) => { self.streams.insert(voice, SdlVoice { stream, spec, data, fed: 0, levels }); }
                        Err(e) => {
                            warn!("[audio] cannot play voice {voice}: {e}");
                            service.finish(voice);
                        }
                    }
                }
                AudioCommand::Stop { voice } => { self.streams.remove(&voice); }
                AudioCommand::SetLevels { voice, levels } => {
                    if let Some(v) = self.streams.get_mut(&voice) {
                        v.levels = levels;
                        let _ = v.stream.set_gain(gain(levels));
                    }
                }
                AudioCommand::Record { recording, spec } => match open_recording(audio, spec) {
                    Ok(stream) => { self.recorders.insert(recording, stream); }
                    Err(e) => {
                        warn!("[audio] cannot record ({e})");
                        service.recording_failed(recording);
                    }
                },
                AudioCommand::StopRecord { recording } => { self.recorders.remove(&recording); }
            }
        }
        // What the recording streams have, to their recordings.
        let mut buf = vec![0u8; RECORD_READ];
        for (&recording, stream) in &mut self.recorders {
            while stream.available_bytes().is_ok_and(|n| n > 0) {
                match std::io::Read::read(&mut **stream, &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => service.push_recorded(recording, &buf[..n]),
                }
            }
        }
        self.streams.retain(|&voice, v| {
            match v.feed() {
                Ok(left) if left > 0 && service.is_playing(voice) => {
                    service.update(voice, left);
                    true
                }
                Ok(_) => { service.finish(voice); false }
                Err(e) => {
                    warn!("[audio] voice {voice} stopped: {e}");
                    service.finish(voice);
                    false
                }
            }
        });
    }

    /// Whether streams are playing (pump at least every
    /// [`AUDIO_PUMP_INTERVAL`]).
    pub fn busy(&self) -> bool {
        !self.streams.is_empty() || !self.recorders.is_empty()
    }
}

/// The most bytes read from a recording stream at once.
const RECORD_READ: usize = 64 * 1024;

/// A recording stream from the default recording device in `spec`,
/// started (the stream converts from the device's format).
fn open_recording(audio: &sdl3::AudioSubsystem, spec: PcmSpec) -> Result<sdl3::audio::AudioStreamOwner, sdl3::Error> {
    let spec = sdl_spec(spec);
    let stream = audio.open_recording_device(&spec)?.open_device_stream(Some(&spec))?;
    stream.resume()?;
    Ok(stream)
}

/// SDL's audio spec of `spec`.
fn sdl_spec(spec: PcmSpec) -> sdl3::audio::AudioSpec {
    use sdl3::audio::{AudioFormat, AudioSpec};
    let format = match spec.format {
        SampleFormat::U8 => AudioFormat::U8,
        SampleFormat::S16 => AudioFormat::S16LE,
        SampleFormat::S32 => AudioFormat::S32LE,
        SampleFormat::F32 => AudioFormat::F32LE,
    };
    AudioSpec { freq: Some(spec.freq as i32), channels: Some(spec.channels as i32), format: Some(format) }
}

/// A stream for `spec`'s data at `gain`, started; [`SdlVoice::feed`]
/// queues the data.
fn open_stream(audio: &sdl3::AudioSubsystem, spec: PcmSpec, gain: f32)
               -> Result<sdl3::audio::AudioStreamOwner, sdl3::Error> {
    use sdl3::audio::{AudioFormat, AudioSpec};
    let format = match spec.format {
        SampleFormat::U8 => AudioFormat::U8,
        SampleFormat::S16 => AudioFormat::S16LE,
        SampleFormat::S32 => AudioFormat::S32LE,
        SampleFormat::F32 => AudioFormat::F32LE,
    };
    let spec = AudioSpec {
        freq: Some(spec.freq as i32), channels: Some(spec.channels as i32), format: Some(format),
    };
    // The stream converts from the data's format to the device's.
    let stream = audio.open_playback_device(&spec)?.open_device_stream(Some(&spec))?;
    stream.set_gain(gain)?;
    stream.resume()?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const SPEC: PcmSpec = PcmSpec { freq: 8000, channels: 1, format: SampleFormat::S16 };

    /// Chunks are whole frames of at most the feed's length; levels scale
    /// the channels relative to the louder, times the gain on request.
    #[test]
    fn chunks_and_channel_factors() {
        let st = PcmSpec { freq: 1000, channels: 2, format: SampleFormat::S16 };
        let data = vec![0u8; 4 * 1000];
        assert_eq!(next_chunk(&data, 0, st, Duration::from_millis(200)).len(), 800);
        assert_eq!(next_chunk(&data, 3600, st, Duration::from_millis(200)).len(), 400, "the rest");
        assert!(next_chunk(&data, 4000, st, FEED_AHEAD).is_empty());
        assert_eq!(channel_factors(st, [50, 100], false), vec![0.5, 1.0]);
        assert_eq!(channel_factors(st, [50, 100], true), vec![0.5, 1.0]);
        assert_eq!(channel_factors(st, [40, 40], true), vec![0.4, 0.4]);
        assert_eq!(channel_factors(SPEC, [0, 100], false), vec![1.0], "mono: as it is");
        assert_eq!(channel_factors(st, [0, 0], false), vec![1.0, 1.0], "silent: the gain is 0");
    }

    #[test]
    fn spec_sizes() {
        assert_eq!(SPEC.bytes_per_frame(), 2);
        assert_eq!(SPEC.bytes_per_sec(), 16000);
        let st = PcmSpec { freq: 44100, channels: 2, format: SampleFormat::F32 };
        assert_eq!(st.bytes_per_frame(), 8);
    }

    #[test]
    fn without_a_backend_nothing_plays() {
        let s = AudioService::default();
        assert!(!s.available());
        assert_eq!(s.play(SPEC, vec![0; 4], FULL_LEVELS), None);
        assert!(s.take_commands().is_empty());
    }

    #[test]
    fn commands_flow_to_the_backend_and_wake_it() {
        let s = AudioService::default();
        let woken = Arc::new(AtomicU32::new(0));
        let w = woken.clone();
        s.attach(Box::new(move || { w.fetch_add(1, Ordering::Relaxed); }));
        let v = s.play(SPEC, vec![1, 2], [50, 50]).unwrap();
        s.set_levels(v, [25, 25]);
        assert_eq!(woken.load(Ordering::Relaxed), 2);
        assert_eq!(s.take_commands(), vec![
            AudioCommand::Play { voice: v, spec: SPEC, data: vec![1, 2], levels: [50, 50] },
            AudioCommand::SetLevels { voice: v, levels: [25, 25] },
        ]);
        assert!(s.play(SPEC, Vec::new(), FULL_LEVELS).is_none(), "no data, no voice");
        assert!(s.is_playing(v));
        s.update(v, 1);
        s.finish(v);
        assert!(!s.is_playing(v));
        s.set_levels(v, FULL_LEVELS);
        assert!(s.take_commands().is_empty(), "no commands for finished voices");
    }

    #[test]
    fn voices_and_queued_commands_are_bounded() {
        // Code review 2026-12-04: nothing limited the voices or the queued
        // commands, so a WinAlarm / DosBeep loop opened SDL playback
        // devices (and queued PCM data) without bound.
        let s = AudioService::default();
        s.attach(Box::new(|| {}));
        let voices: Vec<u32> = (0..MAX_VOICES).map(|_| s.play(SPEC, vec![0; 8], FULL_LEVELS).expect("a voice")).collect();
        assert_eq!(s.play(SPEC, vec![0; 8], FULL_LEVELS), None, "voice {} is refused", MAX_VOICES + 1);
        // Volume changes coalesce; stopping a voice not started yet takes
        // it out of the queue; stopping it again adds nothing.
        for g in 0..1000 { s.set_levels(voices[0], [(g % 101) as u8, 100]); }
        for _ in 0..1000 { s.stop(voices[1]); }
        let cmds = s.take_commands();
        assert_eq!(cmds.len(), MAX_VOICES - 1 + 1, "the other plays and one volume change: {cmds:?}");
        assert_eq!(cmds.last(), Some(&AudioCommand::SetLevels { voice: voices[0], levels: [(999 % 101) as u8, 100] }));
        // Started voices (taken by the backend) get one Stop each.
        for _ in 0..3 { s.stop(voices[2]); }
        assert_eq!(s.take_commands(), vec![AudioCommand::Stop { voice: voices[2] }]);
        // Freed slots can be used again.
        assert!(s.play(SPEC, vec![0; 8], FULL_LEVELS).is_some());
        assert!(s.play(SPEC, vec![0; 8], FULL_LEVELS).is_some());
        assert_eq!(s.play(SPEC, vec![0; 8], FULL_LEVELS), None);
        // A backend that never pumps: the queue stays bounded too.
        let playing: Vec<u32> = s.voices.lock_or_recover().keys().copied().collect();
        for v in playing { s.finish(v); }
        for _ in 0..10 * MAX_QUEUED_COMMANDS {
            if let Some(v) = s.play(SPEC, vec![0; 8], FULL_LEVELS) { s.finish(v); }
        }
        assert!(s.commands.lock_or_recover().len() <= MAX_QUEUED_COMMANDS);
    }

    /// A package without the `sound` grant (ADR-0165 addendum): once
    /// refused, the service plays nothing though a backend is attached,
    /// and a waiter on a voice that was playing returns.
    #[test]
    fn a_refused_service_plays_nothing() {
        let s = AudioService::default();
        s.attach(Box::new(|| {}));
        let voice = s.play(SPEC, vec![0; 8], FULL_LEVELS).expect("a voice before");
        assert!(!s.is_refused());
        s.refuse();
        assert!(s.is_refused(), "SdlAudio::new opens no audio for it");
        assert!(!s.available());
        assert_eq!(s.play(SPEC, vec![0; 8], FULL_LEVELS), None);
        assert!(!s.is_playing(voice));
        assert_eq!(s.wait(voice, None, Duration::from_millis(10)), WaitEnd::Finished);
    }

    #[test]
    fn waits_end_on_finish_cancel_or_timeout() {
        let s = Arc::new(AudioService::default());
        s.attach(Box::new(|| {}));
        let v = s.play(SPEC, vec![0; 8], FULL_LEVELS).unwrap();
        assert_eq!(s.wait(v, None, Duration::from_millis(20)), WaitEnd::TimedOut);
        let cancel = AtomicBool::new(true);
        assert_eq!(s.wait(v, Some(&cancel), Duration::from_secs(5)), WaitEnd::Cancelled);
        let s2 = s.clone();
        let t = std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(30)); s2.finish(v); });
        assert_eq!(s.wait(v, None, Duration::from_secs(5)), WaitEnd::Finished);
        t.join().unwrap();
        // Stopping and detaching end voices too.
        let v = s.play(SPEC, vec![0; 8], FULL_LEVELS).unwrap();
        s.stop(v);
        assert_eq!(s.wait(v, None, Duration::from_secs(1)), WaitEnd::Finished);
        let v = s.play(SPEC, vec![0; 8], FULL_LEVELS).unwrap();
        s.detach();
        assert!(!s.is_playing(v) && !s.available());
    }
}
