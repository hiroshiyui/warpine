// SPDX-License-Identifier: GPL-3.0-or-later
//! What the loader does with an LX module's bytes before any guest code
//! runs, pure (no KVM, no `SharedState`): which pages come from where, a
//! packed page expanded, a page's bytes read from the file, each object's
//! extent, a program's objects checked against the program area and its
//! entry point and stack, and the modules it depends on. `lx_loader.rs`
//! uses it; the `loader_image` fuzz target includes it by `#[path]` with
//! `lx_fixup.rs` (ADR-0112 addendum 2026-12-13), so it names only
//! `crate::lx` and its own copies of the few constants it needs (held to
//! `constants.rs` by a test).

use std::io::{Read, Seek, SeekFrom};

use crate::lx::LxFile;
use crate::lx::header::{ObjectPageMapEntry, ObjectTableEntry};

/// An LX page (`constants::PAGE_SIZE`).
pub const PAGE_SIZE: u32 = 4096;
/// The program area an EXE's objects must lie in (`constants::
/// EXE_AREA_START` / `EXE_AREA_END`, ADR-0094).
pub const EXE_AREA_START: u32 = 0x0001_0000;
pub const EXE_AREA_END: u32 = 0x0100_0000;
/// `OBJRSRC`: the object holds resources (LX object flags).
pub const OBJ_RESOURCE: u32 = 0x0008;
/// The least stack top a program may start with: room for its start-up
/// frame (five 32-bit words, or a WE program's return address, aligned).
pub const MIN_ENTRY_STACK: u32 = 32;

/// The bytes an object takes in memory, for finding the module and object
/// an address lies in: its virtual size or its pages, whichever is more,
/// rounded up to whole pages, and at least one page (code review
/// 2026-12-08: its virtual size alone missed the tail of its last page and
/// pages past it).
pub fn object_extent(o: &ObjectTableEntry) -> u32 {
    let bytes = o.size.max(o.page_count.saturating_mul(PAGE_SIZE)).max(PAGE_SIZE);
    bytes.checked_next_multiple_of(PAGE_SIZE).unwrap_or(bytes)
}

/// Where a page of the page map comes from: the file as it is stored,
/// zeros (a zero-filled or invalid page), or the file expanded (an
/// iterated or compressed page, EXEPACK, ADR-0176; before it they were
/// refused, and before the code review of 2026-12-03 loaded as garbage).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSource { Stored, Zero, Packed(u16) }

pub fn page_source(flags: u16) -> Result<PageSource, String> {
    use crate::lx::header::{PAGE_COMPRESSED, PAGE_INVALID, PAGE_ITERATED, PAGE_LEGAL, PAGE_ZEROED};
    match flags {
        PAGE_LEGAL => Ok(PageSource::Stored),
        PAGE_ZEROED | PAGE_INVALID => Ok(PageSource::Zero),
        PAGE_ITERATED | PAGE_COMPRESSED => Ok(PageSource::Packed(flags)),
        other => Err(format!("unknown page flags {other}")),
    }
}

/// Expand the packed page `src` (page flags `flags`) into a whole page.
pub fn unpack_page(flags: u16, src: &[u8]) -> Result<Vec<u8>, String> {
    use crate::lx::exepack::{unpack_compressed, unpack_iterated, PAGE_ITERATED};
    let mut page = vec![0u8; PAGE_SIZE as usize];
    if flags == PAGE_ITERATED { unpack_iterated(src, &mut page) } else { unpack_compressed(src, &mut page) }
        .map_err(|e| e.to_string())?;
    Ok(page)
}

/// The bytes page `pm` of `lx` puts at its place in memory, read from
/// `file`: as stored (at most a page), expanded, or `None` (zeros, or no
/// data: the object's memory starts zeroed).
pub fn page_bytes<R: Read + Seek + ?Sized>(file: &mut R, lx: &LxFile, pm: &ObjectPageMapEntry) -> Result<Option<Vec<u8>>, String> {
    let source = page_source(pm.flags)?;
    if source == PageSource::Zero || pm.data_size == 0 { return Ok(None); }
    // u64 throughout: the offset and shift come from the file.
    let shifted = u64::from(pm.data_offset).checked_shl(lx.header.page_offset_shift)
        .filter(|&s| s >> lx.header.page_offset_shift == u64::from(pm.data_offset))
        .ok_or_else(|| "page offset out of range".to_string())?;
    let page_off = u64::from(lx.header.data_pages_offset).checked_add(shifted)
        .ok_or_else(|| "page offset out of range".to_string())?;
    file.seek(SeekFrom::Start(page_off)).map_err(|e| format!("page seek error: {e}"))?;
    match source {
        PageSource::Packed(flags) => {
            let mut src = vec![0u8; usize::from(pm.data_size)];
            file.read_exact(&mut src).map_err(|e| format!("page read error: {e}"))?;
            unpack_page(flags, &src).map(Some)
        }
        _ => {
            // At most a page (code review 2026-12-03: a DLL's 16-bit size
            // overwrote what followed its object).
            let mut page = vec![0u8; usize::from(pm.data_size).min(PAGE_SIZE as usize)];
            file.read_exact(&mut page).map_err(|e| format!("page read error: {e}"))?;
            Ok(Some(page))
        }
    }
}

/// The pages of object `index` (from 0) of `lx`: each page's place within
/// the object and its page-map entry, stopping at the page map's end.
pub fn object_pages(lx: &LxFile, index: usize) -> impl Iterator<Item = (u32, &ObjectPageMapEntry)> + '_ {
    let obj = &lx.object_table[index];
    let first = (obj.page_map_index as usize).saturating_sub(1);
    (0..obj.page_count as usize)
        .map_while(move |p| lx.page_map.get(first.checked_add(p)?).map(|pm| (p as u32 * PAGE_SIZE, pm)))
}

/// Check an EXE's objects, `(base, virtual size, pages)` each: every
/// object, its pages included, lies wholly in [`EXE_AREA_START`] ..
/// [`EXE_AREA_END`], and no two overlap (ADR-0094). The error names the
/// first object that does not fit.
pub fn check_exe_objects(objects: &[(u32, u32, u32)]) -> Result<(), String> {
    let mut spans: Vec<(u64, u64, usize)> = Vec::with_capacity(objects.len());
    for (i, &(base, size, pages)) in objects.iter().enumerate() {
        let len = u64::from(size).max(u64::from(pages) * u64::from(PAGE_SIZE));
        let start = u64::from(base);
        let end = (start + len).next_multiple_of(u64::from(PAGE_SIZE));
        if start < u64::from(EXE_AREA_START) || end > u64::from(EXE_AREA_END) {
            return Err(format!(
                "object {} (0x{start:08X}-0x{end:08X}) lies outside the program area 0x{EXE_AREA_START:08X}-0x{EXE_AREA_END:08X}",
                i + 1));
        }
        if let Some(&(_, _, j)) = spans.iter().find(|&&(s, e, _)| start < e && s < end) {
            return Err(format!("object {} overlaps object {}", i + 1, j + 1));
        }
        spans.push((start, end, i));
    }
    Ok(())
}

/// Every resource lies inside its object: its object is one of the
/// file's, and its offset plus its size stays within the bytes the loader
/// gives that object (its virtual size or its pages, whichever is more).
/// Before this check a resource reaching past its object was entered as
/// it was, and a reader of it (`DosGetResource`, `WinLoadDlg`,
/// `GpiLoadBitmap` …) read past the object, or tried to read a size up to
/// 4 GB at once (round eleven K3). A resource of object 0 or outside the
/// table was dropped before; it is refused too. The error names the
/// first resource that does not fit.
pub fn check_resources(lx: &LxFile) -> Result<(), String> {
    for (i, res) in lx.resources.iter().enumerate() {
        let what = || format!("resource {} (type {}, id {})", i + 1, res.type_id, res.name_id);
        let Some(o) = (res.object_num as usize).checked_sub(1).and_then(|k| lx.object_table.get(k)) else {
            return Err(format!("{} names object {}, not one of the {} objects", what(), res.object_num, lx.object_table.len()));
        };
        let room = u64::from(o.size).max(u64::from(o.page_count) * u64::from(PAGE_SIZE));
        let end = u64::from(res.offset) + u64::from(res.size);
        if end > room {
            return Err(format!("{} at 0x{:X}, 0x{:X} bytes, reaches past its object {} (0x{room:X} bytes)",
                what(), res.offset, res.size, res.object_num));
        }
    }
    Ok(())
}

/// A program's entry and stack objects are objects of the file (the
/// parser lets 0 through, which a DLL may have), its entry point lies in
/// its entry object and its stack top in its stack object, with room for
/// the start-up frame below the top (code review 2026-12-10: a stack top
/// outside its object reached a write that panicked).
pub fn check_program_entry(lx: &LxFile) -> Result<(), String> {
    let objects = lx.object_table.len() as u32;
    for (what, object) in [("entry", lx.header.eip_object), ("stack", lx.header.esp_object)] {
        if !(1..=objects).contains(&object) {
            return Err(format!("the program's {what} object {object} is not one of its {objects} objects"));
        }
    }
    let extent = |n: u32| object_extent(&lx.object_table[n as usize - 1]);
    if lx.header.eip >= extent(lx.header.eip_object) {
        return Err(format!("the program's entry point {:#x} lies past its entry object", lx.header.eip));
    }
    if !(MIN_ENTRY_STACK..=extent(lx.header.esp_object)).contains(&lx.header.esp) {
        return Err(format!("the program's stack top {:#x} lies outside its stack object", lx.header.esp));
    }
    Ok(())
}

/// Whether `name` names a module without a path: not empty, no `/`, `\`
/// or `:`, not `.` or `..`, no control characters, at most 255 bytes.
pub fn is_plain_module_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 255 && name != "." && name != ".."
        && !name.chars().any(|c| matches!(c, '/' | '\\' | ':') || c.is_control())
}

/// What `DosLoadModule` (and a program's imports) make of a module name
/// (round eleven K3, pulled out of `find_module_file` / `find_dll_path`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModuleRequest {
    /// A plain module name, searched for along the library paths: its
    /// module name (upper case, without `.DLL`) and the file looked for.
    Plain { module: String, file: String },
    /// An OS/2 path, resolved through the drives: the module is named by
    /// its file's base name, upper case, without its extension.
    Path { module: String },
}

/// The most bytes of a module path `DosLoadModule` takes (`CCHMAXPATH`).
pub const MAX_MODULE_PATH: usize = 260;

/// The request `name` makes, or `None`: `.DLL` alone, a path too long,
/// with a control character, or whose file has no base name (`C:`,
/// `C:\DIR\`, `C:\.DLL`).
pub fn module_request(name: &str) -> Option<ModuleRequest> {
    if is_plain_module_name(name) {
        let upper = name.to_ascii_uppercase();
        let module = upper.strip_suffix(".DLL").unwrap_or(&upper).to_string();
        // `.DLL` alone names no module (the fuzz target loader_runtime
        // found it searched for as the file `.DLL`).
        if module.is_empty() { return None; }
        let file = format!("{module}.DLL");
        return Some(ModuleRequest::Plain { module, file });
    }
    if name.len() > MAX_MODULE_PATH || name.chars().any(|c| c.is_control()) { return None; }
    let base = name.rsplit(['\\', '/', ':']).next().filter(|f| !f.is_empty())?;
    let module = base.split('.').next().filter(|m| !m.is_empty())?.to_ascii_uppercase();
    Some(ModuleRequest::Path { module })
}

/// The modules of `imported` to load from files, upper case, each once,
/// in the order imported: not built in (`builtin`, the API thunks' modules).
pub fn modules_to_load(imported: &[String], builtin: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in imported {
        let upper = name.to_ascii_uppercase();
        if builtin(&upper) || out.contains(&upper) { continue; }
        out.push(upper);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lx::header::ObjectTableEntry;

    #[test]
    fn its_constants_are_warpines() {
        use super::super::constants as c;
        assert_eq!((PAGE_SIZE, EXE_AREA_START, EXE_AREA_END), (c::PAGE_SIZE, c::EXE_AREA_START, c::EXE_AREA_END));
    }

    fn module(objects: Vec<ObjectTableEntry>, pages: Vec<ObjectPageMapEntry>) -> LxFile {
        LxFile {
            header: Default::default(), object_table: objects, page_map: pages, fixup_page_table: vec![],
            fixup_records_by_page: vec![], resources: vec![], imported_modules: vec![], import_procedure_names: vec![],
            exports: vec![], nonresident_names: vec![], resident_names: vec![], we: None,
        }
    }

    #[test]
    fn pages_are_read_as_stored_zeroed_or_refused() {
        use crate::lx::header::{PAGE_LEGAL, PAGE_ZEROED};
        let mut lx = module(vec![ObjectTableEntry { size: 0x2000, page_map_index: 1, page_count: 3, ..Default::default() }],
            vec![ObjectPageMapEntry { data_offset: 0, data_size: 4, flags: PAGE_LEGAL },
                 ObjectPageMapEntry { data_offset: 0, data_size: 0, flags: PAGE_ZEROED }]);
        lx.header.data_pages_offset = 2;
        let file = b"..ABCD";
        let mut cur = std::io::Cursor::new(&file[..]);
        let pages: Vec<_> = object_pages(&lx, 0).collect();
        assert_eq!(pages.len(), 2, "stops at the page map's end");
        assert_eq!(page_bytes(&mut cur, &lx, pages[0].1).unwrap(), Some(b"ABCD".to_vec()));
        assert_eq!(page_bytes(&mut cur, &lx, pages[1].1).unwrap(), None);
        assert!(page_bytes(&mut cur, &lx, &ObjectPageMapEntry { data_offset: 0, data_size: 9, flags: PAGE_LEGAL }).is_err(),
                "past the file");
        assert!(page_bytes(&mut cur, &lx, &ObjectPageMapEntry { data_offset: 0, data_size: 1, flags: 0x77 }).is_err(),
                "unknown flags");
        lx.header.page_offset_shift = 63;
        assert!(page_bytes(&mut cur, &lx, &ObjectPageMapEntry { data_offset: 5, data_size: 1, flags: PAGE_LEGAL }).is_err(),
                "a shift past 64 bits");
    }

    /// Round eleven K3: a resource inside its object (virtual size or
    /// pages, whichever is more) is taken; one reaching past it, one whose
    /// offset and size wrap 32 bits, and one of an object the file does
    /// not have are refused.
    #[test]
    fn a_resource_must_lie_inside_its_object() {
        use crate::lx::header::LxResourceEntry;
        let mut lx = module(vec![ObjectTableEntry { size: 0x1800, page_count: 1, ..Default::default() },
                                 ObjectTableEntry { size: 0x10, page_count: 2, ..Default::default() }], Vec::new());
        let res = |object_num, offset, size| LxResourceEntry { type_id: 5, name_id: 1, size, object_num, offset };
        assert_eq!(check_resources(&lx), Ok(()), "no resources");
        lx.resources = vec![res(1, 0x800, 0x1000), res(2, 0x1000, 0x1000), res(1, 0x1800, 0)];
        assert_eq!(check_resources(&lx), Ok(()), "up to the virtual size, up to the pages, empty at the end");
        for (bad, what) in [(res(1, 0x800, 0x1001), "one byte past the virtual size"),
                            (res(2, 0x1000, 0x1001), "one byte past the pages"),
                            (res(1, 0x10, u32::MAX), "a size of 4 GB"),
                            (res(1, u32::MAX, 2), "offset and size wrapping"),
                            (res(0, 0, 1), "object 0"),
                            (res(3, 0, 1), "an object the file lacks")] {
            lx.resources = vec![res(1, 0, 4), bad];
            let e = check_resources(&lx).expect_err(what);
            assert!(e.starts_with("resource 2 "), "{what}: {e}");
        }
    }

    #[test]
    fn a_programs_entry_and_stack_are_checked() {
        let mut lx = module(vec![ObjectTableEntry { size: 0x1000, page_count: 1, ..Default::default() }], Vec::new());
        assert!(check_program_entry(&lx).is_err(), "object 0");
        (lx.header.eip_object, lx.header.esp_object, lx.header.eip, lx.header.esp) = (1, 1, 0x10, 0x1000);
        assert!(check_program_entry(&lx).is_ok());
        lx.header.esp = 4;
        assert!(check_program_entry(&lx).is_err(), "no room for the start-up frame");
        (lx.header.esp, lx.header.eip) = (0x1000, 0x1000);
        assert!(check_program_entry(&lx).is_err(), "entry past its object");
    }

    /// Every built LX module of the samples, the apps and the SDK (Open
    /// Watcom's, lx-link's from GCC and clang, WE ones): its resources all
    /// pass [`check_resources`], so the check refuses no module a real
    /// linker made (round eleven K3).
    #[test]
    fn built_modules_resources_pass_the_check() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut stack: Vec<_> = ["samples", "apps", "sdk"].iter().map(|d| root.join(d)).collect();
        let (mut modules, mut resources) = (0, 0);
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let path = e.path();
                if path.is_dir() { stack.push(path); continue; }
                let ext = path.extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase);
                if !matches!(ext.as_deref(), Some("exe" | "dll")) { continue; }
                let Ok(data) = std::fs::read(&path) else { continue };
                let Ok(lx) = LxFile::parse_any(&mut std::io::Cursor::new(&data[..])) else { continue };
                check_resources(&lx).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                modules += 1;
                resources += lx.resources.len();
            }
        }
        // Without built samples there is nothing to look at.
        if root.join("samples/hello/hello.exe").exists() { assert!(modules > 100, "only {modules} modules read"); }
        if modules > 0 { assert!(resources > 0, "{modules} modules, none with resources"); }
    }

    /// A built program (when the samples are built): every page of every
    /// object reads, none longer than a page, and its entry and objects
    /// pass the program's checks.
    #[test]
    fn a_built_programs_pages_all_read() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/hello/hello.exe");
        let Ok(data) = std::fs::read(&path) else { return };
        let lx = LxFile::parse(std::io::Cursor::new(&data[..])).expect("an LX program");
        check_program_entry(&lx).expect("its entry and stack");
        let objects: Vec<_> = lx.object_table.iter().map(|o| (o.base_address, o.size, o.page_count)).collect();
        check_exe_objects(&objects).expect("its objects in the program area");
        let mut file = std::io::Cursor::new(&data[..]);
        let mut pages = 0;
        for i in 0..lx.object_table.len() {
            for (at, pm) in object_pages(&lx, i) {
                assert!(at < object_extent(&lx.object_table[i]));
                let page = page_bytes(&mut file, &lx, pm).expect("a page that reads");
                assert!(page.is_none_or(|p| p.len() <= PAGE_SIZE as usize));
                pages += 1;
            }
        }
        assert!(pages > 0);
    }

    #[test]
    fn dependencies_are_each_loaded_once_and_not_built_in_ones() {
        let imported = vec!["DOSCALLS".to_string(), "mydll".into(), "MyDll".into(), "other".into()];
        assert_eq!(modules_to_load(&imported, |m| m == "DOSCALLS"), vec!["MYDLL", "OTHER"]);
        assert!(is_plain_module_name("MYDLL") && !is_plain_module_name("..") && !is_plain_module_name("a/b"));
        let plain = |m: &str, f: &str| Some(ModuleRequest::Plain { module: m.into(), file: f.into() });
        let path = |m: &str| Some(ModuleRequest::Path { module: m.into() });
        assert_eq!(module_request("mydll"), plain("MYDLL", "MYDLL.DLL"));
        assert_eq!(module_request("MyDll.dll"), plain("MYDLL", "MYDLL.DLL"));
        assert_eq!(module_request("C:\\APP\\Tool.Dll"), path("TOOL"));
        assert_eq!(module_request("C:tool.x.dll"), path("TOOL"));
        for bad in ["C:", "C:\\APP\\", "C:\\APP\\.DLL", "C:\\A\u{1}B.DLL", "", ".", "..", ".DLL", ".dll"] {
            assert_eq!(module_request(bad), None, "{bad:?}");
        }
        assert_eq!(module_request(&format!("C:\\{}.DLL", "A".repeat(MAX_MODULE_PATH))), None, "too long");
    }
}
