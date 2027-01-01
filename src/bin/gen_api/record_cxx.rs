// SPDX-License-Identifier: GPL-3.0-or-later
//! What `record.rs` writes down that is source text a program compiles
//! into itself: the bodies of the C headers' inline functions, and the C++
//! headers' declarations. clang says where each begins and ends, in the text
//! the preprocessor made, so that only what a compiler sees is a change.

use super::rust_sys::{run_clang_cxx, top_level_files, Arch, AST};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

/// The C++ headers' folder in the SDK's `include`.
pub const CXX: &str = "c++/";

/// The headers after the preprocessor: what a compiler gets, macros and
/// constants already their values.
pub struct Expanded { text: String, tree: Value }

impl Expanded {
    /// `clang` runs clang on a source, with more arguments.
    pub fn new(source: &str, clang: impl Fn(&str, &[&str]) -> Result<String, String>) -> Result<Expanded, String> {
        let text = clang(source, &["-E", "-P"])?;
        let tree = serde_json::from_str(&clang(&text, &AST)?).map_err(|e| format!("clang's JSON: {e}"))?;
        Ok(Expanded { text, tree })
    }

    /// The same declarations as those of the source's own tree, in order.
    pub fn declarations(&self, as_many: usize) -> Result<&[Value], String> {
        self.tree["inner"].as_array().filter(|d| d.len() == as_many).map(Vec::as_slice)
            .ok_or_else(|| "the preprocessed headers declare something else".to_owned())
    }

    /// The text of `d`.
    fn of(&self, d: &Value) -> Result<String, String> {
        let place = |at: &Value, key: &str| at[key].as_u64().and_then(|n| usize::try_from(n).ok());
        let (begin, end) = (&d["range"]["begin"], &d["range"]["end"]);
        place(begin, "offset").zip(place(end, "offset").zip(place(end, "tokLen")))
            .and_then(|(a, (b, len))| self.text.get(a..b.checked_add(len)?)).map(tidy)
            .ok_or_else(|| format!("clang does not say where {} stands", d["name"].as_str().unwrap_or("a body")))
    }

    /// What function `d` does with its arguments, when it has a body: their
    /// names, in their order, and the body.
    pub fn body(&self, d: &Value) -> Result<Option<String>, String> {
        let inner = || d["inner"].as_array().into_iter().flatten();
        let Some(body) = inner().find(|s| s["kind"] == "CompoundStmt") else { return Ok(None) };
        let names: Vec<&str> = inner().filter(|p| p["kind"] == "ParmVarDecl").map(|p| p["name"].as_str().unwrap_or("")).collect();
        Ok(Some(format!("({}) {}", names.join(", "), self.of(body)?)))
    }
}

/// `text` with each run of white space one space, but in strings and
/// characters.
fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quote = None;
    let mut escaped = false;
    for c in text.chars() {
        if quote.is_none() && c.is_whitespace() {
            if !out.ends_with(' ') { out.push(' '); }
            continue;
        }
        match quote {
            None if c == '"' || c == '\'' => quote = Some(c),
            Some(q) if q == c && !escaped => quote = None,
            _ => {}
        }
        escaped = quote.is_some() && c == '\\' && !escaped;
        out.push(c);
    }
    out.trim().to_owned()
}

/// What a template's declaration is known by: its text up to the body, or
/// to the `=` of what it stands for. Two of one name differ in it.
fn template_key(text: &str) -> &str {
    let (mut open, mut before) = (0i32, ' ');
    for (at, c) in text.char_indices() {
        match c {
            '<' | '(' => open += 1,
            ')' => open -= 1,
            '>' if before != '-' => open -= 1,
            '{' => return text[..at].trim(),
            '=' if open == 0 && !text[..at].ends_with("operator") => return text[..at].trim(),
            _ => {}
        }
        before = c;
    }
    text.trim()
}

/// Add what the C++ headers `names` declare for a program of `arch`:
/// name and type, and the text.
pub fn read(add: &mut dyn FnMut(&str, String), clang: &str, include: &Path, arch: Arch, names: &[&str]) -> Result<(), String> {
    let source: String = names.iter().map(|h| format!("#include <{}>\n", h.trim_start_matches(CXX))).collect();
    let clang = |source: &str, extra: &[&str]| run_clang_cxx(clang, include, arch, source, &include.join(CXX), extra);
    let json = clang(&source, &AST)?;
    let files = top_level_files(&json);
    let expanded = Expanded::new(&source, clang)?;
    let decls = expanded.declarations(files.len())?;
    let root = format!("{}/", include.display());
    let mut reader = Reader { expanded: &expanded, said: BTreeMap::new(), classes: Vec::new() };
    for (d, file) in decls.iter().zip(&files) {
        if file.strip_prefix(&root).is_some_and(|h| names.contains(&h)) { reader.declaration("", "", d)?; }
    }
    let Reader { classes, said, .. } = reader;
    for (name, text) in said { add(&name, text); }
    let mut asked = source;
    for (n, class) in classes.iter().enumerate() {
        let _ = writeln!(asked, "enum __wrp_{n} : unsigned long long {{ __wrp_size_{n} = sizeof({class}), __wrp_align_{n} = alignof({class}) }};");
    }
    let json: Value = serde_json::from_str(&clang(&asked, &AST)?).map_err(|e| format!("clang's JSON: {e}"))?;
    let value = |name: String| json["inner"].as_array().into_iter().flatten().filter(|d| d["kind"] == "EnumDecl")
        .flat_map(|d| d["inner"].as_array().into_iter().flatten()).find(|e| e["name"] == name.as_str())
        .and_then(|e| e["inner"][0]["value"].as_str().map(str::to_owned)).ok_or_else(|| format!("clang did not work out {name}"));
    for (n, class) in classes.iter().enumerate() {
        add(&format!("sizeof {class}"), format!("{} bytes, aligned to {}", value(format!("__wrp_size_{n}"))?, value(format!("__wrp_align_{n}"))?));
    }
    Ok(())
}

struct Reader<'a> { expanded: &'a Expanded, said: BTreeMap<String, String>, classes: Vec<String> }

impl Reader<'_> {
    /// `name` is `text`. Two things of one name would hide each other.
    fn say(&mut self, name: String, text: String) -> Result<(), String> {
        // ` = ` ends the name in the record's file.
        let name = name.replace(" = ", "=");
        match self.said.get(&name) {
            Some(other) if *other != text => Err(format!("{name} is two things: {other}, and {text}")),
            _ => { self.said.insert(name, text); Ok(()) }
        }
    }

    /// `access` is who may use it, for a member of a class (`public: `).
    fn declaration(&mut self, scope: &str, access: &str, d: &Value) -> Result<(), String> {
        let name = format!("{scope}{}", d["name"].as_str().unwrap_or("").trim_start_matches("::"));
        if d["isInvalid"].as_bool() == Some(true) { return Err(format!("{name} is invalid")); }
        if d["isImplicit"].as_bool() == Some(true) { return Ok(()); }
        let inner = d["inner"].as_array().into_iter().flatten();
        let attributes: String = inner.clone().filter(|a| a["implicit"].as_bool() != Some(true))
            .filter_map(|a| a["kind"].as_str()?.strip_suffix("Attr"))
            // clang's own on `operator new` and `delete`; no header says it.
            .filter(|a| *a != "Visibility").map(|a| format!(" [{a}]")).collect();
        match d["kind"].as_str().unwrap_or("") {
            "NamespaceDecl" => { for d in inner { self.declaration(&format!("{name}::"), "", d)?; } }
            "LinkageSpecDecl" => { for d in inner { self.declaration(scope, access, d)?; } }
            // What a class is, then each of its members by itself: where
            // the fields and the virtual functions stand is what other
            // code was compiled with.
            "CXXRecordDecl" if d["completeDefinition"].as_bool() == Some(true) => {
                let text = self.expanded.of(d)?;
                let head = text.split('{').next().unwrap_or("").trim().to_owned();
                let order: Vec<&str> = inner.clone().filter(|m| m["kind"] == "FieldDecl" || m["virtual"].as_bool() == Some(true))
                    .filter_map(|m| m["name"].as_str()).collect();
                self.say(name.clone(), format!("{access}{head} {{ {} }}{attributes}", order.join(", ")))?;
                self.classes.push(name.clone());
                let mut access = if d["tagUsed"] == "class" { "private" } else { "public" };
                for d in inner {
                    if d["kind"] == "AccessSpecDecl" { access = d["access"].as_str().ok_or_else(|| format!("{name}: whose is what follows?"))?; }
                    self.member(&name, &format!("{access}: "), d)?;
                }
            }
            kind if kind.ends_with("Decl") && kind != "AccessSpecDecl" && kind != "EmptyDecl" => {
                let ty = d["type"]["qualType"].as_str().filter(|_| !kind.contains("Typedef")).map_or(String::new(), |t| format!(": {t}"));
                let link = d["mangledName"].as_str().map_or(String::new(), |l| format!(" as {l}"));
                let text = self.expanded.of(d)?;
                // Specialisations and overloads share their name, and a
                // friend or an assertion has none.
                let key = if kind.contains("Template") { format!("{scope}{}", template_key(&text)) }
                    else if d["name"].as_str().is_none_or(str::is_empty) { format!("{scope}{text}") }
                    else { format!("{name}{ty}") };
                self.say(key, format!("{access}{text}{attributes}{link}"))?;
            }
            _ => {}
        }
        Ok(())
    }

    /// A member of `class`, with who may use it (`access`).
    fn member(&mut self, class: &str, access: &str, d: &Value) -> Result<(), String> {
        // The class's own name inside it.
        if d["kind"] == "CXXRecordDecl" && d["completeDefinition"].as_bool() != Some(true) { return Ok(()); }
        self.declaration(&format!("{class}::"), access, d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_tidied_without_touching_its_strings() {
        assert_eq!(tidy("{\n return  1;\n\t}"), "{ return 1; }");
        assert_eq!(tidy("{ f(\"\\\"  no\", '\"', '\\'',  \"\\\\\",  1);  }"), "{ f(\"\\\"  no\", '\"', '\\'', \"\\\\\", 1); }");
    }

    const HEADER: &str = "#define MADE(name) void name() { (void)LOW; }
#define LOW 1
namespace std {
MADE(made)
class base { public: base() noexcept {} virtual ~base(); virtual int what() const noexcept; int number; protected: short small; };
class deleted : public base { deleted(const deleted &) = delete; };
[[noreturn]] void stop() noexcept;
template <class T> struct same { typedef T type; };
template <class T> struct same<T &> { typedef T type; };
template <class T> constexpr T twice(T a) { return a + a; }
template <class T, class U = T> T changed(T a, U b) { return b; }
template <class T, class U = T> T kept(T a, U b) { return a; }
extern const int counter;
enum class level : char { FIRST, LAST };
using number = int;
using ::global;
}
void *operator new[](unsigned long a, int) noexcept;
";

    fn declared(header: &str) -> Result<BTreeMap<String, String>, String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(CXX)).unwrap();
        std::fs::write(dir.path().join("c.h"), "int global(int);\n").unwrap();
        std::fs::write(dir.path().join(CXX).join("one"), format!("#include <c.h>\n{header}")).unwrap();
        let mut out = BTreeMap::new();
        read(&mut |name, value| { out.insert(name.to_owned(), value); }, "clang", dir.path(), Arch::X86_64, &["c++/one"])?;
        Ok(out)
    }

    /// Whatever changes in a C++ header changes what is written of it.
    #[test]
    fn a_change_of_a_cxx_header_shows() {
        if super::super::rust_sys::clang_major("clang").is_none() { eprintln!("skipping: no clang"); return; }
        let old = declared(HEADER).unwrap();
        for (name, value) in [
            ("std::base", "class base { ~base, what, number, small }"),
            ("std::made: void ()", "void made() { (void)1; } as _ZSt4madev"),
            ("std::global", "using ::global"),
            ("sizeof std::base", "16 bytes, aligned to 8"),
            ("std::base::what: int () const noexcept", "public: virtual int what() const noexcept as _ZNKSt4base4whatEv"),
            ("std::stop: void () noexcept", "void stop() noexcept [CXX11NoReturn] as _ZSt4stopv"),
            ("std::base::small: short", "protected: short small"),
            ("std::template <class T, class U=T> T kept(T a, U b)", "template <class T, class U = T> T kept(T a, U b) { return a; }"),
            ("std::template <class T> constexpr T twice(T a)", "template <class T> constexpr T twice(T a) { return a + a; }"),
        ] {
            assert_eq!(old.get(name).map(String::as_str), Some(value), "{name} in {old:#?}");
        }
        assert!(!old.keys().any(|k| k.starts_with("global")), "the C header's are the other lines'");
        for (from, to) in [
            ("virtual ~base(); virtual int what() const noexcept;", "virtual int what() const noexcept; virtual ~base();"),
            ("int number; protected: short small;", "short number; protected: short small;"),
            ("base() noexcept {}", "base() noexcept { number = 1; }"), ("= delete", "= default"), ("class deleted : public base", "class deleted : base"),
            ("protected:", "private:"), ("return b;", "return a;"), ("{ return a; }", "{ return b; }"), ("[[noreturn]] ", ""), ("same<T &> { typedef T type; }", "same<T &> { typedef T *type; }"), ("a + a", "a * 2"),
            ("extern const int", "extern const short"), ("FIRST, LAST", "LAST, FIRST"), ("LOW 1", "LOW 2"), ("void name() {", "void name() { LOW;"), ("number = int", "number = short"), ("using ::global;", ""),
            ("unsigned long a, int) noexcept", "unsigned long a, int)"),
        ] {
            assert_eq!(HEADER.matches(from).count(), 1, "{from}");
            let new = declared(&HEADER.replace(from, to)).unwrap();
            assert!(old.iter().any(|(k, v)| new.get(k) != Some(v)), "{from:?} to {to:?}");
        }
        assert_eq!(declared(&HEADER.replace("extern const int", "/* said\n   why */ extern  const int")).unwrap(), old, "a comment is no change");
        assert!(declared("nothing at all;\n").is_err());
        assert_eq!(template_key("template <class T, class U = T> auto f(T a = 1) -> T { return a; }"), "template <class T, class U = T> auto f(T a = 1) -> T");
        assert_eq!(template_key("template <class U> A &operator=(const A<U> &) = delete"), "template <class U> A &operator=(const A<U> &)");
        let mut reader = Reader { expanded: &Expanded { text: String::new(), tree: Value::Null }, said: BTreeMap::new(), classes: Vec::new() };
        assert!(reader.say("f".into(), "1".into()).and(reader.say("f".into(), "1".into())).is_ok());
        assert!(reader.say("f".into(), "2".into()).is_err(), "one would hide the other");
    }
}
