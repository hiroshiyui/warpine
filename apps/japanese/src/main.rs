// SPDX-License-Identifier: GPL-3.0-or-later
//! JAPANESE.DLL (ADR-0241): an input method engine that types Japanese by
//! its sounds in Latin letters, with Mozc's dictionary, which lies beside
//! it. What was chosen is in the folder Warpine gives an engine for that
//! (ADR-0227).

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

mod compose;
mod convert;
mod dictionary;
mod kana;
#[path = "../../common/kept.rs"]
mod kept;
#[path = "../../common/newer.rs"]
mod newer;
mod learned;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use compose::{Composer, Keeper};
use dictionary::Dictionary;
use warpine_os2::{ime, sys};

/// Far more than the dictionary has: 48 MB.
const MAX_DICTIONARY: usize = 256 << 20;

const _: () = assert!(compose::VK_BACKSPACE as u32 == sys::VK_BACKSPACE && compose::VK_NEWLINE as u32 == sys::VK_NEWLINE
    && compose::VK_SHIFT as u32 == sys::VK_SHIFT && compose::VK_CAPSLOCK as u32 == sys::VK_CAPSLOCK
    && compose::VK_ESC as u32 == sys::VK_ESC && compose::VK_SPACE as u32 == sys::VK_SPACE && compose::VK_ENTER as u32 == sys::VK_ENTER
    && compose::VK_PAGEUP as u32 == sys::VK_PAGEUP && compose::VK_PAGEDOWN as u32 == sys::VK_PAGEDOWN
    && compose::VK_END as u32 == sys::VK_END && compose::VK_HOME as u32 == sys::VK_HOME && compose::VK_DELETE as u32 == sys::VK_DELETE
    && compose::VK_LEFT as u32 == sys::VK_LEFT && compose::VK_RIGHT as u32 == sys::VK_RIGHT
    && compose::VK_UP as u32 == sys::VK_UP && compose::VK_DOWN as u32 == sys::VK_DOWN
    && compose::VK_F6 as u32 == sys::VK_F6 && compose::VK_F10 as u32 == sys::VK_F10);

struct Files;
impl Keeper for Files {
    fn keep(&mut self, what: &[u8]) { kept::write(learned::HEAD.as_bytes(), what); }
}

fn composer() -> Result<Composer<Files>, String> {
    let file = kept::beside("DICT.DAT", MAX_DICTIONARY)?;
    let dictionary = Dictionary::new(file).map_err(|_| "DICT.DAT: damaged".to_string())?;
    let learned: Option<Vec<u8>> = kept::read(learned::HEAD.as_bytes(), |file| learned::is_whole(file).then(|| file.into()));
    Ok(Composer::new(dictionary, learned.as_deref(), Files))
}

warpine_os2::ime_engine!("japanese", composer());
