// SPDX-License-Identifier: GPL-3.0-or-later
//
//! One resource of a program from its translations (ADR-0236 decision 4).
//! Strings and messages fall back one by one, a menu, a dialog and an
//! accelerator table whole, and only a translation with the program's own
//! ids stands for one: a text must not take a command away.
//!
//! Pure, as `res_templates.rs` is: both the program's resources and the
//! translations' files are untrusted, and the fuzz target `translate`
//! includes the two by `#[path]`.

use super::constants::{MIS_SEPARATOR, MIS_SUBMENU};
use super::res_templates::{bundle_string, parse_accel_table, parse_dlg_template, parse_menu_template, AccelEntry, Decode, DlgTemplate,
                           MenuItem, STRINGS_PER_BUNDLE};

/// What a translation can stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind { Texts, Menu, Dialog, Accelerators }

/// The longest string of a bundle: its length byte counts its NUL too.
const MAX_BUNDLE_STRING: usize = 254;

/// The program's code page, and how to convert to it.
pub struct Codec<'a> {
    /// The program's code page, for a resource that names none.
    pub codepage: u32,
    pub decode: Decode<'a>,
    /// A text in the program's code page; `None` when it cannot write it.
    pub encode: &'a dyn Fn(&str) -> Option<Vec<u8>>,
}

impl Codec<'_> {
    /// The code page a bundle's first word names.
    fn code_page_of(&self, bundle: &[u8]) -> u32 {
        match bundle { [0, 0, ..] | [] | [_] => self.codepage, [low, high, ..] => u32::from(u16::from_le_bytes([*low, *high])) }
    }

    /// `text` as the program can show it.
    fn written(&self, text: &str) -> Option<Vec<u8>> {
        if text.contains(char::REPLACEMENT_CHARACTER) { return None; }
        (self.encode)(text)
    }

    fn writes(&self, text: &str) -> bool { self.written(text).is_some() }
}

/// Resource `own` of the program in its user's languages: `theirs` is the
/// same resource of each translation that has it, best first. `None` when
/// nothing of it is translated.
pub fn translate(kind: Kind, own: &[u8], theirs: &[&[u8]], codec: &Codec) -> Option<Vec<u8>> {
    let whole = |stands: &dyn Fn(&[u8]) -> bool| theirs.iter().find(|t| stands(t)).map(|t| t.to_vec());
    match kind {
        Kind::Texts => texts(own, theirs, codec),
        Kind::Menu => {
            let menu = |d: &[u8]| parse_menu_template(d, codec.codepage, codec.decode);
            let mine = menu(own);
            whole(&|t| { let t = menu(t); !t.is_empty() && same_items(&mine, &t) && menu_is_written(&t, codec) })
        }
        Kind::Dialog => {
            let dialog = |d: &[u8]| parse_dlg_template(d, codec.codepage, codec.decode, &|atom| format!("#{atom}"));
            let mine = dialog(own)?;
            whole(&|t| dialog(t).is_some_and(|t| same_dialog(&mine, &t)
                && std::iter::once(&t.dialog).chain(&t.items).all(|i| codec.writes(&i.text))))
        }
        Kind::Accelerators => {
            let mine = commands(&parse_accel_table(own));
            whole(&|t| commands(&parse_accel_table(t)) == mine)
        }
    }
}

/// A bundle of strings with each one the program has in the first
/// translation that has it.
fn texts(own: &[u8], theirs: &[&[u8]], codec: &Codec) -> Option<Vec<u8>> {
    let mut out = u16::try_from(codec.codepage).ok()?.to_le_bytes().to_vec();
    let mut any = false;
    for i in 0..STRINGS_PER_BUNDLE as usize {
        let mine = bundle_string(own, i).unwrap_or(&[]);
        let translated = theirs.iter().filter(|_| !mine.is_empty()).find_map(|t| {
            let text = bundle_string(t, i).filter(|s| !s.is_empty())?;
            codec.written(&(codec.decode)(text, codec.code_page_of(t))).filter(|s| s.len() <= MAX_BUNDLE_STRING)
        });
        any |= translated.is_some();
        // One of the program's own may fill its length byte without a NUL.
        let text = translated.unwrap_or_else(|| mine.to_vec());
        let nul = text.len() <= MAX_BUNDLE_STRING;
        out.push(text.len() as u8 + u8::from(nul));
        out.extend_from_slice(&text);
        if nul { out.push(0); }
    }
    any.then_some(out)
}

/// Whether two menus have the same items, by id, in the same places.
fn same_items(a: &[MenuItem], b: &[MenuItem]) -> bool {
    const SHAPE: u16 = MIS_SEPARATOR | MIS_SUBMENU;
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.id == b.id && a.style & SHAPE == b.style & SHAPE && same_items(&a.children, &b.children))
}

fn menu_is_written(items: &[MenuItem], codec: &Codec) -> bool {
    items.iter().all(|i| codec.writes(&i.text) && menu_is_written(&i.children, codec))
}

/// Whether two dialogs have the same controls, by id and class; where they
/// are and how large is the translation's.
fn same_dialog(a: &DlgTemplate, b: &DlgTemplate) -> bool {
    a.items.len() == b.items.len()
        && a.items.iter().zip(&b.items).all(|(a, b)| a.id == b.id && a.parent == b.parent && a.class_name == b.class_name)
}

/// The commands a table's keys give, each once.
fn commands(keys: &[AccelEntry]) -> Vec<u16> {
    let mut cmds: Vec<u16> = keys.iter().map(|k| k.cmd).collect();
    cmds.sort_unstable();
    cmds.dedup();
    cmds
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bundle in `cp`, its first strings `s`.
    pub(crate) fn bundle(cp: u16, s: &[&[u8]]) -> Vec<u8> {
        let mut out = cp.to_le_bytes().to_vec();
        for i in 0..16 {
            let t = s.get(i).copied().unwrap_or(b"");
            out.push(t.len() as u8 + 1);
            out.extend_from_slice(t);
            out.push(0);
        }
        out
    }

    fn encode(s: &str, cp: u32) -> Option<Vec<u8>> {
        let bytes = crate::loader::codepage::cp_encode(s, cp);
        (crate::loader::codepage::cp_decode(&bytes, cp) == s).then_some(bytes)
    }

    fn run(kind: Kind, cp: u32, own: &[u8], theirs: &[&[u8]]) -> Option<Vec<u8>> {
        translate(kind, own, theirs, &Codec { codepage: cp, decode: &crate::loader::codepage::cp_decode, encode: &|s| encode(s, cp) })
    }

    /// ADR-0236's reader: each string from the first language that has it,
    /// in the program's code page; what Japanese alone can write is missing
    /// for a program in Traditional Chinese's.
    #[test]
    fn each_string_falls_back_on_its_own() {
        let own = bundle(850, &[b"File", b"Edit", b"Help", b"", b"Quit"]);
        let zh = bundle(1208, &["檔案".as_bytes(), b"", b"", "多".as_bytes()]);
        let ja = bundle(932, &[b"\x83t\x83@\x83C\x83\x8B", &encode("編集", 932).unwrap(), b"\x81"]);
        let got = |cp| {
            let d = run(Kind::Texts, cp, &own, &[&zh, &ja]).unwrap();
            assert_eq!(u32::from(u16::from_le_bytes([d[0], d[1]])), cp);
            (0..5).map(|i| crate::loader::codepage::cp_decode(bundle_string(&d, i).unwrap(), cp)).collect::<Vec<_>>()
        };
        assert_eq!(got(950), ["檔案", "編集", "Help", "", "Quit"], "a damaged text is none, and a translation adds no string");
        assert_eq!(run(Kind::Texts, 437, &own, &[&zh, &ja]), None, "what the code page cannot write");
    }

    #[test]
    fn a_bundle_without_a_translation_is_the_programs() {
        let own = bundle(850, &[b"File", &[b'x'; 254]]);
        assert_eq!(run(Kind::Texts, 850, &own, &[]), None);
        assert_eq!(run(Kind::Texts, 850, &own, &[&bundle(850, &[b"", b"", b"more"])]), None);
        let long = "字".repeat(100);
        assert_eq!(run(Kind::Texts, 1208, &own, &[&bundle(950, &[&encode(&long, 950).unwrap()])]), None, "300 bytes in UTF-8");
        let kept = run(Kind::Texts, 850, &own, &[&bundle(850, &[b"Datei"]), b"\x01"]).unwrap();
        assert_eq!((bundle_string(&kept, 0), bundle_string(&kept, 1)), (Some(&b"Datei"[..]), Some(&[b'x'; 254][..])));
    }

    /// A menu of items `(id, text)`, the second with a submenu of one.
    fn menu(cp: u16, items: &[(u16, &[u8])], sub: u16) -> Vec<u8> {
        let head = |n: u16| [&[0, 0, 0, 0][..], &cp.to_le_bytes(), &[4, 0], &n.to_le_bytes()].concat();
        let item = |id: u16, style: u16, t: &[u8]| [&style.to_le_bytes()[..], &[0, 0], &id.to_le_bytes(), t, &[0]].concat();
        let mut out = head(items.len() as u16);
        for (i, (id, t)) in items.iter().enumerate() {
            out.extend(item(*id, if i == 1 { MIS_SUBMENU } else { 0 }, t));
            if i == 1 { out.extend(head(1)); out.extend(item(sub, 0, b"x")); }
        }
        out
    }

    #[test]
    fn a_menu_is_translated_whole_and_with_the_same_items() {
        let own = menu(850, &[(1, b"File"), (2, b"Edit")], 20);
        let zh = menu(1208, &[(1, "檔案".as_bytes()), (2, "編輯".as_bytes())], 20);
        let de = menu(850, &[(1, b"Datei"), (2, b"Bearbeiten")], 20);
        assert_eq!(run(Kind::Menu, 950, &own, &[&zh, &de]), Some(zh.clone()));
        assert_eq!(run(Kind::Menu, 850, &own, &[&zh, &de]), Some(de.clone()), "what the code page cannot write");
        for other in [menu(850, &[(1, b"Datei")], 20), menu(850, &[(2, b"a"), (1, b"b")], 20), menu(850, &[(1, b"a"), (2, b"b")], 21), Vec::new()] {
            assert_eq!(run(Kind::Menu, 850, &own, &[&other]), None);
        }
    }

    #[test]
    fn accelerators_keep_their_commands() {
        let table = |keys: &[(u16, u16)]| {
            let mut t = [&(keys.len() as u16).to_le_bytes()[..], &[0, 0]].concat();
            for (key, cmd) in keys { t.extend([2u16, *key, *cmd].iter().flat_map(|w| w.to_le_bytes())); }
            t
        };
        let own = table(&[(65, 1), (66, 2), (67, 1)]);
        let other = table(&[(88, 2), (89, 1)]);
        assert_eq!(run(Kind::Accelerators, 850, &own, &[&table(&[(88, 1)]), &other]), Some(other));
        assert_eq!(run(Kind::Accelerators, 850, &own, &[&table(&[(88, 1), (89, 3)])]), None);
    }

    /// A dialog of one control.
    fn dialog(cp: u16, id: u16, class: u16, text: &[u8], cx: u16) -> Vec<u8> {
        let (texts, w) = (14 + 2 * 30, |v: u16| v.to_le_bytes());
        let mut d = [w(texts + text.len() as u16), w(0), w(cp), w(14), w(1), w(0xFFFF), w(0)].concat();
        for (children, class, len, id, cx) in [(1u16, 1u16, 0usize, 100, 200), (0, class, text.len(), id, cx)] {
            d.extend([w(0), w(children), w(0), w(class), w(len as u16), w(texts), w(0), w(0), w(5), w(5), w(cx), w(10), w(id), w(0xFFFF), w(0xFFFF)].concat());
        }
        d.extend_from_slice(text);
        d
    }

    #[test]
    fn a_dialog_may_be_laid_out_anew_with_the_same_controls() {
        let own = dialog(850, 101, 5, b"Name:", 40);
        let zh = dialog(950, 101, 5, &encode("名稱：", 950).unwrap(), 60);
        assert_eq!(run(Kind::Dialog, 950, &own, &[&zh]), Some(zh.clone()));
        assert_eq!(run(Kind::Dialog, 437, &own, &[&zh]), None, "no such characters");
        assert_eq!(run(Kind::Dialog, 850, &own, &[&dialog(850, 102, 5, b"Name", 40), &dialog(850, 101, 3, b"Name", 40), b"short"]), None);
    }
}
