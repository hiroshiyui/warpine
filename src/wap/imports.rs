// SPDX-License-Identifier: GPL-3.0-or-later

//! The modules an LX or WE file imports, for `wap build`'s check that a
//! package carries every DLL its program needs or that Warpine has it
//! (ADR-0165, item 9). The table: the header's import module name table
//! (offset at 70h, count at 74h, length-prefixed names), as `src/lx.rs`
//! reads it. Every read is bounds-checked: a package's files are
//! untrusted.

/// The MZ header's offset of the new header (`e_lfanew`).
const E_LFANEW: usize = 0x3C;
/// The header's module flags, and the one of a library.
const LX_MODULE_FLAGS: usize = 0x10;
const MODULE_LIBRARY: u32 = 0x8000;
const LX_IMPORT_TABLE: usize = 0x70;
const LX_IMPORT_COUNT: usize = 0x74;
/// At most this many imported modules are read.
const MAX_MODULES: usize = 1024;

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

/// Whether `data` is an LX or WE executable or DLL.
pub fn is_executable(data: &[u8]) -> bool {
    matches!(signature(data), Some((_, b"LX" | b"WE")))
}

/// Whether `data` is a DLL in the WE format, Warpine's 64-bit one.
pub fn is_we_library(data: &[u8]) -> bool {
    matches!(signature(data), Some((at, b"WE")) if u32_at(data, at + LX_MODULE_FLAGS).is_some_and(|f| f & MODULE_LIBRARY != 0))
}

/// Whether `data` is a 16-bit (NE) executable or DLL, which Warpine no
/// longer runs (ADR-0220).
pub fn is_16_bit(data: &[u8]) -> bool {
    matches!(signature(data), Some((_, b"NE")))
}

/// Where the new header starts, and its signature.
fn signature(data: &[u8]) -> Option<(usize, &[u8; 2])> {
    let at = if data.get(..2)? == b"MZ" { u32_at(data, E_LFANEW)? as usize } else { 0 };
    Some((at, data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}

/// The modules `data` imports (as written, upper case, without `.DLL`), or
/// `None` when it is no LX or WE file (Warpine's 64-bit format, whose
/// tables are LX's: ADR-0179) or its tables are damaged.
pub fn imported_modules(data: &[u8]) -> Option<Vec<String>> {
    let (hdr, b"LX" | b"WE") = signature(data)? else { return None };
    let count = u32_at(data, hdr + LX_IMPORT_COUNT)? as usize;
    if count > MAX_MODULES { return None; }
    let mut at = hdr.checked_add(u32_at(data, hdr + LX_IMPORT_TABLE)? as usize)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let name = name_at(data, at)?;
        at += 1 + name.len();
        out.push(module_key(&name));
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

    /// LX and WE import tables are read; names become keys. A 16-bit file
    /// is told apart (ADR-0220).
    #[test]
    fn imports_are_read_from_lx_and_we() {
        assert_eq!(imported_modules(&lx(&["DOSCALLS", "mylib.dll"])), Some(vec!["DOSCALLS".into(), "MYLIB".into()]));
        // A WE program's tables are LX's (ADR-0179).
        let mut we = lx(&["DOSCALLS", "TCPIP64"]);
        we[0x80..0x82].copy_from_slice(b"WE");
        assert!(is_executable(&we));
        assert_eq!(imported_modules(&we), Some(vec!["DOSCALLS".into(), "TCPIP64".into()]));
        let mut ne = lx(&["DOSCALLS"]);
        ne[0x80..0x82].copy_from_slice(b"NE");
        assert!(is_16_bit(&ne) && !is_executable(&ne));
        assert_eq!(imported_modules(&ne), None);
        assert!(is_executable(&lx(&[])) && !is_16_bit(&lx(&[])));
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
