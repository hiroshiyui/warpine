// SPDX-License-Identifier: GPL-3.0-or-later
//! TABLEIN.EXE (ADR-0228): an input method engine that types by a table of
//! codes, the file TABLE.CIN beside it. Cangjie and Array are packages of
//! it with their tables, and so may be any table a user has
//! (`make own-package TABLE=...`).

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

mod compose;
mod table;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use warpine_os2::{file, ime, process, sys};

const TABLE: &[u8] = b"TABLE.CIN";
/// The largest table: ten times the largest there is of Array.
const MAX_TABLE: usize = 16 << 20;

const _: () = assert!(compose::VK_BACKSPACE as u32 == sys::VK_BACKSPACE && compose::VK_NEWLINE as u32 == sys::VK_NEWLINE
    && compose::VK_SHIFT as u32 == sys::VK_SHIFT && compose::VK_CAPSLOCK as u32 == sys::VK_CAPSLOCK
    && compose::VK_ESC as u32 == sys::VK_ESC && compose::VK_SPACE as u32 == sys::VK_SPACE && compose::VK_ENTER as u32 == sys::VK_ENTER
    && compose::VK_PAGEUP as u32 == sys::VK_PAGEUP && compose::VK_PAGEDOWN as u32 == sys::VK_PAGEDOWN
    && compose::VK_LEFT as u32 == sys::VK_LEFT && compose::VK_RIGHT as u32 == sys::VK_RIGHT
    && compose::VK_UP as u32 == sys::VK_UP && compose::VK_DOWN as u32 == sys::VK_DOWN);

/// The table beside the program.
fn table() -> Result<table::Table, String> {
    let program = process::program_file().map_err(|rc| format!("its own name: SYS{rc:04}"))?;
    let folder = program.iter().rposition(|&b| b == b'\\').map_or(0, |i| i + 1);
    let name = [&program[..folder], TABLE].concat();
    let bytes: Vec<u8> = file::read_whole(&name, MAX_TABLE).map_err(|rc| format!("TABLE.CIN: SYS{rc:04}"))?;
    table::Table::parse(&bytes).map_err(|bad| format!("TABLE.CIN: {bad:?}"))
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let end = table().and_then(|t| ime::run(&mut compose::Composer::new(t)).map_err(|stop| format!("{stop:?}")));
    match end {
        Ok(()) => 0,
        Err(why) => {
            // Never what was typed; nobody is told when this fails too.
            let _ = file::write_stderr(format!("tableinput: {why}\n").as_bytes());
            1
        }
    }
}
