// SPDX-License-Identifier: GPL-3.0-or-later
use std::io::{self, Read, Seek, SeekFrom};

// OS/2 LX resource type constants (OS/2 numbering, not Windows).
// Reference: IBM OS/2 Warp 4 Toolkit <pmwin.h> / <os2.h> RT_* macros.
/// Where the header's `STACKSIZE` field ends (IBM's LX format
/// description: `STACKSIZE` at ACh).
pub const LX_STACK_SIZE_END: u32 = 0xB0;

pub const RT_POINTER: u16 = 1;
pub const RT_BITMAP: u16 = 2;
pub const RT_MENU: u16 = 3;
pub const RT_DIALOG: u16 = 4;
pub const RT_STRING: u16 = 5;
pub const RT_FONTDIR: u16 = 6;
pub const RT_FONT: u16 = 7;
pub const RT_ACCELTABLE: u16 = 8;
pub const RT_RCDATA: u16 = 9;
pub const RT_MESSAGE: u16 = 10;
pub const RT_DLGINCLUDE: u16 = 11;

#[derive(Debug, Default, Clone)]
#[repr(C)]
pub struct LxHeader {
    pub signature: [u8; 2],            // 00h
    pub byte_order: u8,               // 02h
    pub word_order: u8,               // 03h
    pub format_level: u32,            // 04h
    pub cpu_type: u16,                // 08h
    pub os_type: u16,                 // 0Ah
    pub module_version: u32,          // 0Ch
    pub module_flags: u32,            // 10h
    pub module_num_pages: u32,        // 14h
    pub eip_object: u32,              // 18h
    pub eip: u32,                     // 1Ch
    pub esp_object: u32,              // 20h
    pub esp: u32,                     // 24h
    pub page_size: u32,               // 28h
    pub page_offset_shift: u32,       // 2Ch
    pub fixup_section_size: u32,      // 30h
    pub fixup_section_checksum: u32,  // 34h
    pub loader_section_size: u32,     // 38h
    pub loader_section_checksum: u32, // 3Ch
    pub object_table_offset: u32,     // 40h
    pub object_count: u32,            // 44h
    pub object_page_map_offset: u32,  // 48h
    pub object_iter_data_map_offset: u32, // 4Ch
    pub resource_table_offset: u32,   // 50h
    pub resource_count: u32,          // 54h
    pub resident_name_table_offset: u32, // 58h
    pub entry_table_offset: u32,      // 5Ch
    pub module_directives_offset: u32,// 60h
    pub module_directives_count: u32, // 64h
    pub fixup_page_table_offset: u32, // 68h
    pub fixup_record_table_offset: u32, // 6Ch
    pub imported_modules_name_table_offset: u32, // 70h
    pub imported_modules_count: u32,  // 74h
    pub import_procedure_name_table_offset: u32, // 78h
    pub per_page_checksum_table_offset: u32, // 7Ch
    pub data_pages_offset: u32,       // 80h
    pub num_preload_pages: u32,       // 84h
    pub non_resident_name_table_offset: u32, // 88h
    pub non_resident_name_table_length: u32, // 8Ch
    pub non_resident_name_table_checksum: u32, // 90h
    pub auto_ds_object: u32,          // 94h
    pub debug_info_offset: u32,       // 98h
    pub debug_info_length: u32,       // 9Ch
    pub num_instance_preload: u32,    // A0h
    pub num_instance_demand: u32,     // A4h
    pub heap_size: u32,               // A8h
    /// The main thread's stack size (`STACKSIZE`); 0 when the header is
    /// too short to hold it (the object table starts before B0h).
    pub stack_size: u32,              // ACh
}

#[derive(Debug, Default, Clone)]
#[repr(C)]
pub struct ObjectTableEntry {
    pub size: u32,              // Virtual size of the object
    pub base_address: u32,      // Relocation base address
    pub flags: u32,             // Object flags (Read/Write/Exec, etc.)
    pub page_map_index: u32,    // Index into the Object Page Map (1-based)
    pub page_count: u32,        // Number of pages in this object
    pub reserved: u32,          // Reserved/Internal
}

impl ObjectTableEntry {
    pub const SIZE: usize = 24;

    pub fn read<R: Read + Seek>(reader: &mut R) -> io::Result<Self> {
        let mut buf4 = [0u8; 4];
        let mut entry = Self::default();

        reader.read_exact(&mut buf4)?; entry.size = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; entry.base_address = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; entry.flags = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; entry.page_map_index = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; entry.page_count = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; entry.reserved = u32::from_le_bytes(buf4);

        Ok(entry)
    }
}

/// Page-map flags (IBM's LX description): a page as it is in the file, an
/// iterated (EXEPACK) page, an invalid page, a page of zeros, and a
/// compressed (EXEPACK2) page.
pub const PAGE_LEGAL: u16 = 0;
pub const PAGE_ITERATED: u16 = 1;
pub const PAGE_INVALID: u16 = 2;
pub const PAGE_ZEROED: u16 = 3;
pub const PAGE_COMPRESSED: u16 = 5;

#[derive(Debug, Default, Clone)]
#[repr(C)]
pub struct ObjectPageMapEntry {
    pub data_offset: u32,       // Offset into the Data Pages section
    pub data_size: u16,         // Size of data in the file
    pub flags: u16,            // Page flags
}

impl ObjectPageMapEntry {
    pub const SIZE: usize = 8;

    pub fn read<R: Read + Seek>(reader: &mut R) -> io::Result<Self> {
        let mut buf4 = [0u8; 4];
        let mut buf2 = [0u8; 2];
        let mut entry = Self::default();

        reader.read_exact(&mut buf4)?; entry.data_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf2)?; entry.data_size = u16::from_le_bytes(buf2);
        reader.read_exact(&mut buf2)?; entry.flags = u16::from_le_bytes(buf2);

        Ok(entry)
    }
}

#[derive(Debug, Default, Clone)]
#[repr(C)]
pub struct LxResourceEntry {
    pub type_id: u16,    // Resource type (RT_MENU, RT_STRING, etc.)
    pub name_id: u16,    // Resource ID
    pub size: u32,       // Size in bytes
    pub object_num: u16, // 1-based object index containing the data
    pub offset: u32,     // Offset within that object
}

impl LxResourceEntry {
    pub const SIZE: usize = 14;

    pub fn read<R: Read + Seek>(reader: &mut R) -> io::Result<Self> {
        let mut buf2 = [0u8; 2];
        let mut buf4 = [0u8; 4];
        let mut entry = Self::default();

        reader.read_exact(&mut buf2)?; entry.type_id = u16::from_le_bytes(buf2);
        reader.read_exact(&mut buf2)?; entry.name_id = u16::from_le_bytes(buf2);
        reader.read_exact(&mut buf4)?; entry.size = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf2)?; entry.object_num = u16::from_le_bytes(buf2);
        reader.read_exact(&mut buf4)?; entry.offset = u32::from_le_bytes(buf4);

        Ok(entry)
    }
}

#[derive(Debug, Clone)]
pub enum FixupTarget {
    Internal {
        object_num: u16,
        target_offset: u32,
    },
    ExternalOrdinal {
        module_ordinal: u16,
        proc_ordinal: u32,
    },
    ExternalName {
        module_ordinal: u16,
        proc_name_offset: u32,
    },
    InternalEntry {
        entry_ordinal: u16,
    },
}

#[derive(Debug, Clone)]
pub struct LxFixupRecord {
    pub source_type: u8,
    pub target_flags: u8,
    /// Each source's offset in its page. Signed: a fixup that crosses into
    /// the next page has a record there too, at a negative offset (IBM's
    /// LX description, SRCOFF; code review 2026-12-03).
    pub source_offsets: Vec<i16>,
    pub target: FixupTarget,
    pub additive: Option<u32>,
}

impl LxFixupRecord {
    pub fn read<R: Read + Seek>(reader: &mut R) -> io::Result<Self> {
        let mut b1 = [0u8; 1];
        let mut b2 = [0u8; 2];
        let mut b4 = [0u8; 4];

        reader.read_exact(&mut b1)?; let source_type = b1[0];
        reader.read_exact(&mut b1)?; let target_flags = b1[0];

        // A source list (0x20) has its count here and its offsets after
        // the target and the additive value (IBM's LX description; kStuff's
        // kLdrModLX.c reads them there too). Before 2026-12-09 they were
        // read here, misreading every record with a list.
        let mut source_offsets = Vec::new();
        let list_count = if (source_type & 0x20) != 0 {
            reader.read_exact(&mut b1)?;
            Some(b1[0])
        } else {
            reader.read_exact(&mut b2)?;
            source_offsets.push(i16::from_le_bytes(b2));
            None
        };

        let target_type = target_flags & 0x03;
        let index_is_16bit = (target_flags & 0x40) != 0;
        let offset_is_32bit = (target_flags & 0x10) != 0;

        let target = match target_type {
            0 => {
                let object_num = if index_is_16bit {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2)
                } else {
                    reader.read_exact(&mut b1)?; b1[0] as u16
                };
                // A 16-bit selector fixup (source type 2) names only the
                // object: it has no target offset (IBM's LX description;
                // kStuff reads none for NRSSEG). Before 2026-12-09 two
                // bytes were read for one, misreading what followed.
                let target_offset = if source_type & 0x0F == 0x02 {
                    0
                } else if offset_is_32bit {
                    reader.read_exact(&mut b4)?; u32::from_le_bytes(b4)
                } else {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2) as u32
                };
                FixupTarget::Internal { object_num, target_offset }
            },
            1 => {
                let module_ordinal = if index_is_16bit {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2)
                } else {
                    reader.read_exact(&mut b1)?; b1[0] as u16
                };
                let proc_ordinal = if (target_flags & 0x80) != 0 {
                    reader.read_exact(&mut b1)?; b1[0] as u32
                } else if offset_is_32bit {
                    reader.read_exact(&mut b4)?; u32::from_le_bytes(b4)
                } else {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2) as u32
                };
                FixupTarget::ExternalOrdinal { module_ordinal, proc_ordinal }
            },
            2 => {
                let module_ordinal = if index_is_16bit {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2)
                } else {
                    reader.read_exact(&mut b1)?; b1[0] as u16
                };
                let proc_name_offset = if offset_is_32bit {
                    reader.read_exact(&mut b4)?; u32::from_le_bytes(b4)
                } else {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2) as u32
                };
                FixupTarget::ExternalName { module_ordinal, proc_name_offset }
            },
            3 => {
                let entry_ordinal = if index_is_16bit {
                    reader.read_exact(&mut b2)?; u16::from_le_bytes(b2)
                } else {
                    reader.read_exact(&mut b1)?; b1[0] as u16
                };
                FixupTarget::InternalEntry { entry_ordinal }
            },
            _ => unreachable!(),
        };

        let additive = if (target_flags & 0x04) != 0 {
            if (target_flags & 0x20) != 0 {
                reader.read_exact(&mut b4)?; Some(u32::from_le_bytes(b4))
            } else {
                reader.read_exact(&mut b2)?; Some(u16::from_le_bytes(b2) as u32)
            }
        } else {
            None
        };

        for _ in 0..list_count.unwrap_or(0) {
            reader.read_exact(&mut b2)?;
            source_offsets.push(i16::from_le_bytes(b2));
        }

        Ok(LxFixupRecord {
            source_type,
            target_flags,
            source_offsets,
            target,
            additive,
        })
    }
}

/// The application type of a program module: the bits of the LX module
/// flags that say whether it can run in a PM window ("LX - Linear eXecutable
/// Module Format Description": 100h "Incompatible with PM windowing", 200h
/// "Compatible with PM windowing", 300h "Uses PM windowing API").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppType {
    /// No type given.
    Unspecified,
    /// A VIO program that may only run full screen.
    NotWindowCompatible,
    /// A VIO program that may run full screen or in a window.
    WindowCompatible,
    /// A Presentation Manager program.
    Pm,
}

/// Mask of the application-type bits in the LX module flags.
pub const MODULE_APP_TYPE_MASK: u32 = 0x0000_0300;
pub const MODULE_NOT_WINDOW_COMPAT: u32 = 0x0000_0100;
pub const MODULE_WINDOW_COMPAT: u32 = 0x0000_0200;
pub const MODULE_WINDOW_API: u32 = 0x0000_0300;

impl LxHeader {
    pub const SIGNATURE: [u8; 2] = *b"LX";

    /// The application type in the module flags.
    pub fn app_type(&self) -> AppType {
        match self.module_flags & MODULE_APP_TYPE_MASK {
            MODULE_NOT_WINDOW_COMPAT => AppType::NotWindowCompatible,
            MODULE_WINDOW_COMPAT => AppType::WindowCompatible,
            MODULE_WINDOW_API => AppType::Pm,
            _ => AppType::Unspecified,
        }
    }

    pub fn read<R: Read + Seek>(reader: &mut R, offset: u64) -> io::Result<Self> {
        Self::read_signed(reader, offset, Self::SIGNATURE)
    }

    /// Read a header whose signature must be `signature`: `LX`, or `WE`
    /// for a WE file (ADR-0179), which has the same layout.
    pub fn read_signed<R: Read + Seek>(reader: &mut R, offset: u64, signature: [u8; 2]) -> io::Result<Self> {
        reader.seek(SeekFrom::Start(offset))?;
        let mut header = Self::default();
        
        let mut b1 = [0u8; 1];
        let mut buf2 = [0u8; 2];
        let mut buf4 = [0u8; 4];

        reader.read_exact(&mut header.signature)?;
        if header.signature != signature {
            let what = if header.signature == super::we::WE_SIGNATURE {
                "a WE (Warpine Executable) file, not an LX one"
            } else if header.signature == Self::SIGNATURE {
                "an LX file, not a WE one"
            } else {
                "Invalid LX signature"
            };
            return Err(io::Error::new(io::ErrorKind::InvalidData, what));
        }

        reader.read_exact(&mut b1)?; header.byte_order = b1[0];
        reader.read_exact(&mut b1)?; header.word_order = b1[0];
        
        reader.read_exact(&mut buf4)?; header.format_level = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf2)?; header.cpu_type = u16::from_le_bytes(buf2);
        reader.read_exact(&mut buf2)?; header.os_type = u16::from_le_bytes(buf2);
        reader.read_exact(&mut buf4)?; header.module_version = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.module_flags = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.module_num_pages = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.eip_object = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.eip = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.esp_object = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.esp = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.page_size = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.page_offset_shift = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.fixup_section_size = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.fixup_section_checksum = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.loader_section_size = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.loader_section_checksum = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.object_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.object_count = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.object_page_map_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.object_iter_data_map_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.resource_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.resource_count = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.resident_name_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.entry_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.module_directives_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.module_directives_count = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.fixup_page_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.fixup_record_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.imported_modules_name_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.imported_modules_count = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.import_procedure_name_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.per_page_checksum_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.data_pages_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.num_preload_pages = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.non_resident_name_table_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.non_resident_name_table_length = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.non_resident_name_table_checksum = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.auto_ds_object = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.debug_info_offset = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.debug_info_length = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.num_instance_preload = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.num_instance_demand = u32::from_le_bytes(buf4);
        reader.read_exact(&mut buf4)?; header.heap_size = u32::from_le_bytes(buf4);
        // A header ending at ACh (an older lx-link) has its object table
        // there, not a stack size.
        if header.object_table_offset >= LX_STACK_SIZE_END {
            reader.read_exact(&mut buf4)?; header.stack_size = u32::from_le_bytes(buf4);
        }

        Ok(header)
    }
}

#[cfg(test)]
mod tests {

    /// A source list: the count after the flags, the target and an
    /// additive value next, the offsets last (IBM's LX description); a
    /// record with one source as before, and the next record read from
    /// where the list ended.
    #[test]
    fn a_source_list_follows_the_target() {
        let bytes = [
            0x27, 0x14, 3,          // 32-bit offset, list of 3; internal, additive, 32-bit target offset
            2, 0x78, 0x56, 0x34, 0x12, // object 2, offset 0x12345678
            0x10, 0x00,             // 16-bit additive 0x10
            0x00, 0x01, 0x08, 0x01, 0xF0, 0xFF, // offsets 0x100, 0x108, -16
            0x07, 0x00, 0x04, 0x00, 1, 0x20, 0x00, // one source at 4: object 1, offset 0x20
        ];
        let mut cur = std::io::Cursor::new(&bytes[..]);
        let r = LxFixupRecord::read(&mut cur).unwrap();
        assert_eq!(r.source_offsets, vec![0x100, 0x108, -16]);
        assert!(matches!(r.target, FixupTarget::Internal { object_num: 2, target_offset: 0x1234_5678 }));
        assert_eq!(r.additive, Some(0x10));
        let r = LxFixupRecord::read(&mut cur).unwrap();
        assert_eq!((r.source_offsets, cur.position()), (vec![4], bytes.len() as u64));
        assert!(matches!(r.target, FixupTarget::Internal { object_num: 1, target_offset: 0x20 }));
    }

    /// A 16-bit selector fixup to an object has no target offset (as in
    /// bitwiseworks' LIBCN0.DLL): the next record starts right after the
    /// object number.
    #[test]
    fn a_selector_fixup_has_no_target_offset() {
        let bytes = [0x02, 0x00, 0x0F, 0x00, 3, 0x05, 0x01, 0x1C, 0x00, 1, 0xA3, 0x01];
        let mut cur = std::io::Cursor::new(&bytes[..]);
        let r = LxFixupRecord::read(&mut cur).unwrap();
        assert_eq!(r.source_offsets, vec![15]);
        assert!(matches!(r.target, FixupTarget::Internal { object_num: 3, target_offset: 0 }));
        let r = LxFixupRecord::read(&mut cur).unwrap();
        assert!(matches!(r.target, FixupTarget::ExternalOrdinal { module_ordinal: 1, proc_ordinal: 0x1A3 }));
        assert_eq!(cur.position(), bytes.len() as u64);
    }
    use super::*;
    use std::io::Cursor;

    #[test]
    fn app_type_comes_from_the_module_flags() {
        let with = |flags| LxHeader { module_flags: flags, ..Default::default() }.app_type();
        assert_eq!(with(0), AppType::Unspecified);
        assert_eq!(with(0x0000_0100), AppType::NotWindowCompatible);
        assert_eq!(with(0x0000_0200), AppType::WindowCompatible);
        assert_eq!(with(0x0000_0300), AppType::Pm);
        // Other flag bits (here the library and per-process init bits) are ignored.
        assert_eq!(with(0x0000_8204), AppType::WindowCompatible);
    }

    #[test]
    fn test_read_lx_header_minimal() {
        let mut data = vec![0u8; 196];
        data[0] = b'L';
        data[1] = b'X';
        data[0x08] = 2; // CPU Type 386
        data[0x0A] = 1; // OS Type OS/2
        data[0x1C] = 0x9A; // EIP
        data[0x80] = 0xCC; // Data Pages Offset
        data[0x81] = 0x01;

        let mut cursor = Cursor::new(data);
        let header = LxHeader::read(&mut cursor, 0).expect("Should parse header");

        assert_eq!(header.signature, *b"LX");
        assert_eq!(header.cpu_type, 2);
        assert_eq!(header.os_type, 1);
        assert_eq!(header.eip, 0x9A);
        assert_eq!(header.data_pages_offset, 0x1CC);
        assert_eq!(header.stack_size, 0, "no object table offset: no stack size read");
    }

    /// `STACKSIZE` (ACh) is read when the object table starts after it,
    /// and left 0 when the header ends at ACh (an older lx-link).
    #[test]
    fn the_stack_size_is_read_from_a_full_header() {
        let header_with = |object_table: u32| {
            let mut data = vec![0u8; 196];
            data[..2].copy_from_slice(b"LX");
            data[0x40..0x44].copy_from_slice(&object_table.to_le_bytes());
            data[0xAC..0xB0].copy_from_slice(&0x0001_0000u32.to_le_bytes());
            LxHeader::read(&mut Cursor::new(data), 0).expect("a header").stack_size
        };
        assert_eq!(header_with(0xC4), 0x10000);
        assert_eq!(header_with(LX_STACK_SIZE_END), 0x10000);
        assert_eq!(header_with(0xAC), 0, "the object table, not a stack size");
    }

    #[test]
    fn test_read_resource_entry() {
        let mut data = vec![0u8; 14];
        // type_id = 6 (arbitrary raw value — just tests the parser round-trip)
        data[0] = 6; data[1] = 0;
        // name_id = 42
        data[2] = 42; data[3] = 0;
        // size = 0x100
        data[4] = 0x00; data[5] = 0x01; data[6] = 0x00; data[7] = 0x00;
        // object_num = 2
        data[8] = 2; data[9] = 0;
        // offset = 0x200
        data[10] = 0x00; data[11] = 0x02; data[12] = 0x00; data[13] = 0x00;

        let mut cursor = Cursor::new(data);
        let entry = LxResourceEntry::read(&mut cursor).expect("Should parse resource entry");

        assert_eq!(entry.type_id, 6);
        assert_eq!(entry.name_id, 42);
        assert_eq!(entry.size, 0x100);
        assert_eq!(entry.object_num, 2);
        assert_eq!(entry.offset, 0x200);
    }

    #[test]
    fn test_read_object_table_entry() {
        let mut data = vec![0u8; 24];
        data[0x00] = 0xC4; data[0x01] = 0x05; // Size 0x5C4
        data[0x04] = 0x00; data[0x05] = 0x00; data[0x06] = 0x01; // Base 0x10000
        data[0x08] = 0x05; data[0x09] = 0x20; // Flags 0x2005

        let mut cursor = Cursor::new(data);
        let entry = ObjectTableEntry::read(&mut cursor).expect("Should parse object entry");

        assert_eq!(entry.size, 0x5C4);
        assert_eq!(entry.base_address, 0x10000);
        assert_eq!(entry.flags, 0x2005);
    }
}
