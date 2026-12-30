// SPDX-License-Identifier: GPL-3.0-or-later
//
// OS/2 Presentation Manager PMGPI API handler methods.

use std::sync::atomic::Ordering;
use super::vm_backend::VcpuBackend;
use log::{debug, warn};

use super::mutex_ext::MutexExt;
use super::ApiResult;
use super::constants::*;
use super::pm_fontdlg::{FATTR_SEL_STRIKEOUT, FATTR_SEL_UNDERSCORE};
use super::pm_types::{DeviceContext, DrawTarget, LogFont};
use crate::gui::font::{self, FontFamily, FontSpec};
use crate::gui::surface::{AreaFill, DrawOp, Mix, Pattern, Stroke, MAX_STROKE_WIDTH, SOLID_LINE};
use super::pm_shapes::{self, ArcParams};
use super::pm_xform::Xform;

// ── GpiCreateLogFont return values ────────────────────────────────────────────
const FONT_DEFAULT: u32 = 1; // no FATTRS given: the system default font was used
const FONT_MATCH:   u32 = 2; // a font matching the FATTRS was selected
/// The local identifiers a logical font may take (`GpiCreateLogFont`).
const LCID_FIRST: u32 = 1;
const LCID_LAST:  u32 = 254;
/// `LCID_ALL` (-1, `<pmgpi.h>`): `GpiDeleteSetId` deletes every set id.
const LCID_ALL: u32 = u32::MAX;

// FATTRS byte offsets (OS/2 Warp 4 pmgpi.h)
const FATTRS_OFF_SELECTION:      u32 = 2;  // USHORT fsSelection
const FATTRS_OFF_FACENAME:       u32 = 8;  // CHAR szFacename[FACESIZE]
const FATTRS_OFF_MAXBASELINEEXT: u32 = 44; // LONG lMaxBaselineExt
const FACESIZE: usize = 32;
const FATTR_SEL_ITALIC: u16 = 0x0001;
const FATTR_SEL_BOLD:   u16 = 0x0020;
/// `fsSelection`'s lines: what `LogFont::lines` keeps.
const FATTR_SEL_LINES:  u16 = FATTR_SEL_UNDERSCORE | FATTR_SEL_STRIKEOUT;

/// Upper bound on the string length GpiQueryTextBox, GpiCharString and
/// GpiCharStringAt read from the guest (bounds the host allocation).
const MAX_TEXT_BOX_CHARS: i32 = 4096;

const DEVICE_RES: i16 = 96; // device resolution (DPI) reported to apps

/// Most points GpiPolyLine takes in one call. The reference makes the limit
/// device dependent but "always greater than 3 500" lines for GPIF_LONG
/// presentation spaces; this also bounds what a call reads from the guest.
const MAX_POLYLINE_POINTS: i32 = 8192;
/// Size of a POINTL in guest memory.
const POINTL_SIZE: u32 = 8;

/// What drawing through a presentation space needs: where it draws and the
/// current attributes.
pub(super) struct PsTarget {
    pub hps: u32,
    /// Whether its drawing is kept in the open segment, and whether it
    /// is drawn (ADR-0201: `DM_RETAIN` keeps without drawing).
    pub retain: bool,
    pub draw: bool,
    pub target: DrawTarget,
    pub color: u32,
    pub back_color: u32,
    pub mix: Mix,
    /// Mix for the background of text; `None` leaves it alone.
    pub back_mix: Option<Mix>,
    pub pos: (i32, i32),
    pub line_type: u32,
    /// Cosmetic line width in pels (at least 1).
    pub line_width: u32,
    /// Area pattern in the PS's colours, at its reference point.
    pub pattern: Pattern,
    pub arc_params: ArcParams,
    /// Geometric line width (`GpiSetLineWidthGeom`), for stroked paths.
    pub line_width_geom: i32,
    /// `LINEEND_*` / `LINEJOIN_*` of stroked paths.
    pub line_end: u32,
    pub line_join: u32,
    /// What drawing is clipped to (clip region and clip path); `None`
    /// draws unclipped.
    pub clip: Option<std::sync::Arc<crate::gui::region::Region>>,
    /// World → device map of the PS (`pm_xform.rs`); `pos` stays in world
    /// coordinates, primitives map their points with [`PsTarget::dev`].
    pub xform: Xform,
}

impl PsTarget {
    /// A world point in device pels.
    pub(super) fn dev(&self, p: (i32, i32)) -> (i32, i32) {
        self.xform.pt(p)
    }

    /// The outline stroke for lines, box and arc boundaries; `None` for
    /// `LINETYPE_INVISIBLE`.
    pub(super) fn stroke(&self) -> Option<Stroke> {
        line_style(self.line_type)
            .map(|style| Stroke { color: self.color, mix: self.mix, style, width: self.line_width })
    }

    /// The area fill for box and arc interiors.
    pub(super) fn fill(&self) -> AreaFill {
        AreaFill { pattern: self.pattern, mix: self.mix, back_mix: self.back_mix }
    }
}

/// The pattern of a bitmap pattern set (`GpiSetPatternSet`, round eight
/// P7): its lower-left 8 × 8 pels, row 0 the bottom one, a pel set (drawn
/// in the foreground colour) where it is not black, as a 1-bit bitmap's
/// 1s are with its default colour table; past a smaller bitmap's edge the
/// bits are clear (Warpine's choice, unverified: the reference describes
/// 8 × 8 bitmaps).
pub(super) fn bitmap_pattern_rows(surface: &crate::gui::surface::Surface) -> [u8; 8] {
    std::array::from_fn(|y| (0..8).fold(0u8, |row, x| {
        if surface.pel(x, y as i32).is_some_and(|p| p != 0) { row | 0x80 >> x } else { row }
    }))
}

/// Pels of a cosmetic line width (FIXED; `LINEWIDTH_DEFAULT` is normal):
/// rounded to whole pels, at least one, at most `MAX_STROKE_WIDTH`.
fn cosmetic_pels(width: u32) -> u32 {
    if width == LINEWIDTH_DEFAULT { return 1; }
    (pm_shapes::fixed(width).round().max(1.0) as u32).min(MAX_STROKE_WIDTH)
}

/// Pel mask (16 pels, MSB first) for a `LINETYPE_*`; `None` draws nothing.
/// The dash lengths are Warpine's choice: the PM reference names the styles
/// but does not give pel patterns.
fn line_style(line_type: u32) -> Option<u16> {
    Some(match line_type {
        LINETYPE_DOT | LINETYPE_ALTERNATE => 0xAAAA,
        LINETYPE_SHORTDASH     => 0xF0F0,
        LINETYPE_DASHDOT       => 0xFF18,
        LINETYPE_DOUBLEDOT     => 0xA0A0,
        LINETYPE_LONGDASH      => 0xFFF0,
        LINETYPE_DASHDOUBLEDOT => 0xFF24,
        LINETYPE_INVISIBLE     => return None,
        _ => crate::gui::surface::SOLID_LINE, // LINETYPE_DEFAULT, LINETYPE_SOLID
    })
}

/// The mix a `BM_*` background mix applies to the text background; `None`
/// for the modes that leave it alone (the default).
fn background_mix(bm: u32) -> Option<Mix> {
    match bm {
        FM_DEFAULT | BM_LEAVEALONE | BM_SRCTRANSPARENT | BM_DESTTRANSPARENT => None,
        m => Mix::from_fm(m),
    }
}

// FONTMETRICS byte offsets (OS/2 Warp 4 pmgpi.h, packed struct, no alignment padding)
const FM_OFF_FAMILYNAME:     u32 = 0;   // STR8[32]
const FM_OFF_FACENAME:       u32 = 32;  // STR8[32]
const FM_OFF_EMHEIGHT:       u32 = 68;  // LONG
const FM_OFF_XHEIGHT:        u32 = 72;  // LONG
const FM_OFF_MAXASCENDER:    u32 = 76;  // LONG
const FM_OFF_MAXDESCENDER:   u32 = 80;  // LONG
const FM_OFF_LCASE_ASCENT:   u32 = 84;  // LONG
const FM_OFF_LCASE_DESCENT:  u32 = 88;  // LONG
const FM_OFF_AVECHWIDTH:     u32 = 100; // LONG
const FM_OFF_MAXCHARINC:     u32 = 104; // LONG
const FM_OFF_EMINC:          u32 = 108; // LONG
const FM_OFF_MAXBASELINEEXT: u32 = 112; // LONG
const FM_OFF_XDEVICERES:     u32 = 126; // SHORT
const FM_OFF_YDEVICERES:     u32 = 128; // SHORT
const FM_OFF_FIRSTCHAR:      u32 = 130; // SHORT
const FM_OFF_LASTCHAR:       u32 = 132; // SHORT
const FM_OFF_DEFAULTCHAR:    u32 = 134; // SHORT
const FM_OFF_BREAKCHAR:      u32 = 136; // SHORT
const FM_OFF_NOMINALPOINTSIZE: u32 = 138; // SHORT
const FM_OFF_WEIGHTCLASS:    u32 = 122; // USHORT
const FM_OFF_WIDTHCLASS:     u32 = 124; // USHORT
const FM_OFF_TYPE:           u32 = 144; // USHORT fsType
const FM_OFF_DEFN:           u32 = 146; // USHORT fsDefn
const FM_OFF_SELECTION:      u32 = 148; // USHORT fsSelection
const FM_OFF_MATCH:          u32 = 204; // LONG lMatch
/// `fsType`, `fsDefn` and `fsSelection` bits (Open Watcom's `os2def.h`).
const FM_TYPE_FIXED: u16 = 0x0001;
const FM_DEFN_OUTLINE: u16 = 0x0001;
const FM_SEL_ITALIC: u16 = 0x0001;
const FM_SEL_BOLD: u16 = 0x0020;
/// `usWeightClass` / `usWidthClass` (1 to 9): normal and bold weights,
/// normal width (Open Watcom's `pmgpi.h`).
const FWEIGHT_NORMAL: i16 = 5;
const FWEIGHT_BOLD: i16 = 7;
const FWIDTH_NORMAL: i16 = 5;
/// `GpiQueryFonts`' option for public fonts.
const QF_PUBLIC: u32 = 0x0001;
/// The whole structure: after sFamilyClass and lMatch (204) come
/// FamilyNameAtom, FaceNameAtom and a 12-byte PANOSE, which Warpine leaves
/// zero (no atoms, no PANOSE classification).
const FM_SIZE:               u32 = 228;

/// `shape` with its exact points (an arc's) when there are some
/// ([`DrawOp::Fine`]).
fn with_exact(shape: DrawOp, exact: Option<Vec<(f32, f32)>>) -> DrawOp {
    match exact {
        Some(points) => DrawOp::Fine { shape: Box::new(shape), points: vec![points] },
        None => shape,
    }
}

/// The GPI calls whose first parameter is no presentation space, as
/// `os2/pm.h` declares them (an anchor block, a bitmap or a palette;
/// `gpi_calls_taking_no_ps_first_match_the_header` holds the list to it).
const FIRST_ARG_NOT_HPS: [&str; 22] = ["GpiAnimatePalette", "GpiCopyMetaFile", "GpiCreatePS", "GpiCreatePalette",
    "GpiDeleteBitmap", "GpiDeleteMetaFile", "GpiDeletePalette", "GpiLoadFonts", "GpiLoadMetaFile", "GpiLoadPublicFonts",
    "GpiQueryBitmapInfoHeader", "GpiQueryBitmapParameters", "GpiQueryMetaFileBits", "GpiQueryMetaFileLength",
    "GpiQueryNearestPaletteIndex", "GpiQueryPaletteInfo", "GpiResizePalette", "GpiSaveMetaFile", "GpiSetMetaFileBits",
    "GpiSetPaletteEntries", "GpiUnloadFonts", "GpiUnloadPublicFonts"];

/// Whether GPI call `name` takes no presentation space as its first
/// parameter.
fn first_arg_is_not_hps(name: &str) -> bool {
    !name.starts_with("Gpi") || FIRST_ARG_NOT_HPS.contains(&name)
}

/// Whether PMGPI `ordinal` takes a presentation space first (ADR-0191
/// rule 6's check in `pmgpi_with`).
fn takes_hps_first(ordinal: u32) -> bool {
    static SET: std::sync::OnceLock<std::collections::HashSet<u32>> = std::sync::OnceLock::new();
    SET.get_or_init(|| super::descriptors::pm_dispatched("PMGPI").unwrap_or_default().iter()
        .filter(|&&(name, _)| !first_arg_is_not_hps(name)).map(|&(_, o)| o).collect()).contains(&ordinal)
}

impl super::Loader {
    pub(crate) fn handle_pmgpi_call(&self, vcpu: &mut dyn VcpuBackend, vcpu_id: u32, ordinal: u32) -> ApiResult {
        let Ok(regs) = vcpu.get_regs() else { return super::api_dispatch::host_failure() };
        let esp = regs.rsp;
        // An argument past the end of guest memory reads 0, never a host
        // panic (code review 2026-12-03).
        let read_stack = |off: u64| -> u32 { self.guest_read::<u32>((esp.wrapping_add(off)) as u32).unwrap_or(0) };
        let result = self.pmgpi_with(vcpu_id, ordinal, &read_stack);
        self.check_window_invariants("PMGPI", ordinal);
        result
    }

    /// PMGPI call `ordinal` with its arguments read by `read_stack(offset)`
    /// as `_System` stack slots, as `Self::pmwin_with` (ADR-0188).
    ///
    /// A call that takes a presentation space first, given one that does
    /// not exist when it starts, records `PMERR_INV_HPS` if it recorded
    /// nothing itself, its result left as the call gave it (ADR-0191 rule
    /// 6, enforced in one place: 52 calls returned their failure value
    /// without an error, `every_gpi_call_on_a_missing_ps_records_an_error`).
    /// The PS is looked for before the call, so `GpiDestroyPS` destroying
    /// it records nothing (code review 2026-12-12), and the call's own
    /// error is told by the thread's count of errors, not by whether one
    /// is set: an earlier one left unread does not count.
    pub(crate) fn pmgpi_with(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> ApiResult {
        let hps = read_stack(4);
        let missing = takes_hps_first(ordinal) && !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps);
        let before = self.shared.pm_errors.sets(vcpu_id);
        let result = self.pmgpi_call(vcpu_id, ordinal, read_stack);
        if missing && self.shared.pm_errors.sets(vcpu_id) == before {
            self.pm_error(vcpu_id, PMERR_INV_HPS);
        }
        result
    }

    fn pmgpi_call(&self, vcpu_id: u32, ordinal: u32, read_stack: &dyn Fn(u64) -> u32) -> ApiResult {

        let arg = |off: u64| read_stack(off);
        if let Some(r) = self.handle_region_call(vcpu_id, ordinal, &arg)
            .or_else(|| self.handle_area_call(vcpu_id, ordinal, &arg))
            .or_else(|| self.handle_text_call(vcpu_id, ordinal, &arg))
            .or_else(|| self.handle_print_call(vcpu_id, ordinal, &arg))
            .or_else(|| self.handle_coords_call(vcpu_id, ordinal, &arg))
            .or_else(|| self.handle_psstate_call(vcpu_id, ordinal, &arg))
            .or_else(|| self.handle_palette_call(vcpu_id, ordinal, &arg))
            .or_else(|| self.handle_segment_call(vcpu_id, ordinal, &arg))
        {
            return ApiResult::Normal(r);
        }
        match ordinal {
            369 => {
                // GpiCreatePS(HAB hab, HDC hdc, PSIZEL pszl, ULONG flOptions)
                // With GPIA_ASSOC the PS is associated with hdc: a memory DC
                // (draws into the bitmap selected with GpiSetBitmap) or a
                // window DC (draws into the window).
                let _hab = read_stack(4);
                let hdc = read_stack(8);
                let pszl = read_stack(12);
                let opts = read_stack(16);
                // The page size (SIZEL, page units); 0 = the device's.
                let page = if pszl == 0 { Some((0, 0)) } else { self.read_pointl(pszl) };
                let Some(page) = page.filter(|&(cx, cy)| cx >= 0 && cy >= 0) else {
                    self.pm_error(vcpu_id, PMERR_INV_PS_SIZE);
                    return ApiResult::Normal(GPI_ERROR);
                };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let dc = match hdc {
                    0 => None,
                    h => match wm.dcs.get(&h) {
                        Some(&dc) => Some(dc),
                        None => return ApiResult::Normal(GPI_ERROR),
                    },
                };
                let assoc = opts & GPIA_ASSOC != 0;
                let hwnd = match dc { Some(DeviceContext::Window(w)) if assoc => w, _ => 0 };
                let hps = wm.create_ps(hwnd);
                if hps == 0 { drop(wm); return self.pm_fail(vcpu_id, PMERR_INSUFFICIENT_MEMORY); }
                if let Some(ps) = wm.ps_map.get_mut(&hps) {
                    if assoc { ps.hdc = hdc; }
                    ps.coords = super::pm_xform::CoordState::with_page(opts, page);
                }
                // A PS without a window takes the creating thread's queue codepage.
                let thread_cp = wm.tid_to_hmq.get(&vcpu_id).and_then(|&q| wm.msg_queues.get(&q))
                    .map(|mq| mq.lock_or_recover().codepage);
                if let Some(ps) = wm.ps_map.get_mut(&hps) && ps.codepage == 0
                    && let Some(cp) = thread_cp
                {
                    ps.codepage = cp;
                }
                debug!("  [VCPU {}] GpiCreatePS(hdc={:#x}, assoc={}) -> HPS {}", vcpu_id, hdc, assoc, hps);
                ApiResult::Normal(hps)
            }
            518 => {
                // GpiSetCp(HPS hps, ULONG ulCodePage) -> BOOL: the codepage of
                // the PS's text; one a message queue can use.
                let (hps, cp) = (read_stack(4), read_stack(8));
                if !super::stubs::is_pm_codepage(cp) { return ApiResult::Normal(0); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(0) };
                ps.codepage = cp;
                ApiResult::Normal(1)
            }
            440 => {
                // GpiQueryCp(HPS hps) -> ULONG (GPI_ERROR for an unknown PS)
                let hps = read_stack(4);
                let known = self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps);
                ApiResult::Normal(if known { self.ps_codepage(hps) } else { GPI_ERROR })
            }
            379 => {
                // GpiDestroyPS(HPS hps): only a PS GpiCreatePS made; FALSE
                // and PMERR_INV_HPS for another or no PS (PM Reference;
                // code review 2026-12-03: it destroyed WinGetPS and
                // WinBeginPaint presentation spaces and always said TRUE).
                let hps = read_stack(4);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let created = wm.ps_map.get(&hps).is_some_and(|ps| ps.origin == super::pm_types::PsOrigin::Created);
                if !created {
                    drop(wm);
                    return self.pm_fail(vcpu_id, PMERR_INV_HPS);
                }
                wm.remove_ps(hps);
                ApiResult::Normal(1)
            }
            517 => {
                // GpiSetColor(HPS hps, LONG lColor)
                let hps = read_stack(4);
                let color = read_stack(8);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.set_color(color);
                ApiResult::Normal(GPI_OK)
            }
            404 => {
                // GpiMove(HPS hps, PPOINTL pptl)
                let hps = read_stack(4);
                let pptl = read_stack(8);
                // An unreadable point is GPI_ERROR, not (0, 0) (PM Reference;
                // code review 2026-12-03).
                let Some((x, y)) = self.read_pointl(pptl) else { return self.pm_fail(vcpu_id, PMERR_INV_COORDINATE) };
                // In an area or path bracket a move starts a new figure.
                self.figure_part(vcpu_id, hps, super::pm_area::Part::Move);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(ps) = wm.ps_map.get_mut(&hps) {
                    ps.current_pos = (x, y);
                }
                ApiResult::Normal(1)
            }
            356 => {
                // GpiBox(HPS hps, LONG lControl, PPOINTL pptl, LONG lHRound, LONG lVRound)
                let hps = read_stack(4);
                let control = read_stack(8);
                let pptl = read_stack(12);
                let (h_round, v_round) = (read_stack(16) as i32, read_stack(20) as i32);
                if h_round < 0 || v_round < 0 { return self.pm_fail(vcpu_id, PMERR_INV_BOX_ROUNDING_PARM); }
                let Some((x2, y2)) = self.read_pointl(pptl) else { return self.pm_fail(vcpu_id, PMERR_INV_COORDINATE) };
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                let (x1, y1) = t.pos;
                // Rounded corners: quarter ellipses of these full axes
                // (the PM Reference); none when either is 0.
                if h_round > 0 && v_round > 0 {
                    let outline = t.xform.pts(&pm_shapes::rounded_box((x1, y1), (x2, y2), h_round, v_round));
                    if let Some(r) = self.figure_part(vcpu_id, hps, super::pm_area::Part::Closed(outline.clone())) {
                        return ApiResult::Normal(r);
                    }
                    self.draw_area(&t, outline, control);
                    return ApiResult::Normal(GPI_OK);
                }
                // Corners in device pels: a rotated or sheared box is a
                // general quadrilateral.
                let corners = t.xform.pts(&[(x1, y1), (x2, y1), (x2, y2), (x1, y2)]);
                if let Some(r) = self.figure_part(vcpu_id, hps, super::pm_area::Part::Closed(corners.clone())) {
                    return ApiResult::Normal(r);
                }
                if t.xform.axis_aligned() {
                    let ((dx1, dy1), (dx2, dy2)) = (corners[0], corners[2]);
                    self.draw_box(&t, (dx1, dy1, dx2, dy2), control);
                } else {
                    self.draw_area(&t, corners, control);
                }
                ApiResult::Normal(GPI_OK)
            }
            398 => {
                // GpiLine(HPS hps, PPOINTL pptl)
                let hps = read_stack(4);
                let pptl = read_stack(8);
                let Some((x2, y2)) = self.read_pointl(pptl) else { return self.pm_fail(vcpu_id, PMERR_INV_COORDINATE) };
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                if let Some(r) = self.figure_part(vcpu_id, hps, super::pm_area::Part::To(vec![t.dev((x2, y2))])) {
                    if r == GPI_OK { self.set_current_pos(hps, (x2, y2)); }
                    return ApiResult::Normal(r);
                }
                let world_end = (x2, y2);
                let ((x1, y1), (x2, y2)) = (t.dev(t.pos), t.dev(world_end));
                match t.stroke() {
                    Some(s) if s.width == 1 =>
                        self.draw_ps(&t, DrawOp::Line { x1, y1, x2, y2, color: s.color, mix: s.mix, style: s.style }),
                    Some(s) => self.draw_ps(&t, DrawOp::Shape {
                        points: vec![(x1, y1), (x2, y2)], closed: false, fill: None, stroke: Some(s),
                    }),
                    None => {}
                }
                self.set_current_pos(hps, world_end);
                ApiResult::Normal(GPI_OK)
            }
            415 => {
                // GpiPolyLine(HPS hps, LONG lCount, PPOINTL aptlPoints)
                ApiResult::Normal(self.gpi_poly_line(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12)))
            }
            359 => {
                // GpiCharStringAt(HPS hps, PPOINTL pptl, LONG lCount, PCH pchString)
                let hps = read_stack(4);
                let pptl = read_stack(8);
                let count = read_stack(12) as i32;
                let pch = read_stack(16);
                // An unreadable point fails, as in GpiMove (code review
                // 2026-12-04: it drew at (0, 0) and reported success).
                let Some((x, y)) = self.read_pointl(pptl) else { return self.pm_fail(vcpu_id, PMERR_INV_COORDINATE) };
                let Some(text) = self.gpi_string_bytes(count, pch) else { return ApiResult::Normal(GPI_ERROR) };
                ApiResult::Normal(self.char_string(hps, Some((x, y)), &text))
            }
            389 => {
                // GpiErase(HPS hps)
                let hps = read_stack(4);
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                self.draw_ps(&t, DrawOp::Clear);
                ApiResult::Normal(GPI_OK)
            }

            358 => {
                // GpiCharString(HPS hps, LONG lCount, PCH pchString)
                // Draw text at current position; advance current_pos.
                let hps = read_stack(4);
                let count = read_stack(8) as i32;
                let pch = read_stack(12);
                let Some(text) = self.gpi_string_bytes(count, pch) else { return ApiResult::Normal(GPI_ERROR) };
                ApiResult::Normal(self.char_string(hps, None, &text))
            }

            504 => {
                // GpiSetBackColor(HPS hps, LONG lColor)
                let hps = read_stack(4);
                let color = read_stack(8);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.set_back_color(color);
                ApiResult::Normal(GPI_OK)
            }
            437 => {
                // GpiQueryColor(HPS hps) → LONG lColor (the value as set)
                let hps = read_stack(4);
                let color = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(CLR_ERROR as u32, |ps| ps.color_attr);
                ApiResult::Normal(color)
            }
            424 => {
                // GpiQueryBackColor(HPS hps) → LONG lColor (the value as set)
                let hps = read_stack(4);
                let color = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(CLR_ERROR as u32, |ps| ps.back_color_attr);
                ApiResult::Normal(color)
            }
            537 => {
                // GpiSetMix(HPS hps, LONG lMixMode)
                let hps = read_stack(4);
                let mode = read_stack(8);
                if Mix::from_fm(mode).is_none() { return ApiResult::Normal(GPI_ERROR); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.mix_mode = mode;
                ApiResult::Normal(GPI_OK)
            }
            505 => {
                // GpiSetBackMix(HPS hps, LONG lMixMode)
                // Applies to the background box of character strings.
                let hps = read_stack(4);
                let mode = read_stack(8);
                let valid = Mix::from_fm(mode).is_some()
                    || mode == BM_SRCTRANSPARENT || mode == BM_DESTTRANSPARENT;
                if !valid { return ApiResult::Normal(GPI_ERROR); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.back_mix = mode;
                ApiResult::Normal(GPI_OK)
            }
            467 => {
                // GpiQueryMix(HPS hps) → LONG lMixMode
                let hps = read_stack(4);
                let mode = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(-1i32 as u32, |ps| ps.mix_mode); // FM_ERROR
                ApiResult::Normal(mode)
            }
            425 => {
                // GpiQueryBackMix(HPS hps) → LONG lMixMode
                let hps = read_stack(4);
                let mode = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(-1i32 as u32, |ps| ps.back_mix); // BM_ERROR
                ApiResult::Normal(mode)
            }
            544 => {
                // GpiSetPel(HPS hps, PPOINTL pptl) → LONG
                // Sets one pel to the current colour with the current mix.
                let hps = read_stack(4);
                let pptl = read_stack(8);
                let (Some(x), Some(y)) = (self.guest_read::<i32>(pptl), self.guest_read::<i32>(pptl.wrapping_add(4)))
                    else { return ApiResult::Normal(GPI_ERROR) };
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                let (x, y) = t.dev((x, y)); // world coordinates
                self.draw_ps(&t, DrawOp::Pel { x, y, color: t.color, mix: t.mix });
                ApiResult::Normal(GPI_OK)
            }
            476 => {
                // GpiQueryPel(HPS hps, PPOINTL pptl) → LONG lColor
                // Reads back what has been drawn, as a colour value of the
                // PS's colour table (`PresentationSpace::value_of_pel`).
                let hps = read_stack(4);
                let pptl = read_stack(8);
                let (Some(x), Some(y)) = (self.guest_read::<i32>(pptl), self.guest_read::<i32>(pptl.wrapping_add(4)))
                    else { return ApiResult::Normal(CLR_NOINDEX as u32) };
                // The point is in world coordinates.
                let pel = self.ps_target(hps)
                    .and_then(|t| {
                        let (x, y) = t.dev((x, y));
                        let mut wm = self.shared.window_mgr.lock_or_recover();
                        let s = wm.target_surface(t.target)?;
                        // A client's pels lie at its place in the frame.
                        let ((ox, oy), extent) = wm.target_view(t.target);
                        drop(wm);
                        if extent.is_some_and(|(cx, cy)| !(0..cx).contains(&x) || !(0..cy).contains(&y)) {
                            return None;
                        }
                        s.lock_or_recover().pel(x.checked_add(ox)?, y.checked_add(oy)?)
                    });
                let value = pel.and_then(|rgb| self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map(|ps| ps.value_of_pel(rgb)));
                ApiResult::Normal(value.unwrap_or(CLR_NOINDEX as u32))
            }

            441 => {
                // GpiQueryCurrentPosition(HPS hps, PPOINTL pptl) → BOOL
                let hps = read_stack(4);
                let pptl = read_stack(8);
                let pos = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map(|ps| ps.current_pos).unwrap_or((0, 0));
                if pptl != 0 {
                    let pt: Vec<u8> = [pos.0, pos.1].iter().flat_map(|v| v.to_le_bytes()).collect();
                    if self.guest_write_bytes(pptl, &pt).is_none() {
                        return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                    }
                }
                ApiResult::Normal(1) // TRUE
            }

            513 => {
                // GpiSetCharSet(HPS hps, LONG lcid) → BOOL
                let hps = read_stack(4);
                let lcid = read_stack(8);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.char_set = lcid; }
                ApiResult::Normal(1)
            }
            510 => {
                // GpiSetCharBox(HPS hps, PSIZEF psizfxBox) → BOOL
                // SIZEF = { FIXED cx; FIXED cy } where FIXED is 16.16 fixed-point.
                let hps = read_stack(4);
                let psizf = read_stack(8);
                if psizf != 0 {
                    let cx_fixed = self.guest_read::<i32>(psizf).unwrap_or(0);
                    let cy_fixed = self.guest_read::<i32>(psizf.wrapping_add(4)).unwrap_or(0);
                    let mut wm = self.shared.window_mgr.lock_or_recover();
                    if let Some(ps) = wm.ps_map.get_mut(&hps) {
                        // Convert 16.16 fixed-point to integer world units.
                        ps.char_box = (cx_fixed >> 16, cy_fixed >> 16);
                        ps.char_box_fx = Some((cx_fixed, cy_fixed));
                        // Its width against its height widens or narrows
                        // the glyphs (round nine P7).
                        ps.text.width_milli = super::pm_text::char_box_width_milli(cx_fixed, cy_fixed);
                    }
                }
                ApiResult::Normal(1)
            }

            368 => {
                // GpiCreateLogFont(HPS hps, PSTR8 pszLocalID, LONG lcid, PFATTRS pfatfs) → LONG
                // Maps the requested face onto an IBM Plex family and registers it
                // under `lcid`; GpiSetCharSet(lcid) then selects it for text output.
                let hps = read_stack(4);
                let lcid = read_stack(12);
                let pfat = read_stack(16);
                // Only local identifiers 1–254 exist (the *GPI Reference*);
                // any other would let a program grow the font table without
                // bound, and every GpiSavePS level copies it.
                if !(LCID_FIRST..=LCID_LAST).contains(&lcid) {
                    self.pm_error(vcpu_id, PMERR_INV_SETID);
                    return ApiResult::Normal(GPI_ERROR);
                }
                // An id tagging a bitmap is in use (code review 2026-12-16).
                let tags_bitmap = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps)
                    .is_some_and(|ps| ps.bitmap_ids.contains_key(&lcid));
                if tags_bitmap {
                    self.pm_error(vcpu_id, PMERR_SETID_IN_USE);
                    return ApiResult::Normal(GPI_ERROR);
                }
                let (font, ret) = if pfat != 0 {
                    let selection = self.guest_read::<u16>(pfat.wrapping_add(FATTRS_OFF_SELECTION)).unwrap_or(0);
                    let face_bytes: Vec<u8> = (0..FACESIZE as u32)
                        .map(|i| self.guest_read::<u8>(pfat.wrapping_add(FATTRS_OFF_FACENAME).wrapping_add(i)).unwrap_or(0))
                        .take_while(|&b| b != 0)
                        .collect();
                    let facename = super::codepage::cp_decode(&face_bytes, self.ps_codepage(hps));
                    let max_ext = self.guest_read::<i32>(pfat.wrapping_add(FATTRS_OFF_MAXBASELINEEXT)).unwrap_or(0);
                    let spec = FontSpec::from_facename(
                        &facename,
                        selection & FATTR_SEL_BOLD != 0,
                        selection & FATTR_SEL_ITALIC != 0,
                        max_ext.max(0) as u32,
                    );
                    debug!("  GpiCreateLogFont(hps={}, lcid={}, face='{}') → {:?}", hps, lcid, facename, spec);
                    (LogFont { spec, lines: selection & FATTR_SEL_LINES }, FONT_MATCH)
                } else {
                    debug!("  GpiCreateLogFont(hps={}, lcid={}) → system font", hps, lcid);
                    (LogFont { spec: FontSpec::system(), lines: 0 }, FONT_DEFAULT)
                };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(ps) = wm.ps_map.get_mut(&hps) { ps.log_fonts.insert(lcid, font); }
                ApiResult::Normal(ret)
            }
            378 => {
                // GpiDeleteSetId(HPS hps, LONG lcid) → BOOL
                let hps = read_stack(4);
                let lcid = read_stack(8);
                let mut wm = self.shared.window_mgr.lock_or_recover();
                if let Some(ps) = wm.ps_map.get_mut(&hps) {
                    // LCID_ALL (-1, <pmgpi.h>) deletes every set id.
                    if lcid == LCID_ALL {
                        ps.log_fonts.clear();
                        ps.bitmap_ids.clear();
                    } else {
                        ps.log_fonts.remove(&lcid);
                        ps.bitmap_ids.remove(&lcid);
                    }
                    if lcid == LCID_ALL || ps.char_set == lcid { ps.char_set = 0; }
                    if lcid == LCID_ALL || ps.pattern_set == lcid { ps.pattern_set = 0; }
                }
                ApiResult::Normal(1)
            }

            530 => {
                // GpiSetLineType(HPS hps, LONG lLineType) → BOOL
                // Applies to GpiLine (see `line_style`).
                let hps = read_stack(4);
                let lt = read_stack(8);
                if lt > LINETYPE_ALTERNATE { return ApiResult::Normal(GPI_ERROR); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.line_type = lt;
                ApiResult::Normal(GPI_OK)
            }
            459 => {
                // GpiQueryLineType(HPS hps) → LONG
                let hps = read_stack(4);
                let lt = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(LINETYPE_ERROR as u32, |ps| ps.line_type);
                ApiResult::Normal(lt)
            }
            531 => {
                // GpiSetLineWidth(HPS hps, FIXED fxLineWidth) → BOOL
                // Cosmetic width: a multiple of the normal (one-pel) width
                // (`LINEWIDTH_NORMAL`, `LINEWIDTH_THICK`); applies to lines,
                // box outlines and arcs (see `cosmetic_pels`).
                let (hps, width) = (read_stack(4), read_stack(8));
                if (width as i32) < 0 { return ApiResult::Normal(GPI_ERROR); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.line_width = width;
                ApiResult::Normal(GPI_OK)
            }
            460 => {
                // GpiQueryLineWidth(HPS hps) → FIXED
                let hps = read_stack(4);
                let w = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(LINEWIDTH_ERROR as u32, |ps| ps.line_width);
                ApiResult::Normal(w)
            }
            532 => {
                // GpiSetLineWidthGeom(HPS hps, LONG lLineWidth) → BOOL
                // The width of stroked paths (GpiStrokePath / GpiModifyPath).
                let (hps, width) = (read_stack(4), read_stack(8) as i32);
                if width < 0 { return ApiResult::Normal(GPI_ERROR); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.line_width_geom = width;
                ApiResult::Normal(GPI_OK)
            }
            461 => {
                // GpiQueryLineWidthGeom(HPS hps) → LONG
                let hps = read_stack(4);
                let w = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(LINEWIDTHGEOM_ERROR, |ps| ps.line_width_geom);
                ApiResult::Normal(w as u32)
            }

            541 => {
                // GpiSetPattern(HPS hps, LONG lPatternSymbol) → BOOL
                // Fills of boxes and arcs and the pattern of GpiBitBlt use it.
                let (hps, symbol) = (read_stack(4), read_stack(8));
                if pm_shapes::pattern_rows(symbol).is_none() { return ApiResult::Normal(GPI_ERROR); }
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.pattern = symbol;
                ApiResult::Normal(GPI_OK)
            }
            508 => {
                // GpiSetBitmapId(HPS hps, HBITMAP hbm, LONG lcid) → BOOL
                // Tags a bitmap with a local identifier, for a pattern set
                // (round eight P7).
                let (hps, hbm, lcid) = (read_stack(4), read_stack(8), read_stack(12));
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let known = wm.bitmaps.contains_key(&hbm) && !wm.is_own_page(hbm);
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                let error = if !known { Some(PMERR_INV_HBITMAP) }
                    else if !(LCID_FIRST..=LCID_LAST).contains(&lcid) { Some(PMERR_INV_SETID) }
                    else if ps.log_fonts.contains_key(&lcid) || ps.bitmap_ids.contains_key(&lcid) { Some(PMERR_SETID_IN_USE) }
                    else { None };
                if let Some(code) = error {
                    drop(wm);
                    self.pm_error(vcpu_id, code);
                    return ApiResult::Normal(GPI_ERROR);
                }
                ps.bitmap_ids.insert(lcid, hbm);
                ApiResult::Normal(GPI_OK)
            }
            427 => {
                // GpiQueryBitmapHandle(HPS hps, LONG lcid) → HBITMAP
                let (hps, lcid) = (read_stack(4), read_stack(8));
                let h = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).and_then(|ps| ps.bitmap_ids.get(&lcid).copied()).unwrap_or(0);
                ApiResult::Normal(h)
            }
            543 => {
                // GpiSetPatternSet(HPS hps, LONG lcid) → BOOL
                // LCID_DEFAULT (the PATSYM_* symbols) or a tagged bitmap,
                // whose lower-left 8 × 8 pels become the pattern; a font's
                // local identifier is refused (not drawn yet).
                let (hps, lcid) = (read_stack(4), read_stack(8));
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                if lcid != 0 && !ps.bitmap_ids.contains_key(&lcid) {
                    drop(wm);
                    self.pm_error(vcpu_id, PMERR_INV_PATTERN_SET_ATTR);
                    return ApiResult::Normal(GPI_ERROR);
                }
                ps.pattern_set = lcid;
                ApiResult::Normal(GPI_OK)
            }
            475 => {
                // GpiQueryPatternSet(HPS hps) → LONG
                let hps = read_stack(4);
                let p = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(GPI_ALTERROR as u32, |ps| ps.pattern_set);
                ApiResult::Normal(p)
            }
            473 => {
                // GpiQueryPattern(HPS hps) → LONG
                let hps = read_stack(4);
                let p = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(PATSYM_ERROR as u32, |ps| ps.pattern);
                ApiResult::Normal(p)
            }
            542 => {
                // GpiSetPatternRefPoint(HPS hps, PPOINTL pptlRefPoint) → BOOL
                let hps = read_stack(4);
                let Some(pt) = self.read_pointl(read_stack(8)) else { return ApiResult::Normal(GPI_ERROR) };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.pattern_ref = pt;
                ApiResult::Normal(GPI_OK)
            }
            474 => {
                // GpiQueryPatternRefPoint(HPS hps, PPOINTL pptlRefPoint) → BOOL
                let (hps, pptl) = (read_stack(4), read_stack(8));
                let Some(pt) = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.pattern_ref)
                    else { return ApiResult::Normal(GPI_ERROR) };
                ApiResult::Normal(self.write_pointl(pptl, pt))
            }

            400 => {
                // GpiLoadFonts(HAB hab, PSZ pszFilename) → BOOL  (stub)
                ApiResult::Normal(1)
            }
            622 => {
                // GpiLoadPublicFonts(HAB hab, PSZ pszFilename) → BOOL  (stub)
                ApiResult::Normal(1)
            }
            623 => {
                // GpiUnloadPublicFonts(HAB hab, PSZ pszFilename) → BOOL  (stub)
                ApiResult::Normal(1)
            }

            430 => {
                // GpiQueryCharBox(HPS hps, PSIZEF psizfxSize) → BOOL: the box
                // GpiSetCharBox set, as given; before one is set, the current
                // font's lEmInc × lEmHeight, which the PM Reference makes equal
                // to the character box (GpiSetCharBox's remarks; unverified as
                // the default). FALSE with PMERR_INV_HPS for no PS.
                let hps = read_stack(4);
                let psizf = read_stack(8);
                let Some(set) = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.char_box_fx) else {
                    return self.pm_fail(vcpu_id, PMERR_INV_HPS);
                };
                let (cx, cy) = set.unwrap_or_else(|| {
                    let m = font::metrics(self.ps_font(hps));
                    (m.max_char_width << 16, m.line_height << 16)
                });
                if self.guest_write::<i32>(psizf, cx).is_none() || self.guest_write::<i32>(psizf.wrapping_add(4), cy).is_none() {
                    return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                }
                ApiResult::Normal(1)
            }

            453 => {
                // GpiQueryFontMetrics(HPS hps, LONG lMetricsLength, PFONTMETRICS pfmMetrics) → BOOL
                let hps = read_stack(4);
                let cb = read_stack(8); // byte length caller wants filled
                let pfm = read_stack(12);
                debug!("  GpiQueryFontMetrics(hps={}, cb={}, pfm=0x{:08X})", hps, cb, pfm);
                if pfm != 0 {
                    let font = self.ps_font(hps);
                    let lines = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map_or(0, |ps| ps.font_lines());
                    if !self.write_font_metrics(pfm, cb, LogFont { spec: font, lines }) {
                        return self.pm_fail(vcpu_id, PMERR_INVALID_PARAMETERS);
                    }
                }
                ApiResult::Normal(1) // TRUE
            }

            586 => {
                // GpiQueryFonts(HPS hps, ULONG flOptions, PSZ pszFacename,
                //               PLONG plReqFonts, LONG lMetricsLength, PFONTMETRICS afmMetrics)
                // → LONG (count of matching fonts)
                let hps        = read_stack(4);
                let fl_opts    = read_stack(8);
                let psz_face   = read_stack(12);
                let pl_req     = read_stack(16); // PLONG — in: fonts wanted; out: fonts returned
                let cb         = read_stack(20);
                let afm        = read_stack(24); // first entry in caller's array
                debug!("  GpiQueryFonts(hps={}, fl=0x{:X}, afm=0x{:08X}, cb={})", hps, fl_opts, afm, cb);
                // The PM Reference: plReqFonts in is how many the caller
                // wants (afmMetrics holds that many records of
                // lMetricsLength bytes), out how many it got; the result is
                // how many it did not get, GPI_ALTERROR on an error.
                // Warpine's fonts are all public (ADR-0205).
                let fonts = if fl_opts & QF_PUBLIC == 0 { Vec::new() } else {
                    let name = (psz_face != 0).then(|| self.read_guest_string_cp(psz_face, self.ps_codepage(hps)));
                    query_fonts(name.as_deref())
                };
                if pl_req == 0 || !self.guest_output_ok(pl_req, 4) {
                    return ApiResult::Normal(self.pm_fail_value(vcpu_id, PMERR_INVALID_PARAMETERS, GPI_ALTERROR as u32));
                }
                let wanted = self.guest_read::<i32>(pl_req).unwrap_or(0).max(0) as usize;
                let n = wanted.min(fonts.len());
                let record = cb.min(FM_SIZE) as usize;
                // Every record checked before any is written (ADR-0193 rule 6).
                if n > 0 && (cb == 0 || afm == 0 || n.checked_mul(cb as usize).is_none_or(|all| {
                    !self.guest_output_ok(afm, all.saturating_sub(cb as usize).saturating_add(record))
                })) {
                    return ApiResult::Normal(self.pm_fail_value(vcpu_id, PMERR_INVALID_PARAMETERS, GPI_ALTERROR as u32));
                }
                for (i, &(spec, matched)) in fonts.iter().take(n).enumerate() {
                    self.write_font_metrics_matched(afm.wrapping_add((i * cb as usize) as u32), cb, LogFont { spec, lines: 0 }, matched);
                }
                self.write_out::<i32>(pl_req, n as i32);
                ApiResult::Normal((fonts.len() - n) as u32)
            }

            489 => {
                // GpiQueryTextBox(HPS hps, LONG lCount1, PCH pchString,
                //                 LONG lCount2, PPOINTL aptlPoints) → BOOL
                // The TXTBOX_* corners and concatenation point relative to
                // the start point (pm_text.rs).
                ApiResult::Normal(self.query_text_box(vcpu_id, read_stack(4), read_stack(8) as i32, read_stack(12),
                                                      read_stack(16) as i32, read_stack(20)))
            }

            393 => {
                // GpiFullArc(HPS hps, LONG lControl, FIXED fxMultiplier) → LONG
                // The full ellipse of the arc parameters scaled by the
                // multiplier, centred on the current position (which does
                // not move); outlined, filled or both (`DRO_*`).
                let (hps, control, mult) = (read_stack(4), read_stack(8), pm_shapes::fixed(read_stack(12)));
                if !(DRO_FILL..=DRO_OUTLINEFILL).contains(&control) || mult < 0.0 {
                    return ApiResult::Normal(GPI_ERROR);
                }
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                let points = if t.xform.identity {
                    pm_shapes::full_arc(t.pos, t.arc_params, mult)
                } else {
                    pm_shapes::full_arc_mapped(&t.xform.m, t.pos, t.arc_params, mult)
                };
                let m = (!t.xform.identity).then_some(&t.xform.m);
                let exact = pm_shapes::full_arc_exact(m, t.pos, t.arc_params, mult);
                if let Some(r) = self.figure_part(vcpu_id, hps, super::pm_area::Part::ArcClosed(points.clone(), exact.clone())) {
                    return ApiResult::Normal(r);
                }
                self.draw_area_exact(&t, points, control, Some(exact));
                ApiResult::Normal(GPI_OK)
            }
            612 => {
                // GpiPartialArc(HPS hps, PPOINTL pptlCenter, FIXED fxMultiplier,
                //               FIXED fxStartAngle, FIXED fxSweepAngle) → LONG
                // A line from the current position to the start of the arc,
                // then the arc (degrees, counter-clockwise); the current
                // position ends at the end of the arc.
                let hps = read_stack(4);
                let Some(center) = self.read_pointl(read_stack(8)) else { return ApiResult::Normal(GPI_ERROR) };
                let (mult, start, sweep) = (pm_shapes::fixed(read_stack(12)), pm_shapes::fixed(read_stack(16)),
                                            pm_shapes::fixed(read_stack(20)));
                if mult < 0.0 || sweep < 0.0 { return ApiResult::Normal(GPI_ERROR); }
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                let world = pm_shapes::partial_arc(center, t.arc_params, mult, start, sweep);
                let end = *world.last().unwrap_or(&t.pos);
                // The arc in device pels, generated there (not mapped point
                // by point) so a scaled-up arc stays smooth.
                let arc = if t.xform.identity {
                    world
                } else {
                    pm_shapes::partial_arc_mapped(&t.xform.m, center, t.arc_params, mult, start, sweep)
                };
                let m = (!t.xform.identity).then_some(&t.xform.m);
                let arc_exact = pm_shapes::partial_arc_exact(m, center, t.arc_params, mult, start, sweep);
                if let Some(r) = self.figure_part(vcpu_id, hps, super::pm_area::Part::ArcTo(arc.clone(), arc_exact.clone())) {
                    if r == GPI_OK { self.set_current_pos(hps, end); }
                    return ApiResult::Normal(r);
                }
                let mut points = vec![t.dev(t.pos)];
                points.extend(arc);
                let from = t.dev(t.pos);
                let mut exact = vec![(from.0 as f32, from.1 as f32)];
                exact.extend(arc_exact);
                self.draw_path_exact(&t, points, Some(exact));
                self.set_current_pos(hps, end);
                ApiResult::Normal(GPI_OK)
            }
            412 => {
                // GpiPointArc(HPS hps, PPOINTL pptl2) → LONG
                // The arc from the current position through pptl2[0] to
                // pptl2[1]; the current position ends at pptl2[1].
                let (hps, pptl) = (read_stack(4), read_stack(8));
                let (Some(p1), Some(p2)) = (self.read_pointl(pptl), self.read_pointl(pptl.wrapping_add(8)))
                    else { return ApiResult::Normal(GPI_ERROR) };
                let Some(t) = self.ps_target_checked(hps) else { return ApiResult::Normal(GPI_ERROR) };
                let path = if t.xform.identity {
                    pm_shapes::point_arc(t.pos, p1, p2, t.arc_params)
                } else {
                    pm_shapes::point_arc_mapped(&t.xform.m, t.dev(t.pos), t.dev(p1), t.dev(p2), t.arc_params)
                };
                let exact = if t.xform.identity {
                    pm_shapes::point_arc_exact(None, t.pos, p1, p2, t.arc_params)
                } else {
                    pm_shapes::point_arc_exact(Some(&t.xform.m), t.dev(t.pos), t.dev(p1), t.dev(p2), t.arc_params)
                };
                // The figure builder adds the arc from the current position:
                // its points after the first.
                let rest: Vec<(f32, f32)> = exact.iter().skip(1).copied().collect();
                if let Some(r) = self.figure_part(vcpu_id, hps, super::pm_area::Part::ArcTo(path.clone(), rest)) {
                    if r == GPI_OK { self.set_current_pos(hps, p2); }
                    return ApiResult::Normal(r);
                }
                self.draw_path_exact(&t, path, Some(exact));
                self.set_current_pos(hps, p2);
                ApiResult::Normal(GPI_OK)
            }

            502 => {
                // GpiSetArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                // ARCPARAMS: LONG lP, lQ, lR, lS.
                let (hps, ptr) = (read_stack(4), read_stack(8));
                let read = |i: u32| self.guest_read::<i32>(ptr.wrapping_add(4 * i));
                let (Some(p), Some(q), Some(r), Some(s)) = (read(0), read(1), read(2), read(3))
                    else { return ApiResult::Normal(GPI_ERROR) };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else { return ApiResult::Normal(GPI_ERROR) };
                ps.arc_params = ArcParams { p, q, r, s };
                ApiResult::Normal(GPI_OK)
            }
            570 => {
                // GpiSetDefArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL:
                // the default; current arc parameters at the old default
                // follow it (the PM Reference: "if these are currently set
                // to the default value"; TODO(unverified): equal to it).
                let (hps, ptr) = (read_stack(4), read_stack(8));
                let read = |i: u32| self.guest_read::<i32>(ptr.wrapping_add(4 * i));
                let (Some(p), Some(q), Some(r), Some(s)) = (read(0), read(1), read(2), read(3)) else {
                    self.pm_error(vcpu_id, PMERR_INV_COORDINATE);
                    return ApiResult::Normal(GPI_ERROR);
                };
                let mut wm = self.shared.window_mgr.lock_or_recover();
                let Some(ps) = wm.ps_map.get_mut(&hps) else {
                    drop(wm);
                    self.pm_error(vcpu_id, PMERR_INV_HPS);
                    return ApiResult::Normal(GPI_ERROR);
                };
                let new = ArcParams { p, q, r, s };
                if ps.arc_params == ps.default_arc { ps.arc_params = new; }
                ps.default_arc = new;
                ApiResult::Normal(GPI_OK)
            }
            567 => {
                // GpiQueryDefArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                let (hps, ptr) = (read_stack(4), read_stack(8));
                let Some(a) = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.default_arc) else {
                    self.pm_error(vcpu_id, PMERR_INV_HPS);
                    return ApiResult::Normal(GPI_ERROR);
                };
                let ok = [a.p, a.q, a.r, a.s].iter().enumerate()
                    .all(|(i, &v)| self.guest_write::<i32>(ptr.wrapping_add(4 * i as u32), v).is_some());
                ApiResult::Normal(if ok { GPI_OK } else { GPI_ERROR })
            }
            422 => {
                // GpiQueryArcParams(HPS hps, PARCPARAMS parcpArcParams) → BOOL
                let (hps, ptr) = (read_stack(4), read_stack(8));
                let Some(a) = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map(|ps| ps.arc_params)
                    else { return ApiResult::Normal(GPI_ERROR) };
                let ok = [a.p, a.q, a.r, a.s].iter().enumerate()
                    .all(|(i, &v)| self.guest_write::<i32>(ptr.wrapping_add(4 * i as u32), v).is_some());
                ApiResult::Normal(if ok { GPI_OK } else { GPI_ERROR })
            }

            // ── Logical colour tables ────────────────────────────────────────
            592 => {
                // GpiCreateLogColorTable(HPS hps, ULONG flOptions, LONG lFormat,
                //                        LONG lStart, LONG lCount, PLONG alTable) → BOOL
                let (hps, opts, format) = (read_stack(4), read_stack(8), read_stack(12));
                let (start, count, table) = (read_stack(16), read_stack(20), read_stack(24));
                ApiResult::Normal(self.create_log_color_table(vcpu_id, hps, opts, format, start, count, table))
            }
            593 => {
                // GpiQueryLogColorTable(HPS hps, ULONG flOptions, LONG lStart,
                //                       LONG lCount, PLONG alArray) → LONG
                let (hps, opts, start, count, array) =
                    (read_stack(4), read_stack(8), read_stack(12), read_stack(16), read_stack(20));
                ApiResult::Normal(self.query_log_color_table(hps, opts, start, count, array))
            }
            479 => {
                // GpiQueryRGBColor(HPS hps, ULONG flOptions, LONG lColor) → LONG
                let (hps, color) = (read_stack(4), read_stack(12));
                let rgb = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(GPI_ALTERROR as u32, |ps| ps.resolve_color(color));
                ApiResult::Normal(rgb)
            }
            439 => {
                // GpiQueryColorIndex(HPS hps, ULONG flOptions, LONG lRgbColor) → LONG
                let (hps, rgb) = (read_stack(4), read_stack(12));
                let index = self.shared.window_mgr.lock_or_recover()
                    .ps_map.get(&hps).map_or(GPI_ALTERROR as u32, |ps| ps.nearest_index(rgb));
                ApiResult::Normal(index)
            }

            // ── Device contexts, bitmaps and bit-block transfers ─────────────
            // (implemented in pm_bitmap.rs)
            609 => {
                // DevPostDeviceModes(HAB hab, PDRIVDATA pdrivDriverData, PSZ pszDriverName,
                //                    PSZ pszDeviceName, PSZ pszName, ULONG flOptions) → LONG
                self.dev_post_device_modes(vcpu_id, super::we_exec::pointer(1, read_stack(8)), read_stack(12), read_stack(16), read_stack(24))
            }
            610 => {
                // DevOpenDC(HAB hab, LONG lType, PSZ pszToken, LONG lCount,
                //           PDEVOPENDATA pdopData, HDC hdcComp) → HDC
                ApiResult::Normal(self.dev_open_dc(vcpu_id, read_stack(8), read_stack(16), read_stack(20)))
            }
            // ── Metafiles (pm_metafile.rs, ADR-0212) ─────────────────────────
            365 => {
                // GpiCopyMetaFile(HMF hmf) → HMF
                ApiResult::Normal(self.gpi_copy_metafile(vcpu_id, read_stack(4)))
            }
            375 => {
                // GpiDeleteMetaFile(HMF hmf) → BOOL
                ApiResult::Normal(self.gpi_delete_metafile(vcpu_id, read_stack(4)))
            }
            401 => {
                // GpiLoadMetaFile(HAB hab, PCSZ pszFilename) → HMF
                ApiResult::Normal(self.gpi_load_metafile(vcpu_id, read_stack(8)))
            }
            411 => {
                // GpiPlayMetaFile(HPS hps, HMF hmf, LONG lCount1, PLONG alOptarray,
                //                 PLONG plSegCount, LONG lCount2, PSZ pszDesc) → LONG
                ApiResult::Normal(self.gpi_play_metafile(vcpu_id, read_stack(4), read_stack(8), read_stack(12), read_stack(16),
                                                         read_stack(20), read_stack(24), read_stack(28)))
            }
            465 => {
                // GpiQueryMetaFileBits(HMF hmf, LONG lOffset, LONG lLength, PBYTE pbData) → BOOL
                ApiResult::Normal(self.gpi_query_metafile_bits(vcpu_id, read_stack(4), read_stack(8), read_stack(12), super::we_exec::pointer(3, read_stack(16))))
            }
            466 => {
                // GpiQueryMetaFileLength(HMF hmf) → LONG
                ApiResult::Normal(self.gpi_query_metafile_length(vcpu_id, read_stack(4)))
            }
            500 => {
                // GpiSaveMetaFile(HMF hmf, PCSZ pszFilename) → BOOL
                ApiResult::Normal(self.gpi_save_metafile(vcpu_id, read_stack(4), read_stack(8)))
            }
            536 => {
                // GpiSetMetaFileBits(HMF hmf, LONG lOffset, LONG lLength, PBYTE pbBuffer) → BOOL
                ApiResult::Normal(self.gpi_set_metafile_bits(vcpu_id, read_stack(4), read_stack(8), read_stack(12), super::we_exec::pointer(3, read_stack(16))))
            }
            604 => {
                // DevCloseDC(HDC hdc) → HMF
                ApiResult::Normal(self.dev_close_dc(read_stack(4)))
            }
            606 => {
                // DevQueryCaps(HDC hdc, LONG lStart, LONG lCount, PLONG alArray) → BOOL
                ApiResult::Normal(self.dev_query_caps(read_stack(4), read_stack(8), read_stack(12), read_stack(16)))
            }
            351 => {
                // GpiAssociate(HPS hps, HDC hdc) → BOOL
                ApiResult::Normal(self.gpi_associate(read_stack(4), read_stack(8)))
            }
            598 => {
                // GpiCreateBitmap(HPS hps, PBITMAPINFOHEADER2 pbmpNew, ULONG flOptions,
                //                 PBYTE pbInitData, PBITMAPINFO2 pbmiInfoTable) → HBITMAP
                ApiResult::Normal(self.gpi_create_bitmap(
                    read_stack(8), read_stack(12), super::we_exec::pointer(3, read_stack(16)), read_stack(20)))
            }
            399 => {
                // GpiLoadBitmap(HPS hps, HMODULE hmod, ULONG idBitmap, LONG cx, LONG cy) → HBITMAP
                ApiResult::Normal(self.gpi_load_bitmap(read_stack(8), read_stack(12), read_stack(16) as i32, read_stack(20) as i32))
            }
            371 => {
                // GpiDeleteBitmap(HBITMAP hbm) → BOOL
                ApiResult::Normal(self.gpi_delete_bitmap(read_stack(4)))
            }
            506 => {
                // GpiSetBitmap(HPS hps, HBITMAP hbm) → HBITMAP (previous)
                ApiResult::Normal(self.gpi_set_bitmap(read_stack(4), read_stack(8)))
            }
            445 => {
                // GpiQueryDeviceBitmapFormats(HPS hps, LONG lCount, PLONG alArray) → BOOL
                ApiResult::Normal(self.gpi_query_device_bitmap_formats(read_stack(4), read_stack(8), read_stack(12)))
            }
            601 => {
                // GpiQueryBitmapInfoHeader(HBITMAP hbm, PBITMAPINFOHEADER2 pbmp) → BOOL
                ApiResult::Normal(self.query_bitmap_header(read_stack(4), read_stack(8), false))
            }
            573 => {
                // GpiQueryBitmapParameters(HBITMAP hbm, PBITMAPINFOHEADER pbmp) → BOOL
                ApiResult::Normal(self.query_bitmap_header(read_stack(4), read_stack(8), true))
            }
            602 => {
                // GpiSetBitmapBits(HPS hps, LONG lScanStart, LONG lScans,
                //                  PBYTE pbBuffer, PBITMAPINFO2 pbmiInfoTable) → LONG
                ApiResult::Normal(self.bitmap_bits(read_stack(4), read_stack(8), read_stack(12),
                                                   super::we_exec::pointer(3, read_stack(16)), read_stack(20), true))
            }
            599 => {
                // GpiQueryBitmapBits(HPS hps, LONG lScanStart, LONG lScans,
                //                    PBYTE pbBuffer, PBITMAPINFO2 pbmiInfoTable) → LONG
                ApiResult::Normal(self.bitmap_bits(read_stack(4), read_stack(8), read_stack(12),
                                                   super::we_exec::pointer(3, read_stack(16)), read_stack(20), false))
            }
            355 => {
                // GpiBitBlt(HPS hpsTarget, HPS hpsSource, LONG lCount,
                //           PPOINTL aptlPoints, LONG lRop, ULONG flOptions) → LONG
                ApiResult::Normal(self.gpi_bit_blt(read_stack(4), read_stack(8), read_stack(12),
                                                   read_stack(16), read_stack(20)))
            }
            557 => {
                // GpiWCBitBlt(HPS hpsTarget, HBITMAP hbmSource, LONG lCount,
                //             PPOINTL aptlPoints, LONG lRop, ULONG flOptions) → LONG
                ApiResult::Normal(self.gpi_wc_bit_blt(read_stack(4), read_stack(8), read_stack(12),
                                                      read_stack(16), read_stack(20)))
            }
            603 => {
                // GpiDrawBits(HPS hps, PVOID pBits, PBITMAPINFO2 pbmiInfoTable,
                //             LONG lCount, PPOINTL aptlPoints, LONG lRop, ULONG flOptions) → LONG
                ApiResult::Normal(self.gpi_draw_bits(read_stack(4), super::we_exec::pointer(1, read_stack(8)), read_stack(12),
                                                     read_stack(16), read_stack(20), read_stack(24)))
            }

            _ => {
                warn!("Warning: Unknown PMGPI Ordinal {} on VCPU {}", ordinal, vcpu_id);
                ApiResult::Normal(0)
            }
        }
    }

    /// [`Self::ps_target`] for a call that draws: a PS that is gone
    /// (another thread's `GpiDestroyPS` since the call's own check) fails
    /// it with `PMERR_INV_HPS` recorded, the lookup being the one locked
    /// check its drawing acts on (ADR-0191 rule 2, round four: the call
    /// returned `GPI_ERROR` with no error).
    pub(super) fn ps_target_checked(&self, hps: u32) -> Option<PsTarget> {
        let t = self.ps_target(hps);
        if t.is_none() {
            self.pm_error(super::interrupt::current_vcpu().unwrap_or(0), PMERR_INV_HPS);
        }
        t
    }

    /// Where `hps` draws and its current attributes; `None` for an unknown
    /// presentation space. One with neither a window nor a bitmap has
    /// `DrawTarget::None`, which [`Loader::draw_to`] ignores.
    pub(super) fn ps_target(&self, hps: u32) -> Option<PsTarget> {
        let wm = self.shared.window_mgr.lock_or_recover();
        let target = wm.ps_draw_target(hps)?;
        let ps = wm.ps_map.get(&hps)?;
        let xform = ps.coords.world_to_device();
        let (retain, draw) = ps.segments.modes();
        Some(PsTarget {
            hps,
            retain,
            draw,
            target,
            color: ps.color,
            back_color: ps.back_color,
            mix: Mix::from_fm(ps.mix_mode).unwrap_or(Mix::Overpaint),
            back_mix: background_mix(ps.back_mix),
            pos: ps.current_pos,
            line_type: ps.line_type,
            line_width: cosmetic_pels(ps.line_width),
            pattern: Pattern {
                rows: ps.bitmap_ids.get(&ps.pattern_set).and_then(|h| wm.bitmaps.get(h))
                    .map(|b| bitmap_pattern_rows(&b.surface.lock_or_recover()))
                    .or_else(|| pm_shapes::pattern_rows(ps.pattern)).unwrap_or(Pattern::SOLID_ROWS),
                fg: ps.color,
                bg: ps.back_color,
                // The reference point is in world coordinates.
                origin: xform.pt(ps.pattern_ref),
            },
            arc_params: ps.arc_params,
            // In world coordinates: the path is in device pels.
            line_width_geom: xform.width(ps.line_width_geom),
            line_end: ps.line_end,
            line_join: ps.line_join,
            clip: match (wm.style_clip(ps.hwnd, ps.clip_out).filter(|_| ps.bitmap == 0), &ps.clip) {
                (None, clip) => clip.clone(),
                (Some(own), None) => Some(std::sync::Arc::new(own)),
                (Some(own), Some(c)) => Some(crate::gui::region::Region::combine(c, &own, crate::gui::region::SetOp::And)
                    .map(std::sync::Arc::new).unwrap_or_else(|| c.clone())),
            },
            xform,
        })
    }

    /// A POINTL from guest memory.
    pub(super) fn read_pointl(&self, ptr: u32) -> Option<(i32, i32)> {
        Some((self.guest_read::<i32>(ptr)?, self.guest_read::<i32>(ptr.wrapping_add(4))?))
    }

    /// A POINTL at a pointer of the program's width (ADR-0213).
    pub(super) fn read_pointl_at(&self, p: super::guest_ptr::GuestPtr) -> Option<(i32, i32)> {
        let b = self.read_bytes_at(p, 8)?;
        let at = |i: usize| i32::from_le_bytes(b[i..i + 4].try_into().expect("4 bytes"));
        Some((at(0), at(4)))
    }

    /// Write a POINTL at a pointer of the program's width, in one piece.
    pub(super) fn write_pointl_at(&self, p: super::guest_ptr::GuestPtr, (x, y): (i32, i32)) -> bool {
        let bytes: Vec<u8> = [x, y].iter().flat_map(|v| v.to_le_bytes()).collect();
        self.write_bytes_at(p, &bytes).is_some()
    }

    /// Write a POINTL to guest memory; `GPI_OK` or `GPI_ERROR`.
    fn write_pointl(&self, ptr: u32, (x, y): (i32, i32)) -> u32 {
        let ok = self.guest_write::<i32>(ptr, x).is_some()
            && self.guest_write::<i32>(ptr.wrapping_add(4), y).is_some();
        if ok { GPI_OK } else { GPI_ERROR }
    }

    /// Draw an open path (arcs) with the current line attributes.
    pub(super) fn draw_path(&self, t: &PsTarget, points: Vec<(i32, i32)>) {
        self.draw_path_exact(t, points, None);
    }

    /// [`Self::draw_path`] with the path's points before they were rounded
    /// to pels (an arc's), for a surface at a display scale (ADR-0159
    /// addendum).
    fn draw_path_exact(&self, t: &PsTarget, points: Vec<(i32, i32)>, exact: Option<Vec<(f32, f32)>>) {
        if let Some(stroke) = t.stroke() {
            self.draw_ps(t, with_exact(DrawOp::Shape { points, closed: false, fill: None, stroke: Some(stroke) }, exact));
        }
    }

    /// Draw a closed area (box, full arc): `control` is `DRO_FILL`,
    /// `DRO_OUTLINE` or `DRO_OUTLINEFILL`; the inside takes the area
    /// pattern, the outline the line attributes.
    fn draw_area(&self, t: &PsTarget, points: Vec<(i32, i32)>, control: u32) {
        self.draw_area_exact(t, points, control, None);
    }

    /// [`Self::draw_area`] with the area's exact points (see
    /// [`Self::draw_path_exact`]).
    fn draw_area_exact(&self, t: &PsTarget, points: Vec<(i32, i32)>, control: u32, exact: Option<Vec<(f32, f32)>>) {
        let fill = (control == DRO_FILL || control == DRO_OUTLINEFILL).then(|| t.fill());
        let stroke = if control == DRO_OUTLINE || control == DRO_OUTLINEFILL { t.stroke() } else { None };
        if fill.is_some() || stroke.is_some() {
            self.draw_ps(t, with_exact(DrawOp::Shape { points, closed: true, fill, stroke }, exact));
        }
    }

    /// GpiCreateLogColorTable: `LCOLF_RGB` switches to RGB colour values,
    /// `LCOLF_CONSECRGB` loads `count` consecutive entries from `start`,
    /// `LCOLF_INDRGB` loads (index, RGB) pairs, `LCOLF_DEFAULT` or
    /// `LCOL_RESET` restore the default table. `LCOLF_PALETTE` (palette
    /// manager) is not supported. A table may hold at most
    /// `MAX_LOG_COLOR_ENTRIES` entries in all (Warpine's bound: each
    /// `GpiSavePS` level copies it); a call that would grow it past that
    /// fails with `PMERR_INSUFFICIENT_MEMORY` and changes nothing.
    #[allow(clippy::too_many_arguments)]
    fn create_log_color_table(&self, tid: u32, hps: u32, opts: u32, format: u32, start: u32, count: u32, table: u32) -> u32 {
        let read = |i: u32| self.guest_read::<u32>(table.wrapping_add(4 * i));
        let count = count.min(MAX_LOG_COLOR_ENTRIES);
        let entries: Option<Vec<(u32, u32)>> = match format {
            LCOLF_DEFAULT | LCOLF_RGB => Some(Vec::new()),
            LCOLF_CONSECRGB => (0..count).map(|i| Some((start.wrapping_add(i), read(i)? & 0x00FF_FFFF))).collect(),
            LCOLF_INDRGB => (0..count / 2).map(|k| Some((read(2 * k)?, read(2 * k + 1)? & 0x00FF_FFFF))).collect(),
            _ => None,
        };
        let Some(entries) = entries else { return GPI_ERROR };
        let mut wm = self.shared.window_mgr.lock_or_recover();
        let Some(ps) = wm.ps_map.get_mut(&hps) else { return GPI_ERROR };
        let reset = opts & LCOL_RESET != 0 || matches!(format, LCOLF_DEFAULT | LCOLF_RGB);
        let kept = if reset { 0 } else { ps.color_table.len() };
        let added = entries.iter().map(|&(i, _)| i).collect::<std::collections::BTreeSet<u32>>()
            .into_iter().filter(|i| reset || !ps.color_table.contains_key(i)).count();
        if kept + added > MAX_LOG_COLOR_ENTRIES as usize {
            drop(wm);
            self.pm_error(tid, PMERR_INSUFFICIENT_MEMORY);
            return GPI_ERROR;
        }
        if reset {
            ps.color_table.clear();
        }
        ps.rgb_mode = format == LCOLF_RGB;
        ps.color_table.extend(entries);
        ps.refresh_colors();
        GPI_OK
    }

    /// GpiQueryLogColorTable: `QLCT_RGB` in RGB mode, `QLCT_NOTLOADED` with
    /// the default table; otherwise the RGB values of indices `start..` or,
    /// with `LCOLOPT_INDEX`, (index, RGB) pairs. Returns the LONGs written.
    fn query_log_color_table(&self, hps: u32, opts: u32, start: u32, count: u32, array: u32) -> u32 {
        let values: Vec<u32> = {
            let wm = self.shared.window_mgr.lock_or_recover();
            let Some(ps) = wm.ps_map.get(&hps) else { return QLCT_ERROR as u32 };
            if ps.rgb_mode { return QLCT_RGB as u32; }
            if ps.color_table.is_empty() { return QLCT_NOTLOADED as u32; }
            let count = count.min(MAX_LOG_COLOR_ENTRIES);
            if opts & LCOLOPT_INDEX != 0 {
                ps.color_entries().into_iter().filter(|&(i, _)| i >= start)
                    .flat_map(|(i, rgb)| [i, rgb]).take((count & !1) as usize).collect()
            } else {
                (0..count).map(|i| ps.resolve_color(start.wrapping_add(i))).collect()
            }
        };
        for (i, v) in values.iter().enumerate() {
            if self.guest_write::<u32>(array.wrapping_add(4 * i as u32), *v).is_none() {
                return QLCT_ERROR as u32;
            }
        }
        values.len() as u32
    }

    /// GpiPolyLine: lines from the current position through `count` points
    /// at `points`, drawn as one figure (a line style runs on across the
    /// corners and each pel is painted once, so XOR corners stay drawn); the
    /// current position ends at the last point. A negative or too large
    /// count fails with `PMERR_INV_LENGTH_OR_COUNT`, zero draws nothing.
    fn gpi_poly_line(&self, tid: u32, hps: u32, count: i32, points: u32) -> u32 {
        if !self.shared.window_mgr.lock_or_recover().ps_map.contains_key(&hps) {
            self.pm_error(tid, PMERR_INV_HPS);
            return GPI_ERROR;
        }
        if !(0..=MAX_POLYLINE_POINTS).contains(&count) {
            self.pm_error(tid, PMERR_INV_LENGTH_OR_COUNT);
            return GPI_ERROR;
        }
        if count == 0 { return GPI_OK; }
        let Some(pts) = (0..count as u32)
            .map(|i| self.read_pointl(points.wrapping_add(i * POINTL_SIZE)))
            .collect::<Option<Vec<_>>>()
        else {
            self.pm_error(tid, PMERR_INV_LENGTH_OR_COUNT);
            return GPI_ERROR;
        };
        let last = pts[pts.len() - 1];
        let Some(t) = self.ps_target_checked(hps) else { return GPI_ERROR };
        let pts = t.xform.pts(&pts);
        if let Some(r) = self.figure_part(tid, hps, super::pm_area::Part::To(pts.clone())) {
            if r == GPI_OK { self.set_current_pos(hps, last); }
            return r;
        }
        let mut path = Vec::with_capacity(pts.len() + 1);
        path.push(t.dev(t.pos));
        path.extend(pts);
        self.draw_path(&t, path);
        self.set_current_pos(hps, last);
        GPI_OK
    }

    /// The string of GpiCharString / GpiCharStringAt: `count` bytes at
    /// `pch`, at most `MAX_TEXT_BOX_CHARS` (a longer string is cut there);
    /// `None` for a negative count or a string outside guest memory.
    pub(super) fn gpi_string_bytes(&self, count: i32, pch: u32) -> Option<Vec<u8>> {
        if count < 0 { return None; }
        (0..count.min(MAX_TEXT_BOX_CHARS) as u32)
            .map(|i| self.guest_read::<u8>(pch.checked_add(i)?))
            .collect()
    }

    pub(super) fn set_current_pos(&self, hps: u32, pos: (i32, i32)) {
        if let Some(ps) = self.shared.window_mgr.lock_or_recover().ps_map.get_mut(&hps) {
            ps.current_pos = pos;
        }
    }

    /// Draw a GpiBox-style rectangle: `control` is `DRO_FILL`,
    /// `DRO_OUTLINE` or `DRO_OUTLINEFILL`.
    fn draw_box(&self, t: &PsTarget, (x1, y1, x2, y2): (i32, i32, i32, i32), control: u32) {
        // Patterned fills and wide or styled outlines go through the shape
        // rasteriser; plain boxes keep the cheaper box primitive.
        let plain_outline = t.line_width == 1 && line_style(t.line_type) == Some(SOLID_LINE);
        if !t.pattern.is_solid() || !plain_outline {
            self.draw_area(t, vec![(x1, y1), (x2, y1), (x2, y2), (x1, y2)], control);
            return;
        }
        let mut parts = Vec::with_capacity(2);
        if control == DRO_FILL || control == DRO_OUTLINEFILL { parts.push(true); }
        if control == DRO_OUTLINE || control == DRO_OUTLINEFILL { parts.push(false); }
        for fill in parts {
            self.draw_ps(t, DrawOp::Box { x1, y1, x2, y2, color: t.color, fill, mix: t.mix });
        }
    }

    /// The codepage text of presentation space `hps` is in (`GpiSetCp`): the
    /// PS's own, else the process codepage.
    pub(crate) fn ps_codepage(&self, hps: u32) -> u32 {
        let cp = self.shared.window_mgr.lock_or_recover().ps_map.get(&hps).map_or(0, |ps| ps.codepage);
        if cp != 0 { cp } else { self.shared.active_codepage.load(Ordering::Relaxed) }
    }

    /// Font currently selected into presentation space `hps`.
    pub(super) fn ps_font(&self, hps: u32) -> FontSpec {
        self.shared.window_mgr.lock_or_recover()
            .ps_map.get(&hps).map_or(FontSpec::system(), |ps| ps.current_font())
    }

    /// Write the `FONTMETRICS` of `spec` to guest memory at `addr`.
    ///
    /// `cb` is the byte length the caller has allocated; we fill at most `cb`
    /// bytes so callers that request a partial struct still get the data they fit.
    /// False, nothing written, when those bytes cannot take it (ADR-0193
    /// rule 6: checked first, then written).
    fn write_font_metrics(&self, addr: u32, cb: u32, font: LogFont) -> bool {
        self.write_font_metrics_matched(addr, cb, font, 0)
    }

    /// [`Self::write_font_metrics`] with `lMatch` (`GpiQueryFonts` numbers
    /// its fonts from 1; 0 for the selected font's metrics).
    fn write_font_metrics_matched(&self, addr: u32, cb: u32, LogFont { spec, lines }: LogFont, matched: i32) -> bool {
        // A listing (`GpiQueryFonts`, `matched` its number) reads no host
        // font file whole: a face not drawn yet lists IBM Plex's metrics of
        // its pitch (`font::listed`).
        let m = font::metrics(if matched != 0 { font::listed(spec) } else { spec });
        let name = spec.family.name();
        let family = name.as_bytes();
        // A listing names each host face apart (round nine D1).
        let listed = if matched != 0 { listed_facename(spec) } else { name.clone() };
        let face = listed.as_bytes();
        // Zero the entire region first so unwritten fields default to 0.
        let len = cb.min(FM_SIZE) as usize;
        if len > 0 && !self.guest_output_ok(addr, len) { return false; }
        let zeros = vec![0u8; len];
        if let Some(mut slice) = self.guest_slice_mut(addr, len) {
            slice.copy_from_slice(&zeros);
        }

        // Helper: only write if the field's end fits within `cb`.
        let write_i32 = |off: u32, val: i32| {
            if off + 4 <= cb { self.write_out::<i32>(addr.wrapping_add(off), val); }
        };
        let write_i16 = |off: u32, val: i16| {
            if off + 2 <= cb { self.write_out::<i16>(addr.wrapping_add(off), val); }
        };
        let write_str = |off: u32, s: &[u8], max: usize| {
            if off < cb {
                let end = (off as usize + max).min(cb as usize);
                let n = s.len().min(end - off as usize);
                if let Some(mut slice) = self.guest_slice_mut(addr.wrapping_add(off), max.min(cb as usize - off as usize)) {
                    slice.copy_from_slice(&s[..n]);
                }
            }
        };

        // Names
        write_str(FM_OFF_FAMILYNAME, family, 32);
        write_str(FM_OFF_FACENAME,   face, 32);

        // Key metrics
        write_i32(FM_OFF_EMHEIGHT,       m.line_height);
        write_i32(FM_OFF_XHEIGHT,        m.x_height);
        write_i32(FM_OFF_MAXASCENDER,    m.ascent);
        write_i32(FM_OFF_MAXDESCENDER,   m.descent);
        write_i32(FM_OFF_LCASE_ASCENT,   m.ascent);
        write_i32(FM_OFF_LCASE_DESCENT,  m.descent);
        write_i32(FM_OFF_AVECHWIDTH,     m.avg_char_width);
        write_i32(FM_OFF_MAXCHARINC,     m.max_char_width);
        write_i32(FM_OFF_EMINC,          m.max_char_width);
        write_i32(FM_OFF_MAXBASELINEEXT, m.line_height);
        write_i16(FM_OFF_XDEVICERES,     DEVICE_RES);
        write_i16(FM_OFF_YDEVICERES,     DEVICE_RES);
        write_i16(FM_OFF_FIRSTCHAR,      32);   // ' '
        write_i16(FM_OFF_LASTCHAR,       255);
        write_i16(FM_OFF_DEFAULTCHAR,    63);   // '?'
        write_i16(FM_OFF_BREAKCHAR,      32);   // ' '
        write_i16(FM_OFF_NOMINALPOINTSIZE, 100); // 10pt × 10
        // Outline faces; their pitch and style (ADR-0205).
        write_i16(FM_OFF_WEIGHTCLASS, if spec.bold { FWEIGHT_BOLD } else { FWEIGHT_NORMAL });
        write_i16(FM_OFF_WIDTHCLASS, FWIDTH_NORMAL);
        write_i16(FM_OFF_TYPE, if spec.family.fixed() { FM_TYPE_FIXED } else { 0 } as i16);
        write_i16(FM_OFF_DEFN, FM_DEFN_OUTLINE as i16);
        write_i16(FM_OFF_SELECTION, (lines | if spec.bold { FM_SEL_BOLD } else { 0 } | if spec.italic { FM_SEL_ITALIC } else { 0 }) as i16);
        write_i32(FM_OFF_MATCH, matched);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::Loader;
    use super::{DrawOp, Mix, DRO_FILL, DRO_OUTLINE, DRO_OUTLINEFILL, GPI_ERROR, GPI_OK};

    #[test]
    fn test_map_color_clr_black_white() {
        let loader = Loader::new_mock();
        // CLR_BLACK = -1 as u32 = 0xFFFFFFFF
        assert_eq!(loader.map_color(0xFFFF_FFFF), 0x00000000, "CLR_BLACK");
        // CLR_WHITE = -2 as u32 = 0xFFFFFFFE
        assert_eq!(loader.map_color(0xFFFF_FFFE), 0x00FFFFFF, "CLR_WHITE");
        // CLR_DEFAULT = -3 as u32 = 0xFFFFFFFD
        assert_eq!(loader.map_color(0xFFFF_FFFD), 0x00000000, "CLR_DEFAULT");
    }

    #[test]
    fn test_map_color_palette_indices() {
        let loader = Loader::new_mock();
        assert_eq!(loader.map_color(1), 0x000000FF, "CLR_BLUE");
        assert_eq!(loader.map_color(2), 0x00FF0000, "CLR_RED");
        assert_eq!(loader.map_color(4), 0x0000FF00, "CLR_GREEN");
        assert_eq!(loader.map_color(5), 0x0000FFFF, "CLR_CYAN");
        assert_eq!(loader.map_color(8), 0x00404040, "CLR_DARKGRAY");
        assert_eq!(loader.map_color(15), 0x00C0C0C0, "CLR_PALEGRAY");
    }

    #[test]
    fn test_map_color_direct_rgb() {
        let loader = Loader::new_mock();
        // Direct 0x00RRGGBB values (>= 16, positive i32) pass through unchanged.
        assert_eq!(loader.map_color(0x00123456), 0x00123456, "direct RGB passthrough");
        assert_eq!(loader.map_color(0x00FF8000), 0x00FF8000, "orange passthrough");
        // Values 0-15 are CLR_* palette — not pass-through.
        assert_ne!(loader.map_color(16), 0, "value 16 is first direct RGB");
    }

    #[test]
    fn test_font_metrics_key_constants() {
        const { assert!(super::FM_SIZE <= 256, "FONTMETRICS fits in a reasonable buffer") };
        assert!(super::FATTRS_OFF_FACENAME + super::FACESIZE as u32 <= super::FATTRS_OFF_MAXBASELINEEXT);
    }

    /// A drawing call whose PS another thread destroyed since its own check
    /// fails with the error recorded (ADR-0191 rule 2, round four).
    #[test]
    fn a_drawing_call_on_a_ps_gone_since_its_check_records_an_error() {
        let loader = Loader::new_mock();
        loader.shared.pm_errors.take(0);
        assert!(loader.ps_target_checked(0xDEAD_0001).is_none());
        assert_eq!(loader.shared.pm_errors.take(0) & 0xFFFF, crate::loader::PMERR_INV_HPS);
    }

    #[test]
    fn test_gpi_query_current_position_roundtrip() {
        // GpiMove (404) stores position; GpiQueryCurrentPosition (416) reads it back.
        // We exercise this by calling the handlers via raw API dispatch with a mock loader.
        // This test just confirms we don't panic/crash on these ordinals.
        let _loader = Loader::new_mock();
        // (Full dispatch requires a VcpuBackend; smoke test is via integration)
    }

    /// GpiCharString (ordinal 358) must decode raw guest bytes through the
    /// active codepage rather than treating them as UTF-8.
    #[test]
    fn test_gpi_char_string_bounds_the_guest_count() {
        let loader = Loader::new_mock();
        let (_, hps, surface) = window_ps(&loader);
        let text_ptr: u32 = 0x3000;
        write_bytes(&loader, text_ptr, b"abc");
        // A negative count fails; a huge one is cut at MAX_TEXT_BOX_CHARS
        // instead of making the host read (and allocate) gigabytes.
        assert_eq!(call_gpi(&loader, 358, &[hps, (-1i32) as u32, text_ptr]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 358, &[hps, u32::MAX / 2, text_ptr]), GPI_OK);
        let drawn = recorded(&surface);
        let [DrawOp::TextFont { text, .. }] = drawn.as_slice() else { panic!("{drawn:?}") };
        assert_eq!(text.chars().count(), super::MAX_TEXT_BOX_CHARS as usize);
        // A string running off the top of the address space fails, no overflow.
        let pt: u32 = 0x3100;
        write_point(&loader, pt, (0, 0));
        assert_eq!(call_gpi(&loader, 359, &[hps, pt, 8, u32::MAX - 2]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 358, &[hps, 8, u32::MAX - 2]), GPI_ERROR);
    }

    #[test]
    fn test_gpi_char_string_decodes_through_active_codepage() {
        use std::sync::atomic::Ordering;

        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(850, Ordering::Relaxed);
        let (_, hps, surface) = window_ps(&loader);

        // CP850 bytes for "caf\x82" (é = 0x82 in CP850).
        let text_ptr: u32 = 0x3000;
        write_bytes(&loader, text_ptr, b"caf\x82");
        assert_eq!(call_gpi(&loader, 358, &[hps, 4, text_ptr]), GPI_OK);

        let drawn = recorded(&surface);
        let [DrawOp::TextFont { text, font, .. }] = drawn.as_slice() else { panic!("{drawn:?}") };
        // The decoded text is "café" (U+00E9), not "caf\u{FFFD}".
        assert_eq!(text, "caf\u{00E9}", "GpiCharString should decode CP850 bytes to Unicode");
        // No logical font selected: the system font, with the CJK region
        // pinned from the codepage active at the call (CP850).
        assert_eq!(*font, crate::gui::font::FontSpec {
            cjk: crate::gui::font::CjkRegion::Japanese, ..crate::gui::font::FontSpec::system() });
    }

    /// A PS draws text in its own codepage: its window queue's when created,
    /// or what GpiSetCp sets; GpiQueryCp reports it.
    #[test]
    fn test_gpi_text_uses_the_ps_codepage() {
        use super::super::mutex_ext::MutexExt;
        use std::sync::atomic::Ordering;
        let loader = Loader::new_mock();
        loader.shared.active_codepage.store(437, Ordering::Relaxed);
        let (hwnd, hps, surface) = window_ps(&loader);
        assert_eq!(call_gpi(&loader, 440, &[hps]), 437, "no queue: the process codepage");
        // A queue on CP932: a PS created for a window of that queue uses it.
        let hps932 = {
            let mut wm = loader.shared.window_mgr.lock_or_recover();
            let hmq = wm.create_mq(932);
            let w = wm.create_window("Test".to_string(), 0, hmq);
            (wm.get_window_mut(w).unwrap().cx, wm.get_window_mut(w).unwrap().cy) = (200, 100);
            wm.create_ps(w)
        };
        assert_eq!(call_gpi(&loader, 440, &[hps932]), 932);
        assert_eq!(call_gpi(&loader, 440, &[0xDEAD]), GPI_ERROR);

        // GpiSetCp: CP1004 is accepted, an unknown codepage refused.
        assert_eq!(call_gpi(&loader, 518, &[hps, 77]), 0);
        assert_eq!(call_gpi(&loader, 518, &[hps, 1004]), 1);
        assert_eq!(call_gpi(&loader, 440, &[hps]), 1004);
        let text_ptr: u32 = 0x3000;
        write_bytes(&loader, text_ptr, b"\x05x");
        assert_eq!(call_gpi(&loader, 358, &[hps, 2, text_ptr]), GPI_OK);
        let drawn = recorded(&surface);
        let [DrawOp::TextFont { text, .. }] = drawn.as_slice() else { panic!("{drawn:?}") };
        assert_eq!(text, "˘x", "decoded with CP1004, not the process CP437");
        let _ = hwnd;
    }

    /// A 200×100 window with a presentation space; its surface records what
    /// is drawn. Returns `(hwnd, hps, surface)`.
    fn window_ps(loader: &Loader) -> (u32, u32, crate::gui::SharedSurface) {
        use super::super::mutex_ext::MutexExt;
        let mut wm = loader.shared.window_mgr.lock_or_recover();
        let hwnd = wm.create_window("Test".to_string(), 0, 0);
        let w = wm.get_window_mut(hwnd).unwrap();
        (w.cx, w.cy) = (200, 100);
        let hps = wm.create_ps(hwnd);
        let surface = wm.frame_surface(hwnd).unwrap();
        surface.lock().unwrap().record = Some(Vec::new());
        (hwnd, hps, surface)
    }

    /// The operations drawn into `surface` since the last call.
    fn recorded(surface: &crate::gui::SharedSurface) -> Vec<DrawOp> {
        surface.lock().unwrap().record.replace(Vec::new()).unwrap()
    }

    fn write_point(loader: &Loader, addr: u32, (x, y): (i32, i32)) {
        loader.guest_write::<i32>(addr, x).unwrap();
        loader.guest_write::<i32>(addr.wrapping_add(4), y).unwrap();
    }

    /// Drawing happens on the calling thread: GpiQueryPel reads back what
    /// GpiSetPel, GpiBox and GpiLine just drew, as a default colour-table
    /// index, and outside the window reports CLR_NOINDEX.
    #[test]
    fn test_gpi_query_pel_reads_back_what_was_drawn() {
        use super::super::constants::CLR_NOINDEX;
        const CLR_RED: u32 = 2;
        const CLR_BLUE: u32 = 1;
        let loader = Loader::new_mock();
        let (_, hps, _) = window_ps(&loader);
        let ppt: u32 = 0x4000;
        let query = |pt| { write_point(&loader, ppt, pt); call_gpi(&loader, 476, &[hps, ppt]) };

        assert_eq!(query((5, 5)), 0, "an unpainted pel is the background (CLR_BACKGROUND)");
        assert_eq!(call_gpi(&loader, 517, &[hps, CLR_RED]), 1); // GpiSetColor
        write_point(&loader, ppt, (5, 5));
        assert_eq!(call_gpi(&loader, 544, &[hps, ppt]), GPI_OK); // GpiSetPel
        assert_eq!(query((5, 5)), CLR_RED);
        assert_eq!(query((6, 5)), 0);

        // GpiMove + GpiBox(DRO_FILL) with a direct RGB colour.
        call_gpi(&loader, 517, &[hps, 0x0012_3456]);
        write_point(&loader, ppt, (20, 20));
        call_gpi(&loader, 404, &[hps, ppt]);
        write_point(&loader, ppt, (30, 25));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_FILL, ppt, 0, 0]), GPI_OK);
        assert_eq!(query((25, 22)), 0x0012_3456, "RGB without a table entry is returned as RGB");
        assert_eq!(query((31, 22)), 0);

        // GpiLine from (30, 25) to (30, 60).
        call_gpi(&loader, 517, &[hps, CLR_BLUE]);
        write_point(&loader, ppt, (30, 25));
        call_gpi(&loader, 404, &[hps, ppt]);
        write_point(&loader, ppt, (30, 60));
        assert_eq!(call_gpi(&loader, 398, &[hps, ppt]), GPI_OK);
        assert_eq!(query((30, 40)), CLR_BLUE);

        assert_eq!(query((200, 5)), CLR_NOINDEX as u32, "right of the window");
        assert_eq!(query((-1, 5)), CLR_NOINDEX as u32);
        assert_eq!(call_gpi(&loader, 476, &[0xBAD, ppt]), CLR_NOINDEX as u32, "unknown HPS");
    }

    /// A window PS plus helpers: move to a point, read a pel as RGB.
    fn shapes_ps(loader: &Loader) -> (u32, crate::gui::SharedSurface) {
        let (_, hps, surface) = window_ps(loader);
        surface.lock().unwrap().record = None;
        call_gpi(loader, 517, &[hps, 0x00FF_0000]); // GpiSetColor(red RGB)
        (hps, surface)
    }

    const PPT: u32 = 0x4000;
    const RED: u32 = 0x00FF_0000;

    fn move_to(loader: &Loader, hps: u32, pt: (i32, i32)) {
        write_point(loader, PPT, pt);
        assert_eq!(call_gpi(loader, 404, &[hps, PPT]), 1);
    }

    fn rgb(surface: &crate::gui::SharedSurface, x: i32, y: i32) -> Option<u32> {
        surface.lock().unwrap().pel(x, y)
    }

    fn current_pos(loader: &Loader, hps: u32) -> (i32, i32) {
        use super::super::mutex_ext::MutexExt;
        loader.shared.window_mgr.lock_or_recover().ps_map[&hps].current_pos
    }

    const fn fx(v: i32) -> u32 { (v << 16) as u32 }

    /// GpiFullArc draws the ellipse of the arc parameters around the
    /// current position: outline on the curve, fill inside; the current
    /// position stays; bad controls and negative multipliers are errors.
    #[test]
    fn test_gpi_full_arc_draws_ellipses() {
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        move_to(&loader, hps, (50, 50));
        assert_eq!(call_gpi(&loader, 393, &[hps, DRO_OUTLINE, fx(20)]), GPI_OK);
        assert_eq!(rgb(&surface, 70, 50), Some(RED), "right end of the circle");
        assert_eq!(rgb(&surface, 50, 30), Some(RED), "bottom");
        assert_ne!(rgb(&surface, 50, 50), Some(RED), "outline only: centre untouched");
        assert_ne!(rgb(&surface, 62, 62), Some(RED), "inside, off the curve");
        assert_eq!(current_pos(&loader, hps), (50, 50), "the current position does not move");

        assert_eq!(call_gpi(&loader, 393, &[hps, DRO_FILL, fx(10)]), GPI_OK);
        assert_eq!(rgb(&surface, 50, 50), Some(RED), "filled");
        assert_eq!(rgb(&surface, 57, 57), Some(RED), "inside the radius-10 disc");
        assert_ne!(rgb(&surface, 58, 58), Some(RED), "outside it (distance 11.3)");

        assert_eq!(call_gpi(&loader, 393, &[hps, 0, fx(10)]), GPI_ERROR, "no DRO_* control");
        assert_eq!(call_gpi(&loader, 393, &[hps, 4, fx(10)]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 393, &[hps, DRO_FILL, fx(-1)]), GPI_ERROR, "negative multiplier");
        assert_eq!(call_gpi(&loader, 393, &[0xBAD, DRO_FILL, fx(1)]), GPI_ERROR, "unknown HPS");
    }

    /// GpiSetArcParams shapes later arcs; GpiQueryArcParams reads them back.
    #[test]
    fn test_gpi_arc_params_shape_the_ellipse() {
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        let pap: u32 = 0x4100;
        call_gpi(&loader, 422, &[hps, pap]);
        let read = |i: u32| loader.guest_read::<i32>(pap + 4 * i).unwrap();
        assert_eq!((read(0), read(1), read(2), read(3)), (1, 1, 0, 0), "a unit circle by default");
        for (i, v) in [3, 1, 0, 0].iter().enumerate() { loader.guest_write::<i32>(pap + 4 * i as u32, *v).unwrap(); }
        assert_eq!(call_gpi(&loader, 502, &[hps, pap]), GPI_OK);
        for i in 0..4 { loader.guest_write::<i32>(pap + 4 * i, 0).unwrap(); }
        assert_eq!(call_gpi(&loader, 422, &[hps, pap]), GPI_OK);
        assert_eq!((read(0), read(1), read(2), read(3)), (3, 1, 0, 0));

        move_to(&loader, hps, (100, 50));
        call_gpi(&loader, 393, &[hps, DRO_OUTLINE, fx(20)]);
        assert_eq!(rgb(&surface, 160, 50), Some(RED), "x semi-axis 3 × 20");
        assert_eq!(rgb(&surface, 100, 70), Some(RED), "y semi-axis 1 × 20");
        assert_eq!(call_gpi(&loader, 502, &[0xBAD, pap]), GPI_ERROR);
    }

    /// GpiSetDefArcParams: the default arc parameters, which current ones
    /// at the default follow and GpiResetPS restores; changed ones stay
    /// until the reset.
    #[test]
    fn test_gpi_default_arc_params() {
        let loader = Loader::new_mock();
        let (hps, _surface) = shapes_ps(&loader);
        let pap: u32 = 0x4100;
        let read = |i: u32| loader.guest_read::<i32>(pap + 4 * i).unwrap();
        let set = |ord: u32, v: [i32; 4]| {
            for (i, x) in v.iter().enumerate() { loader.guest_write::<i32>(pap + 4 * i as u32, *x).unwrap(); }
            call_gpi(&loader, ord, &[hps, pap])
        };
        let query = |ord: u32| { call_gpi(&loader, ord, &[hps, pap]); (read(0), read(1), read(2), read(3)) };
        assert_eq!(query(567), (1, 1, 0, 0), "the initial default: a unit circle");
        assert_eq!(set(570, [2, 1, 0, 0]), GPI_OK);
        assert_eq!(query(567), (2, 1, 0, 0));
        assert_eq!(query(422), (2, 1, 0, 0), "current parameters at the default follow it");
        assert_eq!(set(502, [5, 5, 0, 0]), GPI_OK);
        assert_eq!(set(570, [3, 1, 0, 0]), GPI_OK);
        assert_eq!(query(422), (5, 5, 0, 0), "set ones stay");
        assert_eq!(call_gpi(&loader, 498, &[hps, crate::loader::constants::GRES_ATTRS]), 1);
        assert_eq!(query(422), (3, 1, 0, 0), "GpiResetPS restores the default");
        assert_eq!(query(567), (3, 1, 0, 0), "and keeps it");
        assert_eq!(call_gpi(&loader, 570, &[0xBAD, pap]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 567, &[0xBAD, pap]), GPI_ERROR);
    }

    /// GpiBox with lHRound / lVRound: quarter-ellipse corners, the sides
    /// whole; either 0 gives square corners; a negative one is refused.
    #[test]
    fn test_gpi_box_rounded_corners() {
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        move_to(&loader, hps, (20, 20));
        write_point(&loader, PPT, (80, 60));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, 20, 20]), GPI_OK);
        for (x, y) in [(20, 20), (80, 20), (80, 60), (20, 60)] {
            assert_ne!(rgb(&surface, x, y), Some(RED), "corner ({x}, {y}) rounded off");
        }
        for (x, y) in [(50, 20), (80, 40), (50, 60), (20, 40), (50, 40)] {
            assert_eq!(rgb(&surface, x, y), Some(RED), "({x}, {y}) on a side or inside");
        }
        assert_eq!(current_pos(&loader, hps), (20, 20), "the current position stays");
        // Either axis 0: square corners.
        move_to(&loader, hps, (100, 20));
        write_point(&loader, PPT, (140, 60));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, 20, 0]), GPI_OK);
        assert_eq!(rgb(&surface, 100, 20), Some(RED));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, (-1i32) as u32, 20]), GPI_ERROR);
    }

    /// GpiPartialArc: a line from the current position to the arc's start,
    /// the arc counter-clockwise, current position at its end. GpiPointArc:
    /// an arc through three points, current position at the last.
    #[test]
    fn test_gpi_partial_and_point_arcs() {
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        move_to(&loader, hps, (10, 50));
        write_point(&loader, PPT, (60, 50));
        // Centre (60, 50), radius 20, from 0° through 90°.
        assert_eq!(call_gpi(&loader, 612, &[hps, PPT, fx(20), fx(0), fx(90)]), GPI_OK);
        assert_eq!(rgb(&surface, 30, 50), Some(RED), "the connecting line");
        assert_eq!(rgb(&surface, 80, 50), Some(RED), "the arc's start (0°)");
        assert_eq!(rgb(&surface, 60, 70), Some(RED), "its end (90°)");
        assert_ne!(rgb(&surface, 60, 30), Some(RED), "270° is not swept");
        assert_eq!(current_pos(&loader, hps), (60, 70));
        assert_eq!(call_gpi(&loader, 612, &[hps, PPT, fx(20), fx(0), fx(-5)]), GPI_ERROR, "negative sweep");

        // Through (150, 50) → (130, 70) → (110, 50): the upper half of a
        // circle of radius 20 about (130, 50).
        move_to(&loader, hps, (150, 50));
        write_point(&loader, PPT, (130, 70));
        write_point(&loader, PPT + 8, (110, 50));
        assert_eq!(call_gpi(&loader, 412, &[hps, PPT]), GPI_OK);
        assert_eq!(rgb(&surface, 130, 70), Some(RED));
        assert_eq!(rgb(&surface, 144, 64), Some(RED), "on the arc between the points");
        assert_ne!(rgb(&surface, 130, 30), Some(RED), "not the lower half");
        assert_eq!(current_pos(&loader, hps), (110, 50));
    }

    /// GpiSetPattern / GpiQueryPattern / GpiSetPatternRefPoint: patterned box
    /// fills, the background mix for the clear pels, and patterns in
    /// GpiBitBlt (ROP_PATCOPY).
    #[test]
    fn test_gpi_area_patterns() {
        use super::super::constants::{FM_OVERPAINT, PATSYM_HALFTONE, PATSYM_SOLID, ROP_PATCOPY};
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        assert_eq!(call_gpi(&loader, 473, &[hps]), 0, "PATSYM_DEFAULT");
        assert_eq!(call_gpi(&loader, 541, &[hps, PATSYM_HALFTONE]), GPI_OK);
        assert_eq!(call_gpi(&loader, 473, &[hps]), PATSYM_HALFTONE);
        assert_eq!(call_gpi(&loader, 541, &[hps, 20]), GPI_ERROR, "not a pattern symbol");
        assert_eq!(call_gpi(&loader, 473, &[hps]), PATSYM_HALFTONE, "unchanged after an error");

        let blank = rgb(&surface, 0, 0);
        move_to(&loader, hps, (0, 0));
        write_point(&loader, PPT, (15, 15));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, 0, 0]), GPI_OK);
        assert_eq!(rgb(&surface, 0, 0), Some(RED), "set bit");
        assert_eq!(rgb(&surface, 1, 0), blank, "clear bit, background left alone");
        assert_eq!(rgb(&surface, 1, 1), Some(RED));

        // The reference point shifts the pattern by one pel.
        write_point(&loader, PPT, (1, 0));
        assert_eq!(call_gpi(&loader, 542, &[hps, PPT]), GPI_OK);
        write_point(&loader, PPT, (0, 0));
        assert_eq!(call_gpi(&loader, 474, &[hps, PPT]), GPI_OK);
        assert_eq!(loader.guest_read::<i32>(PPT).unwrap(), 1);
        // With an opaque background the clear bits take the background colour.
        call_gpi(&loader, 504, &[hps, 0x0000_00FF]); // GpiSetBackColor(blue)
        call_gpi(&loader, 505, &[hps, FM_OVERPAINT]); // GpiSetBackMix(BM_OVERPAINT = 2)
        move_to(&loader, hps, (20, 0));
        write_point(&loader, PPT, (35, 15));
        call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, 0, 0]);
        assert_eq!(rgb(&surface, 21, 0), Some(RED), "shifted: x = 21 is now set");
        assert_eq!(rgb(&surface, 20, 0), Some(0x0000_00FF), "and x = 20 background");

        // GpiBitBlt with ROP_PATCOPY paints the pattern, not a solid colour.
        let apt: u32 = 0x4200;
        for (i, v) in [40, 0, 56, 16].iter().enumerate() { loader.guest_write::<i32>(apt + 4 * i as u32, *v).unwrap(); }
        write_point(&loader, PPT, (0, 0));
        call_gpi(&loader, 542, &[hps, PPT]);
        assert_eq!(call_gpi(&loader, 355, &[hps, 0, 2, apt, ROP_PATCOPY, 0]), GPI_OK);
        assert_eq!(rgb(&surface, 40, 0), Some(RED));
        assert_eq!(rgb(&surface, 41, 0), Some(0x0000_00FF), "pattern background colour");
        call_gpi(&loader, 541, &[hps, PATSYM_SOLID]);
        assert_eq!(call_gpi(&loader, 355, &[hps, 0, 2, apt, ROP_PATCOPY, 0]), GPI_OK);
        assert_eq!(rgb(&surface, 41, 0), Some(RED), "solid pattern");
        assert_eq!(call_gpi(&loader, 541, &[0xBAD, PATSYM_SOLID]), GPI_ERROR);
    }

    /// Round eight P7: GpiSetBitmapId tags a bitmap with a local
    /// identifier, GpiQueryBitmapHandle gives it back, GpiSetPatternSet
    /// takes it, and fills draw its lower-left 8 × 8 pels: black ones
    /// clear, the rest in the foreground colour. GpiDeleteSetId drops it
    /// and the default set returns.
    #[test]
    fn a_bitmap_pattern_set_fills_with_its_pels() {
        use super::super::mutex_ext::MutexExt;
        use crate::gui::surface::{DrawOp, Mix, Surface};
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        // A white bitmap with a black lower-left 4 × 8 half.
        let mut bm = Surface::new(8, 8);
        bm.draw(DrawOp::Box { x1: 0, y1: 0, x2: 7, y2: 7, color: 0x00FF_FFFF, fill: true, mix: Mix::Overpaint });
        bm.draw(DrawOp::Box { x1: 0, y1: 0, x2: 3, y2: 7, color: 0, fill: true, mix: Mix::Overpaint });
        let hbm = loader.shared.window_mgr.lock_or_recover().create_bitmap(bm, 1, 1);
        assert_eq!(call_gpi(&loader, 543, &[hps, 5]), GPI_ERROR, "no bitmap holds 5 yet");
        assert_eq!(call_gpi(&loader, 508, &[hps, hbm, 255]), GPI_ERROR, "LCIDs end at 254");
        assert_eq!(call_gpi(&loader, 508, &[hps, 0xBAD, 5]), GPI_ERROR, "no such bitmap");
        assert_eq!(call_gpi(&loader, 508, &[hps, hbm, 5]), GPI_OK);
        assert_eq!(call_gpi(&loader, 508, &[hps, hbm, 5]), GPI_ERROR, "5 is in use");
        assert_eq!(call_gpi(&loader, 427, &[hps, 5]), hbm);
        assert_eq!(call_gpi(&loader, 475, &[hps]), 0, "LCID_DEFAULT");
        assert_eq!(call_gpi(&loader, 543, &[hps, 5]), GPI_OK);
        assert_eq!(call_gpi(&loader, 475, &[hps]), 5);
        let blank = rgb(&surface, 2, 2);
        move_to(&loader, hps, (0, 0));
        write_point(&loader, PPT, (15, 15));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, 0, 0]), GPI_OK);
        assert_eq!(rgb(&surface, 2, 2), blank, "a black pel: clear");
        assert_eq!(rgb(&surface, 5, 2), Some(RED), "a white pel: the foreground");
        assert_eq!(rgb(&surface, 13, 2), Some(RED), "repeated every 8 pels");
        assert_eq!(rgb(&surface, 10, 2), blank);
        assert_eq!(call_gpi(&loader, 378, &[hps, 5]), 1);
        assert_eq!((call_gpi(&loader, 475, &[hps]), call_gpi(&loader, 427, &[hps, 5])), (0, 0), "deleted");
        move_to(&loader, hps, (20, 0));
        write_point(&loader, PPT, (35, 15));
        call_gpi(&loader, 356, &[hps, DRO_FILL, PPT, 0, 0]);
        assert_eq!(rgb(&surface, 22, 2), Some(RED), "the default solid pattern again");
    }

    /// GpiSetLineWidth widens lines, box outlines and arcs; the geometric
    /// width is stored and reported. Dashed line types apply to box
    /// outlines too.
    #[test]
    fn test_gpi_poly_line_draws_from_the_current_position() {
        use super::super::constants::{FM_XOR, PMERR_INV_HPS, PMERR_INV_LENGTH_OR_COUNT, SEVERITY_ERROR};
        use super::super::pm_error::error_id;
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        let background = rgb(&surface, 70, 70);
        let pts: u32 = 0x4100;
        let write_points = |points: &[(i32, i32)]| {
            for (i, &p) in points.iter().enumerate() { write_point(&loader, pts + 8 * i as u32, p); }
        };

        // Three sides of a square, starting at the current position.
        move_to(&loader, hps, (10, 10));
        write_points(&[(40, 10), (40, 40), (10, 40)]);
        assert_eq!(call_gpi(&loader, 415, &[hps, 3, pts]), GPI_OK);
        assert_eq!(rgb(&surface, 25, 10), Some(RED), "first side from the current position");
        assert_eq!(rgb(&surface, 40, 25), Some(RED));
        assert_eq!(rgb(&surface, 25, 40), Some(RED));
        assert_eq!(rgb(&surface, 10, 25), background, "not closed");
        assert_eq!(current_pos(&loader, hps), (10, 40), "position at the last point");

        // XOR: the shared corners are painted once, so they stay drawn.
        assert_eq!(call_gpi(&loader, 537, &[hps, FM_XOR]), GPI_OK);
        move_to(&loader, hps, (50, 50));
        write_points(&[(60, 50), (60, 60)]);
        assert_eq!(call_gpi(&loader, 415, &[hps, 2, pts]), GPI_OK);
        assert_ne!(rgb(&surface, 60, 50), background, "corner drawn once under XOR");

        // Zero points: nothing drawn, position kept; negative count and bad PS fail.
        assert_eq!(call_gpi(&loader, 415, &[hps, 0, pts]), GPI_OK);
        assert_eq!(current_pos(&loader, hps), (60, 60));
        assert_eq!(call_gpi(&loader, 415, &[hps, (-1i32) as u32, pts]), GPI_ERROR);
        assert_eq!(loader.shared.pm_errors.take(0), error_id(SEVERITY_ERROR, PMERR_INV_LENGTH_OR_COUNT));
        assert_eq!(call_gpi(&loader, 415, &[hps, (super::MAX_POLYLINE_POINTS + 1) as u32, pts]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 415, &[0xDEAD, 1, pts]), GPI_ERROR);
        assert_eq!(loader.shared.pm_errors.take(0), error_id(SEVERITY_ERROR, PMERR_INV_HPS));
        // Points outside guest memory.
        assert_eq!(call_gpi(&loader, 415, &[hps, 2, u32::MAX - 8]), GPI_ERROR);
        assert_eq!(current_pos(&loader, hps), (60, 60));
    }

    #[test]
    fn test_gpi_line_widths() {
        use super::super::constants::{LINETYPE_SHORTDASH, LINEWIDTH_THICK};
        let loader = Loader::new_mock();
        let (hps, surface) = shapes_ps(&loader);
        assert_eq!(call_gpi(&loader, 460, &[hps]), 0, "LINEWIDTH_DEFAULT");
        assert_eq!(call_gpi(&loader, 531, &[hps, LINEWIDTH_THICK]), GPI_OK);
        assert_eq!(call_gpi(&loader, 460, &[hps]), LINEWIDTH_THICK);
        assert_eq!(call_gpi(&loader, 531, &[hps, fx(-1)]), GPI_ERROR, "negative width");

        move_to(&loader, hps, (10, 20));
        write_point(&loader, PPT, (60, 20));
        assert_eq!(call_gpi(&loader, 398, &[hps, PPT]), GPI_OK);
        let rows: Vec<i32> = (15..26).filter(|&y| rgb(&surface, 30, y) == Some(RED)).collect();
        assert_eq!(rows.len(), 2, "a thick line is two pels wide: {rows:?}");

        call_gpi(&loader, 531, &[hps, fx(5)]);
        move_to(&loader, hps, (100, 40));
        call_gpi(&loader, 393, &[hps, DRO_OUTLINE, fx(20)]);
        let cols: Vec<i32> = (110..131).filter(|&x| rgb(&surface, x, 40) == Some(RED)).collect();
        assert_eq!(cols, (118..=122).collect::<Vec<_>>(), "a 5-pel arc outline centred on the curve");

        // A dashed box outline at normal width.
        call_gpi(&loader, 531, &[hps, 0]);
        call_gpi(&loader, 530, &[hps, LINETYPE_SHORTDASH]);
        move_to(&loader, hps, (10, 60));
        write_point(&loader, PPT, (60, 90));
        call_gpi(&loader, 356, &[hps, DRO_OUTLINE, PPT, 0, 0]);
        let dashes: Vec<bool> = (10..26).map(|x| rgb(&surface, x, 60) == Some(RED)).collect();
        assert!(dashes.contains(&true) && dashes.contains(&false), "dashed: {dashes:?}");

        assert_eq!(call_gpi(&loader, 461, &[hps]), 0, "geometric width");
        assert_eq!(call_gpi(&loader, 532, &[hps, 12]), GPI_OK);
        assert_eq!(call_gpi(&loader, 461, &[hps]), 12);
        assert_eq!(call_gpi(&loader, 532, &[hps, -3i32 as u32]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 460, &[0xBAD]), -1i32 as u32, "LINEWIDTH_ERROR");
    }

    /// GpiSetMix changes how drawing combines with the pels already there;
    /// GpiQueryMix / GpiQueryBackMix report the modes and invalid modes are
    /// rejected.
    #[test]
    fn test_gpi_mix_modes_combine_with_the_destination() {
        use super::super::constants::{BM_LEAVEALONE, BM_SRCTRANSPARENT, FM_INVERT, FM_OVERPAINT, FM_XOR};
        let loader = Loader::new_mock();
        let (hwnd, hps, surface) = window_ps(&loader);
        assert_eq!(call_gpi(&loader, 467, &[hps]), FM_OVERPAINT, "default foreground mix");
        assert_eq!(call_gpi(&loader, 425, &[hps]), BM_LEAVEALONE, "default background mix");

        let ppt: u32 = 0x4000;
        let pel = |x, y| surface.lock().unwrap().pel(x, y).unwrap();
        let fill = |(x1, y1), (x2, y2)| {
            write_point(&loader, ppt, (x1, y1));
            call_gpi(&loader, 404, &[hps, ppt]);
            write_point(&loader, ppt, (x2, y2));
            call_gpi(&loader, 356, &[hps, DRO_FILL, ppt, 0, 0]);
        };
        call_gpi(&loader, 517, &[hps, 0x00F0_0F0F]);
        fill((0, 0), (9, 9));
        assert_eq!(pel(3, 3), 0x00F0_0F0F);

        assert_eq!(call_gpi(&loader, 537, &[hps, FM_XOR]), GPI_OK);
        assert_eq!(call_gpi(&loader, 467, &[hps]), FM_XOR);
        call_gpi(&loader, 517, &[hps, 0x00FF_FFFF]);
        fill((0, 0), (4, 9));
        assert_eq!(pel(3, 3), 0x000F_F0F0, "XOR with white inverts");
        assert_eq!(pel(7, 3), 0x00F0_0F0F, "outside the box unchanged");
        fill((0, 0), (4, 9));
        assert_eq!(pel(3, 3), 0x00F0_0F0F, "XOR twice restores");

        call_gpi(&loader, 537, &[hps, FM_INVERT]);
        write_point(&loader, ppt, (7, 3));
        call_gpi(&loader, 544, &[hps, ppt]);
        assert_eq!(pel(7, 3), 0x000F_F0F0, "FM_INVERT ignores the colour");

        // The mix is part of what is drawn.
        let ops = recorded(&surface);
        assert!(matches!(ops.last(), Some(DrawOp::Pel { x: 7, y: 3, mix: Mix::Invert, .. })), "{ops:?}");

        assert_eq!(call_gpi(&loader, 537, &[hps, 3]), GPI_ERROR, "3 is not a mix mode");
        assert_eq!(call_gpi(&loader, 537, &[hps, 18]), GPI_ERROR, "background-only mode");
        assert_eq!(call_gpi(&loader, 467, &[hps]), FM_INVERT, "rejected modes leave it unchanged");
        assert_eq!(call_gpi(&loader, 505, &[hps, BM_SRCTRANSPARENT]), GPI_OK);
        assert_eq!(call_gpi(&loader, 425, &[hps]), BM_SRCTRANSPARENT);
        assert_eq!(call_gpi(&loader, 505, &[hps, 20]), GPI_ERROR);
        assert_eq!(call_gpi(&loader, 537, &[0xBAD, FM_XOR]), GPI_ERROR, "unknown HPS");

        // Drawing marks the frame dirty for the compositor.
        use super::super::mutex_ext::MutexExt;
        assert!(loader.shared.window_mgr.lock_or_recover().dirty.contains(&hwnd));
    }

    /// GpiBox outlines and fills; GpiErase clears the window.
    #[test]
    fn test_gpi_box_outline_and_erase() {
        use crate::gui::surface::SURFACE_BLANK;
        let loader = Loader::new_mock();
        let (_, hps, surface) = window_ps(&loader);
        let ppt: u32 = 0x4000;
        write_point(&loader, ppt, (10, 10));
        call_gpi(&loader, 404, &[hps, ppt]);
        write_point(&loader, ppt, (20, 20));
        assert_eq!(call_gpi(&loader, 356, &[hps, DRO_OUTLINEFILL, ppt, 0, 0]), GPI_OK);
        let ops = recorded(&surface);
        assert_eq!(ops.len(), 2, "fill, then outline: {ops:?}");
        assert!(matches!(ops[0], DrawOp::Box { x1: 10, y1: 10, x2: 20, y2: 20, fill: true, .. }));
        assert!(matches!(ops[1], DrawOp::Box { fill: false, .. }));
        call_gpi(&loader, 356, &[hps, DRO_OUTLINE, ppt, 0, 0]);
        assert!(matches!(recorded(&surface)[..], [DrawOp::Box { fill: false, .. }]));

        assert_eq!(call_gpi(&loader, 389, &[hps]), GPI_OK); // GpiErase
        assert!(surface.lock().unwrap().buffer.iter().all(|&p| p == SURFACE_BLANK));
    }

    /// A presentation space without a window draws nothing but still tracks
    /// its current position.
    #[test]
    fn test_gpi_without_a_window_only_moves_the_position() {
        use super::super::mutex_ext::MutexExt;
        let loader = Loader::new_mock();
        let hps = loader.shared.window_mgr.lock_or_recover().create_ps(0);
        let ppt: u32 = 0x4000;
        write_point(&loader, ppt, (7, 9));
        assert_eq!(call_gpi(&loader, 398, &[hps, ppt]), GPI_OK);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.ps_map[&hps].current_pos, (7, 9));
        assert!(wm.surfaces.is_empty());
    }

    /// Push `args` as a cdecl argument list and call PMGPI `ordinal`.
    fn call_gpi(loader: &Loader, ordinal: u32, args: &[u32]) -> u32 {
        use super::super::vm_backend::mock::MockVcpu;
        let mut vcpu = MockVcpu::new();
        let esp: u32 = 0x1000;
        vcpu.regs.rsp = esp as u64;
        for (i, &a) in args.iter().enumerate() {
            loader.guest_write::<u32>(esp + 4 + i as u32 * 4, a).unwrap();
        }
        match loader.handle_pmgpi_call(&mut vcpu, 0, ordinal) {
            super::ApiResult::Normal(v) => v,
            _ => panic!("unexpected ApiResult"),
        }
    }

    fn write_bytes(loader: &Loader, addr: u32, bytes: &[u8]) {
        for (i, &b) in bytes.iter().enumerate() {
            loader.guest_write::<u8>(addr + i as u32, b).unwrap();
        }
    }

    /// GpiCreateLogFont maps the FATTRS face/style/size onto an IBM Plex font;
    /// GpiSetCharSet selects it; text output, the current-position advance,
    /// GpiQueryTextBox and GpiQueryFontMetrics then all use that font.
    #[test]
    fn test_gpi_log_font_selects_plex_face_for_drawing_and_metrics() {
        use super::super::mutex_ext::MutexExt;
        use crate::gui::font::{self, FontFamily, FontSpec};

        let loader = Loader::new_mock();
        let (_, hps, surface) = window_ps(&loader);

        // FATTRS: bold "Courier" with a 24-px maximum baseline extent.
        let pfat: u32 = 0x4000;
        write_bytes(&loader, pfat, &[0u8; 56]);
        loader.guest_write::<u16>(pfat + super::FATTRS_OFF_SELECTION, super::FATTR_SEL_BOLD).unwrap();
        write_bytes(&loader, pfat + super::FATTRS_OFF_FACENAME, b"Courier\0");
        loader.guest_write::<i32>(pfat + super::FATTRS_OFF_MAXBASELINEEXT, 24).unwrap();
        use crate::gui::font::CjkRegion;
        // Text drawn under CP936 pins the Simplified Chinese face.
        loader.shared.active_codepage.store(936, std::sync::atomic::Ordering::Relaxed);
        let selected = FontSpec { family: FontFamily::Mono, bold: true, italic: false, px: 24,
                                  cjk: CjkRegion::Auto };
        let expect = FontSpec { cjk: CjkRegion::SimplifiedChinese, ..selected };

        assert_eq!(call_gpi(&loader, 368, &[hps, 0, 7, pfat]), super::FONT_MATCH);
        assert_eq!(call_gpi(&loader, 513, &[hps, 7]), 1); // GpiSetCharSet(lcid 7)

        // GpiCharStringAt(hps, &pt, 5, "Hello")
        let (ppt, ptext): (u32, u32) = (0x4100, 0x4200);
        loader.guest_write::<i32>(ppt, 10).unwrap();
        loader.guest_write::<i32>(ppt.wrapping_add(4), 50).unwrap();
        write_bytes(&loader, ptext, b"Hello");
        call_gpi(&loader, 359, &[hps, ppt, 5, ptext]);
        let drawn: Vec<_> = recorded(&surface).into_iter().filter_map(|op| match op {
            DrawOp::TextFont { x, y, text, font, .. } => Some((x, y, text, font)),
            _ => None,
        }).collect();
        assert_eq!(drawn, [(10, 50, "Hello".to_string(), expect)]);
        let width = font::text_width("Hello", expect);
        {
            let wm = loader.shared.window_mgr.lock_or_recover();
            assert_eq!(wm.ps_map[&hps].current_pos, (10 + width, 50), "advance uses the font's width");
        }

        // GpiQueryTextBox reports the same width and the font's ascent/descent.
        let aptl: u32 = 0x4300;
        call_gpi(&loader, 489, &[hps, 5, ptext, 5, aptl]);
        let m = font::metrics(expect);
        let pt = |i: u32| (loader.guest_read::<i32>(aptl + i * 8).unwrap(),
                           loader.guest_read::<i32>(aptl + i * 8 + 4).unwrap());
        assert_eq!(pt(0), (0, m.ascent));
        assert_eq!(pt(1), (0, -m.descent));
        assert_eq!(pt(2), (width, m.ascent), "TXTBOX_TOPRIGHT is index 2 (pmgpi.h)");
        assert_eq!(pt(3), (width, -m.descent), "TXTBOX_BOTTOMRIGHT is index 3");
        assert_eq!(pt(4), (width, 0));

        // GpiQueryFontMetrics describes the selected face.
        let pfm: u32 = 0x4400;
        call_gpi(&loader, 453, &[hps, super::FM_SIZE, pfm]);
        assert_eq!(loader.guest_read::<i32>(pfm + super::FM_OFF_MAXBASELINEEXT).unwrap(), 24);
        assert_eq!(loader.guest_read::<i32>(pfm + super::FM_OFF_MAXASCENDER).unwrap(), m.ascent);
        assert_eq!(loader.guest_read::<i32>(pfm + super::FM_OFF_AVECHWIDTH).unwrap(), m.avg_char_width);
        let name: Vec<u8> = (0..13).map(|i| loader.guest_read::<u8>(pfm + super::FM_OFF_FACENAME + i).unwrap()).collect();
        assert_eq!(&name, b"IBM Plex Mono");

        // The font's lines are drawn with its text, two more operations, and
        // once each when the call asks for them too.
        loader.guest_write::<u16>(pfat + super::FATTRS_OFF_SELECTION, super::FATTR_SEL_LINES).unwrap();
        assert_eq!(call_gpi(&loader, 368, &[hps, 0, 8, pfat]), super::FONT_MATCH);
        assert_eq!(call_gpi(&loader, 513, &[hps, 8]), 1);
        recorded(&surface);
        call_gpi(&loader, 359, &[hps, ppt, 5, ptext]);
        let ops = recorded(&surface);
        assert!(matches!(&ops[..], [DrawOp::TextFont { .. }, DrawOp::Shape { .. }, DrawOp::Shape { .. }]), "{ops:?}");
        use super::super::pm_text::{CHS_STRIKEOUT, CHS_UNDERSCORE};
        call_gpi(&loader, 581, &[hps, ppt, 0, CHS_UNDERSCORE | CHS_STRIKEOUT, 5, ptext, 0]);
        assert_eq!(recorded(&surface).len(), 3);
        call_gpi(&loader, 453, &[hps, super::FM_SIZE, pfm]);
        assert_eq!(loader.guest_read::<u16>(pfm + super::FM_OFF_SELECTION).unwrap(), super::FATTR_SEL_LINES);
        call_gpi(&loader, 513, &[hps, 7]);

        // GpiDeleteSetId drops the logical font and falls back to the system font.
        assert_eq!(call_gpi(&loader, 378, &[hps, 7]), 1);
        let wm = loader.shared.window_mgr.lock_or_recover();
        assert_eq!(wm.ps_map[&hps].current_font(), FontSpec::system());
    }

    /// GpiQueryCharBox: the box GpiSetCharBox set, its fraction kept;
    /// before that, the current font's lEmInc × lEmHeight; FALSE for no PS.
    #[test]
    fn gpi_query_char_box_gives_the_box_set() {
        let loader = Loader::new_mock();
        let (_, hps, _) = window_ps(&loader);
        let out: u32 = 0x3000;
        let read = |l: &Loader| (l.guest_read::<i32>(out).unwrap(), l.guest_read::<i32>(out + 4).unwrap());
        assert_eq!(call_gpi(&loader, 430, &[hps, out]), 1);
        let m = crate::gui::font::metrics(crate::gui::font::FontSpec::system());
        assert_eq!(read(&loader), (m.max_char_width << 16, m.line_height << 16), "the font's em box");
        loader.guest_write::<i32>(0x3100, (12 << 16) | 0x8000).unwrap();
        loader.guest_write::<i32>(0x3104, 20 << 16).unwrap();
        assert_eq!(call_gpi(&loader, 510, &[hps, 0x3100]), 1);
        assert_eq!(call_gpi(&loader, 430, &[hps, out]), 1);
        assert_eq!(read(&loader), ((12 << 16) | 0x8000, 20 << 16), "as set, 12.5 by 20");
        assert_eq!(call_gpi(&loader, 430, &[0xDEAD, out]), 0, "no PS");
    }

    /// A GpiSetCharBox character box resizes the current font.
    #[test]
    fn test_char_box_sets_font_size() {
        use super::super::pm_types::WindowManager;
        use crate::gui::font::FontSpec;
        let mut wm = WindowManager::new();
        let hwnd = wm.create_window("Test".to_string(), 0, 0);
        let hps = wm.create_ps(hwnd);
        let ps = wm.ps_map.get_mut(&hps).unwrap();
        assert_eq!(ps.current_font(), FontSpec::system());
        ps.char_box = (0, 32);
        assert_eq!(ps.current_font(), FontSpec { px: 32, ..FontSpec::system() });
    }

    /// Every `ordinal => { // ApiName(` arm in a PM sub-dispatcher must use the
    /// ordinal the Open Watcom import libraries assign to that API
    /// (`doc/os2_ordinals.md`). A wrong ordinal compiles and passes handler
    /// tests that call it by number, yet no real application ever reaches it.
    fn assert_arms_match_ordinal_table(source: &str, prefix: &str, not_exported: &[&str]) {
        let table = include_str!("../../doc/os2_ordinals.md");
        let mut doc: std::collections::HashMap<&str, u32> = std::collections::HashMap::new();
        for line in table.lines() {
            let cols: Vec<&str> = line.split('|').map(str::trim).collect();
            if cols.len() >= 3 && cols[2].starts_with(prefix)
                && let Ok(ord) = cols[1].parse::<u32>()
            {
                doc.entry(cols[2]).or_insert(ord);
            }
        }
        assert!(doc.len() > 50, "ordinal table for {prefix}* not found");

        let lines: Vec<&str> = source.lines().collect();
        let mut checked = 0;
        for pair in lines.windows(2) {
            let Some(ord) = pair[0].trim().strip_suffix(" => {").and_then(|o| o.parse::<u32>().ok())
                else { continue };
            let Some(rest) = pair[1].trim().strip_prefix("// ") else { continue };
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            if !name.starts_with(prefix) || not_exported.contains(&name.as_str()) { continue; }
            assert_eq!(doc.get(name.as_str()).copied(), Some(ord),
                       "{name} is dispatched at ordinal {ord}");
            checked += 1;
        }
        assert!(checked >= 25, "only {checked} {prefix}* arms were recognised");
    }

    /// Code review 2026-12-04: GpiCreateLogColorTable let a program add
    /// 4096 new indices per call without end, and every GpiSavePS level
    /// copied the table. The table now holds at most MAX_LOG_COLOR_ENTRIES
    /// entries; a call past that fails and changes nothing.
    #[test]
    fn test_gpi_log_color_table_is_bounded_in_all() {
        use super::super::pm_region::testing::{gpi, last_error, setup};
        use super::super::constants::*;
        use super::super::mutex_ext::MutexExt;
        const CREATE_LOG_COLOR_TABLE: u32 = 592;
        const TABLE: u32 = 0x8000;
        let (loader, _, hps) = setup();
        for i in 0..MAX_LOG_COLOR_ENTRIES {
            loader.guest_write::<u32>(TABLE + 4 * i, 0x0010_2030).unwrap();
        }
        let n = MAX_LOG_COLOR_ENTRIES;
        assert_eq!(gpi(&loader, CREATE_LOG_COLOR_TABLE, &[hps, 0, LCOLF_CONSECRGB, 0, n, TABLE]), GPI_OK);
        // Reloading the same indices is fine; new ones past the bound are not.
        assert_eq!(gpi(&loader, CREATE_LOG_COLOR_TABLE, &[hps, 0, LCOLF_CONSECRGB, 0, n, TABLE]), GPI_OK);
        assert_eq!(gpi(&loader, CREATE_LOG_COLOR_TABLE, &[hps, 0, LCOLF_CONSECRGB, n, 1, TABLE]), GPI_ERROR);
        assert_eq!(last_error(&loader), PMERR_INSUFFICIENT_MEMORY);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().ps_map[&hps].color_table.len(), n as usize);
        // LCOL_RESET starts the table over, so a full new one fits.
        assert_eq!(gpi(&loader, CREATE_LOG_COLOR_TABLE, &[hps, LCOL_RESET, LCOLF_CONSECRGB, n, n, TABLE]), GPI_OK);
    }

    /// Code review 2026-12-04: GpiCreateLogFont accepted any local
    /// identifier, so a program could grow the logical-font table without
    /// bound. Only 1–254 are accepted now (PMERR_INV_SETID).
    #[test]
    fn test_gpi_create_log_font_takes_lcids_1_to_254() {
        use super::super::pm_region::testing::{gpi, last_error, setup};
        use super::super::constants::*;
        use super::super::mutex_ext::MutexExt;
        const CREATE_LOG_FONT: u32 = 368;
        let (loader, _, hps) = setup();
        for lcid in [0, 255, 0x1000, u32::MAX] {
            assert_eq!(gpi(&loader, CREATE_LOG_FONT, &[hps, 0, lcid, 0]), GPI_ERROR, "lcid {lcid}");
            assert_eq!(last_error(&loader), PMERR_INV_SETID);
        }
        assert_eq!(gpi(&loader, CREATE_LOG_FONT, &[hps, 0, 1, 0]), super::FONT_DEFAULT);
        assert_eq!(gpi(&loader, CREATE_LOG_FONT, &[hps, 0, 254, 0]), super::FONT_DEFAULT);
        assert_eq!(loader.shared.window_mgr.lock_or_recover().ps_map[&hps].log_fonts.len(), 2);
    }

    #[test]
    fn test_pmgpi_dispatch_ordinals_match_ordinal_table() {
        let sources = [include_str!("pm_gpi.rs"), include_str!("pm_region.rs"), include_str!("pm_area.rs"),
                       include_str!("pm_text.rs"),
                       include_str!("pmspl.rs"), include_str!("pm_coords.rs"),
                       include_str!("pm_psstate.rs"), include_str!("pm_palette.rs"), include_str!("pm_segment.rs")].concat();
        assert_arms_match_ordinal_table(&sources, "Gpi", &[]);
    }

    /// ADR-0191 rule 6, enforced: every GPI call given a presentation
    /// space that does not exist fails and records an error
    /// (`WinGetLastError`). Calls that take no presentation space first
    /// are left out by name; a failure without an error is listed.
    #[test]
    fn every_gpi_call_on_a_missing_ps_records_an_error() {
        const BAD_HPS: u32 = 0xDEAD_0001;
        let other_first = super::first_arg_is_not_hps;
        let loader = Loader::new_mock();
        let mut silent = Vec::new();
        for &(name, ordinal) in super::super::descriptors::pm_dispatched("PMGPI").expect("the PMGPI table") {
            if other_first(name) { continue; }
            loader.shared.pm_errors.take(0);
            let _ = call_gpi(&loader, ordinal, &[BAD_HPS, 0x1_0000, 0x1_0000, 0x1_0000, 0x1_0000, 0x1_0000, 0x1_0000, 0x1_0000]);
            if loader.shared.pm_errors.take(0) == 0 { silent.push(name); }
        }
        assert!(silent.is_empty(), "GPI calls that fail on a missing PS without an error: {silent:?}");
    }

    /// Code review 2026-12-12: the list of calls taking no PS first was
    /// kept by hand, missed the palette calls (whose successes then left
    /// `PMERR_INV_HPS` behind) and held calls that do take one. It is held
    /// to `os2/pm.h`'s prototypes of the dispatched calls.
    #[test]
    fn gpi_calls_taking_no_ps_first_match_the_header() {
        let header = include_str!("../../sdk/include/os2/pm.h");
        let first_param = |name: &str| -> Option<&str> {
            let at = header.find(&format!("APIENTRY {name}("))? + "APIENTRY ".len() + name.len() + 1;
            header[at..].split([' ', ',', ')']).next()
        };
        let mut wrong = Vec::new();
        for &(name, _) in super::super::descriptors::pm_dispatched("PMGPI").expect("the PMGPI table") {
            if !name.starts_with("Gpi") { continue; }
            match first_param(name) {
                Some(t) if (t != "HPS") != super::FIRST_ARG_NOT_HPS.contains(&name) => wrong.push((name, t)),
                _ => {}
            }
        }
        assert!(wrong.is_empty(), "first parameters the list gets wrong: {wrong:?}");
    }

    /// Code review 2026-12-12: a call that succeeded left `PMERR_INV_HPS`
    /// behind (`GpiDestroyPS`, whose PS is gone after it; the palette
    /// calls); and a missing PS is still told when an earlier error was
    /// left unread.
    #[test]
    fn a_gpi_call_that_succeeds_records_no_error() {
        use super::super::mutex_ext::MutexExt;
        let ordinal = |n: &str| super::super::descriptors::pm_dispatched("PMGPI").expect("the PMGPI table")
            .iter().find(|&&(name, _)| name == n).map(|&(_, o)| o).expect(n);
        let loader = Loader::new_mock();
        let hps = loader.shared.window_mgr.lock_or_recover().create_ps(0);
        loader.shared.pm_errors.take(0);
        assert_eq!(call_gpi(&loader, ordinal("GpiDestroyPS"), &[hps]), 1);
        assert_eq!(loader.shared.pm_errors.take(0), 0, "GpiDestroyPS");
        let table: u32 = 0x4000;
        loader.guest_write::<u32>(table, 0x00FF_0000).unwrap();
        // LCOLF_CONSECRGB = 2, one entry.
        let hpal = call_gpi(&loader, ordinal("GpiCreatePalette"), &[1, 0, 2, 1, table]);
        assert_ne!(hpal, 0);
        assert_eq!(loader.shared.pm_errors.take(0), 0, "GpiCreatePalette");
        assert_eq!(call_gpi(&loader, ordinal("GpiDeletePalette"), &[hpal]), 1);
        assert_eq!(loader.shared.pm_errors.take(0), 0, "GpiDeletePalette");

        loader.shared.pm_errors.set(0, 0x1234);
        assert_eq!(call_gpi(&loader, ordinal("GpiDestroyPS"), &[0xDEAD_0001]), 0);
        assert_eq!(loader.shared.pm_errors.take(0) & 0xFFFF, super::PMERR_INV_HPS, "not the earlier error");
    }

    #[test]
    fn test_pmwin_dispatch_ordinals_match_ordinal_table() {
        let source = [include_str!("pm_win.rs"), include_str!("pm_winutil.rs")].concat();
        assert_arms_match_ordinal_table(&source, "Win", &[]);
    }
}

/// The fonts `GpiQueryFonts` reports for face name `name` (all with
/// `None`), each with its `lMatch`: IBM Plex's three families, then the
/// host's (ADR-0205), each family once, at the system size. A name of an
/// OS/2 face Warpine draws with IBM Plex ("Helv") reports that family.
fn query_fonts(name: Option<&str>) -> Vec<(FontSpec, i32)> {
    // IBM Plex's families once each; a host family once per style it has
    // faces of (round nine D1), each with its own name (`listed_facename`).
    let all: Vec<FontSpec> = FontFamily::all().into_iter().flat_map(|family| {
        let styles = match family {
            FontFamily::Host(i) => crate::gui::host_fonts::index().styles(usize::from(i)),
            _ => Vec::new(),
        };
        let styles = if styles.is_empty() { vec![(false, false)] } else { styles };
        styles.into_iter().map(move |(bold, italic)| FontSpec { family, bold, italic, ..FontSpec::system() })
    }).collect();
    let numbered = |specs: Vec<FontSpec>| specs.into_iter().map(|s| {
        let i = all.iter().position(|a| a.family == s.family && a.bold == s.bold && a.italic == s.italic)
            .or_else(|| all.iter().position(|a| a.family == s.family)).unwrap_or(0);
        (s, i32::try_from(i + 1).unwrap_or(i32::MAX))
    }).collect();
    match name.map(str::trim) {
        None => numbered(all.clone()),
        Some("") => Vec::new(),
        Some(n) => {
            let spec = FontSpec::from_facename(n, false, false, 0);
            let host = matches!(spec.family, FontFamily::Host(_));
            // A host face by its family's name, or by a listed face's.
            let named = host && all.iter().any(|a| a.family == spec.family && a.bold == spec.bold && a.italic == spec.italic
                                                && listed_facename(*a).eq_ignore_ascii_case(n))
                || spec.family.name().eq_ignore_ascii_case(n) || !host && known_plex_name(n);
            let style = if host { (spec.bold, spec.italic) } else { (false, false) };
            if named {
                numbered(vec![FontSpec { family: spec.family, bold: style.0, italic: style.1, ..FontSpec::system() }])
            } else { Vec::new() }
        }
    }
}

/// The face name `GpiQueryFonts` lists for `spec`: a host family's with
/// its style after (" Bold", " Italic", " Bold Italic"), when that fits in
/// FONTMETRICS' 32 bytes, as the family names its faces (Warpine's own,
/// unverified); its family's name otherwise and for IBM Plex.
fn listed_facename(spec: FontSpec) -> String {
    let name = spec.family.name();
    let style = match (spec.bold, spec.italic) {
        (false, false) => "", (false, true) => " Italic", (true, false) => " Bold", (true, true) => " Bold Italic",
    };
    if !matches!(spec.family, FontFamily::Host(_)) || style.is_empty() || name.len() + style.len() >= FACESIZE {
        return name;
    }
    format!("{name}{style}")
}

/// Whether `name` is one Warpine draws with IBM Plex on purpose (an OS/2
/// face or its family's own name), not a name it only falls back for.
fn known_plex_name(name: &str) -> bool {
    font::is_plex_name(name)
}

#[cfg(test)]
mod query_fonts_tests {
    use super::*;

    /// `GpiQueryFonts`' list (ADR-0205; unit tests see no host fonts):
    /// every family once, numbered from 1, a name choosing its family.
    #[test]
    fn fonts_are_listed_and_chosen_by_name() {
        let all = query_fonts(None);
        assert_eq!(all.iter().map(|(s, m)| (s.family, *m)).collect::<Vec<_>>(),
                   [(FontFamily::Mono, 1), (FontFamily::Sans, 2), (FontFamily::Serif, 3)]);
        let helv = query_fonts(Some("Helv"));
        assert_eq!(helv.iter().map(|(s, m)| (s.family, *m)).collect::<Vec<_>>(), [(FontFamily::Sans, 2)]);
        assert_eq!(query_fonts(Some("ibm plex serif"))[0].0.family, FontFamily::Serif);
        assert!(query_fonts(Some("No Such Face")).is_empty(), "a name Warpine only falls back for");
        assert!(query_fonts(Some("")).is_empty());
    }
}
