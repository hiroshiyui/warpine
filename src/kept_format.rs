// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The versions of the files Warpine keeps for the user (ADR-0252): a file
//! a newer Warpine wrote is known by its first line, `NAME VERSION`, and is
//! neither read nor written over.
//!
//! This file has no other dependency than `std`, so the fuzz targets of the
//! formats include it by path.

/// The version in `first_line`, when it is `name` and a later one than
/// `reads`, the last this Warpine knows.
pub fn later(first_line: &str, name: &str, reads: u32) -> Option<u32> {
    let version = first_line.trim_end().strip_prefix(name)?.strip_prefix(' ')?;
    if version.is_empty() || !version.bytes().all(|b| b.is_ascii_digit()) { return None; }
    // More digits than fit are later still.
    Some(version.parse().unwrap_or(u32::MAX)).filter(|v| *v > reads)
}

/// What the user is told of it.
pub fn needs_newer(version: u32, reads: u32) -> String {
    format!("format {version} needs a newer Warpine (this one reads formats up to {reads})")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_later_version_of_the_same_format_is_later() {
        assert_eq!(later("warpine-grants 2", "warpine-grants", 1), Some(2));
        assert_eq!(later("warpine-grants 10\r", "warpine-grants", 9), Some(10));
        assert_eq!(later("warpine-grants 99999999999", "warpine-grants", 1), Some(u32::MAX));
        for other in ["warpine-grants 1", "warpine-grants 0", "warpine-grants", "warpine-grants ", "warpine-grants two", "warpine-grants -2",
                             "warpine-grants +2", "warpine-grants2", "warpine-grant 2", "other 2", ""] {
            assert_eq!(later(other, "warpine-grants", 1), None, "{other:?}");
        }
        assert_eq!(needs_newer(2, 1), "format 2 needs a newer Warpine (this one reads formats up to 1)");
    }
}
