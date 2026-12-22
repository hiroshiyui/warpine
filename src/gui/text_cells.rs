// SPDX-License-Identifier: GPL-3.0-or-later

//! The cells of a text screen as pels: snapshots of the VIO buffer
//! ([`VgaTextBuffer`]), the GNU Unifont glyphs and IBM Plex Mono's outlines
//! they are drawn with, box drawing, the cursor. The VIO window
//! (`vio_window.rs`) draws with them.

use crate::loader::{MutexExt, SharedState};

// Generated at build time from vendor/unifont/unifont.hex.
// Sorted (Unicode codepoint, 8×16 glyph) pairs for all half-width entries.
include!(concat!(env!("OUT_DIR"), "/font_unifont_sbcs.rs"));

// Generated at build time from vendor/unifont/unifont.hex.
// Exposes `get_glyph_dbcs(ch: char) -> [u8; 32]` for all 16×16 wide entries.
include!(concat!(env!("OUT_DIR"), "/font_unifont_wide.rs"));

// ── CGA 16-colour palette (ARGB8888 = 0xFF_RR_GG_BB) ───────────────────────

/// Standard CGA/EGA 16-colour palette indexed by a 4-bit colour nibble.
///
/// Index = attribute nibble (bits 3:0 for foreground, bits 7:4 for background).
pub const CGA_PALETTE: [u32; 16] = [
    0xFF_00_00_00, // 0  Black
    0xFF_00_00_AA, // 1  Blue
    0xFF_00_AA_00, // 2  Green
    0xFF_00_AA_AA, // 3  Cyan
    0xFF_AA_00_00, // 4  Red
    0xFF_AA_00_AA, // 5  Magenta
    0xFF_AA_55_00, // 6  Brown
    0xFF_AA_AA_AA, // 7  Light Gray
    0xFF_55_55_55, // 8  Dark Gray
    0xFF_55_55_FF, // 9  Bright Blue
    0xFF_55_FF_55, // 10 Bright Green
    0xFF_55_FF_FF, // 11 Bright Cyan
    0xFF_FF_55_55, // 12 Bright Red
    0xFF_FF_55_FF, // 13 Bright Magenta
    0xFF_FF_FF_55, // 14 Yellow
    0xFF_FF_FF_FF, // 15 White
];

/// The colour of an EGA palette register value (`rgbRGB`: bits 0–2 the
/// primary blue, green, red at 2/3 intensity, bits 3–5 the secondary ones
/// at 1/3), as `VioSetState`'s `VIOPALSTATE` gives it. The default
/// registers give [`CGA_PALETTE`].
pub fn ega_color(value: u16) -> u32 {
    let level = |primary: u16, secondary: u16| {
        (if value & primary != 0 { 0xAA } else { 0 }) + (if value & secondary != 0 { 0x55 } else { 0 })
    };
    0xFF00_0000 | (level(4, 32) << 16) | (level(2, 16) << 8) | level(1, 8)
}

// ── GNU Unifont 8×16 glyph lookup ────────────────────────────────────────────

/// Return the 8×16 glyph bitmap for a Unicode character from GNU Unifont 17.
///
/// Rows 0-15 from top to bottom; bit 7 of each byte is the leftmost pixel.
/// Uses binary search on the pre-sorted `UNIFONT_SBCS` table generated at
/// build time from `vendor/unifont/unifont.hex`.  Characters not present in
/// Unifont (e.g. Private Use Area codepoints U+E000–U+F8FF) return a blank
/// glyph `[0u8; 16]`.
pub fn get_glyph_for_char(ch: char) -> [u8; 16] {
    let cp = ch as u32;
    match UNIFONT_SBCS.binary_search_by_key(&cp, |&(c, _)| c) {
        Ok(idx) => UNIFONT_SBCS[idx].1,
        Err(_) => [0u8; 16],
    }
}

/// The 16 × 16 glyph a DBCS character draws across its two cells: Unifont's
/// wide glyph, else its 8 × 16 one centred (Unifont draws many DBCS symbols,
/// Greek and Cyrillic letters only narrow: `○ → × °` …), else blank.
pub fn dbcs_cell_glyph(ch: char) -> [u8; 32] {
    let wide = get_glyph_dbcs(ch);
    if wide.iter().any(|&b| b != 0) { return wide; }
    let narrow = get_glyph_for_char(ch);
    let mut glyph = [0u8; 32];
    for (row, &bits) in narrow.iter().enumerate() {
        glyph[2 * row] = bits >> 4;
        glyph[2 * row + 1] = bits << 4;
    }
    glyph
}

// ── DBCS cell classification ─────────────────────────────────────────────────

/// Per-cell classification for the DBCS annotation pass.
///
/// In OS/2 VIO text mode a DBCS character occupies two consecutive cells:
/// the first cell is `DbcsLead` and the second is `DbcsTail`.  All cells in
/// SBCS codepages (and any cell that is not part of a DBCS pair) are `Sbcs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellKind {
    Sbcs,
    DbcsLead,
    DbcsTail,
}

/// Classify every cell in a VGA text buffer as SBCS, DBCS-lead, or DBCS-tail.
///
/// Performs a single left-to-right scan per row using the lead-byte tables
/// from [`crate::loader::locale::dbcs_lead_ranges`].  A lead byte followed
/// by any trail byte within the same row produces a `(DbcsLead, DbcsTail)`
/// pair; an unpaired lead byte at the end of a row is treated as `Sbcs`.
/// For SBCS codepages the function returns all-`Sbcs` in O(1).
///
/// Returns a `Vec<CellKind>` of the same length as `raw_bytes`.
pub fn annotate_dbcs(raw_bytes: &[u8], codepage: u32, cols: u16) -> Vec<CellKind> {
    use crate::loader::locale::is_dbcs_lead_byte;

    let mut kinds = vec![CellKind::Sbcs; raw_bytes.len()];

    // Fast path: SBCS codepages have no lead bytes.
    if crate::loader::locale::dbcs_lead_ranges(codepage).is_empty() {
        return kinds;
    }

    let cols = cols as usize;
    if cols == 0 { return kinds; }

    let mut i = 0;
    while i < raw_bytes.len() {
        let col = i % cols;
        if is_dbcs_lead_byte(raw_bytes[i], codepage) && col + 1 < cols && i + 1 < raw_bytes.len() {
            // Lead byte with a valid trail position in the same row.
            kinds[i]     = CellKind::DbcsLead;
            kinds[i + 1] = CellKind::DbcsTail;
            i += 2;
        } else {
            i += 1;
        }
    }

    kinds
}

/// Classify every cell as single, or the first or second of a character two
/// cells wide: DBCS pairs by their bytes ([`annotate_dbcs`]), or in codepage
/// 1208 (UTF-8, ADR-0184) a wide character followed by its tail cell
/// (`WIDE_TAIL`, `loader/vio_utf8.rs`); an orphaned tail is single.
pub fn annotate_cells(cells: &[(char, u8)], raw_bytes: &[u8], codepage: u32, cols: u16) -> Vec<CellKind> {
    use crate::loader::vio_utf8::{char_cells, WIDE_TAIL};
    if codepage != crate::loader::codepage::CP_UTF8 {
        return annotate_dbcs(raw_bytes, codepage, cols);
    }
    let mut kinds = vec![CellKind::Sbcs; cells.len()];
    let cols = cols as usize;
    if cols == 0 { return kinds; }
    let mut i = 0;
    while i < cells.len() {
        let ch = cells[i].0;
        if ch != WIDE_TAIL && char_cells(ch) == 2 && i % cols + 1 < cols
            && cells.get(i + 1).is_some_and(|c| c.0 == WIDE_TAIL)
        {
            kinds[i] = CellKind::DbcsLead;
            kinds[i + 1] = CellKind::DbcsTail;
            i += 2;
        } else {
            i += 1;
        }
    }
    kinds
}

// ── VgaTextBuffer snapshot ───────────────────────────────────────────────────

/// Snapshot of the VioManager state for a single rendered frame.
#[derive(Clone, PartialEq)]
pub struct VgaTextBuffer {
    pub rows: u16,
    pub cols: u16,
    /// (char, attr) pairs, row-major.  attr: bits 3:0 = fg (with bright), 7:4 = bg.
    pub cells: Vec<(char, u8)>,
    /// Raw guest bytes parallel to `cells`, used by the DBCS annotation pass.
    pub raw_bytes: Vec<u8>,
    /// Per-cell kind produced by `annotate_cells` at snapshot time.
    pub cell_kind: Vec<CellKind>,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    pub cursor_start: u8,
    pub cursor_end: u8,
    /// The program's font for single-byte cells, by byte, `cell_h` rows a
    /// glyph (`VioSetFont`); `None`: the screen's glyph of the cell's
    /// character.
    pub font: Option<std::sync::Arc<[u8]>>,
    /// The height of the screen's cells: 16 (Unifont's), 14 or 8 (the ROM
    /// fonts'), chosen by the text mode (round nine C1).
    pub cell_h: u8,
    /// The font draws ASCII cells only: the screen is in UTF-8, where a
    /// cell's byte is no character of its own above 0x7F.
    pub font_ascii_only: bool,
    /// The 16 attribute colours, from the palette registers (`VioSetState`).
    pub palette: [u32; 16],
    /// Attribute bit 7 blinks the character instead of brightening the
    /// background (`VIOINTENSITY` 0).
    pub blink_mode: bool,
}

impl VgaTextBuffer {
    /// Snapshot the current VioManager state.
    ///
    /// Runs the DBCS annotation pass once per frame so renderers can
    /// distinguish DBCS lead/tail cells from SBCS cells without re-scanning.
    pub fn snapshot(shared: &SharedState) -> Self {
        use crate::loader::codepage::decode_dbcs;
        let vio = shared.console_mgr.lock_or_recover();
        let raw_bytes = vio.raw_bytes.clone();
        let codepage = vio.codepage as u32;
        let cols = vio.cols;
        let mut cells = vio.buffer.clone();
        let cell_kind = annotate_cells(&cells, &raw_bytes, codepage, cols);
        let utf8 = codepage == crate::loader::codepage::CP_UTF8;
        // Fix up DBCS lead cells: VioManager stored U+FFFD for each byte decoded
        // individually.  Now that we know which cells are DbcsLead, decode the
        // correct Unicode codepoint from the raw lead+trail byte pair.
        for (i, kind) in cell_kind.iter().enumerate() {
            if utf8 {
                // An orphaned wide character's tail shows as a blank.
                if *kind == CellKind::Sbcs && cells[i].0 == crate::loader::vio_utf8::WIDE_TAIL { cells[i].0 = ' '; }
                continue;
            }
            if matches!(kind, CellKind::DbcsLead) && i + 1 < raw_bytes.len() {
                let ch = decode_dbcs(raw_bytes[i], raw_bytes[i + 1], codepage);
                cells[i].0 = ch;
            }
        }
        VgaTextBuffer {
            rows: vio.rows,
            cols: vio.cols,
            cells,
            raw_bytes,
            cell_kind,
            cursor_row: vio.cursor_row,
            cursor_col: vio.cursor_col,
            cursor_visible: vio.cursor_visible,
            cursor_start: vio.cursor_start,
            cursor_end: vio.cursor_end,
            font: vio.font.clone(),
            cell_h: vio.cell_h,
            font_ascii_only: utf8,
            palette: vio.vio_state.palette.map(ega_color),
            blink_mode: vio.vio_state.intensity == 0,
        }
    }
}

/// Draw the cells of `buf` — 8 × 16 Unifont glyphs in the CGA colours, 16-pel
/// wide DBCS characters, the cursor XOR-inverted while `blink_on` — into
/// `pixels`, an ARGB buffer `win_w` × `win_h` pels with rows from the top.
#[cfg(test)]
fn render_cells(buf: &VgaTextBuffer, blink_on: bool, pixels: &mut [u32], win_w: usize, win_h: usize) {
    render_cells_sized(buf, blink_on, pixels, win_w, win_h, (GLYPH_W, screen_cell_h(buf)));
}

/// The screen's cell height in `buf`, as a glyph source: 8, 14 or 16.
fn screen_cell_h(buf: &VgaTextBuffer) -> usize {
    match buf.cell_h { 8 => 8, 14 => 14, _ => GLYPH_H }
}

/// `src` (`sw` × `sh` pixels, rows from the top) reduced to `dw` × `dh`
/// (no larger) by averaging the source pixels each destination pixel
/// covers, partly covered ones by their share: the smooth reduction of a
/// VIO window's text drawn at the next whole scale (ADR-0159 step 2b
/// part 4).
#[cfg(test)]
fn reduce_smoothly(src: &[u32], (sw, sh): (usize, usize), (dw, dh): (usize, usize)) -> Vec<u32> {
    reduce_smoothly_rows(src, (sw, sh), (dw, dh), 0..dh)
}

/// Rows `rows` of `src` (`sw` × `sh` pixels, rows from the top) reduced to
/// `dw` × `dh`, each pixel the average of what it covers (as the whole
/// reduction gives them), rows from the top.
pub fn reduce_smoothly_rows(src: &[u32], (sw, sh): (usize, usize), (dw, dh): (usize, usize),
                            rows: std::ops::Range<usize>) -> Vec<u32> {
    let rows = rows.start.min(dh)..rows.end.min(dh);
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw * sh { return vec![0; dw * rows.len()]; }
    // The source spans of destination pixel i out of n: (index, weight) pairs.
    let spans = |n: usize, s: usize| -> Vec<Vec<(usize, f32)>> {
        let step = s as f32 / n as f32;
        (0..n).map(|i| {
            let (a, b) = (i as f32 * step, ((i + 1) as f32 * step).min(s as f32));
            let mut v = Vec::new();
            let mut k = a.floor() as usize;
            while (k as f32) < b && k < s {
                let w = (b.min(k as f32 + 1.0) - a.max(k as f32)).max(0.0);
                if w > 0.0 { v.push((k, w)); }
                k += 1;
            }
            v
        }).collect()
    };
    let (xs, ys) = (spans(dw, sw), spans(dh, sh));
    let channel = |p: u32, c: u32| ((p >> c) & 0xFF) as f32;
    let mut out = vec![0u32; dw * rows.len()];
    for (dy, ys) in ys[rows].iter().enumerate() {
        for (dx, xs) in xs.iter().enumerate() {
            let (mut acc, mut total) = ([0f32; 3], 0f32);
            for &(sy, wy) in ys {
                for &(sx, wx) in xs {
                    let (p, w) = (src[sy * sw + sx], wx * wy);
                    for (k, c) in [16, 8, 0].into_iter().enumerate() { acc[k] += channel(p, c) * w; }
                    total += w;
                }
            }
            let v = |k: usize| ((acc[k] / total.max(f32::EPSILON)).round().clamp(0.0, 255.0)) as u32;
            out[dy * dw + dx] = 0xFF00_0000 | v(0) << 16 | v(1) << 8 | v(2);
        }
    }
    out
}

/// Width and height of a Unifont glyph (a DBCS glyph is twice as wide).
const GLYPH_W: usize = 8;
const GLYPH_H: usize = 16;

/// The source pels `[from, to)` that destination pel `i` of `dst` pels
/// takes from `src` pels: when enlarging, the one under it; when shrinking,
/// every one it covers, so that a thin stroke is not lost (a pel is set if
/// any of them is: Warpine's choice of resampling).
fn source_span(i: usize, src: usize, dst: usize) -> (usize, usize) {
    let from = i * src / dst;
    let to = if dst >= src { from + 1 } else { ((i + 1) * src).div_ceil(dst) };
    (from.min(src - 1), to.clamp(from + 1, src))
}

/// Draw a `src_w` × `src_h` glyph (`bit(x, y)`: whether that pel is set)
/// as a `cw` × `ch` cell at `(x0, y0)` in `fg` on `bg`.
#[allow(clippy::too_many_arguments)]
fn draw_glyph(pixels: &mut [u32], (win_w, win_h): (usize, usize), (x0, y0): (isize, isize),
              (cw, ch): (usize, usize), (src_w, src_h): (usize, usize), bit: impl Fn(usize, usize) -> bool, fg: u32, bg: u32) {
    for y in 0..ch {
        let Ok(py) = usize::try_from(y0 + y as isize) else { continue };
        if py >= win_h { break; }
        let (sy0, sy1) = source_span(y, src_h, ch);
        for x in 0..cw {
            let Ok(px) = usize::try_from(x0 + x as isize) else { continue };
            if px >= win_w { break; }
            let (sx0, sx1) = source_span(x, src_w, cw);
            let set = (sy0..sy1).any(|sy| (sx0..sx1).any(|sx| bit(sx, sy)));
            pixels[py * win_w + px] = if set { fg } else { bg };
        }
    }
}

/// XOR-invert the cursor's scan lines (`start..=end` of the `src_h` of
/// the screen's cell, scaled to `ch`) across `w` pels at `(x0, y0)`: always
/// visible whatever the cell's colours (including black-on-black
/// attr=0x00). An inverted or degenerate shape from the guest draws the
/// usual underline.
#[allow(clippy::too_many_arguments)]
fn invert_cursor(pixels: &mut [u32], (win_w, win_h): (usize, usize), (x0, y0): (isize, isize),
                 w: usize, (ch, src_h): (usize, usize), start: u8, end: u8) {
    let src_h = src_h.max(2);
    let (start, end) = (start as usize, (end as usize).min(src_h - 1));
    let (start, end) = if start <= end { (start, end) } else { (src_h - 2, src_h - 1) };
    let (from, to) = (start * ch / src_h, ((end + 1) * ch).div_ceil(src_h).max(start * ch / src_h + 1));
    let inside = |at: isize, n: usize, lim: usize| (at.max(0) as usize)..((at + n as isize).max(0) as usize).min(lim);
    for py in inside(y0 + from as isize, to.min(ch).saturating_sub(from), win_h) {
        for px in inside(x0, w, win_w) {
            let old = pixels[py * win_w + px];
            pixels[py * win_w + px] = (old ^ 0x00_FF_FF_FF) | 0xFF_00_00_00;
        }
    }
}

/// How a VIO screen's cells are drawn in an outline font at a display
/// scale (ADR-0178): the face's size, its advance, and how far its
/// box-drawing lines reach above and below the baseline (`│`'s span),
/// which is centred on each cell so they join from cell to cell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutlineCells {
    pub spec: super::font::FontSpec,
    pub advance: f32,
    pub above: i32,
    pub below: i32,
}

impl OutlineCells {
    /// IBM Plex Mono Regular sized so its advance fills a cell `cw` pixels
    /// wide (rounded up: a box-drawing line then reaches the next cell;
    /// the glyph is clipped to its cell).
    pub fn plex_mono(cw: f64) -> OutlineCells {
        use super::font::{char_advance, metrics, CjkRegion, FontFamily, FontSpec};
        const PROBE: u16 = 100;
        let probe = FontSpec { family: FontFamily::Mono, bold: false, italic: false, px: PROBE, cjk: CjkRegion::Auto };
        let per_px = (char_advance('M', probe) / f32::from(PROBE)).max(0.1);
        let px = (cw as f32 / per_px).ceil().clamp(4.0, 400.0) as u16;
        let spec = FontSpec { px, ..probe };
        // Where `│` reaches: Plex's box lines span its full line, which sits
        // a little apart from the line box `metrics` gives.
        let (n, base) = (usize::from(px) * 3, i32::from(px) * 2);
        let mut probe_buf = vec![0u32; n * n];
        super::font::draw_text(&mut probe_buf, n, n, 0, base, "\u{2502}", 0xFF_FFFF, spec);
        let lit: Vec<i32> = (0..n).filter(|&y| probe_buf[y * n..(y + 1) * n].iter().any(|&p| p & 0xFF >= 0x80)).map(|y| y as i32).collect();
        let m = metrics(spec);
        let (above, below) = match (lit.first(), lit.last()) {
            (Some(&top), Some(&bottom)) => (base - top, bottom + 1 - base),
            _ => (m.ascent, m.descent),
        };
        OutlineCells { spec, advance: char_advance('M', spec), above, below }
    }
}

/// The arms of a box-drawing character of code page 437 (left, right, up,
/// down; 0 none, 1 single, 2 double), from the Unicode chart of U+2500–
/// U+257F (ADR-0178 addendum).
fn box_arms(ch: char) -> Option<[u8; 4]> {
    Some(match ch {
        '─' => [1, 1, 0, 0], '│' => [0, 0, 1, 1], '┌' => [0, 1, 0, 1], '┐' => [1, 0, 0, 1],
        '└' => [0, 1, 1, 0], '┘' => [1, 0, 1, 0], '├' => [0, 1, 1, 1], '┤' => [1, 0, 1, 1],
        '┬' => [1, 1, 0, 1], '┴' => [1, 1, 1, 0], '┼' => [1, 1, 1, 1],
        '═' => [2, 2, 0, 0], '║' => [0, 0, 2, 2], '╒' => [0, 2, 0, 1], '╓' => [0, 1, 0, 2],
        '╔' => [0, 2, 0, 2], '╕' => [2, 0, 0, 1], '╖' => [1, 0, 0, 2], '╗' => [2, 0, 0, 2],
        '╘' => [0, 2, 1, 0], '╙' => [0, 1, 2, 0], '╚' => [0, 2, 2, 0], '╛' => [2, 0, 1, 0],
        '╜' => [1, 0, 2, 0], '╝' => [2, 0, 2, 0], '╞' => [0, 2, 1, 1], '╟' => [0, 1, 2, 2],
        '╠' => [0, 2, 2, 2], '╡' => [2, 0, 1, 1], '╢' => [1, 0, 2, 2], '╣' => [2, 0, 2, 2],
        '╤' => [2, 2, 0, 1], '╥' => [1, 1, 0, 2], '╦' => [2, 2, 0, 2], '╧' => [2, 2, 1, 0],
        '╨' => [1, 1, 2, 0], '╩' => [2, 2, 2, 0], '╪' => [2, 2, 1, 1], '╫' => [1, 1, 2, 2],
        '╬' => [2, 2, 2, 2],
        _ => return None,
    })
}

/// Draw box-drawing arms `[left, right, up, down]` in a `w` × `h` cell:
/// lines `t` pixels thick (one Unifont pel's height, scaled), a double
/// line two of them `t` apart, meeting as the chart draws them (ADR-0178
/// addendum):
/// - a line of a double arm whose own side's perpendicular arm is double
///   stops on that arm's near line (an inner corner, ╔'s inner lines);
///   otherwise, beside a double perpendicular arm, it runs to its far line
///   (the outer corner); else it meets a single one at its middle;
/// - a single arm runs on through when the arm opposite it is there (─ in
///   ╫, │ in ╪); beside a double arm on both sides it stops on the near
///   line (╟), beside one turning one way it runs to the far line (╓, ╒).
fn draw_box_arms(cell: &mut [u32], (w, h): (usize, usize), [l, r, u, d]: [u8; 4], fg: u32) {
    let (w_, h_) = (w as i32, h as i32);
    let t = ((h as f32 / 16.0).round() as i32).max(1);
    let (cx, cy) = (w_ / 2, h_ / 2);
    let mut fill = |x0: i32, x1: i32, y0: i32, y1: i32| {
        for y in y0.max(0)..y1.min(h_) {
            for x in x0.max(0)..x1.min(w_) { cell[y as usize * w + x as usize] = fg; }
        }
    };
    // A line centred on `p` spans lo(p) .. hi(p).
    let lo = |p: i32| p - t / 2;
    let hi = |p: i32| p - t / 2 + t;
    // How far towards the centre a line of an arm reaches, as an offset
    // from the centre in the arm's direction: -t past the centre's far
    // line, +t to the near line, 0 the middle. `side` is the line's offset
    // (-1, 0, 1, towards `pn`'s side), `pn` / `pf` the perpendicular arms
    // on its side and the other, `opp` the arm opposite.
    let reach = |side: i32, pn: u8, pf: u8, opp: u8| -> i32 {
        if side != 0 {
            if pn == 2 { t } else if pf == 2 { -t } else { 0 }
        } else if opp != 0 || pn.max(pf) < 2 {
            0
        } else if pn != 0 && pf != 0 { t } else { -t }
    };
    for (arm, opp, forward) in [(r, l, true), (l, r, false)] {
        let sides: &[i32] = match arm { 1 => &[0], 2 => &[-1, 1], _ => &[] };
        for &side in sides {
            let (pn, pf) = if side < 0 { (u, d) } else { (d, u) };
            let y = cy + side * t;
            let k = reach(side, pn, pf, opp);
            if forward { fill(lo(cx + k), w_, lo(y), hi(y)); } else { fill(0, hi(cx - k), lo(y), hi(y)); }
        }
    }
    for (arm, opp, forward) in [(d, u, true), (u, d, false)] {
        let sides: &[i32] = match arm { 1 => &[0], 2 => &[-1, 1], _ => &[] };
        for &side in sides {
            let (pn, pf) = if side < 0 { (l, r) } else { (r, l) };
            let x = cx + side * t;
            let k = reach(side, pn, pf, opp);
            if forward { fill(lo(x), hi(x), lo(cy + k), h_); } else { fill(lo(x), hi(x), 0, hi(cy - k)); }
        }
    }
}

/// Draw a block or shade character of code page 437 in a `w` × `h` cell;
/// false for any other character. Shades are the foreground blended over
/// the background by their density.
fn draw_block(cell: &mut [u32], (w, h): (usize, usize), ch: char, fg: u32, bg: u32) -> bool {
    let (x0, x1, y0, y1) = match ch {
        '█' => (0, w, 0, h), '▀' => (0, w, 0, h / 2), '▄' => (0, w, h / 2, h),
        '▌' => (0, w / 2, 0, h), '▐' => (w / 2, w, 0, h),
        '░' | '▒' | '▓' => {
            let a = match ch { '░' => 64, '▒' => 128, _ => 192 };
            let c = super::font::blend(bg, fg, a);
            cell.iter_mut().for_each(|p| *p = c);
            return true;
        }
        _ => return false,
    };
    for y in y0..y1 { cell[y * w + x0..y * w + x1].fill(fg); }
    true
}

/// The screen's rows `rows` drawn into `pixels` (`width` pixels wide) with
/// `font`, each cell in its own rectangle: column `col0 + i` spans pixels
/// `xs[i]..xs[i + 1]`, row `row0 + j` rows `ys[j]..ys[j + 1]` (the cells
/// a display scale's grid gives, ADR-0178). The cursor, blinking and a
/// program's own font (`VioSetFont`, its bitmaps scaled) as in
/// [`render_rows_sized`]; characters the face lacks come from Plex's CJK
/// faces, else Unifont's bitmaps scaled to the cell.
#[allow(clippy::too_many_arguments)]
pub fn render_rows_outline(buf: &VgaTextBuffer, blink_on: bool, pixels: &mut [u32], width: usize,
                           (col0, xs): (usize, &[usize]), (row0, ys): (usize, &[usize]),
                           rows: std::ops::Range<usize>, font: &OutlineCells) {
    use super::font::{draw_text, glyph_shape, GlyphShape};
    let cols = buf.cols as usize;
    let height = pixels.len() / width.max(1);
    let (ncols, nrows) = (xs.len().saturating_sub(1), ys.len().saturating_sub(1));
    let cursor_at = |row: usize, col: usize| buf.cursor_visible && blink_on
        && row as u16 == buf.cursor_row && col as u16 == buf.cursor_col;
    let mut cell_buf: Vec<u32> = Vec::new();
    for row in rows.start.max(row0)..rows.end.min(row0 + nrows).min(buf.rows as usize) {
        let (y0, y1) = (ys[row - row0], ys[row - row0 + 1].min(height));
        if y0 >= y1 { continue; }
        let h = y1 - y0;
        // A wide character whose lead is left of the view draws from there.
        let mut col = col0.saturating_sub(1);
        while col < (col0 + ncols).min(cols) {
            let idx = row * cols + col;
            let (ch, attr) = buf.cells.get(idx).copied().unwrap_or((' ', 0x07));
            let kind = buf.cell_kind.get(idx).copied().unwrap_or(CellKind::Sbcs);
            let span = if kind == CellKind::DbcsLead { 2 } else { 1 };
            // The cell's columns, x0 possibly left of the view (a lead cell
            // before it), x1 at most the view's right edge.
            let edge = |c: usize| -> isize {
                if c < col0 { xs[0] as isize - (col0 - c) as isize * (xs[1] as isize - xs[0] as isize) }
                else { xs[(c - col0).min(ncols)] as isize }
            };
            let (x0, x1) = (edge(col), edge(col + span));
            if col < col0 && kind != CellKind::DbcsLead { col += 1; continue; }
            let bg_index = if buf.blink_mode { (attr >> 4) & 0x07 } else { attr >> 4 };
            let bg = buf.palette[bg_index as usize];
            let fg = if buf.blink_mode && attr & 0x80 != 0 && !blink_on { bg } else { buf.palette[(attr & 0x0F) as usize] };
            let w = (x1 - x0).max(0) as usize;
            if kind != CellKind::DbcsTail && w > 0 {
                cell_buf.clear();
                cell_buf.resize(w * h, bg);
                let fh = screen_cell_h(buf);
                let bitmap = match (&buf.font, buf.raw_bytes.get(idx)) {
                    (Some(f), Some(&b)) if kind == CellKind::Sbcs && (b < 0x80 || !buf.font_ascii_only) => f.get(b as usize * fh..b as usize * fh + fh).map(|g| {
                        let mut rows16 = [0u8; 16];
                        rows16[..fh].copy_from_slice(g);
                        rows16
                    }),
                    _ => None,
                };
                // Box-drawing and block characters as shapes, cell-exact,
                // so they join at any cell size (ADR-0178 addendum).
                let drawn = bitmap.is_none() && kind == CellKind::Sbcs && match box_arms(ch) {
                    Some(arms) => { draw_box_arms(&mut cell_buf, (w, h), arms, fg); true }
                    None => draw_block(&mut cell_buf, (w, h), ch, fg, bg),
                };
                if let (false, Some(g)) = (drawn, bitmap) {
                    draw_glyph(&mut cell_buf, (w, h), (0, 0), (w, h), (GLYPH_W, fh), |x, y| g[y] & (0x80 >> x) != 0, fg, bg);
                } else if !drawn { match glyph_shape(ch, font.spec) {
                    GlyphShape::Narrow(g) =>
                        draw_glyph(&mut cell_buf, (w, h), (0, 0), (w, h), (GLYPH_W, GLYPH_H), |x, y| g[y] & (0x80 >> x) != 0, fg, bg),
                    GlyphShape::Wide(g) =>
                        draw_glyph(&mut cell_buf, (w, h), (0, 0), (w, h), (2 * GLYPH_W, GLYPH_H), |x, y| g[y * 2 + x / 8] & (0x80 >> (x % 8)) != 0, fg, bg),
                    GlyphShape::Outline { .. } => {
                        // The box lines' span centred on the cell, the
                        // glyph on its columns; clipped to the cell.
                        let adv = if span == 2 { super::font::char_advance(ch, font.spec) } else { font.advance };
                        let left = ((w as f32 - adv) / 2.0).round() as i32;
                        let top = (h as i32 - (font.above + font.below)) / 2;
                        let mut s = String::new();
                        s.push(ch);
                        draw_text(&mut cell_buf, w, h, left, top + font.above, &s, fg, font.spec);
                    }
                    GlyphShape::Blank => {}
                } }
                // Into the view, cut at its edges.
                for r in 0..h {
                    for c in 0..w {
                        let x = x0 + c as isize;
                        if x < 0 || x as usize >= width { continue; }
                        pixels[(y0 + r) * width + x as usize] = cell_buf[r * w + c];
                    }
                }
            }
            if cursor_at(row, col) {
                // A lead cell's cursor covers both halves; a tail's its own.
                invert_cursor(pixels, (width, height), (x0, y0 as isize), w, (h, screen_cell_h(buf)), buf.cursor_start, buf.cursor_end);
            }
            col += span;
        }
    }
}

/// Draw the cells of `buf` into `pixels`, an ARGB buffer `win_w` × `win_h`
/// pels with rows from the top, in cells of `cell` pels (the VIO window's Font
/// Size): each glyph is resampled from its 8 × 16 Unifont bitmap
/// ([`source_span`]) and the cursor's scan lines are scaled with it.
pub fn render_cells_sized(buf: &VgaTextBuffer, blink_on: bool, pixels: &mut [u32], win_w: usize, win_h: usize,
                          cell: (usize, usize)) {
    render_rows_sized(buf, blink_on, pixels, win_w, win_h, cell, 0..buf.rows as usize);
}

/// [`render_cells_sized`] for screen rows `rows` only, leaving the others'
/// pels as they are: a cursor that blinks or moves redraws its rows alone.
pub fn render_rows_sized(buf: &VgaTextBuffer, blink_on: bool, pixels: &mut [u32], win_w: usize, win_h: usize,
                         cell: (usize, usize), rows: std::ops::Range<usize>) {
    render_rows_from(buf, blink_on, pixels, (win_w, win_h), cell, rows, (0, 0));
}

/// [`render_rows_sized`] into a window of the screen: `pixels` (`win_w` ×
/// `win_h`) holds the screen's pixels from `(ox, oy)` on, and the cells
/// outside it are skipped (a VIO window's view at a scale renders only
/// what it shows; code review 2026-12-09).
pub fn render_rows_from(buf: &VgaTextBuffer, blink_on: bool, pixels: &mut [u32], (win_w, win_h): (usize, usize),
                        (cw, ch): (usize, usize), rows: std::ops::Range<usize>, (ox, oy): (usize, usize)) {
    let cols = buf.cols as usize;
    let win = (win_w, win_h);
    // The source glyphs' and the cursor's scan lines: the screen's cells.
    let sh = screen_cell_h(buf);
    let rows = rows.start.max(oy / ch.max(1))..rows.end.min((oy + win_h).div_ceil(ch.max(1)));
    let cursor_at = |row: usize, col: usize| buf.cursor_visible && blink_on
        && row as u16 == buf.cursor_row && col as u16 == buf.cursor_col;

    for row in rows.start..rows.end.min(buf.rows as usize) {
        let mut col = 0usize;
        while col < cols {
            let idx = row * cols + col;
            let (ch_, attr) = if idx < buf.cells.len() { buf.cells[idx] } else { (' ', 0x07) };
            let kind = if idx < buf.cell_kind.len() { buf.cell_kind[idx] } else { CellKind::Sbcs };

            let bg_index = if buf.blink_mode { (attr >> 4) & 0x07 } else { attr >> 4 };
            let bg = buf.palette[bg_index as usize];
            // A blinking character shows in the blink phase only.
            let fg = if buf.blink_mode && attr & 0x80 != 0 && !blink_on { bg } else { buf.palette[(attr & 0x0F) as usize] };
            let base = ((col * cw) as isize - ox as isize, (row * ch) as isize - oy as isize);
            // A cell (two for a DBCS character) wholly left or right of the window.
            if base.0 >= win_w as isize || base.0 + 2 * cw as isize <= 0 { col += 1; continue; }

            match kind {
                CellKind::DbcsLead => {
                    // ch_ holds the Unicode codepoint decoded from the
                    // lead+trail byte pair by VgaTextBuffer::snapshot().
                    let glyph = dbcs_cell_glyph(ch_);
                    draw_glyph(pixels, win, base, (2 * cw, ch), (2 * GLYPH_W, GLYPH_H),
                               |x, y| glyph[y * 2 + x / 8] & (0x80 >> (x % 8)) != 0, fg, bg);
                    // The cursor on the lead cell covers both halves.
                    if cursor_at(row, col) {
                        invert_cursor(pixels, win, base, 2 * cw, (ch, sh), buf.cursor_start, buf.cursor_end);
                    }
                    col += 2;
                }
                CellKind::DbcsTail => {
                    // Drawn with the lead cell; the cursor on it inverts
                    // only this cell's half.
                    if cursor_at(row, col) {
                        invert_cursor(pixels, win, base, cw, (ch, sh), buf.cursor_start, buf.cursor_end);
                    }
                    col += 1;
                }
                CellKind::Sbcs => {
                    let glyph = match (&buf.font, buf.raw_bytes.get(idx)) {
                        (Some(font), Some(&b)) if (b < 0x80 || !buf.font_ascii_only) && font.len() >= (b as usize + 1) * sh => {
                            let mut g = [0u8; 16];
                            g[..sh].copy_from_slice(&font[b as usize * sh..][..sh]);
                            g
                        }
                        _ if sh == GLYPH_H => get_glyph_for_char(ch_),
                        _ => crate::loader::vio_font::screen_glyph(ch_, sh),
                    };
                    draw_glyph(pixels, win, base, (cw, ch), (GLYPH_W, sh),
                               |x, y| glyph[y] & (0x80 >> x) != 0, fg, bg);
                    if cursor_at(row, col) {
                        invert_cursor(pixels, win, base, cw, (ch, sh), buf.cursor_start, buf.cursor_end);
                    }
                    col += 1;
                }
            }
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {

    /// Some rows of a reduction are those rows of the whole one.
    #[test]
    fn some_rows_reduce_as_in_the_whole() {
        let src: Vec<u32> = (0..6 * 9).map(|i| (i * 37 % 256) as u32 * 0x010101).collect();
        let whole = reduce_smoothly(&src, (6, 9), (4, 6));
        assert_eq!(reduce_smoothly_rows(&src, (6, 9), (4, 6), 2..5), whole[2 * 4..5 * 4].to_vec());
    }

    /// Smooth reduction averages what each pixel covers: two pixels into
    /// one take their mean; 3 into 2 share the middle one.
    #[test]
    fn reduction_averages_what_a_pixel_covers() {
        assert_eq!(reduce_smoothly(&[0x000000, 0xFEFEFE], (2, 1), (1, 1)), vec![0xFF7F_7F7F]);
        let out = reduce_smoothly(&[0x000000, 0xFFFFFF, 0x000000], (3, 1), (2, 1));
        assert_eq!(out, vec![0xFF55_5555, 0xFF55_5555], "each takes a third of white");
        assert_eq!(reduce_smoothly(&[0x123456; 4], (2, 2), (2, 2)), vec![0xFF12_3456; 4], "same size: a copy");
    }

    fn one_cell(ch: char, cursor: bool) -> VgaTextBuffer {
        VgaTextBuffer {
            rows: 1, cols: 1, cells: vec![(ch, 0x07)], raw_bytes: vec![ch as u8], cell_kind: vec![CellKind::Sbcs],
            cursor_row: 0, cursor_col: 0, cursor_visible: cursor, cursor_start: 14, cursor_end: 15, font: None, cell_h: 16, font_ascii_only: false,
            palette: CGA_PALETTE, blink_mode: false,
        }
    }

    #[test]
    fn the_default_palette_registers_are_the_cga_colours() {
        let regs = crate::loader::vio_text::VioState::default().palette;
        assert_eq!(regs.map(ega_color), CGA_PALETTE);
        assert_eq!(ega_color(0x3F), 0xFF_FF_FF_FF);
        assert_eq!(ega_color(0x24), 0xFF_FF_00_00, "bright red: both red bits");
    }

    /// Round nine C1: a screen of 8 × 8 cells draws the 8 × 8 ROM glyphs,
    /// a program's font of 8 rows by byte, and the cursor's scan lines of
    /// its 8.
    #[test]
    fn a_screen_of_8_pel_cells_draws_its_own_glyphs() {
        let mut buf = one_cell('A', false);
        buf.cell_h = 8;
        let mut px = vec![0u32; 8 * 8];
        render_cells(&buf, true, &mut px, 8, 8);
        let glyph = crate::loader::vio_font::screen_glyph('A', 8);
        for y in 0..8 {
            for x in 0..8 {
                let on = glyph[y] & (0x80 >> x) != 0;
                assert_eq!(px[y * 8 + x] == CGA_PALETTE[7], on, "pel ({x}, {y})");
            }
        }
        buf.font = Some(std::sync::Arc::from(vec![0xFFu8; 256 * 8]));
        render_cells(&buf, true, &mut px, 8, 8);
        assert!(px.iter().all(|&p| p == CGA_PALETTE[7]), "the program's 8-row font");
        let mut buf = one_cell(' ', true);
        (buf.cell_h, buf.cursor_start, buf.cursor_end) = (8, 6, 7);
        let mut px = vec![0u32; 8 * 8];
        render_cells(&buf, true, &mut px, 8, 8);
        let lit: Vec<usize> = (0..8).filter(|&y| px[y * 8] != CGA_PALETTE[0]).collect();
        assert_eq!(lit, vec![6, 7], "the cursor's scan lines of 8");
    }

    #[test]
    fn palette_registers_colour_the_cells() {
        let mut buf = one_cell(' ', false);
        buf.cells[0].1 = 0x10; // background 1
        buf.palette[1] = ega_color(0x24);
        let mut px = vec![0u32; 8 * 16];
        render_cells(&buf, true, &mut px, 8, 16);
        assert!(px.iter().all(|&p| p == 0xFF_FF_00_00));
    }

    #[test]
    fn blink_mode_blinks_the_character_on_a_dark_background() {
        let mut buf = one_cell('H', false);
        buf.cells[0].1 = 0x9F; // blink, background 1 (bright 9 without blinking), white
        buf.blink_mode = true;
        let mut on = vec![0u32; 8 * 16];
        render_cells(&buf, true, &mut on, 8, 16);
        assert!(on.contains(&CGA_PALETTE[15]), "shown in the blink phase");
        assert!(on.contains(&CGA_PALETTE[1]), "the background without its bright bit");
        let mut off = vec![0u32; 8 * 16];
        render_cells(&buf, false, &mut off, 8, 16);
        assert!(off.iter().all(|&p| p == CGA_PALETTE[1]), "hidden outside it");
        buf.blink_mode = false;
        render_cells(&buf, false, &mut off, 8, 16);
        assert!(off.contains(&CGA_PALETTE[9]), "bright backgrounds otherwise");
    }

    #[test]
    fn a_program_font_draws_single_byte_cells_by_byte() {
        // A font whose 'H' is a full block.
        let mut font = vec![0u8; 4096];
        font[b'H' as usize * 16..][..16].fill(0xFF);
        let mut buf = one_cell('H', false);
        buf.font = Some(std::sync::Arc::from(font));
        let mut px = vec![0u32; 8 * 16];
        render_cells(&buf, true, &mut px, 8, 16);
        assert_eq!(lit(&px), 8 * 16, "every pel of the cell lit");
    }

    fn lit(pixels: &[u32]) -> usize {
        pixels.iter().filter(|&&p| p & 0x00FF_FFFF != 0).count()
    }

    #[test]
    fn source_spans_cover_every_source_pel_when_shrinking() {
        assert_eq!(source_span(0, 8, 8), (0, 1));
        assert_eq!(source_span(5, 16, 32), (2, 3), "enlarged: the pel under it");
        assert_eq!(source_span(0, 16, 8), (0, 2), "halved: two rows");
        // 16 rows into 14: every source row is used, none twice per output.
        let covered: Vec<usize> = (0..14).flat_map(|i| { let (a, b) = source_span(i, 16, 14); a..b }).collect();
        assert!((0..16).all(|r| covered.contains(&r)), "{covered:?}");
    }

    #[test]
    fn glyphs_and_the_cursor_scale_with_the_cell_size() {
        // The default size draws the Unifont glyph pel for pel.
        let mut px = vec![0u32; 8 * 16];
        render_cells(&one_cell('H', false), true, &mut px, 8, 16);
        let glyph = get_glyph_for_char('H');
        let expect = glyph.iter().map(|b| b.count_ones() as usize).sum::<usize>();
        assert_eq!(lit(&px), expect);
        // 8 × 8 keeps the strokes (the crossbar of H stays).
        let mut small = vec![0u32; 8 * 8];
        render_cells_sized(&one_cell('H', false), true, &mut small, 8, 8, (8, 8));
        assert!(lit(&small) > expect / 3, "{} of {expect}", lit(&small));
        assert!((0..8).any(|y| (0..8).all(|x| small[y * 8 + x] != 0 || !(1..7).contains(&x))),
                "a row of the crossbar is lit");
        // 16 × 32 doubles each pel both ways.
        let mut big = vec![0u32; 16 * 32];
        render_cells_sized(&one_cell('H', false), true, &mut big, 16, 32, (16, 32));
        assert_eq!(lit(&big), expect * 4);
        // The cursor's two scan lines of 16 are four of 32, one of 8.
        let mut cur = vec![0u32; 16 * 32];
        render_cells_sized(&one_cell(' ', true), true, &mut cur, 16, 32, (16, 32));
        assert_eq!(lit(&cur), 16 * 4);
        let mut cur = vec![0u32; 8 * 8];
        render_cells_sized(&one_cell(' ', true), true, &mut cur, 8, 8, (8, 8));
        assert_eq!(lit(&cur), 8);
    }
    use super::*;
    use crate::loader::Loader;

    fn make_shared() -> std::sync::Arc<crate::loader::SharedState> {
        Loader::new_mock().shared
    }

    // ── GNU Unifont glyph lookup ──────────────────────────────────────────────

    #[test]
    fn glyph_for_char_ascii_has_pixels() {
        // ASCII printable chars must have at least one set pixel.
        let g = get_glyph_for_char('A');
        assert!(g.iter().any(|&b| b != 0), "'A' glyph should have pixels");
        let g2 = get_glyph_for_char('T');
        assert!(g2.iter().any(|&b| b != 0), "'T' glyph should have pixels");
    }

    #[test]
    fn glyph_for_char_box_drawing_has_pixels() {
        // U+2502 (│ BOX DRAWINGS LIGHT VERTICAL) — must be non-blank
        assert_ne!(get_glyph_for_char('│'), [0u8; 16]);
    }

    #[test]
    fn glyph_for_char_block_element_has_pixels() {
        // U+2588 (█ FULL BLOCK) — must be all-ones in Unifont
        assert_eq!(get_glyph_for_char('█'), [0xFF; 16]);
    }

    #[test]
    fn glyph_for_char_private_use_is_blank() {
        // U+E000 is in the Private Use Area — not defined in Unifont
        assert_eq!(get_glyph_for_char('\u{E000}'), [0u8; 16]);
    }

    #[test]
    fn glyph_for_char_latin1_extended_has_pixels() {
        // U+00D0 (Ð LATIN CAPITAL LETTER ETH) — not in CP437 but present in Unifont
        assert_ne!(get_glyph_for_char('Ð'), [0u8; 16]);
    }

    #[test]
    fn full_block_is_all_ones() {
        assert_eq!(get_glyph_for_char('█'), [0xFF; 16]); // U+2588
    }

    #[test]
    fn lower_half_block_correct() {
        let g = get_glyph_for_char('▄'); // U+2584
        for (r, &row) in g.iter().enumerate().take(16) {
            let want = if r < 8 { 0x00 } else { 0xFF };
            assert_eq!(row, want, "lower half block: row {r}");
        }
    }

    #[test]
    fn upper_half_block_correct() {
        let g = get_glyph_for_char('▀'); // U+2580
        for (r, &row) in g.iter().enumerate().take(16) {
            let want = if r < 8 { 0xFF } else { 0x00 };
            assert_eq!(row, want, "upper half block: row {r}");
        }
    }

    #[test]
    fn left_half_block_correct() {
        assert_eq!(get_glyph_for_char('▌'), [0xF0; 16]); // U+258C
    }

    #[test]
    fn right_half_block_correct() {
        assert_eq!(get_glyph_for_char('▐'), [0x0F; 16]); // U+2590
    }

    #[test]
    fn vertical_line_is_uniform() {
        assert_eq!(get_glyph_for_char('│'), [0x08; 16]); // U+2502
    }

    #[test]
    fn horizontal_line_has_exactly_one_filled_row() {
        let g = get_glyph_for_char('─'); // U+2500
        assert_eq!(g.iter().filter(|&&b| b == 0xFF).count(), 1);
    }

    #[test]
    fn double_vertical_line_is_uniform() {
        assert_eq!(get_glyph_for_char('║'), [0x14; 16]); // U+2551
    }

    #[test]
    fn double_horizontal_has_two_filled_rows() {
        let g = get_glyph_for_char('═'); // U+2550
        assert_eq!(g.iter().filter(|&&b| b == 0xFF).count(), 2);
    }

    // ── CGA palette ───────────────────────────────────────────────────────────

    #[test]
    fn cga_black_is_opaque_black() {
        assert_eq!(CGA_PALETTE[0], 0xFF_00_00_00);
    }

    #[test]
    fn cga_white_is_opaque_white() {
        assert_eq!(CGA_PALETTE[15], 0xFF_FF_FF_FF);
    }

    #[test]
    fn cga_palette_all_opaque() {
        for &c in &CGA_PALETTE {
            assert_eq!(c >> 24, 0xFF, "palette entry must be fully opaque");
        }
    }

    // ── get_glyph_dbcs (Phase B5 — real Unifont wide-glyph lookup) ──────────

    #[test]
    fn glyph_dbcs_row_stride_is_two_bytes() {
        // Sanity check: glyph is exactly 32 bytes (16 rows × 2 bytes per row).
        let g = get_glyph_dbcs('中');
        assert_eq!(g.len(), 32);
    }

    #[test]
    fn glyph_dbcs_cjk_ideograph_is_non_blank() {
        // U+4E2D (中, CJK UNIFIED IDEOGRAPH) — must have real pixels in Unifont.
        let g = get_glyph_dbcs('\u{4E2D}');
        assert!(g.iter().any(|&b| b != 0), "中 (U+4E2D) should have a non-blank glyph");
    }

    #[test]
    fn glyph_dbcs_hangul_syllable_is_non_blank() {
        // U+AC00 (가, HANGUL SYLLABLE GA) — must have real pixels in Unifont.
        let g = get_glyph_dbcs('\u{AC00}');
        assert!(g.iter().any(|&b| b != 0), "가 (U+AC00) should have a non-blank glyph");
    }

    #[test]
    fn glyph_dbcs_hiragana_is_non_blank() {
        // U+3042 (あ, HIRAGANA LETTER A) — in the Unifont wide table.
        let g = get_glyph_dbcs('\u{3042}');
        assert!(g.iter().any(|&b| b != 0), "あ (U+3042) should have a non-blank glyph");
    }

    #[test]
    fn glyph_dbcs_private_use_area_is_blank() {
        // U+E000 is in the Private Use Area — not defined in Unifont wide table.
        assert_eq!(get_glyph_dbcs('\u{E000}'), [0u8; 32]);
    }

    // ── VgaTextBuffer ─────────────────────────────────────────────────────────

    /// Rendering some rows draws them as a full render does and leaves the
    /// other rows' pels alone (a blink redraws the cursor's row only).
    #[test]
    fn rendering_some_rows_matches_a_full_render_there() {
        let shared = make_shared();
        {
            let mut vio = shared.console_mgr.lock().unwrap();
            let n = vio.buffer.len();
            for (i, c) in vio.buffer.iter_mut().enumerate().take(n) { *c = (char::from(b'A' + (i % 26) as u8), 0x1E); }
            vio.cursor_row = 2;
            vio.cursor_col = 5;
        }
        let buf = VgaTextBuffer::snapshot(&shared);
        let (w, h) = (buf.cols as usize * 8, buf.rows as usize * 16);
        let mut full = vec![0u32; w * h];
        render_cells_sized(&buf, true, &mut full, w, h, (8, 16));
        let marker = 0x00AB_CDEF;
        let mut some = vec![marker; w * h];
        render_rows_sized(&buf, true, &mut some, w, h, (8, 16), 2..3);
        for y in 0..h {
            let row = &some[y * w..(y + 1) * w];
            if (32..48).contains(&y) {
                assert_eq!(row, &full[y * w..(y + 1) * w], "pel row {y} of screen row 2");
            } else {
                assert!(row.iter().all(|&p| p == marker), "pel row {y} untouched");
            }
        }
    }

    /// A window of the screen renders as the same part of a full render,
    /// a DBCS character cut by its left edge and the cursor included (a
    /// VIO view at a scale renders only what it shows; code review
    /// 2026-12-09).
    #[test]
    fn a_window_of_the_screen_matches_that_part_of_a_full_render() {
        let shared = make_shared();
        {
            let mut vio = shared.console_mgr.lock().unwrap();
            let n = vio.buffer.len();
            for (i, c) in vio.buffer.iter_mut().enumerate().take(n) { *c = (char::from(b'A' + (i % 26) as u8), 0x1E); }
            vio.cursor_row = 3;
            vio.cursor_col = 6;
        }
        let mut buf = VgaTextBuffer::snapshot(&shared);
        let cols = buf.cols as usize;
        // A wide character on row 3, columns 4 and 5.
        buf.cells[3 * cols + 4] = ('\u{3042}', 0x1E);
        buf.cell_kind[3 * cols + 4] = CellKind::DbcsLead;
        buf.cell_kind[3 * cols + 5] = CellKind::DbcsTail;
        let (w, h) = (cols * 16, buf.rows as usize * 32);
        let mut full = vec![0u32; w * h];
        render_cells_sized(&buf, true, &mut full, w, h, (16, 32));
        // From the middle of column 5 (the wide character's right half), 7 columns and 3 rows.
        let (ox, oy, ww, wh) = (5 * 16 + 8, 2 * 32 + 5, 7 * 16, 3 * 32);
        let mut part = vec![0u32; ww * wh];
        render_rows_from(&buf, true, &mut part, (ww, wh), (16, 32), 0..buf.rows as usize, (ox, oy));
        for y in 0..wh {
            assert_eq!(&part[y * ww..(y + 1) * ww], &full[(oy + y) * w + ox..(oy + y) * w + ox + ww], "row {y}");
        }
    }

    /// Box-drawing characters as shapes join at any cell size (ADR-0178
    /// addendum): a double box encloses two separate areas (between its
    /// lines and inside), a single one one, a crossing of double lines
    /// (╬) four, at 12 × 24, 10 × 20 and a tall 7 × 30.
    #[test]
    fn box_drawing_closes_at_any_cell_size() {
        // How many separate background areas a grid of characters leaves
        // (4-connected), the outside included.
        let areas = |rows: &[&str], (cw, ch): (usize, usize)| -> usize {
            let cols = rows[0].chars().count();
            let (w, h) = (cols * cw + 2, rows.len() * ch + 2);
            let mut lit = vec![false; w * h];
            for (r, line) in rows.iter().enumerate() {
                for (c, chr) in line.chars().enumerate() {
                    let mut cell = vec![0u32; cw * ch];
                    if let Some(a) = box_arms(chr) { draw_box_arms(&mut cell, (cw, ch), a, 1); }
                    for y in 0..ch { for x in 0..cw { lit[(1 + r * ch + y) * w + 1 + c * cw + x] = cell[y * cw + x] != 0; } }
                }
            }
            let mut seen = lit.clone();
            let mut count = 0;
            for start in 0..w * h {
                if seen[start] { continue; }
                count += 1;
                let mut todo = vec![start];
                seen[start] = true;
                while let Some(i) = todo.pop() {
                    let (x, y) = (i % w, i / w);
                    for (nx, ny) in [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)] {
                        if nx < w && ny < h && !seen[ny * w + nx] { seen[ny * w + nx] = true; todo.push(ny * w + nx); }
                    }
                }
            }
            count
        };
        for cell in [(12, 24), (10, 20), (7, 30)] {
            assert_eq!(areas(&["╔═╗", "║ ║", "╚═╝"], cell), 3, "double box at {cell:?}");
            assert_eq!(areas(&["┌─┐", "│ │", "└─┘"], cell), 2, "single box at {cell:?}");
            assert_eq!(areas(&["╔═╦═╗", "║ ║ ║", "╠═╬═╣", "║ ║ ║", "╚═╩═╝"], cell), 6, "double grid at {cell:?}");
            // The two boxes, and the strip between each pair of double lines.
            assert_eq!(areas(&["╒═╤═╕", "│ │ │", "╘═╧═╛"], cell), 5, "double across, single down at {cell:?}");
            assert_eq!(areas(&["╓─╥─╖", "║ ║ ║", "╙─╨─╜"], cell), 6, "single across, double down at {cell:?}");
        }
        assert!(box_arms('A').is_none());
        let mut cell = vec![0u32; 10 * 20];
        assert!(draw_block(&mut cell, (10, 20), '▀', 1, 0));
        assert!(cell[..100].iter().all(|&p| p == 1) && cell[100..].iter().all(|&p| p == 0), "upper half");
    }

    /// IBM Plex Mono in cells at a display scale (ADR-0178): box lines join
    /// across cells both ways, a glyph stays in its cell, and the cursor
    /// inverts its scan lines.
    #[test]
    fn outline_cells_join_box_lines_and_keep_to_their_cells() {
        let shared = make_shared();
        let mut buf = VgaTextBuffer::snapshot(&shared);
        let cols = buf.cols as usize;
        for c in buf.cells.iter_mut() { *c = (' ', 0x07); }
        buf.cursor_visible = false;
        // Row 0: ─┼─ then M and a blank; rows 0–2 of column 1: ┼ │ │.
        for (i, ch) in ['─', '┼', '─', 'M', ' '].into_iter().enumerate() { buf.cells[i] = (ch, 0x07); }
        buf.cells[cols + 1] = ('│', 0x07);
        buf.cells[2 * cols + 1] = ('│', 0x07);
        let font = OutlineCells::plex_mono(12.0);
        let (xs, ys): (Vec<usize>, Vec<usize>) = ((0..=5).map(|i| i * 12).collect(), (0..=3).map(|j| j * 24).collect());
        let w = 60;
        let mut px = vec![0u32; w * 72];
        render_rows_outline(&buf, true, &mut px, w, (0, &xs), (0, &ys), 0..3, &font);
        let fg = buf.palette[7];
        // Lit: at least a third of the foreground (lines are anti-aliased,
        // and may fall between pixel rows).
        let lit = |x: usize, y: usize| (px[y * w + x] >> 8 & 0xFF) * 3 >= (fg >> 8 & 0xFF);
        // The horizontal line: some pixel row lit across the three cells.
        assert!((0..24).any(|y| (0..36).all(|x| lit(x, y))), "─┼─ joins");
        // The vertical line: some pixel column lit through rows 0 to 2 below
        // the cross's middle.
        assert!((12..24).any(|x| (12..72).all(|y| lit(x, y))), "┼││ joins");
        // M stays in its cell: the blank cell after it is all background.
        assert!((0..24).all(|y| (48..60).all(|x| px[y * w + x] == buf.palette[0])), "nothing past M's cell");
        assert!((0..24).any(|y| (36..48).any(|x| lit(x, y))), "M drawn");
        // The cursor on the blank cell inverts its bottom scan lines.
        buf.cursor_visible = true;
        buf.cursor_row = 0;
        buf.cursor_col = 4;
        let (s, e) = (buf.cursor_start, buf.cursor_end);
        render_rows_outline(&buf, true, &mut px, w, (0, &xs), (0, &ys), 0..1, &font);
        assert!((0..24).any(|y| (48..60).all(|x| px[y * w + x] != buf.palette[0])), "cursor {s}..{e} shown");
    }

    #[test]
    fn snapshot_reflects_vio_defaults() {
        let shared = make_shared();
        let buf = VgaTextBuffer::snapshot(&shared);
        assert!(buf.rows >= 24);
        assert!(buf.cols >= 80);
        assert_eq!(buf.cursor_row, 0);
        assert_eq!(buf.cursor_col, 0);
        assert!(buf.cursor_visible);
    }

    #[test]
    fn snapshot_cell_kind_and_raw_bytes_lengths_match() {
        let shared = make_shared();
        let buf = VgaTextBuffer::snapshot(&shared);
        assert_eq!(buf.raw_bytes.len(), buf.cells.len());
        assert_eq!(buf.cell_kind.len(), buf.cells.len());
    }

    /// Snapshot must fix-up DbcsLead cells so cells[i].0 is the correct
    /// Unicode codepoint, not the U+FFFD that single-byte decode would produce.
    #[test]
    fn snapshot_dbcs_lead_cell_decoded_correctly() {
        use crate::loader::locale::is_dbcs_lead_byte;
        let shared = make_shared();
        // Write a CP936 DBCS pair (你 = 0xC4 0xE3) into the VIO buffer at (0,0).
        {
            let mut vio = shared.console_mgr.lock_or_recover();
            vio.codepage = 936;
            // Manually plant raw bytes for the DBCS pair.
            vio.raw_bytes[0] = 0xC4;
            vio.raw_bytes[1] = 0xE3;
            // cells[0].0 is set to U+FFFD by single-byte decode (normal write path).
            vio.buffer[0] = ('\u{FFFD}', 0x07);
            vio.buffer[1] = ('\u{FFFD}', 0x07);
        }
        assert!(is_dbcs_lead_byte(0xC4, 936)); // sanity
        let buf = VgaTextBuffer::snapshot(&shared);
        assert_eq!(buf.cell_kind[0], CellKind::DbcsLead);
        assert_eq!(buf.cell_kind[1], CellKind::DbcsTail);
        // After snapshot fix-up, cells[0].0 must be 你 (U+4F60).
        assert_eq!(buf.cells[0].0, '\u{4F60}',
            "DbcsLead cell char should be decoded to 你, got {:?}", buf.cells[0].0);
    }

    /// Every DBCS character of the supported code pages draws something in
    /// its double cell (the coverage check of Unifont): private-use
    /// (user-defined) characters, the ideographic space and characters
    /// outside the BMP excepted.
    #[test]
    fn every_dbcs_character_has_a_glyph() {
        use crate::loader::codepage::cp_decode;
        use crate::loader::locale::dbcs_lead_ranges;
        for cp in [932, 936, 942, 943, 949, 950, 1381, 1386] {
            let mut blank = Vec::new();
            for &(lo, hi) in dbcs_lead_ranges(cp) {
                for lead in lo..=hi {
                    for trail in 0x40..=0xFFu8 {
                        let s = cp_decode(&[lead, trail], cp);
                        let mut chars = s.chars();
                        let (Some(ch), None) = (chars.next(), chars.next()) else { continue };
                        // Outside the BMP: CP950's HKSCS pairs as `encoding_rs`
                        // decodes them (Unifont's file is the BMP only).
                        if ch == '\u{FFFD}' || ch == '\u{3000}' || ch > '\u{FFFF}'
                            || ('\u{E000}'..='\u{F8FF}').contains(&ch) { continue; }
                        if dbcs_cell_glyph(ch).iter().all(|&b| b == 0) { blank.push((lead, trail, ch)); }
                    }
                }
            }
            assert!(blank.is_empty(), "CP{cp}: {} blank, e.g. {:x?}", blank.len(), &blank[..blank.len().min(10)]);
        }
    }

    #[test]
    fn a_narrow_only_dbcs_glyph_is_centred() {
        assert!(get_glyph_dbcs('○').iter().all(|&b| b == 0), "Unifont has ○ narrow only");
        let narrow = get_glyph_for_char('○');
        let g = dbcs_cell_glyph('○');
        for row in 0..16 {
            let bits = u16::from_be_bytes([g[2 * row], g[2 * row + 1]]);
            assert_eq!(bits, u16::from(narrow[row]) << 4);
        }
        assert_eq!(dbcs_cell_glyph('中'), get_glyph_dbcs('中'));
    }

    // ── annotate_dbcs ─────────────────────────────────────────────────────────

    #[test]
    fn annotate_sbcs_codepage_all_sbcs() {
        // CP437 has no lead bytes — every cell must be Sbcs.
        let raw = vec![b'A', 0x9C, b' ', 0xFF];
        let kinds = annotate_dbcs(&raw, 437, 4);
        assert!(kinds.iter().all(|&k| k == CellKind::Sbcs));
    }

    #[test]
    fn annotate_dbcs_cp932_basic_pair() {
        // 0x82 is a CP932 (Shift-JIS) lead byte.
        // Row of 4 cols: [0x82, 0xA0, b'X', b'Y']
        let raw = vec![0x82_u8, 0xA0, b'X', b'Y'];
        let kinds = annotate_dbcs(&raw, 932, 4);
        assert_eq!(kinds[0], CellKind::DbcsLead);
        assert_eq!(kinds[1], CellKind::DbcsTail);
        assert_eq!(kinds[2], CellKind::Sbcs);
        assert_eq!(kinds[3], CellKind::Sbcs);
    }

    #[test]
    fn annotate_dbcs_cp932_two_pairs() {
        // Two adjacent DBCS pairs on the same row (4 cols = exactly two pairs).
        let raw = vec![0x82_u8, 0xA0, 0x82, 0xA1];
        let kinds = annotate_dbcs(&raw, 932, 4);
        assert_eq!(kinds, vec![CellKind::DbcsLead, CellKind::DbcsTail,
                               CellKind::DbcsLead, CellKind::DbcsTail]);
    }

    #[test]
    fn annotate_dbcs_lead_at_last_col_is_sbcs() {
        // A lead byte at the last column of a row cannot form a pair (no next
        // column in the same row) → must be classified as Sbcs.
        // Row of 2 cols: col 0 = 0x82 (lead), col 1 = next row starts here
        // represented as a flat 4-element slice with cols=2.
        // row 0: [0x82, b'A']  — 0x82 at col 0 → should pair with b'A' at col 1
        // row 1: [0x82, b'B']  — 0x82 at col 0 → should pair with b'B' at col 1
        let raw = vec![0x82_u8, b'A', 0x82, b'B'];
        let kinds = annotate_dbcs(&raw, 932, 2);
        // col 0 of each row: DbcsLead; col 1: DbcsTail
        assert_eq!(kinds[0], CellKind::DbcsLead);
        assert_eq!(kinds[1], CellKind::DbcsTail);
        assert_eq!(kinds[2], CellKind::DbcsLead);
        assert_eq!(kinds[3], CellKind::DbcsTail);
    }

    #[test]
    fn annotate_dbcs_lead_at_last_col_no_pair() {
        // Lead byte is the very last cell of a row (col == cols-1) — no pair.
        // 3-col row: [b'X', b'Y', 0x82]  → the lead at col 2 is unpaired.
        let raw = vec![b'X', b'Y', 0x82_u8];
        let kinds = annotate_dbcs(&raw, 932, 3);
        assert_eq!(kinds[0], CellKind::Sbcs);
        assert_eq!(kinds[1], CellKind::Sbcs);
        assert_eq!(kinds[2], CellKind::Sbcs); // unpaired lead → Sbcs
    }

    #[test]
    fn annotate_dbcs_cp936_pair() {
        // CP936 lead range is 0x81–0xFE.
        let raw = vec![0x81_u8, 0x40, b'Z'];
        let kinds = annotate_dbcs(&raw, 936, 3);
        assert_eq!(kinds[0], CellKind::DbcsLead);
        assert_eq!(kinds[1], CellKind::DbcsTail);
        assert_eq!(kinds[2], CellKind::Sbcs);
    }

    #[test]
    fn annotate_cells_pairs_wide_utf8_characters_with_their_tails() {
        use crate::loader::vio_utf8::WIDE_TAIL;
        let cells: Vec<(char, u8)> = ['日', WIDE_TAIL, 'a', WIDE_TAIL, '本', WIDE_TAIL, '字']
            .iter().map(|&c| (c, 7)).collect();
        let raw = vec![0u8; cells.len()];
        let kinds = annotate_cells(&cells, &raw, crate::loader::codepage::CP_UTF8, 7);
        assert_eq!(kinds, [CellKind::DbcsLead, CellKind::DbcsTail, CellKind::Sbcs, CellKind::Sbcs,
                           CellKind::DbcsLead, CellKind::DbcsTail, CellKind::Sbcs],
                   "an orphaned tail and a wide character without one are single");
        // Pairs never cross a row's end.
        let kinds = annotate_cells(&cells[..2], &raw[..2], crate::loader::codepage::CP_UTF8, 1);
        assert_eq!(kinds, [CellKind::Sbcs, CellKind::Sbcs]);
    }

    #[test]
    fn annotate_dbcs_empty_input() {
        let kinds = annotate_dbcs(&[], 932, 80);
        assert!(kinds.is_empty());
    }

    #[test]
    fn annotate_dbcs_zero_cols_no_pairs() {
        // cols=0 guard: should return all-Sbcs without panic.
        let raw = vec![0x82_u8, 0xA0];
        let kinds = annotate_dbcs(&raw, 932, 0);
        assert!(kinds.iter().all(|&k| k == CellKind::Sbcs));
    }

}
