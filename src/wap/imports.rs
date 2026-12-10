// SPDX-License-Identifier: GPL-3.0-or-later

//! The modules an LX or NE file imports, for `wap build`'s check that a
//! package carries every DLL its program needs or that Warpine has it
//! (ADR-0165, item 9). The tables: the LX header's import module name table
//! (offset at 70h, count at 74h, length-prefixed names), and the NE
//! header's module reference table (count at 1Eh, offset at 28h: offsets
//! into the imported names table at 2Ah), as `src/lx.rs` and `src/ne.rs`
//! read them. Every read is bounds-checked: a package's files are
//! untrusted.

/// The MZ header's offset of the new header (`e_lfanew`).
const E_LFANEW: usize = 0x3C;
const LX_IMPORT_TABLE: usize = 0x70;
const LX_IMPORT_COUNT: usize = 0x74;
const NE_MODREF_COUNT: usize = 0x1E;
const NE_MODREF_TABLE: usize = 0x28;
const NE_IMPORTED_NAMES: usize = 0x2A;
/// At most this many imported modules are read.
const MAX_MODULES: usize = 1024;

fn u16_at(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(d.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

fn u32_at(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(d.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The length-prefixed name at `at`.
fn name_at(d: &[u8], at: usize) -> Option<String> {
    let len = usize::from(*d.get(at)?);
    let bytes = d.get(at + 1..at + 1 + len)?;
    Some(String::from_utf8_lossy(bytes).into_owned())
}

/// A module's name as Warpine looks it up: upper case, without `.DLL`.
pub fn module_key(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    upper.strip_suffix(".DLL").map(str::to_string).unwrap_or(upper)
}

/// Whether `data` is an LX, WE or NE executable or DLL.
pub fn is_executable(data: &[u8]) -> bool {
    new_header(data).is_some()
}

/// Where the LX or NE header starts, and which it is (`true` for LX, and
/// for WE, Warpine's 64-bit format, whose tables are LX's: ADR-0179).
fn new_header(data: &[u8]) -> Option<(usize, bool)> {
    let at = if data.get(..2)? == b"MZ" { u32_at(data, E_LFANEW)? as usize } else { 0 };
    match data.get(at..at.checked_add(2)?)? {
        b"LX" | b"WE" => Some((at, true)),
        b"NE" => Some((at, false)),
        _ => None,
    }
}

/// The modules `data` imports (as written, upper case, without `.DLL`), or
/// `None` when it is no LX or NE file or its tables are damaged.
pub fn imported_modules(data: &[u8]) -> Option<Vec<String>> {
    let (hdr, lx) = new_header(data)?;
    let mut out = Vec::new();
    if lx {
        let count = u32_at(data, hdr + LX_IMPORT_COUNT)? as usize;
        if count > MAX_MODULES { return None; }
        let mut at = hdr.checked_add(u32_at(data, hdr + LX_IMPORT_TABLE)? as usize)?;
        for _ in 0..count {
            let name = name_at(data, at)?;
            at += 1 + name.len();
            out.push(module_key(&name));
        }
    } else {
        let count = usize::from(u16_at(data, hdr + NE_MODREF_COUNT)?);
        if count > MAX_MODULES { return None; }
        let table = hdr + usize::from(u16_at(data, hdr + NE_MODREF_TABLE)?);
        let names = hdr + usize::from(u16_at(data, hdr + NE_IMPORTED_NAMES)?);
        for i in 0..count {
            let off = usize::from(u16_at(data, table + 2 * i)?);
            out.push(module_key(&name_at(data, names + off)?));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal LX: MZ stub, header at 0x80, import table naming two
    /// modules.
    fn lx(names: &[&str]) -> Vec<u8> {
        let mut d = vec![0u8; 0x200];
        d[..2].copy_from_slice(b"MZ");
        d[E_LFANEW..E_LFANEW + 4].copy_from_slice(&0x80u32.to_le_bytes());
        d[0x80..0x82].copy_from_slice(b"LX");
        d[0x80 + LX_IMPORT_TABLE..0x80 + LX_IMPORT_TABLE + 4].copy_from_slice(&0x100u32.to_le_bytes());
        d[0x80 + LX_IMPORT_COUNT..0x80 + LX_IMPORT_COUNT + 4].copy_from_slice(&(names.len() as u32).to_le_bytes());
        let mut at = 0x180;
        for n in names {
            d[at] = n.len() as u8;
            d[at + 1..at + 1 + n.len()].copy_from_slice(n.as_bytes());
            at += 1 + n.len();
        }
        d
    }

    /// LX and NE import tables are read; names become keys.
    #[test]
    fn imports_are_read_from_lx_and_ne() {
        assert_eq!(imported_modules(&lx(&["DOSCALLS", "mylib.dll"])), Some(vec!["DOSCALLS".into(), "MYLIB".into()]));
        // A WE program's tables are LX's (ADR-0179).
        let mut we = lx(&["DOSCALLS", "TCPIP64"]);
        we[0x80..0x82].copy_from_slice(b"WE");
        assert!(is_executable(&we));
        assert_eq!(imported_modules(&we), Some(vec!["DOSCALLS".into(), "TCPIP64".into()]));
        let mut ne = vec![0u8; 0x100];
        ne[..2].copy_from_slice(b"NE");
        ne[NE_MODREF_COUNT..NE_MODREF_COUNT + 2].copy_from_slice(&2u16.to_le_bytes());
        ne[NE_MODREF_TABLE..NE_MODREF_TABLE + 2].copy_from_slice(&0x40u16.to_le_bytes());
        ne[NE_IMPORTED_NAMES..NE_IMPORTED_NAMES + 2].copy_from_slice(&0x60u16.to_le_bytes());
        ne[0x40..0x44].copy_from_slice(&[1, 0, 5, 0]);
        ne[0x61..0x65].copy_from_slice(b"\x03VIO");
        ne[0x65..0x6A].copy_from_slice(b"\x04KBD1");
        assert_eq!(imported_modules(&ne), Some(vec!["VIO".into(), "KBD1".into()]));
        assert!(is_executable(&ne) && is_executable(&lx(&[])));
    }

    /// Other files and damaged tables give `None`, never a panic.
    #[test]
    fn damaged_files_give_none() {
        assert_eq!(imported_modules(b"not an executable"), None);
        assert!(!is_executable(b"MZ"));
        let good = lx(&["DOSCALLS"]);
        for cut in 0..good.len() { let _ = imported_modules(&good[..cut]); }
        let mut many = good.clone();
        many[0x80 + LX_IMPORT_COUNT..0x80 + LX_IMPORT_COUNT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(imported_modules(&many), None);
    }
}
