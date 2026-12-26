// SPDX-License-Identifier: GPL-3.0-or-later
//
//! A program's translations (ADR-0236 decisions 3 – 5): folder `LANG` beside
//! a program or a DLL, with a folder for each locale. As a module loads, its
//! resources are merged with those of the user's languages into memory of
//! their own, one block for a code page, and `ResourceManager::find` gives
//! those from then on. What a resource becomes is `translate.rs`'s.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use log::{debug, warn};

use super::codepage::{cp_decode, cp_encode};
use super::lx_loader::ModuleFile;
use super::module_table::{Built, ResourceFile};
use super::msgfile;
use super::res_file::parse_res;
use super::translate::{chosen, texts, Codec, Whole};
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
/// The most that is read of files of resources for one module, and the most
/// memory its translated resources take in one code page.
const MAX_RESOURCES: usize = 16 * 1024 * 1024;
/// The largest resource that is translated.
const MAX_RESOURCE: u32 = 1024 * 1024;
/// Characters of Japanese texts that code page 932 has as another one of
/// the same shape: which of the two a translator's keyboard types depends on
/// the system.
const TWINS: [(char, char); 5] = [('\u{301C}', '\u{FF5E}'), ('\u{2212}', '\u{FF0D}'), ('\u{2016}', '\u{2225}'),
                                  ('\u{2014}', '\u{2015}'), ('\u{A5}', '\u{FFE5}')];
/// Resources lie on doublewords, as a linker puts them.
const RESOURCE_ALIGN: usize = 4;

/// How a resource type is translated, if it is: text by text (`None`) or
/// as a whole.
fn kind_of(type_id: u16) -> Option<Option<Whole>> {
    Some(match type_id {
        RT_STRING | RT_MESSAGE => None,
        RT_MENU => Some(Whole::Menu),
        RT_DIALOG => Some(Whole::Dialog),
        RT_ACCELTABLE => Some(Whole::Accelerators),
        _ => return None,
    })
}

/// The file of `module`'s translated resources: `APP.RES` for `APP.EXE`. A
/// DLL's keeps its extension, `APP.DLL.RES`: a program and its DLL often
/// have one name, and strings are told apart by their ids alone.
fn resources_of(module: &str) -> String {
    match module.rsplit_once('.') {
        Some((stem, extension)) if !extension.eq_ignore_ascii_case("DLL") => format!("{stem}.RES"),
        _ => format!("{module}.RES"),
    }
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
        self.locales.iter().find_map(|locale| {
            let data = self.read(locale, name, msgfile::MAX_FILE)?;
            let file = msgfile::parse(&data).inspect_err(|e| warn!("{LANG_FOLDER}\\{locale}\\{name}: {e}")).ok()?;
            let m = file.get(number).filter(|m| m.kind != msgfile::MsgType::Unused && !m.text.is_empty())?;
            let text = cp_decode(&m.text, if file.codepage == 0 { cp } else { u32::from(file.codepage) });
            written(&text, cp)
        })
    }

    /// File `name` of the translation for `locale`, of `max` bytes at most.
    fn read(&self, locale: &LocaleName, name: &str, max: usize) -> Option<Vec<u8>> {
        self.folder.read(&format!("{locale}/{name}"), max)
    }

    /// The resources in file `name` of each translation that has one, best
    /// first: those of `own` that can be translated.
    fn resources(&self, name: &str, own: &HashSet<(u16, u16)>) -> Vec<ResourceFile> {
        let mut left = MAX_RESOURCES;
        self.locales.iter().filter_map(|locale| {
            let data = self.read(locale, name, left)?;
            left -= data.len();
            let list = parse_res(&data, &format!("{LANG_FOLDER}\\{locale}\\{name}"))
                .inspect_err(|e| warn!("{e}: this translation is not used")).ok()?;
            debug!("{name}: {} resources in {locale}", list.len());
            Some(list.into_iter().map(|r| ((r.type_id, r.name), r.data)).filter(|(key, _)| kind_of(key.0).is_some() && own.contains(key)).collect())
        }).collect()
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

/// `text` in code page `cp`, when that can write all of it, or can with
/// [`TWINS`].
pub(super) fn written(text: &str, cp: u32) -> Option<Vec<u8>> {
    if text.contains(char::REPLACEMENT_CHARACTER) { return None; }
    let exactly = |t: &str| Some(cp_encode(t, cp)).filter(|bytes| cp_decode(bytes, cp) == t);
    exactly(text).or_else(|| {
        let twin = |c| TWINS.iter().find(|(from, _)| *from == c).map_or(c, |(_, to)| *to);
        exactly(&text.chars().map(twin).collect::<String>())
    })
}

/// One of Warpine's own texts as bytes in code page `cp`, in the first of the
/// user's languages that `cp` can write (ADR-0237 decision 2).
pub(super) fn text_bytes(text: crate::texts::Text, cp: u32) -> Vec<u8> {
    let chosen = text.written(&|t| written(t, cp).is_some());
    written(chosen, cp).unwrap_or_else(|| cp_encode(chosen, cp))
}

/// The same as characters, with `values` in their places.
pub(super) fn text_with(text: crate::texts::Text, cp: u32, values: &[(&str, &dyn std::fmt::Display)]) -> String {
    crate::texts::fill(&cp_decode(&text_bytes(text, cp), cp), values)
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
        let own = self.shared.resource_mgr.lock_or_recover().own_resources(hmod).into_iter().map(|(key, _)| key).collect();
        let files = found.resources(&resources_of(file.file_name()), &own);
        if hmod == super::managers::EXE_RESOURCE_MODULE { let _ = self.shared.program_translations.set(found); }
        if files.is_empty() { return; }
        self.shared.resource_mgr.lock_or_recover().translations.insert(hmod, Arc::new(files));
        self.translate_module(hmod);
    }

    /// The process has another code page: the translations follow it
    /// (ADR-0236 decision 5). Addresses the program has stay good.
    pub(crate) fn retranslate(&self) {
        let modules: Vec<u32> = self.shared.resource_mgr.lock_or_recover().translations.keys().copied().collect();
        for hmod in modules { self.translate_module(hmod); }
    }

    /// Use the translations of `hmod` for the process's code page. Another
    /// thread may change that meanwhile, and be done first: go on until
    /// what is in use is for the one there is.
    fn translate_module(&self, hmod: u32) {
        let now = || self.shared.active_codepage.load(Ordering::SeqCst);
        let mut cp = now();
        loop {
            self.translate_module_for(hmod, cp);
            let then = std::mem::replace(&mut cp, now());
            if then == cp { return; }
        }
    }

    fn translate_module_for(&self, hmod: u32, cp: u32) {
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
        // A menu shows its accelerators' keys: a table goes with the menu of
        // its id, so menus come first.
        let mut own = own;
        own.sort_by_key(|((type_id, name), _)| (*type_id == RT_ACCELTABLE, *type_id, *name));
        let mut menus: HashMap<u16, Option<usize>> = HashMap::new();
        let mut image: Vec<u8> = Vec::new();
        let mut placed = Vec::new();
        for ((type_id, name), (addr, size)) in own {
            let Some(kind) = kind_of(type_id).filter(|_| size <= MAX_RESOURCE) else { continue };
            if type_id == RT_MENU { menus.insert(name, None); }
            let menu = (kind == Some(Whole::Accelerators)).then(|| menus.get(&name)).flatten();
            let theirs: Vec<(usize, &[u8])> = files.iter().enumerate().filter(|(i, _)| menu.is_none_or(|m| *m == Some(*i)))
                .filter_map(|(i, f)| Some((i, f.get(&(type_id, name))?.as_slice()))).collect();
            if theirs.is_empty() { continue; }
            let (from, theirs): (Vec<usize>, Vec<&[u8]>) = theirs.into_iter().unzip();
            let Some(own) = self.guest_read_bytes(addr, size as usize) else { continue };
            let data = match kind {
                None => texts(&own, &theirs, &codec),
                Some(kind) => {
                    let which = chosen(kind, &own, &theirs, &codec);
                    match which {
                        Some(i) if type_id == RT_MENU => { menus.insert(name, Some(from[i])); }
                        Some(_) => {}
                        None => warn!("resource {type_id}/{name}: no translation has what the program's own has, in characters of code page {cp}"),
                    }
                    which.map(|i| theirs[i].to_vec())
                }
            };
            let Some(data) = data else { continue };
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
        for file in ["zh_TW/app.res", "ja_jp/APP.RES"] {
            std::fs::rename(dir.path().join("Apps/LANG").join(file), dir.path().join("Apps/LANG").join(file.replace(['.'], ".dll."))).unwrap();
        }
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

    /// A program and a DLL of one name have their own files.
    #[test]
    fn a_dll_s_file_is_not_the_program_s() {
        assert_eq!(["App.exe", "APP.DLL", "app.dll", "PROG", "a.b.com"].map(resources_of), ["App.RES", "APP.DLL.RES", "app.dll.RES", "PROG.RES", "a.b.RES"]);
    }

    /// Texts typed on another system than the code page's.
    #[test]
    fn a_text_may_be_written_with_a_twin() {
        assert_eq!(written("1〜3", 932), Some(cp_encode("1～3", 932)));
        assert_eq!(written("−1", 932), Some(cp_encode("－1", 932)));
        assert_eq!(written("1〜3", 437), None);
        assert_eq!(written("1〜3", 1208), Some("1〜3".as_bytes().to_vec()));
    }

    /// The keys are those the menu shows: of the translation the menu came
    /// from, else the program's own.
    #[test]
    fn accelerators_go_with_their_menu() {
        let menu = |ids: &[u16], text: &[u8]| {
            let mut d = [&[0, 0, 0, 0, 0x52, 3, 4, 0][..], &(ids.len() as u16).to_le_bytes()].concat();
            for id in ids { d.extend([&[0, 0, 0, 0][..], &id.to_le_bytes(), text, &[0]].concat()); }
            d
        };
        let keys = |key: u8| vec![1, 0, 0, 0, 2, 0, key, 0, 7, 0];
        let l = program("");
        let mut at = OWN + 0x1000;
        for (type_id, name, data) in [(RT_ACCELTABLE, 1, keys(b'o')), (RT_MENU, 1, menu(&[7, 8], b"Own")), (RT_ACCELTABLE, 2, keys(b'o'))] {
            l.guest_write_bytes(at, &data).unwrap();
            l.shared.resource_mgr.lock_or_recover().add(0, type_id, name, at, data.len() as u32);
            at += 0x100;
        }
        let file = |ids: &[u16], key| ResourceFile::from([((RT_MENU, 1), menu(ids, b"Theirs")), ((RT_ACCELTABLE, 1), keys(key)), ((RT_ACCELTABLE, 2), keys(key))]);
        let (old, new) = (file(&[7], b'z'), file(&[7, 8], b'j'));
        let own = l.shared.resource_mgr.lock_or_recover().own_resources(0);
        let key = |files: &[ResourceFile], name| {
            let built = l.build_translations(files, own.clone(), 850);
            built.resources.get(&(RT_ACCELTABLE, name)).map(|&(at, size)| l.guest_read_bytes(at, size as usize).unwrap()[6])
        };
        assert_eq!(key(&[old.clone(), new], 1), Some(b'j'), "the first has no menu to go with");
        assert_eq!(key(std::slice::from_ref(&old), 1), None, "the program's own menu, and its keys");
        assert_eq!(key(&[old], 2), Some(b'z'), "a table of its own");
    }

    /// Two threads that change the code page: the texts in use are for the
    /// one that stays.
    #[test]
    fn texts_are_in_the_code_page_there_is() {
        let dir = tempfile::tempdir().unwrap();
        write_translations(&dir.path().join("LANG"));
        for _ in 0..200 {
            let l = program("ja");
            code_page(&l, 1208);
            l.load_translations(0, &ModuleFile::Host(dir.path().join("APP.EXE").to_string_lossy().into_owned()));
            std::thread::scope(|s| for cp in [932, 437] { let l = &l; s.spawn(move || assert_eq!(l.dos_set_process_cp(cp), 0)); });
            let cp = l.shared.active_codepage.load(Ordering::SeqCst);
            assert_eq!(strings(&l, 0, cp)[0], if cp == 932 { "ファイル" } else { "File" });
        }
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
