// SPDX-License-Identifier: GPL-3.0-or-later

//! OpenGL 1.1 through a program's graphics process (ADR-0217): the same
//! link as Vulkan's, whose messages' numbers from [`BASE`] on are OpenGL's.
//!
//! A program's side (`loader/opengl.rs`) keeps what is about the program's
//! memory, OpenGL's client state: where its arrays are and how it lays out
//! pictures. What it sends is always tightly packed ([`pixels`]), and both
//! sides reckon its length by the same rules ([`sizes`]). The server
//! ([`server`]) has the contexts, and for each window a framebuffer of its
//! size; swapping it copies its picture into memory both share.
//!
//! OpenGL ES (`gpu/gles`) is on the same messages, from
//! [`super::gles::FIRST`] on.

mod accum;
mod calls;
mod copy;
pub mod dispatch;
pub mod egl;
pub mod pixels;
pub mod server;
pub mod sizes;
pub mod tables;
pub mod wire;

pub use calls::*;
