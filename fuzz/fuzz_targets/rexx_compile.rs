// SPDX-License-Identifier: GPL-3.0-or-later
//! The REXX tokenizer and parser (src/loader/rexx/lexer.rs, program.rs,
//! expr.rs): a `.CMD` file, a RexxStart in-storage source or an INTERPRET
//! string, so untrusted. Every source either compiles or is a syntax error
//! with a REXX error number; none overflows the stack (block nesting is
//! bounded, code review 2026-12-04) or panics.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../src/loader/rexx"]
mod rexx {
    pub mod condition;
    pub mod expr;
    pub mod lexer;
    pub mod program;
}

fuzz_target!(|data: &[u8]| {
    let Ok(clauses) = rexx::lexer::tokenize(data) else { return };
    match rexx::program::build(clauses, data) {
        Ok(p) => assert_eq!(p.instrs.len(), p.lines.len()),
        Err(e) => assert!((1..=99).contains(&e.code), "error {}", e.code),
    }
});
