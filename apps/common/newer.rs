// SPDX-License-Identifier: GPL-3.0-or-later
//! Whether what an engine kept is a newer engine's (ADR-0252), without a
//! system call: `src/input/sdk_tests.rs` includes this file.

/// Whether `file` begins as `head` does, whose last byte is the format's
/// digit, but with a later digit.
pub fn is_newer(file: &[u8], head: &[u8]) -> bool {
    let Some((digit, name)) = head.split_last() else { return false };
    file.strip_prefix(name).and_then(|rest| rest.first()).is_some_and(|d| d.is_ascii_digit() && d > digit)
}
