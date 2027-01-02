// SPDX-License-Identifier: GPL-3.0-or-later
//
//! PMDRAG: direct manipulation (drag and drop) within a process (IBM *PM
//! Programming Reference*, "Direct Manipulation Functions" and the `DM_*`
//! messages; structures and constants from `<pmstddlg.h>`
//! `INCL_WINSTDDRAG`).
//!
//! - **Data:** `DRAGINFO` / `DRAGITEM` / `DRAGTRANSFER` blocks in guest
//!   memory, registered by address ([`DragTable`]); string handles
//!   ([`StrHandles`]); the type and rendering-mechanism-and-format (RMF)
//!   matching of the `DrgVerify*` / `DrgQuery*` calls.
//! - **The drag** (ADR-0045): `DrgDrag` is synchronous. Pressing button 2
//!   and moving the pointer posts `WM_BEGINDRAG` to the window under the
//!   press (the GUI thread, `sdl_renderer.rs`); from then on the GUI
//!   thread feeds pointer moves, button releases and Esc into
//!   [`DragFeed`] instead of routing them. `DrgDrag` waits on the feed
//!   and, for each move, sends `DM_DRAGLEAVE` to the window it left and
//!   `DM_DRAGOVER` to the window under the pointer through call chains
//!   (ADR-0026, continued with `ChainEnd::Next` as in ADR-0044); on the
//!   release it sends `DM_DROP` when the last reply was `DOR_DROP` and
//!   returns the target, else `DM_DRAGLEAVE` and NULLHANDLE.
//! - **Containers** answer as targets through their owner (`CN_DRAGOVER`,
//!   `CN_DRAGLEAVE`, `CN_DROP` with a `CNRDRAGINFO`) and start drags with
//!   `CN_INITDRAG` (`pm_container.rs`).
//!
//! - **Between programs** (ADR-0057): on the session's desktop the window
//!   under the pointer may be another program's. The server names the
//!   frame on top there (`WinCall::FrameAt`), that program the window in
//!   it (`DragTarget`), and the `DM_*` messages go to it as `Drag` calls,
//!   run by the window's thread like a sent message and waited for while
//!   the dragging thread runs the messages sent to it. The `DRAGINFO` and
//!   `DRAGTRANSFER` blocks are then in the session's shared arena
//!   (ADR-0049), given to the target's process, and string handles are
//!   the session's, kept by the desktop server.
//!
//! Messages for another thread's window of this process are made on the
//! dragging thread.
//!
//! - **Files** (ADR-0068): `DrgDragFiles` builds a `DRAGINFO` of
//!   `<DRM_OS2FILE,DRF_UNKNOWN>` items, one per file (container = its
//!   directory, source name = its name), and drags it as `DrgDrag` does.
//!   Host files dropped on the desktop (SDL drop events, or `drop` in a
//!   script) become the same kind of `DRAGINFO`, built on the thread of the
//!   window under the pointer as a [`SentKind::HostDrop`]: `DM_DRAGOVER`,
//!   then `DM_DROP` when it answers `DOR_DROP`, else `DM_DRAGLEAVE`. Only
//!   files inside the process's drives are named; others are left out.
//! - **Drop help**: F1 during a drag ends it as Esc does (`DM_DRAGLEAVE`,
//!   NULLHANDLE) and posts the window under the pointer `DM_DROPHELP`
//!   afterwards ([`Loader::post_drop_help`]); a container or value set
//!   tells its owner `CN_DROPHELP` / `VN_DROPHELP`; the `DRAGINFO` is held
//!   for both the source and the target ([`DragTable`]'s `help_holds`).
//! - **How it looks** over a target is that target's to say
//!   (`DrgSetDragPointer`, `DrgSetDragImage`; [`TargetLook`]), in this
//!   program or in another (`WinCall::DragLook`), until the pointer leaves
//!   it: then the look `DrgDrag` was given is back.
//! - **The operation**: Ctrl, Shift and Ctrl+Shift held during a drag make
//!   `usOperation` `DO_COPY`, `DO_MOVE` and `DO_LINK` (the CUA keys;
//!   [`operation_for`]), and a change of them sends `DM_DRAGOVER` again.
//!   Without them it is what the source put there, `DO_DEFAULT` at first.
//!
//! [`SentKind::HostDrop`]: super::pm_remote::SentKind::HostDrop

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::constants::*;
use super::pm_dragfiles::LostConversation;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::pm_printdest::carries_print_dest;
use super::pm_types::WindowManager;
use super::shared_arena::in_arena;
use super::{ApiResult, Loader, MutexExt};
use crate::desktop::client::{CallState, CallWaker};
use crate::desktop::proto::{WinCall, WinReply, DRAG_LOOK_ACCEPTED, DRAG_LOOK_POINTER, DRAG_LOOK_REFUSED, MAX_GIVEN_STRINGS, MAX_STR_TEXT,
    SERVER_ADDRESS};
use crate::gui::pointer::PointerShape;

// The DRAGINFO / DRAGITEM layout and its decoders are pm_structs' (fuzzed).
pub use super::pm_structs::{DI_CB_DRAGINFO, DI_CB_DRAGITEM, DI_OPERATION, DI_HWND_SOURCE, DI_X_DROP, DI_Y_DROP,
    DI_CDITEM, DRAGINFO_SIZE, DIT_CX_OFFSET, DIT_CY_OFFSET, DIT_HWND_ITEM, DIT_ITEM_ID, DIT_TYPE, DIT_RMF, DIT_CONTAINER, DIT_SOURCE, DIT_TARGET,
    DIT_FS_CONTROL, DIT_FS_SUPPORTED_OPS, DRAGITEM_SIZE, MAX_DRAG_ITEMS, DragInfoHeader, DragItem};
/// `DRAGTRANSFER` size.
pub const DRAGTRANSFER_SIZE: u32 = 28;
/// A WE program's `DRAGTRANSFER` (`os2/pmdrag.h` at 64 bits: `pditem` 8
/// bytes at 8, the rest after it; measured with clang, round nine W4).
pub const DRAGTRANSFER_SIZE_WE: u32 = 32;

/// Most string handles a process holds (Warpine's bound).
pub const MAX_STR_HANDLES: usize = 65536;
/// Longest string a handle holds, in bytes.
pub const MAX_STR_LEN: usize = 4096;
/// Most `DRAGTRANSFER`s one `DrgAllocDragtransfer` makes.
pub const MAX_DRAG_TRANSFERS: u32 = 4096;

pub const DO_DEFAULT: u16 = 0xBFFE;
pub const DO_COPY: u16 = 0x0010;
pub const DO_MOVE: u16 = 0x0020;
pub const DO_LINK: u16 = 0x0018;
pub const DO_COPYABLE: u16 = 0x0001;
pub const DO_MOVEABLE: u16 = 0x0002;
/// `DRAGITEM.fsControl`: the item is a container (a directory).
pub const DC_CONTAINER: u16 = 0x0008;
/// `DRT_UNKNOWN`, the type of a file of no known type.
pub const DRT_UNKNOWN: &[u8] = b"Unknown";
/// The rendering mechanism and format of a file item.
pub const RMF_OS2FILE: &[u8] = b"<DRM_OS2FILE,DRF_UNKNOWN>";
/// What a file item supports: copy and move (unverified; a host file can
/// be copied or moved by the program that takes it).
pub const FILE_OPS: u16 = DO_COPYABLE | DO_MOVEABLE;
/// Most host drops waiting for their window's thread (Warpine's bound).
pub const MAX_HOST_DROPS: usize = 8;

/// F1 during a drag: help for dropping there, posted to the target as the
/// drag is cancelled (mp1 the `DRAGINFO`).
pub const DM_DROPHELP: u32 = 0x032c;
pub const DM_DROP: u32 = 0x032f;
pub const DM_DRAGOVER: u32 = 0x032e;
pub const DM_DRAGLEAVE: u32 = 0x032d;
pub const DM_RENDER: u32 = 0x0329;
pub const DM_RENDERCOMPLETE: u32 = 0x0328;
/// The source's chance to prepare before `DM_RENDER`; mp1 a
/// `DRAGTRANSFER` (Open Watcom's `os2/pmstddlg.h`, round nine follow-ups).
pub const DM_RENDERPREPARE: u32 = 0x0327;
pub const WM_BEGINDRAG: u32 = 0x0420;
pub const WM_ENDDRAG: u32 = 0x0421;

pub const DOR_NODROP: u32 = 0x0000;
pub const DOR_DROP: u32 = 0x0001;
pub const DOR_NEVERDROP: u32 = 0x0003;
pub const DOR_NODROPOP: u32 = 0x0002;
/// The messages `DrgAcceptDroppedFiles` sends (`<pmstddlg.h>`).
pub const DM_ENDCONVERSATION: u32 = 0x032b;
pub const DM_DRAGFILECOMPLETE: u32 = 0x0326;
/// To a window of `DrgAcceptDroppedFiles`: put on or take away the target
/// emphasis (mp1 the pointer in window coordinates, mp2 TRUE or FALSE).
pub const DM_EMPHASIZETARGET: u32 = 0x0325;
/// To the source of a drag after each `DM_DRAGOVER`: mp2 the target's reply.
pub const DM_DRAGOVERNOTIFY: u32 = 0x0321;
pub const DM_DRAGERROR: u32 = 0x0324;
/// `DM_DRAGERROR`'s answers (`<pmstddlg.h>`): any other value is the HSTR
/// of a new name to retry with.
pub const DME_IGNOREABORT: u32 = 1;
pub const DME_IGNORECONTINUE: u32 = 2;
pub const DME_REPLACE: u32 = 3;
pub const DME_RETRY: u32 = 4;
/// The most times one dropped file is tried again (Warpine's bound, so a
/// window answering `DME_RETRY` for ever cannot hang the drop).
pub const MAX_DROP_RETRIES: u32 = 16;

/// How a dropped file that failed is tried again (`DM_DRAGERROR`'s answer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropRetry {
    /// `DME_RETRY`: as before.
    Again,
    /// `DME_REPLACE`: the file at the destination deleted first.
    Replace,
    /// A new name (the answer's HSTR) for the target.
    Name(String),
}
pub const DMFL_TARGETSUCCESSFUL: u32 = 0x0001;
pub const DMFL_TARGETFAIL: u32 = 0x0002;
pub const DF_MOVE: u32 = 0x0001;
pub const DF_SUCCESSFUL: u32 = 0x0004;
pub const DFF_MOVE: u32 = 1;
pub const DFF_COPY: u32 = 2;

/// What a window `DrgAcceptDroppedFiles` named accepts (PM Reference):
/// files (`<DRM_OS2FILE,DRF_UNKNOWN>`) of the listed types (`None`: any),
/// placed in `path` (`None`: the current directory), by `op` unless the
/// drag asks for another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptFiles {
    pub path: Option<String>,
    pub types: Option<String>,
    pub op: u16,
}

pub const DGS_DRAGINPROGRESS: u32 = 0x0001;
pub const VK_ENDDRAG: u32 = 0x38;

pub const PMERR_NOT_DRAGGING: u32 = 0x1f00;
pub const PMERR_ALREADY_DRAGGING: u32 = 0x1f01;
pub const PMERR_SOURCE_SAME_AS_TARGET: u32 = 0x1502;

/// `DRAGTRANSFER.fsReply` offset, and a WE program's.
const DT_FS_REPLY: u32 = 26;
const DT_FS_REPLY_WE: u32 = 30;

/// Where a `DRAGTRANSFER`'s fields lie at one width (`cb` at 0,
/// `hwndClient` at 4 and `pditem` at 8 at both; round nine W4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TransferLayout {
    size: u32,
    /// `pditem` 8 bytes wide (a WE program's).
    pditem_wide: bool,
    rmf: u32,
    render_to: u32,
    target_info: u32,
    operation: u32,
    reply: u32,
}

const DT_HWND_CLIENT: u32 = 4;
const DT_PDITEM: u32 = 8;
const TRANSFER_32: TransferLayout = TransferLayout { size: DRAGTRANSFER_SIZE, pditem_wide: false, rmf: 12, render_to: 16,
                                                     target_info: 20, operation: 24, reply: DT_FS_REPLY };
const TRANSFER_WE: TransferLayout = TransferLayout { size: DRAGTRANSFER_SIZE_WE, pditem_wide: true, rmf: 16, render_to: 20,
                                                     target_info: 24, operation: 28, reply: DT_FS_REPLY_WE };

/// A `DRAGTRANSFER`'s fields but its `cb`, as either width holds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct TransferRecord {
    pub hwnd_client: u32,
    pub pditem: u32,
    pub rmf: u32,
    pub render_to: u32,
    target_info: u32,
    pub operation: u16,
    pub reply: u16,
}

/// A `DRAGTRANSFER` array of the other width that another program gave
/// this one, and the copy at this program's width its window procedures
/// see in its place (round nine follow-ups): what they change there is
/// written back before the program answers, passes the record on or frees
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransferMirror {
    /// The array's start in the session's arena.
    pub original: u32,
    /// Its records.
    pub n: u32,
}

/// Most such copies a process keeps (Warpine's bound); past it the oldest
/// is written back and let go.
const MAX_TRANSFER_MIRRORS: usize = 16;

/// The rendering messages whose mp1 is a `DRAGTRANSFER`.
fn carries_transfer(msg: u32) -> bool {
    matches!(msg, DM_RENDERPREPARE | DM_RENDER | DM_RENDERCOMPLETE)
}
/// The button that ends a `VK_ENDDRAG` drag: the drag button, button 2
/// (unverified: `SV_BEGINDRAG`'s default is not documented).
pub const DRAG_BUTTON: u8 = 2;
/// Pels the pointer moves with the drag button held before `WM_BEGINDRAG`
/// (Warpine's choice).
pub const DRAG_THRESHOLD: i32 = 4;
/// Most `DRAGINFO`s a process holds at once (Warpine's bound).
pub const MAX_DRAG_INFOS: usize = 1024;
/// How long `DrgDrag` waits for input before checking whether the call
/// should stop.
const FEED_WAIT: std::time::Duration = std::time::Duration::from_millis(100);
/// The flags of drag blocks in the session's shared arena: giveable, as
/// `DrgAllocDraginfo`'s are in PM.
const DRAG_SHARED_FLAGS: u32 = PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_GIVEABLE;

/// String handles (`HSTR`): an application's strings kept by the system,
/// reference counted — adding a string held already returns its handle
/// again (unverified).
#[derive(Debug, Default)]
pub struct StrHandles {
    strings: HashMap<u32, (Vec<u8>, u32)>,
    by_text: HashMap<Vec<u8>, u32>,
    next: u32,
}

impl StrHandles {
    /// The handle of `text` (a new one, or a held one with its count up);
    /// `None` when the table is full or the text too long.
    pub fn add(&mut self, text: &[u8]) -> Option<u32> {
        if text.len() > MAX_STR_LEN { return None; }
        if let Some(&h) = self.by_text.get(text) {
            if let Some(e) = self.strings.get_mut(&h) { e.1 = e.1.saturating_add(1); }
            return Some(h);
        }
        if self.strings.len() >= MAX_STR_HANDLES { return None; }
        let h = loop {
            self.next = self.next.wrapping_add(1).max(1);
            if !self.strings.contains_key(&self.next) { break self.next; }
        };
        self.strings.insert(h, (text.to_vec(), 1));
        self.by_text.insert(text.to_vec(), h);
        Some(h)
    }

    pub fn get(&self, h: u32) -> Option<&[u8]> {
        self.strings.get(&h).map(|e| e.0.as_slice())
    }

    /// Drop one reference to `h`; FALSE when it is no handle.
    pub fn delete(&mut self, h: u32) -> bool {
        let Some(e) = self.strings.get_mut(&h) else { return false };
        e.1 -= 1;
        if e.1 == 0 {
            let (text, _) = self.strings.remove(&h).expect("looked up above");
            self.by_text.remove(&text);
        }
        true
    }

    /// The number given out last, and every handle with its count and text
    /// (a desktop server's record, ADR-0224).
    pub fn all(&self) -> (u32, Vec<(u32, u32, Vec<u8>)>) {
        let mut v: Vec<_> = self.strings.iter().map(|(&h, (t, n))| (h, *n, t.clone())).collect();
        v.sort_unstable_by_key(|s| s.0);
        (self.next, v)
    }

    /// The table [`Self::all`] told of.
    #[cfg(test)]
    pub fn count(&self) -> usize { self.strings.len() }

    pub fn restored(next: u32, strings: &[(u32, u32, Vec<u8>)]) -> StrHandles {
        StrHandles { next, strings: strings.iter().map(|(h, n, t)| (*h, (t.clone(), *n))).collect(),
                     by_text: strings.iter().map(|(h, _, t)| (t.clone(), *h)).collect() }
    }

    pub fn len(&self) -> usize { self.strings.len() }
    pub fn is_empty(&self) -> bool { self.strings.is_empty() }
}

/// The types of an item's `hstrType`: comma-separated, the first one the
/// true type; spaces around them are ignored.
pub fn types(s: &str) -> Vec<&str> {
    s.split(',').map(str::trim).filter(|t| !t.is_empty()).collect()
}

/// The (mechanism, format) pairs of a rendering-mechanism-and-format
/// string, in order: `<mech,fmt>` pairs and `(m1,m2)x(f1,f2)` cross
/// products, separated by commas. The first pair is the native RMF.
/// Malformed parts are skipped; at most `MAX_PAIRS` pairs.
pub fn rmf_pairs(s: &str) -> Vec<(String, String)> {
    const MAX_PAIRS: usize = 1024;
    let mut out = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() && out.len() < MAX_PAIRS {
        if let Some(r) = rest.strip_prefix('<') {
            let Some(end) = r.find('>') else { break };
            if let Some((m, f)) = r[..end].split_once(',') {
                out.push((m.trim().to_string(), f.trim().to_string()));
            }
            rest = &r[end + 1..];
        } else if let Some(r) = rest.strip_prefix('(') {
            let Some(end) = r.find(')') else { break };
            let mechs: Vec<&str> = r[..end].split(',').map(str::trim).filter(|m| !m.is_empty()).collect();
            let after = r[end + 1..].trim_start();
            let Some(after) = after.strip_prefix(['x', 'X']).map(str::trim_start) else { break };
            let Some(after) = after.strip_prefix('(') else { break };
            let Some(fend) = after.find(')') else { break };
            let fmts: Vec<&str> = after[..fend].split(',').map(str::trim).filter(|f| !f.is_empty()).collect();
            for m in &mechs {
                for f in &fmts {
                    if out.len() < MAX_PAIRS { out.push((m.to_string(), f.to_string())); }
                }
            }
            rest = &after[fend + 1..];
        } else {
            // Skip a stray character (the commas between parts).
            let mut chars = rest.chars();
            chars.next();
            rest = chars.as_str();
        }
        rest = rest.trim_start().trim_start_matches(',').trim_start();
    }
    out
}

/// Whether `pairs` hold mechanism `mech` with format `fmt` (`None`: any).
pub fn rmf_has(pairs: &[(String, String)], mech: Option<&str>, fmt: Option<&str>) -> bool {
    pairs.iter().any(|(m, f)| mech.is_none_or(|x| x == m) && fmt.is_none_or(|x| x == f))
}

/// The native RMF of `pairs` as `<mech,fmt>`.
pub fn native_rmf(pairs: &[(String, String)]) -> Option<String> {
    pairs.first().map(|(m, f)| format!("<{m},{f}>"))
}

/// A `DRAGINFO` the process allocated: its item count and whether the
/// current drag uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragInfoBlock {
    pub items: u32,
}

/// A running drag (`DrgDrag`): the source window and `DRAGINFO`, the
/// button whose release drops, the window under the pointer with its last
/// `dir` and `name` as one OS/2 path (`dir` with or without its `\\`).
pub fn join_dir(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() }
    else if dir.ends_with('\\') || dir.ends_with('/') { format!("{dir}{name}") }
    else { format!("{dir}\\{name}") }
}

/// `DM_DRAGOVER` reply (`DOR_*`), whether it said `DOR_NEVERDROP`, the
/// pointer shown over a target that accepts, and the dragging thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragSession {
    pub source: u32,
    pub pdinfo: u32,
    pub button: u8,
    pub target: u32,
    pub reply: u32,
    pub never: bool,
    /// The pointer over a target that takes the drop, when the target names
    /// none and there is no picture (`DrgDragFiles`; 0: the current one).
    pub pointer: u32,
    /// `usOperation` without a modifier key: what the source put into the
    /// `DRAGINFO`.
    default_op: u16,
    pub tid: u32,
    /// The OS/2 process id of the target's program when it is another
    /// program (0: this one).
    pub target_pid: u32,
    /// The last step is a `DM_DRAGOVER` whose reply is pending.
    awaiting: bool,
    /// A `DrgDragFiles` drag: its window lets its `DRAGINFO` and string
    /// handles go (`pm_dragfiles.rs`), and it says that the drag began.
    files: bool,
}

/// What `DrgDrag` is given of the drag's look: the picture, and where each
/// `DRAGIMAGE` lies from the hot spot, which the target reads in the
/// `DRAGITEM`s at the drop.
#[derive(Debug, Default)]
pub(super) struct DragPicture {
    pub image: Option<super::pm_dragimage::DragImage>,
    pub offsets: Vec<(i16, i16)>,
}

/// How the drag looks over the present target, when that has said so.
#[derive(Debug, Clone, Default)]
struct TargetLook {
    pointer: Option<PointerShape>,
    accepted: Option<PointerShape>,
    refused: Option<PointerShape>,
}

/// A message of a drag that a window of this program was sent and has not
/// yet been told the end of: the drag is in progress for it, though the
/// session is another program's, or over for the sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heard {
    hwnd: u32,
    pdinfo: u32,
    /// Another program drags.
    is_foreign: bool,
}

/// One message of the drag conversation: to a window of this program, in a
/// call chain, or to another program's window, a call waited for.
#[derive(Debug)]
enum DragAction {
    Local(CallStep),
    Remote { hwnd: u32, call: WinCall },
}

/// Where a `DRAGITEM` has its string handles.
const ITEM_STRINGS: [u32; 5] = [DIT_TYPE, DIT_RMF, DIT_CONTAINER, DIT_SOURCE, DIT_TARGET];

/// The messages of one step of the conversation (`DRAG_STAGE_*`) being
/// made: those still to make, the call to another program waited for, and
/// the last reply.
#[derive(Debug, Default)]
struct DragRun {
    active: bool,
    stage: u8,
    actions: VecDeque<DragAction>,
    waiting: Option<u32>,
    last: u32,
    /// The last message was not made: the window or its program could not
    /// take it.
    is_refused: bool,
}

/// The process's drag state: string handles, the `DRAGINFO`s and
/// `DRAGTRANSFER` arrays in guest memory (by address), and the running
/// drag.
/// The `DM_DRAGLEAVE`s queued for a `DRAGINFO` whose drag was left.
#[derive(Debug, Default)]
struct LateLeaves {
    queued: u32,
    /// The window hears one of them just now.
    is_running: bool,
    /// The program has freed the `DRAGINFO` meanwhile: its memory goes
    /// after the last of them.
    is_freed: bool,
}

#[derive(Debug, Default)]
pub struct DragTable {
    pub strings: StrHandles,
    /// `DrgAcceptDroppedFiles`' windows and what they accept.
    pub accept_files: HashMap<u32, AcceptFiles>,
    /// `DrgDragFiles`' drags, and the drops whose files their source makes,
    /// by their conversation windows (`pm_dragfiles.rs`).
    pub(super) file_drags: HashMap<u32, super::pm_dragfiles::DragFiles>,
    pub(super) file_drops: HashMap<u32, super::pm_dragfiles::DropFiles>,
    /// Those whose window went first.
    pub(super) lost: Vec<LostConversation>,
    pub infos: HashMap<u32, DragInfoBlock>,
    /// `DRAGTRANSFER` arrays: address → count.
    pub transfers: HashMap<u32, u32>,
    /// Those of them that copy another program's array of the other width:
    /// the copy's address → the array (round nine follow-ups).
    pub mirrors: HashMap<u32, TransferMirror>,
    pub session: Option<DragSession>,
    /// The running drag's picture (`pm_dragimage.rs`), if it has one.
    pub image: Option<super::pm_dragimage::DragImage>,
    /// Where its `DRAGIMAGE`s lie from the hot spot.
    offsets: Vec<(i16, i16)>,
    look: TargetLook,
    heard: Option<Heard>,
    /// The `DrgAcceptDroppedFiles` window that shows target emphasis.
    accept_emphasis: Option<u32>,
    /// The container the last `CN_DRAGOVER` / `CN_DRAGAFTER` went to and
    /// the target emphasis it draws if its owner answers `DOR_DROP`.
    pub cnr_pending: Option<(u32, super::pm_container::TargetEmph)>,
    /// The window and `DRAGINFO` of the lazy drag's message last sent to a
    /// window's own procedure, until its drop is told: what its built-in
    /// procedure, handed the message by a subclass, tells the owner of it.
    forwarded_lazy: Option<(u32, u32)>,
    run: DragRun,
    /// Host files dropped on a window, waiting for its thread
    /// ([`Loader::host_drop_draginfo`]): OS/2 paths, whether each is a
    /// directory. By the drop's number, with its window.
    pub host_drops: HashMap<u32, (u32, Vec<(String, bool)>)>,
    /// The `DRAGINFO`s of host drops whose `DM_DROP` has not come yet: the
    /// system, their source, has them, and a window that frees one it was
    /// asked about lets only its own access go.
    host_infos: std::collections::HashSet<u32>,
    next_drop: u32,
    /// F1 was pressed over this window (of program `pid`, 0 this one):
    /// once the drag ends it is posted `DM_DROPHELP`.
    help: Option<(u32, u32)>,
    /// `DRAGINFO`s posted with `DM_DROPHELP` to a window of this program:
    /// the first of the source and the target to free one only lets go of
    /// it, the second frees it.
    help_holds: std::collections::HashSet<u32>,
    /// `DRAGINFO`s dropped on a window of this program whose `DrgDragFiles`
    /// window went before the conversation's end: the target's to free.
    pub(super) left_to_target: std::collections::HashSet<u32>,
    /// `DRAGINFO`s of `DrgDragFiles` whose target in this program freed them,
    /// while its window still has them: nobody frees them once more.
    pub(super) freed_by_target: std::collections::HashSet<u32>,
    /// `DRAGINFO`s that queued `DM_DRAGLEAVE`s still name
    /// ([`Loader::leave_later`]).
    late_leaves: HashMap<u32, LateLeaves>,
    /// The running lazy drag (`pm_lazydrag.rs`, ADR-0045 addendum).
    pub lazy: Option<super::pm_lazydrag::LazyDrag>,
    /// The pointer the windows set while the lazy drag shows its own: put
    /// back when the drag ends without the pointer manager at hand.
    pub lazy_restore: Option<crate::gui::pointer::PointerShape>,
}

/// `usOperation` for the modifier keys held: Ctrl copies, Shift moves,
/// both link, none is the default (the CUA keys of OS/2; unverified for
/// PM's own choice when both are held).
pub fn operation_for(ctrl: bool, shift: bool) -> u16 {
    match (ctrl, shift) {
        (true, true) => DO_LINK,
        (true, false) => DO_COPY,
        (false, true) => DO_MOVE,
        (false, false) => DO_DEFAULT,
    }
}

/// An OS/2 path split into its container (the directory, with its
/// trailing backslash) and name; `None` for a path without a name.
pub fn split_file_path(path: &[u8]) -> Option<(&[u8], &[u8])> {
    let cut = path.iter().rposition(|&b| b == b'\\' || b == b'/').map_or(0, |i| i + 1);
    let (dir, name) = path.split_at(cut);
    (!name.is_empty()).then_some((dir, name))
}

/// A file of a file `DRAGINFO`: its OS/2 path (in the thread's codepage),
/// type and target name (`None`: `DRT_UNKNOWN`, the file's name), and
/// whether it is a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileItem {
    pub path: Vec<u8>,
    pub kind: Option<Vec<u8>>,
    pub target: Option<Vec<u8>>,
    pub dir: bool,
}

/// Pointer input for a drag, fed by the GUI thread: after `WM_BEGINDRAG`
/// (`armed`, the drag button) and while `DrgDrag` runs (`active`), the
/// pointer position (desktop coordinates), whether it moved since
/// `DrgDrag` last looked, a button released, and Esc.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DragFeed {
    pub armed: Option<u8>,
    pub active: bool,
    pub pos: (i32, i32),
    pub moved: bool,
    pub released: Option<u8>,
    pub cancelled: bool,
    /// F1: the drag ends and its target is asked for drop help.
    pub help: bool,
    /// `usOperation` for the keys held at the last move or release (0: not
    /// known yet), so input that came before `DrgDrag` looked keeps the
    /// keys it came with.
    pub op: u16,
}

/// [`DragFeed`] with the condition `DrgDrag` waits on.
#[derive(Debug, Default)]
pub struct DragChannel {
    pub feed: std::sync::Mutex<DragFeed>,
    pub cond: std::sync::Condvar,
    /// `usOperation` for the modifier keys held now ([`operation_for`]),
    /// whether or not a drag runs.
    op: std::sync::atomic::AtomicU32,
}

impl DragChannel {
    /// The modifier keys changed: Ctrl and Shift held or not. A running
    /// drag asks the window under the pointer again with the new
    /// operation.
    pub fn modifiers(&self, ctrl: bool, shift: bool) {
        use std::sync::atomic::Ordering;
        let op = u32::from(operation_for(ctrl, shift));
        if self.op.swap(op, Ordering::Relaxed) == op { return; }
        let mut f = self.feed.lock_or_recover();
        if f.active && f.released.is_none() {
            f.op = op as u16;
            f.moved = true;
            self.cond.notify_all();
        }
    }

    /// `usOperation` for the keys held now.
    pub fn operation(&self) -> u16 {
        match self.op.load(std::sync::atomic::Ordering::Relaxed) {
            0 => DO_DEFAULT,
            op => op as u16,
        }
    }

    /// Whether pointer input belongs to a drag now (the GUI thread does
    /// not route it).
    pub fn active(&self) -> bool {
        self.feed.lock_or_recover().active
    }

    /// The pointer moved to desktop point `pos` (`armed` or `active`).
    pub fn moved(&self, pos: (i32, i32)) {
        let mut f = self.feed.lock_or_recover();
        if f.armed.is_none() && !f.active { return; }
        f.pos = pos;
        f.moved = true;
        f.op = self.operation();
        self.cond.notify_all();
    }

    /// Button `button` came up at `pos`; whether the drag takes it.
    pub fn released(&self, button: u8, pos: (i32, i32)) -> bool {
        let mut f = self.feed.lock_or_recover();
        if f.armed.is_none() && !f.active { return false; }
        if f.pos != pos { f.pos = pos; f.moved = true; }
        f.op = self.operation();
        // Kept while armed: `DrgDrag` may start after the release (the
        // drop then comes at once); the next press resets the channel.
        f.released = Some(button);
        self.cond.notify_all();
        f.active
    }

    /// The drag button went down again: input of an earlier press that
    /// started no drag is forgotten.
    pub fn reset_if_idle(&self) {
        let mut f = self.feed.lock_or_recover();
        if !f.active { *f = DragFeed::default(); }
    }

    /// Esc, or the host took the dragging finger: the drag ends without a
    /// drop; whether one runs. Kept while armed, as a release is, which
    /// would drop then.
    pub fn cancel(&self) -> bool {
        let mut f = self.feed.lock_or_recover();
        if !f.active && f.armed.is_none() { return false; }
        f.cancelled = true;
        self.cond.notify_all();
        f.active
    }

    /// F1: the running drag ends without a drop, and the window under the
    /// pointer is posted `DM_DROPHELP` (the PM Reference). Kept while
    /// armed, as a release is: `DrgDrag` may start after it.
    pub fn help(&self) -> bool {
        let mut f = self.feed.lock_or_recover();
        if !f.active && f.armed.is_none() { return false; }
        f.help = true;
        self.cond.notify_all();
        true
    }

    /// `WM_BEGINDRAG` was posted at `pos` for a press of `button`.
    pub fn arm(&self, button: u8, pos: (i32, i32)) {
        let mut f = self.feed.lock_or_recover();
        if f.active { return; }
        *f = DragFeed { armed: Some(button), pos, moved: true, op: self.operation(), ..DragFeed::default() };
    }
}

impl DragSession {
    /// `usOperation` for the keys' `op`: the source's own without a key.
    fn operation(&self, op: u16) -> u16 { if op == DO_DEFAULT { self.default_op } else { op } }
}

/// What `DrgDrag` does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FeedStep {
    Move((i32, i32)),
    Release(u8),
    Cancel,
    Help,
    /// The call should stop (thread killed, signal).
    Interrupted,
    /// Another program sent the dragging thread a message.
    Sent(super::pm_remote::SentMessage),
}

/// Which `DM_*` conversation step a [`ChainThen::Drag`] chain made.
pub const DRAG_STAGE_OVER: u8 = 0;
pub const DRAG_STAGE_DROP: u8 = 1;
pub const DRAG_STAGE_END: u8 = 2;
/// The source hears the reply (`DM_DRAGOVERNOTIFY`).
pub const DRAG_STAGE_NOTIFY: u8 = 3;

impl DragTable {
    /// Destroyed windows are forgotten (ADR-0191 rule 3): what they
    /// accept for file drops (a table that only grew), host files waiting
    /// for them, a container's pending emphasis.
    pub fn forget_windows(&mut self, doomed: &[u32]) {
        self.accept_files.retain(|h, _| !doomed.contains(h));
        self.host_drops.retain(|_, (h, _)| !doomed.contains(h));
        for h in doomed {
            self.lost.extend(self.file_drags.remove(h).map(LostConversation::Source));
            self.lost.extend(self.file_drops.remove(h).map(LostConversation::Target));
        }
        if self.cnr_pending.as_ref().is_some_and(|(h, _)| doomed.contains(h)) { self.cnr_pending = None; }
        if self.heard.is_some_and(|m| doomed.contains(&m.hwnd)) { self.heard = None; }
        if self.accept_emphasis.is_some_and(|h| doomed.contains(&h)) { self.accept_emphasis = None; }
    }

    /// A window of this program is about to hear a message of a drag.
    pub(super) fn hears(&mut self, hwnd: u32, pdinfo: u32, is_foreign: bool) {
        self.heard = Some(Heard { hwnd, pdinfo, is_foreign });
    }

    /// It has heard `msg`: after all but `DM_DRAGOVER` the drag is over for
    /// it.
    pub(super) fn has_heard(&mut self, hwnd: u32, msg: u32) {
        if msg != DM_DRAGOVER && self.heard.is_some_and(|m| m.hwnd == hwnd) { self.heard = None; }
    }

    /// The `DRAGINFO` at `pdinfo` goes: no window hears more of it.
    pub(super) fn forget_heard(&mut self, pdinfo: u32) {
        if self.heard.is_some_and(|m| m.pdinfo == pdinfo && !m.is_foreign) { self.heard = None; }
    }

    /// Whether a drag is in progress for this program: its own, or one that
    /// a window of it hears of.
    fn is_dragging(&self) -> bool {
        self.session.is_some() || self.lazy.is_some() || self.heard.is_some()
    }

    /// Whether a running drag uses `DRAGINFO` `pdinfo`, or a window hears
    /// just now that the drag is over: the source's to free, not its.
    pub fn in_drag(&self, pdinfo: u32) -> bool {
        self.session.is_some_and(|s| s.pdinfo == pdinfo)
            || self.late_leaves.get(&pdinfo).is_some_and(|l| l.is_running)
    }

    /// Whether `pdinfo` is what is dragged now.
    pub(super) fn is_dragged(&self, pdinfo: u32) -> bool { self.session.is_some_and(|s| s.pdinfo == pdinfo) }

    /// `source` drags `pdinfo`, or drops it just now (tests).
    #[cfg(test)]
    pub(super) fn begin_for_test(&mut self, source: u32, pdinfo: u32, is_drop: bool) {
        self.session = Some(DragSession { source, pdinfo, button: 2, target: 0, reply: 0, never: false, default_op: DO_DEFAULT,
                                          pointer: 0, tid: 0, target_pid: 0, awaiting: false, files: true });
        self.run = DragRun { active: is_drop, stage: if is_drop { DRAG_STAGE_DROP } else { DRAG_STAGE_OVER }, ..DragRun::default() };
    }

    /// Whether `pdinfo` is dragged and was not dropped yet.
    pub(super) fn is_before_drop(&self, pdinfo: u32) -> bool {
        self.is_dragged(pdinfo) && !(self.run.active && self.run.stage == DRAG_STAGE_DROP)
    }

    /// The queued `DM_DRAGLEAVE` for `pdinfo` is about to run.
    pub fn late_leave_runs(&mut self, pdinfo: u32) {
        if let Some(l) = self.late_leaves.get_mut(&pdinfo) { l.is_running = true; }
    }

    /// The `DRAGINFO` that the item at `pditem` belongs to, with the
    /// item's index.
    pub fn info_of_item(&self, pditem: u32) -> Option<(u32, u32)> {
        self.infos.iter().find_map(|(&base, b)| {
            let first = base.checked_add(DRAGINFO_SIZE)?;
            let off = pditem.checked_sub(first)?;
            (off % DRAGITEM_SIZE == 0 && off / DRAGITEM_SIZE < b.items).then_some((base, off / DRAGITEM_SIZE))
        })
    }
}


impl DragTable {
    /// Whether `pdinfo` is a `DrgDragFiles` drag's.
    fn is_of_files(&self, pdinfo: u32) -> bool {
        self.file_drags.values().any(|d| d.is_of(pdinfo))
    }
}

impl WindowManager {
    /// The window under desktop point `(x, y)` that pointer input goes to,
    /// with the point in its coordinates: the deepest window there (a
    /// built-in control, an embedded dialog's control, an application's child
    /// window), or the client (dialog) itself; `None` over a frame's border
    /// and title bar or the desktop.
    pub fn window_under(&self, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        let frame = self.z_hit_test(x, y)?;
        let target = self.frame_to_client.get(&frame).copied().unwrap_or(frame);
        let (lx, ly) = self.pointer_local(frame, x, y);
        // The deepest window there, as pointer input is routed (pm_input.rs).
        if let Some(hit) = self.window_under_pointer(frame, lx, ly, &[]) { return Some(hit); }
        let w = self.get_window(target)?;
        (lx >= 0 && ly >= 0 && lx < w.cx && ly < w.cy).then_some((target, lx, ly))
    }
}

impl Loader {
    fn drag_ok(&self, vcpu: u32, ok: bool, code: u32) -> ApiResult {
        if !ok { return self.pm_fail(vcpu, code); }
        ApiResult::Normal(1)
    }

    /// The bytes of the NUL-terminated string at `ptr`; `None` for a NULL
    /// pointer, memory that cannot be read, or a string longer than
    /// [`MAX_STR_LEN`].
    fn drag_bytes(&self, ptr: u32) -> Option<Vec<u8>> {
        if ptr == 0 { return None; }
        let mut out = Vec::new();
        for i in 0..MAX_STR_LEN as u32 {
            match self.guest_read::<u8>(ptr.checked_add(i)?)? {
                0 => return Some(out),
                b => out.push(b),
            }
        }
        None
    }

    /// The code page of the thread that makes the call.
    fn drag_codepage(&self) -> u32 {
        self.thread_codepage(super::interrupt::current_vcpu().unwrap_or(0))
    }

    fn drag_text(&self, ptr: u32) -> Option<String> {
        self.drag_bytes(ptr).map(|b| super::codepage::cp_decode(&b, self.drag_codepage()))
    }

    /// Copy `text` into the program's buffer; FALSE when that is none.
    fn drag_text_out(&self, text: &str, buf: u32, cb: u32) -> bool {
        self.drag_bytes_out(&super::codepage::cp_encode(text, self.drag_codepage()), buf, cb)
    }

    /// Copy `bytes` and a NUL, cut to `cb`, into the program's buffer;
    /// FALSE when that is none.
    fn drag_bytes_out(&self, bytes: &[u8], buf: u32, cb: u32) -> bool {
        let written = (cb as usize).min(bytes.len() + 1);
        if cb == 0 || !self.guest_output_ok(buf, written) { return false; }
        self.copy_text_out(bytes, buf, cb as usize);
        true
    }

    /// The string of handle `h` as text (empty for none).
    pub(super) fn hstr_text(&self, h: u32) -> String {
        if let Some(link) = self.shared.desktop_link.get() {
            return match link.call(SERVER_ADDRESS, WinCall::StrName { handle: h }) {
                Some(WinReply::Text(t)) => t,
                _ => String::new(),
            };
        }
        let cp = self.drag_codepage();
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.drag.strings.get(h).map_or(String::new(), |b| super::codepage::cp_decode(b, cp))
    }

    /// The bytes of handle `h` in thread `tid`'s codepage (`None`: no
    /// handle). On the session's desktop the session keeps the strings as
    /// text (ADR-0057).
    pub(super) fn hstr_bytes(&self, tid: u32, h: u32) -> Option<Vec<u8>> {
        if let Some(link) = self.shared.desktop_link.get() {
            return match link.call(SERVER_ADDRESS, WinCall::StrName { handle: h }) {
                Some(WinReply::Text(t)) => Some(super::codepage::cp_encode(&t, self.thread_codepage(tid))),
                _ => None,
            };
        }
        self.shared.window_mgr.lock_or_recover().drag.strings.get(h).map(<[u8]>::to_vec)
    }

    /// A handle for `bytes` (in thread `tid`'s codepage): the session's
    /// on its desktop, else this process's.
    pub(super) fn hstr_add(&self, tid: u32, bytes: &[u8]) -> Option<u32> {
        if let Some(link) = self.shared.desktop_link.get() {
            let text = super::codepage::cp_decode(bytes, self.thread_codepage(tid));
            if text.len() > MAX_STR_TEXT { return None; }
            return match link.call(SERVER_ADDRESS, WinCall::StrAdd { text }) {
                Some(WinReply::Value(h)) => Some(h),
                _ => None,
            };
        }
        self.shared.window_mgr.lock_or_recover().drag.strings.add(bytes)
    }

    /// A handle for `text`, which Warpine made.
    pub(super) fn hstr_add_text(&self, tid: u32, text: &str) -> Option<u32> {
        self.hstr_add(tid, &super::codepage::cp_encode(text, self.thread_codepage(tid)))
    }

    /// Drop a reference to handle `h`; FALSE when it is none.
    pub(super) fn hstr_delete(&self, h: u32) -> bool {
        if let Some(link) = self.shared.desktop_link.get() {
            return link.call(SERVER_ADDRESS, WinCall::StrDelete { handle: h }) == Some(WinReply::Value(1));
        }
        self.shared.window_mgr.lock_or_recover().drag.strings.delete(h)
    }

    /// `size` bytes for a drag block: in the session's shared arena on the
    /// session's desktop (so that another program can be given it), else
    /// from the process's memory. Zeroed.
    pub(super) fn drag_block_alloc(&self, size: u32) -> Option<u32> {
        if self.shared.desktop_link.get().is_some() {
            let me = self.shared.process_id();
            let block = self.shared.with_arena_table(|t, _, _| {
                let offset = t.alloc(size, DRAG_SHARED_FLAGS, None, me)?;
                Some((offset, t.at(offset).map_or(size, |b| b.size)))
            }).ok().flatten();
            if let Some((offset, rounded)) = block {
                if let Some(arena) = self.shared.arena.get() { arena.zero(offset, rounded); }
                return Some(super::constants::SHARED_ARENA_BASE + offset);
            }
        }
        let base = self.shared.mem_mgr.lock_or_recover().alloc_kept(size)?;
        if let Some(mut m) = self.guest_slice_mut(base, size as usize) { m.fill(0); }
        Some(base)
    }

    /// Let a drag block go (an arena block: this process's hold on it).
    pub(super) fn drag_block_free(&self, p: u32) -> bool {
        // A DM_DRAGLEAVE on its way still names it: freed after that.
        if let Some(l) = self.shared.window_mgr.lock_or_recover().drag.late_leaves.get_mut(&p) {
            l.is_freed = true;
            return true;
        }
        if in_arena(p) {
            return self.arena_free(p) == Some(NO_ERROR);
        }
        self.shared.mem_mgr.lock_or_recover().free(p);
        true
    }

    /// Give the arena block at `p`, which this process holds, to process
    /// `pid` of the session.
    fn give_drag_block(&self, p: u32, pid: u32) -> bool {
        if !in_arena(p) { return false; }
        let me = self.shared.process_id();
        if pid == me { return true; }
        let offset = p - super::constants::SHARED_ARENA_BASE;
        self.shared.with_arena_table(|t, live, _| {
            live.contains(&pid) && t.at(offset).is_some_and(|b| b.holders.contains(&me)) && t.hold(offset, pid).is_ok()
        }).unwrap_or(false)
    }

    /// Another program gave this one the `DRAGINFO` at `pdinfo` (a block
    /// of the session's arena this process holds): use it as one of its
    /// own, its items bounded by the block. FALSE when it is not one.
    pub(super) fn accept_draginfo(&self, pdinfo: u32) -> bool {
        if self.shared.window_mgr.lock_or_recover().drag.infos.contains_key(&pdinfo) { return true; }
        if !in_arena(pdinfo) { return false; }
        let me = self.shared.process_id();
        let offset = pdinfo - super::constants::SHARED_ARENA_BASE;
        let Some(size) = self.shared.with_arena_table(|t, _, _| {
            t.at(offset).filter(|b| b.holders.contains(&me)).map(|b| b.size)
        }).ok().flatten() else { return false };
        // Another program wrote it: its count must fit the block it holds.
        let Some(n) = self.drag_header(pdinfo).and_then(|h| h.items_within(size)) else { return false };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if wm.drag.infos.len() >= MAX_DRAG_INFOS { return false; }
        wm.drag.infos.insert(pdinfo, DragInfoBlock { items: n });
        true
    }

    /// The `DRAGINFO` an item at `pditem` belongs to (`None`: not an item).
    fn item_ok(&self, pditem: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().drag.info_of_item(pditem).is_some()
    }

    /// The handle in field `off` of the item at `pditem`.
    pub(super) fn item_hstr(&self, pditem: u32, off: u32) -> u32 {
        self.guest_read::<u32>(pditem.wrapping_add(off)).unwrap_or(0)
    }

    /// `DrgAllocDraginfo(cditem)`: a zeroed `DRAGINFO` with room for
    /// `cditem` items, its sizes, `DO_DEFAULT` and the pointer position.
    pub(crate) fn drg_alloc_draginfo(&self, vcpu: u32, n: u32) -> ApiResult {
        match self.alloc_draginfo(n) {
            Ok(base) => ApiResult::Normal(base),
            Err(code) => self.pm_fail(vcpu, code),
        }
    }

    /// A new `DRAGINFO` for `n` items (see [`Self::drg_alloc_draginfo`]),
    /// or the `PMERR_*` code why not.
    ///
    /// `DRAGINFO` and `DRAGTRANSFER` blocks are Warpine's (`drag_block_alloc`,
    /// known by `drag.infos` / `drag.transfers`), so their fields are written
    /// with `write_out` (ADR-0193 rule 6): the program cannot take them away
    /// but by freeing them, which the tables catch.
    fn alloc_draginfo(&self, n: u32) -> Result<u32, u32> {
        if n == 0 || n > MAX_DRAG_ITEMS { return Err(PMERR_INVALID_PARAMETERS); }
        if self.shared.window_mgr.lock_or_recover().drag.infos.len() >= MAX_DRAG_INFOS { return Err(PMERR_INSUFFICIENT_MEMORY); }
        let size = DRAGINFO_SIZE + n * DRAGITEM_SIZE;
        let Some(base) = self.drag_block_alloc(size) else { return Err(PMERR_INSUFFICIENT_MEMORY) };
        let (x, y) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.drag.infos.insert(base, DragInfoBlock { items: n });
            wm.key_state.pointer.get()
        };
        self.write_out::<u32>(base.wrapping_add(DI_CB_DRAGINFO), size);
        self.write_out::<u16>(base.wrapping_add(DI_CB_DRAGITEM), DRAGITEM_SIZE as u16);
        self.write_out::<u16>(base.wrapping_add(DI_OPERATION), DO_DEFAULT);
        self.write_out::<i16>(base.wrapping_add(DI_X_DROP), x as i16);
        self.write_out::<i16>(base.wrapping_add(DI_Y_DROP), y as i16);
        self.write_out::<u16>(base.wrapping_add(DI_CDITEM), n as u16);
        Ok(base)
    }

    /// A `DRAGINFO` of file items (module comment) from window `source`,
    /// whose items' conversation window `hwnd_item` has; `named`: with the
    /// files' names, by which a target makes its own. `None` when it cannot
    /// be made (what was made is let go again).
    pub(super) fn file_draginfo(&self, tid: u32, files: &[FileItem], source: u32, hwnd_item: u32, named: bool) -> Option<u32> {
        let n = u32::try_from(files.len()).ok()?;
        let pdinfo = self.alloc_draginfo(n).ok()?;
        self.write_out::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE), source);
        // One handle per distinct string, as DrgDeleteDraginfoStrHandles
        // deletes each distinct handle once.
        let mut held: HashMap<Vec<u8>, u32> = HashMap::new();
        for (i, f) in files.iter().enumerate() {
            let item = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add((i as u32).wrapping_mul(DRAGITEM_SIZE));
            let Some((dir, name)) = split_file_path(&f.path) else {
                self.discard_draginfo(pdinfo);
                return None;
            };
            let texts: [(u32, &[u8]); 5] = [
                (DIT_TYPE, f.kind.as_deref().unwrap_or(DRT_UNKNOWN)),
                (DIT_RMF, RMF_OS2FILE),
                (DIT_CONTAINER, dir),
                (DIT_SOURCE, name),
                (DIT_TARGET, f.target.as_deref().unwrap_or(name)),
            ];
            for (off, text) in texts {
                if off == DIT_SOURCE && !named { continue; }
                let h = match held.get(text) {
                    Some(&h) => h,
                    None => match self.hstr_add(tid, text) {
                        Some(h) => { held.insert(text.to_vec(), h); h }
                        None => {
                            self.discard_draginfo(pdinfo);
                            return None;
                        }
                    },
                };
                self.write_out::<u32>(item.wrapping_add(off), h);
            }
            self.write_out::<u32>(item.wrapping_add(DIT_HWND_ITEM), hwnd_item);
            self.write_out::<u32>(item.wrapping_add(DIT_ITEM_ID), i as u32);
            self.write_out::<u16>(item.wrapping_add(DIT_FS_CONTROL), if f.dir { DC_CONTAINER } else { 0 });
            self.write_out::<u16>(item.wrapping_add(DIT_FS_SUPPORTED_OPS), FILE_OPS);
        }
        Some(pdinfo)
    }

    /// Let go of a `DRAGINFO` this process made for files and of its
    /// string handles (if it still has it: the target may have freed it).
    pub(super) fn discard_draginfo(&self, pdinfo: u32) {
        if self.info_items(pdinfo).is_none() { return; }
        // Posted with DM_DROPHELP: the window it went to frees it.
        if self.shared.window_mgr.lock_or_recover().drag.help_holds.remove(&pdinfo) { return; }
        self.delete_item_strings(pdinfo);
        if self.shared.window_mgr.lock_or_recover().forget_draginfo(pdinfo) {
            self.drag_block_free(pdinfo);
        }
    }

    /// Delete the string handles of the items of `pdinfo`, each once. The
    /// items have none then: whoever deletes them again (a target's
    /// procedure, then the default one; a source after the drop) deletes no
    /// use of another program's of the same text.
    fn delete_item_strings(&self, pdinfo: u32) {
        for h in self.item_strings(pdinfo) { self.hstr_delete(h); }
        for i in 0..self.info_items(pdinfo).unwrap_or(0) {
            let item = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(i.wrapping_mul(DRAGITEM_SIZE));
            for off in ITEM_STRINGS { self.write_out::<u32>(item.wrapping_add(off), 0); }
        }
    }

    /// The drop of `pdinfo` on `target`, another program's window, hands
    /// its strings to that program; `back`: it never got the drop. The
    /// server minds this for a package, which deletes only what is its own.
    fn give_item_strings(&self, target: u32, pdinfo: u32, back: bool) {
        let Some(link) = self.shared.desktop_link.get() else { return };
        for handles in self.item_strings(pdinfo).chunks(MAX_GIVEN_STRINGS) {
            // best effort: without the server there is no other program.
            link.notify(SERVER_ADDRESS, WinCall::StrGive { target, handles: handles.to_vec(), back });
        }
    }

    /// The string handles of the items of `pdinfo`, each once.
    pub(super) fn item_strings(&self, pdinfo: u32) -> Vec<u32> {
        let mut handles = Vec::new();
        let n = self.info_items(pdinfo).unwrap_or(0);
        for i in 0..n {
            let item = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(i.wrapping_mul(DRAGITEM_SIZE));
            for off in ITEM_STRINGS {
                let h = self.item_hstr(item, off);
                if h != 0 && !handles.contains(&h) { handles.push(h); }
            }
        }
        handles
    }

    /// `DrgQueryDraginfoPtr(pdinfo)`: the process's `DRAGINFO`s one after
    /// another — NULL gives the first, a `DRAGINFO` the next; NULL after the
    /// last (unverified: the reference's wording is short).
    pub(crate) fn drg_query_draginfo_ptr(&self, prev: u32) -> ApiResult {
        let wm = self.shared.window_mgr.lock_or_recover();
        let next = wm.drag.infos.keys().copied().filter(|&p| prev == 0 || p > prev).min();
        ApiResult::Normal(next.unwrap_or(0))
    }

    /// `DrgQueryDraginfoPtrFromHwnd(hwndSource)`: the `DRAGINFO` whose
    /// source is window `hwnd` (the lowest address when there are several;
    /// unverified), or NULL.
    pub(crate) fn drg_query_draginfo_from_hwnd(&self, hwnd: u32) -> ApiResult {
        if hwnd == 0 { return ApiResult::Normal(0); }
        let mut infos: Vec<u32> = self.shared.window_mgr.lock_or_recover().drag.infos.keys().copied().collect();
        infos.sort_unstable();
        let hit = infos.into_iter().find(|&p| self.guest_read::<u32>(p.wrapping_add(DI_HWND_SOURCE)) == Some(hwnd));
        ApiResult::Normal(hit.unwrap_or(0))
    }

    /// `DrgReallocDraginfo(pdinfo, cditem)`: a `DRAGINFO` for `cditem`
    /// items with the old one's header and as many of its items as fit; the
    /// old one is freed. Not while it is being dragged (unverified).
    pub(crate) fn drg_realloc_draginfo(&self, vcpu: u32, pdinfo: u32, n: u32) -> ApiResult {
        let (old_n, dragging) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.drag.infos.get(&pdinfo).map(|b| b.items), wm.drag.in_drag(pdinfo))
        };
        let Some(old_n) = old_n else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        if dragging { return self.pm_fail(vcpu, PMERR_ALREADY_DRAGGING); }
        let new = match self.alloc_draginfo(n) {
            Ok(p) => p,
            Err(code) => return self.pm_fail(vcpu, code),
        };
        for off in [DI_OPERATION, DI_X_DROP, DI_Y_DROP] {
            let v = self.guest_read::<u16>(pdinfo.wrapping_add(off)).unwrap_or(0);
            self.write_out::<u16>(new.wrapping_add(off), v);
        }
        self.write_out::<u32>(new.wrapping_add(DI_HWND_SOURCE), self.guest_read::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE)).unwrap_or(0));
        let keep = (old_n.min(n) * DRAGITEM_SIZE) as usize;
        if let Some(items) = self.guest_read_bytes(pdinfo.wrapping_add(DRAGINFO_SIZE), keep) {
            self.write_out_bytes(new.wrapping_add(DRAGINFO_SIZE), &items);
        }
        let freed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.lazy_drag_info_moved(pdinfo, new);
            wm.drag.infos.remove(&pdinfo).is_some()
        };
        if freed { self.drag_block_free(pdinfo); }
        ApiResult::Normal(new)
    }

    /// `DrgDragFiles(hwnd, apszFiles, apszTypes, apszTargets, cFiles,
    /// hptrDrag, vkTerminate, fSourceRender, ulReserved)`: drag the files
    /// named from window `hwnd` (module comment); TRUE when the drag began,
    /// whether or not they were dropped. What follows a drop is the
    /// conversation window's (`pm_dragfiles.rs`).
    pub(crate) fn drg_drag_files(&self, vcpu: u32, a: &[u32]) -> ApiResult {
        let (hwnd, files, kinds, targets, n, hptr, vk, caller_makes) = (a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7] != 0);
        if n == 0 || n > MAX_DRAG_ITEMS || files == 0 || drag_button(vk).is_none() {
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        }
        let string_at = |array: u32, i: u32| -> Option<Vec<u8>> {
            if array == 0 { return None; }
            self.drag_bytes(self.guest_read::<u32>(array.checked_add(i * 4)?)?)
        };
        let mut items = Vec::new();
        for i in 0..n {
            let Some(path) = string_at(files, i) else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
            items.push(self.dragged_file(vcpu, path, string_at(kinds, i), string_at(targets, i)));
        }
        // check only: keeps the error order; the drag looks again.
        if !self.pm_check_hwnd(vcpu, hwnd, false) { return ApiResult::Normal(0); }
        let window = self.drag_files_window(vcpu, hwnd, &items, caller_makes);
        let Some(pdinfo) = self.file_draginfo(vcpu, &items, hwnd, window, !caller_makes) else {
            self.end_file_drag(window);
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        };
        self.drag_files_begin(window, pdinfo);
        let r = self.start_drag(vcpu, hwnd, pdinfo, vk, Some(hptr), DragPicture::default());
        // Refused: the DRAGINFO and the window go (again: no harm).
        if matches!(r, ApiResult::Normal(0)) { self.drag_files_over(pdinfo, None); }
        r
    }

    /// A file named to `DrgDragFiles`: its full name, the type given or else
    /// its `.TYPE` extended attribute's, and whether it is a directory.
    fn dragged_file(&self, tid: u32, path: Vec<u8>, kind: Option<Vec<u8>>, target: Option<Vec<u8>>) -> FileItem {
        let cp = self.thread_codepage(tid);
        let encode = |s: &str| super::codepage::cp_encode(s, cp);
        let dm = self.shared.drive_mgr.lock_or_recover();
        // One that names nothing is dragged as it was given.
        let Ok(full) = dm.qualified_name(&super::codepage::cp_decode(&path, cp)) else {
            return FileItem { path, kind, target, dir: false };
        };
        let dir = dm.query_path_info(&full, 1).is_ok_and(|st| st.attributes.contains(super::vfs::FileAttribute::DIRECTORY));
        let own = || Some(super::pm_filedlg::file_types(&dm, &full).join(",")).filter(|t| !t.is_empty()).map(|t| encode(&t));
        FileItem { kind: kind.or_else(own), path: encode(&full), target, dir }
    }

    /// Post `DM_DROPHELP` (mp1 `pdinfo`) to window `hwnd` of program `pid`
    /// (0: this one) after the drag it was asked in ended. In this program
    /// the `DRAGINFO` is then held for the target too
    /// ([`DragTable::help_holds`]); another program is given it and posts
    /// the message itself (`pm_remote.rs`).
    fn post_drop_help(&self, hwnd: u32, pid: u32, pdinfo: u32) {
        if pid == 0 {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.post_msg(hwnd, DM_DROPHELP, pdinfo, 0) {
                wm.drag.help_holds.insert(pdinfo);
            }
        } else if let Some(link) = self.shared.desktop_link.get() {
            let _ = self.give_drag_block(pdinfo, pid);
            let _ = link.call(hwnd, WinCall::Drag { msg: DM_DROPHELP, pdinfo, x: 0, y: 0 });
        }
    }

    /// A built-in window was posted `DM_DROPHELP` (mp1 `pdinfo`): a
    /// container tells its owner `CN_DROPHELP` with a `CNRDRAGINFO`, a
    /// value set `VN_DROPHELP` with a `VSDRAGINFO` (the record or item at
    /// the drop point, the `DRAGINFO`'s `xDrop` / `yDrop`); after that, and
    /// for other windows at once, the default processing
    /// ([`Self::drop_help_default`]). Returns 0.
    pub(super) fn builtin_drop_help(&self, hwnd: u32, pdinfo: u32) -> ApiResult {
        let x = i32::from(self.guest_read::<i16>(pdinfo.wrapping_add(DI_X_DROP)).unwrap_or(0));
        let y = i32::from(self.guest_read::<i16>(pdinfo.wrapping_add(DI_Y_DROP)).unwrap_or(0));
        let (class, local) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let local = wm.window_under(x, y).filter(|w| w.0 == hwnd).map_or((0, 0), |w| (w.1, w.2));
            (wm.get_window(hwnd).map(|w| w.class_name.clone()).unwrap_or_default(), local)
        };
        let ask = if class == super::pm_valueset::CLASS_VALUESET {
            Some((VN_DROPHELP, self.valueset_drop_item(hwnd, local)))
        } else if class == super::pm_container::CLASS_CONTAINER {
            Some((super::pm_container::CN_DROPHELP, self.container_record_at(hwnd, local)))
        } else {
            None
        };
        let queued = ask.is_some_and(|(code, item)| {
            self.shared.window_mgr.lock_or_recover().queue_owner_call(super::pm_owner::OwnerCall {
                control: hwnd, kind: super::pm_owner::OwnerCallKind::DropHelp { code, block: [pdinfo, item] },
            })
        });
        if !queued {
            self.drop_help_default(pdinfo);
        }
        ApiResult::Normal(0)
    }

    /// `DM_DROPHELP`'s default processing (`WinDefWindowProc`): the
    /// `DRAGINFO`'s string handles deleted and the `DRAGINFO` freed
    /// (`DrgDeleteDraginfoStrHandles`, `DrgFreeDraginfo`); held for the
    /// source too, it is only let go of.
    pub(super) fn drop_help_default(&self, pdinfo: u32) {
        if self.shared.window_mgr.lock_or_recover().drag.in_drag(pdinfo) { return; }
        self.discard_draginfo(pdinfo);
    }

    /// `DrgFreeDraginfo(pdinfo)`. Within the process that is dragging it,
    /// before `DrgDrag` returns, it fails with `PMERR_SOURCE_SAME_AS_TARGET`
    /// (the source frees it afterwards). A `DRAGINFO` in the session's
    /// arena is gone once neither the source nor the target holds it.
    pub(crate) fn drg_free_draginfo(&self, vcpu: u32, pdinfo: u32) -> ApiResult {
        let freed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.drag.is_of_files(pdinfo) { wm.drag.freed_by_target.insert(pdinfo); }
            if wm.drag.in_drag(pdinfo) { drop(wm); return self.pm_fail(vcpu, PMERR_SOURCE_SAME_AS_TARGET); }
            // The system's until the drop: it stays.
            if wm.drag.host_infos.contains(&pdinfo) { return ApiResult::Normal(1); }
            // DrgDragFiles': its window frees it after the conversation.
            if wm.drag.is_of_files(pdinfo) { return ApiResult::Normal(1); }
            // Posted with DM_DROPHELP: the other of source and target frees it.
            if wm.drag.help_holds.remove(&pdinfo) { drop(wm); return self.drag_ok(vcpu, true, PMERR_INVALID_PARAMETERS); }
            wm.forget_draginfo(pdinfo)
        };
        if freed { self.drag_block_free(pdinfo); }
        self.drag_ok(vcpu, freed, PMERR_MEMORY_DEALLOCATION_ERR)
    }

    /// `DrgAccessDraginfo(pdinfo)`: TRUE for a `DRAGINFO` of this process.
    pub(crate) fn drg_access_draginfo(&self, vcpu: u32, pdinfo: u32) -> ApiResult {
        let known = self.shared.window_mgr.lock_or_recover().drag.infos.contains_key(&pdinfo);
        self.drag_ok(vcpu, known, PMERR_ACCESS_DENIED)
    }

    /// The item count of `pdinfo` (`None`: not a `DRAGINFO`).
    pub(super) fn info_items(&self, pdinfo: u32) -> Option<u32> {
        self.shared.window_mgr.lock_or_recover().drag.infos.get(&pdinfo).map(|b| b.items)
    }

    /// The header of the `DRAGINFO` at `pdinfo`, read whole and decoded
    /// (`pm_structs`); `None` when it cannot be read.
    pub(super) fn drag_header(&self, pdinfo: u32) -> Option<DragInfoHeader> {
        let b = self.guest_read_bytes(pdinfo, DRAGINFO_SIZE as usize)?;
        Some(DragInfoHeader::from_bytes(b.as_slice().try_into().ok()?))
    }

    /// Item `i` of the `DRAGINFO` at `pdinfo`, read whole and decoded.
    fn drag_item(&self, pdinfo: u32, i: u32) -> Option<DragItem> {
        let at = i.checked_mul(DRAGITEM_SIZE)?.checked_add(DRAGINFO_SIZE)?;
        let b = self.guest_read_bytes(pdinfo.checked_add(at)?, DRAGITEM_SIZE as usize)?;
        Some(DragItem::from_bytes(b.as_slice().try_into().ok()?))
    }

    /// `DrgSetDragitem(pdinfo, pditem, cbBuffer, iItem)` (`set`) and
    /// `DrgQueryDragitem(pdinfo, cbBuffer, pditem, iItem)`: copy an item
    /// (`cbBuffer` bytes at most) in or out.
    pub(crate) fn drg_copy_item(&self, vcpu: u32, pdinfo: u32, buf: u32, cb: u32, index: u32, set: bool) -> ApiResult {
        let Some(n) = self.info_items(pdinfo) else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        if index >= n || cb == 0 || buf == 0 { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS); }
        let len = cb.min(DRAGITEM_SIZE) as usize;
        let item = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(index.wrapping_mul(DRAGITEM_SIZE));
        let (from, to) = if set { (buf, item) } else { (item, buf) };
        let ok = self.guest_read_bytes(from, len).and_then(|b| self.guest_write_bytes(to, &b)).is_some();
        self.drag_ok(vcpu, ok, PMERR_INVALID_PARAMETERS)
    }

    /// `DrgQueryDragitemPtr(pdinfo, i)`: the address of item `i`, or NULL.
    pub(crate) fn drg_query_dragitem_ptr(&self, vcpu: u32, pdinfo: u32, index: u32) -> ApiResult {
        match self.info_items(pdinfo) {
            Some(n) if index < n => ApiResult::Normal(pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(index.wrapping_mul(DRAGITEM_SIZE))),
            _ => self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS),
        }
    }

    /// `DrgQueryDragitemCount(pdinfo)`.
    pub(crate) fn drg_query_dragitem_count(&self, vcpu: u32, pdinfo: u32) -> ApiResult {
        match self.info_items(pdinfo) {
            Some(_) => ApiResult::Normal(u32::from(self.guest_read::<u16>(pdinfo.wrapping_add(DI_CDITEM)).unwrap_or(0))),
            None => self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS),
        }
    }

    /// `DrgAddStrHandle(psz)`.
    pub(crate) fn drg_add_str_handle(&self, vcpu: u32, psz: u32) -> ApiResult {
        let Some(bytes) = self.drag_bytes(psz) else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        match self.hstr_add(vcpu, &bytes) {
            Some(h) => ApiResult::Normal(h),
            None => self.pm_fail(vcpu, PMERR_RESOURCE_DEPLETION),
        }
    }

    /// `DrgDeleteStrHandle(hstr)`.
    pub(crate) fn drg_delete_str_handle(&self, vcpu: u32, h: u32) -> ApiResult {
        let ok = self.hstr_delete(h);
        self.drag_ok(vcpu, ok, PMERR_INVALID_PARAMETERS)
    }

    /// `DrgDeleteDraginfoStrHandles(pdinfo)`: delete every distinct handle
    /// of its items (type, RMF, container, source and target names).
    pub(crate) fn drg_delete_draginfo_str_handles(&self, vcpu: u32, pdinfo: u32) -> ApiResult {
        if self.info_items(pdinfo).is_none() { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS); }
        if self.shared.window_mgr.lock_or_recover().drag.host_infos.contains(&pdinfo) { return ApiResult::Normal(1); }
        self.delete_item_strings(pdinfo);
        ApiResult::Normal(1)
    }

    /// `DrgQueryStrName(hstr, cbBuffer, pBuffer)`: the bytes copied (a NUL
    /// after them); a bad handle gives an empty string.
    pub(crate) fn drg_query_str_name(&self, tid: u32, h: u32, cb: u32, buf: u32) -> ApiResult {
        let text = self.hstr_bytes(tid, h);
        let bytes = text.as_deref().unwrap_or_default();
        if !self.drag_bytes_out(bytes, buf, cb) || text.is_none() { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS); }
        ApiResult::Normal((bytes.len() as u32).min(cb - 1))
    }

    /// `DrgQueryStrNameLen(hstr)`: without the NUL; 0 for a bad handle.
    pub(crate) fn drg_query_str_name_len(&self, tid: u32, h: u32) -> ApiResult {
        match self.hstr_bytes(tid, h) {
            Some(b) => ApiResult::Normal(b.len() as u32),
            None => self.pm_fail(tid, PMERR_INVALID_PARAMETERS),
        }
    }

    /// The types of item `pditem` (`None`: not an item).
    fn item_types(&self, pditem: u32) -> Option<Vec<String>> {
        if !self.item_ok(pditem) { return None; }
        Some(types(&self.hstr_text(self.item_hstr(pditem, DIT_TYPE))).into_iter().map(str::to_string).collect())
    }

    pub(super) fn item_rmf(&self, pditem: u32) -> Option<Vec<(String, String)>> {
        if !self.item_ok(pditem) { return None; }
        Some(rmf_pairs(&self.hstr_text(self.item_hstr(pditem, DIT_RMF))))
    }

    /// `DrgVerifyType(pditem, pszType)`: one of the types listed is the
    /// item's; `DrgVerifyTrueType`: one of them is its first.
    pub(crate) fn drg_verify_type(&self, tid: u32, pditem: u32, psz: u32, true_type: bool) -> ApiResult {
        let (Some(have), Some(want)) = (self.item_types(pditem), self.drag_text(psz)) else { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS) };
        let have = if true_type { have.get(..1).unwrap_or_default() } else { &have };
        ApiResult::Normal(u32::from(types(&want).iter().any(|w| have.iter().any(|h| h == w))))
    }

    /// `DrgVerifyTypeSet(pditem, pszType, cbMatch, pszMatch)`: as
    /// `DrgVerifyType`, the first matching type copied out.
    pub(crate) fn drg_verify_type_set(&self, tid: u32, pditem: u32, psz: u32, cb: u32, out: u32) -> ApiResult {
        let (Some(have), Some(want)) = (self.item_types(pditem), self.drag_text(psz)) else { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS) };
        let Some(hit) = types(&want).into_iter().find(|w| have.iter().any(|h| h == w)) else { return ApiResult::Normal(0) };
        if cb != 0 && out != 0 && !self.drag_text_out(hit, out, cb) { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS); }
        ApiResult::Normal(1)
    }

    /// `DrgQueryTrueType(pditem, cb, buf)` / `DrgQueryTrueTypeLen(pditem)`.
    pub(crate) fn drg_query_true_type(&self, tid: u32, pditem: u32, out: Option<(u32, u32)>) -> ApiResult {
        let first = self.item_types(pditem).and_then(|t| t.into_iter().next());
        self.first_out(tid, first, out)
    }

    /// The first type or pair of an item: into the buffer `out` (its bytes
    /// and address), or without one its length.
    fn first_out(&self, tid: u32, first: Option<String>, out: Option<(u32, u32)>) -> ApiResult {
        let ok = match (first, out) {
            (None, _) => None,
            (Some(t), None) => Some(super::codepage::cp_encode(&t, self.drag_codepage()).len() as u32),
            (Some(t), Some((cb, buf))) => self.drag_text_out(&t, buf, cb).then_some(1),
        };
        ok.map_or_else(|| self.pm_fail(tid, PMERR_INVALID_PARAMETERS), ApiResult::Normal)
    }

    /// `DrgVerifyRMF(pditem, pszMech, pszFmt)` (NULL: any).
    pub(crate) fn drg_verify_rmf(&self, tid: u32, pditem: u32, mech: u32, fmt: u32) -> ApiResult {
        let (m, f) = (self.drag_text(mech), self.drag_text(fmt));
        let is_bad = |p: u32, text: &Option<String>| p != 0 && text.is_none();
        let Some(pairs) = self.item_rmf(pditem).filter(|_| !is_bad(mech, &m) && !is_bad(fmt, &f)) else {
            return self.pm_fail(tid, PMERR_INVALID_PARAMETERS);
        };
        ApiResult::Normal(rmf_has(&pairs, m.as_deref(), f.as_deref()) as u32)
    }

    /// `DrgVerifyNativeRMF(pditem, pszRMF)`: the native pair is one the
    /// given RMF string names.
    pub(crate) fn drg_verify_native_rmf(&self, tid: u32, pditem: u32, psz: u32) -> ApiResult {
        let (Some(pairs), Some(want)) = (self.item_rmf(pditem), self.drag_text(psz)) else { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS) };
        let Some(native) = pairs.first() else { return ApiResult::Normal(0) };
        ApiResult::Normal(rmf_pairs(&want).contains(native) as u32)
    }

    /// `DrgQueryNativeRMF(pditem, cb, buf)` / `DrgQueryNativeRMFLen(pditem)`.
    pub(crate) fn drg_query_native_rmf(&self, tid: u32, pditem: u32, out: Option<(u32, u32)>) -> ApiResult {
        let native = self.item_rmf(pditem).and_then(|p| native_rmf(&p));
        self.first_out(tid, native, out)
    }

    /// `DrgAcceptDroppedFiles(hwnd, pszPath, pszTypes, ulDefaultOp,
    /// ulRsvd)` → BOOL: from now on Warpine answers `DM_DRAGOVER` and
    /// `DM_DROP` for `hwnd` (see [`Loader::accepted_files_message`]).
    pub(crate) fn drg_accept_dropped_files(&self, vcpu: u32, hwnd: u32, path: u32, types: u32, op: u32) -> ApiResult {
        // check only: keeps the error order; the window is checked again
        // under the lock the record is made under (below).
        if !self.pm_check_hwnd(vcpu, hwnd, false) { return ApiResult::Normal(0); }
        if op != DO_COPY as u32 && op != DO_MOVE as u32 { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS); }
        let text = |p: u32| if p == 0 { Some(None) } else { self.drag_text(p).map(|s| Some(s).filter(|s| !s.is_empty())) };
        let (Some(path), Some(types)) = (text(path), text(types)) else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        let accept = AcceptFiles { path, types, op: op as u16 };
        // Recorded only while the window still is one (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(vcpu, hwnd, false) else { return ApiResult::Normal(0) };
        wm.drag.accept_files.insert(hwnd, accept);
        ApiResult::Normal(1)
    }

    /// Whether item `pditem` is a file of the types `accept` takes.
    fn accepts_item(&self, accept: &AcceptFiles, pditem: u32) -> bool {
        let file = self.item_rmf(pditem).is_some_and(|p| rmf_has(&p, Some("DRM_OS2FILE"), Some("DRF_UNKNOWN")));
        let typed = match &accept.types {
            None => true,
            Some(want) => self.item_types(pditem).is_some_and(|have| types(want).iter().any(|w| have.iter().any(|h| h == w))),
        };
        file && typed
    }

    /// The operation a drop of `pdinfo` makes on `accept`'s window: the
    /// drag's, or the window's default for `DO_DEFAULT`; `None` for one it
    /// cannot do (a link).
    fn accepted_op(&self, accept: &AcceptFiles, pdinfo: u32) -> Option<u16> {
        match self.guest_read::<u16>(pdinfo.wrapping_add(DI_OPERATION)).unwrap_or(DO_DEFAULT) {
            DO_DEFAULT => Some(accept.op),
            op @ (DO_COPY | DO_MOVE) => Some(op),
            _ => None,
        }
    }

    /// `DM_DRAGOVER` / `DM_DROP` for a window of `DrgAcceptDroppedFiles`
    /// (PM Reference): over it, `DOR_DROP` with the operation when one of
    /// the items is an acceptable file (`DOR_NODROPOP` for an operation it
    /// cannot do, else `DOR_NEVERDROP`); on the drop each acceptable file
    /// is copied or moved into the window's directory, the window getting
    /// `DM_DRAGFILECOMPLETE` (the target file's name, `DF_SUCCESSFUL`, and
    /// `DF_MOVE` for a move) or `DM_DRAGERROR` (the error, `DFF_COPY` /
    /// `DFF_MOVE`, the file's name), and the source `DM_ENDCONVERSATION`
    /// for each item (`DMFL_TARGETFAIL` for one not taken).
    ///
    /// The window shows and hides its target emphasis when it is told to
    /// (`DM_EMPHASIZETARGET`), as it hears nothing else of the drag.
    pub(crate) fn accepted_files_message(&self, tid: u32, hwnd: u32, msg: u32, pdinfo: u32) -> Option<ApiResult> {
        if !matches!(msg, DM_DRAGOVER | DM_DRAGLEAVE | DM_DROP) { return None; }
        let accept = self.shared.window_mgr.lock_or_recover().drag.accept_files.get(&hwnd).cloned()?;
        let then = |steps: Vec<CallStep>, reply: u32| if steps.is_empty() { ApiResult::Normal(reply) } else {
            self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(reply)))
        };
        if msg == DM_DRAGLEAVE { return Some(then(self.accept_emphasis_steps(tid, hwnd, pdinfo, false), 0)); }
        // Only a DRAGINFO of the drag (this process's, or one another gave
        // it): a forged `DM_DROP` would name files for this window to copy
        // or move (code review 2026-12-06).
        let Some(n) = self.info_items(pdinfo) else {
            return Some(ApiResult::Normal(if msg == DM_DRAGOVER { DOR_NEVERDROP } else { 0 }));
        };
        let n = n.min(MAX_DRAG_ITEMS);
        let item = |i: u32| pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(i * DRAGITEM_SIZE);
        let op = self.accepted_op(&accept, pdinfo);
        if msg == DM_DRAGOVER {
            let any = (0..n).any(|i| self.accepts_item(&accept, item(i)));
            let reply = match (any, op) {
                (false, _) => DOR_NEVERDROP,
                (true, None) => DOR_NODROPOP,
                (true, Some(op)) => DOR_DROP | (op as u32) << 16,
            };
            return Some(then(self.accept_emphasis_steps(tid, hwnd, pdinfo, reply & 0xFFFF == DOR_DROP), reply));
        }
        Some(self.drop_files_from(tid, hwnd, pdinfo, 0, None, 0))
    }

    /// `DM_EMPHASIZETARGET` to `DrgAcceptDroppedFiles` window `hwnd`, when
    /// its target emphasis is to change.
    fn accept_emphasis_steps(&self, tid: u32, hwnd: u32, pdinfo: u32, on: bool) -> Vec<CallStep> {
        let (ox, oy) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if (wm.drag.accept_emphasis == Some(hwnd)) == on { return Vec::new(); }
            wm.drag.accept_emphasis = on.then_some(hwnd);
            wm.window_origin(hwnd).unwrap_or((0, 0))
        };
        let at = |off: u32| i32::from(self.guest_read::<i16>(pdinfo.wrapping_add(off)).unwrap_or(0));
        let (x, y) = (at(DI_X_DROP).wrapping_sub(ox), at(DI_Y_DROP).wrapping_sub(oy));
        self.dde_send_steps(tid, hwnd, DM_EMPHASIZETARGET, u32::from(x as u16) | u32::from(y as u16) << 16, u32::from(on))
    }

    /// Tell the window that an item came from that the target is done with
    /// it (`DM_ENDCONVERSATION`): the item's own, else the drag's source.
    pub(super) fn end_conversation(&self, pdinfo: u32, i: u32, flags: u32) {
        let (Some(item), Some(to)) = (self.drag_item(pdinfo, i), self.item_source(pdinfo, i)) else { return };
        self.tell_window(to, DM_ENDCONVERSATION, item.item_id, flags);
    }

    /// The window that answers for item `i` of `pdinfo`: the item's own,
    /// else the drag's source.
    pub(super) fn item_source(&self, pdinfo: u32, i: u32) -> Option<u32> {
        let item = self.drag_item(pdinfo, i)?;
        let to = if item.hwnd_item != 0 { item.hwnd_item } else { self.drag_header(pdinfo)?.hwnd_source };
        (to != 0).then_some(to)
    }

    /// Post a message of the conversation to window `to`, this program's or
    /// another's.
    pub(super) fn tell_window(&self, to: u32, msg: u32, mp1: u32, mp2: u32) {
        if !self.shared.window_mgr.lock_or_recover().is_foreign(to) {
            self.post_to_window(to, msg, mp1, mp2);
        } else if let Some(link) = self.shared.desktop_link.get() {
            // best effort: a program that ended hears nothing more.
            link.notify(to, WinCall::Post { msg, mp1: mp1.into(), mp2: mp2.into() });
        }
    }

    /// The `DRAGTRANSFER` at `p`, at this program's width.
    pub(super) fn transfer_at(&self, p: u32) -> Option<TransferRecord> {
        self.read_transfer(p, &self.transfer_layout().0)
    }

    /// The `DRAGINFO` that item `pditem` belongs to.
    pub(super) fn info_of(&self, pditem: u32) -> Option<u32> {
        self.shared.window_mgr.lock_or_recover().drag.info_of_item(pditem).map(|(p, _)| p)
    }

    /// Fill the `DRAGTRANSFER` at `p` for item `pditem`, which window
    /// `client` asks for: the mechanism and the name wanted (string
    /// handles), and the operation.
    pub(super) fn fill_transfer(&self, p: u32, client: u32, pditem: u32, (rmf, render_to): (u32, u32), operation: u16) {
        let r = TransferRecord { hwnd_client: client, pditem, rmf, render_to, operation, ..TransferRecord::default() };
        self.write_transfer(p, &self.transfer_layout().0, &r);
    }

    /// The `DRAGTRANSFER` at `p` says what `r` does from now on.
    pub(super) fn rewrite_transfer(&self, p: u32, r: &TransferRecord) { self.write_transfer(p, &self.transfer_layout().0, r); }

    /// Give the `DRAGTRANSFER` at `p` to the program of window `to`, when
    /// that is another one.
    pub(super) fn give_transfer(&self, tid: u32, to: u32, p: u32) {
        if self.shared.window_mgr.lock_or_recover().is_foreign(to)
            && let (Some(block), Some(info)) = (self.transfer_block(p), self.describe_remote(tid, to)) {
            self.give_drag_block(block, info.pid);
        }
    }

    /// Post `DM_RENDERCOMPLETE` with the record at `p` to window `client`
    /// that sent it.
    pub(super) fn tell_render_complete(&self, client: u32, p: u32, flags: u32) {
        self.drg_transfer_reset(DM_RENDERCOMPLETE, p);
        if !self.shared.window_mgr.lock_or_recover().is_foreign(client) {
            self.post_to_window(client, DM_RENDERCOMPLETE, p, flags);
            return;
        }
        self.tell_window(client, DM_RENDERCOMPLETE, self.transfer_for_sender(p), flags);
    }

    /// A target is done with the drop of `pdinfo`: it deletes the items'
    /// string handles, and frees the `DRAGINFO`, unless a window of this
    /// program is the source, which does that itself. For the targets that
    /// are Warpine's, and `DM_DROP`'s default processing.
    pub(super) fn drop_taken(&self, pdinfo: u32) {
        self.delete_item_strings(pdinfo);
        let source = self.drag_header(pdinfo).map_or(0, |h| h.hwnd_source);
        let is_freed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if wm.drag.is_of_files(pdinfo) { wm.drag.freed_by_target.insert(pdinfo); }
            let is_ours = wm.drag.in_drag(pdinfo) || source != 0 && !wm.is_foreign(source) && !wm.drag.left_to_target.contains(&pdinfo);
            !is_ours && wm.forget_draginfo(pdinfo)
        };
        if is_freed { self.drag_block_free(pdinfo); }
    }

    /// `DM_RENDERCOMPLETE`'s default processing: the window that the item
    /// of the `DRAGTRANSFER` at `pdxfer` came from hears that the target
    /// failed (`DM_ENDCONVERSATION`), so that it lets go of what it made.
    pub(super) fn render_complete_default(&self, tid: u32, pdxfer: u32) -> ApiResult {
        let pditem = self.read_transfer(pdxfer, &self.transfer_layout().0).map_or(0, |t| t.pditem);
        if !self.item_ok(pditem) { return ApiResult::Normal(0); }
        let field = |off: u32| self.guest_read::<u32>(pditem.wrapping_add(off)).unwrap_or(0);
        match field(DIT_HWND_ITEM) {
            0 => ApiResult::Normal(0),
            to => self.win_send_msg(tid, to, DM_ENDCONVERSATION, field(DIT_ITEM_ID).into(), DMFL_TARGETFAIL.into()),
        }
    }

    /// The drop of `pdinfo` on `DrgAcceptDroppedFiles` window `hwnd`, from
    /// item `first` on (`retry`: how to try `first` again, `tries` times so
    /// far): each file copied or moved, `DM_DRAGFILECOMPLETE` or
    /// `DM_DRAGERROR` to the window and `DM_ENDCONVERSATION` to the source.
    /// A failure stops here until the window answers `DM_DRAGERROR`
    /// ([`Self::drop_file_answered`]).
    fn drop_files_from(&self, tid: u32, hwnd: u32, pdinfo: u32, first: u32, mut retry: Option<DropRetry>, mut tries: u32) -> ApiResult {
        let Some(accept) = self.shared.window_mgr.lock_or_recover().drag.accept_files.get(&hwnd).cloned() else {
            return ApiResult::Normal(0);
        };
        let Some(n) = self.info_items(pdinfo) else { return ApiResult::Normal(0) };
        let n = n.min(MAX_DRAG_ITEMS);
        let item = |i: u32| pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(i * DRAGITEM_SIZE);
        let op = self.accepted_op(&accept, pdinfo);
        let mut steps = self.accept_emphasis_steps(tid, hwnd, pdinfo, false);
        for i in first..n {
            let it = item(i);
            let Some(op) = op.filter(|_| self.accepts_item(&accept, it)) else {
                self.end_conversation(pdinfo, i, DMFL_TARGETFAIL);
                continue;
            };
            let dir = self.hstr_text(self.item_hstr(it, DIT_CONTAINER));
            let named = self.item_hstr(it, DIT_SOURCE);
            let name = if named != 0 { self.hstr_text(named) } else { String::new() };
            let target = self.hstr_text(self.item_hstr(it, DIT_TARGET));
            let target = match retry.take() {
                Some(DropRetry::Name(new)) => new,
                other => {
                    retry = other;
                    if target.is_empty() { name.clone() } else { target }
                }
            };
            let src = join_dir(&dir, &name);
            let dst = match &accept.path { Some(p) => join_dir(p, &target), None => target };
            // Its source keeps the file's name to itself: it makes the file.
            if named == 0 {
                let Some((ask, drop)) = self.ask_for_file(tid, hwnd, (pdinfo, i), &dst, op) else {
                    self.end_conversation(pdinfo, i, DMFL_TARGETFAIL);
                    continue;
                };
                steps.extend(ask);
                return self.start_chain(CallChain::new(tid, steps, false, ChainThen::DropRender { hwnd, drop, pdinfo, item: i }));
            }
            let rc = self.make_file(&src, &dst, op == DO_MOVE, retry.take() == Some(DropRetry::Replace));
            let hstr = self.hstr_add_text(tid, &dst).unwrap_or(0);
            if rc == NO_ERROR {
                let flags = DF_SUCCESSFUL | if op == DO_MOVE { DF_MOVE } else { 0 };
                steps.extend(self.dde_send_steps(tid, hwnd, DM_DRAGFILECOMPLETE, hstr, flags));
                self.end_conversation(pdinfo, i, DMFL_TARGETSUCCESSFUL);
                tries = 0;
                continue;
            }
            let fop = if op == DO_MOVE { DFF_MOVE } else { DFF_COPY };
            steps.extend(self.dde_send_steps(tid, hwnd, DM_DRAGERROR, (rc & 0xFFFF) | fop << 16, hstr));
            return self.start_chain(CallChain::new(tid, steps, false, ChainThen::DropFileError { hwnd, pdinfo, item: i, tries }));
        }
        if self.all_files_asked_for(hwnd, pdinfo) { self.drop_taken(pdinfo); }
        if steps.is_empty() { return ApiResult::Normal(0); }
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(0)))
    }

    /// Tell the source of the drag at `pdinfo` that its items from `item`
    /// on failed (`DM_ENDCONVERSATION` with `DMFL_TARGETFAIL`).
    pub(crate) fn fail_drop_items_from(&self, pdinfo: u32, item: u32) {
        for i in item..self.info_items(pdinfo).unwrap_or(0) { self.end_conversation(pdinfo, i, DMFL_TARGETFAIL); }
    }

    /// The window answered `DM_DRAGERROR` for item `item` (EDM/2,
    /// `DM_DRAGERROR`): `DME_IGNORECONTINUE` (or FALSE) goes on with the
    /// next file, `DME_IGNOREABORT` ends the drop, `DME_RETRY` tries it
    /// again, `DME_REPLACE` replaces the file at the destination, and any
    /// other value is the HSTR of a new name to try. A file that failed
    /// [`MAX_DROP_RETRIES`] times is given up.
    pub(crate) fn drop_file_answered(&self, chain: &CallChain, hwnd: u32, pdinfo: u32, item: u32, tries: u32) -> ChainEnd {
        if chain.last == DME_IGNOREABORT && !chain.stopped {
            self.give_up_drop(hwnd, pdinfo, item);
            return ChainEnd::Return(0);
        }
        let (next, retry) = match self.drop_retry(chain.last).filter(|_| !chain.stopped) {
            Some(r) if tries < MAX_DROP_RETRIES => (item, Some(r)),
            _ => { self.end_conversation(pdinfo, item, DMFL_TARGETFAIL); (item + 1, None) }
        };
        // The next file has tries of its own.
        let tries = if retry.is_some() { tries + 1 } else { 0 };
        super::helpmgr::chain_end(self.drop_files_from(chain.tid, hwnd, pdinfo, next, retry, tries))
    }

    /// No more files of the drop of `pdinfo` on window `hwnd`, from `item`
    /// on, are taken: the source hears that they failed.
    pub(super) fn give_up_drop(&self, hwnd: u32, pdinfo: u32, item: u32) {
        // The items the block was registered with (cditem is a USHORT:
        // reading 32 bits took the reserved word too and walked past the
        // block).
        self.fail_drop_items_from(pdinfo, item);
        self.stop_waiting_for(hwnd, pdinfo, item);
        if self.all_files_asked_for(hwnd, pdinfo) { self.drop_taken(pdinfo); }
    }

    /// How `DM_DRAGERROR`'s `answer` says that the file is tried again
    /// (`None`: it is not).
    pub(super) fn drop_retry(&self, answer: u32) -> Option<DropRetry> {
        match answer {
            0 | DME_IGNORECONTINUE | DME_IGNOREABORT => None,
            DME_RETRY => Some(DropRetry::Again),
            DME_REPLACE => Some(DropRetry::Replace),
            h => Some(self.hstr_text(h)).filter(|s| !s.is_empty()).map(DropRetry::Name),
        }
    }

    /// The source of item `item` was asked to make its file
    /// ([`Self::ask_for_file`]): on with the next, or this one again where
    /// it lets the target do it and has named the file.
    pub(crate) fn drop_render_answered(&self, chain: &CallChain, hwnd: u32, drop: u32, (pdinfo, item): (u32, u32)) -> ChainEnd {
        let mut next = item + 1;
        if chain.last == 0 || chain.stopped {
            let it = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(item * DRAGITEM_SIZE);
            if self.file_refused(drop, item) && self.item_hstr(it, DIT_SOURCE) != 0 { next = item; }
            else { self.end_conversation(pdinfo, item, DMFL_TARGETFAIL); }
        }
        super::helpmgr::chain_end(self.drop_files_from(chain.tid, hwnd, pdinfo, next, None, 0))
    }

    /// `DrgQueryDraginfoPtrFromDragitem(pditem)`.
    pub(crate) fn drg_info_from_item(&self, tid: u32, pditem: u32) -> ApiResult {
        let info = self.shared.window_mgr.lock_or_recover().drag.info_of_item(pditem);
        info.map_or_else(|| self.pm_fail(tid, PMERR_INVALID_PARAMETERS), |(b, _)| ApiResult::Normal(b))
    }

    /// `DrgAllocDragtransfer(cdxfer)`: `cdxfer` zeroed `DRAGTRANSFER`s, `cb`
    /// set.
    pub(crate) fn drg_alloc_dragtransfer(&self, vcpu: u32, n: u32) -> ApiResult {
        if n == 0 || n > MAX_DRAG_TRANSFERS { return self.pm_fail(vcpu, PMERR_PARAMETER_OUT_OF_RANGE); }
        // At the program's width (round nine W4).
        let one = self.dragtransfer_size();
        let size = n * one;
        let Some(base) = self.drag_block_alloc(size) else {
            return self.pm_fail(vcpu, PMERR_INSUFFICIENT_MEMORY);
        };
        for i in 0..n { self.write_out::<u32>(base.wrapping_add(i.wrapping_mul(one)), one); }
        self.shared.window_mgr.lock_or_recover().drag.transfers.insert(base, n);
        ApiResult::Normal(base)
    }

    /// `DrgFreeDragtransfer(pdxfer)`: the array it starts — this
    /// process's own, or one in the session's arena another program gave
    /// it (`DrgSendTransferMsg`), whose hold it lets go.
    pub(crate) fn drg_free_dragtransfer(&self, vcpu: u32, p: u32) -> ApiResult {
        // A copy of another program's array: what it holds goes back
        // first, and the array is let go with it (round nine follow-ups).
        if self.shared.window_mgr.lock_or_recover().drag.mirrors.contains_key(&p) {
            return self.drag_ok(vcpu, self.drop_mirror(p), PMERR_MEMORY_DEALLOCATION_ERR);
        }
        let own = self.shared.window_mgr.lock_or_recover().drag.transfers.remove(&p).is_some();
        let ok = if own { self.drag_block_free(p) } else { in_arena(p) && self.arena_free(p) == Some(NO_ERROR) };
        self.drag_ok(vcpu, ok, PMERR_MEMORY_DEALLOCATION_ERR)
    }

    /// The `DRAGTRANSFER` layout of this program's width.
    fn transfer_layout(&self) -> (TransferLayout, TransferLayout) {
        if self.is_we() { (TRANSFER_WE, TRANSFER_32) } else { (TRANSFER_32, TRANSFER_WE) }
    }

    /// The record at `at`, laid out as `lay` says.
    fn read_transfer(&self, at: u32, lay: &TransferLayout) -> Option<TransferRecord> {
        let word = |off: u32| self.guest_read::<u32>(at.checked_add(off)?);
        let half = |off: u32| self.guest_read::<u16>(at.checked_add(off)?);
        // A WE program's pditem points into the arena, below 4 GB; one past
        // it names nothing the other width can reach.
        let pditem = if lay.pditem_wide {
            u32::try_from(self.guest_read::<u64>(at.checked_add(DT_PDITEM)?)?).unwrap_or(0)
        } else {
            word(DT_PDITEM)?
        };
        Some(TransferRecord { hwnd_client: word(DT_HWND_CLIENT)?, pditem, rmf: word(lay.rmf)?, render_to: word(lay.render_to)?,
                              target_info: word(lay.target_info)?, operation: half(lay.operation)?, reply: half(lay.reply)? })
    }

    /// Write `r` into the record at `at`, laid out as `lay` says (`cb`
    /// left as it is).
    fn write_transfer(&self, at: u32, lay: &TransferLayout, r: &TransferRecord) {
        let put = |off: u32, v: u32| { self.write_out::<u32>(at.wrapping_add(off), v); };
        put(DT_HWND_CLIENT, r.hwnd_client);
        if lay.pditem_wide { self.write_out::<u64>(at.wrapping_add(DT_PDITEM), u64::from(r.pditem)); } else { put(DT_PDITEM, r.pditem); }
        put(lay.rmf, r.rmf);
        put(lay.render_to, r.render_to);
        put(lay.target_info, r.target_info);
        self.write_out::<u16>(at.wrapping_add(lay.operation), r.operation);
        self.write_out::<u16>(at.wrapping_add(lay.reply), r.reply);
    }

    /// Copy `n` records from `from` (laid out as `a`) to `to` (as `b`).
    fn copy_transfers(&self, from: u32, a: &TransferLayout, to: u32, b: &TransferLayout, n: u32) {
        for i in 0..n {
            if let Some(r) = self.read_transfer(from.wrapping_add(i * a.size), a) {
                self.write_transfer(to.wrapping_add(i * b.size), b, &r);
            }
        }
    }

    /// mp1 of a rendering message another program sent or posted to this
    /// one: a `DRAGTRANSFER` of the other width (its `cb` says which) is
    /// given to the window as a record of a copy at this program's width,
    /// filled from the array again at each message (round nine follow-ups).
    /// Anything else is passed on as it is.
    pub(super) fn transfer_for_receiver(&self, msg: u32, mp1: u64) -> u64 {
        let Ok(p) = u32::try_from(mp1) else { return mp1 };
        if !carries_transfer(msg) || !in_arena(p) || self.transfer_block(p).is_some() { return mp1; }
        let (own, other) = self.transfer_layout();
        if self.guest_read::<u32>(p) != Some(other.size) { return mp1; }
        // The block of the session's arena it lies in, given to this process.
        let me = self.shared.process_id();
        let Some((base, size)) = self.shared.with_arena_table(|t, _, _| {
            t.containing(p - super::constants::SHARED_ARENA_BASE).filter(|b| b.held_by(me)).map(|b| (b.addr(), b.size))
        }).ok().flatten() else { return mp1 };
        let rel = p - base;
        if !rel.is_multiple_of(other.size) { return mp1; }
        let index = rel / other.size;
        let known = self.shared.window_mgr.lock_or_recover().drag.mirrors.iter()
            .find(|(_, m)| m.original == base).map(|(&c, m)| (c, m.n));
        let (copy, n) = match known {
            Some(k) => k,
            None => {
                // Its records: those from the block's start that say so.
                let n = (0..(size / other.size).min(MAX_DRAG_TRANSFERS))
                    .take_while(|&i| self.guest_read::<u32>(base + i * other.size) == Some(other.size))
                    .count() as u32;
                if index >= n { return mp1; }
                let oldest = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    if wm.drag.mirrors.len() >= MAX_TRANSFER_MIRRORS { wm.drag.mirrors.keys().min().copied() } else { None }
                };
                if let Some(oldest) = oldest { self.drop_mirror(oldest); }
                let Some(copy) = self.drag_block_alloc(n * own.size) else { return mp1 };
                for i in 0..n { self.write_out::<u32>(copy + i * own.size, own.size); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.drag.transfers.insert(copy, n);
                wm.drag.mirrors.insert(copy, TransferMirror { original: base, n });
                (copy, n)
            }
        };
        if index >= n { return mp1; }
        self.copy_transfers(base, &other, copy, &own, n);
        u64::from(copy + index * own.size)
    }

    /// Write every copy of another program's `DRAGTRANSFER`s back into
    /// its array (before this program answers a message it was sent).
    pub(super) fn mirror_back(&self) {
        let mirrors: Vec<(u32, TransferMirror)> =
            self.shared.window_mgr.lock_or_recover().drag.mirrors.iter().map(|(&c, &m)| (c, m)).collect();
        let (own, other) = self.transfer_layout();
        for (copy, m) in mirrors { self.copy_transfers(copy, &own, m.original, &other, m.n); }
    }

    /// mp1 of a rendering message this program sends or posts to another:
    /// a record of a copy is the other program's own record again, with
    /// what this one changed written back.
    fn transfer_for_sender(&self, mp1: u32) -> u32 {
        let (own, other) = self.transfer_layout();
        let found = self.shared.window_mgr.lock_or_recover().drag.mirrors.iter()
            .find(|&(&c, m)| mp1 >= c && mp1 < c + m.n * own.size && (mp1 - c).is_multiple_of(own.size))
            .map(|(&c, &m)| (c, m));
        let Some((copy, m)) = found else { return mp1 };
        self.copy_transfers(copy, &own, m.original, &other, m.n);
        m.original + (mp1 - copy) / own.size * other.size
    }

    /// Let go of the copy at `copy`: written back, freed, and the array it
    /// copies let go of.
    fn drop_mirror(&self, copy: u32) -> bool {
        let Some(m) = self.shared.window_mgr.lock_or_recover().drag.mirrors.get(&copy).copied() else { return false };
        let (own, other) = self.transfer_layout();
        self.copy_transfers(copy, &own, m.original, &other, m.n);
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.drag.mirrors.remove(&copy);
            wm.drag.transfers.remove(&copy);
        }
        let freed = self.drag_block_free(copy);
        self.arena_free(m.original) == Some(NO_ERROR) && freed
    }

    /// The start of this process's `DRAGTRANSFER` array that `pdxfer` lies
    /// in.
    fn transfer_block(&self, pdxfer: u32) -> Option<u32> {
        let one = self.dragtransfer_size();
        self.shared.window_mgr.lock_or_recover().drag.transfers.iter()
            .find(|&(&b, &n)| pdxfer >= b && pdxfer < b.saturating_add(n * one))
            .map(|(&b, _)| b)
    }

    /// The `DRAGTRANSFER` array the record at `p` lies in: one of this
    /// process's (a copy of another width's array too), or another
    /// program's in the session's arena that this process holds.
    pub(super) fn transfer_array(&self, p: u32) -> Option<std::ops::Range<u32>> {
        if let Some(start) = self.transfer_block(p) {
            let n = self.shared.window_mgr.lock_or_recover().drag.transfers.get(&start).copied()?;
            return Some(start..start.saturating_add(n.saturating_mul(self.dragtransfer_size())));
        }
        if !in_arena(p) { return None; }
        let me = self.shared.process_id();
        self.shared.with_arena_table(|t, _, _| {
            t.containing(p - super::constants::SHARED_ARENA_BASE).filter(|b| b.held_by(me)).map(|b| b.addr()..b.addr().saturating_add(b.size))
        }).ok().flatten()
    }

    /// A `DRAGTRANSFER`'s size at this program's width (round nine W4).
    fn dragtransfer_size(&self) -> u32 {
        if self.is_we() { DRAGTRANSFER_SIZE_WE } else { DRAGTRANSFER_SIZE }
    }

    /// `DrgSendTransferMsg` / `DrgPostTransferMsg` (`post`) to window
    /// `hwnd`, mp1 a `DRAGTRANSFER`: for another program's window the
    /// array is given to its process first, then the message is sent or
    /// posted through the desktop server. `None` for this program's
    /// windows, which take the ordinary path.
    pub(crate) fn drg_transfer_to_other(&self, tid: u32, a: &[u32], post: bool) -> Option<ApiResult> {
        let (hwnd, msg, mp1, mp2) = (a[0], a[1], a[2], a[3]);
        if !self.shared.window_mgr.lock_or_recover().is_foreign(hwnd) { return None; }
        // A copy's record goes back as the other program's own.
        let mp1 = if carries_transfer(msg) { self.transfer_for_sender(mp1) } else { mp1 };
        if let Some(block) = self.transfer_block(mp1)
            && let Some(info) = self.describe_remote(tid, hwnd) {
            self.give_drag_block(block, info.pid);
        }
        // What a printer object says of its printer.
        let dest = if carries_print_dest(msg) && mp2 != 0 {
            let given = self.print_dest_block(mp2).filter(|&b| {
                let is_given = self.describe_remote(tid, hwnd).is_some_and(|i| self.give_drag_block(b, i.pid));
                if !is_given { self.drag_block_free(b); }
                is_given
            });
            let Some(b) = given else { return Some(self.pm_fail(tid, PMERR_INVALID_PARAMETERS)) };
            b
        } else { 0 };
        let mp2 = if dest != 0 { dest } else { mp2 };
        let arg = |off: u64| match off { 4 => hwnd, 8 => msg, 12 => mp1, 16 => mp2, _ => 0 };
        let ordinal = if post { super::pm_remote::ORD_POST_MSG } else { super::pm_remote::ORD_SEND_MSG };
        let r = self.remote_pmwin(tid, ordinal, &arg);
        // The receiver holds it from here on.
        if dest != 0 { self.drag_block_free(dest); }
        r
    }

    /// `DrgPushDraginfo(pdinfo, hwndDest)`: give the `DRAGINFO` to the
    /// process of window `hwnd` — another program's, on the session's
    /// desktop; this program's need nothing.
    pub(crate) fn drg_push_draginfo(&self, vcpu: u32, pdinfo: u32, hwnd: u32) -> ApiResult {
        let (known, foreign) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.drag.infos.contains_key(&pdinfo), wm.is_foreign(hwnd))
        };
        if !known { return self.pm_fail(vcpu, PMERR_ACCESS_DENIED); }
        // check only: within the process nothing follows but the answer.
        if !foreign { return self.drag_ok(vcpu, self.pm_check_hwnd(vcpu, hwnd, false), PMERR_INVALID_HWND); }
        let given = self.describe_remote(vcpu, hwnd).is_some_and(|i| self.give_drag_block(pdinfo, i.pid));
        self.drag_ok(vcpu, given, PMERR_ACCESS_DENIED)
    }

    /// `DrgSendTransferMsg` / `DrgPostTransferMsg`: `fsReply` of the
    /// `DRAGTRANSFER` (mp1) set to 0 for the rendering messages, then an
    /// ordinary send or post (one process: nothing to give).
    pub(crate) fn drg_transfer_reset(&self, msg: u32, pdxfer: u32) {
        if matches!(msg, DM_RENDER | DM_RENDERCOMPLETE) || pdxfer != 0 {
            // Within an array Warpine made, at the start of one of its
            // records (round nine W4 review: a pointer into a record or
            // past the array's count wrote over other memory).
            let one = self.dragtransfer_size();
            let known = self.transfer_block(pdxfer).is_some_and(|b| (pdxfer - b).is_multiple_of(one));
            let reply = if self.is_we() { DT_FS_REPLY_WE } else { DT_FS_REPLY };
            if known { self.write_out::<u16>(pdxfer.wrapping_add(reply), 0); }
        }
    }

    /// `DrgPostTransferMsg`'s post: `msg` to `hwnd` with mp1 = the
    /// `DRAGTRANSFER`, mp2 = the flags.
    pub(crate) fn drg_post(&self, vcpu: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        let Some(wm) = self.checked_hwnd(vcpu, hwnd, false) else { return ApiResult::Normal(0) };
        // Within the queue's bound (code review 2026-12-04).
        ApiResult::Normal(u32::from(wm.post_msg(hwnd, msg, mp1, mp2)))
    }

    /// `DrgGetPS(hwnd)`: a presentation space for drawing target emphasis,
    /// as `WinGetPS` gives (drawn into the window's frame), while a drag is
    /// in progress for this program.
    pub(crate) fn drg_get_ps(&self, vcpu: u32, hwnd: u32) -> ApiResult {
        // Checked and acted on under one lock (ADR-0191 rule 2).
        let Some(mut wm) = self.checked_hwnd(vcpu, hwnd, false) else { return ApiResult::Normal(0); };
        if !wm.drag.is_dragging() { drop(wm); return self.pm_fail(vcpu, PMERR_NOT_DRAGGING); }
        let hps = wm.create_ps(hwnd);
        if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.origin = super::pm_types::PsOrigin::Cached; }
        ApiResult::Normal(hps)
    }

    /// `DrgReleasePS(hps)`, also once the drag is over: a space must not
    /// stay for that.
    pub(crate) fn drg_release_ps(&self, vcpu: u32, hps: u32) -> ApiResult {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let ok = wm.ps_map.get(&hps).is_some_and(|ps| ps.origin == super::pm_types::PsOrigin::Cached);
        if ok { wm.remove_ps(hps); }
        drop(wm);
        self.drag_ok(vcpu, ok, PMERR_INV_HPS)
    }

    /// `DrgQueryDragStatus()`.
    pub(crate) fn drg_query_drag_status(&self) -> ApiResult {
        let wm = self.shared.window_mgr.lock_or_recover();
        let is_heard = wm.drag.heard.is_some_and(|m| m.is_foreign);
        ApiResult::Normal(if wm.drag.session.is_some() || is_heard { DGS_DRAGINPROGRESS }
                          else if wm.drag.lazy.is_some() { super::pm_lazydrag::DGS_LAZYDRAGINPROGRESS } else { 0 })
    }

    /// `DrgSetDragPointer(pdinfo, hptr)`: the pointer over the present
    /// target while it takes the drop.
    pub(crate) fn drg_set_drag_pointer(&self, vcpu: u32, pdinfo: u32, hptr: u32) -> ApiResult {
        let shape = self.shared.pointers.lock_or_recover().shape(hptr);
        let Some(shape) = shape.filter(|_| hptr != 0) else { return self.pm_fail(vcpu, PMERR_INVALID_HPTR) };
        let set = self.set_target_look(pdinfo, vec![(DRAG_LOOK_POINTER, shape)]);
        self.drag_ok(vcpu, set, PMERR_NOT_DRAGGING)
    }

    /// The present target chose how the drag of `pdinfo` looks over it: here,
    /// or, for a window that hears of another program's drag, there. FALSE
    /// when there is no such drag.
    fn set_target_look(&self, pdinfo: u32, looks: Vec<(u8, PointerShape)>) -> bool {
        let (own, heard) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            (wm.drag.session.is_some_and(|s| s.pdinfo == pdinfo), wm.drag.heard.filter(|m| m.is_foreign && m.pdinfo == pdinfo))
        };
        if own {
            for (look, shape) in looks { self.target_looks(None, pdinfo, look, shape); }
            return true;
        }
        let (Some(m), Some(link)) = (heard, self.shared.desktop_link.get()) else { return false };
        let source = self.drag_header(pdinfo).map_or(0, |h| h.hwnd_source);
        source != 0 && looks.into_iter().all(|(look, shape)| link.notify(source, WinCall::DragLook {
            target: m.hwnd, pdinfo, look, shape: crate::gui::pointer::to_protocol(Some(shape)),
        }))
    }

    /// Keep `shape` as the drag's look over its present target, which is
    /// `target` when another program says so.
    pub(super) fn target_looks(&self, target: Option<u32>, pdinfo: u32, look: u8, shape: PointerShape) {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.drag.session.is_some_and(|s| s.pdinfo == pdinfo && target.is_none_or(|t| s.target_pid != 0 && s.target == t)) { return; }
        let kept = match look {
            DRAG_LOOK_ACCEPTED => &mut wm.drag.look.accepted,
            DRAG_LOOK_REFUSED => &mut wm.drag.look.refused,
            _ => &mut wm.drag.look.pointer,
        };
        *kept = Some(shape);
    }

    /// Show the drag's pointer: what the target chose, else what the drag
    /// began with; without either the illegal sign unless the window under
    /// it accepts the drop.
    fn drag_feedback(&self, accept: bool) {
        let (picture, pointer) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let (look, image) = (&wm.drag.look, wm.drag.image.as_ref());
            let pointer = wm.drag.session.map_or(0, |s| s.pointer);
            (if accept {
                look.pointer.clone().or_else(|| look.accepted.clone())
                    .or_else(|| image.filter(|_| pointer == 0).map(|i| i.accepted.clone()))
            } else {
                look.refused.clone().or_else(|| image.map(|i| i.refused.clone()))
            }, pointer)
        };
        let shape = if let Some(p) = picture { p } else {
            let mgr = self.shared.pointers.lock_or_recover();
            if accept {
                let h = if pointer != 0 { pointer } else { mgr.current() };
                mgr.shape(h).unwrap_or(super::pm_pointer::system_shape(SPTR_ARROW))
            } else {
                super::pm_pointer::system_shape(SPTR_ILLEGAL)
            }
        };
        let wm = self.shared.window_mgr.lock_or_recover();
        if let Some(tx) = &wm.gui_tx { let _ = tx.send(crate::gui::GUIMessage::SetPointer(Some(shape))); }
    }

    /// `DrgDrag(hwndSource, pdinfo, pdimg, cdimg, vkTerminate, pRsvd)`:
    /// start the drag and go on with it until the drop (see the module
    /// comment). Returns the target window, or NULLHANDLE.
    pub(crate) fn drg_drag(&self, vcpu: u32, source: u32, pdinfo: u32, pdimg: u32, cdimg: u32, vk_terminate: u32)
        -> ApiResult {
        let Some(offsets) = self.drag_offsets(pdimg, cdimg) else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        let picture = DragPicture { image: self.drag_image(pdimg, cdimg), offsets };
        self.start_drag(vcpu, source, pdinfo, vk_terminate, None, picture)
    }

    /// `DrgSetDragImage(pdinfo, pdimg, cdimg, pRsvd)`: the picture of the
    /// running drag of `pdinfo` over the present target.
    pub(crate) fn drg_set_drag_image(&self, vcpu: u32, pdinfo: u32, pdimg: u32, cdimg: u32) -> ApiResult {
        let known = self.shared.window_mgr.lock_or_recover().drag.infos.contains_key(&pdinfo);
        if !known { return self.pm_fail(vcpu, PMERR_ACCESS_DENIED); }
        let Some(image) = self.drag_image(pdimg, cdimg) else { return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS) };
        let set = self.set_target_look(pdinfo, vec![(DRAG_LOOK_ACCEPTED, image.accepted), (DRAG_LOOK_REFUSED, image.refused)]);
        self.drag_ok(vcpu, set, PMERR_NOT_DRAGGING)
    }

    /// Start a drag (`DrgDrag`; `files`: `DrgDragFiles`'s, with the pointer
    /// shown over a target that accepts).
    fn start_drag(&self, vcpu: u32, source: u32, pdinfo: u32, vk_terminate: u32, files: Option<u32>, picture: DragPicture)
        -> ApiResult {
        let Some(button) = drag_button(vk_terminate) else {
            return self.pm_fail(vcpu, PMERR_INVALID_PARAMETERS);
        };
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let captured = wm.capture.hwnd();
            let error = if !wm.is_window(source) {
                PMERR_INVALID_HWND
            } else if !wm.drag.infos.contains_key(&pdinfo) {
                PMERR_INVALID_PARAMETERS
            } else if wm.drag.session.is_some() || wm.drag.lazy.is_some() || (captured != 0 && captured != source) {
                // Not during another drag, modal or lazy (ADR-0045
                // addendum), nor while another window has the mouse.
                PMERR_ALREADY_DRAGGING
            } else { NO_ERROR };
            if error != NO_ERROR {
                drop(wm);
                return self.pm_fail(vcpu, error);
            }
            let default_op = self.guest_read::<u16>(pdinfo.wrapping_add(DI_OPERATION)).unwrap_or(DO_DEFAULT);
            // Chains are keyed by vCPU, as WinSendMsg's are.
            wm.drag.session = Some(DragSession { source, pdinfo, button, target: 0, reply: DOR_NODROP, never: false,
                                                 pointer: files.unwrap_or(0), default_op, tid: vcpu, target_pid: 0,
                                                 awaiting: false, files: files.is_some() });
            wm.drag.run = DragRun::default();
            (wm.drag.image, wm.drag.offsets) = (picture.image, picture.offsets);
            wm.drag.look = TargetLook::default();
            // The drag loop takes the pointer from here on.
            wm.drop_pointer_input();
        }
        if self.guest_read::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE)) == Some(0) {
            self.write_out::<u32>(pdinfo.wrapping_add(DI_HWND_SOURCE), source);
        }
        let at = self.shared.window_mgr.lock_or_recover().key_state.pointer.get();
        {
            let mut f = self.shared.drag_channel.feed.lock_or_recover();
            // Input since WM_BEGINDRAG stays (a release may have come
            // already); without one the drag starts where the pointer is.
            if f.armed.is_none() {
                *f = DragFeed { pos: at, moved: true, ..DragFeed::default() };
            }
            f.armed = None;
            f.active = true;
        }
        self.drag_continue()
    }

    /// Wait for the next drag input, or a message another program sent
    /// the dragging thread.
    fn drag_wait(&self, tid: u32, button: u8) -> FeedStep {
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid);
        let _reading = self.reading_of(hmq);
        let ch = &self.shared.drag_channel;
        let mut f = ch.feed.lock_or_recover();
        loop {
            if f.cancelled { f.cancelled = false; return FeedStep::Cancel; }
            if f.help { f.help = false; return FeedStep::Help; }
            // The window a drag before this one was left over hears of that
            // first, or it would take its DM_DRAGLEAVE for this drag's.
            if let Some(s) = hmq.and_then(|h| {
                let wm = self.shared.window_mgr.lock_or_recover();
                if wm.drag.late_leaves.is_empty() { None } else { wm.take_sent(h) }
            }) {
                return FeedStep::Sent(s);
            }
            if f.moved { f.moved = false; return FeedStep::Move(f.pos); }
            if let Some(b) = f.released.take() {
                if b == button { return FeedStep::Release(b); }
                continue;
            }
            if self.interrupted() { return FeedStep::Interrupted; }
            if let Some(s) = hmq.and_then(|h| self.shared.window_mgr.lock_or_recover().take_sent(h)) {
                return FeedStep::Sent(s);
            }
            f = ch.cond.wait_timeout(f, FEED_WAIT).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
    }

    /// The thread of queue `hmq` waits in a drag: its messages wait for
    /// that, and the program answers (ADR-0231).
    fn reading_of(&self, hmq: Option<u32>) -> Option<super::pm_answering::Reading> {
        let queue = hmq.and_then(|h| self.shared.window_mgr.lock_or_recover().get_mq(h))?;
        Some(super::pm_answering::Reading::of(&queue))
    }

    /// How the window under the pointer takes part: its procedure is
    /// called (a guest window), its owner is asked (a container: `CN_*`), or
    /// it never accepts (other built-in controls, a frame's chrome). `lazy`:
    /// the step of a lazy drag, whose drop a container tells its owner as
    /// `CN_DROPNOTIFY` with a `CNRLAZYDRAGINFO` in place of `CN_DROP`.
    pub(super) fn drag_step(&self, target: u32, msg: u32, pdinfo: u32, pos: (i32, i32), local: (i32, i32),
                            lazy: bool) -> Option<CallStep> {
        let pfn = self.shared.window_mgr.lock_or_recover().get_window(target)?.pfn_wp;
        let mp2 = if msg == DM_DRAGOVER { (pos.0 as u16 as u32) | ((pos.1 as u16 as u32) << 16) } else { 0 };
        // A palette's colour or wallpaper (ADR-0208), and a window of
        // DrgAcceptDroppedFiles: Warpine answers for them.
        if matches!(msg, DM_DRAGOVER | DM_DROP) && self.palette_item(pdinfo).is_some() {
            // Over a font dialog's sample: the sample's, though a static
            // control lets the pointer through (ADR-0218).
            let hwnd = self.shared.window_mgr.lock_or_recover().font_sample_at(target, pos).unwrap_or(target);
            return Some(CallStep::Builtin { hwnd, msg, mp1: pdinfo, mp2 });
        }
        if self.shared.window_mgr.lock_or_recover().drag.accept_files.contains_key(&target) {
            return Some(CallStep::Builtin { hwnd: target, msg, mp1: pdinfo, mp2 });
        }
        if pfn != 0 {
            // A subclassed container's procedure that hands the message on
            // asks the owner then (`forwarded_drag_message`).
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if lazy {
                wm.drag.forwarded_lazy = Some((target, pdinfo));
            } else if wm.drag.forwarded_lazy == Some((target, pdinfo)) {
                wm.drag.forwarded_lazy = None;
            }
            drop(wm);
            return Some(CallStep::send(pfn, target, msg, pdinfo, mp2));
        }
        self.drag_owner_step(target, msg, pdinfo, local, lazy)
    }

    /// The call that asks the owner of container or value set `target`
    /// about a drag's message `msg` at its own point `local`; `None` for
    /// any other window, or one whose owner has no procedure.
    fn drag_owner_step(&self, target: u32, msg: u32, pdinfo: u32, local: (i32, i32), lazy: bool) -> Option<CallStep> {
        let (class, owner_proc, owner, id) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let w = wm.get_window(target)?;
            let owner = wm.notify_target(target);
            (w.class_name.clone(), wm.get_window(owner).map_or(0, |o| o.pfn_wp), owner, w.id)
        };
        if owner_proc == 0 || owner == target { return None; }
        if class == super::pm_valueset::CLASS_VALUESET {
            // A value set asks its owner (VN_*) with a VSDRAGINFO.
            let (code, at) = match msg {
                DM_DRAGOVER => (VN_DRAGOVER, self.valueset_drop_item(target, local)),
                DM_DRAGLEAVE => (VN_DRAGLEAVE, 0),
                // "Sent only when an item is dropped on an item that has
                // the VIA_DROPONABLE attribute."
                _ => match self.valueset_drop_item(target, local) { 0 => return None, at => (VN_DROP, at) },
            };
            return Some(CallStep::Guest {
                proc_addr: owner_proc, args: vec![owner, WM_CONTROL, (code << 16) | (id & 0xFFFF), 0],
                block: self.cnr_block(vec![pdinfo, at], super::pm_structs::cnr::FIRST_POINTER, false),
                block_arg: 3, stop_on_true: false, window: owner, wide: None, raised: 0, qmsg: None, whole: Vec::new(), second: 0,
            });
        }
        if class != super::pm_container::CLASS_CONTAINER { return None; }
        let (code, rec) = match msg {
            DM_DRAGOVER => {
                let (code, rec, emph) = self.container_drag_target(target, local);
                self.shared.window_mgr.lock_or_recover().drag.cnr_pending = Some((target, emph));
                (code, rec)
            }
            DM_DRAGLEAVE => {
                self.set_container_target(target, None);
                (super::pm_container::CN_DRAGLEAVE, 0)
            }
            _ => {
                self.set_container_target(target, None);
                let code = if lazy { super::pm_container::CN_DROPNOTIFY } else { super::pm_container::CN_DROP };
                (code, self.container_record_at(target, local))
            }
        };
        // CN_DROPNOTIFY's CNRLAZYDRAGINFO adds the window dropped on.
        let block = if code == super::pm_container::CN_DROPNOTIFY { vec![pdinfo, rec, target] } else { vec![pdinfo, rec] };
        // CNRDRAGINFO / CNRLAZYDRAGINFO at the program's width (round seven W3).
        let block = self.cnr_block(block, super::pm_structs::cnr::TWO_POINTERS, false);
        Some(CallStep::Guest {
            proc_addr: owner_proc, args: vec![owner, WM_CONTROL, (code << 16) | (id & 0xFFFF), 0],
            block, block_arg: 3, stop_on_true: false, window: owner, wide: None, raised: 0, qmsg: None, whole: Vec::new(), second: 0,
        })
    }

    /// `DM_DRAGOVER` (`mp2` the pointer's desktop point), `DM_DRAGLEAVE`
    /// or `DM_DROP` (the point in the `DRAGINFO`) that reached the built-in
    /// procedure of container or value set `hwnd`: a subclass handed it on,
    /// or a program sent it. Its owner is asked, as for one that is not
    /// subclassed, and the owner's answer is the message's (round
    /// thirty-seven: a subclassed container took no drop). `None` for
    /// another window or message, and for a `DRAGINFO` that is no drag's
    /// this program knows: its owner is told of none.
    pub(crate) fn forwarded_drag_message(&self, tid: u32, hwnd: u32, msg: u32, pdinfo: u32, mp2: u32) -> Option<ApiResult> {
        let point = |x: u16, y: u16| (i32::from(x as i16), i32::from(y as i16));
        let pos = match msg {
            DM_DRAGOVER => point(mp2 as u16, (mp2 >> 16) as u16),
            DM_DROP => point(self.guest_read::<u16>(pdinfo.wrapping_add(DI_X_DROP))?,
                             self.guest_read::<u16>(pdinfo.wrapping_add(DI_Y_DROP))?),
            DM_DRAGLEAVE => (0, 0),
            _ => return None,
        };
        if msg != DM_DRAGLEAVE { self.info_items(pdinfo)?; }
        let (origin, lazy) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let origin = wm.window_origin(hwnd)?;
            let lazy = wm.drag.forwarded_lazy == Some((hwnd, pdinfo));
            if lazy && msg == DM_DROP { wm.drag.forwarded_lazy = None; }
            (origin, lazy)
        };
        let step = self.drag_owner_step(hwnd, msg, pdinfo, (pos.0 - origin.0, pos.1 - origin.1), lazy)?;
        Some(ApiResult::CallChain(Box::new(CallChain::new(tid, vec![step], false, ChainThen::ReturnLast))))
    }

    /// The owner of container `hwnd` answered its last `CN_DRAGOVER` /
    /// `CN_DRAGAFTER` with `reply` (`DOR_*` in the low word): the container
    /// shows the target emphasis when it is `DOR_DROP`.
    pub(super) fn container_drag_reply(&self, hwnd: u32, reply: u32) {
        let pending = self.shared.window_mgr.lock_or_recover().drag.cnr_pending.take();
        if let Some((h, emph)) = pending.filter(|p| p.0 == hwnd) {
            self.set_container_target(h, (reply & 0xFFFF == DOR_DROP).then_some(emph));
        }
    }

    /// The window under desktop point `pos` that takes the drag, with the
    /// point in its coordinates and, for another program's window, that
    /// program's process id: on the session's desktop the server names the
    /// frame on top (any program's) and the frame's program the window in
    /// it; else this program's windows. `(0, …)` for none.
    fn drag_target_at(&self, pos: (i32, i32)) -> (u32, (i32, i32), u32) {
        if let Some(link) = self.shared.desktop_link.get()
            && let Some(WinReply::Value(frame)) = link.call(SERVER_ADDRESS, WinCall::FrameAt { x: pos.0, y: pos.1 }) {
            if frame == 0 { return (0, (0, 0), 0); }
            if self.shared.window_mgr.lock_or_recover().is_foreign(frame) {
                let found = link.call(frame, WinCall::DragTarget { x: pos.0, y: pos.1 });
                return match found {
                    Some(WinReply::Windows { pid, hwnds }) if hwnds.len() == 1
                        && super::pm_types::handle_slot(hwnds[0]) == super::pm_types::handle_slot(frame) =>
                        (hwnds[0], (0, 0), pid),
                    _ => (0, (0, 0), 0),
                };
            }
        }
        let under = self.shared.window_mgr.lock_or_recover().window_under(pos.0, pos.1);
        under.map_or((0, (0, 0), 0), |(h, x, y)| (h, (x, y), 0))
    }

    /// Message `msg` of the conversation for the window `target` (of
    /// process `pid`, 0: this one): a call on another program's window,
    /// which is given the `DRAGINFO` first, or a call in a chain; `None`
    /// when the window never accepts.
    fn drag_action(&self, target: u32, pid: u32, msg: u32, pdinfo: u32, pos: (i32, i32), local: (i32, i32))
        -> Option<DragAction> {
        if pid == 0 {
            return self.drag_step(target, msg, pdinfo, pos, local, false).map(DragAction::Local);
        }
        // Given anew for each: a target may free its access before it
        // answers, and takes it again at the next message (round eighty: a
        // target that did was never asked twice, and took no drop). A
        // DRAGINFO outside the arena cannot reach another program.
        if msg != DM_DRAGLEAVE && !self.give_drag_block(pdinfo, pid) { return None; }
        Some(DragAction::Remote { hwnd: target, call: WinCall::Drag { msg, pdinfo, x: pos.0, y: pos.1 } })
    }

    /// End the drag: no session, input routed again, the pointer back.
    fn drag_end(&self, result: u32) -> ApiResult {
        let (session, help) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.drag.run = DragRun::default();
            wm.drag.image = None;
            wm.drag.offsets.clear();
            wm.drag.look = TargetLook::default();
            wm.drag.cnr_pending = None;
            (wm.drag.session.take(), wm.drag.help.take())
        };
        if let Some(s) = session { self.set_container_target(s.target, None); }
        *self.shared.drag_channel.feed.lock_or_recover() = DragFeed::default();
        self.drag_feedback(true);
        if let (Some(s), Some((hwnd, pid))) = (session, help) {
            self.post_drop_help(hwnd, pid, s.pdinfo);
        }
        // DrgDragFiles says that the drag began; its DRAGINFO goes with the
        // conversation after the drop, whose strings are the target's.
        if let Some(s) = session.filter(|s| s.files) {
            self.drag_files_over(s.pdinfo, (result != 0).then_some(s.target_pid));
            return ApiResult::Normal(1);
        }
        ApiResult::Normal(result)
    }

    /// The drag thread `tid` runs, if it runs one, is over: an exception
    /// left it (`callback_leave.rs`), or the thread ended in it (a window
    /// procedure it called exited the thread or trapped; code review
    /// 2026-12-12: the GUI kept every pointer event for the drag, so the
    /// program had no mouse any more). It ends as a cancelled one, `unmade`
    /// the messages its chain had still to send, but no call is made for
    /// it: a window that had been asked `DM_DRAGOVER`, and neither told of
    /// the drop nor that the drag left it, hears `DM_DRAGLEAVE` later
    /// ([`Self::leave_later`]).
    pub(super) fn drag_left(&self, tid: u32, unmade: usize) { let _ = self.drag_give_up(tid, unmade); }

    /// [`Self::drag_left`], and what the drag's call returns.
    fn drag_give_up(&self, tid: u32, unmade: usize) -> ApiResult {
        let (s, asked, waiting) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(s) = wm.drag.session.filter(|s| s.tid == tid) else { return ApiResult::Normal(0) };
            // F1 before it: no DM_DROPHELP for a drag given up.
            wm.drag.help = None;
            let run = &mut wm.drag.run;
            // The question to the window under the pointer is its step's
            // last message.
            let asked = !run.active || run.stage == DRAG_STAGE_NOTIFY || run.stage == DRAG_STAGE_OVER && unmade == 0 && run.actions.is_empty();
            (s, asked && s.target != 0, run.waiting.take())
        };
        if let (Some(id), Some(link)) = (waiting, self.shared.desktop_link.get()) { link.abandon_call(id); }
        if asked { self.leave_later(&s); }
        self.drag_end(0)
    }

    /// Tell the window under drag `s` `DM_DRAGLEAVE` without waiting: another
    /// program's by a call nobody waits for, this one's by a message its
    /// thread runs with those other programs send (as a host drop's). The
    /// memory of the `DRAGINFO` it names stays until then, though the
    /// source may free it at once ([`Self::late_leave_done`]).
    fn leave_later(&self, s: &DragSession) {
        use super::pm_remote::{SentKind, SentMessage};
        if s.target_pid != 0 {
            if let Some(link) = self.shared.desktop_link.get() {
                // best effort: a program that has gone has no window to tell.
                link.notify(s.target, WinCall::Drag { msg: DM_DRAGLEAVE, pdinfo: s.pdinfo, x: 0, y: 0 });
            }
            return;
        }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let m = SentMessage { id: None, hwnd: s.target, kind: SentKind::Drag { msg: DM_DRAGLEAVE, pdinfo: s.pdinfo, x: 0, y: 0 } };
        if wm.find_hmq_for_hwnd(s.target).is_some_and(|hmq| wm.queue_sent(hmq, m)) {
            wm.drag.late_leaves.entry(s.pdinfo).or_default().queued += 1;
        }
    }

    /// The `DM_DRAGLEAVE` of [`Self::leave_later`] was run: a `DRAGINFO` the
    /// program freed meanwhile goes now.
    pub(super) fn late_leave_done(&self, pdinfo: u32) {
        let is_freed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(l) = wm.drag.late_leaves.get_mut(&pdinfo) else { return };
            l.queued = l.queued.saturating_sub(1);
            l.is_running = false;
            // Another drag with the same DRAGINFO was left too.
            if l.queued != 0 { return; }
            wm.drag.late_leaves.remove(&pdinfo).is_some_and(|l| l.is_freed)
        };
        if is_freed { self.drag_block_free(pdinfo); }
    }

    /// Go on with the drag: wait for input and send what it asks for.
    fn drag_continue(&self) -> ApiResult {
        loop {
            let Some(s) = self.shared.window_mgr.lock_or_recover().drag.session else { return ApiResult::Normal(0) };
            match self.drag_wait(s.tid, s.button) {
                FeedStep::Move(pos) => {
                    let (hwnd, local, pid) = self.drag_target_at(pos);
                    let mut actions = Vec::new();
                    let mut sess = s;
                    if hwnd != s.target {
                        if s.target != 0
                            && let Some(a) = self.drag_action(s.target, s.target_pid, DM_DRAGLEAVE, s.pdinfo, pos, (0, 0)) {
                            actions.push(a);
                        }
                        sess.target = hwnd;
                        sess.target_pid = pid;
                        sess.never = false;
                        sess.reply = DOR_NODROP;
                        // What the target it leaves chose goes with it.
                        self.shared.window_mgr.lock_or_recover().drag.look = TargetLook::default();
                    }
                    sess.awaiting = false;
                    if hwnd != 0 && !sess.never {
                        self.write_out::<i16>(s.pdinfo.wrapping_add(DI_X_DROP), pos.0 as i16);
                        self.write_out::<i16>(s.pdinfo.wrapping_add(DI_Y_DROP), pos.1 as i16);
                        let op = match self.shared.drag_channel.feed.lock_or_recover().op {
                            0 => self.shared.drag_channel.operation(),
                            op => op,
                        };
                        self.write_out::<u16>(s.pdinfo.wrapping_add(DI_OPERATION), s.operation(op));
                        match self.drag_action(hwnd, pid, DM_DRAGOVER, s.pdinfo, pos, local) {
                            Some(a) => { actions.push(a); sess.awaiting = true; }
                            None => { sess.reply = DOR_NEVERDROP; sess.never = true; }
                        }
                    }
                    self.shared.window_mgr.lock_or_recover().drag.session = Some(sess);
                    if actions.is_empty() {
                        self.drag_feedback(sess.reply == DOR_DROP);
                        continue;
                    }
                    return self.drag_run(actions, DRAG_STAGE_OVER);
                }
                FeedStep::Release(_) => {
                    let (pos, op) = {
                        let f = self.shared.drag_channel.feed.lock_or_recover();
                        (f.pos, f.op)
                    };
                    if s.target != 0 && s.reply == DOR_DROP {
                        self.write_out::<i16>(s.pdinfo.wrapping_add(DI_X_DROP), pos.0 as i16);
                        self.write_out::<i16>(s.pdinfo.wrapping_add(DI_Y_DROP), pos.1 as i16);
                        // The keys held when the button came up.
                        if op != 0 { self.write_out::<u16>(s.pdinfo.wrapping_add(DI_OPERATION), s.operation(op)); }
                        self.offsets_into_items(s.pdinfo);
                        let local = if s.target_pid != 0 { (0, 0) } else {
                            self.shared.window_mgr.lock_or_recover().window_under(pos.0, pos.1)
                                .filter(|w| w.0 == s.target).map_or((0, 0), |w| (w.1, w.2))
                        };
                        if let Some(a) = self.drag_action(s.target, s.target_pid, DM_DROP, s.pdinfo, pos, local) {
                            if s.target_pid != 0 { self.give_item_strings(s.target, s.pdinfo, false); }
                            return self.drag_run(vec![a], DRAG_STAGE_DROP);
                        }
                    }
                    return self.drag_leave_and_end(s);
                }
                FeedStep::Cancel => return self.drag_leave_and_end(s),
                FeedStep::Help => {
                    // F1 before the first DM_DRAGOVER: the window under the
                    // pointer all the same.
                    let (hwnd, pid) = if s.target != 0 { (s.target, s.target_pid) } else {
                        let pos = self.shared.drag_channel.feed.lock_or_recover().pos;
                        let (h, _, p) = self.drag_target_at(pos);
                        (h, p)
                    };
                    if hwnd != 0 {
                        self.shared.window_mgr.lock_or_recover().drag.help = Some((hwnd, pid));
                    }
                    return self.drag_leave_and_end(s);
                }
                // The thread is killed, or a signal's handler continued: no
                // call into a window here, it hears of it later.
                FeedStep::Interrupted => {
                    self.drag_left(s.tid, 0);
                    return ApiResult::Normal(0);
                }
                FeedStep::Sent(m) => return self.run_sent(s.tid, m, super::pm_remote::AfterSent::Drag),
            }
        }
    }

    /// "Before the DM_DROP message is sent, the cxOffset and cyOffset fields
    /// are copied from the DRAGIMAGE structures to the corresponding fields
    /// in the DRAGITEM structures", those of the last to all items left.
    fn offsets_into_items(&self, pdinfo: u32) {
        let offsets = self.shared.window_mgr.lock_or_recover().drag.offsets.clone();
        let Some(&last) = offsets.last() else { return };
        for i in 0..self.info_items(pdinfo).unwrap_or(0) {
            let (x, y) = offsets.get(i as usize).copied().unwrap_or(last);
            let item = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(i.wrapping_mul(DRAGITEM_SIZE));
            self.write_out::<i16>(item.wrapping_add(DIT_CX_OFFSET), x);
            self.write_out::<i16>(item.wrapping_add(DIT_CY_OFFSET), y);
        }
    }

    /// No drop: `DM_DRAGLEAVE` to the window under the pointer, then the
    /// end with NULLHANDLE.
    fn drag_leave_and_end(&self, s: DragSession) -> ApiResult {
        if s.target != 0 && let Some(a) = self.drag_action(s.target, s.target_pid, DM_DRAGLEAVE, s.pdinfo, (0, 0), (0, 0)) {
            return self.drag_run(vec![a], DRAG_STAGE_END);
        }
        self.drag_end(0)
    }

    /// Make the messages of conversation step `stage`.
    fn drag_run(&self, actions: Vec<DragAction>, stage: u8) -> ApiResult {
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let run = &mut wm.drag.run;
            *run = DragRun { active: true, stage, actions: actions.into(), ..DragRun::default() };
        }
        self.drag_advance()
    }

    /// Go on with the messages of the current step: a run of messages to
    /// this program's windows is a call chain ([`ChainThen::Drag`]); a
    /// message to another program's window is a call waited for without a
    /// time limit (Esc ends the wait), running the messages sent to the
    /// dragging thread meanwhile. Once all are made, the step ends
    /// ([`Self::drag_step_done`]).
    fn drag_advance(&self) -> ApiResult {
        let Some(tid) = self.shared.window_mgr.lock_or_recover().drag.session.map(|s| s.tid) else {
            return ApiResult::Normal(0);
        };
        let link = self.shared.desktop_link.get();
        let wait = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.thread_queue(tid).and_then(|h| wm.get_mq(h)).map(|mq| {
                let q = mq.lock_or_recover();
                (Arc::clone(&q.cond), Arc::clone(&q.lock))
            })
        };
        let hmq = self.shared.window_mgr.lock_or_recover().thread_queue(tid);
        let _reading = self.reading_of(hmq);
        loop {
            let (waiting, next) = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let run = &mut wm.drag.run;
                (run.waiting, if run.waiting.is_none() { run.actions.pop_front() } else { None })
            };
            if let Some(id) = waiting {
                let state = link.map_or(CallState::Gone, |l| l.poll_call(id));
                let reply = match state {
                    CallState::Answered(WinReply::Value(v)) => Some((v, false)),
                    // The target's program failed or ended: it takes no
                    // drop. One that ended in the middle of a DM_DROP may
                    // have let go of the strings: they are not the source's.
                    CallState::Answered(_) => Some((DOR_NEVERDROP, true)),
                    CallState::Gone => Some((DOR_NEVERDROP, false)),
                    CallState::Waiting => None,
                };
                // Esc: a target that never answers would hold the program's
                // mouse for good. One that has the drop already counts as
                // one that failed in it.
                let is_cancelled = reply.is_none() && std::mem::take(&mut self.shared.drag_channel.feed.lock_or_recover().cancelled);
                if is_cancelled && self.shared.window_mgr.lock_or_recover().drag.run.stage == DRAG_STAGE_OVER {
                    return self.drag_give_up(tid, 0);
                }
                if is_cancelled && let Some(link) = link { link.abandon_call(id); }
                let reply = if is_cancelled { Some((DOR_NEVERDROP, true)) } else { reply };
                if let Some((v, is_refused)) = reply {
                    let run = &mut self.shared.window_mgr.lock_or_recover().drag.run;
                    (run.waiting, run.last, run.is_refused) = (None, v, is_refused);
                    continue;
                }
                if let Some(s) = hmq.and_then(|h| self.shared.window_mgr.lock_or_recover().take_sent(h)) {
                    return self.run_sent(tid, s, super::pm_remote::AfterSent::Drag);
                }
                if self.interrupted() {
                    self.drag_left(tid, 0);
                    return ApiResult::Normal(0);
                }
                if let Some((cond, lock)) = &wait {
                    let g = lock.lock_or_recover();
                    let _ = cond.wait_timeout(g, FEED_WAIT);
                }
                continue;
            }
            match next {
                None => {
                    let (stage, last) = {
                        let mut wm = self.shared.window_mgr.lock_or_recover();
                        wm.drag.run.active = false;
                        (wm.drag.run.stage, wm.drag.run.last)
                    };
                    return self.drag_step_done(stage, last);
                }
                Some(DragAction::Local(step)) => {
                    let mut steps = vec![step];
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    while matches!(wm.drag.run.actions.front(), Some(DragAction::Local(_))) {
                        if let Some(DragAction::Local(step)) = wm.drag.run.actions.pop_front() { steps.push(step); }
                    }
                    drop(wm);
                    return self.start_chain(CallChain::new(tid, steps, false, ChainThen::Drag));
                }
                Some(DragAction::Remote { hwnd, call }) => {
                    // An answer wakes the thread where it waits: its queue.
                    let wake = wait.clone().map(|(cond, lock)| -> CallWaker {
                        Arc::new(move || {
                            let _g = lock.lock_or_recover();
                            cond.notify_all();
                        })
                    });
                    let id = link.and_then(|l| l.begin_call(hwnd, call, wake));
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    match id {
                        Some(id) => wm.drag.run.waiting = Some(id),
                        None => (wm.drag.run.last, wm.drag.run.is_refused) = (DOR_NEVERDROP, true),
                    }
                }
            }
        }
    }

    /// The messages of step `stage` are made, `last` the last reply: after
    /// `DM_DRAGOVER` record it and wait for more input; after the drop
    /// return the target; else end without one.
    fn drag_step_done(&self, stage: u8, last: u32) -> ApiResult {
        match stage {
            DRAG_STAGE_OVER => {
                let (s, asked) = {
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    let Some(s) = wm.drag.session.as_mut() else { return ApiResult::Normal(0) };
                    let asked = s.awaiting;
                    if s.awaiting {
                        s.awaiting = false;
                        s.reply = last & 0xFFFF;
                        s.never = s.reply == DOR_NEVERDROP;
                    }
                    (*s, asked)
                };
                self.container_drag_reply(s.target, s.reply);
                self.drag_feedback(s.reply == DOR_DROP);
                // The source hears what the target answered.
                let source_proc = self.shared.window_mgr.lock_or_recover().get_window(s.source).map_or(0, |w| w.pfn_wp);
                if asked && source_proc != 0 {
                    let told = CallStep::send(source_proc, s.source, DM_DRAGOVERNOTIFY, s.pdinfo, last);
                    return self.drag_run(vec![DragAction::Local(told)], DRAG_STAGE_NOTIFY);
                }
                self.drag_continue()
            }
            DRAG_STAGE_NOTIFY => self.drag_continue(),
            DRAG_STAGE_DROP => {
                let (s, is_refused) = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    (wm.drag.session, wm.drag.run.is_refused)
                };
                let Some(s) = s else { return self.drag_end(0) };
                // The window went before it got the drop: there was none.
                if !is_refused { return self.drag_end(s.target); }
                self.give_item_strings(s.target, s.pdinfo, true);
                self.drag_end(0)
            }
            _ => self.drag_end(0),
        }
    }

    /// A drag chain returned `last`.
    pub(crate) fn drag_chain_done(&self, last: u32) -> ChainEnd {
        self.shared.window_mgr.lock_or_recover().drag.run.last = last;
        chain_end(self.drag_advance())
    }

    /// The dragging thread ran a message another program sent it: go on
    /// where it was — waiting for a reply, or for input.
    pub(crate) fn drag_after_sent(&self) -> ChainEnd {
        let active = self.shared.window_mgr.lock_or_recover().drag.run.active;
        chain_end(if active { self.drag_advance() } else { self.drag_continue() })
    }
}

/// Which conversation step a [`super::pm_remote::SentKind::HostDrop`] is.
pub const HOST_DROP_OVER: u8 = 0;
pub const HOST_DROP_DROP: u8 = 1;
pub const HOST_DROP_LEAVE: u8 = 2;

impl WindowManager {
    /// Host files (OS/2 paths, whether each is a directory) dropped at
    /// desktop point `(x, y)` (PM coordinates): queued for the thread of
    /// the window under it as a [`super::pm_remote::SentKind::HostDrop`].
    /// FALSE when no window there takes input or too many drops wait.
    pub fn queue_host_drop(&mut self, x: i32, y: i32, files: Vec<(String, bool)>) -> bool {
        use super::pm_remote::{SentKind, SentMessage};
        if files.is_empty() || self.drag.host_drops.len() >= MAX_HOST_DROPS { return false; }
        let Some((hwnd, _, _)) = self.window_under(x, y) else { return false };
        if self.frame_inert(self.find_frame_for_hwnd(hwnd)) { return false; }
        let Some(hmq) = self.find_hmq_for_hwnd(hwnd) else { return false };
        let drop = loop {
            self.drag.next_drop = self.drag.next_drop.wrapping_add(1).max(1);
            if !self.drag.host_drops.contains_key(&self.drag.next_drop) { break self.drag.next_drop; }
        };
        let s = SentMessage { id: None, hwnd, kind: SentKind::HostDrop { drop, x, y, stage: HOST_DROP_OVER, pdinfo: 0 } };
        if !self.queue_sent(hmq, s) { return false; }
        self.drag.host_drops.insert(drop, (hwnd, files));
        true
    }
}

impl Loader {
    /// The `DRAGINFO` of host drop `drop` for window `hwnd` at desktop
    /// point `pos`, made on the window's thread `tid`; 0 when it is gone or
    /// cannot be made.
    pub(super) fn host_drop_draginfo(&self, tid: u32, drop: u32, pos: (i32, i32)) -> u32 {
        let Some((_, files)) = self.shared.window_mgr.lock_or_recover().drag.host_drops.remove(&drop) else { return 0 };
        let cp = self.thread_codepage(tid);
        let items: Vec<FileItem> = files.into_iter().map(|(path, dir)| FileItem {
            path: super::codepage::cp_encode(&path, cp), kind: None, target: None, dir,
        }).collect();
        // The system is the source: no window of the program's.
        let Some(pdinfo) = self.file_draginfo(tid, &items, 0, 0, true) else { return 0 };
        self.shared.window_mgr.lock_or_recover().drag.host_infos.insert(pdinfo);
        self.write_out::<i16>(pdinfo.wrapping_add(DI_X_DROP), pos.0 as i16);
        self.write_out::<i16>(pdinfo.wrapping_add(DI_Y_DROP), pos.1 as i16);
        self.write_out::<u16>(pdinfo.wrapping_add(DI_OPERATION), DO_DEFAULT);
        pdinfo
    }

    /// Step `stage` of a host drop on window `hwnd` was made (`took_part`:
    /// the window was asked), `reply` its answer: after `DM_DRAGOVER` the
    /// drop or the leave follows (queued for the same thread); after the
    /// leave, or when nobody was asked, the `DRAGINFO` goes. After the drop
    /// it is the target's, which frees it.
    pub(super) fn host_drop_step_done(&self, hwnd: u32, stage: u8, pdinfo: u32, pos: (i32, i32), reply: u32, took_part: bool) {
        use super::pm_remote::{SentKind, SentMessage};
        if pdinfo == 0 { return; }
        let next = match stage {
            HOST_DROP_OVER if took_part && reply & 0xFFFF == DOR_DROP => Some(HOST_DROP_DROP),
            HOST_DROP_OVER if took_part => Some(HOST_DROP_LEAVE),
            HOST_DROP_DROP if took_part => return,
            _ => None,
        };
        if let Some(stage) = next {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let s = SentMessage { id: None, hwnd, kind: SentKind::HostDrop { drop: 0, x: pos.0, y: pos.1, stage, pdinfo } };
            if wm.find_hmq_for_hwnd(hwnd).is_some_and(|hmq| wm.queue_sent(hmq, s)) {
                // The target's from the drop on.
                if stage == HOST_DROP_DROP { wm.drag.host_infos.remove(&pdinfo); }
                return;
            }
        }
        self.shared.window_mgr.lock_or_recover().drag.host_infos.remove(&pdinfo);
        self.discard_draginfo(pdinfo);
    }
}

/// The button whose release ends a drag with `vkTerminate` `vk`.
fn drag_button(vk: u32) -> Option<u8> {
    match vk {
        VK_BUTTON1 => Some(1),
        VK_BUTTON2 => Some(2),
        VK_BUTTON3 => Some(3),
        VK_ENDDRAG => Some(DRAG_BUTTON),
        _ => None,
    }
}

/// How a chain ends that goes on with the drag's result `r`.
fn chain_end(r: ApiResult) -> ChainEnd {
    match r {
        ApiResult::CallChain(c) => ChainEnd::Next(c),
        ApiResult::Normal(v) => ChainEnd::Return(v),
        other => { log::warn!("drag: unexpected {other:?}"); ChainEnd::Return(0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frame of `chain`, for an exception to leave.
    fn left_chain(chain: Box<CallChain>) -> crate::loader::CallbackFrame {
        crate::loader::callback_leave::tests::frame(0x9000, crate::loader::FrameKind::CallChain { chain, stops: false })
    }

    use crate::loader::pm_hook::ChainEnd;

    const BUF: u32 = 0x3000;
    const PROC: u32 = 0x0060_0000;

    fn ok(r: ApiResult) -> u32 {
        match r { ApiResult::Normal(v) => v, other => panic!("{other:?}") }
    }

    fn put_str(l: &Loader, at: u32, s: &str) -> u32 {
        l.guest_write_bytes(at, format!("{s}\0").as_bytes()).unwrap();
        at
    }

    /// A frame at (100, 50), 300 × 200, with a guest client procedure and a
    /// container in the client at (10, 10), 100 × 80: (frame, client, cnr).
    fn desk(l: &Loader) -> (u32, u32, u32) {
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(0, hmq);
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("App".into(), frame, hmq);
        wm.frame_to_client.insert(frame, client);
        {
            let w = wm.get_window_mut(frame).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible, w.frame_flags) = (100, 50, 300, 200, true, FCF_TITLEBAR | FCF_SIZEBORDER);
        }
        wm.layout_frame(frame);
        let c = wm.get_window_mut(client).unwrap();
        (c.visible, c.pfn_wp) = (true, PROC);
        let cnr = wm.create_window(super::super::pm_container::CLASS_CONTAINER.into(), client, hmq);
        let w = wm.get_window_mut(cnr).unwrap();
        (w.x, w.y, w.cx, w.cy, w.visible, w.owner, w.id) = (10, 10, 100, 80, true, client, 5);
        wm.build_container(cnr);
        wm.z_push_top(frame);
        super::super::pm_place::tests::settled(&mut wm);
        (frame, client, cnr)
    }

    /// Code review 2026-12-12: a thread that ended in a drag (a window
    /// procedure it called exited the thread) left the GUI's input with
    /// the drag for good; its end now ends the drag as `drag_end` does.
    #[test]
    fn a_drag_whose_thread_ended_gives_the_input_back() {
        let l = Loader::new_mock();
        let s = DragSession { source: 1, pdinfo: 0, button: 1, target: 0, reply: 0, never: false, pointer: 0, default_op: DO_DEFAULT,
                              tid: 7, target_pid: 0, awaiting: false, files: false };
        l.shared.window_mgr.lock_or_recover().drag.session = Some(s);
        l.shared.drag_channel.feed.lock_or_recover().active = true;
        l.drag_left(8, 0);
        assert_eq!(l.shared.window_mgr.lock_or_recover().drag.session, Some(s), "another thread's end leaves the drag");
        l.drag_left(7, 0);
        assert!(l.shared.window_mgr.lock_or_recover().drag.session.is_none());
        assert!(!l.shared.drag_channel.active(), "the GUI's input is its own again");
    }

    /// Round eighty-one: a drag an exception left is over at once, and the
    /// window under it hears DM_DRAGLEAVE later if it had been asked
    /// DM_DRAGOVER: when that is what threw, or while the drag waited for
    /// input. Not when it was still to be asked (the window left before
    /// threw), nor when the drop or the drag's end had come.
    #[test]
    fn a_drag_left_tells_its_window_later() {
        use super::super::pm_remote::{AfterSent, SentKind};
        /// The drag's thread, whose windows `desk` made.
        const TID: u32 = 0;
        let l = Loader::new_mock();
        let (_frame, client, _cnr) = desk(&l);
        let sent = || {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.thread_queue(TID).and_then(|h| wm.take_sent(h))
        };
        let drag = |run: DragRun, unmade: usize, files: bool| {
            let pd = ok(l.drg_alloc_draginfo(TID, 1));
            if files {
                let window = l.drag_files_window(TID, client, &[], false);
                l.drag_files_begin(window, pd);
            }
            {
                let mut wm = l.shared.window_mgr.lock_or_recover();
                wm.drag.session = Some(DragSession { source: client, pdinfo: pd, button: 2, target: client, reply: 0, never: false, default_op: DO_DEFAULT,
                                                     pointer: 0, tid: TID, target_pid: 0, awaiting: false, files });
                wm.drag.run = run;
            }
            l.shared.drag_channel.feed.lock_or_recover().active = true;
            l.drag_left(TID, unmade);
            assert!(l.shared.window_mgr.lock_or_recover().drag.session.is_none());
            assert!(!l.shared.drag_channel.active());
            pd
        };
        let run = |stage| DragRun { active: true, stage, ..DragRun::default() };
        for (state, unmade, hears) in [(DragRun::default(), 0, true), (run(DRAG_STAGE_OVER), 0, true), (run(DRAG_STAGE_OVER), 1, false),
                                       (run(DRAG_STAGE_DROP), 0, false), (run(DRAG_STAGE_END), 0, false)] {
            let what = format!("{state:?}, {unmade} unmade");
            let pd = drag(state, unmade, false);
            let s = sent();
            assert_eq!(s.is_some(), hears, "{what}");
            assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1, "the source frees it at once: {what}");
            let Some(s) = s else { continue };
            assert_eq!(s.kind, SentKind::Drag { msg: DM_DRAGLEAVE, pdinfo: pd, x: 0, y: 0 });
            assert_eq!((s.id, s.hwnd), (None, client), "nobody waits for it");
            let block = |p: u32| l.shared.mem_mgr.lock_or_recover().block_size(p).is_some();
            assert!(block(pd), "its memory stays for the message");
            let calls = run_sent_chain(&l, l.run_sent(TID, s, AfterSent::Rerun(0)), 0);
            assert_eq!((calls[0][0], calls[0][1], calls[0][2]), (client, DM_DRAGLEAVE, pd));
            assert!(!block(pd), "and goes after it");
        }
        // Freed only afterwards: by the program, as ever.
        let pd = drag(run(DRAG_STAGE_OVER), 0, false);
        run_sent_chain(&l, l.run_sent(TID, sent().unwrap(), AfterSent::Rerun(0)), 0);
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1);
        // DrgDragFiles' own goes with the drag, its memory after the message.
        let pd = drag(run(DRAG_STAGE_OVER), 0, true);
        assert_eq!(ok(l.drg_access_draginfo(TID, pd)), 0);
        run_sent_chain(&l, l.run_sent(TID, sent().unwrap(), AfterSent::Rerun(0)), 0);
        assert!(l.shared.window_mgr.lock_or_recover().drag.late_leaves.is_empty());
        // The same DRAGINFO dragged and left twice: its memory stays for
        // both messages.
        let block = |p: u32| l.shared.mem_mgr.lock_or_recover().block_size(p).is_some();
        let pd = drag(run(DRAG_STAGE_OVER), 0, false);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.drag.session = Some(DragSession { source: client, pdinfo: pd, button: 2, target: client, reply: 0, never: false, default_op: DO_DEFAULT,
                                                 pointer: 0, tid: TID, target_pid: 0, awaiting: false, files: false });
            wm.drag.help = Some((client, 0));
        }
        // It waits for the pointer, which has moved: the message of the
        // drag before comes first.
        l.shared.drag_channel.feed.lock_or_recover().moved = true;
        let FeedStep::Sent(first) = l.drag_wait(TID, 2) else { panic!("the pointer's move came first") };
        l.drag_left(TID, 0);
        assert!(l.shared.window_mgr.lock_or_recover().drag.help.is_none());
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1);
        run_sent_chain(&l, l.run_sent(TID, first, AfterSent::Rerun(0)), 0);
        assert!(block(pd), "the second message names it still");
        run_sent_chain(&l, l.run_sent(TID, sent().unwrap(), AfterSent::Rerun(0)), 0);
        assert!(!block(pd));
        assert!(sent().is_none(), "no DM_DROPHELP either");
        // While the window hears it, the DRAGINFO is not the window's to
        // free.
        let pd = drag(run(DRAG_STAGE_OVER), 0, false);
        l.shared.window_mgr.lock_or_recover().drag.late_leave_runs(pd);
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 0);
        l.late_leave_done(pd);
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1);
        assert!(sent().is_some());
        // The queue goes with the message in it: the memory goes too.
        let pd = drag(run(DRAG_STAGE_OVER), 0, false);
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1);
        let hmq = l.shared.window_mgr.lock_or_recover().thread_queue(TID).unwrap();
        let dropped = l.shared.window_mgr.lock_or_recover().drain_sent(hmq);
        l.refuse_sent(dropped);
        assert!(!block(pd) && sent().is_none());
        // Another thread's drag is not this one's to end.
        l.shared.window_mgr.lock_or_recover().drag.session = None;
        l.drag_left(TID, 0);
        assert!(sent().is_none());
    }

    /// Round eighty-one: files dropped from the host on a window that
    /// throws when it is asked are not dropped; it is told that they left.
    #[test]
    fn a_host_drop_whose_window_throws_is_no_drop() {
        use super::super::pm_remote::{AfterSent, SentFinish, SentKind};
        let l = Loader::new_mock();
        let (_frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let sent = || {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.thread_queue(0).and_then(|h| wm.take_sent(h))
        };
        assert!(l.shared.window_mgr.lock_or_recover().queue_host_drop(ox + 150, oy + 50, vec![("C:\\a.txt".into(), false)]));
        let ApiResult::CallChain(chain) = l.run_sent(0, sent().unwrap(), AfterSent::Rerun(0)) else { panic!("no chain") };
        let ChainThen::AnswerSent { id, hwnd, finish: finish @ SentFinish::HostDrop { pdinfo, .. }, .. } = chain.then else { panic!("{:?}", chain.then) };
        let _ = (id, hwnd, finish);
        l.let_go(left_chain(chain));
        let s = sent().expect("DM_DRAGLEAVE follows");
        assert!(matches!(s.kind, SentKind::HostDrop { stage: HOST_DROP_LEAVE, .. }));
        run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), 0);
        assert!(sent().is_none());
        assert_eq!(ok(l.drg_access_draginfo(0, pdinfo)), 0, "its DRAGINFO is gone");
    }

    /// Round eighty-one: a drop's DM_DRAGERROR that throws fails its item
    /// and the ones after it for the source.
    #[test]
    fn a_failed_drop_left_fails_the_rest_of_its_items() {
        let l = Loader::new_mock();
        let (_frame, client, _cnr) = desk(&l);
        let pd = ok(l.drg_alloc_draginfo(0, 3));
        l.write_out::<u32>(pd.wrapping_add(DI_HWND_SOURCE), client);
        let name = l.hstr_add(0, b"A.TXT").unwrap();
        l.write_out::<u32>(pd.wrapping_add(DRAGINFO_SIZE + DIT_TARGET), name);
        let then = ChainThen::DropFileError { hwnd: client, pdinfo: pd, item: 1, tries: 0 };
        l.let_go(left_chain(Box::new(CallChain::new(0, Vec::new(), false, then))));
        let wm = l.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(wm.thread_queue(0).unwrap()).unwrap();
        let told = mq.lock_or_recover().messages.iter().filter(|m| m.msg == DM_ENDCONVERSATION && m.mp2 == DMFL_TARGETFAIL).count();
        assert_eq!(told, 2, "the second and the third");
        assert!(wm.drag.strings.is_empty(), "the drop is over: its strings went");
    }

    #[test]
    fn draginfo_items_and_strings_through_the_api() {
        let l = Loader::new_mock();
        let pd = ok(l.drg_alloc_draginfo(0, 2));
        assert_ne!(pd, 0);
        assert_eq!(l.guest_read::<u32>(pd.wrapping_add(DI_CB_DRAGINFO)), Some(DRAGINFO_SIZE + 2 * DRAGITEM_SIZE));
        assert_eq!(l.guest_read::<u16>(pd.wrapping_add(DI_CB_DRAGITEM)), Some(DRAGITEM_SIZE as u16));
        assert_eq!(l.guest_read::<u16>(pd.wrapping_add(DI_OPERATION)), Some(DO_DEFAULT));
        assert_eq!(ok(l.drg_query_dragitem_count(0, pd)), 2);
        assert_eq!(ok(l.drg_alloc_draginfo(0, 0)), 0);
        // String handles.
        let ht = ok(l.drg_add_str_handle(0, put_str(&l, BUF, "Plain Text,C Code")));
        let hr = ok(l.drg_add_str_handle(0, put_str(&l, BUF + 0x40, "<DRM_OS2FILE,DRF_TEXT>,(DRM_PRINT)x(DRF_TEXT)")));
        let hs = ok(l.drg_add_str_handle(0, put_str(&l, BUF + 0x80, "hello.txt")));
        assert_eq!(ok(l.drg_query_str_name_len(0, hs)), 9);
        assert_eq!(ok(l.drg_query_str_name(0, hs, 6, BUF + 0x100)), 5, "cut to the buffer");
        assert_eq!(l.read_guest_string(BUF + 0x100), "hello");
        assert_eq!(ok(l.drg_query_str_name_len(0, 0x7777)), 0);
        // An item set and read back, through its pointer.
        let item = BUF + 0x200;
        for (o, v) in [(DIT_HWND_ITEM, 0x1234), (DIT_TYPE, ht), (DIT_RMF, hr), (DIT_SOURCE, hs)] {
            l.guest_write::<u32>(item + o, v).unwrap();
        }
        assert_eq!(ok(l.drg_copy_item(0, pd, item, DRAGITEM_SIZE, 1, true)), 1);
        assert_eq!(ok(l.drg_copy_item(0, pd, item, DRAGITEM_SIZE, 2, true)), 0, "no third item");
        let p1 = ok(l.drg_query_dragitem_ptr(0, pd, 1));
        assert_eq!(p1, pd + DRAGINFO_SIZE + DRAGITEM_SIZE);
        assert_eq!(l.guest_read::<u32>(p1.wrapping_add(DIT_SOURCE)), Some(hs));
        assert_eq!(ok(l.drg_info_from_item(0, p1)), pd);
        // Types and RMFs.
        assert_eq!(ok(l.drg_verify_type(0, p1, put_str(&l, BUF + 0x300, "C Code"), false)), 1);
        assert_eq!(ok(l.drg_verify_type(0, p1, BUF + 0x300, true)), 0, "not the true type");
        assert_eq!(ok(l.drg_verify_type(0, p1, put_str(&l, BUF + 0x300, "Plain Text"), true)), 1);
        assert_eq!(ok(l.drg_query_true_type(0, p1, None)), 10);
        assert_eq!(ok(l.drg_verify_rmf(0, p1, put_str(&l, BUF + 0x320, "DRM_PRINT"), 0)), 1);
        assert_eq!(ok(l.drg_verify_rmf(0, p1, BUF + 0x320, put_str(&l, BUF + 0x340, "DRF_UNKNOWN"))), 0);
        assert_eq!(ok(l.drg_verify_native_rmf(0, p1, put_str(&l, BUF + 0x360, "<DRM_OS2FILE,DRF_TEXT>"))), 1);
        assert_eq!(ok(l.drg_query_native_rmf(0, p1, Some((64, BUF + 0x380)))), 1);
        assert_eq!(l.read_guest_string(BUF + 0x380), "<DRM_OS2FILE,DRF_TEXT>");
        assert_eq!(ok(l.drg_verify_type_set(0, p1, put_str(&l, BUF + 0x3C0, "Bitmap,C Code"), 32, BUF + 0x3E0)), 1);
        assert_eq!(l.read_guest_string(BUF + 0x3E0), "C Code");
        assert_eq!(ok(l.drg_verify_type(0, 0x5555, BUF + 0x300, false)), 0, "not an item");
        // The item's handles go; the DRAGINFO is freed.
        assert_eq!(ok(l.drg_delete_draginfo_str_handles(0, pd)), 1);
        assert_eq!(ok(l.drg_query_str_name_len(0, hs)), 0);
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 1);
        assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0);
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 0);
    }

    /// DrgAcceptDroppedFiles: Warpine answers DM_DRAGOVER for the window
    /// (DOR_DROP with the operation for an accepted file type,
    /// DOR_NEVERDROP for another, DOR_NODROPOP for a link) and its drag
    /// steps become built-in ones.
    #[test]
    fn accepted_files_are_answered_for_the_window() {
        let l = Loader::new_mock();
        let win = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            wm.create_window("W".into(), HWND_DESKTOP, hmq)
        };
        let text = |at: u32, s: &str| { l.guest_write_bytes(at, format!("{s}\0").as_bytes()).unwrap(); at };
        let (path, types) = (text(0x0010_0000, "C:\\IN"), text(0x0010_0100, "Plain Text"));
        assert_eq!(ok(l.drg_accept_dropped_files(0, win, path, types, DO_LINK as u32)), 0, "copy or move only");
        assert_eq!(ok(l.drg_accept_dropped_files(0, win, path, types, DO_MOVE as u32)), 1);
        let file = |kind: &str| FileItem { path: b"C:\\A.TXT".to_vec(), kind: Some(kind.as_bytes().to_vec()), target: None, dir: false };
        let pd = l.file_draginfo(0, &[file("Plain Text")], 0, 0, true).unwrap();
        // What it answers, and the window's emphasis on the way (TRUE,
        // FALSE), if that changes.
        let ask = |msg, pd| match l.accepted_files_message(0, win, msg, pd) {
            Some(ApiResult::Normal(v)) => (v, None),
            Some(ApiResult::CallChain(c)) => match (c.steps.front(), &c.then) {
                (Some(&CallStep::Builtin { msg: DM_EMPHASIZETARGET, mp2, .. }), &ChainThen::Return(v)) if c.steps.len() == 1 => (v, Some(mp2)),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        };
        let over = |pd| ask(DM_DRAGOVER, pd).0;
        l.guest_write::<u16>(pd.wrapping_add(DI_OPERATION), DO_DEFAULT).unwrap();
        let taken = DOR_DROP | (DO_MOVE as u32) << 16;
        assert_eq!(ask(DM_DRAGOVER, pd), (taken, Some(1)), "the window's default, and it shows its emphasis");
        assert_eq!(ask(DM_DRAGOVER, pd), (taken, None), "which it shows already");
        assert_eq!(ask(DM_DRAGLEAVE, pd), (0, Some(0)), "and takes away");
        assert_eq!(ask(DM_DRAGLEAVE, pd), (0, None));
        l.guest_write::<u16>(pd.wrapping_add(DI_OPERATION), DO_COPY).unwrap();
        assert_eq!(over(pd), DOR_DROP | (DO_COPY as u32) << 16, "the drag's");
        l.guest_write::<u16>(pd.wrapping_add(DI_OPERATION), DO_LINK).unwrap();
        assert_eq!(over(pd), DOR_NODROPOP);
        let other = l.file_draginfo(0, &[file("Bitmap")], 0, 0, true).unwrap();
        assert_eq!(over(other), DOR_NEVERDROP);
        assert!(matches!(l.drag_step(win, DM_DRAGOVER, pd, (0, 0), (0, 0), false), Some(CallStep::Builtin { .. })));
        assert!(l.accepted_files_message(0, 0x4242, DM_DRAGOVER, pd).is_none(), "another window");
        assert_eq!(join_dir("C:\\IN", "A"), "C:\\IN\\A");
        assert_eq!(join_dir("C:\\", "A"), "C:\\A");
    }

    /// Round nine W4: a WE program's DRAGTRANSFERs are 32 bytes, `cb` 32,
    /// `fsReply` at 30; the array is found by its 32-byte records.
    #[test]
    fn a_we_programs_drag_transfers_are_at_its_width() {
        let l = Loader::new_mock();
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        let t = ok(l.drg_alloc_dragtransfer(0, 2));
        assert_eq!(l.guest_read::<u32>(t), Some(DRAGTRANSFER_SIZE_WE));
        assert_eq!(l.guest_read::<u32>(t.wrapping_add(DRAGTRANSFER_SIZE_WE)), Some(DRAGTRANSFER_SIZE_WE), "the second at 32");
        assert_eq!(l.transfer_block(t + DRAGTRANSFER_SIZE_WE + 30), Some(t), "inside the array");
        assert_eq!(l.transfer_block(t + 2 * DRAGTRANSFER_SIZE_WE), None, "past it");
        let second = t + DRAGTRANSFER_SIZE_WE;
        l.guest_write::<u16>(second + DT_FS_REPLY_WE, 7).unwrap();
        l.guest_write::<u16>(second + DT_FS_REPLY, 0x55).unwrap();
        l.drg_transfer_reset(DM_RENDER, second);
        assert_eq!(l.guest_read::<u16>(second + DT_FS_REPLY_WE), Some(0), "fsReply cleared");
        assert_eq!(l.guest_read::<u16>(second + DT_FS_REPLY), Some(0x55), "usOperation's place left alone");
        assert_eq!(ok(l.drg_free_dragtransfer(0, t)), 1);
    }

    /// Round nine follow-ups: a record read at one width is written at the
    /// other with the same fields; a copy's record is passed on as its
    /// original's, with what the program changed written back.
    #[test]
    fn drag_transfers_cross_between_the_widths() {
        let l = Loader::new_mock();
        const ARRAY: u32 = 0x5000;
        const COPY: u32 = 0x6000;
        let r = TransferRecord { hwnd_client: 0x8000_0010, pditem: 0x0E00_1000, rmf: 0x11, render_to: 0x22,
                                 target_info: 0x33, operation: 2, reply: 4 };
        l.write_transfer(ARRAY + DRAGTRANSFER_SIZE, &TRANSFER_32, &r);
        assert_eq!(l.read_transfer(ARRAY + DRAGTRANSFER_SIZE, &TRANSFER_32), Some(r));
        l.copy_transfers(ARRAY, &TRANSFER_32, COPY, &TRANSFER_WE, 2);
        let second = COPY + DRAGTRANSFER_SIZE_WE;
        assert_eq!(l.read_transfer(second, &TRANSFER_WE), Some(r));
        assert_eq!(l.guest_read::<u64>(second + DT_PDITEM), Some(0x0E00_1000), "pditem at 8 bytes");
        assert_eq!((l.guest_read::<u32>(second + 20), l.guest_read::<u16>(second + DT_FS_REPLY_WE)), (Some(0x22), Some(4)));
        // A WE pditem past 4 GB names nothing a 32-bit program reaches.
        l.guest_write::<u64>(COPY + DT_PDITEM, 0x1_0000_0000).unwrap();
        assert_eq!(l.read_transfer(COPY, &TRANSFER_WE).map(|r| r.pditem), Some(0));

        // As the WE program holding the copy.
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.drag.transfers.insert(COPY, 2);
            wm.drag.mirrors.insert(COPY, TransferMirror { original: ARRAY, n: 2 });
        }
        l.guest_write::<u16>(second + DT_FS_REPLY_WE, 9).unwrap();
        assert_eq!(l.transfer_for_sender(second), ARRAY + DRAGTRANSFER_SIZE, "the original's record");
        assert_eq!(l.guest_read::<u16>(ARRAY + DRAGTRANSFER_SIZE + DT_FS_REPLY), Some(9), "written back");
        assert_eq!(l.transfer_for_sender(COPY + 4), COPY + 4, "not a record's start");
        l.guest_write::<u32>(COPY + DT_HWND_CLIENT, 0x77).unwrap();
        l.mirror_back();
        assert_eq!(l.guest_read::<u32>(ARRAY + DT_HWND_CLIENT), Some(0x77), "before an answer");
        // Not a rendering message's, or not in the arena: as it is.
        assert_eq!(l.transfer_for_receiver(DM_DRAGOVER, u64::from(ARRAY)), u64::from(ARRAY));
        assert_eq!(l.transfer_for_receiver(DM_RENDER, u64::from(ARRAY)), u64::from(ARRAY), "not in the arena");
        // The rendering conversation's three messages carry one.
        assert!([DM_RENDERPREPARE, DM_RENDER, DM_RENDERCOMPLETE].into_iter().all(carries_transfer));
        assert!(!carries_transfer(DM_DROP));
    }

    #[test]
    fn drag_transfers_are_allocated_and_reset() {
        let l = Loader::new_mock();
        let t = ok(l.drg_alloc_dragtransfer(0, 2));
        assert_eq!(l.guest_read::<u32>(t.wrapping_add(DRAGTRANSFER_SIZE)), Some(DRAGTRANSFER_SIZE));
        l.guest_write::<u16>(t.wrapping_add(DT_FS_REPLY), 7).unwrap();
        l.drg_transfer_reset(DM_RENDER, t);
        assert_eq!(l.guest_read::<u16>(t.wrapping_add(DT_FS_REPLY)), Some(0));
        // Round nine W4 review: only a record's start, within the array.
        let past = t + 2 * DRAGTRANSFER_SIZE;
        for (at, why) in [(t + 4, "inside a record"), (past, "past the array's count")] {
            l.guest_write::<u16>(at.wrapping_add(DT_FS_REPLY), 9).unwrap();
            l.drg_transfer_reset(DM_RENDER, at);
            assert_eq!(l.guest_read::<u16>(at.wrapping_add(DT_FS_REPLY)), Some(9), "{why}: left alone");
        }
        assert_eq!(ok(l.drg_free_dragtransfer(0, t)), 1);
        assert_eq!(ok(l.drg_free_dragtransfer(0, t)), 0);
    }

    #[test]
    fn the_window_under_a_point_is_a_control_or_the_client() {
        let l = Loader::new_mock();
        let (_frame, client, cnr) = desk(&l);
        let wm = l.shared.window_mgr.lock_or_recover();
        let (ox, oy) = wm.window_origin(client).unwrap();
        assert_eq!(wm.window_under(ox + 50, oy + 40), Some((cnr, 40, 30)));
        assert_eq!(wm.window_under(ox + 200, oy + 40), Some((client, 200, 40)));
        assert_eq!(wm.window_under(5, 5), None, "the desktop");
    }

    /// A dropped file that fails (a move onto an existing file) is reported
    /// with DM_DRAGERROR; the window's answer decides what comes next:
    /// DME_REPLACE replaces it, a new name's HSTR retries under it,
    /// DME_IGNOREABORT ends the drop, DME_RETRY is bounded.
    #[test]
    fn dm_dragerror_answers_decide_what_comes_next() {
        use crate::loader::vfs_hostdir::HostDirBackend;
        let tmp = tempfile::tempdir().unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(HostDirBackend::new(tmp.path().to_path_buf()).unwrap()));
        let win = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(0, hmq);
            let w = wm.create_window("W".into(), HWND_DESKTOP, hmq);
            wm.get_window_mut(w).unwrap().pfn_wp = 0x0040_0000;
            w
        };
        let text = |at: u32, s: &str| { l.guest_write_bytes(at, format!("{s}\0").as_bytes()).unwrap(); at };
        assert_eq!(ok(l.drg_accept_dropped_files(0, win, text(0x0010_0000, "C:\\IN"), 0, DO_MOVE as u32)), 1);
        let setup = |files: &[&str]| {
            std::fs::create_dir_all(tmp.path().join("IN")).unwrap();
            for f in files {
                std::fs::write(tmp.path().join(f), b"new").unwrap();
                std::fs::write(tmp.path().join("IN").join(f), b"old").unwrap();
            }
        };
        let drop = |files: &[&str]| {
            let items: Vec<FileItem> = files.iter().map(|f| FileItem {
                path: format!("C:\\{f}").into_bytes(), kind: None, target: None, dir: false,
            }).collect();
            let pd = l.file_draginfo(0, &items, 0, 0, true).unwrap();
            l.accepted_files_message(0, win, DM_DROP, pd).unwrap()
        };
        let msgs = |calls: &[Vec<u32>]| calls.iter().map(|c| c[1]).collect::<Vec<_>>();
        // DME_REPLACE: the old file goes, the move is tried again.
        setup(&["A.TXT"]);
        let (calls, _) = run(&l, drop(&["A.TXT"]), &|c| if c[1] == DM_DRAGERROR { DME_REPLACE } else { 0 });
        assert_eq!(msgs(&calls), [DM_DRAGERROR, DM_DRAGFILECOMPLETE]);
        assert_eq!(calls[0][2] >> 16, DFF_MOVE, "the operation that failed");
        assert_eq!(std::fs::read(tmp.path().join("IN/A.TXT")).unwrap(), b"new");
        // A new name: retried under it.
        setup(&["B.TXT"]);
        let other = l.hstr_add(0, b"C.TXT").unwrap();
        let (calls, _) = run(&l, drop(&["B.TXT"]), &|c| if c[1] == DM_DRAGERROR { other } else { 0 });
        assert_eq!(msgs(&calls), [DM_DRAGERROR, DM_DRAGFILECOMPLETE]);
        assert_eq!(std::fs::read(tmp.path().join("IN/C.TXT")).unwrap(), b"new");
        assert_eq!(std::fs::read(tmp.path().join("IN/B.TXT")).unwrap(), b"old", "kept");
        // DME_IGNORECONTINUE goes on; DME_IGNOREABORT stops the rest.
        setup(&["D.TXT", "E.TXT"]);
        let (calls, _) = run(&l, drop(&["D.TXT", "E.TXT"]), &|c| if c[1] == DM_DRAGERROR { DME_IGNORECONTINUE } else { 0 });
        assert_eq!(msgs(&calls), [DM_DRAGERROR, DM_DRAGERROR], "both tried");
        let (calls, _) = run(&l, drop(&["D.TXT", "E.TXT"]), &|c| if c[1] == DM_DRAGERROR { DME_IGNOREABORT } else { 0 });
        assert_eq!(msgs(&calls), [DM_DRAGERROR], "the rest not tried");
        // Two files: each has its tries, whatever the one before took.
        let (calls, _) = run(&l, drop(&["D.TXT", "E.TXT"]), &|c| if c[1] == DM_DRAGERROR { DME_RETRY } else { 0 });
        assert_eq!(calls.len() as u32, 2 * (MAX_DROP_RETRIES + 1));
        // DME_RETRY for ever: given up after MAX_DROP_RETRIES more tries.
        let (calls, _) = run(&l, drop(&["D.TXT"]), &|c| if c[1] == DM_DRAGERROR { DME_RETRY } else { 0 });
        assert_eq!(calls.len() as u32, MAX_DROP_RETRIES + 1);
    }

    /// A window's host drops go with it, and no other's.
    #[test]
    fn a_destroyed_windows_host_drops_go() {
        let mut t = DragTable::default();
        let (gone, stays) = (0x1001, 0x1002);
        t.host_drops.insert(1, (gone, Vec::new()));
        t.host_drops.insert(gone, (stays, Vec::new())); // a number like a window's
        t.forget_windows(&[gone]);
        assert_eq!(t.host_drops.keys().collect::<Vec<_>>(), [&gone]);
    }

    /// Run drag chains, answering each guest call with `answer(msg)`; the
    /// messages made, in order, and the result.
    fn run(l: &Loader, mut r: ApiResult, answer: &dyn Fn(&[u32]) -> u32) -> (Vec<Vec<u32>>, u32) {
        let mut calls = Vec::new();
        loop {
            let mut chain = match r {
                ApiResult::Normal(v) => return (calls, v),
                ApiResult::CallChain(c) => c,
                other => panic!("{other:?}"),
            };
            while let Some(step) = chain.steps.pop_front() {
                let CallStep::Guest { args, block, .. } = step else { panic!("built-in step") };
                let mut seen = args.clone();
                seen.extend(block);
                chain.returned(answer(&seen), false);
                calls.push(seen);
            }
            r = match l.finish_chain(&chain) {
                ChainEnd::Next(c) => ApiResult::CallChain(c),
                ChainEnd::Return(v) => ApiResult::Normal(v),
                other => panic!("{other:?}"),
            };
        }
    }

    #[test]
    fn a_drag_over_the_client_drops_where_it_is_accepted() {
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        // WM_BEGINDRAG armed the feed; the pointer moved over the client and
        // the button came up before DrgDrag looked.
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        l.shared.drag_channel.released(DRAG_BUTTON, (ox + 160, oy + 60));
        let (calls, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|c| {
            if c[1] == DM_DRAGOVER { DOR_DROP | (0x10 << 16) } else { 0 }
        });
        assert_eq!(target, client);
        let msgs: Vec<u32> = calls.iter().map(|c| c[1]).collect();
        assert_eq!(msgs, vec![DM_DRAGOVER, DM_DROP]);
        assert_eq!(calls[0][3], ((ox + 160) as u32 & 0xFFFF) | (((oy + 60) as u32) << 16), "desktop coordinates");
        assert_eq!(l.guest_read::<i16>(pd.wrapping_add(DI_X_DROP)), Some((ox + 160) as i16));
        assert_eq!(l.guest_read::<u32>(pd.wrapping_add(DI_HWND_SOURCE)), Some(frame));
        assert_eq!(ok(l.drg_query_drag_status()), 0, "over");
        assert!(!l.shared.drag_channel.active());
    }

    /// The source's window hears each reply (DM_DRAGOVERNOTIFY), its
    /// usOperation is what a drag without a key asks for, and the
    /// DRAGIMAGEs' offsets are in the DRAGITEMs at the drop.
    #[test]
    fn the_source_has_its_say_and_hears_the_replies() {
        use super::super::pm_dragimage::*;
        let l = Loader::new_mock();
        let (_, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 3));
        l.guest_write::<u16>(pd.wrapping_add(DI_OPERATION), DO_MOVE).unwrap();
        let img = BUF + 0x100;
        for i in 0..2 {
            let at = img + i * DRAGIMAGE_SIZE;
            l.guest_write_bytes(at, &[0; DRAGIMAGE_SIZE as usize]).unwrap();
            l.guest_write::<i16>(at.wrapping_add(DIM_CX_OFFSET), 10 * (i as i16 + 1)).unwrap();
            l.guest_write::<i16>(at.wrapping_add(DIM_CY_OFFSET), -5 * (i as i16 + 1)).unwrap();
        }
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        l.shared.drag_channel.released(DRAG_BUTTON, (ox + 150, oy + 50));
        let at_drop = std::cell::Cell::new(None);
        let reply = DOR_DROP | u32::from(DO_COPY) << 16;
        let (calls, target) = run(&l, l.drg_drag(0, client, pd, img, 2, VK_ENDDRAG), &|c| {
            let offsets = |i: u32| {
                let item = pd + DRAGINFO_SIZE + i * DRAGITEM_SIZE;
                (l.guest_read::<i16>(item + DIT_CX_OFFSET).unwrap(), l.guest_read::<i16>(item + DIT_CY_OFFSET).unwrap())
            };
            match c[1] {
                DM_DRAGOVER => { assert_eq!(l.guest_read::<u16>(pd.wrapping_add(DI_OPERATION)), Some(DO_MOVE)); reply }
                DM_DROP => { at_drop.set(Some([offsets(0), offsets(1), offsets(2)])); 0 }
                _ => 0,
            }
        });
        assert_eq!(target, client);
        assert_eq!(calls.iter().map(|c| c[1]).collect::<Vec<_>>(), [DM_DRAGOVER, DM_DRAGOVERNOTIFY, DM_DROP]);
        assert_eq!((calls[1][0], calls[1][2], calls[1][3]), (client, pd, reply), "to the source, with the reply");
        assert_eq!(at_drop.get(), Some([(10, -5), (20, -10), (20, -10)]), "the last one's for what is left");
        // Pictures that cannot be read begin no drag, nor does one while
        // another window has the mouse.
        assert_eq!(ok(l.drg_drag(0, client, pd, 0xFFFF_FFF0, 1, VK_ENDDRAG)), 0);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq[&0];
            let other = wm.create_window("W".into(), HWND_DESKTOP, hmq);
            wm.set_capture(other);
            assert_eq!(wm.capture.hwnd(), other);
        }
        assert_eq!(ok(l.drg_drag(0, client, pd, 0, 0, VK_ENDDRAG)), 0);
        assert!(l.shared.window_mgr.lock_or_recover().drag.session.is_none());
    }

    /// DrgGetPS while a drag is in progress for this program: also another
    /// program's, from its first DM_DRAGOVER to the end of the DM_DRAGLEAVE
    /// or DM_DROP; and what a target chooses about another's drag.
    #[test]
    fn a_target_hears_of_a_drag_until_it_leaves_or_drops() {
        let l = Loader::new_mock();
        l.shared.window_mgr.lock_or_recover().set_handle_slot(1);
        let (_, client, _cnr) = desk(&l);
        let hears = |f: &dyn Fn(&mut DragTable)| f(&mut l.shared.window_mgr.lock_or_recover().drag);
        assert_eq!(ok(l.drg_get_ps(0, client)), 0, "no drag");
        for last in [DM_DRAGLEAVE, DM_DROP] {
            hears(&|d| d.hears(client, 0x3000, true));
            hears(&|d| d.has_heard(client, DM_DRAGOVER));
            assert_eq!(ok(l.drg_query_drag_status()), DGS_DRAGINPROGRESS);
            let hps = ok(l.drg_get_ps(0, client));
            assert_ne!(hps, 0);
            hears(&|d| d.has_heard(client, last));
            assert_eq!(ok(l.drg_query_drag_status()), 0);
            assert_eq!(ok(l.drg_get_ps(0, client)), 0);
            assert_eq!(ok(l.drg_release_ps(0, hps)), 1, "given back all the same");
            assert_eq!(ok(l.drg_release_ps(0, hps)), 0);
        }
        hears(&|d| d.hears(client, 0x3000, false));
        hears(&|d| d.forget_windows(&[client]));
        assert_eq!(ok(l.drg_get_ps(0, client)), 0, "its window went");
        // The other side: only the present target of the drag is listened to.
        let shape = PointerShape::System(crate::gui::pointer::SystemPointer::Wait);
        l.shared.window_mgr.lock_or_recover().drag.session = Some(DragSession {
            source: client, pdinfo: 0x3000, button: 2, target: 0x20_1001, reply: 0, never: false, default_op: DO_DEFAULT,
            pointer: 0, tid: 0, target_pid: 7, awaiting: true, files: false });
        l.target_looks(Some(0x20_1002), 0x3000, DRAG_LOOK_POINTER, shape.clone());
        l.target_looks(Some(0x20_1001), 0x4000, DRAG_LOOK_POINTER, shape.clone());
        assert!(l.shared.window_mgr.lock_or_recover().drag.look.pointer.is_none());
        // As the other program's DrgSetDragPointer sends it.
        let look = WinCall::DragLook { target: 0x20_1001, pdinfo: 0x3000, look: DRAG_LOOK_POINTER,
                                       shape: crate::gui::pointer::to_protocol(Some(shape.clone())) };
        assert_eq!(crate::desktop::client::Responder::answer(&l, 0, client, &look), Some(WinReply::Value(0)));
        assert_eq!(l.shared.window_mgr.lock_or_recover().drag.look.pointer, Some(shape));
    }

    /// A window that is gone before it gets the DM_DROP took nothing: the
    /// source hears NULLHANDLE, and keeps the strings. One whose program
    /// ended after it got the drop may have deleted them.
    #[test]
    fn a_drop_that_never_arrived_was_none() {
        let l = Loader::new_mock();
        let (_, client, _cnr) = desk(&l);
        for (is_refused, result) in [(true, 0), (false, 0x20_1001)] {
            let pd = ok(l.drg_alloc_draginfo(0, 1));
            {
                let mut wm = l.shared.window_mgr.lock_or_recover();
                wm.drag.session = Some(DragSession {
                    source: client, pdinfo: pd, button: 2, target: 0x20_1001, reply: DOR_DROP, never: false, default_op: DO_DEFAULT,
                    pointer: 0, tid: 0, target_pid: 7, awaiting: false, files: false });
                wm.drag.run.is_refused = is_refused;
            }
            assert_eq!(ok(l.drag_step_done(DRAG_STAGE_DROP, DOR_NEVERDROP)), result);
            assert!(l.shared.window_mgr.lock_or_recover().drag.session.is_none());
        }
        // Nothing takes the call: refused.
        l.shared.window_mgr.lock_or_recover().drag.session = Some(DragSession {
            source: client, pdinfo: 0x3000, button: 2, target: 0x20_1001, reply: DOR_DROP, never: false, default_op: DO_DEFAULT,
            pointer: 0, tid: 0, target_pid: 7, awaiting: false, files: false });
        let drop = DragAction::Remote { hwnd: 0x20_1001, call: WinCall::Drag { msg: DM_DROP, pdinfo: 0x3000, x: 0, y: 0 } };
        assert_eq!(ok(l.drag_run(vec![drop], DRAG_STAGE_DROP)), 0);
    }

    /// The strings of a drop on another program's window are handed to that
    /// program, each once, and taken back when it never got the drop.
    #[test]
    fn a_drops_strings_go_with_it() {
        use crate::desktop::proto::{ClientMsg, ServerMsg, PROTOCOL_VERSION};
        const TARGET: u32 = 0x20_1001;
        let l = Loader::new_mock();
        let (_, client, _cnr) = desk(&l);
        let pd = ok(l.drg_alloc_draginfo(0, 2));
        for (i, strings) in [(0, [3, 9, 3, 0, 9]), (1, [3, 9, 7, 7, 7])] {
            for (off, h) in ITEM_STRINGS.into_iter().zip(strings) {
                l.guest_write::<u32>(pd + DRAGINFO_SIZE + i * DRAGITEM_SIZE + off, h).unwrap();
            }
        }
        let (ours, server) = crate::desktop::transport::Conn::pair().unwrap();
        let heard = std::thread::spawn(move || {
            server.recv().unwrap();
            server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 1, width: 800, height: 600, frame_ns: 16_666_667,
                                              scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
            let mut gifts = Vec::new();
            while gifts.len() < 2 {
                let (p, _) = server.recv().unwrap().unwrap();
                if let Ok(ClientMsg::Call { hwnd: SERVER_ADDRESS, call: WinCall::StrGive { target, handles, back }, .. }) = ClientMsg::decode(&p) {
                    gifts.push((target, handles, back));
                }
            }
            gifts
        });
        let link = crate::desktop::client::DesktopLink::handshake(ours).unwrap();
        assert!(l.shared.desktop_link.set(link).is_ok());
        l.give_item_strings(TARGET, pd, false);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.drag.session = Some(DragSession {
                source: client, pdinfo: pd, button: 2, target: TARGET, reply: DOR_DROP, never: false, default_op: DO_DEFAULT,
                pointer: 0, tid: 0, target_pid: 7, awaiting: false, files: false });
            wm.drag.run.is_refused = true;
        }
        assert_eq!(ok(l.drag_step_done(DRAG_STAGE_DROP, DOR_NEVERDROP)), 0);
        assert_eq!(heard.join().unwrap(), [(TARGET, vec![3, 9, 7], false), (TARGET, vec![3, 9, 7], true)]);
    }

    /// Esc ends the wait for another program's window that never answers:
    /// it held the program's mouse until that program ended. Before the
    /// drop the drag is over; a window that has the drop counts as one that
    /// failed in it.
    #[test]
    fn esc_ends_a_drag_over_a_window_that_never_answers() {
        use crate::desktop::proto::{ServerMsg, PROTOCOL_VERSION};
        const TARGET: u32 = 0x20_1001;
        for stage in [DRAG_STAGE_OVER, DRAG_STAGE_DROP] {
            let l = Loader::new_mock();
            let (_, client, _cnr) = desk(&l);
            let pd = ok(l.drg_alloc_draginfo(0, 1));
            let (ours, server) = crate::desktop::transport::Conn::pair().unwrap();
            let silent = std::thread::spawn(move || {
                server.recv().unwrap();
                server.send(&ServerMsg::Welcome { version: PROTOCOL_VERSION, slot: 1, width: 800, height: 600, frame_ns: 16_666_667,
                                                  scale: 1000, text_scale: 1000 }.encode(), None).unwrap();
                while let Ok(Some(_)) = server.recv() {}
            });
            let link = crate::desktop::client::DesktopLink::handshake(ours).unwrap();
            assert!(l.shared.desktop_link.set(link).is_ok());
            l.shared.window_mgr.lock_or_recover().drag.session = Some(DragSession {
                source: client, pdinfo: pd, button: 2, target: TARGET, reply: DOR_DROP, never: false, default_op: DO_DEFAULT,
                pointer: 0, tid: 0, target_pid: 7, awaiting: stage == DRAG_STAGE_OVER, files: false });
            l.shared.drag_channel.feed.lock_or_recover().active = true;
            let msg = if stage == DRAG_STAGE_OVER { DM_DRAGOVER } else { DM_DROP };
            let (said, hears) = std::sync::mpsc::channel();
            let drag = Loader { shared: Arc::clone(&l.shared), ..Loader::new_mock() };
            let waits = std::thread::spawn(move || {
                let call = DragAction::Remote { hwnd: TARGET, call: WinCall::Drag { msg, pdinfo: pd, x: 0, y: 0 } };
                said.send(ok(drag.drag_run(vec![call], stage))).unwrap();
            });
            assert!(hears.recv_timeout(std::time::Duration::from_millis(100)).is_err(), "it waits without a limit");
            assert!(l.shared.drag_channel.cancel());
            assert_eq!(hears.recv_timeout(std::time::Duration::from_secs(10)), Ok(0), "no drop (stage {stage})");
            waits.join().unwrap();
            assert!(l.shared.window_mgr.lock_or_recover().drag.session.is_none() && !l.shared.drag_channel.active());
            drop(l);
            drop(silent);
        }
    }

    /// WinDefWindowProc: DM_DROP frees a DRAGINFO that is not this
    /// program's own drag's, and deletes the items' strings, which are the
    /// target's from the drop on; DM_RENDERCOMPLETE tells the item's window that
    /// the target failed.
    #[test]
    fn the_default_procedure_lets_go_of_a_drop() {
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        for (source, stays) in [(frame, 1), (0, 0)] {
            let pd = ok(l.drg_alloc_draginfo(0, 1));
            l.guest_write::<u32>(pd.wrapping_add(DI_HWND_SOURCE), source).unwrap();
            let name = l.hstr_add_text(0, "a name").unwrap();
            l.guest_write::<u32>(pd + DRAGINFO_SIZE + DIT_SOURCE, name).unwrap();
            assert_eq!(ok(l.def_window_proc(0, client, DM_DROP, pd, 0)), 0);
            assert_eq!(ok(l.drg_access_draginfo(0, pd)), stays);
            assert_eq!(l.hstr_bytes(0, name), None);
        }
        // Deleted by the target's procedure and again by the default one:
        // another program's use of the same text stays.
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        let item = pd + DRAGINFO_SIZE;
        l.guest_write::<u32>(pd.wrapping_add(DI_HWND_SOURCE), frame).unwrap();
        let name = l.hstr_add_text(0, "a name").unwrap();
        assert_eq!(l.hstr_add_text(0, "a name"), Some(name));
        l.guest_write::<u32>(item + DIT_SOURCE, name).unwrap();
        assert_eq!(ok(l.drg_delete_draginfo_str_handles(0, pd)), 1);
        assert_eq!(ok(l.def_window_proc(0, client, DM_DROP, pd, 0)), 0);
        assert_eq!(l.hstr_bytes(0, name), Some(b"a name".to_vec()));
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        let item = pd + DRAGINFO_SIZE;
        l.guest_write::<u32>(item + DIT_HWND_ITEM, client).unwrap();
        l.guest_write::<u32>(item + DIT_ITEM_ID, 77).unwrap();
        let transfer = ok(l.drg_alloc_dragtransfer(0, 1));
        l.guest_write::<u32>(transfer + DT_PDITEM, item).unwrap();
        let told = l.def_window_proc(0, client, DM_RENDERCOMPLETE, transfer, 0);
        assert!(matches!(told, ApiResult::Callback { hwnd, msg: DM_ENDCONVERSATION, mp1: 77, mp2, .. }
                         if hwnd == client && u32::try_from(mp2) == Ok(DMFL_TARGETFAIL)), "{told:?}");
        assert_eq!(ok(l.def_window_proc(0, client, DM_RENDERCOMPLETE, 0xFFFF_FFF0, 0)), 0, "no DRAGTRANSFER");
    }

    /// Text in the program's code page is matched and given back in it, and
    /// a string without an end is none.
    #[test]
    fn drag_text_is_in_the_programs_code_page() {
        let l = Loader::new_mock();
        let put = |at: u32, bytes: &[u8]| { l.guest_write_bytes(at, bytes).unwrap(); at };
        let size_text = [b'G', b'r', 0x94, 0xE1, b'e', 0]; // "Größe" in 850 and 437
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        let kind = ok(l.drg_add_str_handle(0, put(BUF, &size_text)));
        let item = pd + DRAGINFO_SIZE;
        l.guest_write::<u32>(item + DIT_TYPE, kind).unwrap();
        let list = put(BUF + 0x40, b"Text,Gr\x94\xE1e\0");
        assert_eq!(ok(l.drg_verify_type(0, item, list, true)), 1, "DrgVerifyTrueType takes a list");
        assert_eq!(ok(l.drg_query_true_type(0, item, None)), 5);
        assert_eq!(ok(l.drg_query_true_type(0, item, Some((32, BUF + 0x80)))), 1);
        assert_eq!(l.guest_read_bytes(BUF + 0x80, 6).unwrap(), size_text);
        let h = l.hstr_add_text(0, "Größe").unwrap();
        assert_eq!(h, kind);
        l.guest_write_bytes(BUF + 0x100, &vec![b'x'; MAX_STR_LEN + 1]).unwrap();
        assert_eq!(ok(l.drg_add_str_handle(0, BUF + 0x100)), 0, "too long");
    }

    #[test]
    fn a_refused_drop_leaves_and_returns_nothing() {
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        l.shared.drag_channel.released(DRAG_BUTTON, (ox + 150, oy + 50));
        let (calls, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|_| DOR_NODROP);
        assert_eq!(target, 0);
        assert_eq!(calls.iter().map(|c| c[1]).collect::<Vec<_>>(), vec![DM_DRAGOVER, DM_DRAGLEAVE]);
    }

    /// A lazy drag's drop on a container tells its owner CN_DROPNOTIFY with
    /// a CNRLAZYDRAGINFO (the DRAGINFO, the record or NULL, the container)
    /// in place of CN_DROP (PM Reference; ADR-0045 addendum).
    #[test]
    fn a_lazy_drop_on_a_container_is_cn_dropnotify() {
        use super::super::pm_container::{CN_DROP, CN_DROPNOTIFY};
        let l = Loader::new_mock();
        let (_frame, client, cnr) = desk(&l);
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        let step = |lazy| match l.drag_step(cnr, DM_DROP, pd, (0, 0), (20, 20), lazy) {
            Some(CallStep::Guest { args, block, .. }) => (args[0], args[1], args[2] >> 16, block),
            _ => panic!("the owner is not asked"),
        };
        assert_eq!(step(false), (client, WM_CONTROL, CN_DROP, vec![pd, 0]));
        assert_eq!(step(true), (client, WM_CONTROL, CN_DROPNOTIFY, vec![pd, 0, cnr]));
        // A WE program's CNRDRAGINFO / CNRLAZYDRAGINFO: 8-byte pointers
        // (round seven W3).
        l.shared.we_program.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(step(false), (client, WM_CONTROL, CN_DROP, vec![pd, 0, 0, 0]));
        assert_eq!(step(true), (client, WM_CONTROL, CN_DROPNOTIFY, vec![pd, 0, 0, 0, cnr]));
    }

    #[test]
    fn a_container_target_asks_its_owner() {
        let l = Loader::new_mock();
        let (frame, client, cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(cnr).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 20, oy + 20));
        l.shared.drag_channel.released(DRAG_BUTTON, (ox + 20, oy + 20));
        let (calls, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|c| {
            if c[2] >> 16 == super::super::pm_container::CN_DRAGOVER { DOR_DROP } else { 0 }
        });
        assert_eq!(target, cnr);
        use super::super::pm_container::{CN_DRAGOVER, CN_DROP};
        let codes: Vec<(u32, u32, u32)> = calls.iter().map(|c| (c[0], c[1], c[2] >> 16)).collect();
        assert_eq!(codes, vec![(client, WM_CONTROL, CN_DRAGOVER), (client, WM_CONTROL, CN_DROP)]);
        assert_eq!((calls[0][4], calls[0][5]), (pd, 0), "CNRDRAGINFO: no record under the pointer");
    }

    /// A subclassed container is asked by the message, and the built-in
    /// procedure the subclass hands it on to asks the owner, whose answer
    /// is the message's.
    #[test]
    fn a_subclassed_container_asks_its_owner_when_handed_the_message() {
        use super::super::pm_container::{CN_DRAGOVER, CN_DROP, CN_DROPNOTIFY};
        const PROC: u32 = 0x0040_0000;
        let l = Loader::new_mock();
        let (_frame, client, cnr) = desk(&l);
        l.shared.window_mgr.lock_or_recover().get_window_mut(cnr).unwrap().pfn_wp = PROC;
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(cnr).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        let pos = (ox + 20, oy + 20);
        let at = (pos.0 as u16 as u32) | (pos.1 as u16 as u32) << 16;
        for (msg, lazy, code) in [(DM_DRAGOVER, false, CN_DRAGOVER), (DM_DROP, false, CN_DROP), (DM_DROP, true, CN_DROPNOTIFY)] {
            match l.drag_step(cnr, msg, pd, pos, (20, 20), lazy) {
                Some(CallStep::Guest { proc_addr, args, .. }) => assert_eq!((proc_addr, args[0], args[1]), (PROC, cnr, msg)),
                other => panic!("{other:?}"),
            }
            match l.dispatch_builtin_control(cnr, msg, pd, if msg == DM_DRAGOVER { at } else { 0 }) {
                ApiResult::CallChain(c) => match &c.steps[0] {
                    CallStep::Guest { args, .. } => assert_eq!((args[0], args[1], args[2] >> 16), (client, WM_CONTROL, code)),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            }
        }
        // A drop the program sends itself after a lazy one is a drop.
        let code_of = |msg: u32, pd: u32| match l.forwarded_drag_message(0, cnr, msg, pd, at) {
            Some(ApiResult::CallChain(c)) => match &c.steps[0] {
                CallStep::Guest { args, .. } => Some(args[2] >> 16),
                other => panic!("{other:?}"),
            },
            None => None,
            other => panic!("{other:?}"),
        };
        assert_eq!(code_of(DM_DROP, pd), Some(CN_DROP));
        assert_eq!(code_of(DM_DRAGLEAVE, pd), Some(super::super::pm_container::CN_DRAGLEAVE));
        assert!(l.forwarded_drag_message(0, client, DM_DRAGOVER, pd, at).is_none(), "no container");
        // Memory that is no drag's DRAGINFO, readable or not.
        for (msg, no_info) in [(DM_DROP, 0xFFFF_FFF0), (DM_DROP, 0x9000), (DM_DRAGOVER, 0x9000)] {
            assert_eq!(code_of(msg, no_info), None, "{msg:#x} {no_info:#x}");
        }
    }

    #[test]
    fn an_accepting_container_shows_target_emphasis_until_the_drop() {
        use super::super::pm_container::{TargetEmph, CN_DRAGAFTER, CN_DRAGOVER, CMA_FIRST, CA_ORDEREDTARGETEMPH, CV_NAME};
        let l = Loader::new_mock();
        let (frame, _client, cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(cnr).unwrap();
        let emph = |l: &Loader| l.shared.window_mgr.lock_or_recover().get_window(cnr)
            .and_then(|w| w.container.as_ref().and_then(|c| c.target));
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 20, oy + 20));
        let overs = std::cell::Cell::new(0);
        let seen = std::cell::Cell::new(None);
        let (_, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|c| {
            if c[2] >> 16 != CN_DRAGOVER { return 0; }
            overs.set(overs.get() + 1);
            if overs.get() == 1 {
                l.shared.drag_channel.moved((ox + 30, oy + 30));
            } else {
                // The first reply accepted: the emphasis shows meanwhile.
                seen.set(emph(&l));
                l.shared.drag_channel.released(DRAG_BUTTON, (ox + 30, oy + 30));
            }
            DOR_DROP
        });
        assert_eq!(target, cnr);
        assert_eq!(seen.get(), Some(TargetEmph::Whole), "no record under the pointer: the whole container");
        assert_eq!(emph(&l), None, "gone with the drop");
        // Ordered target emphasis in the name view: an empty container
        // takes the drop before its first record.
        l.shared.window_mgr.lock_or_recover().get_window_mut(cnr).unwrap().container.as_mut().unwrap()
            .info.window_attr = CV_NAME | CA_ORDEREDTARGETEMPH;
        assert_eq!(l.container_drag_target(cnr, (20, 20)), (CN_DRAGAFTER, CMA_FIRST, TargetEmph::After(CMA_FIRST)));
        // A refusal shows none.
        l.shared.window_mgr.lock_or_recover().drag.cnr_pending = Some((cnr, TargetEmph::Whole));
        l.container_drag_reply(cnr, DOR_NODROP);
        assert_eq!(emph(&l), None);
    }

    #[test]
    fn a_value_set_target_asks_its_owner_with_the_item() {
        use super::super::pm_valueset::CLASS_VALUESET;
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let vs = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.get_window(client).unwrap().hmq;
            let vs = wm.create_window(CLASS_VALUESET.into(), client, hmq);
            let w = wm.get_window_mut(vs).unwrap();
            (w.x, w.y, w.cx, w.cy, w.visible, w.owner, w.id) = (150, 10, 100, 80, true, client, 7);
            // VSCDATA: 1 row, 1 column.
            let mut ctl = 8u32.to_le_bytes().to_vec();
            ctl.extend_from_slice(&[1, 0, 1, 0]);
            wm.build_slider_or_valueset(vs, &ctl);
            vs
        };
        l.dispatch_builtin_control(vs, super::super::constants::VM_SETITEMATTR, 1 | (1 << 16),
                                   (1 << 16) | u32::from(super::super::constants::VIA_DROPONABLE));
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(vs).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 50, oy + 40));
        l.shared.drag_channel.released(DRAG_BUTTON, (ox + 50, oy + 40));
        // The pointer leaves it: VN_DRAGLEAVE, with no item.
        match l.drag_step(vs, DM_DRAGLEAVE, pd, (ox + 50, oy + 40), (50, 40), false) {
            Some(CallStep::Guest { args, block, .. }) => assert_eq!((args[1], args[2], block), (WM_CONTROL, VN_DRAGLEAVE << 16 | 7, vec![pd, 0])),
            other => panic!("{other:?}"),
        }
        let (calls, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|c| {
            if c[2] >> 16 == VN_DRAGOVER { DOR_DROP } else { 0 }
        });
        assert_eq!(target, vs);
        let seen: Vec<(u32, u32, u32, u32, u32)> = calls.iter().map(|c| (c[0], c[1], c[2], c[4], c[5])).collect();
        let item = 1 | (1 << 16);
        assert_eq!(seen, vec![(client, WM_CONTROL, (VN_DRAGOVER << 16) | 7, pd, item),
                              (client, WM_CONTROL, (VN_DROP << 16) | 7, pd, item)], "VSDRAGINFO: pDragInfo, row 1, column 1");
    }

    #[test]
    fn the_draginfo_cannot_be_freed_during_the_drag() {
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        let r = l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG);
        assert!(matches!(r, ApiResult::CallChain(_)), "DM_DRAGOVER");
        assert_eq!(ok(l.drg_query_drag_status()), DGS_DRAGINPROGRESS);
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 0, "PMERR_SOURCE_SAME_AS_TARGET");
        assert_eq!(ok(l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG)), 0, "already dragging");
        // Esc ends it.
        assert!(l.shared.drag_channel.cancel());
        let ApiResult::CallChain(mut chain) = r else { unreachable!() };
        chain.steps.clear();
        chain.returned(DOR_DROP, false);
        let end = l.finish_chain(&chain);
        let ChainEnd::Next(mut leave) = end else { panic!("{end:?}") };
        leave.steps.clear();
        leave.returned(0, false);
        assert_eq!(l.finish_chain(&leave), ChainEnd::Return(0));
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 1);
    }

    /// The errors of the calls that no program can provoke by itself: what
    /// a drag under way refuses, and full tables.
    #[test]
    fn a_drag_under_way_and_full_tables_refuse() {
        let l = Loader::new_mock();
        let (frame, _, _) = desk(&l);
        let error = |r: ApiResult| (ok(r), l.shared.pm_errors.take(0) & 0xFFFF);
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.window_mgr.lock_or_recover().drag.session = Some(DragSession {
            source: frame, pdinfo: pd, button: 2, target: 0, reply: 0, never: false, default_op: DO_DEFAULT, pointer: 0,
            tid: 0, target_pid: 0, awaiting: false, files: false });
        assert_eq!(error(l.drg_free_draginfo(0, pd)), (0, PMERR_SOURCE_SAME_AS_TARGET));
        assert_eq!(error(l.drg_realloc_draginfo(0, pd, 2)), (0, PMERR_ALREADY_DRAGGING));
        assert_eq!(error(l.drg_lazy_drag(0, frame, pd)), (0, PMERR_ALREADY_DRAGGING));
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.drag.session = None;
            for i in 0..MAX_DRAG_INFOS as u32 { wm.drag.infos.insert(0x7000_0000 + i, DragInfoBlock { items: 1 }); }
            for i in 0..MAX_STR_HANDLES { wm.drag.strings.add(format!("{i}").as_bytes()).unwrap(); }
        }
        assert_eq!(error(l.drg_alloc_draginfo(0, 1)), (0, PMERR_INSUFFICIENT_MEMORY));
        assert_eq!(error(l.drg_realloc_draginfo(0, pd, 2)), (0, PMERR_INSUFFICIENT_MEMORY));
        assert_eq!(error(l.drg_add_str_handle(0, put_str(&l, BUF, "one more"))), (0, PMERR_RESOURCE_DEPLETION));
        // Memory is used up by the largest arrays there are.
        let size = MAX_DRAG_TRANSFERS * l.dragtransfer_size();
        let mut last = NO_ERROR;
        for _ in 0..=(u32::MAX / size) {
            if let (0, e) = error(l.drg_alloc_dragtransfer(0, MAX_DRAG_TRANSFERS)) { last = e; break }
        }
        assert_eq!(last, PMERR_INSUFFICIENT_MEMORY);
    }

    /// F1 during a drag: it ends without a drop (DM_DRAGLEAVE, NULLHANDLE)
    /// and the window under the pointer is posted DM_DROPHELP with the
    /// DRAGINFO, which stays until both the source and the target let go of
    /// it; a container posted it tells its owner CN_DROPHELP.
    #[test]
    fn f1_ends_the_drag_and_posts_drop_help_to_the_target() {
        use super::super::pm_container::CN_DROPHELP;
        let l = Loader::new_mock();
        let (frame, client, cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        assert!(!l.shared.drag_channel.help(), "no drag armed or running");
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        let asked = std::cell::Cell::new(false);
        let (calls, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|c| {
            if c[1] == DM_DRAGOVER && !asked.replace(true) {
                assert!(l.shared.drag_channel.help());
            }
            DOR_DROP
        });
        assert_eq!(target, 0, "no drop");
        let msgs: Vec<u32> = calls.iter().map(|c| c[1]).collect();
        assert_eq!(msgs, [DM_DRAGOVER, DM_DRAGLEAVE]);
        let posted: Vec<(u32, u32, u32)> = {
            let wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.get_window(client).unwrap().hmq;
            wm.get_mq(hmq).unwrap().lock_or_recover().messages.iter().map(|m| (m.hwnd, m.msg, m.mp1)).collect()
        };
        assert!(posted.contains(&(client, DM_DROPHELP, pd)), "{posted:?}");
        // The source frees it first: only let go of; the target's default
        // processing frees it.
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 1);
        assert_eq!(ok(l.drg_access_draginfo(0, pd)), 1, "still the target's");
        assert_eq!(ok(l.def_window_proc(0, client, DM_DROPHELP, pd, 0)), 0);
        assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0, "freed");
        // Posted to a container: its owner hears CN_DROPHELP with a
        // CNRDRAGINFO (no record under the point); the DRAGINFO goes after.
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.guest_write::<i16>(pd.wrapping_add(DI_X_DROP), (ox + 20) as i16).unwrap();
        l.guest_write::<i16>(pd.wrapping_add(DI_Y_DROP), (oy + 20) as i16).unwrap();
        l.shared.window_mgr.lock_or_recover().owner_calls.clear();
        assert_eq!(ok(l.dispatch_builtin_control(cnr, DM_DROPHELP, pd, 0)), 0);
        let mut calls = l.shared.window_mgr.lock_or_recover().owner_calls.clone();
        let [call] = calls.make_contiguous()[..] else { panic!("{calls:?}") };
        assert_eq!(call.kind, super::super::pm_owner::OwnerCallKind::DropHelp { code: CN_DROPHELP, block: [pd, 0] });
        let super::super::pm_owner::OwnerSetup::Call { msg, mp1, .. } = l.owner_call_setup(&call) else { panic!() };
        assert_eq!((msg, mp1), (WM_CONTROL, (CN_DROPHELP << 16) | 5));
        l.owner_call_finish(&call, 0, 0, &[]);
        assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0, "freed after the owner's answer");
    }

    #[test]
    fn the_drag_carries_its_picture_until_it_ends() {
        use super::super::pm_dragimage::*;
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        // One DRAGIMAGE: the information icon, 16 pels right of the hot spot.
        let img = BUF + 0x100;
        let hptr = super::super::pm_pointer::PointerManager::system_handle(SPTR_ICONINFORMATION);
        l.guest_write_bytes(img, &[0; DRAGIMAGE_SIZE as usize]).unwrap();
        l.guest_write::<u32>(img.wrapping_add(DIM_HIMAGE), hptr).unwrap();
        l.guest_write::<u32>(img.wrapping_add(DIM_FL), DRG_ICON).unwrap();
        l.guest_write::<i16>(img.wrapping_add(DIM_CX_OFFSET), 16).unwrap();
        // A polygon without points makes no picture.
        l.guest_write::<u32>(img + DRAGIMAGE_SIZE + DIM_FL, DRG_POLYGON).unwrap();
        assert!(l.drag_image(img + DRAGIMAGE_SIZE, 1).is_none());
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        let r = l.drg_drag(0, frame, pd, img, 2, VK_ENDDRAG);
        let image = l.shared.window_mgr.lock_or_recover().drag.image.clone().expect("a picture");
        let crate::gui::pointer::PointerShape::Image(p) = &image.accepted else { panic!() };
        assert_eq!((p.hot_x, p.width as i32), (0, 16 + super::super::pm_msgbox::MSGBOX_ICON_SIZE));
        assert_ne!(image.accepted, image.refused);
        // The target's own, for as long as the pointer is over it.
        let look = || l.shared.window_mgr.lock_or_recover().drag.look.clone();
        assert_eq!(ok(l.drg_set_drag_image(0, pd, 0, 0)), 0, "no picture");
        assert!(look().accepted.is_none());
        assert_eq!(ok(l.drg_set_drag_image(0, pd, img, 1)), 1);
        assert!(look().accepted.is_some() && look().refused.is_some());
        assert_eq!(ok(l.drg_set_drag_pointer(0, pd, 0x7777)), 0, "no pointer");
        assert_eq!(ok(l.drg_set_drag_pointer(0, pd, hptr)), 1);
        assert!(look().pointer.is_some());
        assert_eq!(l.shared.window_mgr.lock_or_recover().drag.image, Some(image), "the drag's stays");
        assert!(l.shared.drag_channel.cancel());
        let ApiResult::CallChain(mut chain) = r else { panic!("{r:?}") };
        chain.steps.clear();
        chain.returned(DOR_DROP, false);
        let ChainEnd::Next(mut leave) = l.finish_chain(&chain) else { panic!() };
        leave.steps.clear();
        leave.returned(0, false);
        assert_eq!(l.finish_chain(&leave), ChainEnd::Return(0));
        assert!(l.shared.window_mgr.lock_or_recover().drag.image.is_none(), "gone with the drag");
        assert!(look().accepted.is_none() && look().pointer.is_none());
        assert_eq!(ok(l.drg_set_drag_image(0, pd, img, 1)), 0, "a DRAGINFO, no drag");
    }

    #[test]
    fn without_the_sessions_desktop_drag_blocks_stay_in_the_process() {
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        assert!(!in_arena(pd), "no session: process memory");
        assert!(!l.give_drag_block(pd, 7), "nothing to give");
        assert!(l.accept_draginfo(pd), "its own");
        assert!(!l.accept_draginfo(0x4000), "not a DRAGINFO, not in the arena");
        // DrgPushDraginfo to this program's windows needs nothing.
        assert_eq!(ok(l.drg_push_draginfo(0, pd, client)), 1);
        assert_eq!(ok(l.drg_push_draginfo(0, pd, 0x7777)), 0, "no such window");
        assert_eq!(ok(l.drg_push_draginfo(0, 0x4000, frame)), 0, "not a DRAGINFO");
        // Transfers sent or posted to this program's windows take the
        // ordinary path; a transfer it was never given cannot be freed.
        let t = ok(l.drg_alloc_dragtransfer(0, 1));
        assert_eq!(l.transfer_block(t + 4), Some(t));
        assert!(l.drg_transfer_to_other(0, &[client, DM_RENDER, t, 0], false).is_none());
        assert_eq!(ok(l.drg_free_dragtransfer(0, 0x4000)), 0);
        assert_eq!(ok(l.drg_free_dragtransfer(0, t)), 1);
    }

    #[test]
    fn drag_input_is_fed_only_while_armed_or_active() {
        let ch = DragChannel::default();
        ch.moved((5, 5));
        assert!(!ch.feed.lock_or_recover().moved, "no drag");
        assert!(!ch.released(2, (5, 5)));
        assert!(!ch.cancel());
        ch.arm(2, (1, 1));
        ch.moved((7, 8));
        assert_eq!(ch.feed.lock_or_recover().pos, (7, 8));
        assert!(!ch.released(2, (7, 8)), "not active yet: the release is routed too");
        assert_eq!(ch.feed.lock_or_recover().released, Some(2));
        assert_eq!(ch.feed.lock_or_recover().armed, Some(2), "kept for a DrgDrag that starts late");
        assert!(!ch.cancel() && ch.feed.lock_or_recover().cancelled, "and so is its end without a drop");
        ch.reset_if_idle();
        assert_eq!(*ch.feed.lock_or_recover(), DragFeed::default());
    }

    #[test]
    fn string_handles_are_shared_and_counted() {
        let mut t = StrHandles::default();
        let a = t.add(b"DRT_TEXT").unwrap();
        let b = t.add(b"Plain Text").unwrap();
        assert_ne!(a, b);
        assert_eq!(t.add(b"DRT_TEXT"), Some(a), "the same string, the same handle");
        assert_eq!(t.get(a), Some(&b"DRT_TEXT"[..]));
        assert!(t.delete(a));
        assert_eq!(t.get(a), Some(&b"DRT_TEXT"[..]), "one reference left");
        assert!(t.delete(a));
        assert_eq!(t.get(a), None);
        assert!(!t.delete(a));
        assert!(t.add(&vec![b'x'; MAX_STR_LEN + 1]).is_none());
        assert_eq!(t.len(), 1);
    }

    #[test]
    fn types_split_on_commas() {
        assert_eq!(types("Plain Text, C Code,"), vec!["Plain Text", "C Code"]);
        assert!(types("").is_empty());
    }

    #[test]
    fn rmf_strings_expand_to_pairs() {
        let p = rmf_pairs("<DRM_OS2FILE,DRF_TEXT>,(DRM_PRINT,DRM_DISCARD)x(DRF_UNKNOWN, DRF_TEXT)");
        let want: Vec<(String, String)> = [("DRM_OS2FILE", "DRF_TEXT"), ("DRM_PRINT", "DRF_UNKNOWN"), ("DRM_PRINT", "DRF_TEXT"),
                                           ("DRM_DISCARD", "DRF_UNKNOWN"), ("DRM_DISCARD", "DRF_TEXT")]
            .iter().map(|(m, f)| (m.to_string(), f.to_string())).collect();
        assert_eq!(p, want);
        assert_eq!(native_rmf(&p).as_deref(), Some("<DRM_OS2FILE,DRF_TEXT>"));
        assert!(rmf_has(&p, Some("DRM_PRINT"), None));
        assert!(rmf_has(&p, None, Some("DRF_UNKNOWN")));
        assert!(!rmf_has(&p, Some("DRM_OS2FILE"), Some("DRF_UNKNOWN")));
        assert!(rmf_pairs("<broken").is_empty());
        assert_eq!(rmf_pairs("garbage <A,B>").len(), 1);
    }

    #[test]
    fn items_are_found_in_their_draginfo() {
        let mut d = DragTable::default();
        d.infos.insert(0x1000, DragInfoBlock { items: 2 });
        assert_eq!(d.info_of_item(0x1000 + DRAGINFO_SIZE), Some((0x1000, 0)));
        assert_eq!(d.info_of_item(0x1000 + DRAGINFO_SIZE + DRAGITEM_SIZE), Some((0x1000, 1)));
        assert_eq!(d.info_of_item(0x1000 + DRAGINFO_SIZE + 2 * DRAGITEM_SIZE), None);
        assert_eq!(d.info_of_item(0x1000 + DRAGINFO_SIZE + 4), None);
    }

    #[test]
    fn operations_follow_the_cua_keys() {
        assert_eq!(operation_for(false, false), DO_DEFAULT);
        assert_eq!(operation_for(true, false), DO_COPY);
        assert_eq!(operation_for(false, true), DO_MOVE);
        assert_eq!(operation_for(true, true), DO_LINK);
        let ch = DragChannel::default();
        assert_eq!(ch.operation(), DO_DEFAULT, "no key seen yet");
        ch.modifiers(true, false);
        assert_eq!(ch.operation(), DO_COPY);
        assert!(!ch.feed.lock_or_recover().moved, "no drag: nothing to ask again");
        ch.feed.lock_or_recover().active = true;
        ch.modifiers(true, true);
        assert!(ch.feed.lock_or_recover().moved, "a running drag asks again");
    }

    #[test]
    fn file_paths_split_into_container_and_name() {
        assert_eq!(split_file_path(b"C:\\DOCS\\a.txt"), Some((&b"C:\\DOCS\\"[..], &b"a.txt"[..])));
        assert_eq!(split_file_path(b"C:\\a"), Some((&b"C:\\"[..], &b"a"[..])));
        assert_eq!(split_file_path(b"name"), Some((&b""[..], &b"name"[..])));
        assert_eq!(split_file_path(b"C:\\DOCS\\"), None);
    }

    /// The string of handle field `off` of item `i` of `pd`.
    fn item_text(l: &Loader, pd: u32, i: u32, off: u32) -> String {
        l.hstr_text(l.item_hstr(pd + DRAGINFO_SIZE + i * DRAGITEM_SIZE, off))
    }

    fn file(path: &str, kind: Option<&str>, target: Option<&str>, dir: bool) -> FileItem {
        FileItem { path: path.as_bytes().to_vec(), kind: kind.map(|k| k.as_bytes().to_vec()),
                   target: target.map(|t| t.as_bytes().to_vec()), dir }
    }

    #[test]
    fn file_draginfos_name_each_file_and_go_with_their_handles() {
        let l = Loader::new_mock();
        let files = [file("C:\\DOCS\\a.txt", None, None, false), file("C:\\DOCS\\SUB", Some("Plain Text"), Some("b"), true)];
        let pd = l.file_draginfo(0, &files, 0x77, 0x77, true).unwrap();
        assert_eq!(l.guest_read::<u32>(pd.wrapping_add(DI_HWND_SOURCE)), Some(0x77));
        assert_eq!(ok(l.drg_query_dragitem_count(0, pd)), 2);
        let item = |i: u32, off: u32| l.guest_read::<u16>(pd + DRAGINFO_SIZE + i * DRAGITEM_SIZE + off).unwrap();
        assert_eq!(item_text(&l, pd, 0, DIT_TYPE), "Unknown");
        assert_eq!(item_text(&l, pd, 0, DIT_RMF), "<DRM_OS2FILE,DRF_UNKNOWN>");
        assert_eq!(item_text(&l, pd, 0, DIT_CONTAINER), "C:\\DOCS\\");
        assert_eq!(item_text(&l, pd, 0, DIT_SOURCE), "a.txt");
        assert_eq!(item_text(&l, pd, 0, DIT_TARGET), "a.txt");
        assert_eq!((item(0, DIT_FS_CONTROL), item(0, DIT_FS_SUPPORTED_OPS)), (0, FILE_OPS));
        assert_eq!(l.guest_read::<u32>(pd + DRAGINFO_SIZE + DIT_HWND_ITEM), Some(0x77));
        assert_eq!(item_text(&l, pd, 1, DIT_TYPE), "Plain Text");
        assert_eq!(item_text(&l, pd, 1, DIT_TARGET), "b");
        assert_eq!(item(1, DIT_FS_CONTROL), DC_CONTAINER, "a directory");
        assert_eq!(l.guest_read::<u32>(pd + DRAGINFO_SIZE + DRAGITEM_SIZE + DIT_ITEM_ID), Some(1));
        let source = l.item_hstr(pd + DRAGINFO_SIZE, DIT_SOURCE);
        l.discard_draginfo(pd);
        assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0, "gone");
        assert_eq!(ok(l.drg_query_str_name_len(0, source)), 0, "with its handles");
        l.discard_draginfo(pd);
        // A path without a name makes none, and leaves nothing behind.
        assert!(l.file_draginfo(0, &[file("C:\\", None, None, true)], 0, 0, true).is_none());
        assert!(l.shared.window_mgr.lock_or_recover().drag.infos.is_empty());
    }

    #[test]
    fn draginfos_are_enumerated_found_by_source_and_reallocated() {
        let l = Loader::new_mock();
        let (a, b) = (ok(l.drg_alloc_draginfo(0, 1)), ok(l.drg_alloc_draginfo(0, 2)));
        let (lo, hi) = (a.min(b), a.max(b));
        assert_eq!(ok(l.drg_query_draginfo_ptr(0)), lo);
        assert_eq!(ok(l.drg_query_draginfo_ptr(lo)), hi);
        assert_eq!(ok(l.drg_query_draginfo_ptr(hi)), 0, "after the last");
        l.guest_write::<u32>(b.wrapping_add(DI_HWND_SOURCE), 0x55).unwrap();
        assert_eq!(ok(l.drg_query_draginfo_from_hwnd(0x55)), b);
        assert_eq!(ok(l.drg_query_draginfo_from_hwnd(0x66)), 0);
        assert_eq!(ok(l.drg_query_draginfo_from_hwnd(0)), 0);
        // Reallocated: the header and the items that fit come along.
        l.guest_write::<u32>(b + DRAGINFO_SIZE + DIT_ITEM_ID, 9).unwrap();
        l.guest_write::<u16>(b.wrapping_add(DI_OPERATION), DO_COPY).unwrap();
        l.guest_write::<i16>(b.wrapping_add(DI_X_DROP), 7).unwrap();
        let c = ok(l.drg_realloc_draginfo(0, b, 3));
        assert_ne!(c, 0);
        assert_eq!(ok(l.drg_access_draginfo(0, b)), 0, "the old one is freed");
        assert_eq!(ok(l.drg_query_dragitem_count(0, c)), 3);
        assert_eq!(l.guest_read::<u32>(c.wrapping_add(DI_CB_DRAGINFO)), Some(DRAGINFO_SIZE + 3 * DRAGITEM_SIZE));
        assert_eq!(l.guest_read::<u32>(c + DRAGINFO_SIZE + DIT_ITEM_ID), Some(9));
        assert_eq!(l.guest_read::<u16>(c.wrapping_add(DI_OPERATION)), Some(DO_COPY));
        assert_eq!(l.guest_read::<i16>(c.wrapping_add(DI_X_DROP)), Some(7));
        assert_eq!(l.guest_read::<u32>(c.wrapping_add(DI_HWND_SOURCE)), Some(0x55));
        let d = ok(l.drg_realloc_draginfo(0, c, 1));
        assert_eq!(ok(l.drg_query_dragitem_count(0, d)), 1);
        assert_eq!(ok(l.drg_realloc_draginfo(0, 0x1234, 1)), 0, "not a DRAGINFO");
        assert_eq!(ok(l.drg_realloc_draginfo(0, d, 0)), 0, "no items");
        assert_eq!(ok(l.drg_access_draginfo(0, d)), 1, "kept when refused");
    }

    #[test]
    fn the_keys_held_choose_the_operation_of_each_dragover() {
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.drag_channel.modifiers(true, false);
        l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
        l.shared.drag_channel.released(DRAG_BUTTON, (ox + 150, oy + 50));
        let seen = std::cell::Cell::new(0);
        let (_, target) = run(&l, l.drg_drag(0, frame, pd, 0, 0, VK_ENDDRAG), &|c| {
            if c[1] == DM_DRAGOVER {
                seen.set(l.guest_read::<u16>(pd.wrapping_add(DI_OPERATION)).unwrap());
                DOR_DROP
            } else { 0 }
        });
        assert_eq!(target, client);
        assert_eq!(seen.get(), DO_COPY, "Ctrl held");
        l.shared.drag_channel.modifiers(false, false);
    }

    #[test]
    fn drag_files_drops_named_files_and_says_that_it_began() {
        let l = Loader::new_mock();
        let (_, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let names = [put_str(&l, BUF + 0x100, "C:\\X\\one.txt"), put_str(&l, BUF + 0x140, "C:\\two.dat")];
        for (i, n) in names.iter().enumerate() { l.guest_write::<u32>(BUF + i as u32 * 4, *n).unwrap(); }
        let args = |vk: u32| [client, BUF, 0, 0, 2, 0, vk, 0, 0, 0];
        for answer in [DOR_DROP, DOR_NODROP] {
            l.shared.drag_channel.arm(DRAG_BUTTON, (ox + 150, oy + 50));
            l.shared.drag_channel.released(DRAG_BUTTON, (ox + 150, oy + 50));
            let names_seen = std::cell::RefCell::new(Vec::new());
            let (calls, result) = run(&l, l.drg_drag_files(0, &args(VK_ENDDRAG)), &|c| {
                if c[1] == DM_DRAGOVER {
                    names_seen.borrow_mut().extend([item_text(&l, c[2], 0, DIT_SOURCE), item_text(&l, c[2], 1, DIT_CONTAINER)]);
                    answer
                } else { 0 }
            });
            assert_eq!(result, 1, "the drag began, dropped or not");
            assert_eq!(*names_seen.borrow(), vec!["one.txt".to_string(), "C:\\".to_string()]);
            let pd = calls[0][2];
            if answer == DOR_DROP {
                // The conversation after the drop, one file after the other.
                let item = |i: u32| pd + DRAGINFO_SIZE + i * DRAGITEM_SIZE;
                let window = l.guest_read::<u32>(item(0) + DIT_HWND_ITEM).unwrap();
                assert_ne!(window, client, "the items have their own window");
                for i in 0..2 {
                    assert_eq!(ok(l.drg_access_draginfo(0, pd)), 1, "the target has it yet");
                    let (told, _) = run(&l, l.dispatch_builtin_control(window, DM_ENDCONVERSATION, i, DMFL_TARGETSUCCESSFUL), &|_| 0);
                    assert_eq!(told.len(), 1, "DM_DRAGFILECOMPLETE");
                }
                assert_eq!(ok(l.drg_access_draginfo(0, pd)), 1, "under the target that is telling so");
                ok(l.dispatch_builtin_control(window, WM_CLOSE, 0, 0));
            }
            assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0, "its DRAGINFO goes with the conversation");
        }
        assert_eq!(ok(l.drg_drag_files(0, &args(0x77))), 0, "a bad vkTerminate");
        assert_eq!(ok(l.drg_drag_files(0, &[client, 0, 0, 0, 2, 0, VK_ENDDRAG, 0, 0, 0])), 0, "no files");
        assert!(l.shared.window_mgr.lock_or_recover().drag.infos.is_empty(), "nothing left behind");
    }

    /// Run the chain of a sent message, answering every call with `answer`:
    /// the calls made (arguments, then the block).
    fn run_sent_chain(l: &Loader, r: ApiResult, answer: u32) -> Vec<Vec<u32>> {
        let ApiResult::CallChain(mut chain) = r else { panic!("{r:?}") };
        let mut calls = Vec::new();
        while let Some(step) = chain.steps.pop_front() {
            let CallStep::Guest { args, block, .. } = step else { panic!("built-in step") };
            calls.push(args.into_iter().chain(block).collect());
            chain.returned(answer, false);
        }
        assert!(matches!(l.finish_chain(&chain), ChainEnd::Rerun(0)));
        calls
    }

    /// Round eighty: a window lets go of the DRAGINFO of files from the
    /// host while it is asked about them, as a target does with another
    /// program's; the drop still comes with all of it, and from then on it
    /// is the window's to free.
    #[test]
    fn a_window_that_frees_a_host_drops_draginfo_early_still_gets_the_drop() {
        use super::super::pm_remote::AfterSent;
        let l = Loader::new_mock();
        let (_frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let next = |l: &Loader| {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.thread_queue(0).and_then(|h| wm.take_sent(h))
        };
        let files = vec![("C:\\IN\\a.txt".to_string(), false)];
        assert!(l.shared.window_mgr.lock_or_recover().queue_host_drop(ox + 150, oy + 50, files));
        let ApiResult::CallChain(mut chain) = l.run_sent(0, next(&l).unwrap(), AfterSent::Rerun(0)) else { panic!("no chain") };
        let Some(CallStep::Guest { args, block, .. }) = chain.steps.pop_front() else { panic!("no DM_DRAGOVER") };
        let pd = args.into_iter().chain(block).nth(2).unwrap();
        // What the window's procedure does before it answers.
        assert_eq!(ok(l.drg_delete_draginfo_str_handles(0, pd)), 1);
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 1);
        chain.returned(DOR_DROP, false);
        assert!(matches!(l.finish_chain(&chain), ChainEnd::Rerun(0)));
        let drop = run_sent_chain(&l, l.run_sent(0, next(&l).expect("the drop follows"), AfterSent::Rerun(0)), 0);
        assert_eq!((drop[0][1], drop[0][2]), (DM_DROP, pd));
        assert_eq!(item_text(&l, pd, 0, DIT_SOURCE), "a.txt");
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 1);
        assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0, "gone once the window freed it");
        assert!(l.shared.window_mgr.lock_or_recover().drag.host_infos.is_empty());
    }

    /// The window's queue goes away with a step of a host drop in it, the
    /// first or a later one: nothing of the drop stays.
    #[test]
    fn a_host_drop_whose_window_goes_first_leaves_nothing() {
        use super::super::pm_remote::AfterSent;
        for steps in 0..2 {
            let l = Loader::new_mock();
            let (_frame, client, _cnr) = desk(&l);
            let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
            let next = |l: &Loader| {
                let wm = l.shared.window_mgr.lock_or_recover();
                wm.thread_queue(0).and_then(|h| wm.take_sent(h))
            };
            assert!(l.shared.window_mgr.lock_or_recover().queue_host_drop(ox + 150, oy + 50, vec![("C:\\IN\\a.txt".to_string(), false)]));
            let mut pd = 0;
            if steps > 0 {
                let over = run_sent_chain(&l, l.run_sent(0, next(&l).unwrap(), AfterSent::Rerun(0)), DOR_NODROP);
                pd = over[0][2];
                assert_eq!(l.shared.window_mgr.lock_or_recover().drag.host_infos.len(), 1);
            }
            let waiting = next(&l).expect("the next step");
            l.refuse_sent(vec![waiting]);
            let wm = l.shared.window_mgr.lock_or_recover();
            assert!(wm.drag.host_infos.is_empty() && wm.drag.host_drops.is_empty(), "after {steps} steps");
            drop(wm);
            if pd != 0 { assert_eq!(ok(l.drg_access_draginfo(0, pd)), 0, "the DRAGINFO is freed"); }
        }
    }

    /// A lazy drag (ADR-0045 addendum): `DrgLazyDrag` returns at once and
    /// asks the window under the pointer on its thread; while one
    /// `DM_DRAGOVER` waits, moves only update the position, which is asked
    /// about once the reply comes; a drop key over a window that answered
    /// `DOR_DROP` queues `DM_DROP` with the operation and ends the drag, and
    /// the source is posted `DM_DROPNOTIFY(pdinfo, target)`.
    /// `DrgCancelLazyDrag` leaves the target and posts `DM_DROPNOTIFY(pdinfo,
    /// 0)`. `DrgDrag` is refused meanwhile, and a second `DrgLazyDrag`
    /// (after `DrgReallocDraginfo`) takes the new `DRAGINFO`.
    #[test]
    fn a_lazy_drag_follows_the_pointer_and_drops_with_a_key() {
        use super::super::pm_lazydrag::*;
        use super::super::pm_remote::{AfterSent, SentKind};
        let l = Loader::new_mock();
        let (_frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let next = |l: &Loader| {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.thread_queue(0).and_then(|h| wm.take_sent(h))
        };
        let posted = |l: &Loader| -> Vec<(u32, u32, u32, u32)> {
            let wm = l.shared.window_mgr.lock_or_recover();
            let mq = wm.get_mq(wm.thread_queue(0).unwrap()).unwrap();
            let mut q = mq.lock_or_recover();
            q.messages.drain(..).filter(|m| m.msg == DM_DROPNOTIFY).map(|m| (m.hwnd, m.msg, m.mp1, m.mp2)).collect()
        };
        let pd = ok(l.drg_alloc_draginfo(0, 1));
        l.shared.window_mgr.lock_or_recover().key_state.pointer.set((ox + 150, oy + 50));
        assert_eq!(ok(l.drg_lazy_drag(0, client, pd)), 1, "it returns at once");
        assert_eq!(ok(l.drg_query_drag_status()), DGS_LAZYDRAGINPROGRESS);
        assert_eq!(l.guest_read::<u32>(pd.wrapping_add(DI_HWND_SOURCE)), Some(client));
        assert!(matches!(l.drg_drag(0, client, pd, 0, 0, VK_ENDDRAG), ApiResult::Normal(0)), "no DrgDrag meanwhile");
        let s = next(&l).expect("the window under the pointer is asked on its thread");
        assert!(matches!(s.kind, SentKind::LazyDrag { stage: LAZY_OVER, .. }));
        assert_eq!(s.hwnd, client);
        // A move while it waits: no second DM_DRAGOVER yet.
        l.shared.window_mgr.lock_or_recover().lazy_drag_moved((ox + 160, oy + 60));
        assert!(next(&l).is_none());
        let over = run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), DOR_DROP);
        assert_eq!((over[0][0], over[0][1], over[0][2]), (client, DM_DRAGOVER, pd));
        assert_eq!(l.guest_read::<i16>(pd.wrapping_add(DI_X_DROP)), Some((ox + 150) as i16));
        // The reply came: the latest position is asked about.
        let s = next(&l).expect("asked again where the pointer went");
        assert!(matches!(s.kind, SentKind::LazyDrag { stage: LAZY_OVER, x, .. } if x == ox + 160));
        run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), DOR_DROP);
        assert_eq!(l.shared.window_mgr.lock_or_recover().drag.lazy.map(|d| d.reply), Some(DOR_DROP));
        // Ctrl with button 2 over it: DM_DROP with DO_COPY; the drag is over.
        assert!(l.shared.window_mgr.lock_or_recover().lazy_drag_drop((ox + 160, oy + 60), DO_COPY));
        assert_eq!(ok(l.drg_query_drag_status()), 0);
        let s = next(&l).expect("the drop");
        let drop = run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), 0);
        assert_eq!((drop[0][1], drop[0][2]), (DM_DROP, pd));
        assert_eq!(l.guest_read::<u16>(pd.wrapping_add(DI_OPERATION)), Some(DO_COPY));
        assert_eq!(posted(&l), [(client, DM_DROPNOTIFY, pd, client)], "the source hears of the drop");

        // Again, cancelled; a second DrgLazyDrag with a new DRAGINFO.
        let pd2 = ok(l.drg_alloc_draginfo(0, 1));
        assert_eq!(ok(l.drg_lazy_drag(0, client, pd)), 1);
        let s = next(&l).unwrap();
        run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), DOR_NODROP);
        assert_eq!(ok(l.drg_lazy_drag(0, client, pd2)), 1, "the drag set changed");
        assert_eq!(l.shared.window_mgr.lock_or_recover().drag.lazy.map(|d| d.pdinfo), Some(pd2));
        let s = next(&l).expect("the target is asked about the new set");
        run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), DOR_NODROP);
        assert!(!l.shared.window_mgr.lock_or_recover().lazy_drag_drop((ox + 150, oy + 50), DO_MOVE),
                "no drop where it was refused");
        assert_eq!(ok(l.drg_cancel_lazy_drag(0)), 1);
        let s = next(&l).expect("the target is left");
        assert_eq!(run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), 0)[0][1], DM_DRAGLEAVE);
        assert_eq!(posted(&l), [(client, DM_DROPNOTIFY, pd2, 0)], "cancelled: no target");
        assert_eq!(ok(l.drg_cancel_lazy_drag(0)), 0, "none to cancel");
        // DrgLazyDrop: on the window a program names, at a point it gives.
        assert_eq!(ok(l.drg_lazy_drag(0, client, pd)), 1);
        let _ = next(&l);
        let pt = 0x9000;
        l.guest_write::<i32>(pt, ox + 20).unwrap();
        l.guest_write::<i32>(pt + 4, oy + 30).unwrap();
        assert_eq!(ok(l.drg_lazy_drop(0, client, u32::from(DO_MOVE), pt)), 1);
        let s = next(&l).expect("the drop");
        assert!(matches!(s.kind, SentKind::LazyDrag { stage: LAZY_DROP, .. }));
        assert_eq!(ok(l.drg_lazy_drop(0, client, u32::from(DO_MOVE), pt)), 0, "no lazy drag any more");
    }

    /// Code review 2026-12-08: a lazy drag outlived its source window, its
    /// `DRAGINFO` and its thread, leaving the case pointer on, `DrgDrag`
    /// refused and Ctrl+button 2 swallowed. It ends with them now, and the
    /// pointer the windows set comes back; `DrgReallocDraginfo` moves it.
    #[test]
    fn a_lazy_drag_ends_with_its_source_window_draginfo_or_thread() {
        use super::super::pm_lazydrag::*;
        use super::super::pm_remote::SentKind;
        use crate::gui::GUIMessage;
        let l = Loader::new_mock();
        let (tx, rx) = crate::gui::create_gui_channel();
        l.shared.window_mgr.lock_or_recover().gui_tx = Some(tx);
        let (_frame, client, cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let under = (ox + 150, oy + 50); // the client, not the container
        let next = |l: &Loader| {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.thread_queue(0).and_then(|h| wm.take_sent(h))
        };
        let drain = |l: &Loader| while next(l).is_some() {};
        let pointers = || rx.try_iter().filter_map(|m| match m { GUIMessage::SetPointer(p) => Some(p), _ => None })
            .collect::<Vec<_>>();
        // DrgDrag is refused only while `drag.lazy` is set (drg_drag).
        let ended = |l: &Loader| {
            assert_eq!(ok(l.drg_query_drag_status()), 0, "no lazy drag left");
            assert!(!lazy_drag_button(&l.shared, under, true, false, false), "Ctrl+button 2 is a plain press again");
            assert_eq!(l.shared.window_mgr.lock_or_recover().drag.lazy_restore, None);
        };
        let start = |l: &Loader, source: u32| {
            let pd = ok(l.drg_alloc_draginfo(0, 1));
            l.shared.window_mgr.lock_or_recover().key_state.pointer.set(under);
            assert_eq!(ok(l.drg_lazy_drag(0, source, pd)), 1);
            pd
        };
        let restored = Some(super::super::pm_pointer::system_shape(SPTR_ARROW));

        // Its source window is destroyed: the target is left, the pointer
        // comes back.
        let _ = start(&l, cnr);
        drain(&l);
        let _ = pointers();
        l.shared.window_mgr.lock_or_recover().destroy_window(cnr);
        ended(&l);
        let s = next(&l).expect("the target is left");
        assert!(matches!(s.kind, SentKind::LazyDrag { stage: LAZY_LEAVE, .. }) && s.hwnd == client);
        assert_eq!(pointers(), vec![restored.clone()]);

        // Its DRAGINFO is freed.
        let pd = start(&l, client);
        drain(&l);
        let _ = pointers();
        assert_eq!(ok(l.drg_free_draginfo(0, pd)), 1);
        ended(&l);
        assert_eq!(pointers(), vec![restored.clone()]);

        // Reallocated: the drag goes on with the new one, its target asked again.
        let pd = start(&l, client);
        drain(&l);
        let pd2 = ok(l.drg_realloc_draginfo(0, pd, 2));
        assert_eq!(l.shared.window_mgr.lock_or_recover().drag.lazy.map(|d| d.pdinfo), Some(pd2));
        let s = next(&l).expect("asked about the new set");
        assert!(matches!(s.kind, SentKind::LazyDrag { stage: LAZY_OVER, pdinfo, .. } if pdinfo == pd2));
        assert_eq!(ok(l.drg_cancel_lazy_drag(0)), 1);
        drain(&l);

        // Its thread ends: its queue's windows go, and the drag with them.
        let _ = start(&l, client);
        drain(&l);
        let _ = pointers();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.thread_queue(0).unwrap();
            wm.destroy_queue_windows(hmq);
        }
        ended(&l);
        assert_eq!(pointers(), vec![restored]);
    }

    #[test]
    fn host_files_dropped_on_a_window_are_offered_then_dropped_or_left() {
        use super::super::pm_remote::{AfterSent, SentKind};
        let l = Loader::new_mock();
        let (frame, client, _cnr) = desk(&l);
        let (ox, oy) = l.shared.window_mgr.lock_or_recover().window_origin(client).unwrap();
        let next = |l: &Loader| {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.thread_queue(0).and_then(|h| wm.take_sent(h))
        };
        for (answer, then) in [(DOR_DROP, DM_DROP), (DOR_NODROP, DM_DRAGLEAVE)] {
            let files = vec![("C:\\IN\\a b.txt".to_string(), false)];
            assert!(l.shared.window_mgr.lock_or_recover().queue_host_drop(ox + 150, oy + 50, files));
            let s = next(&l).expect("queued for the window's thread");
            assert!(matches!(s.kind, SentKind::HostDrop { stage: HOST_DROP_OVER, .. }));
            assert_eq!(s.hwnd, client);
            let over = run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), answer);
            assert_eq!((over[0][0], over[0][1]), (client, DM_DRAGOVER));
            let pd = over[0][2];
            assert_eq!(item_text(&l, pd, 0, DIT_CONTAINER), "C:\\IN\\");
            assert_eq!(item_text(&l, pd, 0, DIT_SOURCE), "a b.txt");
            assert_eq!(l.guest_read::<u32>(pd.wrapping_add(DI_HWND_SOURCE)), Some(0), "the system is the source");
            assert_eq!(l.guest_read::<i16>(pd.wrapping_add(DI_X_DROP)), Some((ox + 150) as i16));
            let s = next(&l).expect("the next step follows");
            let last = run_sent_chain(&l, l.run_sent(0, s, AfterSent::Rerun(0)), 0);
            assert_eq!((last[0][1], last[0][2]), (then, pd));
            assert!(next(&l).is_none());
            // After the drop the target frees it; after the leave it is gone.
            assert_eq!(ok(l.drg_access_draginfo(0, pd)), (then == DM_DROP) as u32);
        }
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert!(!wm.queue_host_drop(5, 5, vec![("C:\\a".into(), false)]), "the desktop takes no drop");
        assert!(!wm.queue_host_drop(ox + 150, oy + 50, vec![]), "no files");
        if let Some(w) = wm.get_window_mut(frame) { w.style |= WS_DISABLED; }
        assert!(!wm.queue_host_drop(ox + 150, oy + 50, vec![("C:\\a".into(), false)]), "a disabled frame");
    }
}
