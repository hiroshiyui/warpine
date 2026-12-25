// SPDX-License-Identifier: GPL-3.0-or-later

//! OpenGL ES 2.0 to 3.2 through a program's graphics process (ADR-0217), on
//! OpenGL's messages (`gpu/gl/wire.rs`), whose numbers from [`FIRST`] on are
//! OpenGL ES'.
//!
//! A program's side (`loader/egl.rs`, `loader/gles*.rs`) has EGL's objects
//! and what is about the program's memory. The server ([`server`]) has the
//! host's contexts, and for each surface one of the host's that is no
//! window: the framebuffer 0 a program draws into is a real one.
//!
//! The driver is never told an address of the program's. An argument that
//! may be an offset into a buffer or a pointer ([`draw`], [`pixels`]) is
//! sent as what it is, and the server asks the driver whether that fits.

pub mod dispatch;
pub mod draw;
pub mod host;
pub mod pixels;
pub mod server;
pub mod sizes;
pub mod tables;

use super::gl::wire::Message;
use super::gl::Call;

/// What is added to a call's ordinal in a message of OpenGL's: past those
/// and `gl::own`'s.
pub const FIRST: u32 = 4096;

/// The messages that are no `gl` call; their arguments are `u32`s where
/// nothing else is said. An answer called an error is EGL's.
pub mod own {
    /// Past every ordinal of `GLESV2`.
    const OWN: u32 = 1024;
    /// Open the host's OpenGL ES. Outputs: its configurations, each
    /// [`super::host::CONFIG_WORDS`] words.
    pub const OPEN: u32 = OWN;
    /// Make a context: its number, its configuration's place, whom it
    /// shares objects with (or 0), and the version. Answers an error.
    pub const CONTEXT: u32 = OWN + 1;
    pub const END_CONTEXT: u32 = OWN + 2;
    /// Make a surface: its number, its configuration's place, its width and
    /// height, whether it is a window's, and whether its colours are sRGB.
    /// Answers an error; a window's picture's memory comes along.
    pub const SURFACE: u32 = OWN + 3;
    pub const END_SURFACE: u32 = OWN + 4;
    /// Make a context current on two surfaces, to draw into and to read
    /// from; each may be 0. Answers an error.
    pub const CURRENT: u32 = OWN + 5;
    /// Bring a window's picture if the last word says so, then give the
    /// surface this width and height. Answers an error; a new picture's memory comes along.
    pub const SWAP: u32 = OWN + 6;
    /// Draw ([`super::draw::Draw`]).
    pub const DRAW: u32 = OWN + 7;
    /// The least and the greatest index in the bound buffer: from where
    /// (`u64`), how many, and of what type. Answers both, the least in the
    /// lower half, or [`super::NO_RANGE`].
    pub const RANGE: u32 = OWN + 8;
    /// Make a fence of EGL's: its number. Answers whether it was made.
    pub const SYNC: u32 = OWN + 9;
    pub const END_SYNC: u32 = OWN + 10;
    /// Wait for one: its number, whether to flush, and how long, in
    /// nanoseconds (`u64`). Answers EGL's word for how it went.
    pub const WAIT_SYNC: u32 = OWN + 11;
}

/// No index is in the bound buffer where [`own::RANGE`] asked.
pub const NO_RANGE: u64 = u64::MAX;

/// The call's place in [`tables::CALLS`] and itself.
pub fn call(ordinal: u32) -> Option<(usize, &'static Call)> {
    let at = tables::CALLS.binary_search_by_key(&ordinal, |c| c.ordinal).ok()?;
    Some((at, &tables::CALLS[at]))
}

/// A message under way: a call's, or one of [`own`]'s.
pub fn message(ordinal: u32) -> Message { Message::new(FIRST + ordinal) }

/// One whose arguments are words.
pub fn words(ordinal: u32, words: &[u32]) -> Message { Message::of_words(FIRST + ordinal, words) }
