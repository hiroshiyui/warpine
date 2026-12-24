// SPDX-License-Identifier: GPL-3.0-or-later
//
// The built-in CMD.EXE's line editor: keys from its window, a parent's
// window or standard input, backspace, Esc and the history.

use super::*;

/// How long the line editor waits for a key before it looks again at
/// whether the process is ending (it is woken for both): the keyboard
/// calls' safety net.
use super::super::kbdcalls::KEY_WAIT_SAFETY;
use super::super::signals::CTRL_C;

impl CmdShell {
    // ── Keyboard input ───────────────────────────────────────────────────────

    /// Block until a key is available. Returns `None` only on shutdown.
    pub(super) fn read_key(&self) -> Option<KbdKeyInfo> {
        if self.shared.use_sdl_text.load(Ordering::Relaxed) {
            let mut queue = self.shared.kbd_queue.lock().unwrap();
            loop {
                if self.shared.exit_requested.load(Ordering::Relaxed) {
                    return None;
                }
                if let Some(ki) = crate::loader::key_relay::take_key(&self.shared, &mut queue) {
                    return Some(ki);
                }
                // A key (the window's input) and the process's end
                // (`signals::request_exit`) both notify the condvar: the
                // timeout is only a safety net, so an idle prompt does not
                // wake 20 times a second (measured 2026-12-09).
                let (q, _) = self.shared.kbd_cond
                    .wait_timeout(queue, KEY_WAIT_SAFETY)
                    .unwrap();
                queue = q;
            }
        } else {
            // A parent's window's keys, as records with their scan codes
            // (ADR-0014 addendum), or standard input as characters; its end
            // ends the shell.
            let since = std::time::Instant::now();
            loop {
                if self.shared.exit_requested.load(Ordering::Relaxed) {
                    return None;
                }
                if crate::loader::host_signal::take_interrupt() {
                    return Some(KbdKeyInfo { ch: CTRL_C, scan: 0, state: 0 });
                }
                let key = self.shared.console_mgr.lock_or_recover().read_key();
                match key {
                    crate::loader::console::KeyInput::Key(k) => return Some(KbdKeyInfo { ch: k.ch, scan: k.scan, state: k.state }),
                    crate::loader::console::KeyInput::Empty =>
                        std::thread::sleep(crate::loader::interrupt::pause_between_looks(since)),
                    crate::loader::console::KeyInput::End => return None,
                }
            }
        }
    }

    /// The key that answers a question asked for one key. At a terminal it
    /// comes with the rest of its line, which is dropped.
    pub(super) fn read_answer(&self) -> Option<KbdKeyInfo> {
        use crate::loader::kbd_reading::{reads, How};
        reads(&self.shared, How::Keys);
        let key = self.read_key()?;
        if key.ch != 0x0D && key.ch != CTRL_C && !self.shared.use_sdl_text.load(Ordering::Relaxed) {
            self.shared.console_mgr.lock_or_recover().drop_rest_of_line();
        }
        Some(key)
    }

    /// Read a full line with basic line-editing: backspace, history (↑/↓), Esc
    /// to clear, and Enter to submit.
    pub(super) fn read_line(&mut self) -> ReadResult {
        // Check non-kbd input source first.
        self.drain_pipe_input();
        {
            let mut src = self.input_source.borrow_mut();
            if let InputSource::Data(ref mut data) = *src {
                if data.is_empty() { return ReadResult::Eof; }
                let end = data.iter().position(|&b| b == b'\n').map_or(data.len(), |i| i + 1);
                let line: Vec<u8> = data.drain(..end).collect();
                // Piped and redirected input is in the process codepage, as
                // the programs and files that wrote it (code review
                // 2026-12-04: it was read as UTF-8, `é` of CP850 becoming
                // U+FFFD).
                let line = super::super::codepage::cp_decode(&line, self.codepage());
                return ReadResult::Line(line.trim_end_matches(['\r', '\n']).to_string());
            }
        }

        crate::loader::kbd_reading::reads(&self.shared, crate::loader::kbd_reading::How::Line);
        let mut line = String::new();
        // A DBCS lead byte waiting for its trail byte (the keyboard sends a
        // double-byte character as two keys).
        let mut lead: Option<u8> = None;
        // A Ctrl+C the last command's program took is not this line's.
        let _ = crate::loader::host_signal::take_interrupt();
        self.interrupted.set(false);
        let mut hist_idx = self.history.len(); // past-end = "no history entry"

        loop {
            let Some(ki) = self.read_key() else {
                return ReadResult::Eof;
            };
            // A lead byte followed by anything but a character is dropped.
            if ki.ch < 0x20 { lead = None; }

            // Ctrl+C typed at a terminal: the line is dropped (the host has
            // dropped what it held of it).
            if ki.ch == CTRL_C {
                self.writeln("");
                self.interrupted.set(true);
                return ReadResult::Line(String::new());
            }

            // Enter
            if ki.ch == 0x0D || ki.scan == SCAN_ENTER {
                self.echo_typed(b"\r\n");
                return ReadResult::Line(line);
            }

            // Backspace
            if ki.ch == 0x08 || ki.scan == SCAN_BACKSPACE {
                if let Some(c) = line.pop() {
                    self.erase_input(c.encode_utf8(&mut [0; 4]));
                }
                continue;
            }

            // Escape — clear current line
            if ki.ch == 0x1B || ki.scan == SCAN_ESCAPE {
                self.erase_input(&line);
                line.clear();
                hist_idx = self.history.len();
                continue;
            }

            // Up arrow — older history
            if ki.scan == SCAN_UP {
                if hist_idx > 0 {
                    hist_idx -= 1;
                    self.replace_input(&mut line, &self.history[hist_idx].clone());
                }
                continue;
            }

            // Down arrow — newer history
            if ki.scan == SCAN_DOWN {
                if hist_idx < self.history.len() {
                    hist_idx += 1;
                    let replacement = if hist_idx < self.history.len() {
                        self.history[hist_idx].clone()
                    } else {
                        String::new()
                    };
                    self.replace_input(&mut line, &replacement);
                }
                continue;
            }

            // A character: a byte of the console's codepage (code review
            // 2026-12-04: it was taken as Latin-1, so CP850's `é`, 0x82,
            // became U+0082).
            if ki.ch >= 0x20 {
                let cp = self.codepage();
                let bytes = match lead.take() {
                    Some(l) => vec![l, ki.ch],
                    None if super::super::locale::is_dbcs_lead_byte(ki.ch, cp) => { lead = Some(ki.ch); continue; }
                    None => vec![ki.ch],
                };
                line.push_str(&super::super::codepage::cp_decode(&bytes, cp));
                self.echo_typed(&bytes);
            }
        }
    }

    /// Show what was typed (`VioManager::echo_typed`), or write it where the
    /// output goes.
    fn echo_typed(&self, bytes: &[u8]) {
        if matches!(*self.output_sink.borrow(), OutputSink::Vio) {
            self.shared.console_mgr.lock_or_recover().echo_typed(bytes, self.codepage());
        } else {
            self.write_out(bytes);
        }
    }

    /// Erase `text` from the display: one cell per byte it takes in the
    /// console's codepage (a double-byte character takes two).
    fn erase_input(&self, text: &str) {
        for _ in 0..super::super::codepage::cp_encode(text, self.codepage()).len() {
            self.echo_typed(b"\x08 \x08");
        }
    }

    /// Erase `current` from the display and replace it with `new_text`.
    pub(super) fn replace_input(&self, current: &mut String, new_text: &str) {
        self.erase_input(current);
        *current = new_text.to_string();
        self.write_text(current, ATTR_NORMAL);
    }

    // ── History ───────────────────────────────────────────────────────────────

    pub(super) fn history_push(&mut self, line: String) {
        // Don't add duplicates of the most recent entry.
        if self.history.last().map(|s| s.as_str()) == Some(line.as_str()) {
            return;
        }
        if self.history.len() >= HISTORY_SIZE {
            self.history.remove(0);
        }
        self.history.push(line);
    }
}
