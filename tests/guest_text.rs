// SPDX-License-Identifier: GPL-3.0-or-later
//! The Rust SDK's pure text code (`crates/warpine-os2/src/text.rs`: lines
//! and arguments, ADR-0148 addendum 2026-12-16), tested on the host, as
//! the guest crates have no test runner.

extern crate alloc;

#[path = "../crates/warpine-os2/src/text.rs"]
mod text;
