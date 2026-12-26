// SPDX-License-Identifier: GPL-3.0-or-later
//! Running a package (`warpine NAME.WAP`, ADR-0165): what is checked, asked
//! and granted before its program runs, and the namespaces and the sandbox it
//! runs in.
//!
//! The order is part of its safety: nothing of the package is believed before
//! its signature, nothing is kept before every refusal is past, and what lies
//! outside its sandbox is opened before that closes.

use std::env;
use log::{info, warn};

use crate::{bus, desktop, gpu, input, loader, lx, namespace, package_starter, package_trust, package_update, permission_store, sandbox, settings,
            syscall_filter, text_screen, wap};
use crate::loader::MutexExt;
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
/// nothing when the grants are another signer's. Changes nothing: the
/// package may yet be refused.
fn granted_before(dir: Option<&std::path::Path>, id: &str, signed: &wap::sig::Checked) -> permission_store::Store {
    let mut store = dir.map(|d| permission_store::load(d, id)).unwrap_or_default();
    loader::package_keys::move_grants(&mut store, signed);
    store.begin_run(&loader::package_keys::store_name(signed));
    store
}

/// The files (path, whether to write) package `id` keeps from earlier
/// runs: `before`'s, or inside the namespaces the anchor's list
/// ([`KEPT_GRANTS_ENV`]).
fn kept_files(before: &permission_store::Store) -> Vec<(String, bool)> {
    if namespace::inside() {
        let text = std::env::var(KEPT_GRANTS_ENV).unwrap_or_default();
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
fn begin_run(dir: &std::path::Path, id: &str, signed: &wap::sig::Checked, allowed: &[String]) -> Option<std::fs::File> {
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
fn confirm_dangerous(before: &permission_store::Store, services: Option<&std::path::Path>, id: &str, name: &str,
                     dangerous: &[String]) -> Result<Vec<String>, String> {
    let pending = before.not_allowed(dangerous);
    if pending.is_empty() { return Ok(pending); }
    let named = pending.join(", ");
    let command = format!("`warpine {ALLOW_GRANTS_SWITCH} {id}` allows them");
    if std::env::var_os("WARPINE_HEADLESS").is_some() {
        return Err(format!("not started: its dangerous grants ({named}) are not allowed yet; {command}"));
    }
    let words = pending.iter().map(|p| wap::manifest::dangerous_in_words(p)).collect::<Vec<_>>().join("\n");
    match services.and_then(|s| loader::pmwp_objects::confirm_grants_through_shell(s, id, name, &words)) {
        Some(true) => Ok(pending),
        Some(false) => Err(format!("not started: its dangerous grants ({named}) were not allowed")),
        None => Err(format!("not started: its dangerous grants ({named}) are not allowed yet, and no Workplace Shell asked; {command}")),
    }
}

/// Say who signed package `id`, and what is wrong with the key.
fn show_signer(id: &str, signed: &wap::sig::Checked, standing: loader::package_keys::Standing) {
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
pub(crate) fn run_package(file_path: &str, gdb_port: Option<loader::gdb_stub::GdbAddress>, args: &[&str]) {
    use std::io::Read;
    let fail = |e: String| -> ! {
        eprintln!("warpine: {file_path}: {e}");
        std::process::exit(1);
    };
    let mut data = Vec::new();
    let file = std::fs::File::open(file_path).unwrap_or_else(|e| fail(e.to_string()));
    // Named from outside its package, the starter checked this file beneath
    // its drive's root: the one opened here must be it, else a link swapped
    // in since is refused before anything of it is read (ADR-0009 addendum
    // 2026-12-13).
    if let Ok(v) = env::var(loader::inherit::PACKAGE_IDENTITY_ENV) {
        use std::os::unix::fs::MetadataExt;
        let want = loader::inherit::parse_package_identity(&v);
        let got = file.metadata().ok().map(|m| (m.dev(), m.ino()));
        if want.is_none() || want != got {
            fail("SECURITY: not the package file its starter checked; not started".into());
        }
    }
    let identity = |m: std::fs::Metadata| { use std::os::unix::fs::MetadataExt; (m.dev(), m.ino()) };
    let opened = file.metadata().ok().map(identity);
    // Open until it runs, so that no other file gets its inode number.
    let kept_open = file.try_clone();
    file.take(MAX_PACKAGE + 1).read_to_end(&mut data).unwrap_or_else(|e| fail(e.to_string()));
    if data.len() as u64 > MAX_PACKAGE { fail("the package is too large".into()); }
    let read = loader::inherit::package_sha256(&data);
    // Inside the namespaces the file is read a second time, after the
    // signature was judged and the user asked, which may have taken long.
    if namespace::inside() && env::var(loader::inherit::PACKAGE_SHA256_ENV).is_ok_and(|judged| judged != read) {
        fail("SECURITY: the package file changed while it was being started; not started".into());
    }
    // Started by a confined program, it could make no namespaces: the
    // session's package starter starts it in them (ADR-0200), and this
    // process only relays, ending as it ends. Back here only without one.
    // Where the host keeps namespaces from being made, the starter says so
    // and the package runs without them, as before (review of round eight K1).
    if namespace::started_confined() && !namespace::inside() && namespace::wanted() && gdb_port.is_none()
        && !sandbox::disabled_by(std::env::var_os(sandbox::SANDBOX_ENV).as_deref()) {
        package_starter::hand_over(file_path, args);
    }
    // Started by a program inside a package's namespaces: those are that
    // package's, so another one starts outside them, by way of the
    // package's anchor (ADR-0200 addendum 2026-12-25). One of the same ID
    // stays: its manifest must not widen what the package was given.
    if namespace::inside() && env::var_os(loader::inherit::PACKAGE_SHA256_ENV).is_none() {
        let id = loader::vfs_package::PackageBackend::new(data.clone()).ok().and_then(|b| b.manifest().ok()).map(|m| m.id);
        let from = env::var(loader::inherit::GUEST_READ_ONLY_ENV).ok().and_then(|f| loader::vfs_package::starter_package(&f));
        if id.is_some() && id != from { package_starter::hand_over(file_path, args); }
    }

    let loader = loader::Loader::new();
    // Another of its programs, when a program of the package started it.
    let started = std::env::var(loader::inherit::PACKAGE_PROGRAM_ENV).ok();
    let mut package = loader::vfs_package::mount_package(&mut loader.shared.drive_mgr.lock_or_recover(), data,
                                                         started.as_deref())
        .unwrap_or_else(|e| fail(e));
    let program = package.program;
    info!("package {} {}: {}", package.manifest.id, package.manifest.version, program);
    // An input method engine (ADR-0215) is started by its launcher alone,
    // with less than any other package.
    let engine = package.manifest.engine.is_some();
    if let Some(why) = input::engine::package_refusal(engine, input::engine::running()) { fail(format!("{}: {why}", package.manifest.id)); }
    let id = package.manifest.id.clone();
    let keys = loader::package_keys::PackageKeys::here()
        .unwrap_or_else(|| fail("no state directory for the packages' signing keys (set XDG_STATE_HOME or HOME)".into()));
    let confined_starter = std::env::var(loader::inherit::GUEST_READ_ONLY_ENV).ok().filter(|f| !f.is_empty());
    let starter = confined_starter.as_deref().and_then(loader::vfs_package::starter_package);
    // A confined program that is no package's (one with a permissions
    // file, ADR-0211 decision 6) starts no package: the package starter
    // would run it with its own manifest's grants, wider than the
    // program's (code review of group A).
    if !namespace::inside() && confined_starter.is_some() && starter.is_none() {
        fail(format!("{id}: not started: a program confined by a permissions file starts no package"));
    }
    if env::var_os(package_starter::FROM_PACKAGE_ENV).is_some() && !namespace::inside() && starter.as_deref().is_none_or(|s| s == id) {
        fail(format!("{id}: not started: a package starts its own programs in its own sandbox"));
    }
    // Its signer (step 7, ADR-0226): held to the key its ID was first
    // signed with (recorded in Warpine's state directory, outside the
    // drives).
    let standing = keys.admit(&id, &package.signed, starter.as_deref()).unwrap_or_else(|e| fail(format!("{id}: {e}")));
    // Shown, and asked about, once: by its first process.
    if !namespace::inside() { show_signer(&id, &package.signed, standing); }
    let by_the_user = !namespace::inside() && !engine && confined_starter.is_none();
    let place = package_trust::place(by_the_user, loader::inherit::own_depth() == 0 && package_trust::at_a_terminal(),
                                     env::var_os("WARPINE_HEADLESS").is_some());
    let services = loader.shared.npipes.lock_or_recover().services_dir();
    // Another version of it installed (ADR-0232): an older one than that does
    // not run over its data, a newer one takes its place or does not run. Not
    // for the package's own programs, whose first process went through this.
    let refuse_version = |why: String| -> ! {
        if place == package_trust::Place::Desktop && let Some(s) = services.as_deref() { package_trust::refused_on_desktop(s, &package.manifest.name, &why); }
        fail(format!("{id}: not started: {why}"))
    };
    let version = package.manifest.version.clone();
    // An engine's file its launcher chose, or the user's `--try-engine`.
    let weighed = || -> Result<Option<package_update::Update>, String> {
        if namespace::inside() || engine || starter.as_deref() == Some(id.as_str()) { return Ok(None); }
        installed_version(&id).map_or(Ok(None), |there| package_update::weigh(&version, &package.signed, &there))
    };
    let update = weighed().unwrap_or_else(|e| refuse_version(e));
    if update.is_some() && let Some(dir) = package_grants_dir() && let Err(e) = package_update::while_not_running(&dir, &id) { refuse_version(e); }
    let mut trust = false;
    let mut warned = false;
    if let Some(signer) = &package.signed.openpgp && package_trust::asks(&package.signed, standing) {
        let answer = match place {
            package_trust::Place::Terminal => Some(package_trust::ask_on_terminal(&id, signer)),
            package_trust::Place::Desktop => services.as_deref().and_then(|s| package_trust::ask_on_desktop(s, &id, &package.manifest.name, signer)),
            package_trust::Place::Nowhere => None,
        };
        warned = answer.is_some();
        match answer {
            Some(package_trust::Answer::Trust) => trust = true,
            Some(package_trust::Answer::RunOnce) => {}
            Some(package_trust::Answer::DoNotRun) => fail(format!("{id}: not started, as you answered")),
            Some(answer @ (package_trust::Answer::Busy | package_trust::Answer::None)) => {
                let why = if answer == package_trust::Answer::Busy { "another package's question is on the screen" } else { "the question about its signer was not answered" };
                if let Some(services) = services.as_deref() { package_trust::refused_on_desktop(services, &package.manifest.name, why); }
                fail(format!("{id}: not started: {why}"))
            }
            // Nobody to ask: it runs, marked (ADR-0226 item 5).
            None => {}
        }
    }
    if let Some(update) = &update {
        package_update::ask(place, services.as_deref(), &id, &package.manifest.name, update)
            .unwrap_or_else(|e| fail(format!("{id}: {e}")));
    }
    // What the user granted it through a portal and kept (ADR-0211
    // decisions 3 and 4) joins its manifest's grants, so Landlock's rules
    // and its namespace hold those files from the start. The store is
    // outside every confined process's reach: the process inside the
    // namespaces takes the list from its anchor.
    let grants_dir = package_grants_dir();
    let granted_before = granted_before(grants_dir.as_deref(), &id, &package.signed);
    let asked_for = wap::manifest::dangerous(&package.manifest.permissions);
    // An engine gets nothing, whatever was granted.
    for (path, write) in if engine { Vec::new() } else { kept_files(&granted_before) } {
        let list = if write { &mut package.manifest.permissions.write } else { &mut package.manifest.permissions.read };
        if !list.iter().any(|p| p.eq_ignore_ascii_case(&path)) { list.push(path); }
    }
    // Then the user's overrides (decision 4), in this one place: what is
    // allowed is added, and a denial wins over the manifest, the kept
    // files and what is allowed.
    if let Some(over) = settings::current().packages.get(&package.manifest.id).filter(|_| !engine) {
        settings::file::apply_override(&mut package.manifest.permissions, over);
        info!("package {}: the user's overrides applied ({} denied, {} allowed)", package.manifest.id, over.deny.len(), over.allow.len());
    }
    // Within its starter's own (ADR-0200 addendum 2026-12-25).
    loader::inherit::narrow(&mut package.manifest.permissions, loader::inherit::sound_kept(), loader::inherit::gpu_kept(), loader::inherit::client_network_only(), loader::inherit::no_network());
    // Its dangerous grants (decision 5), those of its manifest the user's
    // overrides left: allowed once by the user, before it gets them. Asked
    // by its first process alone: not the one inside the namespaces, nor
    // a program the package itself started that stays in its starter's
    // sandbox (Landlock's rules and the network filter are inherited and
    // only narrow). One the package starter runs afresh gets this
    // manifest's grants, so it is checked as any first process (code
    // review of group A: a package could pack a file of its own ID with
    // wider grants and start it unasked).
    let dangerous: Vec<String> = wap::manifest::dangerous(&package.manifest.permissions).into_iter()
        .filter(|d| asked_for.contains(d)).collect();
    let mut allowed = Vec::new();
    if !dangerous.is_empty() && asks_about_dangerous(namespace::inside(), starter.as_deref(), &package.manifest.id, namespace::started_confined()) {
        allowed = confirm_dangerous(&granted_before, services.as_deref(), &package.manifest.id, &package.manifest.name, &dangerous)
            .unwrap_or_else(|e| fail(format!("{}: {e}", package.manifest.id)));
    }
    // Warpine's own C:\OS2 stays writable to Landlock for the profiles
    // Warpine saves there, so the guest is kept from changing it in the
    // drives (ADR-0165 addendum), and so are the processes it starts; so
    // is C:\WARPINE (the shell's and the tools' programs, other packages'
    // data), whatever its grants, but for its own data folder.
    loader::inherit::protect_from_guest(&mut loader.shared.drive_mgr.lock_or_recover(),
                                        &loader::vfs_package::kept_from_package(&package.manifest.id))
        .unwrap_or_else(|e| fail(e));
    // Its bus policy (ADR-0166): what its manifest's `[bus]` grants, for
    // it and every process it starts; told to the broker when it opens
    // the bus, before its guest could say otherwise.
    loader.shared.bus.lock_or_recover().policy = Some(bus::proto::Policy {
        package: package.manifest.id.clone(),
        own: package.manifest.bus.own.clone(),
        talk: package.manifest.bus.talk.clone(),
        allow: package.manifest.bus.allow.clone(),
        // Its folders, for Warpine's services to ask about (ADR-0167
        // step 3: the Shell opens a file for it only within them).
        grants: bus::proto::Grants { read: package.manifest.permissions.read.clone(),
                                     write: package.manifest.permissions.write.clone() },
    });
    // Its devices (ADR-0165 addendum): without `sound` it, and every
    // process it starts, plays nothing, as without audio. Warpine has no
    // serial ports or printers to grant.
    if !package.manifest.permissions.devices.iter().any(|d| d == "sound") {
        loader::inherit::keep_from_sound();
        loader.shared.audio.refuse();
    }
    // Nor, without `gpu`, does it get Vulkan (ADR-0217).
    if !package.manifest.permissions.devices.iter().any(|d| d == wap::manifest::GPU) { loader::inherit::keep_from_gpu(); }
    // `codepage = "utf-8"`: its programs opt in to UTF-8 (ADR-0184 step 4).
    if package.manifest.utf8 { loader.opt_in_utf8(); }
    // Its user profile is its own, in its data folder; Warpine's profiles
    // in C:\OS2 (the session's objects, the classes the shell loads) are
    // read only, and it cannot choose the session's user profile.
    loader.shared.profiles.lock_or_recover().confine(Some(loader::vfs_package::package_profile(&package.manifest.id)));
    // Nor may it reach Warpine's own pipes: the Workplace Shell serving
    // them runs outside the package's limits and would carry out its
    // requests (create, open, move, delete objects) for it; its object
    // calls are carried out in its own process instead (ADR-0165 addendum).
    loader.shared.npipes.lock_or_recover().close_warpine_pipes();
    *loader.shared.package_dlls.lock_or_recover() = package.dlls;
    *loader.shared.package_folder.lock_or_recover() = Some(package.folder);
    // Its private data folder, the program's current directory (step 4);
    // a program the package itself started keeps the directories it was
    // given, as any child does, but not one started from outside the
    // package by its name through the .WAP (ADR-0170 addendum).
    let from_within = started.is_some() && starter.as_deref() == Some(package.manifest.id.as_str());
    if !from_within {
        loader::vfs_package::enter_data_folder(&mut loader.shared.drive_mgr.lock_or_recover(), &package.manifest.id)
            .unwrap_or_else(|e| fail(e));
        // Its temporary folder there, as the base environment's C:\TMP is
        // outside its grants: `TMP` / `TEMP` name it (a program the
        // package started keeps the environment it was given).
        let tmp = loader::vfs_package::make_temp_folder(&loader.shared.drive_mgr.lock_or_recover(), &package.manifest.id)
            .unwrap_or_else(|e| fail(e));
        let given = loader.shared.startup.lock_or_recover().env.take();
        let env = given.unwrap_or_else(|| loader.shared.initial_environment());
        loader.shared.startup.lock_or_recover().env = Some(loader::vfs_package::with_temp_folder(env, &tmp));
    }
    let image = loader.shared.drive_mgr.lock_or_recover()
        .read_whole_file(&program, loader::lx_loader::MAX_DRIVE_MODULE)
        .unwrap_or_else(|e| fail(format!("{program}: {e}")));
    let format = format_of(&image).unwrap_or_else(|e| fail(format!("{program}: {e}")));
    // Execute protection as for a program outside a package.
    let nx = nx_for(&format);
    loader::paging::set_nx_enforced(nx);

    join_thread_session(&loader);
    // Its permissions (step 6): Landlock reaches only what the manifest
    // grants, its data folder and Warpine's own C:\OS2 and CONFIG.SYS, in
    // place of the drives; the package is in memory, and its file stays
    // readable for the copies of its programs it starts (they inherit the
    // rules), its folder does not.
    let data = format!("C:\\{}\\{}", loader::vfs_package::DATA_FOLDER, package.manifest.id);
    let granted = {
        let dm = loader.shared.drive_mgr.lock_or_recover();
        let granted = loader::vfs_package::granted_host_paths(&dm, &package.manifest.permissions, Some(&data));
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
    if loader::vfs_package::grants_reach_keys(&granted, keys.dir())
        || grants_dir.as_deref().is_some_and(|d| loader::vfs_package::grants_reach_keys(&granted, d)) {
        fail("its write grants reach Warpine's state directory (the packages' signing keys and grants)".into());
    }
    // Nothing refuses it any more: only now is its ID held to its key, and
    // are its grants its own. A package refused before that leaves what
    // another of its ID was granted, and its ID free (code review of round
    // 63). The installed version goes first: a key kept without it would
    // keep that one from starting.
    if let Some(update) = &update {
        let grants = grants_dir.as_deref().unwrap_or_else(|| fail("no state directory (set XDG_STATE_HOME or HOME)".into()));
        // The bytes judged, and no others.
        let judged = read_package_file(std::path::Path::new(file_path)).ok().filter(|d| loader::inherit::package_sha256(d) == read)
            .unwrap_or_else(|| fail(format!("{id}: the package file changed while it was being started; open it again")));
        let again = || { keys.judge(&id, &package.signed)?; weighed() };
        package_update::make(update, &id, &judged, grants, again).unwrap_or_else(|e| refuse_version(e));
        eprintln!("warpine: {id}: version {} replaces {}", update.to, update.from);
    }
    keys.keep(&id, &package.signed, trust).unwrap_or_else(|e| fail(format!("{id}: {e}")));
    // What is wrong with its key, where the terminal's lines are not seen.
    if place == package_trust::Place::Desktop && !warned && let Some(services) = &services {
        package_trust::warn_on_desktop(services, &package.manifest.name, &package.signed.warnings());
    }
    let _run_lock = grants_dir.as_deref().filter(|_| !namespace::inside() && (!engine || !allowed.is_empty()))
        .and_then(|d| begin_run(d, &id, &package.signed, &allowed));
    // From here on no update takes the file's place, nor makes this the older
    // version: one may have, while the user was asked.
    if !namespace::inside() && std::fs::metadata(file_path).ok().map(identity) != opened {
        fail(format!("{id}: the package file changed while it was being started; open it again"));
    }
    drop(kept_open);
    match weighed() {
        Ok(None) => {}
        Ok(Some(_)) => refuse_version("another version was installed meanwhile; open this one again".into()),
        Err(e) => refuse_version(e),
    }
    // Its session directory (its named pipes), in place of the whole
    // runtime directory: the services directory beside it stays out of
    // its reach (ADR-0167 amendment). The bus it may use is joined now,
    // before the sandbox closes, starting the broker if none runs, and
    // kept for the process's life; so is the desktop server, started
    // here for a PM program (`desktop_link` joins it later).
    let mut granted = granted;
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
    if let Some(dir) = loader.shared.thread_slots.lock_or_recover().session().map(|s| s.dir_path().to_path_buf()) {
        let g = loader::session_threads::guarded_dir(&dir);
        granted.push((dir, false));
        granted.push((g.clone(), true));
        guarded = Some(g);
    }
    let record_package = |pid: u32| if let Some(g) = &guarded
        && let Some(start) = loader::session_threads::proc_start_time(pid)
        && let Err(e) = loader::session_threads::write_package_record(g, pid, start, &package.manifest.id) {
        log::warn!("{}: its package record cannot be written: {e}", package.manifest.id);
    };
    let session = loader.shared.npipes.lock_or_recover().session_dir();
    if let Some(session) = &session {
        granted.push((session.clone(), false));
        // An engine has no services, and nobody would remove the folder.
        if !engine { let _ = loader::npipe::ensure_services_dir(session); }
    }
    // Once confined, its scope keeps it from the broker's abstract address
    // (ADR-0167 amendment): its link is opened now, or never. Without the
    // scope (a kernel before Landlock ABI 6) a package gets no bus at all.
    let sandboxed = !sandbox::disabled_by(std::env::var_os(sandbox::SANDBOX_ENV).as_deref());
    if engine {
        // No other program hears from an engine.
        loader.shared.bus.lock_or_recover().policy = None;
    } else if sandboxed && sandbox::landlock_abi() < sandbox::SCOPE_ABI {
        log::warn!("this kernel's Landlock (ABI {}) cannot keep a package off the bus's address: the package gets no bus",
                   sandbox::landlock_abi());
        loader.shared.bus.lock_or_recover().policy = None;
    } else {
        loader.join_bus_early();
    }
    let parsed = match format {
        ExeFormat::LX => lx::LxFile::parse(std::io::Cursor::new(&image)).ok(),
        ExeFormat::WE => lx::LxFile::parse_we(std::io::Cursor::new(&image)).ok(),
    };
    if !engine && desktop::client::server_wanted()
        && parsed.is_some_and(|lx| {
            needs_early_desktop(loader.is_pm_app(&lx), text_screen::on_streams())
        })
        && let Some(services) = loader.shared.npipes.lock_or_recover().services_dir() {
        match desktop::client::DesktopLink::open(&services) {
            Ok(link) => *EARLY_DESKTOP.lock_or_recover() = Some(link),
            Err(e) => log::warn!("a package's process could not reach the desktop server before its sandbox closed: {e}"),
        }
    }
    // In namespaces of its own (ADR-0169; not with `WARPINE_NAMESPACES=off`,
    // nor unconfined, `WARPINE_SANDBOX=off`):
    // this process stays outside as the package's anchor, holding its
    // links, and runs it again inside, where only what its policy names is
    // mounted; where they cannot be made, the package is refused, unless a
    // confined Warpine process started it (ADR-0169 addendum 2026-12-15).
    if engine && !namespace::inside() && !(namespace::wanted() && sandboxed && gdb_port.is_none()) {
        fail(format!("{}: an input method engine reads what is typed, so it does not run without its sandbox ({}, {} and --gdb take it away)",
                     package.manifest.id, namespace::NAMESPACES_ENV, sandbox::SANDBOX_ENV));
    }
    if namespace::wanted() && sandboxed && gdb_port.is_none() {
        let env = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
        // Its file by its absolute path: the namespace binds it there, and
        // the process inside has a working directory of its own.
        let absolute = std::path::absolute(file_path).unwrap_or_else(|_| std::path::PathBuf::from(file_path));
        let mut policy = sandbox::policy(&granted, Some(sandbox::Program::Package(&absolute)), &env);
        // The empty folder its package is mounted at (made above; the drive
        // shows the package there, so it is found from its parent), where
        // the process inside mounts it again.
        policy.read.extend(loader.shared.drive_mgr.lock_or_recover()
            .resolve_to_host_path(&format!("C:\\{}", loader::vfs_package::PACKAGES_FOLDER))
            .map(|folder| folder.join(&package.manifest.id)));
        let services = if engine { None } else { loader.shared.npipes.lock_or_recover().services_dir() };
        // The desktop's sockets by grant (step 4): sound's with `sound`, the
        // display's for a desktop of its own; an empty network namespace
        // for `network = "none"`, where the bus is reached only through a
        // link the broker made, passed in.
        let runtime = env("XDG_RUNTIME_DIR");
        let sound = package.manifest.permissions.devices.iter().any(|d| d == "sound");
        let sockets = namespace::desktop_sockets(runtime.as_deref(), sound, !desktop::client::server_wanted(),
                                                 &|name| std::env::var(name).ok().filter(|v| !v.is_empty()));
        // A network namespace of its own without a network, and with only
        // its loopback interface for `network = "loopback"` (ADR-0211).
        let loopback = package.manifest.permissions.network == wap::manifest::Network::Loopback;
        let network = loopback || package.manifest.permissions.network == wap::manifest::Network::None;
        let mut plan = namespace::plan(&policy, runtime.as_deref(), session.as_deref(), services.as_deref(), &sockets, network, loopback);
        // Drive C's folder of its data is open to every program outside
        // packages, and to another package of its ID: in its place an
        // engine has the one it keeps what it learned in, which nobody else
        // reaches (ADR-0227), or else an empty one, which goes with it.
        if engine {
            let dm = loader.shared.drive_mgr.lock_or_recover();
            let own = dm.resolve_to_host_path(&data).unwrap_or_else(|| fail(format!("{data}: no such folder")));
            let drives: Vec<_> = ('A'..='Z').filter_map(|d| dm.resolve_to_host_path(&format!("{d}:\\"))).collect();
            drop(dm);
            let kept = input::learned::dir_beside(&loader::crash_dump::crash_dir())
                .ok_or_else(|| std::io::Error::other("no state directory (set XDG_STATE_HOME or HOME)"))
                .and_then(|base| input::learned::prepare(&base, &package.manifest.id, &drives))
                .map_err(|e| log::warn!("{}: what it learns is not kept: {e}", package.manifest.id)).ok();
            plan.keep_to_itself(&own, kept);
        }
        let link = loader.shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost())
            .and_then(|l| l.new_link().map_err(|e| log::warn!("no bus link for the namespace: {e}")).ok());
        // Its namespace registered with the broker as the package's (step
        // 2), so any process of it that reaches the broker is the package's.
        let anchor = loader.shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost());
        let register = |pid: u32| if let Some(link) = &anchor {
            let outcome = match std::fs::File::open(format!("/proc/{pid}/ns/mnt")) {
                Ok(ns) => link.register_namespace(std::os::fd::AsFd::as_fd(&ns)),
                Err(e) => { log::warn!("the package's namespace cannot be read: {e}"); return; }
            };
            if outcome != bus::client::Outcome::Done(bus::proto::DONE_OK) {
                log::warn!("the bus did not take the package's namespace: {outcome:?}");
            }
        };
        // The process inside goes on as this OS/2 process, in its session
        // (its thread slot, shared arena and semaphores), and reports its
        // whole exit code here.
        let admitted = std::cell::RefCell::new(None);
        let host = std::cell::Cell::new(None);
        let made = std::cell::Cell::new(false);
        let setup = |cmd: &mut std::process::Command| {
            let adm = loader::inherit::admit_self(&loader.shared, cmd)
                .ok_or_else(|| std::io::Error::other("no thread slot for the process inside"))?;
            // Its pipes are in this process's session, whatever session it
            // was started in.
            if let Some(session) = &session { cmd.env(loader::npipe::PIPE_DIR_ENV, session); }
            made.set(true);
            *admitted.borrow_mut() = Some(adm);
            Ok(())
        };
        // Its portal (ADR-0211 decision 3): this process, outside the
        // sandbox, opens for it the files the user grants it while it runs.
        let portal = grants_dir.clone().filter(|_| !engine).and_then(|dir| {
            let (ours, theirs) = desktop::transport::Conn::pair().map_err(|e| log::warn!("no portal for the package: {e}")).ok()?;
            let (shared, id) = (loader.shared.clone(), package.manifest.id.clone());
            std::thread::Builder::new().name("portal".into())
                .spawn(move || loader::portal::serve(ours, shared, dir, id)).ok()?;
            Some(theirs.into_fd())
        });
        // And its link for the packages it starts, which run outside its
        // namespaces, held to what it passes on.
        let starts = services.clone().filter(|_| !engine).and_then(|services| {
            let (ours, theirs) = desktop::transport::Conn::pair().map_err(|e| log::warn!("no link for the package's starts: {e}")).ok()?;
            let mut passes: Vec<_> = loader::inherit::restrictions().into_iter().map(|(n, v)| (n.to_string(), v)).collect();
            if let Ok(v) = env::var(desktop::client::DESKTOP_ENV) { passes.push((desktop::client::DESKTOP_ENV.into(), v)); }
            match package.manifest.permissions.network {
                wap::manifest::Network::Client => passes.push((loader::inherit::CLIENT_NETWORK_ENV.into(), "1".into())),
                wap::manifest::Network::None | wap::manifest::Network::Loopback => passes.push((loader::inherit::NO_NETWORK_ENV.into(), "1".into())),
                wap::manifest::Network::Server => {}
            }
            let anchor = package_starter::Anchor::new(services, passes);
            anchor.serve(ours);
            Some((theirs.into_fd(), anchor))
        });
        let (starts, starter) = starts.unzip();
        // Its graphics process (ADR-0217), which this process starts outside
        // the namespaces when the package wants one.
        let gpu = (!loader::inherit::gpu_kept()).then_some(()).and_then(|()| {
            let (ours, theirs) = desktop::transport::Conn::pair().map_err(|e| log::warn!("no Vulkan for the package: {e}")).ok()?;
            std::thread::Builder::new().name("gpu-links".into()).spawn(move || gpu::client::serve_links(&ours)).ok()?;
            Some(theirs.into_fd())
        });
        let started = |pid: Option<u32>| {
            if let Some(adm) = admitted.borrow_mut().take() { loader::inherit::child_started(&loader.shared, adm, pid); }
            host.set(pid);
            if let Some(pid) = pid { register(pid); record_package(pid); }
        };
        let setup = |cmd: &mut std::process::Command| {
            cmd.env(KEPT_GRANTS_ENV, kept_grants_text(&package.manifest.permissions));
            cmd.env(loader::inherit::PACKAGE_SHA256_ENV, &read);
            setup(cmd)
        };
        let links = namespace::Links { bus: link, portal, starts, gpu };
        match namespace::run_inside(&plan, (std::ffi::OsStr::new(file_path), &absolute), links, setup, started) {
            Ok(status) => {
                use std::os::unix::process::ExitStatusExt;
                let code = match host.get() {
                    Some(host) => loader.shared.child_exit_code(host, status),
                    None => status.code().map(|c| c as u32),
                };
                if let (Some(g), Some(pid)) = (&guarded, host.get()) {
                    loader::session_threads::remove_package_record(g, pid);
                }
                if let Some(starter) = &starter { starter.finish(); }
                loader.shared.leave_thread_session();
                let code = code.unwrap_or_else(|| 128 + status.signal().unwrap_or(0) as u32);
                loader::exit_report::report(code);
                std::process::exit(code as i32);
            }
            Err(e) => {
                // This process runs the package itself: its thread 1, given
                // to the process inside that did not start, is counted again.
                if made.get() { let _ = loader.shared.thread_slots.lock_or_recover().acquire_thread(); }
                if namespace::started_confined() && !engine {
                    // Seccomp and Landlock, inherited, refuse namespaces and
                    // mounts: started by CMD.EXE, DosExecPgm or WinStartApp.
                    log::warn!("{}: no namespaces here ({e}): started by a confined process, the package runs without them",
                               package.manifest.id);
                } else {
                    let setting = namespace::blocking_setting(&|f| std::fs::read_to_string(f).ok());
                    let message = namespace::refusal(&package.manifest.id, &e, setting);
                    log::error!("{message}");
                    eprintln!("warpine: {message}");
                    loader.shared.leave_thread_session();
                    std::process::exit(1);
                }
            }
        }
    }
    // The debugger's socket before Landlock, which would not let a Unix
    // socket's file be made, and before the network filter.
    let gdb = if format == ExeFormat::LX { gdb_port.as_ref().and_then(bind_gdb) } else { None };
    // Without namespaces: its own record, written before it is confined.
    // Inside them its anchor wrote it already (`started` above), and the
    // guarded directory is mounted read-only here.
    if !namespace::inside() {
        record_package(std::process::id());
    }
    // Its portal, taken before the sandbox closes (the descriptor came
    // from its anchor; nothing is opened for it here).
    if namespace::inside() && let Some(conn) = loader::portal::inherited() {
        loader.shared.drive_mgr.lock_or_recover().set_portal(loader::portal::client(conn));
    }
    loader.vulkan_before_the_sandbox();
    sandbox::confine_process(&granted, Some(sandbox::Program::Package(std::path::Path::new(file_path))),
                             syscall_filter::Role::Guest);
    // Its network, narrowed after the debugger's socket is bound (ADR-0165
    // addendum: `--gdb` no longer leaves it open).
    use wap::manifest::Network;
    let network = match package.manifest.permissions.network {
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
    *loader.shared.exe_name.lock_or_recover() = file_path.to_string();
    *loader.shared.exe_drive_path.lock_or_recover() = Some(program.clone());
    let module = loader::lx_loader::ModuleFile::Drive(program.clone());
    match format {
        ExeFormat::LX => {
            let lx_file = lx::LxFile::parse(std::io::Cursor::new(image))
                .unwrap_or_else(|e| fail(format!("{program}: {e}")));
            run_lx_program(loader, lx_file, module, gdb, args);
        }
        // A WE program (ADR-0180) runs from its package as a 32-bit one
        // does: the same mount, data folder, confinement and bus link.
        ExeFormat::WE => {
            let lx_file = lx::LxFile::parse_we(std::io::Cursor::new(image))
                .unwrap_or_else(|e| fail(format!("{program}: {e}")));
            run_lx_program(loader, lx_file, module, gdb, args);
        }
    }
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
