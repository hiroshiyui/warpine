// SPDX-License-Identifier: GPL-3.0-or-later
//! Running a package (`warpine NAME.WAP`, ADR-0165): what is checked, asked
//! and granted before its program runs, and the namespaces and the sandbox it
//! runs in.
//!
//! The order is part of its safety: nothing of the package is believed before
//! its signature; its key and the user's grants are kept once every question
//! is answered and what it may reach is settled (only an engine without its
//! sandbox, and namespaces that cannot be made, stop it after that); and what
//! lies outside its sandbox is opened before that closes.

use std::cell::{Cell, RefCell};
use std::env;
use std::fmt::Display;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use log::{info, warn};

use crate::{bus, desktop, gpu, input, loader, lx, namespace, package_starter, package_trust, package_update, permission_store, sandbox, settings,
            syscall_filter, text_screen, wap};
use crate::desktop::transport::Conn;
use crate::loader::MutexExt;
use crate::loader::gdb_stub::{GdbAddress, GdbListener};
use crate::loader::package_keys::Standing;
use crate::package_trust::{Answer, Place};
use crate::package_update::Update;
use crate::wap::manifest::Network;
use crate::{bind_gdb, format_of, installed_version, join_thread_session, needs_early_desktop, nx_for, package_grants_dir, read_package_file,
            run_lx_program, ExeFormat, ALLOW_GRANTS_SWITCH, EARLY_DESKTOP, MAX_PACKAGE};

/// The kept grants an anchor passes to its process inside the namespaces
/// (ADR-0211): `rw` or `ro`, a space and the OS/2 path, a line each. Read
/// only inside the namespaces, where the store itself is out of reach.
const KEPT_GRANTS_ENV: &str = "WARPINE_KEPT_GRANTS";

/// `permissions`' file grants as [`KEPT_GRANTS_ENV`]'s text: the manifest's
/// with the kept ones, which the process inside reads back as kept.
fn kept_grants_text(permissions: &wap::manifest::Permissions) -> String {
    let lines = |list: &[String], how: &str| list.iter().map(|p| format!("{how} {p}")).collect::<Vec<_>>();
    [lines(&permissions.read, "ro"), lines(&permissions.write, "rw")].concat().join("\n")
}

/// What the store in `dir` grants package `id`, signed as `signed` says:
/// nothing when the grants are another signer's, an error when a newer
/// Warpine wrote them (ADR-0252). Changes nothing: the package may yet be
/// refused.
fn granted_before(dir: Option<&Path>, id: &str, signed: &wap::sig::Checked) -> Result<permission_store::Store, String> {
    let mut store = dir.map_or_else(|| Ok(Default::default()), |d| permission_store::load(d, id))?;
    loader::package_keys::move_grants(&mut store, signed);
    store.begin_run(&loader::package_keys::store_name(signed));
    Ok(store)
}

/// The files (path, whether to write) package `id` keeps from earlier
/// runs: `before`'s, or inside the namespaces the anchor's list
/// ([`KEPT_GRANTS_ENV`]).
fn kept_files(before: &permission_store::Store) -> Vec<(String, bool)> {
    if namespace::inside() {
        let text = env::var(KEPT_GRANTS_ENV).unwrap_or_default();
        return text.lines().filter_map(|l| l.split_once(' '))
            .filter(|(how, _)| matches!(*how, "rw" | "ro"))
            .map(|(how, path)| (path.to_string(), how == "rw")).collect();
    }
    before.grants.iter().filter(|g| g.kept).map(|g| (g.path.clone(), g.write)).collect()
}

/// Begin a run of package `id` in the store in `dir`, once it is certain to
/// start, with the dangerous grants the user `allowed` it just now; the
/// lock returned marks the run. Grants given for the last run alone are
/// dropped when no other process of the package runs (each holds `.<id>.run`
/// shared), and a store of another signer is emptied.
fn begin_run(dir: &Path, id: &str, signed: &wap::sig::Checked, allowed: &[String]) -> Option<std::fs::File> {
    let signer = loader::package_keys::store_name(signed);
    // The user's alone, as the store's files are (code review of group
    // A: made 0755 here, its names told other users which packages ran).
    let _ = permission_store::make_dir(dir);
    let lock = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).mode(0o600).open(permission_store::run_lock(dir, id)).ok()
    };
    let alone = lock.as_ref().is_some_and(|l| l.try_lock().is_ok());
    let kept = permission_store::update(dir, id, |store| {
        loader::package_keys::move_grants(store, signed);
        if alone || store.signer != signer { store.begin_run(&signer); }
        store.allow(allowed);
    });
    if let Err(e) = kept && !allowed.is_empty() { log::warn!("package {id}: the user's answer was not kept: {e}"); }
    if let Some(l) = &lock {
        if alone { let _ = l.unlock(); }
        let _ = l.lock_shared();
    }
    lock
}

/// Whether a package's start asks the user about its dangerous grants:
/// its first process does (`inside` false), but not one a program of the
/// same package started in that program's sandbox (`starter` its ID, and
/// the process `confined` by it), whose rules it inherits and cannot
/// widen. A program of the package handed to the package starter runs
/// afresh, with this manifest's grants, and is asked about as any first
/// process (code review of ADR-0211's group A).
fn asks_about_dangerous(inside: bool, starter: Option<&str>, id: &str, confined: bool) -> bool {
    !inside && !(starter == Some(id) && confined)
}

/// The user's leave for package `id`'s dangerous grants `dangerous`: what
/// was allowed `before`; else asked through the Workplace Shell, and
/// returned to be kept; else refused, naming the command. A headless run
/// (`WARPINE_HEADLESS`) asks nobody.
fn confirm_dangerous(before: &permission_store::Store, services: Option<&Path>, id: &str, name: &str,
                     dangerous: &[String]) -> Result<Vec<String>, String> {
    let pending = before.not_allowed(dangerous);
    if pending.is_empty() { return Ok(pending); }
    let named = pending.join(", ");
    let command = format!("`warpine {ALLOW_GRANTS_SWITCH} {id}` allows them");
    if env::var_os("WARPINE_HEADLESS").is_some() {
        return Err(format!("not started: its dangerous grants ({named}) are not allowed yet; {command}"));
    }
    let words = pending.iter().map(|p| wap::manifest::dangerous_in_words(p)).collect::<Vec<_>>().join("\n");
    match services.and_then(|s| loader::pmwp_objects::confirm_grants_through_shell(s, id, &package_trust::as_shown(name, package_trust::MAX_NAME_ASKED), &words)) {
        Some(true) => Ok(pending),
        Some(false) => Err(format!("not started: its dangerous grants ({named}) were not allowed")),
        None => Err(format!("not started: its dangerous grants ({named}) are not allowed yet, and no Workplace Shell asked; {command}")),
    }
}

/// Say who signed package `id`, and what is wrong with the key.
fn show_signer(id: &str, signed: &wap::sig::Checked, standing: Standing) {
    match (&signed.openpgp, &signed.old) {
        (Some(s), _) => {
            let trust = if standing.trusted { "a key you trust for it".to_string() } else {
                format!("a key you have not trusted for it (`warpine {} {id} {}` does)", package_trust::TRUST_SWITCH, s.fingerprint)
            };
            info!("package {id}: signed by {}, {trust}; the signer claims the name {}", wap::pgp::grouped(&s.fingerprint), s.name.as_deref().unwrap_or("(none)"));
        }
        (None, wap::sig::Status::Signed(key)) => info!("package {id}: signed by {} (the old format)", wap::sig::fingerprint(key)),
        (None, wap::sig::Status::Unsigned) => info!("package {id}: unsigned"),
    }
    for w in signed.warnings() { warn!("package {id}: its signature is {w}"); }
}

/// `warpine NAME.WAP` (ADR-0165, step 2b): mount the package read-only at
/// `C:\WARPINE\PACKAGES\<ID>` and run its program from there, in place.
/// The program and the package's DLLs are read through the drive; the
/// process's name is the package's host file, so a copy of the program
/// starts the package again.
///
/// The stages stand in the order they must: see the module's text.
pub(crate) fn run_package(file_path: &str, gdb_port: Option<GdbAddress>, args: &[&str]) {
    let (file, data) = PackageFile::read(file_path);
    hand_over_to_a_starter(file_path, &data, gdb_port.is_some(), args);

    // Judged, and the user asked. Refused in here, neither its key nor what
    // the user granted it is kept.
    let (mut start, standing) = Start::admit(file, data);
    let update = start.update();
    let answer = start.ask_about_signer(standing);
    if let Some(update) = &update { start.ask_about_update(update); }
    let allowed = start.settle_grants();
    start.limit_guest();
    start.enter_own_folders();
    let (image, format) = start.read_program();
    // Execute protection as for a program outside a package.
    loader::paging::set_nx_enforced(nx_for(&format));
    join_thread_session(&start.loader);
    let mut granted = start.granted_paths();

    // Judged, answered and settled: kept, unless something changed meanwhile.
    let _run_lock = start.keep_decisions(update.as_ref(), answer, &allowed);

    // What lies outside its sandbox, opened before that closes.
    let session = start.open_session(&mut granted);
    start.join_bus_early();
    start.join_desktop_early(&image, &format);
    // In namespaces of its own (ADR-0169; not with `WARPINE_NAMESPACES=off`,
    // nor unconfined, `WARPINE_SANDBOX=off`):
    // this process stays outside as the package's anchor, holding its
    // links, and runs it again inside, where only what its policy names is
    // mounted; where they cannot be made, the package is refused, unless a
    // confined Warpine process started it (ADR-0169 addendum 2026-12-15).
    let in_namespaces = namespace::wanted() && sandboxed() && gdb_port.is_none();
    if start.engine && !namespace::inside() && !in_namespaces {
        start.refuse(format_args!("an input method engine reads what is typed, so it does not run without its sandbox ({}, {} and --gdb take it away)",
                                  namespace::NAMESPACES_ENV, sandbox::SANDBOX_ENV));
    }
    if in_namespaces { start.run_in_namespaces(&granted, &session); }

    // The debugger's socket before Landlock, which would not let a Unix
    // socket's file be made, and before the network filter.
    let gdb = if format == ExeFormat::LX { gdb_port.as_ref().and_then(bind_gdb) } else { None };
    start.confine(&granted, &session);
    start.run(image, &format, gdb, args);
}

/// Say why the package `file_path` does not start, and end.
fn fail(file_path: &str, why: impl Display) -> ! {
    eprintln!("warpine: {file_path}: {why}");
    std::process::exit(1);
}

/// Whether a package is confined here (not with `WARPINE_SANDBOX=off`).
fn sandboxed() -> bool {
    !sandbox::disabled_by(env::var_os(sandbox::SANDBOX_ENV).as_deref())
}

fn path_from_env(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// The package's host file, read once: what follows judges those bytes.
struct PackageFile<'a> {
    /// As it was named.
    path: &'a str,
    sha256: String,
    /// The file opened: its device and inode.
    opened: Option<(u64, u64)>,
    /// Open until it runs, so that no other file gets its inode number.
    kept_open: Option<std::fs::File>,
}

impl<'a> PackageFile<'a> {
    /// Read the package `path`, with its bytes; refused when it is not the
    /// file another process of Warpine checked.
    fn read(path: &'a str) -> (PackageFile<'a>, Vec<u8>) {
        use std::io::Read;
        let mut data = Vec::new();
        let file = std::fs::File::open(path).unwrap_or_else(|e| fail(path, e));
        let opened = file.metadata().ok().map(identity);
        // Named from outside its package, the starter checked this file beneath
        // its drive's root: the one opened here must be it, else a link swapped
        // in since is refused before anything of it is read (ADR-0009 addendum
        // 2026-12-13).
        if let Ok(v) = env::var(loader::inherit::PACKAGE_IDENTITY_ENV) {
            let want = loader::inherit::parse_package_identity(&v);
            if want.is_none() || want != opened {
                fail(path, "SECURITY: not the package file its starter checked; not started");
            }
        }
        let kept_open = file.try_clone().ok();
        file.take(MAX_PACKAGE + 1).read_to_end(&mut data).unwrap_or_else(|e| fail(path, e));
        if data.len() as u64 > MAX_PACKAGE { fail(path, "the package is too large"); }
        let sha256 = loader::inherit::package_sha256(&data);
        // Inside the namespaces the file is read a second time, after the
        // signature was judged and the user asked, which may have taken long.
        if namespace::inside() && env::var(loader::inherit::PACKAGE_SHA256_ENV).is_ok_and(|judged| judged != sha256) {
            fail(path, "SECURITY: the package file changed while it was being started; not started");
        }
        (PackageFile { path, sha256, opened, kept_open }, data)
    }

    /// Whether another file has taken its place since it was opened.
    fn was_replaced(&self) -> bool {
        std::fs::metadata(self.path).ok().map(identity) != self.opened
    }
}

fn identity(m: std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (m.dev(), m.ino())
}

/// Where this process cannot give the package `file_path` (`data`) its
/// namespaces, another starts it: then this one only relays and ends with it,
/// and does not return.
fn hand_over_to_a_starter(file_path: &str, data: &[u8], debugged: bool, args: &[&str]) {
    // Started by a confined program, it could make no namespaces: the
    // session's package starter starts it in them (ADR-0200), and this
    // process only relays, ending as it ends. Back here only without one.
    // Where the host keeps namespaces from being made, the starter says so
    // and the package runs without them, as before (review of round eight K1).
    if namespace::started_confined() && !namespace::inside() && namespace::wanted() && !debugged && sandboxed() {
        package_starter::hand_over(file_path, args);
    }
    // Started by a program inside a package's namespaces: those are that
    // package's, so another one starts outside them, by way of the
    // package's anchor (ADR-0200 addendum 2026-12-25). One of the same ID
    // stays: its manifest must not widen what the package was given.
    if namespace::inside() && env::var_os(loader::inherit::PACKAGE_SHA256_ENV).is_none() {
        let id = loader::vfs_package::PackageBackend::new(data.to_vec()).ok().and_then(|b| b.manifest().ok()).map(|m| m.id);
        let from = env::var(loader::inherit::GUEST_READ_ONLY_ENV).ok().and_then(|f| loader::vfs_package::starter_package(&f));
        if id.is_some() && id != from { package_starter::hand_over(file_path, args); }
    }
}

/// A package on its way to running.
struct Start<'a> {
    file: PackageFile<'a>,
    loader: loader::Loader,
    package: loader::vfs_package::MountedPackage,
    /// An input method engine (ADR-0215), started by its launcher alone,
    /// with less than any other package.
    engine: bool,
    /// Another of its programs, which a program of the package started.
    another_program: bool,
    /// The package a program of which started this one.
    starter: Option<String>,
    /// Where the user can be asked.
    place: Place,
    services: Option<PathBuf>,
    keys: loader::package_keys::PackageKeys,
    /// Where the user's grants to packages are kept.
    grants_dir: Option<PathBuf>,
}

impl<'a> Start<'a> {
    /// Mount the package `data` of `file`, and hold it to its signature and to
    /// who may start it; with what is known of its key.
    fn admit(file: PackageFile<'a>, data: Vec<u8>) -> (Start<'a>, Standing) {
        let fail = |e: String| -> ! { fail(file.path, e) };
        let loader = loader::Loader::new();
        // Another of its programs, when a program of the package started it.
        let started = env::var(loader::inherit::PACKAGE_PROGRAM_ENV).ok();
        let package = loader::vfs_package::mount_package(&mut loader.shared.drive_mgr.lock_or_recover(), data, started.as_deref())
            .unwrap_or_else(|e| fail(e));
        let id = &package.manifest.id;
        info!("package {id} {}: {}", package.manifest.version, package.program);
        let engine = package.manifest.engine.is_some();
        if let Some(why) = input::engine::package_refusal(engine, input::engine::running()) { fail(format!("{id}: {why}")); }
        let keys = loader::package_keys::PackageKeys::here()
            .unwrap_or_else(|| fail("no state directory for the packages' signing keys (set XDG_STATE_HOME or HOME)".into()));
        let confined_starter = env::var(loader::inherit::GUEST_READ_ONLY_ENV).ok().filter(|f| !f.is_empty());
        let starter = confined_starter.as_deref().and_then(loader::vfs_package::starter_package);
        // A confined program that is no package's (one with a permissions
        // file, ADR-0211 decision 6) starts no package: the package starter
        // would run it with its own manifest's grants, wider than the
        // program's (code review of group A).
        if !namespace::inside() && confined_starter.is_some() && starter.is_none() {
            fail(format!("{id}: not started: a program confined by a permissions file starts no package"));
        }
        if env::var_os(package_starter::FROM_PACKAGE_ENV).is_some() && !namespace::inside() && starter.as_ref().is_none_or(|s| s == id) {
            fail(format!("{id}: not started: a package starts its own programs in its own sandbox"));
        }
        // Its signer (step 7, ADR-0226): held to the key its ID was first
        // signed with (recorded in Warpine's state directory, outside the
        // drives).
        let standing = keys.admit(id, &package.signed, starter.as_deref()).unwrap_or_else(|e| fail(format!("{id}: {e}")));
        // Shown, and asked about, once: by its first process.
        if !namespace::inside() { show_signer(id, &package.signed, standing); }
        let by_the_user = !namespace::inside() && !engine && confined_starter.is_none();
        let place = package_trust::place(by_the_user, loader::inherit::own_depth() == 0 && package_trust::at_a_terminal(),
                                         env::var_os("WARPINE_HEADLESS").is_some());
        let services = loader.shared.npipes.lock_or_recover().services_dir();
        (Start { file, loader, package, engine, another_program: started.is_some(), starter, place, services, keys, grants_dir: package_grants_dir() },
         standing)
    }

    fn id(&self) -> &str { &self.package.manifest.id }

    /// Its data folder's OS/2 path.
    fn data_folder(&self) -> String { format!("C:\\{}\\{}", loader::vfs_package::DATA_FOLDER, self.id()) }

    fn fail(&self, why: impl Display) -> ! { fail(self.file.path, why) }

    /// The same, naming the package.
    fn refuse(&self, why: impl Display) -> ! { self.fail(format_args!("{}: {why}", self.id())) }

    /// The same for another version of it that is installed, or a newer
    /// Warpine's record of its grants, told on the desktop too.
    fn refuse_version(&self, why: &str) -> ! {
        if self.place == Place::Desktop && let Some(s) = &self.services { package_trust::refused_on_desktop(s, &self.package.manifest.name, why); }
        self.refuse(format_args!("not started: {why}"))
    }

    /// Weigh it against the installed version (ADR-0232): an older one than
    /// that does not run over its data, a newer one takes its place or does
    /// not run. Not for the package's own programs, whose first process went
    /// through this.
    fn weigh(&self) -> Result<Option<Update>, String> {
        // An engine's file its launcher chose, or the user's `--try-engine`.
        if namespace::inside() || self.engine || self.starter.as_deref() == Some(self.id()) { return Ok(None); }
        installed_version(self.id()).map_or(Ok(None), |there| package_update::weigh(&self.package.manifest.version, &self.package.signed, &there))
    }

    /// The installed version it is to take the place of, while that does not
    /// run.
    fn update(&self) -> Option<Update> {
        let update = self.weigh().unwrap_or_else(|e| self.refuse_version(&e));
        if update.is_some() && let Some(dir) = &self.grants_dir && let Err(e) = package_update::while_not_running(dir, self.id()) { self.refuse_version(&e); }
        update
    }

    /// Ask the user about a signer they have not trusted yet: the answer it
    /// may run with, or `None` where nobody was asked.
    fn ask_about_signer(&self, standing: Standing) -> Option<Answer> {
        let signer = self.package.signed.openpgp.as_ref().filter(|_| package_trust::asks(&self.package.signed, standing))?;
        let (id, name) = (self.id(), &self.package.manifest.name);
        // Nobody to ask: it runs, marked (ADR-0226 item 5).
        let answer = match self.place {
            Place::Terminal => package_trust::ask_on_terminal(id, signer),
            Place::Desktop => self.services.as_deref().and_then(|s| package_trust::ask_on_desktop(s, id, name, signer))?,
            Place::Nowhere => return None,
        };
        let why = match answer {
            Answer::Trust | Answer::RunOnce => return Some(answer),
            Answer::DoNotRun => self.refuse("not started, as you answered"),
            Answer::Busy => "another package's question is on the screen",
            Answer::None => "the question about its signer was not answered",
        };
        if let Some(services) = &self.services { package_trust::refused_on_desktop(services, name, why); }
        self.refuse(format_args!("not started: {why}"))
    }

    fn ask_about_update(&self, update: &Update) {
        package_update::ask(self.place, self.services.as_deref(), self.id(), &self.package.manifest.name, update).unwrap_or_else(|e| self.refuse(e));
    }

    /// Settle what it is granted, in its manifest's permissions; the dangerous
    /// grants the user allowed just now.
    fn settle_grants(&mut self) -> Vec<String> {
        // What the user granted it through a portal and kept (ADR-0211
        // decisions 3 and 4) joins its manifest's grants, so Landlock's rules
        // and its namespace hold those files from the start. The store is
        // outside every confined process's reach: the process inside the
        // namespaces takes the list from its anchor.
        let granted_before = granted_before(self.grants_dir.as_deref(), self.id(), &self.package.signed)
            .unwrap_or_else(|e| self.refuse_version(&e));
        let manifest = &mut self.package.manifest;
        let asked_for = wap::manifest::dangerous(&manifest.permissions);
        // An engine gets nothing, whatever was granted.
        for (path, write) in if self.engine { Vec::new() } else { kept_files(&granted_before) } {
            let list = if write { &mut manifest.permissions.write } else { &mut manifest.permissions.read };
            if !list.iter().any(|p| p.eq_ignore_ascii_case(&path)) { list.push(path); }
        }
        // Then the user's overrides (decision 4), in this one place: what is
        // allowed is added, and a denial wins over the manifest, the kept
        // files and what is allowed.
        if let Some(over) = settings::current().packages.get(&manifest.id).filter(|_| !self.engine) {
            settings::file::apply_override(&mut manifest.permissions, over);
            info!("package {}: the user's overrides applied ({} denied, {} allowed)", manifest.id, over.deny.len(), over.allow.len());
        }
        // Within its starter's own (ADR-0200 addendum 2026-12-25).
        loader::inherit::narrow(&mut manifest.permissions, loader::inherit::sound_kept(), loader::inherit::gpu_kept(),
                                loader::inherit::client_network_only(), loader::inherit::no_network());
        // Its dangerous grants (decision 5), those of its manifest the user's
        // overrides left: allowed once by the user, before it gets them. Asked
        // by its first process alone: not the one inside the namespaces, nor
        // a program the package itself started that stays in its starter's
        // sandbox (Landlock's rules and the network filter are inherited and
        // only narrow). One the package starter runs afresh gets this
        // manifest's grants, so it is checked as any first process (code
        // review of group A: a package could pack a file of its own ID with
        // wider grants and start it unasked).
        let dangerous: Vec<String> = wap::manifest::dangerous(&manifest.permissions).into_iter()
            .filter(|d| asked_for.contains(d)).collect();
        if dangerous.is_empty() || !asks_about_dangerous(namespace::inside(), self.starter.as_deref(), self.id(), namespace::started_confined()) {
            return Vec::new();
        }
        confirm_dangerous(&granted_before, self.services.as_deref(), self.id(), &self.package.manifest.name, &dangerous)
            .unwrap_or_else(|e| self.refuse(e))
    }

    /// Set what Warpine itself keeps its guest, and what that starts, from.
    fn limit_guest(&mut self) {
        let (shared, manifest) = (&self.loader.shared, &self.package.manifest);
        // Warpine's own C:\OS2 stays writable to Landlock for the profiles
        // Warpine saves there, so the guest is kept from changing it in the
        // drives (ADR-0165 addendum), and so are the processes it starts; so
        // is C:\WARPINE (the shell's and the tools' programs, other packages'
        // data), whatever its grants, but for its own data folder.
        loader::inherit::protect_from_guest(&mut shared.drive_mgr.lock_or_recover(), &loader::vfs_package::kept_from_package(&manifest.id))
            .unwrap_or_else(|e| self.fail(e));
        // Its bus policy (ADR-0166): what its manifest's `[bus]` grants, for
        // it and every process it starts; told to the broker when it opens
        // the bus, before its guest could say otherwise.
        shared.bus.lock_or_recover().policy = Some(bus::proto::Policy {
            package: manifest.id.clone(),
            own: manifest.bus.own.clone(),
            talk: manifest.bus.talk.clone(),
            allow: manifest.bus.allow.clone(),
            // Its folders, for Warpine's services to ask about (ADR-0167
            // step 3: the Shell opens a file for it only within them).
            grants: bus::proto::Grants { read: manifest.permissions.read.clone(), write: manifest.permissions.write.clone() },
        });
        // Its devices (ADR-0165 addendum): without `sound` it, and every
        // process it starts, plays nothing, as without audio. Warpine has no
        // serial ports or printers to grant.
        if !self.has_device("sound") {
            loader::inherit::keep_from_sound();
            shared.audio.refuse();
        }
        // Nor, without `gpu`, does it get Vulkan (ADR-0217).
        if !self.has_device(wap::manifest::GPU) { loader::inherit::keep_from_gpu(); }
        // `codepage = "utf-8"`: its programs opt in to UTF-8 (ADR-0184 step 4).
        if manifest.utf8 { self.loader.opt_in_utf8(); }
        // Its user profile is its own, in its data folder; Warpine's profiles
        // in C:\OS2 (the session's objects, the classes the shell loads) are
        // read only, and it cannot choose the session's user profile.
        shared.profiles.lock_or_recover().confine(Some(loader::vfs_package::package_profile(&manifest.id)));
        // Nor may it reach Warpine's own pipes: the Workplace Shell serving
        // them runs outside the package's limits and would carry out its
        // requests (create, open, move, delete objects) for it; its object
        // calls are carried out in its own process instead (ADR-0165 addendum).
        shared.npipes.lock_or_recover().close_warpine_pipes();
        *shared.package_dlls.lock_or_recover() = std::mem::take(&mut self.package.dlls);
        *shared.package_folder.lock_or_recover() = Some(std::mem::take(&mut self.package.folder));
    }

    fn has_device(&self, device: &str) -> bool {
        self.package.manifest.permissions.devices.iter().any(|d| d == device)
    }

    /// Its private data folder, the program's current directory (step 4);
    /// a program the package itself started keeps the directories it was
    /// given, as any child does, but not one started from outside the
    /// package by its name through the .WAP (ADR-0170 addendum).
    fn enter_own_folders(&self) {
        if self.another_program && self.starter.as_deref() == Some(self.id()) { return; }
        let shared = &self.loader.shared;
        loader::vfs_package::enter_data_folder(&mut shared.drive_mgr.lock_or_recover(), self.id()).unwrap_or_else(|e| self.fail(e));
        // Its temporary folder there, as the base environment's C:\TMP is
        // outside its grants: `TMP` / `TEMP` name it (a program the
        // package started keeps the environment it was given).
        let tmp = loader::vfs_package::make_temp_folder(&shared.drive_mgr.lock_or_recover(), self.id()).unwrap_or_else(|e| self.fail(e));
        let given = shared.startup.lock_or_recover().env.take();
        let env = given.unwrap_or_else(|| shared.initial_environment());
        shared.startup.lock_or_recover().env = Some(loader::vfs_package::with_temp_folder(env, &tmp));
    }

    /// Its program's file, and what that is.
    fn read_program(&self) -> (Vec<u8>, ExeFormat) {
        let program = &self.package.program;
        let image = self.loader.shared.drive_mgr.lock_or_recover()
            .read_whole_file(program, loader::lx_loader::MAX_DRIVE_MODULE)
            .unwrap_or_else(|e| self.fail(format_args!("{program}: {e}")));
        let format = format_of(&image).unwrap_or_else(|e| self.fail(format_args!("{program}: {e}")));
        (image, format)
    }

    /// Its permissions (step 6): Landlock reaches only what the manifest
    /// grants, its data folder and Warpine's own C:\OS2 and CONFIG.SYS, in
    /// place of the drives; the package is in memory, and its file stays
    /// readable for the copies of its programs it starts (they inherit the
    /// rules), its folder does not.
    fn granted_paths(&self) -> Vec<sandbox::Drive> {
        let data = self.data_folder();
        let granted = {
            let dm = self.loader.shared.drive_mgr.lock_or_recover();
            let granted = loader::vfs_package::granted_host_paths(&dm, &self.package.manifest.permissions, Some(&data));
            // Not Warpine's own programs and other packages' data, even to
            // Landlock (code review 2026-12-06).
            match dm.resolve_to_host_path(loader::vfs_package::WARPINE_FOLDER) {
                Some(warpine) => {
                    let own = dm.resolve_to_host_path(&data);
                    loader::vfs_package::keep_writes_from(granted, &warpine, own.as_deref())
                }
                None => granted,
            }
        };
        // A write grant of a drive holding Warpine's state directory would let
        // it change the pinned keys (code review 2026-12-06).
        if loader::vfs_package::grants_reach_keys(&granted, self.keys.dir())
            || self.grants_dir.as_deref().is_some_and(|d| loader::vfs_package::grants_reach_keys(&granted, d)) {
            self.fail("its write grants reach Warpine's state directory (the packages' signing keys and grants)");
        }
        granted
    }

    /// It is judged and settled: only now is its ID held to its key, and
    /// are its grants its own. A package refused before that leaves what
    /// another of its ID was granted, and its ID free (code review of round
    /// 63). `answer` is the user's about its signer, `allowed` the dangerous
    /// grants they allowed just now. The lock returned marks the run.
    fn keep_decisions(&mut self, update: Option<&Update>, answer: Option<Answer>, allowed: &[String]) -> Option<std::fs::File> {
        // The installed version goes first: a key kept without it would
        // keep that one from starting.
        if let Some(update) = update { self.take_the_place_of(update); }
        self.keys.keep(self.id(), &self.package.signed, answer == Some(Answer::Trust)).unwrap_or_else(|e| self.refuse(e));
        // What is wrong with its key, where the terminal's lines are not seen.
        if self.place == Place::Desktop && answer.is_none() && let Some(services) = &self.services {
            package_trust::warn_on_desktop(services, &self.package.manifest.name, &self.package.signed.warnings());
        }
        let run_lock = self.grants_dir.as_deref().filter(|_| !namespace::inside() && (!self.engine || !allowed.is_empty()))
            .and_then(|d| begin_run(d, self.id(), &self.package.signed, allowed));
        // From here on no update takes the file's place, nor makes this the older
        // version: one may have, while the user was asked.
        if !namespace::inside() && self.file.was_replaced() {
            self.refuse("the package file changed while it was being started; open it again");
        }
        self.file.kept_open = None;
        match self.weigh() {
            Ok(None) => {}
            Ok(Some(_)) => self.refuse_version("another version was installed meanwhile; open this one again"),
            Err(e) => self.refuse_version(&e),
        }
        run_lock
    }

    /// Install it in place of `update`'s version (ADR-0232).
    fn take_the_place_of(&self, update: &Update) {
        let grants = self.grants_dir.as_deref().unwrap_or_else(|| self.fail("no state directory (set XDG_STATE_HOME or HOME)"));
        // The bytes judged, and no others.
        let judged = read_package_file(Path::new(self.file.path)).ok().filter(|d| loader::inherit::package_sha256(d) == self.file.sha256)
            .unwrap_or_else(|| self.refuse("the package file changed while it was being started; open it again"));
        let again = || { self.keys.judge(self.id(), &self.package.signed)?; self.weigh() };
        package_update::make(update, self.id(), &judged, grants, again).unwrap_or_else(|e| self.refuse_version(&e));
        eprintln!("warpine: {}: version {} replaces {}", self.id(), update.to, update.from);
    }

    /// Its session directory (its named pipes), in place of the whole
    /// runtime directory: the services directory beside it stays out of
    /// its reach (ADR-0167 amendment). What it reaches there joins `granted`.
    fn open_session(&self, granted: &mut Vec<sandbox::Drive>) -> Session {
        // Its session's thread accounting and shared-memory table
        // (`session_threads.rs`, in the runtime directory): its threads count
        // there, and its children join it. What a process there can change
        // (the records, the table of which blocks each process may map) gives
        // a package no more than its process holds already: it maps the whole
        // shared arena, the table bounds only what its guest reaches.
        // And its guarded sibling, read-only: the package records there tell
        // a queue owner inside a package which package a writer is (ADR-0172
        // addendum 2026-12-10, part 2); unconfined Warpine code writes them.
        let mut guarded = None;
        if let Some(dir) = self.loader.shared.thread_slots.lock_or_recover().session().map(|s| s.dir_path().to_path_buf()) {
            let g = loader::session_threads::guarded_dir(&dir);
            granted.push((dir, false));
            granted.push((g.clone(), true));
            guarded = Some(g);
        }
        let dir = self.loader.shared.npipes.lock_or_recover().session_dir();
        if let Some(session) = &dir {
            granted.push((session.clone(), false));
            // An engine has no services, and nobody would remove the folder.
            if !self.engine { let _ = loader::npipe::ensure_services_dir(session); }
        }
        Session { dir, guarded }
    }

    /// The sockets of the session its processes connect to: pipes and queues,
    /// the desktop server that took the place of one that died, and whoever
    /// hands over the session's shared memory. Its directories are among
    /// what is granted already.
    fn sockets_of(&self, session: &Session) -> sandbox::Session {
        let threads = self.loader.shared.thread_slots.lock_or_recover().session().map(|s| loader::npipe::services_dir(s.dir_path()));
        let services = session.dir.as_deref().filter(|_| !self.engine).map(loader::npipe::services_dir);
        sandbox::Session { own: Vec::new(), connect: session.dir.iter().cloned().chain(services).chain(threads).collect() }
    }

    /// Record that process `pid` is this package's.
    fn record_package(&self, session: &Session, pid: u32) {
        if let Some(g) = &session.guarded
            && let Some(start) = loader::session_threads::proc_start_time(pid)
            && let Err(e) = loader::session_threads::write_package_record(g, pid, start, self.id()) {
            log::warn!("{}: its package record cannot be written: {e}", self.id());
        }
    }

    /// The bus it may use is joined now, before the sandbox closes, starting
    /// the broker if none runs, and kept for the process's life. Once
    /// confined, its scope keeps it from the broker's abstract address
    /// (ADR-0167 amendment): its link is opened now, or never. Without the
    /// scope (a kernel before Landlock ABI 6) a package gets no bus at all.
    fn join_bus_early(&self) {
        if self.engine {
            // No other program hears from an engine.
            self.loader.shared.bus.lock_or_recover().policy = None;
        } else if sandboxed() && sandbox::landlock_abi() < sandbox::SCOPE_ABI {
            log::warn!("this kernel's Landlock (ABI {}) cannot keep a package off the bus's address: the package gets no bus",
                       sandbox::landlock_abi());
            self.loader.shared.bus.lock_or_recover().policy = None;
        } else {
            self.loader.join_bus_early();
        }
    }

    /// The desktop server too is joined before the sandbox closes, and
    /// started here for a PM program (`desktop_link` takes the link later).
    fn join_desktop_early(&self, image: &[u8], format: &ExeFormat) {
        let parsed = parse(image, format).ok();
        if !self.engine && desktop::client::server_wanted()
            && parsed.is_some_and(|lx| needs_early_desktop(self.loader.is_pm_app(&lx), text_screen::on_streams()))
            && let Some(services) = self.loader.shared.npipes.lock_or_recover().services_dir() {
            match desktop::client::DesktopLink::open(&services) {
                Ok(link) => *EARLY_DESKTOP.lock_or_recover() = Some(link),
                Err(e) => log::warn!("a package's process could not reach the desktop server before its sandbox closed: {e}"),
            }
        }
    }

    /// Run the package inside namespaces of its own, this process its anchor,
    /// and end as it ends. Back only where they cannot be made and a confined
    /// process started it: then it runs without them.
    fn run_in_namespaces(&self, granted: &[sandbox::Drive], session: &Session) {
        let shared = &self.loader.shared;
        // Its file by its absolute path: the namespace binds it there, and
        // the process inside has a working directory of its own.
        let absolute = std::path::absolute(self.file.path).unwrap_or_else(|_| PathBuf::from(self.file.path));
        let policy = self.policy_inside(granted, &absolute);
        let services = if self.engine { None } else { shared.npipes.lock_or_recover().services_dir() };
        let plan = self.plan_namespaces(&policy, session, services.as_deref());
        let link = shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost())
            .and_then(|l| l.new_link().map_err(|e| log::warn!("no bus link for the namespace: {e}")).ok());
        // Its namespace registered with the broker as the package's (step
        // 2), so any process of it that reaches the broker is the package's.
        let anchor = shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost());
        // The process inside goes on as this OS/2 process, in its session
        // (its thread slot, shared arena and semaphores), and reports its
        // whole exit code here.
        let admitted = RefCell::new(None);
        let host = Cell::new(None);
        let made = Cell::new(false);
        let setup = |cmd: &mut std::process::Command| {
            cmd.env(KEPT_GRANTS_ENV, kept_grants_text(&self.package.manifest.permissions));
            cmd.env(loader::inherit::PACKAGE_SHA256_ENV, &self.file.sha256);
            let adm = loader::inherit::admit_self(shared, cmd)
                .ok_or_else(|| std::io::Error::other("no thread slot for the process inside"))?;
            // Its pipes are in this process's session, whatever session it
            // was started in.
            if let Some(session) = &session.dir { cmd.env(loader::npipe::PIPE_DIR_ENV, session); }
            made.set(true);
            *admitted.borrow_mut() = Some(adm);
            Ok(())
        };
        let started = |pid: Option<u32>| {
            if let Some(adm) = admitted.borrow_mut().take() { loader::inherit::child_started(shared, adm, pid); }
            host.set(pid);
            if let Some(pid) = pid {
                if let Some(link) = &anchor { register_namespace(link, pid); }
                self.record_package(session, pid);
                // Who asks this process something means the program inside.
                if let Some(inside) = loader::host_signal::ProcessHandle::open(pid) { loader::host_signal::pass_requests_on(inside); }
            }
        };
        let portal = self.serve_portal();
        let (starts, starter) = self.serve_starts(services).unzip();
        let links = namespace::Links { bus: link, portal, starts, gpu: serve_gpu_links() };
        match namespace::run_inside(&plan, (std::ffi::OsStr::new(self.file.path), &absolute), links, setup, started) {
            Ok(status) => {
                use std::os::unix::process::ExitStatusExt;
                let end = match host.get() {
                    Some(host) => shared.child_end(host, status),
                    None => loader::exit_report::end_of(None, status),
                };
                if let (Some(g), Some(pid)) = (&session.guarded, host.get()) {
                    loader::session_threads::remove_package_record(g, pid);
                }
                if let Some(starter) = &starter { starter.finish(); }
                shared.leave_thread_session();
                let end = end.unwrap_or_else(|| loader::exit_report::End {
                    code: 128 + status.signal().unwrap_or(0) as u32,
                    tc: if loader::host_signal::ended_by_others(status) { loader::constants::TC_KILLPROCESS } else { loader::constants::TC_EXCEPTION },
                });
                loader::exit_report::report(end);
                std::process::exit(end.code as i32);
            }
            Err(e) => {
                // This process runs the package itself: its thread 1, given
                // to the process inside that did not start, is counted again.
                if made.get() { let _ = shared.thread_slots.lock_or_recover().acquire_thread(); }
                if namespace::started_confined() && !self.engine {
                    // Seccomp and Landlock, inherited, refuse namespaces and
                    // mounts: started by CMD.EXE, DosExecPgm or WinStartApp.
                    log::warn!("{}: no namespaces here ({e}): started by a confined process, the package runs without them", self.id());
                } else {
                    let setting = namespace::blocking_setting(&|f| std::fs::read_to_string(f).ok());
                    let message = namespace::refusal(self.id(), &e, setting);
                    log::error!("{message}");
                    eprintln!("warpine: {message}");
                    shared.leave_thread_session();
                    std::process::exit(1);
                }
            }
        }
    }

    /// What it reaches inside its namespaces, `absolute` being its file.
    fn policy_inside(&self, granted: &[sandbox::Drive], absolute: &Path) -> sandbox::Policy {
        let mut policy = sandbox::policy(granted, &sandbox::Session::default(), Some(sandbox::Program::Package(absolute)), &path_from_env);
        // The empty folder its package is mounted at (made by `admit`; the drive
        // shows the package there, so it is found from its parent), where
        // the process inside mounts it again.
        policy.read.extend(self.loader.shared.drive_mgr.lock_or_recover()
            .resolve_to_host_path(&format!("C:\\{}", loader::vfs_package::PACKAGES_FOLDER))
            .map(|folder| folder.join(self.id())));
        policy
    }

    /// What is mounted there, and what else is its own.
    fn plan_namespaces(&self, policy: &sandbox::Policy, session: &Session, services: Option<&Path>) -> namespace::Plan {
        // The desktop's sockets by grant (step 4): sound's with `sound`, the
        // display's for a desktop of its own; an empty network namespace
        // for `network = "none"`, where the bus is reached only through a
        // link the broker made, passed in.
        let runtime = path_from_env("XDG_RUNTIME_DIR");
        let sockets = namespace::desktop_sockets(runtime.as_deref(), self.has_device("sound"), !desktop::client::server_wanted(),
                                                 &|name| env::var(name).ok().filter(|v| !v.is_empty()));
        // A network namespace of its own without a network, and with only
        // its loopback interface for `network = "loopback"` (ADR-0211).
        let asked = self.package.manifest.permissions.network;
        let loopback = asked == Network::Loopback;
        let network = loopback || asked == Network::None;
        let mut plan = namespace::plan(policy, runtime.as_deref(), session.dir.as_deref(), services, &sockets, network, loopback);
        if self.engine { self.keep_engine_to_itself(&mut plan); }
        plan
    }

    /// Drive C's folder of its data is open to every program outside
    /// packages, and to another package of its ID: in its place an
    /// engine has the one it keeps what it learned in, which nobody else
    /// reaches (ADR-0227), or else an empty one, which goes with it.
    fn keep_engine_to_itself(&self, plan: &mut namespace::Plan) {
        let data = self.data_folder();
        let dm = self.loader.shared.drive_mgr.lock_or_recover();
        let own = dm.resolve_to_host_path(&data).unwrap_or_else(|| self.fail(format_args!("{data}: no such folder")));
        let drives: Vec<_> = ('A'..='Z').filter_map(|d| dm.resolve_to_host_path(&format!("{d}:\\"))).collect();
        drop(dm);
        let kept = input::learned::dir_beside(&loader::crash_dump::crash_dir())
            .ok_or_else(|| std::io::Error::other("no state directory (set XDG_STATE_HOME or HOME)"))
            .and_then(|base| input::learned::prepare(&base, self.id(), &drives))
            .map_err(|e| log::warn!("{}: what it learns is not kept: {e}", self.id())).ok();
        plan.keep_to_itself(&own, kept);
    }

    /// Its portal (ADR-0211 decision 3): this process, outside the
    /// sandbox, opens for it the files the user grants it while it runs.
    fn serve_portal(&self) -> Option<OwnedFd> {
        let dir = self.grants_dir.clone().filter(|_| !self.engine)?;
        let (ours, theirs) = Conn::pair().map_err(|e| log::warn!("no portal for the package: {e}")).ok()?;
        let (shared, id) = (self.loader.shared.clone(), self.id().to_string());
        std::thread::Builder::new().name("portal".into())
            .spawn(move || loader::portal::serve(ours, shared, dir, id)).ok()?;
        Some(theirs.into_fd())
    }

    /// Its link for the packages it starts, which this process has started
    /// outside its namespaces, held to what it passes on.
    fn serve_starts(&self, services: Option<PathBuf>) -> Option<(OwnedFd, Arc<package_starter::Anchor>)> {
        let services = services.filter(|_| !self.engine)?;
        let (ours, theirs) = Conn::pair().map_err(|e| log::warn!("no link for the package's starts: {e}")).ok()?;
        let mut passes: Vec<_> = loader::inherit::restrictions().into_iter().map(|(n, v)| (n.to_string(), v)).collect();
        if let Ok(v) = env::var(desktop::client::DESKTOP_ENV) { passes.push((desktop::client::DESKTOP_ENV.into(), v)); }
        match self.package.manifest.permissions.network {
            Network::Client => passes.push((loader::inherit::CLIENT_NETWORK_ENV.into(), "1".into())),
            Network::None | Network::Loopback => passes.push((loader::inherit::NO_NETWORK_ENV.into(), "1".into())),
            Network::Server => {}
        }
        let anchor = package_starter::Anchor::new(services, passes);
        anchor.serve(ours);
        Some((theirs.into_fd(), anchor))
    }

    /// Close this process's sandbox, for the package to run in it.
    fn confine(&mut self, granted: &[sandbox::Drive], session: &Session) {
        // Without namespaces: its own record, written before it is confined.
        // Inside them its anchor wrote it already (`run_in_namespaces`), and
        // the guarded directory is mounted read-only here.
        if !namespace::inside() { self.record_package(session, std::process::id()); }
        // Its portal, taken before the sandbox closes (the descriptor came
        // from its anchor; nothing is opened for it here).
        if namespace::inside() && let Some(conn) = loader::portal::inherited() {
            self.loader.shared.drive_mgr.lock_or_recover().set_portal(loader::portal::client(conn));
        }
        self.loader.vulkan_before_the_sandbox();
        sandbox::confine_process(granted, &self.sockets_of(session), Some(sandbox::Program::Package(Path::new(self.file.path))), syscall_filter::Role::Guest);
        // Its network, narrowed after the debugger's socket is bound (ADR-0165
        // addendum: `--gdb` no longer leaves it open).
        let network = match self.package.manifest.permissions.network {
            Network::None => syscall_filter::Network::None,
            // Loopback is the namespace's doing: without one (namespaces off,
            // or none made), it narrows to no network.
            Network::Loopback if namespace::inside() => syscall_filter::Network::Loopback,
            Network::Loopback => syscall_filter::Network::None,
            Network::Client => syscall_filter::Network::Client,
            Network::Server => syscall_filter::Network::Server,
        };
        sandbox::filter_network(network);
        // A client binds no port of its choosing either (UDP too: the filter
        // refuses `listen` only; code review 2026-12-06).
        if network == syscall_filter::Network::Client { loader::inherit::keep_to_client_network(); }
        // Without a network, the host's hardware addresses read as zeros
        // (round nine K3, ADR-0165 addendum 2026-12-17).
        if network == syscall_filter::Network::None { loader::inherit::keep_to_no_network(); }
    }

    /// Run its program. A WE program (ADR-0180) runs from its package as a
    /// 32-bit one does: the same mount, data folder, confinement and bus link.
    fn run(self, image: Vec<u8>, format: &ExeFormat, gdb: Option<GdbListener>, args: &[&str]) {
        let program = &self.package.program;
        *self.loader.shared.exe_name.lock_or_recover() = self.file.path.to_string();
        *self.loader.shared.exe_drive_path.lock_or_recover() = Some(program.clone());
        let module = loader::lx_loader::ModuleFile::Drive(program.clone());
        let lx_file = parse(&image, format).unwrap_or_else(|e| self.fail(format_args!("{program}: {e}")));
        drop(image);
        run_lx_program(self.loader, lx_file, module, gdb, args);
    }
}

/// The directories of the session the package runs in.
struct Session {
    /// Its named pipes'.
    dir: Option<PathBuf>,
    /// The records of which process is which package's.
    guarded: Option<PathBuf>,
}

fn parse(image: &[u8], format: &ExeFormat) -> std::io::Result<lx::LxFile> {
    match format {
        ExeFormat::LX => lx::LxFile::parse(std::io::Cursor::new(image)),
        ExeFormat::WE => lx::LxFile::parse_we(std::io::Cursor::new(image)),
    }
}

/// Tell the broker behind `link` that process `pid`'s namespace is the
/// package's.
fn register_namespace(link: &bus::client::BusLink, pid: u32) {
    let outcome = match std::fs::File::open(format!("/proc/{pid}/ns/mnt")) {
        Ok(ns) => link.register_namespace(std::os::fd::AsFd::as_fd(&ns)),
        Err(e) => { log::warn!("the package's namespace cannot be read: {e}"); return; }
    };
    if outcome != bus::client::Outcome::Done(bus::proto::DONE_OK) {
        log::warn!("the bus did not take the package's namespace: {outcome:?}");
    }
}

/// The package's graphics process (ADR-0217), which this process starts
/// outside the namespaces when the package wants one.
fn serve_gpu_links() -> Option<OwnedFd> {
    if loader::inherit::gpu_kept() { return None; }
    let (ours, theirs) = Conn::pair().map_err(|e| log::warn!("no Vulkan for the package: {e}")).ok()?;
    std::thread::Builder::new().name("gpu-links".into()).spawn(move || gpu::client::serve_links(&ours)).ok()?;
    Some(theirs.into_fd())
}

#[cfg(test)]
mod tests {
    use super::asks_about_dangerous;

    /// A package's dangerous grants are asked about at its first process,
    /// and at a program of its own ID the package starter runs afresh
    /// (`confined` false there); not inside its namespaces, nor in a
    /// program of the package started in its own sandbox (round ten K1).
    #[test]
    fn dangerous_grants_are_asked_where_a_manifest_takes_effect() {
        const ID: &str = "org.example.app";
        assert!(asks_about_dangerous(false, None, ID, false), "a first start");
        assert!(asks_about_dangerous(false, None, ID, true), "from CMD.EXE or another program outside packages");
        assert!(asks_about_dangerous(false, Some(ID), ID, false), "its own ID run afresh by the package starter");
        assert!(asks_about_dangerous(false, Some("org.example.other"), ID, true), "another package's start");
        assert!(!asks_about_dangerous(false, Some(ID), ID, true), "in its own sandbox, which it cannot widen");
        assert!(!asks_about_dangerous(true, None, ID, false), "inside its namespaces: asked by its anchor");
    }
}
