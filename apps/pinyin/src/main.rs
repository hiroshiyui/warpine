// SPDX-License-Identifier: GPL-3.0-or-later
//! PINYIN.DLL (ADR-0230): an input method engine that types Chinese by its
//! sounds in Latin letters (Hanyu Pinyin). Its word list lies beside it;
//! what it learned is in the folder Warpine gives an engine for that
//! (ADR-0227).

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

mod compose;
mod convert;
#[path = "../../common/kept.rs"]
mod kept;
#[path = "../../common/newer.rs"]
mod newer;
mod learned;
mod words;

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use compose::{Composer, Keeper};
use warpine_os2::{ime, sys};

/// Far more than the list has: 1 MB.
const MAX_WORDS: usize = 32 << 20;

const _: () = assert!(compose::VK_BACKSPACE as u32 == sys::VK_BACKSPACE && compose::VK_NEWLINE as u32 == sys::VK_NEWLINE
    && compose::VK_SHIFT as u32 == sys::VK_SHIFT && compose::VK_CAPSLOCK as u32 == sys::VK_CAPSLOCK
    && compose::VK_ESC as u32 == sys::VK_ESC && compose::VK_SPACE as u32 == sys::VK_SPACE && compose::VK_ENTER as u32 == sys::VK_ENTER
    && compose::VK_PAGEUP as u32 == sys::VK_PAGEUP && compose::VK_PAGEDOWN as u32 == sys::VK_PAGEDOWN
    && compose::VK_UP as u32 == sys::VK_UP && compose::VK_DOWN as u32 == sys::VK_DOWN);

struct Files;
impl Keeper for Files {
    fn keep(&mut self, what: &[u8]) { kept::write(learned::HEAD.as_bytes(), what); }
}

fn composer() -> Result<Composer<Files>, String> {
    let words = kept::beside("WORDS.TXT", MAX_WORDS)?;
    let learned: Option<Vec<u8>> = kept::read(learned::HEAD.as_bytes(), |file| learned::is_whole(file).then(|| file.into()));
    Composer::new(&words, learned.as_deref(), Files).map_err(|_| "WORDS.TXT: damaged".to_string())
}

warpine_os2::ime_engine!("pinyin", composer());
