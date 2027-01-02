// SPDX-License-Identifier: GPL-3.0-or-later

//! The host's clipboard text through SDL, for any text: the `sdl3` crate's
//! own calls panic on a NUL to be set and on a host text that is not UTF-8,
//! and a panic ends Warpine's process, the session's desktop server too
//! (`src/gui` is free of `unsafe`).

use std::borrow::Cow;
use std::ffi::CStr;

use sdl3::VideoSubsystem;

/// `text` as the host's clipboard holds it: up to its first NUL, which ends
/// a text there as in `CF_TEXT`.
pub fn up_to_nul(text: &str) -> &str {
    text.split('\0').next().unwrap_or_default()
}

/// Put `text` on the host's clipboard, as far as its first NUL.
pub fn set_text(video: &VideoSubsystem, text: &str) -> Result<(), sdl3::Error> {
    video.clipboard().set_clipboard_text(up_to_nul(text))
}

/// The host's clipboard text; what is not UTF-8 in it is replaced (a
/// program of the host gives the bytes, SDL does not look at them).
pub fn text(video: &VideoSubsystem) -> Option<String> {
    // Borrowed for the whole call: SDL's video part stays initialised.
    let _ = video;
    // SAFETY: SDL gives a NUL-terminated text of its own or null; it is read
    // before it is freed, once, by the function SDL names for it. On this
    // thread, as `VideoSubsystem` is not `Send`.
    unsafe {
        let p = sdl3::sys::clipboard::SDL_GetClipboardText();
        if p.is_null() { return None; }
        let text = lossy(CStr::from_ptr(p)).into_owned();
        sdl3::sys::stdinc::SDL_free(p.cast());
        Some(text)
    }
}

fn lossy(bytes: &CStr) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes.to_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_ends_at_its_first_nul() {
        assert_eq!(up_to_nul("a\0b\0"), "a");
        assert_eq!(up_to_nul("\0b"), "");
        assert_eq!(up_to_nul("歲寒"), "歲寒");
    }

    #[test]
    fn a_host_text_that_is_not_utf_8_is_read() {
        assert_eq!(lossy(c"a\xFFb"), "a\u{FFFD}b");
    }
}
