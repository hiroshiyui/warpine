// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's keys and text for a VIO program: SDL key events as OS/2
//! characters, scan codes and shift states in `SharedState::kbd_queue`, which
//! `KbdCharIn` and `DosRead` read. Used by the VIO window.

use std::sync::atomic::Ordering;

use crate::loader::ansi::AnsiKey;
use crate::loader::{KbdKeyInfo, MutexExt, SharedState};

/// A key press for a VIO program (`KbdCharIn`): the character, scan code and
/// shift state go into `kbd_queue`. Pure modifier keys are not delivered —
/// OS/2 reports their state with the next real keystroke. Used by the text
/// window and the VIO window on the PM desktop.
pub fn kbd_key_down(shared: &SharedState, kc: sdl3::keyboard::Keycode, sc: sdl3::keyboard::Scancode,
                    keymod: sdl3::keyboard::Mod) {
    use sdl3::keyboard::{Keycode, Mod as KeyMod};
    use crate::gui::sdl_renderer::sdl_scancode_to_os2;
    use crate::loader::key_codes::{lock_bits, KBDSTF_LOCKS};
    // The host's Caps / Num / Scroll Lock, in KbdGetStatus's shift state
    // and every key's (lock keys included: their press changes it).
    let locks = lock_bits(keymod.contains(KeyMod::CAPSMOD), keymod.contains(KeyMod::NUMMOD),
                          keymod.contains(KeyMod::SCROLLMOD));
    {
        let mut console = shared.console_mgr.lock_or_recover();
        console.kbd.shift = (console.kbd.shift & !KBDSTF_LOCKS) | locks;
    }
    if matches!(kc,
        Keycode::LShift | Keycode::RShift |
        Keycode::LCtrl  | Keycode::RCtrl  |
        Keycode::LAlt   | Keycode::RAlt   |
        Keycode::CapsLock | Keycode::NumLockClear | Keycode::ScrollLock |
        Keycode::LGui   | Keycode::RGui
    ) {
        return;
    }
    // Ctrl+C and Ctrl+Break are signal exceptions for the program, not
    // keystrokes (the KBD subsystem's ASCII mode).
    let ctrl = keymod.intersects(KeyMod::LCTRLMOD | KeyMod::RCTRLMOD);
    if let Some(signal) = crate::loader::signals::key_signal(
        ctrl, kc == Keycode::C, kc == Keycode::Pause, kc == Keycode::Cancel) {
        crate::loader::signals::post_signal(shared, signal);
        return;
    }
    use crate::loader::key_codes::{named_from_set1, named_key, KBDSTF_ALT, KBDSTF_CONTROL, KBDSTF_LEFTSHIFT};
    let ch = host_layout_char(sc, keymod).unwrap_or_else(|| sdl_keycode_to_text_char(kc, keymod));
    let (shift, ctrl, alt) = (keymod.intersects(KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD),
                              keymod.intersects(KeyMod::LCTRLMOD | KeyMod::RCTRLMOD),
                              keymod.intersects(KeyMod::LALTMOD | KeyMod::RALTMOD));
    // An extended key's code is the BIOS's, with its modifiers (Shift+F1
    // 0x54, F11 0x85 …), as a terminal's keys are (key_codes.rs).
    let mut scan = sdl_scancode_to_os2(sc);
    if ch == 0
        && let Some(k) = named_from_set1(scan).and_then(|n| named_key(n, u8::from(shift) | u8::from(alt) << 1 | u8::from(ctrl) << 2)) {
        scan = k.scan;
    }
    // KBDSTF_* (bsesub.h): Shift was reported as Alt's bit and Alt as
    // left Shift's before.
    let mut state: u16 = locks;
    if shift { state |= KBDSTF_LEFTSHIFT; }
    if ctrl  { state |= KBDSTF_CONTROL; }
    if alt   { state |= KBDSTF_ALT; }
    // A key reassigned by `ESC[…p` types its string instead.
    let key = if crate::loader::kbd_line::is_extended(ch, scan) { AnsiKey::Ext(scan) } else { AnsiKey::Char(ch) };
    let string = shared.console_mgr.lock_or_recover().key_map.get(&key).cloned();
    let time = crate::loader::stubs::ms_count();
    {
        let mut queue = shared.kbd_queue.lock_or_recover();
        match string {
            Some(string) => queue.extend(string.into_iter().map(|b| KbdKeyInfo { ch: b, scan: 0, state: 0, time })),
            None => queue.push_back(KbdKeyInfo { ch, scan, state, time }),
        }
    }
    // Every reader: a string may be several keys, for several waiting
    // threads (code review 2026-12-10).
    shared.kbd_cond.notify_all();
}

/// Text from SDL `TextInput` for a VIO program. Single ASCII characters
/// already came with their key press ([`kbd_key_down`]); anything else
/// (IME-composed CJK, accented letters) is encoded in the active codepage and
/// queued byte by byte with scan code 0.
pub fn kbd_text_input(shared: &SharedState, text: &str) {
    use crate::loader::codepage::cp_encode;
    if text.is_empty() || (text.len() == 1 && text.as_bytes()[0] < 0x80) {
        return;
    }
    let cp = shared.active_codepage.load(Ordering::Relaxed);
    let time = crate::loader::stubs::ms_count();
    {
        let mut q = shared.kbd_queue.lock_or_recover();
        for byte in cp_encode(text, cp) {
            q.push_back(KbdKeyInfo { ch: byte, scan: 0, state: 0, time });
        }
    }
    shared.kbd_cond.notify_all();
}

/// The printable ASCII character the host's keyboard layout gives scan
/// code `sc` with Shift and Caps Lock (`SDL_GetKeyFromScancode`), so symbol
/// keys type what a non-US keyboard shows (ADR-0139); `None` with Ctrl or
/// Alt held, for a capital letter (SDL has no key codes for them) or a key
/// without one: then [`sdl_keycode_to_text_char`].
fn host_layout_char(sc: sdl3::keyboard::Scancode, keymod: sdl3::keyboard::Mod) -> Option<u8> {
    use sdl3::keyboard::{Keycode, Mod as KeyMod};
    if keymod.intersects(KeyMod::LCTRLMOD | KeyMod::RCTRLMOD | KeyMod::LALTMOD | KeyMod::RALTMOD) { return None; }
    let mods = keymod & (KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD | KeyMod::CAPSMOD);
    let kc = Keycode::from_scancode(sc, sdl3::sys::keycode::SDL_Keymod(mods.bits()), false)?;
    let c = kc.to_ll().0;
    (0x21..=0x7E).contains(&c).then_some(c as u8)
}

/// Convert an SDL `Keycode` + modifier flags to an OS/2 ASCII character byte.
///
/// Returns 0x00 for pure extended/navigation keys (arrows, F-keys, etc.).
fn sdl_keycode_to_text_char(kc: sdl3::keyboard::Keycode, mods: sdl3::keyboard::Mod) -> u8 {
    use sdl3::keyboard::{Keycode, Mod as KeyMod};

    let shifted = mods.intersects(KeyMod::LSHIFTMOD | KeyMod::RSHIFTMOD);
    let ctrl    = mods.intersects(KeyMod::LCTRLMOD  | KeyMod::RCTRLMOD);

    if ctrl {
        if let Some(c) = keycode_to_alpha(kc) {
            return c as u8 - b'a' + 1; // Ctrl+A..Z → 0x01..0x1A
        }
        return 0;
    }

    match kc {
        Keycode::Return | Keycode::KpEnter => 0x0D,
        Keycode::Backspace => 0x08,
        Keycode::Tab       => 0x09,
        Keycode::Escape    => 0x1B,
        Keycode::Space     => b' ',
        _ => {
            if let Some(c) = keycode_to_alpha(kc) {
                // Caps Lock turns letters only, Shift back (as KbdXlate).
                let caps = mods.contains(KeyMod::CAPSMOD);
                if shifted != caps { c.to_ascii_uppercase() as u8 } else { c as u8 }
            } else {
                keycode_to_digit_or_symbol(kc, shifted).unwrap_or(0x00)
            }
        }
    }
}

fn keycode_to_alpha(kc: sdl3::keyboard::Keycode) -> Option<char> {
    use sdl3::keyboard::Keycode;
    match kc {
        Keycode::A => Some('a'), Keycode::B => Some('b'), Keycode::C => Some('c'),
        Keycode::D => Some('d'), Keycode::E => Some('e'), Keycode::F => Some('f'),
        Keycode::G => Some('g'), Keycode::H => Some('h'), Keycode::I => Some('i'),
        Keycode::J => Some('j'), Keycode::K => Some('k'), Keycode::L => Some('l'),
        Keycode::M => Some('m'), Keycode::N => Some('n'), Keycode::O => Some('o'),
        Keycode::P => Some('p'), Keycode::Q => Some('q'), Keycode::R => Some('r'),
        Keycode::S => Some('s'), Keycode::T => Some('t'), Keycode::U => Some('u'),
        Keycode::V => Some('v'), Keycode::W => Some('w'), Keycode::X => Some('x'),
        Keycode::Y => Some('y'), Keycode::Z => Some('z'),
        _ => None,
    }
}

fn keycode_to_digit_or_symbol(kc: sdl3::keyboard::Keycode, shifted: bool) -> Option<u8> {
    use sdl3::keyboard::Keycode;
    Some(match kc {
        Keycode::_0 => if shifted { b')' } else { b'0' },
        Keycode::_1 => if shifted { b'!' } else { b'1' },
        Keycode::_2 => if shifted { b'@' } else { b'2' },
        Keycode::_3 => if shifted { b'#' } else { b'3' },
        Keycode::_4 => if shifted { b'$' } else { b'4' },
        Keycode::_5 => if shifted { b'%' } else { b'5' },
        Keycode::_6 => if shifted { b'^' } else { b'6' },
        Keycode::_7 => if shifted { b'&' } else { b'7' },
        Keycode::_8 => if shifted { b'*' } else { b'8' },
        Keycode::_9 => if shifted { b'(' } else { b'9' },
        Keycode::Kp0 => b'0', Keycode::Kp1 => b'1', Keycode::Kp2 => b'2',
        Keycode::Kp3 => b'3', Keycode::Kp4 => b'4', Keycode::Kp5 => b'5',
        Keycode::Kp6 => b'6', Keycode::Kp7 => b'7', Keycode::Kp8 => b'8',
        Keycode::Kp9 => b'9',
        Keycode::KpPeriod   => b'.', Keycode::KpPlus     => b'+',
        Keycode::KpMinus    => b'-', Keycode::KpMultiply => b'*',
        Keycode::KpDivide   => b'/',
        Keycode::Minus        => if shifted { b'_' } else { b'-' },
        Keycode::Equals       => if shifted { b'+' } else { b'=' },
        Keycode::LeftBracket  => if shifted { b'{' } else { b'[' },
        Keycode::RightBracket => if shifted { b'}' } else { b']' },
        Keycode::Backslash    => if shifted { b'|' } else { b'\\' },
        Keycode::Semicolon    => if shifted { b':' } else { b';' },
        Keycode::Apostrophe        => if shifted { b'"' } else { b'\'' },
        Keycode::Comma        => if shifted { b'<' } else { b',' },
        Keycode::Period       => if shifted { b'>' } else { b'.' },
        Keycode::Slash        => if shifted { b'?' } else { b'/' },
        Keycode::Grave    => if shifted { b'~' } else { b'`' },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn make_shared() -> Arc<SharedState> {
        crate::loader::Loader::new_mock().get_shared()
    }

    // Modifier-only keys must not appear as characters (would output raw scan
    // code bytes like 0x2A='*' for LShift or 0x36='6' for RShift).
    #[test]
    fn modifier_keys_yield_no_char() {
        use sdl3::keyboard::{Keycode, Mod as KeyMod};
        let shift_mod = KeyMod::LSHIFTMOD;
        for kc in [Keycode::LShift, Keycode::RShift, Keycode::LCtrl, Keycode::RCtrl,
                   Keycode::LAlt,   Keycode::RAlt,   Keycode::CapsLock] {
            let ch = sdl_keycode_to_text_char(kc, shift_mod);
            assert_eq!(ch, 0x00, "{:?} should produce ch=0x00, got 0x{:02X}", kc, ch);
        }
    }

    /// Symbols come from the host's layout with Shift (SDL's default US
    /// keymap here).
    #[test]
    fn host_layout_gives_shifted_symbols() {
        use sdl3::keyboard::{Mod as KeyMod, Scancode};
        assert_eq!(host_layout_char(Scancode::_7, KeyMod::LSHIFTMOD), Some(b'&'));
        assert_eq!(host_layout_char(Scancode::Slash, KeyMod::NOMOD), Some(b'/'));
        // Capitals are no SDL key codes: letters fall back to
        // sdl_keycode_to_text_char, which applies Shift and Caps Lock.
        assert_eq!(host_layout_char(Scancode::A, KeyMod::CAPSMOD), None);
        assert_eq!(host_layout_char(Scancode::A, KeyMod::LCTRLMOD), None);
        assert_eq!(host_layout_char(Scancode::Return, KeyMod::NOMOD), None);
    }

    #[test]
    fn caps_lock_changes_letters_only() {
        use sdl3::keyboard::{Keycode, Mod as KeyMod};
        assert_eq!(sdl_keycode_to_text_char(Keycode::A, KeyMod::CAPSMOD), b'A');
        assert_eq!(sdl_keycode_to_text_char(Keycode::A, KeyMod::CAPSMOD | KeyMod::LSHIFTMOD), b'a');
        assert_eq!(sdl_keycode_to_text_char(Keycode::_1, KeyMod::CAPSMOD), b'1');
        assert_eq!(crate::loader::key_codes::lock_bits(true, true, false), 0x0060);
    }

    #[test]
    fn kbd_queue_push_pop() {
        let shared = make_shared();
        shared.kbd_queue.lock().unwrap()
            .push_back(KbdKeyInfo { ch: b'A', scan: 0x1E, state: 0, time: 0 });
        shared.kbd_cond.notify_one();
        let ki = shared.kbd_queue.lock().unwrap().pop_front().unwrap();
        assert_eq!(ki.ch, b'A');
        assert_eq!(ki.scan, 0x1E);
    }

    #[test]
    fn kbd_queue_multiple_keys() {
        let shared = make_shared();
        {
            let mut q = shared.kbd_queue.lock().unwrap();
            q.push_back(KbdKeyInfo { ch: b'H', scan: 0x23, state: 0, time: 0 });
            q.push_back(KbdKeyInfo { ch: b'i', scan: 0x17, state: 0, time: 0 });
        }
        shared.kbd_cond.notify_all();
        let mut q = shared.kbd_queue.lock().unwrap();
        assert_eq!(q.pop_front().unwrap().ch, b'H');
        assert_eq!(q.pop_front().unwrap().ch, b'i');
        assert!(q.pop_front().is_none());
    }

    /// Verify that the re-encoding logic used by the TextInput event handler
    /// produces the correct DBCS byte sequence.  (The handler itself calls
    /// `cp_encode(text, cp)` and pushes each byte — this test validates that.)
    #[test]
    fn dbcs_text_input_cp936_encodes_to_gbk() {
        use crate::loader::codepage::cp_encode;
        // 你 in GBK is 0xC4 0xE3
        let bytes = cp_encode("你", 936);
        assert_eq!(bytes, vec![0xC4, 0xE3],
            "cp_encode should encode 你 to GBK 0xC4 0xE3");
    }

    #[test]
    fn dbcs_text_input_cp932_encodes_to_sjis() {
        use crate::loader::codepage::cp_encode;
        // あ in Shift-JIS is 0x82 0xA0
        let bytes = cp_encode("あ", 932);
        assert_eq!(bytes, vec![0x82, 0xA0],
            "cp_encode should encode あ to SJIS 0x82 0xA0");
    }

    #[test]
    fn dbcs_text_input_ascii_passthrough_unchanged() {
        use crate::loader::codepage::cp_encode;
        // ASCII chars must encode to themselves in any SBCS codepage.
        let bytes = cp_encode("A", 437);
        assert_eq!(bytes, vec![b'A']);
    }
}
