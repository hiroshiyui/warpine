// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, Condvar};
use std::thread;
use crate::gui::font::FontSpec;
use crate::gui::surface::{SharedSurface, Surface};
use super::mutex_ext::MutexExt;

/// Stop signal of a `WinStartTimer` thread. The thread sleeps on it, so
/// stopping the timer wakes the thread at once instead of after the rest of
/// its period (a `WinStopTimer` that joined a thread sleeping a whole period
/// blocked the caller for up to that period).
#[derive(Default)]
pub struct TimerStop {
    stopped: Mutex<bool>,
    cond: Condvar,
}

impl TimerStop {
    pub fn stop(&self) {
        *self.stopped.lock_or_recover() = true;
        self.cond.notify_all();
    }

    pub fn is_stopped(&self) -> bool {
        *self.stopped.lock_or_recover()
    }

    /// Sleep for `period` unless stopped first; whether it was stopped.
    pub fn sleep(&self, period: std::time::Duration) -> bool {
        let guard = self.stopped.lock_or_recover();
        let (guard, _) = self.cond.wait_timeout_while(guard, period, |stopped| !*stopped)
            .unwrap_or_else(|e| e.into_inner());
        *guard
    }
}

/// Type alias for the timer map to reduce type complexity.
pub type TimerMap = HashMap<(u32, u32), (Arc<TimerStop>, Option<thread::JoinHandle<()>>)>;


#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OS2Message {
    pub hwnd: u32,
    pub msg: u32,
    pub mp1: u32,
    pub mp2: u32,
    /// `QMSG.time`: when the message was posted, in milliseconds since the
    /// host started (`QSV_MS_COUNT`); 0 until it is stamped (input when it
    /// arrives, other messages when they are read).
    pub time: u32,
    /// `QMSG.ptl`: the pointer position (desktop coordinates) when the
    /// message was posted; stamped with `time`.
    pub x: i32,
    pub y: i32,
    /// The whole message parameters a WE program posted to a window
    /// procedure of its own, when one is past 32 bits (ADR-0188 addendum
    /// 2); `mp1` / `mp2` then hold their low halves. None for every other
    /// message.
    pub wide: Option<[u64; 2]>,
}

#[allow(non_camel_case_types)]
pub struct PM_MsgQueue {
    /// Posted messages: added through [`PM_MsgQueue::post`], which keeps
    /// them under `MAX_POSTED_MESSAGES` (ADR-0191), but for `WM_QUIT`.
    pub messages: VecDeque<OS2Message>,
    pub cond: Arc<Condvar>,
    pub lock: Arc<Mutex<bool>>,
    /// Queue codepage (WinSetCp / WinQueryCp). PM keeps one per message
    /// queue; it starts as the process codepage when the queue is created.
    pub codepage: u32,
    /// Time and pointer position of the message the queue's thread read
    /// last (`WinQueryMsgTime` / `WinQueryMsgPos`).
    pub last_msg_time: u32,
    pub last_msg_pos: (i32, i32),
    /// The message taken last is simulated input kept from the
    /// journal-record hooks (`pm_msginput.rs`).
    pub last_no_record: bool,
    /// Messages other programs sent to windows of this queue, for its
    /// thread to run when it next reads or waits for messages
    /// (`pm_remote.rs`).
    pub sent: VecDeque<super::pm_remote::SentMessage>,
    /// Its thread waits for a semaphore, to be woken by a sent message
    /// (`pm_send.rs`).
    pub sem_wake: Option<Arc<super::pm_send::SentWake>>,
    /// What `WinQueryQueueStatus` saw in the queue at its last call
    /// (`pm_input.rs`).
    pub status_seen: std::collections::HashSet<super::pm_input::StatusKey>,
    /// How often its thread looked for a message, and whether it does now
    /// (`pm_answering.rs`).
    pub reads: u64,
    pub reading: bool,
    /// Where the pointer is (`InputState::pointer`).
    pub pointer: super::pm_keystate::PointerAt,
}

impl PM_MsgQueue {
    /// Post `m` and wake the queue's thread: `false`, and nothing posted,
    /// when the queue already holds `MAX_POSTED_MESSAGES` (as
    /// `WinPostMsg` fails on a full queue; ADR-0191).
    ///
    /// `m` gets the time and the pointer's position of now ("the time and
    /// pointer position when this function is called", `WinPostMsg`). A
    /// `WM_SEMn` is merged with the one waiting for the same window, its
    /// bits added, in a full queue too.
    pub fn post(&mut self, mut m: OS2Message) -> bool {
        use super::pm_input::{WM_SEM1, WM_SEM4};
        if (WM_SEM1..=WM_SEM4).contains(&m.msg)
            && let Some(waiting) = self.messages.iter_mut().find(|w| w.msg == m.msg && w.hwnd == m.hwnd) {
            waiting.mp1 |= m.mp1;
            if let (Some(all), Some(new)) = (&mut waiting.wide, m.wide) { all[0] |= new[0]; }
            self.cond.notify_one();
            return true;
        }
        // A WM_PAINT stands for its window's update region, one at most for
        // each: refused, the window would never be asked to paint again.
        let paint = m.msg == super::constants::WM_PAINT;
        if self.messages.len() >= super::pm_minmax::MAX_POSTED_MESSAGES
            && !(paint && !self.messages.iter().any(|q| q.hwnd == m.hwnd && q.msg == m.msg)) { return false; }
        if m.time == 0 {
            m.time = super::stubs::ms_count();
            (m.x, m.y) = self.pointer.get();
        }
        self.messages.push_back(m);
        self.cond.notify_one();
        true
    }
}

/// The first presentation-space handle.
const FIRST_HPS: u32 = 0x2000;
/// The most presentation spaces a program has at once (Warpine's bound,
/// unverified: PM's is its memory).
pub const MAX_PRESENTATION_SPACES: usize = 0x4000;

pub struct WindowClass {
    pub name: String,
    pub pfn_wp: u32,
    pub style: u32,
    /// Bytes of window words the class reserves (`cbWindowData` of
    /// `WinRegisterClass`); `None` when not known.
    pub cb_window_data: Option<u32>,
}

pub struct OS2Window {
    pub handle: u32,
    pub class_name: String,
    pub pfn_wp: u32,
    pub parent: u32,
    pub hmq: u32,
    pub text: String,
    /// The program's window words.
    pub words: super::pm_words::WindowWords,
    /// What Warpine keeps of a menu or title bar (`pm_menubar.rs`,
    /// `*_KEY`), out of the program's reach.
    pub control_state: HashMap<i32, u32>,
    pub id: u32,
    pub children: Vec<u32>,
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    pub visible: bool,
    /// Raw flStyle value from WinCreateWindow / WinCreateStdWindow.
    pub style: u32,
    /// Items stored by WC_LISTBOX on LM_INSERTITEM.
    pub listbox_items: Vec<String>,
    /// Selected WC_LISTBOX items, cursor and range anchor.
    pub listbox_sel: super::pm_list::ListSelection,
    /// Owner window from `WinCreateWindow` (receives WM_CONTROL notifications);
    /// 0 = none, in which case the parent is notified.
    pub owner: u32,
    /// Caret position of a WC_ENTRYFIELD / WC_MLE, in characters (not bytes)
    /// from the start of `text`. May exceed the text length after the guest
    /// replaces the text; readers clamp it.
    pub edit_caret: usize,
    /// Selection anchor of a WC_ENTRYFIELD / WC_MLE: the selection runs from
    /// here to `edit_caret`; equal to it when nothing is selected.
    pub edit_anchor: usize,
    /// The caret of a focused WC_ENTRYFIELD / WC_MLE is in the off phase of
    /// its blink (toggled by `WM_TIMER(TID_CURSOR)`; input shows it again).
    pub caret_off: bool,
    /// WC_SCROLLBAR: range, slider position, thumb size and held part.
    pub scrollbar: super::pm_scrollbar::ScrollBarState,
    /// Horizontal scroll of a WC_ENTRYFIELD / WC_MLE: the first visible
    /// character column of the caret's line.
    pub edit_scroll: usize,
    /// Where `EM_SETFIRSTCHAR` put the view of an entry field: the caret
    /// and the text's length then. While they stay, so does the view.
    pub view_set: Option<(usize, usize)>,
    /// Vertical scroll: first visible line (WC_MLE) or item (WC_LISTBOX).
    pub top_row: usize,
    /// Items parsed from a MENUTEMPLATE binary resource (WC_MENU windows only).
    pub menu_items: Vec<MenuItem>,
    /// HWND of the menu attached to this frame window (WinLoadMenu / FCF_MENU).
    pub menu_hwnd: u32,
    /// A pull-down's handle (ADR-0155): `(menu, item id)` when this `#Menu`
    /// window stands for the submenu of item `id` of menu window `menu`;
    /// its item messages act on that item's children.
    pub pulldown_of: Option<(u32, u16)>,
    /// A frame's icon (`FCF_ICON`, `WM_SETICON`; `WM_QUERYICON`): its
    /// `HPOINTER` (0: none) and the picture the title bar shows, taken
    /// when it was set (`pm_frame.rs`).
    pub icon: (u32, Option<std::sync::Arc<crate::gui::pointer::PointerImage>>),
    /// Set by WinDismissDlg; inspected by the DlgRunLoop to end the modal loop.
    pub dialog_dismissed: bool,
    /// The result code passed to WinDismissDlg; returned by WinDlgBox.
    pub dialog_result: u32,
    /// While a modal dialog runs: the owner frame it disabled (0 = none),
    /// enabled again when the dialog ends.
    pub modal_owner: u32,
    /// A hidden dialog run by a modal loop: shown once nothing typed waits.
    pub show_when_idle: bool,
    /// The program runs the dialog's loop itself (`WinGetDlgMsg`), its
    /// owner disabled since the first message.
    pub own_loop: bool,
    /// A frame or dialog: the window in it that had the focus when it went
    /// to another frame's, which gets it back when that one closes.
    pub focus_saved: u32,
    /// Destroy the dialog when its modal loop ends (WinDlgBox; a dialog run
    /// by WinProcessDlg stays until the program destroys it).
    pub destroy_on_dismiss: bool,
    /// `flCreateFlags` from `WinCreateStdWindow` (FCF_* bits).
    /// Zero for non-frame windows (dialogs, controls).
    pub frame_flags: u32,
    /// The module a dialog was loaded from (`WinLoadDlg` / `WinDlgBox`'s
    /// `hmod`): its `SS_ICON` / `SS_BITMAP` statics' pictures come from
    /// there (round seven P5). `EXE_RESOURCE_MODULE` (0) for every other
    /// window, and for dialogs of the executable.
    pub resource_module: u32,
    /// A message box's icon as the system pointer it shows (`SPTR_ICON*`),
    /// painted with the dialog face; 0 = none (every other window).
    pub msgbox_icon: u32,
    /// The dialog is a `WinMessageBox` (its modal loop passes
    /// `MSGF_MESSAGEBOX` to the message-filter hooks).
    pub message_box: bool,
    /// A message box's application icon (`WinMessageBox2`, `MB_CUSTOMICON`):
    /// a pointer handle, painted instead of `msgbox_icon`; 0 = none.
    pub msgbox_hicon: u32,
    /// A non-modal message box (`MB_NONMODAL`): the window told
    /// `WM_MSGBOXDISMISS` when it is dismissed; 0 = a modal box.
    pub msgbox_notify: u32,
    /// The frame cannot be moved: a message box without `MB_MOVEABLE`.
    pub immovable: bool,
    /// Check state of a check box / radio button (`WC_BUTTON`): 0 unchecked,
    /// 1 checked, 2 indeterminate (`BM_SETCHECK` / `BM_QUERYCHECK`).
    pub check_state: u32,
    /// Highlight state of a `WC_BUTTON` set by `BM_SETHILITE` (or a
    /// `BM_CLICK` down-click): drawn pressed until cleared.
    pub hilite: bool,
    /// Update region (window coordinates; empty = nothing to paint): what
    /// was invalidated since the window last painted (`pm_paint.rs`).
    pub update: crate::gui::region::Region,
    /// Height of a list box item in pels (`WM_MEASUREITEM` /
    /// `LM_SETITEMHEIGHT`); 0 = the system font's line height.
    pub item_height: i32,
    /// What the program says it takes of an input method
    /// (`WrpSetWindowInputType`), `Some(None)`: no text.
    pub input_type: Option<Option<crate::desktop::proto::InputType>>,
    /// List box item handles (`LM_SETITEMHANDLE`), parallel to
    /// `listbox_items` (missing entries are 0): the program's own values,
    /// a WE program's pointer-sized (ADR-0214).
    pub item_handles: Vec<u64>,
    /// Entry field text limit in characters (`EM_SETTEXTLIMIT`); 0 = none.
    pub text_limit: usize,
    /// An MLE's changed flag and undo state (`pm_mle.rs`).
    pub mle: super::pm_mle::MleState,
    /// The `BDS_*` state a user button was last painted in (`fsStateOld`).
    pub drawn_state: u32,
    /// A picture push button's icon or bit map (`BTNCDATA.hImage`, with
    /// `BS_ICON` / `BS_MINIICON` / `BS_BITMAP`) or a static control's
    /// (`SM_SETHANDLE`); 0 for none: then the text may name one.
    pub picture: u32,
    /// A combination box's parts and state (`pm_combo.rs`).
    pub combo: Option<super::pm_combo::ComboState>,
    /// A spin button's values and state (`pm_spin.rs`).
    pub spin: Option<Box<super::pm_spin::SpinState>>,
    /// Presentation parameters (`WinSetPresParam`, `pm_presparam.rs`).
    pub pres_params: super::pm_presparam::PresParams,
    /// A slider's scales, arm and decorations (`pm_slider.rs`).
    pub slider: Option<Box<super::pm_slider::SliderState>>,
    /// A circular slider's range, value and steps (`pm_circslider.rs`).
    pub circslider: Option<Box<super::pm_circslider::CircState>>,
    /// A value set's items and selection (`pm_valueset.rs`).
    pub valueset: Option<Box<super::pm_valueset::ValueSetState>>,
    /// A notebook's pages (`pm_notebook.rs`).
    pub notebook: Option<Box<super::pm_notebook::NotebookState>>,
    /// A container's records and views (`pm_container.rs`).
    pub container: Option<Box<super::pm_container::CnrState>>,
    /// A built-in control's typed UTF-8 character so far: in codepage 1208
    /// a character comes as a `WM_CHAR` a byte (ADR-0184 step 5).
    pub typed_utf8: super::vio_utf8::Utf8Assembler,
}

/// Map a PM colour value to 0x00RRGGBB with the default colour table: the
/// negative `CLR_*` specials, the 16 indices `CLR_BACKGROUND`..`CLR_PALEGRAY`,
/// and — leniently, since applications often skip `GpiCreateLogColorTable` —
/// any value ≥ 16 as a direct RGB value.
pub fn default_color(clr: u32) -> u32 {
    // Cast to signed so that CLR_BLACK=-1, CLR_WHITE=-2, CLR_DEFAULT=-3 match.
    match clr as i32 {
        -5 | -4     => 0x00000000, // CLR_FALSE / CLR_TRUE — treat as black
        -3          => 0x00000000, // CLR_DEFAULT — default foreground (black)
        -2          => 0x00FFFFFF, // CLR_WHITE
        -1          => 0x00000000, // CLR_BLACK
         0          => 0x00FFFFFF, // CLR_BACKGROUND — page background (white)
         1          => 0x000000FF, // CLR_BLUE
         2          => 0x00FF0000, // CLR_RED
         3          => 0x00FF00FF, // CLR_PINK (magenta)
         4          => 0x0000FF00, // CLR_GREEN
         5          => 0x0000FFFF, // CLR_CYAN
         6          => 0x00FFFF00, // CLR_YELLOW
         7          => 0x00808080, // CLR_NEUTRAL (medium grey)
         8          => 0x00404040, // CLR_DARKGRAY
         9          => 0x00000080, // CLR_DARKBLUE
        10          => 0x00800000, // CLR_DARKRED
        11          => 0x00800080, // CLR_DARKPINK
        12          => 0x00008000, // CLR_DARKGREEN
        13          => 0x00008080, // CLR_DARKCYAN
        14          => 0x00804000, // CLR_BROWN
        15          => 0x00C0C0C0, // CLR_PALEGRAY
        n if n >= 16 => clr & 0x00FF_FFFF, // Direct 0x00RRGGBB — mask alpha
        _           => 0x00808080, // Unknown — grey
    }
}

/// The first window of `items` after position `at` (before it when
/// `backward`) that is `eligible`, wrapping around; `at` itself when no
/// other is and it is eligible. Without `at`, the first (last) eligible one.
/// Shared by dialog Tab / arrow-key moves and `WinEnumDlgItem`.
pub fn step_from(items: &[u32], at: Option<usize>, backward: bool, eligible: impl Fn(u32) -> bool) -> Option<u32> {
    let n = items.len();
    let Some(at) = at.filter(|&i| i < n) else {
        let found = if backward { items.iter().rev().find(|&&h| eligible(h)) } else { items.iter().find(|&&h| eligible(h)) };
        return found.copied();
    };
    (1..=n).map(|k| if backward { (at + n - k) % n } else { (at + k) % n })
        .map(|i| items[i]).find(|&h| eligible(h))
}

/// The positions of the group of `items[at]`: from the nearest item at or
/// before `at` that `starts_group` (`WS_GROUP`; the first item if none) up
/// to the next one that starts a group.
pub fn group_range(items: &[u32], at: usize, starts_group: impl Fn(u32) -> bool) -> std::ops::Range<usize> {
    let start = items[..=at].iter().rposition(|&h| starts_group(h)).unwrap_or(0);
    let end = items[at + 1..].iter().position(|&h| starts_group(h)).map_or(items.len(), |i| at + 1 + i);
    start..end
}

/// Highest index of the default colour table (`CLR_PALEGRAY`).
pub const MAX_DEFAULT_COLOR_INDEX: u32 = 15;

/// Where a presentation space draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawTarget {
    /// Nothing (a presentation space with neither a window nor a bitmap).
    None,
    /// The surface of this frame window, composited onto the desktop.
    Frame(u32),
    /// The client window of this frame: its surface, drawn in the client's
    /// coordinates — moved to the client's place in the frame (above a
    /// horizontal frame scroll bar) and clipped to the client
    /// ([`WindowManager::client_view`]).
    Client(u32),
    /// A window inside `frame` other than its client (a child of the client,
    /// a control, a frame control): the frame's surface, drawn in the
    /// window's coordinates — moved to its place
    /// ([`WindowManager::get_abs_rect_in_frame`]) and clipped to it.
    Child { frame: u32, hwnd: u32 },
    /// This bitmap (selected into a memory presentation space).
    Bitmap(u32),
}

/// A bitmap created by `GpiCreateBitmap` / `GpiLoadBitmap`. Pixels are kept
/// as true colour whatever the format it was created with; `bit_count` and
/// `planes` are what the application asked for and are reported back.
pub struct Bitmap {
    pub surface: SharedSurface,
    pub bit_count: u16,
    pub planes: u16,
    /// Its pels when made, counted in `WindowManager::bitmap_pels`.
    pels: u64,
    /// The host pixels of its copy at the session's scale (0 without
    /// one), counted in `WindowManager::bitmap_host_px`.
    host_px: u64,
}

/// Most host pixels the copies of a process's bitmaps at a display scale
/// hold together (ADR-0159 addendum; Warpine's own bound, unverified): 32 M,
/// 128 MB, so a scale cannot multiply [`MAX_PROCESS_BITMAP_PELS`]. Bitmaps
/// past it stay pels, enlarged where they are drawn.
pub const MAX_BITMAP_HOST_PX: u64 = 32 << 20;

/// What a `WinBeginPaint` found in the presentation space given to it.
#[derive(Debug, Clone)]
pub struct PaintOuter {
    pub hwnd: u32,
    pub paint_clip: Option<Arc<crate::gui::region::Region>>,
}

/// Most pels a process's bitmaps may hold together (Warpine's own bound,
/// unverified; code review 2026-12-06: each 8192 × 8192 `GpiCreateBitmap`
/// took 256 MB with no limit, the session's memory shared by every
/// program): 64 M pels, 256 MB.
pub const MAX_PROCESS_BITMAP_PELS: u64 = 64 << 20;

/// A device context opened with `DevOpenDC` / `WinOpenWindowDC`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceContext {
    /// `OD_MEMORY`: a presentation space associated with it draws into the
    /// bitmap selected with `GpiSetBitmap`.
    Memory,
    /// `OD_INFO`: for `DevQueryCaps` only.
    Info,
    /// The window DC of this window: presentation spaces associated with it
    /// draw into the window.
    Window(u32),
    /// `OD_QUEUED` / `OD_DIRECT` for the PDF printer (ADR-0202): its
    /// presentation spaces draw into this page bitmap, of the size its job
    /// properties say; its job is in `WindowManager::print_jobs`.
    Printer(u32, super::print_forms::JobProps),
    /// `OD_INFO` for the PDF printer (ADR-0238): its values for these job
    /// properties, without a page.
    PrinterInfo(super::print_forms::JobProps),
    /// `OD_METAFILE` (ADR-0212): its presentation spaces draw into this
    /// page bitmap, the picture of the metafile `DevCloseDC` gives.
    Metafile(u32),
}

/// Who created a presentation space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PsOrigin {
    /// `GpiCreatePS` (or internal): lives until `GpiDestroyPS`.
    Created,
    /// `WinBeginPaint` without a PS: freed by `WinEndPaint`.
    Paint,
    /// `WinGetPS`: freed by `WinReleasePS`.
    Cached,
}

/// A logical font (`GpiCreateLogFont`): the face, and the lines drawn with
/// its text (`FATTR_SEL_UNDERSCORE`, `FATTR_SEL_STRIKEOUT`), which no face
/// has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogFont {
    pub spec: FontSpec,
    pub lines: u16,
}

#[derive(Clone)]
pub struct PresentationSpace {
    pub hps: u32,
    pub hwnd: u32,
    /// Foreground (pen/text) colour, resolved to 0x00RRGGBB.
    pub color: u32,
    /// Background colour, resolved to 0x00RRGGBB.
    pub back_color: u32,
    /// The colour values as set (`GpiSetColor` / `GpiSetBackColor`): an
    /// index, a `CLR_*` special or an RGB value, reported back by the query
    /// functions and re-resolved when the colour table changes.
    pub color_attr: u32,
    pub back_color_attr: u32,
    /// `GpiCreateLogColorTable(LCOLF_RGB)`: colour values are RGB.
    pub rgb_mode: bool,
    /// Logical colour table entries loaded with `LCOLF_CONSECRGB` /
    /// `LCOLF_INDRGB`, overriding the default table (index → RGB).
    pub color_table: std::collections::BTreeMap<u32, u32>,
    /// `LINETYPE_*` set by `GpiSetLineType`.
    pub line_type: u32,
    /// Cosmetic line width (FIXED multiple of one pel; `LINEWIDTH_DEFAULT`
    /// = normal), set by `GpiSetLineWidth`.
    pub line_width: u32,
    /// Geometric line width (`GpiSetLineWidthGeom`), in world units (pels):
    /// the width of `GpiStrokePath` / `GpiModifyPath` lines.
    pub line_width_geom: i32,
    /// `LINEEND_*` and `LINEJOIN_*` of geometric lines (`GpiSetLineEnd`,
    /// `GpiSetLineJoin`).
    pub line_end: u32,
    pub line_join: u32,
    /// Arc parameters (`GpiSetArcParams`).
    pub arc_params: super::pm_shapes::ArcParams,
    /// Their default (`GpiSetDefArcParams`), which `GpiResetPS` restores.
    pub default_arc: super::pm_shapes::ArcParams,
    /// Attribute defaults `GpiSetDefAttrs` set (the others are the initial
    /// ones), which `GpiResetPS` and `GpiSetAttrs`' default mask use.
    pub default_attrs: Vec<(super::pm_psstate::Attr, super::pm_psstate::Value)>,
    /// Area pattern symbol (`PATSYM_*`, `GpiSetPattern`).
    pub pattern: u32,
    /// Pattern reference point (`GpiSetPatternRefPoint`).
    pub pattern_ref: (i32, i32),
    /// Associated device context (0 = none).
    pub hdc: u32,
    /// Bitmap selected with `GpiSetBitmap` (0 = none).
    pub bitmap: u32,
    /// Who created it, and so who frees it.
    pub origin: PsOrigin,
    /// Between `WinBeginPaint` and `WinEndPaint`: when the paint began (the
    /// window's update region is already emptied). A live resize waits for
    /// this too (`paint_pending`); the renderer tells paints apart by it.
    pub painting: Option<std::time::Instant>,
    /// What each `WinBeginPaint` still open found in a presentation space
    /// given to it, which its `WinEndPaint` puts back: the window drawn
    /// into and the paint clip.
    pub paint_outer: Vec<PaintOuter>,
    /// `WinGetClipPS`: the flags and the window it was asked with, in place
    /// of the window's own `WS_CLIPSIBLINGS` and `WS_CLIPCHILDREN`.
    pub clip_out: Option<(u32, u32)>,
    /// Foreground mix mode (`FM_*`, set by `GpiSetMix`).
    pub mix_mode: u32,
    /// Background mix mode (`BM_*`, set by `GpiSetBackMix`).
    pub back_mix: u32,
    /// Current logical character set (LCID) selected via GpiSetCharSet.
    pub char_set: u32,
    /// Character box in world units (cx, cy); 0 means use default font metrics.
    pub char_box: (i32, i32),
    /// `GpiSetCharBox`'s box as given (FIXED 16.16 width and height), for
    /// `GpiQueryCharBox`; `None` until it is set.
    pub char_box_fx: Option<(i32, i32)>,
    /// Logical fonts created by `GpiCreateLogFont`, keyed by LCID.
    pub log_fonts: HashMap<u32, LogFont>,
    /// Bitmaps tagged with a local identifier (`GpiSetBitmapId`), keyed by
    /// LCID; a pattern set may name one (round eight P7).
    pub bitmap_ids: HashMap<u32, u32>,
    /// The area pattern set (`GpiSetPatternSet`): `LCID_DEFAULT` (0), the
    /// `PATSYM_*` symbols, or the LCID of a tagged bitmap.
    pub pattern_set: u32,
    pub current_pos: (i32, i32),
    /// Codepage of the text this PS draws (`GpiSetCp` / `GpiQueryCp`):
    /// its window's message-queue codepage when created, 0 = not known
    /// (the process codepage is used).
    pub codepage: u32,
    /// The system colours (`SYSCLR_*` colour values), shared with the
    /// window manager (`pm_syscolor.rs`).
    pub sys_colors: Arc<super::pm_syscolor::SysColorTable>,
    /// Clip region (`GpiSetClipRegion`): a handle of
    /// `WindowManager::regions`, 0 = none.
    pub clip_region: u32,
    /// Clip path (`GpiSetClipPath`) as the pels it holds.
    pub clip_path: Option<Arc<crate::gui::region::Region>>,
    /// What drawing through this PS is clipped to: the clip region and the
    /// clip path together; `None` draws unclipped
    /// (`WindowManager::refresh_clip`).
    pub clip: Option<Arc<crate::gui::region::Region>>,
    /// `WinBeginPaint`: the window's update rectangle, which the PS is
    /// clipped to until `WinEndPaint` (window coordinates).
    pub paint_clip: Option<std::sync::Arc<crate::gui::region::Region>>,
    /// Open area bracket (`GpiBeginArea` … `GpiEndArea`).
    pub area: Option<super::pm_area::AreaBracket>,
    /// The path (`GpiBeginPath` … `GpiEndPath`, then used once).
    pub path: Option<super::pm_area::PathState>,
    /// Retained drawing (ADR-0201, `pm_segment.rs`): the drawing mode
    /// (`DM_*`), the segments in chain order and the one open.
    pub segments: super::pm_segment::Segments,
    /// Character attributes of GPI text: angle, shear, direction, extra
    /// spacing, alignment, mode (`pm_text.rs`).
    pub text: super::pm_text::TextAttrs,
    /// The palette selected (`GpiSelectPalette`, 0: none) and a copy of its
    /// entries, which colour indices then stand for (`pm_palette.rs`).
    pub palette: u32,
    pub palette_colors: Vec<u32>,
    /// Page units and size, page viewport, transforms, viewing limits and
    /// graphics field (`pm_xform.rs`, `pm_coords.rs`).
    pub coords: super::pm_xform::CoordState,
    /// States saved by `GpiSavePS`, oldest first (`pm_psstate.rs`); the
    /// saved copies have an empty stack of their own.
    pub saved: Vec<super::pm_psstate::SavedPs>,
}

impl PresentationSpace {
    /// A presentation space with every attribute at its default: drawing
    /// for window `hwnd` (0 = none) in `codepage` (0 = the process's).
    pub fn fresh(hps: u32, hwnd: u32, codepage: u32, sys_colors: Arc<super::pm_syscolor::SysColorTable>) -> Self {
        PresentationSpace {
            hps,
            hwnd,
            color: default_color(super::constants::CLR_DEFAULT as u32),
            back_color: default_color(super::constants::CLR_BACKGROUND),
            color_attr: super::constants::CLR_DEFAULT as u32,
            back_color_attr: super::constants::CLR_BACKGROUND,
            rgb_mode: false,
            color_table: std::collections::BTreeMap::new(),
            line_type: super::constants::LINETYPE_DEFAULT,
            line_width: super::constants::LINEWIDTH_DEFAULT,
            line_width_geom: 0,
            line_end: 0,
            line_join: 0,
            arc_params: super::pm_shapes::ArcParams::default(),
            default_arc: super::pm_shapes::ArcParams::default(),
            default_attrs: Vec::new(),
            pattern: super::constants::PATSYM_DEFAULT,
            pattern_ref: (0, 0),
            hdc: 0,
            bitmap: 0,
            origin: PsOrigin::Created,
            painting: None,
            paint_outer: Vec::new(),
            clip_out: None,
            mix_mode: super::constants::FM_OVERPAINT,
            back_mix: super::constants::BM_LEAVEALONE,
            char_set: 0,
            char_box: (0, 0),
            char_box_fx: None,
            log_fonts: HashMap::new(),
            bitmap_ids: HashMap::new(),
            pattern_set: 0,
            current_pos: (0, 0),
            codepage,
            sys_colors,
            clip_region: 0,
            clip_path: None,
            paint_clip: None,
            clip: None,
            area: None,
            path: None,
            segments: super::pm_segment::Segments::default(),
            coords: super::pm_xform::CoordState::default(),
            saved: Vec::new(),
            text: super::pm_text::TextAttrs::default(),
            palette: 0,
            palette_colors: Vec::new(),
        }
    }

    /// Resolve a colour value against this presentation space's colour table
    /// (with a palette selected, an index is its entry, `pm_palette.rs`).
    pub fn resolve_color(&self, value: u32) -> u32 {
        if let Some(rgb) = self.sys_colors.get(value as i32) {
            rgb
        } else if (value as i32) < 0 {
            default_color(value)
        } else if self.rgb_mode {
            value & 0x00FF_FFFF
        } else if self.palette != 0 {
            self.palette_colors.get(value as usize).map_or_else(|| default_color(value), |&e| e & 0x00FF_FFFF)
        } else {
            self.color_table.get(&value).copied().unwrap_or_else(|| default_color(value))
        }
    }

    /// Set the foreground colour value and resolve it.
    pub fn set_color(&mut self, value: u32) {
        self.color_attr = value;
        self.color = self.resolve_color(value);
    }

    /// Set the background colour value and resolve it.
    pub fn set_back_color(&mut self, value: u32) {
        self.back_color_attr = value;
        self.back_color = self.resolve_color(value);
    }

    /// Re-resolve the current colours after the colour table changed.
    pub fn refresh_colors(&mut self) {
        self.set_color(self.color_attr);
        self.set_back_color(self.back_color_attr);
    }

    /// The entries of the colour table in force, lowest index first: the
    /// loaded entries over the 16 default ones. Empty in RGB mode.
    pub fn color_entries(&self) -> Vec<(u32, u32)> {
        if self.rgb_mode { return Vec::new(); }
        let mut all: std::collections::BTreeMap<u32, u32> =
            (0..=MAX_DEFAULT_COLOR_INDEX).map(|i| (i, default_color(i))).collect();
        all.extend(self.color_table.iter().map(|(&i, &rgb)| (i, rgb)));
        all.into_iter().collect()
    }

    /// The colour value `GpiQueryPel` reports for a pel of colour `rgb`:
    /// the RGB value in RGB mode; otherwise the lowest index of the colour
    /// table holding exactly that colour (`CLR_BLACK` for black, which the
    /// default table has no index for), or the RGB value itself when no entry
    /// matches (Warpine accepts RGB values in index mode too).
    pub fn value_of_pel(&self, rgb: u32) -> u32 {
        if self.rgb_mode { return rgb; }
        self.color_entries().into_iter().find(|&(_, c)| c == rgb).map(|(i, _)| i)
            .unwrap_or(if rgb == default_color(super::constants::CLR_BLACK as u32) {
                super::constants::CLR_BLACK as u32
            } else { rgb })
    }

    /// `GpiQueryColorIndex`: the index whose colour is nearest `rgb` (exact
    /// matches first); `rgb` itself in RGB mode.
    pub fn nearest_index(&self, rgb: u32) -> u32 {
        if self.rgb_mode { return rgb & 0x00FF_FFFF; }
        let dist = |c: u32| -> i64 {
            (0..3).map(|i| {
                let d = ((c >> (8 * i)) & 0xFF) as i64 - ((rgb >> (8 * i)) & 0xFF) as i64;
                d * d
            }).sum()
        };
        self.color_entries().into_iter().min_by_key(|&(i, c)| (dist(c), i)).map_or(0, |(i, _)| i)
    }

    /// The font text is currently drawn and measured with: the logical font
    /// selected by `GpiSetCharSet` (the system font for LCID 0 or an unknown
    /// LCID), resized by a `GpiSetCharBox` character box when one is set.
    pub fn current_font(&self) -> FontSpec {
        let mut spec = self.log_fonts.get(&self.char_set).map_or(FontSpec::system(), |f| f.spec);
        if self.char_box.1 > 0 {
            spec.px = crate::gui::font::clamp_px(self.char_box.1 as u32);
        }
        spec
    }

    /// The lines of the selected logical font: `FATTR_SEL_UNDERSCORE` and
    /// `FATTR_SEL_STRIKEOUT`.
    pub fn font_lines(&self) -> u16 {
        self.log_fonts.get(&self.char_set).map_or(0, |f| f.lines)
    }
}

/// `ACCEL` entries and menu items are parsed in `res_templates.rs`.
pub use super::res_templates::{AccelEntry, MenuItem};

impl MenuItem {
    /// Whether the item opens a submenu, which may be empty (its owner may
    /// fill it at `WM_INITMENU`); one that does not is a command.
    pub fn has_submenu(&self) -> bool {
        !self.children.is_empty() || self.style & super::constants::MIS_SUBMENU != 0
    }

    /// The height of this item's pull-down rows in `face`, the menu's:
    /// their measured height (owner drawing), never less than a row of
    /// `face`'s text, itself at least `MENU_DROPDOWN_ITEM_H` (round eight P1: a larger
    /// `PP_FONTNAMESIZE` grows them).
    pub fn row_h(&self, face: crate::gui::font::FontSpec) -> i32 {
        self.row_h.max(pulldown_row_h(face))
    }
}

/// A pull-down row's height for items in `face`: `MENU_DROPDOWN_ITEM_H`
/// (the system font's row, at any text scale), and as much more as
/// `face`'s line is taller than the system font's.
pub fn pulldown_row_h(face: crate::gui::font::FontSpec) -> i32 {
    use crate::gui::font::{metrics, FontSpec};
    let taller = metrics(face).line_height - metrics(FontSpec { px: FontSpec::system().px, ..face }).line_height;
    super::constants::MENU_DROPDOWN_ITEM_H + taller.max(0)
}

/// Width of an owner-drawn pull-down item: the pull-down less its edges.
pub fn owner_menu_item_w() -> i32 {
    super::constants::MENU_DROPDOWN_W - 2
}

/// Strip the `~` mnemonic marker from a menu item's text for display.
pub fn menu_label(text: &str) -> String {
    text.chars().filter(|&c| c != '~').collect()
}

/// Pixel width a top-level item occupies in the menu bar: its label in
/// `face` (the menu's, [`menu_face`]) plus padding.
/// Where a pull-down row's text starts from the pull-down's left edge:
/// about 6 pels inside the selection's sunken frame (which starts 2 pels
/// in), as OS/2 Warp 3 leaves room around the selected item's text.
pub const PULLDOWN_TEXT_X: i32 = 9;
/// Room at the right of a pull-down row for an `MIA_CHECKED` item's mark
/// (or a submenu's arrow).
pub const PULLDOWN_CHECK_X: i32 = 14;
/// Room between a pull-down row's accelerator text and the check mark's
/// place.
pub const PULLDOWN_ACCEL_GAP: i32 = 4;
/// The least room between a pull-down row's label and its accelerator
/// text (Warpine's own).
pub const PULLDOWN_LABEL_GAP: i32 = 12;

/// The character in an item's text that the rest of it is put to the right
/// after, besides a tab (`MM_SETITEMTEXT`'s page).
pub const MENU_RIGHT_ALIGN: char = '\u{8}';

/// A menu item's text split at its first tab or [`MENU_RIGHT_ALIGN`]: the
/// label, and the accelerator text shown at the right.
pub fn pulldown_text(text: &str) -> (&str, &str) {
    text.split_once(['\t', MENU_RIGHT_ALIGN]).unwrap_or((text, ""))
}

/// The width of the pull-down listing `parent`'s items in `face`: its
/// widest row, never less than `MENU_DROPDOWN_W` nor more than a surface.
/// A text row is its label, its accelerator text and their room; an
/// `MIS_OWNERDRAW` row is the width its owner measured (`parent.col_w`)
/// and the pull-down's edges. As OS/2 sizes a pull-down to its items; the
/// room is Warpine's own (unverified).
pub fn pulldown_w(parent: &crate::loader::res_templates::MenuItem, face: crate::gui::font::FontSpec) -> i32 {
    use super::constants::{MENU_DROPDOWN_W, MIS_OWNERDRAW, MIS_SEPARATOR};
    use crate::gui::font::text_width;
    let widest = parent.children.iter().filter(|c| c.style & MIS_SEPARATOR == 0).map(|c| {
        if c.style & MIS_OWNERDRAW != 0 { return parent.col_w.saturating_add(2); }
        let (label, accel) = pulldown_text(&c.text);
        let accel_w = if accel.is_empty() { 0 } else { PULLDOWN_LABEL_GAP + text_width(accel, face) + PULLDOWN_ACCEL_GAP };
        PULLDOWN_TEXT_X + text_width(&menu_label(label), face) + accel_w + PULLDOWN_CHECK_X
    }).max().unwrap_or(0);
    widest.clamp(MENU_DROPDOWN_W, crate::gui::surface::MAX_SURFACE_DIM as i32)
}

pub fn menu_bar_item_width(text: &str, face: crate::gui::font::FontSpec) -> i32 {
    use super::constants::MENU_BAR_ITEM_PAD;
    crate::gui::font::text_width(&menu_label(text), face) + MENU_BAR_ITEM_PAD
}

/// The face a menu's items are drawn and measured in: its
/// `PP_FONTNAMESIZE` face (`pres`, inherited), the menu bar and its rows
/// growing with it (round eight P1) up to [`super::constants::MAX_BAR_HEIGHT`];
/// else the system font.
pub fn menu_face(pres: Option<crate::gui::font::FontSpec>) -> crate::gui::font::FontSpec {
    use crate::gui::font::FontSpec;
    pres.map_or(FontSpec::system(), |f| FontSpec { px: f.px.min(super::constants::max_bar_text_px()), ..f })
}

/// The face a title bar's text is drawn in: its `PP_FONTNAMESIZE` face
/// (`pres`, inherited), the bar growing with it (round eight P1) up to
/// [`super::constants::MAX_BAR_HEIGHT`]; else the bold system font.
pub fn title_face(pres: Option<crate::gui::font::FontSpec>) -> crate::gui::font::FontSpec {
    use crate::gui::font::FontSpec;
    pres.map_or(FontSpec::system_bold(), |f| FontSpec { px: f.px.min(super::constants::max_bar_text_px()), ..f })
}

/// Bits of a window handle above the local number: the desktop slot plus
/// one (ADR-0052). Handles without a slot (no desktop server) have none.
pub const HWND_SLOT_SHIFT: u32 = 20;
/// The bits of a window handle that name its desktop slot.
pub const HWND_SLOT_MASK: u32 = !((1 << HWND_SLOT_SHIFT) - 1);
/// The local part of a window handle.
pub const HWND_LOCAL_MASK: u32 = (1 << HWND_SLOT_SHIFT) - 1;
/// The first local window number (below it: `HWND_DESKTOP`, `HWND_OBJECT` …).
pub const FIRST_LOCAL_HWND: u32 = 0x1000;
/// The most windows one program has: the API calls that make them fail
/// past this (`PMERR_INSUFFICIENT_MEMORY`), far below the 2^20 − 4096
/// handles of a slot, so a handle is never given twice (Warpine's limit).
pub const MAX_WINDOWS: usize = 65_536;
/// Desktop slots, so that handles stay below `0x4000_0000`.
pub const MAX_HANDLE_SLOTS: u32 = 1023;

/// Most frames remembered as raised between two composites.
const MAX_RAISED_FRAMES: usize = 64;

/// Whether window handle `hwnd` belongs to desktop slot `slot`.
pub fn handle_in_slot(hwnd: u32, slot: u32) -> bool {
    hwnd >> HWND_SLOT_SHIFT == slot + 1
}

/// The desktop slot window handle `hwnd` belongs to, `None` for a handle
/// without one (the reserved handles, or a process without a server).
pub fn handle_slot(hwnd: u32) -> Option<u32> {
    (hwnd >> HWND_SLOT_SHIFT).checked_sub(1).filter(|&s| s < MAX_HANDLE_SLOTS)
}

/// How many ancestors clip a child window's drawing.
const MAX_CLIP_ANCESTORS: usize = 64;

/// The first accelerator-table handle.
const FIRST_HACCEL: u32 = 0x4000;
/// The most accelerator tables a process holds (Warpine's bound).
pub const MAX_ACCEL_TABLES: usize = 4096;

pub(super) use super::module_table::next_free_handle;

/// A state change `WinSetMultWindowPos` asked a client about: the frame,
/// the client, the operation and the target.
pub type AskedMinMax = (u32, u32, u32, super::pm_minmax::WinRect);

pub struct WindowManager {
    classes: HashMap<String, WindowClass>,
    windows: HashMap<u32, OS2Window>,
    pub ps_map: HashMap<u32, PresentationSpace>,
    pub msg_queues: HashMap<u32, Arc<Mutex<PM_MsgQueue>>>,
    pub frame_to_client: HashMap<u32, u32>,
    pub tid_to_hmq: HashMap<u32, u32>,
    pub gui_tx: Option<crate::gui::GUISender>,
    pub timers: TimerMap,
    /// The queue each NULLHANDLE timer (key `(0, id)`) posts to: only its
    /// thread stops it, and it ends with the queue (code review 2026-12-04).
    pub null_timer_queues: HashMap<u32, u32>,
    /// This process's side of the clipboard (`pm_clipboard.rs`).
    pub clip: super::pm_clipboard::ClipState,
    /// ERRINFO blocks WinGetErrorInfo gave, with the thread (vCPU) each
    /// was given to; WinFreeErrorInfo frees only its own thread's.
    pub error_infos: std::collections::HashMap<u32, u32>,
    /// WinRegisterUserMsg / WinRegisterUserDatatype records (ADR-0086).
    pub user_msgs: HashMap<u32, [u32; 5]>,
    pub user_datatypes: HashMap<i32, Vec<i32>>,
    /// Who has the mouse capture (`pm_capture.rs`, whose functions alone
    /// change it).
    pub capture: super::pm_capture::Capture,
    /// `WinTrackRect` sessions, by vCPU (`pm_track.rs`).
    pub tracks: HashMap<u32, super::pm_track::TrackSession>,
    /// The outline a `WinTrackRect` on the desktop shows (round nine P5):
    /// its strips, inclusive boxes `(x1, y1, x2, y2)` in desktop
    /// coordinates, drawn by the compositor over the frames; and whether
    /// it changed since the renderer took it.
    pub desktop_outline: Option<Vec<(i32, i32, i32, i32)>>,
    pub desktop_outline_changed: bool,
    /// A message `WinTrackRect`'s loop took on a thread, held while the
    /// message filters see it (`MSGF_TRACK`): used when the call resumes,
    /// unless a filter swallowed it.
    pub track_held: HashMap<u32, OS2Message>,
    /// The state changes a thread's `WinSetMultWindowPos` asked the clients
    /// about, `(frame, client, op, target)`, finished as its chain ends
    /// (`ChainThen::MultMinMax`).
    pub mult_minmax: HashMap<u32, Vec<Vec<AskedMinMax>>>,
    /// The windows that changed their place and are to be told of it
    /// (`pm_place.rs`).
    pub place: super::pm_place::PlaceState,
    /// What controls are to tell their owners (`pm_notice.rs`).
    pub notices: super::pm_notice::Notices,
    /// Procedures `WinLoadProcedure` gave, which `WinDeleteProcedure` knows.
    pub loaded_procedures: std::collections::HashSet<u32>,
    /// What `WinSetMsgInterest` / `WinSetClassMsgInterest` set
    /// (`pm_interest.rs`).
    pub msg_interest: super::pm_interest::InterestTable,
    /// What each thread's message call heard from its check-filter hooks
    /// (`pm_checkfilter.rs`).
    pub filter_checks: HashMap<u32, super::pm_checkfilter::FilterCheck>,
    /// The interest change a thread's message-control hooks are asked
    /// about: target, message class, control.
    pub interest_asked: HashMap<u32, super::pm_interest::Asked>,
    /// A thread's find-word hooks' answer for the `WinDrawText` call it
    /// makes again (`pm_drawtext.rs`): where the line breaks, or `None`
    /// for the default formatting.
    pub find_word: HashMap<u32, Option<usize>>,
    /// The process's journal playback (`pm_journal.rs`).
    pub playback: super::pm_journal::Playback,
    /// The message-input hooks' simulated input (`pm_msginput.rs`).
    pub message_input: super::pm_msginput::MessageInput,
    pub(super) accel_tables: HashMap<u32, Vec<AccelEntry>>,
    pub(super) window_accel: HashMap<u32, u32>, // hwnd → haccel
    /// What Warpine loaded for a frame (`FCF_ACCELTABLE`, `FCF_ICON`),
    /// frame by frame: destroyed with it.
    pub(super) frame_resources: HashMap<u32, super::pm_frame::FrameResources>,
    /// Pointers to destroy once the window manager is let go
    /// (`free_pending_guest_blocks`; its lock comes after the pointers').
    pub pending_pointer_frees: Vec<u32>,
    pub(super) queue_accel: HashMap<u32, u32>, // hmq → haccel
    /// The `DDEINIT` blocks made for windows of this program that nobody
    /// freed yet as far as is known (`pm_dde.rs`).
    pub(super) dde_inits: std::collections::HashSet<u32>,
    /// Codepage of each accelerator table (`ACCELTABLE.codepage`, pm_accel.rs).
    pub(super) accel_codepages: HashMap<u32, u16>,
    /// Frames whose title bars flash (`WinFlashWindow`, pm_frame.rs).
    pub frame_flash: super::pm_frame::FlashState,
    next_hwnd: u32,
    next_hps: u32,
    next_hmq: u32,
    pub(super) next_haccel: u32,
    /// Back-to-front Z-order stack of top-level frame window handles.
    /// Index 0 = bottom-most; last index = top-most (foreground).
    /// Only frame windows (those present in `frame_to_client`) are tracked here.
    pub z_order: Vec<u32>,
    /// The focus window and the active frame (pm_focus.rs).
    pub(super) focus: super::pm_focus::FocusState,
    /// The built-in control held down with mouse button 1 (0 = none): it
    /// receives the pointer's moves and the release wherever the pointer
    /// is — a button pops up, a text control extends its selection.
    pub pressed_control: u32,
    /// An embedded dialog moved by its title bar (ADR-0069 addendum): the
    /// dialog and where in it the pointer took hold.
    pub dialog_drag: Option<(u32, i32, i32)>,
    /// An embedded dialog moved with the keyboard (`SC_MOVE`): the dialog,
    /// where it was (Esc puts it back) and the window that had the focus.
    pub dialog_key_move: Option<(u32, (i32, i32), u32)>,
    /// Where the pointer last was over `pressed_control` while it is held,
    /// relative to the control's bottom-left corner: the drag scroll timer
    /// (`WM_TIMER(TID_SCROLL)`) replays it while the pointer rests outside.
    pub drag_pointer: (i32, i32),
    /// The caret blink interval in milliseconds (`SV_CURSORRATE`; set with
    /// `WinSetSysValue`); the renderer rearms the blink timer with it.
    pub cursor_rate_ms: u32,
    /// The drag scroll timer's first delay (`SV_FIRSTSCROLLRATE`) and its
    /// repeat interval (`SV_SCROLLRATE`), in milliseconds.
    pub first_scroll_rate_ms: u32,
    pub scroll_rate_ms: u32,
    /// The other system values set with `WinSetSysValue`, by index
    /// (`pm_sysvalue.rs`, `SETTABLE_SYS_VALUES`); an index not here has its
    /// default.
    pub sys_values: HashMap<i32, i32>,
    /// A cascade waiting under the resting pointer to open
    /// (`SV_MENUROLLDOWNDELAY`, `pm_menubar.rs`).
    pub menu_hover_wait: Option<super::pm_menubar::HoverWait>,
    /// Alt is down with no other key pressed since: its release starts
    /// keyboard menu mode (`pm_menubar.rs`).
    pub alt_alone: bool,
    /// PM text cursors (`WinCreateCursor`): one per message queue, by queue.
    pub cursors: HashMap<u32, super::pm_cursor::PmCursor>,
    /// Off phase of the `CURSOR_FLASH` blink (toggled every `cursor_rate_ms`).
    pub cursor_blink_off: bool,
    /// Where the caret of the focused entry field / MLE was last painted;
    /// the renderer tells the host input method (`SDL_SetTextInputArea`).
    pub text_caret: Option<TextCaret>,
    /// VDR-B4: set of HWNDs whose visual state has changed since the last composite.
    /// Any non-empty dirty set causes the next compositor tick to recomposite the
    /// full desktop; an empty set allows the tick to be skipped entirely.
    pub dirty: HashSet<u32>,
    /// Frame (or dialog) window → the surface its client area is drawn into.
    /// API threads draw into it directly; the compositor reads it. See
    /// `gui::surface` for the locking rule.
    pub surfaces: HashMap<u32, SharedSurface>,
    /// Whether the surface of a frame being minimized is kept as it was
    /// until the next composite, for its effect (ADR-0216): an in-process
    /// desktop's renderer asks for it.
    pub keep_minimized: bool,
    /// Those kept, by frame.
    pub minimized_surfaces: HashMap<u32, SharedSurface>,
    /// Bitmaps (`GpiCreateBitmap`, `GpiLoadBitmap`) by handle; made with
    /// `create_bitmap`, gone with `remove_bitmap`.
    pub bitmaps: HashMap<u32, Bitmap>,
    /// The bitmaps and pointers loaded for controls whose text names them,
    /// by resource type, module and id: one for each resource
    /// (`pm_static.rs`).
    pub named_pictures: HashMap<(u16, u32, u16), u32>,
    /// The pels of `bitmaps`, at most [`MAX_PROCESS_BITMAP_PELS`] when
    /// made by the guest (`bitmap_room`).
    bitmap_pels: u64,
    /// The host pixels of `bitmaps`' copies, at most [`MAX_BITMAP_HOST_PX`].
    bitmap_host_px: u64,
    /// GPI regions (`GpiCreateRegion`, clip regions), by handle.
    pub regions: super::pm_region::RegionTable,
    /// Device contexts (`DevOpenDC`, `WinOpenWindowDC`) by handle.
    pub dcs: HashMap<u32, DeviceContext>,
    /// The PDF printer's jobs, by printer DC (ADR-0202, `pmspl.rs`).
    pub print_jobs: HashMap<u32, super::pmspl::PrintJob>,
    /// The PDF printer's queue as `SplQmOpen` opened it (ADR-0238).
    pub spool_handles: super::pmspl::SpoolHandles,
    /// Metafiles and the recordings still open (ADR-0212, `pm_metafile.rs`).
    pub metafiles: super::pm_metafile::Metafiles,
    /// Palettes (`GpiCreatePalette`, `pm_palette.rs`).
    pub palettes: super::pm_palette::PaletteTable,
    next_hbm: u32,
    next_hdc: u32,
    /// The system input queue: keyboard and pointer input not yet read by
    /// any thread (`pm_input.rs`).
    pub(super) input: super::pm_input::InputQueue,
    /// A pointer event at the head of the input queue waits for its
    /// window's `WM_HITTEST` answer (`pm_input.rs`).
    pub(super) hit_ask: Option<super::pm_input::HitAsk>,
    /// The serial number of the next input event (`QueuedInput::seq`).
    pub(super) input_seq: u64,
    /// Frames brought to the top since the renderer last looked, for the
    /// desktop server (ADR-0052).
    pub raised_frames: Vec<u32>,
    /// Frames sent to the bottom since the renderer last looked.
    pub lowered_frames: Vec<u32>,
    /// The Workplace Shell's desktop frame (`WrpSetDesktopWindow`,
    /// ADR-0190; 0: none): kept below every other frame, also when it is
    /// activated or raised, and named in each update to the desktop
    /// server, which keeps it below every program's frames.
    /// The Task Bar's frame (`WrpSetTaskbarWindow`, ADR-0192; 0: none):
    /// kept on top of every other frame, as the desktop frame is kept below.
    pub taskbar_frame: u32,
    /// The strip of the screen the Task Bar holds: its edge
    /// (`WRP_EDGE_*`) and thickness in pels (ADR-0192).
    pub taskbar_strip: Option<(u32, u32)>,
    /// The frames' buttons on the Task Bar, in its frame's coordinates
    /// (`WrpSetTaskbarButtonRect`, ADR-0216), at most
    /// `MAX_TASKBAR_BUTTONS`. Mostly other programs' frames.
    pub taskbar_buttons: Vec<(u32, super::pm_rect::Rectl)>,
    /// The session's work area as the desktop server last gave it
    /// (`ServerMsg::WorkArea`, desktop coordinates, top-left origin).
    pub session_work_area: Option<(i32, i32, u32, u32)>,
    /// The session's Task Bar frame (`ServerMsg::WorkArea`), maybe another
    /// program's: Ctrl+Esc's window list goes to it (ADR-0192). 0: none.
    pub session_taskbar: u32,
    pub desktop_frame: u32,
    /// The dialogs being made from their templates (`pm_dlgbuild.rs`), by
    /// their windows.
    pub dialog_builds: HashMap<u32, super::pm_dlgbuild::DialogBuild>,
    /// The session's desktop size once it changed from the one this
    /// process started with (`ServerMsg::Resized`, the in-process
    /// desktop's window resized; round five S2): what `SV_CXSCREEN` /
    /// `SV_CYSCREEN` give.
    pub session_desktop: Option<(u32, u32)>,
    /// Frames an API call raised or lowered (on a vCPU thread, or the link
    /// thread answering another program): sent in the `Report` that follows
    /// the call, not in the renderer's next update, so that the server has
    /// them before the program goes on (ADR-0108).
    pub reported_raised: Vec<u32>,
    pub reported_lowered: Vec<u32>,
    /// This process's desktop slot (`None`: no desktop server).
    pub handle_slot: Option<u32>,
    /// The session's active frame as the desktop server last said, which
    /// may be another program's (ADR-0052 phase B).
    pub session_active: u32,
    /// The newest report of this program's active frame made to the
    /// desktop server (ADR-0108; `pm_minmax.rs`).
    pub activation_sent: crate::desktop::proto::Activation,
    /// The active frame was activated again on purpose since that report.
    pub activation_claimed: bool,
    /// Messages this program's threads send to other programs' windows,
    /// in progress (`pm_remote.rs`).
    pub remote_sends: super::pm_remote::RemoteSends,
    /// The sends between this program's threads (`pm_send.rs`).
    pub own_sends: super::pm_send::OwnSends,
    /// Open window enumerations (`pm_enum.rs`).
    pub enums: super::pm_enum::EnumTable,
    /// The link to the session's desktop server, for what the window
    /// manager tells it without waiting (switch-list entries of frames,
    /// ADR-0056); `None` for an in-process desktop.
    pub session_link: Option<Arc<crate::desktop::client::DesktopLink>>,
    /// The switch handles the window list (`SC_TASKMANAGER`) shows, by
    /// item (`pm_switch.rs`).
    pub window_list: Vec<u32>,
    /// While the GUI thread handles an event from the desktop server: its
    /// token, given to the input events it queues (ADR-0052).
    pub input_tag: Option<u64>,
    /// An input event took `input_tag`.
    pub input_tag_used: bool,
    /// Message queues whose thread read input and has not looked for its
    /// next message since: it is still at work on it (ADR-0215).
    pub(super) handling: HashSet<u32>,
    /// Acknowledges the desktop server's input once read (`None`: no server).
    pub input_ack: Option<super::pm_input::InputAck>,
    /// Windows that have been sent `WM_DESTROY` and are waiting to be
    /// removed (`pm_destroy.rs`).
    pub(super) destroying: HashSet<u32>,
    /// Minimized or hidden frame → the frames it owns that it hid then;
    /// shown again once it is visible and not minimized
    /// (`WindowManager::sync_owned_frames`).
    pub(super) hidden_with_owner: HashMap<u32, Vec<u32>>,
    /// The frame showing a VIO program's text screen on the PM desktop
    /// (`vio_frame.rs`); 0 when the program is not windowed.
    pub vio_frame: u32,
    /// Columns and rows of the VIO screen the VIO frame was last fitted to
    /// (`WindowManager::fit_vio_frame`).
    pub vio_screen: (u16, u16),
    /// The size of the VIO window's text cells (system menu Font Size,
    /// `WindowManager::set_vio_cell`).
    pub vio_cell: super::vio_frame::CellSize,
    /// The height of the VIO screen's own cells (its text mode's, round
    /// nine C1), which a VIO window's default Font Size follows.
    pub vio_screen_cell_h: u8,
    /// The session's HiDPI scales (ADR-0159), set by the GUI when it starts;
    /// not applied to drawing yet.
    pub session_scale: crate::gui::scale::SessionScale,
    /// The system-modal window (`pm_sysmodal.rs`).
    pub system_modal: super::pm_sysmodal::SystemModal,
    /// Help Manager instances and the windows associated with them
    /// (`helpmgr.rs`).
    pub help: super::helpmgr::HelpRegistry,
    /// The input method calls' state (im32.rs).
    pub im32: super::im32::Im32,
    /// The help windows' viewers (`pm_helpview.rs`).
    pub help_views: super::pm_helpview::HelpViews,
    /// The frame the GUI thread is moving or sizing (by the pointer or the
    /// keyboard): its text controls draw no caret meanwhile.
    pub tracked_frame: Option<u32>,
    /// The system colours (`WinQuerySysColor` / `WinSetSysColors`,
    /// `pm_syscolor.rs`); presentation spaces share it.
    pub sys_colors: Arc<super::pm_syscolor::SysColorTable>,
    /// Key, button and pointer state (`WinGetKeyState`,
    /// `WinGetPhysKeyState`, `WinQueryPointerPos`; `pm_keystate.rs`).
    pub key_state: super::pm_keystate::InputState,
    /// Owner-draw requests waiting to be sent to the owners of controls
    /// (`pm_owner.rs`): `WM_MEASUREITEM`, `WM_DRAWITEM`, `BN_PAINT`.
    pub owner_calls: VecDeque<super::pm_owner::OwnerCall>,
    /// `WinPopupMenu` requests waiting for their owner's `WM_INITMENU`
    /// (`pm_sysmenu.rs`), by menu window.
    pub pending_popups: HashMap<u32, crate::gui::message::PopupRequest>,
    /// Drag and drop: string handles, `DRAGINFO`s, the running drag
    /// (`pm_drag.rs`).
    pub drag: super::pm_drag::DragTable,
    /// Guest memory blocks of destroyed windows (container arenas) for the
    /// loader to give back to the memory manager, whose lock is never
    /// taken under this one (ADR-0043).
    pub pending_guest_frees: Vec<u32>,
    /// The windows destroyed since the loader last looked, whose
    /// stand-ins it releases (`Loader::release_kept_by_destroyed`, round
    /// thirty-six).
    pub destroyed: Vec<u32>,
    /// Message queues whose thread is running owner-draw calls now.
    pub owner_drawing: HashSet<u32>,
    /// Hooks (`WinSetHook`) and the per-thread state of hook and send
    /// calls (`pm_hook.rs`).
    pub hooks: super::pm_hook::HookTable,
    /// `WinLockVisRegions`: the thread that holds the visible regions, and
    /// how many times (`pm_vislock.rs`).
    pub(super) vis_lock: Option<(u32, u32)>,
    /// The window `WinLockWindowUpdate` locked (0 = none; `pm_paint.rs`).
    pub update_locked: u32,
    /// The thread that locked it: its end unlocks it.
    pub update_locker: u32,
    /// Windows `WinEnableWindowUpdate(FALSE)` disabled: drawing into them
    /// or their descendants is not presented.
    pub update_disabled: std::collections::HashSet<u32>,
    /// MLEs that do not show what changes (`MLM_DISABLEREFRESH`).
    pub refresh_disabled: std::collections::HashSet<u32>,
    /// The standard file and font dialogs and the file lists they handed
    /// out (`pm_stddlg.rs`).
    pub std_dialogs: super::pm_stddlg::StdDialogs,
    /// The process's atom tables, the system table included (`pm_atom.rs`).
    pub atoms: super::pm_atom::AtomTables,
    /// The process's switch list (`pm_switch.rs`).
    pub switch_list: super::pm_switch::SwitchList,
    /// Applications started with `WinStartApp` (`pm_startapp.rs`).
    pub apps: super::pm_startapp::AppTable,
    /// `WinStartApp`'s options for this process's first frame, until it
    /// takes them (`pm_startapp.rs`).
    pub start_options: Option<super::pm_startapp::StartOptions>,
    /// The frame that took [`Self::start_options`] while its client's
    /// WM_CREATE runs, and the options: given back when the client refuses
    /// its creation (code review of round twelve).
    pub start_given: Option<(u32, super::pm_startapp::StartOptions)>,
}

/// The caret of a text control as last painted, in the surface coordinates
/// of its frame (origin bottom-left, x from the inside of the left border).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextCaret {
    /// The control.
    pub hwnd: u32,
    /// The frame whose surface it is drawn in.
    pub frame: u32,
    /// The text line the caret is in: left, bottom, width and height.
    pub line: (i32, i32, i32, i32),
    /// The caret's offset from the left of `line`.
    pub cursor: i32,
    /// The face and colours the control draws its text in (its
    /// `PP_FONTNAMESIZE`, `PP_FOREGROUNDCOLOR` and field colour): an input
    /// method's composition is drawn in them (ADR-0197 addendum, round six).
    pub face: crate::gui::font::FontSpec,
    pub fg: u32,
    pub bg: u32,
}

impl Default for WindowManager {
    fn default() -> Self { Self::new() }
}

thread_local! {
    /// Whether this host thread makes API calls for the guest (a vCPU
    /// thread, or the desktop link's thread answering other programs):
    /// its stacking changes go in the `Report` after the call (ADR-0108).
    static API_THREAD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Mark this host thread as one that makes the guest's API calls.
pub fn set_api_thread(on: bool) {
    API_THREAD.with(|t| t.set(on));
}

fn on_api_thread() -> bool {
    API_THREAD.with(|t| t.get())
}

/// Add `frame` to a list of raised or lowered frames: once, at its end,
/// the oldest dropped past `MAX_RAISED_FRAMES`.
fn note_frame(list: &mut Vec<u32>, frame: u32) {
    list.retain(|&h| h != frame);
    if list.len() >= MAX_RAISED_FRAMES { list.remove(0); }
    list.push(frame);
}

/// How deep embedded dialogs are followed when hit-testing (deeper ones
/// are not reached; Warpine's limit).
pub const MAX_DIALOG_NESTING: usize = 64;

impl WindowManager {
    pub fn new() -> Self {
        WindowManager {
            classes: HashMap::new(),
            windows: HashMap::new(),
            ps_map: HashMap::new(),
            msg_queues: HashMap::new(),
            frame_to_client: HashMap::new(),
            tid_to_hmq: HashMap::new(),
            gui_tx: None,
            timers: HashMap::new(),
            null_timer_queues: HashMap::new(),
            clip: Default::default(),
            error_infos: std::collections::HashMap::new(),
            user_msgs: HashMap::new(),
            user_datatypes: HashMap::new(),
            capture: Default::default(),
            track_held: HashMap::new(),
            mult_minmax: HashMap::new(),
            place: Default::default(),
            notices: Default::default(),
            loaded_procedures: Default::default(),
            msg_interest: Default::default(),
            message_input: Default::default(),
            filter_checks: Default::default(),
            interest_asked: HashMap::new(),
            find_word: HashMap::new(),
            playback: Default::default(),
            tracks: HashMap::new(),
            desktop_outline: None,
            desktop_outline_changed: false,
            accel_tables: HashMap::new(),
            window_accel: HashMap::new(),
            frame_resources: HashMap::new(),
            pending_pointer_frees: Vec::new(),
            queue_accel: HashMap::new(),
            dde_inits: Default::default(),
            accel_codepages: HashMap::new(),
            frame_flash: Default::default(),
            next_hwnd: 0x1000,
            next_hps: FIRST_HPS,
            next_hmq: 0x3000,
            next_haccel: FIRST_HACCEL,
            z_order: Vec::new(),
            focus: Default::default(),
            pressed_control: 0,
            dialog_drag: None,
            dialog_key_move: None,
            drag_pointer: (0, 0),
            cursor_rate_ms: super::constants::CARET_BLINK_MS as u32,
            first_scroll_rate_ms: super::constants::DRAG_SCROLL_MS as u32,
            scroll_rate_ms: super::constants::DRAG_SCROLL_MS as u32,
            sys_values: HashMap::new(),
            menu_hover_wait: None,
            alt_alone: false,
            cursors: HashMap::new(),
            cursor_blink_off: false,
            text_caret: None,
            dirty: HashSet::new(),
            surfaces: HashMap::new(),
            keep_minimized: false,
            minimized_surfaces: HashMap::new(),
            bitmaps: HashMap::new(),
            named_pictures: HashMap::new(),
            bitmap_pels: 0,
            bitmap_host_px: 0,
            regions: Default::default(),
            palettes: Default::default(),
            dcs: HashMap::new(),
            print_jobs: HashMap::new(),
            spool_handles: Default::default(),
            metafiles: Default::default(),
            next_hbm: 0x7000,
            next_hdc: 0x6000,
            input: Default::default(),
            hit_ask: None,
            input_seq: 0,
            input_tag: None,
            raised_frames: Vec::new(),
            taskbar_frame: 0,
            taskbar_strip: None,
            taskbar_buttons: Vec::new(),
            session_work_area: None,
            session_taskbar: 0,
            desktop_frame: 0,
            dialog_builds: HashMap::new(),
            session_desktop: None,
            lowered_frames: Vec::new(),
            reported_raised: Vec::new(),
            reported_lowered: Vec::new(),
            handle_slot: None,
            session_active: 0,
            activation_sent: Default::default(),
            activation_claimed: false,
            remote_sends: Default::default(),
            own_sends: Default::default(),
            enums: Default::default(),
            session_link: None,
            window_list: Vec::new(),
            input_tag_used: false,
            input_ack: None,
            handling: HashSet::new(),
            im32: Default::default(),
            destroying: HashSet::new(),
            hidden_with_owner: HashMap::new(),
            vio_frame: 0,
            vio_screen: (0, 0),
            vio_cell: super::vio_frame::VIO_DEFAULT_CELL,
            vio_screen_cell_h: super::vio_frame::VIO_CELL_H as u8,
            session_scale: Default::default(),
            system_modal: Default::default(),
            help: Default::default(),
            help_views: Default::default(),
            tracked_frame: None,
            sys_colors: Default::default(),
            key_state: Default::default(),
            owner_calls: VecDeque::new(),
            pending_popups: HashMap::new(),
            drag: Default::default(),
            pending_guest_frees: Vec::new(),
            destroyed: Vec::new(),
            owner_drawing: HashSet::new(),
            hooks: Default::default(),
            vis_lock: None,
            update_locked: 0,
            update_locker: 0,
            update_disabled: std::collections::HashSet::new(),
            refresh_disabled: std::collections::HashSet::new(),
            std_dialogs: Default::default(),
            atoms: Default::default(),
            switch_list: Default::default(),
            apps: Default::default(),
            start_options: super::pm_startapp::StartOptions::inherited(),
            start_given: None,
        }
    }
    pub fn register_class(&mut self, name: String, pfn_wp: u32, style: u32) {
        self.classes.insert(name.clone(), WindowClass { name, pfn_wp, style, cb_window_data: None });
    }
    /// Record the `cbWindowData` class `name` was registered with.
    pub fn set_class_window_data(&mut self, name: &str, cb: u32) {
        if let Some(c) = self.classes.get_mut(name) { c.cb_window_data = Some(cb); }
    }
    pub fn get_class(&self, name: &str) -> Option<&WindowClass> {
        self.classes.get(name)
    }
    pub fn create_window(&mut self, class_name: String, parent: u32, hmq: u32) -> u32 {
        let h = self.next_hwnd;
        // A handle given again is no destroyed window: its stand-ins are
        // not to be released (code review of round thirty-six).
        if !self.destroyed.is_empty() { self.destroyed.retain(|&d| d != h); }
        let pfn_wp = self.classes.get(&class_name).map(|c| c.pfn_wp).unwrap_or(0);
        self.windows.insert(h, OS2Window {
            handle: h, class_name, pfn_wp, parent, hmq,
            text: String::new(),
            words: Default::default(),
            control_state: HashMap::new(),
            id: 0,
            children: Vec::new(),
            x: 0, y: 0, cx: 0, cy: 0,
            visible: false,
            style: 0,
            listbox_items: Vec::new(),
            listbox_sel: Default::default(),
            owner: 0,
            edit_caret: 0,
            edit_anchor: 0,
            caret_off: false,
            scrollbar: Default::default(),
            edit_scroll: 0,
            view_set: None,
            top_row: 0,
            menu_items: Vec::new(),
            pulldown_of: None,
            menu_hwnd: 0,
            icon: (0, None),
            dialog_dismissed: false,
            dialog_result: 0,
            modal_owner: 0,
            show_when_idle: false,
            own_loop: false,
            focus_saved: 0,
            destroy_on_dismiss: false,
            frame_flags: 0,
            resource_module: super::managers::EXE_RESOURCE_MODULE,
            msgbox_icon: 0,
            message_box: false,
            msgbox_hicon: 0,
            msgbox_notify: 0,
            immovable: false,
            check_state: 0,
            hilite: false,
            update: crate::gui::region::Region::empty(),
            item_height: 0,
            input_type: None,
            item_handles: Vec::new(),
            text_limit: 0,
            mle: Default::default(),
            drawn_state: 0,
            picture: 0,
            combo: None,
            spin: None,
            pres_params: Default::default(),
            slider: None,
            circslider: None,
            valueset: None,
            notebook: None,
            container: None,
            typed_utf8: Default::default(),
        });
        // Register as child of parent
        if parent != 0
            && let Some(parent_win) = self.windows.get_mut(&parent) {
                parent_win.children.push(h);
        }
        self.next_hwnd = self.following_hwnd(h);
        h
    }

    /// Give this process's window handles the prefix of desktop slot `slot`
    /// (ADR-0052): `(slot + 1) << HWND_SLOT_SHIFT` plus a local number, so
    /// handles are unique across the processes of a session. Only before
    /// the first window.
    pub fn set_handle_slot(&mut self, slot: u32) {
        if self.windows.is_empty() && slot < MAX_HANDLE_SLOTS {
            self.next_hwnd = ((slot + 1) << HWND_SLOT_SHIFT) | FIRST_LOCAL_HWND;
            self.handle_slot = Some(slot);
        }
    }

    /// Whether `hwnd` names a window of another program on the session's
    /// desktop: a handle of another desktop slot (ADR-0052 phase B).
    pub fn is_foreign(&self, hwnd: u32) -> bool {
        self.handle_slot.is_some_and(|own| handle_slot(hwnd).is_some_and(|s| s != own))
    }

    /// The active window as `WinQueryActiveWindow` reports it: this
    /// program's active frame, else the session's when that is another
    /// program's.
    pub fn active_window(&self) -> u32 {
        if self.focused_hwnd() != 0 || !self.is_foreign(self.session_active) {
            self.focused_hwnd()
        } else {
            self.session_active
        }
    }

    /// The handle after `h` within its slot's range, skipping handles in
    /// use; the local numbers start over after the last one.
    fn following_hwnd(&self, h: u32) -> u32 {
        let base = h & !HWND_LOCAL_MASK;
        let mut local = h & HWND_LOCAL_MASK;
        for _ in 0..=HWND_LOCAL_MASK {
            local = if local >= HWND_LOCAL_MASK { FIRST_LOCAL_HWND } else { local + 1 };
            if !self.windows.contains_key(&(base | local)) {
                return base | local;
            }
        }
        h.wrapping_add(1)
    }
    pub fn get_window(&self, h: u32) -> Option<&OS2Window> {
        self.windows.get(&h)
    }
    /// How many windows the program has.
    pub fn window_count(&self) -> usize {
        self.windows.len()
    }
    pub fn get_window_mut(&mut self, h: u32) -> Option<&mut OS2Window> {
        self.windows.get_mut(&h)
    }
    /// All windows, in no particular order.
    pub fn windows(&self) -> impl Iterator<Item = &OS2Window> {
        self.windows.values()
    }
    /// All windows with their handles, in no particular order.
    pub fn windows_by_handle(&self) -> impl Iterator<Item = (u32, &OS2Window)> {
        self.windows.iter().map(|(&h, w)| (h, w))
    }
    pub fn get_ps_hwnd(&self, hps: u32) -> u32 {
        self.ps_map.get(&hps).map(|ps| ps.hwnd).unwrap_or(0)
    }
    pub fn create_ps(&mut self, hwnd: u32) -> u32 {
        // No PS for a window that is gone (0, a PS of no window, and the
        // desktop stay allowed; ADR-0191 rule 2, round three): it would
        // outlive the window, which never frees it.
        if hwnd != 0 && hwnd != super::constants::HWND_DESKTOP && !self.is_window(hwnd) { return 0; }
        // Each keeps fonts, segments and colours of Warpine's memory.
        if self.ps_map.len() >= MAX_PRESENTATION_SPACES { return 0; }
        let spaces = &self.ps_map;
        let h = next_free_handle(&mut self.next_hps, FIRST_HPS, |h| spaces.contains_key(&h));
        let codepage = self.queue_codepage(hwnd).unwrap_or(0);
        self.ps_map.insert(h, PresentationSpace::fresh(h, hwnd, codepage, Arc::clone(&self.sys_colors)));
        h
    }
    /// Create a message queue whose codepage starts as `codepage` (the
    /// process codepage at the time of the call).
    pub fn create_mq(&mut self, codepage: u32) -> u32 {
        let h = self.next_hmq;
        self.msg_queues.insert(h, Arc::new(Mutex::new(PM_MsgQueue {
            messages: VecDeque::new(),
            cond: Arc::new(Condvar::new()),
            lock: Arc::new(Mutex::new(false)),
            codepage,
            last_msg_time: 0,
            last_msg_pos: (0, 0),
            last_no_record: false,
            sem_wake: None, sent: VecDeque::new(),
            status_seen: Default::default(),
            reads: 0,
            reading: false,
            pointer: self.key_state.pointer.clone(),
        })));
        self.next_hmq += 1;
        h
    }
    /// The thread whose live message queue is `hmq`.
    pub fn queue_thread(&self, hmq: u32) -> Option<u32> {
        if !self.msg_queues.contains_key(&hmq) { return None; }
        self.tid_to_hmq.iter().find(|&(_, &h)| h == hmq).map(|(&tid, _)| tid)
    }
    /// The live message queue of thread `tid`, if it has one.
    pub fn thread_queue(&self, tid: u32) -> Option<u32> {
        self.tid_to_hmq.get(&tid).copied().filter(|h| self.msg_queues.contains_key(h))
    }

    /// What PM keeps for thread `vcpu` beyond its queue, forgotten when the
    /// thread ends (ADR-0191 addendum, ADR-0193 rule 4): a message held
    /// for `MSGF_TRACK`, the error-info blocks it may free, a drag it was
    /// running. The clipboard it held open closes in `end_thread`, as what
    /// the desktop server has to be told. Its last error and its
    /// pointers are in other managers (forgotten by `end_thread`, vcpu.rs).
    ///
    /// Its error-info blocks go back to the allocator with the guest
    /// blocks pending (`free_pending_guest_blocks`; code review
    /// 2026-12-12: they were forgotten, and so never freed). A drag it was
    /// running has been ended before (`Loader::drag_left`).
    pub fn forget_thread(&mut self, vcpu: u32) {
        self.focus_thread_gone(vcpu);
        self.track_held.remove(&vcpu);
        self.mult_minmax.remove(&vcpu);
        self.defer_places(vcpu);
        self.defer_notices(vcpu);
        self.interest_asked.remove(&vcpu);
        self.enums.forget_thread(vcpu);
        self.find_word.remove(&vcpu);
        if self.playback.playing == Some(vcpu) { self.playback.playing = None; }
        if self.playback.peek_played == Some(vcpu) { self.playback.peek_played = None; }
        let ended: Vec<u32> = self.error_infos.iter().filter(|&(_, &t)| t == vcpu).map(|(&a, _)| a).collect();
        for a in &ended { self.error_infos.remove(a); }
        self.pending_guest_frees.extend(ended);
        self.filter_checks.remove(&vcpu);
        // Nobody else would unlock what it locked.
        if self.update_locked != 0 && self.update_locker == vcpu { self.unlock_updates(); }
        if self.vis_lock.is_some_and(|(t, _)| t == vcpu) { self.vis_lock = None; }
        self.message_input.forget_thread(vcpu);
        self.own_sends.forget_thread(vcpu);
    }

    /// WinDestroyMsgQueue: destroy queue `hmq` of thread `tid`, dropping the
    /// messages still in it; the thread may then create a new one. Fails
    /// (`false`) for a handle that is not `tid`'s live queue — only the
    /// thread that created a queue may destroy it. Windows of the queue
    /// stay; messages posted to them are dropped.
    pub fn destroy_mq(&mut self, tid: u32, hmq: u32) -> bool {
        if self.thread_queue(tid) != Some(hmq) {
            return false;
        }
        self.tid_to_hmq.remove(&tid);
        self.msg_queues.remove(&hmq);
        self.queue_leaves_capture(hmq);
        self.key_state.drop_queue(hmq);
        // Its NULLHANDLE timers end with it; their threads end on their own
        // (joining here could wait on this lock).
        let ids: Vec<u32> = self.null_timer_queues.iter().filter(|&(_, &q)| q == hmq).map(|(&id, _)| id).collect();
        for id in ids {
            self.null_timer_queues.remove(&id);
            if let Some((stop, _)) = self.timers.remove(&(0, id)) { stop.stop(); }
        }
        // Hooks set on the queue go with it, and its owner-draw state
        // (keyed by queue, not window: ADR-0191 addendum).
        self.hooks.drop_queue(hmq);
        self.owner_drawing.remove(&hmq);
        self.handling.remove(&hmq);
        self.im32.drop_queue(hmq);
        self.queue_accel.remove(&hmq);
        // The queue's cursor goes with it.
        if let Some(c) = self.cursors.remove(&hmq) {
            self.mark_dirty(c.hwnd);
        }
        true
    }

    pub fn get_mq(&self, h: u32) -> Option<Arc<Mutex<PM_MsgQueue>>> {
        self.msg_queues.get(&h).cloned()
    }
    pub fn find_hmq_for_hwnd(&self, hwnd: u32) -> Option<u32> {
        if let Some(win) = self.windows.get(&hwnd)
            && win.hmq != 0 {
                return Some(win.hmq);
        }
        // A window of no queue (HWND_DESKTOP, HWND_OBJECT, one made before
        // any queue): the queue of the lowest-numbered thread that has one,
        // the main thread's as a rule (code review 2026-12-04: whichever
        // the hash order gave, so a two-thread program's desktop timer
        // went to either thread; unverified).
        self.tid_to_hmq.iter()
            .filter(|(_, hmq)| self.msg_queues.contains_key(hmq))
            .min_by_key(|(tid, _)| **tid)
            .map(|(_, &hmq)| hmq)
    }
    /// Whether windows of class `class_name` are built-in ones run by the
    /// host (`WC_*`, frames, dialogs, menus).
    pub fn is_builtin_class(class_name: &str) -> bool {
        super::pm_query::class_atom_of_window_class(class_name).is_some()
    }

    /// Reverse lookup: given a client hwnd, find the frame hwnd.
    /// Returns the client hwnd itself if no mapping exists.
    pub fn client_to_frame(&self, client_hwnd: u32) -> u32 {
        self.frame_to_client.iter()
            .find(|&(_, &client)| client == client_hwnd)
            .map(|(&frame, _)| frame)
            .unwrap_or(client_hwnd)
    }

    /// Stop all running timers; their threads, to be waited for without
    /// this lock, which one that just woke is waiting for.
    #[must_use]
    pub fn stop_all_timers(&mut self) -> Vec<std::thread::JoinHandle<()>> {
        self.null_timer_queues.clear();
        self.timers.drain().filter_map(|(_, (stop, thread))| { stop.stop(); thread }).collect()
    }

    /// Register accelerator table `entries` and return its handle, or 0
    /// (NULLHANDLE) when the process holds `MAX_ACCEL_TABLES` already.
    /// Handles count up from `FIRST_HACCEL`, wrap, and skip the ones in
    /// use (code review 2026-12-04: the count was unbounded and the
    /// handle overflowed).
    pub fn add_accel_table(&mut self, entries: Vec<AccelEntry>) -> u32 {
        if self.accel_tables.len() >= MAX_ACCEL_TABLES { return 0; }
        let tables = &self.accel_tables;
        let h = next_free_handle(&mut self.next_haccel, FIRST_HACCEL, |h| tables.contains_key(&h));
        self.accel_tables.insert(h, entries);
        h
    }

    pub fn set_window_accel(&mut self, hwnd: u32, haccel: u32) {
        if haccel == 0 {
            self.window_accel.remove(&hwnd);
        } else {
            self.window_accel.insert(hwnd, haccel);
        }
    }

    /// The accelerator table of queue `hmq`, or none.
    pub fn set_queue_accel(&mut self, hmq: u32, haccel: u32) {
        if haccel == 0 { self.queue_accel.remove(&hmq); } else { self.queue_accel.insert(hmq, haccel); }
    }

    pub fn translate_accel(&self, hwnd: u32, key: u16, flags: u16) -> Option<u16> {
        let haccel = self.window_accel.get(&hwnd)?;
        let entries = self.accel_tables.get(haccel)?;
        for entry in entries {
            if entry.key == key && (entry.flags & flags) == entry.flags {
                return Some(entry.cmd);
            }
        }
        None
    }

    /// Class name of dialog windows created from a `DLGTEMPLATE`.
    pub const DIALOG_CLASS: &'static str = "#Dialog";

    /// Whether `hwnd` is a dialog: a window whose controls are its own
    /// children (it has no client window). A dialog on the desktop is a
    /// frame with its own surface; one whose parent is another window is
    /// embedded in it ([`Self::is_embedded_dialog`]).
    pub fn is_dialog(&self, hwnd: u32) -> bool {
        self.windows.get(&hwnd).is_some_and(|w| w.class_name == Self::DIALOG_CLASS)
    }

    /// Whether `hwnd` is a dialog whose parent is another window (not the
    /// desktop): a child window like any other, positioned relative to its
    /// parent and drawn into the surface of the frame it lies in, without a
    /// surface, Z-order place or chrome of its own (ADR-0042) — as PM clips
    /// a dialog to the window it is a child of (a notebook page, a dialog
    /// in a client window).
    pub fn is_embedded_dialog(&self, hwnd: u32) -> bool {
        self.windows.get(&hwnd).is_some_and(|w| {
            w.class_name == Self::DIALOG_CLASS && w.parent != hwnd && self.windows.contains_key(&w.parent)
        })
    }

    /// Whether `hwnd` is a dialog on the desktop: a frame with its own surface.
    pub fn is_top_dialog(&self, hwnd: u32) -> bool {
        self.is_dialog(hwnd) && !self.is_embedded_dialog(hwnd)
    }

    /// Whether `hwnd` lies on a dialog's surface: in a dialog, or on a
    /// notebook's page (a page window is the notebook's child and paints
    /// the dialog background, as the Workplace Shell's Settings pages do in
    /// a frame of their own; Warpine's reading, unverified).
    pub fn on_dialog_surface(&self, hwnd: u32) -> bool {
        if self.in_dialog(hwnd) { return true; }
        let mut h = hwnd;
        for _ in 0..=self.windows.len() {
            let Some(w) = self.windows.get(&h) else { return false };
            if h != hwnd && w.class_name == super::pm_notebook::CLASS_NOTEBOOK { return true; }
            if w.parent == h || !self.windows.contains_key(&w.parent) { return false; }
            h = w.parent;
        }
        false
    }

    /// Whether `hwnd` lies in a dialog: it is one, or one is among its
    /// ancestors.
    pub fn in_dialog(&self, hwnd: u32) -> bool {
        let mut h = hwnd;
        for _ in 0..=self.windows.len() {
            if self.is_dialog(h) { return true; }
            match self.windows.get(&h) {
                Some(w) if w.parent != h && self.windows.contains_key(&w.parent) => h = w.parent,
                _ => return false,
            }
        }
        false
    }

    /// Whether `hwnd` is, or lies in, an embedded dialog that is hidden
    /// (ADR-0042): it must not draw over the window it is embedded in.
    pub fn in_hidden_embedded_dialog(&self, hwnd: u32) -> bool {
        let mut h = hwnd;
        for _ in 0..=self.windows.len() {
            let Some(w) = self.windows.get(&h) else { return false };
            if self.is_embedded_dialog(h) && !w.visible { return true; }
            if w.parent == h || !self.windows.contains_key(&w.parent) { return false; }
            h = w.parent;
        }
        false
    }

    /// Whether `hwnd` is a frame with its own surface: a frame with a
    /// client, or a frame or a dialog on the desktop.
    pub fn is_frame(&self, hwnd: u32) -> bool {
        self.frame_to_client.contains_key(&hwnd) || self.is_top_dialog(hwnd) || self.is_bare_frame(hwnd)
    }

    /// Whether `hwnd` is a frame on the desktop without a client.
    fn is_bare_frame(&self, hwnd: u32) -> bool {
        self.windows.get(&hwnd).is_some_and(|w| w.class_name == super::pm_frame::FRAME_CLASS
            && matches!(w.parent, 0 | super::constants::HWND_DESKTOP)) && !self.frame_to_client.contains_key(&hwnd)
    }

    /// The window under which `frame`'s controls live: its client, or the
    /// dialog or the frame without one itself.
    pub fn control_root(&self, frame: u32) -> Option<u32> {
        match self.frame_to_client.get(&frame) {
            Some(&client) => Some(client),
            None => self.is_frame(frame).then_some(frame),
        }
    }

    /// Walk up the parent chain to find the frame window `hwnd` draws into:
    /// the nearest dialog on the desktop, or the frame of the nearest client
    /// window (an embedded dialog draws into the frame it lies in).
    ///
    /// Returns `hwnd` itself when there is no frame above it (a frame, or a
    /// window whose parent is the desktop or another pseudo window).
    pub fn find_frame_for_hwnd(&self, hwnd: u32) -> u32 {
        let mut h = hwnd;
        loop {
            if self.is_top_dialog(h) { return h; }
            let parent = match self.windows.get(&h) { Some(w) => w.parent, None => return h };
            if self.frames_its_children(parent) { return parent; }
            if !self.windows.contains_key(&parent) { return h; }
            h = parent;
        }
    }

    /// Compute the rectangle of `hwnd` in the coordinates of its frame's
    /// surface, bottom-left origin: relative to the client area of a
    /// standard frame, or to a dialog's surface, which starts inside the
    /// dialog's left border (control positions are relative to the dialog
    /// window, border included, as in PM).
    ///
    /// The caller can pass these directly as `(x1=x, y1=y, x2=x+cx, y2=y+cy)`.
    ///
    /// Returns `(x, y, cx, cy)`.
    pub fn get_abs_rect_in_frame(&self, hwnd: u32) -> (i32, i32, i32, i32) {
        let (cx, cy) = self.windows.get(&hwnd)
            .map(|w| (w.cx, w.cy)).unwrap_or((0, 0));
        let mut ax = 0i32;
        let mut ay = 0i32;
        let mut h = hwnd;
        while let Some(win) = self.windows.get(&h) {
            if self.is_top_dialog(h) {
                if h != hwnd {
                    ax -= super::constants::frame_border_width(win.frame_flags);
                }
                break;
            }
            ax += win.x;
            ay += win.y;
            let parent = win.parent;
            if parent == 0 { break; }
            if self.frames_its_children(parent) { break; }
            h = parent;
        }
        (ax, ay, cx, cy)
    }

    /// WinQueryWindow: the window related to `hwnd` by `code` (`QW_*`), or 0.
    ///
    /// A parent's `children` list runs bottom to top (a new window goes on
    /// top of its siblings), so `QW_TOP` is its last entry and `QW_NEXT`
    /// (the next window down) the entry before `hwnd`.
    pub fn query_window(&self, hwnd: u32, code: i32) -> u32 {
        use super::constants::{QW_BOTTOM, QW_FRAMEOWNER, QW_NEXT, QW_OWNER, QW_PARENT, QW_PREV, QW_TOP};
        let Some(w) = self.windows.get(&hwnd) else { return 0 };
        if code == QW_FRAMEOWNER { return self.frame_owner(hwnd); }
        let siblings = || self.windows.get(&w.parent).map(|p| p.children.as_slice()).unwrap_or(&[]);
        let children = w.children.as_slice();
        let pos = || siblings().iter().position(|&h| h == hwnd);
        match code {
            QW_PARENT => w.parent,
            QW_OWNER => w.owner,
            QW_TOP => children.last().copied().unwrap_or(0),
            QW_BOTTOM => children.first().copied().unwrap_or(0),
            QW_NEXT => pos().and_then(|i| i.checked_sub(1)).map_or(0, |i| siblings()[i]),
            QW_PREV => pos().and_then(|i| siblings().get(i + 1).copied()).unwrap_or(0),
            _ => 0,
        }
    }

    pub fn find_child_by_id(&self, parent: u32, id: u32) -> Option<u32> {
        if let Some(win) = self.windows.get(&parent) {
            for &child_hwnd in &win.children {
                if let Some(child) = self.windows.get(&child_hwnd)
                    && child.id == id {
                        return Some(child_hwnd);
                }
            }
        }
        None
    }

    /// Visible built-in controls (`WC_*` windows without a guest window
    /// procedure) below `hwnd`, in paint order: parents before children,
    /// siblings in creation order.
    pub fn builtin_control_descendants(&self, hwnd: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = self.windows.get(&hwnd)
            .map(|w| w.children.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(h) = stack.pop() {
            let Some(w) = self.windows.get(&h) else { continue };
            // A hidden window hides its children; a dialog owned by this
            // window draws its controls into its own surface.
            if !w.visible || self.is_dialog(h) { continue; }
            // Subclassed controls too: their procedure passes messages on
            // to the built-in one (pm_window.rs).
            if w.class_name.starts_with("WC_") {
                out.push(h);
            }
            stack.extend(w.children.iter().rev().copied());
        }
        // A dropped combination box list lies over the controls below it:
        // painted last, hit first (pm_combo.rs).
        if out.iter().any(|&h| self.is_dropped_list(h)) {
            let (dropped, rest): (Vec<u32>, Vec<u32>) = out.into_iter().partition(|&h| self.is_dropped_list(h));
            out = rest;
            out.extend(dropped);
        }
        out
    }

    /// The built-in controls under `hwnd` that the pointer can hit, in paint
    /// order: [`Self::builtin_control_descendants`], each visible embedded
    /// dialog's controls coming after the controls before it.
    pub fn hit_controls(&self, hwnd: u32) -> Vec<u32> {
        let mut out = Vec::new();
        self.collect_hit_controls(hwnd, &mut out, 0);
        out
    }

    fn collect_hit_controls(&self, hwnd: u32, out: &mut Vec<u32>, depth: usize) {
        // Nesting is bounded (code review 2026-12-03: by the number of
        // windows, tens of thousands of nested dialogs overflowed the stack).
        if depth > MAX_DIALOG_NESTING { return; }
        let mut placed = self.builtin_control_descendants(hwnd);
        for d in self.embedded_dialogs(hwnd) {
            let mut inner = Vec::new();
            self.collect_hit_controls(d, &mut inner, depth + 1);
            placed.extend(inner);
        }
        out.extend(placed);
    }

    /// The visible dialogs embedded under `hwnd` (not inside one another),
    /// bottom to top: they paint over what lies below them.
    pub fn embedded_dialogs(&self, hwnd: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = self.windows.get(&hwnd)
            .map(|w| w.children.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(h) = stack.pop() {
            let Some(w) = self.windows.get(&h) else { continue };
            if !w.visible || self.is_top_dialog(h) { continue; }
            if self.is_dialog(h) {
                out.push(h);
                continue;
            }
            stack.extend(w.children.iter().rev().copied());
        }
        out
    }

    /// The topmost visible embedded dialog under `root` (of frame `frame`)
    /// containing surface point `(x, y)`, with the point in its coordinates.
    pub fn embedded_dialog_at(&self, root: u32, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        self.embedded_dialog_at_depth(root, x, y, 0)
    }

    fn embedded_dialog_at_depth(&self, root: u32, x: i32, y: i32, depth: usize) -> Option<(u32, i32, i32)> {
        if depth > MAX_DIALOG_NESTING { return None; }
        self.embedded_dialogs(root).into_iter().rev().find_map(|d| {
            let (ax, ay, cx, cy) = self.get_abs_rect_in_frame(d);
            if !(x >= ax && x < ax + cx && y >= ay && y < ay + cy) { return None; }
            // A dialog inside it lies on top.
            Some(self.embedded_dialog_at_depth(d, x, y, depth + 1).unwrap_or((d, x - ax, y - ay)))
        })
    }

    /// The window holding the text of `hwnd`: the entry field of a
    /// combination box or spin button, else `hwnd` itself.
    pub fn text_window(&self, hwnd: u32) -> u32 {
        let w = self.windows.get(&hwnd);
        // A frame's title bar shows the frame's text (ADR-0142).
        if let Some(w) = w && w.id == super::constants::FID_TITLEBAR && w.class_name == "WC_TITLEBAR"
            && (self.frame_to_client.contains_key(&w.parent) || self.is_dialog(w.parent)) {
            return w.parent;
        }
        w.and_then(|w| w.combo.map(|c| c.entry).or_else(|| w.spin.as_ref().map(|s| s.entry)))
            .unwrap_or(hwnd)
    }

    /// The window that takes the keyboard focus for `hwnd`: the entry field
    /// of a combination box (also for its list) or of a spin button, else
    /// `hwnd` itself.
    pub fn focus_window_for(&self, hwnd: u32) -> u32 {
        match self.combo_of(hwnd) {
            Some(combo) => self.text_window(combo),
            None => self.text_window(hwnd),
        }
    }

    /// Whether `hwnd` is a push button (a `WC_BUTTON` of kind
    /// `BS_PUSHBUTTON` or `BS_NOTEBOOKBUTTON`).
    pub fn is_push_button(&self, hwnd: u32) -> bool {
        self.windows.get(&hwnd).is_some_and(|w| {
            w.class_name == "WC_BUTTON" && super::pm_button::is_push_kind(w.style)
        })
    }

    /// Whether `hwnd` can hold the keyboard focus: an enabled, visible
    /// entry field, MLE, list box, button, value set, notebook or slider
    /// (not a read-only one).
    pub fn can_take_focus(&self, hwnd: u32) -> bool {
        use super::constants::{SLS_READONLY, WS_DISABLED};
        self.windows.get(&hwnd).is_some_and(|w| {
            w.visible && w.style & WS_DISABLED == 0
                && (matches!(w.class_name.as_str(), "WC_ENTRYFIELD" | "WC_MLE" | "WC_LISTBOX" | "WC_BUTTON"
                                                    | "WC_VALUESET" | "WC_NOTEBOOK" | "WC_CONTAINER")
                    || (w.class_name == "WC_SLIDER" && w.style & SLS_READONLY == 0)
                    || self.is_guest_control(hwnd))
        })
    }

    /// Whether `hwnd` is a control of the application's own class (a
    /// window procedure in the guest, not a built-in class, a frame or a
    /// dialog): in a dialog it takes the focus and Tab like a built-in one
    /// (Warpine does not ask it `WM_QUERYDLGCODE` for that).
    pub fn is_guest_control(&self, hwnd: u32) -> bool {
        self.windows.get(&hwnd).is_some_and(|w| {
            w.pfn_wp != 0 && !w.class_name.starts_with("WC_") && !self.is_frame(hwnd) && !self.is_dialog(hwnd)
        })
    }

    /// The items of `dialog` in order: its built-in controls
    /// ([`Self::builtin_control_descendants`]) and controls of the
    /// application's own classes.
    pub fn dialog_items(&self, dialog: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = self.windows.get(&dialog)
            .map(|w| w.children.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(h) = stack.pop() {
            let Some(w) = self.windows.get(&h) else { continue };
            if !w.visible || self.is_dialog(h) { continue; }
            if w.class_name.starts_with("WC_") || self.is_guest_control(h) {
                out.push(h);
            }
            stack.extend(w.children.iter().rev().copied());
        }
        out
    }

    /// The controls of `dialog` that Tab visits, in order: `WS_TABSTOP`
    /// controls that can take the focus.
    pub fn tab_stops(&self, dialog: u32) -> Vec<u32> {
        use super::constants::WS_TABSTOP;
        self.dialog_items(dialog).into_iter().filter(|&h| {
            self.can_take_focus(h) && self.windows[&h].style & WS_TABSTOP != 0
        }).collect()
    }

    /// The window whose controls Tab cycles through from `dialog`: the
    /// outermost dialog `dialog` is embedded in (a notebook page in a
    /// dialog: that dialog), else `dialog` itself. When that dialog is
    /// itself embedded in a window that is not a dialog (a client), the
    /// control root of the frame around it (the client), so Tab crosses
    /// between the dialog and the controls around it (ADR-0069).
    pub fn tab_scope(&self, dialog: u32) -> u32 {
        let mut scope = dialog;
        let mut at = dialog;
        // Bounded: a parent chain is never longer than the window table.
        for _ in 0..self.windows.len() {
            let Some(w) = self.windows.get(&at) else { break };
            if w.parent == at || w.parent == 0 { break; }
            at = w.parent;
            if self.is_dialog(at) {
                scope = at;
            }
            if !self.is_embedded_dialog(at) && self.is_dialog(at) { break; }
        }
        if self.is_embedded_dialog(scope)
            && let Some(root) = self.control_root(self.find_frame_for_hwnd(scope))
        {
            return root;
        }
        scope
    }

    /// The tab stop after the focus window (before it when `backward`)
    /// among the controls of `scope` and of the dialogs embedded in it,
    /// wrapping around, when `scope` is a window that is not a dialog, has
    /// shown embedded dialogs and holds the focus (ADR-0069): Tab from a
    /// client's control into an embedded dialog. `None` otherwise.
    pub fn tab_around_embedded_dialogs(&self, scope: u32, backward: bool) -> Option<u32> {
        if self.is_dialog(scope) || self.embedded_dialogs(scope).is_empty() { return None; }
        let controls = self.tab_items(scope);
        let at = controls.iter().position(|&h| h == self.focus_hwnd())?;
        self.tab_step(&controls, Some(at), backward)
    }

    fn tab_step(&self, controls: &[u32], at: Option<usize>, backward: bool) -> Option<u32> {
        use super::constants::WS_TABSTOP;
        step_from(controls, at, backward, |h| {
            self.can_take_focus(h) && self.windows[&h].style & WS_TABSTOP != 0
        })
    }

    /// The items Tab visits in `dialog` (or another window, ADR-0069):
    /// [`Self::dialog_items`], with the
    /// controls of the shown dialogs embedded in it (a notebook's top
    /// page) in their place.
    pub fn tab_items(&self, dialog: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack: Vec<u32> = self.windows.get(&dialog)
            .map(|w| w.children.iter().rev().copied().collect()).unwrap_or_default();
        while let Some(h) = stack.pop() {
            let Some(w) = self.windows.get(&h) else { continue };
            if !w.visible || self.is_top_dialog(h) { continue; }
            if !self.is_dialog(h) && (w.class_name.starts_with("WC_") || self.is_guest_control(h)) {
                out.push(h);
            }
            stack.extend(w.children.iter().rev().copied());
        }
        out
    }

    /// The tab stop after the focus window (before it when `backward`),
    /// wrapping around; the first (last) tab stop when the focus is
    /// elsewhere. `None` when `dialog` has no tab stops. Tab crosses into
    /// and out of the dialogs embedded in the dialog ([`Self::tab_scope`],
    /// [`Self::tab_items`]).
    pub fn next_tab_stop(&self, dialog: u32, backward: bool) -> Option<u32> {
        let controls = self.tab_items(self.tab_scope(dialog));
        let at = controls.iter().position(|&h| h == self.focus_hwnd());
        self.tab_step(&controls, at, backward)
    }

    /// The control after the focus window (before it when `backward`) in
    /// its group, wrapping around: the controls of `dialog` from one
    /// `WS_GROUP` control up to the next, those that can take the focus.
    /// `None` when the focus is not in `dialog` or alone in its group.
    pub fn next_in_group(&self, dialog: u32, backward: bool) -> Option<u32> {
        use super::constants::WS_GROUP;
        let controls = self.dialog_items(dialog);
        let at = controls.iter().position(|&h| h == self.focus_hwnd())?;
        let range = group_range(&controls, at, |h| self.windows[&h].style & WS_GROUP != 0);
        let start = range.start;
        step_from(&controls[range], Some(at - start), backward, |h| self.can_take_focus(h))
            .filter(|&h| h != self.focus_hwnd())
    }

    /// The control that first gets the focus in `dialog`: `preferred` (the
    /// template's choice) if it can take the focus, else the first tab stop,
    /// else the first control that can take the focus.
    pub fn initial_dialog_focus(&self, dialog: u32, preferred: Option<u32>) -> Option<u32> {
        preferred.map(|h| self.focus_window_for(h)).filter(|&h| self.can_take_focus(h))
            .or_else(|| self.tab_stops(dialog).first().copied())
            .or_else(|| self.dialog_items(dialog).into_iter().find(|&h| self.can_take_focus(h)))
    }

    /// The default push button (`BS_DEFAULT`) of `dialog`, if it has one.
    pub fn default_button(&self, dialog: u32) -> Option<u32> {
        use super::constants::{BS_DEFAULT, WS_DISABLED};
        self.builtin_control_descendants(dialog).into_iter().find(|&h| {
            let w = &self.windows[&h];
            self.is_push_button(h) && w.style & BS_DEFAULT != 0 && w.style & WS_DISABLED == 0
        })
    }

    /// Accelerator table `haccel`.
    pub fn accel_table(&self, haccel: u32) -> Option<&Vec<AccelEntry>> {
        self.accel_tables.get(&haccel)
    }

    /// The accelerator table set for queue `hmq`.
    pub fn accel_table_of_queue(&self, hmq: u32) -> Option<&Vec<AccelEntry>> {
        self.accel_tables.get(self.queue_accel.get(&hmq)?)
    }

    /// The accelerator table set for `hwnd`.
    pub fn accel_table_of(&self, hwnd: u32) -> Option<&Vec<AccelEntry>> {
        self.accel_tables.get(self.window_accel.get(&hwnd)?)
    }

    /// The window keyboard input is delivered to: the focus window while it
    /// exists, is visible and belongs to the active frame; otherwise the
    /// active frame itself (whose client the input queue delivers to).
    pub fn key_target(&self) -> u32 {
        let target = self.key_target_before_modal();
        if self.takes_input(target) { target } else { self.system_modal_window() }
    }

    fn key_target_before_modal(&self) -> u32 {
        match self.windows.get(&self.focus_hwnd()) {
            Some(w) if w.visible && self.focus_hwnd() != 0
                && self.find_frame_for_hwnd(self.focus_hwnd()) == self.focused_hwnd() => self.focus_hwnd(),
            _ => self.focused_hwnd(),
        }
    }

    /// The window the owner notifications (WM_CONTROL) of `hwnd` go to: its
    /// owner, or its parent when it was created without one.
    pub fn notify_target(&self, hwnd: u32) -> u32 {
        self.windows.get(&hwnd).map_or(0, |w| if w.owner != 0 { w.owner } else { w.parent })
    }

    /// One step of the caret blink: post `WM_TIMER(TID_CURSOR)` to the focus
    /// window when it is an enabled entry field or MLE, unless one is still
    /// waiting in its queue (timer messages do not pile up behind a busy
    /// application). Returns the window posted to.
    /// Set the frame being tracked (`None`: none); the focused control is
    /// repainted when its frame starts or stops being tracked, its caret
    /// hidden or shown again.
    pub fn set_tracked_frame(&mut self, frame: Option<u32>) {
        let before = std::mem::replace(&mut self.tracked_frame, frame);
        if before == frame { return; }
        let focus = self.focus_hwnd();
        let focus_frame = self.find_frame_for_hwnd(focus);
        if focus != 0 && (before == Some(focus_frame) || frame == Some(focus_frame)) {
            self.invalidate(focus, None, false);
        }
    }

    /// Whether `hwnd`'s frame is being tracked (its caret hidden).
    pub fn in_tracked_frame(&self, hwnd: u32) -> bool {
        self.tracked_frame.is_some_and(|f| f == self.find_frame_for_hwnd(hwnd))
    }

    pub fn post_caret_blink(&self) -> Option<u32> {
        use super::constants::{TID_CURSOR, WM_TIMER, WS_DISABLED};
        let hwnd = self.focus_hwnd();
        let w = self.windows.get(&hwnd)?;
        if !matches!(w.class_name.as_str(), "WC_ENTRYFIELD" | "WC_MLE") || w.style & WS_DISABLED != 0 {
            return None;
        }
        let mq_arc = self.find_hmq_for_hwnd(hwnd).and_then(|hmq| self.get_mq(hmq))?;
        let mut mq = mq_arc.lock_or_recover();
        let pending = mq.messages.iter()
            .any(|m| m.hwnd == hwnd && m.msg == WM_TIMER && m.mp1 == TID_CURSOR);
        if !pending {
            let _ = mq.post(OS2Message {
                hwnd, msg: WM_TIMER, mp1: TID_CURSOR, mp2: 0, time: 0, x: 0, y: 0, wide: None,
            });
        }
        Some(hwnd)
    }

    /// One step of the drag scroll: post `WM_TIMER(TID_SCROLL)` to the
    /// entry field, MLE or list box held with button 1 while the pointer
    /// rests outside it (`drag_pointer`), unless one is still waiting in its
    /// queue. The control then scrolls as if the pointer had moved there
    /// again. Returns the window posted to.
    pub fn post_drag_scroll(&self) -> Option<u32> {
        use super::constants::{TID_SCROLL, WM_TIMER};
        let hwnd = self.pressed_control;
        let w = self.windows.get(&hwnd)?;
        if w.class_name == "WC_SCROLLBAR" {
            // A held arrow or shaft repeats (the scroll bar checks that the
            // pointer is still on it); a dragged slider does not.
            w.scrollbar.held.and_then(|h| h.part.command())?;
        } else if w.class_name == "WC_SPINBUTTON" {
            // A held spin arrow repeats (pm_spin.rs).
            w.spin.as_ref().and_then(|s| s.held)?;
        } else if w.class_name == "WC_SLIDER" {
            // A held slider button or shaft repeats (pm_slider.rs); a
            // dragged arm does not.
            w.slider.as_ref().and_then(|s| s.held)
                .filter(|h| !matches!(h, super::pm_slider::Held::Arm { .. }))?;
        } else if w.class_name == super::pm_circslider::CLASS_CIRCSLIDER {
            // A held − / + button repeats while the pointer is on it, and so
            // does a dial that scrolls to the pointer (pm_circslider.rs).
            w.circslider.as_ref().and_then(|s| s.held)
                .filter(|h| matches!(h, super::pm_circslider::Held::Button { over: true, .. }
                                        | super::pm_circslider::Held::Dial { goal: Some(_), .. }))?;
        } else if !matches!(w.class_name.as_str(), "WC_ENTRYFIELD" | "WC_MLE" | "WC_LISTBOX") {
            return None;
        } else {
            let (x, y) = self.drag_pointer;
            if (0..w.cx).contains(&x) && (0..w.cy).contains(&y) {
                return None;
            }
        }
        let mq_arc = self.find_hmq_for_hwnd(hwnd).and_then(|hmq| self.get_mq(hmq))?;
        let mut mq = mq_arc.lock_or_recover();
        let pending = mq.messages.iter()
            .any(|m| m.hwnd == hwnd && m.msg == WM_TIMER && m.mp1 == TID_SCROLL);
        if !pending {
            let _ = mq.post(OS2Message {
                hwnd, msg: WM_TIMER, mp1: TID_SCROLL, mp2: 0, time: 0, x: 0, y: 0, wide: None,
            });
        }
        Some(hwnd)
    }

    /// The face and colours of the focused text control's text, for the
    /// composition drawn at its caret (`None` without a caret).
    pub fn text_input_style(&self) -> Option<(crate::gui::font::FontSpec, u32, u32)> {
        let style = self.text_caret.filter(|c| c.hwnd == self.focus_hwnd()).map(|c| (c.face, c.fg, c.bg));
        // The program's own font for it (`ImSetConversionFont`).
        let Some(face) = self.im_font() else { return style };
        let (_, fg, bg) = style.unwrap_or((face, crate::gui::preedit::TEXT_COLOR, crate::gui::preedit::BACKGROUND_COLOR));
        Some((face, fg, bg))
    }

    /// What the focused control takes, for the host's input method: a
    /// password for an `ES_UNREADABLE` entry field and a window the program
    /// says takes one, text otherwise (ADR-0197 addendum 2026-12-16).
    pub fn text_input_kind(&self) -> crate::desktop::proto::TextKind {
        use crate::desktop::proto::{InputType, TextKind};
        match self.windows.get(&self.focus_hwnd()) {
            Some(w) if super::pm_controls::unreadable(w) || w.input_type == Some(Some(InputType::Password)) => TextKind::Password,
            // One the program wants no input method for: the host's composes
            // nothing in a password field, and its characters still come.
            Some(w) if w.input_type == Some(None) || self.im_takes_text() == Some(false) => TextKind::Password,
            _ => TextKind::Text,
        }
    }

    /// What the focused window takes, for Warpine's own input methods
    /// (ADR-0215): text for an entry field or MLE that can be written in and
    /// for a window that shows a text cursor, digits for a numeric spin
    /// button's field, `None` for any other, which reads raw keys; or what
    /// the program says (`WrpSetWindowInputType`), a password field but.
    pub fn input_type(&self) -> Option<crate::desktop::proto::InputType> {
        use super::constants::{ES_READONLY, MLS_READONLY, SPBS_NUMERICONLY};
        use super::pm_controls::{CLASS_ENTRYFIELD, CLASS_MLE};
        use crate::desktop::proto::InputType;
        let w = self.windows.get(&self.focus_hwnd())?;
        // As the program's input method calls say.
        let own = self.im_takes_text();
        if own == Some(false) { return None; }
        let numeric = |hwnd| self.spin_of(hwnd).and_then(|s| self.windows.get(&s)).is_some_and(|s| s.style & SPBS_NUMERICONLY != 0);
        match w.class_name.as_str() {
            _ if super::pm_controls::unreadable(w) => Some(InputType::Password),
            _ if let Some(said) = w.input_type => said,
            CLASS_ENTRYFIELD if w.style & ES_READONLY != 0 => None,
            CLASS_ENTRYFIELD => Some(if numeric(self.focus_hwnd()) { InputType::Digits } else { InputType::Text }),
            CLASS_MLE => (w.style & MLS_READONLY == 0).then_some(InputType::Text),
            _ => (own.is_some() || self.text_cursor().is_some()).then_some(InputType::Text),
        }
    }

    /// The text cursor the focused window shows; one that is a frame
    /// (`CURSOR_FRAME`) marks a selection.
    fn text_cursor(&self) -> Option<&super::pm_cursor::PmCursor> {
        self.cursors.values().find(|c| c.hwnd == self.focus_hwnd() && c.hide_level == 0 && c.fs & super::constants::CURSOR_FRAME == 0)
    }

    /// The window an input method composes in: the focused one, none while
    /// another program is active.
    pub fn composing_window(&self) -> u32 { if self.focused_hwnd() == 0 { 0 } else { self.focus_hwnd() } }

    /// The host text-input area for the caret of the focused entry field /
    /// MLE, or the focused window's text cursor (`WinCreateCursor`), on a
    /// desktop `desktop_h` pixels tall: `((left, top, width, height), caret
    /// offset from left)` in screen coordinates (origin top-left), or `None`
    /// when the focused window shows neither and does not say it takes text.
    pub fn text_input_area(&self, desktop_h: i32) -> Option<((i32, i32, i32, i32), i32)> {
        let caret = self.text_caret.filter(|c| c.hwnd == self.focus_hwnd() && self.windows.contains_key(&c.hwnd));
        // Where the program wants it (`ImSetConversionWindowPos`).
        let face = self.im_font().unwrap_or(crate::gui::font::FontSpec::system());
        let line = crate::gui::font::metrics(face).line_height;
        if let Some((left, bottom, w, h)) = self.im_area(line, caret.is_some() || self.text_cursor().is_some()) {
            return Some(((left, desktop_h.saturating_sub(bottom).saturating_sub(h), w, h), 0));
        }
        let Some(caret) = caret else {
            return self.cursor_input_area(desktop_h).or_else(|| {
                // One that says it takes text and shows no cursor: its
                // bottom line.
                let w = self.windows.get(&self.focus_hwnd()).filter(|w| w.input_type.flatten().is_some())?;
                let (left, bottom) = self.window_origin(w.handle)?;
                Some(((left, desktop_h.saturating_sub(bottom).saturating_sub(line), w.cx.max(1), line), 0))
            });
        };
        let frame = self.windows.get(&caret.frame)?;
        let border = super::constants::frame_border_width(frame.frame_flags);
        let (lx, ly, lw, lh) = caret.line;
        let left = frame.x + border + lx;
        let top = desktop_h - frame.y - ly - lh;
        Some(((left, top, lw, lh), caret.cursor))
    }

    /// [`Self::text_input_area`] of the focused window's text cursor: from
    /// it to the window's right edge, at least a line of the system font
    /// high (an underline cursor is lower).
    fn cursor_input_area(&self, desktop_h: i32) -> Option<((i32, i32, i32, i32), i32)> {
        let c = self.text_cursor()?;
        let (w, (left, bottom)) = (self.windows.get(&c.hwnd)?, self.window_origin(c.hwnd)?);
        let height = c.cy.max(i32::from(crate::gui::font::FontSpec::system().px));
        let top = desktop_h.saturating_sub(bottom.saturating_add(c.y)).saturating_sub(height);
        Some(((left.saturating_add(c.x), top, w.cx.saturating_sub(c.x).max(1), height), 0))
    }

    /// Hit-test point `(x, y)` (coordinates of `frame`'s surface, origin at
    /// the bottom-left: a standard frame's client is at its place in it,
    /// [`Self::client_view`]) against the frame's built-in controls — the
    /// client's and the frame's own (its frame scroll bars). Returns the
    /// top-most enabled control under the point together with the point in
    /// that control's own coordinates. Static text is transparent to the
    /// pointer.
    pub fn control_at(&self, frame: u32, x: i32, y: i32) -> Option<(u32, i32, i32)> {
        use super::constants::WS_DISABLED;
        let root = self.control_root(frame)?;
        // Embedded dialogs' controls are hit too, above the controls they cover.
        // Frame controls (FID_VERTSCROLL / FID_HORZSCROLL) first: they lie
        // beside the client, below its controls.
        let mut candidates: Vec<u32> = if root != frame {
            self.windows.get(&frame).map(|f| f.children.iter().copied().filter(|&h| {
                h != root && self.windows.get(&h).is_some_and(|w| w.visible
                    && w.class_name.starts_with("WC_"))
            }).collect()).unwrap_or_default()
        } else {
            Vec::new()
        };
        candidates.extend(self.hit_controls(root));
        candidates.into_iter().rev().find_map(|h| {
            let w = self.windows.get(&h)?;
            if w.class_name == "WC_STATIC" || w.style & WS_DISABLED != 0 { return None; }
            let (ax, ay, cx, cy) = self.get_abs_rect_in_frame(h);
            // A combination box itself is only its entry row (its arrow);
            // below it lies its list, or what is under the box.
            let bottom = if w.combo.is_some() { ay + cy - super::pm_combo::COMBO_ENTRY_H } else { ay };
            (x >= ax && x < ax + cx && y >= bottom && y < ay + cy).then_some((h, x - ax, y - ay))
        })
    }

    // ── Frame layout helpers ─────────────────────────────────────────────────

    /// Height of the chrome stacked above a frame's client area: the title bar
    /// (when `FCF_TITLEBAR` is set) plus the menu bar (when a menu is attached).
    pub fn frame_chrome_top_h(&self, frame: u32) -> i32 {
        // Each bar as its font makes it (round eight P1).
        self.frame_title_h(frame) + self.frame_menu_h(frame)
    }

    /// Re-derive the menu-bar, frame scroll-bar and client rectangles of
    /// `frame` from its current size (`pm_frame::format_frame`): the menu
    /// bar sits directly below the title bar, the scroll bars along the
    /// right and bottom, and the client fills what is left. Returns the
    /// size of the frame's surface (the frame below its title and menu
    /// bars), which is the client's size when it has no scroll bars.
    pub fn layout_frame(&mut self, frame: u32) -> (i32, i32) {
        let Some(shape) = self.frame_shape(frame) else { return (0, 0) };
        if let Some(&client) = self.frame_to_client.get(&frame) { self.placing(client); }
        let layout = super::pm_frame::format_frame(&shape);
        let menu_hwnd = self.windows.get(&frame).map_or(0, |w| w.menu_hwnd);
        if let Some(r) = layout.menu && let Some(menu) = self.windows.get_mut(&menu_hwnd) {
            (menu.x, menu.y, menu.cx, menu.cy) = (r.x, r.y, r.cx, r.cy);
        }
        self.place_frame_scroll_bars(frame, &layout);
        let has_bars = shape.vscroll || shape.hscroll;
        if let Some(&client) = self.frame_to_client.get(&frame)
            && let Some(cw) = self.windows.get_mut(&client) {
            cw.cx = layout.client.cx;
            cw.cy = layout.client.cy;
            // Without frame scroll bars the client keeps its position.
            if has_bars {
                cw.x = layout.client.x;
                cw.y = layout.client.y;
            }
        }
        // A subclassed frame's procedure lays out its controls itself:
        // WM_QUERYFRAMECTLCOUNT, then WM_FORMATFRAME (pm_frame.rs).
        if self.frame_to_client.contains_key(&frame) && self.windows.get(&frame).is_some_and(|w| w.pfn_wp != 0) {
            self.queue_owner_call(super::pm_owner::OwnerCall {
                control: frame, kind: super::pm_owner::OwnerCallKind::FrameFormat { count: None },
            });
        }
        self.mark_dirty(frame);
        layout.surface
    }

    /// Whether `hwnd` is a frame for the placement of its descendants: a
    /// frame with a client, or a `WC_FRAME` window (perhaps without one).
    fn frames_its_children(&self, hwnd: u32) -> bool {
        self.frame_to_client.contains_key(&hwnd)
            || self.windows.get(&hwnd).is_some_and(|w| w.class_name == super::pm_frame::FRAME_CLASS)
    }

    /// Move `frame` so its bottom-left corner is at desktop `(x, y)` (a title
    /// bar drag), kept partly on the desktop: at least
    /// `FRAME_MIN_VISIBLE_W` pixels of it stay right of the left edge and it
    /// does not sink below the bottom. Its client and controls are placed
    /// relative to it and move with it unchanged.
    pub fn move_frame(&mut self, frame: u32, x: i32, y: i32) {
        use super::constants::FRAME_MIN_VISIBLE_W;
        let Some(win) = self.windows.get(&frame) else { return };
        let at = super::pm_minmax::WinRect { x: x.max(-(win.cx - FRAME_MIN_VISIBLE_W)), y: y.max(0), cx: win.cx, cy: win.cy };
        self.put_frame(frame, at, None);
    }

    /// Attach `menu` as the menu bar of `frame` (0 detaches) and re-layout the
    /// frame so the client area no longer overlaps the bar. Returns the
    /// previously attached menu handle.
    pub fn attach_menu(&mut self, frame: u32, menu: u32) -> u32 {
        let Some(win) = self.windows.get_mut(&frame) else { return 0 };
        let prev = win.menu_hwnd;
        win.menu_hwnd = menu;
        let size = (win.cx, win.cy);
        self.frame_laid_out(frame, size, Some(super::pm_place::Valid::NONE));
        prev
    }

    // ── Z-order helpers ──────────────────────────────────────────────────────

    // ── Drawing surfaces ─────────────────────────────────────────────────────

    /// The surface `frame` is drawn into, created on first use (dialogs are
    /// first drawn without having been created as standard windows). A new
    /// surface covers the frame below its title bar and menu bar, or the
    /// whole desktop while the window has no size yet. `None` for handles
    /// that are not windows.
    pub fn frame_surface(&mut self, frame: u32) -> Option<SharedSurface> {
        if let Some(s) = self.surfaces.get(&frame) {
            return Some(s.clone());
        }
        let win = self.windows.get(&frame)?;
        let (w, h) = if win.cx > 0 && win.cy > 0 {
            (win.cx as u32, (win.cy - self.frame_chrome_top_h(frame)).max(1) as u32)
        } else {
            super::constants::desktop_size()
        };
        let s = Surface::shared(w, h);
        // A window's surface keeps a copy in host pixels at the session's
        // scale (ADR-0159 step 2b); bitmaps too, within their bound.
        s.lock_or_recover().set_dp(self.session_scale.dp);
        self.surfaces.insert(frame, s.clone());
        Some(s)
    }

    /// The session's scales (ADR-0159), once the GUI knows them: every
    /// window surface and bitmap made before keeps its copy in host pixels
    /// at them.
    pub fn set_session_scale(&mut self, scale: crate::gui::scale::SessionScale) {
        self.session_scale = scale;
        for s in self.surfaces.values() {
            s.lock_or_recover().set_dp(scale.dp);
        }
        // Bitmaps made before take theirs again, oldest first.
        let mut handles: Vec<u32> = self.bitmaps.keys().copied().collect();
        handles.sort_unstable();
        for h in &handles {
            if let Some(b) = self.bitmaps.get_mut(h) {
                b.surface.lock_or_recover().set_dp(1.0);
                self.bitmap_host_px -= std::mem::take(&mut b.host_px);
            }
        }
        for h in handles {
            let Some(surface) = self.bitmaps.get(&h).map(|b| b.surface.clone()) else { continue };
            let px = self.give_host_copy(&mut surface.lock_or_recover());
            if let Some(b) = self.bitmaps.get_mut(&h) { b.host_px = px; }
        }
    }

    /// Where presentation space `hps` draws: its selected bitmap, else the
    /// frame of its window.
    pub fn ps_draw_target(&self, hps: u32) -> Option<DrawTarget> {
        let ps = self.ps_map.get(&hps)?;
        Some(if ps.bitmap != 0 {
            DrawTarget::Bitmap(ps.bitmap)
        } else if let Some(&(DeviceContext::Printer(page, _) | DeviceContext::Metafile(page))) = self.dcs.get(&ps.hdc) {
            DrawTarget::Bitmap(page)
        } else if ps.hwnd != 0 {
            self.window_draw_target(ps.hwnd)
        } else {
            DrawTarget::None
        })
    }

    /// Where drawing in window `hwnd`'s coordinates goes: its frame's
    /// surface as a client, a frame or a window inside a frame.
    pub fn window_draw_target(&self, hwnd: u32) -> DrawTarget {
        match self.client_to_frame(hwnd) {
            frame if frame != hwnd => DrawTarget::Client(frame),
            _ if self.frame_to_client.contains_key(&hwnd) => DrawTarget::Frame(hwnd),
            _ => match self.find_frame_for_hwnd(hwnd) {
                frame if frame != hwnd && self.windows.contains_key(&frame) => DrawTarget::Child { frame, hwnd },
                _ => DrawTarget::Frame(hwnd),
            },
        }
    }

    /// The surface behind `target` (a frame's is created on first use).
    pub fn target_surface(&mut self, target: DrawTarget) -> Option<SharedSurface> {
        match target {
            DrawTarget::None => None,
            DrawTarget::Frame(frame) | DrawTarget::Client(frame) | DrawTarget::Child { frame, .. } =>
                self.frame_surface(frame),
            DrawTarget::Bitmap(hbm) => self.bitmaps.get(&hbm).map(|b| b.surface.clone()),
        }
    }

    /// Where the client of `frame` lies in the frame's surface: `(x, y,
    /// cx, cy)`; `None` without a client.
    pub fn client_view(&self, frame: u32) -> Option<(i32, i32, i32, i32)> {
        let client = self.frame_to_client.get(&frame)?;
        self.windows.get(client).map(|w| (w.x, w.y, w.cx.max(0), w.cy.max(0)))
    }

    /// The origin of `target`'s coordinates in its surface and the extent
    /// drawing reaches from there (`None`: the whole surface): a client's
    /// place in its frame, else `(0, 0)`.
    pub fn target_view(&self, target: DrawTarget) -> ((i32, i32), Option<(i32, i32)>) {
        match target {
            DrawTarget::Client(frame) => match self.client_view(frame) {
                Some((x, y, cx, cy)) => ((x, y), Some((cx, cy))),
                None => ((0, 0), None),
            },
            DrawTarget::Child { hwnd, .. } => {
                let (x, y, cx, cy) = self.get_abs_rect_in_frame(hwnd);
                ((x, y), Some((cx.max(0), cy.max(0))))
            }
            _ => ((0, 0), None),
        }
    }

    /// The part of `target` drawing may reach, in its own coordinates: a
    /// client's extent; a child window's rectangle cut to each of its
    /// ancestors within the frame (a window draws only where its parents
    /// show it); `None` for a frame or a bitmap (the whole surface).
    pub fn target_visible(&self, target: DrawTarget) -> Option<crate::gui::region::RRect> {
        use crate::gui::region::RRect;
        match target {
            DrawTarget::Client(_) => self.target_view(target).1.map(|(cx, cy)| RRect::new(0, 0, cx, cy)),
            DrawTarget::Child { hwnd, frame } => {
                // A hidden window, or one inside a hidden one, draws
                // nothing (a notebook's pages turned away kept painting
                // over the top one and its tabs). Warpine's own
                // pseudo-windows (`#Menu` …) are never marked visible.
                if self.hidden_below_frame(hwnd, frame) { return Some(RRect::new(0, 0, 0, 0)); }
                let (x, y, cx, cy) = self.get_abs_rect_in_frame(hwnd);
                let (mut x0, mut y0, mut x1, mut y1) = (x, y, x.saturating_add(cx.max(0)), y.saturating_add(cy.max(0)));
                let mut p = self.get_window(hwnd).map_or(0, |w| w.parent);
                for _ in 0..MAX_CLIP_ANCESTORS {
                    if p == 0 || p == frame || p == super::constants::HWND_DESKTOP || !self.is_window(p) { break; }
                    let (ax, ay, acx, acy) = self.get_abs_rect_in_frame(p);
                    (x0, y0) = (x0.max(ax), y0.max(ay));
                    (x1, y1) = (x1.min(ax.saturating_add(acx)), y1.min(ay.saturating_add(acy)));
                    if self.is_top_dialog(p) || self.frames_its_children(p) { break; }
                    p = self.get_window(p).map_or(0, |w| w.parent);
                }
                if x1 <= x0 || y1 <= y0 { return Some(RRect::new(0, 0, 0, 0)); }
                Some(RRect::new(x0 - x, y0 - y, x1 - x, y1 - y))
            }
            _ => None,
        }
    }

    /// Whether `hwnd` or one of its ancestors below `frame` is hidden;
    /// windows of Warpine's own `#` classes and the frame's client count
    /// as shown.
    pub fn hidden_below_frame(&self, hwnd: u32, frame: u32) -> bool {
        let mut h = hwnd;
        for _ in 0..MAX_CLIP_ANCESTORS {
            if h == 0 || h == frame || h == super::constants::HWND_DESKTOP { return false; }
            let Some(w) = self.get_window(h) else { return false };
            // A frame's client is drawn with its frame whatever its own
            // flag says (as Warpine always has: clients made without
            // WS_VISIBLE in flClientStyle still show).
            let client = w.parent == frame
                && (w.id == super::constants::FID_CLIENT || self.frame_to_client.get(&frame) == Some(&h));
            if !w.visible && !client && !w.class_name.starts_with('#') { return true; }
            if w.parent == h { return false; }
            h = w.parent;
        }
        false
    }

    /// Register a bitmap of `width` × `height` pels and return its handle.
    pub fn create_bitmap(&mut self, mut surface: Surface, bit_count: u16, planes: u16) -> u32 {
        let h = self.next_hbm;
        self.next_hbm += 1;
        let pels = u64::from(surface.width) * u64::from(surface.height);
        self.bitmap_pels += pels;
        let host_px = self.give_host_copy(&mut surface);
        self.bitmaps.insert(h, Bitmap {
            surface: Arc::new(Mutex::new(surface)), bit_count, planes, pels, host_px,
        });
        h
    }

    /// Give bitmap surface `s` a copy in host pixels at the session's
    /// scale, as windows have (ADR-0159 addendum: drawing into a memory
    /// presentation space is then crisp where it is blitted), while the
    /// process's copies stay within [`MAX_BITMAP_HOST_PX`]; the host pixels
    /// taken (0: none, at scale 1 or past the bound).
    fn give_host_copy(&mut self, s: &mut Surface) -> u64 {
        let dp = self.session_scale.dp;
        if (dp - 1.0).abs() < 1e-3 { return 0; }
        let (hw, hh) = crate::gui::scale::to_host(s.width, s.height, dp);
        let px = u64::from(hw) * u64::from(hh);
        if self.bitmap_host_px + px > MAX_BITMAP_HOST_PX { return 0; }
        s.set_dp(dp);
        if (s.dp() - 1.0).abs() < 1e-3 { return 0; }
        self.bitmap_host_px += px;
        px
    }

    /// Whether `hbm` is a printer DC's page (ADR-0202), a metafile DC's
    /// or a metafile's picture (ADR-0212): a bitmap of Warpine's, never
    /// selected, deleted or tagged by a program (code review 2026-12-16).
    pub fn is_own_page(&self, hbm: u32) -> bool {
        self.dcs.values().any(|dc| matches!(dc, DeviceContext::Printer(page, _) | DeviceContext::Metafile(page) if *page == hbm))
            || self.metafiles.holds_bitmap(hbm)
    }

    /// Bitmap `hbm`, no longer registered.
    pub fn remove_bitmap(&mut self, hbm: u32) -> Option<Bitmap> {
        let b = self.bitmaps.remove(&hbm)?;
        self.bitmap_pels -= b.pels;
        self.bitmap_host_px -= b.host_px;
        Some(b)
    }

    /// Whether a bitmap of `cx` × `cy` pels fits beside this process's
    /// others ([`MAX_PROCESS_BITMAP_PELS`]).
    pub fn bitmap_room(&self, cx: u32, cy: u32) -> bool {
        let pels = u64::from(cx.min(crate::gui::surface::MAX_SURFACE_DIM)) * u64::from(cy.min(crate::gui::surface::MAX_SURFACE_DIM));
        self.bitmap_pels + pels <= MAX_PROCESS_BITMAP_PELS
    }

    /// The presentation space `hbm` is selected into, if any.
    pub fn bitmap_owner(&self, hbm: u32) -> Option<u32> {
        self.ps_map.values().find(|ps| ps.bitmap == hbm).map(|ps| ps.hps)
    }

    /// Register a device context and return its handle.
    pub fn open_dc(&mut self, dc: DeviceContext) -> u32 {
        let h = self.next_hdc;
        self.next_hdc += 1;
        self.dcs.insert(h, dc);
        h
    }

    /// Resize the surface of `hwnd`, if it has one, keeping its content.
    pub fn resize_surface(&self, hwnd: u32, width: i32, height: i32) {
        if let Some(s) = self.surfaces.get(&hwnd) {
            s.lock_or_recover().resize(width.max(1) as u32, height.max(1) as u32);
        }
    }

    /// VDR-B4: mark an HWND (frame or client) as visually dirty.
    /// The compositor will recomposite the full desktop on its next frame;
    /// the GUI thread is woken, since it blocks while nothing is dirty.
    pub fn mark_dirty(&mut self, hwnd: u32) {
        self.dirty.insert(hwnd);
        self.wake_gui();
    }

    /// VDR-B4: mark every frame in the Z-order dirty.
    /// Called after Z-order changes, which affect all overlapping windows.
    pub fn mark_all_dirty(&mut self) {
        self.dirty.extend(self.z_order.iter().copied());
        self.wake_gui();
    }

    /// Wake the GUI thread (no-op before the GUI channel exists).
    pub(super) fn wake_gui(&self) {
        if let Some(tx) = &self.gui_tx {
            tx.wake();
        }
    }

    /// Register a frame window into the Z-order stack (top-most position).
    /// Only frame windows (present in `frame_to_client`) should be registered.
    /// Safe to call multiple times — duplicates are ignored.
    pub fn z_push_top(&mut self, frame_hwnd: u32) {
        // One another thread destroyed meanwhile has no place.
        if !self.names_a_live_window(frame_hwnd) { return; }
        // The desktop frame stays at the bottom (ADR-0190).
        if frame_hwnd != 0 && frame_hwnd == self.desktop_frame {
            self.z_order.retain(|&h| h != frame_hwnd);
            self.z_order.insert(0, frame_hwnd);
            self.mark_all_dirty();
            return;
        }
        if !self.z_order.contains(&frame_hwnd) {
            self.z_order.push(frame_hwnd);
        } else {
            // Already present — bring to top.
            self.z_order.retain(|&h| h != frame_hwnd);
            self.z_order.push(frame_hwnd);
        }
        // The Task Bar stays above it (ADR-0192).
        self.keep_taskbar_on_top();
        // The desktop server raises it over other programs' frames too.
        self.lowered_frames.retain(|&h| h != frame_hwnd);
        self.reported_lowered.retain(|&h| h != frame_hwnd);
        let list = if on_api_thread() { &mut self.reported_raised } else { &mut self.raised_frames };
        note_frame(list, frame_hwnd);
        self.mark_all_dirty();
    }

    /// The codepage of the message queue `hwnd` belongs to (`WinSetCp`), or
    /// `None` for an unknown window or one without a queue.
    pub fn queue_codepage(&self, hwnd: u32) -> Option<u32> {
        let hmq = self.windows.get(&hwnd)?.hmq;
        Some(self.msg_queues.get(&hmq)?.lock_or_recover().codepage)
    }

    /// Whether `hwnd` is `ancestor` or lies below it in the window tree.
    pub fn is_same_or_descendant(&self, hwnd: u32, ancestor: u32) -> bool {
        let mut h = hwnd;
        // A tree is never deeper than the number of windows.
        for _ in 0..=self.windows.len() {
            if h == ancestor { return true; }
            match self.windows.get(&h) {
                Some(w) if w.parent != 0 => h = w.parent,
                _ => return false,
            }
        }
        false
    }

    /// Whether `hwnd` is an existing window (`WinIsWindow`).
    pub fn is_window(&self, hwnd: u32) -> bool {
        self.windows.contains_key(&hwnd)
    }

    /// The handles of all existing windows, in no particular order.
    pub fn window_handles(&self) -> Vec<u32> {
        self.windows.keys().copied().collect()
    }

    /// Whether input to frame `frame` is blocked: it is disabled, as the
    /// owner of a modal dialog is.
    pub fn frame_disabled(&self, frame: u32) -> bool {
        use super::constants::WS_DISABLED;
        self.windows.get(&frame).is_some_and(|w| w.style & WS_DISABLED != 0)
    }

    /// Destroy every window of message queue `hmq` (its thread ends) with
    /// its descendants, no window procedure called. Returns how many trees
    /// went.
    pub fn destroy_queue_windows(&mut self, hmq: u32) -> usize {
        if hmq == 0 { return 0; }
        let mine: HashSet<u32> = self.windows.iter().filter(|(_, w)| w.hmq == hmq).map(|(&h, _)| h).collect();
        // The topmost of them: whose parent is not one of them.
        let roots: Vec<u32> = mine.iter().copied()
            .filter(|h| self.windows.get(h).is_some_and(|w| !mine.contains(&w.parent)))
            .collect();
        let n = roots.len();
        for h in roots {
            self.destroy_window(h);
        }
        n
    }

    /// Remove `hwnd` and all its descendants: the last step of
    /// `WinDestroyWindow`, after `WM_DESTROY` was sent (`pm_destroy.rs`).
    /// They are removed from the window tree, the Z-order and the frame
    /// map, lose their surfaces, accelerator tables, timers and window
    /// device contexts, and stop being the focus, capture or pressed
    /// button. A `WinGetPS` / `WinBeginPaint` presentation space of theirs
    /// is released; a `GpiCreatePS` one is disassociated (it stays, drawing
    /// nowhere). Returns `false` for an unknown window. No window procedure
    /// is called here.
    pub fn destroy_window(&mut self, hwnd: u32) -> bool {
        let Some(parent) = self.windows.get(&hwnd).map(|w| w.parent) else { return false };
        if let Some(p) = self.windows.get_mut(&parent) {
            p.children.retain(|&c| c != hwnd);
        }
        let mut doomed = vec![hwnd];
        let mut i = 0;
        while i < doomed.len() {
            if let Some(w) = self.windows.get(&doomed[i]) {
                doomed.extend(w.children.iter().copied());
            }
            i += 1;
        }
        // A destroyed container's records shared with other containers
        // leave them before its heap goes (ADR-0043 addendum 2026-12-11).
        for (h, w) in self.windows.iter_mut() {
            if doomed.contains(h) { continue; }
            if let Some(c) = w.container.as_deref_mut() {
                let gone: Vec<u32> = c.shared_in.iter().filter(|(_, o)| doomed.contains(o)).map(|(&r, _)| r).collect();
                // With what this container put under them.
                if !gone.is_empty() && let Ok(all) = c.removal(&gone) { c.remove(&all); }
            }
        }
        // A modal dialog destroyed in its loop: its owner is enabled again,
        // before a window is chosen to be active.
        for &h in &doomed {
            let owner = self.windows.get(&h).map_or(0, |w| w.modal_owner);
            if !doomed.contains(&owner) && let Some(o) = self.windows.get_mut(&owner) { o.style &= !super::constants::WS_DISABLED; }
        }
        for &h in &doomed {
            if let Some(c) = self.windows.get_mut(&h).and_then(|w| w.container.as_deref_mut()) {
                let arenas = c.heap.take_all();
                self.pending_guest_frees.extend(arenas);
            }
            if self.z_order.contains(&h) {
                self.z_remove(h);
            }
            self.windows.remove(&h);
            self.frame_to_client.remove(&h);
            self.surfaces.remove(&h);
            self.minimized_surfaces.remove(&h);
            self.window_accel.remove(&h);
            if let Some(r) = self.frame_resources.remove(&h) { self.free_frame_resources(r); }
            self.dirty.remove(&h);
            self.destroying.remove(&h);
            self.hidden_with_owner.remove(&h);
            self.update_disabled.remove(&h);
            self.refresh_disabled.remove(&h);
            let kept = self.dialog_builds.remove(&h).and_then(|b| b.kept_text());
            self.pending_guest_frees.extend(kept);
            if self.start_given.as_ref().is_some_and(|(f, _)| *f == h) { self.start_given = None; }
            // The active frame too: with no other frame to activate it was
            // left naming a window that no longer exists.
            if self.focus_hwnd() == h { self.put_focus(0); }
            if self.focused_hwnd() == h { self.put_active(0); }
            if self.pressed_control == h { self.pressed_control = 0; }
            self.window_leaves_capture(h);
            self.system_modal_leaves(h);
        }
        self.focus_windows_gone();
        self.destroyed.extend_from_slice(&doomed);
        self.forget_doomed(&doomed);
        self.lazy_drag_windows_gone(&doomed);
        self.help.forget_windows(&doomed);
        self.help_views.forget_windows(&doomed);
        // WE programs' dialog structures' copies (round six W2), freed with
        // the containers' arenas.
        let copies = self.std_dialogs.forget_windows(&doomed);
        self.pending_guest_frees.extend(copies);
        self.forget_switch_windows(&doomed);
        // Presentation spaces and window device contexts of the windows.
        let window_dcs: Vec<u32> = self.dcs.iter()
            .filter(|&(_, dc)| matches!(dc, DeviceContext::Window(w) if doomed.contains(w)))
            .map(|(&h, _)| h).collect();
        for hdc in &window_dcs {
            self.dcs.remove(hdc);
        }
        // A presentation space lent to a WinBeginPaint of a window that went
        // is its own window's again.
        for ps in self.ps_map.values_mut().filter(|ps| !ps.paint_outer.is_empty()) {
            for o in &mut ps.paint_outer { if doomed.contains(&o.hwnd) { o.hwnd = 0; } }
            if doomed.contains(&ps.hwnd) {
                (ps.hwnd, ps.painting) = (ps.paint_outer[0].hwnd, None);
                ps.paint_outer.clear();
            }
        }
        let freed: Vec<u32> = self.ps_map.values()
            .filter(|ps| doomed.contains(&ps.hwnd) && ps.origin != PsOrigin::Created)
            .map(|ps| ps.hps).collect();
        for hps in freed {
            self.remove_ps(hps);
        }
        for ps in self.ps_map.values_mut() {
            if doomed.contains(&ps.hwnd) { ps.hwnd = 0; }
            if window_dcs.contains(&ps.hdc) { ps.hdc = 0; }
        }
        // Stop the timers of the destroyed windows; their threads end on
        // their own (joining here could wait on this lock).
        self.timers.retain(|&(h, _), (stop, _)| {
            let keep = !doomed.contains(&h);
            if !keep { stop.stop(); }
            keep
        });
        // A cursor dies with its window.
        self.cursors.retain(|_, c| !doomed.contains(&c.hwnd));
        self.mark_all_dirty();
        true
    }

    /// Every other place naming one of the `doomed` windows, cleared
    /// (ADR-0191 rule 3): a surviving window's owner and modal owner (0, as
    /// for a window made without one), a frame's client, the clipboard's
    /// owner and viewer, the update lock, the tracked frame, a dialog being
    /// dragged or moved by keys, the text caret, the frames waiting to be
    /// reported raised or lowered, the Window List's entries and the
    /// windows hidden with an owner. A field of the window manager holding
    /// a window handle is added here when it is added.
    fn forget_doomed(&mut self, doomed: &[u32]) {
        let gone = |h: &u32| *h != 0 && doomed.contains(h);
        for w in self.windows.values_mut() {
            if gone(&w.owner) { w.owner = 0; }
            if gone(&w.modal_owner) { w.modal_owner = 0; }
            if gone(&w.focus_saved) { w.focus_saved = 0; }
        }
        self.frame_to_client.retain(|_, c| !gone(c));
        // The Task Bar's strip goes with it (code review 2026-12-12: an
        // in-process desktop kept the work area inset).
        if gone(&self.taskbar_frame) {
            self.taskbar_strip = None;
            self.taskbar_buttons.clear();
        }
        self.taskbar_buttons.retain(|(h, _)| !gone(h));
        for slot in [&mut self.update_locked, &mut self.taskbar_frame,
                     &mut self.session_taskbar] {
            if gone(slot) { *slot = 0; }
        }
        self.clip.forget_windows(gone);
        if self.tracked_frame.is_some_and(|h| gone(&h)) { self.tracked_frame = None; }
        if self.dialog_drag.is_some_and(|(h, ..)| gone(&h)) { self.dialog_drag = None; }
        if self.dialog_key_move.is_some_and(|(h, ..)| gone(&h)) { self.dialog_key_move = None; }
        if self.text_caret.as_ref().is_some_and(|c| gone(&c.hwnd) || gone(&c.frame)) { self.text_caret = None; }
        for list in [&mut self.raised_frames, &mut self.lowered_frames, &mut self.window_list] {
            list.retain(|h| !gone(h));
        }
        for hidden in self.hidden_with_owner.values_mut() {
            hidden.retain(|h| !gone(h));
        }
        // ADR-0191 addendum (rule 3 enforced): the rest of the holders the
        // second soundness survey found, so a reused handle is named by
        // nothing that knew the old window.
        for list in [&mut self.reported_raised, &mut self.reported_lowered] {
            list.retain(|h| !gone(h));
        }
        self.pending_popups.retain(|menu, r| !gone(menu) && !gone(&r.owner));
        if self.menu_hover_wait.as_ref().is_some_and(|w| gone(&w.menu)) { self.menu_hover_wait = None; }
        if self.hit_ask.as_ref().is_some_and(|a| gone(&a.hwnd)) { self.hit_ask = None; }
        self.owner_calls.retain(|c| !gone(&c.control));
        self.frame_flash.forget_windows(doomed);
        self.im32.forget_windows(doomed);
        self.enums.forget_windows(doomed);
        self.drag.forget_windows(doomed);
        self.apps.forget_windows(doomed);
        self.places_gone(&|h| gone(h));
        self.notices.forget(gone);
        self.track_held.retain(|_, m| !gone(&m.hwnd));
        for &h in doomed { self.msg_interest.forget_window(h); }
        self.interest_asked.retain(|_, a| !matches!(a, super::pm_interest::Asked::Interest(super::pm_interest::InterestTarget::Window(h), ..) if gone(h)));
        // A state change asked about keeps neither a frame nor a client gone.
        // Marked, not removed: the answers pair with them by position.
        for asked in self.mult_minmax.values_mut().flatten() {
            for e in asked.iter_mut().filter(|e| gone(&e.0) || gone(&e.1)) { e.0 = 0; }
        }
        for slot in [&mut self.session_active, &mut self.vio_frame, &mut self.activation_sent.frame] {
            if gone(slot) { *slot = 0; }
        }
        // A tracking in a doomed window: its PS goes with the window (the
        // loop below), so the tracking must not free it again.
        let mut ended = Vec::new();
        for (&vcpu, t) in self.tracks.iter_mut() {
            if gone(&t.hwnd) { t.own_ps = false; ended.push(vcpu); }
        }
        // Its thread waits for input that no longer comes: a motion of no
        // window has it look again, and end.
        for q in ended.iter().filter_map(|t| self.tid_to_hmq.get(t)) {
            self.post_to_queue(*q, 0, super::constants::WM_MOUSEMOVE, 0, 0);
        }

    }

    /// Whether `h` may be named by the window manager's state: none (0),
    /// a pseudo-handle (the desktop and object windows up to
    /// `HWND_THREADCAPTURE`), another program's window, or one of this
    /// program's that exists.
    pub(super) fn names_a_live_window(&self, h: u32) -> bool {
        h <= super::constants::HWND_THREADCAPTURE || self.is_foreign(h) || self.windows.contains_key(&h)
    }

    /// The window manager's invariants (ADR-0191 rule 5), checked after
    /// each PMWIN / PMGPI call in debug builds and by the randomized
    /// window-operation test: the window tree's links agree both ways and
    /// have no cycle; the Z-order holds frames that exist, each once, the
    /// desktop frame at the bottom; every handle the state keeps (focus,
    /// capture, owners, a frame's client, a presentation space's window,
    /// timers) names a live window. The first broken one is described.
    pub fn check_invariants(&self) -> Result<(), String> {
        for (&h, w) in &self.windows {
            let parent_ok = match self.windows.get(&w.parent) {
                Some(p) => p.children.contains(&h),
                None => self.names_a_live_window(w.parent),
            };
            if !parent_ok { return Err(format!("window {h:#x}: parent {:#x} does not list it", w.parent)); }
            let mut seen = HashSet::new();
            for &c in &w.children {
                if !seen.insert(c) { return Err(format!("window {h:#x}: child {c:#x} listed twice")); }
                match self.windows.get(&c) {
                    Some(cw) if cw.parent == h => {}
                    _ => return Err(format!("window {h:#x}: child {c:#x} is gone or has another parent")),
                }
            }
            // Up the parents: at most every window once.
            let mut up = w.parent;
            for _ in 0..=self.windows.len() {
                match self.windows.get(&up) {
                    Some(_) if up == h => return Err(format!("window {h:#x} is its own ancestor")),
                    Some(p) => up = p.parent,
                    None => break,
                }
            }
            if self.windows.contains_key(&up) { return Err(format!("window {h:#x}: its parents form a cycle")); }
            for (what, o) in [("owner", w.owner), ("modal owner", w.modal_owner)] {
                if !self.names_a_live_window(o) { return Err(format!("window {h:#x}: {what} {o:#x} is gone")); }
            }
        }
        let mut seen = HashSet::new();
        for &h in &self.z_order {
            if !seen.insert(h) { return Err(format!("Z-order: {h:#x} twice")); }
            if !self.windows.contains_key(&h) { return Err(format!("Z-order: {h:#x} is gone")); }
        }
        if self.desktop_frame != 0 && self.z_order.contains(&self.desktop_frame) && self.z_order.first() != Some(&self.desktop_frame) {
            return Err(format!("the desktop frame {:#x} is not at the bottom", self.desktop_frame));
        }
        if self.taskbar_frame != 0 && self.z_order.contains(&self.taskbar_frame) && self.z_order.last() != Some(&self.taskbar_frame) {
            return Err(format!("the Task Bar {:#x} is not on top", self.taskbar_frame));
        }
        for (what, h) in [("focus", self.focus_hwnd()), ("active frame", self.focused_hwnd()), ("capture", self.capture.hwnd()),
                          ("pressed control", self.pressed_control), ("clipboard owner", self.clip.owner),
                          ("clipboard viewer", self.clip.viewer), ("update lock", self.update_locked),
                          ("desktop frame", self.desktop_frame), ("Task Bar", self.taskbar_frame),
                          ("VIO frame", self.vio_frame), ("tracked frame", self.tracked_frame.unwrap_or(0)),
                          ("hover-wait menu", self.menu_hover_wait.as_ref().map_or(0, |w| w.menu))] {
            if !self.names_a_live_window(h) { return Err(format!("{what} {h:#x} is gone")); }
        }
        // The holders the second soundness survey found (ADR-0191 addendum).
        for (what, list) in [("reported raised", &self.reported_raised), ("reported lowered", &self.reported_lowered),
                             ("raised", &self.raised_frames), ("lowered", &self.lowered_frames)] {
            if let Some(h) = list.iter().find(|&&h| !self.names_a_live_window(h)) { return Err(format!("{what} frame {h:#x} is gone")); }
        }
        if let Some(c) = self.owner_calls.iter().find(|c| !self.names_a_live_window(c.control)) {
            return Err(format!("an owner call for control {:#x}, which is gone", c.control));
        }
        if let Some(m) = self.pending_popups.keys().find(|&&m| !self.names_a_live_window(m)) {
            return Err(format!("a pop-up waiting for menu {m:#x}, which is gone"));
        }
        for (&f, &c) in &self.frame_to_client {
            if !self.windows.contains_key(&f) || !self.windows.contains_key(&c) {
                return Err(format!("frame {f:#x} → client {c:#x}: one is gone"));
            }
        }
        for ps in self.ps_map.values() {
            if !self.names_a_live_window(ps.hwnd) { return Err(format!("presentation space {:#x}: window {:#x} is gone", ps.hps, ps.hwnd)); }
        }
        for &(h, id) in self.timers.keys() {
            if !self.names_a_live_window(h) { return Err(format!("timer {id} of window {h:#x}, which is gone")); }
        }
        Ok(())
    }

    /// Start the modal loop of `dialog`: its owner's frame is disabled while
    /// it runs (if it was enabled), and `destroy` says whether the dialog
    /// goes away when the loop ends.
    pub fn begin_modal_dialog(&mut self, dialog: u32, destroy: bool) {
        use super::constants::WS_DISABLED;
        let Some(owner) = self.windows.get(&dialog).map(|w| w.owner) else { return };
        let frame = if self.windows.contains_key(&owner) { self.find_frame_for_hwnd(owner) } else { 0 };
        let disable = frame != 0 && frame != dialog && !self.frame_disabled(frame);
        if disable && let Some(f) = self.windows.get_mut(&frame) {
            f.style |= WS_DISABLED;
        }
        if let Some(d) = self.windows.get_mut(&dialog) {
            // (A loop within the dialog's loop finds the owner disabled: it
            // is still this dialog's to enable.)
            if disable { d.modal_owner = frame; }
            d.destroy_on_dismiss = destroy;
        }
    }

    /// End the modal loop of `dialog`: take it off the screen
    /// (`close_dialog`), enable the owner frame it disabled, and destroy it
    /// when it was started that way. Returns the dialog result
    /// (`DID_CANCEL` when the dialog no longer exists).
    pub fn finish_modal_dialog(&mut self, dialog: u32) -> u32 {
        let (result, destroy) = self.end_modal_dialog(dialog);
        if destroy {
            self.destroy_window(dialog);
        }
        result
    }

    /// [`finish_modal_dialog`](Self::finish_modal_dialog) without the
    /// destruction: returns the dialog result and whether the dialog is to
    /// be destroyed now (`WinDlgBox`), which the modal loop does with
    /// `WM_DESTROY` (`pm_destroy.rs`).
    pub fn end_modal_dialog(&mut self, dialog: u32) -> (u32, bool) {
        use super::constants::{DID_CANCEL, WS_DISABLED};
        let Some((result, owner, destroy, dismissed, shown)) = self.windows.get(&dialog)
            .map(|w| (w.dialog_result, w.modal_owner, w.destroy_on_dismiss, w.dialog_dismissed, w.visible))
            else { return (DID_CANCEL, false) };
        let answer = (if dismissed { result } else { DID_CANCEL }, destroy);
        // Closed as it was dismissed: what happened since stays.
        if dismissed && owner == 0 && !shown && !self.z_order.contains(&dialog) { return answer; }
        // First: a disabled owner would not be made active again.
        if owner != 0 && let Some(f) = self.windows.get_mut(&owner) {
            f.style &= !WS_DISABLED;
        }
        if let Some(d) = self.windows.get_mut(&dialog) { (d.modal_owner, d.show_when_idle, d.own_loop) = (0, false, false); }
        // A message box: before its owner becomes active, which it would
        // keep from that.
        if self.system_modal_box(dialog) { self.system_modal_leaves(dialog); }
        self.close_dialog(dialog);
        // Its owner is enabled: the focus may go back into it.
        self.give_focus_back();
        answer
    }

    /// The owner of a dialog whose parent is `parent` and for which the
    /// program named `owner`: "a search is made up the parent hierarchy,
    /// starting at the window specified by the hwndOwner parameter, until a
    /// child of the window specified by the hwndParent is found"; without
    /// one, none (`WinLoadDlg`). A handle that is no window is given back,
    /// to be refused.
    pub(super) fn dialog_owner(&self, parent: u32, owner: u32) -> u32 {
        use super::constants::HWND_DESKTOP;
        let of = |h: u32| if h == 0 { HWND_DESKTOP } else { h };
        let mut h = owner;
        // As deep as there are windows: a tree has no way back.
        for _ in 0..=self.windows.len() {
            match self.windows.get(&h) {
                Some(w) if of(w.parent) == of(parent) => return h,
                Some(w) => h = w.parent,
                None if h == owner => return owner,
                None => return 0,
            }
        }
        0
    }

    /// The modal loop of `dialog` begins. It becomes active, so that it
    /// gets what is typed (its `WM_INITDLG` may have shown it with
    /// `SWP_SHOW` alone), and a hidden one is shown when nothing typed is
    /// left ([`Self::show_idle_dialog`]).
    pub(super) fn dialog_loop_begins(&mut self, dialog: u32) {
        match self.windows.get_mut(&dialog) {
            Some(w) if !w.dialog_dismissed => w.show_when_idle = !w.visible,
            _ => return,
        }
        if self.is_frame(dialog) && self.focused_hwnd() != dialog {
            self.first_seen(dialog);
            self.activate_frame(dialog, true);
        }
    }

    /// Show the dialog of a modal loop that was hidden as the loop began,
    /// "when the queue is empty. It is therefore possible for the
    /// experienced user to type ahead" (`WinProcessDlg`): no key and no
    /// command waits. (Other messages do not keep it back: a dialog that
    /// posts itself one after the other would never be seen. Unverified.)
    pub(super) fn show_idle_dialog(&mut self, dialog: u32, hmq: u32) -> bool {
        use super::constants::{WM_CHAR, WM_COMMAND};
        if !self.windows.get(&dialog).is_some_and(|w| w.show_when_idle) { return false; }
        let typed = self.get_mq(hmq)
            .is_some_and(|mq| mq.lock_or_recover().messages.iter().any(|m| matches!(m.msg, WM_CHAR | WM_COMMAND)));
        if typed { return false; }
        let Some(w) = self.windows.get_mut(&dialog) else { return false };
        w.show_when_idle = false;
        if w.visible { return false; }
        self.show_window(dialog, true);
        true
    }

    /// `WinGetDlgMsg`: "the first time that this function is issued, the
    /// owner of the window specified by hwndDlg is disabled".
    pub(super) fn own_dialog_loop(&mut self, dialog: u32) {
        let destroy = match self.windows.get_mut(&dialog) {
            Some(w) if !w.own_loop => { w.own_loop = true; w.destroy_on_dismiss }
            _ => return,
        };
        self.begin_modal_dialog(dialog, destroy);
    }

    /// Take a dismissed dialog off the screen: out of the Z-order (its
    /// owner's frame becomes active, else the window below) and, if one of its controls has the
    /// focus, the focus is released.
    pub fn close_dialog(&mut self, dialog: u32) {
        // "hides the dialog window without destroying it" (WinDismissDlg's
        // remarks; round eight P3: it stayed WS_VISIBLE).
        let owner = self.get_window(dialog).map_or(0, |w| self.find_frame_for_hwnd(w.owner));
        let to_owner = self.focused_hwnd() == dialog && self.is_frame(owner) && !self.frame_disabled(owner)
            && self.get_window(owner).is_some_and(|w| w.visible);
        self.without_modal_of(dialog, |wm| {
            if to_owner { wm.put_active(owner); }
            if wm.get_window(dialog).is_some_and(|w| w.visible) { wm.show_window(dialog, false); }
        });
        self.z_remove(dialog);
        // Raised after the dialog has left: its closing is drawn over it.
        if to_owner && self.z_order.last() != Some(&owner) { self.z_push_top(owner); }
        // (In an embedded dialog, too.)
        if self.is_same_or_descendant(self.focus_hwnd(), dialog) {
            self.put_focus(0);
        }
        if self.is_same_or_descendant(self.pressed_control, dialog) {
            self.pressed_control = 0;
        }
    }

    /// Remove a frame window from the Z-order stack (called on WinDestroyWindow).
    pub fn z_remove(&mut self, frame_hwnd: u32) {
        self.z_order.retain(|&h| h != frame_hwnd);
        if self.desktop_frame == frame_hwnd { self.desktop_frame = 0; }
        if self.focused_hwnd() == frame_hwnd {
            // Focus falls to the new top-most window, if any.
            // Nobody takes the system-modal state over from it.
            self.without_modal_of(frame_hwnd, |wm| {
                let next = wm.z_order.iter().rev().copied().find(|&h| !wm.kept_from_input(h));
                wm.put_active(next.unwrap_or(0));
            });
        }
        self.mark_all_dirty();
    }

    /// Move a frame to the bottom of the Z-order stack.
    pub fn z_push_bottom(&mut self, frame_hwnd: u32) {
        self.z_order.retain(|&h| h != frame_hwnd);
        self.z_order.insert(0, frame_hwnd);
        // Above the desktop frame (ADR-0190), below the Task Bar (ADR-0192).
        self.keep_desktop_at_bottom();
        self.keep_taskbar_on_top();
        // The desktop server puts it below other programs' frames too.
        self.raised_frames.retain(|&h| h != frame_hwnd);
        self.reported_raised.retain(|&h| h != frame_hwnd);
        let list = if on_api_thread() { &mut self.reported_lowered } else { &mut self.lowered_frames };
        note_frame(list, frame_hwnd);
        self.mark_all_dirty();
    }

    /// Insert `frame_hwnd` directly below `behind_hwnd` in the Z-stack.
    /// If `behind_hwnd` is not found, falls back to `z_push_top`.
    pub fn z_insert_behind(&mut self, frame_hwnd: u32, behind_hwnd: u32) {
        self.z_order.retain(|&h| h != frame_hwnd);
        if let Some(pos) = self.z_order.iter().position(|&h| h == behind_hwnd) {
            self.z_order.insert(pos, frame_hwnd);
        } else {
            self.z_order.push(frame_hwnd);
        }
        self.keep_desktop_at_bottom();
        self.keep_taskbar_on_top();
        self.mark_all_dirty();
    }

    /// Make `frame` the desktop frame (`WrpSetDesktopWindow`, ADR-0190):
    /// at the bottom of the Z-order from now on, and below every other
    /// program's frames on the desktop server. 0 clears it.
    pub fn set_desktop_frame(&mut self, frame: u32) {
        self.desktop_frame = frame;
        if frame != 0 { self.z_push_bottom(frame); }
    }

    /// Make `frame` the Task Bar's frame (`WrpSetTaskbarWindow`,
    /// ADR-0192): on top of the Z-order from now on, and above every other
    /// program's frames on the desktop server. 0 clears it.
    pub fn set_taskbar_frame(&mut self, frame: u32) {
        if frame != self.taskbar_frame { self.taskbar_buttons.clear(); }
        self.taskbar_frame = frame;
        if frame != 0 { self.z_push_top(frame); }
    }

    /// The Task Bar's frame back on top of the Z-order, after a frame was
    /// raised above it.
    fn keep_taskbar_on_top(&mut self) {
        let t = self.taskbar_frame;
        if t != 0 && self.z_order.last() != Some(&t) && self.z_order.contains(&t) {
            self.z_order.retain(|&h| h != t);
            self.z_order.push(t);
        }
    }

    /// The desktop frame back at the bottom of the Z-order, after a frame
    /// was put below it.
    fn keep_desktop_at_bottom(&mut self) {
        let d = self.desktop_frame;
        if d != 0 && self.z_order.first() != Some(&d) && self.z_order.contains(&d) {
            self.z_order.retain(|&h| h != d);
            self.z_order.insert(0, d);
        }
    }

    /// Hit-test desktop-absolute point `(px, py)` against the Z-order stack,
    /// returning the top-most visible frame whose bounding box contains the point.
    /// `(px, py)` uses OS/2 coordinates (y=0 at bottom).
    pub fn z_hit_test(&self, px: i32, py: i32) -> Option<u32> {
        // Iterate top-to-bottom (reverse of z_order).
        for &hwnd in self.z_order.iter().rev() {
            if let Some(win) = self.windows.get(&hwnd) {
                if !win.visible { continue; }
                if px >= win.x && px < win.x + win.cx
                    && py >= win.y && py < win.y + win.cy
                {
                    return Some(hwnd);
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    /// A pull-down is as wide as its widest row (label, accelerator text,
    /// their room), never narrower than MENU_DROPDOWN_W; owner-drawn rows
    /// take the width their owner measured.
    /// ADR-0159 addendum 2026-12-13: bitmaps made at a display scale keep
    /// a copy in host pixels, within MAX_BITMAP_HOST_PX together; one past
    /// it stays pels; a removed one gives its share back; a scale known
    /// later gives the bitmaps made before theirs.
    #[test]
    fn bitmaps_keep_host_copies_within_their_bound() {
        use super::super::mutex_ext::MutexExt;
        let mut wm = WindowManager::new();
        let small = wm.create_bitmap(crate::gui::surface::Surface::new(10, 10), 24, 1);
        assert_eq!(wm.bitmaps[&small].surface.lock_or_recover().dp(), 1.0, "none at scale 1");
        wm.set_session_scale(crate::gui::scale::SessionScale::from_milli(2000, 1000).unwrap());
        assert_eq!(wm.bitmaps[&small].surface.lock_or_recover().dp(), 2.0, "given one when the scale came");
        assert_eq!(wm.bitmap_host_px, 400);
        // 4096 × 2048 pels are 32 M host pixels at 2: past the bound with
        // the small one.
        let big = wm.create_bitmap(crate::gui::surface::Surface::new(4096, 2048), 24, 1);
        assert_eq!(wm.bitmaps[&big].surface.lock_or_recover().dp(), 1.0, "past the bound: pels");
        assert!(wm.remove_bitmap(small).is_some());
        assert_eq!(wm.bitmap_host_px, 0);
        let again = wm.create_bitmap(crate::gui::surface::Surface::new(100, 50), 24, 1);
        assert_eq!(wm.bitmaps[&again].surface.lock_or_recover().dp(), 2.0);
        assert_eq!(wm.bitmap_host_px, 200 * 100);
    }

    #[test]
    fn pulldowns_are_as_wide_as_their_items() {
        use super::*;
        use crate::gui::font::{text_width, FontSpec};
        use crate::loader::constants::{MENU_DROPDOWN_W, MIS_OWNERDRAW, MIS_SEPARATOR};
        use crate::loader::res_templates::MenuItem;
        let item = |text: &str, style| MenuItem { id: 1, style, attr: 0, text: text.into(), children: vec![], image: None,
                                                 row_h: 0, col_w: 0, handle: 0 };
        let parent = |children| MenuItem { children, ..item("P", 0) };
        let face = FontSpec::system();
        assert_eq!(pulldown_w(&parent(vec![item("~New", 0)]), face), MENU_DROPDOWN_W, "short items: the least width");
        let long = "~Replace a long piece of text\tCtrl+Shift+H";
        let want = PULLDOWN_TEXT_X + text_width("Replace a long piece of text", face) + PULLDOWN_LABEL_GAP
            + text_width("Ctrl+Shift+H", face) + PULLDOWN_ACCEL_GAP + PULLDOWN_CHECK_X;
        assert!(want > MENU_DROPDOWN_W);
        assert_eq!(pulldown_w(&parent(vec![item("~New", 0), item(long, 0)]), face), want);
        let mut owner = parent(vec![item("", MIS_OWNERDRAW)]);
        owner.col_w = 300;
        assert_eq!(pulldown_w(&owner, face), 302, "the owner's width and the two edges");
        let sep = parent(vec![item("", MIS_SEPARATOR)]);
        assert_eq!(pulldown_w(&sep, face), MENU_DROPDOWN_W);
    }

    /// Stopping a timer wakes its sleeping thread at once (WinStopTimer used
    /// to block for the rest of the period).
    #[test]
    fn timer_stop_interrupts_the_sleep() {
        use std::time::{Duration, Instant};
        let stop = std::sync::Arc::new(super::TimerStop::default());
        assert!(!stop.sleep(Duration::from_millis(5)), "times out when not stopped");
        let s2 = stop.clone();
        let t = std::thread::spawn(move || s2.sleep(Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(20));
        let start = Instant::now();
        stop.stop();
        assert!(t.join().unwrap(), "reports the stop");
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(stop.is_stopped() && stop.sleep(Duration::from_secs(60)), "stays stopped");
    }

    use super::{WindowManager, HWND_SLOT_SHIFT, HWND_LOCAL_MASK, FIRST_LOCAL_HWND, handle_in_slot, handle_slot};
    use super::super::constants::HWND_DESKTOP;

    fn make_frame(wm: &mut WindowManager) -> u32 {
        let h_frame = wm.create_window("TestFrame".to_string(), 0, 0);
        let h_client = wm.create_window("TestClient".to_string(), h_frame, 0);
        wm.frame_to_client.insert(h_frame, h_client);
        h_frame
    }

    /// ADR-0191 addendum (rule 3 enforced): every field of WindowManager
    /// is filed here as holding window handles, and so cleared when a
    /// window is destroyed (`destroy_window`, `forget_doomed` and the
    /// tables' `forget_windows`; `check_invariants` checks most), or as
    /// holding none. The destructuring has no `..`: a field added later
    /// does not compile until its author files it, and clears it if it
    /// holds a window.
    #[test]
    fn every_window_manager_field_is_filed_for_destruction() {
        let wm = WindowManager::new();
        let WindowManager {
            // Window handles: cleared at a window's destruction.
            windows: _, frame_to_client: _, ps_map: _, timers: _, clip: _,
            capture: _, tracks: _, desktop_outline: _, desktop_outline_changed: _, track_held: _, mult_minmax: _, place: _, notices: _, msg_interest: _, filter_checks: _, message_input: _, interest_asked: _, find_word: _, window_accel: _, frame_flash: _, z_order: _,
            focus: _, pressed_control: _, dialog_drag: _, dialog_key_move: _,
            menu_hover_wait: _, cursors: _, text_caret: _, dirty: _, surfaces: _, minimized_surfaces: _, dcs: _, print_jobs: _, spool_handles: _, metafiles: _, hit_ask: _,
            raised_frames: _, lowered_frames: _, taskbar_frame: _, taskbar_strip: _, taskbar_buttons: _, session_taskbar: _,
            desktop_frame: _, dialog_builds: _, session_desktop: _, reported_raised: _, reported_lowered: _, session_active: _, activation_sent: _,
            enums: _, window_list: _, destroying: _, hidden_with_owner: _, vio_frame: _, help: _, im32: _,
            help_views: _, tracked_frame: _, owner_calls: _, pending_popups: _, drag: _, update_locked: _, update_locker: _,
            update_disabled: _, refresh_disabled: _, std_dialogs: _, switch_list: _, apps: _,
            // No window handles: classes, queues and threads, other kinds
            // of handle, settings, counters, values.
            classes: _, msg_queues: _, tid_to_hmq: _, gui_tx: _, null_timer_queues: _,
            error_infos: _, user_msgs: _, user_datatypes: _,
            accel_tables: _, accel_codepages: _,
            keep_minimized: _, next_hwnd: _, next_hps: _, next_hmq: _, next_haccel: _, drag_pointer: _, cursor_rate_ms: _,
            first_scroll_rate_ms: _, scroll_rate_ms: _, sys_values: _, alt_alone: _, cursor_blink_off: _,
            bitmaps: _, named_pictures: _, bitmap_pels: _, bitmap_host_px: _, regions: _, palettes: _, next_hbm: _, next_hdc: _, input: _,
            input_seq: _, session_work_area: _, handle_slot: _, activation_claimed: _, remote_sends: _, own_sends: _,
            session_link: _, input_tag: _, input_tag_used: _, input_ack: _, handling: _, vio_screen: _, vio_cell: _, vio_screen_cell_h: _,
            session_scale: _, system_modal: _, sys_colors: _, key_state: _, pending_guest_frees: _, pending_pointer_frees: _, frame_resources: _, destroyed: _, owner_drawing: _,
            loaded_procedures: _, hooks: _, atoms: _, vis_lock: _, start_options: _, start_given: _, playback: _, queue_accel: _, dde_inits: _,
        } = &wm;
    }

    /// The window-handle holders the second soundness survey found are
    /// cleared when their window is destroyed (ADR-0191 addendum).
    #[test]
    fn destruction_clears_the_handle_holders_the_survey_found() {
        let mut wm = WindowManager::new();
        let doomed = wm.create_window("WC_BUTTON".into(), 1, 0);
        wm.reported_raised.push(doomed);
        wm.reported_lowered.push(doomed);
        (wm.session_active, wm.vio_frame, wm.activation_sent.frame) = (doomed, doomed, doomed);
        wm.owner_calls.push_back(super::super::pm_owner::OwnerCall { control: doomed, kind: super::super::pm_owner::OwnerCallKind::MenuEnd { id: 1 } });
        wm.track_held.insert(3, super::OS2Message { hwnd: doomed, msg: 2, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None });
        let r = super::super::pm_minmax::WinRect { x: 0, y: 0, cx: 1, cy: 1 };
        wm.mult_minmax.insert(3, vec![vec![(doomed, 77, 0, r), (78, 79, 0, r)]]);
        assert!(wm.destroy_window(doomed));
        assert_eq!(wm.mult_minmax[&3][0].iter().map(|e| e.0).collect::<Vec<_>>(), [0, 78],
                   "the change for the destroyed frame forgotten, its place kept");
        assert!(wm.reported_raised.is_empty() && wm.reported_lowered.is_empty());
        assert_eq!((wm.session_active, wm.vio_frame, wm.activation_sent.frame), (0, 0, 0));
        assert!(wm.owner_calls.is_empty() && wm.track_held.is_empty());
    }

    /// ADR-0191 rule 2 (round three): no presentation space for a window
    /// that is gone (it would outlive it); one of no window still made.
    #[test]
    fn no_presentation_space_for_a_window_that_is_gone() {
        let mut wm = WindowManager::new();
        assert_eq!(wm.create_ps(0xDEAD_0001), 0);
        assert!(wm.create_ps(0) != 0, "a PS of no window");
    }

    /// The accelerator table and the icon Warpine loaded for a frame go with
    /// it: after 4096 frames new ones had no accelerators. A table the
    /// program has set for another window stays.
    #[test]
    fn what_was_loaded_for_a_frame_goes_with_it() {
        use super::super::pm_frame::FrameResources;
        let mut wm = WindowManager::new();
        let (frame, other) = (wm.create_window("A".into(), 1, 0), wm.create_window("A".into(), 1, 0));
        let tables: Vec<u32> = (0..3).map(|_| wm.add_accel_table(Vec::new())).collect();
        wm.keep_frame_resources(frame, Some(tables[0]), Some(77));
        wm.keep_frame_resources(frame, Some(tables[1]), None);
        assert!(!wm.accel_tables.contains_key(&tables[0]), "replaced");
        assert_eq!((wm.frame_resources[&frame], wm.pending_pointer_frees.len()), (FrameResources { accel: tables[1], icon: 77 }, 0));
        wm.keep_frame_resources(other, Some(tables[2]), None);
        wm.set_window_accel(frame, tables[2]);
        assert!(wm.destroy_window(other));
        assert!(wm.accel_tables.contains_key(&tables[2]), "in use elsewhere");
        assert!(wm.destroy_window(frame));
        assert!(!wm.accel_tables.contains_key(&tables[1]) && wm.frame_resources.is_empty());
        assert_eq!(wm.pending_pointer_frees, [77]);
    }

    /// ADR-0191 addendum / ADR-0193 rule 4: what PM keeps for a thread
    /// goes with it, so a later thread on its vCPU inherits nothing: a
    /// held tracking message, its error-info blocks, the clipboard it held
    /// open; its queue's owner-draw state goes with the queue.
    #[test]
    fn a_threads_end_forgets_what_pm_kept_for_it() {
        let mut wm = WindowManager::new();
        let msg = super::OS2Message { hwnd: 1, msg: 2, mp1: 0, mp2: 0, time: 0, x: 0, y: 0, wide: None };
        wm.track_held.insert(7, msg.clone());
        wm.track_held.insert(8, msg);
        wm.error_infos.insert(0x4000, 7);
        wm.error_infos.insert(0x5000, 8);
        let (theirs, others) = (wm.enums.begin(7, vec![1]).unwrap(), wm.enums.begin(8, vec![1]).unwrap());
        wm.forget_thread(7);
        assert_eq!((wm.enums.end(theirs), wm.enums.end(others)), (false, true), "its enumerations end");
        assert!(!wm.track_held.contains_key(&7) && wm.track_held.contains_key(&8));
        assert_eq!(wm.error_infos.len(), 1);
        assert_eq!(wm.pending_guest_frees, vec![0x4000], "its error-info block is freed, not lost");
        wm.forget_thread(7);
        let hmq = wm.create_mq(437);
        wm.tid_to_hmq.insert(9, hmq);
        wm.owner_drawing.insert(hmq);
        assert!(wm.destroy_mq(9, hmq));
        assert!(!wm.owner_drawing.contains(&hmq), "owner drawing goes with the queue");
    }

    #[test]
    fn moving_a_frame_leaves_its_controls_where_they_are_in_it() {
        use super::super::constants::FRAME_MIN_VISIBLE_W;
        let mut wm = WindowManager::new();
        let frame = make_frame(&mut wm);
        let client = wm.frame_to_client[&frame];
        {
            let w = wm.get_window_mut(frame).unwrap();
            (w.x, w.y, w.cx, w.cy) = (32, 256, 640, 480);
        }
        let entry = wm.create_window("WC_ENTRYFIELD".into(), client, 0);
        {
            let w = wm.get_window_mut(entry).unwrap();
            (w.x, w.y, w.cx, w.cy) = (10, 200, 200, 25);
            w.visible = true;
        }
        let before = wm.get_abs_rect_in_frame(entry);
        wm.move_frame(frame, 232, 56);
        assert_eq!(wm.get_window(frame).map(|w| (w.x, w.y)), Some((232, 56)));
        assert_eq!(wm.get_window(client).map(|w| (w.x, w.y)), Some((0, 0)), "the client stays put in its frame");
        assert_eq!(wm.get_abs_rect_in_frame(entry), before);
        assert_eq!(wm.control_at(frame, 20, 210), Some((entry, 10, 10)));
        // Kept partly on the desktop.
        wm.move_frame(frame, -5000, -40);
        assert_eq!(wm.get_window(frame).map(|w| (w.x, w.y)), Some((FRAME_MIN_VISIBLE_W - 640, 0)));
    }

    /// A std window with a button, an overlapping entry field created later,
    /// a static label and a disabled list box.
    #[test]
    fn control_at_finds_topmost_enabled_control_in_local_coords() {
        use super::super::constants::WS_DISABLED;
        let mut wm = WindowManager::new();
        let frame = wm.create_window("App".into(), 0, 0);
        let client = wm.create_window("App".into(), frame, 0);
        wm.frame_to_client.insert(frame, client);
        let add = |wm: &mut WindowManager, class: &str, rect: (i32, i32, i32, i32), style: u32| {
            let h = wm.create_window(class.into(), client, 0);
            let w = wm.get_window_mut(h).unwrap();
            (w.x, w.y, w.cx, w.cy) = rect;
            w.visible = true;
            w.style = style;
            h
        };
        let button = add(&mut wm, "WC_BUTTON", (10, 10, 100, 30), 0);
        let entry = add(&mut wm, "WC_ENTRYFIELD", (50, 20, 100, 30), 0);
        let _label = add(&mut wm, "WC_STATIC", (200, 10, 50, 20), 0);
        let _disabled = add(&mut wm, "WC_LISTBOX", (300, 10, 50, 50), WS_DISABLED);

        assert_eq!(wm.control_at(frame, 12, 15), Some((button, 2, 5)));
        // Overlap: the later sibling is painted on top, so it wins.
        assert_eq!(wm.control_at(frame, 60, 25), Some((entry, 10, 5)));
        // Edges: left/bottom inclusive, right/top exclusive.
        assert_eq!(wm.control_at(frame, 10, 10), Some((button, 0, 0)));
        assert_eq!(wm.control_at(frame, 150, 49), None);
        assert_eq!(wm.control_at(frame, 149, 49), Some((entry, 99, 29)));
        // Static text and disabled controls are transparent; so is empty space.
        assert_eq!(wm.control_at(frame, 210, 15), None);
        assert_eq!(wm.control_at(frame, 310, 15), None);
        assert_eq!(wm.control_at(frame, 400, 400), None);
        assert_eq!(wm.control_at(frame, -5, -5), None);
        // Not a std frame (no client): nothing is routed.
        assert_eq!(wm.control_at(client, 12, 15), None);
        assert_eq!(wm.control_at(0xDEAD, 12, 15), None);
    }

    #[test]
    fn key_target_prefers_valid_focus_window_of_active_frame() {
        let mut wm = WindowManager::new();
        let f1 = wm.create_window("App".into(), 0, 0);
        let c1 = wm.create_window("App".into(), f1, 0);
        wm.frame_to_client.insert(f1, c1);
        let f2 = wm.create_window("App".into(), 0, 0);
        let c2 = wm.create_window("App".into(), f2, 0);
        wm.frame_to_client.insert(f2, c2);
        let entry = wm.create_window("WC_ENTRYFIELD".into(), c1, 0);
        wm.get_window_mut(entry).unwrap().visible = true;
        wm.start_active(f1);

        assert_eq!(wm.key_target(), f1, "no focus window: the active frame");
        wm.start_focus(entry);
        assert_eq!(wm.key_target(), entry);
        // The focus window belongs to another frame than the active one.
        wm.start_active(f2);
        assert_eq!(wm.key_target(), f2);
        wm.start_active(f1);
        // Hidden or destroyed focus windows do not swallow keys.
        wm.get_window_mut(entry).unwrap().visible = false;
        assert_eq!(wm.key_target(), f1);
        wm.start_focus(0xDEAD);
        assert_eq!(wm.key_target(), f1);
    }

    #[test]
    fn notify_target_is_owner_else_parent() {
        let mut wm = WindowManager::new();
        let parent = wm.create_window("App".into(), 0, 0);
        let other = wm.create_window("App".into(), 0, 0);
        let ctl = wm.create_window("WC_LISTBOX".into(), parent, 0);
        assert_eq!(wm.notify_target(ctl), parent);
        wm.get_window_mut(ctl).unwrap().owner = other;
        assert_eq!(wm.notify_target(ctl), other);
        assert_eq!(wm.notify_target(0xDEAD), 0);
    }

    /// "hides the dialog window without destroying it" (WinDismissDlg):
    /// a modal loop's end leaves a WinProcessDlg dialog, hidden (round
    /// eight P3).
    #[test]
    fn a_dismissed_dialog_is_hidden_not_destroyed() {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.to_string(), 0, hmq);
        wm.get_window_mut(dlg).unwrap().visible = true;
        wm.z_push_top(dlg);
        wm.begin_modal_dialog(dlg, false);
        let (_, destroy) = wm.end_modal_dialog(dlg);
        assert!(!destroy, "left to the caller");
        assert!(wm.is_window(dlg));
        assert!(!wm.get_window(dlg).unwrap().visible, "hidden");
        assert!(!wm.z_order.contains(&dlg));
    }

    /// A dialog closed gives the focus back to the control that had it, one
    /// that opened another dialog's too; not to one hidden, disabled or
    /// gone meanwhile (it stayed with none, and the keys went nowhere).
    #[test]
    fn a_closed_dialog_gives_the_focus_back() {
        use super::super::constants::WS_DISABLED;
        fn opened(wm: &mut WindowManager, hmq: u32, owner: u32) -> (u32, u32) {
            let dlg = wm.create_window(WindowManager::DIALOG_CLASS.to_string(), HWND_DESKTOP, hmq);
            let button = wm.create_window("WC_BUTTON".to_string(), dlg, hmq);
            for h in [dlg, button] { wm.get_window_mut(h).unwrap().visible = true; }
            wm.get_window_mut(dlg).unwrap().owner = owner;
            wm.z_push_top(dlg);
            wm.start_active(dlg);
            wm.focus_new_dialog(button);
            wm.begin_modal_dialog(dlg, true);
            (dlg, button)
        }
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let frame = make_frame(&mut wm);
        let entry = wm.create_window("WC_ENTRYFIELD".to_string(), frame, hmq);
        for h in [frame, entry] { wm.get_window_mut(h).unwrap().visible = true; }
        wm.z_push_top(frame);
        wm.start_active(frame);
        wm.start_focus(entry);
        let (outer, button) = opened(&mut wm, hmq, frame);
        let (inner, _) = opened(&mut wm, hmq, outer);
        wm.finish_modal_dialog(inner);
        assert_eq!(wm.focus_hwnd(), button, "the dialog below");
        wm.finish_modal_dialog(outer);
        assert_eq!((wm.focus_hwnd(), wm.focused_hwnd()), (entry, frame));
        let (dlg, _) = opened(&mut wm, hmq, frame);
        wm.get_window_mut(entry).unwrap().style |= WS_DISABLED;
        wm.finish_modal_dialog(dlg);
        assert_eq!(wm.focus_hwnd(), 0, "disabled meanwhile");
        wm.get_window_mut(entry).unwrap().style &= !WS_DISABLED;
        wm.start_focus(entry);
        let (dlg, _) = opened(&mut wm, hmq, frame);
        wm.destroy_window(entry);
        assert_eq!(wm.get_window(frame).unwrap().focus_saved, 0, "gone meanwhile");
        wm.finish_modal_dialog(dlg);
        assert_eq!(wm.focus_hwnd(), 0);
        // Beside a modeless dialog the user goes to and fro.
        let fields = [(); 2].map(|()| {
            let h = wm.create_window("WC_ENTRYFIELD".to_string(), frame, hmq);
            wm.get_window_mut(h).unwrap().visible = true;
            h
        });
        wm.start_focus(fields[0]);
        let (dlg, button) = opened(&mut wm, hmq, frame);
        wm.get_window_mut(frame).unwrap().style &= !WS_DISABLED;
        wm.set_focus(fields[1]);
        wm.set_focus(button);
        wm.finish_modal_dialog(dlg);
        assert_eq!(wm.focus_hwnd(), fields[1], "the last one, not the first");
    }

    #[test]
    fn builtin_control_descendants_lists_visible_controls_in_paint_order() {
        let mut wm = WindowManager::new();
        let client = wm.create_window("AppClient".to_string(), 0, 0);
        let mk = |wm: &mut WindowManager, class: &str, parent: u32, visible: bool, pfn: u32| {
            let h = wm.create_window(class.to_string(), parent, 0);
            let w = wm.get_window_mut(h).unwrap();
            w.visible = visible;
            w.pfn_wp = pfn;
            h
        };
        let button = mk(&mut wm, "WC_BUTTON", client, true, 0);
        let hidden = mk(&mut wm, "WC_LISTBOX", client, false, 0);
        let custom = mk(&mut wm, "AppChild", client, true, 0x1000); // guest-drawn child
        let nested = mk(&mut wm, "WC_STATIC", custom, true, 0);
        let entry = mk(&mut wm, "WC_ENTRYFIELD", client, true, 0);
        let _under_hidden = mk(&mut wm, "WC_STATIC", hidden, true, 0);

        assert_eq!(wm.builtin_control_descendants(client), vec![button, nested, entry]);
        assert!(wm.builtin_control_descendants(button).is_empty());
        assert!(wm.builtin_control_descendants(0xDEAD).is_empty());
    }

    #[test]
    fn query_window_follows_parent_owner_and_sibling_order() {
        use crate::loader::constants::{QW_BOTTOM, QW_NEXT, QW_OWNER, QW_PARENT, QW_PREV, QW_TOP};
        let mut wm = WindowManager::new();
        let parent = wm.create_window("App".to_string(), 0, 0);
        let owner = wm.create_window("App".to_string(), 0, 0);
        // Created bottom to top: `last` is the top-most sibling.
        let first = wm.create_window("WC_BUTTON".to_string(), parent, 0);
        let middle = wm.create_window("WC_BUTTON".to_string(), parent, 0);
        let last = wm.create_window("WC_BUTTON".to_string(), parent, 0);
        wm.get_window_mut(middle).unwrap().owner = owner;

        assert_eq!(wm.query_window(middle, QW_PARENT), parent);
        assert_eq!(wm.query_window(middle, QW_OWNER), owner);
        assert_eq!(wm.query_window(first, QW_OWNER), 0, "no owner");
        assert_eq!(wm.query_window(parent, QW_TOP), last);
        assert_eq!(wm.query_window(parent, QW_BOTTOM), first);
        assert_eq!(wm.query_window(middle, QW_NEXT), first, "next = one lower");
        assert_eq!(wm.query_window(middle, QW_PREV), last, "previous = one higher");
        assert_eq!(wm.query_window(first, QW_NEXT), 0, "bottom has no next");
        assert_eq!(wm.query_window(last, QW_PREV), 0, "top has no previous");
        assert_eq!(wm.query_window(first, QW_TOP), 0, "no children");
        assert_eq!(wm.query_window(middle, 99), 0, "unknown code");
        assert_eq!(wm.query_window(0xDEAD, QW_PARENT), 0, "unknown window");
    }

    /// Random sequences of window operations (create, destroy, re-parent,
    /// owners, Z-order, focus, capture, clipboard, frames' clients) keep
    /// the window manager's invariants after every step (ADR-0191 rule 5).
    /// A fixed generator, so a failure repeats with its seed.
    #[test]
    fn random_window_operations_keep_the_invariants() {
        for seed in 1..=200u64 {
            let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            let mut next = move |n: usize| -> usize {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % n.max(1) as u64) as usize
            };
            let mut wm = WindowManager::new();
            for step in 0..300 {
                let live: Vec<u32> = wm.windows.keys().copied().collect();
                let any = |i: usize| live.get(i).copied().unwrap_or(HWND_DESKTOP);
                let (a, b) = (any(next(live.len() + 1)), any(next(live.len() + 1)));
                let op = next(10);
                match op {
                    0 | 1 => { let _ = wm.create_window("App".into(), if next(4) == 0 { HWND_DESKTOP } else { a }, 0); }
                    2 => { let _ = wm.destroy_window(a); }
                    3 => { let _ = wm.set_parent(a, b); }
                    4 => if let Some(w) = wm.get_window_mut(a) { w.owner = b; },
                    5 => if wm.is_window(a) && wm.get_window(a).is_some_and(|w| w.parent == HWND_DESKTOP) { wm.z_push_top(a); },
                    6 => if wm.is_window(a) { wm.start_active(if wm.is_window(b) { b } else { 0 }); wm.start_focus(a); },
                    7 => if wm.is_window(a) { wm.set_capture(a); wm.pressed_control = a; },
                    8 => if wm.is_window(a) { (wm.clip.owner, wm.clip.viewer, wm.update_locked) = (a, a, a); },
                    _ => if wm.is_window(a) && wm.is_window(b) && a != b { wm.frame_to_client.insert(a, b); },
                }
                if let Err(e) = wm.check_invariants() {
                    panic!("seed {seed}, step {step}, operation {op} on {a:#x} / {b:#x}: {e}");
                }
            }
        }
    }

    #[test]
    fn destroy_window_removes_the_whole_subtree() {
        let mut wm = WindowManager::new();
        let frame = wm.create_window("App".into(), 1, 0);
        let client = wm.create_window("App".into(), frame, 0);
        let button = wm.create_window("WC_BUTTON".into(), client, 0);
        let other = wm.create_window("App".into(), 1, 0);
        wm.frame_to_client.insert(frame, client);
        wm.z_push_top(other);
        wm.z_push_top(frame);
        wm.start_active(frame);
        wm.frame_surface(frame);
        wm.start_focus(button);
        wm.pressed_control = button;
        wm.set_capture(client);
        let t = wm.add_accel_table(Vec::new());
        wm.set_window_accel(frame, t);

        assert!(wm.destroy_window(frame));
        for h in [frame, client, button] {
            assert!(!wm.is_window(h));
        }
        assert!(wm.is_window(other));
        assert!(!wm.z_order.contains(&frame) && !wm.frame_to_client.contains_key(&frame));
        assert!(!wm.surfaces.contains_key(&frame) && wm.accel_table_of(frame).is_none());
        assert_eq!((wm.focus_hwnd(), wm.pressed_control, wm.capture.hwnd()), (0, 0, 0));
        assert_eq!(wm.focused_hwnd(), other, "the next window is active");
        assert!(!wm.destroy_window(frame), "already gone");

        // Nothing else names a destroyed window (ADR-0191 rule 3).
        let owned = wm.create_window("App".into(), 1, 0);
        let doomed = wm.create_window("App".into(), 1, 0);
        wm.get_window_mut(owned).unwrap().owner = doomed;
        wm.get_window_mut(owned).unwrap().modal_owner = doomed;
        (wm.clip.owner, wm.clip.viewer, wm.update_locked) = (doomed, doomed, doomed);
        wm.tracked_frame = Some(doomed);
        wm.dialog_drag = Some((doomed, 1, 2));
        wm.dialog_key_move = Some((doomed, (1, 2), 3));
        wm.raised_frames.push(doomed);
        wm.lowered_frames.push(doomed);
        wm.window_list.push(doomed);
        wm.frame_to_client.insert(owned, doomed);
        wm.hidden_with_owner.insert(owned, vec![doomed]);
        assert!(wm.destroy_window(doomed));
        let w = wm.get_window(owned).unwrap();
        assert_eq!((w.owner, w.modal_owner), (0, 0));
        assert_eq!((wm.clip.owner, wm.clip.viewer, wm.update_locked), (0, 0, 0));
        assert!(wm.tracked_frame.is_none() && wm.dialog_drag.is_none() && wm.dialog_key_move.is_none());
        assert!(!wm.raised_frames.contains(&doomed) && !wm.lowered_frames.contains(&doomed));
        assert!(!wm.window_list.contains(&doomed) && !wm.frame_to_client.contains_key(&owned));
        assert!(wm.hidden_with_owner[&owned].is_empty());

        // A child is unlinked from its parent.
        let child = wm.create_window("WC_BUTTON".into(), other, 0);
        assert!(wm.destroy_window(child));
        assert!(wm.get_window(other).unwrap().children.is_empty());
    }

    #[test]
    fn queue_codepage_follows_the_window_queue() {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(850);
        let w = wm.create_window("A".into(), 0, hmq);
        let orphan = wm.create_window("B".into(), 0, 0);
        assert_eq!(wm.queue_codepage(w), Some(850));
        wm.get_mq(hmq).unwrap().lock().unwrap().codepage = 1004;
        assert_eq!(wm.queue_codepage(w), Some(1004));
        assert_eq!(wm.queue_codepage(orphan), None);
        assert_eq!(wm.queue_codepage(0xDEAD), None);
        // A PS created for the window starts with its queue's codepage.
        let hps = wm.create_ps(w);
        assert_eq!(wm.ps_map[&hps].codepage, 1004);
        let hps_orphan = wm.create_ps(orphan);
        assert_eq!(wm.ps_map[&hps_orphan].codepage, 0);
    }

    #[test]
    fn descendants_are_found_through_parents() {
        let mut wm = WindowManager::new();
        let a = wm.create_window("A".into(), 0, 0);
        let b = wm.create_window("B".into(), a, 0);
        let c = wm.create_window("C".into(), b, 0);
        assert!(wm.is_same_or_descendant(c, a));
        assert!(wm.is_same_or_descendant(a, a));
        assert!(!wm.is_same_or_descendant(a, c));
        assert!(!wm.is_same_or_descendant(0xDEAD, a));
    }

    /// A thread's windows go with it: every window of its queue, with the
    /// descendants; other queues' windows stay.
    #[test]
    fn a_queues_windows_are_destroyed_with_it() {
        let mut wm = WindowManager::new();
        let (q1, q2) = (wm.create_mq(437), wm.create_mq(437));
        let frame = wm.create_window("App".into(), 1, q1);
        let client = wm.create_window("App".into(), frame, q1);
        wm.frame_to_client.insert(frame, client);
        wm.z_push_top(frame);
        let kid = wm.create_window("WC_BUTTON".into(), client, q1);
        let other = wm.create_window("App".into(), 1, q2);
        let obj = wm.create_window("Obj".into(), 0, q1);
        assert_eq!(wm.destroy_queue_windows(q1), 2, "the frame tree and the object window");
        for h in [frame, client, kid, obj] { assert!(wm.get_window(h).is_none(), "{h}"); }
        assert!(!wm.z_order.contains(&frame));
        assert!(wm.get_window(other).is_some());
        assert_eq!(wm.destroy_queue_windows(0), 0);
    }

    #[test]
    fn layout_frame_puts_client_below_title_bar() {
        use crate::loader::constants::{chrome_title_height, FCF_TITLEBAR};
        let mut wm = WindowManager::new();
        let frame = make_frame(&mut wm);
        {
            let w = wm.get_window_mut(frame).unwrap();
            w.cx = 640; w.cy = 480; w.frame_flags = FCF_TITLEBAR;
        }
        assert_eq!(wm.frame_chrome_top_h(frame), chrome_title_height());
        assert_eq!(wm.layout_frame(frame), (640, 480 - chrome_title_height()));
        let client = wm.frame_to_client[&frame];
        assert_eq!(wm.get_window(client).unwrap().cy, 480 - chrome_title_height());
    }

    #[test]
    fn attach_menu_shrinks_client_and_places_bar_above_it() {
        use crate::loader::constants::{chrome_title_height, FCF_TITLEBAR, menu_bar_height};
        let mut wm = WindowManager::new();
        let frame = make_frame(&mut wm);
        {
            let w = wm.get_window_mut(frame).unwrap();
            w.cx = 640; w.cy = 480; w.frame_flags = FCF_TITLEBAR;
        }
        wm.layout_frame(frame);
        wm.dirty.clear();
        let menu = wm.create_window("#Menu".to_string(), frame, 0);

        assert_eq!(wm.attach_menu(frame, menu), 0, "no previous menu");
        let client_cy = 480 - chrome_title_height() - menu_bar_height() as i32;
        assert_eq!(wm.frame_chrome_top_h(frame), chrome_title_height() + menu_bar_height() as i32);
        let client = wm.frame_to_client[&frame];
        assert_eq!(wm.get_window(client).unwrap().cy, client_cy);
        // The bar occupies the strip directly above the client, so they never overlap.
        let m = wm.get_window(menu).unwrap();
        assert_eq!((m.x, m.y, m.cx, m.cy), (0, client_cy, 640, menu_bar_height() as i32));
        assert!(wm.dirty.contains(&frame), "attaching a menu must request a recomposite");

        // Detaching gives the strip back to the client.
        assert_eq!(wm.attach_menu(frame, 0), menu);
        assert_eq!(wm.get_window(client).unwrap().cy, 480 - chrome_title_height());
    }

    /// Round eight P1: a pull-down's rows and a menu bar grow with the
    /// menu's font; a measured row keeps its height.
    #[test]
    fn pulldown_rows_and_bars_grow_with_the_font() {
        use crate::gui::font::FontSpec;
        use crate::loader::constants::{menu_bar_height, menu_bar_height_for, MENU_DROPDOWN_ITEM_H};
        let sys = FontSpec::system();
        let big = super::menu_face(Some(FontSpec::from_facename("Helv", false, false, 32)));
        assert_eq!(super::pulldown_row_h(sys), MENU_DROPDOWN_ITEM_H);
        assert!(super::pulldown_row_h(big) > MENU_DROPDOWN_ITEM_H, "a taller row");
        assert_eq!(menu_bar_height_for(sys.px), i32::from(menu_bar_height()));
        assert!(menu_bar_height_for(big.px) > i32::from(menu_bar_height()), "a taller bar");
        let mut item = super::MenuItem { id: 1, style: 0, attr: 0, text: "x".into(), children: vec![], image: None, row_h: 0, col_w: 0, handle: 0 };
        assert_eq!(item.row_h(big), super::pulldown_row_h(big));
        item.row_h = 40;
        assert_eq!(item.row_h(big), 40, "the owner's measure");
    }

    #[test]
    fn menu_bar_item_width_ignores_mnemonic_marker() {
        use super::{menu_bar_item_width, menu_label};
        assert_eq!(menu_label("~File"), "File");
        let sys = crate::gui::font::FontSpec::system();
        let mono = crate::gui::font::FontSpec::from_facename("Courier", false, false, 16);
        assert_ne!(super::menu_bar_item_width("File", mono), super::menu_bar_item_width("File", sys),
                   "measured in the menu's face");
        assert_eq!(super::menu_face(None), sys);
        assert_eq!(super::title_face(None), crate::gui::font::FontSpec::system_bold());
        let big = crate::gui::font::FontSpec::from_facename("Helv", false, false, 40);
        // The bar grows with the face, up to MAX_BAR_HEIGHT (round eight P1).
        assert_eq!(super::title_face(Some(big)).px, 40);
        let huge = crate::gui::font::FontSpec::from_facename("Helv", false, false, 400);
        assert_eq!(super::title_face(Some(huge)).px, crate::loader::constants::max_bar_text_px());
        assert_eq!(crate::loader::constants::title_bar_height_for(super::title_face(Some(huge)).px),
                   crate::loader::constants::MAX_BAR_HEIGHT);
        assert_eq!(crate::loader::constants::title_bar_height_for(sys.px), crate::loader::constants::chrome_title_height());
        let menu_bar_item_width = |t: &str| menu_bar_item_width(t, sys);
        assert_eq!(menu_bar_item_width("~File"), menu_bar_item_width("File"));
        // Label width in the proportional system font, plus the fixed padding.
        let label_w = crate::gui::font::text_width("File", crate::gui::font::FontSpec::system());
        assert_eq!(menu_bar_item_width("File"), label_w + crate::loader::constants::MENU_BAR_ITEM_PAD);
        assert!(menu_bar_item_width("WWWW") > menu_bar_item_width("iiii"));
    }

    #[test]
    fn z_push_top_adds_and_deduplicates() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);
        let f3 = make_frame(&mut wm);

        wm.z_push_top(f1);
        wm.z_push_top(f2);
        wm.z_push_top(f3);
        assert_eq!(wm.z_order, vec![f1, f2, f3]);

        // Pushing f1 again brings it to top.
        wm.z_push_top(f1);
        assert_eq!(wm.z_order, vec![f2, f3, f1]);
    }

    #[test]
    fn z_push_bottom_places_at_index_zero() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);
        let f3 = make_frame(&mut wm);

        wm.z_push_top(f1);
        wm.z_push_top(f2);
        wm.z_push_top(f3);
        // Stack: [f1, f2, f3]

        wm.z_push_bottom(f3);
        assert_eq!(wm.z_order, vec![f3, f1, f2]);
    }

    #[test]
    fn z_insert_behind_positions_correctly() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);
        let f3 = make_frame(&mut wm);

        wm.z_push_top(f1);
        wm.z_push_top(f2);
        // Stack: [f1, f2]

        // Insert f3 behind (below) f2.
        wm.z_insert_behind(f3, f2);
        assert_eq!(wm.z_order, vec![f1, f3, f2]);
    }

    #[test]
    fn z_remove_cleans_up_focus() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);

        wm.z_push_top(f1);
        wm.z_push_top(f2);
        wm.start_active(f2);

        wm.z_remove(f2);
        // f2 gone; focus falls back to new top (f1).
        assert_eq!(wm.focused_hwnd(), f1);
        assert!(!wm.z_order.contains(&f2));
    }

    #[test]
    fn window_handles_carry_the_desktop_slot_and_stay_in_its_range() {
        let mut wm = WindowManager::new();
        wm.set_handle_slot(2);
        let a = wm.create_window("X".into(), 0, 0);
        assert_eq!(a, 3 << HWND_SLOT_SHIFT | FIRST_LOCAL_HWND);
        assert!(handle_in_slot(a, 2) && !handle_in_slot(a, 1));
        // Too late once windows exist.
        wm.set_handle_slot(5);
        assert!(handle_in_slot(wm.create_window("X".into(), 0, 0), 2));
        // The last local number wraps to the first free one.
        wm.next_hwnd = 3 << HWND_SLOT_SHIFT | HWND_LOCAL_MASK;
        let last = wm.create_window("X".into(), 0, 0);
        assert_eq!(last & HWND_LOCAL_MASK, HWND_LOCAL_MASK);
        let next = wm.create_window("X".into(), 0, 0);
        assert_eq!(next, 3 << HWND_SLOT_SHIFT | (FIRST_LOCAL_HWND + 2), "a and the second window hold the first two");
    }

    #[test]
    fn other_slots_handles_are_foreign_and_their_active_frame_is_reported() {
        let mut wm = WindowManager::new();
        let other = 5 << HWND_SLOT_SHIFT | FIRST_LOCAL_HWND;
        assert!(!wm.is_foreign(other), "no desktop server: nothing is foreign");
        wm.set_handle_slot(2);
        assert_eq!(handle_slot(other), Some(4));
        assert_eq!((handle_slot(HWND_DESKTOP), handle_slot(0)), (None, None));
        assert!(wm.is_foreign(other));
        assert!(!wm.is_foreign(3 << HWND_SLOT_SHIFT | FIRST_LOCAL_HWND) && !wm.is_foreign(HWND_DESKTOP));
        // The session's active frame counts while none of ours is active.
        let f = make_frame(&mut wm);
        wm.session_active = other;
        assert_eq!(wm.active_window(), other);
        wm.start_active(f);
        assert_eq!(wm.active_window(), f);
        wm.start_active(0);
        wm.session_active = f;
        assert_eq!(wm.active_window(), 0, "our own frame counts only while focused here");
    }

    #[test]
    fn frames_sent_to_the_bottom_are_remembered_for_the_desktop_server() {
        let mut wm = WindowManager::new();
        let (f1, f2) = (make_frame(&mut wm), make_frame(&mut wm));
        wm.z_push_top(f1);
        wm.z_push_top(f2);
        wm.z_push_bottom(f2);
        assert_eq!((wm.raised_frames.clone(), wm.lowered_frames.clone()), (vec![f1], vec![f2]));
        wm.z_push_top(f2);
        assert_eq!((wm.raised_frames.clone(), wm.lowered_frames.clone()), (vec![f1, f2], vec![]));
    }

    #[test]
    fn z_hit_test_returns_top_most_visible() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);

        // f1: covers (0,0)-(100,100), f2: covers (50,50)-(150,150)
        {
            let w = wm.get_window_mut(f1).unwrap();
            w.x = 0; w.y = 0; w.cx = 100; w.cy = 100; w.visible = true;
        }
        {
            let w = wm.get_window_mut(f2).unwrap();
            w.x = 50; w.y = 50; w.cx = 100; w.cy = 100; w.visible = true;
        }

        wm.z_push_top(f1);
        wm.z_push_top(f2); // f2 on top

        // In overlap region (60,60): f2 is on top.
        assert_eq!(wm.z_hit_test(60, 60), Some(f2));
        // In f1-only region (10,10): f1.
        assert_eq!(wm.z_hit_test(10, 10), Some(f1));
        // Outside both.
        assert_eq!(wm.z_hit_test(200, 200), None);
    }

    #[test]
    fn z_hit_test_ignores_invisible_windows() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);

        for &h in &[f1, f2] {
            let w = wm.get_window_mut(h).unwrap();
            w.x = 0; w.y = 0; w.cx = 100; w.cy = 100; w.visible = true;
        }
        wm.z_push_top(f1);
        wm.z_push_top(f2);

        // Hide the top window — hit should fall through to f1.
        wm.get_window_mut(f2).unwrap().visible = false;
        assert_eq!(wm.z_hit_test(50, 50), Some(f1));
    }

    #[test]
    fn mark_dirty_inserts_hwnd() {
        let mut wm = WindowManager::new();
        assert!(wm.dirty.is_empty());
        wm.mark_dirty(0x1000);
        assert!(wm.dirty.contains(&0x1000));
        assert_eq!(wm.dirty.len(), 1);
    }

    #[test]
    fn mark_all_dirty_covers_z_order() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);
        // Use a raw z_order push to avoid the side-effect of mark_all_dirty.
        wm.z_order.push(f1);
        wm.z_order.push(f2);
        wm.dirty.clear();

        wm.mark_all_dirty();
        assert!(wm.dirty.contains(&f1));
        assert!(wm.dirty.contains(&f2));
    }

    /// The GUI thread blocks while nothing is dirty, so marking a window
    /// dirty (e.g. from WinSetWindowPos on the guest thread) must wake it.
    #[test]
    fn marking_dirty_wakes_the_gui_thread() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU32, Ordering};
        let (tx, rx) = crate::gui::create_gui_channel();
        let wake = rx.wake_handle();
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        wake.set_hook(Box::new(move || { c.fetch_add(1, Ordering::Relaxed); }));

        let mut wm = WindowManager::new();
        wm.mark_dirty(0x1000); // no channel yet: must not panic
        wm.gui_tx = Some(tx);
        wm.mark_dirty(0x1000);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        wake.rearm();
        wm.mark_all_dirty();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn z_push_top_marks_dirty() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        wm.dirty.clear();
        wm.z_push_top(f1);
        assert!(!wm.dirty.is_empty(), "z_push_top must mark dirty");
    }

    #[test]
    fn z_remove_marks_dirty() {
        let mut wm = WindowManager::new();
        let f1 = make_frame(&mut wm);
        let f2 = make_frame(&mut wm);
        wm.z_order.push(f1);
        wm.z_order.push(f2);
        wm.dirty.clear();
        wm.z_remove(f1);
        assert!(!wm.dirty.is_empty(), "z_remove must mark dirty");
    }

    /// Controls on a notebook's page in a frame (the Workplace Shell's
    /// Settings pages) are on a dialog's surface, as those in a dialog are;
    /// a frame's client and its other children are not, nor the notebook.
    #[test]
    fn a_notebook_page_in_a_frame_is_a_dialog_surface() {
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(438);
        let frame = wm.create_window("WC_FRAME".into(), HWND_DESKTOP, hmq);
        let client = wm.create_window("MyClient".into(), frame, hmq);
        let button = wm.create_window("WC_BUTTON".into(), client, hmq);
        let nb = wm.create_window("WC_NOTEBOOK".into(), client, hmq);
        let page = wm.create_window("WrpPage".into(), nb, hmq);
        let radio = wm.create_window("WC_BUTTON".into(), page, hmq);
        assert!(wm.on_dialog_surface(radio) && wm.on_dialog_surface(page));
        assert!(!wm.on_dialog_surface(button) && !wm.on_dialog_surface(client) && !wm.on_dialog_surface(nb));
        let dlg = wm.create_window(WindowManager::DIALOG_CLASS.into(), HWND_DESKTOP, hmq);
        let label = wm.create_window("WC_STATIC".into(), dlg, hmq);
        assert!(wm.on_dialog_surface(label), "a dialog's control as before");
    }

    /// A hidden window, or one inside a hidden one, draws nothing; the
    /// frame's client counts as shown whatever its flag, and so do
    /// Warpine's `#` pseudo-windows.
    #[test]
    fn hidden_windows_below_their_frame_draw_nothing() {
        use super::super::constants::FID_CLIENT;
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(439);
        let make = |wm: &mut WindowManager, class: &str, parent: u32, visible: bool| {
            let h = wm.create_window(class.into(), parent, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.visible, w.cx, w.cy) = (visible, 50, 20);
            h
        };
        let frame = make(&mut wm, "WC_FRAME", HWND_DESKTOP, true);
        let client = make(&mut wm, "MyClient", frame, false);
        wm.get_window_mut(client).unwrap().id = FID_CLIENT;
        let shown = make(&mut wm, "WrpPage", client, true);
        let turned = make(&mut wm, "WrpPage", client, false);
        let inside = make(&mut wm, "WC_BUTTON", turned, true);
        let menu = make(&mut wm, "#Menu", frame, false);
        assert!(!wm.hidden_below_frame(shown, frame), "a client made without WS_VISIBLE still shows");
        assert!(wm.hidden_below_frame(turned, frame) && wm.hidden_below_frame(inside, frame));
        assert!(!wm.hidden_below_frame(menu, frame));
        let target = super::DrawTarget::Child { hwnd: inside, frame };
        assert_eq!(wm.target_visible(target).map(|r| (r.x1 - r.x0, r.y1 - r.y0)), Some((0, 0)));
    }

    /// Tab crosses into and out of a dialog embedded in a dialog (a
    /// notebook's top page): a dialog D with an entry field, a notebook N
    /// and a push button; N's page P (an embedded dialog) holds two
    /// controls. A hidden page's controls are passed over.
    #[test]
    fn tab_crosses_into_a_shown_embedded_dialog() {
        use super::super::constants::{WS_TABSTOP, WS_VISIBLE};
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let make = |wm: &mut WindowManager, class: &str, parent: u32| {
            let h = wm.create_window(class.into(), parent, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.visible, w.style, w.cx, w.cy) = (true, WS_VISIBLE | WS_TABSTOP, 50, 20);
            h
        };
        let d = make(&mut wm, WindowManager::DIALOG_CLASS, HWND_DESKTOP);
        let e1 = make(&mut wm, "WC_ENTRYFIELD", d);
        let nb = make(&mut wm, "WC_NOTEBOOK", d);
        let page = make(&mut wm, WindowManager::DIALOG_CLASS, nb);
        let e2 = make(&mut wm, "WC_ENTRYFIELD", page);
        let ok = make(&mut wm, "WC_BUTTON", page);
        let hidden = make(&mut wm, WindowManager::DIALOG_CLASS, nb);
        let e3 = make(&mut wm, "WC_ENTRYFIELD", hidden);
        wm.get_window_mut(hidden).unwrap().visible = false;
        let b = make(&mut wm, "WC_BUTTON", d);
        assert_eq!((wm.tab_scope(page), wm.tab_scope(d)), (d, d));
        assert_eq!(wm.tab_items(d), vec![e1, nb, e2, ok, b], "the page's controls after the notebook, not e3");
        let mut order = Vec::new();
        wm.start_focus(e1);
        for _ in 0..5 {
            // The page's WinDefDlgProc asks with the page; the dialog's with the dialog.
            let from = if [e2, ok].contains(&wm.focus_hwnd()) { page } else { d };
            wm.start_focus(wm.next_tab_stop(from, false).unwrap());
            order.push(wm.focus_hwnd());
        }
        assert_eq!(order, vec![nb, e2, ok, b, e1]);
        wm.start_focus(e2);
        assert_eq!(wm.next_tab_stop(page, true), Some(nb), "Shift+Tab leaves the page for the notebook");
        let _ = e3;
    }

    /// Tab crosses between a dialog embedded in a client and the client's
    /// controls around it, both ways (ADR-0069).
    #[test]
    fn tab_crosses_between_a_client_and_its_embedded_dialog() {
        use super::super::constants::{WS_TABSTOP, WS_VISIBLE};
        let mut wm = WindowManager::new();
        let hmq = wm.create_mq(437);
        let make = |wm: &mut WindowManager, class: &str, parent: u32| {
            let h = wm.create_window(class.into(), parent, hmq);
            let w = wm.get_window_mut(h).unwrap();
            (w.visible, w.style, w.cx, w.cy) = (true, WS_VISIBLE | WS_TABSTOP, 50, 20);
            h
        };
        let frame = wm.create_window("App".into(), HWND_DESKTOP, hmq);
        let client = make(&mut wm, "App", frame);
        wm.frame_to_client.insert(frame, client);
        let outer = make(&mut wm, "WC_ENTRYFIELD", client);
        let child = make(&mut wm, WindowManager::DIALOG_CLASS, client);
        let c1 = make(&mut wm, "WC_ENTRYFIELD", child);
        let c2 = make(&mut wm, "WC_BUTTON", child);
        let after = make(&mut wm, "WC_BUTTON", client);
        assert_eq!(wm.tab_scope(child), client, "the client around the dialog");
        assert_eq!(wm.tab_items(client), vec![outer, c1, c2, after]);
        // The dialog's WinDefDlgProc: out of it into the client's controls.
        wm.start_focus(c2);
        assert_eq!(wm.next_tab_stop(child, false), Some(after));
        wm.start_focus(c1);
        assert_eq!(wm.next_tab_stop(child, true), Some(outer));
        // The client's WinDefWindowProc: into the dialog.
        wm.start_focus(outer);
        assert_eq!(wm.tab_around_embedded_dialogs(client, false), Some(c1));
        wm.start_focus(after);
        assert_eq!(wm.tab_around_embedded_dialogs(client, true), Some(c2));
        assert_eq!(wm.tab_around_embedded_dialogs(client, false), Some(outer), "wraps around");
        // Not for a dialog, nor while the focus is elsewhere, nor without a
        // shown embedded dialog.
        assert_eq!(wm.tab_around_embedded_dialogs(child, false), None);
        wm.start_focus(frame);
        assert_eq!(wm.tab_around_embedded_dialogs(client, false), None);
        wm.start_focus(outer);
        wm.get_window_mut(child).unwrap().visible = false;
        assert_eq!(wm.tab_around_embedded_dialogs(client, false), None);
    }
}
