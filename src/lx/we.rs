// SPDX-License-Identifier: GPL-3.0-or-later
//
// WE (Warpine Executable, ADR-0179): Warpine's 64-bit format, the LX layout
// carried to 64-bit as PE32+ carries PE. What a WE file adds to an LX one:
// its signature, the extension header it points to, and the 64-bit fixup
// source type. Shared with `lx-link` (`#[path]`), which writes them.
//
// Warpine's own (unverified, ADR-0179): the signature, the extension's
// place, version and fields, the source type's number.

use std::io::{self, Read, Seek, SeekFrom};

/// A WE file's signature, where an LX file has `LX`.
pub const WE_SIGNATURE: [u8; 2] = *b"WE";
/// Where a WE header keeps its extension's offset (from the header's
/// start): the first word after `STACKSIZE`, reserved in LX.
pub const WE_EXTENSION_FIELD: u32 = 0xB0;
/// The extension's size in version 1, the only one.
pub const WE_EXTENSION_SIZE: u32 = 0x28;
pub const WE_EXTENSION_VERSION: u16 = 1;
/// A fixup source of 8 bytes, a 64-bit offset (PE32+'s `DIR64`): the next
/// type after LX's 32-bit self-relative one (0x08). Valid in WE files only.
pub const SOURCE_OFFSET64: u8 = 0x09;
/// The psABI's microarchitecture levels a program may ask for
/// (`x86-64-v1` … `v4`).
pub const CPU_LEVELS: std::ops::RangeInclusive<u8> = 1..=4;
/// Images and stacks below 4 GB (ADR-0180: memory below 4 GB first).
pub const ADDRESS_LIMIT: u64 = 1 << 32;

/// The WE extension header (ADR-0179 point 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeExtension {
    /// The psABI microarchitecture level the program needs (1–4).
    pub cpu_level: u8,
    /// The preferred image base.
    pub image_base: u64,
    /// The main thread's stack, reserved and committed.
    pub stack_reserve: u64,
    pub stack_commit: u64,
    /// The object holding the unwind tables (`.eh_frame`), 1-based; 0: none.
    pub unwind_object: u32,
}

impl WeExtension {
    /// The extension as it is on disk:
    /// size u32, version u16, CPU level u8, a reserved byte,
    /// image base u64, stack reserve u64, stack commit u64,
    /// unwind object u32, a reserved u32.
    pub fn to_bytes(self) -> [u8; WE_EXTENSION_SIZE as usize] {
        let mut b = [0u8; WE_EXTENSION_SIZE as usize];
        b[0x00..0x04].copy_from_slice(&WE_EXTENSION_SIZE.to_le_bytes());
        b[0x04..0x06].copy_from_slice(&WE_EXTENSION_VERSION.to_le_bytes());
        b[0x06] = self.cpu_level;
        b[0x08..0x10].copy_from_slice(&self.image_base.to_le_bytes());
        b[0x10..0x18].copy_from_slice(&self.stack_reserve.to_le_bytes());
        b[0x18..0x20].copy_from_slice(&self.stack_commit.to_le_bytes());
        b[0x20..0x24].copy_from_slice(&self.unwind_object.to_le_bytes());
        b
    }

    /// Read the extension at `at` and check it: its size and version, a
    /// CPU level the psABI names, an image and a stack below 4 GB, the
    /// commit within the reserve, and an unwind object the module has.
    pub fn read<R: Read + Seek>(reader: &mut R, at: u64, object_count: u32) -> io::Result<Self> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("WE extension: {what}"));
        reader.seek(SeekFrom::Start(at))?;
        let mut b = [0u8; WE_EXTENSION_SIZE as usize];
        reader.read_exact(&mut b)?;
        let u32_at = |o: usize| u32::from_le_bytes(b[o..o + 4].try_into().expect("4 bytes"));
        let u64_at = |o: usize| u64::from_le_bytes(b[o..o + 8].try_into().expect("8 bytes"));
        if u32_at(0x00) != WE_EXTENSION_SIZE {
            return Err(bad("unknown size"));
        }
        if u16::from_le_bytes([b[0x04], b[0x05]]) != WE_EXTENSION_VERSION {
            return Err(bad("a later version (needs a newer Warpine)"));
        }
        let ext = WeExtension {
            cpu_level: b[0x06],
            image_base: u64_at(0x08),
            stack_reserve: u64_at(0x10),
            stack_commit: u64_at(0x18),
            unwind_object: u32_at(0x20),
        };
        if !CPU_LEVELS.contains(&ext.cpu_level) {
            return Err(bad("no psABI microarchitecture level"));
        }
        if ext.image_base >= ADDRESS_LIMIT || ext.stack_reserve >= ADDRESS_LIMIT {
            return Err(bad("an image or stack above 4 GB"));
        }
        if ext.stack_commit > ext.stack_reserve {
            return Err(bad("more stack committed than reserved"));
        }
        if ext.unwind_object > object_count {
            return Err(bad("an unwind object the module does not have"));
        }
        Ok(ext)
    }
}

/// The bytes a fixup of WE source type `src_type` writes, beyond LX's.
pub fn source_width(src_type: u8) -> Option<u64> {
    (src_type == SOURCE_OFFSET64).then_some(8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample() -> WeExtension {
        WeExtension { cpu_level: 2, image_base: 0x10000, stack_reserve: 0x40000, stack_commit: 0x4000, unwind_object: 2 }
    }

    /// An extension written is read back the same.
    #[test]
    fn an_extension_reads_back_as_written() {
        let bytes = sample().to_bytes();
        assert_eq!(WeExtension::read(&mut Cursor::new(bytes), 0, 2).expect("valid"), sample());
    }

    /// A damaged or unsupported extension is refused, each for its reason.
    #[test]
    fn a_damaged_extension_is_refused() {
        let refused = |change: &dyn Fn(&mut [u8; WE_EXTENSION_SIZE as usize]), objects: u32| {
            let mut b = sample().to_bytes();
            change(&mut b);
            WeExtension::read(&mut Cursor::new(b), 0, objects).expect_err("refused").to_string()
        };
        assert!(refused(&|b| b[0] = 0x20, 2).contains("size"));
        assert!(refused(&|b| b[4] = 2, 2).contains("version"));
        assert!(refused(&|b| b[6] = 0, 2).contains("level"));
        assert!(refused(&|b| b[6] = 5, 2).contains("level"));
        assert!(refused(&|b| b[0x0C] = 1, 2).contains("4 GB"), "an image base of 4 GB and more");
        assert!(refused(&|b| b[0x18..0x20].copy_from_slice(&0x80000u64.to_le_bytes()), 2).contains("committed"));
        assert!(refused(&|_| {}, 1).contains("unwind"));
        assert!(WeExtension::read(&mut Cursor::new([0u8; 8]), 0, 2).is_err(), "too short");
    }

    #[test]
    fn only_the_64_bit_source_is_added() {
        assert_eq!(source_width(SOURCE_OFFSET64), Some(8));
        assert_eq!(source_width(0x07), None);
    }
}
