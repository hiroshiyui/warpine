// SPDX-License-Identifier: GPL-3.0-or-later
//! INF / HLP help files (src/loader/ipf_file.rs, ADR-0132): parsing the
//! header, the table of contents, the dictionary, the panel-number and
//! panel-name tables, the index, the NLS codepage, the extended header's
//! font and database tables and the panels' text (plain and formatted) never
//! panics or reads past the data; every entry's level fits its four bits
//! and its cells fit its size.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[path = "../../src/loader/ipf_file.rs"]
#[allow(dead_code)]
mod ipf_file;

fuzz_target!(|data: &[u8]| {
    let Ok(header) = ipf_file::parse_header(data) else { return };
    assert!(data.len() >= ipf_file::HEADER_SIZE);
    if let Ok(numbers) = ipf_file::parse_panel_numbers(data, &header) {
        assert_eq!(numbers.len(), header.panel_count as usize);
    }
    if let Ok(fonts) = ipf_file::parse_fonts(data) {
        assert!(fonts.len() <= u16::MAX as usize);
        assert!(fonts.iter().all(|f| f.face.len() <= 33), "a face fits its field");
    }
    if let Ok(controls) = ipf_file::parse_controls(data) {
        let words: usize = controls.groups.iter().map(|g| g.len() + 1).sum();
        assert!(5 * controls.buttons.len() + 2 * words <= data.len(), "a control area is inside the file");
    }
    if let Ok(names) = ipf_file::parse_databases(data) {
        assert!(names.iter().all(|n| n.len() < 256), "a name fits its size byte");
    }
    if let Some(cp) = ipf_file::nls_codepage(data) {
        assert!(cp != 0 && cp <= u16::MAX as u32);
    }
    if let Ok(index) = ipf_file::parse_index(data, &header) {
        assert_eq!(index.len(), header.index_count as usize);
        for e in &index {
            assert!(e.text.len() + e.sort_key.as_ref().map_or(0, |k| k.len() + 1) <= 255, "an entry fits its size byte");
        }
    }
    if let Ok(toc) = ipf_file::parse_toc(data, &header) {
        assert_eq!(toc.len(), header.toc_count as usize);
        for e in &toc {
            assert!(e.level <= 15);
            assert!(3 + 2 * e.cells.len() + e.title.len() <= 255, "an entry fits its size byte");
        }
        if let Ok(dict) = ipf_file::parse_dictionary(data, &header) {
            assert_eq!(dict.len(), header.dict_count as usize);
            for e in &toc {
                if let Ok(lines) = ipf_file::panel_lines(data, &header, &dict, e) {
                    assert!(lines.len() <= ipf_file::MAX_PANEL_LINES);
                    let text: usize = lines.iter().flat_map(|l| &l.spans).map(|s| s.text.len()).sum();
                    assert!(text <= ipf_file::MAX_PANEL_TEXT);
                    let _ = ipf_file::lines_text(&lines, ipf_file::TextKind::Codepage);
                    assert!(lines.iter().all(|l| l.art_links.len() <= ipf_file::MAX_ART_LINKS
                        && (l.art_links.is_empty() || l.image.is_some())), "links only on a bounded picture");
                }
            }
            let _ = ipf_file::find_panel_name(data, &header, &dict, b"NAME");
        }
    }
});
