// SPDX-License-Identifier: GPL-3.0-or-later
//! The conversations about files after a drop, both of Warpine's sides.
//!
//! - **The source** ([`DRAG_FILES_CLASS`]): "all of the post-drag
//!   conversation … is handled by an object window created by"
//!   `DrgDragFiles` (PM Reference). Its items name that window. It answers
//!   `DM_RENDER`: the caller that asked for it (`fSourceRender`) is sent
//!   `DM_RENDERFILE` and says with `DM_FILERENDERED` when the file is there,
//!   else Warpine makes the file itself. A file the system cannot make is
//!   told with `DM_DRAGERROR`, and the target hears `DM_RENDERCOMPLETE`
//!   either way. After the target's `DM_ENDCONVERSATION` the caller is sent
//!   `DM_DRAGFILECOMPLETE`; with the last one the window goes.
//! - **The target** ([`DROP_FILES_CLASS`]): a window of
//!   `DrgAcceptDroppedFiles` is dropped a file whose item names no source:
//!   "a source can prevent a target from doing the rendering operation on
//!   its own by not providing the source name". The source is sent
//!   `DM_RENDER`, and this window waits for its `DM_RENDERCOMPLETE`.
//!
//! A drag with `fSourceRender` names no source files, so that every target
//! has to ask for them (Warpine's reading: the caller "will receive a
//! `DM_RENDERFILE` message for each file").

use super::constants::*;
use super::pm_drag::*;
use super::pm_hook::{CallChain, CallStep, ChainEnd, ChainThen};
use super::pm_types::WindowManager;
use super::vfs::FileAttribute;
use super::{ApiResult, Loader, MutexExt};

/// The window of a `DrgDragFiles` drag.
pub const DRAG_FILES_CLASS: &str = "#DragFiles";
/// The window of a drop whose files the source makes.
pub const DROP_FILES_CLASS: &str = "#DropFiles";

/// To the caller of `DrgDragFiles`: make this file (mp1 a `RENDERFILE`).
pub const DM_RENDERFILE: u32 = 0x0322;
/// From it: the file is there (mp1 the `RENDERFILE`, mp2 TRUE), or not.
pub const DM_FILERENDERED: u32 = 0x0323;
/// `DM_DRAGFILECOMPLETE`: the receiver was the source of the drag.
pub const DF_SOURCE: u32 = 0x0002;
/// `DRAGTRANSFER.fsReply`: the target may make the file itself.
pub const DMFL_NATIVERENDER: u32 = 0x0004;
/// `DM_RENDERCOMPLETE`'s flags.
pub const DMFL_RENDEROK: u32 = 0x0010;
pub const DMFL_RENDERFAIL: u32 = 0x0020;

/// A `RENDERFILE`'s bytes, the same at both widths, and its handles' words.
const RENDERFILE_SIZE: u32 = 16;
const RENDERFILE_SOURCE: usize = 4;
const RENDERFILE_TARGET: usize = 8;

/// How many names are tried for a file that another is moved over.
const MAX_ASIDE_NAMES: u32 = 999;

/// One file of a `DrgDragFiles` drag.
#[derive(Debug, Default, Clone)]
struct DragFile {
    /// Its full name (a string handle the window holds).
    source: u32,
    /// What the target asked for: the name it is to have, whether it is
    /// moved there, and the `DRAGTRANSFER` and window that hear of it (0:
    /// nothing is being made).
    target: u32,
    is_move: bool,
    transfer: u32,
    client: u32,
    /// The `RENDERFILE` the caller was given, in the program's memory, and
    /// whether it has still to say that it made the file: it reads the
    /// record until then, though the target may be done.
    record: u32,
    is_being_made: bool,
    /// The target is done with it.
    is_done: bool,
}

/// A `DrgDragFiles` drag, by its window.
#[derive(Debug)]
pub struct DragFiles {
    caller: u32,
    pdinfo: u32,
    /// `fSourceRender`.
    caller_makes: bool,
    files: Vec<DragFile>,
    /// The program it was dropped on (0: this one), once it was.
    dropped_on: Option<u32>,
    /// The caller gave up (`DME_IGNOREABORT`), or the drag ended without a
    /// drop: no more files are made.
    is_given_up: bool,
    /// The `DRAGTRANSFER` arrays another program gave this one with its
    /// messages. They go with the conversation: a message about one more
    /// record of an array may be on its way at any time before.
    given: Vec<u32>,
}

/// A drop on a `DrgAcceptDroppedFiles` window that waits for its source, by
/// its window.
#[derive(Debug)]
pub struct DropFiles {
    accept: u32,
    pdinfo: u32,
    /// The items still to come and the `DRAGTRANSFER` of each.
    waiting: Vec<(u32, u32)>,
    /// Every item was asked for.
    is_asked: bool,
}

/// A conversation whose window is gone before its end, with its queue or
/// its thread: what it held waits here until the locks are free
/// (`Loader::end_lost_conversations`).
#[derive(Debug)]
pub enum LostConversation {
    Source(DragFiles),
    Target(DropFiles),
}

/// What [`ChainThen::DragFile`]'s chain asked the caller of `DrgDragFiles`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragFileAsk {
    /// `DM_RENDERFILE`: will it make the file?
    Render,
    /// `DM_DRAGERROR`: what now, after this many tries?
    Error { tries: u32 },
    /// `DM_DRAGFILECOMPLETE`, which has no answer.
    Complete,
}

impl DragFiles {
    /// The drag is that of `pdinfo`.
    pub(super) fn is_of(&self, pdinfo: u32) -> bool { self.pdinfo == pdinfo }

    /// Every conversation is over, on both sides.
    fn is_over(&self, caller_lives: bool) -> bool {
        self.files.iter().all(|f| f.is_done && !(f.is_being_made && caller_lives))
    }
}

impl WindowManager {
    fn drag_file(&mut self, hwnd: u32, i: u32) -> Option<&mut DragFile> {
        self.drag.file_drags.get_mut(&hwnd)?.files.get_mut(i as usize)
    }

    /// Whether the conversations of window `hwnd`'s drag are all over.
    fn is_file_drag_over(&self, hwnd: u32) -> bool {
        self.drag.file_drags.get(&hwnd).is_some_and(|d| d.is_over(self.is_window(d.caller)))
    }

    /// The drags whose caller is gone though it had files to make.
    fn drags_left_by_their_caller(&self) -> Vec<(u32, usize)> {
        self.drag.file_drags.iter().filter(|(_, d)| !self.is_window(d.caller))
            .flat_map(|(&hwnd, d)| d.files.iter().enumerate().filter(|(_, f)| f.is_being_made).map(move |(i, _)| (hwnd, i))).collect()
    }

    /// The window that waits for the files of `pdinfo`'s drop on `accept`.
    fn drop_window(&self, accept: u32, pdinfo: u32) -> Option<u32> {
        self.drag.file_drops.iter().find(|(_, d)| d.accept == accept && d.pdinfo == pdinfo).map(|(&h, _)| h)
    }
}

impl Loader {
    /// The window for the conversation about `files` (full names) dragged
    /// from `caller`, its `DRAGINFO` still to come
    /// ([`Self::drag_files_begin`]).
    pub(super) fn drag_files_window(&self, tid: u32, caller: u32, files: &[FileItem], caller_makes: bool) -> u32 {
        let files = files.iter().map(|f| DragFile { source: self.hstr_add(tid, &f.path).unwrap_or(0), ..DragFile::default() }).collect();
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hmq = wm.thread_queue(tid).unwrap_or(0);
        let hwnd = wm.create_window(DRAG_FILES_CLASS.to_string(), HWND_OBJECT, hmq);
        wm.drag.file_drags.insert(hwnd, DragFiles { caller, pdinfo: 0, caller_makes, files, dropped_on: None, is_given_up: false, given: Vec::new() });
        hwnd
    }

    /// The drag of window `hwnd`'s files is that of `pdinfo`.
    pub(super) fn drag_files_begin(&self, hwnd: u32, pdinfo: u32) {
        if let Some(d) = self.shared.window_mgr.lock_or_recover().drag.file_drags.get_mut(&hwnd) { d.pdinfo = pdinfo; }
    }

    /// The `DrgDragFiles` drag of `pdinfo` is over: dropped on a window of
    /// program `dropped_on` (0: this one), its window hears from the target
    /// yet, unless it did so in the drop; else it goes, and the strings with
    /// it, once the caller is done with what it makes. (A target that asked
    /// in a drop given up since hears that no file comes.)
    pub(super) fn drag_files_over(&self, pdinfo: u32, dropped_on: Option<u32>) {
        if dropped_on.is_some() {
            let dropped = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let found = wm.drag.file_drags.iter_mut().find(|(_, d)| d.is_of(pdinfo));
                let hwnd = found.map(|(&hwnd, d)| { d.dropped_on = dropped_on; hwnd });
                hwnd.map(|h| (h, wm.is_file_drag_over(h)))
            };
            match dropped {
                Some((hwnd, true)) => self.end_file_drag(hwnd),
                Some(_) => {}
                // Its window went meanwhile, and the target has heard so.
                None => self.let_go_dropped(pdinfo, dropped_on),
            }
            return;
        }
        let ended = self.shared.window_mgr.lock_or_recover().drag.file_drags.iter_mut().find(|(_, d)| d.is_of(pdinfo)).map(|(&hwnd, drag)| {
            // Freed here, or by the window it was posted to for drop help.
            (drag.pdinfo, drag.is_given_up) = (0, true);
            let asked: Vec<(u32, u32)> = drag.files.iter_mut().map(|f| {
                f.is_done = true;
                (std::mem::take(&mut f.client), std::mem::take(&mut f.transfer))
            }).filter(|a| a.1 != 0).collect();
            (hwnd, asked)
        });
        let Some((hwnd, asked)) = ended else { return self.discard_draginfo(pdinfo) };
        for (client, transfer) in asked { self.tell_render_complete(client, transfer, DMFL_RENDERFAIL); }
        self.discard_draginfo(pdinfo);
        let is_over = self.shared.window_mgr.lock_or_recover().is_file_drag_over(hwnd);
        if is_over { self.end_file_drag(hwnd); }
    }

    /// The `DRAGINFO` of a drop whose source is gone, its strings the
    /// target's: another program has its own hold on it, and a window of
    /// this one frees it itself, unless it did so already.
    fn let_go_dropped(&self, pdinfo: u32, dropped_on: Option<u32>) {
        let is_freed = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let is_wanted = dropped_on == Some(0) && wm.drag.infos.contains_key(&pdinfo) && !wm.drag.freed_by_target.contains(&pdinfo);
            if is_wanted { wm.drag.left_to_target.insert(pdinfo); return; }
            wm.forget_draginfo(pdinfo)
        };
        if is_freed { self.drag_block_free(pdinfo); }
    }

    /// Window `hwnd`'s conversations are over: its `DRAGINFO`, its string
    /// handles and the window go.
    pub(super) fn end_file_drag(&self, hwnd: u32) {
        let drag = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(drag) = wm.drag.file_drags.remove(&hwnd) else { return };
            wm.destroy_window(hwnd);
            drag
        };
        if self.shared.window_mgr.lock_or_recover().forget_draginfo(drag.pdinfo) { self.drag_block_free(drag.pdinfo); }
        self.forget_files(&drag);
        self.release_kept_by_destroyed();
    }

    /// Conversations whose window is gone end: whoever waits at the other
    /// end hears that no file comes, or that none is taken, and what they
    /// held goes. Likewise the files a caller that is gone was to make.
    /// Called with no lock held.
    pub(super) fn end_lost_conversations(&self) {
        let (lost, unmade) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            (std::mem::take(&mut wm.drag.lost), wm.drags_left_by_their_caller())
        };
        for (hwnd, i) in unmade {
            self.stop_making(hwnd, i as u32);
            self.tell_rendered(hwnd, i as u32, false);
            self.end_when_over(hwnd);
        }
        for conversation in lost {
            match conversation {
                LostConversation::Source(drag) => {
                    for f in drag.files.iter().filter(|f| f.transfer != 0) { self.tell_render_complete(f.client, f.transfer, DMFL_RENDERFAIL); }
                    self.forget_files(&drag);
                    // While it is dragged yet, its end frees it
                    // ([`Self::drag_files_over`]).
                    let is_dragged = self.shared.window_mgr.lock_or_recover().drag.is_dragged(drag.pdinfo);
                    if drag.dropped_on.is_some() { self.let_go_dropped(drag.pdinfo, drag.dropped_on); }
                    else if !is_dragged { self.discard_draginfo(drag.pdinfo); }
                }
                LostConversation::Target(drop) => {
                    for &(i, transfer) in &drop.waiting {
                        self.forget_asked(transfer);
                        self.end_conversation(drop.pdinfo, i, DMFL_TARGETFAIL);
                    }
                    // While items are still asked for, that ends the drop.
                    if drop.is_asked { self.drop_taken(drop.pdinfo); }
                }
            }
        }
    }

    /// What a drag held for its files goes: their names and records, and
    /// the arrays other programs gave.
    fn forget_files(&self, drag: &DragFiles) {
        for f in &drag.files {
            for h in [f.source, f.target] { if h != 0 { self.hstr_delete(h); } }
            if f.record != 0 { self.shared.mem_mgr.lock_or_recover().free(f.record); }
        }
        for &array in &drag.given {
            let is_used = self.shared.window_mgr.lock_or_recover().drag.file_drags.values().any(|d| d.given.contains(&array));
            // best effort: the program may have freed it itself.
            if !is_used { let _ = self.drg_free_dragtransfer(0, array); }
        }
    }

    /// A message for a `DrgDragFiles` drag's window.
    pub(super) fn drag_files_message(&self, tid: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        if matches!(msg, DM_RENDER | DM_RENDERPREPARE) { self.keep_given(hwnd, mp1); }
        match msg {
            // Nothing to prepare: a file is made when it is asked for.
            DM_RENDERPREPARE => ApiResult::Normal(1),
            DM_RENDER if self.is_before_drop(hwnd) => ApiResult::Normal(0),
            DM_RENDER => self.file_asked_for(tid, hwnd, mp1),
            DM_FILERENDERED => {
                self.file_rendered(hwnd, mp1, mp2 & 0xFFFF != 0);
                ApiResult::Normal(0)
            }
            DM_ENDCONVERSATION if self.is_before_drop(hwnd) => ApiResult::Normal(0),
            DM_ENDCONVERSATION => self.file_done(tid, hwnd, mp1, mp2),
            // Its own, once the last conversation ended ([`Self::end_when_over`]).
            WM_CLOSE => {
                let is_over = {
                    let wm = self.shared.window_mgr.lock_or_recover();
                    wm.is_file_drag_over(hwnd) && !wm.drag.file_drags.get(&hwnd).is_some_and(|d| wm.drag.is_dragged(d.pdinfo))
                };
                if is_over { self.end_file_drag(hwnd); }
                ApiResult::Normal(0)
            }
            _ => ApiResult::Normal(0),
        }
    }

    /// Whether the files of window `hwnd` are still dragged over windows,
    /// whose programs know the items already: nothing is made, moved or
    /// ended for one before the drop.
    fn is_before_drop(&self, hwnd: u32) -> bool {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.drag.file_drags.get(&hwnd).is_some_and(|d| wm.drag.is_before_drop(d.pdinfo))
    }

    /// Window `hwnd`'s drag ends when its conversations are over, but not
    /// under the target that just said so: a window of this program goes on
    /// to delete the strings of the `DRAGINFO` and to free it. During the
    /// drop [`Self::drag_files_over`] does it, later a message.
    fn end_when_over(&self, hwnd: u32) {
        let wm = self.shared.window_mgr.lock_or_recover();
        let Some(d) = wm.drag.file_drags.get(&hwnd).filter(|_| wm.is_file_drag_over(hwnd)) else { return };
        if wm.drag.is_dragged(d.pdinfo) { return; }
        let is_told = wm.post_msg(hwnd, WM_CLOSE, 0, 0);
        drop(wm);
        if !is_told { self.end_file_drag(hwnd); }
    }

    /// `DM_RENDER`: the target wants the file of the `DRAGTRANSFER` at
    /// `pdxfer` under the name `hstrRenderToName`. TRUE: it will be told
    /// with `DM_RENDERCOMPLETE`.
    fn file_asked_for(&self, tid: u32, hwnd: u32, pdxfer: u32) -> ApiResult {
        let refused = ApiResult::Normal(0);
        let Some(t) = self.transfer_at(pdxfer) else { return refused };
        let (info, caller, caller_makes, op) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(d) = wm.drag.file_drags.get(&hwnd).filter(|d| !d.is_given_up) else { return refused };
            (d.pdinfo, d.caller, d.caller_makes && wm.is_window(d.caller), t.operation)
        };
        if self.info_of(t.pditem) != Some(info) { return refused; }
        let i = self.guest_read::<u32>(t.pditem.wrapping_add(DIT_ITEM_ID)).unwrap_or(u32::MAX);
        let Some(target) = self.hstr_bytes(tid, t.render_to).filter(|n| !n.is_empty()).and_then(|n| self.hstr_add(tid, &n)) else {
            return refused;
        };
        let (source, old) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(f) = wm.drag_file(hwnd, i).filter(|f| !f.is_done && f.transfer == 0) else {
                drop(wm);
                self.hstr_delete(target);
                return refused;
            };
            let old = std::mem::replace(&mut f.target, target);
            (f.is_move, f.transfer, f.client) = (op == DO_MOVE, pdxfer, t.hwnd_client);
            (f.source, old)
        };
        if old != 0 { self.hstr_delete(old); }
        // "It must fill in the hstrSourceName … before replying": the
        // target deletes that handle with the others.
        if self.item_hstr(t.pditem, DIT_SOURCE) == 0
            && let Some(path) = self.hstr_bytes(tid, source)
            && let Some((_, name)) = split_file_path(&path)
            && let Some(h) = self.hstr_add(tid, name) {
            // Each distinct handle of a DRAGINFO is deleted once.
            if self.item_strings(info).contains(&h) { self.hstr_delete(h); }
            self.write_out::<u32>(t.pditem.wrapping_add(DIT_SOURCE), h);
        }
        if !caller_makes { return self.make_dragged_file(tid, hwnd, i, None, 0); }
        let Some(record) = self.shared.mem_mgr.lock_or_recover().alloc_kept(RENDERFILE_SIZE) else {
            return self.make_dragged_file(tid, hwnd, i, None, 0);
        };
        for (k, word) in [hwnd, source, target, u32::from(op == DO_MOVE)].into_iter().enumerate() {
            self.write_out::<u32>(record.wrapping_add(4 * k as u32), word);
        }
        let old = self.shared.window_mgr.lock_or_recover().drag_file(hwnd, i).map_or(0, |f| {
            f.is_being_made = true;
            std::mem::replace(&mut f.record, record)
        });
        if old != 0 { self.shared.mem_mgr.lock_or_recover().free(old); }
        let steps = self.dde_send_steps(tid, caller, DM_RENDERFILE, record, 0);
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::DragFile { hwnd, item: i, ask: DragFileAsk::Render }))
    }

    /// Make file `i` of window `hwnd`'s drag as its target asked
    /// (`retry`: how, after `tries` failures), and tell the target.
    fn make_dragged_file(&self, tid: u32, hwnd: u32, i: u32, retry: Option<DropRetry>, tries: u32) -> ApiResult {
        let Some((f, caller)) = ({
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let caller = wm.drag.file_drags.get(&hwnd).map_or(0, |d| d.caller);
            wm.drag_file(hwnd, i).filter(|f| f.transfer != 0).map(|f| (f.clone(), caller))
        }) else { return ApiResult::Normal(0) };
        let (source, mut target) = (self.hstr_text(f.source), self.hstr_text(f.target));
        if let Some(DropRetry::Name(new)) = &retry { target.clone_from(new); }
        let rc = self.make_file(&source, &target, f.is_move, retry == Some(DropRetry::Replace));
        if rc == NO_ERROR {
            if matches!(retry, Some(DropRetry::Name(_))) { self.rename_rendered(tid, f.transfer, &target); }
            self.tell_rendered(hwnd, i, true);
            return ApiResult::Normal(1);
        }
        let op = if f.is_move { DFF_MOVE } else { DFF_COPY };
        let steps = self.dde_send_steps(tid, caller, DM_DRAGERROR, (rc & 0xFFFF) | op << 16, f.source);
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::DragFile { hwnd, item: i, ask: DragFileAsk::Error { tries } }))
    }

    /// The file of the `DRAGTRANSFER` at `transfer` was made as `name`, as
    /// the caller answered `DM_DRAGERROR`: its `hstrRenderToName` says so,
    /// where the target looks for the file's name.
    fn rename_rendered(&self, tid: u32, transfer: u32, name: &str) {
        let (Some(mut t), Some(h)) = (self.transfer_at(transfer), self.hstr_add_text(tid, name)) else { return };
        let asked = std::mem::replace(&mut t.render_to, h);
        self.rewrite_transfer(transfer, &t);
        self.hstr_delete(asked);
    }

    /// Copy or move file `source` to `target`. A file that is there already
    /// is an error, for the user to decide on (`DM_DRAGERROR`), unless it is
    /// to be replaced (`DME_REPLACE`), which never costs the file itself
    /// when it is dropped where it is. The system's error.
    pub(super) fn make_file(&self, source: &str, target: &str, is_move: bool, replaces: bool) -> u32 {
        if is_move { return if replaces { self.move_over(source, target) } else { self.move_named(source, target) }; }
        let option = if replaces { DCPY_EXISTING } else { 0 };
        super::vfs_copy::copy_unlocked(&self.shared.drive_mgr, source, target, option, &|| self.copy_stops())
            .err().map_or(NO_ERROR, |e| e.0)
    }

    /// Move file `source` to `target` in place of the file there, which
    /// waits under another name until that is done.
    fn move_over(&self, source: &str, target: &str) -> u32 {
        let aside = {
            let dm = self.shared.drive_mgr.lock_or_recover();
            if dm.copy_plan(source, target).is_ok_and(|p| p.onto_itself) { return ERROR_ACCESS_DENIED; }
            match dm.query_path_info(target, 1) {
                Err(_) => None,
                Ok(st) if [FileAttribute::DIRECTORY, FileAttribute::READONLY].iter().any(|&a| st.attributes.contains(a)) => return ERROR_ACCESS_DENIED,
                Ok(_) => {
                    let folder = target.rfind(['\\', '/']).map_or("", |at| &target[..=at]);
                    let mut names = (1..=MAX_ASIDE_NAMES).map(|n| format!("{folder}WRP{n:05}.TMP"));
                    let Some(aside) = names.find(|name| dm.rename_file(target, name).is_ok()) else { return ERROR_ACCESS_DENIED };
                    Some(aside)
                }
            }
        };
        let rc = self.move_named(source, target);
        if let Some(aside) = aside {
            let dm = self.shared.drive_mgr.lock_or_recover();
            let r = if rc == NO_ERROR { dm.delete_file(&aside) } else { dm.rename_file(&aside, target) };
            if let Err(e) = r { tracing::warn!("a file dropped over another: {aside} stays (error {})", e.0); }
        }
        rc
    }

    /// The caller of `DrgDragFiles` answered ([`DragFileAsk`]).
    pub(super) fn drag_file_answered(&self, chain: &CallChain, hwnd: u32, item: u32, ask: DragFileAsk) -> ChainEnd {
        let tid = chain.tid;
        if ask == DragFileAsk::Render && chain.last == 0 { self.stop_making(hwnd, item); }
        match ask {
            DragFileAsk::Render if chain.last != 0 => ChainEnd::Return(1),
            // FALSE, after it said all the same that it made the file, or
            // could not: the target was told.
            DragFileAsk::Render if self.shared.window_mgr.lock_or_recover().drag_file(hwnd, item).is_some_and(|f| f.transfer == 0) => {
                self.end_when_over(hwnd);
                ChainEnd::Return(1)
            }
            DragFileAsk::Render => super::helpmgr::chain_end(self.make_dragged_file(tid, hwnd, item, None, 0)),
            DragFileAsk::Error { tries } => {
                let retry = self.drop_retry(chain.last).filter(|_| !chain.stopped && tries < MAX_DROP_RETRIES);
                if let Some(retry) = retry {
                    return super::helpmgr::chain_end(self.make_dragged_file(tid, hwnd, item, Some(retry), tries + 1));
                }
                if chain.last == DME_IGNOREABORT
                    && let Some(d) = self.shared.window_mgr.lock_or_recover().drag.file_drags.get_mut(&hwnd) {
                    d.is_given_up = true;
                }
                self.tell_rendered(hwnd, item, false);
                ChainEnd::Return(1)
            }
            DragFileAsk::Complete => {
                // After the last one the window goes.
                self.end_when_over(hwnd);
                ChainEnd::Return(0)
            }
        }
    }

    /// An exception left the caller's answer: the file is not made, or its
    /// end was told.
    pub(super) fn drag_file_left(&self, hwnd: u32, item: u32, ask: DragFileAsk) {
        if ask != DragFileAsk::Complete {
            self.stop_making(hwnd, item);
            self.tell_rendered(hwnd, item, false);
        }
        self.end_when_over(hwnd);
    }

    /// The caller is not making file `i` of window `hwnd`'s drag any longer.
    fn stop_making(&self, hwnd: u32, i: u32) {
        if let Some(f) = self.shared.window_mgr.lock_or_recover().drag_file(hwnd, i) { f.is_being_made = false; }
    }

    /// `DM_FILERENDERED`: the caller made the file of its `RENDERFILE`, or
    /// could not. It may give a copy of the record, whose two names say
    /// which file it is, or `hstrTarget` alone where only one has it.
    fn file_rendered(&self, hwnd: u32, prndf: u32, is_made: bool) {
        let Some(b) = self.read_bytes_at(super::we_exec::message_pointer(1, prndf), RENDERFILE_SIZE as usize) else { return };
        let word = |at: usize| b.get(at..at + 4).and_then(|w| w.try_into().ok()).map_or(0, u32::from_le_bytes);
        let (source, target) = (word(RENDERFILE_SOURCE), word(RENDERFILE_TARGET));
        let item = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(d) = wm.drag.file_drags.get(&hwnd) else { return };
            let find = |is_it: &dyn Fn(&DragFile) -> bool| d.files.iter().position(|f| f.is_being_made && is_it(f));
            find(&|f| f.record == prndf).or_else(|| find(&|f| (f.source, f.target) == (source, target))).or_else(|| find(&|f| f.target == target))
        };
        let Some(i) = item else { return };
        self.stop_making(hwnd, i as u32);
        self.tell_rendered(hwnd, i as u32, is_made);
        self.end_when_over(hwnd);
    }

    /// Post `DM_RENDERCOMPLETE` for file `i` to the window that asked for
    /// it, once.
    fn tell_rendered(&self, hwnd: u32, i: u32, is_made: bool) {
        let (client, transfer) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(f) = wm.drag_file(hwnd, i) else { return };
            (std::mem::take(&mut f.client), std::mem::take(&mut f.transfer))
        };
        if transfer == 0 { return; }
        let flags = if is_made { DMFL_RENDEROK } else { DMFL_RENDERFAIL };
        self.tell_render_complete(client, transfer, flags);
    }

    /// Window `hwnd` of a drag was sent the `DRAGTRANSFER` at `p`: when it is
    /// another program's, that gave this one the array it lies in, which is
    /// let go with the drag ([`DragFiles::given`]).
    fn keep_given(&self, hwnd: u32, p: u32) {
        let Some(t) = self.transfer_at(p) else { return };
        if !self.shared.window_mgr.lock_or_recover().is_foreign(t.hwnd_client) { return; }
        let Some(array) = self.transfer_array(p).map(|r| r.start) else { return };
        if let Some(d) = self.shared.window_mgr.lock_or_recover().drag.file_drags.get_mut(&hwnd) {
            if !d.given.contains(&array) { d.given.push(array); }
            return;
        }
        // best effort: the program may have freed it itself.
        let _ = self.drg_free_dragtransfer(0, array);
    }

    /// `DM_ENDCONVERSATION` from the target: file `i` is done, and the
    /// caller hears so.
    fn file_done(&self, tid: u32, hwnd: u32, i: u32, flags: u32) -> ApiResult {
        let (f, caller, pdinfo) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(d) = wm.drag.file_drags.get_mut(&hwnd) else { return ApiResult::Normal(0) };
            let (caller, pdinfo) = (d.caller, d.pdinfo);
            let Some(f) = d.files.get_mut(i as usize).filter(|f| !f.is_done) else { return ApiResult::Normal(0) };
            f.is_done = true;
            let was = f.clone();
            // It does not wait for the file any longer.
            (f.client, f.transfer) = (0, 0);
            (was, caller, pdinfo)
        };
        let is_ok = flags & DMFL_TARGETSUCCESSFUL != 0;
        // A target that made the file itself did what the drag said, or,
        // for DO_DEFAULT, what it chose: a file gone from its place moved.
        let is_move = if f.target != 0 { f.is_move } else {
            match self.drag_header(pdinfo).map_or(DO_DEFAULT, |h| h.operation) {
                DO_MOVE => true,
                DO_DEFAULT => is_ok && {
                    let source = self.hstr_text(f.source);
                    self.shared.drive_mgr.lock_or_recover().query_path_info(&source, 1).is_err()
                },
                _ => false,
            }
        };
        let told = DF_SOURCE | if is_ok { DF_SUCCESSFUL } else { 0 } | if is_move { DF_MOVE } else { 0 };
        let steps = self.dde_send_steps(tid, caller, DM_DRAGFILECOMPLETE, f.source, told);
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::DragFile { hwnd, item: i, ask: DragFileAsk::Complete }))
    }
}

/// The target's side.
impl Loader {
    /// Ask the source of item `i` of `pdinfo`, dropped on
    /// `DrgAcceptDroppedFiles` window `accept`, to make it as `target`:
    /// the steps that send `DM_RENDER`, and the window that waits for the
    /// drop's files. `None` when it cannot be asked.
    pub(super) fn ask_for_file(&self, tid: u32, accept: u32, (pdinfo, i): (u32, u32), target: &str, op: u16)
        -> Option<(Vec<CallStep>, u32)> {
        let to = self.item_source(pdinfo, i)?;
        let ApiResult::Normal(transfer) = self.drg_alloc_dragtransfer(tid, 1) else { return None };
        if transfer == 0 { return None; }
        let (rmf, render_to) = (self.hstr_add(tid, RMF_OS2FILE).unwrap_or(0), self.hstr_add_text(tid, target).unwrap_or(0));
        let hwnd = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hwnd = wm.drop_window(accept, pdinfo).unwrap_or_else(|| {
                let hmq = wm.thread_queue(tid).unwrap_or(0);
                wm.create_window(DROP_FILES_CLASS.to_string(), HWND_OBJECT, hmq)
            });
            wm.drag.file_drops.entry(hwnd)
                .or_insert(DropFiles { accept, pdinfo, waiting: Vec::new(), is_asked: false })
                .waiting.push((i, transfer));
            hwnd
        };
        let pditem = pdinfo.wrapping_add(DRAGINFO_SIZE).wrapping_add(i * DRAGITEM_SIZE);
        self.fill_transfer(transfer, hwnd, pditem, (rmf, render_to), op);
        self.give_transfer(tid, to, transfer);
        Some((self.dde_send_steps(tid, to, DM_RENDER, transfer, 0), hwnd))
    }

    /// Whether the source of item `i` said, refusing to make the file, that
    /// the target may; the item is no longer waited for then.
    pub(super) fn file_refused(&self, drop: u32, i: u32) -> bool {
        let Some(transfer) = ({
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.drag.file_drops.get(&drop).and_then(|d| d.waiting.iter().find(|w| w.0 == i).map(|w| w.1))
        }) else { return false };
        let is_native = self.transfer_at(transfer).is_some_and(|t| u32::from(t.reply) & DMFL_NATIVERENDER != 0);
        self.file_came(drop, transfer);
        is_native
    }

    /// Item of `transfer` is no longer waited for: the record goes.
    fn file_came(&self, drop: u32, transfer: u32) -> Option<u32> {
        let i = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let waiting = &mut wm.drag.file_drops.get_mut(&drop)?.waiting;
            let at = waiting.iter().position(|w| w.1 == transfer)?;
            waiting.swap_remove(at).0
        };
        self.forget_asked(transfer);
        Some(i)
    }

    /// The `DRAGTRANSFER` of an item that was asked for goes, with its
    /// strings.
    fn forget_asked(&self, transfer: u32) {
        if let Some(t) = self.transfer_at(transfer) {
            for h in [t.rmf, t.render_to] { self.hstr_delete(h); }
        }
        // best effort: the program may have freed it itself.
        let _ = self.drg_free_dragtransfer(0, transfer);
    }

    /// Item `i` of `pdinfo`'s drop on `accept` is no longer waited for.
    pub(super) fn stop_waiting_for(&self, accept: u32, pdinfo: u32, i: u32) {
        let asked = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.drop_window(accept, pdinfo).and_then(|drop| {
                let (_, transfer) = wm.drag.file_drops.get(&drop)?.waiting.iter().find(|w| w.0 == i)?;
                Some((drop, *transfer))
            })
        };
        if let Some((drop, transfer)) = asked { self.file_came(drop, transfer); }
    }

    /// Every item of `pdinfo`'s drop on `accept` was asked for. TRUE when
    /// none of them is left to come: the window that waited is gone, and the
    /// drop is the caller's to end.
    pub(super) fn all_files_asked_for(&self, accept: u32, pdinfo: u32) -> bool {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(drop) = wm.drop_window(accept, pdinfo) else { return true };
        let Some(d) = wm.drag.file_drops.get_mut(&drop) else { return true };
        d.is_asked = true;
        if !d.waiting.is_empty() { return false; }
        wm.drag.file_drops.remove(&drop);
        wm.destroy_window(drop);
        true
    }

    /// A message for a drop's window: `DM_RENDERCOMPLETE` from the source.
    pub(super) fn drop_files_message(&self, tid: u32, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> ApiResult {
        if msg != DM_RENDERCOMPLETE { return ApiResult::Normal(0); }
        let Some((t, accept, pdinfo)) = ({
            let t = self.transfer_at(mp1);
            let wm = self.shared.window_mgr.lock_or_recover();
            t.zip(wm.drag.file_drops.get(&hwnd).filter(|d| d.waiting.iter().any(|w| w.1 == mp1)))
                .map(|(t, d)| (t, d.accept, d.pdinfo))
        }) else { return ApiResult::Normal(0) };
        let name = self.hstr_text(t.render_to);
        let Some(i) = self.file_came(hwnd, mp1) else { return ApiResult::Normal(0) };
        let is_made = mp2 & DMFL_RENDEROK != 0;
        let mut steps = Vec::new();
        if is_made && let Some(h) = self.hstr_add_text(tid, &name) {
            let flags = DF_SUCCESSFUL | if t.operation == DO_MOVE { DF_MOVE } else { 0 };
            steps = self.dde_send_steps(tid, accept, DM_DRAGFILECOMPLETE, h, flags);
        }
        self.end_conversation(pdinfo, i, if is_made { DMFL_TARGETSUCCESSFUL } else { DMFL_TARGETFAIL });
        let is_asked = self.shared.window_mgr.lock_or_recover().drag.file_drops.get(&hwnd).is_some_and(|d| d.is_asked);
        if is_asked && self.all_files_asked_for(accept, pdinfo) { self.drop_taken(pdinfo); }
        self.start_chain(CallChain::new(tid, steps, false, ChainThen::Return(0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::vfs_hostdir::HostDirBackend;

    const SOURCE_PROC: u32 = 0x0041_0000;
    const TARGET_PROC: u32 = 0x0042_0000;
    const TEXT: u32 = 0x0010_0000;
    const TID: u32 = 0;

    /// A drive C with a file, a window that drags and one that takes files
    /// into `C:\IN`.
    struct Desk {
        l: Loader,
        dir: tempfile::TempDir,
        source: u32,
        target: u32,
        hmq: u32,
    }

    fn ok(r: ApiResult) -> u32 {
        match r { ApiResult::Normal(v) => v, other => panic!("{other:?}") }
    }

    fn desk() -> Desk {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("IN")).unwrap();
        std::fs::write(dir.path().join("A.TXT"), b"a").unwrap();
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock_or_recover().mount(2, Box::new(HostDirBackend::new(dir.path().to_path_buf()).unwrap()));
        let (source, target, hmq) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(437);
            wm.tid_to_hmq.insert(TID, hmq);
            let mut window = |proc: u32| {
                let w = wm.create_window("W".into(), HWND_DESKTOP, hmq);
                wm.get_window_mut(w).unwrap().pfn_wp = proc;
                w
            };
            (window(SOURCE_PROC), window(TARGET_PROC), hmq)
        };
        l.guest_write_bytes(TEXT, b"C:\\IN\0").unwrap();
        assert_eq!(ok(l.drg_accept_dropped_files(TID, target, TEXT, 0, DO_COPY.into())), 1);
        Desk { l, dir, source, target, hmq }
    }

    impl Desk {
        /// A drag of `C:\A.TXT` that was dropped: its `DRAGINFO` and its
        /// conversation window.
        fn dropped(&self, caller_makes: bool, op: u16) -> (u32, u32) {
            let l = &self.l;
            let files = [FileItem { path: b"C:\\A.TXT".to_vec(), kind: None, target: None, dir: false }];
            let hwnd = l.drag_files_window(TID, self.source, &files, caller_makes);
            let pd = l.file_draginfo(TID, &files, self.source, hwnd, !caller_makes).unwrap();
            l.drag_files_begin(hwnd, pd);
            l.guest_write::<u16>(pd + DI_OPERATION, op).unwrap();
            l.drag_files_over(pd, Some(0));
            (pd, hwnd)
        }

        /// A drag of two files of the same name from two folders, dropped.
        fn two_dropped(&self) -> (u32, u32) {
            let l = &self.l;
            let files = ["C:\\A\\X.TXT", "C:\\B\\X.TXT"].map(|p| FileItem { path: p.into(), kind: None, target: None, dir: false });
            let hwnd = l.drag_files_window(TID, self.source, &files, true);
            let pd = l.file_draginfo(TID, &files, self.source, hwnd, false).unwrap();
            l.drag_files_begin(hwnd, pd);
            l.drag_files_over(pd, Some(0));
            (pd, hwnd)
        }

        /// Window `client` asks window `hwnd` for item `i` of `pd` as
        /// `C:\IN\X.TXT`, in the record at `t`.
        fn ask(&self, hwnd: u32, (pd, i): (u32, u32), client: u32, t: u32) -> ApiResult {
            let name = self.l.hstr_add(TID, b"C:\\IN\\X.TXT").unwrap();
            self.l.fill_transfer(t, client, pd + DRAGINFO_SIZE + i * DRAGITEM_SIZE, (0, name), DO_COPY);
            self.l.dispatch_builtin_control(hwnd, DM_RENDER, t, 0)
        }

        /// Run the calls of `r`, answered by `answer` (procedure, message,
        /// parameters), built-in windows' by Warpine.
        fn run(&self, mut r: ApiResult, answer: &dyn Fn(u32, u32, u32, u32) -> u32) -> u32 {
            loop {
                let mut chain = match r {
                    ApiResult::Normal(v) => return v,
                    ApiResult::CallChain(c) => c,
                    other => panic!("{other:?}"),
                };
                while let Some(step) = chain.steps.pop_front() {
                    let v = match step {
                        CallStep::Guest { proc_addr, args, .. } => answer(proc_addr, args[1], args[2], args[3]),
                        CallStep::Builtin { hwnd, msg, mp1, mp2 } => self.run(self.l.dispatch_builtin_control(hwnd, msg, mp1, mp2), answer),
                        other => panic!("{other:?}"),
                    };
                    chain.returned(v, false);
                }
                r = match self.l.finish_chain(&chain) {
                    ChainEnd::Next(c) => ApiResult::CallChain(c),
                    ChainEnd::Return(v) => ApiResult::Normal(v),
                    other => panic!("{other:?}"),
                };
            }
        }

        /// Dispatch what is posted until nothing is left: the messages.
        fn pump(&self, answer: &dyn Fn(u32, u32, u32, u32) -> u32) -> Vec<u32> {
            let mut seen = Vec::new();
            loop {
                let mq = self.l.shared.window_mgr.lock_or_recover().get_mq(self.hmq).unwrap();
                let Some(m) = mq.lock_or_recover().messages.pop_front() else { return seen };
                seen.push(m.msg);
                self.run(self.l.dispatch_builtin_control(m.hwnd, m.msg, m.mp1, m.mp2), answer);
            }
        }

        fn drop(&self, pd: u32) -> ApiResult { self.l.accepted_files_message(TID, self.target, DM_DROP, pd).unwrap() }

        fn nothing_left(&self) {
            let wm = self.l.shared.window_mgr.lock_or_recover();
            let d = &wm.drag;
            assert_eq!(d.strings.count(), 0, "{:?}", d.strings);
            assert!(d.file_drags.is_empty() && d.file_drops.is_empty() && d.infos.is_empty() && d.transfers.is_empty() && d.lost.is_empty(), "windows and blocks");
        }
    }

    /// The caller says that it made the file, and answers FALSE then.
    #[test]
    fn a_file_told_of_is_not_made_twice() {
        let d = desk();
        let (pd, hwnd) = d.dropped(true, DO_COPY);
        let item = pd + DRAGINFO_SIZE;
        let t = ok(d.l.drg_alloc_dragtransfer(TID, 1));
        let name = d.l.hstr_add(TID, b"C:\\IN\\A.TXT").unwrap();
        d.l.fill_transfer(t, d.target, item, (0, name), DO_COPY);
        let told = |_: u32, msg: u32, mp1: u32, _: u32| {
            if msg == DM_RENDERFILE { d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, mp1, 1); }
            0
        };
        assert_eq!(d.run(d.l.dispatch_builtin_control(hwnd, DM_RENDER, t, 0), &told), 1, "DM_RENDERCOMPLETE comes");
        assert!(!d.dir.path().join("IN/A.TXT").exists(), "the caller's business");
    }

    /// Either side's window goes with its queue before the other is done:
    /// what it held goes too, and the other side hears of it.
    #[test]
    fn a_conversation_whose_window_goes_leaves_nothing() {
        let record = std::cell::Cell::new(0);
        let waits = |_: u32, msg: u32, mp1: u32, _: u32| { if msg == DM_RENDERFILE { record.set(mp1); } u32::from(msg == DM_RENDERFILE) };
        let d = desk();
        for source_goes in [true, false] {
            let (pd, hwnd) = d.dropped(true, DO_COPY);
            d.run(d.drop(pd), &waits);
            let gone = if source_goes { hwnd } else { *d.l.shared.window_mgr.lock_or_recover().drag.file_drops.keys().next().unwrap() };
            d.l.shared.window_mgr.lock_or_recover().destroy_window(gone);
            d.l.free_pending_guest_blocks();
            let told = if source_goes { DM_RENDERCOMPLETE } else { DM_ENDCONVERSATION };
            assert_eq!(d.pump(&waits).first(), Some(&told));
            // The caller reads its record until it is done with the file.
            if !source_goes { d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, record.get(), 1); }
            d.pump(&waits);
            d.nothing_left();
        }
    }

    /// The source left the question by an exception: the item is not waited
    /// for any longer.
    #[test]
    fn a_question_left_ends_the_drop() {
        let d = desk();
        let (pd, _) = d.dropped(true, DO_COPY);
        let ApiResult::CallChain(chain) = d.drop(pd) else { panic!() };
        let ChainThen::DropRender { hwnd, pdinfo, item, .. } = chain.then else { panic!("{:?}", chain.then) };
        d.l.give_up_drop(hwnd, pdinfo, item);
        assert!(d.l.shared.window_mgr.lock_or_recover().drag.file_drops.is_empty());
        d.pump(&|_, _, _, _| 0);
        d.nothing_left();
    }

    /// `fSourceRender`: the target must ask, the caller makes the file, says
    /// so, and hears that the target is done.
    #[test]
    fn the_caller_makes_the_file_the_target_asks_for() {
        let d = desk();
        let (pd, hwnd) = d.dropped(true, DO_COPY);
        assert_eq!(d.l.item_hstr(pd + DRAGINFO_SIZE, DIT_SOURCE), 0, "the source's name is kept back");
        let log = std::cell::RefCell::new(Vec::new());
        let told = |proc: u32, msg: u32, mp1: u32, mp2: u32| {
            log.borrow_mut().push((proc, msg));
            match msg {
                DM_RENDERFILE => {
                    let word = |k: u32| d.l.guest_read::<u32>(mp1 + 4 * k).unwrap();
                    assert_eq!((word(0), word(3)), (hwnd, 0), "hwndDragFiles; a copy");
                    assert_eq!((d.l.hstr_text(word(1)), d.l.hstr_text(word(2))), ("C:\\A.TXT".into(), "C:\\IN\\A.TXT".into()));
                    std::fs::write(d.dir.path().join("IN/A.TXT"), b"made").unwrap();
                    assert_eq!(ok(d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, mp1, 1)), 0);
                    1
                }
                DM_DRAGFILECOMPLETE => {
                    let (name, flags) = if proc == SOURCE_PROC { ("C:\\A.TXT", DF_SOURCE | DF_SUCCESSFUL) } else { ("C:\\IN\\A.TXT", DF_SUCCESSFUL) };
                    assert_eq!((d.l.hstr_text(mp1).as_str(), mp2), (name, flags));
                    // The name the target is given is its own.
                    if proc == TARGET_PROC { d.l.hstr_delete(mp1); }
                    0
                }
                _ => 0,
            }
        };
        assert_eq!(d.run(d.drop(pd), &told), 0);
        assert_eq!(*log.borrow(), [(SOURCE_PROC, DM_RENDERFILE)], "the target waits");
        assert_eq!(d.pump(&told), [DM_RENDERCOMPLETE, DM_ENDCONVERSATION, WM_CLOSE]);
        assert_eq!(log.borrow()[1..], [(TARGET_PROC, DM_DRAGFILECOMPLETE), (SOURCE_PROC, DM_DRAGFILECOMPLETE)]);
        d.nothing_left();
    }

    /// A caller that leaves a file to `DrgDragFiles` (FALSE) has it made,
    /// and hears of an error, whose answer names another file.
    #[test]
    fn a_file_the_caller_leaves_is_made_for_it() {
        let d = desk();
        std::fs::write(d.dir.path().join("IN/A.TXT"), b"old").unwrap();
        let (pd, _) = d.dropped(true, DO_MOVE);
        let other = d.l.hstr_add(TID, b"C:\\IN\\B.TXT").unwrap();
        let errors = std::cell::Cell::new(0);
        let named = std::cell::RefCell::new(Vec::new());
        let told = |proc: u32, msg: u32, mp1: u32, _: u32| match msg {
            DM_DRAGFILECOMPLETE if proc == TARGET_PROC => { named.borrow_mut().push(d.l.hstr_text(mp1)); d.l.hstr_delete(mp1); 0 }
            DM_DRAGERROR => {
                assert_eq!(mp1 >> 16, DFF_MOVE);
                errors.set(errors.get() + 1);
                other
            }
            _ => 0,
        };
        d.run(d.drop(pd), &told);
        d.pump(&told);
        assert_eq!(errors.get(), 1);
        assert_eq!(*named.borrow(), ["C:\\IN\\B.TXT"], "the target hears the name it got");
        assert_eq!(std::fs::read(d.dir.path().join("IN/B.TXT")).unwrap(), b"a");
        assert!(!d.dir.path().join("A.TXT").exists(), "moved");
        d.l.hstr_delete(other);
        d.nothing_left();
    }

    /// A caller that could not make the file, or gave the drag up: the
    /// target's window hears nothing of it and both ends let go.
    #[test]
    fn a_file_that_is_not_made_ends_the_conversation_too() {
        let d = desk();
        let (pd, hwnd) = d.dropped(true, DO_COPY);
        let record = std::cell::Cell::new(0);
        let flags = std::cell::RefCell::new(Vec::new());
        let told = |proc: u32, msg: u32, mp1: u32, mp2: u32| match msg {
            DM_RENDERFILE => { record.set(mp1); 1 }
            DM_DRAGFILECOMPLETE => { flags.borrow_mut().push((proc, mp2)); 0 }
            _ => 0,
        };
        d.run(d.drop(pd), &told);
        assert_eq!(d.pump(&told), [0u32; 0], "the file takes its time");
        d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, record.get(), 0);
        d.pump(&told);
        assert_eq!(*flags.borrow(), [(SOURCE_PROC, DF_SOURCE)], "no DF_SUCCESSFUL, and nothing for the target");
        d.nothing_left();
    }

    /// The caller says which of two files it made by the record it was given,
    /// or by a copy of it, though both are wanted under one name (code
    /// review 2027-01-02: the first one's target heard of the second).
    #[test]
    fn a_made_file_is_told_from_one_of_the_same_name() {
        for by_copy in [false, true] {
            let d = desk();
            let (pd, hwnd) = d.two_dropped();
            let record = std::cell::Cell::new(0);
            let told = |_: u32, msg: u32, mp1: u32, _: u32| { if msg == DM_RENDERFILE { record.set(mp1); } 1 };
            let asked: Vec<(u32, u32)> = (0..2).map(|i| {
                let t = ok(d.l.drg_alloc_dragtransfer(TID, 1));
                assert_eq!(d.run(d.ask(hwnd, (pd, i), d.target, t), &told), 1);
                (t, record.get())
            }).collect();
            let mut made = asked[1].1;
            if by_copy {
                let bytes = d.l.read_bytes_at(crate::loader::guest_ptr::GuestPtr::narrow(made), RENDERFILE_SIZE as usize).unwrap();
                d.l.guest_write_bytes(TEXT + 0x100, &bytes).unwrap();
                made = TEXT + 0x100;
            }
            d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, made, 1);
            let mq = d.l.shared.window_mgr.lock_or_recover().get_mq(d.hmq).unwrap();
            let messages = std::mem::take(&mut mq.lock_or_recover().messages);
            let heard: Vec<_> = messages.iter().map(|m| (m.msg, m.mp1, m.mp2)).collect();
            assert_eq!(heard, [(DM_RENDERCOMPLETE, asked[1].0, DMFL_RENDEROK)]);
        }
    }

    /// The target gives up while the caller makes the file: the record the
    /// caller reads stays until it says that it is done.
    #[test]
    fn a_record_stays_while_its_file_is_made() {
        let d = desk();
        let (pd, hwnd) = d.dropped(true, DO_COPY);
        let record = std::cell::Cell::new(0);
        let told = |_: u32, msg: u32, mp1: u32, _: u32| { if msg == DM_RENDERFILE { record.set(mp1); } 1 };
        let t = ok(d.l.drg_alloc_dragtransfer(TID, 1));
        assert_eq!(d.run(d.ask(hwnd, (pd, 0), d.target, t), &told), 1);
        d.run(d.l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 0, DMFL_TARGETFAIL), &told);
        d.pump(&told);
        let block = |p: u32| d.l.shared.mem_mgr.lock_or_recover().block_size(p).is_some();
        assert!(block(record.get()));
        assert_eq!(d.l.hstr_text(d.l.guest_read::<u32>(record.get() + 8).unwrap()), "C:\\IN\\X.TXT");
        d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, record.get(), 1);
        assert_eq!(d.pump(&told), [WM_CLOSE], "nobody waits for the file");
        assert!(!block(record.get()));
    }

    /// A target that ends the conversation in its `DM_DROP` goes on with the
    /// `DRAGINFO`; it goes when the drag ends. Before the drop no window is
    /// given a file, whatever it knows of the items.
    #[test]
    fn a_conversation_over_in_the_drop_ends_with_the_drag() {
        let d = desk();
        let l = &d.l;
        let files = [FileItem { path: b"C:\\A.TXT".to_vec(), kind: None, target: None, dir: false }];
        let hwnd = l.drag_files_window(TID, d.source, &files, false);
        let pd = l.file_draginfo(TID, &files, d.source, hwnd, true).unwrap();
        l.drag_files_begin(hwnd, pd);
        let told = |_: u32, _: u32, _: u32, _: u32| 0;
        let t = ok(l.drg_alloc_dragtransfer(TID, 1));
        for (is_drop, made) in [(false, 0), (true, 1)] {
            l.shared.window_mgr.lock_or_recover().drag.begin_for_test(d.source, pd, is_drop);
            assert_eq!(d.run(d.ask(hwnd, (pd, 0), d.target, t), &told), made);
            assert_eq!(d.dir.path().join("IN/X.TXT").exists(), is_drop);
            d.run(l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 0, DMFL_TARGETSUCCESSFUL), &told);
        }
        d.pump(&told);
        assert_eq!(l.info_items(pd), Some(1));
        assert_eq!(ok(l.drg_delete_draginfo_str_handles(TID, pd)), 1);
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 0, "the source's, while DrgDrag runs");
        l.shared.window_mgr.lock_or_recover().drag.session = None;
        l.drag_files_over(pd, Some(0));
        assert_eq!(l.info_items(pd), None);
        assert!(!l.shared.window_mgr.lock_or_recover().is_window(hwnd));
    }

    /// A file that is there already is not replaced without a word: the
    /// caller is asked, and `DME_REPLACE` does it.
    #[test]
    fn a_file_is_replaced_only_when_the_caller_says_so() {
        for (answer, left) in [(DME_IGNORECONTINUE, b"old"), (DME_REPLACE, b"new")] {
            for target_makes in [false, true] {
                let d = desk();
                std::fs::write(d.dir.path().join("A.TXT"), b"new").unwrap();
                std::fs::write(d.dir.path().join("IN/A.TXT"), b"old").unwrap();
                let (pd, _) = d.dropped(!target_makes, DO_COPY);
                let errors = std::cell::Cell::new(0);
                let told = |_: u32, msg: u32, mp1: u32, _: u32| {
                    if msg != DM_DRAGERROR { return 0; }
                    assert_eq!(mp1, ERROR_ACCESS_DENIED | DFF_COPY << 16);
                    errors.set(errors.get() + 1);
                    answer
                };
                d.run(d.drop(pd), &told);
                d.pump(&told);
                assert_eq!(std::fs::read(d.dir.path().join("IN/A.TXT")).unwrap(), left);
                assert_eq!(errors.get(), 1);
            }
        }
    }

    /// `DME_REPLACE` never costs a file that cannot be replaced: one dropped
    /// where it is, and one whose new content does not come (code review
    /// 2027-01-02: it was deleted first).
    #[test]
    fn a_file_is_not_lost_to_its_replacement() {
        let d = desk();
        std::fs::write(d.dir.path().join("IN/A.TXT"), b"old").unwrap();
        let read = |name: &str| std::fs::read(d.dir.path().join(name)).unwrap();
        for is_move in [false, true] {
            assert_eq!(d.l.make_file("C:\\A.TXT", "C:\\A.TXT", is_move, true), ERROR_ACCESS_DENIED);
            assert_eq!(read("A.TXT"), b"a");
            assert_ne!(d.l.make_file("C:\\NONE.TXT", "C:\\IN\\A.TXT", is_move, true), NO_ERROR);
            assert_eq!(read("IN/A.TXT"), b"old");
        }
        assert_eq!(d.l.make_file("C:\\A.TXT", "C:\\IN\\A.TXT", true, true), NO_ERROR);
        assert_eq!(read("IN/A.TXT"), b"a");
        assert_eq!(std::fs::read_dir(d.dir.path().join("IN")).unwrap().count(), 1, "nothing is left beside it");
        assert!(!d.dir.path().join("A.TXT").exists());
    }

    /// The drag ends without a drop after a target asked for a file in its
    /// `DM_DROP`: it hears that none comes, and the caller's record stays
    /// until it is done with it (code review 2027-01-02).
    #[test]
    fn a_drop_given_up_ends_its_conversations() {
        let d = desk();
        let l = &d.l;
        let files = [FileItem { path: b"C:\\A.TXT".to_vec(), kind: None, target: None, dir: false }];
        let hwnd = l.drag_files_window(TID, d.source, &files, true);
        let pd = l.file_draginfo(TID, &files, d.source, hwnd, false).unwrap();
        l.drag_files_begin(hwnd, pd);
        let record = std::cell::Cell::new(0);
        let told = |_: u32, msg: u32, mp1: u32, _: u32| { if msg == DM_RENDERFILE { record.set(mp1); } 1 };
        let t = ok(l.drg_alloc_dragtransfer(TID, 1));
        assert_eq!(d.run(d.ask(hwnd, (pd, 0), d.target, t), &told), 1);
        l.drag_files_over(pd, None);
        assert_eq!(d.pump(&told), [DM_RENDERCOMPLETE]);
        let block = |p: u32| l.shared.mem_mgr.lock_or_recover().block_size(p).is_some();
        assert!(block(record.get()), "the caller reads it yet");
        l.dispatch_builtin_control(hwnd, DM_FILERENDERED, record.get(), 1);
        assert_eq!(d.pump(&told), [WM_CLOSE]);
        assert!(!block(record.get()) && !l.shared.window_mgr.lock_or_recover().is_window(hwnd));
    }

    /// The caller's window goes while it makes a file: the target that waits
    /// hears that none comes, and a conversation the target had ended is over.
    #[test]
    fn a_caller_that_goes_makes_no_file() {
        for target_is_done in [false, true] {
            let d = desk();
            let (pd, hwnd) = d.dropped(true, DO_COPY);
            let told = |_: u32, _: u32, _: u32, _: u32| 1;
            let t = ok(d.l.drg_alloc_dragtransfer(TID, 1));
            assert_eq!(d.run(d.ask(hwnd, (pd, 0), d.target, t), &told), 1);
            if target_is_done { d.run(d.l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 0, 0), &told); }
            d.pump(&told);
            d.l.shared.window_mgr.lock_or_recover().destroy_window(d.source);
            d.l.free_pending_guest_blocks();
            assert_eq!(d.pump(&told), [if target_is_done { WM_CLOSE } else { DM_RENDERCOMPLETE }]);
        }
    }

    /// The target frees the `DRAGINFO`, its source's queue ends before the
    /// conversation: the `DRAGINFO` goes with it.
    #[test]
    fn a_draginfo_the_target_freed_goes_with_the_source() {
        let d = desk();
        let (pd, hwnd) = d.dropped(true, DO_COPY);
        assert_eq!(ok(d.l.drg_free_draginfo(TID, pd)), 1);
        assert_eq!(d.l.info_items(pd), Some(1));
        d.l.shared.window_mgr.lock_or_recover().destroy_window(hwnd);
        d.l.free_pending_guest_blocks();
        assert_eq!(d.l.info_items(pd), None);
        let wm = d.l.shared.window_mgr.lock_or_recover();
        assert!(wm.drag.left_to_target.is_empty() && wm.drag.freed_by_target.is_empty());
    }

    /// The source's window goes after a drop on another program: the
    /// strings are that program's by then.
    #[test]
    fn a_source_that_goes_leaves_the_target_its_strings() {
        let d = desk();
        let (pd, hwnd) = d.dropped(true, DO_COPY);
        d.l.drag_files_over(pd, Some(7));
        let named = d.l.item_hstr(pd + DRAGINFO_SIZE, DIT_TARGET);
        assert_ne!(named, 0);
        d.l.shared.window_mgr.lock_or_recover().destroy_window(hwnd);
        d.l.free_pending_guest_blocks();
        assert_eq!(d.l.hstr_text(named), "A.TXT");
        assert_eq!(d.l.info_items(pd), None, "its own hold goes");
    }

    /// Two records of one array of another program's: the array stays until
    /// the drag's conversations end, as a message about one more record may
    /// be on its way when the last file is made, refused ones too (code
    /// review 2027-01-02: the second file was refused then).
    #[test]
    fn an_array_of_transfers_goes_with_its_last_record() {
        const THEIRS: u32 = 0x20_1001;
        let d = desk();
        let (pd, hwnd) = d.two_dropped();
        d.l.shared.window_mgr.lock_or_recover().handle_slot = Some(5);
        let record = std::cell::Cell::new(0);
        let told = |_: u32, msg: u32, mp1: u32, _: u32| { if msg == DM_RENDERFILE { record.set(mp1); } 1 };
        let t = ok(d.l.drg_alloc_dragtransfer(TID, 2));
        let second = t + d.l.guest_read::<u32>(t).unwrap();
        let held = || d.l.shared.window_mgr.lock_or_recover().drag.transfers.contains_key(&t);
        let records = [t, second].into_iter().zip(0..).map(|(t, i)| {
            assert_eq!(d.run(d.ask(hwnd, (pd, i), THEIRS, t), &told), 1);
            record.get()
        }).collect::<Vec<_>>();
        for r in records { d.l.dispatch_builtin_control(hwnd, DM_FILERENDERED, r, 1); }
        assert!(held(), "another may be asked for");
        d.run(d.l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 0, 0), &told);
        let refused = ok(d.l.drg_alloc_dragtransfer(TID, 1));
        assert_eq!(d.run(d.ask(hwnd, (pd, 0), THEIRS, refused), &told), 0, "done with");
        assert!(held());
        d.run(d.l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 1, 0), &told);
        d.pump(&told);
        assert!(d.l.shared.window_mgr.lock_or_recover().drag.transfers.is_empty());
    }

    /// Without `fSourceRender` the target makes its own; a target that asks
    /// all the same is served. Anything that is not of the drag is refused.
    #[test]
    fn a_target_may_ask_for_a_file_it_could_make() {
        let d = desk();
        let (pd, hwnd) = d.dropped(false, DO_COPY);
        let l = &d.l;
        let told = |_: u32, _: u32, _: u32, _: u32| 0;
        let t = ok(l.drg_alloc_dragtransfer(TID, 1));
        let name = l.hstr_add(TID, b"C:\\IN\\C.TXT").unwrap();
        l.fill_transfer(t, d.target, pd + DRAGINFO_SIZE, (0, name), DO_COPY);
        assert_eq!(d.run(l.dispatch_builtin_control(hwnd, DM_RENDERPREPARE, t, 0), &told), 1);
        assert_eq!(d.run(l.dispatch_builtin_control(hwnd, DM_RENDER, t, 0), &told), 1);
        assert_eq!(std::fs::read(d.dir.path().join("IN/C.TXT")).unwrap(), b"a");
        let mq = l.shared.window_mgr.lock_or_recover().get_mq(d.hmq).unwrap();
        let m = mq.lock_or_recover().messages.pop_front().unwrap();
        assert_eq!((m.hwnd, m.msg, m.mp1, m.mp2), (d.target, DM_RENDERCOMPLETE, t, DMFL_RENDEROK));
        // Another DRAGINFO's item, no target name, no record at all.
        let other = ok(l.drg_alloc_draginfo(TID, 1));
        l.fill_transfer(t, d.target, other + DRAGINFO_SIZE, (0, name), DO_COPY);
        assert_eq!(ok(l.dispatch_builtin_control(hwnd, DM_RENDER, t, 0)), 0);
        l.fill_transfer(t, d.target, pd + DRAGINFO_SIZE, (0, 0), DO_COPY);
        assert_eq!(ok(l.dispatch_builtin_control(hwnd, DM_RENDER, t, 0)), 0);
        assert_eq!(ok(l.dispatch_builtin_control(hwnd, DM_RENDER, 0xFFFF_0000, 0)), 0);
        assert_eq!(ok(l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 9, 1)), 0, "no such file");
        // The DRAGINFO stays until the target is done, freed by it or not.
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1);
        assert_eq!(l.info_items(pd), Some(1));
        d.run(l.dispatch_builtin_control(hwnd, DM_ENDCONVERSATION, 0, DMFL_TARGETSUCCESSFUL), &told);
        // The target's procedure goes on after that (code review
        // 2027-01-02: the DRAGINFO was gone under it, its strings left).
        assert_eq!(l.info_items(pd), Some(1));
        assert_eq!(ok(l.drg_delete_draginfo_str_handles(TID, pd)), 1);
        assert_eq!(ok(l.drg_free_draginfo(TID, pd)), 1);
        d.pump(&told);
        assert_eq!(l.info_items(pd), None);
        assert!(!l.shared.window_mgr.lock_or_recover().is_window(hwnd));
    }
}
