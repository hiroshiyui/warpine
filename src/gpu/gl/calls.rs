// SPDX-License-Identifier: GPL-3.0-or-later

//! The messages of OpenGL, and how its calls and OpenGL ES' are described.

use super::tables;

/// What is added to a call's ordinal in a message.
pub const BASE: u32 = 1 << 16;

/// The messages that are no `gl` call; their arguments are `u32`s.
pub mod own {
    /// Past every ordinal of `OPENGL`.
    pub const FIRST: u32 = 1024;
    /// Make a context: its number, whom it shares lists with (or 0), and
    /// whether it has two buffers. Answers 1, or 0 without OpenGL.
    pub const CREATE: u32 = FIRST;
    pub const DESTROY: u32 = FIRST + 1;
    /// Make a context current on a window: its number (0: none), the
    /// window, its width and height. Answers 1; the picture's memory comes
    /// along when it is new.
    pub const CURRENT: u32 = FIRST + 2;
    /// A window is gone.
    pub const FORGET: u32 = FIRST + 3;
    /// Bring a picture: the context, the window, and whether the front one.
    pub const PRESENT: u32 = FIRST + 4;
    /// Draw arrays ([`super::wire::Draw`]).
    pub const DRAW: u32 = FIRST + 5;
    /// A part of a piece of data of the next call's.
    pub const UPLOAD: u32 = FIRST + 6;
    /// The rest of the last call's outputs, from an offset on.
    pub const FETCH: u32 = FIRST + 7;
    /// A picture for the front buffer: the context, the window, the width
    /// and height, and its pels (BGRA, the lowest row first).
    pub const PUT: u32 = FIRST + 8;
    /// Copy state: from which context, to which, and `glPushAttrib`'s mask.
    /// Answers 1, or 0 when it cannot be.
    pub const COPY: u32 = FIRST + 9;
}

/// A scalar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty { U8, I8, U16, I16, U32, I32, F32, F64, U64, I64 }

impl Ty {
    pub const fn size(self) -> usize {
        match self { Ty::U8 | Ty::I8 => 1, Ty::U16 | Ty::I16 => 2, Ty::U32 | Ty::I32 | Ty::F32 => 4, Ty::F64 | Ty::U64 | Ty::I64 => 8 }
    }
}

/// How many elements a pointer names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Len {
    Const(u8),
    /// As many as this argument says.
    Arg(usize),
    /// As many as what this argument names has (`sizes::of_name`).
    Name(usize),
    /// By `sizes::by_rule`.
    Rule,
    /// As many as this argument says, each so many.
    Times(usize, u8),
    /// This argument's number of bytes.
    Bytes(usize),
    /// A string, up to its zero.
    Text,
    /// A string of this argument's length, or up to its zero for one below 0.
    TextOf(usize),
    /// What the driver writes, which it alone knows: few.
    Few,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param {
    Value(Ty),
    In(Ty, Len),
    Out(Ty, Len),
    /// One no table tells about: the call is made by code of its own.
    Address,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ret { Nothing, Value, Text }

pub struct Call {
    pub ordinal: u32,
    pub name: &'static str,
    pub ret: Ret,
    pub params: &'static [Param],
}

impl Call {
    /// Whether it has nothing to answer.
    pub fn is_silent(&self) -> bool { self.ret == Ret::Nothing && !self.params.iter().any(|p| matches!(p, Param::Out(..))) }
}

/// The call's place in [`tables::CALLS`] and itself.
pub fn call(ordinal: u32) -> Option<(usize, &'static Call)> {
    let at = tables::CALLS.binary_search_by_key(&ordinal, |c| c.ordinal).ok()?;
    Some((at, &tables::CALLS[at]))
}
