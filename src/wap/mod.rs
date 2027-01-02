// SPDX-License-Identifier: GPL-3.0-or-later

//! Warpine Application Packages, `.WAP` (ADR-0165): the ZIP subset a
//! package is ([`zip`]), its manifest ([`manifest`]) and the modules its
//! programs import ([`imports`]). Shared through `#[path]` by the
//! packaging utility (`src/bin/wap.rs`) and the fuzz targets, and later by
//! Warpine itself, so a package `wap` accepts is one Warpine accepts.

pub mod imports;
pub mod manifest;
pub mod pgp;
pub mod sig;
pub mod zip;

/// A signature's file name in a package (ADR-0165, item 8; step 7).
pub const SIGNATURE_NAME: &str = "WAP.SIG";
/// The signer's OpenPGP certificate and signature (ADR-0226).
pub const CERTIFICATE_NAME: &str = "WAP.KEY";
pub const OPENPGP_NAME: &str = "WAP.PGP";

/// Whether entry `name` belongs to a signature: `wap sign` writes it.
#[allow(dead_code)]
pub fn is_signature_file(name: &str) -> bool {
    [SIGNATURE_NAME, CERTIFICATE_NAME, OPENPGP_NAME].contains(&zip::fold(name).as_str())
}

/// The modules built into Warpine (`module_base` in
/// `src/loader/constants.rs`; a test holds the two lists together): a
/// package may import them without carrying them.
pub const BUILTIN_MODULES: [&str; 33] = [
    "DOSCALLS", "QUECALLS", "PMWIN", "PMGPI", "KBDCALLS", "VIOCALLS", "SESMGR", "NLS", "MSG", "MDM", "UCONV",
    "SO32DLL", "TCP32DLL", "MOUCALLS", "PMSHAPI", "HELPMGR", "PMSPL", "PMCTLS", "WARPINE", "PMDRAG", "SOM",
    "REXX", "REXXAPI", "PMWP", "TCPIP64", "TCPIP32", "OS2IM", "VULKAN", "OPENGL", "EGL", "GLESV2", "LIBUNI",
    "PMMERGE",
];

/// The built-in modules that make a program one with windows
/// (`Loader::is_pm_app`), which an input method engine is not.
pub const WINDOW_MODULES: [&str; 2] = ["PMWIN", "PMGPI"];

/// What a package's contents must hold beyond its format (ADR-0165, item
/// 9): the program, an executable; the icon, in the package or the icon
/// library (`icon_in_library`); every module an executable in the package
/// imports, built into Warpine or a DLL in the package, found by its file
/// name anywhere in the package (Warpine's own rule, unverified; one DLL
/// per name). `names` are the package's entry names; `read` gives an
/// entry's contents. Every problem is listed.
pub fn check_contents(m: &manifest::Manifest, names: &[String],
                      read: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
                      icon_in_library: &dyn Fn(&str) -> bool) -> Result<(), Vec<String>> {
    let mut problems = Vec::new();
    let find = |want: &str| names.iter().find(|n| zip::fold(n) == zip::fold(want)).cloned();
    let program = manifest::package_path(&m.program);
    match find(&program) {
        None => problems.push(format!("the program {program} is not in the package")),
        Some(name) => match read(&name) {
            // An input method engine (ADR-0215) is a WE DLL without
            // windows: Warpine draws for it.
            Ok(data) if m.engine.is_some() && !imports::is_we_library(&data) => problems.push(format!("the engine {name} is not a WE DLL")),
            Ok(data) if m.engine.is_some() && imports::imported_modules(&data).is_some_and(|all| all.iter().any(|i| WINDOW_MODULES.contains(&i.as_str()))) =>
                problems.push(format!("the engine {name} uses windows ({}), which it cannot have", WINDOW_MODULES.join(", "))),
            Ok(data) if imports::is_executable(&data) => {}
            Ok(data) if imports::is_16_bit(&data) => {} // told below, with the other files
            Ok(_) => problems.push(format!("the program {name} is not an LX or WE executable")),
            Err(e) => problems.push(e),
        },
    }
    // Each service's program (format 3, ADR-0186 decision 5): an
    // executable of the package too.
    for service in &m.services {
        let path = manifest::package_path(&service.program);
        match find(&path) {
            None => problems.push(format!("service {}'s program {path} is not in the package", service.name)),
            Some(name) => match read(&name) {
                Ok(data) if imports::is_executable(&data) => {}
                Ok(data) if imports::is_16_bit(&data) => {}
                Ok(_) => problems.push(format!("service {}'s program {name} is not an executable", service.name)),
                Err(e) => problems.push(e),
            },
        }
    }
    match &m.icon {
        Some(manifest::Icon::File(path)) if find(&manifest::package_path(path)).is_none() =>
            problems.push(format!("the icon file {path} is not in the package")),
        Some(manifest::Icon::Library(name)) if !icon_in_library(name) =>
            problems.push(format!("the icon library has no icon named {name:?}")),
        _ => {}
    }
    // The package's DLLs by module name.
    let mut dlls: std::collections::BTreeMap<String, &String> = std::collections::BTreeMap::new();
    for name in names {
        let file = name.rsplit('/').next().unwrap_or(name);
        if zip::fold(file).ends_with(".DLL") {
            let key = imports::module_key(file);
            if let Some(other) = dlls.insert(key.clone(), name) {
                problems.push(format!("two DLLs of module {key}: {other} and {name}"));
            }
        }
    }
    for name in names {
        let upper = zip::fold(name);
        let program = |p: &str| zip::fold(&manifest::package_path(p)) == upper;
        if !(upper.ends_with(".EXE") || upper.ends_with(".DLL") || program(&m.program)
             || m.services.iter().any(|s| program(&s.program))) { continue; }
        let data = match read(name) { Ok(d) => d, Err(e) => { problems.push(e); continue; } };
        // Packed for other systems or not, it would not run (ADR-0220).
        if imports::is_16_bit(&data) {
            problems.push(format!("{name} is a 16-bit OS/2 1.x executable, which Warpine no longer runs"));
            continue;
        }
        if !imports::is_executable(&data) { continue; }
        let Some(modules) = imports::imported_modules(&data) else {
            problems.push(format!("{name}: its import table is damaged"));
            continue;
        };
        for module in modules {
            if !BUILTIN_MODULES.contains(&module.as_str()) && !dlls.contains_key(&module) {
                problems.push(format!("{name} imports {module}, which is neither built into Warpine nor a DLL in the package"));
            }
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}
