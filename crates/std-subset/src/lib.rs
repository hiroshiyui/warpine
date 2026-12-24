// SPDX-License-Identifier: GPL-3.0-or-later
//! The part of Rust's `std` that needs no operating system (ADR-0229): a
//! ported library that says `use std::…` builds with it for Warpine's guest
//! targets, which have `core` and `alloc` only. The crate's library is named
//! `std`; a library takes it with
//!
//! ```toml
//! [dependencies]
//! std = { package = "std-subset", path = "../../crates/std-subset" }
//! ```
//!
//! and, at its root,
//!
//! ```ignore
//! #![no_std]
//! #![feature(prelude_import)]
//! extern crate std;
//! #[prelude_import]
//! use std::prelude::v1::*;
//! ```
//!
//! Files, processes, threads, clocks and the environment are not here: a
//! library that reaches for one does not build, and is given what it needs
//! by its program instead. `HashMap` is not either (its random state is the
//! system's).

#![no_std]
#![forbid(unsafe_code)]
// `std::io`'s traits and buffers without a system, in `alloc` and `core`
// since the pinned nightly.
#![feature(alloc_io, core_io)]

extern crate alloc as heap;
extern crate core as base;

pub mod io;
pub mod math;

pub use base::{any, array, ascii, cell, char, clone, cmp, convert, default, error, future, hint, iter, marker, mem, num, ops, option, panic, pin, ptr, result, time};
pub use base::{f32, f64, i8, i16, i32, i64, isize, u8, u16, u32, u64, usize};
pub use base::{assert, assert_eq, assert_ne, cfg, concat, debug_assert, debug_assert_eq, file, format_args, include_bytes, include_str, line, matches, module_path,
               option_env, stringify, todo, unimplemented, unreachable, write, writeln};
pub use heap::{borrow, boxed, fmt, format, rc, slice, str, string, vec};

pub mod sync {
    pub use base::sync::*;
    pub use heap::sync::*;
}

pub mod collections {
    pub use heap::collections::*;
}

pub mod hash {
    pub use base::hash::*;
}

/// Says nothing: a library's note to a terminal has nobody to read it, and
/// what an input method engine would write there may be what was typed.
#[macro_export]
macro_rules! eprintln {
    ($($t:tt)*) => {{ let _ = format_args!($($t)*); }};
}

pub mod prelude {
    pub mod v1 {
        pub use base::prelude::rust_2024::*;
        pub use heap::{borrow::ToOwned, boxed::Box, format, string::{String, ToString}, vec, vec::Vec};
        pub use crate::eprintln;
        pub use crate::math::Float;
    }
}
