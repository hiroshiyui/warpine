// SPDX-License-Identifier: GPL-3.0-or-later
//
// Dynamic Data Exchange (PMWIN), after the IBM PM Reference ("Dynamic Data
// Exchange Functions" and the `WM_DDE_*` messages): `WinDdeInitiate`
// (718), `WinDdeRespond` (720) and `WinDdePostMsg` (719).
//
// A client starts a conversation with `WinDdeInitiate`: `WM_DDE_INITIATE`
// is sent to every frame window (mp1 the client, mp2 a `DDEINIT` naming
// the application and topic wanted); a server that takes part answers
// with `WinDdeRespond`, which sends `WM_DDE_INITIATEACK` to the client
// (mp1 the server). The two then post each other `WM_DDE_REQUEST` /
// `DATA` / `ADVISE` / `UNADVISE` / `POKE` / `EXECUTE` / `ACK` /
// `TERMINATE` with `WinDdePostMsg` (mp1 the sender, mp2 a `DDESTRUCT` in
// shared memory the program allocated with `DosAllocSharedMem`).
//
// Scope: every program on the session's desktop (ADR-0056). Within the
// process as before; to another program's windows (`pm_remote.rs`):
// - `WinDdeInitiate` first sends `WM_DDE_INITIATE` to the clients of the
//   other programs' frames (`DdeTargets`), each send waited for — their
//   `WinDdeRespond` reaches this thread meanwhile —, then to this
//   program's;
// - the `DDEINIT` each gets is in the session's shared arena, given to the
//   receiving process, which frees it (this process lets it go);
// - `WinDdeRespond` to another program's client sends `WM_DDE_INITIATEACK`
//   with such a `DDEINIT`;
// - `WinDdePostMsg` to another program's window gives the `DDESTRUCT` (in
//   the shared arena: `DosAllocSharedMem` giveable) to the receiving
//   process, posts the message and, unless `DDEPM_NOFREE`, lets this
//   process's hold go, as PM frees it in the sender.
//
// The `DDEINIT` blocks are giveable shared memory (`DosFreeMem` frees
// them), one per receiving window. Messages go to a frame's client (in
// Warpine the frame shares its client's window procedure).
//
// Unverified (the Reference is silent or the behaviour concerns other
// processes): the receivers free the `DDEINIT` they get (Warpine frees
// one another program gave only when the window procedure leaves the
// message to `WinDefWindowProc`); `WM_DDE_INITIATE` also reaching the client's own frame;
// `DDEINIT.cb` = `sizeof(DDEINIT)` and `offConvContext` 0 without a
// context; NULL names taken as empty; `WinDdePostMsg` not freeing the
// sender's `DDESTRUCT` (the receiver is in the same address space;
// `DDEPM_NOFREE` thus changes nothing) and accepting a NULL `DDESTRUCT`;
// `DDEPM_RETRY` ignored (queues do not fill up); a message outside
// `WM_DDE_FIRST`..`WM_DDE_LAST` failing with `PMERR_PARAMETER_OUT_OF_RANGE`.

use super::guest_ptr::GuestPtr;
use super::constants::*;
use super::managers::SharedBlock;
use super::mutex_ext::MutexExt;
use super::pm_atom::PMERR_HEAP_OUT_OF_MEMORY;
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::ApiResult;
use crate::desktop::proto::{WinCall, WinReply};

// <pmwin.h> INCL_WINDDE.
pub const WM_DDE_FIRST: u32 = 0x00A0;
pub const WM_DDE_INITIATE: u32 = 0x00A0;
pub const WM_DDE_REQUEST: u32 = 0x00A1;
pub const WM_DDE_ACK: u32 = 0x00A2;
pub const WM_DDE_DATA: u32 = 0x00A3;
pub const WM_DDE_ADVISE: u32 = 0x00A4;
pub const WM_DDE_UNADVISE: u32 = 0x00A5;
pub const WM_DDE_POKE: u32 = 0x00A6;
pub const WM_DDE_EXECUTE: u32 = 0x00A7;
pub const WM_DDE_TERMINATE: u32 = 0x00A8;
pub const WM_DDE_INITIATEACK: u32 = 0x00A9;
pub const WM_DDE_LAST: u32 = 0x00AF;
pub const DDEPM_RETRY: u32 = 1;
pub const DDEPM_NOFREE: u32 = 2;

/// `sizeof(DDEINIT)`: cb, pszAppName, pszTopic, offConvContext.
pub const DDEINIT_SIZE: usize = 16;
/// `sizeof(CONVCONTEXT)`: six ULONGs.
pub const CONVCONTEXT_SIZE: usize = 24;
/// `sizeof(DDESTRUCT)`: cbData, fsStatus, usFormat, offszItemName, offabData.
pub const DDESTRUCT_SIZE: usize = 12;
/// Longest application or topic name taken.
pub const MAX_DDE_NAME: usize = 255;
/// Flags of the shared memory holding a `DDEINIT`.
const DDEINIT_FLAGS: u32 = PAG_READ | PAG_WRITE | PAG_COMMIT | OBJ_GIVEABLE | OBJ_GETTABLE;

/// `sizeof(DDEINIT)` in a WE program: the two names' pointers of 8 bytes,
/// packed to 2 as the header declares it (`cb` 0, `pszAppName` 4,
/// `pszTopic` 12, `offConvContext` 20).
pub const DDEINIT_WE_SIZE: usize = 24;
/// The room every `DDEINIT` Warpine makes has for the structure itself:
/// the wider layout's, so a receiver of the other width rewrites it in
/// place ([`super::Loader::ddeinit_for_receiver`]).
pub const DDEINIT_ROOM: usize = DDEINIT_WE_SIZE;
/// Where a 32-bit `DDEINIT`'s `pszAppName`, `pszTopic` and
/// `offConvContext` lie, and a WE program's.
const DDEINIT_FIELDS: [usize; 3] = [4, 8, 12];
const DDEINIT_WE_FIELDS: [usize; 3] = [4, 12, 20];

/// A `DDEINIT` itself, in [`DDEINIT_ROOM`] bytes: at a WE program's
/// layout for `we`, else the 32-bit one (round thirty: a WE program was
/// given the 32-bit one, its topic's pointer read as half of the
/// application's).
pub fn ddeinit_header(we: bool, app: u32, topic: u32, ctx_off: u32) -> [u8; DDEINIT_ROOM] {
    let mut out = [0u8; DDEINIT_ROOM];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    if we {
        let [a, t, c] = DDEINIT_WE_FIELDS;
        put(0, &(DDEINIT_WE_SIZE as u32).to_le_bytes());
        put(a, &u64::from(app).to_le_bytes());
        put(t, &u64::from(topic).to_le_bytes());
        put(c, &ctx_off.to_le_bytes());
    } else {
        let [a, t, c] = DDEINIT_FIELDS;
        put(0, &(DDEINIT_SIZE as u32).to_le_bytes());
        put(a, &app.to_le_bytes());
        put(t, &topic.to_le_bytes());
        put(c, &ctx_off.to_le_bytes());
    }
    out
}

/// What a `DDEINIT` of [`DDEINIT_ROOM`] bytes holds, by its `cb`: the
/// names' addresses, the context's offset, and whether it is a WE one.
pub fn ddeinit_fields(b: &[u8; DDEINIT_ROOM]) -> Option<(bool, u32, u32, u32)> {
    let u32_at = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    let u64_at = |at: usize| u64::from(u32_at(at)) | u64::from(u32_at(at + 4)) << 32;
    match u32_at(0) as usize {
        DDEINIT_SIZE => {
            let [a, t, c] = DDEINIT_FIELDS;
            Some((false, u32_at(a), u32_at(t), u32_at(c)))
        }
        DDEINIT_WE_SIZE => {
            let [a, t, c] = DDEINIT_WE_FIELDS;
            Some((true, u32::try_from(u64_at(a)).ok()?, u32::try_from(u64_at(t)).ok()?, u32_at(c)))
        }
        _ => None,
    }
}

/// The bytes of a `DDEINIT` placed at guest address `at` for a program
/// of the width `we` says: the structure, the conversation context (if
/// any), then the two names. With `given` (one for another program,
/// which may be of the other width) the structure has [`DDEINIT_ROOM`];
/// a program's own follows its layout exactly, a 32-bit one's as it
/// always did (code review: the room moved its context and names too).
pub fn ddeinit_bytes(at: u32, app: &[u8], topic: &[u8], context: Option<&[u8; CONVCONTEXT_SIZE]>, we: bool, given: bool) -> Vec<u8> {
    let room = if given || we { DDEINIT_ROOM } else { DDEINIT_SIZE };
    let ctx_off = if context.is_some() { room } else { 0 };
    let app_off = room + if context.is_some() { CONVCONTEXT_SIZE } else { 0 };
    let topic_off = app_off + app.len() + 1;
    let mut out = Vec::with_capacity(topic_off + topic.len() + 1);
    out.extend_from_slice(&ddeinit_header(we, at + app_off as u32, at + topic_off as u32, ctx_off as u32)[..room]);
    if let Some(c) = context {
        out.extend_from_slice(c);
    }
    out.extend_from_slice(app);
    out.push(0);
    out.extend_from_slice(topic);
    out.push(0);
    out
}

impl super::pm_types::WindowManager {
    /// The windows `WM_DDE_INITIATE` goes to: the clients (with a window
    /// procedure) of this program's frames.
    pub fn dde_targets(&self) -> Vec<u32> {
        self.broadcast_targets(HWND_DESKTOP, false, true).into_iter()
            .map(|f| self.frame_msg_target(f))
            .filter(|&h| self.get_window(h).is_some_and(|w| w.pfn_wp != 0))
            .collect()
    }
}

/// `WinDdeInitiate`.
const ORD_DDE_INITIATE: u32 = 718;
/// `WinDdeRespond`.
const ORD_DDE_RESPOND: u32 = 720;

impl super::Loader {
    /// A block of `size` bytes in the session's shared arena holding
    /// `bytes(address)`, given to process `pid` — which frees it — and not
    /// held by this process.
    fn give_shared_block(&self, size: u32, bytes: impl Fn(u32) -> Vec<u8>, pid: u32) -> Result<u32, u32> {
        let me = self.shared.process_id();
        let offset = self.shared.with_arena_table(|t, live, _| {
            if !live.contains(&pid) { return None; }
            t.alloc(size, DDEINIT_FLAGS, None, me)
        }).ok().flatten().ok_or(PMERR_HEAP_OUT_OF_MEMORY)?;
        let at = SHARED_ARENA_BASE + offset;
        let written = self.guest_write_bytes(at, &bytes(at)).is_some();
        let given = self.shared.with_arena_table(|t, _, freed| {
            let given = written && t.hold(offset, pid).is_ok();
            if given { t.mark_given_ddeinit(offset); }
            if let Some(Some(range)) = t.release(offset, me) {
                freed.push(range);
            }
            given
        }).unwrap_or(false);
        if given { Ok(at) } else { Err(PMERR_HEAP_OUT_OF_MEMORY) }
    }

    /// A `DDEINIT` for a window of process `pid` (see [`Self::give_shared_block`]).
    fn shared_ddeinit(&self, app: &[u8], topic: &[u8], context: Option<&[u8; CONVCONTEXT_SIZE]>, pid: u32)
        -> Result<u32, u32> {
        // At this program's width: the receiver rewrites one of the
        // other width when the message reaches it (`ddeinit_for_receiver`).
        let we = self.is_we();
        let size = ddeinit_bytes(0, app, topic, context, we, true).len() as u32;
        self.give_shared_block(size, |at| ddeinit_bytes(at, app, topic, context, we, true), pid)
    }

    /// The `DDEINIT` that `call` to window `hwnd` of another program gives
    /// its process: the block and the process.
    pub(super) fn ddeinit_given(&self, tid: u32, hwnd: u32, call: &WinCall) -> Option<(u32, u32)> {
        let &WinCall::Send { msg: WM_DDE_INITIATE | WM_DDE_INITIATEACK, mp2, .. } = call else { return None };
        let block = u32::try_from(mp2).ok().filter(|&p| super::shared_arena::in_arena(p))?;
        Some((block, self.describe_remote(tid, hwnd)?.pid))
    }

    /// The block another process was given and never heard of: its hold
    /// goes again.
    pub(super) fn take_ddeinit_back(&self, given: Option<(u32, u32)>) {
        let Some((block, pid)) = given else { return };
        let _ = self.shared.with_arena_table(|t, _, freed| {
            if let Some(Some(range)) = t.release(block - SHARED_ARENA_BASE, pid) { freed.push(range); }
        });
    }

    /// mp2 of a `WM_DDE_INITIATE` / `WM_DDE_INITIATEACK` another program
    /// sent: a `DDEINIT` Warpine gave this process at the sender's width
    /// is rewritten in place at this program's (every one has the room,
    /// [`DDEINIT_ROOM`]). Only a block marked as such a `DDEINIT` and held
    /// by this process is touched; anything else passes as it is.
    pub(crate) fn ddeinit_for_receiver(&self, msg: u32, mp2: u64) {
        use super::shared_arena::{in_arena, GIVEN_DDEINIT};
        let Ok(p) = u32::try_from(mp2) else { return };
        if !matches!(msg, WM_DDE_INITIATE | WM_DDE_INITIATEACK) || !in_arena(p) { return; }
        let me = self.shared.process_id();
        let given = self.shared.with_arena_table(|t, _, _| t.at(p - SHARED_ARENA_BASE)
            .is_some_and(|b| b.flags & GIVEN_DDEINIT != 0 && b.held_by(me) && b.size as usize >= DDEINIT_ROOM))
            .unwrap_or(false);
        if !given { return; }
        let Some(header) = self.guest_read_bytes(p, DDEINIT_ROOM).and_then(|b| <[u8; DDEINIT_ROOM]>::try_from(b).ok()) else { return };
        let Some((we, app, topic, ctx)) = ddeinit_fields(&header) else { return };
        if we != self.is_we() {
            // best effort: a block that cannot be written stays the sender's.
            let _ = self.guest_write_bytes(p, &ddeinit_header(self.is_we(), app, topic, ctx));
        }
    }

    /// The `WM_DDE_INITIATE` sends to the other programs' frames' clients,
    /// each with a `DDEINIT` of its own.
    fn remote_initiates(&self, client: u32, app: &[u8], topic: &[u8], context: Option<&[u8; CONVCONTEXT_SIZE]>)
        -> Vec<(u32, WinCall)> {
        use crate::desktop::proto::slot_address;
        let Some(link) = self.shared.desktop_link.get() else { return Vec::new() };
        let mut calls = Vec::new();
        for slot in self.other_programs() {
            let Some(WinReply::Windows { pid, hwnds }) = link.call(slot_address(slot), WinCall::DdeTargets) else {
                continue;
            };
            for h in hwnds {
                if let Ok(init) = self.shared_ddeinit(app, topic, context, pid) {
                    calls.push((h, WinCall::Send { msg: WM_DDE_INITIATE, mp1: client.into(), mp2: init.into() }));
                }
            }
        }
        calls
    }

    /// `WinDefWindowProc` for `WM_DDE_INITIATE` / `WM_DDE_INITIATEACK`: a
    /// window procedure that leaves the message to it takes no part, so
    /// the `DDEINIT` another program gave this process is let go (code
    /// review 2026-12-04: every program that ignores DDE kept one block of
    /// the session's shared arena per `WinDdeInitiate`, until the arena's
    /// table was full; unverified). Only a block Warpine gave as a
    /// `DDEINIT` goes: any other at `mp2` is this process's own memory,
    /// which a forged message must not make it drop (code review
    /// 2026-12-06).
    pub(crate) fn dde_default(&self, msg: u32, mp2: u32) {
        use super::shared_arena::{in_arena, GIVEN_DDEINIT};
        if !matches!(msg, WM_DDE_INITIATE | WM_DDE_INITIATEACK) { return; }
        if !in_arena(mp2) {
            // One of this program's own: freed unless the program did.
            if self.shared.window_mgr.lock_or_recover().dde_inits.remove(&mp2)
                && self.shared.shmem_mgr.lock_or_recover().block(mp2).is_some() { self.free_ddeinit(mp2); }
            return;
        }
        let offset = mp2 - SHARED_ARENA_BASE;
        let given = self.shared.with_arena_table(|t, _, _| t.at(offset).is_some_and(|b| b.flags & GIVEN_DDEINIT != 0))
            .unwrap_or(false);
        if given { let _ = self.arena_free(mp2); }
    }

    /// A DDE name (NULL: empty), bounded.
    fn dde_name(&self, psz: GuestPtr) -> Result<Vec<u8>, u32> {
        if psz.is_null() { return Ok(Vec::new()); }
        self.cstr_at(psz, MAX_DDE_NAME).ok_or(PMERR_INVALID_STRING_PARM)
    }

    /// The `CONVCONTEXT` at `p` (none for NULL).
    fn dde_context(&self, p: GuestPtr) -> Result<Option<[u8; CONVCONTEXT_SIZE]>, u32> {
        if p.is_null() { return Ok(None); }
        let b = self.read_bytes_at(p, CONVCONTEXT_SIZE).ok_or(PMERR_INVALID_PARM)?;
        Ok(Some(b.try_into().map_err(|_| PMERR_INVALID_PARM)?))
    }

    /// A new `DDEINIT` in giveable shared memory.
    fn alloc_ddeinit(&self, app: &[u8], topic: &[u8], context: Option<&[u8; CONVCONTEXT_SIZE]>)
        -> Result<u32, u32>
    {
        let we = self.is_we();
        let size = ddeinit_bytes(0, app, topic, context, we, false).len() as u32;
        let at = self.shared.mem_mgr.lock_or_recover().alloc(size).ok_or(PMERR_HEAP_OUT_OF_MEMORY)?;
        if self.guest_write_bytes(at, &ddeinit_bytes(at, app, topic, context, we, false)).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(at);
            return Err(PMERR_HEAP_OUT_OF_MEMORY);
        }
        self.shared.shmem_mgr.lock_or_recover()
            .register(SharedBlock { addr: at, size, flags: DDEINIT_FLAGS, name: None });
        self.shared.window_mgr.lock_or_recover().dde_inits.insert(at);
        Ok(at)
    }

    /// The block of [`Self::alloc_ddeinit`] at `at`, given to nobody, freed.
    fn free_ddeinit(&self, at: u32) {
        self.shared.window_mgr.lock_or_recover().dde_inits.remove(&at);
        self.shared.shmem_mgr.lock_or_recover().remove(at);
        self.shared.mem_mgr.lock_or_recover().free(at);
    }

    /// Steps that send `msg` to `hwnd` (after its queue's send hooks).
    pub(super) fn dde_send_steps(&self, tid: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Vec<CallStep> {
        let (pfn, to, hmq) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            // Another thread's or program's window: run there, its hooks too.
            if wm.is_foreign(hwnd) || wm.elsewhere(tid, hwnd).is_some() {
                return vec![CallStep::Message { hwnd, msg, mp1: mp1.into(), mp2: mp2.into() }];
            }
            // A frame not subclassed passes DDE's messages to its client
            // (round nine P2).
            let (pfn, to) = wm.message_route(hwnd, msg, mp1);
            (pfn, to, wm.get_window(hwnd).map_or(0, |w| w.hmq))
        };
        let mut steps = Vec::new();
        if hmq != 0 {
            steps.extend(self.send_hook_steps(tid, hmq, (hwnd, msg), (mp1.into(), mp2.into()), false));
        }
        steps.push(CallStep::send(pfn, to, msg, mp1, mp2));
        steps
    }

    /// `WinDdeInitiate(hwndClient, pszAppName, pszTopicName, pcctxt)` →
    /// BOOL: send `WM_DDE_INITIATE` to the frames of the process.
    pub(super) fn win_dde_initiate(&self, tid: u32, client: u32, psz_app: GuestPtr, psz_topic: GuestPtr,
                                   pctx: GuestPtr) -> ApiResult {
        // check only: the initiate is sent to other programs and windows,
        // each send looking its windows up again.
        if !self.pm_check_hwnd(tid, client, false) { return ApiResult::Normal(0); }
        // The other programs' frames first, each send waited for (module
        // comment); made again after a message sent here ran, it goes on.
        let calls = if self.remote_resuming(tid) { Vec::new() } else {
            let parsed = (|| Ok::<_, u32>((self.dde_name(psz_app)?, self.dde_name(psz_topic)?, self.dde_context(pctx)?)))();
            match &parsed {
                Ok((app, topic, context)) => self.remote_initiates(client, app, topic, context.as_ref()),
                Err(_) => Vec::new(),
            }
        };
        if let Err(r) = self.remote_batch(tid, ORD_DDE_INITIATE, calls) { return r; }
        let r = (|| {
            let app = self.dde_name(psz_app)?;
            let topic = self.dde_name(psz_topic)?;
            let context = self.dde_context(pctx)?;
            let targets = self.shared.window_mgr.lock_or_recover().dde_targets();
            // A block for each before the first is sent: a call that
            // fails has sent nothing and keeps no block.
            let mut inits = Vec::new();
            for _ in &targets {
                match self.alloc_ddeinit(&app, &topic, context.as_ref()) {
                    Ok(init) => inits.push(init),
                    Err(code) => {
                        for init in inits { self.free_ddeinit(init); }
                        return Err(code);
                    }
                }
            }
            Ok(targets.iter().zip(inits).flat_map(|(&h, init)| self.dde_send_steps(tid, h, WM_DDE_INITIATE, client, init)).collect::<Vec<_>>())
        })();
        match r {
            Ok(steps) if steps.is_empty() => ApiResult::Normal(1),
            Ok(steps) => self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(1))),
            Err(code) => self.pm_fail(tid, code),
        }
    }

    /// `WinDdeRespond(hwndClient, hwndServer, pszAppName, pszTopicName,
    /// pcctxt)` → MRESULT: send `WM_DDE_INITIATEACK` to the client and
    /// return its result.
    pub(super) fn win_dde_respond(&self, tid: u32, client: u32, server: u32, psz_app: GuestPtr,
                                  psz_topic: GuestPtr, pctx: GuestPtr) -> ApiResult {
        if self.shared.window_mgr.lock_or_recover().is_foreign(client) {
            // check only: the answer is sent to the other program.
            if !self.pm_check_hwnd(tid, server, false) { return ApiResult::Normal(0); }
            return self.respond_to_other_program(tid, client, server, psz_app, psz_topic, pctx);
        }
        // check only: the answer is a send, which looks the windows up again.
        if !self.pm_check_hwnd(tid, client, false) || !self.pm_check_hwnd(tid, server, false) {
            return ApiResult::Normal(0);
        }
        let r = (|| {
            let app = self.dde_name(psz_app)?;
            let topic = self.dde_name(psz_topic)?;
            let context = self.dde_context(pctx)?;
            self.alloc_ddeinit(&app, &topic, context.as_ref())
        })();
        match r {
            Ok(init) => {
                let steps = self.dde_send_steps(tid, client, WM_DDE_INITIATEACK, server, init);
                self.start_chain(CallChain::new(tid, steps, false, ChainThen::ReturnLast))
            }
            Err(code) => self.pm_fail(tid, code),
        }
    }

    /// `WinDdePostMsg(hwndTo, hwndFrom, wm, pddest, flOptions)` → BOOL:
    /// post a DDE message.
    pub(super) fn win_dde_post_msg(&self, tid: u32, to: u32, from: u32, msg: u32, pddes: GuestPtr,
                                   fl: u32) -> ApiResult {
        // A DDESTRUCT is shared memory, which lies below 4 GB: any other
        // pointer is no such block (ADR-0213 stage 5a).
        let Some(pddes) = self.low_of(pddes) else { return self.pm_fail(tid, PMERR_INVALID_PARM) };
        let foreign = self.shared.window_mgr.lock_or_recover().is_foreign(to);
        // check only: the message is posted, which looks the window up again.
        if (!foreign && !self.pm_check_hwnd(tid, to, false)) || !self.pm_check_hwnd(tid, from, true) {
            return ApiResult::Normal(0);
        }
        if fl & !(DDEPM_RETRY | DDEPM_NOFREE) != 0 {
            return self.pm_fail(tid, PMERR_INVALID_FLAG);
        }
        if !(WM_DDE_FIRST..=WM_DDE_LAST).contains(&msg) {
            return self.pm_fail(tid, PMERR_PARAMETER_OUT_OF_RANGE);
        }
        // The receiver reads the DDESTRUCT: its header must be there.
        if pddes != 0 && self.guest_read_bytes(pddes, DDESTRUCT_SIZE).is_none() {
            return self.pm_fail(tid, PMERR_INVALID_PARM);
        }
        if foreign {
            return self.post_to_other_program(tid, to, from, msg, pddes, fl);
        }
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(hmq) = wm.find_hmq_for_hwnd(to) else {
            drop(wm);
            return self.pm_fail(tid, PMERR_INVALID_HWND);
        };
        // Within the queue's bound (code review 2026-12-04).
        ApiResult::Normal(u32::from(wm.post_to_queue(hmq, to, msg, from, pddes)))
    }
}

impl super::Loader {
    /// `WinDdeRespond` to another program's client: `WM_DDE_INITIATEACK`
    /// with a `DDEINIT` given to its process, waited for as a send.
    fn respond_to_other_program(&self, tid: u32, client: u32, server: u32, psz_app: GuestPtr, psz_topic: GuestPtr,
                                pctx: GuestPtr) -> ApiResult {
        let calls = if self.remote_resuming(tid) { Vec::new() } else {
            let r = (|| {
                let app = self.dde_name(psz_app)?;
                let topic = self.dde_name(psz_topic)?;
                let context = self.dde_context(pctx)?;
                let pid = self.describe_remote(tid, client).ok_or(PMERR_INVALID_HWND)?.pid;
                self.shared_ddeinit(&app, &topic, context.as_ref(), pid)
            })();
            match r {
                Ok(init) => vec![(client, WinCall::Send { msg: WM_DDE_INITIATEACK, mp1: server.into(), mp2: init.into() })],
                Err(code) => return self.pm_fail(tid, code),
            }
        };
        match self.remote_batch(tid, ORD_DDE_RESPOND, calls) {
            Err(r) => r,
            Ok(replies) => match replies.first() {
                Some(Some(WinReply::Value(v))) => ApiResult::Normal(*v),
                // A BOOL from a WE procedure past 32 bits: its low half
                // (round nine W2).
                Some(Some(WinReply::Wide(v))) => ApiResult::Normal(*v as u32),
                _ => self.pm_fail(tid, PMERR_INVALID_HWND),
            },
        }
    }

    /// `WinDdePostMsg` to another program's window (module comment).
    fn post_to_other_program(&self, tid: u32, to: u32, from: u32, msg: u32, pddes: u32, fl: u32) -> ApiResult {
        // A DDESTRUCT means something to the other program only in the
        // session's shared memory.
        if pddes != 0 && !super::shared_arena::in_arena(pddes) {
            return self.pm_fail(tid, PMERR_INVALID_PARM);
        }
        let Some(info) = self.describe_remote(tid, to) else { return ApiResult::Normal(0) };
        if pddes != 0 && self.arena_give(pddes, info.pid, PAG_READ | PAG_WRITE) != Some(NO_ERROR) {
            return self.pm_fail(tid, PMERR_INVALID_PARM);
        }
        let posted = matches!(self.shared.desktop_link.get().and_then(|l| l.call(to, WinCall::Post { msg, mp1: from.into(), mp2: pddes.into() })),
                              Some(WinReply::Value(1)));
        if !posted {
            // The receiver never learns of the block: its hold goes again
            // (code review 2026-12-04: each failed post left one).
            if pddes != 0 { self.take_ddeinit_back(Some((pddes, info.pid))); }
            return self.pm_fail(tid, PMERR_INVALID_HWND);
        }
        if pddes != 0 && fl & DDEPM_NOFREE == 0 {
            self.arena_free(pddes);
        }
        ApiResult::Normal(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Loader;

    const TID: u32 = 0;
    const PROC: u32 = 0x5000;
    const APP: u32 = 0x0010_0000;
    const TOPIC: u32 = 0x0010_0100;
    const CTX: u32 = 0x0010_0200;
    const DDES: u32 = 0x0010_0300;

    fn setup() -> (Loader, u32, u32) {
        let l = Loader::new_mock();
        let (hmq, client) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            wm.register_class("App".into(), PROC, 0);
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let client = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, client);
            (hmq, client)
        };
        (l, hmq, client)
    }

    fn u32_at(b: &[u8], at: usize) -> u32 { u32::from_le_bytes(b[at..at + 4].try_into().unwrap()) }

    #[test]
    fn ddeinit_layout() {
        let b = ddeinit_bytes(0x1000, b"App", b"Topic", None, false, false);
        assert_eq!(u32_at(&b, 0), DDEINIT_SIZE as u32);
        assert_eq!(u32_at(&b, 4), 0x1000 + DDEINIT_SIZE as u32);
        assert_eq!(u32_at(&b, 8), 0x1000 + DDEINIT_SIZE as u32 + 4);
        assert_eq!(u32_at(&b, 12), 0);
        assert_eq!(&b[DDEINIT_SIZE..], b"App\0Topic\0");
        let ctx = [7u8; CONVCONTEXT_SIZE];
        let b = ddeinit_bytes(0x1000, b"", b"T", Some(&ctx), false, false);
        assert_eq!(u32_at(&b, 12), DDEINIT_SIZE as u32);
        assert_eq!(&b[DDEINIT_SIZE..DDEINIT_SIZE + CONVCONTEXT_SIZE], &ctx);
        assert_eq!(u32_at(&b, 4), 0x1000 + (DDEINIT_SIZE + CONVCONTEXT_SIZE) as u32);
        assert_eq!(&b[DDEINIT_SIZE + CONVCONTEXT_SIZE..], b"\0T\0");
        // One given to another program has the wider layout's room.
        let b = ddeinit_bytes(0x1000, b"", b"T", Some(&ctx), false, true);
        assert_eq!((u32_at(&b, 0), u32_at(&b, 12)), (DDEINIT_SIZE as u32, DDEINIT_ROOM as u32));
        assert_eq!(&b[DDEINIT_ROOM..DDEINIT_ROOM + CONVCONTEXT_SIZE], &ctx);
        assert_eq!(&b[DDEINIT_ROOM + CONVCONTEXT_SIZE..], b"\0T\0");
    }

    /// A WE program's `DDEINIT` is the header's 64-bit one, packed to 2:
    /// `cb` 24, the names' pointers of 8 bytes at 4 and 12, the context's
    /// offset at 20 (round thirty: it got the 32-bit one).
    #[test]
    fn a_we_programs_ddeinit_is_at_its_layout() {
        let ctx = [7u8; CONVCONTEXT_SIZE];
        let b = ddeinit_bytes(0x1000, b"App", b"T", Some(&ctx), true, false);
        let u64_at = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
        assert_eq!(u32_at(&b, 0), DDEINIT_WE_SIZE as u32);
        assert_eq!(u64_at(4), 0x1000 + (DDEINIT_ROOM + CONVCONTEXT_SIZE) as u64);
        assert_eq!(u64_at(12), u64_at(4) + 4);
        assert_eq!(u32_at(&b, 20), DDEINIT_ROOM as u32);
        assert_eq!(&b[DDEINIT_ROOM..DDEINIT_ROOM + CONVCONTEXT_SIZE], &ctx);
        assert_eq!(&b[DDEINIT_ROOM + CONVCONTEXT_SIZE..], b"App\0T\0");
        // Both layouts say the same, and each is told by its cb.
        let narrow = ddeinit_header(false, 0x2000, 0x2004, 24);
        let wide = ddeinit_header(true, 0x2000, 0x2004, 24);
        assert_eq!(ddeinit_fields(&narrow), Some((false, 0x2000, 0x2004, 24)));
        assert_eq!(ddeinit_fields(&wide), Some((true, 0x2000, 0x2004, 24)));
        let mut bad = wide;
        bad[0] = 20;
        assert_eq!(ddeinit_fields(&bad), None, "a cb that is neither");
        bad = wide;
        bad[9] = 1;
        assert_eq!(ddeinit_fields(&bad), None, "a name past 4 GB is none Warpine wrote");
    }

    /// Out of memory with the first block made: nothing is sent and that
    /// block is given back.
    #[test]
    fn a_full_program_has_no_room_for_a_ddeinit() {
        let (l, hmq, client) = setup();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
            let second = wm.create_window("App".into(), frame, hmq);
            wm.frame_to_client.insert(frame, second);
            assert_eq!(wm.dde_targets().len(), 2);
        }
        l.guest_write_bytes(APP, b"Srv\0").unwrap();
        l.guest_write_bytes(TOPIC, b"Sys\0").unwrap();
        let page = l.shared.mem_mgr.lock_or_recover().alloc(0x1000).unwrap();
        while l.shared.mem_mgr.lock_or_recover().alloc(0x10_0000).is_some() {}
        while l.shared.mem_mgr.lock_or_recover().alloc(0x1000).is_some() {}
        l.shared.mem_mgr.lock_or_recover().free(page);
        for _ in 0..2 {
            assert!(matches!(l.win_dde_initiate(TID, client, GuestPtr::narrow(APP), GuestPtr::narrow(TOPIC), GuestPtr::narrow(0)), ApiResult::Normal(0)));
            assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_HEAP_OUT_OF_MEMORY);
        }
        assert!(l.shared.mem_mgr.lock_or_recover().alloc(0x1000).is_some(), "the block of the first window is free again");
    }

    #[test]
    fn initiate_sends_to_each_frame_client_with_its_own_ddeinit() {
        let (l, _, client) = setup();
        l.guest_write_bytes(APP, b"Srv\0").unwrap();
        l.guest_write_bytes(TOPIC, b"Sys\0").unwrap();
        l.guest_write_bytes(CTX, &[1u8; CONVCONTEXT_SIZE]).unwrap();
        let chain = match l.win_dde_initiate(TID, client, GuestPtr::narrow(APP), GuestPtr::narrow(TOPIC), GuestPtr::narrow(CTX)) {
            ApiResult::CallChain(c) => c,
            other => panic!("a call chain, got {other:?}"),
        };
        assert_eq!(chain.steps.len(), 1);
        let CallStep::Guest { proc_addr, args, .. } = &chain.steps[0] else { panic!("a guest call") };
        assert_eq!(*proc_addr, PROC);
        assert_eq!(&args[..3], &[client, WM_DDE_INITIATE, client]);
        let init = args[3];
        let b = l.guest_read_bytes(init, 64).unwrap();
        assert_eq!(u32_at(&b, 12), DDEINIT_SIZE as u32);
        assert_eq!(l.read_guest_string(u32_at(&b, 4)), "Srv");
        assert_eq!(l.read_guest_string(u32_at(&b, 8)), "Sys");
        // Giveable shared memory: DosFreeMem frees it, and the default
        // for the message then has nothing left to free.
        assert_eq!(l.dos_free_mem(init), NO_ERROR);
        l.dde_default(WM_DDE_INITIATE, init);
        let ApiResult::CallChain(chain) = l.win_dde_initiate(TID, client, GuestPtr::narrow(APP), GuestPtr::narrow(TOPIC), GuestPtr::narrow(0)) else { panic!("a chain") };
        let CallStep::Guest { args, .. } = &chain.steps[0] else { panic!("a guest call") };
        assert!(l.shared.shmem_mgr.lock_or_recover().block(args[3]).is_some());
        l.dde_default(WM_DDE_INITIATE, args[3]);
        assert!(l.shared.shmem_mgr.lock_or_recover().block(args[3]).is_none(), "freed by the default");
    }

    #[test]
    fn initiate_and_respond_check_their_windows() {
        let (l, _, client) = setup();
        assert!(matches!(l.win_dde_initiate(TID, 0x7777, GuestPtr::narrow(0), GuestPtr::narrow(0), GuestPtr::narrow(0)), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_HWND);
        assert!(matches!(l.win_dde_respond(TID, client, 0x7777, GuestPtr::narrow(0), GuestPtr::narrow(0), GuestPtr::narrow(0)), ApiResult::Normal(0)));
        let chain = match l.win_dde_respond(TID, client, client, GuestPtr::narrow(0), GuestPtr::narrow(0), GuestPtr::narrow(0)) {
            ApiResult::CallChain(c) => c,
            other => panic!("a call chain, got {other:?}"),
        };
        assert_eq!(chain.then, ChainThen::ReturnLast);
        let CallStep::Guest { args, .. } = &chain.steps[0] else { panic!("a guest call") };
        assert_eq!(&args[..3], &[client, WM_DDE_INITIATEACK, client]);
    }

    #[test]
    fn post_msg_queues_the_message_and_checks_it() {
        let (l, hmq, client) = setup();
        assert!(matches!(l.win_dde_post_msg(TID, client, client, WM_DDE_DATA, GuestPtr::narrow(DDES), DDEPM_RETRY),
                         ApiResult::Normal(1)));
        let mq = l.shared.window_mgr.lock_or_recover().get_mq(hmq).unwrap();
        let m = mq.lock_or_recover().messages.pop_back().unwrap();
        assert_eq!((m.hwnd, m.msg, m.mp1, m.mp2), (client, WM_DDE_DATA, client, DDES));
        assert!(matches!(l.win_dde_post_msg(TID, client, client, WM_USER, GuestPtr::narrow(DDES), 0), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_PARAMETER_OUT_OF_RANGE);
        assert!(matches!(l.win_dde_post_msg(TID, client, client, WM_DDE_ACK, GuestPtr::narrow(DDES), 4), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_FLAG);
        let end = l.shared.guest_mem.size() as u32 - 4;
        assert!(matches!(l.win_dde_post_msg(TID, client, client, WM_DDE_ACK, GuestPtr::narrow(end), 0), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_PARM);
        assert!(matches!(l.win_dde_post_msg(TID, 0x7777, client, WM_DDE_ACK, GuestPtr::narrow(0), 0), ApiResult::Normal(0)));
        assert_eq!(l.shared.pm_errors.take(TID) & 0xFFFF, PMERR_INVALID_HWND);
    }
}
