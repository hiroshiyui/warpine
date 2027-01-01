// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 bitmaps on surfaces: RT_BITMAP resources (BITMAPFILEHEADER /
// BITMAPARRAYFILEHEADER) decoded with the codec of `bitmap_codec.rs`, and
// the GPI / DEV entry points for device contexts, bitmaps and bit-block
// transfers and `WinDrawBitmap`, which copy data in and out of guest memory with the
// bounds-checked helpers.

pub use super::bitmap_codec::*;
use std::sync::Arc;
use super::pm_attrs::Prim;
use super::pm_element::Element;
use super::constants;
use crate::gui::surface::Surface;

/// Row `y` of `s` with the pels of `row` that are given.
fn put_decoded_row(s: &mut Surface, y: i32, row: &[Option<u32>]) {
    let Some(mut pels) = s.row_pels(y) else { return };
    for (d, p) in pels.iter_mut().zip(row) {
        if let Some(p) = p { *d = *p; }
    }
    s.put_row(y, &pels);
}

/// Decode `rows` rows of `fmt` from `data` into `s` from row `start` up,
/// a row at a time ([`decode_rows_each`]).
fn decode_into(s: &mut Surface, start: i32, fmt: &BitmapFormat, data: &[u8], rows: u32) {
    decode_rows_each(fmt, data, rows, |i, row| put_decoded_row(s, start.saturating_add(i as i32), &row));
}

/// Decode `fmt.cy` rows of bottom-up pel data into a new surface.
pub fn decode_surface(fmt: &BitmapFormat, data: &[u8]) -> Surface {
    let mut s = Surface::new(fmt.cx, fmt.cy);
    decode_into(&mut s, 0, fmt, data, fmt.cy);
    s
}

/// An RT_BITMAP resource: a bitmap file ("BM") or a bitmap array ("BA")
/// whose first entry is used. Returns the format and the decoded pels.
pub fn parse_bitmap_resource(res: &[u8]) -> Option<(BitmapFormat, Surface)> {
    let (fmt, data) = bitmap_resource_parts(res)?;
    let surface = decode_surface(&fmt, data);
    Some((fmt, surface))
}

// ── The GPI / DEV entry points and WinDrawBitmap ────────────────────────────

use super::constants::*;
use super::guest_ptr::GuestPtr;
use super::mutex_ext::MutexExt;
use super::pm_types::{DeviceContext, DrawTarget};
use super::ApiResult;
use crate::gui::surface::{DrawOp, SharedSurface};

/// Guest coordinates for bit-block transfers are clamped to ± this, far
/// outside any surface, so the scaling arithmetic cannot overflow.
const BLT_COORD_LIMIT: i64 = 1 << 24;
/// Points per call: target rectangle, then source lower-left / rectangle.
const BLT_MAX_POINTS: u32 = 4;
/// Transfer options: the bits the reference defines (`BBO_*`), and those
/// that are not a device's own.
const BBO_DEFINED: u32 = 0x0F;
const BBO_GENERAL: u32 = 0xFFFF;
/// `GpiCreateBitmap`'s options that are not a device's own.
const CBM_GENERAL: u32 = 0xFFFF;
/// Pels per metre at the 96-dpi resolution Warpine reports.
pub(super) const PELS_PER_METRE_96DPI: u32 = 3780;
/// Colours of the 24-bit true-colour device.
const TRUE_COLORS: u32 = 1 << 24;
const MOUSE_BUTTONS: u32 = 3;
const TRUE_COLOR_BITS: u32 = 24;
/// The bitmap formats (planes, bits per pel) the display accepts, the
/// device's own first (`GpiQueryDeviceBitmapFormats`).
const DEVICE_BITMAP_FORMATS: [(u32, u32); 5] = [(1, 24), (1, 1), (1, 4), (1, 8), (1, 32)];

/// Where a blit takes its source pels from.
enum BlitSource<'a> {
    None,
    /// A shared surface, its source coordinates starting at the origin
    /// given (a client's place in its frame's surface).
    Shared(SharedSurface, (i64, i64)),
    /// A shared surface whose pels are changed on the way
    /// (`WinDrawBitmap`).
    Changed(SharedSurface, PelChange),
    Local(&'a Surface),
    /// A shared surface whose pels of the colour given are not drawn (a
    /// metafile's picture without its page, ADR-0212).
    Keyed(SharedSurface, u32),
}

/// How `WinDrawBitmap` changes the pels it draws.
#[derive(Clone, Copy)]
struct PelChange {
    /// The colours of the 1 and the 0 bits of a monochrome bitmap.
    mono: Option<(u32, u32)>,
    /// `DBM_HALFTONE`: every other pel is all ones.
    halftone: bool,
}

impl PelChange {
    fn at(self, x: i64, y: i64, pel: u32) -> u32 {
        // A 1 bit is any pel but black: what a monochrome bitmap is made
        // of are its two colours, by default black and white.
        let one = pel != 0 || self.halftone && (x + y) & 1 == 0;
        match self.mono {
            Some((fore, back)) => if one { fore } else { back },
            None if self.halftone && one && (x + y) & 1 == 0 => ALL_ONES,
            None => pel,
        }
    }
}

/// A pel of all ones, white.
const ALL_ONES: u32 = 0x00FF_FFFF;

/// A rectangle as `(x0, y0, x1, y1)`, x1 / y1 exclusive.
pub(super) type Rect64 = (i64, i64, i64, i64);

/// Order the corners of `(x0, y0, x1, y1)` and clamp them to
/// ±`BLT_COORD_LIMIT`, so the scaling arithmetic cannot overflow.
fn normalized((x0, y0, x1, y1): Rect64) -> Rect64 {
    let c = |v: i64| v.clamp(-BLT_COORD_LIMIT, BLT_COORD_LIMIT);
    (c(x0.min(x1)), c(y0.min(y1)), c(x0.max(x1)), c(y0.max(y1)))
}

/// What a dynamic segment uses for `rop`: drawn again, it is gone.
fn exclusive_or(rop: u8) -> u8 {
    if u32::from(rop) == ROP_DSTINVERT { return rop; }
    if rop_uses_source(rop) { ROP_SRCINVERT as u8 } else { ROP_PATINVERT as u8 }
}

/// Whether ternary raster operation `rop` depends on the source.
fn rop_uses_source(rop: u8) -> bool {
    (rop >> 2) & 0x33 != rop & 0x33
}

/// `CAPS_RASTER_CAPS`: bit-block transfers, scaled ones too, single pels,
/// fonts and flood fills.
pub const DEVICE_RASTER_CAPS: u32 = 1 | 4 | 16 | 32 | 64;

impl super::pm_types::WindowManager {
    /// GpiQueryDevice: the device context `hps` is associated with, 0 for
    /// none; of a presentation space PM gave out, one of its own.
    pub fn device_of(&mut self, hps: u32) -> Result<u32, u32> {
        let ps = self.ps_map.get(&hps).ok_or(PMERR_INV_HPS)?;
        if ps.hdc != 0 || ps.origin == super::pm_types::PsOrigin::Created { return Ok(ps.hdc); }
        let its = DeviceContext::OfPs(hps);
        let known = self.dcs.iter().find(|&(_, dc)| *dc == its).map(|(&h, _)| h);
        Ok(known.unwrap_or_else(|| self.open_dc(its)))
    }

    /// GpiAssociate: `hps` draws on `hdc`, or on nothing with 0. Its
    /// attributes and brackets are reset, and its viewport, clip region,
    /// path, bounds and saved states go; the warning for a bracket given up.
    fn associate(&mut self, hps: u32, hdc: u32) -> Result<Option<u32>, u32> {
        let ps = self.ps_map.get(&hps).ok_or(PMERR_INV_HPS)?;
        let window = match self.dcs.get(&hdc) {
            _ if hdc == 0 => 0,
            None | Some(DeviceContext::OfPs(_)) => return Err(PMERR_INV_HDC),
            Some(&DeviceContext::Window(w)) => w,
            Some(_) => 0,
        };
        if hdc != 0 {
            if ps.hdc != 0 { return Err(PMERR_PS_IS_ASSOCIATED); }
            if self.ps_map.values().any(|ps| ps.hdc == hdc) { return Err(PMERR_DC_IS_ASSOCIATED); }
        }
        let ps = self.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        let warning = ps.end_brackets();
        super::pm_psstate::reset_ps(self, hps, GRES_ATTRS);
        let Some(ps) = self.ps_map.get_mut(&hps) else { return Err(PMERR_INV_HPS) };
        let regions: Vec<u32> = ps.saved.drain(..).map(|s| s.ps.clip_region).chain([std::mem::take(&mut ps.clip_region)]).collect();
        ps.path = None;
        ps.coords.viewport = None;
        ps.draw.reset_bounds();
        ps.segments.forget_drawn();
        (ps.bitmap, ps.hdc, ps.hwnd) = (0, hdc, window);
        self.drop_unused_clip_regions(hps, &regions);
        Ok(warning)
    }

    /// Whether bits can be moved to and from what `hps` draws on: a memory
    /// device context needs a bitmap, and one for information has no pels.
    fn takes_blits(&self, hps: u32) -> Result<(), u32> {
        let ps = self.ps_map.get(&hps).ok_or(PMERR_INV_HPS)?;
        match self.dcs.get(&ps.hdc) {
            Some(DeviceContext::Memory) if ps.bitmap == 0 => Err(PMERR_NO_BITMAP_SELECTED),
            Some(DeviceContext::Info | DeviceContext::PrinterInfo(_)) => Err(PMERR_INCORRECT_DC_TYPE),
            _ => Ok(()),
        }
    }

    /// Delete bitmap `hbm`, with its set ids, so that GpiQueryBitmapHandle
    /// never gives a deleted bitmap (code review 2026-12-16). FALSE for one
    /// that is selected into a presentation space, or is none.
    pub(super) fn delete_bitmap(&mut self, hbm: u32) -> bool {
        if self.bitmap_owner(hbm).is_some() || self.is_own_page(hbm) || self.remove_bitmap(hbm).is_none() { return false; }
        for ps in self.ps_map.values_mut() { ps.bitmap_ids.retain(|_, &mut b| b != hbm); }
        true
    }
}

impl super::Loader {
    /// Read `n` POINTLs at `aptl`, clamped to ±`BLT_COORD_LIMIT`.
    fn read_points(&self, aptl: u32, n: u32) -> Option<Vec<(i64, i64)>> {
        let c = |v: i32| (v as i64).clamp(-BLT_COORD_LIMIT, BLT_COORD_LIMIT);
        (0..n).map(|i| {
            let at = aptl.checked_add(8 * i)?;
            Some((c(self.guest_read::<i32>(at)?), c(self.guest_read::<i32>(at.checked_add(4)?)?)))
        }).collect()
    }

    /// Read a bitmap header (and with `with_palette`, its colour table).
    fn read_format(&self, addr: u32, with_palette: bool) -> Option<BitmapFormat> {
        let len = header_len(self.guest_read::<u32>(addr)?)?;
        let fmt = parse_header(&self.guest_read_bytes(addr, len as usize)?, false)?;
        if !with_palette || fmt.bit_count > 8 { return Some(fmt); }
        parse_header(&self.guest_read_bytes(addr, info_len(len, fmt.bit_count))?, true)
    }

    /// Write cx / cy / cPlanes / cBitCount into a header of `len` bytes at
    /// `addr` (old or new layout), zeroing the rest of it.
    fn write_header(&self, addr: u32, len: u32, (cx, cy): (u32, u32), planes: u16, bits: u16) -> Option<()> {
        self.guest_write_bytes(addr.checked_add(4)?, &vec![0; len.checked_sub(4)? as usize])?;
        if len == OLD_HEADER_LEN {
            self.guest_write::<u16>(addr.wrapping_add(4), cx as u16)?;
            self.guest_write::<u16>(addr.wrapping_add(6), cy as u16)?;
            self.guest_write::<u16>(addr.wrapping_add(8), planes)?;
            self.guest_write::<u16>(addr.wrapping_add(10), bits)
        } else {
            self.guest_write::<u32>(addr.wrapping_add(4), cx)?;
            self.guest_write::<u32>(addr.wrapping_add(8), cy)?;
            self.guest_write::<u16>(addr.wrapping_add(12), planes)?;
            self.guest_write::<u16>(addr.wrapping_add(14), bits)
        }
    }

    // ── Device contexts ──────────────────────────────────────────────────────

    /// DevOpenDC: memory (`OD_MEMORY`) and information (`OD_INFO`) DCs, and
    /// the PDF printer's (`OD_QUEUED`, `OD_DIRECT`: ADR-0202, `pmspl.rs`;
    /// `count` fields of the `DEVOPENSTRUC` at `pdop`), and metafile DCs
    /// (`OD_METAFILE`, `OD_METAFILE_NOQUERY`: ADR-0212, `pm_metafile.rs`).
    /// The rest (`PMERR_INV_DC_TYPE`) fail with `DEV_ERROR`.
    pub(super) fn dev_open_dc(&self, tid: u32, kind: u32, count: u32, pdop: u32, like: u32) -> u32 {
        use super::pmspl::{OD_DIRECT, OD_QUEUED, PMERR_INV_DC_TYPE};
        if (count as i32) < 0 { return self.pm_fail_value(tid, PMERR_INV_LENGTH_OR_COUNT, DEV_ERROR); }
        // The one to be compatible with, which here every one is.
        if like != 0 && !self.shared.window_mgr.lock_or_recover().dcs.contains_key(&like) {
            return self.pm_fail_value(tid, PMERR_INV_HDC, DEV_ERROR);
        }
        let dc = match kind {
            OD_MEMORY => DeviceContext::Memory,
            OD_INFO => match self.info_dc(tid, count, pdop) { Some(dc) => dc, None => return DEV_ERROR },
            OD_QUEUED | OD_DIRECT => return self.open_printer_dc(tid, count, pdop),
            super::pm_metafile::OD_METAFILE | super::pm_metafile::OD_METAFILE_NOQUERY => return self.open_metafile_dc(tid, count, pdop),
            _ => {
                log::debug!("  DevOpenDC: device type {kind} not supported");
                self.pm_error(tid, PMERR_INV_DC_TYPE);
                return DEV_ERROR;
            }
        };
        self.shared.window_mgr.lock_or_recover().open_dc(dc)
    }

    /// DevCloseDC of a device context no presentation space is associated
    /// with. A metafile device context's answer is its metafile's handle
    /// (ADR-0212).
    pub(super) fn dev_close_dc(&self, tid: u32, hdc: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let wrong = match wm.dcs.get(&hdc) {
            None => Some(PMERR_INV_HDC),
            // PM's own goes with its presentation space, a window's with it.
            Some(DeviceContext::OfPs(_) | DeviceContext::Window(_)) => Some(PMERR_NOT_CREATED_BY_DEVOPENDC),
            Some(_) => wm.ps_map.values().any(|ps| ps.hdc == hdc).then_some(PMERR_DC_IS_ASSOCIATED),
        };
        if let Some(error) = wrong { drop(wm); return self.pm_fail_value(tid, error, DEV_ERROR); }
        let Some(dc) = wm.dcs.remove(&hdc) else { return DEV_ERROR };
        // A printer's page goes with it, and its job unfinished (ADR-0202).
        if let DeviceContext::Printer(page, _) = dc {
            wm.print_jobs.remove(&hdc);
            wm.remove_bitmap(page);
        }
        if let DeviceContext::Metafile(page) = dc { return Self::close_metafile_dc(&mut wm, hdc, page); }
        DEV_OK
    }

    /// The `CAPS_*` value Warpine's display reports (a 24-bit true-colour
    /// device the size of the desktop in pels, at 96 dpi times the
    /// session's scale, ADR-0159 step 7); 0 for the rest.
    fn device_cap(&self, index: u32) -> u32 {
        let (w, h) = constants::desktop_size();
        let m = crate::gui::font::metrics(crate::gui::font::FontSpec::system());
        let (char_w, char_h) = (m.avg_char_width.max(1) as u32, m.line_height.max(1) as u32);
        match index {
            CAPS_WIDTH => w,
            CAPS_HEIGHT => h,
            CAPS_WIDTH_IN_CHARS => w / char_w,
            CAPS_HEIGHT_IN_CHARS => h / char_h,
            CAPS_HORIZONTAL_RESOLUTION | CAPS_VERTICAL_RESOLUTION => {
                let dp = self.shared.window_mgr.lock_or_recover().session_scale.dp;
                (f64::from(PELS_PER_METRE_96DPI) * f64::from(dp)).round() as u32
            }
            CAPS_CHAR_WIDTH => char_w,
            CAPS_CHAR_HEIGHT => char_h,
            CAPS_MARKER_WIDTH | CAPS_MARKER_HEIGHT => super::pm_marker::DEFAULT_MARKER_PELS,
            CAPS_ADDITIONAL_GRAPHICS => CAPS_SCALED_DEFAULT_MARKERS,
            CAPS_COLORS | CAPS_PHYS_COLORS => TRUE_COLORS,
            CAPS_COLOR_INDEX => super::pm_color::MAX_COLOR_INDEX,
            CAPS_RASTER_CAPS => DEVICE_RASTER_CAPS,
            CAPS_COLOR_PLANES => 1,
            CAPS_COLOR_BITCOUNT => TRUE_COLOR_BITS,
            CAPS_MOUSE_BUTTONS => MOUSE_BUTTONS,
            CAPS_BITMAP_FORMATS => DEVICE_BITMAP_FORMATS.len() as u32,
            CAPS_FAMILY => 0,
            _ => 0,
        }
    }

    /// DevQueryCaps: `count` CAPS_* values from index `start` into `array`.
    pub(super) fn dev_query_caps(&self, hdc: u32, start: u32, count: u32, array: u32) -> Result<(), u32> {
        let dc = self.shared.window_mgr.lock_or_recover().dcs.get(&hdc).copied().ok_or(PMERR_INV_HDC)?;
        if start >= CAPS_COUNT { return Err(PMERR_INV_QUERY_ELEMENT_NO); }
        if (count as i32) < 0 { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let printer = match dc { DeviceContext::Printer(_, props) | DeviceContext::PrinterInfo(props) => Some(props), _ => None };
        let values: Vec<u8> = (start..start.saturating_add(count.min(CAPS_COUNT)))
            .map(|index| printer.map_or_else(|| self.device_cap(index), |props| super::pmspl::printer_cap(&props, index)))
            .flat_map(u32::to_le_bytes).collect();
        self.tell_all(array, &values)
    }

    /// Write `bytes` at `at`: all of them, or none.
    fn tell_all(&self, at: u32, bytes: &[u8]) -> Result<(), u32> {
        if bytes.is_empty() { return Ok(()); }
        if at == 0 { return Err(PMERR_INVALID_PARAMETERS); }
        self.guest_write_bytes(at, bytes).ok_or(PMERR_INVALID_PARAMETERS)
    }

    /// GpiQueryDeviceBitmapFormats: up to `count` LONGs of (planes, bits per
    /// pel) pairs, the device's preferred format first.
    pub(super) fn gpi_query_device_bitmap_formats(&self, hps: u32, count: u32, array: u32) -> Result<(), u32> {
        if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) { return Err(PMERR_INV_HPS); }
        if count as i32 <= 0 || !count.is_multiple_of(2) { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        // Unused elements are 0.
        let len = count as usize * 4;
        if array == 0 || !self.guest_output_ok(array, len) { return Err(PMERR_INVALID_PARAMETERS); }
        let mut bytes: Vec<u8> = DEVICE_BITMAP_FORMATS.iter().flat_map(|&(planes, bits)| [planes, bits]).flat_map(u32::to_le_bytes).collect();
        bytes.resize(len, 0);
        self.tell_all(array, &bytes)
    }

    /// GpiAssociate: associate `hps` with `hdc`, or (hdc 0) dissociate it.
    pub(super) fn gpi_associate(&self, tid: u32, hps: u32, hdc: u32) -> u32 {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let done = wm.associate(hps, hdc);
        drop(wm);
        self.brackets_ended(tid, hps, done)
    }

    // ── Bitmaps ──────────────────────────────────────────────────────────────

    /// GpiSetBitmapDimension: kept with the bitmap, and used for nothing.
    pub(super) fn set_bitmap_dimension(&self, hbm: u32, size: u32) -> Result<(), u32> {
        let size = self.read_pointl(size).ok_or(PMERR_INVALID_PARAMETERS);
        self.shared.window_mgr.lock_or_recover().bitmaps.get_mut(&hbm).ok_or(PMERR_INV_HBITMAP)?.dimension = size?;
        Ok(())
    }

    /// GpiQueryBitmapDimension: 0 by 0 until it is set.
    pub(super) fn query_bitmap_dimension(&self, hbm: u32, size: u32) -> Result<(), u32> {
        let (cx, cy) = self.shared.window_mgr.lock_or_recover().bitmaps.get(&hbm).ok_or(PMERR_INV_HBITMAP)?.dimension;
        self.tell_bytes(size, &[cx, cy].map(i32::to_le_bytes).concat())
    }

    /// GpiCreateBitmap: a bitmap of the size and format in the header at
    /// `pbmp`, with `CBM_INIT` initialised from `init` in the format at `pbmi`.
    pub(super) fn gpi_create_bitmap(&self, (hps, pbmp): (u32, u32), opts: u32, init: GuestPtr, pbmi: u32) -> Result<u32, u32> {
        if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) { return Err(PMERR_INV_HPS); }
        let fmt = self.read_format(pbmp, false).filter(|f| f.cx != 0 && f.cy != 0).ok_or(PMERR_INV_INFO_TABLE)?;
        // The high bits are the device's.
        if opts & CBM_GENERAL & !CBM_INIT != 0 { return Err(PMERR_INV_USAGE_PARM); }
        if !self.shared.window_mgr.lock_or_recover().bitmap_room(fmt.cx, fmt.cy) { return Err(PMERR_INSUFFICIENT_MEMORY); }
        let mut surface = Surface::new(fmt.cx, fmt.cy);
        if opts & CBM_INIT != 0 && !init.is_null() {
            let src_fmt = self.read_format(pbmi, true).ok_or(PMERR_INV_INFO_TABLE)?;
            let len = src_fmt.data_len(src_fmt.cy).ok_or(PMERR_INV_INFO_TABLE)?;
            let data = self.read_bytes_at(init, len).ok_or(PMERR_INVALID_PARAMETERS)?;
            decode_into(&mut surface, 0, &src_fmt, &data, src_fmt.cy.min(fmt.cy));
        }
        self.shared.window_mgr.lock_or_recover().fit_bitmap(surface, fmt.bit_count, fmt.planes).ok_or(PMERR_INSUFFICIENT_MEMORY)
    }

    /// GpiLoadBitmap: the RT_BITMAP resource `id` of module `hmod` (0 = the
    /// executable, else a loaded DLL), stretched to `cx` × `cy` when both are
    /// non-zero.
    pub(super) fn gpi_load_bitmap(&self, hps: u32, hmod: u32, id: u32, (cx, cy): (i32, i32)) -> Result<u32, u32> {
        if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) { return Err(PMERR_INV_HPS); }
        self.load_bitmap(hmod, id, (cx, cy))
    }

    /// The bitmap of resource `id` in module `hmod`, stretched to `cx` × `cy`.
    pub(super) fn load_bitmap(&self, hmod: u32, id: u32, (cx, cy): (i32, i32)) -> Result<u32, u32> {
        let (Ok(cx), Ok(cy)) = (u32::try_from(cx), u32::try_from(cy)) else { return Err(PMERR_INV_BITMAP_DIMENSION) };
        let id = u16::try_from(id).map_err(|_| PMERR_BITMAP_NOT_FOUND)?;
        let res = self.shared.resource_mgr.lock_or_recover().find(hmod, crate::lx::header::RT_BITMAP, id);
        let bytes = res.and_then(|(addr, size)| self.guest_read_bytes(addr, size as usize)).ok_or(PMERR_BITMAP_NOT_FOUND)?;
        let (fmt, mut surface) = parse_bitmap_resource(&bytes).ok_or(PMERR_BITMAP_NOT_FOUND)?;
        // 0: not stretched in that direction.
        let (w, h) = (if cx == 0 { fmt.cx } else { cx }, if cy == 0 { fmt.cy } else { cy });
        if !self.shared.window_mgr.lock_or_recover().bitmap_room(w, h) { return Err(PMERR_INSUFFICIENT_MEMORY); }
        if (w, h) != (fmt.cx, fmt.cy) { surface = stretched(&surface, w, h); }
        self.shared.window_mgr.lock_or_recover().fit_bitmap(surface, fmt.bit_count, fmt.planes).ok_or(PMERR_INSUFFICIENT_MEMORY)
    }

    /// GpiDeleteBitmap: fails while the bitmap is selected into a PS.
    pub(super) fn gpi_delete_bitmap(&self, hbm: u32) -> Result<(), u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        if !wm.bitmaps.contains_key(&hbm) || wm.is_own_page(hbm) { return Err(PMERR_INV_HBITMAP); }
        if wm.delete_bitmap(hbm) { Ok(()) } else { Err(PMERR_BITMAP_IS_SELECTED) }
    }

    /// GpiSetBitmap: select `hbm` (0 deselects) into a PS associated with a
    /// memory DC; returns the previously selected bitmap. A bitmap can be
    /// selected into one PS at a time.
    pub(super) fn gpi_set_bitmap(&self, hps: u32, hbm: u32) -> Result<u32, u32> {
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let hdc = wm.ps_map.get(&hps).ok_or(PMERR_INV_HPS)?.hdc;
        if wm.dcs.get(&hdc) != Some(&DeviceContext::Memory) { return Err(PMERR_INCORRECT_DC_TYPE); }
        if hbm != 0 {
            if !wm.bitmaps.contains_key(&hbm) || wm.is_own_page(hbm) { return Err(PMERR_INV_HBITMAP); }
            // Selected into a device context, or tagged to shade areas.
            if wm.bitmap_owner(hbm).is_some() || wm.ps_map.values().any(|ps| ps.bitmap_ids.values().any(|&b| b == hbm)) {
                return Err(PMERR_BITMAP_IN_USE);
            }
        }
        let ps = wm.ps_map.get_mut(&hps).ok_or(PMERR_INV_HPS)?;
        Ok(std::mem::replace(&mut ps.bitmap, hbm))
    }

    /// GpiQueryBitmapInfoHeader (`old` = false) / GpiQueryBitmapParameters
    /// (`old` = true, the 12-byte BITMAPINFOHEADER).
    pub(super) fn query_bitmap_header(&self, hbm: u32, pbmp: u32, old: bool) -> Result<(), u32> {
        let (size, planes, bits) = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let b = wm.bitmaps.get(&hbm).ok_or(PMERR_INV_HBITMAP)?;
            let s = b.surface.lock_or_recover();
            ((s.width, s.height), b.planes, b.bit_count)
        };
        let len = if old {
            OLD_HEADER_LEN
        } else {
            self.guest_read::<u32>(pbmp).and_then(header_len).ok_or(PMERR_INVALID_PARAMETERS)?
        };
        if pbmp == 0 || !self.guest_output_ok(pbmp, len as usize) { return Err(PMERR_INVALID_PARAMETERS); }
        if old { self.guest_write::<u32>(pbmp, OLD_HEADER_LEN).ok_or(PMERR_INVALID_PARAMETERS)?; }
        self.write_header(pbmp, len, size, planes, bits).ok_or(PMERR_INVALID_PARAMETERS)
    }

    /// The bitmap selected in `hps`, whose device context must be a memory
    /// one.
    fn selected_bitmap(&self, hps: u32) -> Result<SharedSurface, u32> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let ps = wm.ps_map.get(&hps).ok_or(PMERR_INV_HPS)?;
        if wm.dcs.get(&ps.hdc) != Some(&DeviceContext::Memory) { return Err(PMERR_INCORRECT_DC_TYPE); }
        wm.bitmaps.get(&ps.bitmap).map(|b| b.surface.clone()).ok_or(PMERR_NO_BITMAP_SELECTED)
    }

    /// GpiSetBitmapBits (`set`) / GpiQueryBitmapBits: copy `scans` rows from
    /// row `start` between the bitmap selected into `hps` and `buf`, in the
    /// format described at `pbmi`. A query fills in that header's size and
    /// colour table. Returns the rows copied, or `BMB_ERROR`.
    pub(super) fn bitmap_bits(&self, hps: u32, start: u32, scans: u32, buf: GuestPtr, pbmi: u32, set: bool) -> Result<u32, u32> {
        let surface = self.selected_bitmap(hps)?;
        let (bw, bh) = { let s = surface.lock_or_recover(); (s.width, s.height) };
        let start_i = i32::try_from(start).map_err(|_| PMERR_INV_SCAN_START)?;
        if (scans as i32) < 0 { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let n = scans.min(bh.saturating_sub(start));
        let fmt = if set {
            self.read_format(pbmi, true).ok_or(PMERR_INV_INFO_TABLE)?
        } else {
            let len = self.guest_read::<u32>(pbmi).and_then(header_len).ok_or(PMERR_INV_INFO_TABLE)?;
            let bits_at = if len == OLD_HEADER_LEN { 10 } else { 14 };
            let bits = self.guest_read::<u16>(pbmi.wrapping_add(bits_at)).filter(|bits| matches!(bits, 1 | 4 | 8 | 24 | 32));
            let bits = bits.ok_or(PMERR_INV_INFO_TABLE)?;
            BitmapFormat::uncompressed(bw, bh, bits, len, standard_palette(bits))
        };
        if set {
            let len = fmt.data_len(n).ok_or(PMERR_INV_INFO_TABLE)?;
            let data = self.read_bytes_at(buf, len).ok_or(PMERR_INVALID_PARAMETERS)?;
            decode_into(&mut surface.lock_or_recover(), start_i, &fmt, &data, n);
        } else {
            let out: Vec<u8> = if buf.is_null() { Vec::new() } else {
                let s = surface.lock_or_recover();
                (0..n as i32).flat_map(|i| encode_row(&fmt, &s.row_pels(start_i + i).unwrap_or_default())).collect()
            };
            let el = fmt.entry_len();
            let table: Vec<u8> = fmt.palette.iter()
                .flat_map(|&c| [c as u8, (c >> 8) as u8, (c >> 16) as u8, 0].into_iter().take(el)).collect();
            // All of it has a place before any is written (ADR-0193 rule 6).
            if !self.guest_output_ok(pbmi, fmt.header_len as usize + table.len()) { return Err(PMERR_INV_INFO_TABLE); }
            if !out.is_empty() && !self.output_ok_at(buf, out.len()) { return Err(PMERR_INVALID_PARAMETERS); }
            // Always returned uncompressed; the header says so (BCA_UNCOMP).
            self.write_header(pbmi, fmt.header_len, (bw, bh), 1, fmt.bit_count).ok_or(PMERR_INV_INFO_TABLE)?;
            self.guest_write_bytes(pbmi.wrapping_add(fmt.header_len), &table).ok_or(PMERR_INV_INFO_TABLE)?;
            if !out.is_empty() { self.write_bytes_at(buf, &out).ok_or(PMERR_INVALID_PARAMETERS)?; }
        }
        Ok(n)
    }

    // ── Bit-block transfers ──────────────────────────────────────────────────

    /// Transfer `src_rect` of `src` onto `target` (both exclusive at the top
    /// and right) of the surface `hps` draws into, with raster operation
    /// `rop`; the pattern is the PS's area pattern (`GpiSetPattern`) in its
    /// foreground and background colours. Different sizes are
    /// stretched or compressed by nearest-pel sampling.
    fn blit(&self, hps: u32, target: Rect64, src: BlitSource, src_rect: Rect64, rop: u8) -> Result<(), u32> {
        let pt = self.ps_target(hps).ok_or(PMERR_INV_HPS)?;
        if matches!(src, BlitSource::None) && rop_uses_source(rop) { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let rop = if pt.dynamic { exclusive_or(rop) } else { rop };
        let (tx0, ty0, tx1, ty1) = normalized(target);
        if pt.bounded && tx0 < tx1 && ty0 < ty1 {
            let pel = |v: i64| v.clamp(i32::MIN.into(), i32::MAX.into()) as i32;
            self.add_bounds(hps, (pel(tx0), pel(ty0), pel(tx1 - 1), pel(ty1 - 1)));
        }
        let (surface, (origin, extent)) = {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            let Some(surface) = wm.target_surface(pt.target) else { return Ok(()) };
            (surface, wm.target_view(pt.target))
        };
        // A client's own extent (its place in the frame is applied when
        // the blit is drawn), as far as the surface goes.
        let pels = super::pm_types::WindowManager::part_on_surface(origin, &surface.lock_or_recover());
        let (w, h) = extent.map_or((pels.x1, pels.y1), |(cx, cy)| (cx.min(pels.x1), cy.min(pels.y1)));
        let (left, bottom) = (i64::from(pels.x0.max(0)), i64::from(pels.y0.max(0)));
        let (sx0, sy0, sx1, sy1) = normalized(src_rect);
        let (tw, th, sw, sh) = (tx1 - tx0, ty1 - ty0, sx1 - sx0, sy1 - sy0);
        let (cx0, cy0, cx1, cy1) = (tx0.max(left), ty0.max(bottom), tx1.min(w.into()), ty1.min(h.into()));
        if tw <= 0 || th <= 0 || cx0 >= cx1 || cy0 >= cy1 { return Ok(()); }
        let sample = |s: &Surface, (ox, oy): (i64, i64)| -> Vec<Option<u32>> {
            (cy0..cy1).flat_map(|y| (cx0..cx1).map(move |x| (x, y))).map(|(x, y)| {
                let sx = sx0 + (x - tx0) * sw / tw + ox;
                let sy = sy0 + (y - ty0) * sh / th + oy;
                s.pel(i32::try_from(sx).ok()?, i32::try_from(sy).ok()?)
            }).collect()
        };
        // A source with a host-pixel copy (a window, or a memory bitmap, at
        // a display scale) also gives its host pixels (ADR-0159 addenda):
        // copied unstretched, the block under the part drawn; stretched or
        // compressed, the whole source rectangle (its part on the source's
        // surface) over the whole target.
        let (pels, hi_src) = match src {
            BlitSource::None => (None, None),
            BlitSource::Shared(s, origin) => {
                let mut s = s.lock_or_recover();
                let (block, onto) = if sw == tw && sh == th {
                    ((sx0 + (cx0 - tx0), sy0 + (cy0 - ty0), cx1 - cx0, cy1 - cy0), (cx0, cy0, cx1 - cx0, cy1 - cy0))
                } else {
                    ((sx0, sy0, sw, sh), (tx0, ty0, tw, th))
                };
                let hi = s.host_source((block.0 + origin.0, block.1 + origin.1, block.2, block.3), onto);
                (Some(sample(&s, origin)), hi)
            }
            BlitSource::Changed(s, change) => {
                let mut pels = sample(&s.lock_or_recover(), (0, 0));
                let places = (cy0..cy1).flat_map(|y| (cx0..cx1).map(move |x| (x, y)));
                for (pel, (x, y)) in pels.iter_mut().zip(places) { *pel = pel.map(|p| change.at(x, y, p)); }
                (Some(pels), None)
            }
            BlitSource::Local(s) => (Some(sample(s, (0, 0))), None),
            BlitSource::Keyed(s, key) => {
                let mut pels = sample(&s.lock_or_recover(), (0, 0));
                for pel in &mut pels { if *pel == Some(key) { *pel = None; } }
                (Some(pels), None)
            }
        };
        self.draw_ps(&pt, DrawOp::Blit {
            x: cx0 as i32, y: cy0 as i32, w: (cx1 - cx0) as u32, h: (cy1 - cy0) as u32,
            src: pels, rop, pattern: pt.pattern, hi_src,
        });
        Ok(())
    }

    /// The inclusive device rectangle of an inclusive world target
    /// rectangle (GpiWCBitBlt, GpiDrawBits), normalised: its corners mapped
    /// by the PS's transforms. A rotated or sheared target becomes its
    /// upright bounding box ("if any shear or rotation has occurred … the
    /// result is a rectangle that bounds the transformed shape"); the
    /// image itself is not rotated (Warpine's approximation).
    fn world_target(&self, hps: u32, rect: Rect64) -> Rect64 {
        let (x0, y0, x1, y1) = normalized(rect);
        let xform = self.ps_xform(hps);
        if xform.identity { return (x0, y0, x1, y1); }
        let (a, b, c, d) = xform.bounds((x0 as i32, y0 as i32), (x1 as i32, y1 as i32));
        normalized((a as i64, b as i64, c as i64, d as i64))
    }

    /// A metafile's picture `hbm` drawn into `hps` (ADR-0212): its page
    /// taken as a rectangle of world coordinates from the origin, so the
    /// presentation space's transforms place and scale it, and a picture
    /// recorded in pels plays pel for pel where they are the defaults.
    /// Pels of the page's own colour, `page`, are not drawn.
    pub(super) fn play_picture(&self, hps: u32, hbm: u32, page: u32) -> Result<(), u32> {
        let surface = self.bitmap_surface(hbm).ok_or(PMERR_INV_HBITMAP)?;
        let (w, h) = { let s = surface.lock_or_recover(); (s.width as i64, s.height as i64) };
        let (x0, y0, x1, y1) = self.world_target(hps, (0, 0, w - 1, h - 1));
        self.blit(hps, (x0, y0, x1 + 1, y1 + 1), BlitSource::Keyed(surface, page), (0, 0, w, h), ROP_SRCCOPY as u8)
    }

    /// The surface of bitmap `hbm`.
    fn bitmap_surface(&self, hbm: u32) -> Option<SharedSurface> {
        self.shared.window_mgr.lock_or_recover().bitmaps.get(&hbm).map(|b| b.surface.clone())
    }

    /// GpiBitBlt: 2 points (target only, for operations without a source),
    /// 3 (plus the source's lower-left corner, same size) or 4 (plus the
    /// source rectangle; stretched). Device coordinates, rectangles
    /// exclusive at the top and right.
    pub(super) fn gpi_bit_blt(&self, tid: u32, hps_t: u32, hps_s: u32, count: u32, aptl: u32, how: (u32, u32)) -> u32 {
        self.gpi_done(tid, self.bit_blt(hps_t, hps_s, count, aptl, how))
    }

    fn bit_blt(&self, hps_t: u32, hps_s: u32, count: u32, aptl: u32, how: (u32, u32)) -> Result<(), u32> {
        let (p, rop) = self.read_blt(count, 2, aptl, how)?;
        self.shared.window_mgr.lock_or_recover().takes_blits(hps_t)?;
        let target = normalized((p[0].0, p[0].1, p[1].0, p[1].1));
        let src_rect = match count {
            2 => target,
            3 => (p[2].0, p[2].1, p[2].0 + target.2 - target.0, p[2].1 + target.3 - target.1),
            _ => (p[2].0, p[2].1, p[3].0, p[3].1),
        };
        let src = if count == 2 {
            BlitSource::None
        } else {
            let mut wm = self.shared.window_mgr.lock_or_recover();
            wm.takes_blits(hps_s)?;
            let t = wm.ps_draw_target(hps_s).ok_or(PMERR_INV_HPS)?;
            let surface = Some(t).filter(|&t| t != DrawTarget::None).and_then(|t| wm.target_surface(t)).ok_or(PMERR_INCORRECT_DC_TYPE)?;
            let (ox, oy) = wm.target_view(t).0;
            BlitSource::Shared(surface, (ox as i64, oy as i64))
        };
        self.blit(hps_t, target, src, src_rect, rop)
    }

    /// A transfer's points (`least` to 4 of them) and raster operation.
    fn read_blt(&self, count: u32, least: u32, aptl: u32, (rop, options): (u32, u32)) -> Result<(Vec<(i64, i64)>, u8), u32> {
        if !(least..=BLT_MAX_POINTS).contains(&count) { return Err(PMERR_INV_LENGTH_OR_COUNT); }
        let rop = u8::try_from(rop).map_err(|_| PMERR_INV_BITBLT_MIX)?;
        // The high bits are the device's.
        if options & BBO_GENERAL & !BBO_DEFINED != 0 { return Err(PMERR_INV_BITBLT_STYLE); }
        Ok((self.read_points(aptl, count).ok_or(PMERR_INV_COORDINATE)?, rop))
    }

    /// GpiWCBitBlt: like GpiBitBlt from bitmap `hbm`, but the target
    /// rectangle is in world coordinates and inclusive.
    pub(super) fn gpi_wc_bit_blt(&self, tid: u32, hps: u32, hbm: u32, count: u32, aptl: u32, how: (u32, u32)) -> u32 {
        let checked = self.read_blt(count, 3, aptl, how).and_then(|read| {
            let wm = self.shared.window_mgr.lock_or_recover();
            if !wm.bitmaps.contains_key(&hbm) { return Err(PMERR_INV_HBITMAP); }
            wm.takes_blits(hps).map(|()| read)
        });
        match checked {
            Ok((points, rop)) => self.element(tid, hps, Element::Bitmap { bitmap: hbm, points, rop }),
            Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
        }
    }

    /// The bitmap of a `GpiWCBitBlt`, as it is now.
    pub(super) fn draw_kept_bitmap(&self, hps: u32, hbm: u32, points: &[(i64, i64)], rop: u8) -> Result<(), u32> {
        let surface = self.bitmap_surface(hbm).ok_or(PMERR_INV_HBITMAP)?;
        let (target, src_rect) = self.world_blt(hps, points)?;
        self.blit(hps, target, BlitSource::Shared(surface, (0, 0)), src_rect, rop)
    }

    /// The target in device pels, exclusive, and the source of a transfer
    /// whose target is in world coordinates and inclusive.
    fn world_blt(&self, hps: u32, points: &[(i64, i64)]) -> Result<(Rect64, Rect64), u32> {
        let (&[a, b, from], end) = points.split_first_chunk::<3>().ok_or(PMERR_INV_LENGTH_OR_COUNT)?;
        let (x0, y0, x1, y1) = self.world_target(hps, (a.0, a.1, b.0, b.1));
        let target = (x0, y0, x1 + 1, y1 + 1);
        let to = end.first().copied().unwrap_or((from.0 + target.2 - x0, from.1 + target.3 - y0));
        Ok((target, (from.0, from.1, to.0, to.1)))
    }

    /// GpiDrawBits: draw bitmap data at `bits` (format at `pbmi`) like
    /// GpiWCBitBlt — target inclusive, source exclusive.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn gpi_draw_bits(&self, tid: u32, hps: u32, bits: GuestPtr, pbmi: u32, count: u32, aptl: u32, how: (u32, u32)) -> u32 {
        let read = || {
            let (points, rop) = self.read_blt(count, 3, aptl, how)?;
            let fmt = self.read_format(pbmi, true).ok_or(PMERR_INV_INFO_TABLE)?;
            let len = fmt.data_len(fmt.cy).ok_or(PMERR_INV_INFO_TABLE)?;
            let data = self.read_bytes_at(bits, len).ok_or(PMERR_INVALID_PARAMETERS)?;
            self.shared.window_mgr.lock_or_recover().takes_blits(hps)?;
            Ok(Element::Bits { image: Arc::new(decode_surface(&fmt, &data)), points, rop })
        };
        match read() {
            Ok(e) => self.element(tid, hps, e),
            Err(code) => self.pm_fail_value(tid, code, GPI_ERROR),
        }
    }

    /// The bits of a `GpiDrawBits`.
    pub(super) fn draw_kept_bits(&self, hps: u32, image: &Surface, points: &[(i64, i64)], rop: u8) -> Result<(), u32> {
        let (target, src_rect) = self.world_blt(hps, points)?;
        self.blit(hps, target, BlitSource::Local(image), src_rect, rop)
    }

    /// Draw `src` of bitmap `hbm` (the whole bitmap when `None`) at `dst`;
    /// both exclusive, its pels changed on the way as `change` says. Returns
    /// TRUE / FALSE.
    fn draw_bitmap(&self, hps: u32, hbm: u32, src: Option<Rect64>, dst: Rect64, rop: u8, change: Option<PelChange>) -> Result<(), u32> {
        let surface = self.bitmap_surface(hbm).ok_or(PMERR_INV_HBITMAP)?;
        let (w, h) = { let s = surface.lock_or_recover(); (s.width as i64, s.height as i64) };
        let src = src.unwrap_or((0, 0, w, h));
        let from = match change {
            Some(change) => BlitSource::Changed(surface, change),
            None => BlitSource::Shared(surface, (0, 0)),
        };
        self.blit(hps, dst, from, src, rop)
    }
}

/// `src` resampled (nearest pel) to `w` × `h`.
fn stretched(src: &Surface, w: u32, h: u32) -> Surface {
    let mut out = Surface::new(w, h);
    let (w, h) = (out.width as i64, out.height as i64);
    let (sw, sh) = (src.width as i64, src.height as i64);
    for y in 0..h {
        let row: Vec<u32> = (0..w).map(|x| src.pel((x * sw / w) as i32, (y * sh / h) as i32).unwrap_or(0)).collect();
        out.put_row(y as i32, &row);
    }
    out
}

impl super::Loader {
    /// WinDrawBitmap: `pdst` is a RECTL with DBM_STRETCH, else a POINTL.
    /// DBM_INVERT and DBM_XOR select the raster operation. The 1 bits of a
    /// monochrome bitmap are drawn in the first of `colors`, the 0 bits in
    /// the second, or with DBM_IMAGEATTRS in the presentation space's
    /// colours; DBM_HALFTONE turns every other pel into ones.
    pub(super) fn win_draw_bitmap(&self, vcpu_id: u32, hps: u32, hbm: u32, (psrc, pdst): (GuestPtr, GuestPtr),
                       colors: (u32, u32), fl: u32) -> ApiResult {
        let found = {
            let wm = self.shared.window_mgr.lock_or_recover();
            wm.ps_map.get(&hps).map(|ps| {
                let mono = wm.bitmaps.get(&hbm).is_some_and(|b| b.bit_count == 1 && b.planes == 1);
                mono.then(|| if fl & DBM_IMAGEATTRS != 0 { (ps.color(Prim::Image), ps.back_color(Prim::Image)) }
                    else { (ps.resolve_color(colors.0), ps.resolve_color(colors.1)) })
            })
        };
        let Some(mono) = found else { return self.pm_fail(vcpu_id, PMERR_INV_HPS) };
        if self.bitmap_surface(hbm).is_none() { return self.pm_fail(vcpu_id, PMERR_INV_HBITMAP); }
        let halftone = fl & DBM_HALFTONE != 0;
        let change = (mono.is_some() || halftone).then_some(PelChange { mono, halftone });
        if !self.pm_check_flags(vcpu_id, fl, super::pm_flags::BITMAP_FLAGS) { return ApiResult::Normal(0); }
        let rect = |p: GuestPtr| -> Option<(i64, i64, i64, i64)> {
            let v = |i: u64| self.i32_at(p, 4 * i).map(|v| v as i64);
            Some((v(0)?, v(1)?, v(2)?, v(3)?))
        };
        let src = if !psrc.is_null() {
            match rect(psrc) { Some(r) => Some(r), None => return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS) }
        } else { None };
        let dst = if fl & DBM_STRETCH != 0 {
            rect(pdst)
        } else {
            let size = src.map(|(x0, y0, x1, y1)| (x1 - x0, y1 - y0)).or_else(|| {
                let wm = self.shared.window_mgr.lock_or_recover();
                wm.bitmaps.get(&hbm).map(|b| {
                    let s = b.surface.lock_or_recover();
                    (s.width as i64, s.height as i64)
                })
            });
            match (self.i32_at(pdst, 0), self.i32_at(pdst, 4), size) {
                (Some(x), Some(y), Some((w, h))) => Some((x as i64, y as i64, x as i64 + w, y as i64 + h)),
                _ => None,
            }
        };
        let Some(dst) = dst else { return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS) };
        let rop = if fl & DBM_INVERT != 0 { ROP_NOTSRCCOPY }
            else if fl & DBM_XOR != 0 { ROP_SRCINVERT } else { ROP_SRCCOPY };
        ApiResult::Normal(self.gpi_done(vcpu_id, self.draw_bitmap(hps, hbm, src, dst, rop as u8, change)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::surface::MAX_SURFACE_DIM;

    fn header2(cx: u32, cy: u32, bits: u16, palette: &[u32]) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend(MIN_HEADER2_LEN.to_le_bytes());
        b.extend(cx.to_le_bytes());
        b.extend(cy.to_le_bytes());
        b.extend(1u16.to_le_bytes());
        b.extend(bits.to_le_bytes());
        for &c in palette {
            b.extend([c as u8, (c >> 8) as u8, (c >> 16) as u8, 0]);
        }
        b
    }

    /// The bits of a monochrome bitmap are drawn in the colours given, or
    /// the presentation space's; the halftone turns every other pel to one.
    #[test]
    fn what_win_draw_bitmap_changes_on_the_way() {
        let (fore, back) = (0x0011_2233, 0x0044_5566);
        let mono = PelChange { mono: Some((fore, back)), halftone: false };
        assert_eq!((mono.at(0, 0, ALL_ONES), mono.at(1, 0, 0)), (fore, back));
        let half = PelChange { halftone: true, ..mono };
        assert_eq!((half.at(0, 0, 0), half.at(1, 0, 0), half.at(1, 0, ALL_ONES)), (fore, back, fore));
        let colour = PelChange { mono: None, halftone: true };
        assert_eq!((colour.at(2, 2, 0x12), colour.at(2, 3, 0x12)), (ALL_ONES, 0x12));
    }

    #[test]
    fn headers_of_both_layouts_parse() {
        let h = header2(3, 2, 4, &[0x0011_2233; 16]);
        let f = parse_header(&h, true).unwrap();
        assert_eq!((f.cx, f.cy, f.bit_count, f.header_len), (3, 2, 4, 16));
        assert_eq!(f.palette, vec![0x0011_2233; 16]);
        assert_eq!(f.row_bytes(), 4);

        let mut old = Vec::new();
        old.extend(12u32.to_le_bytes());
        for v in [33u16, 5, 1, 1] { old.extend(v.to_le_bytes()); }
        old.extend([0, 0, 0, 0xFF, 0xFF, 0xFF]);
        let f = parse_header(&old, true).unwrap();
        assert_eq!((f.cx, f.cy, f.bit_count, f.entry_len()), (33, 5, 1, 3));
        assert_eq!(f.palette, vec![0, 0x00FF_FFFF]);
        assert_eq!(f.row_bytes(), 8, "33 bits round up to two ULONGs");
    }

    #[test]
    fn unsupported_headers_are_rejected() {
        assert!(parse_header(&header2(2, 2, 16, &[]), false).is_none(), "16 bits");
        assert!(parse_header(&header2(MAX_SURFACE_DIM + 1, 1, 24, &[]), false).is_none());
        let mut h = header2(2, 2, 24, &[]);
        h[12] = 2; // two planes
        assert!(parse_header(&h, false).is_none());
        let mut h = header2(2, 2, 24, &[]);
        h[0] = 13; // bad cbFix
        assert!(parse_header(&h, false).is_none());
        assert!(parse_header(&header2(2, 2, 8, &[1, 2]), true).is_none(), "palette cut short");
        assert!(parse_header(&[1, 2], false).is_none());
    }

    #[test]
    fn rows_round_trip_in_every_depth() {
        let pels = [0x0000_0000, 0x00FF_FFFF, 0x00FF_0000, 0x0000_FF00, 0x0000_00FF];
        for bits in [1u16, 4, 8, 24, 32] {
            let palette = standard_palette(bits);
            let fmt = BitmapFormat::uncompressed(5, 1, bits, 16, palette);
            let row = encode_row(&fmt, &pels);
            assert_eq!(row.len(), fmt.row_bytes());
            let back = decode_row(&fmt, &row);
            let want: Vec<u32> = if bits == 1 {
                vec![0, 0x00FF_FFFF, 0, 0, 0] // nearest of black / white
            } else { pels.to_vec() };
            assert_eq!(back, want, "{bits} bits");
        }
    }

    #[test]
    fn standard_palettes_have_the_right_sizes() {
        assert_eq!(standard_palette(1).len(), 2);
        assert_eq!(standard_palette(4).len(), 16);
        assert_eq!(standard_palette(8).len(), 256);
        assert!(standard_palette(24).is_empty());
    }

    /// A "BM" file and the same file inside a "BA" array decode to the same
    /// pels; offBits counts from the start of the resource.
    #[test]
    fn bitmap_resources_decode() {
        // 2×2, 24 bits: bottom row red, blue; top row green, white.
        let info = header2(2, 2, 24, &[]);
        let rows: [[u8; 8]; 2] = [[0, 0, 255, 255, 0, 0, 0, 0], [0, 255, 0, 255, 255, 255, 0, 0]];
        let file = |prefix: usize| {
            let off_bits = (prefix + FILE_HEADER_LEN + info.len()) as u32;
            let mut f = Vec::new();
            f.extend(BFT_BMAP.to_le_bytes());
            f.extend(0u32.to_le_bytes());
            f.extend([0u8; 4]);
            f.extend(off_bits.to_le_bytes());
            f.extend(&info);
            f.extend(rows.concat());
            f
        };
        let mut array = Vec::new();
        array.extend(BFT_BITMAPARRAY.to_le_bytes());
        array.extend([0u8; 12]);
        array.extend(file(ARRAY_HEADER_LEN));
        for res in [file(0), array] {
            let (fmt, s) = parse_bitmap_resource(&res).unwrap();
            assert_eq!((fmt.cx, fmt.cy), (2, 2));
            assert_eq!(s.row_pels(0), Some(vec![0x00FF_0000, 0x0000_00FF]));
            assert_eq!(s.row_pels(1), Some(vec![0x0000_FF00, 0x00FF_FFFF]));
        }
        assert!(parse_bitmap_resource(b"XX").is_none());
        assert!(parse_bitmap_resource(&file(0)[..40]).is_none(), "truncated pel data");
    }
}

/// The entry points, called through the PMGPI / PMWIN dispatchers as a guest
/// would call them.
#[cfg(test)]
mod rle_tests {
    use super::*;

    const PAL: [u32; 4] = [0x000000, 0xFF0000, 0x00FF00, 0x0000FF];

    fn fmt(cx: u32, bits: u16, compression: u32) -> BitmapFormat {
        BitmapFormat { compression, image_len: 0, ..BitmapFormat::uncompressed(cx, 0, bits, 16, PAL.to_vec()) }
    }

    fn rows(f: &BitmapFormat, data: &[u8], n: u32) -> Vec<Vec<Option<u32>>> {
        decode_rows(f, data, n)
    }

    const K: Option<u32> = Some(0x000000);
    const R: Option<u32> = Some(0xFF0000);
    const G: Option<u32> = Some(0x00FF00);
    const B: Option<u32> = Some(0x0000FF);

    #[test]
    fn rle8_runs_end_of_line_and_end_of_bitmap() {
        let f = fmt(5, 8, BCA_RLE8);
        // Row 0: 3 red, 2 green. Row 1: 1 blue, end of line. End.
        let data = [3, 1, 2, 2, 0, 0, 1, 3, 0, 0, 0, 1];
        assert_eq!(rows(&f, &data, 3), vec![
            vec![R, R, R, G, G],
            vec![B, None, None, None, None],
            vec![None; 5],
        ]);
    }

    #[test]
    fn rle8_delta_and_padded_literals() {
        let f = fmt(6, 8, BCA_RLE8);
        // Delta right 2, up 1; then 3 literal pels (odd: one pad byte);
        // then a run of 1 black.
        let data = [0, 2, 2, 1, 0, 3, 1, 2, 3, 0xEE, 1, 0, 0, 1];
        assert_eq!(rows(&f, &data, 2), vec![
            vec![None; 6],
            vec![None, None, R, G, B, K],
        ]);
    }

    #[test]
    fn rle4_alternates_nibbles() {
        let f = fmt(5, 4, BCA_RLE4);
        // Run of 5 from 0x12: 1,2,1,2,1. Then end of line; 3 literal
        // nibbles 0x30 0x10 → 3,0,1 (2 bytes, already even).
        let data = [5, 0x12, 0, 0, 0, 3, 0x30, 0x10, 0, 1];
        assert_eq!(rows(&f, &data, 2), vec![
            vec![R, G, R, G, R],
            vec![B, K, R, None, None],
        ]);
    }

    #[test]
    fn rle24_values_are_blue_green_red() {
        let f = fmt(4, 24, BCA_RLE24);
        // Run of 2 of (b=0x30, g=0x20, r=0x10); 3 literal pels (9 bytes,
        // one pad byte).
        let data = [2, 0x30, 0x20, 0x10, 0, 3, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 1];
        let out = rows(&f, &data, 2);
        assert_eq!(out[0][..2], [Some(0x102030), Some(0x102030)]);
        assert_eq!(out[0][2..], [Some(0x030201), Some(0x060504)], "the third pel falls off the row");
    }

    #[test]
    fn malformed_streams_are_safe() {
        let f = fmt(4, 8, BCA_RLE8);
        for data in [&[255u8, 1][..], &[0, 2][..], &[0, 200, 1][..], &[0, 2, 255, 255, 3, 1][..], &[7][..], &[][..]] {
            let out = rows(&f, data, 3);
            assert_eq!(out.len(), 3);
            assert!(out.iter().all(|r| r.len() == 4));
        }
        // A run longer than the row is cut off at its end.
        assert_eq!(rows(&f, &[255, 1], 1), vec![vec![R, R, R, R]]);
    }

    #[test]
    fn headers_accept_matching_rle_formats_only() {
        let header = |bits: u16, compression: u32, image_len: u32| {
            let mut b = Vec::new();
            b.extend(24u32.to_le_bytes());
            b.extend(4u32.to_le_bytes());
            b.extend(2u32.to_le_bytes());
            b.extend(1u16.to_le_bytes());
            b.extend(bits.to_le_bytes());
            b.extend(compression.to_le_bytes());
            b.extend(image_len.to_le_bytes());
            b
        };
        let f = parse_header(&header(8, BCA_RLE8, 10), false).expect("RLE8 at 8 bits");
        assert_eq!((f.compression, f.image_len, f.data_len(2)), (BCA_RLE8, 10, Some(10)));
        assert!(parse_header(&header(4, BCA_RLE4, 10), false).is_some());
        assert!(parse_header(&header(24, BCA_RLE24, 10), false).is_some());
        assert!(parse_header(&header(4, BCA_RLE8, 10), false).is_none(), "RLE8 needs 8 bits");
        assert!(parse_header(&header(8, 3, 10), false).is_none(), "BCA_HUFFMAN1D");
        let missing = parse_header(&header(8, BCA_RLE8, 0), false).unwrap();
        assert_eq!(missing.data_len(2), None, "compressed data needs cbImage");
        let huge = parse_header(&header(8, BCA_RLE8, u32::MAX), false).unwrap();
        assert_eq!(huge.data_len(2), None, "cbImage beyond any useful stream");
        let plain = parse_header(&header(8, BCA_UNCOMP, 0), false).unwrap();
        assert_eq!(plain.data_len(2), Some(8), "uncompressed: padded rows");
    }
}

#[cfg(test)]
mod api_tests {
    use super::super::constants::*;
    use super::super::mutex_ext::MutexExt;
    use super::super::vm_backend::mock::MockVcpu;
    use super::super::{ApiResult, Loader};

    const ESP: u32 = 0x1000;
    const PTS: u32 = 0x4000;  // POINTL arrays
    const HDR: u32 = 0x4100;  // bitmap headers
    const DATA: u32 = 0x4400; // pel data
    const TBL: u32 = 0x4800;  // colour tables / CAPS arrays

    fn call(loader: &Loader, gpi: bool, ordinal: u32, args: &[u32]) -> u32 {
        let mut vcpu = MockVcpu::new();
        vcpu.regs.rsp = ESP as u64;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(ESP + 4 + i as u32 * 4, a).unwrap();
        }
        let r = if gpi {
            loader.handle_pmgpi_call(&mut vcpu, 0, ordinal)
        } else {
            loader.handle_pmwin_call(&mut vcpu, 0, ordinal)
        };
        match r { ApiResult::Normal(v) => v, _ => panic!("unexpected ApiResult") }
    }
    fn gpi(l: &Loader, ord: u32, args: &[u32]) -> u32 { call(l, true, ord, args) }
    fn win(l: &Loader, ord: u32, args: &[u32]) -> u32 { call(l, false, ord, args) }

    fn points(l: &Loader, pts: &[(i32, i32)]) -> u32 {
        for (i, &(x, y)) in pts.iter().enumerate() {
            l.guest_write::<i32>(PTS + 8 * i as u32, x).unwrap();
            l.guest_write::<i32>(PTS + 8 * i as u32 + 4, y).unwrap();
        }
        PTS
    }

    /// A 16-byte BITMAPINFOHEADER2 at HDR.
    fn header(l: &Loader, cx: u32, cy: u32, bits: u16) -> u32 {
        l.guest_write::<u32>(HDR, 16).unwrap();
        l.guest_write::<u32>(HDR + 4, cx).unwrap();
        l.guest_write::<u32>(HDR + 8, cy).unwrap();
        l.guest_write::<u16>(HDR + 12, 1).unwrap();
        l.guest_write::<u16>(HDR + 14, bits).unwrap();
        HDR
    }

    /// A window with a WinGetPS presentation space.
    fn window_ps(l: &Loader) -> (u32, u32) {
        let hwnd = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let h = wm.create_window("Test".into(), 0, 0);
            let w = wm.get_window_mut(h).unwrap();
            (w.cx, w.cy) = (64, 32);
            h
        };
        (hwnd, win(l, 757, &[hwnd]))
    }

    /// A memory DC, a PS associated with it and an 8×4 24-bit bitmap
    /// selected into it: `(hdc, hps, hbm)`.
    fn memory_ps(l: &Loader) -> (u32, u32, u32) {
        let hdc = gpi(l, 610, &[0, OD_MEMORY, 0, 0, 0, 0]);
        assert_ne!(hdc, DEV_ERROR);
        let hps = gpi(l, 369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]);
        assert_ne!(hps, 0);
        let hbm = gpi(l, 598, &[hps, header(l, 8, 4, 24), 0, 0, 0]);
        assert_ne!(hbm, 0);
        assert_eq!(gpi(l, 506, &[hps, hbm]), 0, "nothing was selected before");
        (hdc, hps, hbm)
    }

    fn pel(l: &Loader, hps: u32, x: i32, y: i32) -> u32 {
        gpi(l, 476, &[hps, points(l, &[(x, y)])])
    }

    /// The code of the last error, which it takes.
    fn last_error(l: &Loader) -> u32 { l.shared.pm_errors.take(0) & 0xFFFF }

    fn fill(l: &Loader, hps: u32, color: u32, (x1, y1, x2, y2): (i32, i32, i32, i32)) {
        gpi(l, 517, &[hps, color]);
        gpi(l, 404, &[hps, points(l, &[(x1, y1)])]);
        gpi(l, 356, &[hps, 1, points(l, &[(x2, y2)]), 0, 0]); // DRO_FILL
    }

    const CLR_BLUE: u32 = 1;
    const CLR_RED: u32 = 2;

    /// Code review 2026-12-06: a process's bitmaps hold at most
    /// MAX_PROCESS_BITMAP_PELS together; a deleted one makes room again.
    #[test]
    fn bitmaps_are_bounded_per_process() {
        use super::super::pm_types::MAX_PROCESS_BITMAP_PELS;
        let l = Loader::new_mock();
        let side = 4096;
        let fit = MAX_PROCESS_BITMAP_PELS / (side * side);
        let (_, hps) = window_ps(&l);
        let create = || l.gpi_create_bitmap((hps, header(&l, side as u32, side as u32, 24)), 0, super::GuestPtr::narrow(0), 0);
        let hbms: Result<Vec<u32>, u32> = (0..fit).map(|_| create()).collect();
        assert_eq!(create(), Err(PMERR_INSUFFICIENT_MEMORY), "full");
        assert_eq!(l.gpi_delete_bitmap(hbms.unwrap()[0]), Ok(()));
        assert!(create().is_ok(), "room again");
    }

    /// Drawing through a memory PS lands in its bitmap, GpiBitBlt copies it
    /// to a window, and GpiQueryBitmapBits returns it bottom row first.
    #[test]
    fn memory_ps_draws_into_its_bitmap_and_blits_to_a_window() {
        let l = Loader::new_mock();
        let (_, mps, hbm) = memory_ps(&l);
        fill(&l, mps, CLR_RED, (0, 0, 7, 3));
        fill(&l, mps, CLR_BLUE, (0, 0, 3, 1));
        assert_eq!(pel(&l, mps, 1, 1), CLR_BLUE);
        assert_eq!(pel(&l, mps, 5, 2), CLR_RED);
        assert_eq!(pel(&l, mps, 8, 0), GPI_ALTERROR as u32, "outside the 8×4 bitmap");
        assert_eq!(last_error(&l), PMERR_PEL_NOT_AVAILABLE);

        // Copy the bitmap to window (10, 10) with three points.
        let (hwnd, wps) = window_ps(&l);
        let p = points(&l, &[(10, 10), (18, 14), (0, 0)]);
        assert_eq!(gpi(&l, 355, &[wps, mps, 3, p, ROP_SRCCOPY, 0]), GPI_OK);
        assert_eq!(pel(&l, wps, 11, 11), CLR_BLUE);
        assert_eq!(pel(&l, wps, 17, 13), CLR_RED);
        assert_eq!(pel(&l, wps, 18, 13), 0, "target is exclusive at the right");
        assert!(l.shared.window_mgr.lock_or_recover().dirty.contains(&hwnd));

        // Read the bitmap back as 24-bit rows: row 0 starts blue, blue…
        header(&l, 0, 0, 24);
        assert_eq!(gpi(&l, 599, &[mps, 0, 4, DATA, HDR]), 4);
        assert_eq!(l.guest_read::<u32>(HDR + 4), Some(8), "cx filled in");
        assert_eq!(l.guest_read::<u32>(HDR + 8), Some(4), "cy filled in");
        let row0 = l.guest_read_bytes(DATA, 24).unwrap();
        assert_eq!(&row0[..6], &[0xFF, 0, 0, 0xFF, 0, 0], "blue as B, G, R");
        assert_eq!(&row0[12..15], &[0, 0, 0xFF], "red");

        // …and write a green row 3 with GpiSetBitmapBits.
        let green: Vec<u8> = (0..8).flat_map(|_| [0u8, 0xFF, 0]).collect();
        l.guest_write_bytes(DATA, &green).unwrap();
        header(&l, 8, 1, 24);
        assert_eq!(gpi(&l, 602, &[mps, 3, 1, DATA, HDR]), 1);
        assert_eq!(gpi(&l, 476, &[mps, points(&l, &[(4, 3)])]), CLR_GREEN_INDEX);
        assert_eq!(gpi(&l, 602, &[mps, 4, 1, DATA, HDR]), 0, "past the last row");

        // Header queries report the size and format the bitmap was made with.
        l.guest_write::<u32>(HDR, 16).unwrap();
        assert_eq!(gpi(&l, 601, &[hbm, HDR]), GPI_OK);
        assert_eq!((l.guest_read::<u32>(HDR + 4), l.guest_read::<u16>(HDR + 14)), (Some(8), Some(24)));
        assert_eq!(gpi(&l, 573, &[hbm, HDR]), GPI_OK);
        assert_eq!((l.guest_read::<u32>(HDR), l.guest_read::<u16>(HDR + 4)), (Some(12), Some(8)));
    }

    const CLR_GREEN_INDEX: u32 = 4;

    /// A window may be 2^20 pels a side, a surface not: a transfer and a
    /// flood take memory for the surface's pels only (they took it for the
    /// window's, up to the session's whole 8 GB and past it).
    #[test]
    fn a_huge_window_takes_memory_for_its_surface_only() {
        const HUGE: i32 = 1 << 20;
        const FF_SURFACE: u32 = 1;
        let l = Loader::new_mock();
        let (_, mps, _) = memory_ps(&l);
        fill(&l, mps, CLR_RED, (0, 0, 7, 3));
        let client = {
            let mut wm = l.shared.window_mgr.lock_or_recover();
            let frame = wm.create_window("Frame".into(), super::super::constants::HWND_DESKTOP, 0);
            let client = wm.create_window("App".into(), frame, 0);
            wm.frame_to_client.insert(frame, client);
            for (h, geo) in [(frame, (0, 0, 64, 48)), (client, (-10, 5, HUGE, HUGE))] {
                let w = wm.get_window_mut(h).unwrap();
                ((w.x, w.y, w.cx, w.cy), w.visible) = (geo, true);
            }
            client
        };
        let hps = win(&l, 757, &[client]);
        let p = points(&l, &[(0, 0), (HUGE, HUGE), (0, 0), (8, 4)]);
        assert_eq!(gpi(&l, 355, &[hps, mps, 4, p, ROP_SRCCOPY, 0]), GPI_OK);
        assert_eq!((pel(&l, hps, 10, 0), pel(&l, hps, 73, 42)), (CLR_RED, CLR_RED), "the corners of what the surface shows of it");
        gpi(&l, 404, &[hps, points(&l, &[(20, 20)])]);
        gpi(&l, 517, &[hps, CLR_BLUE]);
        assert_eq!(gpi(&l, 560, &[hps, FF_SURFACE, CLR_RED]), GPI_OK);
        assert_eq!((pel(&l, hps, 10, 0), pel(&l, hps, 73, 42)), (CLR_BLUE, CLR_BLUE));
        gpi(&l, 404, &[hps, points(&l, &[(HUGE - 1, 20)])]);
        assert_eq!(gpi(&l, 560, &[hps, FF_SURFACE, CLR_BLUE]), GPI_ERROR, "where there is no pel");
        assert_eq!(last_error(&l), super::super::pm_image::PMERR_START_POINT_CLIPPED);
    }

    #[test]
    fn bitmap_selection_rules() {
        let l = Loader::new_mock();
        let (hdc, mps, hbm) = memory_ps(&l);
        let (_, wps) = window_ps(&l);
        assert_eq!(gpi(&l, 506, &[wps, hbm]), HBM_ERROR, "window PS has no memory DC");
        assert_eq!(last_error(&l), PMERR_INCORRECT_DC_TYPE);
        assert_eq!(gpi(&l, 369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]), 0, "one space a device context");
        assert_eq!(last_error(&l), PMERR_DC_IS_ASSOCIATED);
        let (_, other, _) = memory_ps(&l);
        assert_eq!(gpi(&l, 506, &[other, hbm]), HBM_ERROR, "already selected elsewhere");
        assert_eq!(last_error(&l), PMERR_BITMAP_IN_USE);
        assert_eq!(gpi(&l, 506, &[mps, 0xBAD]), HBM_ERROR, "unknown bitmap");
        assert_eq!(last_error(&l), PMERR_INV_HBITMAP);
        assert_eq!(gpi(&l, 371, &[hbm]), GPI_ERROR, "cannot delete a selected bitmap");
        assert_eq!(last_error(&l), PMERR_BITMAP_IS_SELECTED);
        assert_eq!(gpi(&l, 506, &[mps, 0]), hbm, "deselect returns it");
        assert_eq!(gpi(&l, 371, &[hbm]), GPI_OK);
        assert_eq!(gpi(&l, 371, &[hbm]), GPI_ERROR, "already deleted");
        assert_eq!(gpi(&l, 369, &[0, 0xBAD, 0, PU_PELS | GPIA_ASSOC]), 0, "unknown DC");
        assert_eq!(gpi(&l, 604, &[hdc]), DEV_ERROR, "a space draws on it");
        assert_eq!(last_error(&l), PMERR_DC_IS_ASSOCIATED);
        assert_eq!(gpi(&l, 351, &[mps, hdc]), GPI_ERROR);
        assert_eq!(last_error(&l), PMERR_PS_IS_ASSOCIATED);
        assert_eq!(gpi(&l, 351, &[mps, 0]), GPI_OK);
        assert_eq!(gpi(&l, 604, &[hdc]), DEV_OK);
        assert_eq!(gpi(&l, 604, &[hdc]), DEV_ERROR);
        assert_eq!(last_error(&l), PMERR_INV_HDC);
        // The PDF printer (ADR-0202): no open data, or its queue named.
        let printer = gpi(&l, 610, &[0, 2 /* OD_QUEUED */, 0, 0, 0, 0]);
        assert_ne!(printer, DEV_ERROR, "the PDF printer");
        assert_eq!(gpi(&l, 604, &[printer]), DEV_OK);
        const OPEN_DATA: u32 = 0x6000;
        const QUEUE: u32 = 0x6100;
        l.guest_write::<u32>(OPEN_DATA, QUEUE).unwrap();
        l.guest_write_bytes(QUEUE, b"pdf\0").unwrap();
        let printer = gpi(&l, 610, &[0, 5 /* OD_DIRECT */, 0, 1, OPEN_DATA, 0]);
        assert_ne!(printer, DEV_ERROR, "PDF named, case aside");
        assert_eq!(gpi(&l, 604, &[printer]), DEV_OK);
        l.guest_write_bytes(QUEUE, b"LPT1Q\0").unwrap();
        assert_eq!(gpi(&l, 610, &[0, 2, 0, 1, OPEN_DATA, 0]), DEV_ERROR, "another queue");
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, super::super::pmspl::PMERR_SPL_QUEUE_NOT_FOUND);
        assert_eq!(gpi(&l, 610, &[0, 3 /* OD_INFO's neighbour, no type */, 0, 0, 0, 0]), DEV_ERROR);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, super::super::pmspl::PMERR_INV_DC_TYPE);
        // Unsupported formats are refused.
        assert_eq!(gpi(&l, 598, &[wps, header(&l, 4, 4, 16), 0, 0, 0]), 0);
        assert_eq!(gpi(&l, 598, &[wps, header(&l, 0, 4, 24), 0, 0, 0]), 0);
    }

    /// ADR-0212 step 1: a metafile device context records what its
    /// presentation space draws; `DevCloseDC` gives the metafile, which is
    /// copied and deleted, its picture never the program's bitmap.
    #[test]
    fn a_metafile_device_context_records_a_picture() {
        use super::super::pm_metafile::{MAX_METAFILES, OD_METAFILE, OD_METAFILE_NOQUERY, PAGE_CX, PAGE_CY, PMERR_INV_HMF,
                                        PMERR_TOO_MANY_METAFILES_IN_USE};
        let l = Loader::new_mock();
        // Its description: the DEVOPENSTRUC's fifth field, pszComment.
        const OPEN_DATA: u32 = 0x6000;
        const DESCRIPTION: u32 = 0x6100;
        for i in 0..5 { l.guest_write::<u32>(OPEN_DATA + 4 * i, 0).unwrap(); }
        l.guest_write::<u32>(OPEN_DATA + 16, DESCRIPTION).unwrap();
        l.guest_write_bytes(DESCRIPTION, b"A drawing\0").unwrap();
        let hdc = gpi(&l, 610, &[0, OD_METAFILE, 0, 5, OPEN_DATA, 0]);
        assert_ne!(hdc, DEV_ERROR);
        let hps = gpi(&l, 369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]);
        assert_ne!(hps, 0, "a presentation space on it");
        gpi(&l, 517, &[hps, 0x0000_0001 /* CLR_BLUE */]);
        gpi(&l, 404, &[hps, points(&l, &[(10, 10)])]);
        gpi(&l, 356, &[hps, 1 /* DRO_FILL */, points(&l, &[(20, 20)]), 0, 0]);
        let page = match l.shared.window_mgr.lock().unwrap().dcs.get(&hdc) {
            Some(&super::super::pm_types::DeviceContext::Metafile(page)) => page,
            other => panic!("{other:?}"),
        };
        // The page is Warpine's: not selected, deleted or tagged.
        let (_, mps, _) = memory_ps(&l);
        assert_eq!(gpi(&l, 506, &[mps, page]), HBM_ERROR);
        assert_eq!(gpi(&l, 371, &[page]), GPI_ERROR);
        assert_eq!(gpi(&l, 351, &[hps, 0]), GPI_OK);
        let hmf = gpi(&l, 604, &[hdc]);
        assert!(hmf != DEV_ERROR && hmf != DEV_OK, "DevCloseDC gives the metafile: {hmf:#x}");
        assert_eq!(gpi(&l, 604, &[hdc]), DEV_ERROR, "the device context is gone");
        {
            let wm = l.shared.window_mgr.lock().unwrap();
            let file = wm.metafiles.get(hmf).expect("the metafile");
            assert_eq!((file.bitmap, file.description.as_str()), (page, "A drawing"));
            let s = wm.bitmaps[&page].surface.lock().unwrap();
            assert_eq!((s.width, s.height), (PAGE_CX, PAGE_CY));
            // Drawn where the program drew; white elsewhere.
            assert_eq!(s.pel(15, 15), Some(0x0000_00FF));
            assert_eq!(s.pel(40, 40), Some(0x00FF_FFFF));
        }
        assert_eq!(gpi(&l, 506, &[mps, page]), HBM_ERROR, "a metafile's picture stays Warpine's");
        assert_eq!(gpi(&l, 371, &[page]), GPI_ERROR);
        // A copy has its own picture; each is deleted once.
        let copy = gpi(&l, 365, &[hmf]);
        assert!(copy != 0 && copy != hmf);
        {
            let wm = l.shared.window_mgr.lock().unwrap();
            let file = wm.metafiles.get(copy).unwrap();
            assert!(file.bitmap != page && file.description == "A drawing");
            assert_eq!(wm.bitmaps[&file.bitmap].surface.lock().unwrap().pel(15, 15), Some(0x0000_00FF));
        }
        assert_eq!(gpi(&l, 375, &[hmf]), GPI_OK);
        assert!(!l.shared.window_mgr.lock().unwrap().bitmaps.contains_key(&page), "its picture goes with it");
        assert_eq!(gpi(&l, 375, &[hmf]), GPI_ERROR);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HMF);
        assert_eq!(gpi(&l, 365, &[hmf]), 0, "nor copied once deleted");
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HMF);
        assert_eq!(gpi(&l, 365, &[0xBAD]), 0);
        assert_eq!(gpi(&l, 375, &[copy]), GPI_OK);
        // Without open data: no description. The count is bounded, open
        // recordings among it.
        let plain = gpi(&l, 610, &[0, OD_METAFILE_NOQUERY, 0, 0, 0, 0]);
        let first = gpi(&l, 604, &[plain]);
        assert_eq!(l.shared.window_mgr.lock().unwrap().metafiles.get(first).unwrap().description, "");
        let mut held = vec![first];
        while held.len() < MAX_METAFILES - 1 { held.push(gpi(&l, 365, &[first])); }
        assert!(held.iter().all(|&h| h != 0), "{} metafiles fit", MAX_METAFILES - 1);
        let recording = gpi(&l, 610, &[0, OD_METAFILE, 0, 0, 0, 0]);
        assert_ne!(recording, DEV_ERROR, "and one recording");
        assert_eq!(gpi(&l, 365, &[first]), 0, "no more");
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_TOO_MANY_METAFILES_IN_USE);
        assert_eq!(gpi(&l, 610, &[0, OD_METAFILE, 0, 0, 0, 0]), DEV_ERROR);
        for h in held { assert_eq!(gpi(&l, 375, &[h]), GPI_OK); }
        assert_ne!(gpi(&l, 604, &[recording]), DEV_ERROR);
        assert_eq!(l.shared.window_mgr.lock().unwrap().metafiles.len(), 1);
    }

    /// ADR-0212 step 2: GpiPlayMetaFile draws the picture without its
    /// page, bounds its options and its description, and names what is
    /// wrong.
    #[test]
    fn a_played_metafile_draws_its_picture_without_the_page() {
        use super::super::pm_metafile::{OD_METAFILE, PMERR_INV_HMF, PMERR_INV_PLAY_METAFILE_OPTION};
        let l = Loader::new_mock();
        let hdc = gpi(&l, 610, &[0, OD_METAFILE, 0, 0, 0, 0]);
        let rec = gpi(&l, 369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]);
        fill(&l, rec, CLR_RED, (1, 1, 2, 2));
        gpi(&l, 351, &[rec, 0]);
        let hmf = gpi(&l, 604, &[hdc]);
        let (_, mps, _) = memory_ps(&l);
        fill(&l, mps, CLR_BLUE, (0, 0, 3, 3));
        const OPTIONS: u32 = 0x6000;
        const SEGMENTS: u32 = 0x6100;
        const TEXT: u32 = 0x6200;
        for i in 0..16 { l.guest_write::<u32>(OPTIONS + 4 * i, 0).unwrap(); }
        l.guest_write::<u32>(SEGMENTS, 9).unwrap();
        l.guest_write_bytes(TEXT, b"xxxx").unwrap();
        let play = |count: u32, options: u32| gpi(&l, 411, &[mps, hmf, count, options, SEGMENTS, 4, TEXT]);
        let error = || l.shared.pm_errors.take(0) & 0xFFFF;
        // Suppressed: nothing drawn, the outputs written.
        l.guest_write::<u32>(OPTIONS + 4 * 5, 2 /* SUP_SUPPRESS */).unwrap();
        assert_eq!(play(9, OPTIONS), GPI_OK);
        assert_eq!(pel(&l, mps, 1, 1), CLR_BLUE);
        assert_eq!(l.guest_read::<u32>(SEGMENTS), Some(0));
        assert_eq!(l.guest_read::<u8>(TEXT), Some(0), "no description: an empty string");
        // Played: the red box over the blue, the page's white left out.
        l.guest_write::<u32>(OPTIONS + 4 * 5, 0).unwrap();
        assert_eq!(play(9, OPTIONS), GPI_OK);
        assert_eq!((pel(&l, mps, 1, 1), pel(&l, mps, 2, 2)), (CLR_RED, CLR_RED));
        assert_eq!((pel(&l, mps, 0, 0), pel(&l, mps, 3, 3)), (CLR_BLUE, CLR_BLUE), "the page is not drawn");
        // Fewer options than the two acted on, or none, play as the defaults.
        assert_eq!(play(3, OPTIONS), GPI_OK);
        assert_eq!(gpi(&l, 411, &[mps, hmf, 0, 0, 0, 0, 0]), GPI_OK);
        // What is refused.
        assert_eq!(play(14, OPTIONS), GPI_ERROR, "more options than there are");
        assert_eq!(error(), PMERR_INV_LENGTH_OR_COUNT);
        assert_eq!(play(9, 0), GPI_ERROR, "options counted but not given");
        assert_eq!(error(), PMERR_INV_LENGTH_OR_COUNT);
        for at in [4, 5] {
            l.guest_write::<u32>(OPTIONS + 4 * at, 3).unwrap();
            assert_eq!(play(9, OPTIONS), GPI_ERROR);
            assert_eq!(error(), PMERR_INV_PLAY_METAFILE_OPTION);
            l.guest_write::<u32>(OPTIONS + 4 * at, 0).unwrap();
        }
        assert_eq!(gpi(&l, 411, &[mps, 0xBAD, 0, 0, 0, 0, 0]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_HMF);
        assert_eq!(gpi(&l, 411, &[0xBAD, hmf, 0, 0, 0, 0, 0]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_HPS);
        gpi(&l, 517, &[mps, CLR_RED]);
        let kept = l.shared.window_mgr.lock().unwrap().ps_map[&mps].color(super::super::pm_attrs::Prim::Char);
        l.guest_write::<u32>(OPTIONS + 4 * 4, 2 /* RES_RESET */).unwrap();
        assert_eq!(gpi(&l, 411, &[mps, hmf, 9, OPTIONS, 0, 4, 0xFFFF_FFF0]), GPI_ERROR, "a description nowhere");
        assert_eq!(error(), PMERR_INVALID_PARAMETERS);
        assert_eq!(l.shared.window_mgr.lock().unwrap().ps_map[&mps].color(super::super::pm_attrs::Prim::Char), kept, "a call that fails resets nothing");
        l.guest_write::<u32>(OPTIONS + 4 * 4, 0).unwrap();
        // A reset: the presentation space's colour is the default again.
        gpi(&l, 517, &[mps, CLR_RED]);
        let color = |hps: u32| l.shared.window_mgr.lock().unwrap().ps_map[&hps].color(super::super::pm_attrs::Prim::Char);
        let red = color(mps);
        assert_eq!(play(9, OPTIONS), GPI_OK);
        assert_eq!(color(mps), red, "no reset unless asked");
        l.guest_write::<u32>(OPTIONS + 4 * 4, 2 /* RES_RESET */).unwrap();
        assert_eq!(play(9, OPTIONS), GPI_OK);
        assert_ne!(color(mps), red);
    }

    /// A metafile of which not every byte could be written is still there,
    /// and no file of it.
    #[test]
    fn a_metafile_that_does_not_fit_leaves_no_file() {
        use super::super::vfs::tests::MockBackend;
        const NAME: u32 = 0x6100;
        let l = Loader::new_mock();
        l.shared.drive_mgr.lock().unwrap().mount(2, Box::new(MockBackend));
        l.guest_write_bytes(NAME, b"C:\\FULL.MET\0").unwrap();
        let hdc = gpi(&l, 610, &[0, super::super::pm_metafile::OD_METAFILE, 0, 0, 0, 0]);
        let hmf = gpi(&l, 604, &[hdc]);
        last_error(&l);
        assert_eq!((gpi(&l, 500, &[hmf, NAME]), last_error(&l)), (GPI_ERROR, super::super::pm_metafile::PMERR_INSUFFICIENT_DISK_SPACE));
        assert_eq!(gpi(&l, 375, &[hmf]), GPI_OK, "it is still there");
    }

    /// ADR-0212 step 3: a metafile's stored bits are read whole or in
    /// parts, and set into another metafile they become its picture once
    /// they are whole; until then that metafile keeps its own.
    #[test]
    fn a_metafiles_bits_are_read_and_set() {
        use super::super::metafile_codec::{decode, HEADER_LEN, MAX_STORED_LEN};
        use super::super::pm_metafile::{OD_METAFILE, PMERR_INV_HMF, PMERR_INV_METAFILE_LENGTH, PMERR_INV_METAFILE_OFFSET,
                                        PMERR_METAFILE_LIMIT_EXCEEDED};
        let l = Loader::new_mock();
        let error = || l.shared.pm_errors.take(0) & 0xFFFF;
        let record = |color: u32| {
            let hdc = gpi(&l, 610, &[0, OD_METAFILE, 0, 0, 0, 0]);
            let hps = gpi(&l, 369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]);
            fill(&l, hps, color, (1, 1, 2, 2));
            gpi(&l, 351, &[hps, 0]);
            gpi(&l, 604, &[hdc])
        };
        let (red, blue) = (record(CLR_RED), record(CLR_BLUE));
        const BITS: u32 = 0x8000;
        let len = gpi(&l, 466, &[red]);
        assert!(len as usize > HEADER_LEN && len < 0x4000, "{len}");
        assert_eq!(gpi(&l, 465, &[red, 0, len, BITS]), GPI_OK);
        let bits = l.guest_read_bytes(BITS, len as usize).unwrap();
        let picture = decode(&bits).expect("the stored form");
        assert_eq!((picture.width, picture.height), (794, 1123));
        // Rows from the top: PM's (1, 1) is the second row from the bottom.
        assert_eq!(picture.pels[(1123 - 2) * 794 + 1], 0x00FF_0000);
        // A part, and what lies outside.
        assert_eq!(gpi(&l, 465, &[red, 8, 2, BITS]), GPI_OK);
        assert_eq!(l.guest_read::<u16>(BITS), Some(1), "the version");
        assert_eq!(gpi(&l, 465, &[red, len + 1, 0, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_METAFILE_OFFSET);
        assert_eq!(gpi(&l, 465, &[red, 1, len, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_METAFILE_LENGTH);
        assert_eq!(gpi(&l, 465, &[red, -1i32 as u32, 1, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_METAFILE_OFFSET);
        assert_eq!(gpi(&l, 466, &[0xBAD]), GPI_ALTERROR as u32);
        assert_eq!(error(), PMERR_INV_HMF);
        assert_eq!(gpi(&l, 465, &[0xBAD, 0, 1, BITS]), GPI_ERROR);
        // Set into the blue metafile in two parts: after the first it is
        // none, and its bits read back as they were set.
        l.guest_write_bytes(BITS, &bits).unwrap();
        let half = len / 2;
        let (_, mps, _) = memory_ps(&l);
        let shows = |hmf: u32| { fill(&l, mps, CLR_GREEN_INDEX, (0, 0, 3, 3)); gpi(&l, 411, &[mps, hmf, 0, 0, 0, 0, 0]); pel(&l, mps, 1, 1) };
        // Bytes that are no metafile first.
        l.guest_write_bytes(BITS + 0x4000, b"junk").unwrap();
        assert_eq!(gpi(&l, 536, &[blue, 0, 4, BITS + 0x4000]), GPI_OK);
        assert!(!l.shared.window_mgr.lock().unwrap().metafiles.get(blue).unwrap().whole);
        error();
        assert_eq!((shows(blue), error()), (CLR_GREEN_INDEX, crate::loader::pm_metafile::PMERR_INV_METAFILE), "nothing is drawn until the bits are whole");
        // Then the red one's bits in two parts, the second written into
        // the bytes the first left, not into a picture encoded anew.
        assert_eq!(gpi(&l, 536, &[blue, 0, half, BITS]), GPI_OK);
        assert_eq!(gpi(&l, 536, &[blue, half, len - half, BITS + half]), GPI_OK);
        {
            let wm = l.shared.window_mgr.lock().unwrap();
            let file = wm.metafiles.get(blue).unwrap();
            assert!(file.whole && file.pending.as_deref() == Some(&bits[..]), "kept as they were written");
        }
        assert_eq!(shows(blue), CLR_RED, "the bits became the picture");
        assert_eq!(gpi(&l, 466, &[blue]), len, "and read back the same");
        // Bits that are no metafile are kept, and read back; nothing is
        // played, and a copy is of the picture.
        l.guest_write_bytes(BITS, b"not a metafile").unwrap();
        assert_eq!(gpi(&l, 536, &[red, 0, 14, BITS]), GPI_OK);
        assert_eq!(gpi(&l, 466, &[red]), len);
        assert_eq!(gpi(&l, 465, &[red, 0, 3, BITS + 0x100]), GPI_OK);
        assert_eq!(l.guest_read_bytes(BITS + 0x100, 3).unwrap(), b"not");
        assert_eq!(shows(red), CLR_GREEN_INDEX);
        let copy = gpi(&l, 365, &[red]);
        assert!(l.shared.window_mgr.lock().unwrap().metafiles.get(copy).unwrap().pending.is_none());
        assert!(!l.shared.window_mgr.lock().unwrap().metafiles.get(red).unwrap().whole);
        // The bounds.
        assert_eq!(gpi(&l, 536, &[red, MAX_STORED_LEN as u32 + 1, 0, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_METAFILE_OFFSET);
        assert_eq!(gpi(&l, 536, &[red, MAX_STORED_LEN as u32, 1, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_METAFILE_LENGTH);
        assert_eq!(gpi(&l, 536, &[red, 0, u32::MAX, BITS]), GPI_ERROR);
        assert_eq!(gpi(&l, 536, &[0xBAD, 0, 1, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_INV_HMF);
        // A process's bits being set are bounded over all its metafiles
        // (round ten K2), at two of the longest stored form: red's grow to
        // one, so a second as long, beside blue's bits, is refused, and
        // that metafile keeps what it has; deleted, blue's bits free the
        // room.
        assert_eq!(gpi(&l, 536, &[red, MAX_STORED_LEN as u32 - 1, 1, BITS]), GPI_OK);
        assert_eq!(gpi(&l, 536, &[copy, 0, 14, BITS]), GPI_OK);
        assert_eq!(gpi(&l, 536, &[copy, MAX_STORED_LEN as u32 - 1, 1, BITS]), GPI_ERROR);
        assert_eq!(error(), PMERR_METAFILE_LIMIT_EXCEEDED);
        assert_eq!(gpi(&l, 466, &[copy]), len, "refused, it keeps what it has");
        assert_eq!(gpi(&l, 375, &[blue]), GPI_OK);
        assert_eq!(gpi(&l, 536, &[copy, MAX_STORED_LEN as u32 - 1, 1, BITS]), GPI_OK);
    }

    /// ADR-0212 step 4: the clipboard owns a metafile set on it, gives
    /// its handle back, and frees it when it is emptied or replaced.
    #[test]
    fn the_clipboard_owns_its_metafile() {
        use super::super::pm_metafile::{OD_METAFILE, PMERR_INV_HMF};
        let l = Loader::new_mock();
        let record = || { let hdc = gpi(&l, 610, &[0, OD_METAFILE, 0, 0, 0, 0]); gpi(&l, 604, &[hdc]) };
        let (first, second) = (record(), record());
        let held = |hmf: u32| l.shared.window_mgr.lock().unwrap().metafiles.get(hmf).is_some();
        assert_eq!(win(&l, 793, &[0]), 1, "WinOpenClipbrd");
        assert_eq!(win(&l, 854, &[0, 0xBAD, CF_METAFILE, CFI_HANDLE]), 0, "no metafile");
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, PMERR_INV_HMF);
        assert_eq!(win(&l, 806, &[0, CF_METAFILE]), 0);
        assert_eq!(win(&l, 854, &[0, first, CF_METAFILE, CFI_HANDLE]), 1);
        assert_eq!(win(&l, 806, &[0, CF_METAFILE]), first);
        // Set again, it stays; replaced, it is freed.
        assert_eq!(win(&l, 854, &[0, first, CF_METAFILE, CFI_HANDLE]), 1);
        assert!(held(first));
        assert_eq!(win(&l, 854, &[0, second, CF_METAFILE, CFI_HANDLE]), 1);
        assert!(!held(first) && held(second));
        assert_eq!(win(&l, 806, &[0, CF_METAFILE]), second);
        // The clipboard's metafile is not the program's to delete; set
        // without a handle, it is freed.
        assert_eq!(gpi(&l, 375, &[second]), GPI_ERROR);
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, super::super::pm_metafile::PMERR_METAFILE_IN_USE);
        assert!(held(second));
        let third = record();
        assert_eq!(win(&l, 854, &[0, third, CF_METAFILE, CFI_HANDLE]), 1);
        assert_eq!(win(&l, 854, &[0, 0, CF_METAFILE, CFI_HANDLE]), 0, "no handle: promised, which answers FALSE");
        assert_eq!(l.shared.pm_errors.take(0) & 0xFFFF, 0, "without an error");
        assert!(!held(third));
        assert_eq!(win(&l, 806, &[0, CF_METAFILE]), 0);
        let second = record();
        assert_eq!(win(&l, 854, &[0, second, CF_METAFILE, CFI_HANDLE]), 1);
        // Emptied, the clipboard's metafile goes with its picture.
        let picture = l.shared.window_mgr.lock().unwrap().metafiles.get(second).unwrap().bitmap;
        assert_eq!(win(&l, 733, &[0]), 1, "WinEmptyClipbrd");
        assert!(!held(second));
        let wm = l.shared.window_mgr.lock().unwrap();
        assert!(!wm.bitmaps.contains_key(&picture) && wm.metafiles.is_empty());
    }

    /// GpiDrawBits and GpiWCBitBlt targets are world coordinates (mapped by
    /// the model transform); GpiBitBlt targets are device coordinates.
    #[test]
    fn world_targets_follow_the_transforms() {
        let l = Loader::new_mock();
        let (hwnd, wps) = window_ps(&l);
        // 2×2, 1 bit: palette black, black; all pels black.
        header(&l, 2, 2, 1);
        l.guest_write_bytes(HDR + 16, &[0; 8]).unwrap();
        l.guest_write_bytes(DATA, &[0xC0, 0, 0, 0, 0xC0, 0, 0, 0]).unwrap();
        let hbm = gpi(&l, 598, &[wps, HDR, CBM_INIT, DATA, HDR]);
        // Model transform: scale ×2, move by (10, 0).
        let m: [i32; 9] = [2 << 16, 0, 0, 0, 2 << 16, 0, 10, 0, 1];
        for (i, v) in m.iter().enumerate() { l.guest_write::<i32>(TBL + 4 * i as u32, *v).unwrap(); }
        assert_eq!(gpi(&l, 538, &[wps, 9, TBL, 0]), 1); // GpiSetModelTransformMatrix
        // World (0,0)–(1,1) inclusive → device (10,0)–(12,2): the corners are points.
        let p = points(&l, &[(0, 0), (1, 1), (0, 0), (2, 2)]);
        assert_eq!(gpi(&l, 603, &[wps, DATA, HDR, 4, p, ROP_SRCCOPY, 0]), GPI_OK);
        let surface = l.shared.window_mgr.lock_or_recover().frame_surface(hwnd).unwrap();
        let black = |x, y| surface.lock_or_recover().pel(x, y) == Some(0);
        assert!(black(10, 0) && black(12, 2));
        assert!(!black(13, 2) && !black(12, 3) && !black(9, 0));
        // GpiWCBitBlt: world (5,5)–(6,6) → device (20,10)–(22,12).
        let p = points(&l, &[(5, 5), (6, 6), (0, 0), (2, 2)]);
        assert_eq!(gpi(&l, 557, &[wps, hbm, 4, p, ROP_SRCCOPY, 0]), GPI_OK);
        assert!(black(20, 10) && black(22, 12) && !black(23, 12));
        // GpiBitBlt: device coordinates, the transform does not apply.
        let p = points(&l, &[(40, 20), (42, 22)]);
        assert_eq!(gpi(&l, 355, &[wps, 0, 2, p, ROP_ZERO, 0]), GPI_OK);
        assert!(black(40, 20) && black(41, 21) && !black(42, 21));
    }

    /// CBM_INIT from 1-bit data with a colour table; GpiDrawBits and a
    /// stretched four-point GpiBitBlt; operations without a source.
    #[test]
    fn initialised_bitmaps_stretching_and_raster_operations() {
        let l = Loader::new_mock();
        let (_, wps) = window_ps(&l);
        // 2×2, 1 bit: palette black, white; rows (bottom first) 10, 01.
        header(&l, 2, 2, 1);
        l.guest_write_bytes(HDR + 16, &[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0]).unwrap();
        l.guest_write_bytes(DATA, &[0x80, 0, 0, 0, 0x40, 0, 0, 0]).unwrap();
        let hbm = gpi(&l, 598, &[wps, HDR, CBM_INIT, DATA, HDR]);
        assert_ne!(hbm, 0);

        // GpiDrawBits the same data, scaled ×4 into (0,0)–(7,7) inclusive.
        let p = points(&l, &[(0, 0), (7, 7), (0, 0), (2, 2)]);
        assert_eq!(gpi(&l, 603, &[wps, DATA, HDR, 4, p, ROP_SRCCOPY, 0]), GPI_OK);
        assert_eq!(pel(&l, wps, 0, 0), 0, "white bottom-left (CLR_BACKGROUND)");
        assert_eq!(pel(&l, wps, 3, 3), 0);
        assert_eq!(pel(&l, wps, 4, 0), CLR_BLACK as u32);
        assert_eq!(pel(&l, wps, 7, 7), 0);
        assert_eq!(pel(&l, wps, 0, 7), CLR_BLACK as u32);

        // DSTINVERT needs no source; a source operation without one fails.
        let p = points(&l, &[(0, 0), (1, 1)]);
        assert_eq!(gpi(&l, 355, &[wps, 0, 2, p, ROP_DSTINVERT, 0]), GPI_OK);
        assert_eq!(pel(&l, wps, 0, 0), CLR_BLACK as u32, "white inverted");
        assert_eq!(gpi(&l, 355, &[wps, 0, 2, p, ROP_SRCCOPY, 0]), GPI_ERROR);
        assert_eq!(gpi(&l, 355, &[wps, 0, 5, p, ROP_SRCCOPY, 0]), GPI_ERROR, "bad count");

        // WinDrawBitmap at (20, 20), inverted.
        let p = points(&l, &[(20, 20)]);
        assert_eq!(win(&l, 730, &[wps, hbm, 0, p, CLR_WHITE as u32, CLR_BLACK as u32, DBM_INVERT]), 1);
        assert_eq!(pel(&l, wps, 20, 20), CLR_BLACK as u32, "white → black");
        assert_eq!(pel(&l, wps, 21, 20), 0, "black → white");
        assert_eq!(win(&l, 730, &[wps, 0xBAD, 0, p, 0, 0, 0]), 0);

        // GpiWCBitBlt: inclusive target, guest extremes are harmless.
        let p = points(&l, &[(i32::MIN, i32::MIN), (i32::MAX, i32::MAX), (0, 0), (2, 2)]);
        assert_eq!(gpi(&l, 557, &[wps, hbm, 4, p, ROP_SRCCOPY, 0]), GPI_OK);
    }

    #[test]
    fn logical_color_tables() {
        let l = Loader::new_mock();
        let (_, wps) = window_ps(&l);
        assert_eq!(gpi(&l, 593, &[wps, 0, 0, 4, TBL]), 4, "the default colours");
        // Index 1 redefined as orange.
        l.guest_write::<u32>(TBL, 0x00FF_8000).unwrap();
        assert_eq!(gpi(&l, 592, &[wps, 0, LCOLF_CONSECRGB, 1, 1, TBL]), GPI_OK);
        assert_eq!(gpi(&l, 479, &[wps, 0, 1]), 0x00FF_8000, "GpiQueryRGBColor");
        assert_eq!(gpi(&l, 439, &[wps, 0, 0x00FF_7F00]), 1, "nearest index");
        gpi(&l, 517, &[wps, 1]);
        assert_eq!(gpi(&l, 437, &[wps]), 1, "GpiQueryColor reports the index set");
        gpi(&l, 544, &[wps, points(&l, &[(2, 2)])]);
        assert_eq!(pel(&l, wps, 2, 2), 1, "drawn in orange, read back as index 1");
        assert_eq!(gpi(&l, 593, &[wps, LCOLOPT_INDEX, 1, 2, TBL]), 2);
        assert_eq!((l.guest_read::<u32>(TBL), l.guest_read::<u32>(TBL + 4)), (Some(1), Some(0x00FF_8000)));

        // (index, RGB) pairs.
        for (i, v) in [20u32, 0x0012_3456].into_iter().enumerate() {
            l.guest_write::<u32>(TBL + 4 * i as u32, v).unwrap();
        }
        assert_eq!(gpi(&l, 592, &[wps, 0, LCOLF_INDRGB, 0, 2, TBL]), GPI_OK);
        assert_eq!(gpi(&l, 479, &[wps, 0, 20]), 0x0012_3456);

        // RGB mode: colours are RGB values and GpiQueryPel answers in RGB.
        assert_eq!(gpi(&l, 592, &[wps, 0, LCOLF_RGB, 0, 0, 0]), GPI_OK);
        assert_eq!(gpi(&l, 593, &[wps, 0, 0, 4, TBL]), QLCT_RGB as u32);
        gpi(&l, 517, &[wps, 0x0000_00FF]);
        gpi(&l, 544, &[wps, points(&l, &[(3, 3)])]);
        assert_eq!(pel(&l, wps, 3, 3), 0x0000_00FF);
        assert_eq!(pel(&l, wps, 2, 2), 0x00FF_8000);

        // Back to the default table: the orange index is gone.
        assert_eq!(gpi(&l, 592, &[wps, LCOL_RESET, LCOLF_DEFAULT, 0, 0, 0]), GPI_OK);
        assert_eq!(gpi(&l, 479, &[wps, 0, 1]), 0x0000_00FF, "CLR_BLUE again");
        assert_eq!(gpi(&l, 592, &[wps, 0, 4 /* LCOLF_PALETTE */, 0, 0, 0]), GPI_ERROR);
        assert_eq!(gpi(&l, 479, &[0xBAD, 0, 1]), GPI_ALTERROR as u32);
    }

    #[test]
    fn line_types_and_text_background() {
        use crate::gui::surface::DrawOp;
        let l = Loader::new_mock();
        let (hwnd, wps) = window_ps(&l);
        let surface = l.shared.window_mgr.lock_or_recover().frame_surface(hwnd).unwrap();
        assert_eq!(gpi(&l, 459, &[wps]), LINETYPE_DEFAULT);
        assert_eq!(gpi(&l, 530, &[wps, LINETYPE_DOT]), GPI_OK);
        assert_eq!(gpi(&l, 459, &[wps]), LINETYPE_DOT);
        gpi(&l, 517, &[wps, CLR_RED]);
        gpi(&l, 404, &[wps, points(&l, &[(0, 5)])]);
        gpi(&l, 398, &[wps, points(&l, &[(15, 5)])]);
        let red = (0..16).filter(|&x| pel(&l, wps, x, 5) == CLR_RED).count();
        assert_eq!(red, 8, "every other pel");
        assert_eq!(gpi(&l, 530, &[wps, LINETYPE_INVISIBLE]), GPI_OK);
        gpi(&l, 398, &[wps, points(&l, &[(15, 20)])]);
        assert_eq!(pel(&l, wps, 15, 20), 0, "invisible lines draw nothing");
        assert_eq!(gpi(&l, 530, &[wps, 10]), GPI_ERROR);

        // BM_OVERPAINT fills the string's box with the background colour first.
        surface.lock().unwrap().record = Some(Vec::new());
        gpi(&l, 504, &[wps, CLR_BLUE]);
        gpi(&l, 505, &[wps, FM_OVERPAINT]);
        l.guest_write_bytes(DATA, b"Hi").unwrap();
        gpi(&l, 359, &[wps, points(&l, &[(2, 10)]), 2, DATA]);
        let ops = surface.lock().unwrap().record.take().unwrap();
        assert!(matches!(ops[..], [DrawOp::Box { color: 0x0000_00FF, fill: true, .. }, DrawOp::TextFont { .. }]),
                "{ops:?}");
        assert_eq!(gpi(&l, 424, &[wps]), CLR_BLUE, "GpiQueryBackColor reports the index set");
        // The default (leave alone) draws no box.
        gpi(&l, 505, &[wps, BM_LEAVEALONE]);
        surface.lock().unwrap().record = Some(Vec::new());
        gpi(&l, 359, &[wps, points(&l, &[(2, 10)]), 2, DATA]);
        assert!(matches!(surface.lock().unwrap().record.take().unwrap()[..], [DrawOp::TextFont { .. }]));
    }

    #[test]
    fn device_caps_describe_a_true_colour_display() {
        let l = Loader::new_mock();
        let hdc = gpi(&l, 610, &[0, OD_INFO, 0, 0, 0, 0]);
        assert_eq!(gpi(&l, 606, &[hdc, CAPS_WIDTH, 2, TBL]), GPI_OK);
        let (w, h) = desktop_size();
        assert_eq!((l.guest_read::<u32>(TBL), l.guest_read::<u32>(TBL + 4)), (Some(w), Some(h)));
        assert_eq!(gpi(&l, 606, &[hdc, CAPS_COLOR_PLANES, 2, TBL]), GPI_OK);
        assert_eq!((l.guest_read::<u32>(TBL), l.guest_read::<u32>(TBL + 4)), (Some(1), Some(24)));
        assert_eq!(gpi(&l, 606, &[0xBAD, 0, 1, TBL]), GPI_ERROR);
        // The resolution: 96 dpi times the session's scale (ADR-0159 step 7).
        assert_eq!(gpi(&l, 606, &[hdc, CAPS_HORIZONTAL_RESOLUTION, 2, TBL]), GPI_OK);
        assert_eq!((l.guest_read::<u32>(TBL), l.guest_read::<u32>(TBL + 4)), (Some(3780), Some(3780)));
        l.shared.window_mgr.lock_or_recover().session_scale.dp = 1.5;
        assert_eq!(gpi(&l, 606, &[hdc, CAPS_VERTICAL_RESOLUTION, 1, TBL]), GPI_OK);
        assert_eq!(l.guest_read::<u32>(TBL), Some(5670));
    }

    /// WinBeginPaint frees its presentation space at WinEndPaint and reports
    /// the update rectangle (then empty); WinGetPS / WinReleasePS pair;
    /// a PS on a window DC draws into the window.
    #[test]
    fn paint_and_cached_presentation_spaces() {
        let l = Loader::new_mock();
        let (hwnd, wps) = window_ps(&l);
        let count = || l.shared.window_mgr.lock_or_recover().ps_map.len();
        let before = count();
        for _ in 0..3 {
            win(&l, 765, &[hwnd, 0, 0]); // WinInvalidateRect: the whole window
            let hps = win(&l, 703, &[hwnd, 0, TBL]);
            assert_eq!(l.guest_read::<i32>(TBL + 8), Some(64), "update rect xRight");
            assert_eq!(l.guest_read::<i32>(TBL + 12), Some(32), "update rect yTop");
            win(&l, 738, &[hps]);
        }
        assert_eq!(count(), before, "no presentation space leaks per paint");
        let hps = win(&l, 703, &[hwnd, 0, TBL]);
        assert_eq!(l.guest_read::<i32>(TBL + 8), Some(0), "nothing left to paint");
        win(&l, 738, &[hps]);
        assert_eq!(win(&l, 703, &[hwnd, wps, 0]), wps, "a given PS is used as is");
        win(&l, 738, &[wps]);
        assert_eq!(win(&l, 848, &[wps]), 1);
        assert_eq!(win(&l, 848, &[wps]), 0, "already released");
        assert_eq!(win(&l, 757, &[0xBAD]), 0);

        let hdc = win(&l, 794, &[hwnd]);
        assert_ne!(hdc, 0);
        assert_eq!(win(&l, 794, &[hwnd]), hdc, "one DC per window");
        assert_eq!(win(&l, 835, &[hwnd]), hdc);
        let hps = gpi(&l, 369, &[0, hdc, 0, PU_PELS | GPIA_ASSOC]);
        fill(&l, hps, CLR_RED, (0, 0, 3, 3));
        let surface = l.shared.window_mgr.lock_or_recover().frame_surface(hwnd).unwrap();
        assert_eq!(surface.lock().unwrap().pel(1, 1), Some(0x00FF_0000));
        assert_eq!(gpi(&l, 351, &[hps, 0]), GPI_OK, "dissociate");
        fill(&l, hps, CLR_BLUE, (0, 0, 3, 3));
        assert_eq!(surface.lock().unwrap().pel(1, 1), Some(0x00FF_0000), "no longer draws");
    }

    /// GpiSetBitmapBits decodes RLE8 data (cbImage bytes); GpiQueryBitmapBits
    /// returns it uncompressed.
    #[test]
    fn set_bitmap_bits_decodes_rle8() {
        let l = Loader::new_mock();
        let (_, hps, _) = memory_ps(&l);
        // 8 bpp RLE8 header with cbImage `len` and a table whose index 0 is
        // black and 1 white.
        let rle8_header = |len: u32| {
            let h = header(&l, 8, 4, 8);
            l.guest_write::<u32>(h, 24).unwrap();
            l.guest_write::<u32>(h.wrapping_add(16), BCA_RLE8).unwrap();
            l.guest_write::<u32>(h.wrapping_add(20), len).unwrap();
            for (i, c) in [0x000000u32, 0xFFFFFF].iter().enumerate() {
                l.guest_write::<u32>(h + 24 + 4 * i as u32, *c).unwrap();
            }
            h
        };
        let stream = [8u8, 1, 0, 0, 3, 0, 0, 1];
        let h = rle8_header(stream.len() as u32);
        // The rest of the 256-entry table reads as zeros (black).
        l.guest_write_bytes(DATA, &stream).unwrap();
        assert_eq!(gpi(&l, 602, &[hps, 0, 2, DATA, h]), 2, "two scans set");
        // Read back as 24-bit: row 0 all white, row 1 three black then the
        // pels it did not cover (still the bitmap's initial white).
        // A 24-byte query header whose compression field still says RLE8.
        let q = header(&l, 0, 0, 24);
        l.guest_write::<u32>(q, 24).unwrap();
        assert_eq!(l.guest_read::<u32>(q.wrapping_add(16)).unwrap(), BCA_RLE8);
        assert_eq!(gpi(&l, 599, &[hps, 0, 2, DATA, q]), 2);
        let px = |row: u32, x: u32| l.guest_read::<u32>(DATA + row * 24 + x * 3).unwrap() & 0x00FF_FFFF;
        assert_eq!(px(0, 0), 0xFFFFFF);
        assert_eq!(px(0, 7), 0xFFFFFF);
        assert_eq!(px(1, 2), 0x000000);
        assert_eq!(l.guest_read::<u32>(q.wrapping_add(16)).unwrap(), BCA_UNCOMP, "returned uncompressed");
        // Without cbImage the compressed data cannot be read.
        let h = rle8_header(0);
        assert_eq!(gpi(&l, 602, &[hps, 0, 2, DATA, h]), BMB_ERROR as u32);
    }

    /// GpiQueryDeviceBitmapFormats lists (planes, bits) pairs, 24-bit first;
    /// DevQueryCaps reports how many there are.
    #[test]
    fn device_bitmap_formats() {
        let l = Loader::new_mock();
        let (_, hps) = window_ps(&l);
        assert_eq!(gpi(&l, 445, &[hps, 4, TBL]), GPI_OK);
        let v: Vec<u32> = (0..4).map(|i| l.guest_read::<u32>(TBL + 4 * i).unwrap()).collect();
        assert_eq!(v, [1, 24, 1, 1]);
        l.guest_write::<u32>(TBL + 40, 0xDEAD).unwrap();
        assert_eq!(gpi(&l, 445, &[hps, 100, TBL]), GPI_OK, "more than there are");
        assert_eq!(l.guest_read::<u32>(TBL + 40).unwrap(), 0, "unused elements are 0");
        assert_eq!(gpi(&l, 445, &[hps, -1i32 as u32, TBL]), GPI_ERROR);
        assert_eq!(gpi(&l, 445, &[0xBAD, 2, TBL]), GPI_ERROR);
        let hdc = gpi(&l, 610, &[0, OD_INFO, 0, 0, 0, 0]);
        assert_eq!(gpi(&l, 606, &[hdc, CAPS_BITMAP_FORMATS, 1, TBL]), GPI_OK);
        assert_eq!(l.guest_read::<u32>(TBL).unwrap(), 5);
    }

    /// GpiLoadBitmap loads from the module named by hmod: NULLHANDLE is the
    /// executable, a DLL handle that DLL's resources.
    #[test]
    fn load_bitmap_from_the_named_module() {
        use super::super::managers::EXE_RESOURCE_MODULE;
        let l = Loader::new_mock();
        let (_, hps) = window_ps(&l);
        // A 1×1 24-bit "BM" resource of colour (b, g, r) at `at`.
        let bm = |at: u32, bgr: [u8; 3]| {
            let mut f = Vec::new();
            f.extend(BFT_BMAP.to_le_bytes());
            f.extend(0u32.to_le_bytes());
            f.extend([0u8; 4]);
            f.extend(30u32.to_le_bytes());
            f.extend(16u32.to_le_bytes());
            f.extend(1u32.to_le_bytes());
            f.extend(1u32.to_le_bytes());
            f.extend(1u16.to_le_bytes());
            f.extend(24u16.to_le_bytes());
            f.extend(bgr);
            f.push(0);
            l.guest_write_bytes(at, &f).unwrap();
            f.len() as u32
        };
        let dll = 9;
        {
            let red = bm(DATA, [0, 0, 0xFF]);
            let green = bm(DATA + 0x100, [0, 0xFF, 0]);
            let mut res = l.shared.resource_mgr.lock_or_recover();
            res.add(EXE_RESOURCE_MODULE, crate::lx::header::RT_BITMAP, 1, DATA, red);
            res.add(dll, crate::lx::header::RT_BITMAP, 1, DATA + 0x100, green);
        }
        let pel = |hbm: u32| {
            let wm = l.shared.window_mgr.lock_or_recover();
            let s = wm.bitmaps[&hbm].surface.lock_or_recover();
            s.pel(0, 0)
        };
        let from_exe = gpi(&l, 399, &[hps, 0, 1, 0, 0]);
        assert_ne!(from_exe, GPI_ERROR);
        assert_eq!(pel(from_exe), Some(0x00FF_0000));
        let from_dll = gpi(&l, 399, &[hps, dll, 1, 0, 0]);
        assert_ne!(from_dll, GPI_ERROR);
        assert_eq!(pel(from_dll), Some(0x0000_FF00), "the DLL's bitmap, not the executable's");
        assert_eq!(gpi(&l, 399, &[hps, 10, 1, 0, 0]), GPI_ERROR, "a module without it");
    }
}

