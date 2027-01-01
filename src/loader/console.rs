// SPDX-License-Identifier: GPL-3.0-or-later
//
// Console manager for OS/2 VIO (Video I/O) subsystem.
// Maintains the screen in memory (cells, cursor, attributes), which a VIO
// window draws. A program without a window (`text_screen.rs`, ADR-0221) has
// the same screen, and what it writes as a terminal's text (`write_tty`)
// goes to its standard output too, as it wrote it.

use std::io::{self, IsTerminal, Write};

use super::ansi::{AnsiParser, Csi, Feed, Rendition, DEFAULT_ATTR, ESC};

/// Tab stops of VioWrtTTY output: "standard 8-byte-wide fields".
const TAB_WIDTH: u16 = 8;
/// ANSI `ESC[=7h` / `ESC[=7l`: wrap at the end of a line on / off.
const ANSI_MODE_WRAP: u16 = 7;
/// ANSI `ESC[=nh` display modes 0–3: 40 × 25 (0, 1) and 80 × 25 (2, 3) text.
const ANSI_MODE_LAST_TEXT: u16 = 3;
const ANSI_MODE_FIRST_80_COLS: u16 = 2;
const ANSI_MODE_ROWS: u16 = 25;
/// ANSI `ESC[2J`: clear the screen.
const ANSI_ED_SCREEN: u16 = 2;
/// `ESC[6n`'s parameter: report the cursor position (device status report).
const ANSI_DSR_CURSOR: u16 = 6;
/// Most bytes of cursor reports waiting to be read; further reports are
/// dropped, so a program that never reads them cannot grow the queue.
pub const MAX_ANSI_REPLY: usize = 256;
/// How long a read of key records waits for one before saying "no key yet".
pub(crate) const KEY_RELAY_WAIT_MS: i32 = 100;
/// Glyph of an ESC written as a character in UTF-8 (CP437 0x1B).
const ESC_GLYPH: char = '\u{2190}';

/// Convert a CP437 byte to its Unicode character.
/// Bytes 0x00–0x7F are ASCII-identical. Bytes 0x80–0xFF map to CP437-specific glyphs
/// (box-drawing, accented letters, Greek, math symbols, etc.).
pub fn cp437_to_char(byte: u8) -> char {
    if byte < 0x80 {
        return byte as char;
    }
    // CP437 high bytes (0x80–0xFF) → Unicode code points
    const CP437_HIGH: [char; 128] = [
        // 0x80–0x8F
        'Ç','ü','é','â','ä','à','å','ç','ê','ë','è','ï','î','ì','Ä','Å',
        // 0x90–0x9F
        'É','æ','Æ','ô','ö','ò','û','ù','ÿ','Ö','Ü','¢','£','¥','₧','ƒ',
        // 0xA0–0xAF
        'á','í','ó','ú','ñ','Ñ','ª','º','¿','⌐','¬','½','¼','¡','«','»',
        // 0xB0–0xBF
        '░','▒','▓','│','┤','╡','╢','╖','╕','╣','║','╗','╝','╜','╛','┐',
        // 0xC0–0xCF
        '└','┴','┬','├','─','┼','╞','╟','╚','╔','╩','╦','╠','═','╬','╧',
        // 0xD0–0xDF
        '╨','╤','╥','╙','╘','╒','╓','╫','╪','┘','┌','█','▄','▌','▐','▀',
        // 0xE0–0xEF
        'α','ß','Γ','π','Σ','σ','µ','τ','Φ','Θ','Ω','δ','∞','φ','ε','∩',
        // 0xF0–0xFF
        '≡','±','≥','≤','⌠','⌡','÷','≈','°','∙','·','√','ⁿ','²','■','\u{00A0}',
    ];
    CP437_HIGH[(byte - 0x80) as usize]
}

pub struct VioManager {
    /// Screen buffer: (Unicode codepoint, attribute) pairs, row-major.
    /// Characters are decoded from the guest's active codepage at write time.
    pub buffer: Vec<(char, u8)>,
    /// Raw guest bytes parallel to `buffer`, used by the DBCS annotation pass.
    /// Stores the original byte written by the guest for each cell (0x20 for
    /// synthesised fill cells such as scroll fill and resize fill).
    pub raw_bytes: Vec<u8>,
    pub rows: u16,
    pub cols: u16,
    pub cursor_row: u16,
    pub cursor_col: u16,
    pub cursor_visible: bool,
    /// Cursor shape: first scan line (0 = top of cell).
    pub cursor_start: u8,
    /// Cursor shape: last scan line (15 = bottom of cell for 8×16 font).
    pub cursor_end: u8,
    /// ANSI support of TTY output (`VioSetAnsi`); on by default.
    pub ansi_mode: bool,
    /// Escape-sequence state, kept between writes.
    ansi: AnsiParser,
    /// Graphics rendition set by ANSI `ESC[...m`; its attribute colours
    /// `write_tty` output ("the current attribute defined by ANSI or the
    /// default value of 7", VioWrtTTY reference).
    pub rendition: Rendition,
    /// Cursor saved by `ESC[s` (one level; nested saves are not supported).
    saved_cursor: Option<(u16, u16)>,
    /// Wrap at the end of a line (ANSI mode 7; on by default).
    pub wrap: bool,
    pub codepage: u16,
    /// The program has no window: its TTY output goes to the host's standard
    /// output as well ([`VioManager::open_streams`]).
    stream: Option<StreamText>,
    /// Standard error's text on its way to the host.
    error_stream: StreamText,
    /// Standard input ended for the keyboard calls. A terminal says so once
    /// (Ctrl+D), and a call that does not wait may be the one to hear it.
    input_ended: std::cell::Cell<bool>,
    /// Pending LF byte after CR→CRLF translation for DosRead on stdin.
    pub stdin_pending_lf: bool,
    /// Number of characters typed (echoed) since the last CR/LF in cooked-mode
    /// DosRead(fd=0).  Used to prevent backspace from erasing beyond the start
    /// of the current input line (e.g. into the shell prompt).
    pub stdin_cooked_chars: i32,
    /// The screen under the pop-up `VioPopUp` opened, if one is up.
    pub popup: Option<super::vio_text::SavedScreen>,
    /// The thread holding `VioScrLock`, if any.
    pub scr_lock: Option<u32>,
    /// The logical keyboard's state (KBD calls).
    pub kbd: super::vio_text::KbdState,
    /// The palette, overscan and intensity (`VioSetState`).
    pub vio_state: super::vio_text::VioState,
    /// Cursor position reports (`ESC[6n`) waiting in the keyboard input:
    /// the keyboard reads (`KbdCharIn`, `KbdPeek`, `DosRead` of the console)
    /// return them before any key.
    pub ansi_reply: std::collections::VecDeque<u8>,
    /// Keys reassigned by `ESC[…p` (ANSI keyboard reassignment).
    pub key_map: std::collections::HashMap<super::ansi::AnsiKey, Vec<u8>>,
    /// The rest of a reassigned key's string, read before standard input.
    key_pending: std::cell::RefCell<std::collections::VecDeque<u8>>,
    /// The logical video buffer `VioGetBuf` gave, once it has (`vio_lvb.rs`).
    pub lvb: Option<super::vio_lvb::Lvb>,
    /// The full-screen protocol's waits (`vio_fullscreen.rs`).
    pub fs_waits: super::vio_fullscreen::FsWaits,
    /// The program's font (`VioSetFont`), of `cell_h` rows a glyph;
    /// `None`: the screen's own glyphs.
    pub font: Option<std::sync::Arc<[u8]>>,
    /// The text mode's type, as `VioSetMode` set it (`VIOMODEINFO.fbType`).
    pub mode_kind: u8,
    /// The height of the screen's cells in pels, 8, 14 or 16: chosen by the
    /// text mode (`VioSetMode`, `vio_font::cell_height_for`, round nine C1).
    pub cell_h: u8,
    /// TTY output in UTF-8: a character's bytes received so far, as a
    /// write may end inside one (`vio_utf8.rs`).
    tty_utf8: super::vio_utf8::Utf8Assembler,
    /// Standard input carries key records from a parent's window
    /// (`WARPINE_KBD_RELAY`, `key_relay.rs`, ADR-0014 addendum).
    pub key_relay: bool,
}

impl Default for VioManager {
    fn default() -> Self { Self::new() }
}

impl VioManager {
    /// The standard text mode, 80 × 25.
    pub fn new() -> Self { Self::with_size(25, 80) }

    /// A screen of `rows` × `cols` cells.
    pub fn with_size(rows: u16, cols: u16) -> Self {
        let size = rows as usize * cols as usize;
        VioManager {
            buffer: vec![(' ', 0x07); size], // space with light gray on black
            raw_bytes: vec![b' '; size],
            rows,
            cols,
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            cursor_start: 14,
            cursor_end: 15,
            ansi_mode: true,
            ansi: AnsiParser::new(),
            rendition: Rendition::default(),
            saved_cursor: None,
            wrap: true,
            codepage: 437,
            stream: None,
            stdin_pending_lf: false,
            stdin_cooked_chars: 0,
            popup: None,
            scr_lock: None,
            kbd: super::vio_text::KbdState::default(),
            vio_state: super::vio_text::VioState::default(),
            ansi_reply: std::collections::VecDeque::new(),
            key_map: Default::default(),
            key_pending: Default::default(),
            error_stream: StreamText::default(),
            input_ended: Default::default(),
            lvb: None,
            fs_waits: Default::default(),
            font: None,
            mode_kind: super::vio_mode::VGMT_OTHER,
            cell_h: super::vio_font::FONT_CELL.1 as u8,
            tty_utf8: Default::default(),
            key_relay: false,
        }
    }

    /// The program runs without a window (ADR-0221): what it writes as a
    /// terminal's text goes to standard output too.
    pub fn open_streams(&mut self) { self.stream = Some(StreamText::default()); }

    /// The program's screen is a window: nothing goes to standard output.
    pub fn close_streams(&mut self) { self.stream = None; }

    /// Resize the virtual screen to `new_rows` × `new_cols`.
    ///
    /// Preserves as much of the existing buffer content as possible (top-left
    /// content is kept; new cells are initialised to space/attribute 0x07).
    /// Called by `VioSetMode`.
    pub fn resize(&mut self, new_rows: u16, new_cols: u16) {
        if self.rows == new_rows && self.cols == new_cols { return; }
        let new_size = new_rows as usize * new_cols as usize;
        let mut new_buf: Vec<(char, u8)> = vec![(' ', 0x07); new_size];
        let mut new_raw: Vec<u8> = vec![b' '; new_size];
        // Copy the top-left region that fits in both old and new dimensions.
        let copy_rows = self.rows.min(new_rows) as usize;
        let copy_cols = self.cols.min(new_cols) as usize;
        for r in 0..copy_rows {
            for c in 0..copy_cols {
                let src = r * self.cols as usize + c;
                let dst = r * new_cols as usize + c;
                new_buf[dst] = self.buffer[src];
                new_raw[dst] = self.raw_bytes[src];
            }
        }
        self.rows = new_rows;
        self.cols = new_cols;
        self.buffer = new_buf;
        self.raw_bytes = new_raw;
        // Clamp cursor to new boundaries.
        self.cursor_row = self.cursor_row.min(new_rows.saturating_sub(1));
        self.cursor_col = self.cursor_col.min(new_cols.saturating_sub(1));
    }

    /// Set a `cols × rows` text mode: its cells' height from the rows (or
    /// `vres`, the vertical resolution a program asked for), the screen
    /// resized. A program's font of another height is dropped, as its
    /// glyphs no longer fit the cells.
    pub fn set_text_mode(&mut self, rows: u16, cols: u16, vres: Option<u16>) {
        let dbcs = !super::locale::dbcs_lead_ranges(u32::from(self.codepage)).is_empty();
        let h = super::vio_font::cell_height_for(rows, vres, dbcs);
        if h != self.cell_h {
            self.cell_h = h;
            self.font = None;
        }
        self.resize(rows, cols);
    }

    /// The cursor as a new mode has it: at the top left, visible, in the
    /// cell's last two scan lines.
    pub fn home_cursor(&mut self) {
        (self.cursor_row, self.cursor_col, self.cursor_visible) = (0, 0, true);
        self.set_cursor_shape(self.cell_h.saturating_sub(2), self.cell_h.saturating_sub(1));
    }

    /// Set cursor scan-line shape (for `VioSetCurType`).
    pub fn set_cursor_shape(&mut self, start: u8, end: u8) {
        self.cursor_start = start;
        self.cursor_end = end;
    }

    /// Decode a single VIO byte to a Unicode char via the active codepage.
    pub(crate) fn decode_vio_byte(b: u8, cp: u32) -> char {
        if b < 0x80 { return b as char; }
        let s = super::codepage::cp_decode(&[b], cp);
        s.chars().next().unwrap_or(b as char)
    }

    /// Switch ANSI support on or off (`VioSetAnsi`); an unfinished escape
    /// sequence is dropped.
    pub fn set_ansi(&mut self, on: bool) {
        self.ansi_mode = on;
        self.ansi.reset();
    }

    /// The attribute TTY output is written with.
    pub fn tty_attr(&self) -> u8 { self.rendition.attr() }

    /// Write text as `VioWrtTTY` does, at the cursor, advancing it.
    ///
    /// CR, LF, backspace (non-destructive), BEL and TAB (to the next multiple
    /// of 8) are commands; the rest is text in the current ANSI attribute.
    /// While ANSI support is on, escape sequences are carried out — also when
    /// split across calls. Updates the screen; without a window the text goes
    /// to standard output too, in UTF-8, its escape sequences as they are.
    /// `cp` is the active OS/2 codepage used to decode non-ASCII bytes.
    pub fn write_tty(&mut self, text: &[u8], cp: u32) {
        self.track_tty(text, cp);
        if self.stream.is_none() { return; }
        let shown = self.host_text(1, text, cp);
        let mut stdout = io::stdout();
        // A reader that is gone is found by the program's own DosWrite.
        let _ = stdout.write_all(&shown).and_then(|()| stdout.flush());
    }

    /// `text`, written to the host's stream `stream` (1 or 2), as the stream
    /// takes it: a child's is read by OS/2 programs, its parent first, and
    /// stays in the codepage; the host's own is UTF-8, a character split over
    /// two writes put together (`DosWrite` and `VioWrtTTY` alike).
    pub(crate) fn host_text(&mut self, stream: u32, text: &[u8], cp: u32) -> Vec<u8> {
        if crate::text_screen::in_codepage(stream) { return text.to_vec(); }
        if stream == 2 { return self.error_stream.utf8(text, cp); }
        self.stream.get_or_insert_default().utf8(text, cp)
    }

    /// Whether the keyboard calls read lines typed at a terminal, which the
    /// host edits and echoes.
    pub(crate) fn typed_at_a_terminal(&self) -> bool {
        self.stream.is_some() && !self.key_relay && io::stdin().is_terminal()
    }

    /// Show what the user typed. Typed at a terminal, the host's line
    /// editing has shown it already: only the screen in memory follows.
    pub fn echo_typed(&mut self, text: &[u8], cp: u32) {
        if self.typed_at_a_terminal() {
            self.track_tty(text, cp);
        } else {
            self.write_tty(text, cp);
        }
    }

    /// `write_tty` that only updates the screen buffer and cursor, for
    /// console output whose bytes go to a host pipe or file unchanged: the
    /// screen the program reads back (`VioReadCellStr`, `VioGetCurPos`)
    /// stays the one it wrote.
    pub fn track_tty(&mut self, text: &[u8], cp: u32) {
        for &b in text {
            if !self.ansi_mode {
                self.tty_byte(b, cp);
                continue;
            }
            match self.ansi.feed(b) {
                Feed::Pending => {}
                Feed::Text(b) => self.tty_byte(b, cp),
                Feed::EscThen(b) => {
                    self.tty_byte(ESC, cp);
                    self.tty_byte(b, cp);
                }
                Feed::Sequence(csi) => {
                    self.flush_tty_utf8();
                    self.apply_csi(&csi);
                }
            }
        }
    }

    /// `write_tty` in attribute `attr` instead of the ANSI one (the built-in
    /// CMD.EXE's coloured prompt and messages); the ANSI rendition is kept.
    pub fn write_tty_attr(&mut self, text: &[u8], attr: u8, cp: u32) {
        let saved = self.rendition;
        self.rendition = Rendition::from_attr(attr);
        self.write_tty(text, cp);
        self.rendition = saved;
    }

    /// One TTY byte that is not part of an escape sequence.
    fn tty_byte(&mut self, ch: u8, cp: u32) {
        if matches!(ch, b'\n' | b'\r' | 0x08 | 0x07 | b'\t') {
            self.flush_tty_utf8();
        }
        match ch {
            b'\n' => {
                self.cursor_col = 0;
                self.line_feed();
            }
            b'\r' => self.cursor_col = 0,
            0x08 => self.cursor_col = self.cursor_col.saturating_sub(1),
            // BEL makes no sound.
            0x07 => {}
            b'\t' => {
                let next = (self.cursor_col / TAB_WIDTH + 1) * TAB_WIDTH;
                let spaces = next.min(self.cols).saturating_sub(self.cursor_col).max(1);
                for _ in 0..spaces {
                    self.put_tty_char(b' ', cp);
                }
            }
            _ => self.put_tty_char(ch, cp),
        }
    }

    /// Put one character at the cursor and advance, wrapping (or, with
    /// wrapping off, staying in the last column) and scrolling.
    fn put_tty_char(&mut self, ch: u8, cp: u32) {
        if self.rows == 0 || self.cols == 0 { return; }
        let attr = self.tty_attr();
        if cp == super::codepage::CP_UTF8 {
            let step = self.tty_utf8.feed(ch);
            if step.broken { self.put_tty_utf8(char::REPLACEMENT_CHARACTER, attr); }
            if let Some(c) = step.ch {
                self.put_tty_utf8(if c == '\x1b' { ESC_GLYPH } else { c }, attr);
            }
            return;
        }
        let decoded = Self::decode_vio_byte(ch, cp);
        self.cursor_row = self.cursor_row.min(self.rows - 1);
        self.cursor_col = self.cursor_col.min(self.cols - 1);
        let idx = self.cursor_row as usize * self.cols as usize + self.cursor_col as usize;
        if idx < self.buffer.len() {
            self.buffer[idx] = (decoded, attr);
            self.raw_bytes[idx] = ch;
        }
        if self.cursor_col + 1 < self.cols {
            self.cursor_col += 1;
        } else if self.wrap {
            self.cursor_col = 0;
            self.line_feed();
        }
        // Wrapping off: later characters overwrite the last column.
    }

    /// Show a UTF-8 sequence that a control character or an escape
    /// sequence cut short as U+FFFD.
    fn flush_tty_utf8(&mut self) {
        if self.tty_utf8.flush() {
            let attr = self.tty_attr();
            self.put_tty_utf8(char::REPLACEMENT_CHARACTER, attr);
        }
    }

    /// Move the cursor down a row, scrolling the screen at the bottom.
    pub(super) fn tty_line_feed(&mut self) { self.line_feed() }

    fn line_feed(&mut self) {
        if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        } else if self.rows > 0 {
            self.shift_up(0, self.rows - 1, 1, (' ', DEFAULT_ATTR), b' ');
            self.cursor_row = self.rows - 1;
        }
    }

    /// Carry out a complete ANSI control sequence.
    fn apply_csi(&mut self, csi: &Csi) {
        if self.rows == 0 || self.cols == 0 { return; }
        let (last_row, last_col) = (self.rows - 1, self.cols - 1);
        match (csi.private, csi.final_byte) {
            (None, b'A') => self.cursor_row = self.cursor_row.saturating_sub(csi.count(0)),
            (None, b'B') => self.cursor_row = self.cursor_row.saturating_add(csi.count(0)).min(last_row),
            (None, b'C') => self.cursor_col = self.cursor_col.saturating_add(csi.count(0)).min(last_col),
            (None, b'D') => self.cursor_col = self.cursor_col.saturating_sub(csi.count(0)),
            (None, b'H' | b'f') => {
                self.cursor_row = (csi.count(0) - 1).min(last_row);
                self.cursor_col = (csi.count(1) - 1).min(last_col);
            }
            (None, b's') => self.saved_cursor = Some((self.cursor_row, self.cursor_col)),
            (None, b'p') => {
                // Keyboard reassignment: no effect on the screen.
                if let Some((key, string)) = super::ansi::key_assignment(&csi.items) {
                    if string.is_empty() {
                        self.key_map.remove(&key);
                    } else if self.key_map.len() < super::ansi::MAX_KEY_ASSIGNMENTS || self.key_map.contains_key(&key) {
                        self.key_map.insert(key, string);
                    }
                }
            }
            (None, b'u') => {
                if let Some((r, c)) = self.saved_cursor {
                    self.cursor_row = r.min(last_row);
                    self.cursor_col = c.min(last_col);
                }
            }
            (None, b'J') if csi.param(0, 0) == ANSI_ED_SCREEN => {
                let attr = self.tty_attr();
                self.buffer.fill((' ', attr));
                self.raw_bytes.fill(b' ');
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            (None, b'K') if csi.param(0, 0) == 0 => {
                let attr = self.tty_attr();
                let start = self.cursor_row as usize * self.cols as usize + self.cursor_col as usize;
                let end = (self.cursor_row as usize + 1) * self.cols as usize;
                if end <= self.buffer.len() && start <= end {
                    self.buffer[start..end].fill((' ', attr));
                    self.raw_bytes[start..end].fill(b' ');
                }
            }
            (None, b'm') => {
                self.rendition.apply_sgr(&csi.params);
            }
            // Display modes: 0–3 are the 40 / 80 × 25 text modes (mono or
            // colour: the same here), set like VioSetMode and cleared; the
            // graphics modes 4–6 are not supported (a text-only console).
            (Some(_), b'h') if csi.param(0, 0) <= ANSI_MODE_LAST_TEXT => {
                let cols = if csi.param(0, 0) < ANSI_MODE_FIRST_80_COLS { 40 } else { 80 };
                self.set_text_mode(ANSI_MODE_ROWS, cols, None);
                let attr = self.tty_attr();
                self.buffer.fill((' ', attr));
                self.raw_bytes.fill(b' ');
                self.cursor_row = 0;
                self.cursor_col = 0;
            }
            (Some(_), b'h') if csi.param(0, 0) == ANSI_MODE_WRAP => self.wrap = true,
            (Some(_), b'l') if csi.param(0, 0) == ANSI_MODE_WRAP => self.wrap = false,
            // The cursor position report: `ESC[row;colR` (1-based) goes
            // into the keyboard input, as a program reads its answer there.
            (None, b'n') if csi.param(0, 0) == ANSI_DSR_CURSOR => {
                let report = format!("\x1b[{};{}R", self.cursor_row.min(last_row) + 1, self.cursor_col.min(last_col) + 1);
                if self.ansi_reply.len() + report.len() <= MAX_ANSI_REPLY {
                    self.ansi_reply.extend(report.bytes());
                }
            }
            // Graphics display modes 4–6 and keyboard reassignment
            // (ESC[...p) are not supported; other sequences are dropped.
            _ => log::debug!("ANSI: ignored sequence {:?}", csi),
        }
    }

    /// Scroll rows `top..=bottom` of the buffer up by `lines` (≥ 1), filling
    /// the vacated rows.
    fn shift_up(&mut self, top: u16, bottom: u16, lines: u16, fill_cell: (char, u8), fill_raw: u8) {
        if top > bottom || bottom >= self.rows || lines == 0 { return; }
        let cols = self.cols as usize;
        let lines = lines.min(bottom - top + 1);
        for row in top..(bottom + 1 - lines) {
            let dst = row as usize * cols;
            let src = (row + lines) as usize * cols;
            for c in 0..cols {
                if src + c < self.buffer.len() && dst + c < self.buffer.len() {
                    self.buffer[dst + c] = self.buffer[src + c];
                    self.raw_bytes[dst + c] = self.raw_bytes[src + c];
                }
            }
        }
        for row in (bottom + 1 - lines)..=bottom {
            let base = row as usize * cols;
            for c in 0..cols {
                if base + c < self.buffer.len() {
                    self.buffer[base + c] = fill_cell;
                    self.raw_bytes[base + c] = fill_raw;
                }
            }
        }
    }

    /// Clear the whole screen to blanks in `attr` and home the cursor (the
    /// built-in CMD.EXE's CLS).
    pub fn clear_screen(&mut self, attr: u8) {
        self.buffer.fill((' ', attr));
        self.raw_bytes.fill(b' ');
        self.cursor_row = 0;
        self.cursor_col = 0;
    }

    /// Write an attributed string at a specific position.
    /// `cp` is the active OS/2 codepage used to decode non-ASCII bytes.
    pub fn write_char_str_att(&mut self, row: u16, col: u16, text: &[u8], attr: u8, cp: u32) {
        if cp == super::codepage::CP_UTF8 {
            let start = self.cells_from(row, col, 0).start;
            self.write_utf8_att(start, text, attr);
            return;
        }
        let span = self.cells_from(row, col, text.len());
        for (idx, &ch) in span.zip(text) {
            self.buffer[idx] = (Self::decode_vio_byte(ch, cp), attr);
            self.raw_bytes[idx] = ch;
        }
    }

    /// The cells `n` writes from (row, col) on cover: on to the next rows,
    /// stopping at the end of the screen, as the CP Reference says of the
    /// VioWrt* calls ("continues at the beginning of the next line"; code
    /// review 2026-12-03: some stopped at the row's end).
    fn cells_from(&self, row: u16, col: u16, n: usize) -> std::ops::Range<usize> {
        let start = (row as usize * self.cols as usize + col as usize).min(self.buffer.len());
        start..start.saturating_add(n).min(self.buffer.len())
    }

    /// Fill N cells starting at (row, col) with a character+attribute pair.
    /// `cell.0` is already a decoded Unicode char (caller decodes via active codepage).
    /// `raw_byte` is the original guest byte, stored for the DBCS annotation pass.
    pub fn write_n_cell(&mut self, row: u16, col: u16, raw_byte: u8, cell: (char, u8), count: u16) {
        let span = self.cells_from(row, col, usize::from(count));
        for idx in span.clone() {
            self.buffer[idx] = cell;
            self.raw_bytes[idx] = raw_byte;
        }
        if u32::from(self.codepage) == super::codepage::CP_UTF8 { self.mend_utf8(span); }
    }

    /// Write (byte, attribute) cells from (row, col) onwards, continuing at the
    /// start of the next row and stopping at the end of the screen
    /// (`VioWrtCellStr`). Bytes are decoded in codepage `cp`; the raw bytes are
    /// kept for DBCS annotation.
    /// In UTF-8 a character's bytes are spread over several cells' bytes
    /// and fill one cell (two for a wide character, `vio_utf8.rs`).
    pub fn write_cell_str(&mut self, row: u16, col: u16, cells: &[(u8, u8)], cp: u32) {
        if cp == super::codepage::CP_UTF8 {
            let start = self.cells_from(row, col, 0).start;
            self.write_utf8_cells(start, cells);
            return;
        }
        self.write_byte_cells(row, col, cells, cp);
    }

    /// `write_cell_str` a byte a cell, also in UTF-8 (a byte that is no
    /// character there shows as U+FFFD): the logical video buffer's cells
    /// (`VioShowBuf`), whose places are the screen's.
    pub fn write_byte_cells(&mut self, row: u16, col: u16, cells: &[(u8, u8)], cp: u32) {
        let span = self.cells_from(row, col, cells.len());
        for (idx, &(raw, attr)) in span.zip(cells) {
            self.buffer[idx] = (Self::decode_vio_byte(raw, cp), attr);
            self.raw_bytes[idx] = raw;
        }
    }

    /// Show the screen in code page `cp` (`VioSetCp`, `DosSetProcessCp`):
    /// every cell's byte decoded again, as a hardware screen's code-page
    /// font would show it.
    pub fn set_codepage(&mut self, cp: u16) {
        if cp == self.codepage { return; }
        let utf8 = super::codepage::CP_UTF8;
        if u32::from(self.codepage) == utf8 || u32::from(cp) == utf8 {
            // A UTF-8 screen's cells have no byte to decode again: they keep
            // their characters (`vio_utf8.rs`).
            self.codepage = cp;
            self.recode_utf8(u32::from(cp));
            return;
        }
        self.codepage = cp;
        for (cell, &raw) in self.buffer.iter_mut().zip(&self.raw_bytes) {
            cell.0 = Self::decode_vio_byte(raw, u32::from(cp));
        }
    }

    /// Fill N attribute bytes starting at (row, col), preserving characters.
    pub fn write_n_attr(&mut self, row: u16, col: u16, attr: u8, count: u16) {
        let span = self.cells_from(row, col, usize::from(count));
        for idx in span {
            self.buffer[idx].1 = attr;
        }
    }

    /// Up to `n` cells from (row, col) on as the program wrote them: each
    /// its codepage byte (a DBCS character's lead and trail bytes in their
    /// two cells) and its attribute, continuing on the next line and
    /// stopping at the end of the screen (`VioReadCellStr`).
    /// In UTF-8 each cell gives its character's bytes, a wide character's
    /// tail cell none, up to `n` (byte, attribute) pairs.
    pub fn read_raw_cells(&self, row: u16, col: u16, n: usize) -> Vec<(u8, u8)> {
        if row >= self.rows || col >= self.cols { return Vec::new(); }
        if u32::from(self.codepage) == super::codepage::CP_UTF8 {
            return self.read_utf8(self.cells_from(row, col, 0).start, n);
        }
        self.cells_from(row, col, n).map(|idx| (self.raw_bytes[idx], self.buffer[idx].1)).collect()
    }

    /// Read cell string from the screen buffer.
    /// Returns decoded Unicode chars; callers must re-encode to the active codepage for guest writes.
    pub fn read_cell_str(&self, row: u16, col: u16, max_len: u16) -> Vec<(char, u8)> {
        let mut result = Vec::new();
        for c in (col..self.cols).take(max_len as usize / 2) {
            let idx = row as usize * self.cols as usize + c as usize;
            if idx < self.buffer.len() {
                result.push(self.buffer[idx]);
            }
        }
        result
    }

    /// Set the cursor's position, within the screen.
    pub fn set_cursor_pos(&mut self, row: u16, col: u16) {
        self.cursor_row = row.min(self.rows - 1);
        self.cursor_col = col.min(self.cols - 1);
    }

    /// Show or hide the cursor.
    pub fn set_cursor_type(&mut self, visible: bool) {
        self.cursor_visible = visible;
    }

    /// The next key of the host's standard input (`KbdCharIn`, `KbdPeek`,
    /// `KbdStringIn`, the built-in CMD.EXE): its bytes as characters, or the
    /// key records of a parent's window; keys reassigned by `ESC[…p` —
    /// characters and extended keys alike — read as their strings.
    pub fn read_key(&self) -> KeyInput {
        if let Some(b) = self.key_pending.borrow_mut().pop_front() {
            return KeyInput::Key(super::key_codes::char_key(b));
        }
        let key = if self.key_relay {
            // A parent's window's keys, scan codes and shift state kept.
            super::key_relay::read_record(KEY_RELAY_WAIT_MS)
        } else {
            self.host_byte().key()
        };
        let KeyInput::Key(key) = key else { return key };
        let assigned = if key.is_ext() { super::ansi::AnsiKey::Ext(key.scan) } else { super::ansi::AnsiKey::Char(key.ch) };
        if let Some((&first, rest)) = self.key_map.get(&assigned).and_then(|s| s.split_first()) {
            self.key_pending.borrow_mut().extend(rest);
            return KeyInput::Key(super::key_codes::char_key(first));
        }
        KeyInput::Key(key)
    }

    /// The next byte of standard input, and its end from then on.
    fn host_byte(&self) -> HostInput {
        if self.input_ended.get() { return HostInput::EndOfInput; }
        let input = read_host_byte();
        self.input_ended.set(input == HostInput::EndOfInput);
        input
    }

    /// Drop what was typed ahead at a terminal (`KbdFlushBuffer`), and the
    /// rest of a reassigned key's string. What a pipe or a file holds is
    /// data, not typing, and stays.
    pub(crate) fn drop_typed_ahead(&self) {
        /// More than a terminal's line discipline holds (4096 bytes).
        const MOST_TYPED: usize = 8192;
        self.key_pending.borrow_mut().clear();
        if !self.typed_at_a_terminal() { return; }
        for _ in 0..MOST_TYPED {
            if !matches!(self.host_byte(), HostInput::Byte(_)) { break; }
        }
    }

    /// Drop the rest of the line whose first key answered a question asked
    /// for one key: at a terminal its Enter would answer the next one.
    pub(crate) fn drop_rest_of_line(&self) {
        if !self.typed_at_a_terminal() { return; }
        while let KeyInput::Key(k) = self.read_key() {
            if k.ch == b'\r' { break; }
        }
    }
}

/// One byte of the host's standard input, with the end of its lines at a
/// terminal as the Enter key's CR (a pipe's or a file's bytes stay as they
/// are).
fn read_host_byte() -> HostInput {
    // Input left open with nothing in it (a pipe, a terminal nobody types
    // at) would block here, with the console's lock held.
    if super::npipe::poll_revents(libc::STDIN_FILENO, libc::POLLIN, STDIN_KEY_WAIT_MS) == 0 {
        return HostInput::Empty;
    }
    let mut buf = [0u8; 1];
    // SAFETY: reads at most one byte into a one-byte local buffer.
    let n = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr() as *mut libc::c_void, 1) };
    let retry = n < 0 && matches!(io::Error::last_os_error().kind(), io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock);
    if retry { return HostInput::Empty; }
    classify_read(n, buf[0], io::stdin().is_terminal())
}

/// Whether the host's standard input is data, a regular file or a pipe,
/// rather than a terminal or a device such as `/dev/null` (a program a
/// desktop starts): a window's program reads it on handle 0 then (round
/// eight C3).
pub fn host_stdin_is_data() -> bool {
    // SAFETY: fstat(2) on descriptor 0 into a zeroed local stat buffer.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: as above.
    if unsafe { libc::fstat(libc::STDIN_FILENO, &mut st) } != 0 { return false; }
    matches!(st.st_mode & libc::S_IFMT, libc::S_IFREG | libc::S_IFIFO)
}

/// How long a keyboard read waits for a byte of standard input before it
/// says there is none yet.
const STDIN_KEY_WAIT_MS: i32 = 20;

/// What a read of the host's standard input found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostInput {
    Byte(u8),
    /// Nothing yet (nothing in the pipe, no line typed, or a read to retry).
    Empty,
    /// The input's end (Ctrl+D at a terminal): no key will ever come.
    EndOfInput,
}

impl HostInput {
    /// The input as a key: a byte is a character's.
    pub(crate) fn key(self) -> KeyInput {
        match self {
            HostInput::Byte(b) => KeyInput::Key(super::key_codes::char_key(b)),
            HostInput::Empty => KeyInput::Empty,
            HostInput::EndOfInput => KeyInput::End,
        }
    }
}

/// What [`VioManager::read_key`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInput {
    Key(super::key_codes::Key),
    /// Nothing yet.
    Empty,
    /// The input's end.
    End,
}

/// Classify the result `n` of a one-byte `read(2)` of standard input that is
/// not one to retry: an input that only fails has ended.
fn classify_read(n: isize, byte: u8, stdin_is_terminal: bool) -> HostInput {
    match n {
        1 if stdin_is_terminal && byte == b'\n' => HostInput::Byte(b'\r'),
        1 => HostInput::Byte(byte),
        _ => HostInput::EndOfInput,
    }
}

/// TTY output on its way to standard output: the program's codepage as
/// UTF-8, a double-byte character whole also when two writes split it.
#[derive(Default)]
struct StreamText {
    /// A lead byte whose trail byte the next write brings.
    lead: Option<u8>,
}

impl StreamText {
    fn utf8(&mut self, text: &[u8], cp: u32) -> Vec<u8> {
        // Already UTF-8, and a stream puts split characters together.
        if cp == super::codepage::CP_UTF8 { return text.to_vec(); }
        let mut bytes: Vec<u8> = self.lead.take().into_iter().collect();
        bytes.extend_from_slice(text);
        let mut at = 0;
        while at < bytes.len() {
            let lead = super::locale::is_dbcs_lead_byte(bytes[at], cp);
            if lead && at + 1 == bytes.len() { self.lead = bytes.pop(); }
            at += if lead { 2 } else { 1 };
        }
        crate::api::doscalls::utf8_of(&bytes, cp).into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A character split over two writes reaches the host whole on either
    /// stream, each keeping its own half (`DosWrite` goes through this).
    #[test]
    fn a_split_character_is_whole_on_each_host_stream() {
        let mut vio = VioManager::new();
        vio.open_streams();
        assert_eq!(vio.host_text(1, b"\x82", 932), b"");
        assert_eq!(vio.host_text(2, b"err", 932), b"err", "the other stream's text is its own");
        assert_eq!(vio.host_text(1, b"\xA0", 932), "あ".as_bytes());
        let (a, b) = "é".as_bytes().split_at(1);
        assert_eq!([vio.host_text(2, a, 1208), vio.host_text(2, b, 1208)].concat(), "é".as_bytes());
    }

    #[test]
    fn stream_text_is_utf8_with_the_programs_own_sequences() {
        let mut s = StreamText::default();
        assert_eq!(s.utf8(b"a\x1b[1;31m\x9B\r\n", 850), "a\x1b[1;31mø\r\n".as_bytes());
        // あ in CP932 (0x82 0xA0), its bytes split over two writes.
        assert_eq!(s.utf8(b"a\x82", 932), b"a", "the lead waits for its trail");
        assert_eq!(s.utf8(b"", 932), b"");
        assert_eq!(s.utf8(b"\xA0b", 932), "あb".as_bytes());
        assert_eq!(s.utf8(b"\x82\xA0\x82\xA2", 932), "あい".as_bytes());
        // UTF-8 goes as it is, in whatever parts.
        assert_eq!(s.utf8(b"\xE3\x81", 1208), b"\xE3\x81");
        assert_eq!(s.utf8(b"\x82", 1208), b"\x82");
    }

    #[test]
    fn esc_p_reassigns_keys_without_touching_the_screen() {
        use super::super::ansi::AnsiKey;
        let mut v = VioManager::new();
        v.write_tty(b"\x1b[0;59;\"help\";13p\x1b[\"k\";\"OK\"p", 437);
        assert_eq!(v.key_map.get(&AnsiKey::Ext(59)).map(Vec::as_slice), Some(&b"help\r"[..]), "F1");
        assert_eq!(v.key_map.get(&AnsiKey::Char(b'k')).map(Vec::as_slice), Some(&b"OK"[..]));
        assert_eq!((v.cursor_row, v.cursor_col), (0, 0), "nothing written");
        v.write_tty(b"\x1b[107p", 437);
        assert!(!v.key_map.contains_key(&AnsiKey::Char(b'k')), "an empty string gives the key back");
    }

    #[test]
    fn a_code_page_change_decodes_the_screen_again() {
        let mut v = VioManager::new();
        v.write_char_str_att(0, 0, b"A\x9B", 0x07, 437);
        assert_eq!(v.buffer[1].0, '¢', "CP437 0x9B");
        v.set_codepage(850);
        assert_eq!(v.buffer[1].0, 'ø', "CP850 0x9B");
        assert_eq!(v.buffer[0].0, 'A');
    }

    /// `ESC[6n` puts `ESC[row;colR` (1-based) into the keyboard input and
    /// leaves the cursor; unanswered reports are bounded; other device
    /// status requests are ignored.
    #[test]
    fn the_cursor_position_report_goes_to_the_keyboard_input() {
        let mut v = VioManager::new();
        v.track_tty(b"\x1b[3;5H\x1b[6n", 437);
        assert_eq!(v.ansi_reply.iter().copied().collect::<Vec<u8>>(), b"\x1b[3;5R");
        assert_eq!((v.cursor_row, v.cursor_col), (2, 4), "the cursor stays");
        v.ansi_reply.clear();
        v.track_tty(b"\x1b[5n\x1b[n", 437);
        assert!(v.ansi_reply.is_empty(), "only 6 is answered");
        for _ in 0..MAX_ANSI_REPLY {
            v.track_tty(b"\x1b[6n", 437);
        }
        assert!(v.ansi_reply.len() <= MAX_ANSI_REPLY && !v.ansi_reply.is_empty(), "bounded");
    }

    #[test]
    fn test_decode_vio_byte_ascii() {
        assert_eq!(VioManager::decode_vio_byte(b'A', 437), 'A');
        assert_eq!(VioManager::decode_vio_byte(b' ', 850), ' ');
        assert_eq!(VioManager::decode_vio_byte(b'\n', 437), '\n');
    }

    #[test]
    fn test_decode_vio_byte_cp437_high() {
        // CP437 0x9C = '£' (pound sign)
        assert_eq!(VioManager::decode_vio_byte(0x9C, 437), '£');
    }

    #[test]
    fn test_decode_vio_byte_cp850_high() {
        // CP850 0xD0 = 'ð' (eth) — differs from CP437 0xD0 = '╨'
        let ch = VioManager::decode_vio_byte(0xD0, 850);
        assert_eq!(ch, 'ð', "CP850 0xD0 should decode to eth (ð), not CP437 box-drawing");
    }

    #[test]
    fn test_vio_manager_defaults() {
        let mgr = VioManager::new();
        assert!(mgr.rows >= 24);
        assert!(mgr.cols >= 80);
        assert_eq!(mgr.cursor_row, 0);
        assert_eq!(mgr.cursor_col, 0);
        assert!(mgr.cursor_visible);
        assert!(mgr.ansi_mode);
        assert_eq!(mgr.codepage, 437);
        assert_eq!(mgr.buffer.len(), mgr.rows as usize * mgr.cols as usize);
        assert_eq!(mgr.raw_bytes.len(), mgr.rows as usize * mgr.cols as usize);
    }

    #[test]
    fn test_screen_buffer_initial_content() {
        let mgr = VioManager::new();
        // All cells should be space with attribute 0x07
        for &(ch, attr) in &mgr.buffer {
            assert_eq!(ch, ' ');
            assert_eq!(attr, 0x07);
        }
    }

    /// Code review 2026-12-08: raw cells are the bytes written, a DBCS
    /// character's lead and trail each in its cell, wrap to the next line
    /// and stop at the end of the screen; a start outside it reads none.
    #[test]
    fn raw_cells_are_the_bytes_written() {
        let mut mgr = VioManager::new();
        let (rows, cols) = (mgr.rows, mgr.cols);
        mgr.write_cell_str(0, cols - 1, &[(0x82, 0x1E), (0xA0, 0x1E), (b'x', 0x07)], 932);
        assert_eq!(mgr.read_raw_cells(0, cols - 1, 3), vec![(0x82, 0x1E), (0xA0, 0x1E), (b'x', 0x07)]);
        assert_eq!(mgr.read_raw_cells(rows - 1, cols - 2, 10).len(), 2, "the end of the screen");
        assert!(mgr.read_raw_cells(rows, 0, 4).is_empty());
        assert!(mgr.read_raw_cells(0, cols, 4).is_empty());
    }

    #[test]
    fn test_read_cell_str() {
        let mut mgr = VioManager::new();
        let cols = mgr.cols as usize;
        mgr.buffer[cols + 5] = ('X', 0x1F); // row 1, col 5
        mgr.buffer[cols + 6] = ('Y', 0x2A); // row 1, col 6

        let cells = mgr.read_cell_str(1, 5, 4); // 4 bytes = 2 cells
        assert_eq!(cells.len(), 2);
        assert_eq!(cells[0], ('X', 0x1F));
        assert_eq!(cells[1], ('Y', 0x2A));
    }

    /// A string `ESC[…p` gave a key comes before standard input.
    #[test]
    fn reassigned_strings_come_first() {
        let mgr = VioManager::new();
        mgr.key_pending.borrow_mut().extend(b"ab");
        assert_eq!(mgr.read_key(), KeyInput::Key(super::super::key_codes::char_key(b'a')));
        assert_eq!(mgr.read_key(), KeyInput::Key(super::super::key_codes::char_key(b'b')));
    }

    #[test]
    fn test_resize_expands_buffer() {
        let mut mgr = VioManager::new();
        mgr.resize(50, 132);
        assert_eq!(mgr.rows, 50);
        assert_eq!(mgr.cols, 132);
        assert_eq!(mgr.buffer.len(), 50 * 132);
        // New cells default to space with attribute 0x07
        assert_eq!(mgr.buffer[0], (' ', 0x07));
    }

    #[test]
    fn test_resize_shrinks_and_preserves_content() {
        let mut mgr = VioManager::new();
        // Seed row 0, col 0 with 'X', attr 0x4F
        mgr.buffer[0] = ('X', 0x4F);
        mgr.resize(10, 40);
        assert_eq!(mgr.rows, 10);
        assert_eq!(mgr.cols, 40);
        assert_eq!(mgr.buffer[0], ('X', 0x4F), "top-left cell preserved");
    }

    #[test]
    fn test_resize_clamps_cursor() {
        let mut mgr = VioManager::new();
        mgr.cursor_row = 24;
        mgr.cursor_col = 79;
        mgr.resize(5, 10);
        assert!(mgr.cursor_row < 5,  "cursor_row must be within new bounds");
        assert!(mgr.cursor_col < 10, "cursor_col must be within new bounds");
    }

    #[test]
    fn test_resize_noop_same_dimensions() {
        let mut mgr = VioManager::new();
        let orig_rows = mgr.rows;
        let orig_cols = mgr.cols;
        let orig_len  = mgr.buffer.len();
        mgr.resize(orig_rows, orig_cols);
        assert_eq!(mgr.buffer.len(), orig_len, "noop resize must not reallocate");
    }

    // ── ANSI escape sequences in TTY output ─────────────────────────────────

    /// An 80×25 screen.
    fn screen() -> VioManager { VioManager::new() }

    fn row_text(m: &VioManager, row: usize, n: usize) -> String {
        let cols = m.cols as usize;
        m.buffer[row * cols..row * cols + n].iter().map(|c| c.0).collect()
    }

    #[test]
    fn test_tty_clear_screen_uses_the_ansi_attribute_and_homes() {
        let mut m = screen();
        m.write_tty(b"abc\r\ndef\x1b[44m\x1b[2J", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (0, 0));
        assert!(m.buffer.iter().all(|&c| c == (' ', 0x17)), "blank in light grey on blue");
        // ESC[J and ESC[1J are not documented for OS/2: ignored.
        m.write_tty(b"x\x1b[J\x1b[1J", 437);
        assert_eq!(m.buffer[0], ('x', 0x17));
    }

    #[test]
    fn test_tty_cursor_moves_are_clamped() {
        let mut m = screen();
        m.write_tty(b"\x1b[30;100H", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (24, 79));
        m.write_tty(b"\x1b[0;0f", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (0, 0));
        m.write_tty(b"\x1b[5B\x1b[7C\x1b[2A\x1b[3D", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (3, 4));
        m.write_tty(b"\x1b[9999A\x1b[9999D", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (0, 0));
    }

    #[test]
    fn test_tty_save_and_restore_cursor() {
        let mut m = screen();
        m.write_tty(b"\x1b[u", 437); // nothing saved: stays
        assert_eq!((m.cursor_row, m.cursor_col), (0, 0));
        m.write_tty(b"\x1b[4;6H\x1b[s\x1b[H\x1b[u", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (3, 5));
    }

    #[test]
    fn test_tty_erase_line_from_the_cursor() {
        let mut m = screen();
        m.write_tty(b"ABCDEF\r\nGHI\x1b[1;3H\x1b[K", 437);
        assert_eq!(row_text(&m, 0, 6), "AB    ");
        assert_eq!(row_text(&m, 1, 3), "GHI", "the next row is untouched");
        assert_eq!((m.cursor_row, m.cursor_col), (0, 2));
    }

    #[test]
    fn test_tty_sgr_colours_the_following_text() {
        let mut m = screen();
        m.write_tty(b"\x1b[1;33;41mY\x1b[0mn", 437);
        assert_eq!(m.buffer[0], ('Y', 0x4E));
        assert_eq!(m.buffer[1], ('n', 0x07));
    }

    #[test]
    fn test_tty_sequence_split_across_writes() {
        let mut m = screen();
        m.write_tty(b"ab\x1b", 437);
        m.write_tty(b"[3", 437);
        m.write_tty(b";4Hc", 437);
        assert_eq!(row_text(&m, 0, 3), "ab ", "no part of the sequence is shown");
        assert_eq!(m.buffer[2 * 80 + 3].0, 'c');
    }

    #[test]
    fn test_tty_ansi_off_shows_the_sequence() {
        let mut m = screen();
        m.write_tty(b"\x1b", 437); // an unfinished sequence…
        m.set_ansi(false);          // …is dropped
        m.write_tty(b"\x1b[2J", 437);
        assert_eq!(row_text(&m, 0, 4), "\u{1b}[2J");
        m.set_ansi(true);
        m.write_tty(b"\x1bQ", 437); // a lone ESC is a character
        assert_eq!(row_text(&m, 0, 6), "\u{1b}[2J\u{1b}Q");
    }

    #[test]
    fn test_tty_wrap_mode_and_scrolling() {
        let mut m = screen();
        m.write_tty(b"\x1b[=7l\x1b[1;79HABC", 437);
        assert_eq!(row_text(&m, 0, 80).trim_end(), format!("{}AC", " ".repeat(78)));
        assert_eq!((m.cursor_row, m.cursor_col), (0, 79));
        m.write_tty(b"\x1b[=7h\x1b[25;80HXY", 437);
        // Wrapping past the bottom row scrolls the screen up one row.
        assert_eq!(m.buffer[23 * 80 + 79].0, 'X');
        assert_eq!(m.buffer[24 * 80].0, 'Y');
        assert_eq!((m.cursor_row, m.cursor_col), (24, 1));
    }

    #[test]
    fn test_tty_display_modes_set_the_text_size() {
        let mut m = screen();
        m.write_tty(b"\x1b[5;5Hold\x1b[=1h", 437);
        assert_eq!((m.rows, m.cols), (25, 40), "mode 1: 40 x 25");
        assert_eq!((m.cursor_row, m.cursor_col), (0, 0), "cleared, home");
        assert!(m.buffer.iter().all(|c| c.0 == ' '));
        m.write_tty(b"\x1b[=3hX", 437);
        assert_eq!((m.rows, m.cols), (25, 80), "mode 3: 80 x 25");
        assert_eq!(m.buffer[0].0, 'X');
        m.write_tty(b"\x1b[=6h", 437);
        assert_eq!((m.rows, m.cols, m.buffer[0].0), (25, 80, 'X'), "a graphics mode changes nothing");
    }

    #[test]
    fn test_tty_tab_and_backspace() {
        let mut m = screen();
        m.write_tty(b"ab\tc\x08\x08d", 437);
        assert_eq!(row_text(&m, 0, 9), "ab     dc");
        m.write_tty(b"\x1b[1;80H\t", 437);
        assert_eq!((m.cursor_row, m.cursor_col), (1, 0), "a tab in the last column wraps");
    }

    #[test]
    fn test_tty_attr_override_keeps_the_ansi_rendition() {
        let mut m = screen();
        m.write_tty(b"\x1b[32m", 437);
        m.write_tty_attr(b"E", 0x0C, 437);
        m.write_tty(b"g", 437);
        assert_eq!(m.buffer[0], ('E', 0x0C));
        assert_eq!(m.buffer[1], ('g', 0x02));
    }

    #[test]
    fn test_clear_screen_homes_the_cursor() {
        let mut m = screen();
        m.write_tty(b"hello\r\nworld", 437);
        m.clear_screen(0x1F);
        assert_eq!((m.cursor_row, m.cursor_col), (0, 0));
        assert!(m.buffer.iter().all(|&c| c == (' ', 0x1F)));
    }

    #[test]
    fn test_classify_read_tells_end_of_input_from_no_key() {
        assert_eq!(classify_read(1, b'x', false), HostInput::Byte(b'x'));
        assert_eq!(classify_read(1, b'\n', false), HostInput::Byte(b'\n'), "data as it is");
        assert_eq!(classify_read(1, b'\n', true), HostInput::Byte(b'\r'), "Enter at a terminal");
        assert_eq!(classify_read(0, 0, false), HostInput::EndOfInput);
        assert_eq!(classify_read(0, 0, true), HostInput::EndOfInput, "Ctrl+D");
        assert_eq!(classify_read(-1, 0, false), HostInput::EndOfInput, "an input that fails gives no key");
    }
}
