// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The file portal between a package's process and its anchor (ADR-0211
//! decision 3 and its addendum, Warpine's own design).
//!
//! A package's process is confined before its program runs: Landlock's
//! rules cannot be widened, and its mount namespace holds only what its
//! grants named at its start. A file the user picks for it later, in the
//! dialog the Workplace Shell shows, is recorded in the permission store
//! (`permission_store.rs`), which no confined process reaches. The
//! package's anchor, the unconfined process that started it in its
//! namespaces and waits for it, then opens the file on the package's
//! request and passes the open descriptor over a socket pair made at the
//! start. The anchor opens only what the store grants the package's ID,
//! through its own drives, as any open of that file.
//!
//! One request is one packet: a byte of what the open asks (`ASK_*`), then
//! the fully qualified OS/2 path in UTF-8. The answer is one byte: what
//! the open did (an `OpenAction`'s number) with the descriptor, or
//! [`REFUSED`] and the OS/2 error in four more bytes.

use std::os::fd::OwnedFd;
use std::sync::Arc;

use crate::desktop::transport::Conn;
use super::mutex_ext::MutexExt;

use super::vfs::{ExistAction, FileAttribute, NewAction, OpenAction, OpenFlags, OpenMode, Os2Error, SharingMode, VfsResult};

/// The variable naming the portal's descriptor in a package's process:
/// `<fd>:<the anchor's pid>`, as the bus link's.
pub const PORTAL_FD_ENV: &str = "WARPINE_PORTAL_FD";
/// A request's access bits.
const ASK_WRITE: u8 = 1;
const ASK_READ: u8 = 2;
/// A request's bits of what to do with a file that exists.
const ASK_REPLACE: u8 = 4;
const ASK_FAIL_IF_EXISTS: u8 = 8;
/// A request's bit: make the file when it is missing.
const ASK_CREATE: u8 = 16;
/// An answer's first byte when nothing was opened.
const REFUSED: u8 = 0xFF;
/// How long a package's process waits for its anchor's answer.
const ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// A request as its packet.
pub fn encode(path: &str, mode: OpenMode, flags: OpenFlags) -> Vec<u8> {
    let mut ask = match mode {
        OpenMode::ReadOnly => ASK_READ,
        OpenMode::WriteOnly => ASK_WRITE,
        OpenMode::ReadWrite => ASK_READ | ASK_WRITE,
    };
    ask |= match flags.exist_action {
        ExistAction::Open => 0,
        ExistAction::Replace => ASK_REPLACE,
        ExistAction::Fail => ASK_FAIL_IF_EXISTS,
    };
    if flags.new_action == NewAction::Create { ask |= ASK_CREATE; }
    let mut packet = vec![ask];
    packet.extend_from_slice(path.as_bytes());
    packet
}

/// A packet's request: `None` unless it is one [`encode`] makes, for a
/// file's fully qualified path.
pub fn decode(packet: &[u8]) -> Option<(String, OpenMode, OpenFlags)> {
    let (&ask, path) = packet.split_first()?;
    let mode = match ask & (ASK_READ | ASK_WRITE) {
        ASK_READ => OpenMode::ReadOnly,
        ASK_WRITE => OpenMode::WriteOnly,
        both if both == ASK_READ | ASK_WRITE => OpenMode::ReadWrite,
        _ => return None,
    };
    let exist_action = match ask & (ASK_REPLACE | ASK_FAIL_IF_EXISTS) {
        0 => ExistAction::Open,
        ASK_REPLACE => ExistAction::Replace,
        ASK_FAIL_IF_EXISTS => ExistAction::Fail,
        _ => return None,
    };
    if ask & !(ASK_READ | ASK_WRITE | ASK_REPLACE | ASK_FAIL_IF_EXISTS | ASK_CREATE) != 0 { return None; }
    let new_action = if ask & ASK_CREATE != 0 { NewAction::Create } else { NewAction::Fail };
    let path = std::str::from_utf8(path).ok().filter(|p| crate::permission_store::is_file_path(p))?;
    Some((path.to_string(), mode, OpenFlags { exist_action, new_action }))
}

/// Whether an open as asked changes the file or may make it: it needs a
/// grant to write.
fn changes(mode: OpenMode, flags: OpenFlags) -> bool {
    mode != OpenMode::ReadOnly || flags.exist_action == ExistAction::Replace || flags.new_action == NewAction::Create
}

/// The anchor's answer to one request of package `id`: the file opened
/// through the anchor's drives when the store in `store_dir` grants it and
/// the path is one a package may be granted at all.
fn answer(shared: &super::SharedState, store_dir: &std::path::Path, id: &str, packet: &[u8])
    -> VfsResult<(std::fs::File, OpenAction)> {
    let (path, mode, flags) = decode(packet).ok_or(Os2Error::INVALID_PARAMETER)?;
    // Never Warpine's own folders, whatever the store says (decision 2).
    if crate::wap::manifest::parse_file_grant(&path).is_err() { return Err(Os2Error::ACCESS_DENIED); }
    if !crate::permission_store::load(store_dir, id).is_ok_and(|s| s.allows(&path, changes(mode, flags))) {
        return Err(Os2Error::ACCESS_DENIED);
    }
    // Nor what the user denied this package (decision 4).
    if crate::settings::current().packages.get(id).is_some_and(|o| crate::settings::file::denies(o, &path, changes(mode, flags))) {
        return Err(Os2Error::ACCESS_DENIED);
    }
    let mut dm = shared.drive_mgr.lock_or_recover();
    let (handle, action) = dm.open_file(&path, mode, SharingMode::DenyNone, flags, FileAttribute::NORMAL)?;
    let file = dm.clone_host_file(handle);
    let _ = dm.close_file(handle);
    file.map(|f| (f, action)).ok_or(Os2Error::ACCESS_DENIED)
}

/// Serve package `id`'s portal on `conn` until its process ends (the
/// socket closes): the anchor's thread.
pub fn serve(conn: Conn, shared: Arc<super::SharedState>, store_dir: std::path::PathBuf, id: String) {
    use std::os::fd::AsFd;
    while let Ok(Some((packet, _))) = conn.recv() {
        let sent = match answer(&shared, &store_dir, &id, &packet) {
            Ok((file, action)) => {
                log::info!("portal: {id} opens a granted file");
                conn.send(&[action as u8], Some(file.as_fd()))
            }
            Err(e) => {
                let mut refusal = vec![REFUSED];
                refusal.extend_from_slice(&e.0.to_le_bytes());
                conn.send(&refusal, None)
            }
        };
        if sent.is_err() { break; }
    }
}

/// What an answer packet and its descriptor say.
fn read_answer(packet: &[u8], fd: Option<OwnedFd>) -> VfsResult<(std::fs::File, OpenAction)> {
    let action = match packet {
        [1] => OpenAction::Existed,
        [2] => OpenAction::Created,
        [3] => OpenAction::Replaced,
        [REFUSED, a, b, c, d] => return Err(Os2Error(u32::from_le_bytes([*a, *b, *c, *d]).max(1))),
        _ => return Err(Os2Error::ACCESS_DENIED),
    };
    fd.map(|fd| (std::fs::File::from(fd), action)).ok_or(Os2Error::ACCESS_DENIED)
}

/// The portal of a package's process over `conn`, for its drive manager
/// (`DriveManager::set_portal`): one request at a time. Answers carry no
/// request's number, so a request that got none in time ends the portal:
/// its late answer would be read as the next request's, and that file
/// adopted under another name (code review of group A).
pub fn client(conn: Conn) -> Arc<super::vfs::PortalOpen> {
    let _ = conn.set_recv_timeout(Some(ANSWER_TIMEOUT));
    let conn = std::sync::Mutex::new(Some(conn));
    Arc::new(move |path: &str, mode: OpenMode, flags: OpenFlags| {
        let mut held = conn.lock().unwrap_or_else(|e| e.into_inner());
        let link = held.as_ref().ok_or(Os2Error::ACCESS_DENIED)?;
        let answer = link.send(&encode(path, mode, flags), None).ok().and_then(|()| link.recv().ok().flatten());
        match answer {
            Some((packet, fd)) => read_answer(&packet, fd),
            None => {
                log::warn!("portal: no answer; closed for this process");
                *held = None;
                Err(Os2Error::ACCESS_DENIED)
            }
        }
    })
}

/// The portal this process's anchor passed ([`PORTAL_FD_ENV`]), when it
/// did: closed to the programs this process starts.
pub fn inherited() -> Option<Conn> {
    let text = std::env::var(PORTAL_FD_ENV).ok()?;
    // SAFETY: getppid has no preconditions.
    let parent = unsafe { libc::getppid() } as u32;
    let fd = super::inherit::inherited_link_fd(&text, parent)?;
    // SAFETY: fstat writes one stat into `st`; fcntl sets a flag of a
    // descriptor checked open.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut st) } != 0 || st.st_mode & libc::S_IFMT != libc::S_IFSOCK { return None; }
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 { return None; }
    // SAFETY: the anchor passed this descriptor to this process alone, a
    // socket checked open above; nothing else here owns it.
    Some(Conn::from_fd(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) }))
}

/// `WrpGrantFile`'s flags (`<os2/warpine.h>`).
pub const WRP_GRANT_WRITE: u32 = 1;
pub const WRP_GRANT_KEEP: u32 = 2;

impl super::Loader {
    /// `WrpGrantFile(PCSZ pszPackage, PCSZ pszFile, ULONG fl)` (WARPINE.46,
    /// ADR-0211 decision 3): the Workplace Shell records in the permission
    /// store that the user picked `pszFile` for package `pszPackage`.
    /// Only the installed Shell may (`ERROR_ACCESS_DENIED`, as for its
    /// desktop window); a name that is no file's fully qualified one, an
    /// ID that is none, unknown flags, or a file Warpine never grants
    /// (`C:\OS2`, `C:\WARPINE`) is `ERROR_INVALID_PARAMETER`; a store that
    /// cannot be written `ERROR_GEN_FAILURE` (TODO(unverified): Warpine's
    /// own call).
    pub(crate) fn wrp_grant_file(&self, psz_package: u32, psz_file: u32, fl: u32) -> u32 {
        use super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, ERROR_GEN_FAILURE, NO_ERROR};
        if !self.os2_exe_path().eq_ignore_ascii_case(super::pmwp_objects::SHELL_PROGRAM) {
            tracing::warn!("{} may not grant files: only {} does", self.os2_exe_path(), super::pmwp_objects::SHELL_PROGRAM);
            return ERROR_ACCESS_DENIED;
        }
        if psz_package == 0 || psz_file == 0 || fl & !(WRP_GRANT_WRITE | WRP_GRANT_KEEP) != 0 { return ERROR_INVALID_PARAMETER; }
        let id = self.read_guest_string(psz_package);
        let file = self.read_guest_string(psz_file);
        if crate::wap::manifest::check_id(&id).is_err() || !crate::permission_store::is_file_path(&file)
            || crate::wap::manifest::parse_file_grant(&file).is_err() {
            return ERROR_INVALID_PARAMETER;
        }
        // A place the user denied the package is not granted through the
        // dialog either (decision 4: a denial wins).
        if crate::settings::current().packages.get(&id).is_some_and(|o| crate::settings::file::denies(o, &file, false)) {
            tracing::warn!("portal: {file} is denied to {id} by the user's overrides");
            return ERROR_ACCESS_DENIED;
        }
        let Some(dir) = crate::permission_store::dir_beside(&super::crash_dump::crash_dir()) else { return ERROR_GEN_FAILURE };
        match crate::permission_store::update(&dir, &id, |s| s.put(&file, fl & WRP_GRANT_WRITE != 0, fl & WRP_GRANT_KEEP != 0)) {
            Ok(true) => { tracing::info!("portal: {file} granted to {id}"); NO_ERROR }
            Ok(false) => ERROR_INVALID_PARAMETER,
            Err(e) => { tracing::warn!("portal: the grant of {file} to {id} was not recorded: {e}"); ERROR_GEN_FAILURE }
        }
    }
}

/// What `WrpQueryPackageGrants` gives of a package: its manifest's
/// dangerous grants (`dangerous NAME`, with ` (allowed)` once the user
/// allowed it), the overrides' `deny` / `allow` lines, then the store's
/// `keep` / `once` files.
fn grants_text(dangerous: &[String], over: Option<&crate::settings::file::PackageOverride>,
               store: &crate::permission_store::Store) -> String {
    let mut out = String::new();
    for d in dangerous {
        out.push_str(&format!("dangerous {d}{}\n", if store.allowed.contains(d) { " (allowed)" } else { "" }));
    }
    if let Some(o) = over {
        for d in &o.deny { out.push_str(&format!("deny {d}\n")); }
        for a in &o.allow { out.push_str(&format!("allow {a}\n")); }
    }
    for g in &store.grants {
        out.push_str(&format!("{} {} {}\n", if g.kept { "keep" } else { "once" }, if g.write { "rw" } else { "ro" }, g.path));
    }
    out
}

impl super::Loader {
    /// `WrpQueryPackageGrants(PCSZ pszPackage, PSZ pszBuf, ULONG cbBuf)`
    /// (WARPINE.47, ADR-0211 decisions 4 and 5): for System Setup, what
    /// package file `pszPackage` asks for that is dangerous, the user's
    /// overrides of its grants and the files granted to it through the
    /// portal, as text. Never in a package's process
    /// (`ERROR_ACCESS_DENIED`); `ERROR_INVALID_PARAMETER` for no name or
    /// no buffer, `ERROR_BAD_FORMAT` for a file that is no package, a
    /// file's own error when it cannot be read, `ERROR_GEN_FAILURE` when a
    /// newer Warpine wrote its grants, `ERROR_BUFFER_OVERFLOW` for a buffer
    /// too small (TODO(unverified): Warpine's own call).
    pub(crate) fn wrp_query_package_grants(&self, psz_package: u32, p_buf: u32, cb: u32) -> u32 {
        use super::constants::{ERROR_ACCESS_DENIED, ERROR_BAD_FORMAT, ERROR_BUFFER_OVERFLOW, ERROR_INVALID_PARAMETER, NO_ERROR};
        if super::inherit::guest_read_only() { return ERROR_ACCESS_DENIED; }
        if psz_package == 0 || p_buf == 0 { return ERROR_INVALID_PARAMETER; }
        let data = match self.read_package(psz_package) {
            Ok(d) => d,
            Err(e) => return e,
        };
        let Ok((manifest, _)) = super::vfs_package::inspect(data) else { return ERROR_BAD_FORMAT };
        let id = &manifest.id;
        let store = match crate::permission_store::dir_beside(&super::crash_dump::crash_dir())
            .map_or_else(|| Ok(Default::default()), |dir| crate::permission_store::load(&dir, id)) {
            Ok(store) => store,
            Err(e) => { tracing::warn!("WrpQueryPackageGrants: {e}"); return super::constants::ERROR_GEN_FAILURE; }
        };
        let text = grants_text(&crate::wap::manifest::dangerous(&manifest.permissions),
                               crate::settings::current().packages.get(id), &store);
        let mut out = super::codepage::cp_encode(&text, self.process_codepage());
        if out.len() + 1 > cb as usize { return ERROR_BUFFER_OVERFLOW; }
        out.push(0);
        if self.guest_write_bytes(p_buf, &out).is_none() { return ERROR_INVALID_PARAMETER; }
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requests read back as written; anything else is no request.
    #[test]
    fn requests_read_back_as_written() {
        let open = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail };
        let make = OpenFlags { exist_action: ExistAction::Replace, new_action: NewAction::Create };
        let only_new = OpenFlags { exist_action: ExistAction::Fail, new_action: NewAction::Create };
        for (mode, flags) in [(OpenMode::ReadOnly, open), (OpenMode::WriteOnly, make), (OpenMode::ReadWrite, only_new)] {
            let (path, m, f) = decode(&encode("C:\\DOCS\\A.TXT", mode, flags)).unwrap();
            assert_eq!((path.as_str(), m), ("C:\\DOCS\\A.TXT", mode));
            assert!(f.exist_action == flags.exist_action && f.new_action == flags.new_action);
        }
        assert!(!changes(OpenMode::ReadOnly, open) && changes(OpenMode::ReadOnly, make) && changes(OpenMode::WriteOnly, open));
        for bad in [&b""[..], b"\x02", b"\x00C:\\A", b"\x0EC:\\A", b"\x22C:\\A", b"\x02relative", b"\x02C:\\A\\..\\B", b"\x02C:\\\xFF"] {
            assert!(decode(bad).is_none(), "{bad:?}");
        }
    }

    /// Recording a grant is the installed Shell's alone: any other program
    /// is refused before its arguments are read.
    #[test]
    fn only_the_shell_records_a_grant() {
        let l = super::super::Loader::new_mock();
        assert_ne!(l.os2_exe_path().to_ascii_uppercase(), super::super::pmwp_objects::SHELL_PROGRAM);
        assert_eq!(l.wrp_grant_file(0, 0, 0), super::super::constants::ERROR_ACCESS_DENIED);
        assert_eq!(l.wrp_grant_file(0x10000, 0x10000, WRP_GRANT_KEEP), super::super::constants::ERROR_ACCESS_DENIED);
    }

    /// System Setup's text: the overrides, then the stored files.
    #[test]
    fn a_packages_grants_are_listed_as_lines() {
        let over = crate::settings::file::PackageOverride { deny: vec!["network".into()], allow: vec!["pictures:rw".into()] };
        let mut store = crate::permission_store::Store::default();
        store.put("C:\\DOCS\\A.TXT", true, true);
        store.put("D:\\B.TXT", false, false);
        store.allow(&["write D:".into()]);
        let dangerous = ["write D:".to_string(), "network server".into()];
        assert_eq!(grants_text(&dangerous, Some(&over), &store),
                   "dangerous write D: (allowed)\ndangerous network server\ndeny network\nallow pictures:rw\n\
                    keep rw C:\\DOCS\\A.TXT\nonce ro D:\\B.TXT\n");
        assert_eq!(grants_text(&[], None, &crate::permission_store::Store::default()), "");
        let l = super::super::Loader::new_mock();
        assert_eq!(l.wrp_query_package_grants(0, 0, 0), super::super::constants::ERROR_INVALID_PARAMETER);
    }

    /// The anchor opens what the store grants the package, as granted, and
    /// nothing else; the package's side adopts the descriptor.
    #[test]
    fn the_anchor_opens_only_what_the_store_grants() {
        use std::io::{Read, Write};
        let t = tempfile::tempdir().unwrap();
        let (c, store) = (t.path().join("c"), t.path().join("grants"));
        std::fs::create_dir_all(c.join("DOCS")).unwrap();
        std::fs::create_dir_all(c.join("OS2")).unwrap();
        std::fs::write(c.join("DOCS/READ.TXT"), b"read me").unwrap();
        std::fs::write(c.join("DOCS/OTHER.TXT"), b"not granted").unwrap();
        std::fs::write(c.join("OS2/OS2.INI"), b"ini").unwrap();
        let shared = super::super::Loader::new_mock().shared.clone();
        shared.drive_mgr.lock_or_recover()
            .mount(2, Box::new(super::super::vfs_hostdir::HostDirBackend::new(c.clone()).unwrap()));
        crate::permission_store::update(&store, "org.example.app", |s| {
            s.put("C:\\DOCS\\READ.TXT", false, false);
            s.put("C:\\DOCS\\NEW.TXT", true, false);
            s.put("C:\\OS2\\OS2.INI", true, true);
        }).unwrap();
        let (anchor, package) = Conn::pair().unwrap();
        let server = { let (shared, store) = (shared.clone(), store.clone());
                       std::thread::spawn(move || serve(anchor, shared, store, "org.example.app".into())) };
        let portal = client(package);
        let open = OpenFlags { exist_action: ExistAction::Open, new_action: NewAction::Fail };
        let make = OpenFlags { exist_action: ExistAction::Replace, new_action: NewAction::Create };
        let (mut file, action) = portal("c:\\docs\\read.txt", OpenMode::ReadOnly, open).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        assert_eq!((text.as_str(), action), ("read me", OpenAction::Existed));
        assert_eq!(portal("C:\\DOCS\\READ.TXT", OpenMode::ReadWrite, open).err(), Some(Os2Error::ACCESS_DENIED), "granted to read");
        assert_eq!(portal("C:\\DOCS\\OTHER.TXT", OpenMode::ReadOnly, open).err(), Some(Os2Error::ACCESS_DENIED));
        assert_eq!(portal("C:\\OS2\\OS2.INI", OpenMode::ReadOnly, open).err(), Some(Os2Error::ACCESS_DENIED), "never Warpine's own");
        let (mut file, action) = portal("C:\\DOCS\\NEW.TXT", OpenMode::WriteOnly, make).unwrap();
        file.write_all(b"made").unwrap();
        assert_eq!(action, OpenAction::Created);
        assert_eq!(std::fs::read(c.join("DOCS/NEW.TXT")).unwrap(), b"made");
        // A grant taken back holds from the next request.
        crate::permission_store::update(&store, "org.example.app", |s| s.take("C:\\DOCS\\READ.TXT")).unwrap();
        assert_eq!(portal("C:\\DOCS\\READ.TXT", OpenMode::ReadOnly, open).err(), Some(Os2Error::ACCESS_DENIED));
        drop(portal);
        server.join().unwrap();
    }
}
