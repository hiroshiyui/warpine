// SPDX-License-Identifier: GPL-3.0-or-later
//! The three-place test's list of calls (ADR-0213 addendum 2026-12-19,
//! round eighteen): `samples/we_places` makes each call a WE program can
//! make with its memory anywhere (`we_exec::reach`: `Whole`)
//! three times, its pointers below 4 GB, in the pool's window and in the
//! reservation area, and the answers must be the same. This module writes
//! that sample's table, `samples/we_places/calls.inc`, from `WE_CALLS`'
//! rows: an argument's kind and size from the row's marks, the values a
//! call needs to do something from [`HINTS`]. A test holds the file to the
//! rows, so a call that becomes native joins the list (or the test says
//! what its hint lacks); `WARPINE_UPDATE_PLACES=1 cargo test --bin warpine
//! we_places` rewrites it.
//!
//! Test code only: the sample and its integration test are what runs.

use std::fmt::Write;

use super::constants::{ENUMEA_REFTYPE_PATH, PAG_COMMIT, PAG_READ, PAG_WRITE};
use super::we_calls::WE_CALLS;
use super::we_exec::{reach, Reach, WeCall, WeResult};

/// The generated table, from the repository's root.
const CALLS_INC: &str = "samples/we_places/calls.inc";
/// The most a pointer argument's data takes: the sample gives each
/// argument a slot of twice that, the rest watched for a write past it.
const MAX_DATA: u16 = 4096;
/// A buffer's size when its row gives none and no hint does.
const DEFAULT_BUFFER: u16 = 256;
/// A string's text when no hint gives one: a file that is not there.
const DEFAULT_STRING: &str = "NOSUCH.TMP";
/// The arguments the sample's generic call passes.
const MAX_PLACE_ARGS: u8 = 10;
/// The words a call's data is given before it, at most.
const MAX_POKES: usize = 8;

/// A value the sample passes: a number, or one its set-up made (`S_<NAME>`
/// in `we_places.c`: a file's handle, a semaphore's, a window's).
#[derive(Clone, Copy)]
enum V {
    Lit(u64),
    Setup(&'static str),
    /// A pointer, 8 bytes, to where argument `.0`'s data has byte `.1`:
    /// in the place whose turn it is. For a word in data only.
    Place(u8, u16),
}

/// How a call's result is compared between the places.
#[derive(Clone, Copy)]
enum Res {
    /// The same value.
    Same,
    /// Not compared: a handle made anew each time.
    Volatile,
    /// A pointer into argument `.0`'s data: the same distance into it.
    Into(u8),
}

/// What a listed call is made with, beyond what its row says.
#[derive(Clone, Copy)]
struct Hint {
    name: &'static str,
    /// Not made, and why.
    skip: Option<&'static str>,
    /// Value arguments (the others are 0; a buffer's length argument is
    /// its buffer's size).
    values: &'static [(u8, V)],
    /// Strings' texts; `%c` becomes the place's digit, for a name that
    /// must be new each time.
    strings: &'static [(u8, &'static str)],
    /// Pointers into another argument's string: argument, the string's
    /// argument, the offset (`WinPrevChar`'s position in its string).
    inside: &'static [(u8, u8, u16)],
    /// Data sizes: of a buffer, or of a pointer its row does not mark (a
    /// native call's).
    sizes: &'static [(u8, u16)],
    /// 32-bit words put into an argument's data before the call:
    /// argument, offset, word.
    pokes: &'static [(u8, u16, V)],
    /// Arguments whose data is not compared: handles, times.
    volatile: &'static [u8],
    /// What the sample does before each of the three calls (`B_<NAME>`).
    before: &'static str,
    result: Res,
}

/// A committed block to read and write, and the same without the commit.
const COMMITTED: u64 = (PAG_COMMIT | PAG_READ | PAG_WRITE) as u64;
const READ_WRITE: u64 = (PAG_READ | PAG_WRITE) as u64;
/// The text `DosWrite` writes, "places..", as two words.
const TEXT_WORDS: [u64; 2] = [u32::from_le_bytes(*b"plac") as u64, u32::from_le_bytes(*b"es..") as u64];

/// DosOpen: an existing file, shared; the standard information level; an
/// attribute list by its path.
/// (`OPEN_ACTION_OPEN_IF_EXISTS`, `OPEN_SHARE_DENYNONE`, `bsedos.h`.)
const OPEN_EXISTING: u64 = 0x0001;
const SHARE_DENY_NONE: u64 = 0x0040;
const FIL_STANDARD: u64 = super::constants::FIL_STANDARD as u64;
const DOSSUB_INIT: u64 = super::constants::DOSSUB_INIT as u64;
const LISTIO_ORDERED: u64 = super::constants::LISTIO_ORDERED as u64;
/// `DPDM_QUERYJOBPROP`: the default job properties, without a dialog.
const DPDM_QUERYJOBPROP: u64 = 2;
/// `DCWW_NOWAIT`: a queue's read that does not wait.
const DCWW_NOWAIT: u64 = 1;
const FSCTL_MAX_EASIZE: u64 = super::constants::FSCTL_MAX_EASIZE as u64;
const FSCTL_PATHNAME: u64 = super::constants::FSCTL_PATHNAME as u64;
const ENUM_BY_PATH: u64 = ENUMEA_REFTYPE_PATH as u64;

const H: Hint = Hint { name: "", skip: None, values: &[], strings: &[], inside: &[], sizes: &[], pokes: &[], volatile: &[], before: "NONE", result: Res::Same };

use Res::{Into, Volatile};
use V::{Lit, Place, Setup};

/// The hints, by call. A call without one is made with zeros, default
/// strings and its row's sizes: it must still answer alike.
static HINTS: &[Hint] = &[
    // Files.
    Hint { name: "DosForceDelete", strings: &[(0, "FD%c.TMP")], ..H },
    Hint { name: "DosErrClass", values: &[(0, Lit(2))], ..H },
    Hint { name: "DosQueryHType", values: &[(0, Setup("FILE"))], ..H },
    Hint { name: "DosDeleteDir", strings: &[(0, "DD%c.TMP")], ..H },
    Hint { name: "DosSearchPath", strings: &[(1, "."), (2, "PLACES.DAT")], ..H },
    Hint { name: "DosGetDateTime", volatile: &[0], ..H },
    Hint { name: "DosCreatePipe", values: &[(2, Lit(256))], volatile: &[0, 1], ..H },
    Hint { name: "DosSetCurrentDir", strings: &[(0, ".")], ..H },
    Hint { name: "DosSetFilePtr", values: &[(0, Setup("FILE"))], ..H },
    Hint { name: "DosCopy", strings: &[(0, "PLACES.DAT"), (1, "CP%c.TMP")], ..H },
    Hint { name: "DosDelete", strings: &[(0, "DL%c.TMP")], ..H },
    Hint { name: "DosDupHandle", values: &[(0, Setup("FILE"))], pokes: &[(1, 0, Lit(0xFFFF_FFFF))], volatile: &[1], ..H },
    Hint { name: "DosFindFirst", strings: &[(0, "PLACES.DAT")], values: &[(4, Lit(512)), (6, Lit(1))], sizes: &[(3, 512)],
           pokes: &[(1, 0, Lit(0xFFFF_FFFF)), (5, 0, Lit(1))], volatile: &[1], ..H },
    Hint { name: "DosFindNext", values: &[(0, Setup("HDIR")), (2, Lit(512))], sizes: &[(1, 512)], pokes: &[(3, 0, Lit(1))], before: "FIND", ..H },
    Hint { name: "DosMove", strings: &[(0, "MV%c.TMP"), (1, "MW%c.TMP")], ..H },
    Hint { name: "DosQueryFHState", values: &[(0, Setup("FILE"))], ..H },
    Hint { name: "DosQueryFSAttach", strings: &[(0, "C:")], values: &[(2, Lit(1))], sizes: &[(3, 256)], pokes: &[(4, 0, Lit(256))], ..H },
    // The volume's serial number and label: free space would move.
    Hint { name: "DosQueryFSInfo", values: &[(1, Lit(2))], sizes: &[(2, 64)], ..H },
    Hint { name: "DosRead", values: &[(0, Setup("FILE")), (2, Lit(32))], sizes: &[(1, 32)], before: "REWIND", ..H },
    Hint { name: "DosWrite", values: &[(0, Setup("FILE")), (2, Lit(16))], sizes: &[(1, 16)],
           pokes: &[(1, 0, Lit(TEXT_WORDS[0])), (1, 4, Lit(TEXT_WORDS[1]))], before: "REWIND", ..H },
    Hint { name: "DosQueryAppType", strings: &[(0, "PLACES.DAT")], ..H },
    Hint { name: "DosCancelLockRequest", values: &[(0, Setup("FILE"))], ..H },
    // A byte past the file's end, shared, so that both handles may lock it.
    Hint { name: "DosSetFileLocks", values: &[(0, Setup("FILE")), (4, Lit(1))], pokes: &[(2, 0, Lit(1000)), (2, 4, Lit(1))], ..H },
    Hint { name: "DosSetExtLIBPATH", strings: &[(0, "C:\\PLACES")], values: &[(1, Lit(1))], ..H },
    Hint { name: "DosQueryExtLIBPATH", values: &[(1, Lit(1))], sizes: &[(0, 1024)], ..H },
    Hint { name: "DosSysCtl", values: &[(0, Lit(2))], sizes: &[(1, 4)], ..H },
    // Round nineteen's native calls. An `EAOP2` is NULL here: the sample
    // has no argument that points on (`we_native`'s unit test makes one).
    // The DosProtect calls get the set-up's protected handle and its lock.
    Hint { name: "DosOpen", strings: &[(0, "PLACES.DAT")], values: &[(5, Lit(OPEN_EXISTING)), (6, Lit(SHARE_DENY_NONE)), (7, Lit(0))], volatile: &[1], ..H },
    Hint { name: "DosProtectOpen", strings: &[(0, "PLACES.DAT")], values: &[(5, Lit(OPEN_EXISTING)), (6, Lit(SHARE_DENY_NONE)), (7, Lit(0))],
           volatile: &[1, 8], ..H },
    Hint { name: "DosCreateDir", strings: &[(0, "CD%c.TMP")], values: &[(1, Lit(0))], ..H },
    Hint { name: "DosQueryPathInfo", strings: &[(0, "PLACES.DAT")], values: &[(1, Lit(FIL_STANDARD))], sizes: &[(2, 24)], ..H },
    Hint { name: "DosQueryFileInfo", values: &[(0, Setup("FILE")), (1, Lit(FIL_STANDARD)), (3, Lit(24))], sizes: &[(2, 24)], ..H },
    Hint { name: "DosProtectQueryFileInfo", values: &[(0, Setup("PFILE")), (1, Lit(FIL_STANDARD)), (3, Lit(24)), (4, Setup("LOCK"))], sizes: &[(2, 24)], ..H },
    // A FILESTATUS3 of zeros leaves the times as they are.
    Hint { name: "DosSetPathInfo", strings: &[(0, "PLACES.DAT")], values: &[(1, Lit(FIL_STANDARD))], sizes: &[(2, 24)], ..H },
    Hint { name: "DosSetFileInfo", values: &[(0, Setup("FILE")), (1, Lit(FIL_STANDARD))], sizes: &[(2, 24)], ..H },
    Hint { name: "DosSetFileMode", strings: &[(0, "PLACES.DAT")], ..H },
    Hint { name: "DosQueryCurrentDir", sizes: &[(1, 260)], pokes: &[(2, 0, Lit(260))], ..H },
    Hint { name: "DosEditName", values: &[(0, Lit(1)), (4, Lit(64))], strings: &[(1, "PLACES.DAT"), (2, "*.BAK")], sizes: &[(3, 64)], ..H },
    Hint { name: "DosEnumAttribute", values: &[(0, Lit(ENUM_BY_PATH)), (2, Lit(1)), (6, Lit(1))], strings: &[(1, "PLACES.DAT")], pokes: &[(5, 0, Lit(1))], ..H },
    Hint { name: "DosProtectEnumAttribute", values: &[(0, Lit(ENUM_BY_PATH)), (2, Lit(1)), (6, Lit(1))], strings: &[(1, "PLACES.DAT")], pokes: &[(5, 0, Lit(1))], ..H },
    Hint { name: "DosProtectRead", values: &[(0, Setup("PFILE")), (2, Lit(32)), (4, Setup("LOCK"))], sizes: &[(1, 32)], before: "REWIND", ..H },
    Hint { name: "DosProtectWrite", values: &[(0, Setup("PFILE")), (2, Lit(16)), (4, Setup("LOCK"))], sizes: &[(1, 16)],
           pokes: &[(1, 0, Lit(TEXT_WORDS[0])), (1, 4, Lit(TEXT_WORDS[1]))], before: "REWIND", ..H },
    Hint { name: "DosOpenL", strings: &[(0, "PLACES.DAT")], values: &[(5, Lit(OPEN_EXISTING)), (6, Lit(SHARE_DENY_NONE)), (7, Lit(0))], volatile: &[1], ..H },
    Hint { name: "DosProtectOpenL", strings: &[(0, "PLACES.DAT")], values: &[(5, Lit(OPEN_EXISTING)), (6, Lit(SHARE_DENY_NONE)), (7, Lit(0))],
           volatile: &[1, 8], ..H },
    Hint { name: "DosSetFilePtrL", values: &[(0, Setup("FILE"))], sizes: &[(3, 8)], ..H },
    Hint { name: "DosProtectSetFilePtrL", values: &[(0, Setup("PFILE")), (4, Setup("LOCK"))], sizes: &[(3, 8)], ..H },
    Hint { name: "DosFSCtl", values: &[(1, Lit(8)), (6, Lit(FSCTL_MAX_EASIZE)), (8, Lit(0xFFFF_FFFF)), (9, Lit(FSCTL_PATHNAME))], strings: &[(7, "C:")],
           sizes: &[(0, 8), (3, 8)], ..H },
    Hint { name: "DosSetFileLocksL", values: &[(0, Setup("FILE")), (4, Lit(1))], sizes: &[(1, 16), (2, 16)], pokes: &[(2, 0, Lit(1000)), (2, 8, Lit(1))], ..H },
    Hint { name: "DosProtectSetFileLocksL", values: &[(0, Setup("PFILE")), (4, Lit(1)), (5, Setup("LOCK"))], sizes: &[(1, 16), (2, 16)],
           pokes: &[(2, 0, Lit(1000)), (2, 8, Lit(1))], ..H },
    Hint { name: "DosProtectSetFileLocks", values: &[(0, Setup("PFILE")), (4, Lit(1)), (5, Setup("LOCK"))], pokes: &[(2, 0, Lit(1000)), (2, 4, Lit(1))], ..H },
    Hint { name: "DosProtectSetFileInfo", values: &[(0, Setup("PFILE")), (1, Lit(FIL_STANDARD)), (4, Setup("LOCK"))], sizes: &[(2, 24)], ..H },
    Hint { name: "DosCancelLockRequestL", values: &[(0, Setup("FILE"))], sizes: &[(1, 16)], ..H },
    Hint { name: "DosQueryNPipeInfo", values: &[(0, Setup("NPIPE")), (1, Lit(1)), (3, Lit(64))], sizes: &[(2, 64)], ..H },
    Hint { name: "DosScanEnv", strings: &[(0, "PATH")], ..H },
    Hint { name: "DosDevConfig", values: &[(1, Lit(3))], sizes: &[(0, 1)], ..H },
    Hint { name: "DosAllocSharedMem", strings: &[(1, "\\SHAREMEM\\PLACE%c")], values: &[(2, Lit(4096)), (3, Lit(COMMITTED))], volatile: &[0], ..H },
    Hint { name: "DosGetNamedSharedMem", strings: &[(1, "\\SHAREMEM\\NOSUCH")], values: &[(2, Lit(READ_WRITE))], ..H },
    // A place's own memory is no shared block, wherever it is.
    Hint { name: "DosGetSharedMem", values: &[(1, Lit(READ_WRITE))], sizes: &[(0, 16)], ..H },
    Hint { name: "DosGiveSharedMem", values: &[(2, Lit(READ_WRITE))], sizes: &[(0, 16)], ..H },
    Hint { name: "DosQueryMemState", sizes: &[(0, 4096)], pokes: &[(1, 0, Lit(4096))], ..H },
    Hint { name: "DosQueryProcAddr", values: &[(0, Setup("HMTE"))], strings: &[(2, "NoSuchEntry")], ..H },
    Hint { name: "DosFreeResource", sizes: &[(0, 16)], ..H },
    Hint { name: "DosQueryModFromEIP", values: &[(2, Lit(260))], sizes: &[(3, 260)], ..H },
    Hint { name: "DosAllocThreadLocalMemory", values: &[(0, Lit(1))], volatile: &[1], ..H },
    // Queues: an element's data is passed on unread, its address the
    // reader's to compare (the hook's static data, the same each turn).
    Hint { name: "DosCreateQueue", strings: &[(2, "\\QUEUES\\PL%c.QUE")], volatile: &[0], ..H },
    Hint { name: "DosOpenQueue", strings: &[(2, "\\QUEUES\\PLACES.QUE")], volatile: &[0, 1], ..H },
    Hint { name: "DosQueryQueue", values: &[(0, Setup("QUEUE"))], before: "ELEMENT", ..H },
    Hint { name: "DosWriteQueue", values: &[(0, Setup("QUEUE")), (1, Lit(3)), (2, Lit(8))], sizes: &[(3, 8)], ..H },
    Hint { name: "DosReadQueue", values: &[(0, Setup("QUEUE")), (5, Lit(DCWW_NOWAIT)), (7, Setup("EVENT"))], sizes: &[(3, 8), (6, 1)], volatile: &[1], before: "ELEMENT", ..H },
    Hint { name: "DosPeekQueue", values: &[(0, Setup("QUEUE")), (5, Lit(DCWW_NOWAIT)), (7, Setup("EVENT"))], sizes: &[(3, 8), (6, 1)], pokes: &[(4, 0, Lit(0))],
           volatile: &[1, 4], before: "ELEMENT", ..H },
    // NLS, messages and conversions.
    Hint { name: "DosQueryCtryInfo", values: &[(0, Lit(44))], ..H },
    Hint { name: "DosQueryDBCSEnv", values: &[(0, Lit(12))], sizes: &[(2, 12)], ..H },
    Hint { name: "DosMapCase", values: &[(0, Lit(5))], strings: &[(2, "abcde")], ..H },
    Hint { name: "DosQueryCollate", values: &[(0, Lit(256))], sizes: &[(2, 256)], ..H },
    Hint { name: "DosPutMessage", values: &[(0, Setup("FILE")), (1, Lit(4))], strings: &[(2, "note")], ..H },
    Hint { name: "DosQueryMessageCP", values: &[(1, Lit(16))], strings: &[(2, "PLACES.MSG")], sizes: &[(0, 16)], ..H },
    Hint { name: "DosInsertMessage", values: &[(3, Lit(10))], strings: &[(2, "plain text")], sizes: &[(0, 8)], ..H },
    // An empty name is the process codepage's object. The conversions'
    // places point on to their buffers, which the sample cannot make:
    // they fail alike here, and `we_native`'s unit test converts.
    Hint { name: "UniCreateUconvObject", volatile: &[1], ..H },
    Hint { name: "UniUconvToUcs", values: &[(0, Setup("UCONV"))], sizes: &[(1, 8), (2, 8), (3, 8), (4, 8), (5, 8)], ..H },
    Hint { name: "UniUconvFromUcs", values: &[(0, Setup("UCONV"))], sizes: &[(1, 8), (2, 8), (3, 8), (4, 8), (5, 8)], ..H },
    Hint { name: "UniFreeUconvObject", sizes: &[(0, 8)], ..H },
    Hint { name: "UniMapCpToUcsCp", values: &[(0, Lit(850)), (2, Lit(16))], sizes: &[(1, 32)], ..H },
    Hint { name: "UniQueryUconvObject", values: &[(0, Setup("UCONV")), (2, Lit(60))], sizes: &[(1, 60), (3, 256), (4, 256), (5, 128)], ..H },
    Hint { name: "UniSetUconvObject", values: &[(0, Setup("UCONV"))], sizes: &[(1, 60)], ..H },
    Hint { name: "UniStrFromUcs", values: &[(0, Setup("UCONV")), (3, Lit(8))], sizes: &[(1, 8)], ..H },
    Hint { name: "UniStrToUcs", values: &[(0, Setup("UCONV")), (3, Lit(8))], sizes: &[(1, 16)], strings: &[(2, "text")], ..H },
    // A pool in the argument's own data, set, used and ended by the four
    // calls in their order: the first block lies past the 64 control bytes.
    Hint { name: "DosSubSetMem", values: &[(1, Lit(DOSSUB_INIT)), (2, Lit(1024))], sizes: &[(0, 1024)], ..H },
    Hint { name: "DosSubAllocMem", values: &[(2, Lit(16))], sizes: &[(0, 1024)], volatile: &[1], ..H },
    Hint { name: "DosSubFreeMem", values: &[(2, Lit(16))], sizes: &[(0, 1024)], inside: &[(1, 0, 64)], ..H },
    Hint { name: "DosSubUnsetMem", sizes: &[(0, 1024)], ..H },
    // List I/O with no entries; `we_native`'s unit test reads through one.
    Hint { name: "DosListIO", values: &[(0, Lit(LISTIO_ORDERED))], sizes: &[(2, 56)], ..H },
    Hint { name: "DosListIOL", values: &[(0, Lit(LISTIO_ORDERED))], sizes: &[(2, 60)], ..H },
    Hint { name: "DosLoadModule", values: &[(1, Lit(32))], strings: &[(2, "NOSUCHDL")], sizes: &[(0, 32)], ..H },
    Hint { name: "DosSetExceptionHandler", skip: Some("it links the thread's chain: we_xcpt_test has records in the area"), ..H },
    Hint { name: "DosUnsetExceptionHandler", skip: Some("it links the thread's chain: we_xcpt_test has records in the area"), ..H },
    Hint { name: "DosUnwindException", skip: Some("it unwinds the thread's stack"), ..H },
    // Stubs: they answer alike whatever they are given.
    Hint { name: "DosDevIOCtl", sizes: &[(3, 16), (6, 16)], ..H },
    Hint { name: "DosDebug", sizes: &[(0, 16)], ..H },
    Hint { name: "DosQuerySysState", sizes: &[(4, 16)], ..H },
    // Pipes.
    Hint { name: "DosCallNPipe", strings: &[(0, "\\PIPE\\NOSUCH")], values: &[(2, Lit(16)), (4, Lit(16)), (6, Lit(1))], sizes: &[(1, 16), (3, 16)], ..H },
    Hint { name: "DosCreateNPipe", strings: &[(0, "\\PIPE\\PLACE%c")], values: &[(2, Lit(2)), (3, Lit(1)), (4, Lit(256)), (5, Lit(256))], volatile: &[1], ..H },
    Hint { name: "DosPeekNPipe", values: &[(0, Setup("NPIPE"))], sizes: &[(1, 16)], ..H },
    Hint { name: "DosQueryNPHState", values: &[(0, Setup("NPIPE"))], ..H },
    Hint { name: "DosQueryNPipeSemState", values: &[(0, Setup("EVENT")), (2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "DosTransactNPipe", values: &[(0, Lit(0xFFF0)), (2, Lit(16)), (4, Lit(16))], sizes: &[(1, 16), (3, 16)], ..H },
    Hint { name: "DosWaitNPipe", strings: &[(0, "\\PIPE\\NOSUCH")], values: &[(1, Lit(1))], ..H },
    // Processes, modules, memory.
    Hint { name: "DosWaitChild", values: &[(1, Lit(1))], ..H },
    Hint { name: "DosExecPgm", strings: &[(3, "NOSUCH"), (4, ""), (6, "NOSUCH.EXE")], sizes: &[(0, 64)], ..H },
    Hint { name: "DosQueryCp", values: &[(0, Lit(12))], sizes: &[(1, 64)], ..H },
    Hint { name: "DosAllocMem", values: &[(1, Lit(4096)), (2, Lit(COMMITTED))], volatile: &[0], ..H },
    Hint { name: "DosStartSession", skip: Some("it starts a program: samples/session_test does"), ..H },
    Hint { name: "DosFreeMem", skip: Some("its pointer is a block's address: it would free the place's own memory"), ..H },
    Hint { name: "DosSetMem", values: &[(1, Lit(4096)), (2, Lit(READ_WRITE))], sizes: &[(0, 4096)], ..H },
    Hint { name: "DosQueryMem", sizes: &[(0, 4096)], pokes: &[(1, 0, Lit(4096))], ..H },
    // The memory calls with 64-bit sizes (ADR-0210 addendum 2026-12-20).
    Hint { name: "WrpAllocMem", values: &[(2, Lit(COMMITTED))], pokes: &[(1, 0, Lit(4096))], volatile: &[0], ..H },
    Hint { name: "WrpSetMem", values: &[(2, Lit(READ_WRITE))], sizes: &[(0, 4096)], pokes: &[(1, 0, Lit(4096))], ..H },
    Hint { name: "WrpQueryMem", sizes: &[(0, 4096)], pokes: &[(1, 0, Lit(4096))], ..H },
    Hint { name: "DosQueryModuleHandle", strings: &[(0, "DOSCALLS")], ..H },
    Hint { name: "DosQueryModuleName", values: &[(0, Setup("HMTE")), (1, Lit(260))], sizes: &[(2, 260)], ..H },
    Hint { name: "DosWaitThread", values: &[(1, Lit(1))], pokes: &[(0, 0, Lit(99))], ..H },
    Hint { name: "DosQuerySysInfo", values: &[(0, Lit(1)), (1, Lit(4))], sizes: &[(2, 16)], ..H },
    // Semaphores and timers.
    Hint { name: "DosCreateEventSem", strings: &[(0, "\\SEM32\\PLACE%c\\EV")], volatile: &[1], ..H },
    Hint { name: "DosOpenEventSem", strings: &[(0, "\\SEM32\\PLACES\\EV")], pokes: &[(1, 0, Lit(0))], volatile: &[1], ..H },
    Hint { name: "DosResetEventSem", values: &[(0, Setup("EVENT"))], before: "POST", ..H },
    Hint { name: "DosQueryEventSem", values: &[(0, Setup("EVENT"))], ..H },
    Hint { name: "DosCreateMutexSem", strings: &[(0, "\\SEM32\\PLACE%c\\MTX")], volatile: &[1], ..H },
    Hint { name: "DosOpenMutexSem", strings: &[(0, "\\SEM32\\PLACES\\MTX")], pokes: &[(1, 0, Lit(0))], volatile: &[1], ..H },
    Hint { name: "DosQueryMutexSem", values: &[(0, Setup("MUTEX"))], ..H },
    Hint { name: "DosCreateMuxWaitSem", strings: &[(0, "\\SEM32\\PLACE%c\\MUX")], values: &[(2, Lit(1)), (4, Lit(2))],
           pokes: &[(3, 0, Setup("EVENT2"))], volatile: &[1], ..H },
    Hint { name: "DosOpenMuxWaitSem", strings: &[(0, "\\SEM32\\PLACES\\MUX")], pokes: &[(1, 0, Lit(0))], volatile: &[1], ..H },
    Hint { name: "DosWaitMuxWaitSem", values: &[(0, Setup("MUX"))], ..H },
    Hint { name: "DosQueryMuxWaitSem", values: &[(0, Setup("MUX"))], sizes: &[(2, 32)], pokes: &[(1, 0, Lit(4))], ..H },
    Hint { name: "DosProtectSetFilePtr", values: &[(0, Setup("PFILE")), (4, Setup("LOCK"))], ..H },
    Hint { name: "DosProtectQueryFHState", values: &[(0, Setup("PFILE")), (2, Setup("LOCK"))], ..H },
    Hint { name: "DosAsyncTimer", values: &[(0, Lit(60_000)), (1, Setup("EVENT2"))], volatile: &[2], ..H },
    Hint { name: "DosStartTimer", values: &[(0, Lit(60_000)), (1, Setup("EVENT2"))], volatile: &[2], ..H },
    Hint { name: "DosTmrQueryTime", volatile: &[0], ..H },
    Hint { name: "DosEnterMustComplete", volatile: &[0], ..H },
    Hint { name: "DosExitMustComplete", volatile: &[0], ..H },
    // PM: rectangles.
    Hint { name: "WinQueryQueueInfo", values: &[(0, Lit(super::pm_hook::HMQ_CURRENT as u64)), (2, Lit(24))], sizes: &[(1, 24)], ..H },
    Hint { name: "WinSetKeyboardStateTable", values: &[(0, Lit(super::constants::HWND_DESKTOP as u64))], sizes: &[(1, 256)], ..H },
    Hint { name: "WinSetRect", values: &[(0, Setup("HAB")), (2, Lit(1)), (3, Lit(2)), (4, Lit(30)), (5, Lit(40))], ..H },
    Hint { name: "WinCopyRect", values: &[(0, Setup("HAB"))], pokes: &[(2, 0, Lit(1)), (2, 4, Lit(2)), (2, 8, Lit(30)), (2, 12, Lit(40))], ..H },
    Hint { name: "WinEqualRect", values: &[(0, Setup("HAB"))], pokes: &[(1, 8, Lit(5)), (1, 12, Lit(5)), (2, 8, Lit(5)), (2, 12, Lit(5))], ..H },
    Hint { name: "WinInflateRect", values: &[(0, Setup("HAB")), (2, Lit(3)), (3, Lit(4))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinOffsetRect", values: &[(0, Setup("HAB")), (2, Lit(3)), (3, Lit(4))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinIntersectRect", values: &[(0, Setup("HAB"))], pokes: &[(2, 8, Lit(10)), (2, 12, Lit(10)), (3, 8, Lit(5)), (3, 12, Lit(20))], ..H },
    Hint { name: "WinUnionRect", values: &[(0, Setup("HAB"))], pokes: &[(2, 8, Lit(10)), (2, 12, Lit(10)), (3, 8, Lit(5)), (3, 12, Lit(20))], ..H },
    Hint { name: "WinSubtractRect", values: &[(0, Setup("HAB"))], pokes: &[(2, 8, Lit(10)), (2, 12, Lit(10)), (3, 8, Lit(5)), (3, 12, Lit(20))], ..H },
    Hint { name: "WinPtInRect", values: &[(0, Setup("HAB"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10)), (2, 0, Lit(3)), (2, 4, Lit(4))], ..H },
    Hint { name: "WinIsRectEmpty", values: &[(0, Setup("HAB"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinSetRectEmpty", values: &[(0, Setup("HAB"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinMakeRect", values: &[(0, Setup("HAB"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    // PM: windows.
    Hint { name: "WinQueryWindowPos", values: &[(0, Setup("FRAME"))], ..H },
    Hint { name: "WinQueryWindowRect", values: &[(0, Setup("HWND"))], ..H },
    Hint { name: "WinQueryWindowProcess", values: &[(0, Setup("HWND"))], ..H },
    // (The smallest template: a frame without items.)
    Hint { name: "WinCreateDlg", values: &[(0, Lit(1)), (2, Setup("PROC"))], sizes: &[(4, 8)], result: Res::Volatile,
           pokes: &[(3, 0, Lit(44)), (3, 4, Lit(437 | 14 << 16)), (3, 12, Lit(0xFFFF)), (3, 20, Lit(1)), (3, 40, Lit(0xFFFF_FFFF))], ..H },
    Hint { name: "WinSubstituteStrings", values: &[(0, Setup("FRAME")), (2, Lit(64))], strings: &[(1, "three %% places %x")], sizes: &[(3, 64)], ..H },
    Hint { name: "WinSetWindowText", values: &[(0, Setup("FRAME"))], strings: &[(1, "three places")], ..H },
    Hint { name: "WinQueryUpdateRect", values: &[(0, Setup("HWND"))], ..H },
    Hint { name: "WinInvalidateRect", values: &[(0, Setup("HWND"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinValidateRect", values: &[(0, Setup("HWND"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinCalcFrameRect", values: &[(0, Setup("FRAME"))], pokes: &[(1, 8, Lit(200)), (1, 12, Lit(100))], ..H },
    Hint { name: "WinGetMaxPosition", values: &[(0, Setup("FRAME"))], ..H },
    Hint { name: "WinGetMinPosition", values: &[(0, Setup("FRAME"))], ..H },
    Hint { name: "WinSetPresParam", values: &[(0, Setup("HWND")), (1, Lit(1)), (2, Lit(4))], sizes: &[(3, 4)], pokes: &[(3, 0, Lit(0x00FF_0000))], ..H },
    Hint { name: "WinQueryPresParam", values: &[(0, Setup("HWND")), (1, Lit(1)), (4, Lit(4))], sizes: &[(5, 4)], ..H },
    Hint { name: "WinQueryCursorInfo", values: &[(0, Lit(1))], ..H },
    Hint { name: "WinQueryPointerPos", values: &[(0, Lit(1))], ..H },
    Hint { name: "WinQueryMsgPos", values: &[(0, Setup("HAB"))], ..H },
    Hint { name: "WinWindowFromPoint", values: &[(0, Lit(1))], pokes: &[(1, 0, Lit(5)), (1, 4, Lit(5))], ..H },
    Hint { name: "WinScrollWindow", values: &[(0, Setup("HWND")), (1, Lit(1)), (2, Lit(1))], ..H },
    Hint { name: "WinCreateCursor", values: &[(0, Setup("HWND")), (3, Lit(2)), (4, Lit(10))], pokes: &[(6, 8, Lit(10)), (6, 12, Lit(10))], ..H },
    Hint { name: "WinSetDlgItemText", values: &[(0, Setup("HWND")), (1, Lit(99))], strings: &[(2, "text")], ..H },
    Hint { name: "WinQueryDlgItemShort", values: &[(0, Setup("HWND")), (1, Lit(99))], ..H },
    Hint { name: "WinRealizePalette", values: &[(0, Setup("HWND")), (1, Setup("HPS"))], ..H },
    Hint { name: "WinRegisterClass", values: &[(0, Setup("HAB")), (2, Setup("PROC"))], strings: &[(1, "Places%c")], ..H },
    Hint { name: "WinCreateStdWindow", values: &[(0, Lit(1))], strings: &[(3, "PlacesClass"), (4, "a window")],
           pokes: &[(2, 0, Lit(0x0000_0001))], volatile: &[8], result: Volatile, ..H },
    Hint { name: "WinBeginPaint", skip: Some("it needs WinEndPaint after it"), ..H },
    Hint { name: "WinMessageBox", skip: Some("it waits for the user"), ..H },
    Hint { name: "WinTrackRect", skip: Some("it waits for the user"), ..H },
    // PM: drawing.
    Hint { name: "WinFillRect", values: &[(0, Setup("HPS")), (2, Lit(2))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinInvertRect", values: &[(0, Setup("HPS"))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinDrawBorder", values: &[(0, Setup("HPS")), (2, Lit(1)), (3, Lit(1))], pokes: &[(1, 8, Lit(10)), (1, 12, Lit(10))], ..H },
    Hint { name: "WinDrawBitmap", values: &[(0, Setup("HPS"))], ..H },
    // PM: strings and atoms.
    Hint { name: "WinAddAtom", values: &[(0, Setup("ATOMS"))], strings: &[(1, "PlacesAtom")], ..H },
    Hint { name: "WinFindAtom", values: &[(0, Setup("ATOMS"))], strings: &[(1, "PlacesAtom")], ..H },
    Hint { name: "WinCompareStrings", values: &[(0, Setup("HAB"))], strings: &[(3, "abc"), (4, "abd")], ..H },
    Hint { name: "WinNextChar", values: &[(0, Setup("HAB"))], strings: &[(3, "abc")], result: Into(3), ..H },
    Hint { name: "WinPrevChar", values: &[(0, Setup("HAB"))], strings: &[(3, "abc")], inside: &[(4, 3, 2)], result: Into(3), ..H },
    Hint { name: "WinLoadLibrary", values: &[(0, Setup("HAB"))], strings: &[(1, "NOSUCH")], ..H },
    // PMWIN's other calls (round twenty-three): their strings, buffers
    // and records where the place has them.
    Hint { name: "WinUpper", values: &[(0, Setup("HAB"))], strings: &[(3, "abc")], ..H },
    Hint { name: "WinCpTranslateString", values: &[(0, Setup("HAB")), (1, Lit(437)), (3, Lit(850)), (4, Lit(16))], strings: &[(2, "abc")],
           sizes: &[(5, 16)], ..H },
    Hint { name: "WinLoadString", values: &[(0, Setup("HAB")), (3, Lit(64))], sizes: &[(4, 64)], ..H },
    Hint { name: "WinLoadMessage", values: &[(0, Setup("HAB")), (3, Lit(64))], sizes: &[(4, 64)], ..H },
    Hint { name: "WinLoadProcedure", values: &[(0, Setup("HAB"))], strings: &[(2, "NoSuchEntry")], ..H },
    Hint { name: "WinQueryAtomName", values: &[(0, Setup("ATOMS")), (1, Lit(100)), (3, Lit(32))], sizes: &[(2, 32)], ..H },
    Hint { name: "WinQueryClassName", values: &[(0, Setup("HWND")), (1, Lit(32))], sizes: &[(2, 32)], ..H },
    Hint { name: "WinQueryWindowText", values: &[(0, Setup("FRAME")), (1, Lit(32))], sizes: &[(2, 32)], ..H },
    Hint { name: "WinQueryDlgItemText", values: &[(0, Setup("HWND")), (1, Lit(99)), (2, Lit(32))], sizes: &[(3, 32)], ..H },
    Hint { name: "WinQueryClipbrdFmtInfo", values: &[(0, Setup("HAB")), (1, Lit(1))], ..H },
    Hint { name: "WinQueryCpList", values: &[(0, Setup("HAB")), (1, Lit(2))], sizes: &[(2, 8)], ..H },
    Hint { name: "WinCreateAccelTable", values: &[(0, Setup("HAB"))], result: Volatile, ..H },
    Hint { name: "WinSetClassMsgInterest", values: &[(0, Setup("HAB"))], strings: &[(1, "PlacesClass")], ..H },
    Hint { name: "WinMapWindowPoints", values: &[(0, Setup("HWND")), (1, Lit(1)), (3, Lit(1))], pokes: &[(2, 0, Lit(4)), (2, 4, Lit(8))], ..H },
    Hint { name: "WinMapDlgPoints", values: &[(0, Setup("HWND")), (2, Lit(1)), (3, Lit(1))], pokes: &[(1, 0, Lit(4)), (1, 4, Lit(8))], ..H },
    Hint { name: "WinMakePoints", values: &[(0, Setup("HAB")), (2, Lit(1))], ..H },
    Hint { name: "WinDrawText", values: &[(0, Setup("HPS")), (1, Lit(3))], strings: &[(2, "abc")], pokes: &[(3, 8, Lit(100)), (3, 12, Lit(20))], ..H },
    Hint { name: "WinDdeInitiate", values: &[(0, Setup("HWND"))], strings: &[(1, "PlacesApp"), (2, "Topic")], ..H },
    Hint { name: "WinWaitMuxWaitSem", values: &[(0, Setup("MUX"))], ..H },
    // A menu of no items, a window made anew each time.
    Hint { name: "WinCreateMenu", values: &[(0, Setup("HWND"))], sizes: &[(1, 16)], result: Volatile, ..H },
    Hint { name: "WinDdeRespond", skip: Some("its result is the client's answer to a message"), ..H },
    Hint { name: "WinMessageBox2", skip: Some("it waits for the user"), ..H },
    // Round twenty-four (ADR-0213 stage 5b).
    Hint { name: "WinDlgBox", skip: Some("it waits for the user"), ..H },
    Hint { name: "WinLoadDlg", skip: Some("it needs a dialog template of the program's"), ..H },
    Hint { name: "WinSetWindowPtr", values: &[(0, Setup("FRAME")), (1, Lit(0))], sizes: &[(2, 8)], ..H },
    Hint { name: "WinBroadcastMsg", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinDefDlgProc", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinDefWindowProc", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinPostMsg", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinPostQueueMsg", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinSendDlgItemMsg", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinSendMsg", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinEnumObjectClasses", skip: Some("its chain holds the buffer's own addresses, which differ by place"), ..H },
    // VIO, KBD and MOU (round twenty-two), their arguments in the rows'
    // order, the last documented one first. Nothing waits for a key.
    Hint { name: "KbdCharIn", values: &[(1, Lit(1))], ..H },
    Hint { name: "KbdStringIn", values: &[(1, Lit(1))], sizes: &[(3, 16)], pokes: &[(2, 0, Lit(16))], ..H },
    Hint { name: "KbdOpen", volatile: &[0], ..H },
    Hint { name: "VioScrollUp", sizes: &[(1, 2)], ..H },
    Hint { name: "VioScrollDn", sizes: &[(1, 2)], ..H },
    Hint { name: "VioScrollLf", sizes: &[(1, 2)], ..H },
    Hint { name: "VioScrollRt", sizes: &[(1, 2)], ..H },
    Hint { name: "VioWrtCellStr", values: &[(3, Lit(8))], sizes: &[(4, 8)], ..H },
    Hint { name: "VioWrtCharStr", values: &[(3, Lit(8))], sizes: &[(4, 8)], ..H },
    Hint { name: "VioWrtCharStrAtt", values: &[(4, Lit(8))], sizes: &[(1, 1), (5, 8)], ..H },
    Hint { name: "VioWrtNAttr", values: &[(3, Lit(2))], sizes: &[(4, 2)], ..H },
    Hint { name: "VioWrtNCell", values: &[(3, Lit(2))], sizes: &[(4, 2)], ..H },
    Hint { name: "VioWrtNChar", values: &[(3, Lit(2))], sizes: &[(4, 2)], ..H },
    Hint { name: "VioScrLock", sizes: &[(1, 1)], ..H },
    // As long as *pcb says.
    Hint { name: "VioReadCellStr", sizes: &[(3, 4), (4, 16)], pokes: &[(3, 0, Lit(16))], ..H },
    Hint { name: "VioReadCharStr", sizes: &[(3, 4), (4, 16)], pokes: &[(3, 0, Lit(16))], ..H },
    // A request of 6 bytes for the overscan colour (cb, then type 1).
    Hint { name: "VioGetState", sizes: &[(1, 38)], pokes: &[(1, 0, Lit(0x0001_0006))], ..H },
    Hint { name: "VioSetState", sizes: &[(1, 38)], pokes: &[(1, 0, Lit(0x0001_0006))], ..H },
    // The 64-bit layouts' sizes.
    Hint { name: "VioGetMode", sizes: &[(1, 38)], pokes: &[(1, 0, Lit(38))], ..H },
    Hint { name: "VioGetPhysBuf", sizes: &[(1, 16)], ..H },
    Hint { name: "MouGetPtrShape", sizes: &[(2, 4)], pokes: &[(1, 0, Lit(4))], ..H },
    Hint { name: "MouSetPtrShape", sizes: &[(2, 4)], pokes: &[(1, 0, Lit(4))], ..H },
    Hint { name: "VioWrtTTY", skip: Some("its text goes where the sample's lines go; we_vio_test makes it"), ..H },
    Hint { name: "VioSetMode", skip: Some("it changes the screen the sample writes to"), ..H },
    Hint { name: "VioPopUp", skip: Some("a pop-up takes the screen"), ..H },
    Hint { name: "VioSavRedrawWait", skip: Some("it waits for a session switch"), ..H },
    Hint { name: "VioModeWait", skip: Some("it waits for a mode change"), ..H },
    // PMGPI and the PM modules of the registry (ADR-0213 stage 5c): a
    // presentation space and counts, so the calls reach their memory.
    Hint { name: "GpiBitBlt", values: &[(0, Setup("HPS")), (2, Lit(3))], sizes: &[(3, 24)], ..H },
    Hint { name: "GpiBox", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiCharString", values: &[(0, Setup("HPS")), (1, Lit(16))], sizes: &[(2, 16)], ..H },
    Hint { name: "GpiCharStringAt", values: &[(0, Setup("HPS")), (2, Lit(16))], sizes: &[(3, 16)], ..H },
    Hint { name: "GpiConvert", values: &[(0, Setup("HPS")), (3, Lit(3))], sizes: &[(4, 24)], ..H },
    // OS2IM, for the client window's instance.
    Hint { name: "ImAssociateInstance", skip: Some("it changes the window's instance: we_im_test makes it"), ..H },
    Hint { name: "ImCreateInstance", skip: Some("it makes an instance each time: we_im_test makes it"), ..H },
    Hint { name: "ImGetInstance", values: &[(0, Setup("HWND"))], ..H },
    Hint { name: "ImQueryDefaultIMWindow", values: &[(0, Setup("HWND"))], ..H },
    Hint { name: "ImQueryMsgQueueProperty", values: &[(0, Setup("HMQ"))], ..H },
    Hint { name: "ImIsIMEMessage", values: &[(0, Setup("HWND")), (2, Lit(0)), (3, Lit(0))], ..H },
    Hint { name: "ImGetConversionString", values: &[(0, Setup("HIMI")), (1, Lit(1))], sizes: &[(2, 16)], pokes: &[(3, 0, Lit(16))], ..H },
    Hint { name: "ImGetResultString", values: &[(0, Setup("HIMI")), (1, Lit(0x1_0000))], sizes: &[(2, 16)], pokes: &[(3, 0, Lit(16))], ..H },
    Hint { name: "ImGetStatusString", values: &[(0, Setup("HIMI")), (1, Lit(0x20))], sizes: &[(2, 16)], pokes: &[(3, 0, Lit(16))], ..H },
    Hint { name: "ImQueryInfoMsg", values: &[(0, Setup("HIMI")), (1, Lit(4))], sizes: &[(2, 16)], pokes: &[(3, 0, Lit(16))], ..H },
    Hint { name: "ImQueryCandidateList", values: &[(0, Setup("HIMI")), (1, Lit(0xFFFF_FFFF))], sizes: &[(2, 36)], ..H },
    Hint { name: "ImQueryIMEInfo", values: &[(0, Lit(1))], sizes: &[(1, 128)], pokes: &[(2, 0, Lit(128))], ..H },
    Hint { name: "ImQueryIMEList", sizes: &[(1, 4)], pokes: &[(2, 0, Lit(1))], ..H },
    Hint { name: "ImQueryIMEID", strings: &[(0, "WARPINE")], ..H },
    Hint { name: "ImQueryIMEProperty", values: &[(0, Setup("HIMI")), (1, Lit(1))], ..H },
    Hint { name: "ImQueryCandidateWindowPos", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryConversionAngle", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryConversionFont", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryConversionFontSize", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryConversionWindowPos", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryCurrentIME", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryIMMode", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryStatusWindowPos", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImSetCandidateWindowPos", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImSetConversionAngle", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImSetConversionFont", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImSetConversionFontSize", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImSetConversionWindowPos", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImSetStatusWindowPos", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "ImQueryRegisterWordType", values: &[(0, Setup("HIMI"))], sizes: &[(1, 36)], ..H },
    Hint { name: "ImRegisterWord", values: &[(0, Setup("HIMI"))], sizes: &[(1, 4), (3, 4)], ..H },
    Hint { name: "ImDeregisterWord", values: &[(0, Setup("HIMI"))], sizes: &[(1, 4), (3, 4)], ..H },
    Hint { name: "ImEscape", values: &[(0, Setup("HIMI"))], sizes: &[(2, 4)], ..H },
    Hint { name: "ImSetConversionString", values: &[(0, Setup("HIMI"))], sizes: &[(2, 4), (4, 4)], ..H },
    Hint { name: "ImConvertString", values: &[(0, Setup("HIMI"))], sizes: &[(1, 4), (2, 36)], ..H },
    Hint { name: "ImShowIMEDlg", values: &[(0, Setup("HIMI"))], ..H },
    Hint { name: "GpiCreateLogFont", skip: Some("it makes a font each time"), ..H },
    Hint { name: "GpiCreatePS", skip: Some("it makes a presentation space each time"), ..H },
    Hint { name: "GpiCreateRegion", skip: Some("it makes a region each time"), ..H },
    Hint { name: "GpiCreateEllipticRegion", skip: Some("it makes a region each time"), ..H },
    Hint { name: "GpiCreateRoundRectRegion", skip: Some("it makes a region each time"), ..H },
    Hint { name: "GpiCreatePolygonRegion", skip: Some("it makes a region each time"), ..H },
    Hint { name: "GpiExcludeClipRectangle", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiIntersectClipRectangle", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiLine", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiLoadFonts", skip: Some("it changes the fonts"), ..H },
    Hint { name: "GpiLoadMetaFile", skip: Some("it makes a metafile from a file"), ..H },
    Hint { name: "GpiMove", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiOffsetClipRegion", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiOffsetRegion", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiPlayMetaFile", skip: Some("it needs a metafile"), ..H },
    Hint { name: "GpiPointArc", values: &[(0, Setup("HPS"))], sizes: &[(1, 16)], ..H },
    Hint { name: "GpiPolyFillet", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 24)], ..H },
    Hint { name: "GpiPolyFilletSharp", values: &[(0, Setup("HPS")), (1, Lit(4))], sizes: &[(2, 32), (3, 8)], ..H },
    Hint { name: "GpiPolyLine", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 24)], ..H },
    Hint { name: "GpiPolySpline", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 24)], ..H },
    Hint { name: "GpiPtInRegion", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryArcParams", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryCharAngle", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryCharBox", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryCharShear", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryClipBox", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryCurrentPosition", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryDefaultViewMatrix", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiQueryDeviceBitmapFormats", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiQueryFontMetrics", values: &[(0, Setup("HPS")), (1, Lit(16))], sizes: &[(2, 16)], ..H },
    Hint { name: "GpiQueryGraphicsField", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryMetaFileBits", values: &[(2, Lit(16))], sizes: &[(3, 16)], ..H },
    Hint { name: "GpiQueryModelTransformMatrix", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiQueryPS", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryPageViewport", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryPatternRefPoint", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryPel", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryRegionBox", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQuerySegmentNames", values: &[(0, Setup("HPS")), (3, Lit(3))], sizes: &[(4, 12)], ..H },
    Hint { name: "GpiQueryTextBox", values: &[(0, Setup("HPS")), (1, Lit(16)), (3, Lit(3))], sizes: &[(2, 16), (4, 24)], ..H },
    Hint { name: "GpiQueryViewingLimits", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryViewingTransformMatrix", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiQueryWidthTable", values: &[(0, Setup("HPS")), (2, Lit(3))], sizes: &[(3, 12)], ..H },
    Hint { name: "GpiRectInRegion", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSaveMetaFile", skip: Some("it needs a metafile"), ..H },
    Hint { name: "GpiSetArcParams", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetCharAngle", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetCharBox", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetCharShear", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetClipRegion", skip: Some("it needs a region"), ..H },
    Hint { name: "GpiSetDefaultViewMatrix", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiSetGraphicsField", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetMetaFileBits", values: &[(2, Lit(16))], sizes: &[(3, 16)], ..H },
    Hint { name: "GpiSetModelTransformMatrix", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiSetPS", skip: Some("it resets the presentation space"), ..H },
    Hint { name: "GpiSetPageViewport", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetPatternRefPoint", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetPel", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetRegion", values: &[(0, Setup("HPS")), (2, Lit(3))], sizes: &[(3, 48)], ..H },
    Hint { name: "GpiSetViewingLimits", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetViewingTransformMatrix", values: &[(0, Setup("HPS")), (1, Lit(3))], sizes: &[(2, 12)], ..H },
    Hint { name: "GpiWCBitBlt", values: &[(0, Setup("HPS")), (2, Lit(3))], sizes: &[(3, 24)], ..H },
    Hint { name: "GpiTranslate", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiScale", values: &[(0, Setup("HPS"))], sizes: &[(3, 8)], ..H },
    Hint { name: "GpiRotate", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryDefArcParams", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryDefViewingLimits", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetDefArcParams", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiSetDefViewingLimits", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryBitmapParameters", ..H },
    Hint { name: "GpiCharStringPos", values: &[(0, Setup("HPS")), (3, Lit(16))], sizes: &[(4, 16), (5, 64)], ..H },
    Hint { name: "GpiCharStringPosAt", values: &[(0, Setup("HPS")), (4, Lit(16))], sizes: &[(5, 16), (6, 64)], ..H },
    Hint { name: "GpiQueryAttrs", values: &[(0, Setup("HPS"))], sizes: &[(3, 64)], ..H },
    Hint { name: "GpiQueryCharStringPos", values: &[(0, Setup("HPS")), (2, Lit(16))], sizes: &[(3, 16), (4, 64), (5, 64)], ..H },
    Hint { name: "GpiQueryCharStringPosAt", values: &[(0, Setup("HPS")), (3, Lit(16))], sizes: &[(4, 16), (5, 64), (6, 64)], ..H },
    Hint { name: "GpiQueryFonts", values: &[(0, Setup("HPS"))], sizes: &[(5, 64)], ..H },
    Hint { name: "GpiQueryRegionRects", values: &[(0, Setup("HPS"))], sizes: &[(4, 64)], ..H },
    Hint { name: "GpiSetAttrs", values: &[(0, Setup("HPS"))], sizes: &[(4, 64)], ..H },
    Hint { name: "GpiQueryDefAttrs", values: &[(0, Setup("HPS"))], sizes: &[(3, 64)], ..H },
    Hint { name: "GpiSetDefAttrs", values: &[(0, Setup("HPS"))], sizes: &[(3, 64)], ..H },
    Hint { name: "GpiCreateLogColorTable", skip: Some("it changes the colours"), ..H },
    Hint { name: "GpiQueryLogColorTable", values: &[(0, Setup("HPS")), (3, Lit(3))], sizes: &[(4, 12)], ..H },
    Hint { name: "GpiCreatePalette", skip: Some("it makes a palette each time"), ..H },
    Hint { name: "GpiAnimatePalette", values: &[(3, Lit(3))], sizes: &[(4, 12)], ..H },
    Hint { name: "GpiSetPaletteEntries", values: &[(3, Lit(3))], sizes: &[(4, 12)], ..H },
    Hint { name: "GpiQueryPaletteInfo", values: &[(4, Lit(3))], sizes: &[(5, 12)], ..H },
    Hint { name: "GpiCreateBitmap", skip: Some("it makes a bitmap each time"), ..H },
    Hint { name: "GpiQueryBitmapBits", values: &[(0, Setup("HPS"))], sizes: &[(3, 256), (4, 64)], ..H },
    Hint { name: "GpiQueryBitmapInfoHeader", ..H },
    Hint { name: "GpiSetBitmapBits", values: &[(0, Setup("HPS"))], sizes: &[(3, 256), (4, 64)], ..H },
    Hint { name: "GpiDrawBits", values: &[(0, Setup("HPS")), (3, Lit(3))], sizes: &[(1, 256), (2, 64), (4, 24)], ..H },
    Hint { name: "GpiImage", values: &[(0, Setup("HPS")), (3, Lit(4))], sizes: &[(4, 4)], pokes: &[(2, 0, Lit(8)), (2, 4, Lit(4))], ..H },
    Hint { name: "GpiPolyLineDisjoint", values: &[(0, Setup("HPS")), (1, Lit(4))], sizes: &[(2, 32)], ..H },
    Hint { name: "GpiPtVisible", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiRectVisible", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryColorData", values: &[(0, Setup("HPS")), (1, Lit(4))], sizes: &[(2, 16)], ..H },
    Hint { name: "GpiQueryDefCharBox", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryKerningPairs", values: &[(0, Setup("HPS")), (1, Lit(4))], sizes: &[(2, 32)], ..H },
    Hint { name: "GpiQueryLogicalFont", values: &[(0, Setup("HPS")), (4, Lit(56))], sizes: &[(2, 8), (3, 56)], ..H },
    Hint { name: "GpiQueryRealColors", values: &[(0, Setup("HPS")), (3, Lit(4))], sizes: &[(4, 16)], ..H },
    Hint { name: "GpiQuerySetIds", values: &[(0, Setup("HPS")), (1, Lit(4))], sizes: &[(2, 16), (3, 32), (4, 16)], ..H },
    Hint { name: "DevQueryDeviceNames", strings: &[(1, "PDF")], sizes: &[(3, 64), (4, 128), (6, 32)], pokes: &[(2, 0, Lit(2)), (5, 0, Lit(2))], ..H },
    Hint { name: "DevEscape", skip: Some("no device to escape to"), ..H },
    Hint { name: "DevQueryCaps", values: &[(2, Lit(3))], sizes: &[(3, 12)], ..H },
    Hint { name: "DevQueryHardcopyCaps", values: &[(0, Setup("PRINTER")), (2, Lit(2))], sizes: &[(3, 136)], ..H },
    Hint { name: "GpiPartialArc", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryCharExtra", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiQueryCharBreakExtra", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiFrameRegion", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "GpiConvertWithMatrix", values: &[(0, Setup("HPS")), (1, Lit(3)), (3, Lit(3))], sizes: &[(2, 24), (4, 12)], ..H },
    Hint { name: "GpiLoadPublicFonts", skip: Some("it changes the fonts"), ..H },
    Hint { name: "GpiUnloadPublicFonts", skip: Some("it changes the fonts"), ..H },
    Hint { name: "GpiQueryTextAlignment", values: &[(0, Setup("HPS"))], ..H },
    Hint { name: "PrfQueryProfileSize", ..H },
    Hint { name: "PrfOpenProfile", skip: Some("it opens a profile file"), ..H },
    Hint { name: "PrfQueryProfileInt", ..H },
    Hint { name: "PrfQueryProfileString", values: &[(5, Lit(16))], sizes: &[(4, 16)], ..H },
    Hint { name: "PrfWriteProfileString", skip: Some("it writes the user profile"), ..H },
    Hint { name: "PrfQueryProfileData", sizes: &[(3, 64)], ..H },
    Hint { name: "PrfWriteProfileData", skip: Some("it writes the user profile"), ..H },
    Hint { name: "WinAddSwitchEntry", skip: Some("it adds a Window List entry"), ..H },
    Hint { name: "WinCreateSwitchEntry", skip: Some("it adds a Window List entry"), ..H },
    Hint { name: "WinChangeSwitchEntry", skip: Some("it changes a Window List entry"), ..H },
    Hint { name: "WinQuerySwitchEntry", sizes: &[(1, 96)], result: Volatile, ..H },
    Hint { name: "WinQuerySwitchList", values: &[(0, Setup("HAB")), (2, Lit(16))], sizes: &[(1, 16)], result: Volatile, ..H },
    Hint { name: "WinQuerySessionTitle", values: &[(0, Setup("HAB")), (3, Lit(16))], sizes: &[(2, 16)], ..H },
    Hint { name: "WinQueryTaskTitle", values: &[(2, Lit(16))], sizes: &[(1, 16)], ..H },
    Hint { name: "WinQueryTaskSizePos", values: &[(0, Setup("HAB"))], ..H },
    Hint { name: "SplQmStartDoc", skip: Some("no spooler handle"), ..H },
    Hint { name: "SplQmWrite", skip: Some("no spooler handle"), ..H },
    Hint { name: "DrgAccessDraginfo", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgAddStrHandle", skip: Some("a handle made anew each time"), ..H },
    Hint { name: "DrgDeleteDraginfoStrHandles", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgFreeDraginfo", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgPushDraginfo", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgQueryDragitem", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgQueryDragitemCount", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgQueryDragitemPtr", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgQueryNativeRMF", values: &[(1, Lit(16))], sizes: &[(2, 16)], ..H },
    Hint { name: "DrgQueryNativeRMFLen", ..H },
    Hint { name: "DrgQueryStrName", values: &[(1, Lit(16))], sizes: &[(2, 16)], ..H },
    Hint { name: "DrgQueryTrueType", values: &[(1, Lit(16))], sizes: &[(2, 16)], ..H },
    Hint { name: "DrgQueryTrueTypeLen", ..H },
    Hint { name: "DrgSetDragPointer", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgSetDragImage", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgSetDragitem", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgVerifyNativeRMF", ..H },
    Hint { name: "DrgVerifyRMF", ..H },
    Hint { name: "DrgVerifyTrueType", ..H },
    Hint { name: "DrgVerifyType", ..H },
    Hint { name: "DrgVerifyTypeSet", values: &[(2, Lit(16))], sizes: &[(3, 16)], ..H },
    Hint { name: "DrgAcceptDroppedFiles", skip: Some("it changes the window"), ..H },
    Hint { name: "DrgLazyDrop", skip: Some("no lazy drag is on"), ..H },
    Hint { name: "DrgQueryDraginfoPtr", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgQueryDraginfoPtrFromDragitem", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgReallocDraginfo", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "WinRegisterObjectClass", skip: Some("it changes the Workplace classes"), ..H },
    Hint { name: "WinDeregisterObjectClass", skip: Some("it changes the Workplace classes"), ..H },
    Hint { name: "WinStoreWindowPos", skip: Some("it writes the user profile"), ..H },
    Hint { name: "WinRestoreWindowPos", ..H },
    Hint { name: "WinLoadFileIcon", skip: Some("it makes a pointer each time"), ..H },
    Hint { name: "WinReplaceObjectClass", skip: Some("it changes the Workplace classes"), ..H },
    Hint { name: "WinSetObjectData", skip: Some("it changes a Workplace object"), ..H },
    Hint { name: "WinQueryObject", skip: Some("it asks the Workplace Shell"), ..H },
    Hint { name: "WinQueryObjectPath", skip: Some("it asks the Workplace Shell"), ..H },
    Hint { name: "WinCreateObject", skip: Some("it makes a Workplace object"), ..H },
    // WARPINE's own calls (round twenty-six).
    Hint { name: "WrpBuiltinWindowProc", skip: Some("its parameters are a message's: we_pm_controls sends them"), ..H },
    Hint { name: "WrpQueryRuntimeBlock", sizes: &[(0, 8)], ..H },
    Hint { name: "WrpLoadIcon", strings: &[(0, "folder")], values: &[(1, Lit(32))], result: Res::Volatile, ..H },
    Hint { name: "WrpLoadPackageIcon", strings: &[(0, "org.warpine.nobody")], values: &[(1, Lit(32))], ..H },
    Hint { name: "WrpLoadModuleIcon", strings: &[(0, "NOBODY")], values: &[(1, Lit(1))], ..H },
    Hint { name: "WrpTime64", volatile: &[0], ..H },
    Hint { name: "WrpGetDateTime64", volatile: &[0, 1], ..H },
    // A second that 32 bits hold no more; 1 January 2026.
    Hint { name: "WrpLocalTime64", pokes: &[(0, 0, Lit(0x8000_0000))], ..H },
    Hint { name: "WrpMakeTime64", pokes: &[(0, 4, Lit(0x07EA_0101))], ..H },
    Hint { name: "WrpQueryPackage", strings: &[(0, "org.warpine.nobody")], sizes: &[(1, 1388)], pokes: &[(1, 0, Lit(1388))], ..H },
    Hint { name: "WrpQueryPackageSigner", strings: &[(0, "org.warpine.nobody")], values: &[(2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "WrpClearEngineData", strings: &[(0, "no ID")], ..H },
    Hint { name: "WrpQueryEngineLanguages", strings: &[(0, "org.warpine.nobody")], values: &[(2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "WrpSetSessionLocale", strings: &[(0, "no locale")], ..H },
    Hint { name: "WrpQueryLocale", values: &[(2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "WrpQueryLanguages", strings: &[(0, "ja:en")], values: &[(2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "WrpQueryVersion", sizes: &[(0, 16)], pokes: &[(0, 0, Lit(16))], ..H },
    Hint { name: "WrpQueryLocaleInfo", strings: &[(0, "LANG=ja_JP")], values: &[(3, Lit(44))], sizes: &[(2, 44)], ..H },
    Hint { name: "WrpQueryPackageGrants", strings: &[(0, "org.warpine.nobody")], values: &[(2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "WrpGrantFile", strings: &[(0, "org.warpine.nobody"), (1, "C:\\NOBODY.TXT")], ..H },
    // No summary: refused before anything is shown.
    // Its record, then "Sum" (the summary and the text) and a button. Every
    // string is read before the call says that the test's desktop shows none.
    Hint { name: "WrpNotifyHost", sizes: &[(0, 60)],
           pokes: &[(0, 0, Lit(48)), (0, 8, Place(0, 48)), (0, 16, Place(0, 48)), (0, 24, Place(0, 52)), (0, 36, Setup("HWND")),
                    (0, 48, Lit(u32::from_le_bytes(*b"Sum ") as u64)), (0, 52, Lit(u32::from_le_bytes(*b"ok O") as u64)),
                    (0, 56, Lit(b'K' as u64))], ..H },
    // Refused: the program is not the Shell.
    Hint { name: "WrpSetTaskbarButtonRect", values: &[(0, Lit(1))], sizes: &[(1, 16)], ..H },
    Hint { name: "WrpWpsReserveHandle", strings: &[(0, "WPObject")], sizes: &[(1, 4)], volatile: &[1], ..H },
    Hint { name: "WrpQueryPipeClient", values: &[(2, Lit(64))], sizes: &[(1, 64)], ..H },
    Hint { name: "WrpIoOpenQueue", values: &[(1, Lit(4))], sizes: &[(0, 4)], volatile: &[0], ..H },
    // One request, to write the 16 bytes behind it: they are taken when
    // the call is made. (`WRPIO_WRITE`.)
    Hint { name: "WrpIoStart", values: &[(0, Setup("HIOQ")), (2, Lit(1))], sizes: &[(1, 56), (3, 4)],
           pokes: &[(1, 0, Lit(40)), (1, 4, Lit(2)), (1, 8, Setup("FILE")), (1, 12, Lit(16)), (1, 16, Place(1, 40)), (1, 40, Lit(TEXT_WORDS[0]))],
           before: "QUEUE", ..H },
    Hint { name: "WrpIoCollect", values: &[(0, Setup("HIOQ")), (2, Lit(1)), (4, Lit(5000))], sizes: &[(1, 16), (3, 4)], before: "RESULT", ..H },
    // The bus calls, on the link the set-up opened.
    Hint { name: "WrpBusOpen", sizes: &[(0, 4)], ..H },
    Hint { name: "WrpBusRequestName", values: &[(0, Setup("HBUS"))], strings: &[(1, "org.warpine.Places%c")], ..H },
    Hint { name: "WrpBusReleaseName", values: &[(0, Setup("HBUS"))], strings: &[(1, "org.warpine.Nobody")], ..H },
    Hint { name: "WrpBusSubscribe", values: &[(0, Setup("HBUS"))], strings: &[(1, ""), (2, "org.warpine.Places"), (3, "Changed")], ..H },
    Hint { name: "WrpBusUnsubscribe", values: &[(0, Setup("HBUS"))], strings: &[(1, ""), (2, "org.warpine.Places"), (3, "Changed")], ..H },
    Hint { name: "WrpBusCall", skip: Some("a call to a name nobody owns waits for its provider; bus_test makes calls"), ..H },
    // An any of no type: read where it is, then refused.
    Hint { name: "WrpBusEmit", values: &[(0, Setup("HBUS"))], strings: &[(1, "/org/warpine/Places"), (2, "org.warpine.Places"), (3, "Changed")],
           sizes: &[(4, 16)], ..H },
    Hint { name: "WrpBusEmitTo", values: &[(0, Setup("HBUS"))],
           strings: &[(1, "org.warpine.Nobody"), (2, "/org/warpine/Places"), (3, "org.warpine.Places"), (4, "Changed")], sizes: &[(5, 16)], ..H },
    Hint { name: "WrpBusGetMessage", values: &[(0, Setup("HBUS")), (3, Lit(1))], sizes: &[(1, 1292), (2, 16)], pokes: &[(1, 0, Lit(1292))], ..H },
    Hint { name: "WrpBusReply", values: &[(0, Setup("HBUS"))], sizes: &[(2, 16)], ..H },
    Hint { name: "WrpBusReplyError", values: &[(0, Setup("HBUS"))], strings: &[(2, "org.warpine.Error"), (3, "text")], ..H },
    Hint { name: "WrpBusFreeAny", sizes: &[(0, 16)], ..H },
    Hint { name: "WrpBusQueryCallerAccess", values: &[(0, Setup("HBUS"))], strings: &[(2, "C:\\NOBODY.TXT")], sizes: &[(3, 4)], ..H },
    // Round twenty-seven (ADR-0213 stage 6): the calls with structures
    // laid out otherwise in a WE program, and the last ones sized.
    Hint { name: "WinGetMsg", skip: Some("it waits for a message"), ..H },
    Hint { name: "WinGetDlgMsg", skip: Some("it waits for a message"), ..H },
    Hint { name: "WinPeekMsg", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "WinDispatchMsg", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "WinQueryClassInfo", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "WinTranslateAccel", skip: Some("its QMSG is converted as WinPeekMsg's, which we_pm_test makes past 4 GB"), ..H },
    Hint { name: "WinCallMsgFilter", skip: Some("its QMSG is converted as WinDispatchMsg's, which we_pm_test makes past 4 GB"), ..H },
    Hint { name: "DevOpenDC", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "GpiPolygons", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "WinSetFileIcon", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "PrfQueryProfile", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "SplQmOpen", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "WinCreateHelpInstance", skip: Some("its structure is laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "PrfReset", skip: Some("it changes the session's profiles; its structure is laid out by the program: a unit test makes it past 4 GB (a_structures_pointers_may_name_memory_in_the_area)"), ..H },
    Hint { name: "PrfAddProgram", skip: Some("it changes the program list; its structure is laid out by the program: a unit test makes it past 4 GB (a_structures_pointers_may_name_memory_in_the_area)"), ..H },
    Hint { name: "PrfChangeProgram", skip: Some("it changes the program list; its structure is laid out by the program: a unit test makes it past 4 GB (a_structures_pointers_may_name_memory_in_the_area)"), ..H },
    Hint { name: "WinStartApp", skip: Some("it starts a program"), ..H },
    Hint { name: "PrfQueryDefinition", skip: Some("its buffer holds its own addresses, which differ by place"), ..H },
    Hint { name: "PrfQueryProgramTitles", skip: Some("its buffer holds its own addresses, which differ by place"), ..H },
    Hint { name: "WinCreateHelpTable", skip: Some("it needs a help instance; a unit test reads a table past 4 GB (a_help_table_past_4_gb_is_read_where_it_is)"), ..H },
    Hint { name: "WinDefFontDlgProc", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinDefFileDlgProc", skip: Some("its message parameters are pointers only by the message: we_pm_controls holds them"), ..H },
    Hint { name: "WinFreeFileDlgList", skip: Some("its structure is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgFreeDragtransfer", skip: Some("its structure is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgPostTransferMsg", skip: Some("its structure is memory Warpine gives, at one place"), ..H },
    // Round twenty-nine: the calls that left `PARTLY`.
    Hint { name: "DrgSendTransferMsg", skip: Some("its message parameters are a DRAGTRANSFER of Warpine's and flags, values by decision"), ..H },
    Hint { name: "WinCreateWindow", skip: Some("13 arguments: we_pm_test makes it with its control data and presentation parameters past 4 GB"), ..H },
    Hint { name: "WinFileDlg", skip: Some("a dialog runs, its structure laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "WinFontDlg", skip: Some("a dialog runs, its structure laid out by the program: we_pm_test makes it past 4 GB"), ..H },
    Hint { name: "DrgDrag", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgLazyDrag", skip: Some("a DRAGINFO is memory Warpine gives, at one place"), ..H },
    Hint { name: "DrgDragFiles", skip: Some("it starts a drag, which waits for the user"), ..H },
    Hint { name: "DevPostDeviceModes", values: &[(5, Lit(DPDM_QUERYJOBPROP))], strings: &[(2, "PDF"), (3, "")], sizes: &[(1, 48)], ..H },
    Hint { name: "SplQueryDevice", values: &[(2, Lit(0)), (4, Lit(64))], strings: &[(0, ""), (1, "PDF")], sizes: &[(3, 64)], ..H },
    Hint { name: "SplQueryQueue", values: &[(2, Lit(3)), (4, Lit(0))], strings: &[(0, ""), (1, "PDF")], sizes: &[(3, 64)], ..H },
    Hint { name: "SplEnumDevice", values: &[(1, Lit(0)), (3, Lit(64))], strings: &[(0, "")], sizes: &[(2, 64), (7, 8)], ..H },
    Hint { name: "SplEnumQueue", values: &[(1, Lit(3)), (3, Lit(0))], strings: &[(0, "")], sizes: &[(2, 64), (7, 8)], ..H },
    Hint { name: "SplEnumDriver", values: &[(1, Lit(0)), (3, Lit(64))], strings: &[(0, "")], sizes: &[(2, 64), (7, 8)], ..H },
    Hint { name: "SplEnumQueueProcessor", values: &[(1, Lit(0)), (3, Lit(64))], strings: &[(0, "")], sizes: &[(2, 64), (7, 8)], ..H },
    Hint { name: "SplEnumPort", values: &[(1, Lit(0)), (3, Lit(64))], strings: &[(0, "")], sizes: &[(2, 64), (7, 8)], ..H },
    Hint { name: "SplEnumPrinter", values: &[(2, Lit(1)), (4, Lit(0))], strings: &[(0, "")], sizes: &[(3, 16), (8, 8)], ..H },
    Hint { name: "WrpRegisterUnwindTables", sizes: &[(0, 8)], ..H },
    Hint { name: "WrpDeregisterUnwindTables", sizes: &[(0, 8)], ..H },
    Hint { name: "WrpQueryUnwindTables", sizes: &[(0, 8)], ..H },
];

/// The modules whose calls the sample makes without a PM desktop.
const DOS_MODULES: &[&str] = &["DOSCALLS", "QUECALLS", "NLS", "MSG", "UCONV", "VIOCALLS", "KBDCALLS", "MOUCALLS"];

/// VIO, KBD and MOU: Pascal calls, made through their reversed imports.
const SUBSYSTEM_MODULES: &[&str] = &["VIOCALLS", "KBDCALLS", "MOUCALLS"];

/// The rows the sample makes: every one whose call takes its memory
/// anywhere.
fn listed() -> impl Iterator<Item = &'static WeCall> {
    // SOM's calls are not made one by one: most act on the runtime's
    // classes and objects, and an argument that is none ends the program
    // (SOMError). Their one mechanism (a stand-in for a pointer into the
    // area, `we_alias.rs`) is tested by the SOM samples, run with their
    // memory from the area first (`we_samples_with_memory_from_the_area_first`).
    WE_CALLS.iter().filter(|c| reach(c) == Reach::Whole && c.module != "SOM")
}

fn hint(name: &str) -> Hint {
    HINTS.iter().find(|h| h.name == name).copied().unwrap_or(Hint { name: "", ..H })
}

fn value(v: V) -> String {
    match v {
        Lit(n) => format!("VALUE(0x{n:X})"),
        Setup(s) => format!("SETUP(S_{s})"),
        Place(..) => unreachable!("`entry` refuses it"),
    }
}

/// One call's entry, or why it cannot be written.
fn entry(c: &WeCall, h: &Hint) -> Result<String, String> {
    if c.args > MAX_PLACE_ARGS { return Err(format!("{} arguments, past the sample's {MAX_PLACE_ARGS}", c.args)); }
    if h.pokes.len() > MAX_POKES { return Err(format!("{} words, past the sample's {MAX_POKES}", h.pokes.len())); }
    let mut args: Vec<Option<String>> = vec![None; usize::from(c.args)];
    let flag = |i: u8| if h.volatile.contains(&i) { "AF_VOLATILE" } else { "0" };
    let size_of = |i: u8, row: u32| -> Result<u16, String> {
        let n = h.sizes.iter().find(|s| s.0 == i).map_or(row, |s| u32::from(s.1));
        u16::try_from(n).ok().filter(|n| (1..=MAX_DATA).contains(n)).ok_or(format!("argument {i}: {n} bytes"))
    };
    let lit = |i: u8| h.values.iter().find(|v| v.0 == i).map(|v| v.1);
    let mut set = |i: u8, text: String| -> Result<(), String> {
        let slot = args.get_mut(usize::from(i)).ok_or(format!("argument {i} of {}", c.args))?;
        if slot.is_some() { return Err(format!("argument {i} is given twice")); }
        *slot = Some(text);
        Ok(())
    };
    for &(i, v) in h.values {
        if matches!(v, Place(..)) { return Err(format!("argument {i}: a pointer to a place is for a word in data")); }
        set(i, value(v))?;
    }
    for &(i, of, at) in h.inside {
        // Into another argument's string, or into its data when the
        // hint sizes it (a block of a pool, round twenty).
        let room = match h.strings.iter().find(|s| s.0 == of) {
            Some(text) if c.strings & (1 << i) != 0 => text.1.len(),
            Some(_) => return Err(format!("argument {i} is no string inside argument {of}'s")),
            None => usize::from(h.sizes.iter().find(|s| s.0 == of).ok_or(format!("argument {i} points into argument {of}, which has no text"))?.1),
        };
        if usize::from(at) > room { return Err(format!("argument {i} is no string inside argument {of}'s")); }
        set(i, format!("INSIDE({of}, {at})"))?;
    }
    for i in 0..c.args {
        // A string by its row's mark, or by the hint's text (a `PSZ` a
        // native call reads, `pvFile` when it is a path).
        let hinted = h.strings.iter().any(|s| s.0 == i) && (c.pointers | c.null_only) & (1 << i) != 0;
        if (c.strings & (1 << i) == 0 && !hinted) || h.inside.iter().any(|n| n.0 == i) { continue; }
        let text = h.strings.iter().find(|s| s.0 == i).map_or(DEFAULT_STRING, |s| s.1);
        let per_place = if text.contains("%c") { "AF_PER_PLACE" } else { "0" };
        set(i, format!("STRING({:?}, {per_place})", text))?;
    }
    for &(i, len, _) in c.buffers {
        let n = size_of(i, u32::from(DEFAULT_BUFFER))?;
        set(i, format!("DATA({n}, {})", flag(i)))?;
        if lit(len).is_none() { set(len, format!("VALUE({n})"))?; }
    }
    for &(i, n, _) in c.fixed { set(i, format!("DATA({}, {})", size_of(i, n)?, flag(i)))?; }
    for i in 0..c.args {
        let bit = 1u16 << i;
        if args[usize::from(i)].is_some() { continue; }
        let text = if c.pointers & c.pointer_outs & bit != 0 {
            // A pointer's place: 8 bytes.
            format!("DATA(8, {})", flag(i))
        } else if c.pointers & bit != 0 || (c.null_only & bit != 0 && h.sizes.iter().any(|s| s.0 == i)) {
            // (A structure the row left NULL only, which a native call
            // reads where it is: by the hint's size.)
            let n = h.sizes.iter().find(|s| s.0 == i).ok_or(format!("argument {i} is a pointer its row does not size: give the hint a size"))?.1;
            format!("DATA({}, {})", size_of(i, u32::from(n))?, flag(i))
        } else if (c.null_only | c.mparams) & bit != 0 {
            return Err(format!("argument {i} is no plain pointer"));
        } else {
            "VALUE(0)".to_string()
        };
        args[usize::from(i)] = Some(text);
    }
    let room = |i: u8| args.get(usize::from(i)).and_then(|a| a.as_deref()).and_then(|a| a.strip_prefix("DATA("))
        .and_then(|a| a.split(',').next()).and_then(|n| n.parse::<u16>().ok());
    for &(i, at, v) in h.pokes {
        let n = room(i).ok_or(format!("a word for argument {i}, which has no data"))?;
        let width = if matches!(v, Place(..)) { 8 } else { 4 };
        if at.checked_add(width).is_none_or(|end| end > n) { return Err(format!("a word past argument {i}'s {n} bytes")); }
        if let Place(of, to) = v && room(of).is_none_or(|n| to >= n) { return Err(format!("a pointer past argument {of}'s data")); }
    }
    let result = match (h.result, c.result) {
        (Res::Into(i), WeResult::Pointer) => format!("R_INTO + {i}"),
        (Res::Into(_), _) => return Err("its result is no pointer".into()),
        (_, WeResult::Pointer) => return Err("a pointer result needs the argument it points into".into()),
        (Res::Volatile, _) => "R_VOLATILE".to_string(),
        (Res::Same, _) => "R_SAME".to_string(),
    };
    let pokes: Vec<String> = h.pokes.iter().map(|&(i, at, v)| match v {
        Lit(n) => format!("{{ {i}, {at}, 0, 0x{n:X} }}"),
        Setup(s) => format!("{{ {i}, {at}, 1, S_{s} }}"),
        Place(of, to) => format!("{{ {i}, {at}, 2, IN_PLACE({of}, {to}) }}"),
    }).collect();
    let args: Vec<String> = args.into_iter().map(|a| a.expect("every argument was given")).collect();
    // A subsystem call's row is its reversed import's (`os2/sub.h`).
    let import = if SUBSYSTEM_MODULES.contains(&c.module) { "_os2p_" } else { "" };
    Ok(format!("    {{ \"{name}\", F({import}{name}), {argc}, {pm}, B_{before}, {result}, {{ {args} }}, {n}, {{ {pokes} }} }},\n",
               name = c.name, argc = c.args, pm = u8::from(!DOS_MODULES.contains(&c.module)), before = h.before,
               args = args.join(", "), n = pokes.len(), pokes = if pokes.is_empty() { "{ 0, 0, 0, 0 }".to_string() } else { pokes.join(", ") }))
}

/// The table's text, and how many calls it makes and leaves out.
fn render() -> Result<(String, usize, usize), String> {
    let mut out = String::from(
        "/* SPDX-License-Identifier: GPL-3.0-or-later */\n\
         /* Generated from WE_CALLS by src/loader/we_places.rs: do not edit.\n\
         \x20  WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places rewrites it.\n\
         \x20  Each call a WE program can make with its memory anywhere, as\n\
         \x20  we_places.c makes it at three places. */\n");
    let (mut made, mut skipped) = (0, 0);
    // Every call that cannot be written, not the first alone.
    let mut wrong = Vec::new();
    for c in listed() {
        let h = hint(c.name);
        match h.skip {
            Some(why) => { skipped += 1; writeln!(out, "    /* {}: not made, {why}. */", c.name).expect("a string"); }
            None => match entry(c, &h) {
                Ok(text) => { made += 1; out += &text; }
                Err(e) => wrong.push(format!("{}.{}: {e}", c.module, c.name)),
            },
        }
    }
    if !wrong.is_empty() { return Err(wrong.join("\n")); }
    Ok((out, made, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(CALLS_INC)
    }

    /// The sample's table is what the rows and the hints give: a call
    /// that takes its memory anywhere is in it, or left out with a reason.
    #[test]
    fn the_three_place_table_is_the_rows() {
        let (text, made, skipped) = render().unwrap_or_else(|e| panic!("the three-place table: {e}"));
        if std::env::var_os("WARPINE_UPDATE_PLACES").is_some() {
            std::fs::write(path(), &text).expect("write the table");
        }
        let on_disk = std::fs::read_to_string(path()).unwrap_or_default();
        assert!(on_disk == text, "{CALLS_INC} is stale: WARPINE_UPDATE_PLACES=1 cargo test --bin warpine we_places");
        // Every call counted `Whole`, made or left out by name.
        assert_eq!(made + skipped, listed().count());
        assert_eq!(skipped, HINTS.iter().filter(|h| h.skip.is_some()).count());
    }

    /// A hint names a listed call, once: a stale one would say nothing.
    #[test]
    fn every_hint_is_a_listed_calls() {
        for (i, h) in HINTS.iter().enumerate() {
            assert!(listed().any(|c| c.name == h.name), "{}: not a call that takes its memory anywhere", h.name);
            assert!(!HINTS[..i].iter().any(|o| o.name == h.name), "{}: twice", h.name);
        }
    }

    /// What cannot be written is refused, not written wrong.
    #[test]
    fn a_row_the_sample_cannot_make_is_refused() {
        let row = WE_CALLS.iter().find(|c| c.name == "DosRead").expect("DosRead");
        let e = entry(row, &H).expect_err("its buffer has no mark");
        assert!(e.contains("argument 1 is a pointer its row does not size"), "{e}");
        let twice = Hint { values: &[(1, Lit(1))], sizes: &[(1, 16)], ..H };
        assert!(entry(row, &Hint { sizes: &[(1, 16)], ..H }).is_ok());
        assert!(entry(row, &twice).is_ok(), "a value given for a pointer is the hint's choice");
        let past = Hint { sizes: &[(1, 16)], pokes: &[(1, 14, Lit(0))], ..H };
        assert!(entry(row, &past).expect_err("a word past the data").contains("past argument 1's 16 bytes"));
        let no_room = Hint { sizes: &[(1, 16)], pokes: &[(1, 12, Place(1, 0))], ..H };
        assert!(entry(row, &no_room).expect_err("a pointer takes 8 bytes").contains("past argument 1's 16 bytes"));
        let nowhere = Hint { sizes: &[(1, 16)], pokes: &[(1, 8, Place(1, 16))], ..H };
        assert!(entry(row, &nowhere).expect_err("it points past the data").contains("past argument 1's data"));
        assert!(entry(row, &Hint { sizes: &[(1, 16)], values: &[(0, Place(1, 0))], ..H }).is_err(), "no value of an argument");
        let big = Hint { sizes: &[(1, MAX_DATA + 1)], ..H };
        assert!(entry(row, &big).is_err(), "data past a slot's half");
        let prev = WE_CALLS.iter().find(|c| c.name == "WinPrevChar").expect("WinPrevChar");
        let past_text = Hint { strings: &[(3, "abc")], inside: &[(4, 3, 9)], result: Into(3), ..H };
        assert!(entry(prev, &past_text).is_err(), "a pointer past its string");
        assert!(entry(prev, &Hint { strings: &[(3, "abc"), (4, "c")], ..H }).is_err(), "a pointer result with nothing to point into");
    }
}
