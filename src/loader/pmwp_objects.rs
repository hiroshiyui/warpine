// SPDX-License-Identifier: GPL-3.0-or-later
//
//! PMWP's Workplace object calls (ADR-0129, ADR-0130): `WinQueryObject`,
//! `WinCreateObject`, `WinDestroyObject` and `WinSetObjectData`, and the
//! class registry (`WinRegisterObjectClass`, `WinDeregisterObjectClass`,
//! `WinEnumObjectClasses`), over the user profile where the SDK's `WPAbstract` keeps its objects
//! (`wps_setup.rs` names the format).
//!
//! The Workplace classes are guest code (`libwps`), and there is no
//! Workplace Shell process yet to hold their objects, so the host makes no
//! object itself: `WinCreateObject` writes a record of the class without
//! saved values and queues its title and setup string, and
//! `WinSetObjectData` queues more; `libwps` makes the object
//! (`wpSetupOnce`) or applies what is queued (`wpSetup`) when a process
//! asks for it (`wpclsQueryObject`). The handle is valid at once, in every
//! process; the class is checked only then (it must be registered there
//! and descend from `WPAbstract`).

use super::guest_ptr::GuestPtr;
use super::constants::HINI_USERPROFILE;
use super::mutex_ext::MutexExt;
use super::pmshapi::ProfileTable;
use super::vfs::DriveManager;
use super::locale::is_dbcs_lead_byte;
use super::wps_setup::{self as setup, APP_FILE_HANDLES, APP_LOCATIONS, APP_FILE_PATHS, APP_HANDLES, APP_OBJECTS, APP_OBJECT_IDS,
                       APP_PENDING, APP_CLASSES, APP_REPLACEMENTS, FILE_HANDLE_CLASS, FIRST_FILE_HANDLE, FIRST_HANDLE, KEY_NEXT, KEY_NEXT_FILE};
use super::Loader;
use super::rexx::interp::{IfExists, WpsAnswer, WpsRequest};

/// The SDK's Workplace classes (`libwps`, ADR-0129), registered from the
/// start in every process that links them: `WinEnumObjectClasses` lists
/// them with [`BUILTIN_MODULE`], and they cannot be registered or
/// deregistered (TODO(unverified): OS/2 lists its own classes from OS2.INI).
const BUILTIN_CLASSES: [&str; 15] = ["WPObject", "WPAbstract", "WPTransient", "WPFileSystem", "WPDataFile",
                                     "WPFolder", "WPDesktop", "WPProgram", "WPShadow", "WPRootFolder", "WPDisk",
                                     "WPDrives", "WPTrashBin", "WPLaunchPad", "WPPrinter"];
/// The module `WinEnumObjectClasses` names for the built-in classes, as
/// OS/2 keeps them in PMWP.DLL.
const BUILTIN_MODULE: &str = "PMWP";
/// The longest class or module name `WinRegisterObjectClass` takes
/// (TODO(unverified): Warpine's bound; CCHMAXPATH less its NUL).
const MAX_CLASS_NAME: usize = 259;
/// The most classes registered at once (TODO(unverified): Warpine's bound,
/// so `WinEnumObjectClasses`' list stays small).
const MAX_CLASSES: usize = 1024;
/// `OBJCLASS`: `pNext`, `pszClassName`, `pszModName`.
const OBJCLASS_SIZE: u32 = 12;
/// A WE program's `OBJCLASS`: three 8-byte pointers (`os2/pmwp.h` at 64
/// bits, measured with clang; round nine W4).
const OBJCLASS_SIZE_WE: u32 = 24;

/// The Workplace Shell process's pipe (ADR-0162): the process that creates
/// it is the shell, and the others' `Win*Object` calls go through it.
pub const WPS_PIPE: &str = "\\PIPE\\WARPINE\\WPS";
/// How long a call waits for the shell (ADR-0162: as long as for a program
/// reading its input, ADR-0052).
const SHELL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// The requests (Warpine's own format, shared with `apps/wpshell`): the
/// operation, two numbers, then four strings, each a 16-bit length and
/// its bytes; the answer is one 32-bit number.
const SHELL_CREATE: u32 = 1;
const SHELL_SET_DATA: u32 = 2;
const SHELL_DESTROY: u32 = 3;
const SHELL_OPEN: u32 = 4;
// 5 is the shell's own stop request (`WPSHELL /Q`).
const SHELL_MOVE: u32 = 6;
const SHELL_COPY: u32 = 7;
const SHELL_SHADOW: u32 = 8;
const SHELL_SAVE: u32 = 9;
/// The Workplace Shell program a call that needs a shell starts when none
/// runs (ADR-0162 addendum; where `make -C apps install` puts it).
pub const SHELL_PROGRAM: &str = "C:\\WARPINE\\SHELL\\WPSHELL.EXE";
/// Its folder, which no guest may change (ADR-0162 addendum).
pub const SHELL_FOLDER: &str = "C:\\WARPINE\\SHELL";
/// How long a call waits for a shell it started to serve its pipe
/// (TODO(unverified): Warpine's bound; starting a PM program and making the
/// recorded objects takes longer than answering one request).
const SHELL_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
/// How long the end of a shell that stopped serving its pipe may take to be
/// seen (TODO(unverified): Warpine's bound).
const SHELL_REAP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
/// The shell this process started last, if any; held while a start is
/// made, so one start at a time in a process (a second thread asking waits).
static SHELL_STARTED: std::sync::Mutex<Option<StartedShell>> = std::sync::Mutex::new(None);

/// A Workplace Shell process this process started (ADR-0162 addendum).
struct StartedShell {
    /// Whether it still runs (cleared by its reaper).
    alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Until when it may take to serve its pipe.
    deadline: std::time::Instant,
    /// Whether it has answered a call.
    served: bool,
}

/// What a call needing a shell does when none serves.
#[derive(Debug, PartialEq)]
enum ShellStart {
    /// Start one.
    Start,
    /// Wait for the one started before, which still runs, until its
    /// deadline (code review 2026-12-05: a shell that never served was
    /// started again at every call, piling up).
    Wait,
}

/// Whether to start a shell, given the one started before (`alive`, if any).
fn shell_start(started_alive: Option<bool>) -> ShellStart {
    if started_alive == Some(true) { ShellStart::Wait } else { ShellStart::Start }
}

/// A request to the shell in its message format.
fn shell_request(op: u32, a: u32, b: u32, strings: [&[u8]; 4]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(12 + strings.iter().map(|s| 2 + s.len()).sum::<usize>());
    for v in [op, a, b] { msg.extend_from_slice(&v.to_le_bytes()); }
    for s in strings {
        // Each string is at most MAX_STRING bytes (wps_string).
        msg.extend_from_slice(&(s.len().min(u16::MAX as usize) as u16).to_le_bytes());
        msg.extend_from_slice(&s[..s.len().min(u16::MAX as usize)]);
    }
    msg
}

/// `WrpSetTaskbarWindow`'s edges (`os2/warpine.h`): the bar along the top,
/// bottom, left or right of the screen.
pub const WRP_EDGE_TOP: u32 = 0;
pub const WRP_EDGE_LAST: u32 = 3;
/// The thickest strip a Task Bar may hold, in pels (Warpine's bound).
pub const MAX_TASKBAR_THICKNESS: u32 = 256;
/// The largest coordinate of a Task Bar button (`WrpSetTaskbarButtonRect`).
const MAX_BUTTON_COORD: i32 = 0x7FFF;
use crate::desktop::proto::MAX_TASKBAR_BUTTONS;

/// `WinCreateObject`'s flags (Warpine's values: the Reference names them
/// without values).
pub const CO_FAILIFEXISTS: u32 = 0;
pub const CO_REPLACEIFEXISTS: u32 = 1;
pub const CO_UPDATEIFEXISTS: u32 = 2;

/// How many taken handles the allocator steps over before it gives up.
const MAX_HANDLE_PROBES: u32 = 4096;
/// The low word of a handle: its index within its class.
const HANDLE_INDEX_MASK: u32 = 0xFFFF;
/// The last abstract object's handle: abstract handles stay in
/// `0x0002xxxx`, below the file objects' class.
const LAST_HANDLE: u32 = FIRST_HANDLE | HANDLE_INDEX_MASK;
/// The last file object's handle.
const LAST_FILE_HANDLE: u32 = FIRST_FILE_HANDLE | HANDLE_INDEX_MASK;

/// The objects a package's process made through the Workplace Shell's
/// bus service (ADR-0170 step 3): handles `0x0004xxxx`, beside the
/// abstract and file objects', each mapped to the Shell's object ID in the
/// package's own user profile (TODO(unverified): Warpine's own).
const APP_SHELL_OBJECTS: &[u8] = b"WrpWPS:ShellObjects";
const APP_SHELL_IDS: &[u8] = b"WrpWPS:ShellIDs";
const KEY_NEXT_SHELL: &[u8] = b"NextShell";
const FIRST_SHELL_HANDLE: u32 = 0x0004_0001;
const LAST_SHELL_HANDLE: u32 = FIRST_SHELL_HANDLE | HANDLE_INDEX_MASK;
const SHELL_HANDLE_CLASS: u32 = 0x0004;
/// The Shell's bus service (`sdk/include/wrpsvc.idl`).
const SHELL_SERVICE: &str = "org.warpine.Shell";
const SHELL_OBJECT_PATH: &str = "/org/warpine/Shell";
/// How long a package's object call waits for the Shell (the broker's
/// launcher may start it meanwhile, which stretches the wait).
const SHELL_BUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
/// How long a package's file dialog waits for the user's choice in the
/// Shell's (`ChooseFile`): the user is reading folders meanwhile.
const CHOOSE_FILE_TIMEOUT: std::time::Duration = crate::bus::proto::MAX_USER_WAIT;

/// What the Shell's bus service said to a package's call.
#[derive(Debug, PartialEq)]
enum BusAnswer {
    /// Its result.
    Value(crate::bus::proto::Args),
    /// An error: refused (`org.warpine.Shell.Denied`) or a bad call; the
    /// call fails, with no fallback.
    Refused,
    /// No Shell answered (no bus, no link, no Shell to start): the call is
    /// carried out in the process, as before (ADR-0130).
    Unreachable,
}

/// The codepage of the strings Warpine itself sends the Shell.
const UTF_8: u32 = 1208;

/// How long a package's first start waits for the user's answer about its
/// dangerous grants (`ConfirmGrants`).
const CONFIRM_GRANTS_TIMEOUT: std::time::Duration = crate::bus::proto::MAX_USER_WAIT;

/// Ask the user, through the Workplace Shell, whether package `id` (named
/// `name`) may have its dangerous grants `words` (ADR-0211 decision 5):
/// asked on a bus link of this process's own, outside every package,
/// before it takes the package's policy. `None` when no Shell answered.
pub fn confirm_grants_through_shell(services: &std::path::Path, id: &str, name: &str, words: &str) -> Option<bool> {
    use crate::bus::client::{never, BusLink, Outcome, Target};
    let link = BusLink::open(services, None).ok()?;
    let args = shell_args("ConfirmGrants", &[("package", id.as_bytes()), ("name", name.as_bytes()), ("grants", words.as_bytes())], None, UTF_8);
    let to = Target::new(SHELL_SERVICE, SHELL_OBJECT_PATH, SHELL_SERVICE, "ConfirmGrants");
    let answer = match link.call(&to, args, CONFIRM_GRANTS_TIMEOUT, &never) {
        Outcome::Answer(d) if d.kind == crate::bus::proto::Kind::Reply => shell_bool(&d.args),
        other => {
            log::info!("[wps] the Workplace Shell's ConfirmGrants not reached ({other:?})");
            None
        }
    };
    link.close();
    answer
}

/// The name the Shell's `Denied` arrives under.
const SHELL_DENIED: &str = "org.warpine.Shell.Denied";

/// What came of a question to the user through the Workplace Shell.
#[derive(Debug, PartialEq, Eq)]
pub enum ShellAnswer {
    Said(u32),
    /// The Shell does not ask it now: another question is open.
    Refused,
    /// The box ended, or the time did, without an answer.
    Unanswered,
    /// No Shell is there to ask.
    NoShell,
}

/// Ask the user, through the Workplace Shell, whether package `id` (named
/// `name`), signed by a key not trusted yet, runs (ADR-0226 item 5).
pub fn ask_shell_about_signer(services: &std::path::Path, id: &str, name: &str, key: &str, signer: &str, warnings: &str) -> ShellAnswer {
    ask_shell(services, "ConfirmSigner", &[("package", id), ("name", name), ("key", key), ("signer", signer), ("warnings", warnings)])
}

/// Ask the user, through the Workplace Shell, whether version `to` of
/// package `id` (named `name`), `signed` as said, replaces version `from`
/// (ADR-0232): `Said(1)` when it does.
pub fn ask_shell_about_update(services: &std::path::Path, id: &str, name: &str, from: &str, to: &str, signed: &str) -> ShellAnswer {
    ask_shell(services, "ConfirmUpdate", &[("package", id), ("name", name), ("installed", from), ("version", to), ("signer", signed)])
}

/// The Workplace Shell's `method`, a question to the user about a package
/// with a number for its answer; on a bus link as
/// [`confirm_grants_through_shell`]'s.
fn ask_shell(services: &std::path::Path, method: &str, strings: &[(&str, &str)]) -> ShellAnswer {
    use crate::bus::client::{never, BusLink, Target};
    let Ok(link) = BusLink::open(services, None) else { return ShellAnswer::Unanswered };
    let strings: Vec<_> = strings.iter().map(|(n, v)| (*n, v.as_bytes())).collect();
    let args = shell_args(method, &strings, None, UTF_8);
    let answer = link.call(&Target::new(SHELL_SERVICE, SHELL_OBJECT_PATH, SHELL_SERVICE, method), args, CONFIRM_GRANTS_TIMEOUT, &never);
    link.close();
    let said = question_answer(&answer);
    if !matches!(said, ShellAnswer::Said(_)) { log::info!("[wps] the Workplace Shell's {method}: {said:?} ({answer:?})"); }
    said
}

/// What the bus's `answer` to [`ask_shell`]'s question means. Only a bus that knows
/// of no Shell means nobody can be asked (a signer's package then runs, an update does not); whatever
/// else went wrong (the bus full or gone, a Shell that did not start in
/// time or ended with its box open) is no answer, so that nobody gains by making it go wrong.
fn question_answer(answer: &crate::bus::client::Outcome) -> ShellAnswer {
    use crate::bus::client::Outcome;
    use crate::bus::proto::{Kind, DONE_NO_SUCH_NAME};
    match answer {
        Outcome::Answer(d) if d.kind == Kind::Reply => shell_ulong(&d.args).map_or(ShellAnswer::Unanswered, ShellAnswer::Said),
        Outcome::Answer(d) if d.error == SHELL_DENIED => ShellAnswer::Refused,
        Outcome::Done(DONE_NO_SUCH_NAME) => ShellAnswer::NoShell,
        _ => ShellAnswer::Unanswered,
    }
}

/// How long a start waits for the Shell to take a notification.
const NOTIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Show a notification through the Workplace Shell, in Warpine's own name,
/// if one runs: none is started for it, which would hold up the start.
pub fn notify_through_shell(services: &std::path::Path, title: &str, text: &str) {
    use crate::bus::client::{never, BusLink, Outcome, Target};
    const NOTIFICATIONS: &str = "org.warpine.Notifications";
    let Ok(link) = BusLink::open(services, None) else { return };
    if !link.has_owner(NOTIFICATIONS) { link.close(); log::warn!("{title}: {text}"); return; }
    let args = shell_args("Notify", &[("title", title.as_bytes()), ("text", text.as_bytes())], None, UTF_8);
    let to = Target::new(NOTIFICATIONS, "/org/warpine/Notifications", NOTIFICATIONS, "Notify");
    let answer = link.call(&to, args, NOTIFY_TIMEOUT, &never);
    if !matches!(answer, Outcome::Answer(_)) { log::info!("[wps] not shown on the desktop ({answer:?}): {title}: {text}"); }
    link.close();
}

/// A call's arguments as the Shell's skeleton takes them: a struct named
/// after the method, of string members and, last, `flags` when given.
fn shell_args(member: &str, strings: &[(&str, &[u8])], flags: Option<u32>, cp: u32) -> crate::bus::proto::Args {
    use crate::bus::types::{encode_type, CdrWriter, Type};
    let mut members: Vec<(String, Type)> = strings.iter().map(|(n, _)| (n.to_string(), Type::String(0))).collect();
    let mut w = CdrWriter { bytes: Vec::new() };
    for (_, v) in strings { w.string(super::codepage::cp_decode(v, cp).as_bytes()); }
    if let Some(f) = flags {
        members.push(("flags".into(), Type::ULong));
        w.u32(f);
    }
    let mut signature = Vec::new();
    encode_type(&Type::Struct(member.into(), members), &mut signature);
    crate::bus::proto::Args { signature, body: w.bytes }
}

/// A string result, in codepage `cp`.
fn shell_string(args: &crate::bus::proto::Args, cp: u32) -> Option<Vec<u8>> {
    use crate::bus::types::{decode_type, CdrReader, Type};
    if decode_type(&args.signature)? != Type::String(0) { return None; }
    let text = std::str::from_utf8(CdrReader::new(&args.body).string()?).ok()?;
    Some(super::codepage::cp_encode(text, cp))
}

/// A `sequence<string>` result, each in codepage `cp`; at most
/// [`MAX_SHELL_STRINGS`].
fn shell_strings(args: &crate::bus::proto::Args, cp: u32) -> Option<Vec<Vec<u8>>> {
    use crate::bus::types::{decode_type, CdrReader, Type};
    let Type::Sequence(element, _) = decode_type(&args.signature)? else { return None };
    if *element != Type::String(0) { return None; }
    let mut r = CdrReader::new(&args.body);
    let n = r.u32()? as usize;
    if n > MAX_SHELL_STRINGS { return None; }
    (0..n).map(|_| {
        let text = std::str::from_utf8(r.string()?).ok()?;
        Some(super::codepage::cp_encode(text, cp))
    }).collect()
}

/// The most strings a Shell answer is read with (its `QueryProgram` gives
/// six).
const MAX_SHELL_STRINGS: usize = 64;

/// The fields of `QueryProgram`'s answer: title, program, parameters,
/// start-up folder, `PROG_*` type, folder ID.
const QUERY_PROGRAM_FIELDS: usize = 6;

/// A boolean result.
fn shell_bool(args: &crate::bus::proto::Args) -> Option<bool> {
    use crate::bus::types::{decode_type, CdrReader, Type};
    if decode_type(&args.signature)? != Type::Boolean { return None; }
    CdrReader::new(&args.body).u8().map(|b| b != 0)
}

/// An unsigned long result.
fn shell_ulong(args: &crate::bus::proto::Args) -> Option<u32> {
    use crate::bus::types::{decode_type, CdrReader, Type};
    if decode_type(&args.signature)? != Type::ULong { return None; }
    CdrReader::new(&args.body).u32()
}

/// The first handle of `first..=last` from `next` on (wrapping to `first`
/// after `last`) that `taken` refuses, probing at most
/// [`MAX_HANDLE_PROBES`]; and the counter's next value. Code review
/// 2026-12-04: the counters only grew, so abstract handles ran into the
/// file objects' `0x0003xxxx` and file handles, at the end of their
/// class, found none although the first ones were free.
fn probe_handle(first: u32, last: u32, next: u32, taken: impl Fn(u32) -> bool) -> Option<(u32, u32)> {
    let span = last - first + 1;
    let start = if (first..=last).contains(&next) { next - first } else { 0 };
    let h = (0..MAX_HANDLE_PROBES.min(span)).map(|i| first + (start + i) % span).find(|&h| !taken(h))?;
    Some((h, if h == last { first } else { h + 1 }))
}
/// The system folders' object IDs (the PM Reference's predefined IDs,
/// `<LOCATION_DESKTOP>` the active desktop) and their directories
/// (TODO(unverified): Warpine's own places; libwps makes each folder,
/// its parents first, the first time its ID is asked for, from the same
/// table in `sdk/wps/wpdesk.c`).
const SYSTEM_FOLDER_IDS: [(&str, &str); 11] = [
    ("<WP_DESKTOP>", "C:\\Desktop"),
    ("<LOCATION_DESKTOP>", "C:\\Desktop"),
    ("<WP_NOWHERE>", "C:\\Nowhere"),
    ("<WP_OS2SYS>", "C:\\Desktop\\System"),
    ("<WP_CONFIG>", "C:\\Desktop\\System\\System Setup"),
    ("<WP_START>", "C:\\Desktop\\System\\Startup"),
    ("<WP_DRIVES>", "C:\\Desktop\\System\\Drives"),
    ("<WP_TOOLS>", "C:\\Desktop\\System\\Productivity"),
    ("<WP_TEMPS>", "C:\\Desktop\\Templates"),
    ("<WP_INFO>", "C:\\Desktop\\Information"),
    ("<WP_TRASH>", "C:\\Trash Bin"),
];

/// The most program objects one folder's listing gives (OS/2 1.x's
/// `PrfQueryProgramTitles`; Warpine's bound).
pub const MAX_LISTED_PROGRAMS: usize = 1024;

/// The longest string these calls read.
const MAX_STRING: usize = 4096;
/// The longest setup string queued for one object.
const MAX_QUEUED: usize = 64 * 1024;

/// The user profile, locked, for one call.
struct Store<'a> {
    profiles: &'a ProfileTable,
    dm: &'a DriveManager,
    /// The process codepage: file names' keys upper-case only its
    /// single-byte characters.
    cp: u32,
    /// The user profile as last read, until the next write (code review
    /// 2026-12-03: every probe of a handle read the whole file again).
    cache: std::cell::RefCell<Option<Vec<super::profile::Profile>>>,
}

impl Store<'_> {
    fn get(&self, app: &[u8], key: &[u8]) -> Option<Vec<u8>> {
        let mut cache = self.cache.borrow_mut();
        if cache.is_none() {
            *cache = Some(self.profiles.load_all(self.dm, HINI_USERPROFILE).ok()?);
        }
        cache.as_ref()?.iter().find_map(|p| p.get(app, key).map(<[u8]>::to_vec))
    }

    fn put(&self, app: &[u8], key: &[u8], value: Option<&[u8]>) -> bool {
        *self.cache.borrow_mut() = None;
        self.profiles.write(self.dm, HINI_USERPROFILE, app, Some(key), value).is_ok()
    }

    /// The key of a file name: its single-byte letters in upper case, a
    /// double-byte character's bytes as they are (code review 2026-12-03:
    /// upper-casing a trail byte made two names one key).
    fn file_key(&self, path: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(path.len());
        let mut i = 0;
        while i < path.len() {
            let b = path[i];
            if super::locale::is_dbcs_lead_byte(b, self.cp) && i + 1 < path.len() {
                out.extend_from_slice(&path[i..i + 2]);
                i += 2;
            } else {
                out.push(b.to_ascii_uppercase());
                i += 1;
            }
        }
        out
    }

    fn program_fields(&self, h: u32) -> Option<setup::ProgramFields> {
        let key = setup::handle_key(h);
        let record = self.get(APP_OBJECTS, key.as_bytes())?;
        setup::program_fields(&record, &self.get(APP_PENDING, key.as_bytes()).unwrap_or_default(), &self.is_lead())
    }

    fn stored(&self, h: u32) -> bool {
        self.get(APP_OBJECTS, setup::handle_key(h).as_bytes()).is_some_and(|r| !r.is_empty())
    }

    /// The stored object an object ID names.
    fn by_id(&self, id: &[u8]) -> Option<u32> {
        let h = u32::from_le_bytes(<[u8; 4]>::try_from(self.get(APP_OBJECT_IDS, id)?.as_slice()).ok()?);
        self.stored(h).then_some(h)
    }

    /// A handle no stored object has, the counter moved past it.
    fn new_handle(&self) -> Option<u32> {
        let next = self.get(APP_HANDLES, KEY_NEXT)
            .and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok())
            .map_or(FIRST_HANDLE, u32::from_le_bytes);
        let (h, after) = probe_handle(FIRST_HANDLE, LAST_HANDLE, next, |h| self.stored(h))?;
        self.put(APP_HANDLES, KEY_NEXT, Some(&after.to_le_bytes())).then_some(h)
    }

    /// The handle of the file or directory at fully qualified `path`
    /// (given at its first request, kept in the user profile).
    fn file_handle(&self, path: &[u8]) -> Option<u32> {
        let key = self.file_key(path);
        if let Some(h) = self.get(APP_FILE_HANDLES, &key).and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok()) {
            return Some(u32::from_le_bytes(h));
        }
        let next = self.get(APP_HANDLES, KEY_NEXT_FILE)
            .and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok())
            .map_or(FIRST_FILE_HANDLE, u32::from_le_bytes);
        let (h, after) = probe_handle(FIRST_FILE_HANDLE, LAST_FILE_HANDLE, next, |h| self.file_path(h).is_some())?;
        (self.put(APP_HANDLES, KEY_NEXT_FILE, Some(&after.to_le_bytes()))
            && self.put(APP_FILE_PATHS, setup::handle_key(h).as_bytes(), Some(path))
            && self.put(APP_FILE_HANDLES, &key, Some(&h.to_le_bytes()))).then_some(h)
    }

    /// The path file handle `h` was given for.
    fn file_path(&self, h: u32) -> Option<Vec<u8>> {
        self.get(APP_FILE_PATHS, setup::handle_key(h).as_bytes()).filter(|p| !p.is_empty())
    }

    /// The Shell's object ID of a package's handle `h` (ADR-0170 step 3).
    fn shell_id(&self, h: u32) -> Option<Vec<u8>> {
        if h >> 16 != SHELL_HANDLE_CLASS { return None; }
        self.get(APP_SHELL_OBJECTS, setup::handle_key(h).as_bytes()).filter(|i| !i.is_empty())
    }

    /// The handle of the Shell's object ID `id`, if it has one here.
    fn shell_handle(&self, id: &[u8]) -> Option<u32> {
        let h = u32::from_le_bytes(<[u8; 4]>::try_from(self.get(APP_SHELL_IDS, id)?.as_slice()).ok()?);
        self.shell_id(h).is_some_and(|i| i == id).then_some(h)
    }

    /// A handle for the Shell's object ID `id`: its own, or a new one
    /// recorded.
    fn map_shell(&self, id: &[u8]) -> Option<u32> {
        if let Some(h) = self.shell_handle(id) { return Some(h); }
        let next = self.get(APP_HANDLES, KEY_NEXT_SHELL)
            .and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok())
            .map_or(FIRST_SHELL_HANDLE, u32::from_le_bytes);
        let (h, after) = probe_handle(FIRST_SHELL_HANDLE, LAST_SHELL_HANDLE, next, |h| self.shell_id(h).is_some())?;
        (self.put(APP_HANDLES, KEY_NEXT_SHELL, Some(&after.to_le_bytes()))
            && self.put(APP_SHELL_OBJECTS, setup::handle_key(h).as_bytes(), Some(id))
            && self.put(APP_SHELL_IDS, id, Some(&h.to_le_bytes()))).then_some(h)
    }

    /// Handle `h` names no Shell object any more.
    fn unmap_shell(&self, h: u32) {
        if let Some(id) = self.shell_id(h) { self.put(APP_SHELL_IDS, &id, None); }
        self.put(APP_SHELL_OBJECTS, setup::handle_key(h).as_bytes(), None);
    }

    /// The file handles of `old` and of everything under it (a directory)
    /// re-keyed to the same names under `new`, both fully qualified: the
    /// file or directory moved there. A handle the new name had before (a
    /// file deleted since) names nothing any more. Nothing is written when
    /// no handle is at or under `old`.
    fn follow_move(&self, old: &[u8], new: &[u8]) {
        let Ok(keys) = self.profiles.query_names(self.dm, HINI_USERPROFILE, Some(APP_FILE_HANDLES)) else { return };
        let old_key = self.file_key(old);
        let moved: Vec<(Vec<u8>, u32, Vec<u8>)> = keys.split(|&b| b == 0)
            .filter(|k| k.starts_with(&old_key) && matches!(k.get(old_key.len()), None | Some(b'\\')))
            .filter_map(|k| {
                let h = u32::from_le_bytes(<[u8; 4]>::try_from(self.get(APP_FILE_HANDLES, k)?.as_slice()).ok()?);
                // The rest of the name in the case it was given.
                let path = self.file_path(h).filter(|p| p.len() == k.len()).unwrap_or_else(|| k.to_vec());
                let mut to = new.to_vec();
                to.extend_from_slice(&path[old_key.len()..]);
                Some((k.to_vec(), h, to))
            })
            .collect();
        for (key, _, _) in &moved {
            self.put(APP_FILE_HANDLES, key, None);
        }
        for (_, h, to) in &moved {
            let key = self.file_key(to);
            if let Some(stale) = self.get(APP_FILE_HANDLES, &key).and_then(|v| <[u8; 4]>::try_from(v.as_slice()).ok()) {
                self.put(APP_FILE_PATHS, setup::handle_key(u32::from_le_bytes(stale)).as_bytes(), None);
            }
            self.put(APP_FILE_HANDLES, &key, Some(&h.to_le_bytes()));
            self.put(APP_FILE_PATHS, setup::handle_key(*h).as_bytes(), Some(to));
        }
    }

    /// The classes registered with `WinRegisterObjectClass`, with their
    /// modules, in the profile's order.
    fn registered_classes(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let names = self.profiles.query_names(self.dm, HINI_USERPROFILE, Some(APP_CLASSES)).unwrap_or_default();
        names.split(|&b| b == 0).filter(|n| !n.is_empty())
            .filter_map(|n| {
                let mut module = self.get(APP_CLASSES, n)?;
                if module.last() == Some(&0) { module.pop(); }
                Some((n.to_vec(), module))
            })
            .collect()
    }

    fn is_lead(&self) -> impl Fn(u8) -> bool { let cp = self.cp; move |b| is_dbcs_lead_byte(b, cp) }

    /// `more` queued for object `h` (nothing to queue writes nothing).
    fn queue(&self, h: u32, more: &[u8]) -> bool {
        if more.is_empty() { return true; }
        let key = setup::handle_key(h);
        let queued = setup::append(&self.get(APP_PENDING, key.as_bytes()).unwrap_or_default(), more, &self.is_lead());
        queued.len() <= MAX_QUEUED && self.put(APP_PENDING, key.as_bytes(), Some(&queued))
    }

    /// Object `h` gone: its record, its queue and every ID that names it.
    fn destroy(&self, h: u32) -> bool {
        if !self.stored(h) { return false; }
        let key = setup::handle_key(h);
        let ids = self.profiles.query_names(self.dm, HINI_USERPROFILE, Some(APP_OBJECT_IDS)).unwrap_or_default();
        for id in ids.split(|&b| b == 0).filter(|n| !n.is_empty()) {
            if self.get(APP_OBJECT_IDS, id).is_some_and(|v| v == h.to_le_bytes()) {
                self.put(APP_OBJECT_IDS, id, None);
            }
        }
        self.put(APP_PENDING, key.as_bytes(), None);
        self.put(APP_LOCATIONS, key.as_bytes(), None);
        self.put(APP_OBJECTS, key.as_bytes(), None)
    }
}

/// What starts the Workplace Shell program for a call that needs one:
/// the program's OS/2 path in, the flag saying whether it still runs out
/// ([`super::process::start_session_process`]).
pub(crate) trait ShellStarter: Fn(&str) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {}
impl<F: Fn(&str) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>>> ShellStarter for F {}

/// The Workplace objects of a process's session, by name rather than by
/// guest pointers: the `Win*Object` calls read their strings and come
/// here, and so does REXXUTIL (`SysCreateObject` …, ADR-0084 addendum),
/// which has no guest memory to read from when CMD.EXE runs it.
pub(crate) struct Workplace<'a, S: ShellStarter> {
    pub shared: &'a super::SharedState,
    /// The process codepage: file names' keys upper-case only its
    /// single-byte characters.
    pub cp: u32,
    /// How this process starts a shell ([`SHELL_PROGRAM`]).
    pub start: S,
}

impl Loader {
    /// A guest string (at most `MAX_STRING` bytes), never from Warpine's
    /// protected memory; empty for NULL.
    fn wps_string(&self, p: u32) -> Option<Vec<u8>> {
        if p == 0 { return Some(Vec::new()); }
        let mut out = Vec::new();
        while out.len() < MAX_STRING {
            let at = p.checked_add(out.len() as u32)?;
            match self.guest_read_buffer(at, 1)?[0] {
                0 => return Some(out),
                b => out.push(b),
            }
        }
        None
    }

    /// `WrpWpsReserveHandle(pszClass, phobj)` (WARPINE.36, ADR-0130
    /// addendum): a new abstract object handle with the record of class
    /// `pszClass` (no saved values yet), both under the user profile's
    /// cross-process lock, so libwps in any process or thread of the login
    /// never gives out a handle another has.
    pub(crate) fn wrp_wps_reserve_handle(&self, psz_class: u32, phobj: u32) -> u32 {
        use super::constants::{ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY, NO_ERROR};
        if psz_class == 0 || phobj == 0 { return ERROR_INVALID_PARAMETER; }
        let Some(class) = self.guest_cstr(psz_class, MAX_STRING) else { return ERROR_INVALID_PARAMETER };
        let Some(record) = setup::new_record(&class) else { return ERROR_INVALID_PARAMETER };
        let h = self.workplace().with_store(|s| {
            let h = s.new_handle()?;
            s.put(APP_OBJECTS, setup::handle_key(h).as_bytes(), Some(&record)).then_some(h)
        });
        match h {
            Some(h) if self.guest_write::<u32>(phobj, h).is_some() => NO_ERROR,
            Some(h) => { self.workplace().with_store(|s| s.destroy(h)); ERROR_INVALID_PARAMETER }
            None => ERROR_NOT_ENOUGH_MEMORY,
        }
    }

    /// `WrpSetTaskbarWindow(hwndFrame, edge, thickness)` (WARPINE.39,
    /// ADR-0192): the Workplace Shell names its Task Bar's frame, which
    /// then stays above every other frame of the session; `edge` and
    /// `thickness` say which strip of the screen it holds (`WRP_EDGE_TOP`
    /// and its height in pels; the work area leaves it free). 0 gives the
    /// place up. Only the installed shell may, as for the desktop window.
    pub(crate) fn wrp_set_taskbar_window(&self, hwnd: u32, edge: u32, thickness: u32) -> u32 {
        use super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, NO_ERROR};
        if !self.os2_exe_path().eq_ignore_ascii_case(SHELL_PROGRAM) {
            tracing::warn!("{} may not set the Task Bar: only {SHELL_PROGRAM} does", self.os2_exe_path());
            return ERROR_ACCESS_DENIED;
        }
        if hwnd != 0 && (edge > WRP_EDGE_LAST || thickness > MAX_TASKBAR_THICKNESS) { return ERROR_INVALID_PARAMETER; }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if hwnd != 0 && !wm.is_frame(hwnd) { return ERROR_INVALID_HANDLE; }
        wm.set_taskbar_frame(hwnd);
        wm.taskbar_strip = if hwnd == 0 { None } else { Some((edge, thickness)) };
        NO_ERROR
    }

    /// `WrpSetTaskbarButtonRect(hwndFrame, prcl)` (WARPINE.52, ADR-0216):
    /// where the Task Bar shows `hwndFrame`'s button, in the coordinates of
    /// the frame given to `WrpSetTaskbarWindow`: a window minimized shrinks
    /// into it. NULL forgets the button. The frame is mostly another
    /// program's, so its handle is only compared, never followed. Only the
    /// installed shell with a Task Bar may.
    pub(crate) fn wrp_set_taskbar_button_rect(&self, hwnd: u32, prcl: u32) -> u32 {
        use super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY, NO_ERROR};
        if !self.os2_exe_path().eq_ignore_ascii_case(SHELL_PROGRAM) {
            tracing::warn!("{} may not place Task Bar buttons: only {SHELL_PROGRAM} does", self.os2_exe_path());
            return ERROR_ACCESS_DENIED;
        }
        if hwnd == 0 { return ERROR_INVALID_HANDLE; }
        let on_a_bar = |low: i32, high: i32| 0 <= low && low < high && high <= MAX_BUTTON_COORD;
        let rect = match prcl {
            0 => None,
            p => match self.read_rectl(p) {
                Some(r) if on_a_bar(r.x_left, r.x_right) && on_a_bar(r.y_bottom, r.y_top) => Some(r),
                _ => return ERROR_INVALID_PARAMETER,
            },
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if wm.taskbar_frame == 0 { return ERROR_ACCESS_DENIED; }
        let at = wm.taskbar_buttons.iter().position(|(h, _)| *h == hwnd);
        match (at, rect) {
            (Some(i), Some(r)) => wm.taskbar_buttons[i].1 = r,
            (Some(i), None) => { wm.taskbar_buttons.swap_remove(i); }
            (None, Some(_)) if wm.taskbar_buttons.len() >= MAX_TASKBAR_BUTTONS => return ERROR_NOT_ENOUGH_MEMORY,
            (None, Some(r)) => wm.taskbar_buttons.push((hwnd, r)),
            (None, None) => {}
        }
        NO_ERROR
    }

    /// `WrpSetDesktopWindow(hwndFrame)` (WARPINE.37, ADR-0190): the
    /// Workplace Shell names its desktop view's frame, which then stays
    /// below every other frame of the session (0 gives the place up).
    /// Only the installed shell may (`SHELL_PROGRAM`, as for its pipe):
    /// `ERROR_ACCESS_DENIED` for any other program; a window that is not
    /// one of the process's frames is `ERROR_INVALID_HANDLE`.
    pub(crate) fn wrp_set_desktop_window(&self, hwnd: u32) -> u32 {
        use super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, NO_ERROR};
        if !self.os2_exe_path().eq_ignore_ascii_case(SHELL_PROGRAM) {
            tracing::warn!("{} may not set the desktop window: only {SHELL_PROGRAM} does", self.os2_exe_path());
            return ERROR_ACCESS_DENIED;
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if hwnd != 0 && !wm.is_frame(hwnd) { return ERROR_INVALID_HANDLE; }
        wm.set_desktop_frame(hwnd);
        NO_ERROR
    }

    /// This process's Workplace objects: its codepage, and a shell started
    /// as a session process with this program's environment.
    pub(crate) fn workplace(&self) -> Workplace<'_, impl ShellStarter + '_> {
        Workplace { shared: &self.shared, cp: self.process_codepage(), start: move |p: &str| self.start_session_program(p) }
    }

    /// After `DosMove` of `old` to `new` (fully qualified): the file
    /// handles at and under `old` name the same files under `new`, so a
    /// program's own moves keep the Workplace objects' handles (shadows,
    /// `WinQueryObjectPath`) right. Takes the profiles, then the drives:
    /// the caller holds neither.
    pub(crate) fn wps_files_moved(&self, old: &str, new: &str) {
        let cp = self.process_codepage();
        let (old, new) = (super::codepage::cp_encode(old, cp), super::codepage::cp_encode(new, cp));
        self.workplace().with_store(|s| s.follow_move(&old, &new));
    }

    /// WinQueryObject(PCSZ pszObjectID) -> HOBJECT: as [`Workplace::query_object`].
    pub fn win_query_object(&self, psz_id: u32) -> u32 {
        let Some(id) = self.wps_string(psz_id) else { return 0 };
        self.workplace().query_object(&id)
    }

    /// WinQueryObjectPath(HOBJECT, PSZ pszPathname, ULONG ulSize) -> BOOL:
    /// the fully qualified name a file object's handle was given for,
    /// NUL-terminated, into the caller's `ulSize` bytes. FALSE for a
    /// handle of no file object (an abstract object has no path) or a
    /// buffer too small (TODO(unverified): nothing is written then).
    pub fn win_query_object_path(&self, h: u32, psz: u32, cb: u32) -> u32 {
        if h >> 16 != FILE_HANDLE_CLASS || psz == 0 { return 0; }
        let Some(mut path) = self.workplace().with_store(|s| s.file_path(h)) else { return 0 };
        if path.len() + 1 > cb as usize { return 0; }
        path.push(0);
        self.guest_write_bytes(psz, &path).is_some() as u32
    }

    /// WinOpenObject(HOBJECT, ulView, fFlags) -> BOOL: as [`Workplace::open_object`].
    pub fn win_open_object(&self, h: u32, view: u32, flags: u32) -> u32 {
        self.workplace().open_object(h, view, flags != 0) as u32
    }

    /// WinMoveObject(hObjectofObject, hObjectofDest, ulReserved) ->
    /// HOBJECT: as [`Workplace::move_object`]; `ulReserved` is ignored.
    pub fn win_move_object(&self, h: u32, dest: u32, _reserved: u32) -> u32 {
        self.workplace().move_object(h, dest)
    }

    /// WinCopyObject(hObjectofObject, hObjectofDest, ulReserved) ->
    /// HOBJECT: as [`Workplace::copy_object`].
    pub fn win_copy_object(&self, h: u32, dest: u32, _reserved: u32) -> u32 {
        self.workplace().copy_object(h, dest)
    }

    /// WinCreateShadow(hObjectofObject, hObjectofDest, ulReserved) ->
    /// HOBJECT: as [`Workplace::create_shadow`].
    pub fn win_create_shadow(&self, h: u32, dest: u32, _reserved: u32) -> u32 {
        self.workplace().create_shadow(h, dest)
    }

    /// WinSaveObject(hObject, fAsync) -> BOOL: as [`Workplace::save_object`].
    pub fn win_save_object(&self, h: u32, asynchronous: u32) -> u32 {
        self.workplace().save_object(h, asynchronous != 0) as u32
    }

    /// WinCreateObject(pszClassName, pszTitle, pszSetupString, pszLocation,
    /// ulFlags) -> HOBJECT: as [`Workplace::create_object`].
    pub fn win_create_object(&self, p_class: u32, p_title: u32, p_setup: u32, p_location: u32, flags: u32) -> u32 {
        let (Some(class), Some(title), Some(setup_string), Some(location)) =
            (self.wps_string(p_class), self.wps_string(p_title), self.wps_string(p_setup), self.wps_string(p_location))
            else { return 0 };
        self.workplace().create_object(&class, &title, &setup_string, &location, flags)
    }

    /// WinDestroyObject(HOBJECT) -> BOOL: as [`Workplace::destroy_object`].
    pub fn win_destroy_object(&self, h: u32) -> u32 {
        self.workplace().destroy_object(h) as u32
    }

    /// WinSetObjectData(HOBJECT, pszSetupString) -> BOOL: as
    /// [`Workplace::set_object_data`].
    pub fn win_set_object_data(&self, h: u32, p_setup: u32) -> u32 {
        let Some(setup_string) = self.wps_string(p_setup) else { return 0 };
        self.workplace().set_object_data(h, &setup_string) as u32
    }

    /// WinRegisterObjectClass(pszClassName, pszModName) -> BOOL: as
    /// [`Workplace::register_class`].
    pub fn win_register_object_class(&self, p_class: u32, p_module: u32) -> u32 {
        let (Some(class), Some(module)) = (self.wps_string(p_class), self.wps_string(p_module)) else { return 0 };
        self.workplace().register_class(&class, &module) as u32
    }

    /// WinDeregisterObjectClass(pszClassName) -> BOOL: as
    /// [`Workplace::deregister_class`].
    pub fn win_deregister_object_class(&self, p_class: u32) -> u32 {
        let Some(class) = self.wps_string(p_class) else { return 0 };
        self.workplace().deregister_class(&class) as u32
    }

    /// WinReplaceObjectClass(pszOldClassName, pszNewClassName, fReplace)
    /// -> BOOL: as [`Workplace::replace_class`].
    pub fn win_replace_object_class(&self, p_old: u32, p_new: u32, replace: u32) -> u32 {
        let (Some(old), Some(new)) = (self.wps_string(p_old), self.wps_string(p_new)) else { return 0 };
        self.workplace().replace_class(&old, &new, replace != 0) as u32
    }

    /// WinEnumObjectClasses(POBJCLASS pObjClass, PULONG pSize) -> BOOL: the
    /// registered classes, the SDK's first, as a chain of `OBJCLASS` (the
    /// last `pNext` NULL) followed by their names, all inside the caller's
    /// buffer. A NULL buffer gives the size needed in `*pSize`; a buffer
    /// smaller than that gives FALSE with the size needed in `*pSize`
    /// (TODO(unverified): the Reference says only that a NULL buffer
    /// returns the size).
    /// A WE program's chain is of its 24-byte `OBJCLASS`, the pointers its
    /// own (raised into the high-memory window with its buffer; round nine
    /// W4).
    pub fn win_enum_object_classes(&self, p_buf: u32, p_size: u32) -> u32 {
        self.win_enum_object_classes_at(GuestPtr::narrow(p_buf), GuestPtr::narrow(p_size))
    }

    /// [`Self::win_enum_object_classes`] with its buffer and size where
    /// the program has them (ADR-0213 stage 5b): the chain's pointers are
    /// the program's own addresses in the buffer.
    pub(crate) fn win_enum_object_classes_at(&self, p_buf: GuestPtr, p_size: GuestPtr) -> u32 {
        if p_size.is_null() { return 0; }
        let list = self.workplace().classes();
        let we = self.is_we();
        let one = if we { OBJCLASS_SIZE_WE } else { OBJCLASS_SIZE };
        // Checked: the list is the user profile's (round nine W4 review).
        let strings = list.iter().try_fold(0u32, |n, (c, m)| {
            u32::try_from(c.len().checked_add(m.len())?.checked_add(2)?).ok().and_then(|l| n.checked_add(l))
        });
        let Some(needed) = strings.and_then(|s| u32::try_from(list.len()).ok()?.checked_mul(one)?.checked_add(s))
            else { return 0 };
        if p_buf.is_null() {
            return self.write_at::<u32>(p_size, needed).is_some() as u32;
        }
        let Some(have) = self.read_at::<u32>(p_size) else { return 0 };
        if have < needed || p_buf.checked_add(u64::from(needed)).is_none() {
            let _ = self.write_at::<u32>(p_size, needed); // best effort: the call is FALSE either way; the size needed is a courtesy
            return 0;
        }
        // The buffer's address as the program has it.
        let out = objclass_chain(&list, self.mparam_of(p_buf), if we { 8 } else { 4 });
        debug_assert_eq!(out.len(), needed as usize);
        self.write_bytes_at(p_buf, &out).is_some() as u32
    }
}

/// `WinEnumObjectClasses`' buffer at `p_buf`: a chain of `OBJCLASS`
/// (`pNext`, `pszClassName`, `pszModName`) of pointers `ptr` bytes wide
/// (4, or 8 for a WE program), the last `pNext` NULL, then the names; each
/// pointer an address in the buffer as the program has it (`p_buf`).
fn objclass_chain(list: &[(Vec<u8>, Vec<u8>)], p_buf: u64, ptr: usize) -> Vec<u8> {
    let one = 3 * ptr;
    let strings: usize = list.iter().map(|(c, m)| c.len() + m.len() + 2).sum();
    let mut out = vec![0u8; list.len() * one + strings];
    let put = |out: &mut [u8], at: usize, v: u64| {
        out[at..at + ptr].copy_from_slice(&v.to_le_bytes()[..ptr]);
    };
    let mut text = list.len() * one;
    for (i, (class, module)) in list.iter().enumerate() {
        let at = i * one;
        let next = if i + 1 < list.len() { p_buf.wrapping_add((at + one) as u64) } else { 0 };
        put(&mut out, at, next);
        for (field, name) in [(ptr, class), (2 * ptr, module)] {
            put(&mut out, at + field, p_buf.wrapping_add(text as u64));
            out[text..text + name.len()].copy_from_slice(name);
            text += name.len() + 1;
        }
    }
    out
}

impl<S: ShellStarter> Workplace<'_, S> {
    /// Run `f` over the user profile, locked (profiles before drives).
    /// The user profile's cross-process lock is held for the whole of `f`
    /// (ADR-0130 addendum), so a handle allocated and its record are one
    /// step for every process of the login.
    fn with_store<T>(&self, f: impl FnOnce(&Store) -> T) -> T {
        // The cross-process lock first, no lock of this process held while
        // it is waited for (ADR-0193 rule 5); the store's writes nest in it.
        let held = super::pmshapi::take_write_lock(&self.shared.profiles, &self.shared.drive_mgr, HINI_USERPROFILE);
        let profiles = self.shared.profiles.lock_or_recover();
        profiles.holding(held, || {
            let dm = self.shared.drive_mgr.lock_or_recover();
            let user = profiles.user_path().to_string();
            profiles.with_lock(&dm, &user, || f(&Store { profiles: &profiles, dm: &dm, cp: self.cp, cache: Default::default() }))
        })
    }

    /// Whether the process is ending (its calls stop waiting).
    fn stopping(&self) -> bool {
        self.shared.exit_requested.load(std::sync::atomic::Ordering::Relaxed) || self.shared.threads.exit_list_stops_caller()
    }

    /// Whether this process is the Workplace Shell (ADR-0162).
    fn is_shell(&self) -> bool { self.shared.wps_shell.load(std::sync::atomic::Ordering::SeqCst) }

    /// The package this process is, when it is one: its object calls go to
    /// the Shell's bus service (ADR-0170 step 3), as its pipe is kept from
    /// it.
    fn package(&self) -> Option<String> {
        self.shared.bus.lock_or_recover().policy.as_ref().map(|p| p.package.clone())
    }

    /// Ask the Shell to show the file dialog for this package's process
    /// (`ChooseFile`, ADR-0211 decision 3): `title` and the name it starts
    /// with (in the process codepage), a Save As dialog when `save`. The file the
    /// user picked, which the Shell granted this package (`Some(None)`:
    /// none picked); `None` when this is no package's process, it has no
    /// portal to open the file through, or no Shell answered: the program
    /// then gets the dialog of its own process, over its own grants.
    pub(crate) fn choose_file_through_shell(&self, title: &[u8], name: &[u8], save: bool) -> Option<Option<Vec<u8>>> {
        self.package()?;
        if !self.shared.drive_mgr.lock_or_recover().has_portal() { return None; }
        let args = shell_args("ChooseFile", &[("title", title), ("name", name)], Some(u32::from(save)), self.cp);
        match self.shell_bus_within("ChooseFile", args, CHOOSE_FILE_TIMEOUT) {
            BusAnswer::Value(v) => Some(shell_string(&v, self.cp).filter(|p| !p.is_empty())),
            BusAnswer::Refused | BusAnswer::Unreachable => None,
        }
    }

    /// Call `member` of the Shell's bus service for this package's process.
    fn shell_bus(&self, member: &str, args: crate::bus::proto::Args) -> BusAnswer {
        self.shell_bus_within(member, args, SHELL_BUS_TIMEOUT)
    }

    /// [`Self::shell_bus`], waiting up to `timeout` for the answer.
    fn shell_bus_within(&self, member: &str, args: crate::bus::proto::Args, timeout: std::time::Duration) -> BusAnswer {
        use crate::bus::{client::{Outcome, Target}, proto::Kind};
        let Some(link) = self.shared.bus.lock_or_recover().link.clone().filter(|l| !l.lost()) else { return BusAnswer::Unreachable };
        let to = Target::new(SHELL_SERVICE, SHELL_OBJECT_PATH, SHELL_SERVICE, member);
        let stop = || self.stopping();
        match link.call(&to, args, timeout, &stop) {
            Outcome::Answer(d) if d.kind == Kind::Reply => BusAnswer::Value(d.args),
            Outcome::Answer(d) => {
                log::info!("[wps] the Workplace Shell refused {member}: {}", d.error);
                BusAnswer::Refused
            }
            // Sent, and no answer: the Shell may have carried it out, so it
            // is not carried out a second time here (ADR-0223).
            lost @ (Outcome::Lost | Outcome::TimedOut | Outcome::Stopped) => {
                log::info!("[wps] the Workplace Shell did not answer {member} ({lost:?})");
                BusAnswer::Refused
            }
            other => {
                log::info!("[wps] the Workplace Shell's {member} not reached ({other:?}): carried out here");
                BusAnswer::Unreachable
            }
        }
    }

    /// Ask the Shell to record this package's program for the next session
    /// (`RecordSession`, ADR-0199 addendum): `program` its path in the
    /// package, `params` its arguments (in the process codepage), `pos` a
    /// record's `POS`. `Some(true)` recorded, `Some(false)` not (no Shut
    /// down recording, or refused), `None` when no Shell answered.
    pub(crate) fn record_session(&self, program: &str, params: &[u8], pos: &str) -> Option<bool> {
        let program = super::codepage::cp_encode(program, self.cp);
        let args = shell_args("RecordSession", &[("program", &program), ("parameters", params), ("pos", pos.as_bytes())], None, self.cp);
        match self.shell_bus("RecordSession", args) {
            BusAnswer::Value(v) => Some(shell_bool(&v) == Some(true)),
            BusAnswer::Refused => Some(false),
            BusAnswer::Unreachable => None,
        }
    }

    /// The object ID a package names: its own `<PKG_<ID>_name>` for a
    /// `<name>` it gave (as the Shell makes it, ADR-0170 step 1).
    fn package_id_of(&self, pkg: &str, id: &[u8]) -> Vec<u8> {
        let prefix = format!("<PKG_{pkg}_");
        if id.starts_with(b"<PKG_") || id.first() != Some(&b'<') { return id.to_vec(); }
        let mut full = prefix.into_bytes();
        full.extend_from_slice(&id[1..]);
        full
    }

    /// Whether the fully qualified `name` exists on a drive; a directory
    /// when `directory`.
    fn exists(&self, name: &[u8], directory: bool) -> bool {
        let name = super::codepage::cp_decode(name, self.cp);
        self.shared.drive_mgr.lock_or_recover().query_path_info(&name, super::constants::FIL_STANDARD)
            .is_ok_and(|st| !directory || st.attributes.contains(super::vfs::FileAttribute::DIRECTORY))
    }

    /// The handle an object ID (`<NAME>`) of a stored object names; or, for
    /// the fully qualified name of a file or directory that exists, its
    /// file object's handle, given at the first request and kept (the
    /// Reference: "the fully qualified filename of any file or
    /// directory"). NULLHANDLE when it names nothing.
    pub fn query_object(&self, id: &[u8]) -> u32 {
        if let Some(pkg) = self.package().filter(|_| id.first() == Some(&b'<')) {
            let full = self.package_id_of(&pkg, id);
            if let Some(h) = self.with_store(|s| s.shell_handle(&full)) { return h; }
        }
        if id.first() == Some(&b'<') {
            if let Some(h) = self.with_store(|s| s.by_id(id)) { return h; }
            // A system folder's ID names its directory once it exists
            // (libwps makes the desktop when it is first asked for).
            let Some(&(_, path)) = SYSTEM_FOLDER_IDS.iter().find(|(name, _)| name.as_bytes() == id) else { return 0 };
            return if self.exists(path.as_bytes(), false) { self.with_store(|s| s.file_handle(path.as_bytes()).unwrap_or(0)) } else { 0 };
        }
        if !is_fully_qualified(id) || !self.exists(id, false) { return 0; }
        self.with_store(|s| s.file_handle(id).unwrap_or(0))
    }

    /// Send a request to the Workplace Shell process and give its answer
    /// (ADR-0162); `None` when this process is the shell or no shell runs,
    /// so the call is carried out here (ADR-0130). A shell that does not
    /// answer within [`SHELL_TIMEOUT`] makes the call fail (`Some(0)`).
    fn shell_call(&self, op: u32, a: u32, b: u32, strings: [&[u8]; 4]) -> Option<u32> {
        if self.is_shell() { return None; }
        let path = self.shared.npipes.lock_or_recover().socket_path(WPS_PIPE).ok()?;
        let deadline = std::time::Instant::now() + SHELL_TIMEOUT;
        let late = || std::time::Instant::now() >= deadline || self.stopping();
        let end = loop {
            match super::npipe::open_client(&path, WPS_PIPE, &self.shared.os2_exe_path()) {
                Ok(c) => break c,
                // Every instance busy: wait for one, up to the deadline.
                Err(super::constants::ERROR_PIPE_BUSY) if !late() => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(super::constants::ERROR_PIPE_BUSY) => return Some(0),
                Err(_) => return None,
            }
        };
        let conn = end.conn.clone();
        let msg = shell_request(op, a, b, strings);
        if conn.write(&msg, true, false, &late, &|_| false).is_err() { return Some(0); }
        match conn.read(4, true, false, &late) {
            Ok(out) if out.data.len() == 4 => Some(u32::from_le_bytes(out.data[..4].try_into().ok()?)),
            _ => Some(0),
        }
    }

    /// A view of the object opened (or surfaced) by the Workplace Shell
    /// process (ADR-0162): `wpViewObject` when `resurface`, else `wpOpen`,
    /// as the Reference says. When no shell runs, the call starts one
    /// ([`Self::with_started_shell`]); false when none can start, and in
    /// the shell itself, whose program opens views through `libwps`
    /// directly.
    pub fn open_object(&self, h: u32, view: u32, resurface: bool) -> bool {
        if h == 0 { return false; }
        if let Some(id) = self.with_store(|s| s.shell_id(h)) {
            let args = shell_args("OpenObject", &[("id", &id)], None, self.cp);
            return matches!(self.shell_bus("OpenObject", args), BusAnswer::Value(v) if shell_bool(&v) == Some(true));
        }
        self.shell_needed(SHELL_OPEN, h, view | if resurface { 1 << 31 } else { 0 }) != 0
    }

    /// The object moved into the folder `dest` by the Workplace Shell
    /// process (`wpMoveObject`), started when none runs. Its handle
    /// afterwards, which changes for a file (its path's handle); NULLHANDLE
    /// when it cannot move, `dest` is no folder, or no shell serves — and
    /// in the shell itself, whose program calls `wpMoveObject` directly.
    pub fn move_object(&self, h: u32, dest: u32) -> u32 {
        if h == 0 || dest == 0 { return 0; }
        self.shell_needed(SHELL_MOVE, h, dest)
    }

    /// A copy of the object made in the folder `dest` by the Workplace
    /// Shell process (`wpCopyObject`); as [`Self::move_object`].
    pub fn copy_object(&self, h: u32, dest: u32) -> u32 {
        if h == 0 || dest == 0 { return 0; }
        self.shell_needed(SHELL_COPY, h, dest)
    }

    /// A shadow of the object made in the folder `dest` by the Workplace
    /// Shell process (`wpCreateShadowObject`); as [`Self::move_object`].
    pub fn create_shadow(&self, h: u32, dest: u32) -> u32 {
        if h == 0 || dest == 0 { return 0; }
        self.shell_needed(SHELL_SHADOW, h, dest)
    }

    /// A request only the Workplace Shell process can carry out: sent to
    /// it, started first when none runs ([`Self::with_started_shell`]); 0
    /// when none serves, and in the shell's own process.
    fn shell_needed(&self, op: u32, a: u32, b: u32) -> u32 {
        if self.is_shell() { return 0; }
        let call = || self.shell_call(op, a, b, [b"", b"", b"", b""]);
        call().or_else(|| self.with_started_shell(call)).unwrap_or(0)
    }

    /// Make `call` to a Workplace Shell process started for it (ADR-0162
    /// addendum): one start at a time in a process, so a thread that waited
    /// first tries `call` again (another thread's shell may serve now);
    /// then [`SHELL_PROGRAM`] starts — unless the one this process started
    /// before still runs: then no other starts, and the call waits for that
    /// one until its deadline, so a shell that never serves is not started
    /// again and again — and `call` is tried until it serves its pipe (at a
    /// socket a shell that ended left behind, nobody answers: ADR-0223, it
    /// was told apart by its inode, which the new one may get again). `None`
    /// when the shell
    /// is not installed, does not start, or does not serve within
    /// [`SHELL_START_TIMEOUT`] of its start.
    fn with_started_shell(&self, call: impl Fn() -> Option<u32>) -> Option<u32> {
        let mut started = SHELL_STARTED.lock_or_recover();
        if let Some(r) = call() { return Some(r); }
        let alive = |s: &Option<StartedShell>| s.as_ref().map(|s| s.alive.load(std::sync::atomic::Ordering::SeqCst));
        // One that served its pipe and no longer does is ending, though its
        // reaper may not have said so yet (ADR-0223): not to be waited for.
        let reaped = std::time::Instant::now() + SHELL_REAP_TIMEOUT;
        while started.as_ref().is_some_and(|s| s.served) && alive(&started) == Some(true)
            && std::time::Instant::now() < reaped && !self.stopping() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        if shell_start(alive(&started)) == ShellStart::Start {
            let alive = (self.start)(SHELL_PROGRAM)?;
            *started = Some(StartedShell { alive, deadline: std::time::Instant::now() + SHELL_START_TIMEOUT, served: false });
        }
        let started = started.as_mut()?;
        loop {
            if let Some(r) = call() {
                started.served = true;
                return Some(r);
            }
            if std::time::Instant::now() >= started.deadline || self.stopping() {
                log::warn!("the Workplace Shell did not serve {WPS_PIPE} in time");
                return None;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// A new object of the class, made when a process first asks for it
    /// (ADR-0130). An object ID in the setup string that a stored object
    /// has already: `CO_FAILIFEXISTS` (and an unknown flag) gives
    /// NULLHANDLE, `CO_UPDATEIFEXISTS` queues the title and setup for that
    /// object and gives its handle, `CO_REPLACEIFEXISTS` destroys it
    /// first. The location, when it names a folder, is recorded as the
    /// object's (ADR-0130 addendum). Carets at the end of the title are
    /// dropped (the setup-string format cannot follow them with another
    /// item).
    pub fn create_object(&self, class: &[u8], title: &[u8], setup_string: &[u8], location: &[u8], flags: u32) -> u32 {
        if let Some(h) = self.shell_call(SHELL_CREATE, flags, 0, [class, title, setup_string, location]) { return h; }
        if self.package().is_some() {
            let args = shell_args("CreateObject", &[("className", class), ("title", title), ("setup", setup_string), ("location", location)],
                                  Some(flags), self.cp);
            match self.shell_bus("CreateObject", args) {
                BusAnswer::Value(v) => {
                    let id = shell_string(&v, self.cp).unwrap_or_default();
                    if id.is_empty() { return 0; }
                    return self.with_store(|s| s.map_shell(&id)).unwrap_or(0);
                }
                BusAnswer::Refused => return 0,
                BusAnswer::Unreachable => {}
            }
        }
        let Some(record) = setup::new_record(class) else { return 0 };
        let is_lead = |b: u8| is_dbcs_lead_byte(b, self.cp);
        // The title first, so the setup string's own TITLE (later) wins.
        let mut queued = Vec::new();
        if !title.is_empty() {
            queued.extend_from_slice(b"TITLE=");
            queued.extend(setup::title_value(title, &is_lead));
        }
        let queued = setup::append(&queued, setup_string, &is_lead);
        let id = setup::scan(setup_string, b"OBJECTID", &is_lead).filter(|i| !i.is_empty());
        let folder = self.folder_handle(location);
        self.with_store(|s| {
            if let Some(old) = id.as_deref().and_then(|i| s.by_id(i)) {
                match flags {
                    CO_UPDATEIFEXISTS => return if s.queue(old, &queued) { old } else { 0 },
                    CO_REPLACEIFEXISTS => { s.destroy(old); }
                    _ => return 0,
                }
            }
            let Some(h) = s.new_handle() else { return 0 };
            let key = setup::handle_key(h);
            if !s.put(APP_OBJECTS, key.as_bytes(), Some(&record)) { return 0; }
            let mapped = id.as_deref().is_none_or(|i| s.put(APP_OBJECT_IDS, i, Some(&h.to_le_bytes())));
            // The folder it is in (ADR-0130 addendum), when the location
            // names one; another location leaves it in none.
            let placed = folder.is_none_or(|f| s.put(APP_LOCATIONS, key.as_bytes(), Some(&f.to_le_bytes())));
            if !mapped || !placed || !s.queue(h, &queued) {
                s.destroy(h);
                return 0;
            }
            h
        })
    }

    /// The handle of the folder `location` names (ADR-0130 addendum): a
    /// system folder's ID (its directory need not exist yet: the handle is
    /// its path's), an object ID mapped to a folder's file handle, or the
    /// fully qualified name of a directory; `None` for anything else.
    pub(crate) fn folder_handle(&self, location: &[u8]) -> Option<u32> {
        if location.first() == Some(&b'<') {
            if let Some(h) = self.with_store(|s| s.by_id(location)) {
                return (h >> 16 == setup::FILE_HANDLE_CLASS).then_some(h);
            }
            let &(_, path) = SYSTEM_FOLDER_IDS.iter().find(|(name, _)| name.as_bytes() == location)?;
            return self.with_store(|s| s.file_handle(path.as_bytes()));
        }
        if !is_fully_qualified(location) || !self.exists(location, true) { return None; }
        self.with_store(|s| s.file_handle(location))
    }

    /// The stored object removed, with what was queued for it and its IDs;
    /// false when there is none. A process that has it awake keeps its copy
    /// until it frees it.
    pub fn destroy_object(&self, h: u32) -> bool {
        if let Some(ok) = self.shell_call(SHELL_DESTROY, h, 0, [b"", b"", b"", b""]) { return ok != 0; }
        if let Some(id) = self.with_store(|s| s.shell_id(h)) {
            let args = shell_args("DestroyObject", &[("id", &id)], None, self.cp);
            let BusAnswer::Value(v) = self.shell_bus("DestroyObject", args) else { return false };
            // Destroyed, or gone already: the handle names nothing now.
            let done = shell_bool(&v);
            if done.is_some() { self.with_store(|s| s.unmap_shell(h)); }
            return done == Some(true);
        }
        self.with_store(|s| s.destroy(h))
    }

    /// `WinSaveObject` (round seven K7): the object's state saved, at once
    /// or (`asynchronous`) soon after. The Workplace Shell process, which
    /// holds objects awake, saves it (`wpSaveImmediate` /
    /// `wpSaveDeferred`); when none runs, no object is awake outside its
    /// own programs, and what Warpine's `Win*Object` calls change is in
    /// the profile already, so the answer is whether the profile records
    /// the object or the handle names a file (a package's mapped object,
    /// which its Shell keeps saved, too). TODO(unverified): an object
    /// awake in the calling program's own libwps is not reached; no shell
    /// is started for it.
    pub fn save_object(&self, h: u32, asynchronous: bool) -> bool {
        if h == 0 { return false; }
        if let Some(ok) = self.shell_call(SHELL_SAVE, h, asynchronous as u32, [b"", b"", b"", b""]) { return ok != 0; }
        self.with_store(|s| s.shell_id(h).is_some() || s.stored(h) || s.file_path(h).is_some())
    }

    /// The setup string queued for the stored object; `libwps` applies it
    /// (`wpSetup`) when a process next asks for the object. False when
    /// there is no object.
    pub fn set_object_data(&self, h: u32, setup_string: &[u8]) -> bool {
        if let Some(ok) = self.shell_call(SHELL_SET_DATA, h, 0, [setup_string, b"", b"", b""]) { return ok != 0; }
        if let Some(id) = self.with_store(|s| s.shell_id(h)) {
            let args = shell_args("SetObjectData", &[("id", &id), ("setup", setup_string)], None, self.cp);
            return matches!(self.shell_bus("SetObjectData", args), BusAnswer::Value(v) if shell_bool(&v) == Some(true));
        }
        self.with_store(|s| s.stored(h) && s.queue(h, setup_string))
    }

    /// A `WPProgram`'s fields as the user profile holds them (round nine
    /// K5): its record's saved values with the setup strings still queued
    /// for it applied. `None` for no program object, and for a package's
    /// process, whose objects are the Shell's (TODO(unverified): the
    /// Shell's bus service has no query for them). An object the Shell
    /// holds awake gives what it last saved.
    pub fn program_fields(&self, h: u32) -> Option<setup::ProgramFields> {
        if self.package().is_some() {
            // One of the package's own objects, which the Shell holds
            // (ADR-0170 addendum 2026-12-18).
            let id = self.with_store(|s| s.shell_id(h))?;
            return self.shell_program(&id).map(|(f, _)| f);
        }
        self.with_store(|s| s.program_fields(h))
    }

    /// A package's program object of the Shell's ID `id`, from the Shell
    /// (`QueryProgram`, ADR-0170 addendum 2026-12-18): its fields and its
    /// folder's ID (`<WP_DESKTOP>`, `<WP_TOOLS>` or empty). None when no
    /// Shell answers, it refuses, or the object is no program object.
    fn shell_program(&self, id: &[u8]) -> Option<(setup::ProgramFields, Vec<u8>)> {
        let args = shell_args("QueryProgram", &[("id", id)], None, self.cp);
        let BusAnswer::Value(v) = self.shell_bus("QueryProgram", args) else { return None };
        let f = shell_strings(&v, self.cp)?;
        let Ok([title, exe, params, dir, progc, folder]) = <[Vec<u8>; QUERY_PROGRAM_FIELDS]>::try_from(f) else { return None };
        let progc = std::str::from_utf8(&progc).ok()?.parse::<u32>().ok()?;
        Some((setup::ProgramFields { title, exe, params, dir, progc: Some(progc), progtype: None }, folder))
    }

    /// For a package's process (ADR-0170 addendum 2026-12-18): its own
    /// program objects on the desktop, which the Shell holds, by handle,
    /// with their fields, at most [`MAX_LISTED_PROGRAMS`]; None for any
    /// other process. The handles are read under the profile's lock, the
    /// Shell asked after it is let go.
    pub fn package_desktop_programs(&self) -> Option<Vec<(u32, setup::ProgramFields)>> {
        self.package()?;
        let own: Vec<(u32, Vec<u8>)> = self.with_store(|s| {
            let names = s.profiles.query_names(s.dm, HINI_USERPROFILE, Some(APP_SHELL_OBJECTS)).unwrap_or_default();
            names.split(|&b| b == 0).filter(|k| !k.is_empty()).filter_map(|k| {
                let h = u32::from_str_radix(std::str::from_utf8(k).ok()?, 16).ok()?;
                Some((h, s.shell_id(h)?))
            }).take(MAX_LISTED_PROGRAMS).collect()
        });
        let mut out: Vec<(u32, setup::ProgramFields)> = own.into_iter().filter_map(|(h, id)| {
            let (f, folder) = self.shell_program(&id)?;
            (folder == b"<WP_DESKTOP>").then_some((h, f))
        }).collect();
        out.sort_by_key(|(h, _)| *h);
        Some(out)
    }

    /// The `WPProgram` objects in the folder whose handle is `folder`, by
    /// handle, with their fields (as [`Self::program_fields`]); at most
    /// [`MAX_LISTED_PROGRAMS`].
    pub fn programs_in(&self, folder: u32) -> Vec<(u32, setup::ProgramFields)> {
        if self.package().is_some() || folder == 0 { return Vec::new(); }
        self.with_store(|s| {
            let names = s.profiles.query_names(s.dm, HINI_USERPROFILE, Some(APP_LOCATIONS)).unwrap_or_default();
            let mut out: Vec<(u32, setup::ProgramFields)> = names.split(|&b| b == 0).filter(|k| !k.is_empty()).filter_map(|k| {
                let h = u32::from_str_radix(std::str::from_utf8(k).ok()?, 16).ok()?;
                let at = s.get(APP_LOCATIONS, k)?;
                (<[u8; 4]>::try_from(at.as_slice()).ok().map(u32::from_le_bytes) == Some(folder)).then_some(())?;
                Some((h, s.program_fields(h)?))
            }).take(MAX_LISTED_PROGRAMS).collect();
            out.sort_by_key(|(h, _)| *h);
            out
        })
    }

    /// The class recorded as held by the module (the DLL), for `libwps` to
    /// load (`somFindClsInFile`) when a process needs it and has not got
    /// it. The Reference: the DLL need not be present yet. A class
    /// registered again takes the new module. False for an empty or
    /// overlong name, a control character, one of the SDK's own classes,
    /// or more than [`MAX_CLASSES`] (TODO(unverified): Warpine's choices).
    pub fn register_class(&self, class: &[u8], module: &[u8]) -> bool {
        let valid = |n: &[u8]| !n.is_empty() && n.len() <= MAX_CLASS_NAME && !n.iter().any(|b| b.is_ascii_control());
        if !valid(class) || !valid(module) || BUILTIN_CLASSES.iter().any(|b| b.as_bytes() == class) {
            return false;
        }
        self.with_store(|s| {
            let known = s.registered_classes();
            if known.len() >= MAX_CLASSES && !known.iter().any(|(c, _)| c == class) { return false; }
            let mut value = module.to_vec();
            value.push(0);
            s.put(APP_CLASSES, class, Some(&value))
        })
    }

    /// The class no longer registered. Objects of it stay recorded (a
    /// process that has the class still makes them). False when it is not
    /// registered (the SDK's own classes never are: they cannot be
    /// removed).
    pub fn deregister_class(&self, class: &[u8]) -> bool {
        if class.is_empty() { return false; }
        self.with_store(|s| s.get(APP_CLASSES, class).is_some() && s.put(APP_CLASSES, class, None))
    }

    /// `WinReplaceObjectClass`: with `replace`, class `new` is made in
    /// place of `old` from now on (libwps looks the replacement up wherever
    /// a class is found by name; the classes it makes objects of must
    /// still descend from what the caller needs, as for any stored class
    /// name); without, a replacement of `old` by `new` is undone. False for a name that is not a class (the SDK's
    /// or registered), a class replaced by itself, or nothing to undo.
    pub fn replace_class(&self, old: &[u8], new: &[u8], replace: bool) -> bool {
        let known = |s: &Store, n: &[u8]| BUILTIN_CLASSES.iter().any(|b| b.as_bytes() == n) || s.get(APP_CLASSES, n).is_some();
        let valid = |n: &[u8]| !n.is_empty() && n.len() <= MAX_CLASS_NAME && !n.iter().any(|b| b.is_ascii_control());
        if !valid(old) || !valid(new) || old == new { return false; }
        let mut value = new.to_vec();
        value.push(0);
        self.with_store(|s| {
            if replace {
                known(s, old) && known(s, new) && s.put(APP_REPLACEMENTS, old, Some(&value))
            } else {
                s.get(APP_REPLACEMENTS, old).as_deref() == Some(&value[..]) && s.put(APP_REPLACEMENTS, old, None)
            }
        })
    }

    /// The classes there are, with their modules: the SDK's first, then
    /// those registered, in the profile's order.
    pub fn classes(&self) -> Vec<(Vec<u8>, Vec<u8>)> {
        let mut list: Vec<(Vec<u8>, Vec<u8>)> = BUILTIN_CLASSES.iter()
            .map(|c| (c.as_bytes().to_vec(), BUILTIN_MODULE.as_bytes().to_vec())).collect();
        list.extend(self.with_store(|s| s.registered_classes()));
        list
    }
}

impl<S: ShellStarter> Workplace<'_, S> {
    /// A request of REXXUTIL's Workplace Shell functions (ADR-0084
    /// addendum), carried out as the PMWP call of the same purpose; objects
    /// and destination folders are named as `WinQueryObject` takes them.
    pub fn rexx(&self, req: WpsRequest) -> WpsAnswer {
        let done = WpsAnswer::Done;
        let named = |name: &[u8]| Some(self.query_object(name)).filter(|&h| h != 0);
        let two = |name: &[u8], dest: &[u8]| named(name).zip(named(dest));
        match req {
            WpsRequest::Create { class, title, location, setup, if_exists } => {
                let flags = match if_exists {
                    IfExists::Fail => CO_FAILIFEXISTS,
                    IfExists::Replace => CO_REPLACEIFEXISTS,
                    IfExists::Update => CO_UPDATEIFEXISTS,
                };
                done(self.create_object(&class, &title, &setup, &location, flags) != 0)
            }
            WpsRequest::SetData { name, setup } => done(named(&name).is_some_and(|h| self.set_object_data(h, &setup))),
            WpsRequest::Destroy { name } => done(named(&name).is_some_and(|h| self.destroy_object(h))),
            WpsRequest::Open { name, view, resurface } => done(named(&name).is_some_and(|h| self.open_object(h, view, resurface))),
            WpsRequest::Move { name, dest } => done(two(&name, &dest).is_some_and(|(h, d)| self.move_object(h, d) != 0)),
            WpsRequest::Copy { name, dest } => done(two(&name, &dest).is_some_and(|(h, d)| self.copy_object(h, d) != 0)),
            WpsRequest::Shadow { name, dest } => done(two(&name, &dest).is_some_and(|(h, d)| self.create_shadow(h, d) != 0)),
            WpsRequest::Register { class, module } => done(self.register_class(&class, &module)),
            WpsRequest::Deregister { class } => done(self.deregister_class(&class)),
            WpsRequest::Classes => WpsAnswer::Classes(self.classes()),
            WpsRequest::Save { name, asynchronous } => done(named(&name).is_some_and(|h| self.save_object(h, asynchronous))),
        }
    }
}

/// Whether `name` is a fully qualified OS/2 name (`X:\...`).
fn is_fully_qualified(name: &[u8]) -> bool {
    name.len() >= 3 && name[0].is_ascii_alphabetic() && name[1] == b':' && name[2] == b'\\'
}

#[cfg(test)]
mod tests {
    /// Code review of round 64: only where there is no Shell does a package
    /// run without the question's answer.
    #[test]
    fn a_question_that_went_wrong_is_no_leave_to_run() {
        use super::{question_answer, ShellAnswer, SHELL_DENIED};
        use crate::bus::client::Outcome;
        use crate::bus::proto::{Kind, *};
        let says = |kind, error: &str| {
            let none = String::new;
            question_answer(&Outcome::Answer(Delivery { kind, serial: 1, sender: none(), path: none(), interface: none(), member: none(),
                                                      error: error.to_string(), package: none(), args: Args::default() }))
        };
        assert_eq!(says(Kind::Error, SHELL_DENIED), ShellAnswer::Refused);
        assert_eq!(says(Kind::Error, "org.warpine.Error.NoReply"), ShellAnswer::Unanswered, "the Shell ended with its box open");
        assert_eq!(says(Kind::Reply, ""), ShellAnswer::Unanswered, "a reply that is no answer");
        assert_eq!(question_answer(&Outcome::Done(DONE_NO_SUCH_NAME)), ShellAnswer::NoShell);
        for code in [DONE_NO_LAUNCHER, DONE_NOT_STARTED] { assert_eq!(question_answer(&Outcome::Done(code)), ShellAnswer::Unanswered); }
        for code in [DONE_DENIED, DONE_FULL, DONE_INVALID, DONE_STARTING] { assert_eq!(question_answer(&Outcome::Done(code)), ShellAnswer::Unanswered); }
        for o in [Outcome::TimedOut, Outcome::Lost, Outcome::Stopped] { assert_eq!(question_answer(&o), ShellAnswer::Unanswered); }
    }

    use super::*;
    use crate::loader::vfs::DriveConfig;
    use crate::loader::vfs_hostdir::HostDirBackend;

    /// A mock loader whose C: (where the user profile lives) is a
    /// temporary directory.
    fn loader() -> (Loader, tempfile::TempDir) {
        let tmp = tempfile::TempDir::new().unwrap();
        let l = Loader::new_mock();
        {
            let mut dm = l.shared.drive_mgr.lock_or_recover();
            dm.set_drive_config(2, DriveConfig { host_path: tmp.path().to_path_buf(), label: "T".into(), read_only: false });
            dm.mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        }
        (l, tmp)
    }

    fn put(l: &Loader, at: u32, s: &str) -> u32 {
        l.guest_write_bytes(at, format!("{s}\0").as_bytes()).unwrap();
        at
    }

    fn get(l: &Loader, app: &[u8], key: &[u8]) -> Option<Vec<u8>> {
        l.workplace().with_store(|s| s.get(app, key))
    }

    /// The `OBJCLASS` chain `WinEnumObjectClasses` wrote at `at`: each
    /// class with its module.
    /// WrpWpsReserveHandle (ADR-0130 addendum): a new handle each time,
    /// its class's record written with it under the profile's lock (so a
    /// probe sees it at once), the counter moved on; a bad class refused.
    #[test]
    fn a_reserved_handle_is_recorded_at_once() {
        let (l, _tmp) = loader();
        let class = put(&l, 0x3000, "WPNote");
        assert_eq!(l.wrp_wps_reserve_handle(class, 0x3100), super::super::constants::NO_ERROR);
        let a = l.guest_read::<u32>(0x3100).unwrap();
        assert_eq!(l.wrp_wps_reserve_handle(class, 0x3100), super::super::constants::NO_ERROR);
        let b = l.guest_read::<u32>(0x3100).unwrap();
        assert!(a >> 16 == FIRST_HANDLE >> 16 && b != a, "{a:#x} {b:#x}");
        assert_eq!(get(&l, APP_OBJECTS, setup::handle_key(a).as_bytes()), setup::new_record(b"WPNote"));
        assert_eq!(l.wrp_wps_reserve_handle(0, 0x3100), super::super::constants::ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_wps_reserve_handle(put(&l, 0x3200, ""), 0x3100), super::super::constants::ERROR_INVALID_PARAMETER);
    }

    /// WrpSetDesktopWindow (ADR-0190): only the installed shell sets its
    /// desktop frame, which goes to the bottom; a window that is no frame
    /// of the process is refused, and 0 gives the place up.
    /// WrpSetTaskbarWindow (ADR-0192): only the installed shell names its
    /// Task Bar frame, which stays on top whatever is raised; a bad edge
    /// or strip is refused; 0 gives the place up.
    #[test]
    fn only_the_shell_sets_the_taskbar_and_it_stays_on_top() {
        use super::super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER, NO_ERROR};
        let (l, tmp) = loader();
        let (bar, other) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let mut mk = || {
                let f = wm.create_window("Frame".to_string(), 0, 0);
                let c = wm.create_window("Client".to_string(), f, 0);
                wm.frame_to_client.insert(f, c);
                wm.z_push_top(f);
                f
            };
            let a = mk();
            let b = mk();
            (a, b)
        };
        let app = tmp.path().join("APP.EXE");
        std::fs::write(&app, b"x").unwrap();
        *l.shared.exe_name.lock_or_recover() = app.to_string_lossy().into_owned();
        assert_eq!(l.wrp_set_taskbar_window(bar, WRP_EDGE_TOP, 24), ERROR_ACCESS_DENIED, "not the shell");
        let shell = tmp.path().join("WARPINE/SHELL/WPSHELL.EXE");
        std::fs::create_dir_all(shell.parent().unwrap()).unwrap();
        std::fs::write(&shell, b"x").unwrap();
        *l.shared.exe_name.lock_or_recover() = shell.to_string_lossy().into_owned();
        assert_eq!(l.wrp_set_taskbar_window(bar, WRP_EDGE_LAST + 1, 24), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_set_taskbar_window(bar, WRP_EDGE_TOP, MAX_TASKBAR_THICKNESS + 1), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_set_taskbar_window(bar, WRP_EDGE_TOP, 24), NO_ERROR);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.z_order, vec![other, bar]);
        assert_eq!(wm.taskbar_strip, Some((WRP_EDGE_TOP, 24)));
        wm.z_push_top(other);
        assert_eq!(wm.z_order, vec![other, bar], "raised, another frame stays below the bar");
        wm.z_push_bottom(bar);
        assert_eq!(wm.z_order.last(), Some(&bar), "nor can the bar be lowered");
        assert!(wm.check_invariants().is_ok());
        drop(wm);
        assert_eq!(l.wrp_set_taskbar_window(0, 0, 0), NO_ERROR);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.z_push_top(other);
        assert_eq!(wm.z_order, vec![bar, other], "given up: an ordinary frame");
        assert_eq!(wm.taskbar_strip, None);
    }

    /// WrpSetTaskbarButtonRect (ADR-0216): only the shell with a Task Bar
    /// places buttons; each frame has one, NULL forgets it, their number is
    /// bounded, and they go with the bar.
    #[test]
    fn only_the_shell_places_task_bar_buttons() {
        use super::super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, ERROR_INVALID_PARAMETER, ERROR_NOT_ENOUGH_MEMORY, NO_ERROR};
        use crate::gui::damage::Rect;
        let (l, tmp) = loader();
        let bar = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let f = wm.create_window("Frame".to_string(), 0, 0);
            let c = wm.create_window("Client".to_string(), f, 0);
            wm.frame_to_client.insert(f, c);
            let w = wm.get_window_mut(f).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible) = (0, 740, 1024, 28, true);
            f
        };
        let rect = |r: [i32; 4]| {
            for (i, v) in r.iter().enumerate() { l.guest_write::<i32>(0x3000 + 4 * i as u32, *v).unwrap(); }
            0x3000
        };
        const OTHER: u32 = 0x0020_1000;
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, rect([200, 2, 380, 26])), ERROR_ACCESS_DENIED, "not the shell");
        let shell = tmp.path().join("WARPINE/SHELL/WPSHELL.EXE");
        std::fs::create_dir_all(shell.parent().unwrap()).unwrap();
        std::fs::write(&shell, b"x").unwrap();
        *l.shared.exe_name.lock_or_recover() = shell.to_string_lossy().into_owned();
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, 0x3000), ERROR_ACCESS_DENIED, "no Task Bar");
        assert_eq!(l.wrp_set_taskbar_window(bar, WRP_EDGE_TOP, 28), NO_ERROR);
        assert_eq!(l.wrp_set_taskbar_button_rect(0, 0x3000), ERROR_INVALID_HANDLE);
        for bad in [[380, 2, 200, 26], [200, 26, 380, 2], [-1, 2, 380, 26], [200, 2, 200, 26], [0, 0, i32::MAX, 26]] {
            assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, rect(bad)), ERROR_INVALID_PARAMETER, "{bad:?}");
        }
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, 0xFFFF_FFF0), ERROR_INVALID_PARAMETER, "no memory");
        let homes = || l.shared.window_mgr.lock_or_recover().minimized_homes(768);
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, rect([200, 2, 380, 26])), NO_ERROR);
        // From the top left: the bar's top edge is the screen's.
        assert_eq!(homes().buttons, [(OTHER, Rect::at(200, 2, 180, 24))]);
        assert_eq!(homes().of(OTHER, (1024, 768)), Some(Rect::at(200, 2, 180, 24)));
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, rect([100, 2, 280, 26])), NO_ERROR);
        assert_eq!(homes().buttons, [(OTHER, Rect::at(100, 2, 180, 24))], "moved, not added");
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, 0), NO_ERROR);
        assert_eq!(l.wrp_set_taskbar_button_rect(OTHER, 0), NO_ERROR, "forgotten already");
        assert!(homes().buttons.is_empty());
        for i in 0..MAX_TASKBAR_BUTTONS as u32 { assert_eq!(l.wrp_set_taskbar_button_rect(OTHER + i, 0x3000), NO_ERROR); }
        assert_eq!(l.wrp_set_taskbar_button_rect(1, 0x3000), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(l.wrp_set_taskbar_window(0, 0, 0), NO_ERROR);
        assert!(l.shared.window_mgr.lock_or_recover().taskbar_buttons.is_empty(), "gone with the bar");
    }

    #[test]
    fn only_the_shell_sets_the_desktop_window() {
        use super::super::constants::{ERROR_ACCESS_DENIED, ERROR_INVALID_HANDLE, NO_ERROR};
        let (l, tmp) = loader();
        let (frame, other) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let mk = |wm: &mut super::super::pm_types::WindowManager| {
                let f = wm.create_window("Frame".to_string(), 0, 0);
                let c = wm.create_window("Client".to_string(), f, 0);
                wm.frame_to_client.insert(f, c);
                wm.z_push_top(f);
                (f, c)
            };
            let (f, _) = mk(&mut wm);
            let (g, _) = mk(&mut wm);
            (f, g)
        };
        let app = tmp.path().join("APP.EXE");
        std::fs::write(&app, b"x").unwrap();
        *l.shared.exe_name.lock_or_recover() = app.to_string_lossy().into_owned();
        assert_eq!(l.wrp_set_desktop_window(frame), ERROR_ACCESS_DENIED, "not the shell");
        let shell = tmp.path().join("WARPINE/SHELL/WPSHELL.EXE");
        std::fs::create_dir_all(shell.parent().unwrap()).unwrap();
        std::fs::write(&shell, b"x").unwrap();
        *l.shared.exe_name.lock_or_recover() = shell.to_string_lossy().into_owned();
        assert_eq!(l.os2_exe_path(), SHELL_PROGRAM);
        let client = l.shared.window_mgr.lock_or_recover().frame_to_client[&frame];
        assert_eq!(l.wrp_set_desktop_window(client), ERROR_INVALID_HANDLE, "a client is no frame");
        assert_eq!(l.wrp_set_desktop_window(frame), NO_ERROR);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.z_order, vec![frame, other]);
        // Raised or activated, it stays at the bottom; others go above it.
        wm.z_push_top(frame);
        wm.z_push_bottom(other);
        assert_eq!(wm.z_order, vec![frame, other]);
        wm.z_insert_behind(other, frame);
        assert_eq!(wm.z_order, vec![frame, other]);
        drop(wm);
        assert_eq!(l.wrp_set_desktop_window(0), NO_ERROR);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.z_push_top(frame);
        assert_eq!(wm.z_order, vec![other, frame], "given up, it is a frame like any other");
    }

    fn read_chain(l: &Loader, at: u32) -> Vec<(String, String)> {
        let s = |p: u32| {
            let mut out = Vec::new();
            while let Some(b) = l.guest_read::<u8>(p + out.len() as u32).filter(|&b| b != 0) { out.push(b); }
            String::from_utf8(out).unwrap()
        };
        let mut list = Vec::new();
        let mut c = at;
        while c != 0 && list.len() < 64 {
            list.push((s(l.guest_read::<u32>(c.wrapping_add(4)).unwrap()), s(l.guest_read::<u32>(c.wrapping_add(8)).unwrap())));
            c = l.guest_read::<u32>(c).unwrap();
        }
        list
    }

    /// A request to the Workplace Shell: the operation, two numbers, then
    /// four strings with 16-bit lengths (apps/wpshell reads the same).
    #[test]
    fn shell_requests_have_their_format() {
        let msg = shell_request(SHELL_CREATE, 2, 0, [b"Memo", b"T", b"", b"<WP_DESKTOP>"]);
        let mut want = vec![1, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 4, 0];
        want.extend_from_slice(b"Memo");
        want.extend_from_slice(&[1, 0, b'T', 0, 0, 12, 0]);
        want.extend_from_slice(b"<WP_DESKTOP>");
        assert_eq!(msg, want);
    }

    /// Without a shell the calls are carried out here (ADR-0130), and
    /// WinOpenObject, which needs one, fails; the shell's own process never
    /// sends to itself.
    #[test]
    fn without_a_shell_the_calls_stay_here() {
        let (l, _tmp) = loader();
        assert_eq!(l.workplace().shell_call(SHELL_SET_DATA, 1, 0, [b"", b"", b"", b""]), None);
        let t = std::time::Instant::now();
        assert_eq!(l.win_open_object(0x0002_0001, 0, 0), 0, "no shell installed to start");
        for call in [Loader::win_move_object, Loader::win_copy_object, Loader::win_create_shadow] {
            assert_eq!(call(&l, 0x0002_0001, 0x0003_0001, 0), 0, "nor for the calls that place an object");
            assert_eq!(call(&l, 0, 0x0003_0001, 0), 0, "no object");
            assert_eq!(call(&l, 0x0002_0001, 0, 0), 0, "no folder");
        }
        assert!(t.elapsed() < SHELL_START_TIMEOUT, "they fail at once, without waiting");
        l.shared.wps_shell.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(l.workplace().shell_call(SHELL_SET_DATA, 1, 0, [b"", b"", b"", b""]), None, "the shell itself");
        let (class, id) = (put(&l, 0x0030_0000, "Card"), put(&l, 0x0030_0100, "OBJECTID=<WP_X>"));
        assert_ne!(l.win_create_object(class, 0, id, 0, CO_FAILIFEXISTS), 0, "recorded here");
    }

    /// ADR-0170 addendum 2026-12-18: `QueryProgram`'s answer, a sequence
    /// of strings, is read back in the process codepage; another type, or
    /// more strings than a Shell answer holds, is none.
    #[test]
    fn a_shell_string_sequence_is_read_back() {
        use crate::bus::types::{encode_type, CdrWriter, Type};
        let reply = |element: Type, items: &[&str], count: u32| {
            let mut w = CdrWriter { bytes: Vec::new() };
            w.u32(count);
            for i in items { w.string(i.as_bytes()); }
            let mut signature = Vec::new();
            encode_type(&Type::Sequence(Box::new(element), 0), &mut signature);
            crate::bus::proto::Args { signature, body: w.bytes }
        };
        let fields = ["Größe", "C:\\WARPINE\\APPS\\X.WAP", "", "C:\\", "3", "<WP_DESKTOP>"];
        let got = shell_strings(&reply(Type::String(0), &fields, 6), 437).expect("six strings");
        assert_eq!(got.len(), QUERY_PROGRAM_FIELDS);
        assert_eq!(got[0], b"Gr\x94\xe1e", "in the process codepage");
        assert_eq!(got[5], b"<WP_DESKTOP>");
        assert_eq!(shell_strings(&reply(Type::ULong, &[], 0), 437), None, "not strings");
        assert_eq!(shell_strings(&reply(Type::String(0), &[], MAX_SHELL_STRINGS as u32 + 1), 437), None, "too many");
        assert_eq!(shell_strings(&reply(Type::String(0), &["a"], 2), 437), None, "cut short");
    }

    /// ADR-0170 step 3: a package's calls to the Shell carry the struct
    /// its skeleton takes, and its answers are read back.
    #[test]
    fn shell_arguments_are_what_the_skeleton_takes() {
        use crate::bus::types::{decode_type, encode_type, CdrWriter, Type};
        let args = shell_args("CreateObject", &[("className", b"WPShadow"), ("title", b"Gr\x94\xe1e"), ("setup", b""), ("location", b"<WP_DESKTOP>")],
                              Some(CO_REPLACEIFEXISTS), 437);
        assert!(args.well_formed());
        let Some(Type::Struct(name, members)) = decode_type(&args.signature) else { panic!("a struct") };
        assert_eq!(name, "CreateObject");
        let names: Vec<&str> = members.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["className", "title", "setup", "location", "flags"]);
        assert_eq!(members[4].1, Type::ULong);
        assert!(args.body.windows("Größe".len()).any(|w| w == "Größe".as_bytes()), "text travels as UTF-8");
        let mut w = CdrWriter { bytes: Vec::new() };
        w.string("<PKG_a.b_X>".as_bytes());
        let mut signature = Vec::new();
        encode_type(&Type::String(0), &mut signature);
        let reply = crate::bus::proto::Args { signature, body: w.bytes };
        assert_eq!(shell_string(&reply, 437).as_deref(), Some(&b"<PKG_a.b_X>"[..]));
        assert_eq!(shell_bool(&reply), None, "not a boolean");
        let mut signature = Vec::new();
        encode_type(&Type::Boolean, &mut signature);
        assert_eq!(shell_bool(&crate::bus::proto::Args { signature, body: vec![1] }), Some(true));
    }

    /// A package's Shell objects get handles of their own, kept in its
    /// profile by their IDs; `WinQueryObject` finds them by the ID the
    /// package gave; without a link to the bus its calls stay here.
    #[test]
    fn a_packages_shell_objects_have_handles_of_their_own() {
        let (l, _tmp) = loader();
        l.shared.bus.lock_or_recover().policy = Some(crate::bus::proto::Policy { package: "a.b".into(), ..Default::default() });
        let w = l.workplace();
        let h = w.with_store(|s| s.map_shell(b"<PKG_a.b_MEMO>")).expect("a handle");
        assert_eq!(h >> 16, SHELL_HANDLE_CLASS);
        assert_eq!(w.with_store(|s| s.map_shell(b"<PKG_a.b_MEMO>")), Some(h), "the same object, the same handle");
        let other = w.with_store(|s| s.map_shell(b"<PKG_a.b_TWO>")).unwrap();
        assert_ne!(other, h);
        assert_eq!(w.query_object(b"<MEMO>"), h, "by the ID it gave");
        assert_eq!(w.query_object(b"<PKG_a.b_MEMO>"), h, "and by the Shell's");
        w.with_store(|s| s.unmap_shell(h));
        assert_eq!(w.query_object(b"<MEMO>"), 0);
        assert_eq!(w.with_store(|s| s.shell_id(other)).as_deref(), Some(&b"<PKG_a.b_TWO>"[..]));
        assert_eq!(w.with_store(|s| s.shell_id(0x0002_0001)), None, "not a Shell handle");
        // No bus: the call is carried out in the process, as before.
        let class = put(&l, 0x0030_0000, "Card");
        let made = l.win_create_object(class, 0, put(&l, 0x0030_0100, "OBJECTID=<HERE>"), 0, CO_FAILIFEXISTS);
        assert_eq!(made >> 16, 0x0002, "recorded here");
        assert!(l.win_set_object_data(other, put(&l, 0x0030_0200, "TITLE=x")) == 0 && l.win_destroy_object(other) == 0,
                "a Shell object without the Shell fails");
    }

    /// WinCreateObject records the folder its location names (ADR-0130
    /// addendum): a system folder's ID (its directory not made yet), a
    /// directory's name; not a file; WinDestroyObject removes the entry.
    #[test]
    fn create_records_the_folder_its_location_names() {
        let (l, tmp) = loader();
        std::fs::create_dir(tmp.path().join("Box")).unwrap();
        std::fs::write(tmp.path().join("note.txt"), b"x").unwrap();
        let class = put(&l, 0x0030_0000, "Card");
        let in_folder = |location: &str, at: u32| {
            let h = l.win_create_object(class, 0, 0, put(&l, at, location), CO_FAILIFEXISTS);
            assert_ne!(h, 0, "{location}: created");
            (h, get(&l, APP_LOCATIONS, setup::handle_key(h).as_bytes()))
        };
        let (on_desktop, f) = in_folder("<WP_DESKTOP>", 0x0030_0100);
        let desktop = l.workplace().with_store(|s| s.file_handle(b"C:\\Desktop"));
        assert_eq!(f, desktop.map(|d| d.to_le_bytes().to_vec()), "the desktop's handle, before it exists");
        let (_, f) = in_folder("C:\\Box", 0x0030_0200);
        assert_eq!(f, l.workplace().with_store(|s| s.file_handle(b"C:\\Box")).map(|d| d.to_le_bytes().to_vec()), "a directory");
        assert_eq!(in_folder("C:\\note.txt", 0x0030_0300).1, None, "a file is no folder");
        assert_eq!(in_folder("<WP_NONE>", 0x0030_0400).1, None, "an ID of nothing");
        assert_eq!(in_folder("", 0x0030_0500).1, None, "no location");
        assert_eq!(l.win_destroy_object(on_desktop), 1);
        assert_eq!(get(&l, APP_LOCATIONS, setup::handle_key(on_desktop).as_bytes()), None, "gone with the object");
    }

    /// A shell is started only when the one started before has ended (or
    /// none was): one that still runs without serving is waited for, never
    /// started again (code review 2026-12-05).
    #[test]
    fn a_shell_is_not_started_again_while_the_last_one_runs() {
        assert_eq!(shell_start(None), ShellStart::Start, "none started yet");
        assert_eq!(shell_start(Some(true)), ShellStart::Wait, "the last one still runs");
        assert_eq!(shell_start(Some(false)), ShellStart::Start, "the last one ended");
    }

    /// A shell that takes the request and never answers fails the call
    /// after SHELL_TIMEOUT (ADR-0162), without blocking the caller for
    /// ever and without starting a second shell.
    #[test]
    fn a_shell_that_does_not_answer_fails_the_call_in_time() {
        use super::super::npipe::{EndMode, NamedPipes, PipeDir, PipeSpec};
        use super::super::constants::{NP_ACCESS_DUPLEX, NP_READMODE_MESSAGE, NP_TYPE_MESSAGE};
        let (l, tmp) = loader();
        let pipes = tmp.path().join("pipes");
        *l.shared.npipes.lock_or_recover() = NamedPipes::new(PipeDir::at(pipes.clone()));
        // The silent shell: another process's pipe in the same session.
        let mut shell = NamedPipes::new(PipeDir::at(pipes));
        let spec = PipeSpec { name: WPS_PIPE.into(), open_mode: NP_ACCESS_DUPLEX,
                              pipe_mode: NP_TYPE_MESSAGE | NP_READMODE_MESSAGE | 1, cb_out: 4096, cb_in: 4096, timeout: 0 };
        let inst = shell.create(spec, EndMode::default()).expect("the silent shell's pipe");
        inst.listen();
        let t = std::time::Instant::now();
        assert_eq!(l.win_move_object(0x0002_0001, 0x0003_0001, 0), 0, "no answer: failure");
        let took = t.elapsed();
        assert!(took >= SHELL_TIMEOUT, "it waited for the answer ({took:?})");
        assert!(took < SHELL_TIMEOUT + std::time::Duration::from_secs(3), "then gave up ({took:?})");
        drop(inst);
    }

    /// WinRegisterObjectClass records a class and its DLL in the user
    /// profile; WinEnumObjectClasses lists the SDK's classes, then the
    /// registered ones, inside the caller's buffer; WinDeregisterObjectClass
    /// removes one.
    /// Round nine W4: a WE program's chain of OBJCLASS is of 24-byte
    /// records whose pointers are its own, raised with its buffer.
    #[test]
    fn a_we_programs_class_chain_is_at_its_width() {
        let list = vec![(b"WPObject".to_vec(), b"PMWP".to_vec()), (b"WPFolder".to_vec(), b"WPSCLS".to_vec())];
        let rd = |b: &[u8], at: usize, w: usize| { let mut v = [0u8; 8]; v[..w].copy_from_slice(&b[at..at + w]); u64::from_le_bytes(v) };
        let narrow = objclass_chain(&list, 0x1000, 4);
        assert_eq!((rd(&narrow, 0, 4), rd(&narrow, 4, 4), rd(&narrow, 8, 4)), (0x100C, 0x1018, 0x1021), "12-byte records");
        assert_eq!(rd(&narrow, 12, 4), 0, "the last pNext NULL");
        const HIGH: u64 = 0x1_0000_0000;
        let wide = objclass_chain(&list, HIGH + 0x1000, 8);
        assert_eq!(wide.len(), 2 * 24 + 9 + 5 + 9 + 7, "the records, then each name with its NUL");
        assert_eq!((rd(&wide, 0, 8), rd(&wide, 8, 8), rd(&wide, 16, 8)), (HIGH + 0x1018, HIGH + 0x1030, HIGH + 0x1039),
                   "24-byte records, the pointers raised");
        assert_eq!(rd(&wide, 24, 8), 0, "NULL stays NULL");
        assert_eq!(&wide[0x30..0x39], b"WPObject\0");
        assert_eq!(&wide[0x39..0x3E], b"PMWP\0");
    }

    #[test]
    fn classes_are_registered_listed_and_removed() {
        let (l, _tmp) = loader();
        let (class, module, size, buf) = (put(&l, 0x0030_0000, "Plain"), put(&l, 0x0030_0100, "WPSPLAIN"), 0x0030_0200, 0x0030_1000);
        let builtin = put(&l, 0x0030_0300, "WPFolder");
        let empty = put(&l, 0x0030_0400, "");
        assert_eq!(l.win_register_object_class(builtin, module), 0, "the SDK's own");
        assert_eq!(l.win_register_object_class(empty, module), 0);
        assert_eq!(l.win_register_object_class(class, empty), 0);
        assert_eq!(l.win_deregister_object_class(class), 0, "not registered");
        assert_eq!(l.win_register_object_class(class, module), 1);
        assert_eq!(get(&l, APP_CLASSES, b"Plain").as_deref(), Some(&b"WPSPLAIN\0"[..]));
        // The size first, then too small a buffer, then the list.
        assert_eq!(l.win_enum_object_classes(0, size), 1);
        let needed = l.guest_read::<u32>(size).unwrap();
        let names: u32 = BUILTIN_CLASSES.iter().map(|c| c.len() as u32 + 6).sum::<u32>() + 6 + 9;
        assert_eq!(needed, (BUILTIN_CLASSES.len() as u32 + 1) * OBJCLASS_SIZE + names);
        l.guest_write::<u32>(size, needed - 1).unwrap();
        assert_eq!(l.win_enum_object_classes(buf, size), 0, "too small");
        assert_eq!(l.guest_read::<u32>(size), Some(needed), "the size needed");
        assert_eq!(l.win_enum_object_classes(buf, size), 1);
        let list = read_chain(&l, buf);
        assert_eq!(list.len(), BUILTIN_CLASSES.len() + 1);
        assert_eq!(list[0], ("WPObject".into(), "PMWP".into()));
        assert_eq!(list[BUILTIN_CLASSES.len()], ("Plain".into(), "WPSPLAIN".into()));
        assert_eq!(l.win_enum_object_classes(buf, 0), 0, "no size");
        // Registered again: the new module.
        let other = put(&l, 0x0030_0500, "OTHER");
        assert_eq!(l.win_register_object_class(class, other), 1);
        assert_eq!(get(&l, APP_CLASSES, b"Plain").as_deref(), Some(&b"OTHER\0"[..]));
        // WinReplaceObjectClass: a class by a registered one, undone.
        let folder = put(&l, 0x0030_0600, "WPFolder");
        let nothing = put(&l, 0x0030_0700, "NoSuchClass");
        assert_eq!(l.win_replace_object_class(folder, nothing, 1), 0, "not a class");
        assert_eq!(l.win_replace_object_class(folder, folder, 1), 0, "by itself");
        assert_eq!(l.win_replace_object_class(folder, class, 0), 0, "nothing to undo");
        assert_eq!(l.win_replace_object_class(folder, class, 1), 1);
        assert_eq!(get(&l, APP_REPLACEMENTS, b"WPFolder").as_deref(), Some(&b"Plain\0"[..]));
        assert_eq!(l.win_replace_object_class(folder, builtin, 0), 0, "another replacement than this one");
        assert_eq!(l.win_replace_object_class(folder, class, 0), 1);
        assert_eq!(get(&l, APP_REPLACEMENTS, b"WPFolder"), None);
        assert_eq!(l.win_deregister_object_class(class), 1);
        assert_eq!(l.win_deregister_object_class(class), 0);
        assert_eq!(l.win_deregister_object_class(builtin), 0, "the SDK's own stay");
        assert_eq!(l.win_enum_object_classes(buf, size), 1);
        assert_eq!(read_chain(&l, buf).len(), BUILTIN_CLASSES.len());
    }

    /// WinQueryObject reads the object-ID map WPAbstract writes, and gives
    /// a handle only while its object is still stored.
    #[test]
    fn object_ids_name_stored_objects() {
        let (l, _tmp) = loader();
        let id = put(&l, 0x0030_0000, "<WP_CARD>");
        assert_eq!(l.win_query_object(id), 0, "nothing mapped");
        l.workplace().with_store(|s| s.put(APP_OBJECT_IDS, b"<WP_CARD>", Some(&0x0002_0005u32.to_le_bytes())));
        assert_eq!(l.win_query_object(id), 0, "mapped, but no record");
        l.workplace().with_store(|s| s.put(APP_OBJECTS, b"00020005", Some(b"record")));
        assert_eq!(l.win_query_object(id), 0x0002_0005);
        l.workplace().with_store(|s| s.put(APP_OBJECT_IDS, b"<WP_CARD>", Some(b"bad")));
        assert_eq!(l.win_query_object(id), 0, "a mapping of the wrong size");
        assert_eq!(l.win_query_object(0), 0, "no ID");
    }

    /// WinQueryObject of a fully qualified name gives the file's object a
    /// handle, kept; WinQueryObjectPath gives the name back.
    #[test]
    fn files_get_handles_and_their_paths_come_back() {
        let (l, tmp) = loader();
        std::fs::write(tmp.path().join("notes.txt"), b"x").unwrap();
        std::fs::create_dir(tmp.path().join("DIR")).unwrap();
        let file = put(&l, 0x0030_0000, "C:\\notes.txt");
        let same = put(&l, 0x0030_0100, "C:\\NOTES.TXT");
        let dir = put(&l, 0x0030_0200, "C:\\DIR");
        let h = l.win_query_object(file);
        assert_eq!(h, FIRST_FILE_HANDLE);
        assert_eq!(l.win_query_object(same), h, "the same file, whatever the case");
        assert_eq!(l.win_query_object(dir), FIRST_FILE_HANDLE + 1, "a directory too");
        for missing in ["C:\\gone.txt", "notes.txt", "C:"] {
            assert_eq!(l.win_query_object(put(&l, 0x0030_0300, missing)), 0, "{missing}");
        }
        let buf = 0x0030_0400;
        assert_eq!(l.win_query_object_path(h, buf, 64), 1);
        assert_eq!(l.guest_read_bytes(buf, 13).unwrap(), b"C:\\notes.txt\0");
        assert_eq!(l.win_query_object_path(h, buf, 12), 0, "no room for the NUL");
        assert_eq!(l.win_query_object_path(FIRST_HANDLE, buf, 64), 0, "an abstract object has no path");
        assert_eq!(l.win_query_object_path(FIRST_FILE_HANDLE + 7, buf, 64), 0, "never given");
    }

    /// <WP_DESKTOP> names the desktop's directory once it exists.
    #[test]
    fn the_desktop_id_names_its_directory() {
        let (l, tmp) = loader();
        let id = put(&l, 0x0030_0000, "<WP_DESKTOP>");
        assert_eq!(l.win_query_object(id), 0, "not made yet");
        std::fs::create_dir(tmp.path().join("Desktop")).unwrap();
        let h = l.win_query_object(id);
        assert_eq!(h >> 16, FILE_HANDLE_CLASS, "a file handle");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0100, "C:\\Desktop")), h, "the same as its path's");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0200, "<LOCATION_DESKTOP>")), h, "the active desktop");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0300, "<WP_NOWHERE>")), 0, "not made yet");
        assert_eq!(l.win_query_object(put(&l, 0x0030_0400, "<WP_UNKNOWN>")), 0);
    }

    /// The other system folder IDs name their directories once they exist.
    #[test]
    fn system_folder_ids_name_their_directories() {
        let (l, tmp) = loader();
        std::fs::create_dir_all(tmp.path().join("Desktop/System/Startup")).unwrap();
        let start = l.win_query_object(put(&l, 0x0030_0000, "<WP_START>"));
        assert_eq!(start, l.win_query_object(put(&l, 0x0030_0100, "C:\\Desktop\\System\\Startup")));
        assert_ne!(start, 0);
        let sys = l.win_query_object(put(&l, 0x0030_0200, "<WP_OS2SYS>"));
        assert!(sys != 0 && sys != start);
        assert_eq!(l.win_query_object(put(&l, 0x0030_0300, "<WP_CONFIG>")), 0, "not made yet");
    }

    /// The path file handle `h` names now (empty when none).
    fn path_of(l: &Loader, h: u32) -> String {
        let buf = 0x0031_0000;
        if l.win_query_object_path(h, buf, 260) == 0 { return String::new(); }
        let bytes = l.guest_read_bytes(buf, 260).unwrap();
        String::from_utf8_lossy(&bytes[..bytes.iter().position(|&b| b == 0).unwrap()]).into_owned()
    }

    fn query(l: &Loader, name: &str) -> u32 {
        l.win_query_object(put(l, 0x0030_0000, name))
    }

    fn dos_move(l: &Loader, old: &str, new: &str) -> u32 {
        l.dos_move(put(l, 0x0030_1000, old), put(l, 0x0030_1100, new))
    }

    /// A program's own DosMove takes the file handles along: a file's, and
    /// a directory's with every handle under it (not a sibling's whose
    /// name only starts the same); the name's case is the caller's.
    #[test]
    fn a_programs_move_takes_the_file_handles_along() {
        let (l, tmp) = loader();
        std::fs::create_dir_all(tmp.path().join("DIR/sub")).unwrap();
        std::fs::create_dir(tmp.path().join("DIRX")).unwrap();
        for f in ["notes.txt", "DIR/inner.txt", "DIR/sub/deep.txt", "DIRX/x.txt"] {
            std::fs::write(tmp.path().join(f), b"x").unwrap();
        }
        let notes = query(&l, "C:\\notes.txt");
        let dir = query(&l, "C:\\DIR");
        let inner = query(&l, "C:\\dir\\Inner.txt");
        let deep = query(&l, "C:\\DIR\\sub\\deep.txt");
        let sibling = query(&l, "C:\\DIRX\\x.txt");
        assert!([notes, dir, inner, deep, sibling].iter().all(|&h| h >> 16 == FILE_HANDLE_CLASS));
        // A file, into a directory with handles of its own.
        assert_eq!(dos_move(&l, "C:\\notes.txt", "C:\\DIR\\Moved.txt"), 0);
        assert_eq!(path_of(&l, notes), "C:\\DIR\\Moved.txt");
        assert_eq!(query(&l, "C:\\dir\\moved.TXT"), notes, "found by its new name");
        assert_eq!(query(&l, "C:\\notes.txt"), 0, "the old name is gone");
        // The directory, everything under it with it.
        assert_eq!(dos_move(&l, "C:\\DIR", "C:\\Renamed"), 0);
        assert_eq!(path_of(&l, dir), "C:\\Renamed");
        assert_eq!(path_of(&l, inner), "C:\\Renamed\\Inner.txt", "the rest in the case it was given");
        assert_eq!(path_of(&l, deep), "C:\\Renamed\\sub\\deep.txt");
        assert_eq!(path_of(&l, notes), "C:\\Renamed\\Moved.txt");
        assert_eq!(query(&l, "C:\\RENAMED\\SUB\\DEEP.TXT"), deep);
        assert_eq!(path_of(&l, sibling), "C:\\DIRX\\x.txt", "a name that only starts the same stays");
        // `.` and `..` resolve to the same names.
        assert_eq!(dos_move(&l, "C:\\Renamed\\sub\\..\\Inner.txt", "C:\\.\\Inner.txt"), 0);
        assert_eq!(path_of(&l, inner), "C:\\Inner.txt");
        // A move that fails changes nothing.
        assert_ne!(dos_move(&l, "C:\\Missing.txt", "C:\\Inner.txt"), 0);
        assert_ne!(dos_move(&l, "C:\\Inner.txt", "C:\\NoDir\\Inner.txt"), 0);
        assert_eq!(path_of(&l, inner), "C:\\Inner.txt");
        // A handle left for a deleted file names nothing once another file
        // moves to its name.
        std::fs::write(tmp.path().join("gone.txt"), b"x").unwrap();
        let gone = query(&l, "C:\\gone.txt");
        std::fs::remove_file(tmp.path().join("gone.txt")).unwrap();
        assert_eq!(dos_move(&l, "C:\\Inner.txt", "C:\\gone.txt"), 0);
        assert_eq!(path_of(&l, gone), "", "the stale handle");
        assert_eq!(query(&l, "C:\\gone.txt"), inner);
    }

    /// Without file handles a move writes nothing to the user profile.
    #[test]
    fn a_move_without_file_handles_writes_no_profile() {
        let (l, tmp) = loader();
        std::fs::write(tmp.path().join("a.txt"), b"x").unwrap();
        assert_eq!(dos_move(&l, "C:\\a.txt", "C:\\b.txt"), 0);
        let names: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, ["b.txt"]);
    }

    #[test]
    fn handle_counters_wrap_within_their_class() {
        // Code review 2026-12-04: the abstract counter ran on into
        // 0x0003xxxx, the file objects' class.
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, LAST_HANDLE, |_| false), Some((LAST_HANDLE, FIRST_HANDLE)));
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, LAST_HANDLE, |h| h == LAST_HANDLE),
                   Some((FIRST_HANDLE, FIRST_HANDLE + 1)), "wraps past the last to a free first");
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, 0x0003_0005, |_| false).map(|r| r.0), Some(FIRST_HANDLE),
                   "a counter outside the class starts again");
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, 0, |_| false).map(|r| r.0), Some(FIRST_HANDLE));
        assert_eq!(probe_handle(FIRST_HANDLE, LAST_HANDLE, FIRST_HANDLE, |_| true), None, "all probed handles taken");
        assert_eq!(probe_handle(FIRST_FILE_HANDLE, LAST_FILE_HANDLE, LAST_FILE_HANDLE, |_| false),
                   Some((LAST_FILE_HANDLE, FIRST_FILE_HANDLE)));
        // Through the API: a counter at the end of the class gives its
        // last handle, then the first again.
        let (l, _tmp) = loader();
        l.workplace().with_store(|s| s.put(APP_HANDLES, KEY_NEXT, Some(&LAST_HANDLE.to_le_bytes())));
        let class = put(&l, 0x0030_0000, "Card");
        assert_eq!(l.win_create_object(class, 0, 0, 0, 0), LAST_HANDLE);
        assert_eq!(l.win_create_object(class, 0, 0, 0, 0), FIRST_HANDLE);
    }

    /// WinCreateObject writes an empty record and queues the title and
    /// setup; its flags decide what an ID already taken does;
    /// WinSetObjectData queues more; WinDestroyObject removes everything.
    #[test]
    fn objects_are_created_queued_and_destroyed() {
        let (l, _tmp) = loader();
        let class = put(&l, 0x0030_0000, "Card");
        let title = put(&l, 0x0030_0100, "Lunch;today");
        let setup_string = put(&l, 0x0030_0200, "TEXT=soup;OBJECTID=<WP_C>");
        let id = put(&l, 0x0030_0300, "<WP_C>");
        let h = l.win_create_object(class, title, setup_string, 0, CO_FAILIFEXISTS);
        assert_eq!(h, FIRST_HANDLE);
        assert_eq!(l.win_query_object(id), h);
        let key = setup::handle_key(h);
        assert_eq!(get(&l, APP_OBJECTS, key.as_bytes()), setup::new_record(b"Card"));
        assert_eq!(get(&l, APP_PENDING, key.as_bytes()).as_deref(), Some(&b"TITLE=Lunch^;today;TEXT=soup;OBJECTID=<WP_C>"[..]));
        // The ID is taken: fail, update (queued for the same object),
        // replace (a new object, the old one gone).
        assert_eq!(l.win_create_object(class, 0, setup_string, 0, CO_FAILIFEXISTS), 0);
        assert_eq!(l.win_create_object(class, 0, setup_string, 0, 7), 0, "an unknown flag fails");
        let more = put(&l, 0x0030_0400, "TEXT=stew;OBJECTID=<WP_C>");
        assert_eq!(l.win_create_object(class, 0, more, 0, CO_UPDATEIFEXISTS), h);
        assert!(get(&l, APP_PENDING, key.as_bytes()).unwrap().ends_with(b";TEXT=stew;OBJECTID=<WP_C>"));
        assert_eq!(l.win_set_object_data(h, put(&l, 0x0030_0500, "TEXT=pie")), 1);
        assert!(get(&l, APP_PENDING, key.as_bytes()).unwrap().ends_with(b";TEXT=pie"));
        let h2 = l.win_create_object(class, 0, setup_string, 0, CO_REPLACEIFEXISTS);
        assert!(h2 != 0 && h2 != h);
        assert_eq!(l.win_query_object(id), h2);
        assert!(get(&l, APP_OBJECTS, key.as_bytes()).is_none() && get(&l, APP_PENDING, key.as_bytes()).is_none());
        assert_eq!(l.win_set_object_data(h, setup_string), 0, "no longer stored");
        // Destroy: the record, the queue, the ID.
        assert_eq!(l.win_destroy_object(h2), 1);
        assert_eq!(l.win_query_object(id), 0);
        assert_eq!(l.win_destroy_object(h2), 0, "already gone");
        // No class, a class name too long, an object without an ID.
        assert_eq!(l.win_create_object(0, 0, 0, 0, 0), 0);
        assert_eq!(l.win_create_object(put(&l, 0x0030_0600, &"x".repeat(256)), 0, 0, 0, 0), 0);
        let plain = l.win_create_object(class, 0, 0, 0, 0);
        assert!(plain > h2, "handles are not given twice");
        assert_eq!(get(&l, APP_PENDING, setup::handle_key(plain).as_bytes()), None, "nothing queued");
        // A string in Warpine's protected memory is not read.
        assert_eq!(l.win_create_object(super::super::constants::SYSTEM_AREA_BASE, 0, 0, 0, 0), 0);
    }

    /// REXXUTIL's requests (ADR-0084 addendum) name objects by ID or path
    /// and come to the same records as the PM calls; without a shell, the
    /// requests that need one fail.
    #[test]
    fn rexx_requests_work_on_the_records() {
        let (l, tmp) = loader();
        let w = Workplace { shared: &l.shared, cp: 437, start: |_: &str| None };
        let b = |s: &str| s.as_bytes().to_vec();
        let create = |id: &str, if_exists| WpsRequest::Create {
            class: b("Card"), title: b("Lunch"), location: b("<WP_DESKTOP>"), setup: b(&format!("OBJECTID={id}")), if_exists,
        };
        assert_eq!(w.rexx(create("<R>", IfExists::Fail)), WpsAnswer::Done(true));
        let h = w.query_object(b"<R>");
        assert_ne!(h, 0);
        assert_eq!(w.rexx(create("<R>", IfExists::Fail)), WpsAnswer::Done(false), "the ID is taken");
        assert_eq!(w.rexx(create("<R>", IfExists::Update)), WpsAnswer::Done(true));
        assert_eq!(w.query_object(b"<R>"), h, "updated, not replaced");
        assert_eq!(w.rexx(create("<R>", IfExists::Replace)), WpsAnswer::Done(true));
        let h2 = w.query_object(b"<R>");
        assert!(h2 != 0 && h2 != h, "replaced");
        assert_eq!(w.rexx(WpsRequest::SetData { name: b("<R>"), setup: b("TEXT=pie") }), WpsAnswer::Done(true));
        assert!(get(&l, APP_PENDING, setup::handle_key(h2).as_bytes()).unwrap().ends_with(b";TEXT=pie"));
        assert_eq!(w.rexx(WpsRequest::SetData { name: b("<NONE>"), setup: b("TEXT=pie") }), WpsAnswer::Done(false));
        // Moving needs a shell; none can start here.
        std::fs::create_dir(tmp.path().join("Box")).unwrap();
        assert_eq!(w.rexx(WpsRequest::Move { name: b("<R>"), dest: b("C:\\Box") }), WpsAnswer::Done(false));
        assert_eq!(w.rexx(WpsRequest::Open { name: b("<R>"), view: 0, resurface: false }), WpsAnswer::Done(false));
        // Saving (round seven K7): without a shell, a recorded object and a
        // file are saved already; no object, nothing.
        assert_eq!(w.rexx(WpsRequest::Save { name: b("<R>"), asynchronous: false }), WpsAnswer::Done(true));
        assert_eq!(w.rexx(WpsRequest::Save { name: b("C:\\Box"), asynchronous: true }), WpsAnswer::Done(true), "a file's handle");
        assert_eq!(w.rexx(WpsRequest::Save { name: b("<NONE>"), asynchronous: false }), WpsAnswer::Done(false));
        assert!(!w.save_object(0, false));
        assert_eq!(w.rexx(WpsRequest::Destroy { name: b("<R>") }), WpsAnswer::Done(true));
        assert_eq!(w.rexx(WpsRequest::Destroy { name: b("<R>") }), WpsAnswer::Done(false), "already gone");
        assert_eq!(w.rexx(WpsRequest::Save { name: b("<R>"), asynchronous: false }), WpsAnswer::Done(false), "destroyed");
        // Classes.
        assert_eq!(w.rexx(WpsRequest::Register { class: b("MyClass"), module: b("MYDLL") }), WpsAnswer::Done(true));
        let WpsAnswer::Classes(list) = w.rexx(WpsRequest::Classes) else { panic!("no class list") };
        assert_eq!(list.first(), Some(&(b("WPObject"), b("PMWP"))));
        assert_eq!(list.last(), Some(&(b("MyClass"), b("MYDLL"))));
        assert_eq!(w.rexx(WpsRequest::Deregister { class: b("MyClass") }), WpsAnswer::Done(true));
        assert_eq!(w.rexx(WpsRequest::Deregister { class: b("WPObject") }), WpsAnswer::Done(false));
    }
}
