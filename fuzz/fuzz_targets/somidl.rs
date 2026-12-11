// SPDX-License-Identifier: GPL-3.0-or-later
//! The SOM IDL compiler (ADR-0122): an IDL file may come from anywhere a
//! program's sources do. It is preprocessed and parsed in memory, reading
//! no file (nesting, include depth and size are bounded), dumped, and given
//! to every emitter: C, C++ and the bus's.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/cpp.rs"]
#[allow(dead_code)]
mod cpp;
#[path = "../../src/somidl/mod.rs"]
#[allow(dead_code)]
mod somidl;

fuzz_target!(|data: &[u8]| {
    if let Ok(defs) = somidl::parse_in_memory(data) {
        let _ = somidl::dump::dump(&defs);
        // Every emitter: the C and C++ bindings, the bus's (ADR-0191).
        let _ = somidl::emit_c::emit(&defs, "fuzz", &["h", "ih", "c", "def"]);
        let _ = somidl::emit_c::emit(&defs, "fuzz", &["xh", "xih", "xc"]);
        let _ = somidl::emit_c::emit(&defs, "fuzz", &["bus"]);
        let _ = somidl::emit_c::emit(&defs, "fuzz", &["xbus"]);
        let _ = somidl::ir::write(&somidl::ir::build(&defs));
    }
});
