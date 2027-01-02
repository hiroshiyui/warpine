// SPDX-License-Identifier: GPL-3.0-or-later
//! The help text a program makes (src/loader/ddf_text.rs, ADR-0254): any
//! calls in any order make a text within the limits of a help file's
//! panel, whose fonts and pictures its lines name exist, and a call
//! refused has one of the documented errors.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/ipf_file.rs"]
#[allow(dead_code)]
mod ipf_file;
#[path = "../../src/loader/ddf_text.rs"]
#[allow(dead_code)]
mod ddf_text;

/// What is left of the input, read as the calls' parameters.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn byte(&mut self) -> Option<u8> {
        let (&b, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(b)
    }

    /// A small number, or one of 32 bits after 0xFF.
    fn number(&mut self) -> u32 {
        match self.byte() {
            Some(0xFF) => (0..4).fold(0, |n, _| n << 8 | u32::from(self.byte().unwrap_or(0))),
            b => u32::from(b.unwrap_or(0)),
        }
    }

    /// Up to 255 bytes, 64 KB of them after an odd length.
    fn text(&mut self) -> Vec<u8> {
        let n = usize::from(self.byte().unwrap_or(0));
        let (text, rest) = self.0.split_at(n.min(self.0.len()));
        self.0 = rest;
        if n % 2 == 1 && !text.is_empty() { text.iter().copied().cycle().take(0x1_0000).collect() } else { text.to_vec() }
    }
}

fuzz_target!(|data: &[u8]| {
    let mut input = Input(data);
    let mut t = ddf_text::DdfText::default();
    while let Some(call) = input.byte() {
        let done = match call % 14 {
            0 => t.text(&input.text()),
            1 => t.para(),
            2 => { let (text, to) = (input.text(), input.text()); t.hyper_text(&text, &to, input.number()) }
            3 => { let text = input.text(); t.inform(&text, input.number()) }
            4 => t.set_format(input.number() != 0),
            5 => t.set_text_align(input.number()),
            6 => { let back = input.number(); t.set_color(back, input.number()) }
            7 => { let (face, cx) = (input.text(), input.number()); t.set_font(Some(&face), cx, input.number()) }
            8 => t.set_font(None, 0, 0),
            9 => t.set_font_style(input.number()),
            10 => ddf_text::DdfText::picture_align(input.number()).and_then(|flags| t.picture(flags)),
            11 => { let (width, breaks) = (input.number(), input.number()); t.begin_list(width, breaks, input.number()) }
            12 => { let term = input.text(); t.list_item(&term, &input.text()) }
            _ => t.end_list(),
        };
        if let Err(code) = done { assert!((0x3001..=0x3010).contains(&code), "{code:#x}"); }
    }
    let pictures = t.pictures();
    let made = t.finish();
    assert!(made.lines.len() <= ipf_file::MAX_PANEL_LINES);
    assert!(made.lines.iter().map(ipf_file::Line::cost).sum::<usize>() <= ipf_file::MAX_PANEL_TEXT);
    for line in &made.lines {
        assert!(line.spans.iter().all(|s| usize::from(s.font) <= made.fonts.len()));
        assert!(line.image.is_none_or(|i| i.offset < pictures));
    }
});
