// SPDX-License-Identifier: GPL-3.0-or-later
//! Making menus: `WinCreateMenu` and `WinLoadMenu`, the menu templates they
//! read, and a menu becoming the bar of its frame. What an open menu does is
//! in `pm_menubar.rs`, its item messages in `pm_menuitems.rs`.

use log::debug;

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_types::MenuItem;
use super::ApiResult;
use crate::lx::header::{RT_BITMAP, RT_MENU};

/// A `WinCreateMenu` template's size field below a header (10 bytes)
/// reads 4096 bytes; no template is read past 64 KB.
const MENU_TEMPLATE_MIN: u32 = 10;

const MENU_TEMPLATE_GUESS: u32 = 4096;

const MAX_MENU_TEMPLATE: u32 = 64 * 1024;

impl super::Loader {
    /// WinCreateMenu: a menu from a template in memory.
    pub(super) fn win_create_menu(&self, vcpu_id: u32, hwnd_parent: u32, pvmt: GuestPtr) -> ApiResult {
        // A parent that is no window (PMERR_INVALID_HWND): the menu
        // was made under it all the same, a child its parent never
        // listed (round three's PMWIN table).
        // check only: the template is read from guest memory first;
        // create_menu_window looks the parent up again under its lock.
        if !self.pm_check_hwnd(vcpu_id, hwnd_parent, true) { return ApiResult::Normal(0); }
        // (NULL is a menu without items yet.)
        if !pvmt.is_null() && self.prefix_at(pvmt, MENU_TEMPLATE_MIN as usize).len() < MENU_TEMPLATE_MIN as usize {
            return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
        }
        let items = self.read_menu_template_at(pvmt);
        debug!("  [VCPU {}] WinCreateMenu: {} top-level items from pvmt={:x?}",
               vcpu_id, items.len(), pvmt);
        // Shown once the frame gets WM_UPDATEFRAME(FCF_MENU).
        ApiResult::Normal(self.create_menu_window(vcpu_id, hwnd_parent, items))
    }

    /// WinLoadMenu: a menu from a resource.
    pub(super) fn win_load_menu(&self, vcpu_id: u32, hwnd_frame: u32, hmod: u32, id_menu: u32) -> ApiResult {
        // A frame that is no window: no menu (PMERR_INVALID_HWND).
        // check only: the resource is read first; create_menu_window
        // looks the frame up again under its lock.
        if !self.pm_check_hwnd(vcpu_id, hwnd_frame, true) { return ApiResult::Normal(0); }
        debug!("  [VCPU {}] WinLoadMenu hwnd_frame={} id={}", vcpu_id, hwnd_frame, id_menu);

        // Warpine's own (unverified): no menu without the resource, as for
        // a dialog; the page names no value for a failure.
        let Some(items) = self.load_menu_resource(hmod, id_menu, vcpu_id) else { return self.pm_fail(vcpu_id, PMERR_RESOURCE_NOT_FOUND) };
        // As in PM, the frame shows the new menu once it is sent
        // WM_UPDATEFRAME(FCF_MENU).
        ApiResult::Normal(self.create_menu_window(vcpu_id, hwnd_frame, items))
    }

    /// Parse the RT_MENU resource `id_menu` of module `hmod` (0 = the
    /// executable) into a menu item tree; `None` when there is none.
    pub(super) fn load_menu_resource(&self, hmod: u32, id_menu: u32, vcpu_id: u32) -> Option<Vec<MenuItem>> {
        let res = u16::try_from(id_menu).ok().and_then(|id| self.shared.resource_mgr.lock_or_recover().find(hmod, RT_MENU, id));
        match res {
            Some((guest_addr, size)) => {
                let mut parsed = self.parse_menu_template(guest_addr, size);
                // A `MIS_BITMAP` item's text names a bitmap of the module.
                super::pm_menuitems::each_picture(&mut parsed, &mut |item| {
                    let Some(id) = super::pm_static::resource_id(&item.text) else { return };
                    if let Some(hbm) = self.named_picture(RT_BITMAP, hmod, id) { item.handle = u64::from(hbm); }
                });
                debug!("  [VCPU {}] RT_MENU id={}: parsed {} top-level items",
                       vcpu_id, id_menu, parsed.len());
                Some(parsed)
            }
            None => {
                debug!("  [VCPU {}] no RT_MENU resource for id={}", vcpu_id, id_menu);
                None
            }
        }
    }

    /// [`Self::read_menu_template`] at a pointer of the program's width
    /// (ADR-0213 stage 5a): below 4 GB as before; in the reservation area
    /// the template's bytes as far as they are the program's.
    pub(super) fn read_menu_template_at(&self, pvmt: GuestPtr) -> Vec<MenuItem> {
        if let Some(low) = self.low_of(pvmt) { return self.read_menu_template(low); }
        let cb = self.read_at::<u32>(pvmt).unwrap_or(0);
        let size = if cb < MENU_TEMPLATE_MIN { MENU_TEMPLATE_GUESS } else { cb.min(MAX_MENU_TEMPLATE) };
        let data = self.prefix_at(pvmt, size as usize);
        super::res_templates::parse_menu_template(&data, self.process_codepage(), &super::codepage::cp_decode)
    }

    /// The items of the menu template at `pvmt` (`WinCreateMenu`'s
    /// `lpmt`, a `WC_MENU` window's `pCtlData`); none for NULL.
    ///
    /// The template's first ULONG is its size (code review 2026-12-04: a
    /// fixed 4096 bytes cut longer ones); bounded, and a size smaller than
    /// the header reads as the old 4096.
    fn read_menu_template(&self, pvmt: u32) -> Vec<MenuItem> {
        if pvmt == 0 { return Vec::new(); }
        let cb = self.guest_read::<u32>(pvmt).unwrap_or(0);
        let size = if cb < MENU_TEMPLATE_MIN { MENU_TEMPLATE_GUESS } else { cb.min(MAX_MENU_TEMPLATE) };
        self.parse_menu_template(pvmt, size)
    }

    /// Parse the MENUTEMPLATE at `guest_addr` (at most `size` bytes, fewer
    /// when memory ends first; `res_templates::parse_menu_template`), texts
    /// in the template's codepage or the process's.
    fn parse_menu_template(&self, guest_addr: u32, size: u32) -> Vec<MenuItem> {
        // In one read; byte by byte up to an unreadable byte only when the
        // whole does not read.
        let data: Vec<u8> = self.guest_read_bytes(guest_addr, size as usize).unwrap_or_else(|| {
            (0..size).map_while(|i| self.guest_read::<u8>(guest_addr.checked_add(i)?)).collect()
        });
        super::res_templates::parse_menu_template(&data, self.process_codepage(), &super::codepage::cp_decode)
    }

    /// Create a menu window (`WinLoadMenu` / `WinCreateMenu`) with `items`:
    /// parent and owner `parent`, identity `FID_MENU`. It is not attached to
    /// a frame here; see [`Self::update_frame_menu`].
    pub(super) fn create_menu_window(&self, tid: u32, parent: u32, items: Vec<MenuItem>) -> u32 {
        // Another thread may have destroyed it since the caller looked.
        let Some(mut wm) = self.checked_hwnd(tid, parent, true) else { return 0 };
        let h = wm.create_window("#Menu".to_string(), parent, 0);
        if let Some(win) = wm.get_window_mut(h) {
            win.menu_items = items;
            win.id = FID_MENU;
            win.owner = parent;
        }
        h
    }

    /// WM_UPDATEFRAME(FCF_MENU) on `frame`: its menu bar becomes its
    /// topmost `FID_MENU` child menu, or none without one, and the frame
    /// is laid out again.
    pub(super) fn update_frame_menu(&self, frame: u32) {
        let menu = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.get_window(frame).and_then(|f| f.children.iter().rev().copied().find(|&c| {
                wm.get_window(c).is_some_and(|w| w.id == FID_MENU && w.class_name == "#Menu")
            })).unwrap_or(0)
        };
        self.attach_menu_to_frame(frame, menu);
    }

    /// Attach `hwnd_menu` as the menu bar of `hwnd_frame` and return the menu
    /// it replaces. The client area shrinks (or grows) to make room for the
    /// bar; when its size changes the FrameBuffer is resized and the client is
    /// told via WM_SIZE + WM_PAINT so it redraws at the new size.
    pub(super) fn attach_menu_to_frame(&self, hwnd_frame: u32, hwnd_menu: u32) -> u32 {
        self.shared.window_mgr.lock_or_recover().attach_menu(hwnd_frame, hwnd_menu)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use super::super::pm_win::tests::{call_pmwin, window_with_entry};
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::Loader;

    /// WinLoadMenu (778) with a wrc-format RT_MENU binary resource must parse
    /// a two-item top-level menu and store the items in the menu window.
    ///
    /// The wrc OS/2 MENUTEMPLATE header is 10 bytes:
    ///   u32 total_size, u16 codepage, u16 reserved, u16 item_count.
    #[test]
    fn test_win_load_menu_parses_items() {
        let loader = Loader::new_mock();

        // Build a wrc-format MENUTEMPLATE in guest RAM at 0x5000.
        // Header: u32 total_size=0x20, u16 codepage=850, u16 reserved=4, u16 count=2
        // Item 1: style=MIS_TEXT(0x0001), attr=0, id=100, text="File\0"
        // Item 2: style=MIS_TEXT(0x0001), attr=0, id=200, text="Help\0"
        let base: u32 = 0x5000;
        // total_size = 10 header + 11 + 11 = 32 = 0x20
        let data: &[u8] = &[
            0x20, 0x00, 0x00, 0x00, // u32 total_size = 32
            0x52, 0x03,             // u16 codepage = 850
            0x04, 0x00,             // u16 reserved = 4
            0x02, 0x00,             // u16 item_count = 2
            // Item 1: style=0x0001, attr=0x0000, id=100, text="File\0"
            0x01, 0x00, 0x00, 0x00, 0x64, 0x00, b'F', b'i', b'l', b'e', 0x00,
            // Item 2: style=0x0001, attr=0, id=200, text="Help\0"
            0x01, 0x00, 0x00, 0x00, 0xC8, 0x00, b'H', b'e', b'l', b'p', 0x00,
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }

        let items = loader.parse_menu_template(base, data.len() as u32);
        assert_eq!(items.len(), 2, "Expected 2 top-level items");
        assert_eq!(items[0].id, 100);
        assert_eq!(items[0].text, "File");
        assert_eq!(items[1].id, 200);
        assert_eq!(items[1].text, "Help");
    }

    /// Menu item texts are decoded with the template's codepage (the process
    /// codepage when the template gives 0), not byte by byte as Latin-1.
    #[test]
    fn test_menu_template_texts_use_the_template_codepage() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5000;
        let menu = |cp: u16| -> Vec<u8> {
            let mut d = vec![0x13, 0x00, 0x00, 0x00, cp as u8, (cp >> 8) as u8, 0x04, 0x00, 0x01, 0x00];
            // One item: MIS_TEXT, id 1, text 0x82 0xA0 (CP932 'あ', CP850 'éá').
            d.extend_from_slice(&[0x01, 0x00, 0x00, 0x00, 0x01, 0x00, 0x82, 0xA0, 0x00]);
            d
        };
        let parse = |data: &[u8]| {
            for (i, &b) in data.iter().enumerate() {
                loader.guest_write::<u8>(base + i as u32, b).unwrap();
            }
            loader.parse_menu_template(base, data.len() as u32)[0].text.clone()
        };
        assert_eq!(parse(&menu(932)), "あ");
        assert_eq!(parse(&menu(850)), "éá");
        loader.shared.active_codepage.store(932, Ordering::Relaxed);
        assert_eq!(parse(&menu(0)), "あ", "codepage 0: the process codepage");
    }

    /// A `MIS_BITMAP` item of a template shows the bitmap resource its text
    /// names, as `"#1"` or by the number after a byte 0xFF, of the menu's
    /// own module. Deleting an item leaves the bitmap to the others.
    #[test]
    fn a_templates_bitmap_items_show_the_bitmaps_of_their_module() {
        use super::super::constants::*;
        use super::super::managers::EXE_RESOURCE_MODULE;
        use crate::lx::header::{RT_BITMAP, RT_MENU};
        let l = Loader::new_mock();
        let (frame, _, _, _) = window_with_entry(&l);
        // A 1×1 24-bit bitmap, and a template of four items.
        let mut bitmap = BFT_BMAP.to_le_bytes().to_vec();
        bitmap.extend([0u8; 8]);
        bitmap.extend(30u32.to_le_bytes());
        bitmap.extend(16u32.to_le_bytes());
        for v in [1u32, 1] { bitmap.extend(v.to_le_bytes()); }
        for v in [1u16, 24] { bitmap.extend(v.to_le_bytes()); }
        bitmap.extend([0, 0, 0xFF, 0]);
        let mut menu = vec![0u8; 10];
        menu[8] = 4;
        for (id, style, text) in [(1u16, MIS_BITMAP, &b"#1\0"[..]), (2, MIS_BITMAP, &[0xFF, 1, 0, 0]), (3, MIS_BITMAP, b"#9\0"), (4, MIS_TEXT, b"#1\0")] {
            for v in [style, 0, id] { menu.extend(v.to_le_bytes()); }
            menu.extend(text);
        }
        let dll = 9;
        l.guest_write_bytes(0x5000, &bitmap).unwrap();
        l.guest_write_bytes(0x5100, &menu).unwrap();
        {
            let mut res = l.shared.resource_mgr.lock_or_recover();
            res.add(dll, RT_BITMAP, 1, 0x5000, bitmap.len() as u32);
            for module in [dll, EXE_RESOURCE_MODULE] { res.add(module, RT_MENU, 7, 0x5100, menu.len() as u32); }
        }
        let shown = |items: &[crate::loader::MenuItem]| items.iter().map(|i| i.picture.as_ref().map(|p| p.pels[0])).collect::<Vec<_>>();
        let of = |module| {
            let items = l.load_menu_resource(module, 7, 1).unwrap();
            let h = l.create_menu_window(1, frame, items);
            l.attach_menu_to_frame(frame, h);
            (h, shown(&l.shared.window_mgr.lock_or_recover().get_window(h).unwrap().menu_items))
        };
        let (menu, pictures) = of(dll);
        assert_eq!(pictures, [Some(0x00FF_0000), Some(0x00FF_0000), None, None]);
        assert_eq!(of(0).1, [None; 4], "the executable has no such bitmap");
        let mut vcpu = MockVcpu::new();
        call_pmwin(&l, &mut vcpu, 920, &[menu, MM_DELETEITEM, 1, 0]);
        let mut wm = l.shared.window_mgr.lock_or_recover();
        wm.take_menu_pictures(menu);
        assert_eq!(shown(&wm.get_window(menu).unwrap().menu_items)[0], Some(0x00FF_0000), "item 2 keeps it");
    }

    /// Replacing a frame's menu as the PM reference describes: WinLoadMenu /
    /// WinCreateMenu create an FID_MENU child of the frame, which the frame
    /// shows once it is sent WM_UPDATEFRAME(FCF_MENU); destroying the shown
    /// menu takes the bar away.
    #[test]
    fn test_menus_are_shown_by_wm_updateframe_and_replaced() {
        use super::super::constants::*;
        let loader = Loader::new_mock();
        let (frame, client, _, _) = window_with_entry(&loader);
        {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let w = wm.get_window_mut(frame).unwrap();
            (w.cx, w.cy, w.frame_flags) = (640, 480, FCF_TITLEBAR);
            wm.layout_frame(frame);
        }
        // One-item wrc MENUTEMPLATE ("File", id 100), as RT_MENU 7 and inline.
        let base: u32 = 0x5000;
        let data: &[u8] = &[
            0x15, 0x00, 0x00, 0x00, 0x52, 0x03, 0x04, 0x00, 0x01, 0x00,
            0x01, 0x00, 0x00, 0x00, 0x64, 0x00, b'F', b'i', b'l', b'e', 0x00,
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        loader.shared.resource_mgr.lock_or_recover().add(0, crate::lx::header::RT_MENU, 7, base, data.len() as u32);
        let mut vcpu = MockVcpu::new();
        let mut call = |ord: u32, args: &[u32]| call_pmwin(&loader, &mut vcpu, ord, args);
        let shown = || loader.shared.window_mgr.lock_or_recover().get_window(frame).unwrap().menu_hwnd;
        let client_cy = || loader.shared.window_mgr.lock_or_recover().get_window(client).unwrap().cy;
        let full = 480 - chrome_title_height();

        let loaded = call(778, &[frame, 0, 7]);
        assert_ne!(loaded, 0);
        assert_eq!(shown(), 0, "not shown before WM_UPDATEFRAME");
        assert_eq!(call(899, &[frame, FID_MENU]), loaded, "WinWindowFromID(frame, FID_MENU)");
        assert_eq!(loader.shared.window_mgr.lock_or_recover().get_window(loaded).unwrap().owner, frame);

        assert_eq!(call(911, &[frame, WM_UPDATEFRAME, FCF_MENU, 0]), 1);
        assert_eq!(shown(), loaded);
        assert_eq!(client_cy(), full - menu_bar_height() as i32, "the client makes room for the bar");

        // A second menu replaces it on the next WM_UPDATEFRAME.
        let created = call(907, &[frame, base]);
        assert_eq!(shown(), loaded);
        call(911, &[frame, WM_UPDATEFRAME, FCF_MENU, 0]);
        assert_eq!(shown(), created);

        // Destroying the shown menu removes the bar.
        assert_eq!(call(728, &[created]), 1);
        assert_eq!(shown(), 0);
        assert_eq!(client_cy(), full);
        call(911, &[frame, WM_UPDATEFRAME, FCF_MENU, 0]);
        assert_eq!(shown(), loaded, "the remaining FID_MENU child");

        // Other flags and windows that are not frames leave it alone.
        call(911, &[frame, WM_UPDATEFRAME, FCF_TITLEBAR, 0]);
        assert_eq!(shown(), loaded);
        assert_eq!(call(911, &[client, WM_UPDATEFRAME, FCF_MENU, 0]), 0);
    }

    /// Code review 2026-12-04: WinCreateMenu reads its template's own size,
    /// so items past 4096 bytes are kept.
    #[test]
    fn win_create_menu_reads_its_templates_size() {
        let loader = Loader::new_mock();
        let (frame, _, _, _) = window_with_entry(&loader);
        let count = 600u16;
        let mut items = Vec::new();
        for i in 0..count {
            items.extend_from_slice(&[0, 0, 0, 0]);
            items.extend_from_slice(&(100 + i).to_le_bytes());
            items.extend_from_slice(format!("Item{i:03}\0").as_bytes());
        }
        let mut t = Vec::new();
        t.extend_from_slice(&((10 + items.len()) as u32).to_le_bytes());
        t.extend_from_slice(&[0x52, 0x03, 0, 0]);
        t.extend_from_slice(&count.to_le_bytes());
        t.extend_from_slice(&items);
        assert!(t.len() > 4096);
        let base = loader.shared.mem_mgr.lock_or_recover().alloc(t.len() as u32).unwrap();
        loader.guest_write_bytes(base, &t).unwrap();
        let mut vcpu = MockVcpu::new();
        let menu = call_pmwin(&loader, &mut vcpu, 907, &[frame, base]);
        let wm = loader.shared.window_mgr.lock_or_recover();
        let items = &wm.get_window(menu).unwrap().menu_items;
        assert_eq!(items.len(), count as usize);
        assert_eq!(items.last().unwrap().text, "Item599");
    }

    /// parse_menu_template with a SUBMENU item must recurse into the child
    /// block (10-byte sub-header) and return the nested structure.
    #[test]
    fn test_win_load_menu_submenu() {
        let loader = Loader::new_mock();

        // MENUTEMPLATE with 1 top-level SUBMENU "File" (id=200) containing
        // 2 children: "About" (id=201) and "Exit" (id=202).
        //
        // Main header (10 bytes): total=66, codepage=850, reserved=4, count=1
        // File item (17 bytes): style=MIS_TEXT|MIS_SUBMENU, attr=0, id=200, "~File\0"
        // Child sub-header (10 bytes): total=44, codepage=850, reserved=4, count=2
        // About item (16 bytes): style=MIS_TEXT, attr=0, id=201, "~About\0"
        // Exit item (15 bytes): style=MIS_TEXT, attr=0, id=202, "Exit\0"
        let base: u32 = 0x5000;
        let data: &[u8] = &[
            // Main header: count=1
            0x44, 0x00, 0x00, 0x00,  // total_size=68
            0x52, 0x03,               // codepage=850
            0x04, 0x00,               // reserved=4
            0x01, 0x00,               // item_count=1
            // File SUBMENU item: style=MIS_TEXT|MIS_SUBMENU=0x0011
            0x11, 0x00, 0x00, 0x00, 0xC8, 0x00,  // style, attr, id=200
            b'~', b'F', b'i', b'l', b'e', 0x00,   // "~File\0"
            // Child sub-header: count=2
            0x27, 0x00, 0x00, 0x00,  // total_size=39
            0x52, 0x03,               // codepage=850
            0x04, 0x00,               // reserved=4
            0x02, 0x00,               // child_count=2
            // About item: style=MIS_TEXT
            0x01, 0x00, 0x00, 0x00, 0xC9, 0x00,  // style, attr, id=201
            b'~', b'A', b'b', b'o', b'u', b't', 0x00, // "~About\0"
            // Exit item: style=MIS_TEXT
            0x01, 0x00, 0x00, 0x00, 0xCA, 0x00,  // style, attr, id=202
            b'E', b'x', b'i', b't', 0x00,          // "Exit\0"
        ];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }

        let items = loader.parse_menu_template(base, data.len() as u32);
        assert_eq!(items.len(), 1, "Expected 1 top-level item");
        assert_eq!(items[0].id, 200);
        assert_eq!(items[0].text, "~File");
        assert_eq!(items[0].children.len(), 2, "Expected 2 children");
        assert_eq!(items[0].children[0].id, 201);
        assert_eq!(items[0].children[0].text, "~About");
        assert_eq!(items[0].children[1].id, 202);
        assert_eq!(items[0].children[1].text, "Exit");
    }

    /// Attaching a menu through the loader-level helper (the path WinLoadMenu
    /// takes) stores the menu hwnd on the frame and returns the menu it
    /// replaces. There is no PMWIN export for this; ordinal 857 is WinSetCp.
    #[test]
    fn test_attach_menu_to_frame() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let (frame_hwnd, menu_hwnd, menu2_hwnd) = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("WC_FRAME".to_string(), 0, 0);
            let menu  = wm.create_window("#Menu".to_string(), frame, 0);
            let menu2 = wm.create_window("#Menu".to_string(), frame, 0);
            (frame, menu, menu2)
        };
        assert_eq!(loader.attach_menu_to_frame(frame_hwnd, menu_hwnd), 0); // previous menu was 0
        assert_eq!(loader.shared.window_mgr.lock_or_recover()
            .get_window(frame_hwnd).unwrap().menu_hwnd, menu_hwnd);
        // Replacing the menu hands back the old one.
        assert_eq!(loader.attach_menu_to_frame(frame_hwnd, menu2_hwnd), menu_hwnd);
        assert_eq!(loader.shared.window_mgr.lock_or_recover()
            .get_window(frame_hwnd).unwrap().menu_hwnd, menu2_hwnd);
    }

    /// parse_menu_template with a resource shorter than the 10-byte header
    /// must return an empty Vec without panicking.
    #[test]
    fn test_parse_menu_template_truncated_does_not_panic() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5000;
        // Write only 5 bytes — less than the 10-byte header minimum.
        let data: &[u8] = &[0xFF, 0x01, 0x00, 0x00, 0x00];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        let items = loader.parse_menu_template(base, data.len() as u32);
        assert!(items.is_empty(), "truncated header must produce no items");
    }

    /// parse_menu_template with an all-zero resource (item_count=0, no items)
    /// must return an empty Vec without panicking.
    #[test]
    fn test_parse_menu_template_all_zero_does_not_panic() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5100;
        // 16 zero bytes — header is valid (size 16 >= 10) but item_count=0 and
        // every potential item byte is 0x00 (MIS_END sentinel with count fallback).
        let data = [0u8; 16];
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        let items = loader.parse_menu_template(base, data.len() as u32);
        // With item_count=0 (use_count=false) the loop stops at MIS_END sentinel
        // (style=0 contains bit 15 clear, so !use_count && (0 & MIS_END) == 0 is
        // false, but offset+6 > size=16 after two iterations → early break).
        assert!(items.len() <= 1, "all-zero template must not iterate unboundedly");
    }

    /// parse_menu_template with item_count=0xFFFF but only ~30 bytes of data
    /// must terminate as soon as the offset exceeds the available size,
    /// not iterate 65535 times.
    #[test]
    fn test_parse_menu_template_huge_item_count_bounded_by_size() {
        let loader = Loader::new_mock();
        let base: u32 = 0x5200;
        // Header: total_size=30, codepage=850, reserved=4, item_count=0xFFFF.
        // Item data: 20 bytes of junk after the 10-byte header.
        let mut data = [0u8; 30];
        // u32 total_size = 30
        data[0] = 30;
        // u16 codepage = 850 (0x0352)
        data[4] = 0x52; data[5] = 0x03;
        // u16 reserved = 4
        data[6] = 4;
        // u16 item_count = 0xFFFF
        data[8] = 0xFF; data[9] = 0xFF;
        // Fill item bytes with non-MIS_END style so the loop doesn't early-exit
        // via the sentinel path, only via the size guard.
        for b in &mut data[10..] { *b = 0x01; }
        for (i, &b) in data.iter().enumerate() {
            loader.guest_write::<u8>(base + i as u32, b).unwrap();
        }
        let items = loader.parse_menu_template(base, data.len() as u32);
        // The size guard (offset+6 > 30) caps how many 6-byte items can fit:
        // at most (30 - 10) / 6 = 3 iterations before text-read exhausts the buffer.
        assert!(items.len() <= 4, "huge item_count must be bounded by available data (got {})", items.len());
    }
}
