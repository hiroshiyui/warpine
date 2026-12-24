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
mod saved;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use compose::{Composer, Data, Keeper};
use saved::Learned;
use warpine_os2::{file, process};

/// What was learned, and the same being written.
const KEPT: &[u8] = b"LEARNED.DAT";
const FRESH: &[u8] = b"LEARNED.NEW";
/// More than any file here has: the language model has 5 MB.
const MAX_FILE: usize = 64 << 20;

/// File `name` beside the engine.
fn beside(name: &str) -> Result<Vec<u8>, String> {
    let engine = process::program_file().map_err(|rc| format!("its own name: SYS{rc:04}"))?;
    let folder = engine.iter().rposition(|&b| b == b'\\').map_or(0, |i| i + 1);
    file::read_whole(&[&engine[..folder], name.as_bytes()].concat(), MAX_FILE).map_err(|rc| format!("{name}: SYS{rc:04}"))
}

/// The learned words' file. The engine can be ended at any moment, so a new
/// one is written whole before it takes the old one's place; between the
/// two, the new one is what there is, and takes the place when it is read:
/// the next one is written over it.
struct Files;

impl Files {
    fn read(&self) -> Learned {
        let whole = |name| saved::unpack(&file::read_whole(name, MAX_FILE).ok()?);
        whole(KEPT).or_else(|| {
            let fresh = whole(FRESH)?;
            Files::settle();
            Some(fresh)
        }).unwrap_or_default()
    }

    /// The new file takes the old one's place. A failure leaves the new one.
    fn settle() {
        if matches!(file::delete(KEPT), Ok(()) | Err(warpine_os2::sys::ERROR_FILE_NOT_FOUND)) {
            let _ = file::rename(FRESH, KEPT);
        }
    }
}

impl Keeper for Files {
    fn keep(&mut self, what: Learned) {
        // Without a place to keep it, typing goes on all the same.
        if saved::pack(&what).is_some_and(|whole| file::write_whole(FRESH, &whole).is_ok()) { Files::settle(); }
    }
}

fn composer() -> Result<Composer<Files>, String> {
    let data = Data { words: beside("WORDS.BIN")?, dict: beside("DICT.BIN")?, model: beside("LM.BIN")?, symbols: beside("SYMBOLS.DAT")? };
    Composer::new(data, Files.read(), Files).map_err(|name| format!("{name}: damaged"))
}

warpine_os2::ime_engine!("bopomofo", composer());
