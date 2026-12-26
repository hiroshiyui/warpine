// SPDX-License-Identifier: GPL-3.0-or-later
//
//! Translations in PO files (ADR-0237): the part of GNU gettext's format
//! Warpine uses. `msgid` is the English text, `msgstr` its translation, each
//! a string in double quotes, which may go on in strings on the next lines.
//! Plural forms and contexts are refused: an entry passed over in silence
//! would look translated to whoever wrote it.
//!
//! Pure: `os2rc`, Warpine and the fuzz target `po` include it by path.

/// One translated text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub english: String,
    pub text: String,
    /// The line of its `msgid`.
    pub line: usize,
}

/// Which part of an entry strings go to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part { None, English, Text }

/// The entries of a PO file that have a translation, in its order: not its
/// header, nor those marked `fuzzy` or left empty.
pub fn parse(file: &str) -> Result<Vec<Entry>, String> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut now, mut fuzzy, mut next_fuzzy) = (None::<Entry>, false, false);
    let mut part = Part::None;
    let mut finish = |entry: Option<Entry>, part: Part, fuzzy: bool| -> Result<(), String> {
        let Some(e) = entry else { return Ok(()) };
        if part != Part::Text { return Err(format!("line {}: a msgid without its msgstr", e.line)); }
        if !seen.insert(e.english.clone()) { return Err(format!("line {}: {:?} is there twice", e.line, e.english)); }
        if !e.english.is_empty() && !e.text.is_empty() && !fuzzy { entries.push(e); }
        Ok(())
    };
    for (n, line) in file.lines().enumerate() {
        let (n, line) = (n + 1, line.trim());
        if line.is_empty() { continue; }
        if let Some(comment) = line.strip_prefix('#') {
            // Flags stand before the entry they are for.
            if let Some(flags) = comment.strip_prefix(',') { next_fuzzy |= flags.split(',').any(|f| f.trim() == "fuzzy"); }
            continue;
        }
        let text = if line.starts_with('"') {
            line
        } else {
            let (word, rest) = line.split_at(line.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(line.len()));
            match word {
                "msgid" => {
                    finish(now.take(), part, fuzzy)?;
                    now = Some(Entry { english: String::new(), text: String::new(), line: n });
                    (part, fuzzy, next_fuzzy) = (Part::English, next_fuzzy, false);
                }
                "msgstr" if part == Part::English && !rest.starts_with('[') => part = Part::Text,
                "msgctxt" | "msgid_plural" => return Err(format!("line {n}: {word} is not supported")),
                _ => return Err(format!("line {n}: msgid or msgstr expected")),
            }
            rest.trim_start()
        };
        let text = unquoted(text).map_err(|e| format!("line {n}: {e}"))?;
        match (part, &mut now) {
            (Part::English, Some(e)) => e.english.push_str(&text),
            (Part::Text, Some(e)) => e.text.push_str(&text),
            _ => return Err(format!("line {n}: a string outside an entry")),
        }
    }
    finish(now, part, fuzzy)?;
    Ok(entries)
}

/// The text of a string in double quotes, with C's escapes for them, a
/// backslash, a new line and a tab.
fn unquoted(s: &str) -> Result<String, String> {
    let inner = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).ok_or("a string in double quotes expected")?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '"' => return Err("a double quote inside a string needs a backslash".into()),
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                Some('r') => '\r',
                Some(c @ ('"' | '\\')) => c,
                other => return Err(format!("unknown escape \\{}", other.map(String::from).unwrap_or_default())),
            },
            c => c,
        });
    }
    Ok(out)
}

/// What a translation must have as its English text does (ADR-0237
/// decision 5); empty when all is well.
pub fn faults(english: &str, text: &str) -> Vec<&'static str> {
    let mut out = Vec::new();
    let mut same = |what: &'static str, is: bool| if !is { out.push(what) };
    same("the mnemonic", mnemonic(english) == mnemonic(text));
    same("the key after the tab", key(english) == key(text));
    same("the ...", english.contains("...") == text.contains("..."));
    same("the colon at the end", ends_in_colon(english) == ends_in_colon(text));
    same("the places for values", places(english) == places(text));
    same("the spaces around it", outer_spaces(english) == outer_spaces(text));
    out
}

fn mnemonic(s: &str) -> Option<char> { Some(s.split_once('~')?.1.chars().next()?.to_ascii_lowercase()) }
fn key(s: &str) -> Option<&str> { Some(s.split_once('\t')?.1) }
fn ends_in_colon(s: &str) -> bool { s.trim_end().ends_with([':', '：']) }
fn outer_spaces(s: &str) -> (usize, usize) {
    (s.len() - s.trim_start_matches(' ').len(), s.len() - s.trim_end_matches(' ').len())
}

/// The places for values: those of `printf`, in order and without their
/// widths, then those in braces, sorted.
fn places(s: &str) -> Vec<String> {
    let mut printf = Vec::new();
    let mut rest = s;
    while let Some((_, after)) = rest.split_once('%') {
        let spec = after.trim_start_matches(['-', '+', '#', '0']);
        let spec = spec.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        let end = spec.find(|c: char| !matches!(c, 'l' | 'h' | 'z' | '*' | '.')).unwrap_or(spec.len());
        match spec[end..].chars().next() {
            Some(c) if c.is_ascii_alphabetic() => printf.push(spec[..end + 1].to_string()),
            _ => {}
        }
        rest = after.strip_prefix('%').unwrap_or(after);
    }
    let mut braces: Vec<String> = s.split('{').skip(1).filter_map(|p| Some(p.split_once('}')?.0.to_string())).collect();
    braces.sort_unstable();
    printf.extend(braces);
    printf
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(file: &str) -> Vec<(String, String)> { parse(file).unwrap().into_iter().map(|e| (e.english, e.text)).collect() }

    #[test]
    fn entries_with_their_translations() {
        let file = "# a comment\nmsgid \"\"\nmsgstr \"\"\n\"Language: ja\\n\"\n\n#: file.c:1\nmsgid \"~Open\\tCtrl+O\"\nmsgstr \"開く(~O)\\tCtrl+O\"\n\
                    msgid \"\"\n\"one \"\n\"two\"\nmsgstr \"一\"\n\"二\"\n#, c-format, fuzzy\nmsgid \"unsure\"\nmsgstr \"?\"\nmsgid \"none\"\nmsgstr \"\"\nmsgid \"a \\\"b\\\\\"\nmsgstr \"c\"";
        // The header and the text that begins empty are told apart by the whole text.
        assert_eq!(pairs(file), [("~Open\tCtrl+O".into(), "開く(~O)\tCtrl+O".into()), ("one two".into(), "一二".into()), ("a \"b\\".into(), "c".into())]);
        assert_eq!(parse(file).unwrap()[1].line, 9);
        assert_eq!(pairs(""), []);
    }

    #[test]
    fn what_is_not_read_is_refused() {
        for (file, line) in [("msgid \"a\"", 1), ("msgstr \"a\"", 1), ("msgid \"a\"\nmsgid \"b\"\nmsgstr \"c\"", 1), ("\"a\"", 1), ("msgid a", 1),
                             ("msgid \"a\\q\"", 1), ("msgid \"a\"b\"", 1), ("msgctxt \"menu\"", 1), ("msgid \"a\"\nmsgid_plural \"b\"", 2),
                             ("msgid \"a\"\nmsgstr[0] \"b\"", 2), ("msgid \"a\"\nmsgstr \"b\"\nmsgid \"a\"\nmsgstr \"c\"", 3)] {
            let error = parse(file).unwrap_err();
            assert!(error.starts_with(&format!("line {line}:")), "{file:?}: {error}");
        }
    }

    #[test]
    fn a_translation_keeps_what_the_program_needs() {
        for (english, text) in [("~Open...\tCtrl+O", "開く(~O)...\tCtrl+O"), ("~Find...", "尋找(~F)..."), ("Se~cond:", "第二(~C)："), ("%lu of %-5s", "%lu/%s"),
                                ("{a} and {b}", "{b}と{a}"), ("100% done", "完了"), ("%d%%", "%d%%"), ("  two", "  二"), ("Colour", "顏色"), ("~Find...", "尋找...(~F)")] {
            assert_eq!(faults(english, text), [""; 0], "{english:?} {text:?}");
        }
        for (english, text, fault) in [("~Open", "開く", "the mnemonic"), ("~Open", "開く(~P)", "the mnemonic"), ("Open", "開く(~O)", "the mnemonic"),
                                       ("Undo\tCtrl+Z", "復原", "the key after the tab"), ("Find...", "尋找", "the ..."), ("Find", "尋找...", "the ..."),
                                       ("Name:", "名稱", "the colon at the end"), ("%s: %lu", "%lu: %s", "the places for values"), ("%lu", "%u", "the places for values"),
                                       ("{name}", "名稱", "the places for values"), ("  two", "二", "the spaces around it")] {
            assert!(faults(english, text).contains(&fault), "{english:?} {text:?}: {:?}", faults(english, text));
        }
    }
}
