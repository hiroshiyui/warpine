// SPDX-License-Identifier: GPL-3.0-or-later
//! Universal Language Support without the guest (ADR-0234): what LIBUNI's
//! calls answer about characters and locales. `loader::libuni` makes calls
//! of it.
//!
//! Sources: IBM's *Unicode Programming Reference* (Toolkit 4.5) for what
//! the calls do, Open Watcom's `unidef.h` for the constants; the answers
//! are Unicode's, by ICU4X.

pub mod chars;
pub mod dates;
pub mod items;
pub mod locale;
pub mod numbers;
pub mod sorting;
pub mod texts;
pub mod transform;
