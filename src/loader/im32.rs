// SPDX-License-Identifier: GPL-3.0-or-later

//! The input method calls of programs (OS2IM, ADR-0215 stage 4): IBM's
//! "OS/2 32 bit Input Method" specification over Warpine's input service.
//!
//! A process takes part from its first `Im*` call on; every other gets
//! what is typed as `WM_CHAR` and nothing else. In one that takes part a
//! composition and a result wait in the system input queue like keys. The
//! thread that reads one there puts it into the input method instance of
//! the window with the focus, and the window is sent `WM_IMENOTIFY` and
//! `WM_IMEREQUEST` before it gets any more input. What the window does not
//! do itself, default processing does: the composition drawn at the cursor
//! (`gui/preedit.rs`), the candidates listed by the desktop, the result
//! turned into `WM_CHAR`.
//!
//! All state is the window manager's ([`Im32`]); what the desktop server is
//! to hear waits there for the GUI thread.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use super::codepage::cp_encode_counted;
use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_input::{InputEvent, QueuedInput};
use super::pm_remote::SentMessage;
use super::pm_types::WindowManager;
use crate::desktop::proto::{Candidates, ClientMsg, InputType, InputWant, PART_CONVERTED, PART_SELECTED};
use crate::gui::preedit::Composition;

pub const WM_IMECONTROL: u32 = 0x00C5;
pub const WM_IMEREQUEST: u32 = 0x00C6;
pub const WM_IMENOTIFY: u32 = 0x00C7;

const IMC_HIDESTATUSWINDOW: u32 = 1;
const IMC_QUERYCANDIDATEPOS: u32 = 2;
const IMC_QUERYCONVERSIONANGLE: u32 = 3;
const IMC_QUERYCONVERSIONFONT: u32 = 4;
const IMC_QUERYCONVERSIONFONTSIZE: u32 = 5;
const IMC_QUERYCONVERSIONWINDOWPOS: u32 = 6;
const IMC_QUERYIMMODE: u32 = 7;
const IMC_QUERYSTATUSWINDOWPOS: u32 = 8;
const IMC_QUERYSTATUSWINDOWSIZE: u32 = 9;
const IMC_SHOWSTATUSWINDOW: u32 = 10;
const IMC_SETCANDIDATEPOS: u32 = 11;
const IMC_SETCONVERSIONANGLE: u32 = 12;
const IMC_SETCONVERSIONFONT: u32 = 13;
const IMC_SETCONVERSIONFONTSIZE: u32 = 14;
const IMC_SETCONVERSIONWINDOWPOS: u32 = 15;
const IMC_SETIMMODE: u32 = 16;
const IMC_SETSTATUSWINDOWPOS: u32 = 17;

const IMR_INSTANCEACTIVATE: u32 = 1;
const IMR_IA_STATUS: u32 = 0x1;
const IMR_IA_CONVERSION: u32 = 0x2;
const IMR_IA_CANDIDATE: u32 = 0x4;
const IMR_STATUS: u32 = 2;
const IMR_STATUS_INPUTMODE: u32 = 0x4;
const IMR_STATUS_STRING: u32 = 0x20;
const IMR_STATUS_STRINGATTR: u32 = 0x40;
const IMR_STATUS_CURSORPOS: u32 = 0x80;
const IMR_STATUS_CURSORATTR: u32 = 0x100;
const IMR_CONVRESULT: u32 = 3;
const IMR_CONV_CONVERSIONSTRING: u32 = 0x1;
const IMR_CONV_CONVERSIONATTR: u32 = 0x2;
const IMR_CONV_CONVERSIONCLAUSE: u32 = 0x4;
const IMR_CONV_READINGSTRING: u32 = 0x8;
const IMR_CONV_READINGATTR: u32 = 0x10;
const IMR_CONV_READINGCLAUSE: u32 = 0x20;
const IMR_CONV_CURSORPOS: u32 = 0x40;
const IMR_CONV_CURSORATTR: u32 = 0x80;
const IMR_CONV_CHANGESTART: u32 = 0x100;
const IMR_RESULT_RESULTSTRING: u32 = 0x1_0000;
const IMR_RESULT_RESULTATTR: u32 = 0x2_0000;
const IMR_RESULT_RESULTCLAUSE: u32 = 0x4_0000;
const IMR_RESULT_READINGSTRING: u32 = 0x8_0000;
const IMR_RESULT_READINGATTR: u32 = 0x10_0000;
const IMR_RESULT_READINGCLAUSE: u32 = 0x20_0000;
const IMR_CANDIDATE: u32 = 4;
const IMR_CANDIDATE_SHOW: u32 = 0x1;
const IMR_CANDIDATE_HIDE: u32 = 0x2;
const IMR_CANDIDATE_CHANGE: u32 = 0x4;
const IMR_CANDIDATE_SELECT: u32 = 0x10;
pub(super) const IMR_INFOMSG_ERRLEVEL: u32 = 0x1;
pub(super) const IMR_INFOMSG_ERRINDEX: u32 = 0x2;
const IMR_INFOMSG_ERRSTR: u32 = 0x4;
const IMR_INFOMSG_ERRTITLE: u32 = 0x8;
const IMR_INFOMSG_PRIVATE: u32 = 0x10;
const IMN_STARTCONVERSION: u32 = 1;
const IMN_ENDCONVERSION: u32 = 2;

const IMI_IM_IME_ON: u32 = 0x100;
const IMI_IM_IME_DISABLE: u32 = 0x200;

const CP_ATTR_INPUT: u8 = 0;
const CP_ATTR_TARGET_CONVERTED: u8 = 1;
const CP_ATTR_CONVERTED: u8 = 2;
const CP_CURSORATTR_INSERT: u32 = 1;
const CP_CURSORATTR_INVISIBLE: u32 = 2;

const CPS_CANDIDATEPOS: u32 = 1;
const CPS_EXCLUDE: u32 = 2;
const CPS_FORCE: u32 = 1;
const CPS_POINT: u32 = 2;
const CPS_RECT: u32 = 4;
/// The index that asks `ImQueryCandidateList` for the number of lists.
const IM_CANDIDATELISTS: u32 = 0xFFFF_FFFF;

const REQ_HIDECANDIDATE: u32 = 2;
const REQ_CONVERSIONSTRING: u32 = 3;
const REQ_SHOWCANDIDATE: u32 = 4;
const REQ_SELECTCANDIDATE: u32 = 5;
const CNV_CANCEL: u32 = 1;
const CNV_COMPLETE: u32 = 2;

const MQP_INSTANCE_PERFRAME: u32 = 0;
const MQP_INSTANCE_PERMQ: u32 = 1;
const QIP_PROPERTY: u32 = 1;
const QIP_INPUTMODE: u32 = 2;
const QIP_CONVERSIONMODE: u32 = 3;
const QIP_UI: u32 = 4;
const QIP_SETCONVSTR: u32 = 5;
const QIP_SELECT: u32 = 6;
const PRP_FORCEPOSITION: u32 = 4;
const SLC_INPUTMODE: u32 = 1;
const SLC_CONVERSIONMODE: u32 = 2;
const SCI_NOIME: u32 = 1;
const SCI_NEXT: u32 = 2;
const SCI_PREVIOUS: u32 = 3;
const SCI_SETBYID: u32 = 4;
const SLO_TOP: u32 = 1;
const SLO_ROTATE: u32 = 5;

/// The one input method programs see, whichever engine is behind it, and
/// its name (Warpine's own, unverified).
const WARPINE_IME: u32 = 1;
const IME_NAME: &str = "WARPINE";
const IME_DESCRIPTION: &str = "Warpine input method";
const IMENAMESIZE: usize = 32;

/// `WrpSetWindowInputType`.
const WRP_INPUT_DEFAULT: u32 = 0;
const WRP_INPUT_NONE: u32 = 1;
const WRP_INPUT_TEXT: u32 = 2;
const WRP_INPUT_PASSWORD: u32 = 3;
const WRP_INPUT_DIGITS: u32 = 4;
const WRP_INPUT_KEYS: u32 = 5;
const WRP_INPUT_ADDRESS: u32 = 6;

/// `CONVERSIONPOS` and `CANDIDATEPOS` as words.
const CONVERSIONPOS_WORDS: usize = 7;
const CANDIDATEPOS_WORDS: usize = 8;
/// `CANDIDATELISTHEADER` before its offsets.
const LIST_HEADER: usize = 32;
/// `IMEINFOHEADER`.
const INFO_HEADER: usize = 56;

/// The class of the window behind `ImQueryDefaultIMWindow`.
const IM_WINDOW_CLASS: &str = "WC_WRPIMWINDOW";
/// The most instances a process has at once.
const MAX_INSTANCES: usize = 4096;
/// The most requests that wait for the GUI thread.
const MAX_WANTS: usize = 256;
/// How long the first call waits for the desktop server to say whether
/// there is an input method.
const JOIN_WAIT: Duration = Duration::from_millis(500);
const JOIN_POLL: Duration = Duration::from_millis(5);

/// A composition as the desktop server sent it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Composed {
    pub text: String,
    /// Characters: the cursor, and how many from it are selected.
    pub cursor: usize,
    pub selected: usize,
    /// Its parts: characters, `PART_*`; none said is one raw part.
    pub parts: Vec<(u16, u8)>,
    pub candidates: Option<Candidates>,
}

/// What an instance shows now.
#[derive(Debug, Clone, Default)]
struct Conversion {
    is: Composed,
    /// Default processing shows it.
    drawn: bool,
    /// The desktop lists its candidates.
    listed: bool,
}

/// An input method instance (`HIMI`).
#[derive(Debug, Clone, Default)]
struct Instance {
    /// `ImCreateInstance`'s, not a window's by default.
    created: bool,
    /// The input mode but `IMI_IM_IME_ON`, which is `on`: the program's
    /// own choice, or as the user has it for the session.
    input_mode: u32,
    on: Option<bool>,
    conversion_mode: u32,
    conversion_pos: Option<[u32; CONVERSIONPOS_WORDS]>,
    candidate_pos: Option<[u32; CANDIDATEPOS_WORDS]>,
    font: Option<Vec<u8>>,
    /// Kept for the program.
    font_size: [u32; 2],
    angle: Option<[u32; 2]>,
    status_pos: [u32; 2],
    conversion: Option<Conversion>,
    result: String,
}

/// What the desktop server is to hear, places still in pels from the bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    Plain(InputWant),
    List { number: u32, show: bool, near: Option<(i32, i32, i32, i32)> },
}

/// The input method state of a process (a field of `WindowManager`).
#[derive(Debug, Default)]
pub struct Im32 {
    joined: bool,
    /// What the server said: an engine is there, the user has it on, its
    /// name for its mode. `None`: nothing yet.
    said: Option<(bool, bool, String)>,
    instances: HashMap<u32, Instance>,
    last: u32,
    /// The instance frames and queues have by default, and windows were
    /// given (`None`: none).
    frames: HashMap<u32, u32>,
    queues: HashMap<u32, u32>,
    windows: HashMap<u32, Option<u32>>,
    per_queue: HashSet<u32>,
    /// Each queue's IM window.
    im_windows: HashMap<u32, u32>,
    /// The window composed in, and its instance.
    focus: (u32, Option<u32>),
    /// Each window's last result, until default processing types it: one
    /// that stays is the program's own to take.
    undelivered: HashMap<u32, String>,
    /// The window whose composition the program asked to have completed: the
    /// text that comes is its, wherever the focus is by then.
    completing: Option<u32>,
    wants: VecDeque<Want>,
}

impl Im32 {
    /// Whether the process makes input method calls.
    pub fn joined(&self) -> bool { self.joined }

    fn engine(&self) -> bool { self.said.as_ref().is_some_and(|s| s.0) }

    fn is_on(&self, i: Option<&Instance>) -> bool {
        i.and_then(|i| i.on).unwrap_or_else(|| self.said.as_ref().is_some_and(|s| s.0 && s.1))
    }

    fn want(&mut self, w: Want) { if self.wants.len() < MAX_WANTS { self.wants.push_back(w); } }

    pub fn take_wants(&mut self) -> VecDeque<Want> { std::mem::take(&mut self.wants) }

    fn new_instance(&mut self, i: Instance) -> Option<u32> {
        if self.instances.len() >= MAX_INSTANCES { return None; }
        loop {
            self.last = self.last.wrapping_add(1);
            if self.last != 0 && !self.instances.contains_key(&self.last) { break; }
        }
        self.instances.insert(self.last, i);
        Some(self.last)
    }

    /// Instance `id` is gone; a window that was given it has its default one
    /// again.
    fn remove_instance(&mut self, id: u32) {
        self.instances.remove(&id);
        self.windows.retain(|_, i| *i != Some(id));
    }

    /// The windows `gone` are destroyed.
    pub fn forget_windows(&mut self, gone: &[u32]) {
        for w in gone {
            self.windows.remove(w);
            if let Some(i) = self.frames.remove(w) { self.remove_instance(i); }
            self.undelivered.remove(w);
        }
        self.im_windows.retain(|_, w| !gone.contains(w));
        if gone.contains(&self.focus.0) { self.focus = (0, None); }
        self.completing.take_if(|w| gone.contains(w));
    }

    /// Queue `hmq` ends.
    pub fn drop_queue(&mut self, hmq: u32) {
        if let Some(i) = self.queues.remove(&hmq) { self.remove_instance(i); }
        self.per_queue.remove(&hmq);
        self.im_windows.remove(&hmq);
    }
}

impl WindowManager {
    /// The key of `hwnd`'s default instance: its queue's, or its frame's.
    fn im_default_of(&self, hwnd: u32) -> (bool, u32) {
        let hmq = self.get_window(hwnd).map_or(0, |w| w.hmq);
        if self.im32.per_queue.contains(&hmq) { (true, hmq) } else { (false, self.find_frame_for_hwnd(hwnd)) }
    }

    /// `hwnd`'s instance as far as it has been made: `None` for none by
    /// the program's wish.
    fn im_instance_at(&self, hwnd: u32) -> Option<Option<(u32, &Instance)>> {
        let id = match self.im32.windows.get(&hwnd) {
            Some(own) => (*own)?,
            None => match self.im_default_of(hwnd) {
                (true, q) => self.im32.queues.get(&q).copied().unwrap_or(0),
                (false, f) => self.im32.frames.get(&f).copied().unwrap_or(0),
            },
        };
        Some(self.im32.instances.get(&id).map(|i| (id, i)))
    }

    /// `hwnd`'s instance, its default one made if need be.
    fn im_instance_of(&mut self, hwnd: u32) -> Option<u32> {
        if let Some((id, _)) = self.im_instance_at(hwnd)? { return Some(id); }
        let (of_queue, key) = self.im_default_of(hwnd);
        let id = self.im32.new_instance(Instance::default())?;
        if of_queue { self.im32.queues.insert(key, id) } else { self.im32.frames.insert(key, id) };
        Some(id)
    }

    /// The window what is typed goes to: the focus window, a frame's client
    /// for the frame.
    fn im_target(&self) -> u32 {
        let h = self.composing_window();
        self.frame_to_client.get(&h).copied().unwrap_or(h)
    }

    /// The focus window's instance in a process that takes part.
    fn im_focused(&self) -> Option<Option<&Instance>> {
        if !self.im32.joined { return None; }
        let h = self.im_target();
        if h == 0 { return None; }
        self.im_instance_at(h).map(|i| i.map(|(_, i)| i))
    }

    /// Whether what an instance says of its place or its switch is about
    /// `hwnd`: a window of the program's own class, or one given its
    /// instance. A built-in control that only shares its frame's knows
    /// itself whether and where it takes text.
    fn im_own(&self, hwnd: u32) -> bool {
        self.im32.windows.contains_key(&hwnd) || self.get_window(hwnd).is_some_and(|w| !Self::is_builtin_class(&w.class_name))
    }

    /// Whether an input method may type into the focus window, as far as
    /// the program says (`None`: it says nothing): not without an
    /// instance or with one that is disabled; into one that shows no text
    /// cursor if it was given an instance, or its instance a place or a
    /// switch.
    pub fn im_takes_text(&self) -> Option<bool> {
        if !self.im32.joined { return None; }
        let h = self.im_target();
        let Some(i) = self.im_instance_at(h) else { return Some(false) };
        let i = i.map(|(_, i)| i);
        if i.is_some_and(|i| i.input_mode & IMI_IM_IME_DISABLE != 0) { return Some(false); }
        (self.im32.windows.contains_key(&h) || self.im_own(h) && i.is_some_and(|i| i.on == Some(true) || i.conversion_pos.is_some())).then_some(true)
    }

    /// Whether the program switched the input method for the focus window.
    pub fn im_switched(&self) -> Option<bool> { self.im_focused().flatten().and_then(|i| i.on) }

    /// Whether the focus window's instance has a conversion.
    pub fn im_composing(&self) -> bool { self.im_focused().flatten().is_some_and(|i| i.conversion.is_some()) }

    /// The program wants what is composed typed.
    fn im_complete(&mut self) {
        // One text, or a composition given up, is still to come for it.
        if self.im_ends_with_text() { self.im32.completing = Some(self.im32.focus.0); }
        self.im32.want(Want::Plain(InputWant::Complete));
    }

    /// Whether the text that comes next was asked for by the program.
    pub fn im_awaits_text(&self) -> bool { self.im32.completing.is_some() }

    /// The composition changed, or ended without a text: it waits its turn.
    pub fn im_composed(&mut self, what: Composed) {
        if what.text.is_empty() { self.im32.completing = None; }
        self.post_input(InputEvent::Compose { hwnd: 0, what: Box::new(what) });
    }

    /// `text` is the result of the composition, and waits its turn.
    pub fn im_result(&mut self, text: String) {
        let hwnd = self.im32.completing.take().unwrap_or(0);
        self.post_input(InputEvent::Result { hwnd, text });
    }

    /// Another desktop server is there, which composes nothing yet.
    pub fn im_new_server(&mut self) { self.im32.completing = None; }

    /// Whether text that comes now is the result of a composition, as far
    /// as the input before it goes, and not a character typed.
    pub fn im_ends_with_text(&self) -> bool {
        if !self.im32.joined { return false; }
        let last = self.input.iter().rev().find_map(|q| match &q.ev {
            InputEvent::Compose { what, .. } => Some(!what.text.is_empty()),
            InputEvent::Result { .. } => Some(false),
            _ => None,
        });
        last.unwrap_or_else(|| self.im_composing())
    }

    /// The composition default processing shows, for `gui/preedit.rs`.
    pub fn im_drawn(&self) -> Option<Composition> {
        let c = self.im_focused()??.conversion.as_ref().filter(|c| c.drawn)?;
        Some(Composition { hwnd: self.composing_window(), text: c.is.text.clone(), cursor: c.is.cursor, selected: c.is.selected })
    }

    /// The font the program chose for it.
    pub fn im_font(&self) -> Option<crate::gui::font::FontSpec> {
        self.im_focused()??.font.as_ref().map(|f| super::pm_fontdlg::choice_from_fattrs(f).spec())
    }

    /// Where the program wants the conversion, or for a window that shows
    /// no text cursor its bottom line: a desktop rectangle from the bottom.
    pub fn im_area(&self, line: i32, has_cursor: bool) -> Option<(i32, i32, i32, i32)> {
        let i = self.im_focused()?;
        let h = self.im_target();
        let (w, (x0, y0)) = (self.get_window(h)?, self.window_origin(h)?);
        let near = |x: i32, y: i32, cx: i32, cy: i32| bounded((x0.saturating_add(x), y0.saturating_add(y), cx.max(1), cy.max(1)));
        match i.and_then(|i| i.conversion_pos).filter(|_| self.im_own(h)) {
            Some([style, x, y, x1, y1, x2, y2]) if style & (CPS_FORCE | CPS_POINT | CPS_RECT) != 0 => {
                let (x, y, x1, y1, x2, y2) = (x as i32, y as i32, x1 as i32, y1 as i32, x2 as i32, y2 as i32);
                Some(if style & (CPS_FORCE | CPS_POINT) != 0 { near(x, y, w.cx.saturating_sub(x), line) }
                     // In a rectangle, its first line.
                     else { near(x1, y2.saturating_sub(line).max(y1), x2.saturating_sub(x1), line) })
            }
            _ if !has_cursor && self.im_takes_text() == Some(true) => Some(near(0, 0, w.cx, line)),
            _ => None,
        }
    }

    /// Whether messages sent to threads wait for queue `hmq`'s.
    pub fn has_sent(&self, hmq: u32) -> bool {
        self.get_mq(hmq).is_some_and(|q| !q.lock_or_recover().sent.is_empty())
    }

    /// Send `hwnd` a message of the input method, or do its default
    /// processing at once for a window without a procedure of the program.
    fn im_tell(&mut self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) {
        let Some((own, hmq)) = self.get_window(hwnd).map(|w| (w.pfn_wp != 0, w.hmq)) else { return };
        if !own || !self.queue_sent(hmq, SentMessage::message(None, hwnd, msg, mp1.into(), mp2.into())) {
            self.im_default(hwnd, msg, mp1, mp2);
        }
    }

    /// The focus moved: what was composed in the window it left is given
    /// up, and both windows hear of their instances.
    pub fn im_follow_focus(&mut self) {
        if !self.im32.joined { return; }
        let h = self.im_target();
        let now = (h, if h == 0 { None } else { self.im_instance_of(h) });
        if now == self.im32.focus { return; }
        let was = std::mem::replace(&mut self.im32.focus, now);
        let parts = IMR_IA_STATUS | IMR_IA_CONVERSION | IMR_IA_CANDIDATE;
        if let (old, Some(id)) = was && self.is_window(old) {
            self.im_set(old, id, Composed::default());
            self.im_tell(old, WM_IMEREQUEST, IMR_INSTANCEACTIVATE, parts);
        }
        if now.1.is_some() { self.im_tell(h, WM_IMEREQUEST, IMR_INSTANCEACTIVATE, 1 << 16 | parts); }
    }

    /// Instance `id`, `hwnd`'s, composes `next` now; the window is told
    /// what changed.
    fn im_set(&mut self, hwnd: u32, id: u32, next: Composed) {
        let Some(i) = self.im32.instances.get_mut(&id) else { return };
        let had = i.conversion.take();
        if had.is_none() && next.text.is_empty() { return; }
        let goes_on = !next.text.is_empty();
        let old = had.as_ref().and_then(|c| c.is.candidates.as_ref());
        let candidates = match (old, &next.candidates) {
            (None, None) => 0,
            (None, Some(_)) => IMR_CANDIDATE_SHOW,
            (Some(_), None) => IMR_CANDIDATE_HIDE,
            (Some(a), Some(b)) if a.texts != b.texts => IMR_CANDIDATE_CHANGE,
            // The desktop knows them by another number now.
            (Some(_), Some(_)) => IMR_CANDIDATE_SELECT,
        };
        if goes_on {
            i.conversion = Some(Conversion { is: next, drawn: had.as_ref().is_some_and(|c| c.drawn), listed: false });
        }
        if had.is_none() { self.im_tell(hwnd, WM_IMENOTIFY, IMN_STARTCONVERSION, 0); }
        self.im_tell(hwnd, WM_IMEREQUEST, IMR_CONVRESULT, IMR_CONV_CONVERSIONSTRING | IMR_CONV_CONVERSIONATTR
            | IMR_CONV_CONVERSIONCLAUSE | IMR_CONV_CURSORPOS | IMR_CONV_CURSORATTR | IMR_CONV_CHANGESTART);
        if candidates != 0 { self.im_tell(hwnd, WM_IMEREQUEST, IMR_CANDIDATE, candidates); }
        if !goes_on { self.im_tell(hwnd, WM_IMENOTIFY, IMN_ENDCONVERSION, 0); }
    }

    /// A composition (`Ok`) or a result (`Err`) at the head of the input
    /// queue, for window `hwnd`.
    pub(super) fn im_input(&mut self, hwnd: u32, what: Result<Composed, String>) {
        let id = self.im_instance_of(hwnd);
        match (what, id) {
            // The focus moved meanwhile.
            (Ok(_), _) if hwnd != self.im_target() => {}
            (Ok(c), Some(id)) => self.im_set(hwnd, id, c),
            (Ok(_), None) => {}
            (Err(text), None) => self.im_type(hwnd, &text),
            (Err(text), Some(id)) => {
                let Some(i) = self.im32.instances.get_mut(&id) else { return };
                let had = i.conversion.take();
                i.result.clone_from(&text);
                self.im32.undelivered.insert(hwnd, text);
                let mut changed = IMR_RESULT_RESULTSTRING | IMR_RESULT_RESULTATTR | IMR_RESULT_RESULTCLAUSE;
                if had.is_some() { changed |= IMR_CONV_CONVERSIONSTRING | IMR_CONV_CONVERSIONATTR | IMR_CONV_CONVERSIONCLAUSE | IMR_CONV_CURSORPOS; }
                self.im_tell(hwnd, WM_IMEREQUEST, IMR_CONVRESULT, changed);
                if let Some(had) = had {
                    if had.is.candidates.is_some() { self.im_tell(hwnd, WM_IMEREQUEST, IMR_CANDIDATE, IMR_CANDIDATE_HIDE); }
                    self.im_tell(hwnd, WM_IMENOTIFY, IMN_ENDCONVERSION, 0);
                }
            }
        }
    }

    /// `text` as `WM_CHAR` for `hwnd`, before all other input.
    fn im_type(&mut self, hwnd: u32, text: &str) {
        let here = hwnd == self.im_target();
        let cp = self.queue_codepage(hwnd).unwrap_or(0);
        let mut evs = Vec::new();
        for ch in text.chars().filter(|c| !c.is_control()) {
            if here { evs.push(InputEvent::Char(ch)); continue; }
            let messages = if cp == super::codepage::CP_UTF8 { super::pm_input::utf8_char_messages(ch) }
                           else { super::pm_input::char_message(ch, cp).into_iter().collect() };
            evs.extend(messages.into_iter().map(|(mp1, mp2)| InputEvent::Window { hwnd, msg: WM_CHAR, mp1, mp2 }));
        }
        let (time, pos) = (super::stubs::ms_count(), self.key_state.pointer.get());
        for ev in evs.into_iter().rev() {
            self.input_seq += 1;
            self.input.push_front(QueuedInput { ev, time, pos, seq: self.input_seq, ..QueuedInput::default() });
        }
    }

    /// The default processing of the input method's messages: whether it
    /// did something with it.
    fn im_default(&mut self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> bool {
        if msg != WM_IMEREQUEST { return false; }
        match mp1 {
            IMR_CONVRESULT => {
                if mp2 & IMR_RESULT_RESULTSTRING != 0 && let Some(text) = self.im32.undelivered.remove(&hwnd) {
                    self.im_type(hwnd, &text);
                }
                if let Some(id) = self.im_instance_of(hwnd) && let Some(c) = self.im32.instances.get_mut(&id).and_then(|i| i.conversion.as_mut()) {
                    c.drawn = true;
                }
                // The GUI thread draws it, or no more.
                self.mark_dirty(hwnd);
                true
            }
            IMR_CANDIDATE => {
                if mp2 & IMR_CANDIDATE_HIDE == 0 { self.im_list(hwnd, true); }
                true
            }
            _ => false,
        }
    }

    /// Have the desktop list the candidates of `hwnd`'s instance, or not:
    /// whether there are any.
    fn im_list(&mut self, hwnd: u32, show: bool) -> bool {
        let Some(id) = self.im_instance_of(hwnd) else { return false };
        let origin = self.window_origin(hwnd).unwrap_or_default();
        let Some(i) = self.im32.instances.get_mut(&id) else { return false };
        let near = i.candidate_pos.and_then(|p| candidate_place(p, origin));
        let Some(c) = &mut i.conversion else { return false };
        let Some(number) = c.is.candidates.as_ref().map(|o| o.number) else { return false };
        c.listed = show;
        self.im32.want(Want::List { number, show, near });
        self.wake_gui();
        true
    }

    /// Something changed that decides what the focus window takes.
    fn im_look(&mut self) {
        self.im32.want(Want::Plain(InputWant::Look));
        self.wake_gui();
    }

    /// What the server says of the input method.
    pub fn im_said(&mut self, engine: bool, on: bool, mode: String) {
        let said = Some((engine, on, mode));
        if self.im32.said == said { return; }
        self.im32.said = said;
        let h = self.im32.focus.0;
        if self.im32.focus.1.is_some() { self.im_tell(h, WM_IMEREQUEST, IMR_STATUS, IMR_STATUS_INPUTMODE | IMR_STATUS_STRING); }
    }

    /// The user switched the input method for `hwnd`, whose program had set
    /// it itself.
    pub fn im_switch(&mut self, hwnd: u32, on: bool) {
        let h = self.frame_to_client.get(&hwnd).copied().unwrap_or(hwnd);
        if !self.is_window(h) { return; }
        if let Some(id) = self.im_instance_of(h) && let Some(i) = self.im32.instances.get_mut(&id) {
            i.on = Some(on);
            self.im_tell(h, WM_IMEREQUEST, IMR_STATUS, IMR_STATUS_INPUTMODE | IMR_STATUS_STRING);
        }
    }

    /// The window that uses instance `id` and has the focus.
    fn im_focus_of(&self, id: u32) -> Option<u32> { (self.im32.focus.1 == Some(id)).then_some(self.im32.focus.0) }
}

/// A place a program gave, within what windows have: the desktop server
/// takes no others, and sums of them must not overflow.
fn bounded((x, y, w, h): (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let at = |v: i32| v.clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
    (at(x), at(y), at(w), at(h))
}

/// Where the candidates go for a `CANDIDATEPOS` of a window at `origin`: a
/// rectangle from the desktop's bottom they are listed beside.
fn candidate_place(p: [u32; CANDIDATEPOS_WORDS], origin: (i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let at = |x: u32, y: u32| (origin.0.saturating_add(x as i32), origin.1.saturating_add(y as i32));
    match p[1] {
        // The list's upper left corner.
        CPS_CANDIDATEPOS => { let (x, y) = at(p[2], p[3]); Some(bounded((x, y, 1, 0))) }
        CPS_EXCLUDE => {
            let ((x1, y1), (x2, y2)) = (at(p[4], p[5]), at(p[6], p[7]));
            Some(bounded((x1, y1, x2.saturating_sub(x1).max(1), y2.saturating_sub(y1).max(0))))
        }
        _ => None,
    }
}

/// `text` in code page `cp`, and where each character begins in it, its end
/// last.
fn encode(text: &str, cp: u32) -> (Vec<u8>, Vec<u32>) {
    let (mut out, mut starts) = (Vec::new(), vec![0]);
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        out.extend(cp_encode_counted(ch.encode_utf8(&mut buf), cp).0);
        starts.push(out.len() as u32);
    }
    (out, starts)
}

fn words(w: &[u32]) -> Vec<u8> { w.iter().flat_map(|w| w.to_le_bytes()).collect() }

fn with_nul(mut b: Vec<u8>) -> Vec<u8> { b.push(0); b }

/// What `ImGetConversionString(index)` gives of `c` in code page `cp`.
fn conversion_part(c: &Composed, index: u32, cp: u32) -> Option<Vec<u8>> {
    let (bytes, starts) = encode(&c.text, cp);
    let offset = |chars: usize| starts.get(chars).or(starts.last()).copied().unwrap_or(0);
    // The parts as characters from, to and kind.
    let mut parts = Vec::new();
    let mut at = 0usize;
    let whole = [(u16::MAX, crate::desktop::proto::PART_RAW)];
    for &(chars, kind) in if c.parts.is_empty() { &whole[..] } else { &c.parts } {
        let to = (at + usize::from(chars)).min(starts.len() - 1);
        if to > at { parts.push((at, to, kind)); }
        at = to;
    }
    Some(match index {
        IMR_CONV_CONVERSIONSTRING => with_nul(bytes),
        IMR_CONV_CONVERSIONATTR => {
            let mut attrs = vec![CP_ATTR_INPUT; bytes.len()];
            for (from, to, kind) in parts {
                let attr = match kind { PART_SELECTED => CP_ATTR_TARGET_CONVERTED, PART_CONVERTED => CP_ATTR_CONVERTED, _ => CP_ATTR_INPUT };
                attrs[offset(from) as usize..offset(to) as usize].fill(attr);
            }
            attrs
        }
        IMR_CONV_CONVERSIONCLAUSE => clauses(parts.iter().map(|p| offset(p.1))),
        IMR_CONV_CURSORPOS => words(&[offset(c.cursor)]),
        IMR_CONV_CURSORATTR => words(&[if c.selected > 0 { CP_CURSORATTR_INVISIBLE } else { CP_CURSORATTR_INSERT }]),
        IMR_CONV_CHANGESTART => words(&[0]),
        // An engine says nothing of what a composition was typed as.
        IMR_CONV_READINGSTRING => vec![0],
        IMR_CONV_READINGATTR | IMR_CONV_READINGCLAUSE => Vec::new(),
        _ => return None,
    })
}

/// Clause information: 0, then each clause's end.
fn clauses(ends: impl Iterator<Item = u32>) -> Vec<u8> { words(&std::iter::once(0).chain(ends).collect::<Vec<_>>()) }

fn result_part(text: &str, index: u32, cp: u32) -> Option<Vec<u8>> {
    let bytes = encode(text, cp).0;
    Some(match index {
        IMR_RESULT_RESULTSTRING => with_nul(bytes),
        IMR_RESULT_RESULTATTR => vec![CP_ATTR_CONVERTED; bytes.len()],
        IMR_RESULT_RESULTCLAUSE => clauses(std::iter::once(bytes.len() as u32)),
        IMR_RESULT_READINGSTRING => vec![0],
        IMR_RESULT_READINGATTR | IMR_RESULT_READINGCLAUSE => Vec::new(),
        _ => return None,
    })
}

/// A `CANDIDATELISTHEADER` with its offsets and strings.
fn candidate_list(c: &Candidates, cp: u32) -> Vec<u8> {
    let mut at = LIST_HEADER + c.texts.len() * 4;
    let (mut offsets, mut strings) = (Vec::new(), Vec::new());
    for t in &c.texts {
        let s = with_nul(encode(t, cp).0);
        offsets.push(at as u32);
        at += s.len();
        strings.extend(s);
    }
    let (selected, page) = (usize::from(c.selected), usize::from(c.page.max(1)));
    let mut out = words(&[at as u32, 0, c.texts.len() as u32, selected as u32, (selected / page * page) as u32, page as u32, 0, 0]);
    out.extend(words(&offsets));
    out.extend(strings);
    out
}

/// The `IMEINFOHEADER` of the one input method.
fn ime_info() -> Vec<u8> {
    let (name, description) = (IME_NAME.as_bytes(), IME_DESCRIPTION.as_bytes());
    let pages_at = INFO_HEADER;
    let text_at = pages_at + 4;
    let size = text_at + description.len() + 1;
    let mut out = words(&[size as u32]);
    out.extend(name);
    out.resize(4 + IMENAMESIZE, 0);
    out.extend(words(&[1, pages_at as u32, description.len() as u32, text_at as u32, 0, super::codepage::CP_UTF8]));
    out.extend(description);
    out.push(0);
    out
}

type Done = Result<(), u32>;

fn rc(r: Done) -> u32 { r.err().unwrap_or(0) }

impl super::Loader {
    /// The process makes an input method call. The first waits until the
    /// desktop says whether there is an input method, for a moment.
    fn im_join(&self) {
        if std::mem::replace(&mut self.shared.window_mgr.lock_or_recover().im32.joined, true) { return; }
        let Some(link) = self.shared.desktop_link.get() else { return };
        if !link.send(&ClientMsg::InputMethod(InputWant::Join), None) { return; }
        let until = Instant::now() + JOIN_WAIT;
        while Instant::now() < until && !self.stop_or_restart() && self.shared.window_mgr.lock_or_recover().im32.said.is_none() {
            std::thread::sleep(JOIN_POLL);
        }
    }

    /// The code page of thread `tid`'s message queue, else the process's.
    fn im_codepage(&self, tid: u32) -> u32 {
        let wm = self.shared.window_mgr.lock_or_recover();
        wm.thread_queue(tid).and_then(|q| wm.get_mq(q)).map(|q| q.lock_or_recover().codepage).filter(|&cp| cp != 0)
            .unwrap_or_else(|| self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// `f` on instance `himi`.
    fn im_with<R>(&self, himi: u32, f: impl FnOnce(&mut Instance) -> R) -> Result<R, u32> {
        self.im_join();
        self.shared.window_mgr.lock_or_recover().im32.instances.get_mut(&himi).map(f).ok_or(ERROR_INVALID_HANDLE)
    }

    fn im_words<const N: usize>(&self, p: GuestPtr) -> Result<[u32; N], u32> {
        let b = self.read_bytes_at(p, N * 4).ok_or(ERROR_INVALID_PARAMETER)?;
        let mut w = [0u32; N];
        for (w, b) in w.iter_mut().zip(b.as_chunks::<4>().0) { *w = u32::from_le_bytes(*b); }
        Ok(w)
    }

    fn im_put(&self, p: GuestPtr, data: &[u8]) -> Done { self.write_bytes_at(p, data).ok_or(ERROR_INVALID_PARAMETER) }

    /// Give `data` in the program's buffer, whose length is at `len`: 0
    /// there asks for the size alone.
    fn im_give(&self, buf: GuestPtr, len: GuestPtr, data: &[u8]) -> Done {
        let room = self.read_at::<u32>(len).ok_or(ERROR_INVALID_PARAMETER)?;
        if room != 0 && room as usize >= data.len() { self.im_put(buf, data)?; }
        self.im_put(len, &(data.len() as u32).to_le_bytes())?;
        if room != 0 && (room as usize) < data.len() { Err(ERROR_BUFFER_OVERFLOW) } else { Ok(()) }
    }

    /// `WrpSetWindowInputType(hwnd, type)` (WARPINE.53): what a window takes.
    pub(super) fn wrp_set_window_input_type(&self, hwnd: u32, kind: u32) -> u32 {
        let said = match kind {
            WRP_INPUT_DEFAULT => None,
            WRP_INPUT_NONE => Some(None),
            WRP_INPUT_TEXT => Some(Some(InputType::Text)),
            WRP_INPUT_PASSWORD => Some(Some(InputType::Password)),
            WRP_INPUT_DIGITS => Some(Some(InputType::Digits)),
            WRP_INPUT_KEYS => Some(Some(InputType::Raw)),
            WRP_INPUT_ADDRESS => Some(Some(InputType::Address)),
            _ => return ERROR_INVALID_PARAMETER,
        };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(w) = wm.get_window_mut(hwnd) else { return ERROR_INVALID_HANDLE };
        if std::mem::replace(&mut w.input_type, said) != said { wm.im_look(); }
        NO_ERROR
    }

    /// An input method call, but those of windows (`im_window_call`).
    /// `a`: its arguments as they came, pointers below 4 GB.
    pub(super) fn im_call(&self, tid: u32, ordinal: u32, a: [u32; 10]) -> u32 {
        let p = |k: usize| GuestPtr::narrow(a[k]);
        self.im_join();
        rc(match ordinal {
            101 => self.im_associate(a[0], a[1], p(2)),
            102 => self.im_create(p(0)),
            103 => self.im_destroy(a[0]),
            104 => self.im_window(a[0]).and_then(|()| {
                let id = self.shared.window_mgr.lock_or_recover().im_instance_of(a[0]).unwrap_or(0);
                self.im_put(p(1), &id.to_le_bytes())
            }),
            105 => self.im_default_window(a[0], p(1)),
            // One instance is as good after its release as before.
            106 => self.im_window(a[0]).and_then(|()| self.im_with(a[1], |_| ())),
            108 => self.im_with(a[0], |_| ()).and_then(|()| self.im_put(p(1), &[0; 4])),
            113 => self.im_candidates(tid, a[0], a[1], p(2), p(3)),
            114 => self.im_get_words(a[0], p(1), |i| i.candidate_pos.unwrap_or_default().to_vec()),
            115 => self.im_words(p(1)).and_then(|w| self.im_set_candidate_pos(a[0], w)),
            116 => self.im_font_of(a[0], p(1)),
            117 => self.im_set_font(a[0], p(1)),
            118 => {
                let cp = self.im_codepage(tid);
                self.im_with(a[0], |i| conversion_part(i.conversion.as_ref().map_or(&Composed::default(), |c| &c.is), a[1], cp))
                    .and_then(|d| self.im_give(p(2), p(3), &d.ok_or(ERROR_INVALID_PARAMETER)?))
            }
            120 => self.im_get_words(a[0], p(1), |i| i.conversion_pos.unwrap_or_default().to_vec()),
            121 => self.im_words(p(1)).and_then(|w| self.im_set_conversion_pos(a[0], w)),
            122 => {
                let cp = self.im_codepage(tid);
                self.im_with(a[0], |i| result_part(&i.result, a[1], cp)).and_then(|d| self.im_give(p(2), p(3), &d.ok_or(ERROR_INVALID_PARAMETER)?))
            }
            123 => self.im_with(a[0], |_| ()).and_then(|()| match a[1] {
                // Warpine's engines have no messages: level IM_ERRLEVEL_NONE,
                // which comes in the length's place.
                IMR_INFOMSG_ERRLEVEL | IMR_INFOMSG_ERRINDEX => self.im_put(p(3), &[0; 4]),
                IMR_INFOMSG_ERRSTR | IMR_INFOMSG_ERRTITLE => self.im_give(p(2), p(3), &[0]),
                IMR_INFOMSG_PRIVATE => self.im_give(p(2), p(3), &[]),
                _ => Err(ERROR_INVALID_PARAMETER),
            }),
            // The desktop's indicator shows the mode: it has no size here.
            124 => self.im_get_words(a[0], p(1), |i| i.status_pos.to_vec()).and_then(|()| self.im_put(p(2), &[0; 8])),
            125 => self.im_words(p(1)).and_then(|w| self.im_with(a[0], |i| i.status_pos = w)),
            127 => self.im_mode(a[0]).and_then(|[input, conversion]| {
                self.im_put(p(1), &input.to_le_bytes())?;
                self.im_put(p(2), &conversion.to_le_bytes())
            }),
            128 => self.im_set_mode(a[0], a[1], a[2]),
            129 => if a[0] == WARPINE_IME { self.im_give(p(1), p(2), &ime_info()) } else { Err(ERROR_INVALID_PARAMETER) },
            130 => self.im_with(a[0], |_| ()).and_then(|()| {
                let v = match a[1] {
                    QIP_PROPERTY => PRP_FORCEPOSITION,
                    QIP_INPUTMODE => IMI_IM_IME_ON | IMI_IM_IME_DISABLE,
                    QIP_SELECT => SLC_INPUTMODE | SLC_CONVERSIONMODE,
                    QIP_CONVERSIONMODE | QIP_UI | QIP_SETCONVSTR => 0,
                    _ => return Err(ERROR_INVALID_PARAMETER),
                };
                self.im_put(p(2), &v.to_le_bytes())
            }),
            131 => self.im_request(a[0], a[1], a[2], a[3]),
            132 => self.im_is_message(a[0], a[1], a[2], a[3], p(4)),
            135 => self.im_list_imes(p(1), p(2)),
            136 => self.im_mode(a[0]).and_then(|[input, _]| self.im_put(p(1), &(if input & IMI_IM_IME_ON != 0 && self.im_engine() { WARPINE_IME } else { 0 }).to_le_bytes())),
            137 => self.im_set_current(a[0], a[1], a[2]),
            138 => if (SLO_TOP..=SLO_ROTATE).contains(&a[1]) { self.im_is_ime(a[2]) } else { Err(ERROR_INVALID_PARAMETER) },
            139 => self.im_queue(a[0]).and_then(|()| {
                let per_queue = self.shared.window_mgr.lock_or_recover().im32.per_queue.contains(&a[0]);
                self.im_put(p(1), &(if per_queue { MQP_INSTANCE_PERMQ } else { MQP_INSTANCE_PERFRAME }).to_le_bytes())
            }),
            140 => self.im_queue(a[0]).and_then(|()| {
                let per_queue = &mut self.shared.window_mgr.lock_or_recover().im32.per_queue;
                match a[1] {
                    MQP_INSTANCE_PERFRAME => { per_queue.remove(&a[0]); }
                    MQP_INSTANCE_PERMQ => { per_queue.insert(a[0]); }
                    _ => return Err(ERROR_INVALID_PARAMETER),
                }
                Ok(())
            }),
            // Along the x axis, as in GPI, until the program says so.
            141 => self.im_get_words(a[0], p(1), |i| i.angle.unwrap_or([1, 0]).to_vec()),
            142 => self.im_get_words(a[0], p(1), |i| i.font_size.to_vec()),
            143 => self.im_words(p(1)).and_then(|w| self.im_set_angle(a[0], w)),
            144 => self.im_words(p(1)).and_then(|w| self.im_with(a[0], |i| i.font_size = w)),
            // The indicator is the desktop's, for all programs.
            145 => self.im_with(a[0], |_| ()),
            146 => {
                let name = self.string_cp_at(p(0), self.im_codepage(tid));
                if name.eq_ignore_ascii_case(IME_NAME) && self.im_engine() { self.im_put(p(1), &WARPINE_IME.to_le_bytes()) } else { Err(ERROR_INVALID_PARAMETER) }
            }
            147 => self.im_put(p(1), &(if self.im_engine() { WARPINE_IME } else { 0 }).to_le_bytes()),
            148 => self.im_is_ime(a[1]),
            149 => self.im_status_string(tid, a[0], a[1], p(2), p(3)),
            // What no engine offers: words to register, dialogs, private
            // calls, conversions of a program's own strings.
            _ => self.im_with(a[0], |_| ()).and(Err(ERROR_NOT_SUPPORTED)),
        })
    }

    fn im_engine(&self) -> bool { self.shared.window_mgr.lock_or_recover().im32.engine() }

    fn im_is_ime(&self, id: u32) -> Done { if id == WARPINE_IME && self.im_engine() { Ok(()) } else { Err(ERROR_INVALID_PARAMETER) } }

    fn im_window(&self, hwnd: u32) -> Done {
        if self.shared.window_mgr.lock_or_recover().is_window(hwnd) { Ok(()) } else { Err(ERROR_INVALID_HANDLE) }
    }

    fn im_queue(&self, hmq: u32) -> Done {
        if self.shared.window_mgr.lock_or_recover().get_mq(hmq).is_some() { Ok(()) } else { Err(ERROR_INVALID_HANDLE) }
    }

    fn im_get_words(&self, himi: u32, p: GuestPtr, f: impl FnOnce(&Instance) -> Vec<u32>) -> Done {
        let w = self.im_with(himi, |i| f(i))?;
        self.im_put(p, &words(&w))
    }

    fn im_associate(&self, hwnd: u32, himi: u32, prev: GuestPtr) -> Done {
        self.im_window(hwnd)?;
        if himi != 0 { self.im_with(himi, |_| ())?; }
        if !self.place_ok_at(prev, 4) { return Err(ERROR_INVALID_PARAMETER); }
        let was = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let was = wm.im_instance_of(hwnd);
            let now = (himi != 0).then_some(himi);
            // Back to its default one: as before the first association.
            let default = match wm.im_default_of(hwnd) { (true, q) => wm.im32.queues.get(&q), (false, f) => wm.im32.frames.get(&f) }.copied();
            if now.is_some() && now == default { wm.im32.windows.remove(&hwnd); } else { wm.im32.windows.insert(hwnd, now); }
            wm.im_follow_focus();
            wm.im_look();
            was
        };
        self.write_out_at(prev, was.unwrap_or(0));
        Ok(())
    }

    fn im_create(&self, out: GuestPtr) -> Done {
        if !self.output_ok_at(out, 4) { return Err(ERROR_INVALID_PARAMETER); }
        let id = self.shared.window_mgr.lock_or_recover().im32.new_instance(Instance { created: true, ..Default::default() })
            .ok_or(ERROR_NOT_ENOUGH_MEMORY)?;
        self.im_put(out, &id.to_le_bytes())
    }

    fn im_destroy(&self, himi: u32) -> Done {
        if !self.im_with(himi, |i| i.created)? { return Err(ERROR_INVALID_PARAMETER); }
        let mut wm = self.shared.window_mgr.lock_or_recover();
        // Windows that have it still get their default one again.
        wm.im32.windows.retain(|_, i| *i != Some(himi));
        wm.im_follow_focus();
        wm.im32.instances.remove(&himi);
        wm.im_look();
        Ok(())
    }

    fn im_default_window(&self, hwnd: u32, out: GuestPtr) -> Done {
        self.im_window(hwnd)?;
        if !self.output_ok_at(out, 4) { return Err(ERROR_INVALID_PARAMETER); }
        let im = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.get_window(hwnd).map_or(0, |w| w.hmq);
            match wm.im32.im_windows.get(&hmq) {
                Some(&w) => w,
                None => {
                    let w = wm.create_window(IM_WINDOW_CLASS.to_string(), HWND_OBJECT, hmq);
                    wm.im32.im_windows.insert(hmq, w);
                    w
                }
            }
        };
        self.im_put(out, &im.to_le_bytes())
    }

    fn im_mode(&self, himi: u32) -> Result<[u32; 2], u32> {
        self.im_join();
        let wm = self.shared.window_mgr.lock_or_recover();
        let i = wm.im32.instances.get(&himi).ok_or(ERROR_INVALID_HANDLE)?;
        Ok([i.input_mode | if wm.im32.is_on(Some(i)) { IMI_IM_IME_ON } else { 0 }, i.conversion_mode])
    }

    fn im_set_mode(&self, himi: u32, input: u32, conversion: u32) -> Done {
        let was = self.im_mode(himi)?;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(i) = wm.im32.instances.get_mut(&himi) else { return Err(ERROR_INVALID_HANDLE) };
        (i.input_mode, i.conversion_mode) = (input & !IMI_IM_IME_ON, conversion);
        let changed = was[0] ^ input;
        // Left as the user has it unless the program changes it.
        if changed & IMI_IM_IME_ON != 0 { i.on = Some(input & IMI_IM_IME_ON != 0); }
        if changed & (IMI_IM_IME_ON | IMI_IM_IME_DISABLE) != 0 {
            // What is composed there is typed, as when the user switches.
            if i.conversion.is_some() { wm.im_complete(); }
            wm.im_look();
        }
        if changed != 0 && let Some(h) = wm.im_focus_of(himi) { wm.im_tell(h, WM_IMEREQUEST, IMR_STATUS, IMR_STATUS_INPUTMODE); }
        Ok(())
    }

    fn im_set_current(&self, himi: u32, action: u32, id: u32) -> Done {
        let on = match action {
            SCI_NOIME => false,
            SCI_NEXT | SCI_PREVIOUS => { self.im_is_ime(WARPINE_IME)?; true }
            SCI_SETBYID => { self.im_is_ime(id)?; true }
            _ => return Err(ERROR_INVALID_PARAMETER),
        };
        let [input, conversion] = self.im_mode(himi)?;
        self.im_set_mode(himi, input & !IMI_IM_IME_ON | if on { IMI_IM_IME_ON } else { 0 }, conversion)
    }

    fn im_set_conversion_pos(&self, himi: u32, w: [u32; CONVERSIONPOS_WORDS]) -> Done {
        if w[0] & !(CPS_FORCE | CPS_POINT | CPS_RECT) != 0 { return Err(ERROR_INVALID_PARAMETER); }
        self.im_with(himi, |i| i.conversion_pos = (w[0] != 0).then_some(w))?;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if let Some(h) = wm.im_focus_of(himi) { wm.mark_dirty(h); }
        Ok(())
    }

    fn im_set_candidate_pos(&self, himi: u32, w: [u32; CANDIDATEPOS_WORDS]) -> Done {
        // One list, so one place.
        if w[0] != 0 || w[1] & !(CPS_CANDIDATEPOS | CPS_EXCLUDE) != 0 { return Err(ERROR_INVALID_PARAMETER); }
        let listed = self.im_with(himi, |i| {
            i.candidate_pos = Some(w);
            i.conversion.as_ref().is_some_and(|c| c.listed)
        })?;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if listed && let Some(h) = wm.im_focus_of(himi) { wm.im_list(h, true); }
        Ok(())
    }

    fn im_font_of(&self, himi: u32, p: GuestPtr) -> Done {
        let f = self.im_with(himi, |i| i.font.clone())?;
        self.im_put(p, &f.unwrap_or_else(|| super::pm_fontdlg::fattrs_for(&super::pm_fontdlg::system_choice(), 0).to_vec()))
    }

    fn im_set_font(&self, himi: u32, p: GuestPtr) -> Done {
        let f = self.read_bytes_at(p, super::pm_fontdlg::FATTRS_SIZE).ok_or(ERROR_INVALID_PARAMETER)?;
        self.im_with(himi, |i| i.font = Some(f))
    }

    /// Text is composed along the x axis only.
    fn im_set_angle(&self, himi: u32, w: [u32; 2]) -> Done {
        if w[1] != 0 || (w[0] as i32) < 0 { return self.im_with(himi, |_| ()).and(Err(ERROR_NOT_SUPPORTED)); }
        self.im_with(himi, |i| i.angle = Some(w))
    }

    fn im_candidates(&self, tid: u32, himi: u32, index: u32, buf: GuestPtr, len: GuestPtr) -> Done {
        let c = self.im_with(himi, |i| i.conversion.as_ref().and_then(|c| c.is.candidates.clone()))?;
        match (index, c) {
            (IM_CANDIDATELISTS, c) => self.im_put(len, &u32::from(c.is_some()).to_le_bytes()),
            (0, Some(c)) => self.im_give(buf, len, &candidate_list(&c, self.im_codepage(tid))),
            _ => Err(ERROR_INVALID_PARAMETER),
        }
    }

    fn im_status_string(&self, tid: u32, himi: u32, index: u32, buf: GuestPtr, len: GuestPtr) -> Done {
        let on = self.im_mode(himi)?[0] & IMI_IM_IME_ON != 0;
        let mode = if on { self.shared.window_mgr.lock_or_recover().im32.said.as_ref().map(|s| s.2.clone()) } else { None }.unwrap_or_default();
        let bytes = encode(&mode, self.im_codepage(tid)).0;
        self.im_give(buf, len, &match index {
            IMR_STATUS_STRING => with_nul(bytes),
            IMR_STATUS_STRINGATTR => vec![0; bytes.len()],
            IMR_STATUS_CURSORPOS => words(&[bytes.len() as u32]),
            IMR_STATUS_CURSORATTR => words(&[CP_CURSORATTR_INVISIBLE]),
            _ => return Err(ERROR_INVALID_PARAMETER),
        })
    }

    fn im_list_imes(&self, out: GuestPtr, count: GuestPtr) -> Done {
        let room = self.read_at::<u32>(count).ok_or(ERROR_INVALID_PARAMETER)?;
        let there = u32::from(self.im_engine());
        if room != 0 && there != 0 { self.im_put(out, &WARPINE_IME.to_le_bytes())?; }
        self.im_put(count, &there.to_le_bytes())
    }

    fn im_request(&self, himi: u32, action: u32, index: u32, value: u32) -> Done {
        let candidates = self.im_with(himi, |i| i.conversion.as_ref().map(|c| c.is.candidates.as_ref().map(|c| (c.number, c.texts.len()))))?;
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let want = match (action, index) {
            (REQ_CONVERSIONSTRING, CNV_CANCEL) => InputWant::Cancel,
            (REQ_CONVERSIONSTRING, CNV_COMPLETE) => InputWant::Complete,
            (REQ_SELECTCANDIDATE, 0) => match (candidates.flatten(), u16::try_from(value)) {
                (Some((number, n)), Ok(index)) if usize::from(index) < n => InputWant::Choose { number, index },
                _ => return Err(ERROR_INVALID_PARAMETER),
            },
            (REQ_HIDECANDIDATE | REQ_SHOWCANDIDATE, 0) => {
                let shown = wm.im_focus_of(himi).is_some_and(|h| wm.im_list(h, action == REQ_SHOWCANDIDATE));
                return if shown { Ok(()) } else { Err(ERROR_INVALID_PARAMETER) };
            }
            _ => return Err(ERROR_NOT_SUPPORTED),
        };
        // The host's own input method takes no such word.
        if !wm.im32.engine() { return Err(ERROR_NOT_SUPPORTED); }
        if candidates.is_none() { return Err(ERROR_INVALID_PARAMETER); }
        if want == InputWant::Complete { wm.im_complete(); } else { wm.im32.want(Want::Plain(want)); }
        wm.wake_gui();
        Ok(())
    }

    fn im_is_message(&self, im: u32, msg: u32, mp1: u32, mp2: u32, out: GuestPtr) -> Done {
        self.im_window(im)?;
        if !self.output_ok_at(out, 4) { return Err(ERROR_INVALID_PARAMETER); }
        let ours = matches!(msg, WM_IMEREQUEST | WM_IMENOTIFY);
        if ours { self.im_message(im, msg, mp1, mp2); }
        self.im_put(out, &u32::from(ours).to_le_bytes())
    }

    /// A message of the input method where default processing gets it:
    /// `hwnd` the window it was for, or an IM window, which stands for the
    /// window with the focus. `None` for another message.
    pub(super) fn im_message(&self, hwnd: u32, msg: u32, mp1: u32, mp2: u32) -> Option<u32> {
        if !(WM_IMECONTROL..=WM_IMENOTIFY).contains(&msg) { return None; }
        let (target, himi) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            if !wm.im32.joined { return None; }
            let target = if wm.im32.im_windows.values().any(|&w| w == hwnd) { wm.im_target() } else { hwnd };
            if msg != WM_IMECONTROL { return Some(wm.im_default(target, msg, mp1, mp2).into()); }
            (target, wm.im_instance_of(target))
        };
        // WM_IMECONTROL is for an IM window alone.
        if target == hwnd { return None; }
        let Some(himi) = himi else { return Some(ERROR_INVALID_HANDLE) };
        let p = super::we_exec::message_pointer(2, mp2);
        Some(rc(match mp1 {
            IMC_HIDESTATUSWINDOW | IMC_SHOWSTATUSWINDOW => Ok(()),
            IMC_QUERYCANDIDATEPOS => self.im_get_words(himi, p, |i| i.candidate_pos.unwrap_or_default().to_vec()),
            IMC_QUERYCONVERSIONANGLE => self.im_get_words(himi, p, |i| i.angle.unwrap_or([1, 0]).to_vec()),
            IMC_QUERYCONVERSIONFONT => self.im_font_of(himi, p),
            IMC_QUERYCONVERSIONFONTSIZE => self.im_get_words(himi, p, |i| i.font_size.to_vec()),
            IMC_QUERYCONVERSIONWINDOWPOS => self.im_get_words(himi, p, |i| i.conversion_pos.unwrap_or_default().to_vec()),
            IMC_QUERYIMMODE => self.im_mode(himi).and_then(|m| self.im_put(p, &words(&m))),
            IMC_QUERYSTATUSWINDOWPOS => self.im_get_words(himi, p, |i| i.status_pos.to_vec()),
            IMC_QUERYSTATUSWINDOWSIZE => self.im_put(p, &[0; 8]),
            IMC_SETCANDIDATEPOS => self.im_words(p).and_then(|w| self.im_set_candidate_pos(himi, w)),
            IMC_SETCONVERSIONANGLE => self.im_words(p).and_then(|w| self.im_set_angle(himi, w)),
            IMC_SETCONVERSIONFONT => self.im_set_font(himi, p),
            IMC_SETCONVERSIONFONTSIZE => self.im_words(p).and_then(|w| self.im_with(himi, |i| i.font_size = w)),
            IMC_SETCONVERSIONWINDOWPOS => self.im_words(p).and_then(|w| self.im_set_conversion_pos(himi, w)),
            IMC_SETIMMODE => self.im_words(p).and_then(|[input, conversion]| self.im_set_mode(himi, input, conversion)),
            IMC_SETSTATUSWINDOWPOS => self.im_words(p).and_then(|w| self.im_with(himi, |i| i.status_pos = w)),
            _ => Err(ERROR_INVALID_PARAMETER),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::Loader;
    use super::super::pm_remote::SentKind;

    const CP_UTF8: u32 = super::super::codepage::CP_UTF8;
    const OUT: u32 = 0x3000;
    const LEN: u32 = 0x3800;

    /// 日本 converted and selected behind a raw "x", two candidates.
    fn composed() -> Composed {
        Composed { text: "x日本".into(), cursor: 1, selected: 2, parts: vec![(1, 0), (2, PART_SELECTED)],
                   candidates: Some(Candidates { number: 7, texts: vec!["日本".into(), "二".into()], selected: 1, page: 9 }) }
    }

    fn u32s(b: &[u8]) -> Vec<u32> { b.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect() }

    #[test]
    fn a_conversion_is_told_in_the_codepages_bytes() {
        let c = composed();
        let part = |index, cp| conversion_part(&c, index, cp).unwrap();
        assert_eq!(part(IMR_CONV_CONVERSIONSTRING, CP_UTF8), "x日本\0".as_bytes());
        assert_eq!(part(IMR_CONV_CONVERSIONSTRING, 932), b"x\x93\xFA\x96\x7B\0");
        assert_eq!(part(IMR_CONV_CONVERSIONATTR, 932), [0, 1, 1, 1, 1], "an attribute a byte, none for the end");
        assert_eq!(u32s(&part(IMR_CONV_CONVERSIONCLAUSE, 932)), [0, 1, 5]);
        assert_eq!(u32s(&part(IMR_CONV_CONVERSIONCLAUSE, CP_UTF8)), [0, 1, 7]);
        assert_eq!(u32s(&part(IMR_CONV_CURSORPOS, CP_UTF8)), [1]);
        assert_eq!(part(IMR_CONV_READINGSTRING, 932), [0]);
        assert_eq!(conversion_part(&c, IMR_RESULT_RESULTSTRING, 932), None);
        // No parts said: one raw clause. Parts past the text end with it.
        let raw = Composed { text: "ab".into(), cursor: 9, ..Default::default() };
        assert_eq!(u32s(&conversion_part(&raw, IMR_CONV_CONVERSIONCLAUSE, 850).unwrap()), [0, 2]);
        assert_eq!(u32s(&conversion_part(&raw, IMR_CONV_CURSORPOS, 850).unwrap()), [2]);
        let more = Composed { parts: vec![(1, PART_CONVERTED), (900, PART_SELECTED), (3, 0)], ..raw };
        assert_eq!(conversion_part(&more, IMR_CONV_CONVERSIONATTR, 850).unwrap(), [CP_ATTR_CONVERTED, CP_ATTR_TARGET_CONVERTED]);
        assert_eq!(u32s(&conversion_part(&more, IMR_CONV_CONVERSIONCLAUSE, 850).unwrap()), [0, 1, 2]);
        // Nothing at all.
        let none = Composed::default();
        assert_eq!(conversion_part(&none, IMR_CONV_CONVERSIONSTRING, 932).unwrap(), [0]);
        assert_eq!(u32s(&conversion_part(&none, IMR_CONV_CONVERSIONCLAUSE, 932).unwrap()), [0]);
        assert_eq!(u32s(&result_part("日", IMR_RESULT_RESULTCLAUSE, 932).unwrap()), [0, 2]);
    }

    #[test]
    fn a_candidate_list_and_the_information_find_their_strings() {
        let c = Candidates { number: 1, texts: (0..12).map(|i| format!("c{i}")).collect(), selected: 10, page: 9 };
        let list = candidate_list(&c, 850);
        let w = u32s(&list);
        assert_eq!(w[..8], [list.len() as u32, 0, 12, 10, 9, 9, 0, 0], "the second page");
        let string = |at: u32| list[at as usize..].split(|&b| b == 0).next().unwrap().to_vec();
        assert_eq!((string(w[8]), string(w[19])), (b"c0".to_vec(), b"c11".to_vec()));
        let info = ime_info();
        let w = u32s(&info[36..60]);
        assert_eq!((u32s(&info)[0] as usize, &info[4..12]), (info.len(), &b"WARPINE\0"[..]));
        assert_eq!((w[1], w[5]), (56, CP_UTF8));
        assert_eq!(&info[w[3] as usize..][..w[2] as usize], IME_DESCRIPTION.as_bytes());
    }

    /// A program with a frame, a client and a window beside it, all with a
    /// procedure; the client has the focus.
    fn program() -> (Loader, u32, [u32; 3]) {
        let l = Loader::new_mock();
        l.shared.active_codepage.store(CP_UTF8, std::sync::atomic::Ordering::Relaxed);
        let (hmq, w) = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let q = wm.create_mq(CP_UTF8);
            let frame = wm.create_window("App".into(), 0, q);
            let client = wm.create_window("App".into(), frame, q);
            let other = wm.create_window("App".into(), client, q);
            wm.frame_to_client.insert(frame, client);
            for w in [client, other] { (wm.get_window_mut(w).unwrap().pfn_wp, wm.get_window_mut(w).unwrap().visible) = (0x1000, true); }
            wm.start_active(frame);
            wm.start_focus(client);
            (q, [frame, client, other])
        };
        (l, hmq, w)
    }

    fn call(l: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        let mut a = [0; 10];
        a[..args.len()].copy_from_slice(args);
        l.im_call(1, ordinal, a)
    }

    /// The messages sent to the program so far.
    fn sent(l: &Loader, hmq: u32) -> Vec<(u32, u32, u32, u32)> {
        let wm = l.shared.window_mgr.lock_or_recover();
        let mq = wm.get_mq(hmq).unwrap();
        std::mem::take(&mut mq.lock_or_recover().sent).into_iter().map(|m| match m.kind {
            SentKind::Message { msg, mp1, mp2 } => (m.hwnd, msg, mp1 as u32, mp2 as u32),
            _ => panic!("no message"),
        }).collect()
    }

    fn instance(l: &Loader, hwnd: u32) -> u32 {
        assert_eq!(call(l, 104, &[hwnd, OUT]), 0);
        l.guest_read(OUT).unwrap()
    }

    /// The windows have heard of their instances.
    fn settle(l: &Loader, hmq: u32) {
        l.shared.window_mgr.lock_or_recover().im_follow_focus();
        sent(l, hmq);
    }

    /// What is typed is posted and read.
    fn comes(l: &Loader, hmq: u32, ev: InputEvent) -> Option<(u32, u32, u32)> {
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.post_input(ev);
        wm.next_queued(hmq, true, |_, _| true).map(|m| (m.hwnd, m.msg, m.mp2))
    }
    fn compose(c: Composed) -> InputEvent { InputEvent::Compose { hwnd: 0, what: Box::new(c) } }

    /// A program that makes no input method call is told nothing.
    #[test]
    fn a_program_that_does_not_ask_is_not_part_of_it() {
        let (l, hmq, [_, client, _]) = program();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.im_follow_focus();
            wm.im_said(true, true, "A".into());
            assert!(!wm.im32.joined() && !wm.im_ends_with_text() && wm.im_takes_text().is_none());
        }
        assert_eq!(sent(&l, hmq), []);
        assert_eq!(l.im_message(client, WM_IMEREQUEST, IMR_CONVRESULT, 0), None);
    }

    /// The window hears of the composition and its result before any other
    /// input, and default processing turns the result into WM_CHAR.
    #[test]
    fn a_composition_is_sent_to_the_window_and_its_result_typed_by_default() {
        let (l, hmq, [_, client, _]) = program();
        let himi = instance(&l, client);
        assert_eq!(comes(&l, hmq, InputEvent::Key { mp1: 1, mp2: 2 }), None, "it is told of its instance first");
        assert_eq!(sent(&l, hmq), [(client, WM_IMEREQUEST, IMR_INSTANCEACTIVATE, 0x1_0007)]);
        assert_eq!(l.shared.window_mgr.lock_or_recover().next_queued(hmq, true, |_, _| true).map(|m| m.msg), Some(WM_CHAR));

        assert_eq!(comes(&l, hmq, compose(composed())), None);
        let told = sent(&l, hmq);
        assert_eq!(told[0], (client, WM_IMENOTIFY, IMN_STARTCONVERSION, 0));
        assert!(matches!(told[1], (_, WM_IMEREQUEST, IMR_CONVRESULT, what) if what & IMR_CONV_CONVERSIONSTRING != 0 && what & IMR_RESULT_RESULTSTRING == 0));
        assert_eq!(told[2..], [(client, WM_IMEREQUEST, IMR_CANDIDATE, IMR_CANDIDATE_SHOW)]);
        // Nothing shows it until default processing does.
        assert!(l.shared.window_mgr.lock_or_recover().im_drawn().is_none());
        for &(w, msg, mp1, mp2) in &told { l.im_message(w, msg, mp1, mp2); }
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.im_drawn().map(|c| c.text), Some("x日本".into()));
            assert_eq!(wm.im32.take_wants(), [Want::List { number: 7, show: true, near: None }]);
            assert!(wm.im_ends_with_text());
        }
        l.guest_write::<u32>(LEN, 3).unwrap();
        assert_eq!(call(&l, 118, &[himi, IMR_CONV_CONVERSIONSTRING, OUT, LEN]), ERROR_BUFFER_OVERFLOW);
        assert_eq!(l.guest_read::<u32>(LEN), Some(8), "the size it needs");
        assert_eq!(call(&l, 118, &[himi, IMR_CONV_CONVERSIONSTRING, OUT, LEN]), 0);
        assert_eq!(l.guest_read_bytes(OUT, 8).unwrap(), "x日本\0".as_bytes());

        // The result: the messages first, then its characters, before the key typed behind it.
        l.shared.window_mgr.lock_or_recover().post_input(InputEvent::Result { hwnd: 0, text: "é".into() });
        assert_eq!(comes(&l, hmq, InputEvent::Key { mp1: 1, mp2: 9 }), None);
        let told = sent(&l, hmq);
        assert_eq!(told.iter().map(|m| (m.1, m.2)).collect::<Vec<_>>(),
                   [(WM_IMEREQUEST, IMR_CONVRESULT), (WM_IMEREQUEST, IMR_CANDIDATE), (WM_IMENOTIFY, IMN_ENDCONVERSION)]);
        for &(w, msg, mp1, mp2) in &told { l.im_message(w, msg, mp1, mp2); }
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.im_drawn().is_none() && !wm.im_ends_with_text());
        let chars: Vec<u32> = std::iter::from_fn(|| wm.next_queued(hmq, true, |_, _| true)).map(|m| m.mp2).collect();
        assert_eq!(chars, [0xC3, 0xA9, 9]);
    }

    /// A window that keeps the messages to itself takes the result by
    /// ImGetResultString; no WM_CHAR comes.
    #[test]
    fn a_result_a_program_takes_is_not_typed() {
        let (l, hmq, [_, client, _]) = program();
        let himi = instance(&l, client);
        comes(&l, hmq, compose(composed()));
        assert_eq!(sent(&l, hmq).len(), 1, "its instance alone, first");
        comes(&l, hmq, InputEvent::Result { hwnd: 0, text: "日".into() });
        assert_eq!(sent(&l, hmq).len(), 3, "the composition alone, then");
        l.shared.window_mgr.lock_or_recover().next_queued(hmq, true, |_, _| true);
        assert_eq!(sent(&l, hmq).len(), 3, "and the result");
        l.guest_write::<u32>(LEN, 0).unwrap();
        assert_eq!((call(&l, 122, &[himi, IMR_RESULT_RESULTSTRING, 0, LEN]), l.guest_read::<u32>(LEN)), (0, Some(4)), "the size alone");
        assert_eq!(comes(&l, hmq, InputEvent::Key { mp1: 1, mp2: 9 }), Some((client, WM_CHAR, 9)));
    }

    /// A result whose message a program passes on late is still typed, once,
    /// into its window, whatever was composed meanwhile and wherever
    /// (review of round fifty-eight).
    #[test]
    fn a_result_waits_for_its_windows_default_processing() {
        let (l, hmq, [_, client, other]) = program();
        instance(&l, client);
        settle(&l, hmq);
        comes(&l, hmq, InputEvent::Result { hwnd: 0, text: "a".into() });
        sent(&l, hmq);
        l.shared.window_mgr.lock_or_recover().start_focus(other);
        settle(&l, hmq);
        comes(&l, hmq, compose(composed()));
        comes(&l, hmq, InputEvent::Result { hwnd: 0, text: "b".into() });
        sent(&l, hmq);
        l.shared.window_mgr.lock_or_recover().next_queued(hmq, true, |_, _| true);
        sent(&l, hmq);
        for w in [client, client, other] { l.im_message(w, WM_IMEREQUEST, IMR_CONVRESULT, IMR_RESULT_RESULTSTRING); }
        let mut wm = l.shared.window_mgr.lock_or_recover();
        let mut chars: Vec<_> = std::iter::from_fn(|| wm.next_queued(hmq, true, |_, _| true)).map(|m| (m.hwnd, m.mp2)).collect();
        chars.sort_unstable();
        assert_eq!(chars, [(client, u32::from(b'a')), (other, u32::from(b'b'))]);
    }

    /// What a program asks to have typed comes to the window it was composed
    /// in, though the program moves the focus at once; the text after it to
    /// the window with the focus (review of round fifty-eight).
    #[test]
    fn a_completed_composition_stays_its_windows() {
        let (l, hmq, [_, client, other]) = program();
        let himi = instance(&l, client);
        l.shared.window_mgr.lock_or_recover().im_said(true, true, String::new());
        settle(&l, hmq);
        let ask = || {
            l.shared.window_mgr.lock_or_recover().start_focus(client);
            settle(&l, hmq);
            comes(&l, hmq, compose(composed()));
            sent(&l, hmq);
            assert_eq!(call(&l, 131, &[himi, REQ_CONVERSIONSTRING, CNV_COMPLETE, 0]), 0);
            l.shared.window_mgr.lock_or_recover().start_focus(other);
            settle(&l, hmq);
        };
        ask();
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            assert!(wm.im_awaits_text());
            wm.im_result("é".into());
            assert!(!wm.im_awaits_text());
            wm.next_queued(hmq, true, |_, _| true);
        }
        let told = sent(&l, hmq);
        assert!(!told.is_empty() && told.iter().all(|m| m.0 == client), "{told:?}");
        // Given up instead, or by a server that is no more: nothing is due.
        ask();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.im_composed(Composed::default());
        assert!(!wm.im_awaits_text());
        drop(wm);
        ask();
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.im_new_server();
        assert!(!wm.im_awaits_text());
    }

    /// The instance of another frame, given to a window, goes with its frame
    /// (review of round fifty-eight).
    #[test]
    fn a_window_loses_an_instance_that_goes_with_its_frame() {
        let (l, hmq, [_, client, _]) = program();
        let own = instance(&l, client);
        let second = l.shared.window_mgr.lock_or_recover().create_window("App".into(), 0, hmq);
        let theirs = instance(&l, second);
        assert_eq!(call(&l, 101, &[client, theirs, OUT]), 0);
        settle(&l, hmq);
        l.shared.window_mgr.lock_or_recover().im32.forget_windows(&[second]);
        settle(&l, hmq);
        assert_eq!(instance(&l, client), own);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.im_follow_focus();
        assert_eq!(wm.im32.instances.len(), 1);
        drop(wm);
        assert_eq!(sent(&l, hmq), [], "and is told once");
    }

    /// A push button or an entry field that shares the client's instance
    /// takes what it takes by itself (review of round fifty-eight).
    #[test]
    fn a_built_in_control_is_not_what_its_frames_instance_says() {
        let (l, _, [_, client, other]) = program();
        let himi = instance(&l, client);
        l.guest_write_bytes(OUT, &words(&[CPS_POINT, 5, 6, 0, 0, 0, 0])).unwrap();
        assert_eq!(call(&l, 121, &[himi, OUT]), 0);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        assert!(wm.input_type() == Some(InputType::Text) && wm.im_area(20, true).is_some());
        wm.start_focus(other);
        wm.get_window_mut(other).unwrap().class_name = "WC_BUTTON".into();
        assert!(wm.input_type().is_none() && wm.im_area(20, false).is_none());
        wm.get_window_mut(other).unwrap().class_name = "WC_ENTRYFIELD".into();
        assert!(wm.input_type() == Some(InputType::Text) && wm.im_area(20, true).is_none(), "at its own cursor");
    }

    /// An engine's messages: none, a level in the length's place; and no
    /// input method is current where there is none (review of round
    /// fifty-eight).
    #[test]
    fn there_is_no_message_and_no_current_method_without_an_engine() {
        let (l, _, [_, client, _]) = program();
        let himi = instance(&l, client);
        l.guest_write::<u32>(LEN, 9).unwrap();
        assert_eq!((call(&l, 123, &[himi, IMR_INFOMSG_ERRLEVEL, 0, LEN]), l.guest_read::<u32>(LEN)), (0, Some(0)));
        assert_eq!((call(&l, 123, &[himi, IMR_INFOMSG_ERRSTR, 0, LEN]), l.guest_read::<u32>(LEN)), (0, Some(1)), "an empty string");
        assert_eq!(call(&l, 128, &[himi, IMI_IM_IME_ON, 0]), 0);
        assert_eq!((call(&l, 136, &[himi, OUT]), l.guest_read::<u32>(OUT)), (0, Some(0)));
    }

    #[test]
    fn windows_share_an_instance_until_they_are_given_one() {
        let (l, hmq, [frame, client, other]) = program();
        let default = instance(&l, client);
        assert!(default != 0 && instance(&l, frame) == default && instance(&l, other) == default);
        assert_eq!(call(&l, 103, &[default]), ERROR_INVALID_PARAMETER, "not the program's to destroy");
        assert_eq!(call(&l, 102, &[OUT]), 0);
        let own: u32 = l.guest_read(OUT).unwrap();
        assert_eq!(call(&l, 101, &[other, own, OUT]), 0);
        assert_eq!((l.guest_read::<u32>(OUT), instance(&l, other), instance(&l, client)), (Some(default), own, default));
        assert_eq!(call(&l, 101, &[other, 0x7777, OUT]), ERROR_INVALID_HANDLE);
        // None: no input method types there.
        assert_eq!((call(&l, 101, &[client, 0, OUT]), instance(&l, client)), (0, 0));
        {
            let wm = l.shared.window_mgr.lock_or_recover();
            assert_eq!((wm.im_takes_text(), wm.text_input_kind()), (Some(false), crate::desktop::proto::TextKind::Password));
        }
        assert_eq!((call(&l, 101, &[client, default, OUT]), l.guest_read::<u32>(OUT)), (0, Some(0)));
        assert_eq!(l.shared.window_mgr.lock_or_recover().im_takes_text(), None, "as it says itself again");
        assert_eq!((call(&l, 103, &[own]), instance(&l, other)), (0, default));
        assert_eq!(call(&l, 127, &[own, OUT, LEN]), ERROR_INVALID_HANDLE);
        // One a queue.
        assert_eq!(call(&l, 140, &[hmq, MQP_INSTANCE_PERMQ]), 0);
        assert_ne!(instance(&l, client), default);
        // Windows and queues that go take theirs with them.
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.im32.forget_windows(&[frame, client, other]);
        wm.im32.drop_queue(hmq);
        assert!(wm.im32.instances.is_empty() && wm.im32.windows.is_empty() && wm.im32.per_queue.is_empty());
    }

    /// Off until the program or the user says otherwise; its own switch is
    /// for its instance alone, and what is composed there is typed.
    #[test]
    fn a_program_switches_its_own_instance() {
        let (l, hmq, [_, client, _]) = program();
        let himi = instance(&l, client);
        let on = |l: &Loader| { assert_eq!(call(l, 127, &[himi, OUT, LEN]), 0); l.guest_read::<u32>(OUT).unwrap() & IMI_IM_IME_ON != 0 };
        assert!(!on(&l));
        assert_eq!(call(&l, 137, &[himi, SCI_NEXT, 0]), ERROR_INVALID_PARAMETER, "there is none");
        l.shared.window_mgr.lock_or_recover().im_said(true, true, "あ".into());
        assert!(on(&l) && l.shared.window_mgr.lock_or_recover().im_switched().is_none());
        assert_eq!(call(&l, 128, &[himi, IMI_IM_IME_ON | 3, 2]), 0);
        assert_eq!(l.shared.window_mgr.lock_or_recover().im_switched(), None, "unchanged: the user's switch still counts");
        settle(&l, hmq);
        comes(&l, hmq, compose(composed()));
        l.shared.window_mgr.lock_or_recover().im32.take_wants();
        assert_eq!(call(&l, 128, &[himi, 3, 2]), 0);
        assert!(!on(&l));
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.im32.take_wants(), [Want::Plain(InputWant::Complete), Want::Plain(InputWant::Look)]);
            assert_eq!(wm.im_switched(), Some(false));
            wm.im_switch(client, true);
        }
        assert!(on(&l), "the user's Ctrl+Space there");
        assert_eq!(call(&l, 128, &[himi, IMI_IM_IME_DISABLE, 0]), 0);
        assert_eq!(l.shared.window_mgr.lock_or_recover().im_takes_text(), Some(false));
    }

    #[test]
    fn requests_need_a_conversion_and_a_candidate_there_is() {
        let (l, hmq, [_, client, _]) = program();
        let himi = instance(&l, client);
        assert_eq!(call(&l, 131, &[himi, REQ_CONVERSIONSTRING, CNV_CANCEL, 0]), ERROR_NOT_SUPPORTED, "no engine");
        l.shared.window_mgr.lock_or_recover().im_said(true, true, String::new());
        assert_eq!(call(&l, 131, &[himi, REQ_CONVERSIONSTRING, CNV_CANCEL, 0]), ERROR_INVALID_PARAMETER, "nothing composed");
        settle(&l, hmq);
        comes(&l, hmq, compose(composed()));
        assert_eq!(call(&l, 131, &[himi, REQ_SELECTCANDIDATE, 0, 2]), ERROR_INVALID_PARAMETER);
        assert_eq!(call(&l, 131, &[himi, REQ_SELECTCANDIDATE, 0, 1]), 0);
        assert_eq!(call(&l, 131, &[himi, REQ_HIDECANDIDATE, 0, 0]), 0);
        assert_eq!(l.shared.window_mgr.lock_or_recover().im32.take_wants(),
                   [Want::Plain(InputWant::Choose { number: 7, index: 1 }), Want::List { number: 7, show: false, near: None }]);
    }

    /// The focus leaves the window composed in: its composition is over, and
    /// what was on the way to it is dropped.
    #[test]
    fn a_composition_ends_when_the_focus_leaves() {
        let (l, hmq, [_, client, other]) = program();
        let own = { assert_eq!(call(&l, 102, &[OUT]), 0); l.guest_read::<u32>(OUT).unwrap() };
        assert_eq!(call(&l, 101, &[other, own, OUT]), 0);
        settle(&l, hmq);
        comes(&l, hmq, compose(composed()));
        sent(&l, hmq);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            wm.start_focus(other);
            wm.im_follow_focus();
            assert!(!wm.im_composing());
        }
        let told: Vec<_> = sent(&l, hmq).iter().map(|m| (m.0, m.1, m.2)).collect();
        assert_eq!(told, [(client, WM_IMEREQUEST, IMR_CONVRESULT), (client, WM_IMEREQUEST, IMR_CANDIDATE), (client, WM_IMENOTIFY, IMN_ENDCONVERSION),
                          (client, WM_IMEREQUEST, IMR_INSTANCEACTIVATE), (other, WM_IMEREQUEST, IMR_INSTANCEACTIVATE)]);
        l.shared.window_mgr.lock_or_recover().im_input(client, Ok(composed()));
        assert_eq!(sent(&l, hmq), []);
    }

    #[test]
    fn places_are_kept_checked_and_measured_from_the_window() {
        let (l, _, [frame, client, _]) = program();
        let himi = instance(&l, client);
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            (wm.get_window_mut(frame).unwrap().x, wm.get_window_mut(frame).unwrap().y) = (100, 200);
            wm.get_window_mut(client).unwrap().cx = 300;
        }
        let set = |ordinal, w: &[u32]| { l.guest_write_bytes(OUT, &words(w)).unwrap(); call(&l, ordinal, &[himi, OUT]) };
        let area = || l.shared.window_mgr.lock_or_recover().im_area(20, true);
        assert_eq!(area(), None, "the text cursor's place");
        assert_eq!(set(121, &[CPS_POINT, 5, 6, 0, 0, 0, 0]), 0);
        assert_eq!(area(), Some((105, 206, 295, 20)));
        assert_eq!(set(121, &[CPS_RECT, 0, 0, 10, 10, 60, 90]), 0);
        assert_eq!(area(), Some((110, 270, 50, 20)), "its first line");
        assert_eq!(set(121, &[CPS_POINT, i32::MAX as u32, i32::MIN as u32, 0, 0, 0, 0]), 0);
        let bounded = |(x, y, w, h): (i32, i32, i32, i32)| [x, y, w, h].iter().all(|v| v.abs() <= MAX_WINDOW_COORD);
        assert!(area().is_some_and(bounded), "the desktop server takes no others: {:?}", area());
        let far = [i32::MIN as u32, i32::MAX as u32];
        for style in [CPS_CANDIDATEPOS, CPS_EXCLUDE] {
            assert!(candidate_place([0, style, far[0], far[1], far[0], far[0], far[1], far[1]], (100, 200)).is_some_and(bounded));
        }
        assert_eq!(set(121, &[8, 0, 0, 0, 0, 0, 0]), ERROR_INVALID_PARAMETER);
        assert_eq!(set(121, &[0; 7]), 0);
        assert_eq!(area(), None);
        assert_eq!(set(115, &[0, CPS_EXCLUDE, 0, 0, 1, 2, 11, 22]), 0);
        assert_eq!(set(115, &[1, CPS_EXCLUDE, 0, 0, 1, 2, 11, 22]), ERROR_INVALID_PARAMETER);
        assert_eq!(candidate_place([0, CPS_EXCLUDE, 0, 0, 1, 2, 11, 22], (100, 200)), Some((101, 202, 10, 20)));
        assert_eq!(candidate_place([0, CPS_CANDIDATEPOS, 3, 4, 0, 0, 0, 0], (100, 200)), Some((103, 204, 1, 0)));
        assert_eq!(set(143, &[0, 1]), ERROR_NOT_SUPPORTED);
    }

    /// What a window says it takes counts whether or not its program makes
    /// input method calls; one shown as a password stays one.
    #[test]
    fn a_window_says_what_it_takes() {
        use crate::desktop::proto::TextKind;
        use crate::loader::constants::ES_UNREADABLE;
        let (l, _, [frame, client, _]) = program();
        l.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().cx = 300;
        let takes = |kind| {
            assert_eq!(l.wrp_set_window_input_type(client, kind), NO_ERROR);
            let wm = l.shared.window_mgr.lock_or_recover();
            (wm.input_type(), wm.text_input_kind(), wm.text_input_area(768).is_some())
        };
        assert_eq!(takes(WRP_INPUT_DEFAULT), (None, TextKind::Text, false));
        assert_eq!(l.shared.window_mgr.lock_or_recover().im32.take_wants(), [], "as it was");
        assert_eq!(takes(WRP_INPUT_TEXT), (Some(InputType::Text), TextKind::Text, true));
        assert_eq!(l.shared.window_mgr.lock_or_recover().im32.take_wants(), [Want::Plain(InputWant::Look)]);
        assert_eq!(takes(WRP_INPUT_PASSWORD), (Some(InputType::Password), TextKind::Password, true));
        assert_eq!(takes(WRP_INPUT_DIGITS).0, Some(InputType::Digits));
        assert_eq!(takes(WRP_INPUT_KEYS).0, Some(InputType::Raw));
        assert_eq!(takes(WRP_INPUT_ADDRESS), (Some(InputType::Address), TextKind::Text, true));
        {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let entry = wm.get_window_mut(client).unwrap();
            entry.class_name = "WC_ENTRYFIELD".into();
        }
        let none = takes(WRP_INPUT_NONE);
        assert_eq!((none.0, none.1), (None, TextKind::Password), "a field that is to get plain keys, from the host's input method too");
        l.shared.window_mgr.lock_or_recover().get_window_mut(client).unwrap().style |= ES_UNREADABLE;
        assert_eq!(takes(WRP_INPUT_TEXT).0, Some(InputType::Password));
        assert_eq!(l.wrp_set_window_input_type(client, WRP_INPUT_ADDRESS + 1), ERROR_INVALID_PARAMETER);
        assert_eq!(l.wrp_set_window_input_type(frame + 0x5000, WRP_INPUT_TEXT), ERROR_INVALID_HANDLE);
    }

    /// The window behind ImQueryDefaultIMWindow stands for the one with the
    /// focus; a program's own window is not asked for it.
    #[test]
    fn the_im_window_answers_for_the_window_with_the_focus() {
        let (l, _, [_, client, other]) = program();
        instance(&l, client);
        assert_eq!(call(&l, 105, &[client, OUT]), 0);
        let im: u32 = l.guest_read(OUT).unwrap();
        assert_eq!((call(&l, 105, &[other, OUT]), l.guest_read::<u32>(OUT)), (0, Some(im)));
        l.guest_write_bytes(OUT, &words(&[5, 2])).unwrap();
        assert_eq!(l.im_message(im, WM_IMECONTROL, IMC_SETIMMODE, OUT), Some(0));
        l.guest_write_bytes(OUT, &[0; 8]).unwrap();
        assert_eq!(l.im_message(im, WM_IMECONTROL, IMC_QUERYIMMODE, OUT), Some(0));
        assert_eq!((l.guest_read::<u32>(OUT), l.guest_read::<u32>(OUT + 4)), (Some(5), Some(2)));
        assert_eq!(l.im_message(im, WM_IMECONTROL, 99, OUT), Some(ERROR_INVALID_PARAMETER));
        assert_eq!(l.im_message(client, WM_IMECONTROL, IMC_QUERYIMMODE, OUT), None);
        assert_eq!(l.im_message(im, WM_CHAR, 0, 0), None);
        assert_eq!((call(&l, 132, &[im, WM_IMENOTIFY, 1, 0, OUT]), l.guest_read::<u32>(OUT)), (0, Some(1)));
        assert_eq!((call(&l, 132, &[im, WM_CHAR, 0, 0, OUT]), l.guest_read::<u32>(OUT)), (0, Some(0)));
    }
}
