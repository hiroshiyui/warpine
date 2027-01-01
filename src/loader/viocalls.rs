// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 VIOCALLS (Video I/O) API implementations.

use super::vm_backend::VcpuBackend;
use log::{debug, warn};

use super::constants::*;
use super::mutex_ext::MutexExt;
use super::vio_text::ScrollDir;
use super::vio_fullscreen::FsWaitKind;
use super::vio_mode::{self, CursorType, TextMode};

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
    /// (`far16_sub.rs`).
    pub(crate) fn viocalls_with(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> u32 {
        // The screen's handle is 0, any other a presentation space's
        // (avio.rs); it is the last parameter, at offset 4, of the calls
        // these lists name.
        if let Some(rc) = self.vio_handle_refusal(ordinal, read_stack(4)) { return rc; }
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
            // Replacing VIO calls is refused (ADR-0220): VioRegister,
            // VioGlobalReg and VioDeRegister, which has nothing to undo.
            45 | 70 => ERROR_VIO_REGISTER,
            6 => ERROR_VIO_DEREGISTER,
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
            22 => self.vio_set_mode(read_stack(8)),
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
        let Some(data) = self.vio_bytes(psz, cb) else { return ERROR_VIO_INVALID_PARMS };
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
            45 => 16, 70 => 20,      // VioRegister, VioGlobalReg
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

    /// The text mode of the screen or space `vio` (`VioGetMode`).
    fn text_mode(vio: &super::console::VioManager) -> TextMode {
        TextMode { kind: vio.mode_kind, cols: vio.cols, rows: vio.rows, vres: Some(vio.rows.saturating_mul(u16::from(vio.cell_h))) }
    }

    /// VioGetMode (ordinal 21): the text mode, as much of its `VIOMODEINFO`
    /// as its `cb` has room for (`vio_mode.rs`).
    fn vio_get_mode(&self, p_mode: u32, hvio: u32) -> u32 {
        debug!("  VioGetMode(p_mode=0x{:08X}, hvio={})", p_mode, hvio);
        let Some(cb) = self.guest_read::<u16>(p_mode) else { return ERROR_VIO_INVALID_PARMS };
        let mode = Self::text_mode(&self.vio_of(hvio));
        self.vio_answer(p_mode, mode.record(cb, self.is_we()))
    }

    /// Write a record of `vio_mode.rs`, or give its error.
    fn vio_answer(&self, p: u32, record: Result<Vec<u8>, u32>) -> u32 {
        match record {
            Ok(bytes) if self.guest_write_bytes(p, &bytes).is_some() => NO_ERROR,
            Ok(_) => ERROR_VIO_INVALID_PARMS,
            Err(rc) => rc,
        }
    }

    /// VioSetMode (ordinal 22): set the text mode its `VIOMODEINFO` asks
    /// for. "VioSetMode initializes the cursor position and type" and "does
    /// not clear the screen". The window follows on the next frame.
    fn vio_set_mode(&self, p_mode: u32) -> u32 {
        debug!("  VioSetMode(p_mode=0x{:08X})", p_mode);
        let Some(cb) = self.guest_read::<u16>(p_mode) else { return ERROR_VIO_INVALID_PARMS };
        let len = usize::from(cb).min(vio_mode::mode_size(self.is_we()));
        let Some(bytes) = self.guest_read_bytes(p_mode, len) else { return ERROR_VIO_INVALID_PARMS };
        let mut console = self.shared.console_mgr.lock_or_recover();
        let mode = match Self::text_mode(&console).asked(cb, &bytes) { Ok(m) => m, Err(rc) => return rc };
        console.set_text_mode(mode.rows, mode.cols, mode.vres);
        console.mode_kind = mode.kind;
        console.home_cursor();
        debug!("  VioSetMode → {}×{} text mode, cells 8×{}", mode.cols, mode.rows, console.cell_h);
        NO_ERROR
    }

    /// VioGetCurPos (ordinal 9): get cursor position.
    fn vio_get_cur_pos(&self, p_row: u32, p_col: u32, hvio: u32) -> u32 {
        debug!("  VioGetCurPos");
        let console = self.vio_of(hvio);
        // Both outputs checked before either is written (ADR-0193 rule 6).
        if !self.guest_output_ok(p_row, 2) || !self.guest_output_ok(p_col, 2) { return ERROR_VIO_INVALID_PARMS; }
        self.write_out::<u16>(p_row, console.cursor_row);
        self.write_out::<u16>(p_col, console.cursor_col);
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
    /// `p_cell`.
    fn vio_scroll(&self, dir: ScrollDir, [top, left, bottom, right, lines]: [u32; 5], p_cell: u32, hvio: u32) -> u32 {
        debug!("  VioScroll{dir:?}(top={top}, left={left}, bottom={bottom}, right={right}, lines={lines}, p_cell=0x{p_cell:08X})");
        let Some([fill_raw, attr]) = self.guest_read::<[u8; 2]>(p_cell) else { return ERROR_VIO_INVALID_PARMS };
        let fill_cell = (super::console::VioManager::decode_vio_byte(fill_raw, self.vio_codepage()), attr);
        let word = |v: u32| v as u16;
        let mut console = self.vio_of(hvio);
        console.scroll_rect((word(top), word(left), word(bottom), word(right)), dir, word(lines), fill_cell, fill_raw);
        NO_ERROR
    }

    /// VioWrtCharStrAtt (ordinal 48): write attributed character string.
    fn vio_wrt_char_str_att(&self, psz: u32, cb: u32, row: u32, col: u32, p_attr: u32, hvio: u32) -> u32 {
        debug!("  VioWrtCharStrAtt(cb={}, row={}, col={})", cb, row, col);
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let (Some(attr), Some(data)) = (self.guest_read::<u8>(p_attr), self.vio_bytes(psz, cb)) else { return ERROR_VIO_INVALID_PARMS };
        let cp = self.vio_codepage();
        let mut console = self.vio_of(hvio);
        console.write_char_str_att(row, col, &data, attr, cp);
        NO_ERROR
    }

    /// VioWrtNCell (ordinal 52): write a cell (char+attr) N times.
    fn vio_wrt_n_cell(&self, p_cell: u32, count: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioWrtNCell(count={}, row={}, col={})", count, row, col);
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let Some([ch_byte, attr]) = self.guest_read::<[u8; 2]>(p_cell) else { return ERROR_VIO_INVALID_PARMS };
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
        let Some(attr) = self.guest_read::<u8>(p_attr) else { return ERROR_VIO_INVALID_PARMS };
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
        // USHORTs: their slots' upper halves are not theirs.
        let (cb, row, col) = (cb & 0xFFFF, row & 0xFFFF, col & 0xFFFF);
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
        self.vio_read_back(p_buf, &bytes, pcb)
    }

    /// VioSetCurType (ordinal 32): the cursor's lines and whether it shows
    /// (`VIOCURSORINFO`: yStart, cEnd, cx, attr).
    fn vio_set_cur_type(&self, p_cur_data: u32, hvio: u32) -> u32 {
        debug!("  VioSetCurType");
        let Some(record) = self.guest_read::<[u16; 4]>(p_cur_data) else { return ERROR_VIO_INVALID_PARMS };
        let mut console = self.vio_of(hvio);
        let cursor = match CursorType::from_record(record, console.cell_h) { Ok(c) => c, Err(rc) => return rc };
        console.set_cursor_type(cursor.visible);
        console.set_cursor_shape(cursor.start, cursor.end);
        NO_ERROR
    }

    /// VioGetCurType (ordinal 27): the cursor's lines, its width and
    /// whether it shows, as `VioSetCurType` left them, percentages as lines.
    fn vio_get_cur_type(&self, p_cur_data: u32, hvio: u32) -> u32 {
        debug!("  VioGetCurType");
        let cursor = {
            let console = self.vio_of(hvio);
            CursorType { start: console.cursor_start, end: console.cursor_end, visible: console.cursor_visible }
        };
        self.vio_answer(p_cur_data, Ok(cursor.record()))
    }

    /// VioSetAnsi (ordinal 5): switch interpretation of ANSI escape sequences
    /// in `VioWrtTTY` output on (`ANSI_ON`) or off (`ANSI_OFF`); any other
    /// value is `ERROR_VIO_INVALID_PARMS`.
    fn vio_set_ansi(&self, flag: u32, hvio: u32) -> u32 {
        debug!("  VioSetAnsi({})", flag);
        let on = match flag as u16 {
            ANSI_ON => true,
            ANSI_OFF => false,
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        self.vio_of(hvio).set_ansi(on);
        NO_ERROR
    }

    /// VioGetAnsi (ordinal 3): query ANSI support into a USHORT (`PUSHORT`
    /// in `<bsesub.h>`).
    fn vio_get_ansi(&self, p_flag: u32, hvio: u32) -> u32 {
        debug!("  VioGetAnsi");
        let on = self.vio_of(hvio).ansi_mode;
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
    fn vio_check_char_type(&self, p_type: u32, row: u32, col: u32, hvio: u32) -> u32 {
        use crate::gui::text_cells::{annotate_cells, CellKind};
        debug!("  VioCheckCharType(p_type=0x{:08X}, row={}, col={})", p_type, row, col);
        let cp = self.vio_codepage();
        let console = self.vio_of(hvio);
        let (row, col, cols) = (row as u16, usize::from(col as u16), usize::from(console.cols));
        if row >= console.rows { return ERROR_VIO_ROW; }
        if col >= cols { return ERROR_VIO_COL; }
        let row_start = usize::from(row) * cols;
        let row_bytes = &console.raw_bytes[row_start..row_start + cols];
        let row_cells = &console.buffer[row_start..row_start + cols];
        let type_val: u16 = match annotate_cells(row_cells, row_bytes, cp, console.cols)[col] {
            CellKind::Sbcs     => 0,
            CellKind::DbcsLead => 2,
            CellKind::DbcsTail => 3,
        };
        if self.guest_write::<u16>(p_type, type_val).is_none() { return ERROR_VIO_INVALID_PARMS; }
        NO_ERROR
    }

    /// Check a (row, col) start against the screen (`ERROR_VIO_ROW` /
    /// `ERROR_VIO_COL`), giving it as USHORTs.
    fn vio_cell(&self, row: u32, col: u32, hvio: u32) -> Result<(u16, u16), u32> {
        let console = self.vio_of(hvio);
        let (row, col) = (row as u16, col as u16);
        if row >= console.rows { return Err(ERROR_VIO_ROW); }
        if col >= console.cols { return Err(ERROR_VIO_COL); }
        Ok((row, col))
    }

    /// The `cb` guest bytes at `p`, a USHORT (code review 2026-12-03: the
    /// whole stack word let a call copy 256 MB); None when one of them
    /// cannot be read.
    fn vio_bytes(&self, p: u32, cb: u32) -> Option<Vec<u8>> {
        match cb as u16 {
            0 => Some(Vec::new()),
            cb => self.guest_read_bytes(p, usize::from(cb)),
        }
    }

    /// Give a program `data` read from the screen, in its buffer `p`, and
    /// their number in `pcb`: both or neither.
    fn vio_read_back(&self, p: u32, data: &[u8], pcb: u32) -> u32 {
        if !self.guest_output_ok(pcb, 2) || (!data.is_empty() && self.guest_write_bytes(p, data).is_none()) {
            return ERROR_VIO_INVALID_PARMS;
        }
        self.write_out::<u16>(pcb, data.len() as u16);
        NO_ERROR
    }

    /// VioWrtCharStr (ordinal 13): write characters from (row, col) on,
    /// keeping the attributes, wrapping and stopping at the end of the screen.
    fn vio_wrt_char_str(&self, pch: u32, cb: u32, row: u32, col: u32, hvio: u32) -> u32 {
        debug!("  VioWrtCharStr(cb={cb}, row={row}, col={col})");
        let (row, col) = match self.vio_cell(row, col, hvio) { Ok(rc) => rc, Err(e) => return e };
        let Some(data) = self.vio_bytes(pch, cb) else { return ERROR_VIO_INVALID_PARMS };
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
        debug!("  VioReadCharStr(cb={max}, row={row}, col={col})");
        let data = self.vio_of(hvio).read_chars(row, col, max as usize);
        self.vio_read_back(pch, &data, pcb)
    }

    /// VioGetCp (ordinal 40): the screen's codepage, `VioSetCp`'s or the
    /// process's.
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
        let (at, values) = match kind {
            VS_PALETTE => {
                let (first, count) = match self.vio_palette_range(p_state, cb) { Ok(r) => r, Err(e) => return e };
                (6, state.palette[first..first + count].to_vec())
            }
            VS_OVERSCAN | VS_INTENSITY => {
                if cb != STATE_HEADER { return ERROR_VIO_INVALID_LENGTH; }
                (4, vec![if kind == VS_INTENSITY { state.intensity } else { state.overscan }])
            }
            _ => return ERROR_VIO_INVALID_PARMS,
        };
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        match self.guest_write_bytes(p_state.wrapping_add(at), &bytes) {
            Some(()) => NO_ERROR,
            None => ERROR_VIO_INVALID_PARMS,
        }
    }

    /// VioSetState (ordinal 51): set what `VioGetState` reports — palette
    /// registers, the overscan colour, blink or bright backgrounds (0 / 1);
    /// other types are refused.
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

    /// VioGetConfig (ordinal 46): the display's configuration, as much of
    /// its `VIOCONFIGINFO` as its `cb` has room for (`vio_mode.rs`).
    fn vio_get_config(&self, config_id: u32, p_config: u32) -> u32 {
        debug!("  VioGetConfig({})", config_id & 0xFFFF);
        let Some(cb) = self.guest_read::<u16>(p_config) else { return ERROR_VIO_INVALID_PARMS };
        self.vio_answer(p_config, vio_mode::config_record(config_id as u16, cb))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Loader, ApiResult};
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::mutex_ext::MutexExt;
    use super::super::constants::{ANSI_OFF, ERROR_VIO_COL, ERROR_VIO_INVALID_PARMS, ERROR_VIO_ROW, NO_ERROR};

    /// A string running off the top of the address space is an error, with
    /// nothing written: no address overflow, and no billions of failing
    /// reads for a huge count.
    #[test]
    fn test_vio_strings_at_the_top_of_memory() {
        let loader = Loader::new_mock();
        assert_eq!(loader.vio_wrt_tty(u32::MAX - 1, u32::MAX, 0), ERROR_VIO_INVALID_PARMS);
        assert_eq!(loader.vio_wrt_char_str_att(u32::MAX - 1, 16, 0, 0, 0x2000, 0), ERROR_VIO_INVALID_PARMS);
        assert!(loader.shared.console_mgr.lock_or_recover().buffer.iter().all(|c| c.0 == ' '));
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
        loader.guest_write::<u16>(p_mode, 12).unwrap();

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

    /// The calls with a screen's handle: 0 and a presentation space's are
    /// taken, any other is refused before anything is done (ADR-0251: it
    /// was the screen). The calls that work on the screen alone refuse a
    /// space too.
    #[test]
    fn an_unknown_screen_handle_is_refused() {
        use super::super::avio::{ANY_SCREEN_CALLS, SCREEN_ONLY_CALLS, WRITE_CALLS};
        use super::super::constants::ERROR_VIO_INVALID_HANDLE;
        let loader = Loader::new_mock();
        assert_eq!(loader.vio_create_ps(0x2000, 10, 20, 0, 1, 0), NO_ERROR);
        let space = u32::from(loader.guest_read::<u16>(0x2000).unwrap());
        // Every argument but the handle 0: no call finds its memory.
        let call = |ordinal: u32, handle: u32| loader.viocalls_with(0, ordinal, &|at| if at == 4 { handle } else { 0 });
        for &ordinal in WRITE_CALLS.iter().chain(ANY_SCREEN_CALLS).chain(SCREEN_ONLY_CALLS) {
            assert_eq!(call(ordinal, 0x77), ERROR_VIO_INVALID_HANDLE, "ordinal {ordinal}");
            assert_ne!(call(ordinal, 0), ERROR_VIO_INVALID_HANDLE, "ordinal {ordinal}");
            // A USHORT: what the slot holds above it is not the handle's.
            assert_ne!(call(ordinal, 0xABCD_0000), ERROR_VIO_INVALID_HANDLE, "ordinal {ordinal}");
            assert_eq!(call(ordinal, space) == ERROR_VIO_INVALID_HANDLE, SCREEN_ONLY_CALLS.contains(&ordinal), "ordinal {ordinal}");
        }
    }

    /// A NULL pointer is an error in every call that needs its memory
    /// (several answered NO_ERROR).
    #[test]
    fn a_null_pointer_is_refused() {
        let loader = Loader::new_mock();
        let with = |ordinal: u32, args: &[(u64, u32)]| {
            loader.viocalls_with(0, ordinal, &|at| args.iter().find(|a| a.0 == at).map_or(0, |a| a.1))
        };
        for ordinal in [3, 7, 9, 12, 21, 22, 24, 26, 27, 29, 30, 31, 32, 33, 40, 44, 46, 47, 49, 51, 52, 53, 75] {
            assert_eq!(with(ordinal, &[]), ERROR_VIO_INVALID_PARMS, "ordinal {ordinal}");
        }
        assert_eq!(with(19, &[(8, 3)]), ERROR_VIO_INVALID_PARMS, "VioWrtTTY of three bytes");
        assert_eq!(with(19, &[]), NO_ERROR, "VioWrtTTY of none");
        assert_eq!(with(13, &[(16, 3)]), ERROR_VIO_INVALID_PARMS, "VioWrtCharStr");
        assert_eq!(with(10, &[(16, 4)]), ERROR_VIO_INVALID_PARMS, "VioWrtCellStr");
        assert_eq!(with(48, &[(20, 3)]), ERROR_VIO_INVALID_PARMS, "VioWrtCharStrAtt");
    }

    /// The bytes behind a record shorter than the whole one are the
    /// program's (they were overwritten).
    #[test]
    fn a_short_record_keeps_what_lies_behind_it() {
        let loader = Loader::new_mock();
        for (ordinal, given, written) in [(21, 8, 8), (21, 11, 10), (46, 6, 6), (46, 9, 6)] {
            loader.guest_write_bytes(0x2000, &[0xEE; 64]).unwrap();
            loader.guest_write::<u16>(0x2000, given).unwrap();
            assert_eq!(loader.viocalls_with(0, ordinal, &|at| if at == 8 { 0x2000 } else { 0 }), NO_ERROR);
            assert_eq!(loader.guest_read::<u16>(0x2000), Some(written));
            let bytes = loader.guest_read_bytes(0x2000, 64).unwrap();
            assert!(bytes[usize::from(written)..].iter().all(|&b| b == 0xEE), "ordinal {ordinal}, {given} bytes");
        }
    }

    /// "VioSetMode initializes the cursor position and type" and "does not
    /// clear the screen".
    #[test]
    fn a_mode_change_homes_the_cursor_and_keeps_the_text() {
        let loader = Loader::new_mock();
        {
            let mut c = loader.shared.console_mgr.lock_or_recover();
            c.buffer[0] = ('Q', 7);
            c.set_cursor_pos(9, 9);
            c.set_cursor_type(false);
        }
        loader.guest_write_bytes(0x2000, &[8, 0, 5, 4, 80, 0, 50, 0]).unwrap();
        assert_eq!(loader.vio_set_mode(0x2000), NO_ERROR);
        let c = loader.shared.console_mgr.lock_or_recover();
        assert_eq!((c.rows, c.cell_h, c.buffer[0].0), (50, 8, 'Q'));
        assert_eq!((c.cursor_row, c.cursor_col, c.cursor_visible, c.cursor_start, c.cursor_end), (0, 0, true, 6, 7));
        assert_eq!(c.mode_kind, 5, "the colour burst bit is recorded");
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
    fn test_vio_wrt_tty_zero_len_is_noop() {
        // Nothing to write: no memory is needed.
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
        loader.guest_write::<u16>(p_config, 10).unwrap();
        let result = loader.handle_viocalls(&mut vcpu, 0, 46);
        assert!(matches!(result, ApiResult::Normal(0)));

        assert_eq!(loader.guest_read::<u16>(p_config).unwrap(),     10); // cb
        assert_eq!(loader.guest_read::<u16>(p_config.wrapping_add(2)).unwrap(),  3); // VGA adapter
        assert_eq!(loader.guest_read::<u16>(p_config.wrapping_add(4)).unwrap(),  4); // VGA color display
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
        write_stack(&loader, esp, &[/*hvio*/0, /*pCell*/0x3000, /*n*/2, /*lrc*/79, /*lrr*/24, /*ulc*/0, /*ulr*/0]);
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
        loader.guest_write::<u16>(p_out, 12).unwrap();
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
