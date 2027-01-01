// SPDX-License-Identifier: GPL-3.0-or-later
//! BOPOMOFO.DLL (ADR-0229): an input method engine that types Chinese by
//! Bopomofo (Zhuyin), with libchewing and its dictionary. The dictionary's
//! files lie beside it; what it learned is in the folder Warpine gives an
//! engine for that (ADR-0227), its current directory.

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

mod compose;
#[path = "../../common/kept.rs"]
mod kept;
#[path = "../../common/newer.rs"]
mod newer;
mod saved;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use compose::{Composer, Data, Keeper};
use saved::Learned;

/// More than any file here has: the language model has 5 MB.
const MAX_FILE: usize = 64 << 20;

fn beside(name: &str) -> Result<Vec<u8>, String> { kept::beside(name, MAX_FILE) }

struct Files;
impl Keeper for Files {
    fn keep(&mut self, what: Learned) {
        if let Some(whole) = saved::pack(&what) { kept::write(saved::MAGIC, &whole); }
    }
}

fn composer() -> Result<Composer<Files>, String> {
    let data = Data { words: beside("WORDS.BIN")?, dict: beside("DICT.BIN")?, model: beside("LM.BIN")?, symbols: beside("SYMBOLS.DAT")? };
    Composer::new(data, kept::read(saved::MAGIC, saved::unpack).unwrap_or_default(), Files).map_err(|name| format!("{name}: damaged"))
}

warpine_os2::ime_engine!("bopomofo", composer());
