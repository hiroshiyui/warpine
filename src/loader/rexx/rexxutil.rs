// SPDX-License-Identifier: GPL-3.0-or-later
//
// REXXUTIL (ADR-0084): our own implementations, from IBM's public
// documentation, of a subset of the utility functions OS/2's REXXUTIL
// package offers, under their familiar names. As on an OS/2 system where
// SysLoadFuncs has run once, they are registered from the start
// (unverified); RxFuncAdd, RxFuncQuery and RxFuncDrop (built-in
// functions) manage the registrations, and SysDropFuncs removes them.
//
// Files go through the host, so they stay inside the drives. The screen and
// keyboard functions, EAs and INI files (ADR-0084 addendum) go through the
// host too: the text screen, the VFS and the PMSHAPI profiles. So do the
// Workplace Shell object functions (the PMWP calls of the same purpose).
// So do SysSaveObject and SysSetIcon (WinSaveObject, WinSetFileIcon),
// SysWaitNamedPipe (DosWaitNPipe) and SysGetMessage (DosGetMessage, over
// Warpine's own message files, ADR-0105).

use std::collections::HashMap;
use std::rc::Rc;

use super::builtins::{bad, bool_out, count, next_random, opt, req, set_named, whole_arg, whole_out, Args};
use super::expr::is_valid_symbol;
use super::interp::{IfExists, IniAnswer, IniRequest, IniTarget, Interp, OpenFor, WpsAnswer, WpsRequest, MAX_STEM_ENTRIES, MAX_STRING, R};
use super::number::Num;
use super::program::Program;
use crate::loader::constants::{OS2_VERSION_MAJOR, OS2_VERSION_MINOR};

/// The REXXUTIL module's name, as RxFuncAdd takes it.
const MODULE: &[u8] = b"REXXUTIL";

/// The REXXUTIL functions there are.
const FUNCTIONS: [&str; 36] = [
    "SYSBOOTDRIVE", "SYSCLS", "SYSCOPYOBJECT", "SYSCREATEOBJECT", "SYSCREATESHADOW", "SYSCURPOS", "SYSCURSTATE",
    "SYSDEREGISTEROBJECTCLASS", "SYSDESTROYOBJECT", "SYSDRIVEMAP", "SYSDROPFUNCS", "SYSFILEDELETE",
    "SYSFILESEARCH", "SYSFILETREE", "SYSGETEA", "SYSGETKEY", "SYSGETMESSAGE", "SYSINI", "SYSLOADFUNCS", "SYSMKDIR",
    "SYSMOVEOBJECT", "SYSOPENOBJECT", "SYSOS2VER", "SYSPUTEA", "SYSQUERYCLASSLIST", "SYSREGISTEROBJECTCLASS",
    "SYSRMDIR", "SYSSAVEOBJECT", "SYSSEARCHPATH", "SYSSETICON", "SYSSETOBJECTDATA", "SYSSLEEP", "SYSTEMPFILENAME",
    "SYSTEXTSCREENREAD", "SYSTEXTSCREENSIZE", "SYSWAITNAMEDPIPE",
];
/// SysGetMessage's default message file (the REXX reference's).
const DEFAULT_MESSAGE_FILE: &[u8] = b"OSO001.MSG";
/// The most insertion strings SysGetMessage takes (`%1` … `%9`).
const MAX_INSERTS: usize = 9;
/// SysWaitNamedPipe's timeout that waits until the pipe is free.
const WAIT_FOREVER: i64 = -1;
/// SysOpenObject's view names (TODO(unverified): the REXX reference
/// documents only "the view of an object"; the names are the `OPEN_*`
/// constants' without the prefix, ICON for `OPEN_CONTENTS`).
const VIEW_NAMES: [(&str, u32); 9] = [
    ("DEFAULT", 0), ("ICON", 1), ("SETTINGS", 2), ("HELP", 3), ("RUNNING", 4), ("PROMPTDLG", 5),
    ("TREE", 101), ("DETAILS", 102), ("PALETTE", 121),
];
/// SysIni's markers and its error result.
const INI_ALL: &[u8] = b"ALL:";
const INI_DELETE: &[u8] = b"DELETE:";
const INI_ERROR: &[u8] = b"ERROR:";

/// The most entries SysFileTree and SysFileSearch give.
const MAX_FOUND: usize = 65536;
/// How deep SysFileTree's `S` option goes into subdirectories.
const MAX_TREE_DEPTH: usize = 32;
/// The longest SysSleep (one day), in seconds.
const MAX_SLEEP_SECONDS: u64 = 86_400;
/// How often SysSleep looks whether the program should stop.
const SLEEP_SLICE_MS: u64 = 50;
/// The most filter characters SysTempFileName replaces.
const MAX_TEMP_DIGITS: u32 = 5;
/// The OS/2 attributes SysFileTree shows, in its order: A D H R S.
const ATTRIBUTES: [(u32, u8); 5] = [(0x20, b'A'), (0x10, b'D'), (0x02, b'H'), (0x01, b'R'), (0x04, b'S')];
const ATTR_DIRECTORY: u32 = 0x10;
/// REXXUTIL's return codes: done, not enough memory, a file not opened.
const RC_OK: &[u8] = b"0";
const RC_NO_MEMORY: &[u8] = b"2";
const RC_NOT_OPENED: &[u8] = b"3";

/// Every REXXUTIL function, registered under its own name.
pub fn all_registered() -> HashMap<Vec<u8>, Vec<u8>> {
    FUNCTIONS.iter().map(|f| (f.as_bytes().to_vec(), f.as_bytes().to_vec())).collect()
}

/// Call REXXUTIL function `entry`, or `None` if there is none.
pub fn call(interp: &mut Interp, entry: &[u8], args: Args) -> Option<R<Vec<u8>>> {
    let f: fn(&mut Interp, &[u8], Args) -> R<Vec<u8>> = match entry {
        b"SYSBOOTDRIVE" => sys_boot_drive,
        b"SYSCLS" => sys_cls,
        b"SYSCOPYOBJECT" => |i, n, a| object_to_folder(i, n, a, |name, dest| WpsRequest::Copy { name, dest }),
        b"SYSCREATEOBJECT" => sys_create_object,
        b"SYSCREATESHADOW" => |i, n, a| object_to_folder(i, n, a, |name, dest| WpsRequest::Shadow { name, dest }),
        b"SYSDEREGISTEROBJECTCLASS" => sys_deregister_object_class,
        b"SYSDESTROYOBJECT" => sys_destroy_object,
        b"SYSMOVEOBJECT" => |i, n, a| object_to_folder(i, n, a, |name, dest| WpsRequest::Move { name, dest }),
        b"SYSOPENOBJECT" => sys_open_object,
        b"SYSQUERYCLASSLIST" => sys_query_class_list,
        b"SYSREGISTEROBJECTCLASS" => sys_register_object_class,
        b"SYSSETOBJECTDATA" => sys_set_object_data,
        b"SYSSAVEOBJECT" => sys_save_object,
        b"SYSSETICON" => sys_set_icon,
        b"SYSWAITNAMEDPIPE" => sys_wait_named_pipe,
        b"SYSGETMESSAGE" => sys_get_message,
        b"SYSCURPOS" => sys_cur_pos,
        b"SYSCURSTATE" => sys_cur_state,
        b"SYSGETEA" => sys_get_ea,
        b"SYSGETKEY" => sys_get_key,
        b"SYSINI" => sys_ini,
        b"SYSPUTEA" => sys_put_ea,
        b"SYSTEXTSCREENREAD" => sys_text_screen_read,
        b"SYSTEXTSCREENSIZE" => sys_text_screen_size,
        b"SYSDRIVEMAP" => sys_drive_map,
        b"SYSDROPFUNCS" => sys_drop_funcs,
        b"SYSFILEDELETE" => |i, n, a| path_op(i, n, a, |h, p| h.file_delete(p)),
        b"SYSFILESEARCH" => sys_file_search,
        b"SYSFILETREE" => sys_file_tree,
        b"SYSLOADFUNCS" => sys_load_funcs,
        b"SYSMKDIR" => |i, n, a| path_op(i, n, a, |h, p| h.dir_make(p)),
        b"SYSOS2VER" => sys_os2_ver,
        b"SYSRMDIR" => |i, n, a| path_op(i, n, a, |h, p| h.dir_remove(p)),
        b"SYSSEARCHPATH" => sys_search_path,
        b"SYSSLEEP" => sys_sleep,
        b"SYSTEMPFILENAME" => sys_temp_file_name,
        _ => return None,
    };
    Some(f(interp, entry, args))
}

// ── Registration (built-in functions) ────────────────────────────────────

/// RxFuncAdd(name, module, entry): 0 when registered; 1 for a module or
/// function this REXX does not have (unverified).
pub(super) fn rx_func_add(i: &mut Interp, n: &[u8], a: Args, _: &Rc<Program>) -> R<Vec<u8>> {
    count(n, a, 3, 3)?;
    let entry = req(a, 2).to_ascii_uppercase();
    let known = (req(a, 1).eq_ignore_ascii_case(MODULE) && FUNCTIONS.iter().any(|f| f.as_bytes() == entry))
        || (req(a, 1).eq_ignore_ascii_case(super::rxsock::MODULE) && super::rxsock::is_function(&entry));
    if !known {
        return Ok(b"1".to_vec());
    }
    i.functions.insert(req(a, 0).to_ascii_uppercase(), entry);
    Ok(b"0".to_vec())
}

/// RxFuncQuery(name): 0 when registered, else 1.
pub(super) fn rx_func_query(i: &mut Interp, n: &[u8], a: Args, _: &Rc<Program>) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    Ok(if i.functions.contains_key(&req(a, 0).to_ascii_uppercase()) { b"0".to_vec() } else { b"1".to_vec() })
}

/// RxFuncDrop(name): 0 when it was registered, else 1.
pub(super) fn rx_func_drop(i: &mut Interp, n: &[u8], a: Args, _: &Rc<Program>) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    Ok(if i.functions.remove(&req(a, 0).to_ascii_uppercase()).is_some() { b"0".to_vec() } else { b"1".to_vec() })
}

fn sys_load_funcs(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 0)?;
    i.functions.extend(all_registered());
    Ok(Vec::new())
}

fn sys_drop_funcs(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 0)?;
    i.functions.retain(|_, entry| !FUNCTIONS.iter().any(|f| f.as_bytes() == entry.as_slice()));
    Ok(Vec::new())
}

// ── System ───────────────────────────────────────────────────────────────

/// SysOS2Ver(): the OS/2 version Warpine reports, as `2.45`.
fn sys_os2_ver(_: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 0)?;
    Ok(format!("{}.{:02}", OS2_VERSION_MAJOR / 10, OS2_VERSION_MINOR).into_bytes())
}

/// SysBootDrive(): `C:`, drive C being the one Warpine's system is on.
fn sys_boot_drive(_: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 0)?;
    Ok(b"C:".to_vec())
}

fn sys_cls(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 0)?;
    i.host.clear_screen();
    Ok(Vec::new())
}

/// SysCurPos([row, col]): the cursor's position before, as 'row col'
/// (0 0 the top left), moved to row, col when they are given.
fn sys_cur_pos(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 2)?;
    let to = match (opt(a, 0), opt(a, 1)) {
        (None, None) => None,
        (Some(_), Some(_)) => Some((whole_arg(i, n, a, 0, 0, 0)?.min(u16::MAX as i64) as u16,
                                    whole_arg(i, n, a, 1, 0, 0)?.min(u16::MAX as i64) as u16)),
        _ => return Err(bad(n, "both a row and a column were needed")),
    };
    let (r, c) = i.host.cursor_pos(to).unwrap_or((0, 0));
    Ok(format!("{r} {c}").into_bytes())
}

/// SysCurState('ON' | 'OFF'): show or hide the cursor.
fn sys_cur_state(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    let visible = match req(a, 0).trim_ascii().to_ascii_uppercase().as_slice() {
        b"ON" => true,
        b"OFF" => false,
        _ => return Err(bad(n, "ON or OFF was needed")),
    };
    i.host.cursor_state(visible);
    Ok(Vec::new())
}

/// SysTextScreenSize(): 'rows cols'.
fn sys_text_screen_size(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 0)?;
    let (r, c) = i.host.screen_size().unwrap_or((0, 0));
    Ok(format!("{r} {c}").into_bytes())
}

/// SysTextScreenRead(row, col[, len]): the characters there (to the
/// screen's end without len), a CR LF at each line end crossed.
fn sys_text_screen_read(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 3)?;
    let row = whole_arg(i, n, a, 0, 0, 0)?.min(u16::MAX as i64) as u16;
    let col = whole_arg(i, n, a, 1, 0, 0)?.min(u16::MAX as i64) as u16;
    let len = match opt(a, 2) {
        Some(_) => Some(whole_arg(i, n, a, 2, 0, 0)?.min(MAX_STRING as i64) as usize),
        None => None,
    };
    Ok(i.host.screen_read(row, col, len).unwrap_or_default())
}

/// SysGetKey(['ECHO' | 'NOECHO']): the next key, waiting for one; an
/// extended key gives '00'x or 'E0'x, then its scan code on the next call.
fn sys_get_key(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 1)?;
    let echo = match opt(a, 0).map(|o| o.trim_ascii().to_ascii_uppercase()) {
        None => true,
        Some(o) if o == b"ECHO" => true,
        Some(o) if o == b"NOECHO" => false,
        Some(_) => return Err(bad(n, "ECHO or NOECHO was needed")),
    };
    if let Some(scan) = i.key_stash.take() { return Ok(vec![scan]); }
    let Some((ch, scan)) = i.host.get_key() else { return Ok(Vec::new()) };
    if ch == 0 || ch == 0xE0 {
        i.key_stash = Some(scan);
    } else if echo {
        i.host.write_out(&[ch]);
    }
    Ok(vec![ch])
}

/// SysGetEA(file, name, variable): the extended attribute into the
/// variable; 0, or the OS/2 error code.
fn sys_get_ea(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 3, 3)?;
    match i.host.ea_get(req(a, 0).trim_ascii(), req(a, 1)) {
        Ok(value) => { set_named(i, n, req(a, 2).trim_ascii(), value)?; Ok(RC_OK.to_vec()) }
        Err(rc) => Ok(whole_out(rc as i64)),
    }
}

/// SysPutEA(file, name, value): 0, or the OS/2 error code.
fn sys_put_ea(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 3, 3)?;
    Ok(whole_out(i.host.ea_put(req(a, 0).trim_ascii(), req(a, 1), req(a, 2)) as i64))
}

/// SysIni's first argument: 'USER' (also when omitted), 'SYSTEM', 'BOTH'
/// or a file name.
fn ini_target(arg: Option<&[u8]>) -> IniTarget {
    match arg.map(|a| a.trim_ascii()) {
        None | Some(b"") => IniTarget::User,
        Some(a) if a.eq_ignore_ascii_case(b"USER") => IniTarget::User,
        Some(a) if a.eq_ignore_ascii_case(b"SYSTEM") => IniTarget::System,
        Some(a) if a.eq_ignore_ascii_case(b"BOTH") => IniTarget::Both,
        Some(a) => IniTarget::File(a.to_vec()),
    }
}

/// SysIni([inifile], app[, key][, val][, stem]), in IBM's six modes: set a
/// key (''), query it (its value), delete it with 'DELETE:', delete the
/// whole application (no key, or 'DELETE:'), the keys of an application
/// ('ALL:' and a stem) or every application (app 'ALL:' and a stem).
/// 'ERROR:' when it cannot.
fn sys_ini(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    // The INI file may be omitted; the application may not.
    count(n, a, 0, 4)?;
    if opt(a, 1).is_none() { return Err(bad(n, "an application name was needed")); }
    let target = ini_target(opt(a, 0));
    let app = req(a, 1).to_vec();
    let is = |k: usize, m: &[u8]| opt(a, k).is_some_and(|v| v.eq_ignore_ascii_case(m));
    if app.eq_ignore_ascii_case(INI_ALL) {
        let stem = stem_arg(n, a, 2)?;
        return Ok(match i.host.ini(IniRequest::Apps { target }) {
            Some(IniAnswer::Names(names)) => { fill_stem(i, &stem, names)?; Vec::new() }
            _ => INI_ERROR.to_vec(),
        });
    }
    if is(2, INI_ALL) {
        let stem = stem_arg(n, a, 3)?;
        return Ok(match i.host.ini(IniRequest::Keys { target, app }) {
            Some(IniAnswer::Names(names)) => { fill_stem(i, &stem, names)?; Vec::new() }
            _ => INI_ERROR.to_vec(),
        });
    }
    let req_ = match (opt(a, 2), opt(a, 3)) {
        (None, _) => IniRequest::DeleteApp { target, app },
        (Some(_), None) if is(2, INI_DELETE) => IniRequest::DeleteApp { target, app },
        (Some(k), None) => IniRequest::Query { target, app, key: k.to_vec() },
        (Some(k), Some(_)) if is(3, INI_DELETE) => IniRequest::DeleteKey { target, app, key: k.to_vec() },
        (Some(k), Some(v)) => IniRequest::Set { target, app, key: k.to_vec(), value: v.to_vec() },
    };
    Ok(match i.host.ini(req_) {
        Some(IniAnswer::Value(v)) => v,
        Some(_) => Vec::new(),
        None => INI_ERROR.to_vec(),
    })
}

/// SysSleep(seconds): wait, waking early when the program must stop.
/// Fractions of a second are accepted (unverified).
fn sys_sleep(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    let secs = Num::parse(req(a, 0)).filter(|s| !s.is_negative()).ok_or_else(|| bad(n, "a number of seconds was needed"))?;
    let ms = secs.mul(&Num::from_i64(1000), 18).ok().and_then(|m| m.trunc().to_whole(18)).unwrap_or(i64::MAX);
    let mut left = (ms.max(0) as u64).min(MAX_SLEEP_SECONDS * 1000);
    while left > 0 && !i.host.interrupted() {
        let slice = left.min(SLEEP_SLICE_MS);
        std::thread::sleep(std::time::Duration::from_millis(slice));
        left -= slice;
    }
    Ok(Vec::new())
}

/// SysDriveMap([drive], [USED | FREE | LOCAL | REMOTE | DETACHED]): the
/// drives from `drive` (C: by default), as `C: D:`. Warpine's drives are
/// all local.
fn sys_drive_map(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 0, 2)?;
    let start = match opt(a, 0) {
        Some([c, rest @ ..]) if c.is_ascii_alphabetic() && matches!(rest, [] | [b':']) => c.to_ascii_uppercase(),
        Some(_) => return Err(bad(n, "a drive letter was needed")),
        None => b'C',
    };
    let used = i.host.drives();
    let wanted: Vec<u8> = match opt(a, 1).map(<[u8]>::to_ascii_uppercase).as_deref() {
        None | Some(b"USED") | Some(b"LOCAL") => used,
        Some(b"FREE") => (b'A'..=b'Z').filter(|l| !used.contains(l)).collect(),
        Some(b"REMOTE") | Some(b"DETACHED") => Vec::new(),
        Some(_) => return Err(bad(n, "an unknown option")),
    };
    let letters: Vec<String> = wanted.into_iter().filter(|&l| l >= start).map(|l| format!("{}:", l as char)).collect();
    Ok(letters.join(" ").into_bytes())
}

// ── Files ────────────────────────────────────────────────────────────────

/// SysFileDelete, SysMkDir, SysRmDir: the OS/2 error code (0 when done).
fn path_op(i: &mut Interp, n: &[u8], a: Args, op: fn(&mut dyn super::interp::Host, &[u8]) -> u32) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    Ok(whole_out(op(i.host, req(a, 0).trim_ascii()) as i64))
}

/// A stem argument: its name in upper case, ending with a period.
fn stem_arg(n: &[u8], a: Args, k: usize) -> R<Vec<u8>> {
    let mut stem = req(a, k).trim_ascii().to_ascii_uppercase();
    if !stem.ends_with(b".") { stem.push(b'.'); }
    if !is_valid_symbol(&stem) || stem.first().is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
        return Err(bad(n, "a stem name was needed"));
    }
    Ok(stem)
}

/// Set `stem.1` … `stem.n` to `items` and `stem.0` to n.
fn fill_stem(i: &mut Interp, stem: &[u8], items: Vec<Vec<u8>>) -> R<()> {
    let total = items.len();
    for (k, item) in items.into_iter().enumerate() {
        i.set_compound(&[stem, (k + 1).to_string().as_bytes()].concat(), stem.len(), item)?;
    }
    i.set_compound(&[stem, b"0"].concat(), stem.len(), whole_out(total as i64))
}

/// `path` split after its directory part (`C:\DIR\`, `C:`, or nothing).
fn split_dir(path: &[u8]) -> (&[u8], &[u8]) {
    match path.iter().rposition(|&c| matches!(c, b'\\' | b'/' | b':')) {
        Some(k) => (&path[..=k], &path[k + 1..]),
        None => (&path[..0], path),
    }
}

/// The `ADHRS` string of OS/2 attributes.
fn attribute_letters(attributes: u32) -> Vec<u8> {
    ATTRIBUTES.iter().map(|&(bit, letter)| if attributes & bit != 0 { letter } else { b'-' }).collect()
}

/// Whether `attributes` fit a SysFileTree mask (`*` any, `+` set, `-`
/// clear, for A D H R S).
fn mask_fits(mask: &[u8], attributes: u32) -> bool {
    mask.iter().zip(ATTRIBUTES).all(|(&m, (bit, _))| match m {
        b'+' => attributes & bit != 0,
        b'-' => attributes & bit == 0,
        _ => true,
    })
}

/// What SysFileTree's options ask for.
struct TreeOptions {
    files: bool,
    dirs: bool,
    recurse: bool,
    short_time: bool,
    names_only: bool,
    mask: Vec<u8>,
}

/// SysFileTree(spec, stem, [options], [tattrib], [nattrib]): the files
/// and directories `spec` matches, one per entry of `stem`: date, time,
/// size, attributes and full name (options F files, D directories, B
/// both, S subdirectories too, T time as YY/MM/DD/HH/MM, O names only).
/// Changing attributes (`nattrib`) is not supported (Error 40). Returns 0,
/// or 2 when more was found than it gives.
fn sys_file_tree(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 5)?;
    let stem = stem_arg(n, a, 1)?;
    let options = opt(a, 2).unwrap_or(b"B").to_ascii_uppercase();
    if let Some(c) = options.iter().find(|c| !b"FDBSTO".contains(c)) {
        return Err(bad(n, &format!("an unknown option {}", *c as char)));
    }
    let only_files = options.contains(&b'F');
    let only_dirs = options.contains(&b'D');
    let mask = opt(a, 3).unwrap_or(b"*****").to_vec();
    if mask.len() != ATTRIBUTES.len() || mask.iter().any(|c| !b"*+-".contains(c)) {
        return Err(bad(n, "an attribute mask is five of * + -"));
    }
    if opt(a, 4).is_some_and(|m| m != b"*****") { return Err(bad(n, "changing attributes is not supported")); }
    let opts = TreeOptions {
        files: !only_dirs || only_files, dirs: !only_files || only_dirs, recurse: options.contains(&b'S'),
        short_time: options.contains(&b'T'), names_only: options.contains(&b'O'), mask,
    };
    let spec = req(a, 0).trim_ascii();
    let Some(full) = i.host.full_name(if spec.is_empty() { b"*" } else { spec }) else {
        fill_stem(i, &stem, Vec::new())?;
        return Ok(RC_OK.to_vec());
    };
    let (dir, pattern) = split_dir(&full);
    let (dir, pattern) = (dir.to_vec(), if pattern.is_empty() { b"*".to_vec() } else { pattern.to_vec() });
    let mut found = Vec::new();
    let complete = walk(i, &dir, &pattern, &opts, 0, &mut found);
    fill_stem(i, &stem, found)?;
    Ok(if complete { RC_OK } else { RC_NO_MEMORY }.to_vec())
}

/// SysFileTree's search of `dir` (and, with `S`, its subdirectories).
/// Returns false when it stopped at the limit.
fn walk(i: &mut Interp, dir: &[u8], pattern: &[u8], opts: &TreeOptions, depth: usize, found: &mut Vec<Vec<u8>>) -> bool {
    let most = MAX_FOUND.min(MAX_STEM_ENTRIES / 2);
    let room = most.saturating_sub(found.len());
    let entries = i.host.file_find(&[dir, pattern].concat(), room + 1).unwrap_or_default();
    for e in &entries {
        let is_dir = e.attributes & ATTR_DIRECTORY != 0;
        if (is_dir && !opts.dirs) || (!is_dir && !opts.files) || !mask_fits(&opts.mask, e.attributes) { continue; }
        if found.len() >= most { return false; }
        found.push(tree_line(dir, e, opts));
    }
    // More entries than were asked for.
    if entries.len() > room { return false; }
    if opts.recurse && depth < MAX_TREE_DEPTH {
        let subdirs = i.host.file_find(&[dir, b"*"].concat(), MAX_FOUND).unwrap_or_default();
        for d in subdirs.iter().filter(|d| d.attributes & ATTR_DIRECTORY != 0) {
            let sub = [dir, &d.name, b"\\"].concat();
            if !walk(i, &sub, pattern, opts, depth + 1, found) { return false; }
        }
    }
    true
}

/// One line of SysFileTree's result (layout unverified).
fn tree_line(dir: &[u8], e: &super::interp::FileInfo, opts: &TreeOptions) -> Vec<u8> {
    let name = [dir, &e.name].concat();
    if opts.names_only { return name; }
    let (d, t) = (e.date, e.time);
    let (year, month, day) = (1980 + (d >> 9) as u32, ((d >> 5) & 0x0F) as u32, (d & 0x1F) as u32);
    let (hour, minute) = ((t >> 11) as u32, ((t >> 5) & 0x3F) as u32);
    let mut line = if opts.short_time {
        format!("{:02}/{month:02}/{day:02}/{hour:02}/{minute:02}", year % 100)
    } else {
        let (h12, ap) = match hour { 0 => (12, 'a'), 1..=11 => (hour, 'a'), 12 => (12, 'p'), _ => (hour - 12, 'p') };
        format!("{month:2}/{day:02}/{:02}  {h12:2}:{minute:02}{ap}", year % 100)
    }.into_bytes();
    line.extend_from_slice(format!("  {:10}  ", e.size).as_bytes());
    line.extend(attribute_letters(e.attributes));
    line.extend_from_slice(b"  ");
    line.extend(name);
    line
}

/// SysFileSearch(target, file, stem, [options]): the lines of `file`
/// containing `target` (options C: case counts, N: each line after its
/// number and a blank, layout unverified). Returns 0, 2 when more was
/// found than it gives, or 3 when the file could not be opened.
fn sys_file_search(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 3, 4)?;
    let stem = stem_arg(n, a, 2)?;
    let options = opt(a, 3).unwrap_or_default().to_ascii_uppercase();
    if options.iter().any(|c| !b"CN".contains(c)) { return Err(bad(n, "an unknown option")); }
    let (case, numbers) = (options.contains(&b'C'), options.contains(&b'N'));
    let target = if case { req(a, 0).to_vec() } else { req(a, 0).to_ascii_uppercase() };
    let Some(full) = i.host.full_name(req(a, 1).trim_ascii()) else { return Ok(RC_NOT_OPENED.to_vec()) };
    let Ok(h) = i.host.file_open(&full, OpenFor::Read) else { return Ok(RC_NOT_OPENED.to_vec()) };
    let mut found = Vec::new();
    let mut complete = true;
    let (mut pos, mut number, mut partial) = (0u64, 0u64, Vec::new());
    let mut buf = vec![0u8; 64 * 1024];
    let check = |line: &[u8], number: u64, found: &mut Vec<Vec<u8>>| -> bool {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let hay = if case { line.to_vec() } else { line.to_ascii_uppercase() };
        if target.is_empty() || hay.windows(target.len()).any(|w| w == target) {
            if found.len() >= MAX_FOUND { return false; }
            found.push(if numbers { [number.to_string().as_bytes(), b" ", line].concat() } else { line.to_vec() });
        }
        true
    };
    while let Ok(got) = i.host.file_read(h, pos, &mut buf) {
        if got == 0 { break; }
        pos += got as u64;
        for &b in &buf[..got] {
            if b == b'\n' {
                number += 1;
                if !check(&partial, number, &mut found) { complete = false; break; }
                partial.clear();
            } else if partial.len() < MAX_STRING {
                partial.push(b);
            }
        }
        if !complete { break; }
    }
    if complete && !partial.is_empty() { number += 1; complete = check(&partial, number, &mut found); }
    i.host.file_close(h);
    fill_stem(i, &stem, found)?;
    Ok(if complete { RC_OK } else { RC_NO_MEMORY }.to_vec())
}

/// SysSearchPath(variable, file): the full name of `file` found in the
/// current directory (first, unverified) or a directory the environment
/// variable lists, or an empty string.
fn sys_search_path(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 2)?;
    let file = req(a, 1).trim_ascii();
    let path = i.host.get_env(req(a, 0)).unwrap_or_default();
    let mut dirs: Vec<Vec<u8>> = vec![Vec::new()];
    dirs.extend(path.split(|&b| b == b';').map(<[u8]>::trim_ascii).filter(|d| !d.is_empty()).map(|d| {
        if d.ends_with(b"\\") || d.ends_with(b"/") || d.ends_with(b":") { d.to_vec() } else { [d, b"\\"].concat() }
    }));
    for dir in dirs {
        if let Some(info) = i.host.file_info(&[&dir[..], file].concat()) && info.attributes & ATTR_DIRECTORY == 0 {
            return Ok(info.name);
        }
    }
    Ok(Vec::new())
}

/// SysTempFileName(template, [filter]): `template` with its filter
/// characters (`?` by default, at most five) replaced by digits so that
/// it names no file yet; an empty string when every name is taken.
fn sys_temp_file_name(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 2)?;
    let template = req(a, 0).trim_ascii().to_vec();
    let filter = match opt(a, 1) {
        None => b'?',
        Some([c]) => *c,
        Some(_) => return Err(bad(n, "the filter must be one character")),
    };
    let places = template.iter().filter(|&&c| c == filter).count() as u32;
    if places > MAX_TEMP_DIGITS { return Err(bad(n, "at most five filter characters")); }
    let combinations = 10u64.pow(places);
    let first = next_random(i) % combinations;
    for k in 0..combinations {
        let mut number = (first + k) % combinations;
        let mut name = template.clone();
        for c in name.iter_mut().rev().filter(|c| **c == filter) {
            *c = b'0' + (number % 10) as u8;
            number /= 10;
        }
        if i.host.file_info(&name).is_none() { return Ok(name); }
    }
    Ok(Vec::new())
}

// ── Workplace Shell objects (ADR-0084 addendum) ──────────────────────────
// Each is the PMWP call of the same purpose, its TRUE / FALSE as 1 / 0
// (the REXX reference); an object is named by its object ID or its fully
// qualified file name. A host without Workplace objects gives 0.

/// A request's yes or no, 0 from a host without objects.
fn wps_done(i: &mut Interp, req: WpsRequest) -> Vec<u8> {
    bool_out(matches!(i.host.wps(req), Some(WpsAnswer::Done(true))))
}

/// SysCreateObject(classname, title, location[, setup][, option]): 1 when
/// the object was created. `option` is what is done when its object ID
/// is taken: "fail" (the default), "replace" or "update", by the first
/// letter only (the REXX reference).
fn sys_create_object(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 3, 5)?;
    let if_exists = match opt(a, 4).and_then(|o| o.trim_ascii().first()).map(u8::to_ascii_uppercase) {
        None | Some(b'F') => IfExists::Fail,
        Some(b'R') => IfExists::Replace,
        Some(b'U') => IfExists::Update,
        Some(_) => return Err(bad(n, "the option must be fail, replace or update")),
    };
    let req_ = WpsRequest::Create {
        class: req(a, 0).to_vec(), title: req(a, 1).to_vec(), location: req(a, 2).to_vec(),
        setup: req(a, 3).to_vec(), if_exists,
    };
    Ok(wps_done(i, req_))
}

/// SysDestroyObject(name): 1 when the object was destroyed.
fn sys_destroy_object(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    Ok(wps_done(i, WpsRequest::Destroy { name: req(a, 0).to_vec() }))
}

/// SysSaveObject(name, fAsync): 1 when the object was saved, at once or
/// (fAsync 1) soon after.
fn sys_save_object(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 2)?;
    let flag = req(a, 1).trim_ascii();
    let asynchronous = if flag.eq_ignore_ascii_case(b"TRUE") || flag == b"1" { true }
        else if flag.eq_ignore_ascii_case(b"FALSE") || flag == b"0" { false }
        else { return Err(bad(n, "the flag must be TRUE or FALSE")) };
    Ok(wps_done(i, WpsRequest::Save { name: req(a, 0).to_vec(), asynchronous }))
}

/// SysSetIcon(filename, iconfilename): 1 when the icon file's icon became
/// the file's own (WinSetFileIcon), else 0.
fn sys_set_icon(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 2)?;
    Ok(bool_out(i.host.set_icon(req(a, 0), req(a, 1))))
}

/// SysWaitNamedPipe(name[, timeout]): DosWaitNPipe's return code (0 when
/// an instance of the pipe is free, 231 when none was in time). The
/// timeout is DosWaitNPipe's, in milliseconds (TODO(unverified): the REXX
/// reference says microseconds); omitted or 0 the pipe's default, -1
/// until one is free.
fn sys_wait_named_pipe(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 2)?;
    let timeout = whole_arg(i, n, a, 1, WAIT_FOREVER, 0)?;
    let msec = if timeout == WAIT_FOREVER { u32::MAX } else { u32::try_from(timeout).unwrap_or(u32::MAX - 1) };
    Ok(i.host.wait_pipe(req(a, 0), msec).to_string().into_bytes())
}

/// SysGetMessage(num[, file][, str1, ... str9]): message num of the file
/// (OSO001.MSG by default; looked for in C:\, the current directory and
/// along DPATH), its `%1` … `%9` replaced; when it cannot be read, the
/// text DosGetMessage gives in its place.
fn sys_get_message(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 2 + MAX_INSERTS)?;
    let number = u32::try_from(whole_arg(i, n, a, 0, 0, 0)?).map_err(|_| bad(n, "a number is out of range"))?;
    let file = opt(a, 1).filter(|f| !f.is_empty()).unwrap_or(DEFAULT_MESSAGE_FILE).to_vec();
    let inserts: Vec<Vec<u8>> = (2..a.len()).map(|k| req(a, k).to_vec()).collect();
    Ok(i.host.message(number, &file, &inserts).unwrap_or_default())
}

/// SysSetObjectData(name, setup): 1 when the object was updated.
fn sys_set_object_data(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 2)?;
    Ok(wps_done(i, WpsRequest::SetData { name: req(a, 0).to_vec(), setup: req(a, 1).to_vec() }))
}

/// SysOpenObject(name, view, flag): 1 when a view was opened — by
/// `_wpViewObject` (surfacing one that is open) when `flag` is TRUE, by
/// `_wpOpen` when FALSE. The view is a number or a name of [`VIEW_NAMES`];
/// the flag 1 / 0 or TRUE / FALSE (TODO(unverified): the words).
fn sys_open_object(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 3, 3)?;
    let view_arg = req(a, 1).trim_ascii();
    let view = match VIEW_NAMES.iter().find(|(name, _)| name.as_bytes().eq_ignore_ascii_case(view_arg)) {
        Some(&(_, v)) => v,
        None => u32::try_from(whole_arg(i, n, a, 1, 0, 0)?).map_err(|_| bad(n, "a view was needed"))?,
    };
    let flag = req(a, 2).trim_ascii();
    let resurface = if flag.eq_ignore_ascii_case(b"TRUE") || flag == b"1" { true }
        else if flag.eq_ignore_ascii_case(b"FALSE") || flag == b"0" { false }
        else { return Err(bad(n, "the flag must be TRUE or FALSE")) };
    Ok(wps_done(i, WpsRequest::Open { name: req(a, 0).to_vec(), view, resurface }))
}

/// SysMoveObject, SysCopyObject, SysCreateShadow(nameofObject,
/// nameofDest): 1 when the object was moved, copied or shadowed into the
/// folder.
fn object_to_folder(i: &mut Interp, n: &[u8], a: Args, make: fn(Vec<u8>, Vec<u8>) -> WpsRequest) -> R<Vec<u8>> {
    count(n, a, 2, 2)?;
    Ok(wps_done(i, make(req(a, 0).to_vec(), req(a, 1).to_vec())))
}

/// SysRegisterObjectClass(classname, modulename): 1 when registered.
fn sys_register_object_class(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 2, 2)?;
    Ok(wps_done(i, WpsRequest::Register { class: req(a, 0).to_vec(), module: req(a, 1).to_vec() }))
}

/// SysDeregisterObjectClass(classname): 1 when deregistered.
fn sys_deregister_object_class(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    Ok(wps_done(i, WpsRequest::Deregister { class: req(a, 0).to_vec() }))
}

/// SysQueryClassList(stem): the registered classes into the stem, each
/// entry the class's name, a blank and its module's (TODO(unverified):
/// the reference's example shows only the entries' count and names).
fn sys_query_class_list(i: &mut Interp, n: &[u8], a: Args) -> R<Vec<u8>> {
    count(n, a, 1, 1)?;
    let stem = stem_arg(n, a, 0)?;
    let classes = match i.host.wps(WpsRequest::Classes) {
        Some(WpsAnswer::Classes(list)) => list,
        _ => Vec::new(),
    };
    let items = classes.into_iter().map(|(class, module)| [class.as_slice(), b" ", module.as_slice()].concat()).collect();
    fill_stem(i, &stem, items)?;
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_and_masks() {
        assert_eq!(attribute_letters(0x21), b"A--R-");
        assert_eq!(attribute_letters(0x10), b"-D---");
        assert!(mask_fits(b"*+***", 0x10));
        assert!(!mask_fits(b"*-***", 0x10));
        assert!(mask_fits(b"+***-", 0x20));
    }

    #[test]
    fn tree_lines_are_laid_out() {
        let e = super::super::interp::FileInfo {
            name: b"CONFIG.SYS".to_vec(), size: 1234,
            date: ((2026 - 1980) << 9 | 11 << 5 | 20) as u16, time: (15 << 11 | 7 << 5) as u16, attributes: 0x20,
        };
        let opts = |short_time, names_only| TreeOptions { files: true, dirs: true, recurse: false, short_time, names_only, mask: b"*****".to_vec() };
        assert_eq!(String::from_utf8(tree_line(b"C:\\", &e, &opts(false, false))).unwrap(), "11/20/26   3:07p        1234  A----  C:\\CONFIG.SYS");
        assert_eq!(String::from_utf8(tree_line(b"C:\\", &e, &opts(true, false))).unwrap(), "26/11/20/15/07        1234  A----  C:\\CONFIG.SYS");
        assert_eq!(tree_line(b"C:\\", &e, &opts(false, true)), b"C:\\CONFIG.SYS");
        assert_eq!(split_dir(b"C:\\A\\*.TXT"), (&b"C:\\A\\"[..], &b"*.TXT"[..]));
    }
}
