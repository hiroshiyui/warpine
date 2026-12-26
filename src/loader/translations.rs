// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A program's translations (ADR-0236 decisions 3 – 5): folder `LANG` beside
//! a program or a DLL, with a folder for each locale. As a module loads, its
//! resources are merged with those of the user's languages into memory of
//! their own, one block for a code page, and `ResourceManager::find` gives
//! those from then on. What a resource becomes is `translate.rs`'s.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use log::{debug, warn};

use super::codepage::{cp_decode, cp_encode};
use super::lx_loader::ModuleFile;
use super::module_table::{Built, ResourceFile};
use super::msgfile;
use super::res_file::parse_res;
use super::translate::{translate, Codec, Kind};
use super::vfs::Folder;
use super::vfs_beneath::RootDir;
use super::{Loader, MutexExt, SharedState};
use crate::lx::header::{RT_ACCELTABLE, RT_DIALOG, RT_MENU, RT_MESSAGE, RT_STRING};
use crate::settings::locale_names::{translations_for, LocaleName};

/// The folder of the translations, beside the module.
const LANG_FOLDER: &str = "LANG";
/// The file in it that names the locale of the module's own texts.
const OWN_FILE: &str = "OWN";
/// That locale without the file.
const DEFAULT_OWN: &str = "en";
/// The largest `OWN` file.
const MAX_OWN_FILE: usize = 256;
/// The largest file of resources read, and the most memory the translated
/// resources of one module take in one code page.
const MAX_RESOURCES: usize = 16 * 1024 * 1024;
/// The largest resource that is translated.
const MAX_RESOURCE: u32 = 1024 * 1024;
/// Resources lie on doublewords, as a linker puts them.
const RESOURCE_ALIGN: usize = 4;

/// What a resource type's translation can stand for, if it has one.
fn kind_of(type_id: u16) -> Option<Kind> {
    Some(match type_id {
        RT_STRING | RT_MESSAGE => Kind::Texts,
        RT_MENU => Kind::Menu,
        RT_DIALOG => Kind::Dialog,
        RT_ACCELTABLE => Kind::Accelerators,
        _ => return None,
    })
}

/// A module's `LANG` folder and the translations in it that its user reads,
/// best first.
pub struct Translations {
    folder: LangFolder,
    locales: Vec<LocaleName>,
}

enum LangFolder {
    /// On a drive, or in a package on one.
    Drive(Folder),
    /// Beside a program run from outside the drives.
    Host(RootDir),
}

impl Translations {
    /// Those beside `file`, for a reader of `languages`; `None` without any
    /// to look for.
    fn beside(shared: &SharedState, file: &ModuleFile, languages: &[LocaleName]) -> Option<Self> {
        let on_drive = |path: &str| {
            let dir = path.rsplit_once('\\').map_or("", |(dir, _)| dir);
            super::vfs::folder_unlocked(&shared.drive_mgr, &format!("{dir}\\{LANG_FOLDER}")).map(LangFolder::Drive)
        };
        let folder = match file {
            ModuleFile::Drive(p) | ModuleFile::OnDrive { os2: p, .. } => on_drive(p)?,
            ModuleFile::Host(p) => {
                let os2 = shared.drive_mgr.lock_or_recover().host_to_os2_path(std::path::Path::new(p));
                match os2 {
                    Some(os2) => on_drive(&os2)?,
                    None => {
                        let dir = std::path::Path::new(p).parent()?;
                        let dir = if dir.as_os_str().is_empty() { std::path::Path::new(".") } else { dir };
                        LangFolder::Host(RootDir::open(&host_entry(dir.canonicalize().ok()?, LANG_FOLDER)?).ok()?)
                    }
                }
            }
            // Never run from there: its own process mounts the package.
            ModuleFile::InPackage { .. } => return None,
        };
        let own = folder.read(OWN_FILE, MAX_OWN_FILE).map(|t| String::from_utf8_lossy(&t).trim().to_string());
        let own = own.and_then(|t| {
            let name = LocaleName::parse(&t);
            if name.is_none() { warn!("{file}: {LANG_FOLDER}\\{OWN_FILE} names no locale: {t:?}"); }
            name
        }).or_else(|| LocaleName::parse(DEFAULT_OWN))?;
        Some(Translations { folder, locales: translations_for(languages, &own) })
    }

    /// Message `number` of message file `file` (its folder does not matter)
    /// in the first translation that has it, in code page `cp`, which must
    /// be able to write it.
    pub(super) fn message(&self, file: &str, number: u32, cp: u32) -> Option<Vec<u8>> {
        let name = file.rsplit(['\\', '/', ':']).next().filter(|n| !matches!(*n, "" | "." | "..") && !n.contains(char::is_control))?;
        self.files(name, msgfile::MAX_FILE).find_map(|(locale, data)| {
            let file = msgfile::parse(&data).inspect_err(|e| warn!("{LANG_FOLDER}\\{locale}\\{name}: {e}")).ok()?;
            let m = file.get(number).filter(|m| m.kind != msgfile::MsgType::Unused && !m.text.is_empty())?;
            let text = cp_decode(&m.text, if file.codepage == 0 { cp } else { u32::from(file.codepage) });
            written(&text, cp)
        })
    }

    /// File `name` of each translation that has it, best first.
    pub(super) fn files(&self, name: &str, max: usize) -> impl Iterator<Item = (&LocaleName, Vec<u8>)> {
        self.locales.iter().filter_map(move |l| Some((l, self.folder.read(&format!("{l}/{name}"), max)?)))
    }
}

impl LangFolder {
    /// File `path` (`/` between parts, any case) of the folder.
    fn read(&self, path: &str, max: usize) -> Option<Vec<u8>> {
        match self {
            LangFolder::Drive(f) => f.read(path, max).ok(),
            LangFolder::Host(root) => {
                use std::io::Read;
                let host = path.split('/').try_fold(root.root().to_path_buf(), host_entry)?;
                // A FIFO in the place of a file must not hold the start up.
                let file = root.open_file(&host, libc::O_RDONLY | libc::O_NONBLOCK, 0).ok()?;
                if !file.metadata().ok()?.is_file() { return None; }
                let mut data = Vec::new();
                file.take(max as u64 + 1).read_to_end(&mut data).ok()?;
                (data.len() <= max).then_some(data)
            }
        }
    }
}

/// `text` in code page `cp`, when that can write all of it.
fn written(text: &str, cp: u32) -> Option<Vec<u8>> {
    if text.contains(char::REPLACEMENT_CHARACTER) { return None; }
    let bytes = cp_encode(text, cp);
    (cp_decode(&bytes, cp) == text).then_some(bytes)
}

/// Entry `name` of host folder `dir`, in any case.
fn host_entry(dir: PathBuf, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.symlink_metadata().is_ok() { return Some(exact); }
    std::fs::read_dir(&dir).ok()?.flatten().find(|e| e.file_name().eq_ignore_ascii_case(name)).map(|e| e.path())
}

impl Loader {
    /// Read the translations of the program (`hmod` 0) or DLL `hmod`,
    /// loaded from `file` with its resources known, and use them.
    pub(crate) fn load_translations(&self, hmod: u32, file: &ModuleFile) {
        let Some(found) = Translations::beside(&self.shared, file, self.shared.locale().program_languages()) else { return };
        let module = file.file_name();
        let stem = module.rsplit_once('.').map_or(module, |(stem, _)| stem);
        let files = found.files(&format!("{stem}.RES"), MAX_RESOURCES).filter_map(|(locale, data)| {
            match parse_res(&data, &format!("{LANG_FOLDER}\\{locale}\\{stem}.RES")) {
                Ok(list) => {
                    debug!("{module}: {} resources in {locale}", list.len());
                    Some(list.into_iter().map(|r| ((r.type_id, r.name), r.data)).collect::<ResourceFile>())
                }
                Err(e) => { warn!("{e}: this translation is not used"); None }
            }
        }).collect::<Vec<_>>();
        if hmod == super::managers::EXE_RESOURCE_MODULE { let _ = self.shared.program_translations.set(found); }
        if files.is_empty() { return; }
        self.shared.resource_mgr.lock_or_recover().translations.insert(hmod, Arc::new(files));
        self.translate_module(hmod, self.shared.active_codepage.load(Ordering::Relaxed));
    }

    /// The process's code page is `cp` now: the translations follow it
    /// (ADR-0236 decision 5). Addresses the program has stay good.
    pub(crate) fn retranslate(&self, cp: u32) {
        let modules: Vec<u32> = self.shared.resource_mgr.lock_or_recover().translations.keys().copied().collect();
        for hmod in modules { self.translate_module(hmod, cp); }
    }

    fn translate_module(&self, hmod: u32, cp: u32) {
        let (files, own) = {
            let mut res = self.shared.resource_mgr.lock_or_recover();
            if res.use_built(hmod, cp) { return; }
            let Some(files) = res.translations.get(&hmod).cloned() else { return };
            (files, res.own_resources(hmod))
        };
        let built = self.build_translations(&files, own, cp);
        let block = built.block;
        // Another thread made them, or the module went, meanwhile.
        if !self.shared.resource_mgr.lock_or_recover().add_built(hmod, cp, built) && block != 0 { self.free_module_objects([block]); }
    }

    /// The module's resources `own` in the user's languages, in new memory.
    fn build_translations(&self, files: &[ResourceFile], own: Vec<((u16, u16), (u32, u32))>, cp: u32) -> Built {
        let encode = |s: &str| written(s, cp);
        let codec = Codec { codepage: cp, decode: &cp_decode, encode: &encode };
        let mut image: Vec<u8> = Vec::new();
        let mut placed = Vec::new();
        for ((type_id, name), (addr, size)) in own {
            let Some(kind) = kind_of(type_id).filter(|_| size <= MAX_RESOURCE) else { continue };
            let theirs: Vec<&[u8]> = files.iter().filter_map(|f| f.get(&(type_id, name))).map(Vec::as_slice).collect();
            if theirs.is_empty() { continue; }
            let Some(own) = self.guest_read_bytes(addr, size as usize) else { continue };
            let Some(data) = translate(kind, &own, &theirs, &codec) else {
                if kind != Kind::Texts {
                    warn!("resource {type_id}/{name}: no translation has the program's own ids in characters of code page {cp}");
                }
                continue;
            };
            image.resize(image.len().next_multiple_of(RESOURCE_ALIGN), 0);
            if image.len() + data.len() > MAX_RESOURCES {
                warn!("the translated resources take more than {MAX_RESOURCES} bytes: the rest stay the program's own");
                break;
            }
            placed.push(((type_id, name), image.len() as u32, data.len() as u32));
            image.extend_from_slice(&data);
        }
        if image.is_empty() { return Built::default(); }
        // As a module's own resource object: Warpine's to free, the
        // program's to change.
        let Some(block) = self.alloc_zeroed_kept(image.len() as u32) else {
            warn!("no memory for {} bytes of translated resources", image.len());
            return Built::default();
        };
        self.shared.mem_mgr.lock_or_recover().let_program_change(block);
        if self.guest_write_bytes(block, &image).is_none() {
            self.free_module_objects([block]);
            return Built::default();
        }
        Built { block, resources: placed.into_iter().map(|(key, at, size)| (key, (block + at, size))).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::locale::Os2Locale;
    use crate::loader::res_templates::bundle_string;
    use crate::loader::vfs::DriveConfig;
    use crate::loader::vfs_hostdir::HostDirBackend;

    /// A bundle in code page `cp` whose first strings are `s`.
    fn bundle(cp: u16, s: &[&str]) -> Vec<u8> {
        let mut out = cp.to_le_bytes().to_vec();
        for i in 0..16 {
            let t = cp_encode(s.get(i).copied().unwrap_or(""), u32::from(cp));
            out.push(t.len() as u8 + 1);
            out.extend(t);
            out.push(0);
        }
        out
    }

    fn res_file(entries: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        entries.iter().flat_map(|(t, n, d)| {
            [&[0xFF][..], &t.to_le_bytes(), &[0xFF], &n.to_le_bytes(), &[0x30, 0], &(d.len() as u32).to_le_bytes(), d].concat()
        }).collect()
    }

    /// Folder `lang` of texts in Taiwanese Mandarin and in Japanese.
    fn write_translations(lang: &std::path::Path) {
        for (locale, name, texts) in [("zh_TW", "app.res", bundle(1208, &["檔案"])), ("ja_jp", "APP.RES", bundle(932, &["ファイル", "編集"]))] {
            std::fs::create_dir_all(lang.join(locale)).unwrap();
            std::fs::write(lang.join(locale).join(name), res_file(&[(RT_STRING, 1, texts)])).unwrap();
        }
    }

    const OWN: u32 = 0x0010_0000;

    /// A program with strings "File", "Edit" and "Quit" whose user reads
    /// `languages`.
    fn program(languages: &str) -> Loader {
        let l = Loader::new_mock();
        let locale = Os2Locale::default().of_program(&[format!("LANGUAGE={languages}").into_bytes()]);
        *l.shared.locale.lock_or_recover() = locale;
        let own = bundle(850, &["File", "Edit", "Quit"]);
        l.guest_write_bytes(OWN, &own).unwrap();
        l.shared.resource_mgr.lock_or_recover().add(0, RT_STRING, 1, OWN, own.len() as u32);
        l
    }

    fn strings(l: &Loader, hmod: u32, cp: u32) -> Vec<String> {
        let (addr, size) = l.shared.resource_mgr.lock_or_recover().find(hmod, RT_STRING, 1).unwrap();
        let data = l.guest_read_bytes(addr, size as usize).unwrap();
        (0..3).map(|i| cp_decode(bundle_string(&data, i).unwrap(), cp)).collect()
    }

    fn code_page(l: &Loader, cp: u32) { l.shared.active_codepage.store(cp, Ordering::Relaxed); }

    #[test]
    fn a_program_s_strings_are_in_its_user_s_languages() {
        let dir = tempfile::tempdir().unwrap();
        write_translations(&dir.path().join("lang"));
        let file = ModuleFile::Host(dir.path().join("App.exe").to_string_lossy().into_owned());
        let l = program("zh_TW:ja:en");
        code_page(&l, 950);
        l.load_translations(0, &file);
        assert_eq!(strings(&l, 0, 950), ["檔案", "編集", "Quit"]);
        // Another code page: new texts, and those handed out stay.
        let handed_out = l.shared.resource_mgr.lock_or_recover().find(0, RT_STRING, 1);
        assert_eq!(l.dos_set_process_cp(437), 0);
        assert_eq!(strings(&l, 0, 437), ["File", "Edit", "Quit"]);
        assert_eq!(l.dos_set_process_cp(950), 0);
        assert_eq!(l.shared.resource_mgr.lock_or_recover().find(0, RT_STRING, 1), handed_out, "made once for a code page");
        // The user's own language needs none.
        let l = program("en_US:ja");
        code_page(&l, 932);
        l.load_translations(0, &file);
        assert_eq!(strings(&l, 0, 932), ["File", "Edit", "Quit"]);
        // A program whose own texts are Japanese.
        std::fs::write(dir.path().join("lang/own"), "ja_JP\r\n").unwrap();
        let l = program("ja:zh_TW");
        code_page(&l, 950);
        l.load_translations(0, &file);
        assert_eq!(strings(&l, 0, 950), ["File", "Edit", "Quit"]);
    }

    /// On a drive, and for a DLL, whose translations go with it.
    #[test]
    fn a_dll_s_translations_are_freed_with_it() {
        let dir = tempfile::tempdir().unwrap();
        write_translations(&dir.path().join("Apps/LANG"));
        std::fs::write(dir.path().join("Apps/APP.DLL"), b"").unwrap();
        let l = program("ja");
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: dir.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        }
        code_page(&l, 932);
        let own = bundle(850, &["File", "Edit", "Quit"]);
        l.shared.resource_mgr.lock_or_recover().add(0x1000, RT_STRING, 1, OWN, own.len() as u32);
        l.load_translations(0x1000, &ModuleFile::Drive("C:\\APPS\\APP.DLL".into()));
        assert_eq!(strings(&l, 0x1000, 932), ["ファイル", "編集", "Quit"]);
        assert_eq!(strings(&l, 0, 932), ["File", "Edit", "Quit"], "the program's strings are its own");
        let (at, _) = l.shared.resource_mgr.lock_or_recover().find(0x1000, RT_STRING, 1).unwrap();
        l.unload_now(vec![crate::loader::module_table::Unloaded { handle: 0x1000, object_bases: Vec::new(), terminate: None }]);
        assert_eq!(l.shared.resource_mgr.lock_or_recover().find(0x1000, RT_STRING, 1), None);
        assert_eq!(l.shared.mem_mgr.lock_or_recover().block_size(at), None, "its memory is freed");
    }

    #[test]
    fn a_damaged_file_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        write_translations(&dir.path().join("LANG"));
        std::fs::write(dir.path().join("LANG/zh_TW/app.res"), b"\xFF\x05").unwrap();
        std::fs::write(dir.path().join("LANG/OWN"), "?").unwrap();
        let l = program("zh_TW:ja");
        code_page(&l, 932);
        l.load_translations(0, &ModuleFile::Host(dir.path().join("APP.EXE").to_string_lossy().into_owned()));
        assert_eq!(strings(&l, 0, 932), ["ファイル", "編集", "Quit"]);
        // A link out of the folder is not followed.
        let out = tempfile::tempdir().unwrap();
        write_translations(out.path());
        std::fs::remove_dir_all(dir.path().join("LANG/ja_jp")).unwrap();
        std::os::unix::fs::symlink(out.path().join("ja_jp"), dir.path().join("LANG/ja_JP")).unwrap();
        let l = program("ja");
        code_page(&l, 932);
        l.load_translations(0, &ModuleFile::Host(dir.path().join("APP.EXE").to_string_lossy().into_owned()));
        assert_eq!(strings(&l, 0, 932), ["File", "Edit", "Quit"]);
    }
}
