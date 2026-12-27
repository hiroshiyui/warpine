// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads back what `src/loader/print_pdf.rs` writes (ADR-0239), for its
//! unit tests and the integration tests: no more of PDF than that. It looks
//! things up as a reader does (the cross-reference table, the page tree, a
//! font's `ToUnicode`), and panics where the file is not as it should be.

use std::collections::HashMap;

/// A character on a page: its origin and its font's size, in the units the
/// content stream uses (pels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub ch: char,
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

pub struct PdfPage {
    /// The page's width and height in points.
    pub size: (f32, f32),
    /// The content stream.
    pub content: String,
    pub shown: Vec<Shown>,
    /// Its pictures: their width, height and RGB rows, top first.
    pub pictures: Vec<(u32, u32, Vec<u8>)>,
}

impl PdfPage {
    /// The page's text, a line for each baseline as they come.
    #[allow(dead_code)]
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut line: Option<f32> = None;
        for s in &self.shown {
            if line.is_some_and(|y| (y - s.y).abs() > 0.5) { out.push('\n'); }
            line = Some(s.y);
            out.push(s.ch);
        }
        out
    }
}

struct Object {
    dict: String,
    stream: Vec<u8>,
}

/// What follows `key` in `dict`, up to `end`.
fn after<'a>(dict: &'a str, key: &str, end: char) -> &'a str {
    let at = dict.find(key).unwrap_or_else(|| panic!("{key} in {dict}")) + key.len();
    let rest = &dict[at..];
    rest[..rest.find(end).unwrap_or(rest.len())].trim()
}

/// The object numbers in a list of references `n 0 R`.
fn references(list: &str) -> Vec<usize> {
    list.split(" 0 R").filter_map(|p| p.split_whitespace().last()?.parse().ok()).collect()
}

fn number_at(file: &[u8], at: usize) -> usize {
    let digits: String = file[at..].iter().map(|&b| b as char).take_while(char::is_ascii_digit).collect();
    digits.parse().expect("a number")
}

fn find(file: &[u8], what: &[u8], from: usize) -> Option<usize> {
    file[from..].windows(what.len()).position(|w| w == what).map(|i| from + i)
}

fn object(file: &[u8], at: usize, id: usize) -> Object {
    let head = format!("{id} 0 obj\n");
    assert!(file[at..].starts_with(head.as_bytes()), "object {id} is not where the table says");
    let end = find(file, b"\nendobj\n", at).expect("endobj");
    let body = at + head.len();
    let stream = find(&file[..end], b"\nstream\n", body);
    let dict = String::from_utf8(file[body..stream.unwrap_or(end)].to_vec()).expect("a dictionary in ASCII");
    let stream = stream.map_or_else(Vec::new, |s| {
        let len: usize = after(&dict, "/Length ", ' ').parse().expect("a length");
        let data = &file[s + 8..s + 8 + len];
        assert!(file[s + 8 + len..].starts_with(b"\nendstream"), "object {id}'s length");
        miniz_oxide::inflate::decompress_to_vec_zlib(data).expect("zlib data")
    });
    Object { dict, stream }
}

/// The codes of a font and their characters.
fn unicode(cmap: &str) -> HashMap<u8, char> {
    let mut out = HashMap::new();
    for section in cmap.split("beginbfchar\n").skip(1) {
        for line in section[..section.find("endbfchar").expect("endbfchar")].lines() {
            let mut parts = line.split(['<', '>']).filter(|p| !p.trim().is_empty());
            let code = u8::from_str_radix(parts.next().expect("a code"), 16).expect("hexadecimal");
            let units: Vec<u16> = parts.next().expect("a character").as_bytes().chunks(4)
                .map(|u| u16::from_str_radix(std::str::from_utf8(u).unwrap(), 16).expect("hexadecimal")).collect();
            assert!(out.insert(code, String::from_utf16(&units).unwrap().chars().next().unwrap()).is_none(), "a code twice");
        }
    }
    out
}

struct Font {
    chars: HashMap<u8, char>,
    /// Advances in ems.
    widths: Vec<f32>,
}

/// The characters `content` shows, by its fonts.
fn shown(content: &str, fonts: &HashMap<String, Font>) -> Vec<Shown> {
    let mut out = Vec::new();
    let spaced = content.replace('[', " [ ").replace(']', " ] ").replace('<', " <").replace('>', "> ");
    let mut operands: Vec<&str> = Vec::new();
    let (mut font, mut size, mut m) = (None, 0.0f32, [1.0f32, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let num = |s: &str| s.parse::<f32>().unwrap_or_else(|_| panic!("a number: {s}"));
    for token in spaced.split_whitespace() {
        match token {
            "Tf" => {
                let n = operands.len();
                font = Some(&fonts[&operands[n - 2][1..]]);
                size = num(operands[n - 1]);
            }
            "Tm" => for (v, s) in m.iter_mut().zip(&operands[operands.len() - 6..]) { *v = num(s); },
            "TJ" => {
                let from = operands.iter().rposition(|t| *t == "[").expect("an array") + 1;
                for t in &operands[from..operands.len() - 1] {
                    let forward = if let Some(code) = t.strip_prefix('<') {
                        let code = u8::from_str_radix(code.trim_end_matches('>'), 16).expect("a code");
                        let font: &Font = font.expect("a font");
                        out.push(Shown { ch: font.chars[&code], x: m[4], y: m[5], size });
                        font.widths[usize::from(code)] * size
                    } else {
                        -num(t) / 1000.0 * size
                    };
                    m[4] += m[0] * forward;
                    m[5] += m[1] * forward;
                }
            }
            _ => {}
        }
        if token.starts_with(|c: char| c.is_ascii_alphabetic() || c == '\'') { operands.clear(); } else { operands.push(token); }
    }
    out
}

/// The document's title as written, and its pages.
pub fn read(file: &[u8]) -> (String, Vec<PdfPage>) {
    assert!(file.starts_with(b"%PDF-1.4\n") && file.ends_with(b"\n%%EOF\n"), "a PDF file's ends");
    let start = file.windows(10).rposition(|w| w == b"startxref\n").expect("startxref");
    let table = number_at(file, start + 10);
    assert!(file[table..].starts_with(b"xref\n0 "), "the table is where the file says");
    let entries = String::from_utf8(file[table..start].to_vec()).expect("a table in ASCII");
    let count: usize = entries[7..entries[7..].find('\n').unwrap() + 7].parse().expect("a count");
    let offsets: Vec<usize> = entries.lines().skip(3).take(count - 1).map(|l| {
        assert!(l.len() == 19 && l.ends_with(" 00000 n "), "an entry of 20 bytes: {l:?}");
        l[..10].parse().expect("an offset")
    }).collect();
    let get = |id: usize| object(file, offsets[id - 1], id);
    // (Every object is where the table says, those not asked for below too.)
    for id in 1..count { get(id); }
    let root = get(references(after(&entries, "/Root ", '/'))[0]);
    let title = after(&get(references(after(&entries, "/Info ", '>'))[0]).dict, "/Title ", '/').to_string();
    let tree = get(references(after(&root.dict, "/Pages ", '>'))[0]);
    let pages = references(after(&tree.dict, "/Kids [", ']')).into_iter().map(|id| {
        let page = get(id);
        let mut size = after(&page.dict, "/MediaBox [", ']').split_whitespace().skip(2).map(|v| v.parse::<f32>().unwrap());
        let content = String::from_utf8(get(references(after(&page.dict, "/Contents ", '/'))[0]).stream).expect("a content stream in ASCII");
        let names = get(references(after(&page.dict, "/Font ", '/'))[0]).dict;
        let fonts: HashMap<String, Font> = names.split('/').skip(1).map(|entry| {
            let font = get(references(entry)[0]).dict;
            let em: f32 = after(&font, "/FontMatrix [", ' ').parse().unwrap();
            let widths = after(&font, "/Widths [", ']').split_whitespace().map(|w| w.parse::<f32>().unwrap() * em).collect();
            let cmap = String::from_utf8(get(references(after(&font, "/ToUnicode ", '>'))[0]).stream).unwrap();
            (entry.split_whitespace().next().unwrap().to_string(), Font { chars: unicode(&cmap), widths })
        }).collect();
        let pictures = references(after(&page.dict, "/XObject <<", '>')).into_iter().map(|id| {
            let picture = get(id);
            let side = |key: &str| after(&picture.dict, key, ' ').parse::<u32>().unwrap();
            (side("/Width "), side("/Height "), picture.stream)
        }).collect();
        PdfPage { size: (size.next().unwrap(), size.next().unwrap()), shown: shown(&content, &fonts), content, pictures }
    }).collect();
    (title, pages)
}
