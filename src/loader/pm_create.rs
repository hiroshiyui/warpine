// SPDX-License-Identifier: GPL-3.0-or-later
//! Making windows: `WinRegisterClass`, `WinCreateStdWindow` and
//! `WinCreateWindow`, the built-in classes' atoms, and the bounds of a
//! window's place.

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::ApiResult;

/// Bound guest-supplied window geometry `(x, y, cx, cy)` to
/// ±`MAX_WINDOW_COORD` (sizes to `0..=MAX_WINDOW_COORD`), so the arithmetic
/// on it elsewhere — hit tests, layout, the compositor — cannot overflow.
pub(super) fn bound_window_geometry(x: i32, y: i32, cx: i32, cy: i32) -> (i32, i32, i32, i32) {
    let pos = |v: i32| v.clamp(-MAX_WINDOW_COORD, MAX_WINDOW_COORD);
    let size = |v: i32| v.clamp(0, MAX_WINDOW_COORD);
    (pos(x), pos(y), size(cx), size(cy))
}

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
                           => format!("WC_ATOM_0x{:04X}", n & 0xFFFF),
        n if n < 0x10000   => format!("WC_ATOM_{}", n),
        _                  => string,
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
    /// hwndInsertBehind: only WM_CREATE's CREATESTRUCT shows it yet.
    pub(super) insert_behind: u32,
    pub(super) id: u32,
    pub(super) ctl_ptr: GuestPtr,
    pub(super) pres_ptr: GuestPtr,
}

impl super::Loader {
    /// WinRegisterClass: a class of the program's, with its window procedure.
    pub(super) fn win_register_class(&self, vcpu_id: u32, psz_class_name_ptr: GuestPtr, pfn_wp: u32, style: u32,
                          cb_window_data: u32) -> ApiResult {
        let name = self.string_at(psz_class_name_ptr);
        debug!("  [VCPU {}] WinRegisterClass: name='{}', pfn_wp=0x{:08X}", vcpu_id, name, pfn_wp);
        let mut wm = self.shared.window_mgr.lock_or_recover();
        wm.register_class(name.clone(), pfn_wp, style);
        wm.set_class_window_data(&name, cb_window_data);
        ApiResult::Normal(1) // TRUE
    }

    /// WinCreateStdWindow: a frame with its controls and its client; the
    /// client gets WM_CREATE before the call returns.
    pub(super) fn win_create_std_window(&self, vcpu_id: u32, args: StdWindowArgs) -> ApiResult {
        let StdWindowArgs {
            parent, style, pfc_flags_ptr, psz_class_name_ptr, psz_title_ptr, client_style, hmod,
            id_resources, phwnd_client_ptr,
        } = args;
        // A parent that is no window (PMERR_INVALID_HWND), as
        // WinCreateWindow refuses one; NULL taken as before (round
        // three's PMWIN table).
        // check only: the frame is made in steps that send messages,
        // each looking its parent up again; a parent gone fails there.
        if !self.pm_check_hwnd(vcpu_id, parent, true) { return ApiResult::Normal(0); }
        // The client's handle goes there: checked before anything is
        // made (ADR-0193 rule 6).
        if !phwnd_client_ptr.is_null() && !self.output_ok_at(phwnd_client_ptr, 4) {
            return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
        }
        let class_name = self.string_at(psz_class_name_ptr);
        let title = if !psz_title_ptr.is_null() {
            self.string_cp_at(psz_title_ptr, self.thread_codepage(vcpu_id))
        } else { "Warpine Window".to_string() };
        // VDR-C1: read the flCreateFlags (FCF_* bits) from the PULONG argument.
        let fl_create_flags = if !pfc_flags_ptr.is_null() {
            self.read_at::<u32>(pfc_flags_ptr).unwrap_or(0)
        } else { 0 };
        debug!("  [VCPU {}] WinCreateStdWindow: class='{}', title='{}', parent=0x{:08X}, style=0x{:08X}, fcf=0x{:08X}", vcpu_id, class_name, title, parent, style, fl_create_flags);

        // FCF_MENU: the frame loads its menu bar from the RT_MENU resource
        // whose id is the idResources argument. A missing resource simply
        // leaves the frame without a menu.
        let fcf_menu_items = if fl_create_flags & FCF_MENU != 0 {
            self.load_menu_resource(hmod, id_resources, vcpu_id)
        } else { None };
        // FCF_ACCELTABLE: the frame's accelerator table is the RT_ACCELTABLE
        // resource with the same id.
        let fcf_accel = if fl_create_flags & FCF_ACCELTABLE != 0 {
            self.load_accel_table(hmod, id_resources)
        } else { None };
        // FCF_ICON: the frame's icon is the RT_POINTER resource with
        // that id (set once the frame exists, below).
        let fcf_icon = if fl_create_flags & FCF_ICON != 0 {
            self.load_frame_icon(hmod, id_resources, vcpu_id)
        } else { None };

        // The switch-list title, in the thread's codepage (taken
        // before the window manager is locked).
        let tasklist_title = (fl_create_flags & FCF_TASKLIST != 0)
            .then(|| (super::codepage::cp_encode(&title, self.thread_codepage(vcpu_id)), title.clone()));
        // Taken before the window manager is locked (it locks it).
        let thread_cp = self.thread_codepage(vcpu_id);
        let (h_frame, h_client, pfn_wp_client, start) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
            let h_frame = wm.create_window(class_name.clone(), parent, hmq);
            // The first frame takes WinStartApp's options (pm_startapp.rs).
            let start = wm.start_options.take();
            let h_client = wm.create_window(class_name.clone(), h_frame, hmq);
            wm.frame_to_client.insert(h_frame, h_client);
            // Initialise both windows to the default SDL window size so that
            // WinQueryWindowRect returns correct dimensions before the first resize.
            // Default placement: cascade from the desktop's top-left corner
            // so successive windows do not stack exactly on top of each other.
            let area = wm.work_area();
            let (def_x, def_y) = default_frame_pos(
                wm.frame_to_client.len() - 1, FRAME_DEFAULT_CX, FRAME_DEFAULT_CY, area);
            if let Some(win) = wm.get_window_mut(h_frame)  {
                win.x = def_x; win.y = def_y;
                win.cx = FRAME_DEFAULT_CX; win.cy = FRAME_DEFAULT_CY;
                win.frame_flags = fl_create_flags;
                // ulFrameId: the frame window's identifier, as well
                // as its resources' (PM Reference).
                win.id = id_resources & 0xFFFF;
                // The frame's FS_* border style follows its flags,
                // as WM_UPDATEFRAME reads it back (pm_frame.rs).
                win.style = style | super::pm_frame::border_style(fl_create_flags);
                win.visible = style & WS_VISIBLE != 0;
                win.text = title.clone();
                if let Some((_, x, y, cx, cy)) = start.as_ref().and_then(|s| s.swp).filter(|s| s.3 > 0 && s.4 > 0) {
                    (win.x, win.y, win.cx, win.cy) = (x, y, cx, cy);
                }
                // The frame runs the system frame procedure, not the
                // client's (subclassing gives it one: pm_window.rs).
                win.pfn_wp = 0;
            }
            // The client takes flClientStyle (the PM Guide's samples
            // pass WS_VISIBLE there to "make client window visible").
            let class_style = wm.class_window_style(&class_name);
            if let Some(win) = wm.get_window_mut(h_client) {
                // A standard frame's client is its frame control FID_CLIENT.
                win.id = FID_CLIENT;
                win.style = client_style | class_style;
                win.visible = client_style & WS_VISIBLE != 0;
            }
            if let Some(items) = fcf_menu_items {
                let h_menu = wm.create_window("#Menu".to_string(), h_frame, 0);
                if let Some(win) = wm.get_window_mut(h_menu) {
                    win.menu_items = items;
                    win.id = FID_MENU;
                    win.owner = h_frame;
                }
                if let Some(win) = wm.get_window_mut(h_frame) { win.menu_hwnd = h_menu; }
            }
            if let Some(haccel) = fcf_accel {
                wm.set_window_accel(h_frame, haccel);
            }
            // FCF_VERTSCROLL / FCF_HORZSCROLL (pm_frame.rs).
            Self::add_frame_scroll_bars(&mut wm, h_frame, fl_create_flags, hmq);
            // The title bar, system menu and min / max controls (ADR-0142).
            Self::add_frame_title_controls(&mut wm, h_frame, fl_create_flags, hmq);
            // Client fills the frame below the title bar and menu bar.
            wm.layout_frame(h_frame);
            // VDR-B1/E1: register in Z-order stack (top-most) and set focus.
            wm.z_push_top(h_frame);
            let background = start.as_ref().is_some_and(|s| s.options & super::pm_startapp::SAF_BACKGROUND != 0);
            if !background { wm.focused_hwnd = h_frame; }
            // FCF_TASKLIST: a switch-list entry with the frame's
            // title (WinStartApp's, if it gave one), removed with the
            // frame (pm_switch.rs). A full list leaves the frame
            // without one.
            let tasklist_title = match (tasklist_title, start.as_ref().and_then(|s| s.title.clone())) {
                (Some(_), Some(t)) => Some((t.clone(), super::codepage::cp_decode(&t, thread_cp))),
                (t, _) => t,
            };
            if let Some((bytes, text)) = tasklist_title {
                wm.add_frame_switch(h_frame, bytes, text);
            }

            // The frame is composited once it has a surface.
            wm.frame_surface(h_frame);

            // The new client is invalid: it paints on creation,
            // the frame having it erase its background first.
            wm.invalidate(h_client, None, false);
            wm.queue_erase_background(h_client);

            let pfn_wp = wm.get_window(h_client).map(|w| w.pfn_wp).unwrap_or(0);
            (h_frame, h_client, pfn_wp, start)
        };
        if let Some(hptr) = fcf_icon { self.frame_icon_message(h_frame, WM_SETICON, hptr); }
        // WinStartApp's pszIcon, over FCF_ICON's (round seven P6).
        if let Some(hptr) = start.as_ref().and_then(|s| s.icon.as_deref()).and_then(|i| self.start_icon(vcpu_id, i)) {
            self.frame_icon_message(h_frame, WM_SETICON, hptr);
        }
        // SAF_MAXIMIZED / SAF_MINIMIZED (maximized wins).
        if let Some(o) = start.as_ref().map(|s| s.options) {
            let sc = if o & super::pm_startapp::SAF_MAXIMIZED != 0 { SC_MAXIMIZE }
                     else if o & super::pm_startapp::SAF_MINIMIZED != 0 { SC_MINIMIZE } else { 0 };
            if sc != 0 { self.post_to_window(h_frame, WM_SYSCOMMAND, sc, 0); }
        }

        if !phwnd_client_ptr.is_null() {
            // best effort: checked before anything was made.
            let _ = self.write_at::<u32>(phwnd_client_ptr, h_client);
        }
        // The user's kept background choices (ADR-0208).
        self.apply_user_presparams_on_create(h_frame);

        // Dispatch WM_CREATE synchronously to the client window procedure
        // before returning h_frame to the guest.  This mirrors real OS/2 PM
        // behaviour: controls and timers set up in WM_CREATE are ready before
        // WinCreateStdWindow returns.
        // Its TRUE fails the call: the frame is destroyed and
        // NULLHANDLE returned (PM Reference, WM_CREATE; round twelve
        // P1, it was ignored).
        if pfn_wp_client != 0 {
            debug!("  [VCPU {}] WinCreateStdWindow: dispatching WM_CREATE to pfn_wp=0x{:08X}", vcpu_id, pfn_wp_client);
            // The client as made: its class, its style and place in
            // the frame, owned by it, FID_CLIENT; no text, control
            // data or presentation parameters (Warpine's reading).
            let (class_low, class_wide) = self.split_pointer(psz_class_name_ptr);
            let create = {
                let mut wm = self.shared.window_mgr.lock_or_recover();
                wm.start_given = start.clone().map(|s| (h_frame, s));
                let w = wm.get_window(h_client);
                super::pm_structs::CreateStruct {
                    id: FID_CLIENT, insert_behind: HWND_TOP, owner: h_frame, parent: h_frame,
                    cy: w.map_or(0, |w| w.cy), cx: w.map_or(0, |w| w.cx), y: w.map_or(0, |w| w.y), x: w.map_or(0, |w| w.x),
                    style: client_style, class: class_low, class_wide, ..Default::default()
                }
            };
            return ApiResult::WmCreateCallback {
                wnd_proc: pfn_wp_client,
                hwnd: h_client,
                h_frame,
                ctl_data: 0,
                veto: true,
                create,
                client_out: phwnd_client_ptr,
            };
        }

        ApiResult::Normal(h_frame)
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
        let (x, y, cx, cy) = bound_window_geometry(x, y, cx, cy);
        // The control data and the presentation parameters where
        // the program has them (round twenty-nine): a built-in
        // class reads them there, a program's class gets them
        // back whole in WM_CREATE.
        let (p_ctl_data, ctl_data_wide) = self.split_pointer(ctl_ptr);
        let (p_pres_params, pres_params_wide) = self.split_pointer(pres_ptr);
        // check only: the window is made in steps that send
        // messages, each looking its parent and owner up again.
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
        let (class_name, menu_items) = if class_name == "WC_MENU" {
            ("#Menu".to_string(), Some(self.read_menu_template_at(ctl_ptr)))
        } else {
            (class_name, None)
        };
        let text = if !name_ptr.is_null() { self.window_text_at(name_ptr, self.thread_codepage(vcpu_id)) } else { String::new() };
        debug!("  [VCPU {}] WinCreateWindow class='{}' text='{}' parent={} ({},{}) {}x{} id={} style=0x{:08X}",
               vcpu_id, class_name, text, hwnd_parent, x, y, cx, cy, id, fl_style);

        let hwnd = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let hmq = wm.tid_to_hmq.get(&vcpu_id).copied().unwrap_or(0);
            let h = wm.create_window(class_name.clone(), hwnd_parent, hmq);
            // CS_CLIPCHILDREN & co. are window styles too (pm_paint_style.rs).
            let class_style = wm.class_window_style(&class_name);
            if let Some(win) = wm.get_window_mut(h) {
                win.text = text;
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
        if class_name == "WC_SCROLLBAR" {
            self.scrollbar_init(hwnd, ctl_ptr);
        }
        // A slider's scales (SLDCDATA), a value set's rows and
        // columns (VSCDATA), a notebook's (empty) pages.
        self.init_slider_or_valueset(hwnd, ctl_ptr);
        // A picture push button's BTNCDATA.hImage.
        self.init_picture_button(hwnd, ctl_ptr);
        self.shared.window_mgr.lock_or_recover().build_notebook(hwnd);
        self.shared.window_mgr.lock_or_recover().build_container(hwnd);
        // The parts of a combination box / spin button.
        self.build_compound_control(hwnd);
        // The client of a WC_FRAME window (pm_frame.rs); a WC_FRAME
        // on the desktop is composited from the start.
        self.adopt_frame_client(hwnd);
        self.show_created_frame(hwnd);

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
            let create = super::pm_structs::CreateStruct {
                pres_params: p_pres_params, ctl_data: p_ctl_data, id, insert_behind, owner: hwnd_owner,
                cy, cx, y, x, style: fl_style, text: psz_name, class: psz_class, parent: hwnd_parent,
                text_wide, class_wide, pres_params_wide, ctl_data_wide,
            };
            return ApiResult::WmCreateCallback { wnd_proc: pfn_wp, hwnd, h_frame: hwnd, ctl_data: p_ctl_data, veto: true,
                                                 create, client_out: GuestPtr::narrow(0) };
        }
        ApiResult::Normal(hwnd)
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
        use super::super::constants::{FCF_TITLEBAR, FCF_MENU, menu_bar_height, chrome_title_height};
        let loader = Loader::new_mock();
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(TEST_CODEPAGE);
            wm.tid_to_hmq.insert(0, hmq);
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
        let (p_class, p_flags, p_client) = (0x6000u32, 0x6100u32, 0x6200u32);
        for (i, &b) in b"MenuTest\0".iter().enumerate() {
            loader.guest_write::<u8>(p_class + i as u32, b).unwrap();
        }
        loader.guest_write::<u32>(p_flags, FCF_TITLEBAR | FCF_MENU).unwrap();

        let create = |id_resources: u32| {
            let mut vcpu = MockVcpu::new();
            let esp: u32 = 0x1000;
            vcpu.regs.rsp = esp as u64;
            write_stack(&loader, esp, &[0, 0, p_flags, p_class, 0, 0, 0, id_resources, p_client]);
            loader.handle_pmwin_call(&mut vcpu, 0, 908);
            loader.guest_read::<u32>(p_client).unwrap()
        };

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
