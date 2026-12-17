// SPDX-License-Identifier: GPL-3.0-or-later
//! HOSTNAME.EXE (ADR-0152 addendum; in Rust since round nine T2, the
//! ADR-0148 addendum): the name of this host, from `gethostname`. Ends
//! with 0, or 1 when the name cannot be read.

#![no_std]
#![no_main]

extern crate warpine_os2_rt;

use warpine_os2::file::Stdout;
use warpine_os2::net;

const EXIT_OK: u32 = 0;
const EXIT_UNREADABLE: u32 = 1;

fn run(out: &mut Stdout) -> u32 {
    let mut buf = [0u8; 256];
    match net::hostname(&mut buf) {
        Ok(name) => {
            out.write(name);
            out.write(b"\n");
            EXIT_OK
        }
        Err(_) => {
            out.write(b"hostname: the host name cannot be read\n");
            EXIT_UNREADABLE
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn os2_main() -> u32 {
    let mut out = Stdout::new();
    let code = run(&mut out);
    out.flush();
    code
}
