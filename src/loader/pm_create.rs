// SPDX-License-Identifier: GPL-3.0-or-later
//! Making windows: `WinRegisterClass`, `WinCreateStdWindow` and
//! `WinCreateWindow`, the built-in classes' atoms, and the bounds of a
//! window's place.

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_startapp::{SAF_BACKGROUND, SAF_MAXIMIZED, SAF_MINIMIZED, START_INVISIBLE, StartOptions};
use super::pm_structs::CreateStruct;
use super::pm_types::{MenuItem, WindowManager};
use super::ApiResult;

/// Bound guest-supplied window geometry `(x, y, cx, cy)` to
/// ±`MAX_WINDOW_COORD` (sizes to `0..=MAX_WINDOW_COORD`), so the arithmetic
/// on it elsewhere — hit tests, layout, the compositor — cannot overflow.
pub(super) fn bound_window_geometry(x: i32, y: i32, cx: i32, cy: i32) -> (i32, i32, i32, i32) {
    let pos = |v: i32| v.clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
    let size = |v: i32| v.clamp(0, MAX_WINDOW_COORD);
    (pos(x), pos(y), size(cx), size(cy))
}

/// The high word of an integer atom given where a name goes.
const MAKEINTATOM: u32 = 0xFFFF_0000;

/// What the name of a class PM does not have begins with.
pub(super) const UNKNOWN_CLASS: &str = "WC_ATOM_";

/// Resolve a WinCreateWindow `pszClass` argument.
///
/// OS/2 PM encodes built-in class atoms as `MAKEINTATOM(n) = 0xFFFF0000 | n`.
/// If `ptr` carries the `0xFFFF` high word (or is a small bare atom < 0x10000),
/// we map it to the canonical class-name string.  Otherwise `string` contains
/// the already-read guest class-name string.
pub(super) fn resolve_class_atom(ptr: u32, string: String) -> String {
    match ptr {
        WC_FRAME_ATOM      => "WC_FRAME".to_string(),
        WC_COMBOBOX_ATOM   => "WC_COMBOBOX".to_string(),
        WC_BUTTON_ATOM     => "WC_BUTTON".to_string(),
        WC_MENU_ATOM       => "WC_MENU".to_string(),
        WC_STATIC_ATOM     => "WC_STATIC".to_string(),
        WC_ENTRYFIELD_ATOM => "WC_ENTRYFIELD".to_string(),
        WC_LISTBOX_ATOM    => "WC_LISTBOX".to_string(),
        WC_SCROLLBAR_ATOM  => "WC_SCROLLBAR".to_string(),
        WC_TITLEBAR_ATOM   => "WC_TITLEBAR".to_string(),
        WC_MLE_ATOM        => "WC_MLE".to_string(),
        WC_SPINBUTTON_ATOM => "WC_SPINBUTTON".to_string(),
        WC_CONTAINER_ATOM  => "WC_CONTAINER".to_string(),
        WC_NOTEBOOK_ATOM   => "WC_NOTEBOOK".to_string(),
        WC_SLIDER_ATOM     => "WC_SLIDER".to_string(),
        WC_CIRCULARSLIDER_ATOM => "WC_CIRCULARSLIDER".to_string(),
        WC_VALUESET_ATOM   => "WC_VALUESET".to_string(),
        n if (n & 0xFFFF_0000) == 0xFFFF_0000
                           => format!("{UNKNOWN_CLASS}0x{:04X}", n & 0xFFFF),
        n if n < 0x10000   => format!("{UNKNOWN_CLASS}{n}"),
        // "#nnnnn", the name of the same atom.
        _ => match super::pm_query::class_atom_of_name(&string) {
            Some(atom) => resolve_class_atom(MAKEINTATOM | atom, String::new()),
            None => string,
        },
    }
}

/// The arguments of WinCreateStdWindow.
pub(super) struct StdWindowArgs {
    pub(super) parent: u32,
    pub(super) style: u32,
    pub(super) pfc_flags_ptr: GuestPtr,
    pub(super) psz_class_name_ptr: GuestPtr,
    pub(super) psz_title_ptr: GuestPtr,
    pub(super) client_style: u32,
    pub(super) hmod: u32,
    pub(super) id_resources: u32,
    pub(super) phwnd_client_ptr: GuestPtr,
}

/// The arguments of WinCreateWindow.
pub(super) struct CreateWindowArgs {
    pub(super) hwnd_parent: u32,
    pub(super) class_ptr: GuestPtr,
    pub(super) name_ptr: GuestPtr,
    pub(super) fl_style: u32,
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) cx: i32,
    pub(super) cy: i32,
    pub(super) hwnd_owner: u32,
    pub(super) insert_behind: u32,
    pub(super) id: u32,
    pub(super) ctl_ptr: GuestPtr,
    pub(super) pres_ptr: GuestPtr,
}

/// What WinCreateStdWindow makes its frame from, read and loaded before the
/// window manager is locked.
struct StdFrame {
    /// The client's class; `None`: no client.
    client_class: Option<String>,
    /// The client's items when it is a menu.
    client_items: Option<Vec<MenuItem>>,
    title: String,
    /// `flCreateFlags` (`FCF_*`).
    flags: u32,
    /// `FCF_MENU`: the items of the menu bar.
    menu_items: Option<Vec<MenuItem>>,
    /// `FCF_ACCELTABLE`: the accelerator table.
    accel: Option<u32>,
    /// `FCF_ICON`: the icon, set once the frame exists.
    icon: Option<u32>,
    /// `FCF_TASKLIST`: the switch-list title, in the thread's codepage and
    /// decoded.
    tasklist_title: Option<(Vec<u8>, String)>,
    /// The thread's codepage.
    codepage: u32,
}

/// The windows WinCreateStdWindow made.
struct MadeStdWindow {
    frame: u32,
    /// 0: none.
    client: u32,
    /// The client's window procedure; 0: none of the program's.
    client_proc: u32,
    /// WinStartApp's options, which the first frame takes (pm_startapp.rs).
    start: Option<StartOptions>,
}

impl WindowManager {
    /// Set up a new standard frame: its place, identity, style and title.
    /// "Created with zero width and depth and positioned at the bottom left",
    /// or with `FCF_SHELLPOSITION` at the default place (a cascade from the
    /// desktop's top-left corner, so that successive windows do not stack
    /// exactly on top of each other), or where WinStartApp said. (One still
    /// without a size when the program waits for messages:
    /// `place_unplaced`, pm_place.rs.)
    fn init_std_frame(&mut self, h_frame: u32, args: &StdWindowArgs, frame: &StdFrame, start: Option<&StartOptions>) {
        // The frames made before (one without a client is not counted).
        let before = self.frame_to_client.len().saturating_sub(1);
        let place = match start.and_then(|s| s.swp) {
            Some((_, x, y, cx, cy)) if cx > 0 && cy > 0 => (x, y, cx, cy),
            _ if frame.flags & FCF_SHELLPOSITION != 0 => {
                let (cx, cy) = (FRAME_DEFAULT_CX, FRAME_DEFAULT_CY);
                let (x, y) = default_frame_pos(before, cx, cy, self.work_area());
                (x, y, cx, cy)
            }
            _ => {
                self.made_without_place(h_frame, before);
                (0, 0, 0, 0)
            }
        };
        let Some(win) = self.get_window_mut(h_frame) else { return };
        (win.x, win.y, win.cx, win.cy) = place;
        win.frame_flags = frame.flags;
        // ulFrameId: the frame window's identifier, as well as its
        // resources' (PM Reference).
        win.id = args.id_resources & 0xFFFF;
        // The frame's FS_* border style follows its flags, as
        // WM_UPDATEFRAME reads it back (pm_frame.rs). "These two styles are
        // ignored if they are specified."
        win.style = args.style & !(WS_MINIMIZED | WS_MAXIMIZED) | super::pm_frame::border_style(frame.flags);
        win.visible = args.style & WS_VISIBLE != 0;
        win.text = frame.title.clone();
    }

    /// Set up a standard frame's client, its frame control FID_CLIENT. It
    /// takes flClientStyle, and is visible also without WS_VISIBLE there:
    /// most programs give 0 and draw in it all the same (unverified; the PM
    /// Guide's samples pass WS_VISIBLE to "make client window visible").
    fn init_std_client(&mut self, h_client: u32, client_style: u32, class_name: &str) {
        let class_style = self.class_window_style(class_name);
        let Some(win) = self.get_window_mut(h_client) else { return };
        win.id = FID_CLIENT;
        win.style = client_style | class_style | WS_VISIBLE;
        win.visible = true;
    }

    /// Give a new standard frame its menu bar, with `items`.
    fn add_std_menu(&mut self, h_frame: u32, items: Vec<MenuItem>) {
        let h_menu = self.create_window("#Menu".to_string(), h_frame, 0);
        if let Some(win) = self.get_window_mut(h_menu) {
            win.menu_items = items;
            win.id = FID_MENU;
            win.owner = h_frame;
        }
        if let Some(win) = self.get_window_mut(h_frame) { win.menu_hwnd = h_menu; }
    }
}

impl super::Loader {
    /// WinRegisterClass: a class of the program's, with its window procedure.
    pub(super) fn win_register_class(&self, vcpu_id: u32, psz_class_name_ptr: GuestPtr, pfn_wp: u32, style: u32,
                          cb_window_data: u32) -> ApiResult {
        let name = self.string_at(psz_class_name_ptr);
        debug!("  [VCPU {}] WinRegisterClass: name='{}', pfn_wp=0x{:08X}", vcpu_id, name, pfn_wp);
        // A class name is an atom's (NULL and unreadable ones read as "");
        // one of PM's own classes is not the program's to register.
        if name.is_empty() || name.len() > super::pm_atom::MAX_ATOM_NAME || WindowManager::is_builtin_class(&name)
            || super::pm_query::class_atom_of_name(&name).is_some() {
            return self.pm_fail(vcpu_id, PMERR_INVALID_ATOM_NAME);
        }
        if !self.pm_check_flags(vcpu_id, style, super::pm_flags::CLASS_STYLES) { return ApiResult::Normal(0); }
        if cb_window_data > super::pm_words::MAX_CLASS_WINDOW_DATA {
            return self.pm_fail(vcpu_id, PMERR_PARAMETER_OUT_OF_RANGE);
        }
        // Without a procedure: the language support one (pm_language.rs).
        let proc = if pfn_wp == 0 { self.builtin_window_proc() } else { pfn_wp };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.register_class(name.clone(), proc, style);
        if pfn_wp == 0 { wm.set_class_without_procedure(&name); }
        wm.set_class_window_data(&name, cb_window_data);
        ApiResult::Normal(1) // TRUE
    }

    /// WinCreateStdWindow: a frame with its controls and its client; the
    /// client gets WM_CREATE before the call returns.
    pub(super) fn win_create_std_window(&self, vcpu_id: u32, args: StdWindowArgs) -> ApiResult {
        // A parent that is no window (PMERR_INVALID_HWND), as
        // WinCreateWindow refuses one; NULL taken as before (round
        // three's PMWIN table).
        // check only: keeps the error order; the parent is checked again
        // under the lock the frame is made under (make_std_window).
        if !self.pm_check_hwnd(vcpu_id, args.parent, true) { return ApiResult::Normal(0); }
        // The client's handle goes there: checked before anything is
        // made (ADR-0193 rule 6).
        if !args.phwnd_client_ptr.is_null() && !self.output_ok_at(args.phwnd_client_ptr, 4) {
            return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
        }
        if !self.pm_check_flags(vcpu_id, args.style, super::pm_flags::WINDOW_STYLES) { return ApiResult::Normal(0); }
        // The standard flags "if any Frame Window is created with no Control
        // Data".
        let flags = if args.pfc_flags_ptr.is_null() { Some(FCF_STANDARD) } else { self.read_at::<u32>(args.pfc_flags_ptr) };
        let Some(flags) = flags else { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS) };
        if !self.pm_check_flags(vcpu_id, flags, super::pm_flags::FRAME_FLAGS) { return ApiResult::Normal(0); }
        // NULL and a zero-length name: no client.
        let none = args.psz_class_name_ptr.is_null()
            || self.cstr_at(args.psz_class_name_ptr, super::pm_atom::MAX_ATOM_NAME).is_some_and(|n| n.is_empty());
        if !none && let Err(e) = self.check_class(args.psz_class_name_ptr) { return self.pm_fail(vcpu_id, e); }
        let mut frame = self.read_std_frame(vcpu_id, &args, flags, !none);
        debug!("  [VCPU {}] WinCreateStdWindow: client class={:?}, title='{}', parent=0x{:08X}, style=0x{:08X}, fcf=0x{:08X}",
               vcpu_id, frame.client_class, frame.title, args.parent, args.style, frame.flags);
        let Some(made) = self.make_std_window(vcpu_id, &args, &mut frame) else { return ApiResult::Normal(0) };

        if let Some(hptr) = frame.icon { self.frame_icon_message(made.frame, WM_SETICON, hptr); }
        if let Some(start) = &made.start { self.apply_start_options(vcpu_id, made.frame, start); }
        if !args.phwnd_client_ptr.is_null() {
            // best effort: checked before anything was made.
            let _ = self.write_at::<u32>(args.phwnd_client_ptr, made.client);
        }
        // The user's kept background choices (ADR-0208).
        self.apply_user_presparams_on_create(made.frame);
        // A client of a built-in class, without control data.
        if let Some(class) = frame.client_class.as_deref().filter(|_| made.client_proc == 0) {
            self.init_new_control(made.client, class, GuestPtr::narrow(0));
        }

        if made.client_proc != 0 { return self.create_std_client(vcpu_id, &args, made); }
        ApiResult::Normal(made.frame)
    }

    /// Whether there is the class at `class`: one the program registered, or
    /// one of PM's by its atom or its name "#nnnnn".
    fn check_class(&self, class: GuestPtr) -> Result<(), u32> {
        let builtin = |atom: u32| if resolve_class_atom(atom, String::new()).starts_with(UNKNOWN_CLASS) { Err(PMERR_INVALID_INTEGER_ATOM) } else { Ok(()) };
        // (An atom without its high word, too, for robustness.)
        if let Some(atom) = self.low_of(class).filter(|a| a >> 16 == u32::from(u16::MAX) || a >> 16 == 0) { return builtin(atom); }
        self.cstr_at(class, super::pm_atom::MAX_ATOM_NAME).filter(|n| !n.is_empty()).ok_or(PMERR_INVALID_ATOM_NAME)?;
        let name = self.string_at(class);
        if let Some(atom) = super::pm_query::class_atom_of_name(&name) { return builtin(MAKEINTATOM | atom); }
        if self.shared.window_mgr.lock_or_recover().get_class(&name).is_some() { Ok(()) } else { Err(PMERR_ATOM_NAME_NOT_FOUND) }
    }

    /// Read WinCreateStdWindow's strings and flags, and load the resources
    /// its `FCF_*` flags ask for: all have the id `idResources`, and a
    /// missing one simply leaves the frame without it. `client`: it is to
    /// have one.
    fn read_std_frame(&self, vcpu_id: u32, args: &StdWindowArgs, flags: u32, client: bool) -> StdFrame {
        let codepage = self.thread_codepage(vcpu_id);
        let (client_class, client_items) = client.then(|| self.new_window_class(args.psz_class_name_ptr, GuestPtr::narrow(0))).unzip();
        let title = if args.psz_title_ptr.is_null() { String::new() } else { self.string_cp_at(args.psz_title_ptr, codepage) };
        let asks = |flag: u32| flags & flag != 0;
        let (hmod, id) = (args.hmod, args.id_resources);
        let menu_items = if asks(FCF_MENU) { self.load_menu_resource(hmod, id, vcpu_id) } else { None };
        let accel = if asks(FCF_ACCELTABLE) { self.load_accel_table(hmod, id) } else { None };
        let icon = if asks(FCF_ICON) { self.load_frame_icon(hmod, id) } else { None };
        // Without a title, the Window List has the program's file name.
        let tasklist_title = asks(FCF_TASKLIST).then(|| {
            let text = if title.is_empty() {
                let exe = self.shared.exe_name.lock_or_recover();
                exe.rsplit(['\\', '/']).next().unwrap_or_default().to_string()
            } else { title.clone() };
            (super::codepage::cp_encode(&text, codepage), text)
        });
        StdFrame { client_class, client_items: client_items.flatten(), title, flags, menu_items, accel, icon, tasklist_title, codepage }
    }

    /// Make the frame, its controls and its client, laid out, on top and
    /// with the focus, under one lock of the window manager; `None`, with
    /// `PMERR_INVALID_HWND`, when another thread destroyed its parent
    /// meanwhile.
    fn make_std_window(&self, vcpu_id: u32, args: &StdWindowArgs, frame: &mut StdFrame) -> Option<MadeStdWindow> {
        let Some(mut wm) = self.checked_hwnd(vcpu_id, args.parent, true) else {
            self.free_unused_resources(frame.accel, frame.icon);
            return None;
        };
        let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
        // "The window of class WC_FRAME": the frame control, Warpine's
        // (subclassing gives it a procedure: pm_window.rs).
        let h_frame = wm.create_window(super::pm_frame::FRAME_CLASS.to_string(), args.parent, hmq);
        let start = wm.start_options.take();
        let h_client = match &frame.client_class {
            Some(class) => {
                let h = wm.create_window(class.clone(), h_frame, hmq);
                wm.frame_to_client.insert(h_frame, h);
                h
            }
            None => 0,
        };
        wm.init_std_frame(h_frame, args, frame, start.as_ref());
        if let Some(class) = &frame.client_class { wm.init_std_client(h_client, args.client_style, class); }
        if let Some(w) = wm.get_window_mut(h_client) { w.menu_items = frame.client_items.take().unwrap_or_default(); }
        if let Some(items) = frame.menu_items.take() { wm.add_std_menu(h_frame, items); }
        if let Some(haccel) = frame.accel { wm.set_window_accel(h_frame, haccel); }
        wm.keep_frame_resources(h_frame, frame.accel, frame.icon);
        // FCF_VERTSCROLL / FCF_HORZSCROLL (pm_frame.rs).
        Self::add_frame_scroll_bars(&mut wm, h_frame, frame.flags, hmq);
        // The title bar, system menu and min / max controls (ADR-0142).
        Self::add_frame_title_controls(&mut wm, h_frame, frame.flags, hmq);
        // Client fills the frame below the title bar and menu bar.
        wm.layout_frame(h_frame);
        // VDR-B1/E1: register in Z-order stack (top-most) and set focus.
        wm.z_push_top(h_frame);
        let asked = start.as_ref().map_or(0, |s| s.options);
        let hidden = asked & START_INVISIBLE != 0;
        if hidden && let Some(w) = wm.get_window_mut(h_frame) { w.visible = false; }
        // One that is not to be seen becomes active when it is shown.
        let background = hidden || asked & SAF_BACKGROUND != 0 || args.style & WS_VISIBLE == 0;
        if !background { wm.put_active(h_frame); }
        else if !hidden && asked & SAF_BACKGROUND == 0 { wm.frame_unseen(h_frame); }
        // FCF_TASKLIST: a switch-list entry with the frame's title
        // (WinStartApp's, if it gave one), removed with the frame
        // (pm_switch.rs). A full list leaves the frame without one.
        if let Some((mut bytes, mut text)) = frame.tasklist_title.take() {
            if let Some(given) = start.as_ref().and_then(|s| s.title.clone()) {
                text = super::codepage::cp_decode(&given, frame.codepage);
                bytes = given;
            }
            wm.add_frame_switch(h_frame, bytes, text);
        }
        // The frame is composited once it has a surface.
        wm.frame_surface(h_frame);
        wm.fill_bars_corner(h_frame);
        // The new client is invalid: it paints on creation, the frame having
        // it erase its background first.
        wm.invalidate(h_client, None, false);
        wm.queue_erase_background(h_client);
        let client_proc = wm.get_window(h_client).map(|w| w.pfn_wp).unwrap_or(0);
        Some(MadeStdWindow { frame: h_frame, client: h_client, client_proc, start })
    }

    /// What WinStartApp asked of the program's first frame, once it is made:
    /// its icon, over FCF_ICON's (round seven P6), and its state.
    fn apply_start_options(&self, vcpu_id: u32, h_frame: u32, start: &StartOptions) {
        if let Some(hptr) = start.icon.as_deref().and_then(|i| self.start_icon(vcpu_id, i)) {
            self.frame_icon_message(h_frame, WM_SETICON, hptr);
        }
        // SAF_MAXIMIZED / SAF_MINIMIZED (maximized wins).
        let command = if start.options & SAF_MAXIMIZED != 0 { SC_MAXIMIZE }
                      else if start.options & SAF_MINIMIZED != 0 { SC_MINIMIZE }
                      else { return };
        self.post_to_window(h_frame, WM_SYSCOMMAND, command, 0);
    }

    /// WM_CREATE to a standard window's client, before h_frame is returned
    /// to the guest. This mirrors real OS/2 PM behaviour: controls and
    /// timers set up in WM_CREATE are ready before WinCreateStdWindow
    /// returns. Its TRUE fails the call: the frame is destroyed and
    /// NULLHANDLE returned (PM Reference, WM_CREATE; round twelve P1, it was
    /// ignored).
    fn create_std_client(&self, vcpu_id: u32, args: &StdWindowArgs, made: MadeStdWindow) -> ApiResult {
        let MadeStdWindow { frame: h_frame, client: h_client, client_proc, start } = made;
        debug!("  [VCPU {}] WinCreateStdWindow: dispatching WM_CREATE to pfn_wp=0x{:08X}", vcpu_id, client_proc);
        // The client as made: its class, its style and place in the frame,
        // owned by it, FID_CLIENT; no text, control data or presentation
        // parameters (Warpine's reading).
        let (class_low, class_wide) = self.split_pointer(args.psz_class_name_ptr);
        let create = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.start_given = start.map(|s| (h_frame, s));
            let w = wm.get_window(h_client);
            CreateStruct {
                id: FID_CLIENT, insert_behind: HWND_TOP, owner: h_frame, parent: h_frame,
                cy: w.map_or(0, |w| w.cy), cx: w.map_or(0, |w| w.cx), y: w.map_or(0, |w| w.y), x: w.map_or(0, |w| w.x),
                style: args.client_style, class: class_low, class_wide, ..Default::default()
            }
        };
        ApiResult::WmCreateCallback {
            wnd_proc: client_proc,
            hwnd: h_client,
            h_frame,
            ctl_data: 0,
            veto: true,
            create,
            client_out: args.phwnd_client_ptr,
        }
    }

    /// WinCreateWindow: a window of a built-in class, or of one of the
    /// program's, which gets WM_CREATE before the call returns.
    pub(super) fn win_create_window(&self, vcpu_id: u32, args: CreateWindowArgs) -> ApiResult {
        let CreateWindowArgs {
            hwnd_parent, class_ptr, name_ptr, fl_style, x, y, cx, cy, hwnd_owner, insert_behind,
            id, ctl_ptr, pres_ptr,
        } = args;
        // The class and the text where the program has them
        // (ADR-0213 stage 5a): an atom is a value below 4 GB.
        let (psz_class, class_wide) = self.split_pointer(class_ptr);
        let (psz_name, text_wide) = self.split_pointer(name_ptr);
        // The control data and the presentation parameters where
        // the program has them (round twenty-nine): a built-in
        // class reads them there, a program's class gets them
        // back whole in WM_CREATE.
        let (p_ctl_data, ctl_data_wide) = self.split_pointer(ctl_ptr);
        let (p_pres_params, pres_params_wide) = self.split_pointer(pres_ptr);
        // check only: keeps the error order; both are checked again
        // under the lock the window is made under (below).
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, false)
            || !self.pm_check_hwnd(vcpu_id, hwnd_owner, true) { // check only: as above
            return ApiResult::Normal(0);
        }
        // A window belongs to its thread's message queue: a thread
        // without one gets PMERR_NO_MSG_QUEUE (PM Reference).
        if !self.shared.window_mgr.lock_or_recover().tid_to_hmq.contains_key(&vcpu_id) {
            self.pm_error(vcpu_id, PMERR_NO_MSG_QUEUE);
            return ApiResult::Normal(0);
        }
        if !self.pm_check_flags(vcpu_id, fl_style, super::pm_flags::WINDOW_STYLES) { return ApiResult::Normal(0); }
        // "A 4-byte value outside the range -32 768 to +32 767 cannot be
        // converted to a SHORT". An id of -1, which programs give what needs
        // none, is the USHORT 0xFFFF (Warpine's reading).
        let is_short = |v: i32| i16::try_from(v).is_ok();
        let id = if id == u32::MAX { u32::from(u16::MAX) } else { id };
        if ![x, y, cx, cy].into_iter().all(is_short) || id > u32::from(u16::MAX) {
            return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
        }
        let asked_size = (cx, cy);
        let (x, y, cx, cy) = bound_window_geometry(x, y, cx, cy);
        // (Its page has no error of its own for the class.)
        if self.check_class(class_ptr).is_err() { return self.pm_fail(vcpu_id, PMERR_INVALID_PARM); }

        let (class_name, menu_items) = self.new_window_class(class_ptr, ctl_ptr);
        // A frame's control data names its controls.
        let frame_controls = if class_name == super::pm_frame::FRAME_CLASS && !ctl_ptr.is_null() {
            match self.read_frame_controls(ctl_ptr) {
                Ok(c) => Some(c),
                Err(PMERR_INVALID_FLAG) => return self.pm_fail(vcpu_id, PMERR_INVALID_FLAG),
                Err(_) => return self.pm_fail(vcpu_id, PMERR_INVALID_PARM),
            }
        } else { None };
        let text = if !name_ptr.is_null() { self.control_text_at(&class_name, fl_style, name_ptr, self.thread_codepage(vcpu_id)) } else { String::new() };
        debug!("  [VCPU {}] WinCreateWindow class='{}' text='{}' parent={} ({},{}) {}x{} id={} style=0x{:08X}",
               vcpu_id, class_name, text, hwnd_parent, x, y, cx, cy, id, fl_style);

        let hwnd = {
            // Another thread may have destroyed them meanwhile.
            let Some(mut wm) = self.checked_hwnds(vcpu_id, &[(hwnd_parent, false), (hwnd_owner, true)]) else {
                return ApiResult::Normal(0);
            };
            // "HWND_TOP, HWND_BOTTOM, or a child of hwndParent"; NULLHANDLE is
            // the top (unverified: Warpine's own, as before).
            let sibling = |h: u32| wm.get_window(h).is_some_and(|w| w.parent == hwnd_parent
                || matches!((w.parent, hwnd_parent), (0 | HWND_DESKTOP, 0 | HWND_DESKTOP)));
            if !matches!(insert_behind, 0 | HWND_TOP | HWND_BOTTOM) && !sibling(insert_behind) {
                drop(wm);
                return self.pm_fail(vcpu_id, PMERR_INVALID_HWND);
            }
            let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
            let h = wm.create_window(class_name.clone(), hwnd_parent, hmq);
            if insert_behind != 0 { wm.restack_child(h, insert_behind); }
            // CS_CLIPCHILDREN & co. are window styles too (pm_paint_style.rs).
            let class_style = wm.class_window_style(&class_name);
            if let Some(win) = wm.get_window_mut(h) {
                win.text = if class_name == super::pm_controls::CLASS_MLE { super::pm_mle::joined(&text) } else { text };
                win.x = x; win.y = y;
                win.cx = cx; win.cy = cy;
                win.id = id;
                win.owner = hwnd_owner;
                win.style = fl_style | class_style;
                win.visible = fl_style & WS_VISIBLE != 0;
                if let Some(items) = menu_items { win.menu_items = items; }
            }
            h
        };
        // Presentation parameters, before the window first paints;
        // then the user's kept choices for it (ADR-0208).
        self.apply_guest_presparams(hwnd, pres_ptr);
        self.apply_user_presparams_on_create(hwnd);
        self.init_new_control(hwnd, &class_name, ctl_ptr);
        self.fit_new_control(hwnd, asked_size);
        if let Some(c) = frame_controls { self.add_frame_controls(vcpu_id, hwnd, &c, None); }
        {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.stack_new_frame(hwnd, insert_behind);
            wm.made_in_state(hwnd);
        }

        // A visible new window is invalid: it draws itself on creation.
        if fl_style & WS_VISIBLE != 0 {
            self.shared.window_mgr.lock_or_recover().invalidate_window_only(hwnd);
        }
        // A program's class gets WM_CREATE before the call returns,
        // its control data in mp1; TRUE discards the window (PM
        // Reference, WM_CREATE). Built-in classes have no procedure
        // of the program's.
        let pfn_wp = self.shared.window_mgr.lock_or_recover().get_window(hwnd).map_or(0, |w| w.pfn_wp);
        if pfn_wp != 0 {
            // mp2: what it was made with, the program's own
            // pointers (round twelve P1).
            let create = CreateStruct {
                pres_params: p_pres_params, ctl_data: p_ctl_data, id, insert_behind, owner: hwnd_owner,
                cy, cx, y, x, style: fl_style, text: psz_name, class: psz_class, parent: hwnd_parent,
                text_wide, class_wide, pres_params_wide, ctl_data_wide,
            };
            return ApiResult::WmCreateCallback { wnd_proc: pfn_wp, hwnd, h_frame: hwnd, ctl_data: p_ctl_data, veto: true,
                                                 create, client_out: GuestPtr::narrow(0) };
        }
        ApiResult::Normal(hwnd)
    }

    /// WinCreateWindow's class name; and, for a menu, its items.
    fn new_window_class(&self, class_ptr: GuestPtr, ctl_ptr: GuestPtr) -> (String, Option<Vec<MenuItem>>) {
        let (psz_class, class_wide) = self.split_pointer(class_ptr);
        // MAKEINTATOM atoms have high word 0xFFFF; also accept bare
        // small integers (< 0x10000) for robustness.
        // A name in the area has no 32-bit address (`psz_class` 0),
        // and is a string, never an atom.
        let class_name = if class_wide != 0 {
            self.string_at(class_ptr)
        } else if (psz_class & 0xFFFF_0000) == 0xFFFF_0000 || psz_class < 0x10000 {
            resolve_class_atom(psz_class, String::new())
        } else {
            resolve_class_atom(psz_class, self.string_at(class_ptr))
        };
        // A WC_MENU window is a menu like WinCreateMenu's (class
        // "#Menu", which the menu code knows); its pCtlData is the
        // menu template, NULL an empty menu (PM Reference,
        // WinCreateWindow's remarks).
        if class_name == "WC_MENU" {
            ("#Menu".to_string(), Some(self.read_menu_template_at(ctl_ptr)))
        } else {
            (class_name, None)
        }
    }

    /// The state a new window of a built-in class starts with, from its
    /// control data at `ctl_ptr`: each step does nothing for another class.
    fn init_new_control(&self, hwnd: u32, class_name: &str, ctl_ptr: GuestPtr) {
        if class_name == "WC_SCROLLBAR" {
            self.scrollbar_init(hwnd, ctl_ptr);
        }
        // A slider's scales (SLDCDATA), a value set's rows and
        // columns (VSCDATA), a notebook's (empty) pages.
        self.init_slider_or_valueset(hwnd, ctl_ptr);
        // A picture push button's BTNCDATA.hImage.
        self.init_picture_button(hwnd, ctl_ptr);
        // An entry field's limit and selection (ENTRYFDATA).
        self.init_entry_field(hwnd, ctl_ptr);
        // An MLE's format, limit, selection and rectangle (MLECTLDATA).
        self.init_mle_data(hwnd, ctl_ptr);
        self.shared.window_mgr.lock_or_recover().build_notebook(hwnd);
        self.shared.window_mgr.lock_or_recover().build_container(hwnd);
        // The parts of a combination box / spin button.
        self.build_compound_control(hwnd);
        // A spin button's limits and master (SPBCDATA).
        self.init_spin(hwnd, ctl_ptr);
        // The client of a WC_FRAME window (pm_frame.rs); a WC_FRAME
        // on the desktop is composited from the start.
        self.adopt_frame_client(hwnd);
        self.show_created_frame(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::super::pm_win::tests::{TEST_CODEPAGE, call_pmwin, window_with_entry, write_stack};
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::Loader;

    #[test]
    fn test_window_geometry_is_bounded() {
        use super::super::constants::MAX_WINDOW_COORD as M;
        assert_eq!(super::bound_window_geometry(10, -20, 300, 200), (10, -20, 300, 200));
        assert_eq!(super::bound_window_geometry(i32::MAX, i32::MIN, i32::MAX, -5), (M, -M, M, 0));
        // x + cx stays far from overflow.
        let (x, _, cx, _) = super::bound_window_geometry(i32::MAX, 0, i32::MAX, 0);
        assert!(x.checked_add(cx).is_some());
    }

    /// WinCreateStdWindow (908) with FCF_MENU must load the RT_MENU resource
    /// named by idResources, attach it to the frame, and size the client so it
    /// ends below the menu bar. Without the resource the frame has no menu.
    #[test]
    fn test_win_create_std_window_fcf_menu_loads_menu_resource() {
        use super::super::mutex_ext::MutexExt;
        use super::super::constants::{FCF_TITLEBAR, FCF_MENU, FCF_SHELLPOSITION, menu_bar_height, chrome_title_height};
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
            wm.register_class("MenuTest".into(), 0x1234, 0);
        }
        // One-item wrc MENUTEMPLATE ("File", id 100) registered as RT_MENU id 7.
        let base: u32 = 0x5000;
        let data: &[u8] = &[
            0x15, 0x00, 0x00, 0x00, 0x52, 0x03, 0x04, 0x00, 0x01, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x64, 0x00, b'F', b'i', b'l', b'e', 0x00,
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        loader.shared.resource_mgr.lock_or_recover().add(0, crate::lx::header::RT_MENU, 7, base, data.len() as u32);
        // Class name string and flCreateFlags in guest memory.
        let (p_class, p_flags, p_client) = (0x2_6000u32, 0x6100u32, 0x6200u32);
        for (i, &b) in b"MenuTest\0".iter().enumerate() {
            loader.guest_write::<u8>(p_class + i as u32, b).unwrap();
        }
        loader.guest_write::<u32>(p_flags, FCF_TITLEBAR | FCF_MENU | FCF_SHELLPOSITION).unwrap();
        loader.shared.window_mgr.lock_or_recover().register_class("MenuTest".to_string(), 0, 0);

        let create = |id_resources: u32| {
            let mut vcpu = MockVcpu::new();
            let esp: u32 = 0x1000;
            vcpu.regs.rsp = esp as u64;
            write_stack(&loader, esp, &[0, 0, p_flags, p_class, 0, 0, 0, id_resources, p_client]);
            loader.handle_pmwin_call(&mut vcpu, 0, 908);
            loader.guest_read::<u32>(p_client).unwrap()
        };

        // "Created with zero width and depth": the shell gives it no place.
        loader.guest_write::<u32>(p_flags + 4, FCF_TITLEBAR).unwrap();
        {
            let mut vcpu = MockVcpu::new();
            vcpu.regs.rsp = 0x1000;
            write_stack(&loader, 0x1000, &[0, 0, p_flags + 4, p_class, 0, 0, 0, 0, p_client]);
            loader.handle_pmwin_call(&mut vcpu, 0, 908);
            let client = loader.guest_read::<u32>(p_client).unwrap();
            let wm = loader.shared.window_mgr.lock_or_recover();
            for h in [wm.client_to_frame(client), client] {
                let w = wm.get_window(h).unwrap();
                assert_eq!((w.x, w.y, w.cx, w.cy), (0, 0, 0, 0), "without FCF_SHELLPOSITION");
            }
        }
        let client = create(7);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.client_to_frame(client);
            let menu_hwnd = wm.get_window(frame).unwrap().menu_hwnd;
            assert_ne!(menu_hwnd, 0, "FCF_MENU must attach a menu");
            let menu = wm.get_window(menu_hwnd).unwrap();
            assert_eq!(wm.find_child_by_id(frame, super::super::constants::FID_MENU), Some(menu_hwnd));
            assert_eq!(wm.find_child_by_id(frame, super::super::constants::FID_CLIENT), Some(client),
                       "the client is the frame control FID_CLIENT");
            assert_eq!(menu.menu_items.len(), 1);
            assert_eq!(menu.menu_items[0].text, "File");
            assert_eq!(wm.get_window(client).unwrap().cy,
                       480 - chrome_title_height() - menu_bar_height() as i32);
            assert_eq!(menu.y, wm.get_window(client).unwrap().cy);
        }

        // idResources with no RT_MENU resource: no menu, client only loses the title bar.
        let client = create(99);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let frame = wm.client_to_frame(client);
        assert_eq!(wm.get_window(frame).unwrap().menu_hwnd, 0);
        assert_eq!(wm.get_window(client).unwrap().cy, 480 - chrome_title_height());
    }

    /// The first frame of a program may have no client: there is none
    /// before it to be placed after.
    #[test]
    fn the_first_frame_without_a_client_has_its_place() {
        use super::super::constants::{FCF_SHELLPOSITION, FCF_TITLEBAR, HWND_DESKTOP};
        for flags in [FCF_SHELLPOSITION, FCF_TITLEBAR] {
            let loader = Loader::new_mock();
            {
                let mut wm = loader.shared.window_mgr.lock_or_recover();
                let hmq = wm.create_mq(TEST_CODEPAGE);
                wm.tid_to_hmq.insert(0, hmq);
            }
            let p_flags: u32 = 0x6100;
            loader.guest_write::<u32>(p_flags, flags).unwrap();
            let frame = call_pmwin(&loader, &mut MockVcpu::new(), 908, &[HWND_DESKTOP, 0, p_flags, 0, 0, 0, 0, 0, 0]);
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.get_window(frame).expect("a frame").cx != 0, flags == FCF_SHELLPOSITION);
        }
    }

    /// WinCreateWindow(WC_MENU) makes a menu ("#Menu") from the template
    /// its pCtlData points to, keeping the id it is given; NULL makes an
    /// empty one (PM Reference, WinCreateWindow's remarks).
    #[test]
    fn win_create_window_wc_menu_reads_its_template() {
        use crate::loader::constants::{MIS_TEXT, WC_MENU_ATOM, HWND_TOP, FID_MENU};
        let loader = Loader::new_mock();
        let (frame, _, _, _) = window_with_entry(&loader);
        let mut t = Vec::new();
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(&[0x52, 0x03, 10, 0]);
        t.extend_from_slice(&2u16.to_le_bytes());
        for (id, text) in [(100u16, "~File\0"), (101, "~Edit\0")] {
            t.extend_from_slice(&[MIS_TEXT as u8, 0, 0, 0]);
            t.extend_from_slice(&id.to_le_bytes());
            t.extend_from_slice(text.as_bytes());
        }
        let cb = t.len() as u32;
        t[..4].copy_from_slice(&cb.to_le_bytes());
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(cb).unwrap();
        loader.guest_write_bytes(base, &t).unwrap();
        let mut vcpu = MockVcpu::new();
        let create = |vcpu: &mut MockVcpu, id: u32, ctl: u32| call_pmwin(&loader, vcpu, 909,
            &[frame, WC_MENU_ATOM, 0, 0, 0, 0, 0, 0, frame, HWND_TOP, id, ctl, 0]);
        let menu = create(&mut vcpu, FID_MENU, base);
        let empty = create(&mut vcpu, 200, 0);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let w = wm.get_window(menu).unwrap();
        assert_eq!(w.class_name, "#Menu");
        assert_eq!(w.id, FID_MENU);
        assert_eq!(w.menu_items.iter().map(|i| i.text.as_str()).collect::<Vec<_>>(), ["~File", "~Edit"]);
        let e = wm.get_window(empty).unwrap();
        assert_eq!((e.class_name.as_str(), e.id, e.menu_items.len()), ("#Menu", 200, 0));
    }

    /// Frames created without an explicit position cascade from the desktop's
    /// top-left corner and always stay on the desktop.
    #[test]
    fn test_default_frame_pos_cascades_and_stays_on_desktop() {
        use super::super::constants::{default_frame_pos, FRAME_CASCADE_ORIGIN as O,
                                      FRAME_CASCADE_STEP as STEP, FRAME_CASCADE_SLOTS};
        let desk = (0, 0, 1024, 768);
        // First frame: inset from the top-left corner (OS/2 y is from the bottom).
        assert_eq!(default_frame_pos(0, 640, 480, desk), (O, 768 - 480 - O));
        assert_eq!(default_frame_pos(1, 640, 480, desk), (O + STEP, 768 - 480 - O - STEP));
        // The cascade wraps round.
        assert_eq!(default_frame_pos(FRAME_CASCADE_SLOTS as usize, 640, 480, desk),
                   default_frame_pos(0, 640, 480, desk));
        // A frame as large as (or larger than) the desktop is pinned to the origin.
        assert_eq!(default_frame_pos(3, 1024, 768, desk), (0, 0));
        assert_eq!(default_frame_pos(3, 2000, 2000, desk), (0, 0));
        for n in 0..20 {
            let (x, y) = default_frame_pos(n, 640, 480, desk);
            assert!(x >= 0 && y >= 0 && x + 640 <= 1024 && y + 480 <= 768, "frame {n} off-desktop");
        }
        // Below a 28-pel Task Bar at the top (ADR-0192): the cascade starts
        // under it and stays in the work area.
        let area = (0, 0, 1024, 740);
        assert_eq!(default_frame_pos(0, 640, 480, area), (O, 740 - 480 - O));
        assert_eq!(default_frame_pos(3, 1024, 768, area), (0, 0));
        // A strip on the left moves it right.
        assert_eq!(default_frame_pos(0, 640, 480, (40, 0, 984, 768)), (40 + O, 768 - 480 - O));
    }
}
