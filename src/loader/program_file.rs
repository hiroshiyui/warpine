// SPDX-License-Identifier: GPL-3.0-or-later

//! Programs' files: where `DosExecPgm`, `DosStartSession`, `WinStartApp`
//! and `DosQueryAppType` find one, and what its header says, before any
//! process is made for it (ADR-0247).

use std::io::{Read, Seek, SeekFrom};
use std::process::Command;

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::SharedState;
use crate::lx::LxFile;

/// The program `warpine` runs as its built-in shell (main.rs): what an
/// asynchronous `DosExecPgm` of CMD.EXE starts.
const BUILTIN_SHELL_ARG: &str = "CMD.EXE";
/// What a program's name without an extension gets for `DosQueryAppType`.
pub(super) const DEFAULT_EXTENSION: &str = ".EXE";
/// A new header's flags that say what screen a program wants (`FAPPTYP_*`
/// 1 to 3), in LX, WE and NE files, and their place.
const HEADER_APP_TYPE: u32 = 0x0000_0700;
const HEADER_APP_TYPE_SHIFT: u32 = 8;
/// The flags' place in an NE header, 16 bits, and those read: a program
/// bound for DOS too, a library.
const NE_FLAGS: u64 = 0x0C;
const NE_BOUND: u32 = 0x0800;
const NE_LIBRARY: u32 = 0x8000;

/// Whether `prog_name` names Warpine's built-in shell, CMD.EXE (or
/// OS2SHELL.EXE), in any folder.
pub(super) fn is_builtin_shell(prog_name: &str) -> bool {
    let base = prog_name.rsplit(['\\', '/']).next().unwrap_or(prog_name);
    base.eq_ignore_ascii_case("CMD.EXE") || base.eq_ignore_ascii_case("OS2SHELL.EXE")
}

/// Why a 16-bit program is refused (ADR-0220; Warpine's own words).
pub const NO_16_BIT_PROGRAMS: &str =
    "it is a 16-bit OS/2 1.x program, and Warpine no longer runs those (the real OS/2 does, in a virtual machine)";

/// The signature of `file`'s new header: at the MZ header's `e_lfanew`, or
/// at the file's start without an MZ stub. The file is left at its start,
/// where the parsers read from.
pub(crate) fn new_header_signature(file: &mut (impl Read + Seek + ?Sized)) -> Option<[u8; 2]> {
    let found = new_header(file);
    file.rewind().ok()?;
    found.map(|(signature, _)| signature)
}

/// The new header's signature and place, leaving the file where it read
/// last.
fn new_header(file: &mut (impl Read + Seek + ?Sized)) -> Option<([u8; 2], u64)> {
    /// `e_lfanew`'s place in the MZ header.
    const E_LFANEW: u64 = 0x3C;
    let first = word_at(file, 0)?;
    if &first != b"MZ" { return Some((first, 0)); }
    let (low, high) = (word_at(file, E_LFANEW)?, word_at(file, E_LFANEW + 2)?);
    let at = u64::from(u32::from_le_bytes([low[0], low[1], high[0], high[1]]));
    word_at(file, at).map(|signature| (signature, at))
}

fn word_at(file: &mut (impl Read + Seek + ?Sized), at: u64) -> Option<[u8; 2]> {
    let mut word = [0u8; 2];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut word).ok().map(|()| word)
}

/// What a program's file is, by its header.
#[derive(Debug)]
pub(crate) enum Program {
    /// An LX or a WE file, parsed.
    Os2(Box<LxFile>),
    /// A 16-bit OS/2 file, with its flags.
    SixteenBit(u32),
    /// An MZ file with no OS/2 header: a program of DOS, or of Windows.
    Dos,
    /// A `.WAP` file (ADR-0165).
    Package,
    /// Warpine's own shell, which has no file.
    Shell,
}

impl Program {
    /// Read the header of `file`: a file that has none is
    /// `ERROR_INVALID_EXE_SIGNATURE`, a damaged one `ERROR_BAD_FORMAT`; else
    /// the error of the file that cannot be read.
    pub(super) fn read(shared: &SharedState, file: &ProgramFile) -> Result<Program, u32> {
        if file.is_shell() { return Ok(Program::Shell); }
        let unreadable = |e: std::io::Error| super::vfs::Os2Error::of_host(&e).0;
        let mut f = file.module().open(shared).map_err(unreadable)?;
        let first = word_at(&mut *f, 0);
        let is_wap = matches!(file, ProgramFile::Host(p) if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("wap")));
        if is_wap && first == Some(*b"PK") { return Ok(Program::Package); }
        match new_header(&mut *f) {
            Some((signature, _)) if matches!(&signature, b"LX" | b"WE") => {
                f.rewind().map_err(unreadable)?;
                LxFile::parse_any(&mut *f).map(|lx| Program::Os2(Box::new(lx))).map_err(|e| {
                    log::warn!("{}: {e}", file.module());
                    ERROR_BAD_FORMAT
                })
            }
            Some((signature, at)) if &signature == b"NE" => {
                Ok(Program::SixteenBit(word_at(&mut *f, at.saturating_add(NE_FLAGS)).map_or(0, |w| u32::from(u16::from_le_bytes(w)))))
            }
            _ if first == Some(*b"MZ") => Ok(Program::Dos),
            _ => Err(ERROR_INVALID_EXE_SIGNATURE),
        }
    }

    /// `Ok` when it can be started, else the error `DosExecPgm` gives: a
    /// library or a driver, a file the linker found errors in, a program of
    /// another system, a 16-bit one (ADR-0220).
    pub(super) fn may_start(&self) -> Result<(), u32> {
        match self {
            Program::Os2(lx) if lx.header.module_flags & crate::lx::MODULE_LINK_ERRORS != 0 => Err(ERROR_EXE_MARKED_INVALID),
            Program::Os2(lx) if lx.header.module_flags & crate::lx::MODULE_TYPE != 0 => Err(ERROR_INVALID_MODULETYPE),
            Program::Os2(_) | Program::Package | Program::Shell => Ok(()),
            Program::SixteenBit(_) => Err(ERROR_BAD_EXE_FORMAT),
            Program::Dos => Err(ERROR_INVALID_EXE_SIGNATURE),
        }
    }

    /// `DosQueryAppType`'s flags, or its error.
    pub(super) fn app_type(&self) -> Result<u32, u32> {
        let screen = |flags: u32| (flags & HEADER_APP_TYPE) >> HEADER_APP_TYPE_SHIFT;
        let lx = match self {
            Program::Os2(lx) => lx,
            // A library's other bits are 0.
            Program::SixteenBit(flags) if flags & NE_LIBRARY != 0 => return Ok(FAPPTYP_DLL),
            Program::SixteenBit(flags) => return Ok(screen(*flags) | if flags & NE_BOUND != 0 { FAPPTYP_BOUND } else { 0 }),
            Program::Dos => return Ok(FAPPTYP_DOS),
            // Its manifest names the program (Warpine's own choice).
            Program::Package => return Ok(FAPPTYP_NOTSPEC),
            Program::Shell => return Ok(FAPPTYP_WINDOWCOMPAT | FAPPTYP_32BIT),
        };
        let flags = lx.header.module_flags;
        if flags & crate::lx::MODULE_LINK_ERRORS != 0 { return Err(ERROR_EXE_MARKED_INVALID); }
        let kind = match flags & crate::lx::MODULE_TYPE {
            crate::lx::MODULE_LIBRARY => FAPPTYP_DLL,
            crate::lx::MODULE_PROTECTED_LIBRARY => FAPPTYP_DLL | FAPPTYP_PROTDLL,
            crate::lx::MODULE_PHYSICAL_DRIVER => FAPPTYP_PHYSDRV,
            crate::lx::MODULE_VIRTUAL_DRIVER => FAPPTYP_VIRTDRV,
            // A WE program that says nothing is a text one (ADR-0180).
            _ if lx.we.is_some() && screen(flags) == FAPPTYP_NOTSPEC => FAPPTYP_NOTWINDOWCOMPAT,
            _ => screen(flags),
        };
        Ok(kind | FAPPTYP_32BIT | if lx.we.is_some() { WRP_FAPPTYP_WE } else { 0 })
    }
}

/// Whether program file `file` is one a child `warpine` runs.
#[cfg(test)]
pub(super) fn is_executable(shared: &SharedState, file: &ProgramFile) -> bool {
    Program::read(shared, file).and_then(|p| p.may_start()).is_ok()
}

impl super::Loader {
    /// The program `name` names, as `DosExecPgm` and `DosQueryAppType` look
    /// for it: one with a drive or a folder is that file; a plain name is
    /// looked for in the current directory, then in the directories of the
    /// process's `PATH`, passing over folders of that name. `extension` is
    /// what a name without one gets.
    pub(super) fn find_program(&self, name: &str, extension: &str) -> Result<ProgramFile, u32> {
        if name.is_empty() { return Err(ERROR_FILE_NOT_FOUND); }
        let file = name.rsplit(['\\', '/', ':']).next().unwrap_or(name);
        let name = if file.contains('.') { name.to_string() } else { format!("{name}{extension}") };
        // CMD.EXE / OS2SHELL.EXE are Warpine's built-in shell: a child
        // process as any other (`warpine CMD.EXE`: main.rs), with its own
        // process id for DosWaitChild and DosKillProcess (code review
        // 2026-12-08). Run synchronously from a program in a window it gets
        // the window's keys (`key_relay.rs`, ADR-0014 addendum), so it no
        // longer runs in this process.
        if is_builtin_shell(&name) { return Ok(ProgramFile::Host(BUILTIN_SHELL_ARG.into())); }
        if name.contains(['\\', '/', ':']) { return self.program_at(&name); }
        // No program there, but perhaps in the next directory.
        let missing = |name: &str, rc: u32| match rc {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => true,
            ERROR_ACCESS_DENIED => self.is_folder(name),
            _ => false,
        };
        let here = match self.program_at(&name) {
            Err(rc) if missing(&name, rc) => rc,
            found => return found,
        };
        let path = super::modpath::split_path(&self.env_value("PATH").unwrap_or_default());
        for dir in path {
            let name = super::modpath::join_path(&dir, &name);
            match self.program_at(&name) {
                Err(rc) if missing(&name, rc) => {}
                found => return found,
            }
        }
        Err(here)
    }

    fn is_folder(&self, name: &str) -> bool {
        self.shared.drive_mgr.lock_or_recover().query_path_info(name, 1).is_ok_and(|there| there.attributes.contains(super::vfs::FileAttribute::DIRECTORY))
    }

    /// The program that is the file `name`, or why there is none to read.
    fn program_at(&self, name: &str) -> Result<ProgramFile, u32> {
        let found = self.resolve_program(name).filter(|file| !matches!(file, ProgramFile::Host(p) if !p.is_file()));
        let dm = self.shared.drive_mgr.lock_or_recover();
        match found {
            Some(file) => dm.need_read(name).map(|()| file).map_err(|e| e.0),
            None => match dm.query_path_info(name, 1) {
                Ok(there) if there.attributes.contains(super::vfs::FileAttribute::DIRECTORY) => Err(ERROR_ACCESS_DENIED),
                // A name no file may have is no program's: neither call
                // has an error for it (Control Program Reference).
                Ok(_) | Err(super::vfs::Os2Error::INVALID_NAME) => Err(ERROR_FILE_NOT_FOUND),
                Err(e) => Err(e.0),
            },
        }
    }

    /// The error of a WE program that needs calls Warpine does not have,
    /// and its message (ADR-0245). A DLL it lacks is found out by its own
    /// process.
    pub(super) fn refused_for_calls(&self, file: &ProgramFile, program: &Program) -> Option<(u32, String)> {
        match program {
            Program::Os2(lx) if lx.we.is_some() => super::missing::refused_program(&file.module().file_name().to_ascii_uppercase(), lx),
            _ => None,
        }
    }

    /// DosQueryAppType (ordinal 323): what kind of program a file is, by
    /// its header (Control Program Programming Reference).
    pub fn dos_query_app_type(&self, psz_name: u32, p_flags: u32) -> u32 {
        // Its outputs, checked before it takes or makes anything (ADR-0193 rule 6).
        if !self.guest_output_ok(p_flags, 4) { return ERROR_INVALID_PARAMETER; }
        let name = self.read_guest_string(psz_name);
        log::debug!("  DosQueryAppType('{}')", name);
        let kind = self.find_program(&name, DEFAULT_EXTENSION).and_then(|file| Program::read(&self.shared, &file)).and_then(|p| p.app_type());
        match kind {
            Ok(flags) => { self.write_out::<u32>(p_flags, flags); NO_ERROR }
            // The call's own words for a file that does not open, and for a
            // drive that is not there.
            Err(ERROR_ACCESS_DENIED) => ERROR_OPEN_FAILED,
            Err(ERROR_PATH_NOT_FOUND) if !self.has_drive_of(&name) => ERROR_INVALID_DRIVE,
            Err(rc) => rc,
        }
    }

    /// Whether the drive a path names, if any, is there.
    fn has_drive_of(&self, path: &str) -> bool {
        let drive = path.split_once(':').and_then(|(letter, _)| letter.bytes().next()).map(|l| l.to_ascii_uppercase().wrapping_sub(b'A'));
        drive.is_none_or(|drive| self.shared.drive_mgr.lock_or_recover().backend(drive).is_ok())
    }

    /// The file of program `prog_name` (DosExecPgm, WinStartApp,
    /// DosQueryAppType): resolved via the DriveManager VFS (C:\ → host
    /// path, case-insensitive lookup, per-drive current directory, etc.).
    /// The program's own OS/2 name (what a shell starts to run a copy of
    /// itself, as 4OS2 does for a pipe) is its host executable. A package's
    /// process finds the programs in its package's folder there (ADR-0165).
    pub(crate) fn resolve_program(&self, prog_name: &str) -> Option<ProgramFile> {
        if let Some(found) = self.packaged_program(prog_name) { return Some(found); }
        if let Some(found) = self.program_in_package(prog_name) { return Some(found); }
        let own = (!prog_name.is_empty() && prog_name.eq_ignore_ascii_case(&self.os2_exe_path()))
            .then(|| std::fs::canonicalize(&*self.shared.exe_name.lock_or_recover()).ok())
            .flatten();
        own.or_else(|| self.shared.drive_mgr.lock_or_recover().resolve_to_host_path(prog_name)).map(ProgramFile::Host)
    }

    /// `prog_name` as a program in this process's package: a file in the
    /// package's folder.
    fn packaged_program(&self, prog_name: &str) -> Option<ProgramFile> {
        let folder = self.shared.package_folder.lock_or_recover().clone()?;
        let dm = self.shared.drive_mgr.lock_or_recover();
        let os2 = dm.qualified_name(prog_name).ok()?;
        let rel = os2.get(..folder.len()).filter(|f| f.eq_ignore_ascii_case(&folder))
            .and_then(|_| os2[folder.len()..].strip_prefix('\\')).filter(|r| !r.is_empty())?;
        if !dm.is_file_path(&os2) { return None; }
        let package = std::fs::canonicalize(&*self.shared.exe_name.lock_or_recover()).ok()?;
        Some(ProgramFile::Packaged { package, program: rel.replace('\\', "/"), os2 })
    }

    /// `prog_name` as a program inside a package, named from outside it
    /// (ADR-0170 addendum): a folder of its OS/2 path is a `.WAP` file, and
    /// the rest of the path names a file in that package
    /// (`C:\WARPINE\APPS\X.WAP\BIN\TOOL.EXE`). The package runs it
    /// under its own manifest, as it runs its main program.
    fn program_in_package(&self, prog_name: &str) -> Option<ProgramFile> {
        program_in_package_at(&self.shared, prog_name)
    }
}

/// A qualified OS/2 name split at its first folder ending in `.WAP`: the
/// package's name and the path after it (not empty); None without one.
pub(crate) fn split_package_name(os2: &str) -> Option<(&str, &str)> {
    let ext = super::vfs_package::PACKAGE_EXTENSION;
    os2.match_indices('\\').map(|(i, _)| i).find(|&i| {
        i >= ext.len() && os2.get(i - ext.len()..i).is_some_and(|e| e.eq_ignore_ascii_case(ext))
    }).map(|i| (&os2[..i], &os2[i + 1..])).filter(|(_, rest)| !rest.is_empty())
}

/// A program inside a `.WAP` file, named from outside the package by its
/// path through the `.WAP` (ADR-0170 addendum): the package's host file
/// (checked beneath its drive's root) and the program's path in it. Used
/// by `DosExecPgm` and CMD.EXE alike.
pub(crate) fn program_in_package_at(shared: &super::SharedState, prog_name: &str) -> Option<ProgramFile> {
    let os2 = shared.drive_mgr.lock_or_recover().qualified_name(prog_name).ok()?;
    let (wap, program) = split_package_name(&os2)?;
    let (host, opened) = {
        let dm = shared.drive_mgr.lock_or_recover();
        (dm.resolve_to_host_path(wap)?, dm.open_host_file(wap, super::vfs::HostOpen::Read).ok()?)
    };
    if !host.is_file() { return None; }
    let package = std::fs::canonicalize(host).ok()?;
    // The path the child is given must name the file opened beneath the
    // drive's root (the same device and inode): a link swapped in after
    // the check leads nowhere (ADR-0009 addendum 2026-12-10).
    use std::os::unix::fs::MetadataExt;
    let (a, b) = (opened.metadata().ok()?, std::fs::metadata(&package).ok()?);
    if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
        log::warn!("SECURITY: {wap}: its host path does not name the file checked; not started");
        return None;
    }
    let program = super::vfs_package::program_in_package(&package, program)?;
    // The child opens the path again: it runs it only if it is this
    // file (ADR-0009 addendum 2026-12-13).
    Some(ProgramFile::InPackage { package, program, identity: (a.dev(), a.ino()) })
}

/// A program's file, as `resolve_program` finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProgramFile {
    /// A host file.
    Host(std::path::PathBuf),
    /// A program of this process's package (ADR-0165): the package's host
    /// file, the program's path in it (`/` between parts) and its OS/2 path.
    Packaged { package: std::path::PathBuf, program: String, os2: String },
    /// A program inside a package named from outside it (ADR-0170
    /// addendum: the `.WAP`'s OS/2 path, then the program's path in it):
    /// the package's host file and the program's path in it.
    /// `identity`: the package file's `(device, inode)` as checked beneath
    /// the drive's root, which the child holds the file it opens to.
    InPackage { package: std::path::PathBuf, program: String, identity: (u64, u64) },
}

impl ProgramFile {
    /// Whether it is Warpine's built-in shell.
    fn is_shell(&self) -> bool { matches!(self, ProgramFile::Host(p) if p.as_os_str() == BUILTIN_SHELL_ARG) }

    /// The file as the loader reads it.
    pub(crate) fn module(&self) -> super::lx_loader::ModuleFile {
        match self {
            ProgramFile::Host(p) => super::lx_loader::ModuleFile::Host(p.to_string_lossy().into_owned()),
            ProgramFile::Packaged { os2, .. } => super::lx_loader::ModuleFile::Drive(os2.clone()),
            ProgramFile::InPackage { package, program, .. } => super::lx_loader::ModuleFile::InPackage {
                package: package.to_string_lossy().into_owned(), path: program.clone() },
        }
    }

    /// Whether the program gets the files its starter has open: not when
    /// its manifest or its permissions file says what it may reach (another
    /// package's, `PROG.PERMISSIONS`), as an open file is more than that
    /// (ADR-0247; Warpine's own rule). What it gets as standard input and
    /// output it has all the same.
    pub(crate) fn takes_files(&self) -> bool {
        match self {
            ProgramFile::Packaged { .. } => true,
            ProgramFile::InPackage { .. } => false,
            ProgramFile::Host(p) => !crate::is_package(p) && crate::permissions_file(p).is_none(),
        }
    }

    /// Name the program on a child's command line: its host file, or the
    /// package's with the program named in the child's environment (it
    /// mounts the package and runs that program).
    pub(crate) fn command_arg(&self, cmd: &mut Command) {
        // Never an option of Warpine's, whatever a guest names (ADR-0225).
        cmd.arg(crate::settings::start::END_OF_OPTIONS);
        match self {
            ProgramFile::Host(p) => { cmd.arg(p); }
            ProgramFile::Packaged { package, program, .. } => {
                cmd.arg(package);
                cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program);
            }
            ProgramFile::InPackage { package, .. } => {
                cmd.arg(package);
                self.package_env(cmd);
            }
        }
    }

    /// The environment a program of a package is started with (its path
    /// in the package; for one named from outside it, the package file's
    /// identity), after `inherit::admit_child`, which takes them from every
    /// child's environment.
    fn package_env(&self, cmd: &mut Command) {
        match self {
            ProgramFile::Host(_) => {}
            ProgramFile::Packaged { program, .. } => { cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program); }
            ProgramFile::InPackage { program, identity, .. } => {
                cmd.env(super::inherit::PACKAGE_PROGRAM_ENV, program);
                cmd.env(super::inherit::PACKAGE_IDENTITY_ENV, super::inherit::package_identity_value(*identity));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;

    /// A loader whose drive C is `folder`.
    fn on(folder: &std::path::Path) -> Loader {
        let loader = Loader::new_mock();
        let c = super::super::vfs_hostdir::HostDirBackend::new(folder.to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        loader
    }

    /// A file of `signature` with `flags` in its header, without a stub.
    fn module(signature: &[u8; 2], flags: u32) -> Vec<u8> {
        /// A WE header's extension: its offset, its size, its first field
        /// and the image's address.
        const EXTENSION: [(usize, u32); 5] = [(0x40, 0xC4), (0xB0, 0x200), (0x200, 0x28), (0x204, 0x0001_0001), (0x208, 0x0001_0000)];
        let mut file = vec![0u8; 0x400];
        file[..2].copy_from_slice(signature);
        file[0x10..0x14].copy_from_slice(&flags.to_le_bytes());
        if signature == b"WE" {
            for (at, value) in EXTENSION { file[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
        }
        file
    }

    /// `DosQueryAppType` of `name`, and `DosExecPgm`'s look at it.
    fn asked(l: &Loader, name: &str) -> (Result<u32, u32>, u32) {
        let (p_name, p_out) = (0x3000u32, 0x3100u32);
        l.guest_write_bytes(p_name, format!("{name}\0").as_bytes()).unwrap();
        l.guest_write::<u32>(p_out, 0xDEAD).unwrap();
        let rc = l.dos_query_app_type(p_name, p_out);
        let flags = l.guest_read::<u32>(p_out).unwrap();
        assert!(rc == NO_ERROR || flags == 0xDEAD, "{name}: a failed call writes nothing");
        let start = l.find_program(name, "").and_then(|file| Program::read(&l.shared, &file)).and_then(|p| p.may_start());
        (if rc == NO_ERROR { Ok(flags) } else { Err(rc) }, start.err().unwrap_or(NO_ERROR))
    }

    /// The review of round 6b: a folder of the program's name in the current
    /// directory kept the `PATH` from being searched.
    #[test]
    fn a_folder_of_the_name_is_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let l = on(dir.path());
        for folder in ["TOOL.EXE", "FIRST/TOOL.EXE", "BIN", "ONLY.EXE"] { std::fs::create_dir_all(dir.path().join(folder)).unwrap(); }
        std::fs::write(dir.path().join("BIN/TOOL.EXE"), module(b"LX", 0)).unwrap();
        l.guest_write_bytes(0x3200, b"PATH=C:\\FIRST;C:\\BIN\0\0").unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_ENV_OFFSET, 0x3200).unwrap();
        assert!(matches!(l.find_program("TOOL.EXE", ""), Ok(ProgramFile::Host(p)) if p.ends_with("BIN/TOOL.EXE")), "the one in PATH");
        assert_eq!(l.find_program("ONLY.EXE", "").err(), Some(ERROR_ACCESS_DENIED), "a folder and nothing else");
        assert_eq!(l.find_program("C:\\TOOL.EXE", "").err(), Some(ERROR_ACCESS_DENIED), "named with its place");
    }

    /// ADR-0247: what a file is, and why it is not started, by its header.
    #[test]
    fn each_kind_of_file_has_its_type_and_its_error() {
        use crate::lx::{MODULE_LIBRARY, MODULE_LINK_ERRORS, MODULE_PHYSICAL_DRIVER, MODULE_PROTECTED_LIBRARY, MODULE_VIRTUAL_DRIVER};
        let dir = tempfile::tempdir().unwrap();
        let l = on(dir.path());
        let lx = |flags| module(b"LX", flags);
        let ne = |flags: u32| { let mut f = module(b"NE", 0); f[0x0C..0x10].copy_from_slice(&flags.to_le_bytes()); f };
        let is = FAPPTYP_32BIT;
        for (file, kind, start) in [
            (lx(0), Ok(is), NO_ERROR),
            (lx(0x100), Ok(is | FAPPTYP_NOTWINDOWCOMPAT), NO_ERROR),
            (lx(0x200), Ok(is | FAPPTYP_WINDOWCOMPAT), NO_ERROR),
            (lx(0x300), Ok(is | 3), NO_ERROR),
            (module(b"WE", 0), Ok(is | FAPPTYP_NOTWINDOWCOMPAT | WRP_FAPPTYP_WE), NO_ERROR),
            (module(b"WE", 0x300), Ok(is | 3 | WRP_FAPPTYP_WE), NO_ERROR),
            (lx(MODULE_LIBRARY | 0x300), Ok(is | FAPPTYP_DLL), ERROR_INVALID_MODULETYPE),
            (lx(MODULE_PROTECTED_LIBRARY), Ok(is | FAPPTYP_DLL | FAPPTYP_PROTDLL), ERROR_INVALID_MODULETYPE),
            (lx(MODULE_PHYSICAL_DRIVER), Ok(is | FAPPTYP_PHYSDRV), ERROR_INVALID_MODULETYPE),
            (lx(MODULE_VIRTUAL_DRIVER), Ok(is | FAPPTYP_VIRTDRV), ERROR_INVALID_MODULETYPE),
            (lx(MODULE_LINK_ERRORS), Err(ERROR_EXE_MARKED_INVALID), ERROR_EXE_MARKED_INVALID),
            (ne(0x100), Ok(FAPPTYP_NOTWINDOWCOMPAT), ERROR_BAD_EXE_FORMAT),
            (ne(0x900), Ok(FAPPTYP_NOTWINDOWCOMPAT | FAPPTYP_BOUND), ERROR_BAD_EXE_FORMAT),
            (ne(0x8000), Ok(FAPPTYP_DLL), ERROR_BAD_EXE_FORMAT),
            ([b"MZ".as_slice(), &[0; 0x100]].concat(), Ok(FAPPTYP_DOS), ERROR_INVALID_EXE_SIGNATURE),
            (b"MZ".to_vec(), Ok(FAPPTYP_DOS), ERROR_INVALID_EXE_SIGNATURE),
            (b"LX".to_vec(), Err(ERROR_BAD_FORMAT), ERROR_BAD_FORMAT),
            (b"a text".to_vec(), Err(ERROR_INVALID_EXE_SIGNATURE), ERROR_INVALID_EXE_SIGNATURE),
            (Vec::new(), Err(ERROR_INVALID_EXE_SIGNATURE), ERROR_INVALID_EXE_SIGNATURE),
        ] {
            std::fs::write(dir.path().join("A.EXE"), &file).unwrap();
            assert_eq!(asked(&l, "C:\\A.EXE"), (kind, start), "{:x?}", &file[..file.len().min(20)]);
        }
        assert_eq!(asked(&l, "CMD"), (Ok(is | FAPPTYP_WINDOWCOMPAT), ERROR_FILE_NOT_FOUND), "the shell, with its extension added");
        assert_eq!(asked(&l, "C:\\OS2\\CMD.EXE"), (Ok(is | FAPPTYP_WINDOWCOMPAT), NO_ERROR));
    }

    /// ADR-0247: a plain name is looked for in the current directory, then
    /// along `PATH`; one with a folder is that file. Only `DosQueryAppType`
    /// adds an extension.
    #[test]
    fn a_plain_name_is_looked_for_along_the_path() {
        let dir = tempfile::tempdir().unwrap();
        let l = on(dir.path());
        for folder in ["HERE", "ONE", "TWO"] { std::fs::create_dir(dir.path().join(folder)).unwrap(); }
        let put = |at: &str, kind: u32| std::fs::write(dir.path().join(at), module(b"LX", kind << 8)).unwrap();
        l.guest_write_bytes(0x3200, b"PATH=Q:\\;C:\\NONE;C:\\ONE;C:\\TWO\\\0\0").unwrap();
        l.guest_write::<u32>(PIB_BASE + PIB_ENV_OFFSET, 0x3200).unwrap();
        l.shared.drive_mgr.lock_or_recover().set_current_dir("C:\\HERE").unwrap();
        let not_there = (Err(ERROR_FILE_NOT_FOUND), ERROR_FILE_NOT_FOUND);
        assert_eq!(asked(&l, "PROG.EXE"), not_there);
        put("TWO/PROG.EXE", 1);
        assert_eq!(asked(&l, "PROG.EXE"), (Ok(FAPPTYP_32BIT | 1), NO_ERROR), "a later folder of the path");
        put("ONE/PROG.EXE", 2);
        assert_eq!(asked(&l, "PROG.EXE").0, Ok(FAPPTYP_32BIT | 2), "an earlier one");
        std::fs::write(dir.path().join("HERE/PROG.EXE"), b"no program").unwrap();
        assert_eq!(asked(&l, "PROG.EXE").1, ERROR_INVALID_EXE_SIGNATURE, "the current directory first, whatever is there");
        std::fs::remove_file(dir.path().join("HERE/PROG.EXE")).unwrap();
        assert_eq!(asked(&l, "PROG"), (Ok(FAPPTYP_32BIT | 2), ERROR_FILE_NOT_FOUND), "without an extension");
        assert_eq!(asked(&l, "C:PROG.EXE"), not_there, "a drive: there alone");
        assert_eq!(asked(&l, "..\\TWO\\PROG.EXE").0, Ok(FAPPTYP_32BIT | 1));
        assert_eq!(asked(&l, "TWO\\PROG.EXE"), (Err(ERROR_PATH_NOT_FOUND), ERROR_PATH_NOT_FOUND));
        assert_eq!(asked(&l, "Q:\\PROG.EXE").0, Err(ERROR_INVALID_DRIVE));
        assert_eq!(asked(&l, "C:\\ONE"), (Err(ERROR_FILE_NOT_FOUND), ERROR_ACCESS_DENIED), "a folder, and ONE.EXE");
        assert_eq!(asked(&l, ""), not_there);
        for impossible in ["PR*G.EXE", "C:\\TWO\\PR?G.EXE", "PROG|.EXE"] { assert_eq!(asked(&l, impossible), not_there, "{impossible}"); }
    }

    /// DosQueryAppType resolves paths through the DriveManager VFS and
    /// gives the type an MZ+LX executable's header has.
    #[test]
    fn test_dos_query_app_type_lx_exe() {
        let path = "samples/hello/hello.exe";
        if !std::path::Path::new(path).exists() { return; }

        let loader = Loader::new_mock();
        // Mount C: → samples/hello/ so "C:\hello.exe" resolves correctly
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new("samples/hello".into()).unwrap()));
        }
        // Write "C:\hello.exe" into guest memory at address 0x3000
        let name = b"C:\\hello.exe\0";
        loader.guest_write_bytes(0x3000, name).unwrap();
        let p_flags = 0x3100u32;
        loader.guest_write::<u32>(p_flags, 0xDEAD).unwrap();

        let rc = loader.dos_query_app_type(0x3000, p_flags);
        assert_eq!(rc, 0, "DosQueryAppType should return NO_ERROR");
        let flags = loader.guest_read::<u32>(p_flags).unwrap();
        assert_eq!(flags, FAPPTYP_32BIT | FAPPTYP_WINDOWCOMPAT);
    }

    /// A name through a package's file (ADR-0170 addendum) splits at its
    /// first folder ending in `.WAP`, any case; without the rest, or
    /// without such a folder, it is no such name.
    #[test]
    fn names_through_a_package_split_at_the_wap() {
        assert_eq!(split_package_name("C:\\APPS\\X.WAP\\BIN\\T.EXE"), Some(("C:\\APPS\\X.WAP", "BIN\\T.EXE")));
        assert_eq!(split_package_name("C:\\APPS\\x.wap\\T.EXE"), Some(("C:\\APPS\\x.wap", "T.EXE")));
        assert_eq!(split_package_name("C:\\A.WAP\\B.WAP\\T.EXE"), Some(("C:\\A.WAP", "B.WAP\\T.EXE")), "the first one");
        assert_eq!(split_package_name("C:\\APPS\\X.WAP"), None, "the package itself");
        assert_eq!(split_package_name("C:\\APPS\\X.WAP\\"), None);
        assert_eq!(split_package_name("C:\\APPS\\XWAP\\T.EXE"), None);
        assert_eq!(split_package_name("C:\\.WAP\\T.EXE"), Some(("C:\\.WAP", "T.EXE")));
        assert_eq!(split_package_name(".WAP\\T.EXE"), Some((".WAP", "T.EXE")));
    }

    /// A program inside a package's file, named from outside it
    /// (ADR-0170 addendum): `DosExecPgm`, `WinStartApp` and
    /// `DosQueryAppType` find it and read it from inside the package; a
    /// file it does not hold, a path out of it, a folder, or the same name
    /// through a file that is no package find nothing.
    #[test]
    fn a_program_inside_a_package_is_named_through_its_file() {
        // An MZ stub whose e_lfanew (0x3C) points at an LX header.
        let mut tool = vec![0u8; 0x140];
        tool[..2].copy_from_slice(b"MZ");
        tool[0x3C] = 0x40;
        tool[0x40..0x42].copy_from_slice(b"LX");
        tool[0x51] = 1;
        let files: Vec<(String, Vec<u8>)> = [("WAP.TOML", &b"[package]\n"[..]), ("BIN/Tool.EXE", &tool[..]), ("BIN/NOTE.TXT", b"note")]
            .iter().map(|(n, d)| (n.to_string(), d.to_vec())).collect();
        let c = tempfile::TempDir::new().unwrap();
        std::fs::create_dir_all(c.path().join("APPS")).unwrap();
        std::fs::write(c.path().join("APPS/X.WAP"), crate::wap::zip::write(&files).unwrap()).unwrap();
        std::fs::write(c.path().join("APPS/JUNK.WAP"), b"not a package").unwrap();
        let loader = Loader::new_mock();
        loader.shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.path().to_path_buf()).unwrap()));
        let wap = c.path().join("APPS/X.WAP").canonicalize().unwrap();
        let found = loader.resolve_program("c:\\apps\\x.wap\\bin\\tool.exe");
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(&wap).unwrap();
        let identity = (meta.dev(), meta.ino());
        assert_eq!(found, Some(ProgramFile::InPackage { package: wap.clone(), program: "BIN/Tool.EXE".into(), identity }),
                   "spelled as the package spells it, with the file's identity");
        let mut bytes = Vec::new();
        found.unwrap().module().open(&loader.shared).unwrap().read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, tool, "read from inside the package");
        loader.shared.drive_mgr.lock_or_recover().set_current_dir("C:\\APPS").unwrap();
        assert!(loader.resolve_program("X.WAP\\BIN\\TOOL.EXE").is_some(), "relative to the current directory");
        for none in ["C:\\APPS\\X.WAP\\BIN\\NONE.EXE", "C:\\APPS\\X.WAP\\BIN", "C:\\APPS\\X.WAP\\..\\X.WAP",
                     "C:\\APPS\\JUNK.WAP\\BIN\\TOOL.EXE", "C:\\APPS\\NONE.WAP\\BIN\\TOOL.EXE"] {
            assert!(!matches!(loader.resolve_program(none), Some(ProgramFile::InPackage { .. })), "{none}");
        }
        // Its type, read from inside the package; a file there that is no
        // program is not one.
        loader.guest_write_bytes(0x3000, b"C:\\APPS\\X.WAP\\BIN\\TOOL.EXE\0").unwrap();
        loader.guest_write::<u32>(0x3100, 0xDEAD).unwrap();
        assert_eq!(loader.dos_query_app_type(0x3000, 0x3100), 0);
        assert_eq!(loader.guest_read::<u32>(0x3100).unwrap(), FAPPTYP_32BIT | FAPPTYP_NOTWINDOWCOMPAT);
        loader.guest_write_bytes(0x3000, b"C:\\APPS\\X.WAP\\BIN\\NOTE.TXT\0").unwrap();
        assert_eq!(loader.dos_query_app_type(0x3000, 0x3100), ERROR_INVALID_EXE_SIGNATURE);
        // The child runs the package with the program named.
        let mut cmd = std::process::Command::new("true");
        ProgramFile::InPackage { package: wap.clone(), program: "BIN/Tool.EXE".into(), identity }.command_arg(&mut cmd);
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), [std::ffi::OsStr::new("--"), wap.as_os_str()], "no option of Warpine's");
        let value = super::super::inherit::package_identity_value(identity);
        assert!(cmd.get_envs().any(|(k, v)| k == super::super::inherit::PACKAGE_IDENTITY_ENV && v == Some(std::ffi::OsStr::new(&value))),
                "the child is told which file it may run");
        assert_eq!(super::super::inherit::parse_package_identity(&value), Some(identity));
        assert_eq!(super::super::inherit::parse_package_identity("12"), None);
        assert!(cmd.get_envs().any(|(k, v)| k == super::super::inherit::PACKAGE_PROGRAM_ENV && v == Some(std::ffi::OsStr::new("BIN/Tool.EXE"))));
    }

    #[test]
    fn test_dos_query_app_type_missing_file() {
        let loader = Loader::new_mock();
        {
            let mut dm = loader.shared.drive_mgr.lock_or_recover();
            dm.mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new("samples/hello".into()).unwrap()));
        }
        let name = b"C:\\nonexistent_xyz.exe\0";
        loader.guest_write_bytes(0x3000, name).unwrap();
        let rc = loader.dos_query_app_type(0x3000, 0x3100);
        assert_eq!(rc, 2, "missing file should return ERROR_FILE_NOT_FOUND (2)");
    }

    /// ADR-0220: a 16-bit program is refused by its header alone, before a
    /// child is made, with its name as the failing object; DosQueryAppType
    /// still tells what it is.
    #[test]
    fn a_16_bit_program_is_not_started() {
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let c = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        let mut ne = vec![0u8; 0x90];
        ne[..2].copy_from_slice(b"MZ");
        ne[0x3C] = 0x80;
        ne[0x80..0x82].copy_from_slice(b"NE");
        ne[0x8D] = 1;
        std::fs::write(dir.path().join("OLD.EXE"), &ne).unwrap();
        let (p_name, p_obj, p_type) = (0x3000u32, 0x3100u32, 0x3200u32);
        loader.guest_write_bytes(p_name, b"C:\\OLD.EXE\0").unwrap();
        let started = loader.dos_exec_pgm(p_obj, 32, 0, 0, 0, 0, p_name);
        assert_eq!(started, ERROR_BAD_EXE_FORMAT);
        assert_eq!(loader.read_guest_string(p_obj), "C:\\OLD.EXE");
        assert_eq!(loader.dos_query_app_type(p_name, p_type), NO_ERROR);
        assert_eq!(loader.guest_read::<u32>(p_type), Some(FAPPTYP_NOTWINDOWCOMPAT));
        // Its signature is found without a stub too, and never past the end.
        let sig = |b: &[u8]| new_header_signature(&mut std::io::Cursor::new(b));
        assert_eq!(sig(b"NE\0\0"), Some(*b"NE"));
        assert_eq!(sig(&ne[..0x81]), None);
        assert_eq!(sig(b"MZ"), None);
        assert_eq!(sig(b""), None);
        // The file is back at its start (LIBCN0.DLL did not load).
        let mut file = std::io::Cursor::new(b"LX\0\0");
        assert_eq!((new_header_signature(&mut file), file.position()), (Some(*b"LX"), 0));
    }

    /// A program may have no MZ stub, at both widths.
    #[test]
    fn a_program_without_a_stub_is_one() {
        let loader = super::super::Loader::new_mock();
        let folder = tempfile::tempdir().unwrap();
        for (head, is_one) in [(b"LX", true), (b"WE", true), (b"NE", false), (b"PK", false)] as [(&[u8; 2], bool); 4] {
            let path = folder.path().join("a.exe");
            std::fs::write(&path, module(head, 0)).unwrap();
            assert_eq!(super::is_executable(&loader.shared, &ProgramFile::Host(path)), is_one, "{head:?}");
        }
    }

    /// ADR-0244: what cannot be a program is refused before a child is made
    /// (the call said NO_ERROR for a folder, and the child ended at once).
    #[test]
    fn a_folder_or_a_text_is_not_started() {
        let loader = Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let c = super::super::vfs_hostdir::HostDirBackend::new(dir.path().to_path_buf()).unwrap();
        loader.shared.drive_mgr.lock_or_recover().mount(2, Box::new(c));
        std::fs::create_dir(dir.path().join("FOLDER")).unwrap();
        std::fs::write(dir.path().join("TEXT.EXE"), b"no program").unwrap();
        let (p_name, p_obj) = (0x3000u32, 0x3100u32);
        for (name, error) in [("C:\\FOLDER", ERROR_ACCESS_DENIED), ("C:\\TEXT.EXE", ERROR_INVALID_EXE_SIGNATURE)] {
            loader.guest_write_bytes(p_name, format!("{name}\0").as_bytes()).unwrap();
            assert_eq!(loader.dos_exec_pgm(p_obj, 32, EXEC_ASYNC, 0, 0, 0, p_name), error, "{name}");
            assert_eq!(loader.read_guest_string(p_obj), name);
        }
    }

    /// CMD.EXE and OS2SHELL.EXE in any folder and case are the built-in
    /// shell.
    #[test]
    fn the_builtin_shell_is_found_by_its_name() {
        assert!(super::is_builtin_shell("CMD.EXE"));
        assert!(super::is_builtin_shell("C:\\OS2\\cmd.exe"));
        assert!(super::is_builtin_shell("c:/os2/Os2Shell.Exe"));
        assert!(!super::is_builtin_shell("C:\\CMD.EXE\\X.EXE"));
        assert!(!super::is_builtin_shell("XCMD.EXE"));
    }

    #[test]
    fn executables_are_recognised_by_their_signature() {
        use super::ProgramFile::Host;
        let l = super::super::Loader::new_mock();
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("a.exe");
        std::fs::write(&exe, [b"LX".as_slice(), &[0; 200]].concat()).unwrap();
        assert!(is_executable(&l.shared, &Host(exe)));
        let dos = dir.path().join("dos.exe");
        std::fs::write(&dos, b"MZ\x90\0").unwrap();
        assert!(!is_executable(&l.shared, &Host(dos)), "a DOS program");
        let txt = dir.path().join("a.txt");
        std::fs::write(&txt, b"hello").unwrap();
        assert!(!is_executable(&l.shared, &Host(txt)));
        assert!(!is_executable(&l.shared, &Host(dir.path().join("missing"))));
        // A 16-bit program (ADR-0220), told by its new header.
        let mut ne = vec![0u8; 0x90];
        ne[..2].copy_from_slice(b"MZ");
        ne[0x3C] = 0x80;
        ne[0x80..0x82].copy_from_slice(b"NE");
        let old = dir.path().join("old.exe");
        std::fs::write(&old, &ne).unwrap();
        assert!(!is_executable(&l.shared, &Host(old)), "a 16-bit program");
        assert!(!is_executable(&l.shared, &Host(dir.path().to_path_buf())), "a folder");
        // A package (ADR-0165), by its extension and signature.
        let wap = dir.path().join("App.Wap");
        std::fs::write(&wap, b"PK\x03\x04").unwrap();
        assert!(is_executable(&l.shared, &Host(wap)));
        let zip = dir.path().join("a.zip");
        std::fs::write(&zip, b"PK\x03\x04").unwrap();
        assert!(!is_executable(&l.shared, &Host(zip)), "another ZIP file");
    }
}
