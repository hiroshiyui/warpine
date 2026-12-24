// SPDX-License-Identifier: GPL-3.0-or-later
//! CODEINP.EXE (ADR-0215, decision 8): an input method engine that types a
//! character by its code in hexadecimal (internal codes direct input), a
//! Unicode code point (`4E2D`) or UTF-8 bytes (`E4B8AD`), both 中.
//!
//! The digits are composed, the character they name is the candidate; Space
//! or Enter types it, Backspace takes a digit back, Esc gives up, and
//! Shift+Space changes how the digits are read.

#![no_std]
#![no_main]

extern crate alloc;
extern crate warpine_os2_rt;

mod lookup;

use alloc::format;
use warpine_os2::{file, ime, sys};

const _: () = assert!(lookup::VK_BACKSPACE as u32 == sys::VK_BACKSPACE && lookup::VK_NEWLINE as u32 == sys::VK_NEWLINE
    && lookup::VK_SHIFT as u32 == sys::VK_SHIFT && lookup::VK_CAPSLOCK as u32 == sys::VK_CAPSLOCK
    && lookup::VK_ESC as u32 == sys::VK_ESC && lookup::VK_SPACE as u32 == sys::VK_SPACE && lookup::VK_ENTER as u32 == sys::VK_ENTER);

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    match ime::run(&mut lookup::Lookup::default()) {
        Ok(()) => 0,
        Err(stop) => {
            // Never what was typed; nobody is told when this fails too.
            let _ = file::write_stderr(format!("codeinput: {stop:?}\n").as_bytes());
            1
        }
    }
}
