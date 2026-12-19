// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 VIOCALLS (Video I/O) API implementations.

use super::vm_backend::VcpuBackend;
use log::{debug, warn};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::vio_text::ScrollDir;
use super::ne_sub16::Sub;
use super::vio_fullscreen::FsWaitKind;

/// `VioGetState` / `VioSetState` request types (<bsesub.h> structures).
const VS_PALETTE: u16 = 0;
const VS_OVERSCAN: u16 = 1;
const VS_INTENSITY: u16 = 2;
/// `cb` of `VIOOVERSCAN` / `VIOINTENSITY`, and of `VIOPALSTATE` with no colour.
const STATE_HEADER: u16 = 6;

impl super::Loader {
    pub(crate) fn handle_viocalls(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> super::ApiResult {
        let esp = vcpu.get_regs().unwrap().rsp;
        // An argument past the end of guest memory reads 0, never a host
        // panic (code review 2026-12-03).
        let read_stack = |off: u64| -> u32 { self.guest_read::<u32>((esp.wrapping_add(off)) as u32).unwrap_or(0) };
        super::ApiResult::Normal(self.viocalls_with(vcpu_id, ordinal, &read_stack))
    }

    /// The call `ordinal` with its arguments read by `read_stack(offset)`
    /// as Pascal stack slots (the last argument at offset 4): from a
    /// 32-bit caller's stack, or a 16-bit caller's arguments widened
    /// (`ne_sub16.rs`).
    pub(crate) fn viocalls_with(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> u32 {
        // A presentation space's handle (avio.rs) given to a call of the
        // screen alone; the handle is the last parameter, at offset 4, of
        // the calls these lists name.
        if let Some(rc) = self.avio_refusal(ordinal, read_stack(4)) { return rc; }
        let rc = self.viocalls_dispatch(vcpu_id, ordinal, read_stack);
        // The logical video buffer follows what the call did to the screen.
        self.lvb_sync();
        // An associated presentation space shows what a call wrote into it.
        self.avio_after_call(ordinal, read_stack(4));
        rc
    }

    fn viocalls_dispatch(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> u32 {

        // VIOCALLS ordinals from OS/2 VIOCALLS DLL (see doc/os2_ordinals.md).
        // VIO uses Pascal calling convention: args pushed LEFT-TO-RIGHT,
        // so LAST arg is at ESP+4, first arg at highest offset.
        // Example: VioGetMode(pMode, hvio) → ESP+4=hvio, ESP+8=pMode
        match ordinal {
            // Registered subsystems (ne_register16.rs, ADR-0137): a 16-bit
            // program's calls are handled before they reach here.
            45 => {
                // VioRegister(pszModName, pszEntryName, flFun1, flFun2)
                let r = read_stack;
                self.register_call(Sub::Vio, 45, (r(16), r(12), r(8), r(4)), &|| None).unwrap_or(NO_ERROR)
            }
            6 => {
                // VioDeRegister()
                self.register_call(Sub::Vio, 6, (0, 0, 0, 0), &|| None).unwrap_or(NO_ERROR)
            }
            70 => {
                // VioGlobalReg(pszModName, pszEntryName, flFun1, flFun2, usReturn)
                self.register_call(Sub::Vio, 70, (0, 0, 0, 0), &|| None).unwrap_or(NO_ERROR)
            }
            // VioWrtTTY(pStr, len, hvio) → ESP+4=hvio, +8=len, +12=pStr
            19 => self.vio_wrt_tty(read_stack(12), read_stack(8), read_stack(4)),
            // VioGetMode(pMode, hvio) → ESP+4=hvio, +8=pMode
            21 => self.vio_get_mode(read_stack(8), read_stack(4)),
            // VioGetCurPos(pRow, pCol, hvio) → ESP+4=hvio, +8=pCol, +12=pRow
            9  => self.vio_get_cur_pos(read_stack(12), read_stack(8), read_stack(4)),
            // VioSetCurPos(row, col, hvio) → ESP+4=hvio, +8=col, +12=row
            15 => self.vio_set_cur_pos(read_stack(12), read_stack(8), read_stack(4)),
            // VioScrollUp(ulr, ulc, lrr, lrc, n, pCell, hvio) → ESP+4=hvio, +8=pCell, +12=n, +16=lrc, +20=lrr, +24=ulc, +28=ulr
            7  => self.vio_scroll_up(read_stack(28), read_stack(24), read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioScrollDn(ulr, ulc, lrr, lrc, n, pCell, hvio) — same layout as VioScrollUp
            47 => self.vio_scroll_dn(read_stack(28), read_stack(24), read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioWrtCharStrAtt(pStr, len, row, col, pAttr, hvio) → ESP+4=hvio, +8=pAttr, +12=col, +16=row, +20=len, +24=pStr
            48 => self.vio_wrt_char_str_att(read_stack(24), read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioWrtNCell(pCell, n, row, col, hvio) → ESP+4=hvio, +8=col, +12=row, +16=n, +20=pCell
            52 => self.vio_wrt_n_cell(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioWrtNAttr(pAttr, len, row, col, hvio) → ESP+4=hvio, +8=col, +12=row, +16=len, +20=pAttr
            26 => self.vio_wrt_n_attr(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioReadCellStr(pBuf, pLen, row, col, hvio) → ESP+4=hvio, +8=col, +12=row, +16=pLen, +20=pBuf
            24 => self.vio_read_cell_str(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioSetCurType(pCurInfo, hvio) → ESP+4=hvio, +8=pCurInfo
            32 => self.vio_set_cur_type(read_stack(8), read_stack(4)),
            // VioGetCurType(pCurInfo, hvio) → ESP+4=hvio, +8=pCurInfo
            27 => self.vio_get_cur_type(read_stack(8), read_stack(4)),
            // VioSetAnsi(mode, hvio) → ESP+4=hvio, +8=mode
            5  => self.vio_set_ansi(read_stack(8), read_stack(4)),
            // VioGetAnsi(pMode, hvio) → ESP+4=hvio, +8=pMode
            3  => self.vio_get_ansi(read_stack(8), read_stack(4)),
            // VioSetState(pState, hvio) → ESP+4=hvio, +8=pState
            51 => self.vio_set_state(read_stack(8)),
            // VioPrtSc(hvio) / VioPrtScToggle(hvio): "reserved for use by
            // the session manager. Application programs may not issue" them
            // (VIO reference); a program gets ERROR_VIO_SMG_ONLY.
            8 | 50 => { debug!("  VioPrtSc{}: session manager only", if ordinal == 50 { "Toggle" } else { "" }); ERROR_VIO_SMG_ONLY }
            // VioSetCp(reserved, idCodePage, hvio) → ESP+4=hvio, +8=idCodePage, +12=reserved
            42 => self.vio_set_cp(read_stack(12), read_stack(8)),
            // VioGetConfig(reserved, pConfig, hvio) → ESP+4=hvio, +8=pConfig, +12=reserved
            46 => self.vio_get_config(read_stack(12), read_stack(8)),
            // VioSetMode(pMode, hvio) → ESP+4=hvio, +8=pMode
            22 => self.vio_set_mode(read_stack(8), read_stack(4)),
            // VioGetBuf(pLVB, pcbLVB, hvio) → ESP+4=hvio, +8=pcbLVB, +12=pLVB
            31 => self.vio_get_buf(read_stack(12), read_stack(8)),
            // VioShowBuf(offLVB, cb, hvio) → ESP+4=hvio, +8=cb, +12=offLVB
            43 => self.vio_show_buf(read_stack(12) & 0xFFFF, read_stack(8) & 0xFFFF),
            // VioGetPhysBuf(pPhysBuf, usReserved) → ESP+4=usReserved, +8=pPhysBuf
            2  => self.vio_get_phys_buf(),
            // VioSavRedrawWait(fNotify, pfNotify, hvio) / VioModeWait(fRequest, pfNotify, usReserved)
            // → ESP+4=hvio, +8=pfNotify, +12=fNotify
            25 => self.vio_fs_wait(FsWaitKind::SavRedraw, read_stack(12), read_stack(8), read_stack(4), super::threads::tid_of_vcpu(vcpu_id)),
            37 => self.vio_fs_wait(FsWaitKind::Mode, read_stack(12), read_stack(8), read_stack(4), super::threads::tid_of_vcpu(vcpu_id)),
            // VioSavRedrawUndo / VioModeUndo(fOwnCmd, fKillThread, hvio) → ESP+4=hvio, +8=fKillThread, +12=fOwnCmd
            28 => self.vio_fs_undo(FsWaitKind::SavRedraw, read_stack(12), read_stack(8), read_stack(4), super::threads::tid_of_vcpu(vcpu_id)),
            35 => self.vio_fs_undo(FsWaitKind::Mode, read_stack(12), read_stack(8), read_stack(4), super::threads::tid_of_vcpu(vcpu_id)),
            // VioCheckCharType(pType, usRow, usCol, hvio) → ESP+4=hvio, +8=usCol, +12=usRow, +16=pType.
            // Ordinal 75 (os2386.lib VIO16CHECKCHARTYPE, <bseord.h> ORD_VIOCHECKCHARTYPE).
            75 => self.vio_check_char_type(read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioWrtCellStr(pchCells, cb, usRow, usCol, hvio) → ESP+4=hvio, +8=col, +12=row, +16=cb, +20=pchCells
            10 => self.vio_wrt_cell_str(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioScrollLf / VioScrollRt(ulr, ulc, lrr, lrc, n, pCell, hvio) — VioScrollUp's layout
            44 => self.vio_scroll(ScrollDir::Left, [read_stack(28), read_stack(24), read_stack(20), read_stack(16), read_stack(12)], read_stack(8), read_stack(4)),
            12 => self.vio_scroll(ScrollDir::Right, [read_stack(28), read_stack(24), read_stack(20), read_stack(16), read_stack(12)], read_stack(8), read_stack(4)),
            // VioWrtCharStr(pch, cb, row, col, hvio) → ESP+4=hvio, +8=col, +12=row, +16=cb, +20=pch
            13 => self.vio_wrt_char_str(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioWrtNChar(pch, n, row, col, hvio) — the same layout
            53 => self.vio_wrt_n_char(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioReadCharStr(pch, pcb, row, col, hvio) — the same layout
            30 => self.vio_read_char_str(read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioGetCp(reserved, pIdCodePage, hvio) → ESP+4=hvio, +8=pIdCodePage, +12=reserved
            40 => self.vio_get_cp(read_stack(12), read_stack(8)),
            // VioPopUp(pfWait, hvio) → ESP+4=hvio, +8=pfWait
            11 => self.vio_pop_up(read_stack(8), read_stack(4)),
            // VioEndPopUp(hvio) → ESP+4=hvio
            1  => self.vio_end_pop_up(read_stack(4)),
            // VioScrLock(fWait, pfNotLocked, hvio) → ESP+4=hvio, +8=pfNotLocked, +12=fWait
            23 => self.vio_scr_lock(read_stack(12), read_stack(8), read_stack(4), super::threads::tid_of_vcpu(vcpu_id)),
            // VioScrUnLock(hvio) → ESP+4=hvio
            18 => self.vio_scr_unlock(read_stack(4), super::threads::tid_of_vcpu(vcpu_id)),
            // VioGetState(pState, hvio) → ESP+4=hvio, +8=pState
            49 => self.vio_get_state(read_stack(8)),
            29 => self.vio_get_font(read_stack(8)),
            // Advanced VIO (avio.rs): VioAssociate(hdc, hvps)
            55 => self.vio_associate(read_stack(8), read_stack(4)),
            // VioCreatePS(phvps, sDepth, sWidth, sFormat, sAttrs, hvpsReserved)
            56 => self.vio_create_ps(read_stack(24), read_stack(20), read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            // VioGetDeviceCellSize(psHeight, psWidth, hvps)
            58 => self.vio_get_device_cell_size(read_stack(12), read_stack(8), read_stack(4)),
            // VioGetOrg(psRow, psColumn, hvps)
            59 => self.vio_get_org(read_stack(12), read_stack(8), read_stack(4)),
            // VioDestroyPS(hvps)
            61 => self.vio_destroy_ps(read_stack(4)),
            // VioSetOrg(sRow, sColumn, hvps)
            63 => self.vio_set_org(read_stack(12), read_stack(8), read_stack(4)),
            // VioSetDeviceCellSize(sHeight, sWidth, hvps)
            65 => self.vio_set_device_cell_size(read_stack(12), read_stack(8), read_stack(4)),
            // VioShowPS(sDepth, sWidth, soffCell, hvps)
            66 => self.vio_show_ps(read_stack(16), read_stack(12), read_stack(8), read_stack(4)),
            33 => self.vio_set_font(read_stack(8)),
            _ => { warn!("Warning: Unknown VIOCALLS Ordinal {}", ordinal); NO_ERROR }
        }
    }

    /// VioWrtTTY (ordinal 19): write string to display at current cursor position.
    fn vio_wrt_tty(&self, psz: u32, cb: u32, hvio: u32) -> u32 {
        debug!("  VioWrtTTY(psz=0x{:08X}, cb={})", psz, cb);
        if cb == 0 || psz == 0 { return NO_ERROR; }
        // cb is a USHORT (code review 2026-12-03: the whole stack word let
        // a call copy 256 MB).
        let data = self.vio_bytes(psz, cb);
        let cp = self.vio_codepage();
        let mut console = self.vio_of(hvio);
        console.write_tty(&data, cp);
        NO_ERROR
    }

    /// Pascal calling convention argument byte count for stack cleanup.
    pub(crate) fn viocalls_arg_bytes(&self, ordinal: u32) -> u64 {
        match ordinal {
            19 => 12, 21 => 8, 9 => 12, 15 => 12, 7 => 28, 47 => 28,
            48 => 24, 52 => 20, 26 => 20, 24 => 20, 32 => 8, 27 => 8,
            5 => 8, 3 => 8, 51 => 8, 42 => 12, 46 => 12,
            22 => 8, 31 => 12, 43 => 12, 2 => 8,
            25 | 28 | 35 | 37 => 12, // the full-screen protocol
            45 => 16, 70 => 20,      // VioRegister, VioGlobalReg (ne_register16.rs)
            10 => 20, // VioWrtCellStr — ordinal per Open Watcom VIOCALLS.LIB
            75 => 16, // VioCheckCharType(pType, usRow, usCol, hvio) — 4 args × 4 bytes
            44 | 12 => 28, // VioScrollLf / VioScrollRt
            13 | 53 | 30 => 20, // VioWrtCharStr, VioWrtNChar, VioReadCharStr
            40 => 12, 11 => 8, 1 => 4, 23 => 12, 18 => 4, 49 => 8,
            8 | 50 => 4, // VioPrtSc / VioPrtScToggle(hvio)
            29 | 33 => 8, // VioGetFont / VioSetFont
            55 => 8, 56 => 24, 58 | 59 | 63 | 65 => 12, 61 => 4, 66 => 16, // AVIO (avio.rs)
            _ => 0,
        }
    }

    /// VioGetMode (ordinal 21): get screen mode (rows/cols).
    fn vio_get_mode(&self, p_mode: u32, hvio: u32) -> u32 {
        debug!("  VioGetMode(p_mode=0x{:08X}, hvio={})", p_mode, hvio);
        let console = self.vio_of(hvio);
        if p_mode != 0 {
            // VIOMODEINFO struct (minimal): length=12, type=1 (text), color=4
            // (16 colours), col, row, hres, vres.
            let mut rec = vec![12, 0, 1, 4];
            let vres = console.rows.saturating_mul(u16::from(console.cell_h));
            for v in [console.cols, console.rows, console.cols.saturating_mul(8), vres] {
                rec.extend(v.to_le_bytes());
            }
            if self.guest_write_bytes(p_mode, &rec).is_none() { return ERROR_VIO_INVALID_PARMS; }
        }
        NO_ERROR
    }

    /// VioSetMode (ordinal 22): set screen mode (rows/cols).
    ///
    /// OS/2 VIOMODEINFO layout (first 12 bytes required):
    ///   +0 cb(u16)  +2 fbType(u8)  +3 color(u8)  +4 col(u16)  +6 row(u16)
    ///   +8 hres(u16)  +10 vres(u16)
    ///
    /// Only text mode (fbType == 1) is supported.  The SDL text window will
    /// resize automatically on the next rendered frame.
    fn vio_set_mode(&self, p_mode: u32, _hvio: u32) -> u32 {
        debug!("  VioSetMode(p_mode=0x{:08X})", p_mode);
        if p_mode == 0 { return ERROR_INVALID_FUNCTION; }

        let cb = self.guest_read::<u16>(p_mode).unwrap_or(0);
        if cb < 8 { return ERROR_INVALID_LEVEL; }

        let fb_type = self.guest_read::<u8>(p_mode.wrapping_add(2)).unwrap_or(0);
        if fb_type != 1 {
            // Only text mode (fbType=1) is supported.
            return ERROR_INVALID_FUNCTION;
        }

        let new_cols = self.guest_read::<u16>(p_mode.wrapping_add(4)).unwrap_or(80);
        let new_rows = self.guest_read::<u16>(p_mode.wrapping_add(6)).unwrap_or(25);

        if new_cols < 1 || new_rows < 1 || new_cols > 255 || new_rows > 255 {
            return ERROR_INVALID_LEVEL;
        }

        // The vertical resolution, when the record holds it, may name the
        // cells' height (`vres / row`).
        let vres = if cb >= 12 { self.guest_read::<u16>(p_mode.wrapping_add(10)) } else { None };
        let mut console = self.shared.console_mgr.lock_or_recover();
        console.set_text_mode(new_rows, new_cols, vres);
        debug!("  VioSetMode → {}×{} text mode, cells 8×{}", new_cols, new_rows, console.cell_h);
        NO_ERROR
    }

    /// VioGetCurPos (ordinal 9): get cursor position.
    fn vio_get_cur_pos(&self, p_row: u32, p_col: u32, hvio: u32) -> u32 {
        debug!("  VioGetCurPos");
        let console = self.vio_of(hvio);
        // Both outputs checked before either is written (ADR-0193 rule 6).
        if (p_row != 0 && !self.guest_output_ok(p_row, 2)) || (p_col != 0 && !self.guest_output_ok(p_col, 2)) {
            return ERROR_VIO_INVALID_PARMS;
        }
        if p_row != 0 { self.write_out::<u16>(p_row, console.cursor_row); }
        if p_col != 0 { self.write_out::<u16>(p_col, console.cursor_col); }
        NO_ERROR
    }

    /// VioSetCurPos (ordinal 15): set cursor position.
    fn vio_set_cur_pos(&self, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioSetCurPos({}, {})", row, col);
        // Outside the screen is ERROR_VIO_ROW / ERROR_VIO_COL (code review
        // 2026-12-03: it was clamped and answered NO_ERROR).
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let mut console = self.vio_of(hvio);
        console.set_cursor_pos(row, col);
        NO_ERROR
    }

    /// VioScrollUp (ordinal 7): scroll an area up.
    #[allow(clippy::too_many_arguments)]
    fn vio_scroll_up(&self, top: u32, left: u32, bottom: u32, right: u32, lines: u32, p_cell: u32, hvio: u32) -> u32 {
        self.vio_scroll(ScrollDir::Up, [top, left, bottom, right, lines], p_cell, hvio)
    }

    /// VioScrollDn (ordinal 47): scroll an area down.
    #[allow(clippy::too_many_arguments)]
    fn vio_scroll_dn(&self, top: u32, left: u32, bottom: u32, right: u32, lines: u32, p_cell: u32, hvio: u32) -> u32 {
        self.vio_scroll(ScrollDir::Down, [top, left, bottom, right, lines], p_cell, hvio)
    }

    /// The four `VioScroll*` calls: scroll the area `[top, left, bottom,
    /// right]` by `lines` (each a USHORT; beyond the screen is its edge, 0
    /// lines scroll nothing), filling with the (char, attr) cell at
    /// `p_cell` (NULL: a light grey blank).
    fn vio_scroll(&self, dir: ScrollDir, [top, left, bottom, right, lines]: [u32; 5], p_cell: u32, hvio: u32) -> u32 {
        debug!("  VioScroll{dir:?}(top={top}, left={left}, bottom={bottom}, right={right}, lines={lines}, p_cell=0x{p_cell:08X})");
        let (fill_cell, fill_raw) = if p_cell != 0 {
            let ch_byte = self.guest_read::<u8>(p_cell).unwrap_or(b' ');
            let attr    = self.guest_read::<u8>(p_cell.wrapping_add(1)).unwrap_or(0x07);
            let cp = self.vio_codepage();
            ((super::console::VioManager::decode_vio_byte(ch_byte, cp), attr), ch_byte)
        } else {
            ((' ', 0x07), b' ')
        };
        let word = |v: u32| v as u16;
        let mut console = self.vio_of(hvio);
        console.scroll_rect((word(top), word(left), word(bottom), word(right)), dir, word(lines), fill_cell, fill_raw);
        NO_ERROR
    }

    /// VioWrtCharStrAtt (ordinal 48): write attributed character string.
    fn vio_wrt_char_str_att(&self, psz: u32, cb: u32, row: u32, col: u32, p_attr: u32, hvio: u32) -> u32 {
        debug!("  VioWrtCharStrAtt(cb={}, row={}, col={})", cb, row, col);
        let attr = if p_attr != 0 { self.guest_read::<u8>(p_attr).unwrap_or(0x07) } else { 0x07 };
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let data = self.vio_bytes(psz, cb);
        let cp = self.vio_codepage();
        let mut console = self.vio_of(hvio);
        console.write_char_str_att(row, col, &data, attr, cp);
        NO_ERROR
    }

    /// VioWrtNCell (ordinal 52): write a cell (char+attr) N times.
    fn vio_wrt_n_cell(&self, p_cell: u32, count: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioWrtNCell(count={}, row={}, col={})", count, row, col);
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let ch_byte = self.guest_read::<u8>(p_cell).unwrap_or(b' ');
        let attr = self.guest_read::<u8>(p_cell.wrapping_add(1)).unwrap_or(0x07);
        let cp = self.vio_codepage();
        let ch = super::console::VioManager::decode_vio_byte(ch_byte, cp);
        let mut console = self.vio_of(hvio);
        console.write_n_cell(row, col, ch_byte, (ch, attr), count as u16);
        NO_ERROR
    }

    /// VioWrtNAttr (ordinal 26): write an attribute N times.
    fn vio_wrt_n_attr(&self, p_attr: u32, count: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioWrtNAttr(count={}, row={}, col={})", count, row, col);
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let attr = self.guest_read::<u8>(p_attr).unwrap_or(0x07);
        let mut console = self.vio_of(hvio);
        console.write_n_attr(row, col, attr, count as u16);
        NO_ERROR
    }

    /// VioWrtCellStr (ordinal 10): write `cb` bytes of (character, attribute)
    /// cells from (row, col). "If a string write gets to the end of the line
    /// and is not complete, it continues at the beginning of the next line",
    /// and it stops at the end of the screen (CP Reference); a start outside
    /// the screen is `ERROR_VIO_ROW` / `ERROR_VIO_COL`. Cells are 2 bytes
    /// (the text modes Warpine has); an odd last byte is ignored.
    fn vio_wrt_cell_str(&self, p_cells: u32, cb: u32, row: u32, col: u32, hvio: u32) -> u32 {
        // cb is a USHORT: its slot's upper half is not its (code review,
        // round twenty-two).
        let cb = cb & 0xFFFF;
        debug!("  VioWrtCellStr(cb={}, row={}, col={})", cb, row, col);
        let cp = self.vio_codepage();
        let mut console = self.vio_of(hvio);
        let (rows, cols) = (console.rows as u32, console.cols as u32);
        if row >= rows { return ERROR_VIO_ROW; }
        if col >= cols { return ERROR_VIO_COL; }
        // Never read more cells than fit between (row, col) and the end of the screen.
        let room = (rows - row) * cols - col;
        let n = (cb / 2).min(room);
        let Some(bytes) = self.guest_read_bytes(p_cells, (n * 2) as usize) else {
            return ERROR_VIO_INVALID_PARMS;
        };
        let cells: Vec<(u8, u8)> = bytes.as_chunks::<2>().0.iter().map(|&[ch, attr]| (ch, attr)).collect();
        console.write_cell_str(row as u16, col as u16, &cells, cp);
        NO_ERROR
    }

    /// VioReadCellStr (ordinal 24): read up to `*pcb` bytes of (character,
    /// attribute) cells from (row, col) on, continuing on the next line and
    /// stopping at the end of the screen, as `VioWrtCellStr` writes them;
    /// `*pcb` becomes the bytes read. Each character is the byte the program
    /// wrote, so a DBCS character comes back as its lead and trail bytes
    /// (code review 2026-12-08: it was re-encoded per cell, giving the lead
    /// cell `?` and the trail cell the character's first byte, and a row
    /// past the screen was not refused).
    fn vio_read_cell_str(&self, p_buf: u32, pcb: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioReadCellStr(row={}, col={})", row, col);
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let Some(max_len) = self.guest_read::<u16>(pcb) else { return ERROR_VIO_INVALID_PARMS };
        let cells = self.vio_of(hvio).read_raw_cells(row, col, usize::from(max_len / 2));
        let bytes: Vec<u8> = cells.iter().flat_map(|&(ch, attr)| [ch, attr]).collect();
        if !bytes.is_empty() && self.guest_write_bytes(p_buf, &bytes).is_none() { return ERROR_VIO_INVALID_PARMS; }
        if self.guest_write::<u16>(pcb, bytes.len() as u16).is_none() { return ERROR_VIO_INVALID_PARMS; }
        NO_ERROR
    }

    /// VioSetCurType (ordinal 32): set cursor shape/visibility.
    ///
    /// VIOCURSORINFO layout: yStart(u16) cEnd(u16) cx(u16) attr(u16).
    /// attr == 0xFFFF means hidden.
    fn vio_set_cur_type(&self, p_cur_data: u32, _hvio: u32) -> u32 {
        debug!("  VioSetCurType");
        if p_cur_data != 0 {
            let y_start = self.guest_read::<u16>(p_cur_data).unwrap_or(14);
            let c_end   = self.guest_read::<u16>(p_cur_data.wrapping_add(2)).unwrap_or(15);
            let attr    = self.guest_read::<u16>(p_cur_data.wrapping_add(6)).unwrap_or(0);
            let visible = attr != 0xFFFF;
            let mut console = self.shared.console_mgr.lock_or_recover();
            console.set_cursor_type(visible);
            console.set_cursor_shape(y_start as u8, c_end as u8);
        }
        NO_ERROR
    }

    /// VioGetCurType (ordinal 27): read current cursor shape/visibility.
    ///
    /// VIOCURSORINFO layout: yStart(u16) cEnd(u16) cx(u16) attr(u16).
    /// attr == 0xFFFF means hidden; 0 means normal.
    fn vio_get_cur_type(&self, p_cur_data: u32, _hvio: u32) -> u32 {
        debug!("  VioGetCurType");
        if p_cur_data != 0 {
            let console = self.shared.console_mgr.lock_or_recover();
            let attr: u16 = if console.cursor_visible { 0 } else { 0xFFFF };
            // yStart, cEnd, cx (the default width), attr.
            let rec: Vec<u8> = [console.cursor_start as u16, console.cursor_end as u16, 0, attr]
                .iter().flat_map(|v| v.to_le_bytes()).collect();
            if self.guest_write_bytes(p_cur_data, &rec).is_none() { return ERROR_VIO_INVALID_PARMS; }
        }
        NO_ERROR
    }

    /// VioSetAnsi (ordinal 5): switch interpretation of ANSI escape sequences
    /// in `VioWrtTTY` output on (`ANSI_ON`) or off (`ANSI_OFF`); any other
    /// value is `ERROR_VIO_INVALID_PARMS`.
    fn vio_set_ansi(&self, flag: u32, _hvio: u32) -> u32 {
        debug!("  VioSetAnsi({})", flag);
        let on = match flag as u16 {
            ANSI_ON => true,
            ANSI_OFF => false,
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        self.shared.console_mgr.lock_or_recover().set_ansi(on);
        NO_ERROR
    }

    /// VioGetAnsi (ordinal 3): query ANSI support into a USHORT (`PUSHORT`
    /// in `<bsesub.h>`).
    fn vio_get_ansi(&self, p_flag: u32, _hvio: u32) -> u32 {
        debug!("  VioGetAnsi");
        if p_flag == 0 { return ERROR_VIO_INVALID_PARMS; }
        let on = self.shared.console_mgr.lock_or_recover().ansi_mode;
        if self.guest_write::<u16>(p_flag, if on { ANSI_ON } else { ANSI_OFF }).is_none() { return ERROR_VIO_INVALID_PARMS; }
        NO_ERROR
    }

    /// VioCheckCharType (ordinal 75): classify a screen cell as SBCS, DBCS lead, or DBCS trail.
    ///
    /// Scans from column 0 of the queried row left-to-right using `annotate_cells()` so
    /// mid-row queries correctly reflect the DBCS pairing state.  Writes:
    ///   0 → SBCS cell
    ///   2 → DBCS lead cell
    ///   3 → DBCS trail cell
    fn vio_check_char_type(&self, p_type: u32, row: u32, col: u32, _hvio: u32) -> u32 {
        use crate::gui::text_renderer::{annotate_cells, CellKind};
        debug!("  VioCheckCharType(p_type=0x{:08X}, row={}, col={})", p_type, row, col);
        let console = self.shared.console_mgr.lock_or_recover();
        let rows = console.rows as u32;
        let cols = console.cols as u32;
        if row >= rows { return ERROR_VIO_ROW; }
        if col >= cols { return ERROR_VIO_COL; }
        let cp = console.codepage as u32;
        let row_start = (row * cols) as usize;
        let row_bytes = &console.raw_bytes[row_start..row_start + cols as usize];
        let row_cells = &console.buffer[row_start..row_start + cols as usize];
        let kinds = annotate_cells(row_cells, row_bytes, cp, cols as u16);
        if p_type != 0 {
            let type_val: u16 = match kinds[col as usize] {
                CellKind::Sbcs     => 0,
                CellKind::DbcsLead => 2,
                CellKind::DbcsTail => 3,
            };
            if self.guest_write::<u16>(p_type, type_val).is_none() { return ERROR_VIO_INVALID_PARMS; }
        }
        NO_ERROR
    }

    /// Check a (row, col) start against the screen (`ERROR_VIO_ROW` /
    /// `ERROR_VIO_COL`), giving it as USHORTs.
    fn vio_cell(&self, row: u32, col: u32, hvio: u32) -> Result<(u16, u16), u32> {
        let console = self.vio_of(hvio);
        if row >= u32::from(console.rows) { return Err(ERROR_VIO_ROW); }
        if col >= u32::from(console.cols) { return Err(ERROR_VIO_COL); }
        Ok((row as u16, col as u16))
    }

    /// The `cb` guest bytes at `p` (as many as can be read).
    fn vio_bytes(&self, p: u32, cb: u32) -> Vec<u8> {
        (0..cb & 0xFFFF).map_while(|i| self.guest_read::<u8>(p.checked_add(i)?)).collect()
    }

    /// VioWrtCharStr (ordinal 13): write characters from (row, col) on,
    /// keeping the attributes, wrapping and stopping at the end of the screen.
    fn vio_wrt_char_str(&self, pch: u32, cb: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioWrtCharStr(cb={cb}, row={row}, col={col})");
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let data = self.vio_bytes(pch, cb);
        let cp = self.vio_codepage();
        self.vio_of(hvio).write_chars(row, col, &data, cp);
        NO_ERROR
    }

    /// VioWrtNChar (ordinal 53): write the character at `pch` `n` times
    /// from (row, col) on, keeping the attributes.
    fn vio_wrt_n_char(&self, pch: u32, n: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioWrtNChar(n={n}, row={row}, col={col})");
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let Some(ch) = self.guest_read::<u8>(pch) else { return ERROR_VIO_INVALID_PARMS };
        let data = vec![ch; (n & 0xFFFF) as usize];
        let cp = self.vio_codepage();
        self.vio_of(hvio).write_chars(row, col, &data, cp);
        NO_ERROR
    }

    /// VioReadCharStr (ordinal 30): read up to `*pcb` characters from
    /// (row, col) on; `*pcb` becomes the number read.
    fn vio_read_char_str(&self, pch: u32, pcb: u32, row: u32, col: u32, hvio: u32) -> u32 {
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let Some(max) = self.guest_read::<u16>(pcb) else { return ERROR_VIO_INVALID_PARMS };
        // The count is written back: checked as an output first.
        if !self.guest_output_ok(pcb, 2) { return ERROR_VIO_INVALID_PARMS; }
        debug!("  VioReadCharStr(cb={max}, row={row}, col={col})");
        let data = self.vio_of(hvio).read_chars(row, col, max as usize);
        if self.guest_write_bytes(pch, &data).is_none() { return ERROR_VIO_INVALID_PARMS; }
        self.write_out::<u16>(pcb, data.len() as u16);
        NO_ERROR
    }

    /// VioGetCp (ordinal 40): the VIO codepage (the process's, as
    /// `DosSetProcessCp` left it; `VioSetCp` is a stub).
    fn vio_get_cp(&self, reserved: u32, p_cp: u32) -> u32 {
        if reserved & 0xFFFF != 0 { return ERROR_VIO_INVALID_PARMS; }
        let cp = self.shared.console_mgr.lock_or_recover().codepage;
        debug!("  VioGetCp -> {cp}");
        match self.guest_write::<u16>(p_cp, cp) {
            Some(()) => NO_ERROR,
            None => ERROR_VIO_INVALID_PARMS,
        }
    }

    /// VioPopUp (ordinal 11): open the pop-up screen. `*pf_wait` bit 0 is
    /// "wait", bit 1 "transparent"; the other bits must be 0. Warpine's
    /// pop-up is the screen itself, saved and put back by `VioEndPopUp`; a
    /// second pop-up is refused with `ERROR_VIO_EXISTING_POPUP`, waiting or
    /// not (nothing else could end the first).
    fn vio_pop_up(&self, pf_wait: u32, hvio: u32) -> u32 {
        const POPUP_WAIT: u16 = 0x0001;
        const POPUP_TRANSPARENT: u16 = 0x0002;
        let Some(options) = self.guest_read::<u16>(pf_wait) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioPopUp(options=0x{options:04X})");
        if options & !(POPUP_WAIT | POPUP_TRANSPARENT) != 0 || hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_PARMS; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        if console.popup.is_some() { return ERROR_VIO_EXISTING_POPUP; }
        let saved = console.begin_popup(options & POPUP_TRANSPARENT != 0);
        console.popup = Some(saved);
        NO_ERROR
    }

    /// VioEndPopUp (ordinal 1): close the pop-up and put the screen back.
    fn vio_end_pop_up(&self, hvio: u32) -> u32 {
        debug!("  VioEndPopUp");
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        let Some(saved) = console.popup.take() else { return ERROR_VIO_NO_POPUP };
        console.end_popup(saved);
        NO_ERROR
    }

    /// VioScrLock (ordinal 23): lock the screen for the calling thread.
    /// With Warpine's single screen nothing switches it away, so the lock
    /// only keeps other threads out: `*pf_not_locked` is 1 for a thread
    /// that does not wait, `ERROR_VIO_LOCK` for one that would wait for
    /// another thread of the session.
    fn vio_scr_lock(&self, f_wait: u32, pf_not_locked: u32, hvio: u32, tid: u32) -> u32 {
        debug!("  VioScrLock(wait={f_wait})");
        let f_wait = f_wait & 0xFFFF;
        if f_wait > 1 { return ERROR_VIO_WAIT_FLAG; }
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        let status = match console.scr_lock {
            Some(owner) if owner != tid && f_wait == 1 => return ERROR_VIO_LOCK,
            Some(owner) if owner != tid => 1u8,
            _ => { console.scr_lock = Some(tid); 0 }
        };
        match self.guest_write::<u8>(pf_not_locked, status) {
            Some(()) => NO_ERROR,
            None => ERROR_VIO_INVALID_PARMS,
        }
    }

    /// VioScrUnLock (ordinal 18): release the lock this thread holds.
    fn vio_scr_unlock(&self, hvio: u32, tid: u32) -> u32 {
        debug!("  VioScrUnLock");
        if hvio & 0xFFFF != 0 { return ERROR_VIO_INVALID_HANDLE; }
        let mut console = self.shared.console_mgr.lock_or_recover();
        if console.scr_lock != Some(tid) { return ERROR_VIO_UNLOCK; }
        console.scr_lock = None;
        NO_ERROR
    }

    /// The screen's codepage, which VIO text is decoded with
    /// (`VioSetCp`, or the process's, `DosSetProcessCp`).
    pub(crate) fn vio_codepage(&self) -> u32 {
        u32::from(self.shared.console_mgr.lock_or_recover().codepage)
    }

    /// VioSetCp (ordinal 42): the screen's codepage, one Warpine knows
    /// (`ERROR_VIO_BAD_CP`), or 0 for the process's.
    fn vio_set_cp(&self, reserved: u32, cp: u32) -> u32 {
        if reserved & 0xFFFF != 0 { return ERROR_VIO_INVALID_PARMS; }
        let cp = match cp & 0xFFFF {
            0 => self.shared.active_codepage.load(std::sync::atomic::Ordering::Relaxed),
            cp if super::stubs::is_supported_codepage(cp) => cp,
            _ => return ERROR_VIO_BAD_CP,
        };
        debug!("  VioSetCp({cp})");
        self.shared.console_mgr.lock_or_recover().set_codepage(cp as u16);
        NO_ERROR
    }

    /// The `cb` and `type` of a `VioGetState` / `VioSetState` request.
    fn vio_state_header(&self, p: u32) -> Option<(u16, u16)> {
        Some((self.guest_read::<u16>(p)?, self.guest_read::<u16>(p.wrapping_add(2))?))
    }

    /// VioGetState (ordinal 49): the request at `p_state` (`cb`, `type`, …):
    /// palette registers (type 0), overscan (1) and intensity (2), as
    /// `VioSetState` left them; the hardware requests (colour registers,
    /// underline, target) are refused with `ERROR_VIO_INVALID_PARMS`.
    fn vio_get_state(&self, p_state: u32) -> u32 {
        let Some((cb, kind)) = self.vio_state_header(p_state) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioGetState(cb={cb}, type={kind})");
        let state = self.shared.console_mgr.lock_or_recover().vio_state.clone();
        let w = |off: u32, v: u16| self.guest_write::<u16>(p_state.wrapping_add(off), v);
        let done = match kind {
            VS_PALETTE => {
                let (first, count) = match self.vio_palette_range(p_state, cb) { Ok(r) => r, Err(e) => return e };
                state.palette[first..first + count].iter().zip(0u32..).all(|(&c, i)| w(6 + 2 * i, c).is_some())
            }
            VS_OVERSCAN | VS_INTENSITY => {
                if cb != STATE_HEADER { return ERROR_VIO_INVALID_LENGTH; }
                w(4, if kind == VS_INTENSITY { state.intensity } else { state.overscan }).is_some()
            }
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        if done { NO_ERROR } else { ERROR_VIO_INVALID_PARMS }
    }

    /// VioSetState (ordinal 51): set what `VioGetState` reports — palette
    /// registers, the overscan colour, blink or bright backgrounds (0 / 1);
    /// other types are refused. The renderer does not act on them.
    fn vio_set_state(&self, p_state: u32) -> u32 {
        let Some((cb, kind)) = self.vio_state_header(p_state) else { return ERROR_VIO_INVALID_PARMS };
        debug!("  VioSetState(cb={cb}, type={kind})");
        let r = |off: u32| self.guest_read::<u16>(p_state.wrapping_add(off));
        match kind {
            VS_PALETTE => {
                let (first, count) = match self.vio_palette_range(p_state, cb) { Ok(r) => r, Err(e) => return e };
                let Some(colors) = (0..count as u32).map(|i| r(6 + 2 * i)).collect::<Option<Vec<u16>>>() else {
                    return ERROR_VIO_INVALID_PARMS;
                };
                self.shared.console_mgr.lock_or_recover().vio_state.palette[first..first + count].copy_from_slice(&colors);
            }
            VS_OVERSCAN | VS_INTENSITY => {
                if cb != STATE_HEADER { return ERROR_VIO_INVALID_LENGTH; }
                let Some(v) = r(4) else { return ERROR_VIO_INVALID_PARMS };
                let mut console = self.shared.console_mgr.lock_or_recover();
                if kind == VS_OVERSCAN {
                    console.vio_state.overscan = v;
                } else if v <= 1 {
                    console.vio_state.intensity = v;
                } else {
                    return ERROR_VIO_INVALID_PARMS;
                }
            }
            _ => return ERROR_VIO_INVALID_PARMS,
        }
        NO_ERROR
    }

    /// A `VIOPALSTATE`'s first register and count: `cb` must hold the
    /// header and at least one colour, and the registers must exist.
    fn vio_palette_range(&self, p_state: u32, cb: u16) -> Result<(usize, usize), u32> {
        const PALETTE_REGISTERS: usize = 16;
        if cb < STATE_HEADER + 2 || !cb.is_multiple_of(2) { return Err(ERROR_VIO_INVALID_LENGTH); }
        let first = usize::from(self.guest_read::<u16>(p_state.wrapping_add(4)).ok_or(ERROR_VIO_INVALID_PARMS)?);
        let count = usize::from((cb - STATE_HEADER) / 2);
        if first + count > PALETTE_REGISTERS { return Err(ERROR_VIO_INVALID_PARMS); }
        Ok((first, count))
    }

    /// VioGetConfig (ordinal 46): get video adapter configuration.
    fn vio_get_config(&self, _config_id: u32, p_config: u32) -> u32 {
        debug!("  VioGetConfig");
        if p_config != 0 {
            // VIOCONFIGINFO struct (minimal): cb 10, adapter VGA (3), display
            // VGA colour (3), adapter memory 64 KB.
            let mut rec = Vec::with_capacity(10);
            for v in [10u16, 3, 3] { rec.extend(v.to_le_bytes()); }
            rec.extend(0x10000u32.to_le_bytes());
            if self.guest_write_bytes(p_config, &rec).is_none() { return ERROR_VIO_INVALID_PARMS; }
        }
        NO_ERROR
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, ApiResult};
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::mutex_ext::MutexExt;
    use super::super::constants::{ANSI_OFF, ERROR_VIO_COL, ERROR_VIO_INVALID_PARMS, ERROR_VIO_ROW, NO_ERROR};

    /// A string running off the top of the address space is cut there: no
    /// address overflow, and no billions of failing reads for a huge count.
    #[test]
    fn test_vio_strings_at_the_top_of_memory() {
        let loader = Loader::new_mock();
        assert_eq!(loader.vio_wrt_tty(u32::MAX - 1, u32::MAX, 0), 0);
        assert_eq!(loader.vio_wrt_char_str_att(u32::MAX - 1, 16, 0, 0, 0, 0), 0);
    }

    /// Write `args` to the Pascal call stack at `esp`: last arg at esp+4,
    /// second-to-last at esp+8, etc. (matches OS/2 Pascal calling convention).
    fn write_stack(loader: &Loader, esp: u32, args: &[u32]) {
        for (i, &arg) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, arg).unwrap();
        }
    }

    /// ADR-0193 rule 6: VIO queries whose output cannot be written fail
    /// with ERROR_VIO_INVALID_PARMS; VioGetCurPos writes neither output
    /// when one of the two cannot take it.
    #[test]
    fn vio_queries_with_an_unwritable_output_fail() {
        const BAD: u32 = 0xFFFF_FFF0;
        let loader = Loader::new_mock();
        assert_eq!(loader.vio_get_mode(BAD, 0), ERROR_VIO_INVALID_PARMS);
        assert_eq!(loader.vio_get_cur_type(BAD, 0), ERROR_VIO_INVALID_PARMS);
        assert_eq!(loader.vio_get_config(0, BAD), ERROR_VIO_INVALID_PARMS);
        assert_eq!(loader.vio_get_ansi(BAD, 0), ERROR_VIO_INVALID_PARMS);
        loader.guest_write::<u16>(0x2000, 0xBEEF).unwrap();
        assert_eq!(loader.vio_get_cur_pos(0x2000, BAD, 0), ERROR_VIO_INVALID_PARMS);
        assert_eq!(loader.guest_read::<u16>(0x2000), Some(0xBEEF), "the row was not written");
        assert_eq!(loader.vio_get_cur_pos(0x2000, 0x2002, 0), NO_ERROR);
    }

    #[test]
    fn test_vio_get_mode_writes_viomodeinfo() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_mode: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        // VioGetMode(pMode, hvio) → ESP+4=hvio, +8=pMode
        write_stack(&loader, esp, &[/*hvio*/0, /*pMode*/p_mode]);

        let result = loader.handle_viocalls(&mut vcpu, 0, 21);
        assert!(matches!(result, ApiResult::Normal(0)));

        // VIOMODEINFO: cb=12, fbType=1 (text), color=4 (16-colour)
        assert_eq!(loader.guest_read::<u16>(p_mode).unwrap(),     12);  // cb
        assert_eq!(loader.guest_read::<u8>(p_mode.wrapping_add(2)).unwrap(),   1);  // fbType
        assert_eq!(loader.guest_read::<u8>(p_mode.wrapping_add(3)).unwrap(),   4);  // color
        // cols/rows are terminal-dependent; just check they are sane values
        let cols = loader.guest_read::<u16>(p_mode.wrapping_add(4)).unwrap();
        let rows = loader.guest_read::<u16>(p_mode.wrapping_add(6)).unwrap();
        assert!(cols >= 80, "cols={cols}");
        assert!(rows >= 25, "rows={rows}");
        // hres = cols*8, vres = rows*16
        assert_eq!(loader.guest_read::<u16>(p_mode.wrapping_add(8)).unwrap(),  cols * 8);
        assert_eq!(loader.guest_read::<u16>(p_mode.wrapping_add(10)).unwrap(), rows * 16);
    }

    #[test]
    fn test_vio_get_mode_null_ptr_is_noop() {
        // p_mode == 0 → handler must not write anything (no panic/OOB)
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        write_stack(&loader, esp, &[0, 0]); // hvio=0, pMode=0 (null)
        let result = loader.handle_viocalls(&mut vcpu, 0, 21);
        assert!(matches!(result, ApiResult::Normal(0)));
    }

    #[test]
    fn test_vio_set_and_get_cur_pos() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;

        // VioSetCurPos(row=5, col=10, hvio=0) → ESP+4=hvio, +8=col, +12=row
        write_stack(&loader, esp, &[0, 10, 5]);
        loader.handle_viocalls(&mut vcpu, 0, 15);

        // VioGetCurPos(pRow, pCol, hvio) → ESP+4=hvio, +8=pCol, +12=pRow
        let p_row: u32 = 0x2000;
        let p_col: u32 = 0x2002;
        write_stack(&loader, esp, &[0, p_col, p_row]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 9);
        assert!(matches!(result, ApiResult::Normal(0)));

        assert_eq!(loader.guest_read::<u16>(p_row).unwrap(), 5);
        assert_eq!(loader.guest_read::<u16>(p_col).unwrap(), 10);
    }

    /// Code review 2026-12-03: positions outside the screen are
    /// ERROR_VIO_ROW / ERROR_VIO_COL, N-cell writes continue on the next
    /// row and stop at the screen's end, and VioWrtTTY's count is a USHORT.
    #[test]
    fn vio_rows_and_columns_are_checked_and_writes_wrap() {
        let loader = Loader::new_mock();
        assert_eq!(loader.vio_set_cur_pos(25, 0, 0), ERROR_VIO_ROW);
        assert_eq!(loader.vio_set_cur_pos(0, 80, 0), ERROR_VIO_COL);
        assert_eq!(loader.vio_set_cur_pos(24, 79, 0), NO_ERROR);
        let p_cell = 0x2000;
        loader.guest_write_bytes(p_cell, b"X\x1F").unwrap();
        assert_eq!(loader.vio_wrt_n_cell(p_cell, 4, 0, 78, 0), NO_ERROR);
        assert_eq!(loader.vio_wrt_n_cell(p_cell, 4, 0, 80, 0), ERROR_VIO_COL);
        {
            let c = loader.shared.console_mgr.lock_or_recover();
            assert_eq!((c.buffer[78].0, c.buffer[79].0, c.buffer[80].0, c.buffer[81].0), ('X', 'X', 'X', 'X'), "wrapped");
            assert_eq!(c.buffer[82].0, ' ');
        }
        assert_eq!(loader.vio_wrt_n_attr(p_cell + 1, 1000, 24, 79, 0), NO_ERROR, "stops at the screen's end");
        // 0x10003: three bytes, not 64 K more.
        loader.guest_write_bytes(0x3000, b"abc").unwrap();
        assert_eq!(loader.vio_wrt_tty(0x3000, 0x1_0003, 0), NO_ERROR);
    }

    #[test]
    fn test_vio_wrt_tty_null_or_zero_len_is_noop() {
        // Both null pointer and zero length should return NO_ERROR without panic
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;

        // pStr=NULL, len=0
        write_stack(&loader, esp, &[0, 0, 0]); // hvio, len, pStr
        let result = loader.handle_viocalls(&mut vcpu, 0, 19);
        assert!(matches!(result, ApiResult::Normal(0)));
    }

    #[test]
    fn test_vio_get_config_writes_struct() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32      = 0x1000;
        let p_config: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        // VioGetConfig(reserved, pConfig, hvio) → ESP+4=hvio, +8=pConfig, +12=reserved
        write_stack(&loader, esp, &[0, p_config, 0]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 46);
        assert!(matches!(result, ApiResult::Normal(0)));

        assert_eq!(loader.guest_read::<u16>(p_config).unwrap(),     10); // cb
        assert_eq!(loader.guest_read::<u16>(p_config.wrapping_add(2)).unwrap(),  3); // VGA adapter
        assert_eq!(loader.guest_read::<u16>(p_config.wrapping_add(4)).unwrap(),  3); // VGA color display
    }

    /// VioScrollDn (ordinal 47): dispatch must call the real implementation, not a stub.
    /// Ordinal 47 matches VIO16SCROLLDN in the Open Watcom import library snapshot.
    #[test]
    fn test_vio_scroll_dn_ordinal_and_arg_bytes() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;

        // VioScrollDn(ulr, ulc, lrr, lrc, n, pCell, hvio)
        // Pascal layout (last arg at esp+4): hvio, pCell, n, lrc, lrr, ulc, ulr
        write_stack(&loader, esp, &[/*hvio*/0, /*pCell*/0, /*n*/2, /*lrc*/79, /*lrr*/24, /*ulc*/0, /*ulr*/0]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 47);
        // Must return NO_ERROR (not a stub panic/wrong ordinal)
        assert!(matches!(result, ApiResult::Normal(0)));

        // Arg-byte count must match VioScrollDn's 7 args × 4 bytes = 28,
        // so the vCPU loop adjusts rsp by 28.
        assert_eq!(loader.viocalls_arg_bytes(47), 28,
            "Wrong arg-byte count for VioScrollDn (ordinal 47): stack corruption bug");
    }

    /// VioScrollUp/VioScrollDn: pCell pointer is read and used as fill char+attr.
    #[test]
    fn test_vio_scroll_up_p_cell_fill() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_cell: u32 = 0x3000;
        vcpu.regs.rsp = esp as u64;

        // Write a custom fill cell: '.' (0x2E) with attr 0x4F (white on red)
        loader.guest_write::<u8>(p_cell,     b'.').unwrap();
        loader.guest_write::<u8>(p_cell.wrapping_add(1), 0x4F).unwrap();

        // Seed row 1 with some content, then scroll it up so row 0 gets it
        // and the bottom (row 24) should be filled with '.' / 0x4F.
        {
            let mut con = loader.shared.console_mgr.lock_or_recover();
            con.enable_sdl_mode(); // fix to 80x25
            let cols = con.cols as usize;
            con.buffer[cols] = ('Z', 0x07); // row 1, col 0
        }

        // VioScrollUp(ulr=0, ulc=0, lrr=24, lrc=79, n=1, pCell=p_cell, hvio=0)
        // Pascal layout: hvio, pCell, n, lrc, lrr, ulc, ulr
        write_stack(&loader, esp, &[/*hvio*/0, /*pCell*/p_cell, /*n*/1, /*lrc*/79, /*lrr*/24, /*ulc*/0, /*ulr*/0]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 7);
        assert!(matches!(result, ApiResult::Normal(0)));

        let con = loader.shared.console_mgr.lock_or_recover();
        // Row 0 should now contain what was in row 1
        assert_eq!(con.buffer[0], ('Z', 0x07), "row 0 should have row-1 content after scroll-up");
        // Last row should be filled with the custom fill cell
        let last_row_start = 24 * con.cols as usize;
        assert_eq!(con.buffer[last_row_start], ('.', 0x4F), "bottom row should be filled with pCell value");
    }

    /// VioScrollDn with pCell: fill row at top with the custom cell.
    #[test]
    fn test_vio_scroll_dn_p_cell_fill() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_cell: u32 = 0x3000;
        vcpu.regs.rsp = esp as u64;

        loader.guest_write::<u8>(p_cell,     b'*').unwrap();
        loader.guest_write::<u8>(p_cell.wrapping_add(1), 0x1A).unwrap(); // green on blue

        {
            let mut con = loader.shared.console_mgr.lock_or_recover();
            con.enable_sdl_mode();
            con.buffer[0] = ('Q', 0x07); // row 0, col 0
        }

        // VioScrollDn: row 0 → row 1, top row filled with '*'/0x1A
        write_stack(&loader, esp, &[/*hvio*/0, /*pCell*/p_cell, /*n*/1, /*lrc*/79, /*lrr*/24, /*ulc*/0, /*ulr*/0]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 47);
        assert!(matches!(result, ApiResult::Normal(0)));

        let con = loader.shared.console_mgr.lock_or_recover();
        let cols = con.cols as usize;
        assert_eq!(con.buffer[cols], ('Q', 0x07), "row 1 should have row-0 content after scroll-dn");
        assert_eq!(con.buffer[0], ('*', 0x1A), "top row should be filled with pCell value");
    }

    #[test]
    fn test_vio_get_cur_type_reflects_set() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32        = 0x1000;
        let p_cur_data: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;

        // Set cursor to yStart=6, cEnd=7, attr=0 (visible block)
        loader.guest_write::<u16>(p_cur_data,     6).unwrap();   // yStart
        loader.guest_write::<u16>(p_cur_data.wrapping_add(2), 7).unwrap();   // cEnd
        loader.guest_write::<u16>(p_cur_data.wrapping_add(4), 0).unwrap();   // cx
        loader.guest_write::<u16>(p_cur_data.wrapping_add(6), 0).unwrap();   // attr = visible
        write_stack(&loader, esp, &[0, p_cur_data]); // hvio=0, pCurInfo=p_cur_data
        loader.handle_viocalls(&mut vcpu, 0, 32);  // VioSetCurType

        // Now read it back with VioGetCurType (ordinal 27)
        let p_out: u32 = 0x3000;
        write_stack(&loader, esp, &[0, p_out]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 27);
        assert!(matches!(result, ApiResult::Normal(0)));

        assert_eq!(loader.guest_read::<u16>(p_out).unwrap(),     6,      "yStart");
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(2)).unwrap(), 7,      "cEnd");
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(6)).unwrap(), 0,      "attr (visible)");

        // Hide cursor via VioSetCurType (attr = 0xFFFF)
        loader.guest_write::<u16>(p_cur_data.wrapping_add(6), 0xFFFF).unwrap();
        write_stack(&loader, esp, &[0, p_cur_data]);
        loader.handle_viocalls(&mut vcpu, 0, 32);

        // VioGetCurType should now report hidden
        write_stack(&loader, esp, &[0, p_out]);
        loader.handle_viocalls(&mut vcpu, 0, 27);
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(6)).unwrap(), 0xFFFF, "attr (hidden)");
    }

    #[test]
    fn test_vio_set_mode_resizes_console() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_mode: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;

        // Build a VIOMODEINFO: cb=12, fbType=1 (text), color=4, cols=132, rows=50
        loader.guest_write::<u16>(p_mode,      12).unwrap(); // cb
        loader.guest_write::<u8>(p_mode.wrapping_add(2),    1).unwrap(); // fbType = text
        loader.guest_write::<u8>(p_mode.wrapping_add(3),    4).unwrap(); // color = 16
        loader.guest_write::<u16>(p_mode.wrapping_add(4), 132).unwrap(); // cols
        loader.guest_write::<u16>(p_mode.wrapping_add(6),  50).unwrap(); // rows

        // VioSetMode(pMode, hvio) → ESP+4=hvio, +8=pMode
        write_stack(&loader, esp, &[/*hvio*/0, /*pMode*/p_mode]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 22);
        assert!(matches!(result, super::super::ApiResult::Normal(0)));

        let con = loader.shared.console_mgr.lock_or_recover();
        assert_eq!(con.cols, 132, "cols should be updated to 132");
        assert_eq!(con.rows, 50,  "rows should be updated to 50");
        assert_eq!(con.buffer.len(), 132 * 50, "buffer resized");
    }

    #[test]
    fn test_vio_set_mode_invalid_type_rejected() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_mode: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;

        // fbType = 0 (graphics mode) — not supported
        loader.guest_write::<u16>(p_mode,     12).unwrap();
        loader.guest_write::<u8>(p_mode.wrapping_add(2),   0).unwrap(); // graphics
        loader.guest_write::<u8>(p_mode.wrapping_add(3),   4).unwrap();
        loader.guest_write::<u16>(p_mode.wrapping_add(4), 80).unwrap();
        loader.guest_write::<u16>(p_mode.wrapping_add(6), 25).unwrap();
        write_stack(&loader, esp, &[0, p_mode]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 22);
        assert!(!matches!(result, super::super::ApiResult::Normal(0)),
            "graphics mode must be rejected");
    }

    #[test]
    fn test_vio_set_mode_roundtrip_via_get_mode() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_mode: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;

        // Set 40×12
        loader.guest_write::<u16>(p_mode,     12).unwrap();
        loader.guest_write::<u8>(p_mode.wrapping_add(2),   1).unwrap();
        loader.guest_write::<u8>(p_mode.wrapping_add(3),   4).unwrap();
        loader.guest_write::<u16>(p_mode.wrapping_add(4), 40).unwrap();
        loader.guest_write::<u16>(p_mode.wrapping_add(6), 12).unwrap();
        write_stack(&loader, esp, &[0, p_mode]);
        loader.handle_viocalls(&mut vcpu, 0, 22);

        // Read back with VioGetMode
        let p_out: u32 = 0x3000;
        write_stack(&loader, esp, &[0, p_out]);
        let result = loader.handle_viocalls(&mut vcpu, 0, 21);
        assert!(matches!(result, super::super::ApiResult::Normal(0)));
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(4)).unwrap(), 40);
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(6)).unwrap(), 12);
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(8)).unwrap(),  40 * 8);
        assert_eq!(loader.guest_read::<u16>(p_out.wrapping_add(10)).unwrap(), 12 * 16);
    }

    #[test]
    fn test_vio_ansi_set_and_get() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32    = 0x1000;
        let p_flag: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;

        // VioSetAnsi(mode=1, hvio=0)
        write_stack(&loader, esp, &[0, 1]);
        loader.handle_viocalls(&mut vcpu, 0, 5);

        // VioGetAnsi(pMode, hvio=0)
        write_stack(&loader, esp, &[0, p_flag]);
        loader.handle_viocalls(&mut vcpu, 0, 3);
        assert_eq!(loader.guest_read::<u32>(p_flag).unwrap(), 1);

        // VioSetAnsi(mode=0)
        write_stack(&loader, esp, &[0, 0]);
        loader.handle_viocalls(&mut vcpu, 0, 5);
        loader.handle_viocalls(&mut vcpu, 0, 3); // VioGetAnsi again (same p_flag)
        write_stack(&loader, esp, &[0, p_flag]);
        loader.handle_viocalls(&mut vcpu, 0, 3);
        assert_eq!(loader.guest_read::<u32>(p_flag).unwrap(), 0);
    }

    #[test]
    fn test_vio_get_ansi_writes_a_ushort_and_set_ansi_rejects_bad_values() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        let p_flag: u32 = 0x2000;
        vcpu.regs.rsp = esp as u64;
        loader.guest_write::<u32>(p_flag, 0xAAAA_AAAA).unwrap();
        write_stack(&loader, esp, &[0, p_flag]);
        assert!(matches!(loader.handle_viocalls(&mut vcpu, 0, 3), super::super::ApiResult::Normal(0)));
        // ANSI is on by default; only the USHORT is written.
        assert_eq!(loader.guest_read::<u32>(p_flag).unwrap(), 0xAAAA_0001);
        write_stack(&loader, esp, &[0, 2]);
        assert!(matches!(loader.handle_viocalls(&mut vcpu, 0, 5),
                         super::super::ApiResult::Normal(ERROR_VIO_INVALID_PARMS)));
        assert!(loader.shared.console_mgr.lock().unwrap().ansi_mode, "unchanged");
    }

    /// VioWrtTTY carries out ANSI sequences while ANSI is on and shows them
    /// as characters while it is off.
    #[test]
    fn test_vio_wrt_tty_interprets_ansi_only_when_on() {
        let loader = Loader::new_mock();
        loader.shared.console_mgr.lock().unwrap().enable_sdl_mode();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        let text: u32 = 0x3000;
        vcpu.regs.rsp = esp as u64;
        let s = b"ab\x1b[2Jc";
        loader.guest_write_bytes(text, s).unwrap();
        // VioWrtTTY(psz, cb, hvio) → ESP+4=hvio, +8=cb, +12=psz
        write_stack(&loader, esp, &[0, s.len() as u32, text]);
        loader.handle_viocalls(&mut vcpu, 0, 19);
        {
            let c = loader.shared.console_mgr.lock().unwrap();
            assert_eq!(c.buffer[0].0, 'c', "screen cleared, then c at the top left");
            assert_eq!(c.buffer[1].0, ' ');
            assert_eq!((c.cursor_row, c.cursor_col), (0, 1));
        }
        write_stack(&loader, esp, &[0, ANSI_OFF as u32]);
        loader.handle_viocalls(&mut vcpu, 0, 5);
        write_stack(&loader, esp, &[0, s.len() as u32, text]);
        loader.handle_viocalls(&mut vcpu, 0, 19);
        let c = loader.shared.console_mgr.lock().unwrap();
        let row: String = c.buffer[..10].iter().map(|cell| cell.0).collect();
        assert_eq!(row, "cab\u{1b}[2Jc  ", "the sequence is written as characters");
    }

    // ── VioCheckCharType ──────────────────────────────────────────────────────

    #[test]
    fn test_vio_check_char_type_sbcs_returns_zero() {
        let loader = Loader::new_mock();
        // Default codepage is CP437 (SBCS) — every cell must be type 0.
        let p_type: u32 = 0x2000;
        assert_eq!(loader.vio_check_char_type(p_type, 0, 0, 0), 0);
        assert_eq!(loader.guest_read::<u16>(p_type), Some(0));
    }

    #[test]
    fn test_vio_check_char_type_dbcs_lead_and_trail() {
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(936, Ordering::Relaxed);
        // Plant a CP936 DBCS pair (0xC4 0xE3) at row 0, col 0.
        {
            let mut console = loader.shared.console_mgr.lock_or_recover();
            console.codepage = 936;
            console.raw_bytes[0] = 0xC4;
            console.raw_bytes[1] = 0xE3;
        }
        let p_type: u32 = 0x2000;
        // Col 0 = DBCS lead → type 2
        assert_eq!(loader.vio_check_char_type(p_type, 0, 0, 0), 0);
        assert_eq!(loader.guest_read::<u16>(p_type), Some(2));
        // Col 1 = DBCS tail → type 3
        assert_eq!(loader.vio_check_char_type(p_type, 0, 1, 0), 0);
        assert_eq!(loader.guest_read::<u16>(p_type), Some(3));
    }

    /// Code review 2026-12-08: VioReadCellStr gives back the bytes a
    /// program wrote, a DBCS character's lead and trail in their cells, and
    /// refuses a start past the screen.
    #[test]
    fn vio_read_cell_str_gives_the_bytes_written() {
        let loader = Loader::new_mock();
        let (rows, cols) = {
            let mut console = loader.shared.console_mgr.lock_or_recover();
            console.write_cell_str(2, 0, &[(0xC4, 0x1E), (0xE3, 0x1E), (b'A', 0x70)], 936);
            (console.rows as u32, console.cols as u32)
        };
        let (buf, pcb) = (0x2000u32, 0x2100u32);
        loader.guest_write::<u16>(pcb, 6).unwrap();
        assert_eq!(loader.vio_read_cell_str(buf, pcb, 2, 0, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(pcb), Some(6));
        assert_eq!(loader.guest_read_bytes(buf, 6).unwrap(), [0xC4, 0x1E, 0xE3, 0x1E, b'A', 0x70]);
        loader.guest_write::<u16>(pcb, 6).unwrap();
        assert_eq!(loader.vio_read_cell_str(buf, pcb, rows, 0, 0), ERROR_VIO_ROW);
        assert_eq!(loader.vio_read_cell_str(buf, pcb, 0, cols, 0), ERROR_VIO_COL);
        // From the last cell: one cell, then the end of the screen.
        loader.guest_write::<u16>(pcb, 100).unwrap();
        assert_eq!(loader.vio_read_cell_str(buf, pcb, rows - 1, cols - 1, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(pcb), Some(2));
    }

    #[test]
    fn test_vio_check_char_type_oob_row_returns_error() {
        let loader = Loader::new_mock();
        let rows = loader.shared.console_mgr.lock_or_recover().rows;
        // row >= rows is out of bounds.
        assert_ne!(loader.vio_check_char_type(0x2000, rows as u32, 0, 0), 0);
    }

    /// VioWrtCellStr (ordinal 10): dispatched with the Pascal layout, and its
    /// arg-byte count must be 20 (5 args × 4 bytes).
    #[test]
    fn test_vio_wrt_cell_str_dispatch_and_arg_bytes() {
        let loader = Loader::new_mock();
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;

        // VioWrtCellStr(pchCells, cb, usRow, usCol, hvio)
        // Pascal layout (last arg at esp+4): hvio, usCol, usRow, cb, pchCells
        write_stack(&loader, esp, &[/*hvio*/0, /*usCol*/0u32, /*usRow*/0u32, /*cb*/2u32, /*pchCells*/0x3000u32]);

        // Ordinal 10 (Open Watcom VIOCALLS.LIB os2v2 ordinal)
        let result = loader.handle_viocalls(&mut vcpu, 0, 10);
        assert!(matches!(result, ApiResult::Normal(0)), "VioWrtCellStr (ord 10) must return NO_ERROR");
        assert_eq!(loader.viocalls_arg_bytes(10), 20,
            "Wrong arg-byte count for VioWrtCellStr (ordinal 10): stack corruption bug");
    }

    /// VioCheckCharType is VIOCALLS 75 (os2386.lib VIO16CHECKCHARTYPE,
    /// <bseord.h> ORD_VIOCHECKCHARTYPE): Pascal arg-byte count 16 (4 args ×
    /// 4 bytes); 39 is not a VIOCALLS export.
    #[test]
    fn test_vio_check_char_type_ordinal_and_arg_bytes() {
        let loader = Loader::new_mock();
        assert_eq!(loader.viocalls_arg_bytes(75), 16);
        assert_eq!(loader.viocalls_arg_bytes(39), 0, "39 is not VioCheckCharType");
    }

    /// VioWrtCellStr writes cells, wraps to the next row, stops at the end
    /// of the screen, and VioCheckCharType then sees a CP932 pair.
    #[test]
    fn test_vio_wrt_cell_str_wraps_and_feeds_check_char_type() {
        use crate::loader::constants::{ERROR_VIO_COL, ERROR_VIO_ROW, NO_ERROR};
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(932, std::sync::atomic::Ordering::Relaxed);
        let (rows, cols) = {
            let mut c = loader.shared.console_mgr.lock_or_recover();
            c.enable_sdl_mode();
            c.codepage = 932;
            (c.rows as u32, c.cols as u32)
        };
        let p = 0x3000u32;
        // SJIS あ (0x82 0xA0) then 'A', starting at the last column of row 1.
        loader.guest_write_bytes(p, &[0x82, 0x07, 0xA0, 0x07, b'A', 0x1E]).unwrap();
        assert_eq!(loader.vio_wrt_cell_str(p, 6, 1, cols - 1, 0), NO_ERROR);
        {
            let c = loader.shared.console_mgr.lock_or_recover();
            let at = |r: u32, col: u32| (r * cols + col) as usize;
            assert_eq!(c.raw_bytes[at(1, cols - 1)], 0x82);
            assert_eq!(c.raw_bytes[at(2, 0)], 0xA0, "wrapped to the next row");
            assert_eq!(c.buffer[at(2, 1)], ('A', 0x1E));
        }
        let pt = 0x2000u32;
        assert_eq!(loader.vio_check_char_type(pt, 2, 1, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(pt), Some(0), "SBCS");
        // Write a pair at row 3, col 0 and classify it.
        loader.guest_write_bytes(p, &[0x82, 0x07, 0xA0, 0x07]).unwrap();
        assert_eq!(loader.vio_wrt_cell_str(p, 4, 3, 0, 0), NO_ERROR);
        assert_eq!(loader.vio_check_char_type(pt, 3, 0, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(pt), Some(2), "DBCS lead");
        assert_eq!(loader.vio_check_char_type(pt, 3, 1, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(pt), Some(3), "DBCS trail");
        // The end of the screen stops the write; a start outside fails.
        assert_eq!(loader.vio_wrt_cell_str(p, 4, rows - 1, cols - 1, 0), NO_ERROR);
        assert_eq!(loader.vio_wrt_cell_str(p, 4, rows, 0, 0), ERROR_VIO_ROW);
        assert_eq!(loader.vio_wrt_cell_str(p, 4, 0, cols, 0), ERROR_VIO_COL);
    }

    /// Every VIOCALLS and KBDCALLS ordinal of the def has its Pascal
    /// argument size: the callee removes the arguments, and an ordinal
    /// without a size would leave them on the caller's stack.
    /// VioPrtSc and VioPrtScToggle are the session manager's: a program
    /// gets ERROR_VIO_SMG_ONLY (VIO reference).
    #[test]
    fn print_screen_calls_are_the_session_managers() {
        let loader = Loader::new_mock();
        assert_eq!(loader.viocalls_with(1, 8, &|_| 0), super::super::constants::ERROR_VIO_SMG_ONLY);
        assert_eq!(loader.viocalls_with(1, 50, &|_| 0), super::super::constants::ERROR_VIO_SMG_ONLY);
    }

    #[test]
    fn every_vio_and_kbd_ordinal_has_its_argument_size() {
        let loader = Loader::new_mock();
        let def = include_str!("../../targets/os2api.def");
        let mut missing = Vec::new();
        for line in def.lines().filter(|l| !l.starts_with('#')) {
            let Some((module, ordinal)) = line.split_whitespace().next().and_then(|e| e.split_once('.')) else { continue };
            let Ok(ordinal) = ordinal.parse::<u32>() else { continue };
            let bytes = match module {
                "VIOCALLS" => loader.viocalls_arg_bytes(ordinal),
                "KBDCALLS" => loader.kbdcalls_arg_bytes(ordinal),
                _ => continue,
            };
            // KbdSetFgnd takes no arguments.
            if bytes == 0 && line.split_whitespace().nth(1) != Some("KbdSetFgnd") { missing.push(line.to_owned()); }
        }
        assert!(missing.is_empty(), "no argument size for {missing:?}");
    }

    /// VioReadCharStr writes what it read and its count; VioPopUp refuses
    /// reserved option bits; VioGetState answers the palette.
    #[test]
    fn vio_read_char_str_popup_options_and_palette() {
        use super::super::constants::{NO_ERROR, ERROR_VIO_NO_POPUP};
        let loader = Loader::new_mock();
        loader.shared.console_mgr.lock_or_recover().sdl_mode = true;
        let buf = 0x0020_0000;
        let pcb = buf + 0x100;
        loader.shared.console_mgr.lock_or_recover().write_chars(0, 0, b"abc", 437);
        loader.guest_write::<u16>(pcb, 3).unwrap();
        assert_eq!(loader.vio_read_char_str(buf, pcb, 0, 0, 0), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(pcb), Some(3));
        assert_eq!((0..3).map(|i| loader.guest_read::<u8>(buf + i).unwrap()).collect::<Vec<_>>(), b"abc");
        loader.guest_write::<u16>(buf, 0x0004).unwrap();
        assert_eq!(loader.vio_pop_up(buf, 0), ERROR_VIO_INVALID_PARMS, "a reserved bit");
        assert_eq!(loader.vio_end_pop_up(0), ERROR_VIO_NO_POPUP);
        // VIOPALSTATE for registers 6 and 7.
        for (off, v) in [(0u32, 10u16), (2, 0), (4, 6)] { loader.guest_write::<u16>(buf + off, v).unwrap(); }
        assert_eq!(loader.vio_get_state(buf), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(buf.wrapping_add(6)), Some(0x14));
        assert_eq!(loader.guest_read::<u16>(buf.wrapping_add(8)), Some(0x07));
        for (off, v) in [(0u32, 10u16), (2, 0), (4, 15)] { loader.guest_write::<u16>(buf + off, v).unwrap(); }
        assert_eq!(loader.vio_get_state(buf), ERROR_VIO_INVALID_PARMS, "past register 15");
        for (off, v) in [(0u32, 6u16), (2, 3)] { loader.guest_write::<u16>(buf + off, v).unwrap(); }
        assert_eq!(loader.vio_get_state(buf), ERROR_VIO_INVALID_PARMS, "colour registers are refused");
    }

    /// VioSetCp changes the codepage VIO text is decoded with; VioSetState
    /// keeps what VioGetState reports.
    #[test]
    fn vio_set_cp_and_set_state() {
        use super::super::constants::{NO_ERROR, ERROR_VIO_BAD_CP, ERROR_VIO_INVALID_LENGTH};
        let loader = Loader::new_mock();
        assert_eq!(loader.vio_set_cp(0, 12345), ERROR_VIO_BAD_CP);
        assert_eq!(loader.vio_set_cp(1, 850), ERROR_VIO_INVALID_PARMS, "the reserved word");
        assert_eq!(loader.vio_set_cp(0, 850), NO_ERROR);
        assert_eq!(loader.vio_codepage(), 850);
        let p = 0x0020_0000;
        // VIOPALSTATE: registers 2 and 3 set, then read back.
        for (off, v) in [(0u32, 10u16), (2, 0), (4, 2), (6, 0x11), (8, 0x22)] { loader.guest_write::<u16>(p + off, v).unwrap(); }
        assert_eq!(loader.vio_set_state(p), NO_ERROR);
        for (off, v) in [(6u32, 0u16), (8, 0)] { loader.guest_write::<u16>(p + off, v).unwrap(); }
        assert_eq!(loader.vio_get_state(p), NO_ERROR);
        assert_eq!((loader.guest_read::<u16>(p.wrapping_add(6)), loader.guest_read::<u16>(p.wrapping_add(8))), (Some(0x11), Some(0x22)));
        // VIOINTENSITY: blink (0) kept; 2 refused; a wrong cb refused.
        for (off, v) in [(0u32, 6u16), (2, 2), (4, 0)] { loader.guest_write::<u16>(p + off, v).unwrap(); }
        assert_eq!(loader.vio_set_state(p), NO_ERROR);
        assert_eq!(loader.vio_get_state(p), NO_ERROR);
        assert_eq!(loader.guest_read::<u16>(p.wrapping_add(4)), Some(0));
        loader.guest_write::<u16>(p.wrapping_add(4), 2).unwrap();
        assert_eq!(loader.vio_set_state(p), ERROR_VIO_INVALID_PARMS);
        loader.guest_write::<u16>(p, 8).unwrap();
        assert_eq!(loader.vio_set_state(p), ERROR_VIO_INVALID_LENGTH);
    }
}
