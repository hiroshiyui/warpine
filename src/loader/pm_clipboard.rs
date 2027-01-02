// SPDX-License-Identifier: GPL-3.0-or-later

//! The clipboard's calls (ADR-0249, decision 5): what a program gives as a
//! pointer or a handle becomes bytes every program can take, and what it
//! reads becomes memory or a handle of its own. The clipboard itself is the
//! desktop server's, or this process's without one
//! ([`crate::desktop::clipboard`]).
//!
//! What a program put there keeps its handle in that program for as long
//! as it is on the clipboard, and goes with it ("this handle can no longer
//! be used by the application", *PM Reference*, `WinSetClipbrdData`), as
//! does what Warpine made for a reader. A program that sets `CFI_OWNERFREE`
//! frees it itself.
//!
//! No call of these runs under the window manager's lock.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::constants::*;
use super::pm_hook::{CallChain, CallStep, ChainThen};
use super::pm_metafile::PMERR_INV_HMF;
use super::pm_palette::PMERR_INV_HPAL;
use super::pm_remote::SentMessage;
use super::pm_types::WindowManager;
use super::guest_ptr::GuestPtr;
use super::{clip_picture, ApiResult, Loader, MutexExt};
use crate::desktop::clipboard::{Blob, Clipboard, LOCAL_SLOT, MAX_CLIP_BYTES};
use crate::desktop::proto::{ClipCall, ClipForm, ClipFormat, ClipReply, ClipWhat, WinCall, SERVER_ADDRESS};
use crate::gui::surface::{SharedSurface, Surface};

const ORD_WIN_CLOSE_CLIPBRD: u32 = 707;
const ORD_WIN_EMPTY_CLIPBRD: u32 = 733;
const ORD_WIN_OPEN_CLIPBRD: u32 = 793;
const ORD_WIN_QUERY_CLIPBRD_DATA: u32 = 806;

/// How often a thread that waits for the clipboard asks again.
const OPEN_WAIT: Duration = Duration::from_millis(20);
/// How long a control's Copy waits for a clipboard somebody has open
/// (Warpine's own).
const COPY_WAIT: Duration = Duration::from_secs(1);

/// What this process has on the clipboard or was given of it.
#[derive(Debug)]
struct Held {
    serial: u32,
    /// The pointer or handle.
    handle: u32,
    flags: u32,
    form: Form,
}

/// What a [`Held`] handle is, for its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// The program's memory, or something else it gave.
    Own,
    /// A block Warpine made.
    Made,
    Bitmap,
    Metafile,
    Palette,
    Number,
}

/// This process's side of the clipboard.
#[derive(Debug, Default)]
pub struct ClipState {
    held: HashMap<u32, Held>,
    /// The clipboard of a process without a desktop server.
    local: Clipboard,
    /// Its text, for what this process shows of it: at most `MAX_TEXT`
    /// bytes, and whether that is all of it.
    pub text: String,
    pub whole: bool,
    /// The local clipboard's text is to become [`Self::text`] and the
    /// host's once it is closed.
    text_due: bool,
    /// The host's text that came while a program had the local one open.
    host_due: Option<String>,
    /// The threads of this process that have had it open.
    opened: std::collections::HashSet<u32>,
    /// This process's windows that own and view it, as far as it knows.
    pub owner: u32,
    pub viewer: u32,
    /// Those of them that went and are still to be told of.
    gone: Vec<u32>,
}

impl ClipState {
    /// The windows `gone` names went.
    pub fn forget_windows(&mut self, gone: impl Fn(&u32) -> bool) {
        for slot in [&mut self.owner, &mut self.viewer] {
            if *slot != 0 && gone(slot) { self.gone.push(std::mem::take(slot)); }
        }
    }

    /// Whether `handle` of kind CF_METAFILE is the clipboard's.
    pub fn holds_metafile(&self, handle: u32) -> bool {
        self.held.values().any(|h| h.form == Form::Metafile && h.handle == handle)
    }
}

/// What a control's Paste gets.
pub(super) enum Paste {
    Text(String),
    /// The owner has to be asked first, by the thread `Loader::clip_ask`
    /// makes a chain for.
    Ask { owner: u32 },
}

impl Loader {
    /// Make `call` on the clipboard, a format's data in `blob`; `None` when
    /// it is not there for this process (a package's that is not active).
    fn clip(&self, call: ClipCall, blob: Option<&Blob>) -> Option<(ClipReply, Option<Blob>)> {
        if let Some(link) = self.shared.desktop_link.get() { return link.clip_call(call, blob); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let (reply, data, done) = wm.clip.local.serve(LOCAL_SLOT, &call, blob.cloned(), Instant::now());
        wm.clip_told(&done.told);
        wm.clip.text_due |= done.text_changed;
        if wm.clip.local.opener().is_none() {
            let host = wm.clip.host_due.take();
            if std::mem::take(&mut wm.clip.text_due) {
                wm.clip.text = wm.clip.local.text(MAX_CLIP_BYTES as usize).unwrap_or_default();
                wm.clip.whole = true;
                if let Some(tx) = &wm.gui_tx { let _ = tx.send(crate::gui::GUIMessage::SetClipboardText(wm.clip.text.clone())); }
            } else if let Some(host) = host {
                wm.local_clip_text(&host);
            }
        }
        Some((reply, data))
    }

    /// Send window `hwnd` message `msg` about format `fmt`, for which the
    /// clipboard asked: `Ok` once it has returned (or the owner's time is
    /// up), or the result PMWIN call `ordinal` of thread `tid` returns now,
    /// which goes on with this or ends as `then` says.
    fn clip_tell(&self, tid: u32, ordinal: u32, (hwnd, msg, fmt): (u32, u32, u32), then: ChainThen) -> Result<(), ApiResult> {
        let resuming = self.remote_resuming(tid);
        if !resuming {
            let wm = self.shared.window_mgr.lock_or_recover();
            let elsewhere = wm.is_foreign(hwnd) || wm.elsewhere(tid, hwnd).is_some();
            drop(wm);
            if !elsewhere || self.shared.desktop_link.get().is_none() {
                return Err(self.start_chain(CallChain::new(tid, self.clip_steps(tid, (hwnd, msg, fmt)), false, then)));
            }
        }
        // The server gives the window's program its time and no more.
        self.remote_batch(tid, ordinal, vec![(SERVER_ADDRESS, WinCall::Clip(ClipCall::Tell { hwnd, msg, fmt }))]).map(|_| ())
    }

    /// The steps that send window `hwnd` of this program `msg` about `fmt`.
    fn clip_steps(&self, tid: u32, (hwnd, msg, fmt): (u32, u32, u32)) -> Vec<CallStep> {
        let wm = self.shared.window_mgr.lock_or_recover();
        if !wm.is_window(hwnd) { return Vec::new(); }
        let (pfn, to) = wm.message_route(hwnd, msg, fmt);
        if wm.elsewhere(tid, to).is_some() { return vec![CallStep::Message { hwnd: to, msg, mp1: fmt.into(), mp2: 0 }]; }
        let hmq = wm.own_queue(hwnd);
        drop(wm);
        let mut steps = self.send_hook_steps(tid, hmq, (hwnd, msg), (fmt.into(), 0), false);
        steps.push(CallStep::send(pfn, to, msg, fmt, 0));
        steps
    }

    /// `WinOpenClipbrd`: waits while another thread has it open, and runs
    /// the messages sent to this one meanwhile.
    pub(super) fn win_open_clipbrd(&self, tid: u32) -> ApiResult {
        loop {
            match self.clip(ClipCall::Open { tid }, None) {
                Some((ClipReply::Formats(there), _)) => {
                    self.shared.window_mgr.lock_or_recover().clip.opened.insert(tid);
                    self.clip_drop_held(|fmt, h| !there.iter().any(|f| (f.fmt, f.serial) == (fmt, h.serial)));
                    return ApiResult::Normal(1);
                }
                Some((ClipReply::Busy, _)) => {}
                _ => return ApiResult::Normal(0),
            }
            if let Some(r) = self.wait_a_little(tid, ORD_WIN_OPEN_CLIPBRD, OPEN_WAIT) { return r; }
        }
    }

    /// `WinCloseClipbrd`: the viewer is sent `WM_DRAWCLIPBOARD` after a
    /// change. FALSE when this thread does not have it open.
    pub(super) fn win_close_clipbrd(&self, tid: u32) -> ApiResult {
        let mut viewer = 0;
        if !self.remote_resuming(tid) {
            match self.clip(ClipCall::Close { tid }, None) {
                Some((ClipReply::Tell { hwnd }, _)) => viewer = hwnd,
                Some((ClipReply::Done, _)) => {}
                _ => return ApiResult::Normal(0),
            }
            if viewer == 0 { return ApiResult::Normal(1); }
        }
        self.clip_tell(tid, ORD_WIN_CLOSE_CLIPBRD, (viewer, WM_DRAWCLIPBOARD, 0), ChainThen::Return(1))
            .map_or_else(|r| r, |()| ApiResult::Normal(1))
    }

    /// `WinEmptyClipbrd`: everything on it is freed, and its owner is sent
    /// `WM_DESTROYCLIPBOARD` and owns it no more.
    pub(super) fn win_empty_clipbrd(&self, tid: u32) -> ApiResult {
        let mut owner = 0;
        if !self.remote_resuming(tid) {
            match self.clip(ClipCall::Empty { tid }, None) {
                Some((ClipReply::Tell { hwnd }, _)) => owner = hwnd,
                Some((ClipReply::Done, _)) => {}
                _ => return ApiResult::Normal(0),
            }
            self.shared.window_mgr.lock_or_recover().clip.owner = 0;
            self.clip_drop_held(|_, _| true);
            if owner == 0 { return ApiResult::Normal(1); }
        }
        self.clip_tell(tid, ORD_WIN_EMPTY_CLIPBRD, (owner, WM_DESTROYCLIPBOARD, 0), ChainThen::Return(1))
            .map_or_else(|r| r, |()| ApiResult::Normal(1))
    }

    /// `WinSetClipbrdData`: data in one format, or with no handle the
    /// promise of it, which answers FALSE without an error.
    pub(super) fn win_set_clipbrd_data(&self, tid: u32, data: u32, fmt: u32, flags: u32) -> ApiResult {
        // The formats are atoms of the system table, PM's own integer ones.
        if fmt == 0 || fmt > super::pm_atom::LAST_STRING_ATOM { return self.pm_fail(tid, PMERR_INVALID_INTEGER_ATOM); }
        if !super::pm_flags::is_clipboard_format_info(fmt, flags) { return self.pm_fail(tid, PMERR_INVALID_FLAG); }
        let (form, what, blob) = if data == 0 {
            (Form::Own, if flags & CFI_OWNERDISPLAY != 0 { ClipWhat::Painted } else { ClipWhat::Promised }, None)
        } else {
            match self.clip_bytes(tid, data, fmt, flags) {
                Ok((form, kind, bytes)) => match bytes.map(|b| Blob::new(&b)) {
                    Some(Ok(blob)) => (form, ClipWhat::Data(kind), Some(blob)),
                    // Not to be had by another program.
                    Some(Err(e)) => { log::warn!("WinSetClipbrdData: format {fmt:#x} stays with this program: {e}"); (form, ClipWhat::Kept, None) }
                    None => (form, ClipWhat::Kept, None),
                },
                Err(code) => return self.pm_fail(tid, code),
            }
        };
        let placed = match self.clip(ClipCall::Set { tid, fmt, flags, what }, blob.as_ref()) {
            Some((ClipReply::Placed { serial }, _)) => serial,
            _ => return ApiResult::Normal(0),
        };
        self.clip_drop_held(|f, h| f == fmt && h.handle != data);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.clip.held.remove(&fmt);
        if data == 0 { return ApiResult::Normal(0); }
        wm.clip.held.insert(fmt, Held { serial: placed, handle: data, flags, form });
        ApiResult::Normal(1)
    }

    /// What `data` in format `fmt` is, with its bytes; without bytes, it
    /// means something only to this program.
    fn clip_bytes(&self, tid: u32, data: u32, fmt: u32, flags: u32) -> Result<(Form, ClipForm, Option<Vec<u8>>), u32> {
        if matches!(fmt, CF_TEXT | CF_DSPTEXT) {
            let text = self.read_guest_text(data, self.thread_codepage(tid), MAX_CLIP_BYTES as usize);
            return Ok((Form::Own, ClipForm::Text, Some(text.into_bytes())));
        }
        if flags & CFI_HANDLE == 0 { return Ok((Form::Own, ClipForm::Memory, self.clip_memory(data))); }
        let picture = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.bitmaps.get(&data).map(|b| (b.surface.clone(), b.bit_count, b.planes))
        };
        let metafile = || self.stored_metafile(data, true);
        let palette = || self.shared.window_mgr.lock_or_recover().palettes.get(data)
            .map(|p| p.iter().flat_map(|e| e.to_le_bytes()).collect::<Vec<u8>>());
        let of_picture = |(s, bits, planes): (SharedSurface, u16, u16)|
            (Form::Bitmap, ClipForm::Bitmap, {
                let s = s.lock_or_recover();
                let head = clip_picture::Header { cx: s.width, cy: s.height, bit_count: bits, planes };
                Some(clip_picture::encode(head, (0..s.height as i32).filter_map(|y| s.row_pels(y))))
            });
        match fmt {
            CF_BITMAP | CF_DSPBITMAP => picture.map(of_picture).ok_or(PMERR_INV_HBITMAP),
            CF_METAFILE | CF_DSPMETAFILE => metafile().map(|bits| (Form::Metafile, ClipForm::Metafile, Some(bits))),
            CF_PALETTE => palette().map(|p| (Form::Palette, ClipForm::Palette, Some(p))).ok_or(PMERR_INV_HPAL),
            // The program's own format: what the handle is of.
            _ => Ok(if let Some(p) = picture { of_picture(p) }
                    else if let Some(p) = palette() { (Form::Palette, ClipForm::Palette, Some(p)) }
                    else {
                        match metafile() {
                            Ok(bits) => (Form::Metafile, ClipForm::Metafile, Some(bits)),
                            Err(PMERR_INV_HMF) => (Form::Number, ClipForm::Number, Some(data.to_le_bytes().to_vec())),
                            Err(code) => return Err(code),
                        }
                    }),
        }
    }

    /// The program's memory from `at` to the end of the block it lies in;
    /// `None` when it is in none.
    fn clip_memory(&self, at: u32) -> Option<Vec<u8>> {
        let (base, size) = self.program_block(at)?;
        let len = base.checked_add(size)?.checked_sub(at)?;
        if u64::from(len) > MAX_CLIP_BYTES { return None; }
        self.guest_read_bytes(at, len as usize)
    }

    /// The block of memory address `at` lies in: its start and length.
    fn program_block(&self, at: u32) -> Option<(u32, u32)> {
        if super::shared_arena::in_arena(at) {
            let found = self.shared.with_arena_table(|t, _, _| t.containing(at - SHARED_ARENA_BASE).map(|b| (b.offset, b.end() - b.offset)));
            let (offset, size) = found.ok().flatten()?;
            return Some((SHARED_ARENA_BASE.checked_add(offset)?, size));
        }
        let own = self.shared.mem_mgr.lock_or_recover().block_at(at);
        own.or_else(|| self.shared.pool_mgr.lock_or_recover().block_at(at))
    }

    /// `WinQueryClipbrdData`: the format's data, asked of the clipboard's
    /// owner first when it was only promised.
    pub(super) fn win_query_clipbrd_data(&self, tid: u32, fmt: u32) -> ApiResult {
        if self.remote_resuming(tid) && let Err(r) = self.clip_tell(tid, ORD_WIN_QUERY_CLIPBRD_DATA, (0, 0, 0), ChainThen::Return(0)) {
            return r;
        }
        loop {
            match self.clip_take(tid, fmt) {
                Ok(handle) => return ApiResult::Normal(handle),
                Err(owner) => {
                    let then = ChainThen::Again { ordinal: ORD_WIN_QUERY_CLIPBRD_DATA };
                    if let Err(r) = self.clip_tell(tid, ORD_WIN_QUERY_CLIPBRD_DATA, (owner, WM_RENDERFMT, fmt), then) { return r; }
                }
            }
        }
    }

    /// Format `fmt`'s handle in this process (0: none), or the owner to
    /// ask for it.
    fn clip_take(&self, tid: u32, fmt: u32) -> Result<u32, u32> {
        let known = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            // What the program freed all the same is had anew.
            if wm.clip.held.get(&fmt).is_some_and(|h| wm.clip_dead(h)) { wm.clip.held.remove(&fmt); }
            wm.clip.held.get(&fmt).map(|h| (h.serial, h.handle))
        };
        let get = ClipCall::Get { tid, fmt, known: known.map_or(0, |k| k.0) };
        match self.clip(get, None) {
            Some((ClipReply::Same, _)) => Ok(known.map_or(0, |k| k.1)),
            Some((ClipReply::Promised { owner }, _)) => Err(owner),
            Some((ClipReply::Data { form, serial }, Some(blob))) => Ok(self.clip_made(tid, fmt, form, serial, &blob).unwrap_or(0)),
            _ => Ok(0),
        }
    }

    /// Memory or a handle of this process with `blob`'s data; `None`
    /// without room, or when the bytes are not what they are said to be.
    fn clip_made(&self, tid: u32, fmt: u32, form: ClipForm, serial: u32, blob: &Blob) -> Option<u32> {
        let bytes = blob.read().ok()?;
        let (handle, form) = match form {
            ClipForm::Text => {
                let mut text = super::codepage::cp_encode(std::str::from_utf8(&bytes).ok()?, self.thread_codepage(tid));
                text.push(0);
                (self.clip_block(text)?, Form::Made)
            }
            ClipForm::Memory => (self.clip_block(bytes)?, Form::Made),
            ClipForm::Bitmap => {
                let (h, rows) = clip_picture::decode(&bytes)?;
                if !self.shared.window_mgr.lock_or_recover().bitmap_room(h.cx, h.cy) { return None; }
                let mut s = Surface::new(h.cx, h.cy);
                for (y, row) in rows.enumerate() { s.put_row(y as i32, &row); }
                (self.shared.window_mgr.lock_or_recover().fit_bitmap(s, h.bit_count, h.planes)?, Form::Bitmap)
            }
            ClipForm::Metafile => (self.metafile_of(&bytes)?, Form::Metafile),
            ClipForm::Palette => {
                let entries = bytes.as_chunks::<4>().0.iter().map(|&e| u32::from_le_bytes(e)).collect();
                (self.shared.window_mgr.lock_or_recover().palettes.create(entries)?, Form::Palette)
            }
            ClipForm::Number => (u32::from_le_bytes(bytes.try_into().ok()?), Form::Number),
        };
        // Another thread may have made one meanwhile: that is the handle.
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let made = Held { serial, handle, flags: 0, form };
        let (kept, old) = match wm.clip.held.get(&fmt) {
            Some(h) if h.serial == serial => (h.handle, Some(made)),
            _ => (handle, wm.clip.held.insert(fmt, made)),
        };
        drop(wm);
        if let Some(old) = old { self.clip_free(old); }
        Some(kept)
    }

    /// A block of memory of this process with `bytes`, zero to its end.
    fn clip_block(&self, mut bytes: Vec<u8>) -> Option<u32> {
        let len = u32::try_from(bytes.len().max(1).next_multiple_of(PAGE_SIZE as usize)).ok()?;
        bytes.resize(len as usize, 0);
        let at = self.alloc_for_warpine(len)?;
        if self.guest_write_bytes(at, &bytes).is_none() {
            self.shared.mem_mgr.lock_or_recover().free(at);
            return None;
        }
        Some(at)
    }

    /// The program itself freed its block at `at`, which the clipboard is
    /// not to free again: the address may be another block's then.
    pub(super) fn clip_block_freed(&self, at: u32) {
        self.shared.window_mgr.lock_or_recover().clip.held.retain(|_, h| h.form != Form::Own || h.handle != at);
    }

    /// What this process has of the clipboard and `gone` names goes.
    fn clip_drop_held(&self, gone: impl Fn(u32, &Held) -> bool) {
        let old: Vec<Held> = self.shared.window_mgr.lock_or_recover().clip.held.extract_if(|&f, h| gone(f, h)).map(|(_, h)| h).collect();
        for h in old { self.clip_free(h); }
    }

    fn clip_free(&self, h: Held) {
        if h.flags & CFI_OWNERFREE != 0 { return; }
        match h.form {
            // Only what the page asks for, an unnamed block of shared
            // memory from its start, is the clipboard's to free.
            Form::Own => {
                let unnamed = super::shared_arena::in_arena(h.handle)
                    && self.shared.with_arena_table(|t, _, _| t.at(h.handle - SHARED_ARENA_BASE).is_some_and(|b| b.name.is_none())).unwrap_or(false);
                if unnamed { self.dos_free_mem(h.handle); }
            }
            Form::Made => { self.shared.mem_mgr.lock_or_recover().free(h.handle); }
            Form::Bitmap => { self.shared.window_mgr.lock_or_recover().delete_bitmap(h.handle); }
            Form::Metafile => self.drop_metafile(h.handle),
            Form::Palette => { self.shared.window_mgr.lock_or_recover().palettes.remove(h.handle); }
            Form::Number => {}
        }
    }

    /// `WinEnumClipbrdFmts`: the format after `fmt` (0: the first), by
    /// their numbers; 0 after the last.
    pub(super) fn win_enum_clipbrd_fmts(&self, tid: u32, fmt: u32) -> ApiResult {
        ApiResult::Normal(self.clip_formats(tid).iter().map(|f| f.fmt).find(|&f| f > fmt).unwrap_or(0))
    }

    /// `WinQueryClipbrdFmtInfo`: whether the format is there, and the
    /// `CFI_*` flags it was set with.
    pub(super) fn win_query_clipbrd_fmt_info(&self, tid: u32, fmt: u32, out: GuestPtr) -> ApiResult {
        let Some(found) = self.clip_formats(tid).into_iter().find(|f| f.fmt == fmt) else { return ApiResult::Normal(0) };
        if !out.is_null() && self.write_at::<u32>(out, found.flags).is_none() { return self.pm_fail(tid, PMERR_INVALID_PARAMETERS); }
        ApiResult::Normal(1)
    }

    fn clip_formats(&self, tid: u32) -> Vec<ClipFormat> {
        match self.clip(ClipCall::List { tid }, None) {
            Some((ClipReply::Formats(there), _)) => there,
            _ => Vec::new(),
        }
    }

    /// `WinSetClipbrdOwner` (`viewer`: `WinSetClipbrdViewer`).
    pub(super) fn win_set_clipbrd_window(&self, tid: u32, hwnd: u32, viewer: bool) -> ApiResult {
        // check only: the clipboard is told without the lock.
        if !self.pm_check_hwnd(tid, hwnd, true) { return ApiResult::Normal(0); }
        let call = if viewer { ClipCall::SetViewer { hwnd } } else { ClipCall::SetOwner { hwnd } };
        if self.clip(call, None).is_none() { return ApiResult::Normal(0); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let own = if wm.is_window(hwnd) { hwnd } else { 0 };
        *(if viewer { &mut wm.clip.viewer } else { &mut wm.clip.owner }) = own;
        ApiResult::Normal(1)
    }

    /// `WinQueryClipbrdOwner` and `WinQueryClipbrdViewer`.
    pub(super) fn clipbrd_windows(&self) -> (u32, u32) {
        match self.clip(ClipCall::Windows, None) {
            Some((ClipReply::Windows { owner, viewer }, _)) => (owner, viewer),
            _ => (0, 0),
        }
    }

    /// Whether window `hwnd`, about to go, is to be sent
    /// `WM_RENDERALLFMTS`: it promised formats nobody has asked for. Told
    /// once.
    pub(super) fn clip_owes(&self, hwnd: u32) -> bool {
        self.shared.window_mgr.lock_or_recover().clip.owner == hwnd && matches!(self.clip(ClipCall::Owes { hwnd }, None), Some((ClipReply::Done, _)))
    }

    /// Thread `tid`'s queue `hmq` is to go: the chain that has its window
    /// give the clipboard what it promised, and makes call `ordinal`
    /// again.
    pub(super) fn clip_queue_leaves(&self, tid: u32, hmq: u32, ordinal: u32) -> Option<ApiResult> {
        let owner = {
            let wm = self.shared.window_mgr.lock_or_recover();
            Some(wm.clip.owner).filter(|&h| h != 0 && wm.own_queue(h) == hmq)?
        };
        if !self.clip_owes(owner) { return None; }
        Some(self.start_chain(CallChain::new(tid, self.clip_steps(tid, (owner, WM_RENDERALLFMTS, 0)), false, ChainThen::Again { ordinal })))
    }

    /// Tell the clipboard of this process's windows that went.
    pub(super) fn clip_report_gone(&self) {
        let gone = std::mem::take(&mut self.shared.window_mgr.lock_or_recover().clip.gone);
        if !gone.is_empty() { self.clip(ClipCall::Gone { hwnds: gone }, None); }
    }

    /// Thread `tid` ended: it has the clipboard open no longer.
    pub(super) fn clip_thread_ended(&self, tid: u32) {
        self.clip_report_gone();
        if !self.shared.window_mgr.lock_or_recover().clip.opened.remove(&tid) { return; }
        if let Some((ClipReply::Tell { hwnd }, _)) = self.clip(ClipCall::Ended { tid }, None) {
            // Nobody is left to wait for the viewer.
            match self.shared.desktop_link.get() {
                Some(link) => link.clip_tell_later(hwnd, WM_DRAWCLIPBOARD),
                None => self.shared.window_mgr.lock_or_recover().clip_told(&[(hwnd, WM_DRAWCLIPBOARD)]),
            }
        }
    }

    /// A control's Copy or Cut: `text` in place of all there is, once
    /// nobody has the clipboard open. The error: `MLFCPBD_*`.
    pub(super) fn clip_copy(&self, text: &str) -> Result<(), u32> {
        if text.len() as u64 > MAX_CLIP_BYTES { return Err(MLFCPBD_TOOMUCHTEXT); }
        let Ok(blob) = Blob::new(text.as_bytes()) else { return Err(MLFCPBD_CLPBDERROR) };
        let tid = super::interrupt::own_vcpu().unwrap_or(0);
        let until = Instant::now() + COPY_WAIT;
        loop {
            match placed(self.clip(ClipCall::Put { tid }, Some(&blob)).map(|(reply, _)| reply)) {
                Placing::Done => return Ok(()),
                Placing::Wait if Instant::now() < until => std::thread::sleep(OPEN_WAIT),
                _ => { log::warn!("a control's Copy: no clipboard to put it in"); return Err(MLFCPBD_CLPBDERROR); }
            }
        }
    }

    /// What a control's Paste gets, the clipboard not opened for it. A text
    /// another program's window promised is waited for; one of another
    /// thread of this program is asked for by messages, which this thread
    /// answers meanwhile.
    pub(super) fn clip_paste(&self) -> Paste {
        let tid = super::interrupt::own_vcpu().unwrap_or(0);
        for _ in 0..2 {
            match self.clip(ClipCall::Get { tid, fmt: CF_TEXT, known: 0 }, None) {
                Some((ClipReply::Data { form: ClipForm::Text, .. }, Some(blob))) =>
                    return Paste::Text(blob.read().ok().and_then(|b| String::from_utf8(b).ok()).unwrap_or_default()),
                Some((ClipReply::Promised { owner }, _)) => {
                    // The server gives another program's window its time.
                    let foreign = self.shared.window_mgr.lock_or_recover().is_foreign(owner);
                    if !foreign || self.shared.desktop_link.get().is_none() { return Paste::Ask { owner }; }
                    self.clip(ClipCall::Tell { hwnd: owner, msg: WM_RENDERFMT, fmt: CF_TEXT }, None);
                }
                _ => break,
            }
        }
        Paste::Text(String::new())
    }

    /// Have `owner`, a window of this program, give the text it promised,
    /// then send `hwnd` `msg` again, whose answer is the call's.
    pub(super) fn clip_ask(&self, owner: u32, (hwnd, msg, mp1, mp2): (u32, u32, u32, u32)) -> ApiResult {
        let Some(tid) = super::interrupt::own_vcpu() else { return ApiResult::Normal(0) };
        let mut steps = self.clip_steps(tid, (owner, WM_RENDERFMT, CF_TEXT));
        steps.push(CallStep::Builtin { hwnd, msg, mp1, mp2 });
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::ReturnLast))
    }
}

/// What became of a text put into the clipboard.
#[derive(Debug, PartialEq, Eq)]
enum Placing { Done, Wait, Failed }

/// By the clipboard's `reply`; `None`: it is not there for this process (a
/// package's that is not active).
fn placed(reply: Option<ClipReply>) -> Placing {
    match reply {
        Some(ClipReply::Placed { .. }) => Placing::Done,
        Some(ClipReply::Busy) => Placing::Wait,
        _ => Placing::Failed,
    }
}

impl WindowManager {
    /// Whether the handle or memory of `h` is gone.
    fn clip_dead(&self, h: &Held) -> bool {
        match h.form {
            Form::Bitmap => !self.bitmaps.contains_key(&h.handle),
            Form::Metafile => self.metafiles.get(h.handle).is_none(),
            Form::Palette => self.palettes.get(h.handle).is_none(),
            Form::Own | Form::Made | Form::Number => false,
        }
    }

    /// Send this process's windows the clipboard's messages `told`, which
    /// nobody waits for.
    fn clip_told(&self, told: &[(u32, u32)]) {
        for &(hwnd, msg) in told {
            self.queue_sent(self.own_queue(hwnd), SentMessage::message(None, hwnd, msg, 0, 0));
        }
    }

    /// The host's clipboard, or a text screen's Copy, has `text` (without a
    /// desktop server). A program that has the clipboard open keeps what
    /// is there until it closes it.
    pub fn local_clip_text(&mut self, text: &str) {
        if self.clip.local.opener().is_some() {
            self.clip.host_due = Some(text.to_string());
            return;
        }
        let done = self.clip.local.from_host(text, false);
        self.clip_told(&done.told);
        if done.text_changed { (self.clip.text, self.clip.whole) = (text.to_string(), true); }
    }
}

#[cfg(test)]
impl super::pm_types::WindowManager {
    /// Thread `tid` of this program opens the clipboard.
    pub(super) fn open_clipboard_for(&mut self, tid: u32) -> bool {
        matches!(self.clip.local.serve(LOCAL_SLOT, &ClipCall::Open { tid }, None, Instant::now()).0, ClipReply::Formats(_))
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{call_pmwin_on, call_pmwin_raw};
    use super::super::vm_backend::mock::MockVcpu;
    use super::*;
    use std::sync::Arc;

    /// A Cut takes the text away only when the clipboard has it.
    #[test]
    fn a_copy_is_done_when_the_clipboard_says_so() {
        assert_eq!(placed(Some(ClipReply::Placed { serial: 3 })), Placing::Done);
        assert_eq!(placed(Some(ClipReply::Busy)), Placing::Wait);
        for other in [None, Some(ClipReply::None), Some(ClipReply::Done)] { assert_eq!(placed(other), Placing::Failed); }
    }

    const PFN: u32 = 0x2_0400;
    const OWN_FORMAT: u32 = 0xC123;

    /// A program with a window of its own class, a message queue on thread
    /// 0 and the class's procedure at [`PFN`].
    fn program() -> (Loader, u32) {
        let l = Loader::new_mock();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(0, hmq);
        wm.register_class("Clip".into(), PFN, 0);
        let hwnd = wm.create_window("Clip".into(), HWND_DESKTOP, hmq);
        drop(wm);
        (l, hwnd)
    }

    fn call(l: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        call_pmwin_on(l, &mut MockVcpu::new(), 0, ordinal, &[&[0], args].concat())
    }

    /// The message a call sends first, and the chain it is in.
    fn sends(result: ApiResult) -> ((u32, u32, u32), Box<CallChain>) {
        let ApiResult::CallChain(mut chain) = result else { panic!("no chain") };
        let Some(CallStep::Guest { args, proc_addr, .. }) = chain.steps.pop_front() else { panic!("no call of the window") };
        assert_eq!(proc_addr, PFN);
        ((args[0], args[1], args[2]), chain)
    }

    /// Everything as another program would find it: no handle of its own.
    fn as_another(l: &Loader) { l.shared.window_mgr.lock_or_recover().clip.held.clear(); }

    /// Review of round 7b: a block the program freed itself is not freed
    /// again with the clipboard: another one may lie there then.
    #[test]
    fn a_block_the_program_freed_is_its_own_affair() {
        let (l, _) = program();
        let held = |handle, form| Held { serial: 1, handle, flags: CFI_POINTER, form };
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.clip.held.insert(CF_TEXT, held(SHARED_ARENA_BASE, Form::Own));
            wm.clip.held.insert(OWN_FORMAT, held(SHARED_ARENA_BASE + PAGE_SIZE, Form::Own));
            wm.clip.held.insert(OWN_FORMAT + 1, held(SHARED_ARENA_BASE, Form::Number));
        }
        l.clip_block_freed(SHARED_ARENA_BASE);
        let wm = l.shared.window_mgr.lock_or_recover();
        let mut left: Vec<u32> = wm.clip.held.keys().copied().collect();
        left.sort_unstable();
        assert_eq!(left, [OWN_FORMAT, OWN_FORMAT + 1]);
    }

    #[test]
    fn a_programs_own_format_is_read_as_far_as_its_block_goes() {
        let (l, _) = program();
        let at = l.alloc_zeroed(3 * PAGE_SIZE).unwrap();
        l.guest_write_bytes(at + 2 * PAGE_SIZE, b"the third page").unwrap();
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!(call(&l, 854, &[at, OWN_FORMAT, CFI_POINTER]), 1);
        assert_eq!(call(&l, 806, &[OWN_FORMAT]), at, "its own handle");
        as_another(&l);
        let there = call(&l, 806, &[OWN_FORMAT]);
        assert!(there != 0 && there != at);
        assert_eq!(l.guest_read_bytes(there + 2 * PAGE_SIZE, 14).unwrap(), b"the third page");
        assert_eq!(call(&l, 806, &[OWN_FORMAT]), there, "and the same again");
        assert_eq!(call(&l, 733, &[]), 1);
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(there).is_none(), "freed with it");
        assert!(l.shared.mem_mgr.lock_or_recover().block_size(at).is_some(), "not shared memory: the program's still");
    }

    #[test]
    fn a_long_text_is_all_there() {
        let (l, _) = program();
        let long = "Warpine ".repeat(20_000);
        let at = l.alloc_zeroed(long.len() as u32 + 1).unwrap();
        l.guest_write_bytes(at, long.as_bytes()).unwrap();
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!(call(&l, 854, &[at, CF_TEXT, CFI_POINTER]), 1);
        as_another(&l);
        let there = call(&l, 806, &[CF_TEXT]);
        assert_eq!(l.guest_read_bytes(there, long.len() + 1).unwrap(), [long.as_bytes(), b"\0"].concat());
        assert!(l.shared.window_mgr.lock_or_recover().clip.text.is_empty(), "nobody is told while it is open");
        assert_eq!(call(&l, 707, &[]), 1);
        assert_eq!(l.shared.window_mgr.lock_or_recover().clip.text, long);
    }

    #[test]
    fn a_bitmap_and_a_palette_are_copied_for_a_reader() {
        let (l, _) = program();
        let mut s = Surface::new(2, 1);
        s.put_row(0, &[7, 8]);
        let hbm = l.shared.window_mgr.lock_or_recover().create_bitmap(s, 24, 1);
        let hpal = l.shared.window_mgr.lock_or_recover().palettes.create(vec![1, 2, 3]).unwrap();
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!(call(&l, 854, &[hbm + 99, CF_BITMAP, CFI_HANDLE]), 0);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HBITMAP);
        assert_eq!(call(&l, 854, &[hbm, CF_BITMAP, CFI_HANDLE]), 1);
        assert_eq!(call(&l, 854, &[hpal, CF_PALETTE, CFI_HANDLE]), 1);
        as_another(&l);
        let (b, p) = (call(&l, 806, &[CF_BITMAP]), call(&l, 806, &[CF_PALETTE]));
        let wm = l.shared.window_mgr.lock_or_recover();
        assert_ne!((b, p), (hbm, hpal));
        assert_eq!(wm.bitmaps[&b].surface.lock_or_recover().row_pels(0), Some(vec![7, 8]));
        assert_eq!(wm.palettes.get(p).map(|e| e.to_vec()), Some(vec![1, 2, 3]));
        drop(wm);
        // What the program deletes all the same is had anew.
        l.shared.window_mgr.lock_or_recover().delete_bitmap(b);
        let again = call(&l, 806, &[CF_BITMAP]);
        assert!(again != 0 && l.shared.window_mgr.lock_or_recover().bitmaps.contains_key(&again));
    }

    #[test]
    fn what_is_no_palette_is_refused() {
        let (l, _) = program();
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!(call(&l, 854, &[77, CF_PALETTE, CFI_HANDLE]), 0);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HPAL);
    }

    #[test]
    fn what_was_promised_is_asked_for_when_it_is_read() {
        let (l, hwnd) = program();
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!(call(&l, 854, &[0, OWN_FORMAT, CFI_POINTER]), 0, "a promise answers FALSE");
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, 0, "without an error");
        assert_eq!(call(&l, 855, &[hwnd]), 1);
        let ask = || call_pmwin_raw(&l, 806, &[0, OWN_FORMAT]);
        let (sent, chain) = sends(ask());
        assert_eq!(sent, (hwnd, WM_RENDERFMT, OWN_FORMAT));
        // The owner gives it, and the call is made again.
        let at = l.alloc_zeroed(PAGE_SIZE).unwrap();
        assert_eq!(call(&l, 854, &[at, OWN_FORMAT, CFI_POINTER]), 1);
        assert!(matches!(l.finish_chain(&chain), super::super::pm_hook::ChainEnd::Rerun(806)));
        assert_eq!(call(&l, 806, &[OWN_FORMAT]), at);
    }

    #[test]
    fn an_owner_that_gives_nothing_is_asked_once() {
        let (l, hwnd) = program();
        assert_eq!(call(&l, 793, &[]), 1);
        call(&l, 854, &[0, OWN_FORMAT, CFI_POINTER]);
        assert_eq!(call(&l, 855, &[hwnd]), 1);
        let (sent, _) = sends(call_pmwin_raw(&l, 806, &[0, OWN_FORMAT]));
        assert_eq!(sent.1, WM_RENDERFMT);
        assert_eq!(call(&l, 806, &[OWN_FORMAT]), 0);
    }

    #[test]
    fn owner_and_viewer_are_sent_their_messages() {
        let (l, hwnd) = program();
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!((call(&l, 855, &[hwnd]), call(&l, 856, &[hwnd])), (1, 1));
        assert_eq!((call(&l, 808, &[]), call(&l, 809, &[])), (hwnd, hwnd));
        assert_eq!(call(&l, 854, &[1234, OWN_FORMAT, CFI_HANDLE]), 1);
        let (sent, _) = sends(call_pmwin_raw(&l, 733, &[0]));
        assert_eq!(sent, (hwnd, WM_DESTROYCLIPBOARD, 0));
        assert_eq!(call(&l, 808, &[]), 0, "nobody's after WinEmptyClipbrd");
        let (sent, _) = sends(call_pmwin_raw(&l, 707, &[0]));
        assert_eq!(sent, (hwnd, WM_DRAWCLIPBOARD, 0));
        assert_eq!(call(&l, 707, &[]), 0, "not open");
    }

    #[test]
    fn opening_waits_for_the_thread_that_has_it() {
        let (l, _) = program();
        assert_eq!(call_pmwin_on(&l, &mut MockVcpu::new(), 3, 793, &[0]), 1);
        let l = Arc::new(l);
        let (other, t) = (Arc::clone(&l), Instant::now());
        let waits = std::thread::spawn(move || {
            assert!(matches!(other.win_open_clipbrd(0), ApiResult::Normal(1)));
            t.elapsed()
        });
        std::thread::sleep(Duration::from_millis(100));
        // The thread ends without closing it.
        l.clip_thread_ended(3);
        assert!(waits.join().unwrap() >= Duration::from_millis(100));
    }

    #[test]
    fn a_waiting_open_runs_what_is_sent_to_it() {
        let (l, hwnd) = program();
        assert_eq!(call_pmwin_on(&l, &mut MockVcpu::new(), 3, 793, &[0]), 1);
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            wm.queue_sent(wm.own_queue(hwnd), SentMessage::message(None, hwnd, WM_USER, 5, 6));
        }
        let ApiResult::CallChain(chain) = l.win_open_clipbrd(0) else { panic!("the message was not run") };
        assert!(format!("{:?}", chain.steps).contains(&format!("{hwnd}")), "{:?}", chain.steps);
    }

    #[test]
    fn an_owner_that_goes_gives_what_it_promised_first() {
        let (l, hwnd) = program();
        assert_eq!(call(&l, 793, &[]), 1);
        call(&l, 854, &[0, OWN_FORMAT, CFI_POINTER]);
        assert_eq!(call(&l, 855, &[hwnd]), 1);
        let ApiResult::DestroyWindows { mut chain, hwnd: first, .. } = call_pmwin_raw(&l, 728, &[hwnd]) else { panic!("no destruction") };
        assert_eq!(chain.call_args(first)[..2], [hwnd, WM_RENDERALLFMTS]);
        let (next, pfn) = l.advance_destroy(&mut chain).expect("its WM_DESTROY is next");
        assert_eq!((next, pfn, chain.call_args(next)[1]), (hwnd, PFN, WM_DESTROY));
    }

    #[test]
    fn a_control_pastes_what_the_clipboard_has() {
        let (l, hwnd) = program();
        assert_eq!(l.clip_copy("from a control"), Ok(()));
        assert!(matches!(l.clip_paste(), Paste::Text(t) if t == "from a control"));
        assert_eq!(call(&l, 793, &[]), 1);
        assert_eq!(call(&l, 733, &[]), 1);
        call(&l, 854, &[0, CF_TEXT, CFI_POINTER]);
        assert_eq!(call(&l, 855, &[hwnd]), 1);
        assert_eq!(call(&l, 707, &[]), 1);
        assert!(matches!(l.clip_paste(), Paste::Ask { owner } if owner == hwnd));
        assert!(matches!(l.clip_paste(), Paste::Text(t) if t.is_empty()), "asked once");
    }

    #[test]
    fn the_hosts_text_waits_until_it_is_closed() {
        let (l, _) = program();
        assert_eq!(call(&l, 793, &[]), 1);
        l.shared.window_mgr.lock_or_recover().local_clip_text("the host's");
        assert_eq!(call(&l, 806, &[CF_TEXT]), 0);
        assert_eq!(call(&l, 707, &[]), 1);
        assert_eq!(call(&l, 793, &[]), 1);
        let at = call(&l, 806, &[CF_TEXT]);
        assert_eq!(l.guest_read_bytes(at, 11).unwrap(), b"the host's\0");
    }
}
