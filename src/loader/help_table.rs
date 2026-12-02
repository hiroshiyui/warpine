// SPDX-License-Identifier: GPL-3.0-or-later
//
// Help tables (ADR-0143 addendum): the `HELPTABLE` and `HELPSUBTABLE` a
// program gives its help instance, in its memory or as `RT_HELPTABLE` /
// `RT_HELPSUBTABLE` resources (IPF Programming Guide, "Defining Help
// Tables in Memory" / "as Resources"; PM Reference, `HELPTABLE`,
// `HELPSUBTABLE`). No `Loader`: the `help_table` fuzz target reads it.
//
// A table is 8-byte entries (`<pmhelp.h>`, packed to 2): the application
// window's id (USHORT), its subtable (a pointer, or a resource id in the
// low word with 0xFFFF in the high word, as Open Watcom's wrc writes a
// resource table), the extended help panel (USHORT); the entry whose
// window id is 0 ends it. A subtable is its records' size in words (at
// least 2), then records (field id, panel, then words the Help Manager
// ignores) up to the one whose field id is 0.

/// The resource types (`<pmwin.h>`).
pub const RT_HELPTABLE: u16 = 18;
pub const RT_HELPSUBTABLE: u16 = 19;
/// The high word of a subtable that names a `HELPSUBTABLE` resource.
pub const HELP_RESOURCE_MARK: u32 = 0xFFFF;
/// Bytes of one `HELPTABLE` entry.
pub const HELP_ENTRY_BYTES: usize = 8;
/// The most entries read from a table, and the most bytes of a subtable
/// ("a maximum of 16,000 help subtables … 64K bytes of data", PM
/// Reference).
pub const MAX_HELP_ENTRIES: usize = 16_000;
pub const MAX_SUBTABLE_BYTES: usize = 65_536;

/// One `HELPTABLE` entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelpItem {
    pub window: u16,
    /// A pointer, or `MAKELONG(resource id, 0xFFFF)`.
    pub subtable: u32,
    pub extended: u16,
}

impl HelpItem {
    /// The subtable's resource id, when it names one.
    pub fn subtable_resource(&self) -> Option<u16> {
        (self.subtable >> 16 == HELP_RESOURCE_MARK).then_some(self.subtable as u16)
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    data.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// The entries of a table in `data`, up to the one whose window id is 0
/// (or the data's end, or `MAX_HELP_ENTRIES`).
pub fn parse_table(data: &[u8]) -> Vec<HelpItem> {
    let mut out = Vec::new();
    for e in data.as_chunks::<HELP_ENTRY_BYTES>().0.iter().take(MAX_HELP_ENTRIES) {
        let window = u16::from_le_bytes([e[0], e[1]]);
        if window == 0 { break; }
        out.push(HelpItem {
            window,
            subtable: u32::from_le_bytes([e[2], e[3], e[4], e[5]]),
            extended: u16::from_le_bytes([e[6], e[7]]),
        });
    }
    out
}

/// What is wrong with a subtable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtableError {
    /// Its record size is below 2 words (`HMERR_INVALID_HELPSUBITEM_SIZE`).
    ItemSize,
}

/// A subtable's (field id, panel) pairs, up to the record whose field id
/// is 0 (or the data's end, or `MAX_SUBTABLE_BYTES`).
pub fn parse_subtable(data: &[u8]) -> Result<Vec<(u16, u16)>, SubtableError> {
    let data = &data[..data.len().min(MAX_SUBTABLE_BYTES)];
    let size = u16_at(data, 0).unwrap_or(0) as usize;
    if size < 2 { return Err(SubtableError::ItemSize); }
    let mut out = Vec::new();
    let mut at = 2;
    while let (Some(field), Some(panel)) = (u16_at(data, at), u16_at(data, at + 2)) {
        if field == 0 { break; }
        out.push((field, panel));
        at += 2 * size;
    }
    Ok(out)
}

/// The bytes of a subtable that ends where its terminating record starts,
/// for a reader taking it from memory record by record: how many bytes to
/// read in all, given its size word and a way to read the field id at a
/// byte offset (`None`: unreadable, which ends it).
pub fn subtable_len(size: u16, field_at: &dyn Fn(usize) -> Option<u16>) -> usize {
    let step = 2 * size.max(2) as usize;
    let mut at = 2;
    while at + 4 <= MAX_SUBTABLE_BYTES {
        match field_at(at) {
            Some(0) | None => return (at + 2).min(MAX_SUBTABLE_BYTES),
            Some(_) => at += step,
        }
    }
    MAX_SUBTABLE_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(w: &[u16]) -> Vec<u8> {
        w.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// The bytes Open Watcom's wrc writes for `HELPITEM 1, 200, 300` and
    /// `HELPITEM 2, 201, 301`, and for a subtable with SUBITEMSIZE 3.
    #[test]
    fn tables_and_subtables_as_wrc_writes_them() {
        let t = parse_table(&words(&[1, 200, 0xFFFF, 300, 2, 201, 0xFFFF, 301, 0]));
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].window, t[0].subtable_resource(), t[0].extended), (1, Some(200), 300));
        assert_eq!(t[1].subtable_resource(), Some(201));
        let memory = HelpItem { window: 1, subtable: 0x0002_0000, extended: 0 };
        assert_eq!(memory.subtable_resource(), None, "a pointer");
        assert_eq!(parse_subtable(&words(&[2, 10, 1000, 11, 1001, 0])), Ok(vec![(10, 1000), (11, 1001)]));
        assert_eq!(parse_subtable(&words(&[3, 20, 2000, 7, 21, 2001, 8, 0])), Ok(vec![(20, 2000), (21, 2001)]));
        assert_eq!(parse_subtable(&words(&[1, 5, 6, 0])), Err(SubtableError::ItemSize));
        assert_eq!(parse_subtable(&[]), Err(SubtableError::ItemSize));
    }

    #[test]
    fn truncated_data_ends_the_lists() {
        assert_eq!(parse_table(&words(&[1, 2, 3])), Vec::new(), "a partial entry");
        assert_eq!(parse_subtable(&words(&[2, 10, 1000, 11])), Ok(vec![(10, 1000)]));
        let data = words(&[2, 10, 1000, 11, 1001, 0]);
        let field_at = |at: usize| u16_at(&data, at);
        assert_eq!(subtable_len(2, &field_at), 12);
        assert_eq!(subtable_len(2, &|_| Some(1)), MAX_SUBTABLE_BYTES, "never ending: bounded");
    }
}
