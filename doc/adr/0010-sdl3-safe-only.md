# ADR-0010: Use SDL3 through the safe sdl3-rs API only

- **Status:** Accepted
- **Date:** 2026-11-16
- **Sources:** commit ae4b065 ("migrate to SDL3 with no unsafe code; play audio on the main thread"); `CLAUDE.md` (Prerequisites); `src/gui/`

## Context

Warpine's display, input and audio go through SDL.
SDL2 is in maintenance mode, while SDL3 brings SDL_GPU (planned GPU compositing), audio streams and better input-method APIs.
Warpine's SDL2 front end used unsafe code (the `unsafe_textures` feature, a raw byte view, raw user events, a direct `SDL_CaptureMouse` call), and memory safety is the project's top priority after hypervisor isolation.

## Decision

Warpine uses SDL 3 through the safe `sdl3` crate API only (found through pkg-config). `src/gui` and `mmpm.rs` are `#![forbid(unsafe_code)]`.

- SDL3 audio objects are not `Send`, so audio is played by the main thread's loop (`SdlAudio`), and API threads talk to it through the thread-safe `AudioService`.
- What only the GUI thread can do (clipboard, mouse capture, pointer shapes, pointer warping) is requested through `GUIMessage`.

## Consequences

- No `unsafe` in the front end; the compiler enforces it.
- Some SDL features are out of reach until the safe API offers them.
- `libsdl3-dev` is a build requirement.

## Addendum (2026-12-16): voices fed in chunks; the capture backend (round eight C10)

- **Levels, not a gain.**
  A voice carries its channels' levels (`MCI_SET_AUDIO_LEFT` / `_RIGHT`); the backend scales the channels relative to the louder one and plays that one at its level.
  It no longer queues a voice's data whole:
  it feeds it in chunks of 200 ms (`FEED_AHEAD`), each scaled at the levels of the moment, so a level changed while a sound plays is heard within that, not at the next play (`SdlVoice::feed`).
- **The capture backend.**
  `WARPINE_AUDIO_CAPTURE=DIR` (an absolute directory, granted by the sandbox policy to programs but not to packages' processes) makes a process play its voices into `DIR/<pid>-<voice>.wav` on a thread of its own, in real time, in place of a device (`gui/audio_capture.rs`); SDL opens no audio then.
  Headless runs, which have no main-thread loop, get sound this way, `MCI_WAIT` and `DosBeep` last as long as on a device, and tests compare the samples.
- Recording (`MCI_RECORD`) is left for a later step.

