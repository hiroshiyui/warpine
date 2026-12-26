// SPDX-License-Identifier: GPL-3.0-or-later
//
//! `.res` files in the classic OS/2 format (`os2rc`, ADR-0099): each
//! resource is 0xFF, its type, 0xFF, its name (both numbers), memory flags,
//! its size and its data. `lx-link` includes this file by `#[path]`, as do
//! the fuzz targets; the loader reads translations with it (ADR-0236).

/// One resource of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct ResEntry {
    pub type_id: u16,
    pub name: u16,
    pub data: Vec<u8>,
}

/// Size of an entry's header.
const HEADER: usize = 12;
/// The mark before a numeric type or name.
const ORDINAL_MARK: u8 = 0xFF;

/// The resources of `data`; an error names `source`.
pub fn parse_res(data: &[u8], source: &str) -> Result<Vec<ResEntry>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < data.len() {
        let h = data.get(i..i + HEADER).ok_or_else(|| format!("{source}: a resource header is cut short"))?;
        if h[0] != ORDINAL_MARK || h[3] != ORDINAL_MARK {
            return Err(format!("{source}: resources must have numeric types and names (offset {i})"));
        }
        let type_id = u16::from_le_bytes([h[1], h[2]]);
        let name = u16::from_le_bytes([h[4], h[5]]);
        let size = u32::from_le_bytes([h[8], h[9], h[10], h[11]]) as usize;
        let body = data.get(i + HEADER..).and_then(|r| r.get(..size))
            .ok_or_else(|| format!("{source}: resource {type_id}/{name} is cut short"))?;
        out.push(ResEntry { type_id, name, data: body.to_vec() });
        i += HEADER + size;
    }
    Ok(out)
}
