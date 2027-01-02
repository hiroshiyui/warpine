// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop protocol (ADR-0052): the messages a Warpine process (client)
//! and the desktop server exchange over their `SOCK_SEQPACKET` socket.
//!
//! Every message is one packet: a `u16` tag followed by fixed-layout
//! little-endian fields. Decoding is strict and bounded — a short packet,
//! trailing bytes, an unknown tag, a count or length over its limit or text
//! that is not UTF-8 is an error, and the receiver drops the connection.
//! The server treats every client packet as hostile and never waits on a
//! client (ADR-0156); the client checks the
//! server's packets the same way.

/// Protocol version, checked in `Hello` / `Welcome` (11, with
/// `Item::rounded`, was the dropped modern theme's, ADR-0157; 14 added
/// `Welcome::frame_ns`, ADR-0052 addendum; 15 the session's scales,
/// ADR-0159; 16 `HostNotify`, ADR-0171; 17 its image, actions and
/// `HostNote`, ADR-0171 addenda; 18 `Hello` with the client's mount
/// namespace and `Confine`, code review 2026-12-08; 19 …; 20 `Update::desktop`,
/// the Workplace Shell's desktop frame, ADR-0190; 21 `Update::taskbar`, its
/// Task Bar, ADR-0192; 23 `Item::shadow`, ADR-0195; 24 `Input::Compose`,
/// an input method's composition, ADR-0197; 25 `SwitchRetitle`; 26
/// `Input::Wheel`'s horizontal notches, round six; 27 `SystemModal`,
/// `MB_SYSTEMMODAL` across programs, round six; 28 `ClipboardSet` /
/// `ClipboardGet`, the clipboard between programs taken and read by API
/// calls that wait for the server, ADR-0108 addendum 2026-12-15; 29
/// `TextKind`, what the focused control takes, for the host's input
/// method, ADR-0197 addendum 2026-12-16; 30 message parameters of 64 bits,
/// ADR-0188 addendum 10; 31 `WinReply::Wide`, a remote `WinSendMsg`'s
/// result past 32 bits, round nine W2; 32 `Country`, the session's country
/// for its running programs, round nine S6; 33 `ClipboardSetMetafile` /
/// `ClipboardGetMetafile`, a metafile on the clipboard between programs,
/// ADR-0212 step 4; 34 `ClipboardSerials` / `ClipboardEmpty`, the session
/// clipboard's changes counted, round ten K2; 35 `Rejoin` and
/// `KeptClipboard`, programs coming back to a new server, ADR-0224; 36
/// `Item::effect`, the window effects, ADR-0216; 37 `EFFECT_ICON` and
/// `EFFECT_MAXIMIZED`, a window minimized, restored and maximized, and
/// `Update::taskbar_buttons`; 38 `FieldAsk` / `Field`, what the focused window
/// takes once the program is done with the input before, and
/// `Update::overlay_takes_input`, ADR-0215; 39 `InputType`, ADR-0215
/// stage 2; 41 `InputWant`, `InputMode`, `InputSwitch`, `ComposeDetail` and
/// `Field::on`, the input method calls of programs, ADR-0215 stage 4; 42 `Candidates::page`, as many candidates as
/// the engine has selection keys, ADR-0228; 43 `InputMethods`, ADR-0215 stage 5;
/// 44 `UnreadAsk` / `Unread`, `CloseWindows` and `ShowProcesses`, the process
/// manager, ADR-0231; 45 `Locale` in place of `Country`, ADR-0233;
/// 46 `LANGUAGE=` in `Locale`, ADR-0236; 47 `touch` in `Input::Motion`,
/// `Input::Button` and `Input::Wheel`, ADR-0240; 48 `Field::area` and
/// `InputType::Address`, ADR-0215 stage 7; 49 `HostNotify::user` and
/// `HostNote::user` of 64 bits, ADR-0246; 50 `PostQueue`, and `Clip` in
/// place of the calls of 28, 33 and 34, ADR-0249; 51 `DragLook` and
/// `StrGive`, ADR-0249).
pub const PROTOCOL_VERSION: u32 = 53;
/// What a focused control takes, as the host's input method is told
/// (ADR-0197 addendum 2026-12-16).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TextKind {
    /// Text (an entry field, an MLE, a list box's or VIO window's keys).
    #[default]
    Text = 0,
    /// A password (`ES_UNREADABLE`): an input method shows nothing of it
    /// and keeps no history.
    Password = 1,
}

impl TextKind {
    /// The kind sent as `byte`; `None` for a byte that names none.
    pub fn from_wire(byte: u8) -> Option<TextKind> {
        match byte {
            0 => Some(TextKind::Text),
            1 => Some(TextKind::Password),
            _ => None,
        }
    }

    /// Its name in a scripted session's record (`<dump>.input`).
    pub fn name(self) -> &'static str {
        match self {
            TextKind::Text => "text",
            TextKind::Password => "password",
        }
    }
}

/// What the focused window takes, for Warpine's own input methods (ADR-0215
/// stage 2): they are on for text, and off for the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InputType {
    Text = 0,
    /// Nothing of it reaches an engine, whatever the user switches.
    Password = 1,
    /// Only digits (a spin button's `SPBS_NUMERICONLY` field).
    Digits = 2,
    /// Single keys, read by a program in a text window: the user can switch
    /// the input method on for it.
    Raw = 3,
    /// An e-mail or web address: as for single keys, the input method is off
    /// until the user switches it on.
    Address = 4,
}

impl InputType {
    fn from_wire(byte: u8) -> Option<InputType> {
        [InputType::Text, InputType::Password, InputType::Digits, InputType::Raw, InputType::Address].into_iter().find(|t| *t as u8 == byte)
    }
}

/// `ClientMsg::Field`'s type for a window that takes no text.
const NO_TEXT: u8 = 0xFF;
/// `ClientMsg::Field::on`: as the user has it for the session.
const AS_THE_SESSION: u8 = 0xFF;

/// `Item::shadow`: no shadow (ADR-0195).
pub const SHADOW_NONE: u8 = 0;
/// `Item::shadow`: one shadow under the item's whole box (a frame, a
/// pull-down).
pub const SHADOW_WHOLE: u8 = 1;
/// `Item::shadow`: one under each painted part (a pop-up menu and its
/// cascades).
pub const SHADOW_PARTS: u8 = 2;
/// `Item::shadow`: a frame's open menu, shading as one group with the
/// frame's open menus right after it (its pull-down and cascades).
pub const SHADOW_MENU: u8 = 3;
/// `Item::effect`: shown and gone at once (ADR-0216).
pub const EFFECT_NONE: u8 = 0;
/// `Item::effect`: the frame zooms and fades in when it is first shown,
/// and out when no update has it any more or its program is gone. The
/// server does both on its own clock.
pub const EFFECT_ZOOM: u8 = 1;
/// `Item::effect`: the frame is minimized, and this its icon. The picture
/// of a frame that becomes one shrinks into its Task Bar button (the icon
/// without a Task Bar), and grows out of it when it is a frame again.
pub const EFFECT_ICON: u8 = 2;
/// `Item::effect`: as `EFFECT_ZOOM`, of a maximized frame. A frame that
/// goes from one to the other is drawn from its old rectangle to its new.
pub const EFFECT_MAXIMIZED: u8 = 3;
/// How far a shadow reaches past its moved box, in pels (ADR-0195).
pub const SHADOW_SIZE: i32 = 18;
/// How far a shadow is moved right.
pub const SHADOW_DX: i32 = 2;
/// How far a shadow is moved down.
pub const SHADOW_DY: i32 = 4;

/// Desktop area `a` with the shadow its box casts (ADR-0195): what a change
/// of a shadowed box damages.
pub fn shadow_grown(a: Area) -> Area {
    if a.is_empty() { return a; }
    let (l, t) = ((SHADOW_SIZE - SHADOW_DX).max(0), (SHADOW_SIZE - SHADOW_DY).max(0));
    let (r, b) = (SHADOW_SIZE + SHADOW_DX, SHADOW_SIZE + SHADOW_DY);
    Area::new(a.x.saturating_sub(l), a.y.saturating_sub(t), a.w.saturating_add(l + r), a.h.saturating_add(t + b))
}
/// Longest summary or body of a notification on the host's desktop, in
/// bytes (255 characters of UTF-8, ADR-0171).
pub const MAX_NOTIFICATION_TEXT: usize = 1024;
/// Largest packet either side sends or accepts.
pub const MAX_MESSAGE: usize = 128 * 1024;
/// The most string handles of one `WinCall::StrGive`; a drop of more items
/// takes several.
pub const MAX_GIVEN_STRINGS: usize = 1024;
/// Most items (frame pictures and pull-downs) in one `Update`.
pub const MAX_ITEMS: usize = 512;
/// Most painted parts of one item.
pub const MAX_PARTS: usize = 8;
/// Most damaged rectangles in one `Update`.
pub const MAX_DAMAGE: usize = 256;
/// Most frames named as raised (or as lowered) in one `Update`.
pub const MAX_RAISED: usize = 64;
/// Most frames whose Task Bar button an `Update` places.
pub const MAX_TASKBAR_BUTTONS: usize = 128;
/// Most window handles in one reply (a window list).
pub const MAX_HANDLES: usize = 4096;
/// The address of calls the server answers itself (`Clients`, `Stacking`):
/// no window handle has it.
pub const SERVER_ADDRESS: u32 = 0;

/// The address of the program in desktop slot `slot` as a whole, for calls
/// about all its windows (`Children` of the desktop, `Broadcast`): its
/// handle prefix with no window part.
pub fn slot_address(slot: u32) -> u32 {
    (slot + 1) << crate::loader::pm_types::HWND_SLOT_SHIFT
}

/// Most switch-list entries in one reply (the session's whole list).
pub const MAX_SWITCHES: usize = 256;
/// The session's system colour table (ADR-0154): its `SYSCLR_CSYSCOLORS`
/// entries, the most index–colour pairs a change carries.
pub const SYS_COLORS: usize = crate::loader::constants::SYSCLR_CSYSCOLORS as usize;
/// A control colour: the type of control, the colour's index and its value.
pub type ControlColor = (u32, u32, u32);
/// The most control colours there are: 20 types with 49 indexes.
pub const CONTROL_COLORS: usize = 20 * 49;

/// Longest window class name, in bytes.
pub const MAX_NAME: usize = 256;
/// Longest drag string (`HSTR`) as text, in bytes, and longest `Text`
/// reply.
pub const MAX_STR_TEXT: usize = 16 * 1024;
/// Longest text (clipboard, typed text), in bytes.
pub const MAX_TEXT: usize = 64 * 1024;
/// Most formats on the session's clipboard at a time (Warpine's bound).
pub const MAX_CLIP_FORMATS: usize = 64;

/// `s` cut to at most `max` bytes at a character boundary, as a text of
/// the protocol travels.
pub fn cut_text(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) { end -= 1; }
    &s[..end]
}
/// Largest pointer image side sent through the socket.
pub const MAX_POINTER_SIDE: u32 = 128;
/// Every coordinate and size lies within ±`MAX_COORD`, so sums of a few of
/// them cannot overflow an `i32`.
pub const MAX_COORD: i32 = 1 << 24;

/// A rectangle in pels: `x`, `y` of its top-left corner, width and height.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Area {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Area {
        Area { x, y, w, h }
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y
            && (px as i64) < self.x as i64 + self.w as i64
            && (py as i64) < self.y as i64 + self.h as i64
    }
}

/// One picture of a client on the desktop: a frame (with its chrome) or an
/// open pull-down, held in pixmap `pixmap` and shown with its top-left pel
/// at desktop point `(x, y)` (top-left origin). Only the `parts` (pixmap
/// coordinates) are painted; the rest shows what lies below.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Item {
    /// The frame window it belongs to (a pull-down: its frame).
    pub frame: u32,
    pub pixmap: u32,
    pub x: i32,
    pub y: i32,
    pub parts: Vec<Area>,
    /// The shadow the compositor draws under it (`SHADOW_*`, ADR-0195).
    pub shadow: u8,
    /// How it opens, closes and changes its size (`EFFECT_*`, ADR-0216).
    pub effect: u8,
}

/// A client's report of its active frame (ADR-0108): the frame (0 if
/// none) and the report's number. The client numbers its reports in
/// order, and a frame it activates again on purpose is a new report even
/// when it was the frame of the last one, so that the server can tell an
/// old report from a new one and the client a stale `Deactivate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activation {
    pub frame: u32,
    pub seq: u32,
}

impl Activation {
    /// Whether this report came after `other` (numbers wrap around).
    pub fn is_newer_than(&self, other: &Activation) -> bool {
        (self.seq.wrapping_sub(other.seq) as i32) > 0
    }
}

/// What a client shows now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Update {
    /// Its active frame.
    pub active: Activation,
    /// Frames brought to the top since the last update, in that order.
    pub raised: Vec<u32>,
    /// Frames sent to the bottom since the last update, in that order.
    pub lowered: Vec<u32>,
    /// Its pictures, back to front.
    pub items: Vec<Item>,
    /// Pixmap areas whose pels changed since the last update.
    pub damage: Vec<(u32, Area)>,
    /// An open pop-up menu, or what an input method composes, drawn over
    /// everything.
    pub overlay: Option<Item>,
    /// While the overlay shows, the client gets all input: a menu's does, a
    /// composition's does not.
    pub overlay_takes_input: bool,
    /// Its desktop frame (`WrpSetDesktopWindow`, ADR-0190; 0: none): kept
    /// below every client's frames.
    pub desktop: u32,
    /// Its Task Bar's frame (`WrpSetTaskbarWindow`, ADR-0192; 0: none):
    /// kept above every client's frames.
    pub taskbar: u32,
    /// The strip of the screen the Task Bar holds: its edge (`WRP_EDGE_*`)
    /// in the high 16 bits, its thickness in pels in the low (0: none).
    pub taskbar_strip: u32,
    /// The frames' buttons on its Task Bar, in desktop coordinates
    /// (`WrpSetTaskbarButtonRect`, ADR-0216).
    pub taskbar_buttons: Vec<(u32, Area)>,
}

/// The mouse pointer a client asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pointer {
    Hidden,
    /// A system pointer, `gui::pointer::SystemPointer` by index.
    System(u8),
    /// An RGBA image with its hot spot.
    Image { width: u32, height: u32, hot_x: i32, hot_y: i32, rgba: Vec<u8> },
}

/// `WinCall::DragLook`'s `look`: the pointer over a target that takes the
/// drop; the drag's picture there; the picture over one that refuses.
pub const DRAG_LOOK_POINTER: u8 = 0;
pub const DRAG_LOOK_ACCEPTED: u8 = 1;
pub const DRAG_LOOK_REFUSED: u8 = 2;

/// A notification's image for the host (ADR-0171 addendum): RGBA rows
/// top down, each side 1 to [`MAX_NOTE_IMAGE_SIDE`], `rgba` exactly its
/// pixels (checked when read).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The largest side of a notification's image: a pointer image's
/// (`hostbus::MAX_IMAGE_SIDE` is the same).
pub const MAX_NOTE_IMAGE_SIDE: u32 = MAX_POINTER_SIDE;
/// The most actions of a notification, and the longest key or label in
/// bytes (`hostbus::notifier::MAX_ACTIONS` / `MAX_ACTION_TEXT` are the same).
pub const MAX_NOTE_ACTIONS: usize = 4;
pub const MAX_NOTE_ACTION_TEXT: usize = 64;

/// A call on a window of another program (ADR-0052 phase B), made by the
/// caller's API thread and answered by the program the window belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WinCall {
    /// `WinPostMsg`: queue the message for the window.
    /// Message parameters of 64 bits (protocol 30, ADR-0188 addendum 10):
    /// a WE program's whole, which a 32-bit receiver gets narrowed.
    Post { msg: u32, mp1: u64, mp2: u64 },
    /// Describe the window ([`WindowInfo`]).
    Describe,
    /// Read a window word of `size` (2 or 4) bytes at `index`.
    Word { index: i32, size: u8 },
    /// `WinQueryWindow(hwnd, code)`.
    Query { code: i32 },
    /// `WinSetWindowPos`.
    SetPos { behind: u32, x: i32, y: i32, cx: i32, cy: i32, fl: u32 },
    /// `WinShowWindow`.
    Show { show: bool },
    /// `WinSetActiveWindow`.
    Activate,
    /// To the server: the caller's active frame, and the frames its API
    /// calls raised or lowered (ADR-0108). Made by a program's API thread,
    /// which waits for the answer, so that the server takes the changes
    /// before anything the program does next.
    Report { active: Activation, raised: Vec<u32>, lowered: Vec<u32> },
    /// `WinSendMsg`: the window's thread runs its window procedure; the
    /// answer is the procedure's result. Waits for as long as that takes.
    Send { msg: u32, mp1: u64, mp2: u64 },
    /// `WinSetWindowText`.
    SetText { text: String },
    /// The window's children, top first (at a [`slot_address`]: the
    /// program's windows on the desktop). Answered with `Handles`.
    Children,
    /// To the server: about the session's clipboard (ADR-0249), answered
    /// with `WinReply::Clip`; `Failed` for a package's process that is not
    /// active. A `Set` or `Put` with data and the answer `Data` carry the
    /// data's memory as a descriptor.
    Clip(ClipCall),
    /// `WinBroadcastMsg(HWND_DESKTOP, …)` to the program's windows (at a
    /// [`slot_address`]); `fl` holds the `BMSG_*` flags.
    Broadcast { msg: u32, mp1: u64, mp2: u64, fl: u32 },
    /// `WinPostQueueMsg` to message queue `hmq` of the program (at a
    /// [`slot_address`]): `Value` 1, or `Failed` for no such queue.
    PostQueue { hmq: u32, msg: u32, mp1: u64, mp2: u64 },
    /// The slots of the connected programs (at [`SERVER_ADDRESS`]).
    Clients,
    /// The session's frames, top first (at [`SERVER_ADDRESS`]).
    Stacking,
    /// The clients of the program's frames that take DDE (at a
    /// [`slot_address`]): answered with `Windows`.
    DdeTargets,
    // ── The session's switch list and system atom table, at
    // [`SERVER_ADDRESS`] (ADR-0056) ──
    /// `WinAddSwitchEntry`; `auto`: the entry of a `FCF_TASKLIST` frame,
    /// removed with it. Answered with the handle.
    SwitchAdd { entry: SwitchEntry, auto: bool },
    /// `WinChangeSwitchEntry` (the entry's `handle`).
    SwitchChange { entry: SwitchEntry },
    SwitchRemove { handle: u32 },
    /// Answered with `Switches` holding the entry.
    SwitchQuery { handle: u32 },
    /// The whole list, as `Switches`.
    SwitchList,
    /// The entry of the first of `hwnds` that has one, or with no windows
    /// the first entry of process `pid`.
    SwitchHandle { hwnds: Vec<u32>, pid: u32 },
    /// Windows destroyed: their `FCF_TASKLIST` entries go (not answered).
    SwitchForget { hwnds: Vec<u32> },
    /// The caller's `FCF_TASKLIST` entry of frame `hwnd` takes title
    /// `title` (`WinSetWindowText`; not answered, so it is sent from any
    /// thread without waiting; protocol 25).
    SwitchRetitle { hwnd: u32, title: String },
    /// The system atom table: `WinAddAtom`, `WinFindAtom` (names as text).
    AtomAdd { name: String },
    AtomFind { name: String },
    AtomDelete { atom: u32 },
    AtomUsage { atom: u32 },
    /// Answered with `Text`.
    AtomName { atom: u32 },
    // ── Drag and drop between programs (ADR-0057) ──
    /// The frame whose picture is topmost at desktop point `(x, y)` (PM
    /// coordinates, bottom-left origin), at [`SERVER_ADDRESS`]: answered
    /// with its handle, 0 for none.
    FrameAt { x: i32, y: i32 },
    /// The window of the program that takes drag input at desktop point
    /// `(x, y)` in this frame: answered with `Windows` (the program's
    /// process id and the window), `Failed` for none.
    DragTarget { x: i32, y: i32 },
    /// Send `DM_DRAGOVER`, `DM_DRAGLEAVE` or `DM_DROP` (`msg`) to the window
    /// with the `DRAGINFO` at `pdinfo` in the session's shared arena (given
    /// to the program), the pointer at desktop point `(x, y)`. The window's
    /// thread answers with the reply; waits for as long as that takes.
    Drag { msg: u32, pdinfo: u32, x: i32, y: i32 },
    /// A target of the drag of `pdinfo`, window `target`, chose how it looks
    /// over that window (`DrgSetDragPointer`, `DrgSetDragImage`): `look` is
    /// one of `DRAG_LOOK_*`. Not answered; it comes before the target's
    /// answer to `Drag` (protocol 51).
    DragLook { target: u32, pdinfo: u32, look: u8, shape: Pointer },
    /// The session's drag string handles (`DrgAddStrHandle`), at
    /// [`SERVER_ADDRESS`]; answered with the handle.
    StrAdd { text: String },
    StrDelete { handle: u32 },
    /// A drop on window `target` hands the string handles of its items to
    /// that window's program: a package may delete them from now on, and
    /// they go with it. `back`: the window never got the drop. At
    /// [`SERVER_ADDRESS`], not answered; at most [`MAX_GIVEN_STRINGS`] at a
    /// time (protocol 51).
    StrGive { target: u32, handles: Vec<u32>, back: bool },
    /// Answered with `Text`.
    StrName { handle: u32 },
    // ── The host's desktop (ADR-0171) ──
    /// Show a notification on the host's desktop, at [`SERVER_ADDRESS`]:
    /// answered with `Value`, an OS/2 return code (`NO_ERROR` when the
    /// host showed it). Each text at most [`MAX_NOTIFICATION_TEXT`] bytes.
    /// `actions`: (key, label), at most [`MAX_NOTE_ACTIONS`]; their events
    /// and the closing go to the caller's window `hwnd` (0: none) as
    /// `HostNote` with `user` (ADR-0171 addendum).
    HostNotify { summary: String, body: String, image: Option<NoteImage>, actions: Vec<(String, String)>,
                 hwnd: u32, user: u64 },
    // ── Input methods (ADR-0215 stage 5) ──
    /// The user's choice of input methods has changed, or, with an ID in
    /// `clear`, what that engine learned is to be deleted. At
    /// [`SERVER_ADDRESS`], answered with `Value`, an OS/2 return code.
    InputMethods { clear: String },
}

/// The longest package ID, as `wap::manifest` has it.
pub(super) const MAX_PACKAGE_ID: usize = 64;

/// A switch-list entry (`SWCNTRL`) as the session keeps it: the title as
/// text, at most [`MAX_NAME`] bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SwitchEntry {
    /// Its switch handle (0 when it is being added).
    pub handle: u32,
    pub hwnd: u32,
    pub hwnd_icon: u32,
    pub hprog: u32,
    /// OS/2 process id.
    pub process: u32,
    pub session: u32,
    pub visibility: u32,
    pub jump: u32,
    pub prog_type: u32,
    pub title: String,
}

impl WinCall {
    /// Whether the server gives up on the call after `CALL_EXPIRY`: every
    /// call but `Send`, whose window procedure may run for any time.
    pub fn expires(&self) -> bool {
        use crate::loader::constants::{SWP_MAXIMIZE, SWP_MINIMIZE, SWP_RESTORE};
        match self {
            WinCall::Send { .. } | WinCall::Drag { .. } => false,
            // A state change asks the frame's client first (`WM_MINMAXFRAME`).
            WinCall::SetPos { fl, .. } => fl & (SWP_MINIMIZE | SWP_MAXIMIZE | SWP_RESTORE) == 0,
            _ => true,
        }
    }
}

/// How a clipboard format's data is stored between programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipForm {
    /// Text in UTF-8, without its end.
    Text,
    /// The bytes of a memory object.
    Memory,
    /// A bit map (`pm_clipboard.rs`).
    Bitmap,
    /// A metafile in its stored form (`metafile_codec.rs`).
    Metafile,
    /// A palette's colours, four bytes each.
    Palette,
    /// A handle that names nothing Warpine knows: its number.
    Number,
}

impl ClipForm {
    const ALL: [ClipForm; 6] = [ClipForm::Text, ClipForm::Memory, ClipForm::Bitmap, ClipForm::Metafile, ClipForm::Palette, ClipForm::Number];
}

/// What `WinSetClipbrdData` puts there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipWhat {
    /// Nothing yet: the owner is asked for it (`WM_RENDERFMT`).
    Promised,
    /// Nothing: the owner draws it in the viewer (`CFI_OWNERDISPLAY`).
    Painted,
    /// Data only the program that put it there can read.
    Kept,
    /// The data in the message's descriptor.
    Data(ClipForm),
}

/// A call about the session's clipboard. `tid` is the caller's thread: the
/// clipboard is open to one thread at a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipCall {
    /// `WinOpenClipbrd`: `Formats`, or `Busy` while another thread has it.
    Open { tid: u32 },
    /// `WinCloseClipbrd`: `Tell` the viewer or `Done`; `None` when the
    /// thread does not have it open.
    Close { tid: u32 },
    /// `WinEmptyClipbrd`: `Tell` the owner or `Done`, or `Busy`.
    Empty { tid: u32 },
    /// `WinSetClipbrdData`: `Placed`, or `Busy`; `None` past
    /// [`MAX_CLIP_FORMATS`].
    Set { tid: u32, fmt: u32, flags: u32, what: ClipWhat },
    /// A text in place of all there is, without opening the clipboard (a
    /// control's Copy or Cut): `Placed` or `Busy`. The server tells the
    /// owner and the viewer.
    Put { tid: u32 },
    /// `WinQueryClipbrdData`: `Data`, `Same` when the caller has what is
    /// there (its serial `known`), `Promised`, `None` or `Busy`.
    Get { tid: u32, fmt: u32, known: u32 },
    /// The formats, for a thread that may read them: `Formats` or `Busy`.
    List { tid: u32 },
    /// The owner's and the viewer's windows: `Windows`.
    Windows,
    /// `WinSetClipbrdOwner` / `WinSetClipbrdViewer`: `Done`.
    SetOwner { hwnd: u32 },
    SetViewer { hwnd: u32 },
    /// Windows of the caller that are gone (not answered).
    Gone { hwnds: Vec<u32> },
    /// Whether window `hwnd`, which is to go, owns the clipboard and still
    /// owes data (`WM_RENDERALLFMTS`): `Done`, once, or `None`.
    Owes { hwnd: u32 },
    /// Send window `hwnd` what an answer (`Tell`, `Promised`) asked for:
    /// `WM_RENDERFMT` of `fmt`, `WM_DESTROYCLIPBOARD` or
    /// `WM_DRAWCLIPBOARD`. Passed on, and answered when the window's
    /// procedure returned or after `calls::CALL_EXPIRY`.
    Tell { hwnd: u32, msg: u32, fmt: u32 },
    /// The thread ended: [`Self::Close`], also while the program is asked
    /// for a format, whose own opening and closing counts for nothing then
    /// (protocol 52).
    Ended { tid: u32 },
}

/// A format as `ClipReply::Formats` lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipFormat {
    pub fmt: u32,
    pub flags: u32,
    pub serial: u32,
}

/// The answer to a [`ClipCall`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipReply {
    Done,
    None,
    Busy,
    Same,
    /// Send `hwnd` the message that goes with the call.
    Tell { hwnd: u32 },
    Formats(Vec<ClipFormat>),
    /// The new data's serial, never 0.
    Placed { serial: u32 },
    /// The data in the message's descriptor.
    Data { form: ClipForm, serial: u32 },
    /// Window `owner` is to be asked for it, then the call made again.
    Promised { owner: u32 },
    Windows { owner: u32, viewer: u32 },
}

/// What a program says about one of its windows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WindowInfo {
    /// OS/2 process and thread of the window.
    pub pid: u32,
    pub tid: u32,
    pub parent: u32,
    pub owner: u32,
    /// `QWL_STYLE`, `WS_VISIBLE` as the window is now.
    pub style: u32,
    pub id: u32,
    /// Position (PM coordinates, relative to the parent) and size.
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    /// `SWP_*` flags `WinQueryWindowPos` reports.
    pub swp_fl: u32,
    /// `WinIsWindowVisible`: it and its ancestors are visible.
    pub showing: bool,
    pub class: String,
    pub text: String,
}

/// The answer to a [`WinCall`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WinReply {
    /// No such window, or the call failed (the caller reports
    /// `PMERR_INVALID_HWND` or FALSE).
    Failed,
    /// The call's value (BOOL, handle, window word).
    Value(u32),
    /// A `WinSendMsg`'s `MRESULT` past 32 bits, from a WE program's window
    /// procedure, whole (round nine W2): a WE caller gets it all, a 32-bit
    /// one its low half.
    Wide(u64),
    Info(Box<WindowInfo>),
    /// Window handles (or slots), at most [`MAX_HANDLES`].
    Handles(Vec<u32>),
    /// A program's OS/2 process id and some of its windows.
    Windows { pid: u32, hwnds: Vec<u32> },
    /// The call failed with this `PMERR_*` code.
    Error(u32),
    /// Text, at most [`MAX_STR_TEXT`] bytes.
    Text(String),
    /// About the session's clipboard.
    Clip(ClipReply),
    /// Switch-list entries, at most [`MAX_SWITCHES`].
    Switches(Vec<SwitchEntry>),
}

/// Client → server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMsg {
    Hello { version: u32 },
    /// In place of `Hello`: this program had slot `slot` with the server
    /// before this one, which died (ADR-0224).
    Rejoin { version: u32, slot: u32 },
    /// The clipboard's text as a program that came back last had it
    /// (ADR-0224): the session's when the server has none.
    KeptClipboard(String),
    /// A new pixmap; the packet carries its memfd. Its size is in host
    /// pixels at the session's dp (protocol 19, ADR-0159 step 2b part 3);
    /// the areas and parts of updates stay pels.
    NewPixmap { id: u32, width: u32, height: u32 },
    DropPixmap { id: u32 },
    Update(Update),
    /// Input event `token` was taken; `active` is the client's active
    /// frame now.
    Ack { token: u64, active: Activation },
    Clipboard(String),
    /// Keep the pointer while a button is not held (a drag).
    Capture(bool),
    Pointer(Pointer),
    WarpPointer { x: i32, y: i32 },
    /// Where the host input method's window goes: a desktop rectangle and
    /// the caret offset in it; and whether the program shows a composition
    /// there now, beside which the candidates are listed (ADR-0215).
    TextArea { area: Area, cursor: i32, composing: bool },
    /// Everything up to `Flush { token }` is shown.
    FlushDone { token: u64 },
    /// Make `call` on window `hwnd` of another program; the answer comes
    /// back as `Answered { id }`.
    Call { id: u32, hwnd: u32, call: WinCall },
    /// The answer to `Called { id }`.
    Answer { id: u64, reply: WinReply },
    /// `WinSetSysColors` changed this program's system colours
    /// (ADR-0154): `options` as it gave them (`LCOL_RESET` first), then
    /// each changed `(SYSCLR_* index, RGB)`, at most [`SYS_COLORS`].
    SysColors { options: u32, pairs: Vec<(i32, u32)> },
    /// `WinSetControlColors` changed the session's: at most
    /// [`CONTROL_COLORS`], `CCV_DEFAULT` taking one away.
    ControlColors(Vec<ControlColor>),
    /// `WrpSetSessionLocale`: the session's new
    /// locale for the other programs, as `Said`'s text (ADR-0233; at most
    /// [`MAX_NAME`] bytes, which are `MAX_SAID`).
    Locale { said: String },
    /// This program is a package's (ADR-0165 addendum): the server holds
    /// it to the package's rules from now on, for good.
    Confine,
    /// `window` of this program's frame `frame` is the system-modal window
    /// (zeros: none is any more): while the frame is drawn the session's
    /// input goes to this program only. Refused for a package's process and
    /// for one whose hold the user ended.
    SystemModal { frame: u32, window: u32 },
    /// What the client's focused control takes, for the host's input
    /// method: a password (`ES_UNREADABLE`) or text (ADR-0197 addendum
    /// 2026-12-16). Sent when it changes; the server follows the active
    /// client's.
    TextKind(TextKind),
    /// The answer to `FieldAsk { id }` (ADR-0215): the focused window and
    /// what it takes, `None` for no text (a menu, a list box, a window that
    /// shows no text cursor), whether it still shows a composition, and the
    /// code page it gets text in; whether the program switched the input
    /// method on or off for that window itself (`ImSetIMMode`; `None`: as
    /// the user has it for the session); and where that window is.
    Field { id: u32, window: u32, takes: Option<InputType>, composing: bool, codepage: u32, on: Option<bool>, area: Area },
    /// What this program's input method calls ask for (ADR-0215 stage 4).
    InputMethod(InputWant),
    /// The answer to `UnreadAsk` (ADR-0231): for how many milliseconds the
    /// program has left the messages of its windows unread.
    Unread { ms: u32 },
    /// The user chose *Process manager* in a system menu (ADR-0231). It
    /// takes nothing and is not answered; no call of a program's sends it.
    ShowProcesses,
}

/// What a program asks of the input method, for what it composes itself:
/// never for another program's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputWant {
    /// It makes input method calls: from now on it gets the parts and the
    /// candidates of its compositions, and says when they are listed.
    Join,
    /// What its focused window takes has changed: ask again.
    Look,
    /// The text being composed is done as it is.
    Complete,
    /// It is given up.
    Cancel,
    /// This one of the candidates `number` is chosen.
    Choose { number: u32, index: u16 },
    /// List the candidates `number` ([`Candidates`]) at `near`, or else at the
    /// text cursor; or do not.
    List { number: u32, show: bool, near: Option<Area> },
}

/// One input event, in desktop coordinates (top-left origin).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// The pointer moved by `(dx, dy)` to `(x, y)`; `buttons` the SDL
    /// button mask; `touch`: a finger did it (ADR-0240).
    Motion { x: i32, y: i32, dx: i32, dy: i32, buttons: u32, touch: bool },
    /// SDL button number, its click count (0 for a finger's release that the
    /// host took back: nothing is dropped); `touch`: a finger did it.
    Button { down: bool, button: u8, clicks: u8, x: i32, y: i32, touch: bool },
    /// SDL scancode, keycode and modifier bits.
    Key { down: bool, scancode: i32, keycode: u32, mods: u16, repeat: bool },
    Text(String),
    /// The text an input method is composing (SDL's text editing; empty:
    /// given up), its cursor `start` and selected `length` in characters
    /// (ADR-0197, protocol 24); at most `MAX_COMPOSE_TEXT` bytes. `detail`
    /// is for a program that makes input method calls, empty for others.
    Compose { text: String, start: i32, length: i32, detail: Box<ComposeDetail> },
    /// The mouse wheel turned `steps` notches (up positive) and tilted
    /// `h_steps` (right positive) with the pointer at `(x, y)`; each at
    /// most `MAX_WHEEL_STEPS` either way. `touch`: fingers did it, and
    /// these are lines (ADR-0240).
    Wheel { x: i32, y: i32, steps: i32, h_steps: i32, touch: bool },
    /// Host files dropped on the desktop with the pointer at `(x, y)`:
    /// their host paths, at most `MAX_DROP_FILES` of at most
    /// `MAX_DROP_PATH` bytes each (ADR-0068).
    Drop { x: i32, y: i32, paths: Vec<String> },
}

/// The rest of a composition by one of Warpine's engines (ADR-0215 stage
/// 4).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComposeDetail {
    /// Its parts: how many characters, and the kind (`PART_*`).
    pub parts: Vec<(u16, u8)>,
    pub candidates: Option<Candidates>,
}

/// The kinds of a part: as typed, converted, being converted.
pub const PART_RAW: u8 = 0;
pub const PART_CONVERTED: u8 = 1;
pub const PART_SELECTED: u8 = 2;
/// The most parts of a composition.
pub const MAX_PARTS_COMPOSED: usize = 64;

/// The candidates for what is composed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidates {
    /// Another for each answer of the engine.
    pub number: u32,
    /// At most [`MAX_CANDIDATES`] of at most [`MAX_CANDIDATE_TEXT`] bytes.
    pub texts: Vec<String>,
    pub selected: u16,
    /// How many the desktop lists to a page, 1 to [`MAX_PAGE`].
    pub page: u8,
}

pub const MAX_PAGE: u8 = 10;
pub const MAX_CANDIDATES: usize = 256;
pub const MAX_CANDIDATE_TEXT: usize = 128;
/// The longest name of an engine's mode, in bytes.
pub const MAX_MODE_TEXT: usize = 32;

/// The longest composition one `Input::Compose` carries, in bytes.
pub const MAX_COMPOSE_TEXT: usize = 1024;

/// The most wheel notches one `Input::Wheel` carries.
pub const MAX_WHEEL_STEPS: i32 = 64;
/// The most host files one `Input::Drop` carries.
pub const MAX_DROP_FILES: usize = 16;
/// The longest host path in an `Input::Drop`, in bytes.
pub const MAX_DROP_PATH: usize = 4096;

/// Server → client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerMsg {
    /// `frame_ns`: the desktop's frame period in nanoseconds (from the
    /// display's refresh rate), which clients pace their updates by.
    Welcome { version: u32, slot: u32, width: u32, height: u32, frame_ns: u32,
               /// The session's dp and sp scales in thousandths (ADR-0159).
               scale: u32, text_scale: u32 },
    /// Handle this input and acknowledge `token` once it is taken.
    Input { token: u64, input: Input },
    /// Frame `frame` is no longer the active window: `new_active`, another
    /// client's, is. `seq` is the number of the client's report that made
    /// `frame` active; a client that has reported since ignores it.
    Deactivate { frame: u32, new_active: u32, seq: u32 },
    Resized { width: u32, height: u32 },
    /// The text on the session's clipboard, empty for none, for what a
    /// program shows of it; `whole` unless it is cut ([`MAX_TEXT`]).
    Clipboard { text: String, whole: bool },
    /// Answer with `Field { id }` once the program is done with all input
    /// before this (ADR-0215).
    FieldAsk { id: u32 },
    /// Whether there is an input method engine, whether the user has it on
    /// for text windows, and its name for its mode (ADR-0215 stage 4).
    InputMode { engine: bool, on: bool, mode: String },
    /// The user switched the input method for `window`, whose program had
    /// set it itself (`ClientMsg::Field::on`).
    InputSwitch { window: u32, on: bool },
    /// Say how long the program has left messages unread (ADR-0231).
    UnreadAsk,
    /// The user asks the program to end, in the process manager: as its
    /// windows' Close does, or, if none can be closed,
    /// `XCPT_SIGNAL_KILLPROC` (ADR-0231).
    CloseWindows,
    /// Send what you show now, then `FlushDone { token }`.
    Flush { token: u64 },
    /// The desktop is closing: end.
    Quit,
    /// Another program makes `call` on this program's window `hwnd`:
    /// answer with `Answer { id }`.
    Called { id: u64, hwnd: u32, call: WinCall },
    /// The answer to this program's `Call { id }`.
    Answered { id: u32, reply: WinReply },
    /// The session's active frame is now `frame` (0: none).
    Active { frame: u32 },
    /// The session's system-modal window is now `window` (0: none).
    SystemModal { window: u32 },
    /// The user ended the client's hold on the session's input: it does not
    /// ask for it again, of a new server neither.
    SystemModalEnded,
    /// The session's work area (ADR-0192): the desktop less the Task Bar's
    /// strip, in desktop coordinates (top-left origin), where maximized
    /// frames go; `taskbar` the Task Bar's frame (0: none), to which
    /// Ctrl+Esc's window list goes (protocol 22).
    WorkArea { x: i32, y: i32, width: u32, height: u32, taskbar: u32 },
    /// The session's switch list changed (an entry added, changed or
    /// removed; ADR-0192): a program with a Task Bar reads it again.
    SwitchChanged,
    /// The session's system colours (ADR-0154): all [`SYS_COLORS`] of
    /// them, from `SYSCLR_SHADOWHILITEBGND` on; `options` those of the
    /// change, for `WM_SYSCOLORCHANGE`.
    SysColors { options: u32, colors: Vec<u32> },
    /// The session's control colours, all that are set; `answers` one
    /// `ClientMsg::ControlColors` of this client, each in turn.
    ControlColors { answers: bool, colors: Vec<ControlColor> },
    /// The session's locale changed: the program's formats follow.
    Locale { said: String },
    /// One of this program's notifications on the host (ADR-0171
    /// addendum): an action chosen or its closing (`kind`, `value`, as
    /// `WM_WRPHOSTNOTE` gives them), for window `hwnd` with the program's
    /// `user` value.
    HostNote { hwnd: u32, user: u64, kind: u16, value: u16 },
}

/// Why a packet was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    Short,
    Trailing,
    UnknownTag(u16),
    TooMany,
    BadText,
    BadValue,
    TooLarge,
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for DecodeError {}

// ── encoding ────────────────────────────────────────────────────────────────

pub(super) struct Writer(pub(super) Vec<u8>);

impl Writer {
    fn new(tag: u16) -> Writer {
        let mut w = Writer(Vec::with_capacity(64));
        w.u16(tag);
        w
    }
    fn u8(&mut self, v: u8) { self.0.push(v); }
    fn u16(&mut self, v: u16) { self.0.extend_from_slice(&v.to_le_bytes()); }
    pub(super) fn u32(&mut self, v: u32) { self.0.extend_from_slice(&v.to_le_bytes()); }
    fn i32(&mut self, v: i32) { self.0.extend_from_slice(&v.to_le_bytes()); }
    pub(super) fn u64(&mut self, v: u64) { self.0.extend_from_slice(&v.to_le_bytes()); }
    pub(super) fn bool(&mut self, v: bool) { self.u8(v as u8); }
    /// Text cut to `MAX_TEXT` bytes at a character boundary.
    fn text(&mut self, s: &str) {
        self.text_max(s, MAX_TEXT);
    }
    /// Text cut to `max` bytes at a character boundary.
    pub(super) fn text_max(&mut self, s: &str, max: usize) {
        let cut = cut_text(s, max);
        self.u32(cut.len() as u32);
        self.0.extend_from_slice(cut.as_bytes());
    }
    /// Bytes, none of them when there are more than `max`: a part of
    /// them would be no data of its kind.
    pub(super) fn bytes_max(&mut self, b: &[u8], max: usize) {
        let b = if b.len() > max { &[][..] } else { b };
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
    }
    pub(super) fn control_colors(&mut self, colors: &[ControlColor]) {
        let colors = &colors[..colors.len().min(CONTROL_COLORS)];
        self.u16(colors.len() as u16);
        for &(cct, cci, value) in colors { self.u32(cct); self.u32(cci); self.u32(value); }
    }
    fn compose_detail(&mut self, d: &ComposeDetail) {
        let parts = &d.parts[..d.parts.len().min(MAX_PARTS_COMPOSED)];
        self.u16(parts.len() as u16);
        for (chars, kind) in parts { self.u16(*chars); self.u8(*kind); }
        self.bool(d.candidates.is_some());
        if let Some(c) = &d.candidates {
            let texts = &c.texts[..c.texts.len().min(MAX_CANDIDATES)];
            self.u32(c.number);
            self.u16(texts.len() as u16);
            for t in texts { self.text_max(t, MAX_CANDIDATE_TEXT); }
            self.u16(c.selected);
            self.u8(c.page);
        }
    }
    fn area(&mut self, a: &Area) {
        self.i32(a.x); self.i32(a.y); self.i32(a.w); self.i32(a.h);
    }
    fn item(&mut self, it: &Item) {
        self.u32(it.frame); self.u32(it.pixmap); self.i32(it.x); self.i32(it.y);
        let parts = &it.parts[..it.parts.len().min(MAX_PARTS)];
        self.u16(parts.len() as u16);
        for p in parts { self.area(p); }
        self.u8(it.shadow);
        self.u8(it.effect);
    }
    fn pointer(&mut self, p: &Pointer) {
        match p {
            Pointer::Hidden => self.u8(tag::PTR_HIDDEN),
            Pointer::System(n) => { self.u8(tag::PTR_SYSTEM); self.u8(*n); }
            Pointer::Image { width, height, hot_x, hot_y, rgba } => {
                self.u8(tag::PTR_IMAGE);
                self.u32(*width); self.u32(*height); self.i32(*hot_x); self.i32(*hot_y);
                self.u32(rgba.len() as u32);
                self.0.extend_from_slice(rgba);
            }
        }
    }

    fn activation(&mut self, a: &Activation) {
        self.u32(a.frame);
        self.u32(a.seq);
    }
    fn handles(&mut self, hs: &[u32]) {
        self.handles_max(hs, MAX_RAISED);
    }
    pub(super) fn switch_entry(&mut self, e: &SwitchEntry) {
        for v in [e.handle, e.hwnd, e.hwnd_icon, e.hprog, e.process, e.session, e.visibility, e.jump, e.prog_type] {
            self.u32(v);
        }
        self.text_max(&e.title, MAX_NAME);
    }
    fn handles_max(&mut self, hs: &[u32], max: usize) {
        let hs = &hs[..hs.len().min(max)];
        self.u16(hs.len() as u16);
        for h in hs { self.u32(*h); }
    }
    fn call(&mut self, c: &WinCall) {
        match c {
            WinCall::Post { msg, mp1, mp2 } => { self.u8(tag::CALL_POST); self.u32(*msg); self.u64(*mp1); self.u64(*mp2); }
            WinCall::Describe => self.u8(tag::CALL_DESCRIBE),
            WinCall::Word { index, size } => { self.u8(tag::CALL_WORD); self.i32(*index); self.u8(*size); }
            WinCall::Query { code } => { self.u8(tag::CALL_QUERY); self.i32(*code); }
            WinCall::SetPos { behind, x, y, cx, cy, fl } => {
                self.u8(tag::CALL_SETPOS);
                self.u32(*behind); self.i32(*x); self.i32(*y); self.i32(*cx); self.i32(*cy); self.u32(*fl);
            }
            WinCall::Show { show } => { self.u8(tag::CALL_SHOW); self.bool(*show); }
            WinCall::Activate => self.u8(tag::CALL_ACTIVATE),
            WinCall::Report { active, raised, lowered } => {
                self.u8(tag::CALL_REPORT); self.activation(active); self.handles(raised); self.handles(lowered);
            }
            WinCall::Send { msg, mp1, mp2 } => { self.u8(tag::CALL_SEND); self.u32(*msg); self.u64(*mp1); self.u64(*mp2); }
            WinCall::SetText { text } => { self.u8(tag::CALL_SETTEXT); self.text(text); }
            WinCall::Children => self.u8(tag::CALL_CHILDREN),
            WinCall::Clip(c) => { self.u8(tag::CALL_CLIP); self.clip_call(c); }
            WinCall::Broadcast { msg, mp1, mp2, fl } => {
                self.u8(tag::CALL_BROADCAST); self.u32(*msg); self.u64(*mp1); self.u64(*mp2); self.u32(*fl);
            }
            WinCall::PostQueue { hmq, msg, mp1, mp2 } => {
                self.u8(tag::CALL_POST_QUEUE); self.u32(*hmq); self.u32(*msg); self.u64(*mp1); self.u64(*mp2);
            }
            WinCall::Clients => self.u8(tag::CALL_CLIENTS),
            WinCall::Stacking => self.u8(tag::CALL_STACKING),
            WinCall::DdeTargets => self.u8(tag::CALL_DDE_TARGETS),
            WinCall::SwitchAdd { entry, auto } => { self.u8(tag::CALL_SWITCH_ADD); self.switch_entry(entry); self.bool(*auto); }
            WinCall::SwitchChange { entry } => { self.u8(tag::CALL_SWITCH_CHANGE); self.switch_entry(entry); }
            WinCall::SwitchRemove { handle } => { self.u8(tag::CALL_SWITCH_REMOVE); self.u32(*handle); }
            WinCall::SwitchQuery { handle } => { self.u8(tag::CALL_SWITCH_QUERY); self.u32(*handle); }
            WinCall::SwitchList => self.u8(tag::CALL_SWITCH_LIST),
            WinCall::SwitchHandle { hwnds, pid } => {
                self.u8(tag::CALL_SWITCH_HANDLE); self.handles_max(hwnds, MAX_RAISED); self.u32(*pid);
            }
            WinCall::SwitchForget { hwnds } => { self.u8(tag::CALL_SWITCH_FORGET); self.handles_max(hwnds, MAX_HANDLES); }
            WinCall::SwitchRetitle { hwnd, title } => { self.u8(tag::CALL_SWITCH_RETITLE); self.u32(*hwnd); self.text_max(title, MAX_NAME); }
            WinCall::AtomAdd { name } => { self.u8(tag::CALL_ATOM_ADD); self.text_max(name, MAX_NAME); }
            WinCall::AtomFind { name } => { self.u8(tag::CALL_ATOM_FIND); self.text_max(name, MAX_NAME); }
            WinCall::AtomDelete { atom } => { self.u8(tag::CALL_ATOM_DELETE); self.u32(*atom); }
            WinCall::AtomUsage { atom } => { self.u8(tag::CALL_ATOM_USAGE); self.u32(*atom); }
            WinCall::AtomName { atom } => { self.u8(tag::CALL_ATOM_NAME); self.u32(*atom); }
            WinCall::FrameAt { x, y } => { self.u8(tag::CALL_FRAME_AT); self.i32(*x); self.i32(*y); }
            WinCall::DragTarget { x, y } => { self.u8(tag::CALL_DRAG_TARGET); self.i32(*x); self.i32(*y); }
            WinCall::Drag { msg, pdinfo, x, y } => {
                self.u8(tag::CALL_DRAG); self.u32(*msg); self.u32(*pdinfo); self.i32(*x); self.i32(*y);
            }
            WinCall::DragLook { target, pdinfo, look, shape } => {
                self.u8(tag::CALL_DRAG_LOOK); self.u32(*target); self.u32(*pdinfo); self.u8(*look); self.pointer(shape);
            }
            WinCall::StrAdd { text } => { self.u8(tag::CALL_STR_ADD); self.text_max(text, MAX_STR_TEXT); }
            WinCall::StrDelete { handle } => { self.u8(tag::CALL_STR_DELETE); self.u32(*handle); }
            WinCall::StrName { handle } => { self.u8(tag::CALL_STR_NAME); self.u32(*handle); }
            WinCall::StrGive { target, handles, back } => {
                self.u8(tag::CALL_STR_GIVE); self.u32(*target); self.handles_max(handles, MAX_GIVEN_STRINGS); self.bool(*back);
            }
            WinCall::InputMethods { clear } => { self.u8(tag::CALL_INPUT_METHODS); self.text_max(clear, MAX_PACKAGE_ID); }
            WinCall::HostNotify { summary, body, image, actions, hwnd, user } => {
                self.u8(tag::CALL_HOST_NOTIFY);
                self.text_max(summary, MAX_NOTIFICATION_TEXT);
                self.text_max(body, MAX_NOTIFICATION_TEXT);
                self.bool(image.is_some());
                if let Some(image) = image {
                    self.u32(image.width);
                    self.u32(image.height);
                    self.0.extend_from_slice(&image.rgba);
                }
                let actions = &actions[..actions.len().min(MAX_NOTE_ACTIONS)];
                self.u16(actions.len() as u16);
                for (key, label) in actions {
                    self.text_max(key, MAX_NOTE_ACTION_TEXT);
                    self.text_max(label, MAX_NOTE_ACTION_TEXT);
                }
                self.u32(*hwnd);
                self.u64(*user);
            }
        }
    }
    fn clip_form(&mut self, f: ClipForm) {
        self.u8(ClipForm::ALL.iter().position(|&a| a == f).unwrap_or(0) as u8);
    }

    fn clip_call(&mut self, c: &ClipCall) {
        match c {
            ClipCall::Open { tid } => { self.u8(0); self.u32(*tid); }
            ClipCall::Close { tid } => { self.u8(1); self.u32(*tid); }
            ClipCall::Empty { tid } => { self.u8(2); self.u32(*tid); }
            ClipCall::Set { tid, fmt, flags, what } => {
                self.u8(3); self.u32(*tid); self.u32(*fmt); self.u32(*flags);
                match what {
                    ClipWhat::Promised => self.u8(0),
                    ClipWhat::Painted => self.u8(1),
                    ClipWhat::Kept => self.u8(2),
                    ClipWhat::Data(form) => { self.u8(3); self.clip_form(*form); }
                }
            }
            ClipCall::Put { tid } => { self.u8(4); self.u32(*tid); }
            ClipCall::Get { tid, fmt, known } => { self.u8(5); self.u32(*tid); self.u32(*fmt); self.u32(*known); }
            ClipCall::List { tid } => { self.u8(6); self.u32(*tid); }
            ClipCall::Windows => self.u8(7),
            ClipCall::SetOwner { hwnd } => { self.u8(8); self.u32(*hwnd); }
            ClipCall::SetViewer { hwnd } => { self.u8(9); self.u32(*hwnd); }
            ClipCall::Gone { hwnds } => { self.u8(10); self.handles_max(hwnds, MAX_HANDLES); }
            ClipCall::Owes { hwnd } => { self.u8(11); self.u32(*hwnd); }
            ClipCall::Tell { hwnd, msg, fmt } => { self.u8(12); self.u32(*hwnd); self.u32(*msg); self.u32(*fmt); }
            ClipCall::Ended { tid } => { self.u8(13); self.u32(*tid); }
        }
    }

    fn clip_reply(&mut self, r: &ClipReply) {
        match r {
            ClipReply::Done => self.u8(0),
            ClipReply::None => self.u8(1),
            ClipReply::Busy => self.u8(2),
            ClipReply::Same => self.u8(3),
            ClipReply::Tell { hwnd } => { self.u8(4); self.u32(*hwnd); }
            ClipReply::Formats(fs) => {
                self.u8(5);
                self.u16(fs.len().min(MAX_CLIP_FORMATS) as u16);
                for f in fs.iter().take(MAX_CLIP_FORMATS) { self.u32(f.fmt); self.u32(f.flags); self.u32(f.serial); }
            }
            ClipReply::Placed { serial } => { self.u8(6); self.u32(*serial); }
            ClipReply::Data { form, serial } => { self.u8(7); self.clip_form(*form); self.u32(*serial); }
            ClipReply::Promised { owner } => { self.u8(8); self.u32(*owner); }
            ClipReply::Windows { owner, viewer } => { self.u8(9); self.u32(*owner); self.u32(*viewer); }
        }
    }

    fn reply(&mut self, r: &WinReply) {
        match r {
            WinReply::Failed => self.u8(tag::REPLY_FAILED),
            WinReply::Value(v) => { self.u8(tag::REPLY_VALUE); self.u32(*v); }
            WinReply::Wide(v) => { self.u8(tag::REPLY_WIDE); self.u64(*v); }
            WinReply::Handles(hs) => { self.u8(tag::REPLY_HANDLES); self.handles_max(hs, MAX_HANDLES); }
            WinReply::Windows { pid, hwnds } => { self.u8(tag::REPLY_WINDOWS); self.u32(*pid); self.handles_max(hwnds, MAX_HANDLES); }
            WinReply::Error(code) => { self.u8(tag::REPLY_ERROR); self.u32(*code); }
            WinReply::Text(t) => { self.u8(tag::REPLY_TEXT); self.text_max(t, MAX_STR_TEXT); }
            WinReply::Clip(r) => { self.u8(tag::REPLY_CLIP); self.clip_reply(r); }
            WinReply::Switches(es) => {
                self.u8(tag::REPLY_SWITCHES);
                let es = &es[..es.len().min(MAX_SWITCHES)];
                self.u16(es.len() as u16);
                for e in es { self.switch_entry(e); }
            }
            WinReply::Info(i) => {
                self.u8(tag::REPLY_INFO);
                for v in [i.pid, i.tid, i.parent, i.owner, i.style, i.id] { self.u32(v); }
                for v in [i.x, i.y, i.cx, i.cy] { self.i32(v); }
                self.u32(i.swp_fl);
                self.bool(i.showing);
                self.text_max(&i.class, MAX_NAME);
                self.text(&i.text);
            }
        }
    }
}

pub(super) struct Reader<'a> {
    pub(super) buf: &'a [u8],
    pub(super) pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        let end = self.pos.checked_add(n).ok_or(DecodeError::Short)?;
        let s = self.buf.get(self.pos..end).ok_or(DecodeError::Short)?;
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, DecodeError> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().expect("2 bytes")))
    }
    pub(super) fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    fn i32(&mut self) -> Result<i32, DecodeError> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    pub(super) fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes")))
    }
    pub(super) fn bool(&mut self) -> Result<bool, DecodeError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError::BadValue),
        }
    }
    fn text(&mut self) -> Result<String, DecodeError> {
        self.text_max(MAX_TEXT)
    }
    pub(super) fn text_max(&mut self, max: usize) -> Result<String, DecodeError> {
        let n = self.u32()? as usize;
        if n > max { return Err(DecodeError::TooLarge); }
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| DecodeError::BadText)
    }
    pub(super) fn bytes_max(&mut self, max: usize) -> Result<Vec<u8>, DecodeError> {
        let n = self.u32()? as usize;
        if n > max { return Err(DecodeError::TooLarge); }
        Ok(self.take(n)?.to_vec())
    }
    fn count(&mut self, max: usize) -> Result<usize, DecodeError> {
        let n = self.u16()? as usize;
        if n > max { return Err(DecodeError::TooMany); }
        Ok(n)
    }
    pub(super) fn control_colors(&mut self) -> Result<Vec<ControlColor>, DecodeError> {
        (0..self.count(CONTROL_COLORS)?).map(|_| Ok((self.u32()?, self.u32()?, self.u32()?))).collect()
    }
    fn compose_detail(&mut self) -> Result<ComposeDetail, DecodeError> {
        let mut parts = Vec::new();
        for _ in 0..self.count(MAX_PARTS_COMPOSED)? {
            let (chars, kind) = (self.u16()?, self.u8()?);
            if kind > PART_SELECTED { return Err(DecodeError::BadValue); }
            parts.push((chars, kind));
        }
        let candidates = if self.bool()? {
            let number = self.u32()?;
            let texts = (0..self.count(MAX_CANDIDATES)?).map(|_| self.text_max(MAX_CANDIDATE_TEXT)).collect::<Result<_, _>>()?;
            let (selected, page) = (self.u16()?, self.u8()?);
            if !(1..=MAX_PAGE).contains(&page) { return Err(DecodeError::BadValue); }
            Some(Candidates { number, texts, selected, page })
        } else { None };
        Ok(ComposeDetail { parts, candidates })
    }
    /// A coordinate within ±`MAX_COORD`.
    fn coord(&mut self) -> Result<i32, DecodeError> {
        let v = self.i32()?;
        if !(-MAX_COORD..=MAX_COORD).contains(&v) { return Err(DecodeError::BadValue); }
        Ok(v)
    }
    fn area(&mut self) -> Result<Area, DecodeError> {
        let a = Area { x: self.coord()?, y: self.coord()?, w: self.coord()?, h: self.coord()? };
        if a.w < 0 || a.h < 0 { return Err(DecodeError::BadValue); }
        Ok(a)
    }
    fn item(&mut self) -> Result<Item, DecodeError> {
        let (frame, pixmap, x, y) = (self.u32()?, self.u32()?, self.coord()?, self.coord()?);
        let n = self.count(MAX_PARTS)?;
        let parts = (0..n).map(|_| self.area()).collect::<Result<_, _>>()?;
        let shadow = self.u8()?;
        if shadow > SHADOW_MENU { return Err(DecodeError::BadValue); }
        let effect = self.u8()?;
        if effect > EFFECT_MAXIMIZED { return Err(DecodeError::BadValue); }
        Ok(Item { frame, pixmap, x, y, parts, shadow, effect })
    }
    fn pointer(&mut self) -> Result<Pointer, DecodeError> {
        Ok(match self.u8()? {
            tag::PTR_HIDDEN => Pointer::Hidden,
            tag::PTR_SYSTEM => Pointer::System(self.u8()?),
            tag::PTR_IMAGE => {
                let (width, height, hot_x, hot_y) = (self.u32()?, self.u32()?, self.i32()?, self.i32()?);
                if width == 0 || height == 0 || width > MAX_POINTER_SIDE || height > MAX_POINTER_SIDE {
                    return Err(DecodeError::BadValue);
                }
                // The hot spot lies in the image (code review 2026-12-03:
                // `x - hot_x` overflowed).
                if !(0..width as i64).contains(&i64::from(hot_x)) || !(0..height as i64).contains(&i64::from(hot_y)) {
                    return Err(DecodeError::BadValue);
                }
                let n = self.u32()? as usize;
                if n != width as usize * height as usize * 4 { return Err(DecodeError::BadValue); }
                Pointer::Image { width, height, hot_x, hot_y, rgba: self.take(n)?.to_vec() }
            }
            _ => return Err(DecodeError::BadValue),
        })
    }

    fn activation(&mut self) -> Result<Activation, DecodeError> {
        Ok(Activation { frame: self.u32()?, seq: self.u32()? })
    }
    fn handles(&mut self) -> Result<Vec<u32>, DecodeError> {
        self.handles_max(MAX_RAISED)
    }
    pub(super) fn switch_entry(&mut self) -> Result<SwitchEntry, DecodeError> {
        Ok(SwitchEntry {
            handle: self.u32()?, hwnd: self.u32()?, hwnd_icon: self.u32()?, hprog: self.u32()?,
            process: self.u32()?, session: self.u32()?, visibility: self.u32()?, jump: self.u32()?,
            prog_type: self.u32()?, title: self.text_max(MAX_NAME)?,
        })
    }
    fn handles_max(&mut self, max: usize) -> Result<Vec<u32>, DecodeError> {
        let n = self.count(max)?;
        (0..n).map(|_| self.u32()).collect()
    }
    fn call(&mut self) -> Result<WinCall, DecodeError> {
        Ok(match self.u8()? {
            tag::CALL_POST => WinCall::Post { msg: self.u32()?, mp1: self.u64()?, mp2: self.u64()? },
            tag::CALL_DESCRIBE => WinCall::Describe,
            tag::CALL_WORD => {
                let index = self.i32()?;
                let size = self.u8()?;
                if size != 2 && size != 4 { return Err(DecodeError::BadValue); }
                WinCall::Word { index, size }
            }
            tag::CALL_QUERY => WinCall::Query { code: self.i32()? },
            tag::CALL_SETPOS => WinCall::SetPos { behind: self.u32()?, x: self.coord()?, y: self.coord()?,
                                                  cx: self.coord()?, cy: self.coord()?, fl: self.u32()? },
            tag::CALL_SHOW => WinCall::Show { show: self.bool()? },
            tag::CALL_ACTIVATE => WinCall::Activate,
            tag::CALL_REPORT => WinCall::Report { active: self.activation()?, raised: self.handles()?, lowered: self.handles()? },
            tag::CALL_SEND => WinCall::Send { msg: self.u32()?, mp1: self.u64()?, mp2: self.u64()? },
            tag::CALL_SETTEXT => WinCall::SetText { text: self.text()? },
            tag::CALL_CHILDREN => WinCall::Children,
            tag::CALL_CLIP => WinCall::Clip(self.clip_call()?),
            tag::CALL_BROADCAST => WinCall::Broadcast { msg: self.u32()?, mp1: self.u64()?, mp2: self.u64()?,
                                                        fl: self.u32()? },
            tag::CALL_POST_QUEUE => WinCall::PostQueue { hmq: self.u32()?, msg: self.u32()?, mp1: self.u64()?, mp2: self.u64()? },
            tag::CALL_CLIENTS => WinCall::Clients,
            tag::CALL_STACKING => WinCall::Stacking,
            tag::CALL_DDE_TARGETS => WinCall::DdeTargets,
            tag::CALL_SWITCH_ADD => WinCall::SwitchAdd { entry: self.switch_entry()?, auto: self.bool()? },
            tag::CALL_SWITCH_CHANGE => WinCall::SwitchChange { entry: self.switch_entry()? },
            tag::CALL_SWITCH_REMOVE => WinCall::SwitchRemove { handle: self.u32()? },
            tag::CALL_SWITCH_QUERY => WinCall::SwitchQuery { handle: self.u32()? },
            tag::CALL_SWITCH_LIST => WinCall::SwitchList,
            tag::CALL_SWITCH_HANDLE => WinCall::SwitchHandle { hwnds: self.handles_max(MAX_RAISED)?, pid: self.u32()? },
            tag::CALL_SWITCH_FORGET => WinCall::SwitchForget { hwnds: self.handles_max(MAX_HANDLES)? },
            tag::CALL_SWITCH_RETITLE => WinCall::SwitchRetitle { hwnd: self.u32()?, title: self.text_max(MAX_NAME)? },
            tag::CALL_ATOM_ADD => WinCall::AtomAdd { name: self.text_max(MAX_NAME)? },
            tag::CALL_ATOM_FIND => WinCall::AtomFind { name: self.text_max(MAX_NAME)? },
            tag::CALL_ATOM_DELETE => WinCall::AtomDelete { atom: self.u32()? },
            tag::CALL_ATOM_USAGE => WinCall::AtomUsage { atom: self.u32()? },
            tag::CALL_ATOM_NAME => WinCall::AtomName { atom: self.u32()? },
            tag::CALL_FRAME_AT => WinCall::FrameAt { x: self.coord()?, y: self.coord()? },
            tag::CALL_DRAG_TARGET => WinCall::DragTarget { x: self.coord()?, y: self.coord()? },
            tag::CALL_DRAG => WinCall::Drag { msg: self.u32()?, pdinfo: self.u32()?, x: self.coord()?, y: self.coord()? },
            tag::CALL_DRAG_LOOK => WinCall::DragLook {
                target: self.u32()?, pdinfo: self.u32()?,
                look: match self.u8()? { n if n <= DRAG_LOOK_REFUSED => n, _ => return Err(DecodeError::BadValue) },
                shape: self.pointer()?,
            },
            tag::CALL_STR_ADD => WinCall::StrAdd { text: self.text_max(MAX_STR_TEXT)? },
            tag::CALL_STR_DELETE => WinCall::StrDelete { handle: self.u32()? },
            tag::CALL_STR_NAME => WinCall::StrName { handle: self.u32()? },
            tag::CALL_STR_GIVE => WinCall::StrGive { target: self.u32()?, handles: self.handles_max(MAX_GIVEN_STRINGS)?, back: self.bool()? },
            tag::CALL_INPUT_METHODS => WinCall::InputMethods { clear: self.text_max(MAX_PACKAGE_ID)? },
            tag::CALL_HOST_NOTIFY => WinCall::HostNotify {
                summary: self.text_max(MAX_NOTIFICATION_TEXT)?,
                body: self.text_max(MAX_NOTIFICATION_TEXT)?,
                image: match self.u8()? {
                    0 => None,
                    1 => {
                        let (width, height) = (self.u32()?, self.u32()?);
                        let fits = |n: u32| (1..=MAX_NOTE_IMAGE_SIDE).contains(&n);
                        if !fits(width) || !fits(height) { return Err(DecodeError::BadValue); }
                        let rgba = self.take(width as usize * height as usize * 4)?.to_vec();
                        Some(NoteImage { width, height, rgba })
                    }
                    _ => return Err(DecodeError::BadValue),
                },
                actions: {
                    let n = self.count(MAX_NOTE_ACTIONS)?;
                    (0..n).map(|_| Ok((self.text_max(MAX_NOTE_ACTION_TEXT)?, self.text_max(MAX_NOTE_ACTION_TEXT)?)))
                        .collect::<Result<_, DecodeError>>()?
                },
                hwnd: self.u32()?,
                user: self.u64()?,
            },
            _ => return Err(DecodeError::BadValue),
        })
    }
    fn clip_form(&mut self) -> Result<ClipForm, DecodeError> {
        ClipForm::ALL.get(usize::from(self.u8()?)).copied().ok_or(DecodeError::BadValue)
    }

    fn clip_call(&mut self) -> Result<ClipCall, DecodeError> {
        Ok(match self.u8()? {
            0 => ClipCall::Open { tid: self.u32()? },
            1 => ClipCall::Close { tid: self.u32()? },
            2 => ClipCall::Empty { tid: self.u32()? },
            3 => ClipCall::Set { tid: self.u32()?, fmt: self.u32()?, flags: self.u32()?, what: match self.u8()? {
                0 => ClipWhat::Promised,
                1 => ClipWhat::Painted,
                2 => ClipWhat::Kept,
                3 => ClipWhat::Data(self.clip_form()?),
                _ => return Err(DecodeError::BadValue),
            } },
            4 => ClipCall::Put { tid: self.u32()? },
            5 => ClipCall::Get { tid: self.u32()?, fmt: self.u32()?, known: self.u32()? },
            6 => ClipCall::List { tid: self.u32()? },
            7 => ClipCall::Windows,
            8 => ClipCall::SetOwner { hwnd: self.u32()? },
            9 => ClipCall::SetViewer { hwnd: self.u32()? },
            10 => ClipCall::Gone { hwnds: self.handles_max(MAX_HANDLES)? },
            11 => ClipCall::Owes { hwnd: self.u32()? },
            12 => ClipCall::Tell { hwnd: self.u32()?, msg: self.u32()?, fmt: self.u32()? },
            13 => ClipCall::Ended { tid: self.u32()? },
            _ => return Err(DecodeError::BadValue),
        })
    }

    fn clip_reply(&mut self) -> Result<ClipReply, DecodeError> {
        Ok(match self.u8()? {
            0 => ClipReply::Done,
            1 => ClipReply::None,
            2 => ClipReply::Busy,
            3 => ClipReply::Same,
            4 => ClipReply::Tell { hwnd: self.u32()? },
            5 => {
                let n = self.count(MAX_CLIP_FORMATS)?;
                let mut fs = Vec::with_capacity(n);
                for _ in 0..n { fs.push(ClipFormat { fmt: self.u32()?, flags: self.u32()?, serial: self.u32()? }); }
                ClipReply::Formats(fs)
            }
            6 => ClipReply::Placed { serial: self.u32()? },
            7 => ClipReply::Data { form: self.clip_form()?, serial: self.u32()? },
            8 => ClipReply::Promised { owner: self.u32()? },
            9 => ClipReply::Windows { owner: self.u32()?, viewer: self.u32()? },
            _ => return Err(DecodeError::BadValue),
        })
    }

    fn reply(&mut self) -> Result<WinReply, DecodeError> {
        Ok(match self.u8()? {
            tag::REPLY_FAILED => WinReply::Failed,
            tag::REPLY_VALUE => WinReply::Value(self.u32()?),
            tag::REPLY_WIDE => WinReply::Wide(self.u64()?),
            tag::REPLY_HANDLES => WinReply::Handles(self.handles_max(MAX_HANDLES)?),
            tag::REPLY_WINDOWS => WinReply::Windows { pid: self.u32()?, hwnds: self.handles_max(MAX_HANDLES)? },
            tag::REPLY_ERROR => WinReply::Error(self.u32()?),
            tag::REPLY_TEXT => WinReply::Text(self.text_max(MAX_STR_TEXT)?),
            tag::REPLY_CLIP => WinReply::Clip(self.clip_reply()?),
            tag::REPLY_SWITCHES => {
                let n = self.count(MAX_SWITCHES)?;
                WinReply::Switches((0..n).map(|_| self.switch_entry()).collect::<Result<_, _>>()?)
            }
            tag::REPLY_INFO => {
                let mut i = WindowInfo {
                    pid: self.u32()?, tid: self.u32()?, parent: self.u32()?, owner: self.u32()?,
                    style: self.u32()?, id: self.u32()?, ..WindowInfo::default()
                };
                (i.x, i.y, i.cx, i.cy) = (self.coord()?, self.coord()?, self.coord()?, self.coord()?);
                i.swp_fl = self.u32()?;
                i.showing = self.bool()?;
                i.class = self.text_max(MAX_NAME)?;
                i.text = self.text()?;
                WinReply::Info(Box::new(i))
            }
            _ => return Err(DecodeError::BadValue),
        })
    }
    fn end(&self) -> Result<(), DecodeError> {
        if self.pos == self.buf.len() { Ok(()) } else { Err(DecodeError::Trailing) }
    }
}

fn finish(w: Writer) -> Vec<u8> {
    debug_assert!(w.0.len() <= MAX_MESSAGE, "desktop message over MAX_MESSAGE");
    w.0
}

/// Start reading a packet: its tag and a reader for the rest.
fn open(buf: &[u8]) -> Result<(u16, Reader<'_>), DecodeError> {
    if buf.len() > MAX_MESSAGE { return Err(DecodeError::TooLarge); }
    let mut r = Reader { buf, pos: 0 };
    let tag = r.u16()?;
    Ok((tag, r))
}

mod tag {
    pub const HELLO: u16 = 1;
    pub const NEW_PIXMAP: u16 = 2;
    pub const DROP_PIXMAP: u16 = 3;
    pub const UPDATE: u16 = 4;
    pub const ACK: u16 = 5;
    pub const CLIPBOARD: u16 = 6;
    pub const CAPTURE: u16 = 7;
    pub const POINTER: u16 = 8;
    pub const WARP: u16 = 9;
    pub const TEXT_AREA: u16 = 10;
    pub const FLUSH_DONE: u16 = 11;
    pub const CALL: u16 = 12;
    pub const ANSWER: u16 = 13;
    pub const SYS_COLORS: u16 = 14;
    pub const CONFINE: u16 = 15;
    pub const SYSTEM_MODAL: u16 = 16;
    pub const TEXT_KIND: u16 = 17;
    pub const KEPT_CLIPBOARD: u16 = 19;
    pub const REJOIN: u16 = 20;
    pub const LOCALE: u16 = 18;
    pub const FIELD: u16 = 21;
    pub const INPUT_METHOD: u16 = 22;
    pub const UNREAD: u16 = 23;
    pub const SHOW_PROCESSES: u16 = 24;
    pub const CONTROL_COLORS: u16 = 25;

    pub const WELCOME: u16 = 100;
    pub const INPUT: u16 = 101;
    pub const DEACTIVATE: u16 = 102;
    pub const RESIZED: u16 = 103;
    pub const S_CLIPBOARD: u16 = 104;
    pub const FLUSH: u16 = 105;
    pub const QUIT: u16 = 106;
    pub const CALLED: u16 = 107;
    pub const ANSWERED: u16 = 108;
    pub const ACTIVE: u16 = 109;
    pub const S_SYS_COLORS: u16 = 110;
    pub const HOST_NOTE: u16 = 111;
    pub const WORK_AREA: u16 = 112;
    pub const SWITCH_CHANGED: u16 = 113;
    pub const S_LOCALE: u16 = 114;
    pub const FIELD_ASK: u16 = 115;
    pub const INPUT_MODE: u16 = 116;
    pub const INPUT_SWITCH: u16 = 117;
    pub const UNREAD_ASK: u16 = 118;
    pub const CLOSE_WINDOWS: u16 = 119;
    pub const S_SYSTEM_MODAL: u16 = 120;
    pub const S_SYSTEM_MODAL_ENDED: u16 = 121;
    pub const S_CONTROL_COLORS: u16 = 122;

    pub const CALL_POST: u8 = 1;
    pub const CALL_DESCRIBE: u8 = 2;
    pub const CALL_WORD: u8 = 3;
    pub const CALL_QUERY: u8 = 4;
    pub const CALL_SETPOS: u8 = 5;
    pub const CALL_ACTIVATE: u8 = 6;
    pub const CALL_SHOW: u8 = 7;
    pub const CALL_SEND: u8 = 8;
    pub const CALL_SETTEXT: u8 = 9;
    pub const CALL_CHILDREN: u8 = 10;
    pub const CALL_BROADCAST: u8 = 11;
    pub const CALL_CLIENTS: u8 = 12;
    pub const CALL_STACKING: u8 = 13;
    pub const CALL_DDE_TARGETS: u8 = 14;
    pub const CALL_REPORT: u8 = 15;
    pub const CALL_SWITCH_ADD: u8 = 20;
    pub const CALL_SWITCH_CHANGE: u8 = 21;
    pub const CALL_SWITCH_REMOVE: u8 = 22;
    pub const CALL_SWITCH_QUERY: u8 = 23;
    pub const CALL_SWITCH_LIST: u8 = 24;
    pub const CALL_SWITCH_HANDLE: u8 = 25;
    pub const CALL_SWITCH_FORGET: u8 = 26;
    pub const CALL_SWITCH_RETITLE: u8 = 27;
    pub const CALL_ATOM_ADD: u8 = 30;
    pub const CALL_ATOM_FIND: u8 = 31;
    pub const CALL_ATOM_DELETE: u8 = 32;
    pub const CALL_ATOM_USAGE: u8 = 33;
    pub const CALL_ATOM_NAME: u8 = 34;
    pub const CALL_FRAME_AT: u8 = 40;
    pub const CALL_DRAG_TARGET: u8 = 41;
    pub const CALL_DRAG: u8 = 42;
    pub const CALL_STR_ADD: u8 = 43;
    pub const CALL_STR_DELETE: u8 = 44;
    pub const CALL_STR_NAME: u8 = 45;
    pub const CALL_HOST_NOTIFY: u8 = 46;
    pub const CALL_CLIP: u8 = 47;
    pub const CALL_INPUT_METHODS: u8 = 53;
    pub const CALL_POST_QUEUE: u8 = 54;
    pub const CALL_DRAG_LOOK: u8 = 55;
    pub const CALL_STR_GIVE: u8 = 56;

    pub const REPLY_FAILED: u8 = 0;
    pub const REPLY_VALUE: u8 = 1;
    pub const REPLY_INFO: u8 = 2;
    pub const REPLY_HANDLES: u8 = 3;
    pub const REPLY_WINDOWS: u8 = 4;
    pub const REPLY_ERROR: u8 = 5;
    pub const REPLY_TEXT: u8 = 6;
    pub const REPLY_SWITCHES: u8 = 7;
    pub const REPLY_CLIP: u8 = 8;
    pub const REPLY_WIDE: u8 = 9;

    pub const IN_MOTION: u8 = 1;
    pub const IN_BUTTON: u8 = 2;
    pub const IN_KEY: u8 = 3;
    pub const IN_TEXT: u8 = 4;
    pub const IN_WHEEL: u8 = 5;
    pub const IN_DROP: u8 = 6;
    pub const IN_COMPOSE: u8 = 7;

    pub const WANT_JOIN: u8 = 1;
    pub const WANT_LOOK: u8 = 2;
    pub const WANT_COMPLETE: u8 = 3;
    pub const WANT_CANCEL: u8 = 4;
    pub const WANT_CHOOSE: u8 = 5;
    pub const WANT_LIST: u8 = 6;

    pub const PTR_HIDDEN: u8 = 0;
    pub const PTR_SYSTEM: u8 = 1;
    pub const PTR_IMAGE: u8 = 2;
}

impl ClientMsg {
    /// The packet for this message. Lists over their limits are cut (the
    /// sender keeps within them; see `RemoteDesktop`).
    pub fn encode(&self) -> Vec<u8> {
        let mut w;
        match self {
            ClientMsg::Hello { version } => { w = Writer::new(tag::HELLO); w.u32(*version); }
            ClientMsg::Rejoin { version, slot } => { w = Writer::new(tag::REJOIN); w.u32(*version); w.u32(*slot); }
            ClientMsg::KeptClipboard(text) => { w = Writer::new(tag::KEPT_CLIPBOARD); w.text(text); }
            ClientMsg::NewPixmap { id, width, height } => {
                w = Writer::new(tag::NEW_PIXMAP); w.u32(*id); w.u32(*width); w.u32(*height);
            }
            ClientMsg::DropPixmap { id } => { w = Writer::new(tag::DROP_PIXMAP); w.u32(*id); }
            ClientMsg::Update(u) => {
                w = Writer::new(tag::UPDATE);
                w.activation(&u.active);
                w.handles(&u.raised);
                w.handles(&u.lowered);
                let items = &u.items[..u.items.len().min(MAX_ITEMS)];
                w.u16(items.len() as u16);
                for it in items { w.item(it); }
                let damage = &u.damage[..u.damage.len().min(MAX_DAMAGE)];
                w.u16(damage.len() as u16);
                for (id, a) in damage { w.u32(*id); w.area(a); }
                match &u.overlay {
                    None => w.bool(false),
                    Some(it) => { w.bool(true); w.item(it); }
                }
                w.bool(u.overlay_takes_input);
                w.u32(u.desktop);
                w.u32(u.taskbar);
                w.u32(u.taskbar_strip);
                let buttons = &u.taskbar_buttons[..u.taskbar_buttons.len().min(MAX_TASKBAR_BUTTONS)];
                w.u16(buttons.len() as u16);
                for (frame, a) in buttons { w.u32(*frame); w.area(a); }
            }
            ClientMsg::Ack { token, active } => { w = Writer::new(tag::ACK); w.u64(*token); w.activation(active); }
            ClientMsg::Clipboard(s) => { w = Writer::new(tag::CLIPBOARD); w.text(s); }
            ClientMsg::Capture(on) => { w = Writer::new(tag::CAPTURE); w.bool(*on); }
            ClientMsg::Pointer(p) => {
                w = Writer::new(tag::POINTER);
                w.pointer(p);
            }
            ClientMsg::WarpPointer { x, y } => { w = Writer::new(tag::WARP); w.i32(*x); w.i32(*y); }
            ClientMsg::TextArea { area, cursor, composing } => { w = Writer::new(tag::TEXT_AREA); w.area(area); w.i32(*cursor); w.bool(*composing); }
            ClientMsg::FlushDone { token } => { w = Writer::new(tag::FLUSH_DONE); w.u64(*token); }
            ClientMsg::Call { id, hwnd, call } => { w = Writer::new(tag::CALL); w.u32(*id); w.u32(*hwnd); w.call(call); }
            ClientMsg::Answer { id, reply } => { w = Writer::new(tag::ANSWER); w.u64(*id); w.reply(reply); }
            ClientMsg::SysColors { options, pairs } => {
                w = Writer::new(tag::SYS_COLORS);
                w.u32(*options);
                let pairs = &pairs[..pairs.len().min(SYS_COLORS)];
                w.u16(pairs.len() as u16);
                for &(clr, rgb) in pairs { w.i32(clr); w.u32(rgb); }
            }
            ClientMsg::ControlColors(colors) => { w = Writer::new(tag::CONTROL_COLORS); w.control_colors(colors); }
            ClientMsg::Locale { said } => { w = Writer::new(tag::LOCALE); w.text_max(said, MAX_NAME); }
            ClientMsg::Confine => w = Writer::new(tag::CONFINE),
            ClientMsg::SystemModal { frame, window } => { w = Writer::new(tag::SYSTEM_MODAL); w.u32(*frame); w.u32(*window); }
            ClientMsg::Unread { ms } => { w = Writer::new(tag::UNREAD); w.u32(*ms); }
            ClientMsg::ShowProcesses => w = Writer::new(tag::SHOW_PROCESSES),
            ClientMsg::TextKind(kind) => { w = Writer::new(tag::TEXT_KIND); w.u8(*kind as u8); }
            ClientMsg::InputMethod(want) => {
                w = Writer::new(tag::INPUT_METHOD);
                match want {
                    InputWant::Join => w.u8(tag::WANT_JOIN),
                    InputWant::Look => w.u8(tag::WANT_LOOK),
                    InputWant::Complete => w.u8(tag::WANT_COMPLETE),
                    InputWant::Cancel => w.u8(tag::WANT_CANCEL),
                    InputWant::Choose { number, index } => { w.u8(tag::WANT_CHOOSE); w.u32(*number); w.u16(*index); }
                    InputWant::List { number, show, near } => {
                        w.u8(tag::WANT_LIST); w.u32(*number); w.bool(*show); w.bool(near.is_some());
                        if let Some(a) = near { w.area(a); }
                    }
                }
            }
            ClientMsg::Field { id, window, takes, composing, codepage, on, area } => {
                w = Writer::new(tag::FIELD); w.u32(*id); w.u32(*window); w.u8(takes.map_or(NO_TEXT, |k| k as u8)); w.bool(*composing); w.u32(*codepage);
                w.u8(on.map_or(AS_THE_SESSION, u8::from)); w.area(area);
            }
        }
        finish(w)
    }

    pub fn decode(buf: &[u8]) -> Result<ClientMsg, DecodeError> {
        let (t, mut r) = open(buf)?;
        let m = match t {
            tag::HELLO => ClientMsg::Hello { version: r.u32()? },
            tag::REJOIN => ClientMsg::Rejoin { version: r.u32()?, slot: r.u32()? },
            tag::KEPT_CLIPBOARD => ClientMsg::KeptClipboard(r.text()?),
            tag::NEW_PIXMAP => ClientMsg::NewPixmap { id: r.u32()?, width: r.u32()?, height: r.u32()? },
            tag::DROP_PIXMAP => ClientMsg::DropPixmap { id: r.u32()? },
            tag::UPDATE => {
                let active = r.activation()?;
                let raised = r.handles()?;
                let lowered = r.handles()?;
                let n = r.count(MAX_ITEMS)?;
                let items = (0..n).map(|_| r.item()).collect::<Result<_, _>>()?;
                let n = r.count(MAX_DAMAGE)?;
                let damage = (0..n).map(|_| Ok((r.u32()?, r.area()?))).collect::<Result<_, _>>()?;
                let overlay = if r.bool()? { Some(r.item()?) } else { None };
                let overlay_takes_input = r.bool()?;
                let desktop = r.u32()?;
                let taskbar = r.u32()?;
                let taskbar_strip = r.u32()?;
                let n = r.count(MAX_TASKBAR_BUTTONS)?;
                let taskbar_buttons = (0..n).map(|_| Ok((r.u32()?, r.area()?))).collect::<Result<_, _>>()?;
                ClientMsg::Update(Update { active, raised, lowered, items, damage, overlay, overlay_takes_input, desktop, taskbar, taskbar_strip, taskbar_buttons })
            }
            tag::ACK => ClientMsg::Ack { token: r.u64()?, active: r.activation()? },
            tag::CLIPBOARD => ClientMsg::Clipboard(r.text()?),
            tag::CAPTURE => ClientMsg::Capture(r.bool()?),
            tag::POINTER => ClientMsg::Pointer(r.pointer()?),
            tag::WARP => ClientMsg::WarpPointer { x: r.coord()?, y: r.coord()? },
            tag::TEXT_AREA => ClientMsg::TextArea { area: r.area()?, cursor: r.coord()?, composing: r.bool()? },
            tag::FLUSH_DONE => ClientMsg::FlushDone { token: r.u64()? },
            tag::CALL => ClientMsg::Call { id: r.u32()?, hwnd: r.u32()?, call: r.call()? },
            tag::ANSWER => ClientMsg::Answer { id: r.u64()?, reply: r.reply()? },
            tag::SYS_COLORS => {
                let options = r.u32()?;
                let n = r.count(SYS_COLORS)?;
                let pairs = (0..n).map(|_| Ok((r.i32()?, r.u32()?))).collect::<Result<_, _>>()?;
                ClientMsg::SysColors { options, pairs }
            }
            tag::CONTROL_COLORS => ClientMsg::ControlColors(r.control_colors()?),
            tag::LOCALE => ClientMsg::Locale { said: r.text_max(MAX_NAME)? },
            tag::CONFINE => ClientMsg::Confine,
            tag::SYSTEM_MODAL => ClientMsg::SystemModal { frame: r.u32()?, window: r.u32()? },
            tag::UNREAD => ClientMsg::Unread { ms: r.u32()? },
            tag::SHOW_PROCESSES => ClientMsg::ShowProcesses,
            tag::TEXT_KIND => ClientMsg::TextKind(TextKind::from_wire(r.u8()?).ok_or(DecodeError::BadValue)?),
            tag::FIELD => ClientMsg::Field {
                id: r.u32()?, window: r.u32()?,
                takes: match r.u8()? {
                    NO_TEXT => None,
                    byte => Some(InputType::from_wire(byte).ok_or(DecodeError::BadValue)?),
                },
                composing: r.bool()?, codepage: r.u32()?,
                on: match r.u8()? { AS_THE_SESSION => None, 0 => Some(false), 1 => Some(true), _ => return Err(DecodeError::BadValue) },
                area: r.area()?,
            },
            tag::INPUT_METHOD => ClientMsg::InputMethod(match r.u8()? {
                tag::WANT_JOIN => InputWant::Join,
                tag::WANT_LOOK => InputWant::Look,
                tag::WANT_COMPLETE => InputWant::Complete,
                tag::WANT_CANCEL => InputWant::Cancel,
                tag::WANT_CHOOSE => InputWant::Choose { number: r.u32()?, index: r.u16()? },
                tag::WANT_LIST => InputWant::List { number: r.u32()?, show: r.bool()?, near: if r.bool()? { Some(r.area()?) } else { None } },
                _ => return Err(DecodeError::BadValue),
            }),
            other => return Err(DecodeError::UnknownTag(other)),
        };
        r.end()?;
        Ok(m)
    }
}

impl ServerMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w;
        match self {
            ServerMsg::Welcome { version, slot, width, height, frame_ns, scale, text_scale } => {
                w = Writer::new(tag::WELCOME); w.u32(*version); w.u32(*slot); w.u32(*width); w.u32(*height); w.u32(*frame_ns);
                w.u32(*scale); w.u32(*text_scale);
            }
            ServerMsg::Input { token, input } => {
                w = Writer::new(tag::INPUT);
                w.u64(*token);
                match input {
                    Input::Motion { x, y, dx, dy, buttons, touch } => {
                        w.u8(tag::IN_MOTION); w.i32(*x); w.i32(*y); w.i32(*dx); w.i32(*dy); w.u32(*buttons); w.bool(*touch);
                    }
                    Input::Button { down, button, clicks, x, y, touch } => {
                        w.u8(tag::IN_BUTTON); w.bool(*down); w.u8(*button); w.u8(*clicks); w.i32(*x); w.i32(*y); w.bool(*touch);
                    }
                    Input::Key { down, scancode, keycode, mods, repeat } => {
                        w.u8(tag::IN_KEY); w.bool(*down); w.i32(*scancode); w.u32(*keycode); w.u16(*mods);
                        w.bool(*repeat);
                    }
                    Input::Text(s) => { w.u8(tag::IN_TEXT); w.text(s); }
                    Input::Compose { text, start, length, detail } => {
                        w.u8(tag::IN_COMPOSE); w.text_max(text, MAX_COMPOSE_TEXT); w.i32(*start); w.i32(*length);
                        w.compose_detail(detail);
                    }
                    Input::Wheel { x, y, steps, h_steps, touch } => {
                        w.u8(tag::IN_WHEEL); w.i32(*x); w.i32(*y); w.i32(*steps); w.i32(*h_steps); w.bool(*touch);
                    }
                    Input::Drop { x, y, paths } => {
                        // The sender keeps to the limits (`drop_input`);
                        // these only bound what goes out.
                        let paths = &paths[..paths.len().min(MAX_DROP_FILES)];
                        w.u8(tag::IN_DROP); w.i32(*x); w.i32(*y); w.u16(paths.len() as u16);
                        for p in paths { w.text_max(p, MAX_DROP_PATH); }
                    }
                }
            }
            ServerMsg::Deactivate { frame, new_active, seq } => {
                w = Writer::new(tag::DEACTIVATE); w.u32(*frame); w.u32(*new_active); w.u32(*seq);
            }
            ServerMsg::Resized { width, height } => { w = Writer::new(tag::RESIZED); w.u32(*width); w.u32(*height); }
            ServerMsg::Clipboard { text, whole } => { w = Writer::new(tag::S_CLIPBOARD); w.text(text); w.bool(*whole && text.len() <= MAX_TEXT); }
            ServerMsg::FieldAsk { id } => { w = Writer::new(tag::FIELD_ASK); w.u32(*id); }
            ServerMsg::InputMode { engine, on, mode } => {
                w = Writer::new(tag::INPUT_MODE); w.bool(*engine); w.bool(*on); w.text_max(mode, MAX_MODE_TEXT);
            }
            ServerMsg::UnreadAsk => w = Writer::new(tag::UNREAD_ASK),
            ServerMsg::CloseWindows => w = Writer::new(tag::CLOSE_WINDOWS),
            ServerMsg::InputSwitch { window, on } => { w = Writer::new(tag::INPUT_SWITCH); w.u32(*window); w.bool(*on); }
            ServerMsg::Flush { token } => { w = Writer::new(tag::FLUSH); w.u64(*token); }
            ServerMsg::Quit => w = Writer::new(tag::QUIT),
            ServerMsg::Called { id, hwnd, call } => { w = Writer::new(tag::CALLED); w.u64(*id); w.u32(*hwnd); w.call(call); }
            ServerMsg::Answered { id, reply } => { w = Writer::new(tag::ANSWERED); w.u32(*id); w.reply(reply); }
            ServerMsg::Active { frame } => { w = Writer::new(tag::ACTIVE); w.u32(*frame); }
            ServerMsg::SystemModal { window } => { w = Writer::new(tag::S_SYSTEM_MODAL); w.u32(*window); }
            ServerMsg::SystemModalEnded => w = Writer::new(tag::S_SYSTEM_MODAL_ENDED),
            ServerMsg::SwitchChanged => { w = Writer::new(tag::SWITCH_CHANGED); }
            ServerMsg::WorkArea { x, y, width, height, taskbar } => {
                w = Writer::new(tag::WORK_AREA);
                w.i32(*x);
                w.i32(*y);
                w.u32(*width);
                w.u32(*height);
                w.u32(*taskbar);
            }
            ServerMsg::SysColors { options, colors } => {
                w = Writer::new(tag::S_SYS_COLORS);
                w.u32(*options);
                let colors = &colors[..colors.len().min(SYS_COLORS)];
                w.u16(colors.len() as u16);
                for &rgb in colors { w.u32(rgb); }
            }
            ServerMsg::ControlColors { answers, colors } => { w = Writer::new(tag::S_CONTROL_COLORS); w.bool(*answers); w.control_colors(colors); }
            ServerMsg::Locale { said } => { w = Writer::new(tag::S_LOCALE); w.text_max(said, MAX_NAME); }
            ServerMsg::HostNote { hwnd, user, kind, value } => {
                w = Writer::new(tag::HOST_NOTE);
                w.u32(*hwnd); w.u64(*user); w.u16(*kind); w.u16(*value);
            }
        }
        finish(w)
    }

    pub fn decode(buf: &[u8]) -> Result<ServerMsg, DecodeError> {
        let (t, mut r) = open(buf)?;
        let m = match t {
            tag::WELCOME => ServerMsg::Welcome { version: r.u32()?, slot: r.u32()?, width: r.u32()?, height: r.u32()?, frame_ns: r.u32()?,
                                                scale: r.u32()?, text_scale: r.u32()? },
            tag::INPUT => {
                let token = r.u64()?;
                let input = match r.u8()? {
                    tag::IN_MOTION => Input::Motion { x: r.coord()?, y: r.coord()?, dx: r.coord()?,
                                                      dy: r.coord()?, buttons: r.u32()?, touch: r.bool()? },
                    tag::IN_BUTTON => Input::Button { down: r.bool()?, button: r.u8()?, clicks: r.u8()?,
                                                      x: r.coord()?, y: r.coord()?, touch: r.bool()? },
                    tag::IN_KEY => Input::Key { down: r.bool()?, scancode: r.i32()?, keycode: r.u32()?,
                                                mods: r.u16()?, repeat: r.bool()? },
                    tag::IN_TEXT => Input::Text(r.text()?),
                    tag::IN_COMPOSE => Input::Compose { text: r.text_max(MAX_COMPOSE_TEXT)?, start: r.i32()?, length: r.i32()?,
                                                           detail: Box::new(r.compose_detail()?) },
                    tag::IN_WHEEL => {
                        let (x, y, steps, h_steps) = (r.coord()?, r.coord()?, r.i32()?, r.i32()?);
                        let within = |n: i32| (-MAX_WHEEL_STEPS..=MAX_WHEEL_STEPS).contains(&n);
                        if !within(steps) || !within(h_steps) { return Err(DecodeError::BadValue); }
                        Input::Wheel { x, y, steps, h_steps, touch: r.bool()? }
                    }
                    tag::IN_DROP => {
                        let (x, y) = (r.coord()?, r.coord()?);
                        let n = r.count(MAX_DROP_FILES)?;
                        let mut paths = Vec::with_capacity(n);
                        for _ in 0..n { paths.push(r.text_max(MAX_DROP_PATH)?); }
                        Input::Drop { x, y, paths }
                    }
                    _ => return Err(DecodeError::BadValue),
                };
                ServerMsg::Input { token, input }
            }
            tag::DEACTIVATE => ServerMsg::Deactivate { frame: r.u32()?, new_active: r.u32()?, seq: r.u32()? },
            tag::RESIZED => ServerMsg::Resized { width: r.u32()?, height: r.u32()? },
            tag::S_CLIPBOARD => ServerMsg::Clipboard { text: r.text()?, whole: r.bool()? },
            tag::FIELD_ASK => ServerMsg::FieldAsk { id: r.u32()? },
            tag::INPUT_MODE => ServerMsg::InputMode { engine: r.bool()?, on: r.bool()?, mode: r.text_max(MAX_MODE_TEXT)? },
            tag::UNREAD_ASK => ServerMsg::UnreadAsk,
            tag::CLOSE_WINDOWS => ServerMsg::CloseWindows,
            tag::INPUT_SWITCH => ServerMsg::InputSwitch { window: r.u32()?, on: r.bool()? },
            tag::FLUSH => ServerMsg::Flush { token: r.u64()? },
            tag::QUIT => ServerMsg::Quit,
            tag::CALLED => ServerMsg::Called { id: r.u64()?, hwnd: r.u32()?, call: r.call()? },
            tag::ANSWERED => ServerMsg::Answered { id: r.u32()?, reply: r.reply()? },
            tag::ACTIVE => ServerMsg::Active { frame: r.u32()? },
            tag::S_SYSTEM_MODAL => ServerMsg::SystemModal { window: r.u32()? },
            tag::S_SYSTEM_MODAL_ENDED => ServerMsg::SystemModalEnded,
            tag::SWITCH_CHANGED => ServerMsg::SwitchChanged,
            tag::WORK_AREA => ServerMsg::WorkArea { x: r.coord()?, y: r.coord()?, width: r.u32()?.min(MAX_COORD as u32),
                                                    height: r.u32()?.min(MAX_COORD as u32), taskbar: r.u32()? },
            tag::S_SYS_COLORS => {
                let options = r.u32()?;
                if r.count(SYS_COLORS)? != SYS_COLORS { return Err(DecodeError::BadValue); }
                let colors = (0..SYS_COLORS).map(|_| r.u32()).collect::<Result<_, _>>()?;
                ServerMsg::SysColors { options, colors }
            }
            tag::HOST_NOTE => ServerMsg::HostNote { hwnd: r.u32()?, user: r.u64()?, kind: r.u16()?, value: r.u16()? },
            tag::S_CONTROL_COLORS => ServerMsg::ControlColors { answers: r.bool()?, colors: r.control_colors()? },
            tag::S_LOCALE => ServerMsg::Locale { said: r.text_max(MAX_NAME)? },
            other => return Err(DecodeError::UnknownTag(other)),
        };
        r.end()?;
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> WindowInfo {
        WindowInfo { pid: 3, tid: 1, parent: 1, owner: 0, style: 0x8000_0000, id: 0x8008, x: -5, y: 6, cx: 7,
                     cy: 8, swp_fl: 3, showing: true, class: "#1".into(), text: "Programm B — 日本".into() }
    }

    fn client_msgs() -> Vec<ClientMsg> {
        let item = Item { effect: EFFECT_ZOOM, shadow: 0, frame: 0x10_1000, pixmap: 3, x: -5, y: 40, parts: vec![Area::new(0, 0, 10, 20)] };
        vec![
            ClientMsg::Hello { version: PROTOCOL_VERSION },
            ClientMsg::Rejoin { version: PROTOCOL_VERSION, slot: 3 },
            ClientMsg::KeptClipboard("Text — 日本".into()),
            ClientMsg::NewPixmap { id: 7, width: 640, height: 480 },
            ClientMsg::DropPixmap { id: 7 },
            ClientMsg::Update(Update {
                active: Activation { frame: 0x10_1000, seq: 7 }, raised: vec![0x10_1000], lowered: vec![0x10_1001], items: vec![item.clone()],
                damage: vec![(3, Area::new(1, 2, 3, 4))], overlay: Some(item), overlay_takes_input: true, desktop: 0x10_1001, taskbar: 0x10_1000, taskbar_strip: 24,
                taskbar_buttons: vec![(0x20_1000, Area::new(200, 2, 180, 24))],
            }),
            ClientMsg::Update(Update::default()),
            ClientMsg::Ack { token: u64::MAX, active: Activation { frame: 0, seq: u32::MAX } },
            ClientMsg::Clipboard("Grüße 日本".into()),
            ClientMsg::Capture(true),
            ClientMsg::Pointer(Pointer::Hidden),
            ClientMsg::Pointer(Pointer::System(3)),
            ClientMsg::Pointer(Pointer::Image { width: 2, height: 1, hot_x: 0, hot_y: 0, rgba: vec![1; 8] }),
            ClientMsg::WarpPointer { x: 1, y: -1 },
            ClientMsg::TextArea { area: Area::new(1, 2, 3, 4), cursor: 5, composing: true },
            ClientMsg::InputMethod(InputWant::Join),
            ClientMsg::InputMethod(InputWant::Look),
            ClientMsg::InputMethod(InputWant::Complete),
            ClientMsg::InputMethod(InputWant::Cancel),
            ClientMsg::InputMethod(InputWant::Choose { number: 7, index: 3 }),
            ClientMsg::InputMethod(InputWant::List { number: 7, show: true, near: Some(Area::new(1, 2, 3, 4)) }),
            ClientMsg::InputMethod(InputWant::List { number: 7, show: false, near: None }),
            ClientMsg::FlushDone { token: 9 },
            ClientMsg::Confine,
            ClientMsg::SystemModal { frame: 0x10_2000, window: 0x10_2001 },
            ClientMsg::SystemModal { frame: 0, window: 0 },
            ClientMsg::TextKind(TextKind::Password),
            ClientMsg::Unread { ms: 5001 },
            ClientMsg::ShowProcesses,
            ClientMsg::TextKind(TextKind::Text),
            ClientMsg::Field { id: 7, window: 0x8000_0010, takes: Some(InputType::Raw), composing: true, codepage: 932, on: Some(true), area: Area::new(-3, 4, 50, 6) },
            ClientMsg::Field { id: u32::MAX, window: 0, takes: Some(InputType::Address), composing: false, codepage: 0, on: None, area: Area::default() },
            ClientMsg::Call { id: 1, hwnd: 0x20_1000, call: WinCall::Post { msg: 0x1001, mp1: 2, mp2: 3 } },
            ClientMsg::Call { id: 2, hwnd: 0x20_1000, call: WinCall::Describe },
            ClientMsg::Call { id: 3, hwnd: 0x20_1000, call: WinCall::Word { index: -2, size: 2 } },
            ClientMsg::Call { id: 4, hwnd: 0x20_1000, call: WinCall::Query { code: 5 } },
            ClientMsg::Call { id: 5, hwnd: 0x20_1000, call: WinCall::SetPos { behind: 3, x: -1, y: 2, cx: 30, cy: 40,
                                                                             fl: 0x8B } },
            ClientMsg::Call { id: 6, hwnd: 0x20_1000, call: WinCall::Activate },
            ClientMsg::Call { id: 6, hwnd: SERVER_ADDRESS, call: WinCall::Report {
                active: Activation { frame: 0x20_1000, seq: 3 }, raised: vec![0x20_1000], lowered: vec![0x20_1001] } },
            ClientMsg::Call { id: 6, hwnd: 0x20_1000, call: WinCall::Show { show: false } },
            ClientMsg::Call { id: 7, hwnd: 0x20_1000, call: WinCall::Send { msg: 0x1002, mp1: 4, mp2: 5 } },
            ClientMsg::Call { id: 8, hwnd: 0x20_1000, call: WinCall::SetText { text: "Größe".into() } },
            ClientMsg::Call { id: 9, hwnd: 0x20_0000, call: WinCall::Children },
            ClientMsg::Call { id: 10, hwnd: 0x20_0000, call: WinCall::Broadcast { msg: 1, mp1: 2, mp2: 3, fl: 4 } },
            ClientMsg::Call { id: 91, hwnd: 0x20_1000, call: WinCall::Send { msg: 0x1002, mp1: 0x1_2345_6789, mp2: u64::MAX } },
            ClientMsg::Call { id: 92, hwnd: 0x20_1000, call: WinCall::Post { msg: 0x1001, mp1: 0x7_0000_0000, mp2: 1 } },
            ClientMsg::Call { id: 93, hwnd: 0x20_0000, call: WinCall::PostQueue { hmq: 0x3001, msg: 0x1001, mp1: 1 << 40, mp2: 2 } },
            ClientMsg::Call { id: 11, hwnd: SERVER_ADDRESS, call: WinCall::Clients },
            ClientMsg::Call { id: 12, hwnd: SERVER_ADDRESS, call: WinCall::Stacking },
            ClientMsg::Call { id: 13, hwnd: 0x20_0000, call: WinCall::DdeTargets },
            ClientMsg::Call { id: 14, hwnd: SERVER_ADDRESS, call: WinCall::SwitchAdd { entry: entry(), auto: true } },
            ClientMsg::Call { id: 15, hwnd: SERVER_ADDRESS, call: WinCall::SwitchChange { entry: entry() } },
            ClientMsg::Call { id: 16, hwnd: SERVER_ADDRESS, call: WinCall::SwitchRemove { handle: 5 } },
            ClientMsg::Call { id: 17, hwnd: SERVER_ADDRESS, call: WinCall::SwitchQuery { handle: 5 } },
            ClientMsg::Call { id: 18, hwnd: SERVER_ADDRESS, call: WinCall::SwitchList },
            ClientMsg::Call { id: 19, hwnd: SERVER_ADDRESS, call: WinCall::SwitchHandle { hwnds: vec![1, 2], pid: 3 } },
            ClientMsg::Call { id: 0, hwnd: SERVER_ADDRESS, call: WinCall::SwitchRetitle { hwnd: 0x20_1000, title: "Größe".into() } },
            ClientMsg::Call { id: 20, hwnd: SERVER_ADDRESS, call: WinCall::SwitchForget { hwnds: vec![4] } },
            ClientMsg::Call { id: 21, hwnd: SERVER_ADDRESS, call: WinCall::AtomAdd { name: "Größe".into() } },
            ClientMsg::Call { id: 22, hwnd: SERVER_ADDRESS, call: WinCall::AtomFind { name: "x".into() } },
            ClientMsg::Call { id: 23, hwnd: SERVER_ADDRESS, call: WinCall::AtomDelete { atom: 0xC000 } },
            ClientMsg::Call { id: 24, hwnd: SERVER_ADDRESS, call: WinCall::AtomUsage { atom: 0xC001 } },
            ClientMsg::Call { id: 25, hwnd: SERVER_ADDRESS, call: WinCall::AtomName { atom: 0xC002 } },
            ClientMsg::Call { id: 26, hwnd: SERVER_ADDRESS, call: WinCall::FrameAt { x: 10, y: -3 } },
            ClientMsg::Call { id: 27, hwnd: 0x20_1000, call: WinCall::DragTarget { x: 500, y: 400 } },
            ClientMsg::Call { id: 0, hwnd: 0x10_1001, call: WinCall::DragLook {
                target: 0x20_1001, pdinfo: 0x0E00_0000, look: DRAG_LOOK_REFUSED,
                shape: Pointer::Image { width: 1, height: 2, hot_x: 0, hot_y: 1, rgba: vec![7; 8] } } },
            ClientMsg::Call { id: 28, hwnd: 0x20_1001, call: WinCall::Drag { msg: 0x32e, pdinfo: 0x0E00_0000, x: 5, y: 6 } },
            ClientMsg::Call { id: 29, hwnd: SERVER_ADDRESS, call: WinCall::StrAdd { text: "<DRM_OS2FILE,DRF_TEXT>".into() } },
            ClientMsg::Call { id: 30, hwnd: SERVER_ADDRESS, call: WinCall::StrDelete { handle: 3 } },
            ClientMsg::Call { id: 31, hwnd: SERVER_ADDRESS, call: WinCall::StrName { handle: 3 } },
            ClientMsg::Call { id: 0, hwnd: SERVER_ADDRESS, call: WinCall::StrGive { target: 0x20_1001, handles: vec![3, 9], back: true } },
            ClientMsg::Call { id: 32, hwnd: SERVER_ADDRESS, call: WinCall::HostNotify { summary: "Größe".into(), body: "<b>&</b>".into(), image: None,
                actions: vec![("ok".into(), "OK".into()), ("later".into(), "Later".into())], hwnd: 0x8000_0001, user: 7 } },
            ClientMsg::Call { id: 34, hwnd: SERVER_ADDRESS, call: WinCall::InputMethods { clear: "org.example.engine".into() } },
            ClientMsg::Call { id: 33, hwnd: SERVER_ADDRESS, call: WinCall::HostNotify { summary: "s".into(), body: String::new(),
                image: Some(NoteImage { width: 2, height: 3, rgba: (0..24).collect() }), actions: Vec::new(), hwnd: 0, user: 0 } },
            ClientMsg::Answer { id: 7, reply: WinReply::Failed },
            ClientMsg::Answer { id: 8, reply: WinReply::Value(9) },
            ClientMsg::SysColors { options: 0, pairs: vec![(1, 0x40_5060), (-3, 0x00FF_FFFF)] },
            ClientMsg::SysColors { options: 1, pairs: Vec::new() },
            ClientMsg::ControlColors(vec![(4, 3, 0x00FF_0000), (20, 49, -127i32 as u32)]),
            ClientMsg::Locale { said: "COUNTRY=JP;LANG=zh_TW".into() },
            ClientMsg::Answer { id: 9, reply: WinReply::Info(Box::new(info())) },
            ClientMsg::Answer { id: 10, reply: WinReply::Handles(vec![0x20_1000, 0x20_1001]) },
            ClientMsg::Answer { id: 11, reply: WinReply::Handles(Vec::new()) },
            ClientMsg::Answer { id: 12, reply: WinReply::Windows { pid: 7, hwnds: vec![0x20_1001] } },
            ClientMsg::Answer { id: 13, reply: WinReply::Error(0x1202) },
            ClientMsg::Answer { id: 14, reply: WinReply::Text("Grüße".into()) },
            // Round nine W2: a send's MRESULT past 32 bits.
            ClientMsg::Answer { id: 15, reply: WinReply::Wide(0x0000_0009_8765_4321) },
            // ADR-0212 step 4: a metafile on the clipboard.
            ClientMsg::Answer { id: 18, reply: WinReply::Switches(vec![entry(), SwitchEntry::default()]) },
        ]
    }

    fn server_msgs() -> Vec<ServerMsg> {
        vec![
            ServerMsg::Welcome { version: 1, slot: 2, width: 1024, height: 768, frame_ns: 16_666_667, scale: 1500, text_scale: 1250 },
            ServerMsg::Input { token: 1, input: Input::Motion { x: 1, y: 2, dx: -1, dy: 0, buttons: 1, touch: true } },
            ServerMsg::Input { token: 2, input: Input::Button { down: true, button: 1, clicks: 2, x: 3, y: 4, touch: true } },
            ServerMsg::Input { token: 3, input: Input::Key { down: false, scancode: 4, keycode: 97, mods: 1,
                                                              repeat: true } },
            ServerMsg::Input { token: 4, input: Input::Text("é".into()) },
            ServerMsg::Input { token: 4, input: Input::Compose { text: "にほ".into(), start: 1, length: 1, detail: Box::default() } },
            ServerMsg::Input { token: 5, input: Input::Compose { text: "木見".into(), start: 0, length: 1, detail: Box::new(ComposeDetail {
                parts: vec![(1, PART_SELECTED), (1, PART_RAW)],
                candidates: Some(Candidates { number: 9, texts: vec!["木".into(), "気".into()], selected: 1, page: 10 }) }) } },
            ServerMsg::InputMode { engine: true, on: false, mode: "あ".into() },
            ServerMsg::InputSwitch { window: 0x30_0010, on: true },
            ServerMsg::UnreadAsk,
            ServerMsg::CloseWindows,
            ServerMsg::Input { token: 5, input: Input::Wheel { x: 10, y: 20, steps: -3, h_steps: 2, touch: false } },
            ServerMsg::Input { token: 6, input: Input::Drop { x: 3, y: 4, paths: vec!["/home/u/a b.txt".into(), "ü".into()] } },
            ServerMsg::Deactivate { frame: 5, new_active: 6, seq: 7 },
            ServerMsg::SystemModal { window: 0x20_1003 },
            ServerMsg::SystemModalEnded,
            ServerMsg::Resized { width: 800, height: 600 },
            ServerMsg::Clipboard { text: String::new(), whole: true },
            ServerMsg::Clipboard { text: "Grüße".into(), whole: false },
            ServerMsg::Flush { token: 8 },
            ServerMsg::FieldAsk { id: 9 },
            ServerMsg::Quit,
            ServerMsg::Called { id: u64::MAX, hwnd: 0x10_1000, call: WinCall::Describe },
            ServerMsg::Answered { id: 3, reply: WinReply::Info(Box::new(info())) },
            ServerMsg::Answered { id: 4, reply: WinReply::Value(0) },
            ServerMsg::Active { frame: 0x30_1000 },
            ServerMsg::WorkArea { x: 0, y: 24, width: 640, height: 456, taskbar: 0x20_1000 },
            ServerMsg::SwitchChanged,
            ServerMsg::SysColors { options: 1, colors: (0..SYS_COLORS as u32).collect() },
            ServerMsg::ControlColors { answers: true, colors: vec![(1, 1, 5)] },
            ServerMsg::ControlColors { answers: false, colors: Vec::new() },
            ServerMsg::HostNote { hwnd: 0x8000_0002, user: 9 << 40, kind: 2, value: 1 },
            ServerMsg::Locale { said: "COUNTRY=JP;LANG=zh_TW".into() },
        ]
    }

    #[test]
    fn every_message_survives_a_round_trip() {
        for m in client_msgs() {
            assert_eq!(ClientMsg::decode(&m.encode()), Ok(m.clone()), "{m:?}");
        }
        for m in server_msgs() {
            assert_eq!(ServerMsg::decode(&m.encode()), Ok(m.clone()), "{m:?}");
        }
    }

    #[test]
    fn every_cut_packet_and_every_extended_one_is_refused() {
        for m in client_msgs() {
            let p = m.encode();
            for n in 0..p.len() {
                assert!(ClientMsg::decode(&p[..n]).is_err(), "{m:?} cut at {n}");
            }
            let mut longer = p.clone();
            longer.push(0);
            assert_eq!(ClientMsg::decode(&longer), Err(DecodeError::Trailing));
        }
        for m in server_msgs() {
            let p = m.encode();
            for n in 0..p.len() {
                assert!(ServerMsg::decode(&p[..n]).is_err(), "{m:?} cut at {n}");
            }
        }
    }

    #[test]
    fn hostile_values_are_refused() {
        // Unknown tags, either way round.
        assert_eq!(ClientMsg::decode(&ServerMsg::Quit.encode()), Err(DecodeError::UnknownTag(106)));
        assert_eq!(ServerMsg::decode(&[1, 0, 1, 0, 0, 0]), Err(DecodeError::UnknownTag(1)));
        // A count over its limit.
        let mut p = vec![4, 0]; // UPDATE
        p.extend_from_slice(&[0; 8]); // its activation
        p.extend_from_slice(&((MAX_RAISED + 1) as u16).to_le_bytes());
        assert_eq!(ClientMsg::decode(&p), Err(DecodeError::TooMany));
        // Text that is not UTF-8, and text over its limit.
        let mut p = vec![6, 0, 1, 0, 0, 0, 0xFF];
        assert_eq!(ClientMsg::decode(&p), Err(DecodeError::BadText));
        p.truncate(2);
        p.extend_from_slice(&((MAX_TEXT + 1) as u32).to_le_bytes());
        assert_eq!(ClientMsg::decode(&p), Err(DecodeError::TooLarge));
        // A boolean other than 0 / 1, a negative rectangle, an oversized pointer.
        assert_eq!(ClientMsg::decode(&[7, 0, 2]), Err(DecodeError::BadValue));
        let mut p = ClientMsg::TextArea { area: Area::new(0, 0, 1, 1), cursor: 0, composing: false }.encode();
        p[10..14].copy_from_slice(&(-1i32).to_le_bytes());
        assert_eq!(ClientMsg::decode(&p), Err(DecodeError::BadValue));
        for (hx, hy) in [(2, 0), (0, 1), (-1, 0), (i32::MIN, i32::MAX)] {
            let bad = ClientMsg::Pointer(Pointer::Image { width: 2, height: 1, hot_x: hx, hot_y: hy, rgba: vec![1; 8] });
            assert!(ClientMsg::decode(&bad.encode()).is_err(), "hot spot ({hx}, {hy}) outside the image");
        }
        let big = ClientMsg::Pointer(Pointer::Image { width: MAX_POINTER_SIDE + 1, height: 1, hot_x: 0, hot_y: 0,
                                                       rgba: vec![0; (MAX_POINTER_SIDE as usize + 1) * 4] });
        assert_eq!(ClientMsg::decode(&big.encode()), Err(DecodeError::BadValue));
        // A notification's image (ADR-0171 addendum): too wide, a flag
        // other than 0 / 1, fewer bytes than its pixels.
        let note = ClientMsg::Call { id: 1, hwnd: SERVER_ADDRESS, call: WinCall::HostNotify { summary: "s".into(), body: String::new(),
            image: Some(NoteImage { width: 2, height: 1, rgba: vec![1; 8] }), actions: Vec::new(), hwnd: 0, user: 0 } }.encode();
        let at = note.len() - 14 - 8 - 8; // the width, before the height, the pixels, no actions, hwnd and user
        let mut wide = note.clone();
        wide[at..at + 4].copy_from_slice(&(MAX_NOTE_IMAGE_SIDE + 1).to_le_bytes());
        assert_eq!(ClientMsg::decode(&wide), Err(DecodeError::BadValue));
        let mut flag = note.clone();
        flag[at - 1] = 2;
        assert_eq!(ClientMsg::decode(&flag), Err(DecodeError::BadValue));
        assert!(ClientMsg::decode(&note[..note.len() - 15]).is_err(), "short of its pixels");
        // More actions than a notification offers.
        let mut many = note.clone();
        let n = note.len() - 14;
        many[n..n + 2].copy_from_slice(&(MAX_NOTE_ACTIONS as u16 + 1).to_le_bytes());
        assert_eq!(ClientMsg::decode(&many), Err(DecodeError::TooMany));
        assert!(ClientMsg::decode(&note).is_ok());
        // Coordinates out of range.
        let far = ClientMsg::WarpPointer { x: MAX_COORD + 1, y: 0 };
        assert_eq!(ClientMsg::decode(&far.encode()), Err(DecodeError::BadValue));
        let item = Item { effect: 0, shadow: 0, frame: 1, pixmap: 1, x: i32::MIN, y: 0, parts: vec![] };
        let u = ClientMsg::Update(Update { items: vec![item], ..Update::default() });
        assert_eq!(ClientMsg::decode(&u.encode()), Err(DecodeError::BadValue));
        // An effect there is not.
        let item = Item { effect: EFFECT_MAXIMIZED + 1, ..Item::default() };
        let u = ClientMsg::Update(Update { items: vec![item], ..Update::default() });
        assert_eq!(ClientMsg::decode(&u.encode()), Err(DecodeError::BadValue));
        // A window word of an odd size, an unknown call, an overlong class name.
        let mut p = ClientMsg::Call { id: 1, hwnd: 2, call: WinCall::Word { index: 0, size: 4 } }.encode();
        *p.last_mut().unwrap() = 3;
        assert_eq!(ClientMsg::decode(&p), Err(DecodeError::BadValue));
        p[10] = 99;
        assert_eq!(ClientMsg::decode(&p), Err(DecodeError::BadValue));
        let long = WindowInfo { class: "c".repeat(MAX_NAME + 1), ..info() };
        let mut w = Writer::new(tag::ANSWER);
        w.u64(1);
        w.u8(tag::REPLY_INFO);
        for v in [0u32; 6] { w.u32(v); }
        for v in [0i32; 4] { w.i32(v); }
        w.u32(0);
        w.bool(false);
        w.text(&long.class);
        w.text("");
        assert_eq!(ClientMsg::decode(&w.0), Err(DecodeError::TooLarge));
        // ... which the encoder cuts instead.
        let a = ClientMsg::Answer { id: 1, reply: WinReply::Info(Box::new(long)) };
        let Ok(ClientMsg::Answer { reply: WinReply::Info(back), .. }) = ClientMsg::decode(&a.encode()) else { panic!() };
        assert_eq!(back.class.len(), MAX_NAME);
        // A packet over the size limit.
        assert_eq!(ClientMsg::decode(&vec![0u8; MAX_MESSAGE + 1]), Err(DecodeError::TooLarge));
    }

    #[test]
    fn long_text_is_cut_at_a_character_boundary() {
        let s = "é".repeat(MAX_TEXT); // two bytes each
        let ClientMsg::Clipboard(back) = ClientMsg::decode(&ClientMsg::Clipboard(s).encode()).unwrap() else {
            panic!()
        };
        assert_eq!(back.len(), MAX_TEXT);
        assert!(back.chars().all(|c| c == 'é'));
    }

    /// ADR-0249: every call about the clipboard, and every answer, comes
    /// back as it was; a kind nobody knows is refused.
    #[test]
    fn the_clipboards_calls_and_answers_round_trip() {
        let mut calls = vec![ClipCall::Open { tid: 1 }, ClipCall::Close { tid: 2 }, ClipCall::Empty { tid: 3 }, ClipCall::Put { tid: 4 },
                             ClipCall::Get { tid: 5, fmt: 1, known: u32::MAX }, ClipCall::List { tid: 6 }, ClipCall::Windows,
                             ClipCall::SetOwner { hwnd: 0x20_1000 }, ClipCall::SetViewer { hwnd: 0 }, ClipCall::Gone { hwnds: vec![1, 2] },
                             ClipCall::Owes { hwnd: 7 }, ClipCall::Tell { hwnd: 8, msg: 0x60, fmt: 0xC001 }, ClipCall::Ended { tid: 9 }];
        let whats = [ClipWhat::Promised, ClipWhat::Painted, ClipWhat::Kept].into_iter().chain(ClipForm::ALL.map(ClipWhat::Data));
        calls.extend(whats.map(|what| ClipCall::Set { tid: 9, fmt: 0xFFFF, flags: 0x8000, what }));
        for c in calls {
            let msg = ClientMsg::Call { id: 1, hwnd: SERVER_ADDRESS, call: WinCall::Clip(c) };
            assert_eq!(ClientMsg::decode(&msg.encode()).unwrap(), msg);
        }
        let format = ClipFormat { fmt: 1, flags: 0x400, serial: 3 };
        let mut replies = vec![ClipReply::Done, ClipReply::None, ClipReply::Busy, ClipReply::Same, ClipReply::Tell { hwnd: 5 },
                               ClipReply::Formats(Vec::new()), ClipReply::Formats(vec![format; MAX_CLIP_FORMATS]), ClipReply::Placed { serial: 1 },
                               ClipReply::Promised { owner: 6 }, ClipReply::Windows { owner: 7, viewer: 8 }];
        replies.extend(ClipForm::ALL.map(|form| ClipReply::Data { form, serial: 2 }));
        for r in replies {
            let msg = ServerMsg::Answered { id: 1, reply: WinReply::Clip(r) };
            assert_eq!(ServerMsg::decode(&msg.encode()).unwrap(), msg);
        }
        let mut bad = ClientMsg::Call { id: 1, hwnd: SERVER_ADDRESS, call: WinCall::Clip(ClipCall::Windows) }.encode();
        *bad.last_mut().unwrap() = 0xFF;
        assert_eq!(ClientMsg::decode(&bad), Err(DecodeError::BadValue));
    }

    #[test]
    fn the_largest_update_fits_in_a_packet() {
        let item = Item { effect: 0, shadow: 0, frame: 1, pixmap: 1, x: 0, y: 0, parts: vec![Area::default(); MAX_PARTS] };
        let u = Update { active: Activation { frame: 1, seq: 1 }, raised: vec![1; MAX_RAISED], lowered: vec![1; MAX_RAISED],
                         items: vec![item.clone(); MAX_ITEMS],
                         damage: vec![(1, Area::default()); MAX_DAMAGE], overlay: Some(item), overlay_takes_input: true, desktop: 1, taskbar: 1, taskbar_strip: 1,
                         taskbar_buttons: vec![(1, Area::default()); MAX_TASKBAR_BUTTONS] };
        assert!(ClientMsg::Update(u).encode().len() <= MAX_MESSAGE);
        let p = ClientMsg::Pointer(Pointer::Image { width: MAX_POINTER_SIDE, height: MAX_POINTER_SIDE, hot_x: 0,
                                                     hot_y: 0, rgba: vec![0; (MAX_POINTER_SIDE * MAX_POINTER_SIDE * 4) as usize] });
        assert!(p.encode().len() <= MAX_MESSAGE);
        assert!(ClientMsg::Clipboard("x".repeat(MAX_TEXT)).encode().len() <= MAX_MESSAGE);
        let i = WindowInfo { class: "c".repeat(MAX_NAME), text: "t".repeat(MAX_TEXT), ..info() };
        assert!(ClientMsg::Answer { id: 1, reply: WinReply::Info(Box::new(i.clone())) }.encode().len() <= MAX_MESSAGE);
        assert!(ServerMsg::Answered { id: 1, reply: WinReply::Info(Box::new(i)) }.encode().len() <= MAX_MESSAGE);
    }

    #[test]
    fn window_lists_are_bounded_and_the_calls_that_wait_long_are_known() {
        let many: Vec<u32> = (0..MAX_HANDLES as u32 + 10).collect();
        let a = ClientMsg::Answer { id: 1, reply: WinReply::Handles(many) };
        let p = a.encode();
        assert!(p.len() <= MAX_MESSAGE);
        let Ok(ClientMsg::Answer { reply: WinReply::Handles(back), .. }) = ClientMsg::decode(&p) else { panic!() };
        assert_eq!(back.len(), MAX_HANDLES, "cut to the limit");
        // A count beyond the limit is refused.
        let mut p = ClientMsg::Answer { id: 1, reply: WinReply::Handles(vec![]) }.encode();
        let n = p.len();
        p[n - 2..].copy_from_slice(&((MAX_HANDLES + 1) as u16).to_le_bytes());
        assert!(ClientMsg::decode(&p).is_err());
        assert_eq!(handle_slot_of(slot_address(3)), Some(3));
        use crate::loader::constants::{SWP_MINIMIZE, SWP_MOVE};
        let pos = |fl| WinCall::SetPos { behind: 0, x: 0, y: 0, cx: 0, cy: 0, fl };
        assert!(pos(SWP_MOVE).expires() && !pos(SWP_MINIMIZE).expires());
        assert!(!WinCall::Send { msg: 0, mp1: 0, mp2: 0 }.expires() && WinCall::Children.expires());
    }

    fn entry() -> SwitchEntry {
        SwitchEntry { handle: 1, hwnd: 2, hwnd_icon: 3, hprog: 4, process: 5, session: 6, visibility: 7, jump: 8,
                      prog_type: 9, title: "Programm B — 日本".into() }
    }

    #[test]
    fn the_whole_switch_list_fits_in_a_message() {
        let e = SwitchEntry { title: "t".repeat(MAX_NAME + 10), ..entry() };
        let r = ServerMsg::Answered { id: 1, reply: WinReply::Switches(vec![e; MAX_SWITCHES + 3]) };
        let p = r.encode();
        assert!(p.len() <= MAX_MESSAGE);
        let Ok(ServerMsg::Answered { reply: WinReply::Switches(back), .. }) = ServerMsg::decode(&p) else { panic!() };
        assert_eq!(back.len(), MAX_SWITCHES);
        assert_eq!(back[0].title.len(), MAX_NAME, "titles cut");
    }

    fn handle_slot_of(h: u32) -> Option<u32> {
        crate::loader::pm_types::handle_slot(h)
    }

    /// A system colour change carries at most the table's entries; the
    /// session's table exactly them (ADR-0154).
    #[test]
    fn system_colours_are_bounded() {
        let many = ClientMsg::SysColors { options: 0, pairs: vec![(1, 2); SYS_COLORS + 5] };
        let ClientMsg::SysColors { pairs, .. } = ClientMsg::decode(&many.encode()).unwrap() else { panic!() };
        assert_eq!(pairs.len(), SYS_COLORS, "cut to the table's size");
        let mut short = ServerMsg::SysColors { options: 0, colors: vec![0; SYS_COLORS] }.encode();
        let n = short.len();
        short[6] = (SYS_COLORS - 1) as u8; // the count, after the tag and the options
        short.truncate(n - 4);
        assert_eq!(ServerMsg::decode(&short), Err(DecodeError::BadValue), "a table with an entry missing");
    }

    #[test]
    fn wheel_steps_are_bounded() {
        let too_many = ServerMsg::Input { token: 1, input: Input::Wheel { x: 0, y: 0, steps: MAX_WHEEL_STEPS + 1, h_steps: 0, touch: false } }.encode();
        assert_eq!(ServerMsg::decode(&too_many), Err(DecodeError::BadValue));
        let ok = ServerMsg::Input { token: 1, input: Input::Wheel { x: 0, y: 0, steps: -MAX_WHEEL_STEPS, h_steps: MAX_WHEEL_STEPS, touch: true } }.encode();
        assert!(ServerMsg::decode(&ok).is_ok());
    }

    #[test]
    fn drops_are_bounded() {
        // The largest drop fits a packet.
        let big = ServerMsg::Input { token: 1, input: Input::Drop {
            x: 0, y: 0, paths: vec!["p".repeat(MAX_DROP_PATH); MAX_DROP_FILES] } }.encode();
        assert!(big.len() <= MAX_MESSAGE);
        let Ok(ServerMsg::Input { input: Input::Drop { paths, .. }, .. }) = ServerMsg::decode(&big) else { panic!() };
        assert_eq!(paths.len(), MAX_DROP_FILES);
        // A count over the limit, as a hostile server might send it.
        let one = ServerMsg::Input { token: 1, input: Input::Drop { x: 0, y: 0, paths: vec!["a".into()] } }.encode();
        let count_at = one.len() - 1 - 4 - 2;
        let mut bad = one.clone();
        bad[count_at..count_at + 2].copy_from_slice(&((MAX_DROP_FILES + 1) as u16).to_le_bytes());
        assert_eq!(ServerMsg::decode(&bad), Err(DecodeError::TooMany));
        // A path over the limit.
        let mut long = one.clone();
        long[count_at + 2..count_at + 6].copy_from_slice(&((MAX_DROP_PATH + 1) as u32).to_le_bytes());
        assert_eq!(ServerMsg::decode(&long), Err(DecodeError::TooLarge));
    }
}
