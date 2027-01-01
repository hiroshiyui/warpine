// SPDX-License-Identifier: GPL-3.0-or-later
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

pub mod exepack;
pub mod header;
pub mod we;
use header::{LxHeader, ObjectTableEntry, ObjectPageMapEntry, LxFixupRecord, LxResourceEntry};

/// An exported entry from the LX entry table.
#[derive(Debug, Clone)]
pub struct LxExport {
    pub ordinal: u32,
    pub object_num: u16,
    pub offset: u32,
}

/// The module an import names: a name with the `.DLL` extension (as
/// Open Watcom's import libraries write a DLL linked as `name x.dll`)
/// stands for the module without it, as the OS/2 loader treats it.
pub fn module_name_of(name: &str) -> String {
    let n = name.len();
    if n > 4 && name.is_char_boundary(n - 4) && name[n - 4..].eq_ignore_ascii_case(".DLL") {
        name[..n - 4].to_string()
    } else {
        name.to_string()
    }
}

/// Largest import procedure name table read (a bound on hostile files).
const MAX_IMPORT_PROC_TABLE: u64 = 1 << 20;
/// Sizes of the LX tables' entries on disk (the LX format): an object
/// table entry, an object page map entry, a resource table entry.
const OBJECT_TABLE_ENTRY_SIZE: u64 = 24;
const PAGE_MAP_ENTRY_SIZE: u64 = 8;
const RESOURCE_ENTRY_SIZE: u64 = 14;
/// The last ordinal an LX entry table may give (ordinals are 16-bit).
const MAX_LX_ORDINAL: u32 = 0xFFFF;

/// The module flag of a library, a DLL.
pub const MODULE_LIBRARY: u32 = 0x0000_8000;
/// The kind of module, in the header's flags: 0 is a program.
pub const MODULE_TYPE: u32 = 0x0003_8000;
/// A library in protected memory.
pub const MODULE_PROTECTED_LIBRARY: u32 = 0x0001_8000;
/// Drivers, of a device and of the DOS sessions' virtual ones.
pub const MODULE_PHYSICAL_DRIVER: u32 = 0x0002_0000;
pub const MODULE_VIRTUAL_DRIVER: u32 = 0x0002_8000;
/// The linker found errors: the module is not to be loaded.
pub const MODULE_LINK_ERRORS: u32 = 0x0000_2000;

#[derive(Debug)]
pub struct LxFile {
    pub header: LxHeader,
    pub object_table: Vec<ObjectTableEntry>,
    pub page_map: Vec<ObjectPageMapEntry>,
    pub fixup_page_table: Vec<u32>,
    pub fixup_records_by_page: Vec<Vec<LxFixupRecord>>,
    pub resources: Vec<LxResourceEntry>,
    pub imported_modules: Vec<String>,
    pub import_procedure_names: Vec<u8>,
    pub exports: Vec<LxExport>,
    pub nonresident_names: Vec<(u32, String)>,
    /// Exported names of the resident names table (ordinal, name), the
    /// module's own name (ordinal 0) left out. Open Watcom's linker puts a
    /// DLL's exported names here.
    pub resident_names: Vec<(u32, String)>,
    /// A WE file's extension header (ADR-0179); `None` for an LX file.
    pub we: Option<we::WeExtension>,
}

impl LxFile {
    pub fn open<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let file = File::open(path)?;
        Self::parse(file)
    }

    /// Parse an LX file. A WE file is refused: only [`parse_we`](Self::parse_we),
    /// for Warpine's 64-bit loader, takes one.
    pub fn parse<R: Read + Seek>(reader: R) -> io::Result<Self> {
        Self::parse_signed(reader, header::LxHeader::SIGNATURE)
    }

    /// Parse a WE file (ADR-0179): the LX layout with signature `WE` and
    /// its extension header. An LX file is refused.
    pub fn parse_we<R: Read + Seek>(reader: R) -> io::Result<Self> {
        Self::parse_signed(reader, we::WE_SIGNATURE)
    }

    /// Parse an LX or a WE file, whichever it is (`we` tells them
    /// apart): a DLL, which the loader then holds to its process's width
    /// (ADR-0198).
    pub fn parse_any<R: Read + Seek>(mut reader: R) -> io::Result<Self> {
        let start = reader.stream_position()?;
        let mut head = [0u8; 64];
        let got = reader.by_ref().take(64).read(&mut head)?;
        let at = if got == 64 && head.starts_with(b"MZ") {
            u64::from(u32::from_le_bytes([head[0x3C], head[0x3D], head[0x3E], head[0x3F]]))
        } else {
            0
        };
        let mut signature = [0u8; 2];
        reader.seek(SeekFrom::Start(start.saturating_add(at)))?;
        let is_we = reader.read_exact(&mut signature).is_ok() && signature == we::WE_SIGNATURE;
        reader.seek(SeekFrom::Start(start))?;
        Self::parse_signed(reader, if is_we { we::WE_SIGNATURE } else { header::LxHeader::SIGNATURE })
    }

    fn parse_signed<R: Read + Seek>(mut reader: R, signature: [u8; 2]) -> io::Result<Self> {
        // 1. The LX header: where the MZ stub's e_lfanew (0x3C) points, or
        // at the start of a file without a stub (bitwiseworks' LIBCN0.DLL
        // and others; the LX description allows both).
        let mut head = Vec::with_capacity(64);
        reader.by_ref().take(64).read_to_end(&mut head)?;
        let lx_offset = match head.get(..2) {
            Some(b"MZ") if head.len() == 64 => u32::from_le_bytes([head[0x3C], head[0x3D], head[0x3E], head[0x3F]]) as u64,
            Some(b"LX") | Some(b"WE") => 0,
            _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "neither an MZ stub nor an LX header")),
        };


        // The file's length bounds every table a header count sizes: the
        // capacity reserved for a count is at most the entries the file
        // could hold, so a hostile header cannot ask for gigabytes.
        let file_len = reader.seek(SeekFrom::End(0))?;
        let capacity = |count: u32, entry_size: u64| -> usize {
            (u64::from(count)).min(file_len / entry_size.max(1)) as usize
        };

        // 3. Read LX Header
        let header = LxHeader::read_signed(&mut reader, lx_offset, signature)?;

        // Validate header fields to prevent resource exhaustion from malformed inputs
        const MAX_OBJECTS: u32 = 1024;
        const MAX_PAGES: u32 = 65536; // 256MB at 4KB pages
        if header.object_count > MAX_OBJECTS {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("Object count {} exceeds maximum {}", header.object_count, MAX_OBJECTS)));
        }
        if header.module_num_pages > MAX_PAGES {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("Page count {} exceeds maximum {}", header.module_num_pages, MAX_PAGES)));
        }
        if header.page_offset_shift >= 32 {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("Invalid page_offset_shift: {}", header.page_offset_shift)));
        }
        if header.eip_object > 0 && header.eip_object > header.object_count {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("eip_object {} exceeds object_count {}", header.eip_object, header.object_count)));
        }
        if header.esp_object > 0 && header.esp_object > header.object_count {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("esp_object {} exceeds object_count {}", header.esp_object, header.object_count)));
        }

        // A WE file's extension, at the offset its header's reserved word
        // gives (ADR-0179).
        let we = if signature == we::WE_SIGNATURE {
            if header.object_table_offset < we::WE_EXTENSION_FIELD + 4 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "WE header too short for its extension"));
            }
            reader.seek(SeekFrom::Start(lx_offset + u64::from(we::WE_EXTENSION_FIELD)))?;
            let mut field = [0u8; 4];
            reader.read_exact(&mut field)?;
            let at = u32::from_le_bytes(field);
            if at == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "WE header without its extension"));
            }
            Some(we::WeExtension::read(&mut reader, lx_offset + u64::from(at), header.object_count)?)
        } else {
            None
        };

        // 4. Read Object Table
        let object_table_start = lx_offset + header.object_table_offset as u64;
        reader.seek(SeekFrom::Start(object_table_start))?;

        let mut object_table = Vec::with_capacity(capacity(header.object_count, OBJECT_TABLE_ENTRY_SIZE));
        for _ in 0..header.object_count {
            object_table.push(ObjectTableEntry::read(&mut reader)?);
        }

        // A WE program's unwind object (ADR-0179 decision 6): read-only
        // and not executable, so the tables an unwinder trusts cannot be
        // changed and are never run.
        const OBJECT_WRITE: u32 = 0x0002;
        const OBJECT_EXECUTE: u32 = 0x0004;
        if let Some(ext) = &we && ext.unwind_object != 0 {
            let flags = object_table.get(ext.unwind_object as usize - 1).map_or(OBJECT_WRITE, |o| o.flags);
            if flags & (OBJECT_WRITE | OBJECT_EXECUTE) != 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a WE unwind object that is writable or executable"));
            }
        }
        // So is the first contents of its thread-local block, which every
        // new thread gets a copy of (ADR-0248).
        if let Some(ext) = &we && ext.tls_object != 0 {
            let o = object_table.get(ext.tls_object as usize - 1);
            if o.is_none_or(|o| o.flags & (OBJECT_WRITE | OBJECT_EXECUTE) != 0) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a WE thread-local object that is writable or executable"));
            }
        }

        // 5. Read Object Page Map
        let page_map_start = lx_offset + header.object_page_map_offset as u64;
        reader.seek(SeekFrom::Start(page_map_start))?;

        let mut page_map = Vec::with_capacity(capacity(header.module_num_pages, PAGE_MAP_ENTRY_SIZE));
        for _ in 0..header.module_num_pages {
            page_map.push(ObjectPageMapEntry::read(&mut reader)?);
        }

        // 5b. Read Resource Table
        const MAX_RESOURCES: u32 = 4096;
        if header.resource_count > MAX_RESOURCES {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("Resource count {} exceeds maximum {}", header.resource_count, MAX_RESOURCES)));
        }
        let mut resources = Vec::with_capacity(capacity(header.resource_count, RESOURCE_ENTRY_SIZE));
        if header.resource_count > 0 && header.resource_table_offset > 0 {
            let resource_table_start = lx_offset + header.resource_table_offset as u64;
            reader.seek(SeekFrom::Start(resource_table_start))?;
            for _ in 0..header.resource_count {
                resources.push(LxResourceEntry::read(&mut reader)?);
            }
        }

        // 6. Read Fixup Page Table
        let fixup_page_table_start = lx_offset + header.fixup_page_table_offset as u64;
        reader.seek(SeekFrom::Start(fixup_page_table_start))?;
        
        let num_fixup_pages = header.module_num_pages + 1;
        let mut fixup_page_table = Vec::with_capacity(capacity(num_fixup_pages, 4));
        let mut buf4 = [0u8; 4];
        for _ in 0..num_fixup_pages {
            reader.read_exact(&mut buf4)?;
            fixup_page_table.push(u32::from_le_bytes(buf4));
        }

        // 7. Read Fixup Records by Page
        let fixup_record_table_start = lx_offset + header.fixup_record_table_offset as u64;
        let mut fixup_records_by_page = Vec::with_capacity(capacity(header.module_num_pages, 4));
        
        // Each page's records follow the last page's: a table going back
        // would have pages read the same records again, as many times as
        // there are pages (code review 2026-12-06: tens of GB from a 1 MB
        // file).
        if fixup_page_table.windows(2).any(|w| w[1] < w[0]) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "fixup page table out of order"));
        }
        for i in 0..header.module_num_pages as usize {
            let start_offset = fixup_page_table[i] as u64;
            let end_offset = fixup_page_table[i+1] as u64;
            let mut page_records = Vec::new();
            
            if end_offset > start_offset {
                reader.seek(SeekFrom::Start(fixup_record_table_start + start_offset))?;
                while reader.stream_position()? < fixup_record_table_start + end_offset {
                    page_records.push(LxFixupRecord::read(&mut reader)?);
                }
            }
            fixup_records_by_page.push(page_records);
        }

        // 8. Read Import Module Name Table
        let import_module_table_start = lx_offset + header.imported_modules_name_table_offset as u64;
        reader.seek(SeekFrom::Start(import_module_table_start))?;
        
        // Each name takes at least its length byte.
        let mut imported_modules = Vec::with_capacity(capacity(header.imported_modules_count, 1));
        for _ in 0..header.imported_modules_count {
            let mut len_buf = [0u8; 1];
            reader.read_exact(&mut len_buf)?;
            let len = len_buf[0] as usize;
            let mut name_buf = vec![0u8; len];
            reader.read_exact(&mut name_buf)?;
            imported_modules.push(module_name_of(&String::from_utf8_lossy(&name_buf)));
        }

        // 9. Read Import Procedure Name Table
        let import_proc_table_start = lx_offset + header.import_procedure_name_table_offset as u64;

        let mut import_procedure_names = Vec::new();
        if header.import_procedure_name_table_offset > 0 {
            reader.seek(SeekFrom::Start(import_proc_table_start))?;
            // The table is the last part of the fixup section, which starts
            // at the fixup page table (not of the loader section).
            let fixup_end = lx_offset + header.fixup_page_table_offset as u64 + header.fixup_section_size as u64;
            let remaining = fixup_end.saturating_sub(import_proc_table_start).min(MAX_IMPORT_PROC_TABLE);
            if remaining > 0 {
                let mut table_data = vec![0u8; remaining as usize];
                reader.read_exact(&mut table_data)?;
                import_procedure_names = table_data;
            }
        }

        // 10. Parse Entry Table (ordinal → object + offset)
        let mut exports = Vec::new();
        if header.entry_table_offset > 0 {
            let entry_table_start = lx_offset + header.entry_table_offset as u64;
            reader.seek(SeekFrom::Start(entry_table_start))?;
            let mut ordinal = 1u32;
            loop {
                // Ordinals are 16-bit: a table past the last one is
                // damaged (code review 2026-12-06: the count overflowed).
                if ordinal > MAX_LX_ORDINAL + 1 {
                    return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "entry table past ordinal 65535"));
                }
                let mut b1 = [0u8; 1];
                if reader.read_exact(&mut b1).is_err() { break; }
                let count = b1[0];
                if count == 0 { break; }

                let mut b2 = [0u8; 1];
                reader.read_exact(&mut b2)?;
                let bundle_type = b2[0];

                match bundle_type {
                    0 => {
                        // EMPTY — skip `count` ordinal slots
                        ordinal += count as u32;
                    }
                    3 => {
                        // ENTRY32 — object_num then count×(flags:u8 + offset:u32)
                        let mut obj_buf = [0u8; 2];
                        reader.read_exact(&mut obj_buf)?;
                        let object_num = u16::from_le_bytes(obj_buf);
                        for _ in 0..count {
                            let mut entry_buf = [0u8; 5]; // flags(1) + offset(4)
                            reader.read_exact(&mut entry_buf)?;
                            let offset = u32::from_le_bytes([entry_buf[1], entry_buf[2], entry_buf[3], entry_buf[4]]);
                            exports.push(LxExport { ordinal, object_num, offset });
                            ordinal += 1;
                        }
                    }
                    1 | 2 => {
                        // ENTRY16 — object_num then count×(flags:u8 +
                        // offset:u16); CALLGATE — the same and a gate
                        // selector (u16) the loader fills (a 16-bit
                        // object's entries, for 16-bit callers).
                        let mut obj_buf = [0u8; 2];
                        reader.read_exact(&mut obj_buf)?;
                        let object_num = u16::from_le_bytes(obj_buf);
                        let mut entry_buf = [0u8; 5];
                        let len = if bundle_type == 1 { 3 } else { 5 };
                        for _ in 0..count {
                            reader.read_exact(&mut entry_buf[..len])?;
                            let offset = u32::from(u16::from_le_bytes([entry_buf[1], entry_buf[2]]));
                            exports.push(LxExport { ordinal, object_num, offset });
                            ordinal += 1;
                        }
                    }
                    4 => {
                        // FORWARDER — a reserved word, then count×(flags:u8
                        // + module ordinal:u16 + offset or ordinal:u32).
                        // Not resolved (their ordinals have no export), but
                        // the entries after them are read (code review
                        // 2026-12-04: the table stopped here).
                        let mut skip = [0u8; 2 + 7 * 255];
                        reader.read_exact(&mut skip[..2 + 7 * usize::from(count)])?;
                        ordinal += u32::from(count);
                    }
                    _ => {
                        // Unknown bundle type — stop parsing
                        break;
                    }
                }
            }
        }

        // 11. Parse Non-Resident Names Table (absolute file offset, not relative to LX header)
        let mut nonresident_names = Vec::new();
        if header.non_resident_name_table_offset > 0 && header.non_resident_name_table_length > 0 {
            reader.seek(SeekFrom::Start(header.non_resident_name_table_offset as u64))?;
            nonresident_names = read_name_table(&mut reader, header.non_resident_name_table_length as usize)?;
        }
        // 12. The Resident Names Table (relative to the LX header), up to the
        // entry table that follows it.
        let mut resident_names = Vec::new();
        if header.resident_name_table_offset > 0 {
            let limit = header.entry_table_offset.checked_sub(header.resident_name_table_offset)
                .filter(|&n| n > 0).map_or(MAX_NAME_TABLE, |n| (n as usize).min(MAX_NAME_TABLE));
            reader.seek(SeekFrom::Start(lx_offset + header.resident_name_table_offset as u64))?;
            resident_names = read_name_table(&mut reader, limit)?;
            resident_names.retain(|&(ordinal, _)| ordinal != 0);
        }

        Ok(LxFile {
            header,
            object_table,
            page_map,
            fixup_page_table,
            fixup_records_by_page,
            resources,
            imported_modules,
            import_procedure_names,
            exports,
            nonresident_names,
            resident_names,
            we,
        })
    }

    /// The resource of type `type_id` with the lowest id (a program's icon
    /// is its first `RT_POINTER`, ADR-0196 addendum), if it has one.
    pub fn first_resource(&self, type_id: u16) -> Option<&LxResourceEntry> {
        self.resources.iter().filter(|r| r.type_id == type_id).min_by_key(|r| r.name_id)
    }

    /// The resource of type `type_id` and id `name_id`, if the module has
    /// one (`WrpLoadModuleIcon`, round six).
    pub fn resource(&self, type_id: u16, name_id: u16) -> Option<&LxResourceEntry> {
        self.resources.iter().find(|r| r.type_id == type_id && r.name_id == name_id)
    }

    /// The bytes of resource `res` of this module, read from `file` (the
    /// whole module file this was parsed from), at most
    /// [`MAX_RESOURCE_BYTES`]: its object's pages as stored, zero-filled or
    /// expanded (EXEPACK). `None` for any offset, size or page the file
    /// does not hold whole; no input makes it panic (fuzzed as
    /// `lx_resources`).
    pub fn resource_bytes(&self, file: &[u8], res: &LxResourceEntry) -> Option<Vec<u8>> {
        let page_size = u64::from(self.header.page_size);
        if res.size as usize > MAX_RESOURCE_BYTES || page_size != u64::from(LX_PAGE_SIZE) {
            return None;
        }
        let object = self.object_table.get(usize::from(res.object_num).checked_sub(1)?)?;
        let (start, len) = (u64::from(res.offset), u64::from(res.size));
        let end = start.checked_add(len)?;
        if end > u64::from(object.size).max(u64::from(object.page_count) * page_size) { return None; }
        let mut out = Vec::with_capacity(res.size as usize);
        let mut pos = start;
        while pos < end {
            let page_index = pos / page_size;
            if page_index >= u64::from(object.page_count) { return None; }
            let in_page = (pos % page_size) as usize;
            let take = ((page_size - in_page as u64).min(end - pos)) as usize;
            let map_index = (u64::from(object.page_map_index)).checked_sub(1)?.checked_add(page_index)?;
            let pm = self.page_map.get(usize::try_from(map_index).ok()?)?;
            let page = self.page_bytes(file, pm)?;
            out.extend_from_slice(page.get(in_page..in_page + take)?);
            pos += take as u64;
        }
        Some(out)
    }

    /// Page `pm` of this module whole ([`LX_PAGE_SIZE`] bytes): stored
    /// (zeros past its data), zeros, or expanded; `None` past the file.
    fn page_bytes(&self, file: &[u8], pm: &ObjectPageMapEntry) -> Option<Vec<u8>> {
        let mut page = vec![0u8; LX_PAGE_SIZE as usize];
        if pm.data_size == 0 { return matches!(pm.flags, header::PAGE_LEGAL | header::PAGE_ZEROED | header::PAGE_INVALID).then_some(page); }
        let shift = self.header.page_offset_shift;
        if shift > 31 { return None; }
        let at = u64::from(self.header.data_pages_offset).checked_add(u64::from(pm.data_offset) << shift)?;
        let at = usize::try_from(at).ok()?;
        let data = file.get(at..at.checked_add(usize::from(pm.data_size))?)?;
        match pm.flags {
            header::PAGE_LEGAL => {
                let n = data.len().min(page.len());
                page[..n].copy_from_slice(&data[..n]);
            }
            header::PAGE_ZEROED | header::PAGE_INVALID => {}
            header::PAGE_ITERATED => exepack::unpack_iterated(data, &mut page).ok()?,
            header::PAGE_COMPRESSED => exepack::unpack_compressed(data, &mut page).ok()?,
            _ => return None,
        }
        Some(page)
    }

    pub fn get_proc_name(&self, offset: u32) -> Option<String> {
        let offset = offset as usize;
        if offset >= self.import_procedure_names.len() {
            return None;
        }
        let len = self.import_procedure_names[offset] as usize;
        if offset + 1 + len > self.import_procedure_names.len() {
            return None;
        }
        let name_bytes = &self.import_procedure_names[offset + 1 .. offset + 1 + len];
        Some(String::from_utf8_lossy(name_bytes).into_owned())
    }
}

/// Most bytes of a names table read.
const MAX_NAME_TABLE: usize = 1 << 20;
/// The largest resource [`LxFile::resource_bytes`] reads (Warpine's own
/// bound: icons and the like are far smaller).
pub const MAX_RESOURCE_BYTES: usize = 1 << 20;
/// The page size of LX modules (IBM's LX description: 4096 on x86).
pub const LX_PAGE_SIZE: u32 = 4096;

/// A names table (resident or non-resident): entries of a length byte,
/// the name and a 16-bit ordinal, ended by a zero length, the end of the
/// file or `limit` bytes (at most [`MAX_NAME_TABLE`]).
fn read_name_table<R: Read>(reader: &mut R, limit: usize) -> io::Result<Vec<(u32, String)>> {
    let mut names = Vec::new();
    let mut used = 0usize;
    let limit = limit.min(MAX_NAME_TABLE);
    loop {
        let mut lb = [0u8; 1];
        if used >= limit || reader.read_exact(&mut lb).is_err() { break; }
        let len = lb[0] as usize;
        if len == 0 || used + 1 + len + 2 > limit { break; }
        let mut entry = vec![0u8; len + 2];
        if reader.read_exact(&mut entry).is_err() { break; }
        used += 1 + len + 2;
        let ordinal = u16::from_le_bytes([entry[len], entry[len + 1]]) as u32;
        names.push((ordinal, String::from_utf8_lossy(&entry[..len]).into_owned()));
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module of one object of two pages for `resource_bytes`: the first
    /// stored, the second zeros; its data pages at 0x200.
    fn two_page_module() -> (LxFile, Vec<u8>) {
        let mut file = vec![0u8; 0x200 + 4096];
        for (k, b) in file[0x200..].iter_mut().enumerate() { *b = (k % 251) as u8; }
        let lx = LxFile {
            header: LxHeader { page_size: 4096, data_pages_offset: 0x200, ..Default::default() },
            object_table: vec![ObjectTableEntry { size: 8192, page_map_index: 1, page_count: 2, ..Default::default() }],
            page_map: vec![
                ObjectPageMapEntry { data_offset: 0, data_size: 4096, flags: header::PAGE_LEGAL },
                ObjectPageMapEntry { data_offset: 0, data_size: 0, flags: header::PAGE_ZEROED },
            ],
            fixup_page_table: Vec::new(), fixup_records_by_page: Vec::new(),
            resources: vec![
                LxResourceEntry { type_id: header::RT_POINTER, name_id: 9, size: 16, object_num: 1, offset: 4090 },
                LxResourceEntry { type_id: header::RT_POINTER, name_id: 2, size: 4, object_num: 1, offset: 10 },
                LxResourceEntry { type_id: header::RT_BITMAP, name_id: 1, size: 4, object_num: 1, offset: 0 },
            ],
            imported_modules: Vec::new(), import_procedure_names: Vec::new(), exports: Vec::new(),
            nonresident_names: Vec::new(), resident_names: Vec::new(), we: None,
        };
        (lx, file)
    }

    /// ADR-0196 addendum: a resource read across its object's pages, a
    /// stored one and one of zeros; the lowest id of a type first; junk
    /// refused, never a panic.
    #[test]
    fn resources_are_read_across_pages_and_junk_is_refused() {
        let (lx, file) = two_page_module();
        assert_eq!(lx.first_resource(header::RT_POINTER).map(|r| r.name_id), Some(2), "the lowest id");
        assert_eq!(lx.resource_bytes(&file, &lx.resources[1]), Some(vec![10, 11, 12, 13]));
        let across = lx.resource_bytes(&file, &lx.resources[0]).expect("across two pages");
        let tail: Vec<u8> = (4090..4096).map(|k| (k % 251) as u8).collect();
        assert_eq!(&across[..6], tail.as_slice());
        assert_eq!(&across[6..], &[0u8; 10], "the zeroed page");
        let bad = |r: LxResourceEntry| lx.resource_bytes(&file, &r);
        assert_eq!(bad(LxResourceEntry { object_num: 0, ..lx.resources[1].clone() }), None, "no object 0");
        assert_eq!(bad(LxResourceEntry { object_num: 7, ..lx.resources[1].clone() }), None, "no such object");
        assert_eq!(bad(LxResourceEntry { offset: 8190, size: 4, ..lx.resources[1].clone() }), None, "past the object");
        assert_eq!(bad(LxResourceEntry { offset: u32::MAX, size: u32::MAX, ..lx.resources[1].clone() }), None);
        assert_eq!(bad(LxResourceEntry { size: (MAX_RESOURCE_BYTES + 1) as u32, ..lx.resources[1].clone() }), None, "too large");
        assert_eq!(lx.resource_bytes(&file[..0x300], &lx.resources[1]), None, "the page past the file");
        let mut odd = two_page_module().0;
        odd.header.page_size = 512;
        assert_eq!(odd.resource_bytes(&file, &odd.resources[1]), None, "another page size");
    }

    /// A program Open Watcom built (when the sample is): its first
    /// RT_POINTER resource read from the file is an icon the pointer
    /// decoder takes.
    #[test]
    fn a_built_programs_icon_is_read_from_its_resources() {
        let path = std::path::Path::new("samples/pm_hidpi_test/pm_hidpi_test.exe");
        let Ok(file) = std::fs::read(path) else { eprintln!("skipping: {} not built", path.display()); return };
        let lx = LxFile::parse(std::io::Cursor::new(&file)).expect("an LX program");
        let res = lx.first_resource(header::RT_POINTER).expect("its icon");
        let bytes = lx.resource_bytes(&file, res).expect("read whole");
        let set = crate::loader::pointer_codec::decode_pointer_set(&bytes).expect("an icon");
        assert_eq!((set.image.width, set.image.height), (32, 32));
    }

    /// Imports by name: the import procedure name table lies in the fixup
    /// section (som_test's programs import SOM.DLL by name; skipped when the
    /// sample is not built).
    #[test]
    fn imports_by_name_read_their_names() {
        let path = "samples/som_test/hello.exe";
        if !std::path::Path::new(path).exists() { return; }
        let lx = LxFile::open(path).expect("parse");
        let names: Vec<String> = lx.fixup_records_by_page.iter().flatten().filter_map(|r| match r.target {
            crate::lx::header::FixupTarget::ExternalName { proc_name_offset, .. } => lx.get_proc_name(proc_name_offset),
            _ => None,
        }).collect();
        assert!(names.iter().any(|n| n == "somResolve"), "{names:?}");
        assert!(names.iter().any(|n| n == "SOMObjectClassData"), "{names:?}");
        assert!(lx.imported_modules.iter().any(|m| m == "SOM"));
    }

    use std::io::Cursor;

    #[test]
    fn an_imported_module_name_loses_its_dll_extension() {
        assert_eq!(module_name_of("COURSE.DLL"), "COURSE");
        assert_eq!(module_name_of("course.dll"), "course");
        assert_eq!(module_name_of("DOSCALLS"), "DOSCALLS");
        assert_eq!(module_name_of(".DLL"), ".DLL", "nothing before it");
        assert_eq!(module_name_of("MY.DLLX"), "MY.DLLX");
    }

    #[test]
    fn test_parse_invalid_mz() {
        let data = vec![0u8; 64];
        let cursor = Cursor::new(data);
        let res = LxFile::parse(cursor);
        assert!(res.is_err());
    }

    #[test]
    fn test_parse_mz_points_to_lx() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80; // LX at 0x80
        
        // LX Header at 0x80
        data[0x80] = b'L'; data[0x81] = b'X';
        
        let cursor = Cursor::new(data);
        let res = LxFile::parse(cursor);
        // It will fail because object tables etc are missing, 
        // but it should at least get past MZ check
        assert!(res.is_ok() || !res.unwrap_err().to_string().contains("Invalid LX signature"));
    }

    /// A WE file (ADR-0179) is the LX layout with signature `WE` and an
    /// extension header its reserved word points to: `parse_we` reads it
    /// and its extension, `parse` refuses it, and `parse_we` refuses an LX
    /// file and a WE header without a valid extension.
    #[test]
    fn a_we_file_is_read_only_as_one() {
        use super::we::{WeExtension, WE_EXTENSION_FIELD};
        let ext = WeExtension { cpu_level: 2, stack_reserve: 0x40000, stack_commit: 0x4000, ..Default::default() };
        let file = |sig: &[u8; 2], ext_at: u32| {
            let mut data = vec![0u8; 1024];
            data[0] = b'M'; data[1] = b'Z';
            data[0x3C] = 0x80;
            data[0x80..0x82].copy_from_slice(sig);
            data[0x80 + 0x40..0x80 + 0x44].copy_from_slice(&0xC4u32.to_le_bytes()); // the object table after the header
            let field = 0x80 + WE_EXTENSION_FIELD as usize;
            data[field..field + 4].copy_from_slice(&ext_at.to_le_bytes());
            data[0x80 + 0x200..0x80 + 0x228].copy_from_slice(&ext.to_bytes());
            data
        };
        let we = LxFile::parse_we(Cursor::new(file(b"WE", 0x200))).expect("a WE file");
        assert_eq!(we.we, Some(ext));
        let err = LxFile::parse(Cursor::new(file(b"WE", 0x200))).expect_err("not for the LX loader");
        assert!(err.to_string().contains("WE"), "{err}");
        assert!(LxFile::parse(Cursor::new(file(b"LX", 0))).expect("an LX file").we.is_none());
        assert!(LxFile::parse_we(Cursor::new(file(b"LX", 0x200))).is_err(), "an LX file is not a WE one");
        assert!(LxFile::parse_we(Cursor::new(file(b"WE", 0))).is_err(), "no extension");
        assert!(LxFile::parse_we(Cursor::new(file(b"WE", 0x204))).is_err(), "a damaged extension");
        // A DLL of either width (ADR-0198): `parse_any` tells them apart.
        assert_eq!(LxFile::parse_any(Cursor::new(file(b"WE", 0x200))).expect("a WE file").we, Some(ext));
        assert!(LxFile::parse_any(Cursor::new(file(b"LX", 0))).expect("an LX file").we.is_none());
        let mut stubless = file(b"WE", 0x200).split_off(0x80);
        stubless.truncate(0x300);
        assert!(LxFile::parse_any(Cursor::new(stubless)).expect("without a stub").we.is_some());
        assert!(LxFile::parse_any(Cursor::new(file(b"WE", 0x204))).is_err(), "a damaged extension");
        assert!(LxFile::parse_any(Cursor::new(vec![0u8; 16])).is_err(), "neither");
    }

    /// A WE program's unwind object (ADR-0179 decision 6) must be read-only
    /// and not executable: a writable or executable one is refused.
    #[test]
    fn a_we_unwind_object_is_read_only() {
        use super::we::{WeExtension, WE_EXTENSION_FIELD};
        let file = |flags: u32| {
            let ext = WeExtension { stack_reserve: 0x10000, stack_commit: 0x1000, unwind_object: 1, ..Default::default() };
            let mut data = vec![0u8; 1024];
            data[0] = b'M'; data[1] = b'Z';
            data[0x3C] = 0x80;
            data[0x80..0x82].copy_from_slice(b"WE");
            data[0x80 + 0x40..0x80 + 0x44].copy_from_slice(&0xC4u32.to_le_bytes());
            data[0x80 + 0x44..0x80 + 0x48].copy_from_slice(&1u32.to_le_bytes()); // one object
            let field = 0x80 + WE_EXTENSION_FIELD as usize;
            data[field..field + 4].copy_from_slice(&0x200u32.to_le_bytes());
            data[0x80 + 0x200..0x80 + 0x228].copy_from_slice(&ext.to_bytes());
            data[0x80 + 0xC4 + 8..0x80 + 0xC4 + 12].copy_from_slice(&flags.to_le_bytes());
            data
        };
        assert!(LxFile::parse_we(Cursor::new(file(0x0001 | 0x2000))).is_ok(), "read-only");
        assert!(LxFile::parse_we(Cursor::new(file(0x0001 | 0x0002))).is_err(), "writable");
        assert!(LxFile::parse_we(Cursor::new(file(0x0001 | 0x0004))).is_err(), "executable");
    }

    /// ENTRY16 and CALLGATE bundles carry their object number, as ENTRY32
    /// ones do (ADR-0138: they were skipped without it, misreading what
    /// followed).
    #[test]
    fn sixteen_bit_entry_bundles_are_read() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        // The entry table at LX + 0x100.
        data[0x80 + 0x5C..0x80 + 0x60].copy_from_slice(&0x100u32.to_le_bytes());
        let table: &[u8] = &[
            2, 1, 3, 0, 0x01, 0x10, 0x00, 0x01, 0x20, 0x00,  // ENTRY16: object 3, offsets 0x10, 0x20
            1, 2, 2, 0, 0x01, 0x30, 0x00, 0x00, 0x00,        // CALLGATE: object 2, offset 0x30
            1, 3, 1, 0, 0x01, 0x40, 0x00, 0x00, 0x00,        // ENTRY32: object 1, offset 0x40
            0,
        ];
        data[0x180..0x180 + table.len()].copy_from_slice(table);
        // The same module without its MZ stub (as bitwiseworks' LIBCN0.DLL
        // is): its tables are where they were, relative to its header.
        let stubless = data[0x80..].to_vec();
        let lx = LxFile::parse(Cursor::new(data)).expect("parse");
        let got: Vec<(u32, u16, u32)> = lx.exports.iter().map(|e| (e.ordinal, e.object_num, e.offset)).collect();
        assert_eq!(got, vec![(1, 3, 0x10), (2, 3, 0x20), (3, 2, 0x30), (4, 1, 0x40)]);
        let lx = LxFile::parse(Cursor::new(stubless)).expect("parse without a stub");
        assert_eq!(lx.exports.len(), 4);
        assert!(LxFile::parse(Cursor::new(b"NE".to_vec())).is_err() && LxFile::parse(Cursor::new(b"MZ".to_vec())).is_err());
    }

    /// Code review 2026-12-04: a forwarder bundle's ordinals are skipped
    /// and the entries after it still read.
    #[test]
    fn entries_after_a_forwarder_bundle_are_read() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        data[0x80 + 0x5C..0x80 + 0x60].copy_from_slice(&0x100u32.to_le_bytes());
        let table: &[u8] = &[
            2, 4, 0, 0,                                      // FORWARDER, reserved word
            0, 1, 0, 0x10, 0, 0, 0,                          //   module 1, offset 0x10
            0, 1, 0, 0x20, 0, 0, 0,                          //   module 1, offset 0x20
            1, 3, 1, 0, 0x01, 0x40, 0x00, 0x00, 0x00,        // ENTRY32: object 1, offset 0x40
            0,
        ];
        data[0x180..0x180 + table.len()].copy_from_slice(table);
        let lx = LxFile::parse(Cursor::new(data)).expect("parse");
        let got: Vec<(u32, u16, u32)> = lx.exports.iter().map(|e| (e.ordinal, e.object_num, e.offset)).collect();
        assert_eq!(got, vec![(3, 1, 0x40)]);
    }

    /// Code review 2026-12-06: an entry table of empty bundles running
    /// past ordinal 65535 is refused (the counter overflowed).
    #[test]
    fn an_entry_table_past_the_last_ordinal_is_refused() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        data[0x80 + 0x5C..0x80 + 0x60].copy_from_slice(&0x100u32.to_le_bytes());
        for i in 0..258 { data[0x180 + 2 * i] = 255; } // empty bundles of 255
        let res = LxFile::parse(Cursor::new(data));
        assert!(res.unwrap_err().to_string().contains("ordinal 65535"));
    }

    /// Code review 2026-12-06: a fixup page table going back would have
    /// pages read the same records again; it is refused.
    #[test]
    fn a_fixup_page_table_out_of_order_is_refused() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        data[0x80 + 0x14..0x80 + 0x18].copy_from_slice(&2u32.to_le_bytes()); // two pages
        data[0x80 + 0x68..0x80 + 0x6C].copy_from_slice(&0x200u32.to_le_bytes()); // fixup page table
        data[0x80 + 0x6C..0x80 + 0x70].copy_from_slice(&0x220u32.to_le_bytes()); // fixup records
        for (i, v) in [8u32, 0, 8].iter().enumerate() {
            data[0x280 + 4 * i..0x284 + 4 * i].copy_from_slice(&v.to_le_bytes());
        }
        let res = LxFile::parse(Cursor::new(data));
        assert!(res.unwrap_err().to_string().contains("out of order"));
    }

    #[test]
    fn test_reject_excessive_object_count() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        // Set object_count to 2000 (exceeds MAX_OBJECTS=1024)
        let count: u32 = 2000;
        data[0x80 + 0x44..0x80 + 0x48].copy_from_slice(&count.to_le_bytes());
        let cursor = Cursor::new(data);
        let res = LxFile::parse(cursor);
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("Object count"));
    }

    #[test]
    fn test_reject_excessive_page_count() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        // Set module_num_pages to 100000 (exceeds MAX_PAGES=65536)
        let pages: u32 = 100000;
        data[0x80 + 0x14..0x80 + 0x18].copy_from_slice(&pages.to_le_bytes());
        let cursor = Cursor::new(data);
        let res = LxFile::parse(cursor);
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("Page count"));
    }

    /// Found by fuzzing (fuzz/, lx_parse): a header claiming four billion
    /// imported modules made the parser reserve about 100 GB. Capacities
    /// are bounded by what the file could hold; the parse then fails at the
    /// end of the file.
    #[test]
    fn a_huge_import_count_reserves_nothing_beyond_the_file() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        data[0x80 + 0x74..0x80 + 0x78].copy_from_slice(&u32::MAX.to_le_bytes());
        let res = LxFile::parse(Cursor::new(data));
        assert_eq!(res.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn test_reject_invalid_page_offset_shift() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        // Set page_offset_shift to 32 (invalid)
        let shift: u32 = 32;
        data[0x80 + 0x2C..0x80 + 0x30].copy_from_slice(&shift.to_le_bytes());
        let cursor = Cursor::new(data);
        let res = LxFile::parse(cursor);
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("page_offset_shift"));
    }

    #[test]
    fn test_reject_invalid_eip_object() {
        let mut data = vec![0u8; 1024];
        data[0] = b'M'; data[1] = b'Z';
        data[0x3C] = 0x80;
        data[0x80] = b'L'; data[0x81] = b'X';
        // object_count = 2, eip_object = 5
        let count: u32 = 2;
        data[0x80 + 0x44..0x80 + 0x48].copy_from_slice(&count.to_le_bytes());
        let eip_obj: u32 = 5;
        data[0x80 + 0x18..0x80 + 0x1C].copy_from_slice(&eip_obj.to_le_bytes());
        let cursor = Cursor::new(data);
        let res = LxFile::parse(cursor);
        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("eip_object"));
    }

    #[test]
    fn test_parse_actual_hello_exe() {
        let path = Path::new("samples/hello/hello.exe");
        if !path.exists() {
            println!("Skipping actual file test (hello.exe not found)");
            return;
        }
        let res = LxFile::open(path);
        assert!(res.is_ok(), "Failed to parse actual hello.exe: {:?}", res.err());
        let lx = res.unwrap();
        assert_eq!(lx.header.signature, *b"LX");
        assert!(!lx.object_table.is_empty());
    }

    #[test]
    fn test_parse_entry_table_and_nonresident_names() {
        // samples/dll_noinit/noinit.dll (built with the Open Watcom
        // samples) — only run if present
        let path = "samples/dll_noinit/noinit.dll";
        if !std::path::Path::new(path).exists() { return; }
        let lx = LxFile::open(path).expect("parse noinit.dll");
        // Entry table: 3 exports in object 1
        assert_eq!(lx.exports.len(), 3, "expected 3 exports");
        assert!(lx.exports.iter().all(|e| e.object_num == 1), "all in object 1");
        assert!(lx.exports.iter().enumerate().all(|(i, e)| e.ordinal == (i + 1) as u32), "ordinals 1..3");
        // Non-resident names: the two exported by ordinal only.
        let nonresident: Vec<&str> = lx.nonresident_names.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(nonresident, ["NoInitAdd", "NoInitTwice"]);
        assert!(lx.resident_names.iter().any(|(o, n)| *o == 3 && n == "NoInitAnswer"), "the resident one");
    }

    /// A names table: length, name, ordinal; ended by a zero length, the
    /// end of the data or the byte limit (a truncated entry is dropped).
    #[test]
    fn name_tables_are_read_within_their_bounds() {
        let table = [7, b'G', b'R', b'E', b'E', b'T', b'E', b'R', 0, 0,
                     13, b'S', b'O', b'M', b'I', b'n', b'i', b't', b'M', b'o', b'd', b'u', b'l', b'e', 1, 0,
                     0, 3, b'x', b'y', b'z', 9, 0];
        let names = super::read_name_table(&mut &table[..], table.len()).unwrap();
        assert_eq!(names, vec![(0, "GREETER".to_string()), (1, "SOMInitModule".to_string())]);
        // A limit inside the second entry keeps only the first.
        assert_eq!(super::read_name_table(&mut &table[..], 20).unwrap().len(), 1);
        // A table cut short by the end of the data.
        assert_eq!(super::read_name_table(&mut &table[..14], 1000).unwrap().len(), 1);
    }

    /// Open Watcom's DLLs name their exports in the resident names table
    /// (the SOM sample's greeter.dll, when built).
    #[test]
    fn resident_names_are_read() {
        let path = "samples/som_test/greeter.dll";
        if !std::path::Path::new(path).exists() { return; }
        let lx = LxFile::open(path).expect("parse greeter.dll");
        let names: Vec<&str> = lx.resident_names.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["SOMInitModule", "GreeterNewClass", "GreeterClassData"], "module name left out");
        assert!(lx.resident_names.iter().all(|(o, _)| *o != 0));
    }
}
