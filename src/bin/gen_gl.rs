// SPDX-License-Identifier: GPL-3.0-or-later
//
// gen_gl — make the graphics process's tables of OpenGL and OpenGL ES
// (ADR-0217).
//
// The sources: `targets/os2api.def` has the ordinals of OPENGL, GLESV2 and
// EGL, Khronos' registries (vendor/opengl/gl.xml and egl.xml, fetched by
// `vendor/setup_opengl_registry.sh`) what each call is. From them, for
// OPENGL in src/gpu/gl and for GLESV2 in src/gpu/gles:
//
//   tables.rs     each call's arguments and result, and its ordinal by name
//   dispatch.rs   each call on the driver's function
//
// and the headers for programs built with the SDK: sdk/include/GL/gl.h,
// GLES2, GLES3 and EGL.
//
//   gen_gl check    whether they are what the sources give (exit 1 if not)
//   gen_gl write    write them
//
// GLU's and PGL's calls are Warpine's own code (`loader/opengl*.rs`) and are
// not in the tables, nor are EGL's (`loader/egl.rs`). A length the registry
// only describes ("COMPSIZE") is told by each `sizes.rs`; a pointer that is
// no plain data is an `Address`, whose call has code of its own.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;

use roxmltree::{Document, Node};

const DEF: &str = "targets/os2api.def";
const REGISTRY: &str = "vendor/opengl/gl.xml";
const EGL_REGISTRY: &str = "vendor/opengl/egl.xml";
const HEADER: &str = "sdk/include/GL/gl.h";

/// The versions whose constants the header has.
const VERSIONS: [&str; 2] = ["GL_VERSION_1_0", "GL_VERSION_1_1"];
/// The extensions without calls whose constants it has too: those
/// `gpu/gl/server.rs` lets a program see.
const SERVER: &str = "src/gpu/gl/server.rs";
const ES_SERVER: &str = "src/gpu/gles/server.rs";
/// OpenGL ES' versions, each with its header.
const ES_VERSIONS: [(&str, &str); 4] = [("GL_ES_VERSION_2_0", "GLES2/gl2.h"), ("GL_ES_VERSION_3_0", "GLES3/gl3.h"),
                                        ("GL_ES_VERSION_3_1", "GLES3/gl31.h"), ("GL_ES_VERSION_3_2", "GLES3/gl32.h")];
const EGL_VERSIONS: [&str; 6] = ["EGL_VERSION_1_0", "EGL_VERSION_1_1", "EGL_VERSION_1_2", "EGL_VERSION_1_3", "EGL_VERSION_1_4", "EGL_VERSION_1_5"];

/// One of the two modules with tables.
struct Module { name: &'static str, of: &'static str, dir: &'static str, is_es: bool }
const GL: Module = Module { name: "OPENGL", of: "OpenGL", dir: "src/gpu/gl", is_es: false };
const ES: Module = Module { name: "GLESV2", of: "OpenGL ES", dir: "src/gpu/gles", is_es: true };

type Result<T> = std::result::Result<T, String>;

/// An argument: its name, its type without `const` and `*`, whether it is a
/// pointer, whether to what is read, and its length.
struct Param {
    name: String,
    ty: String,
    /// How many `*` its type has.
    stars: usize,
    read: bool,
    len: Option<String>,
}

struct Command {
    ret: String,
    params: Vec<Param>,
}

fn all_text(n: &Node) -> String { n.descendants().filter(|d| d.is_text()).filter_map(|d| d.text()).collect() }

/// The type in `text`, the declaration of `name`.
fn type_of(text: &str, name: &str) -> String {
    text.trim().strip_suffix(name).unwrap_or(text).replace("const", "").replace('*', "").trim().to_string()
}

fn commands(xml: &str) -> Result<BTreeMap<String, Command>> {
    let doc = Document::parse(xml).map_err(|e| format!("{REGISTRY}: {e}"))?;
    let named = |n: &Node| n.children().find(|c| c.has_tag_name("name")).and_then(|c| c.text()).map(str::to_string);
    let list = doc.root_element().children().find(|c| c.has_tag_name("commands")).ok_or("no commands")?;
    let mut all = BTreeMap::new();
    for c in list.children().filter(|c| c.has_tag_name("command")) {
        let proto = c.children().find(|p| p.has_tag_name("proto")).ok_or("a command without a prototype")?;
        let name = named(&proto).ok_or("a command without a name")?;
        let text = all_text(&proto);
        let mut ret = type_of(&text, &name);
        if text.contains('*') { ret.push('*'); }
        let params = c.children().filter(|p| p.has_tag_name("param")).map(|p| {
            let (text, name) = (all_text(&p), named(&p).ok_or("a parameter without a name")?);
            Ok(Param { ty: type_of(&text, &name), stars: text.matches('*').count(), read: text.contains("const"), len: p.attribute("len").map(str::to_string), name })
        }).collect::<Result<_>>()?;
        all.insert(name, Command { ret, params });
    }
    Ok(all)
}

/// The table's and Rust's type of a scalar.
fn scalar(ty: &str) -> Result<(&'static str, &'static str)> {
    Ok(match ty {
        "GLenum" | "GLbitfield" | "GLuint" => ("U32", "u32"),
        "GLint" | "GLsizei" => ("I32", "i32"),
        "GLboolean" | "GLubyte" => ("U8", "u8"),
        "GLbyte" => ("I8", "i8"),
        "GLchar" => ("U8", "u8"),
        "GLint64" | "GLintptr" | "GLsizeiptr" => ("I64", "i64"),
        "GLuint64" => ("U64", "u64"),
        "GLshort" => ("I16", "i16"),
        "GLushort" => ("U16", "u16"),
        "GLfloat" | "GLclampf" => ("F32", "f32"),
        "GLdouble" | "GLclampd" => ("F64", "f64"),
        "void" => ("U8", "u8"),
        _ => return Err(format!("the type {ty} is not known")),
    })
}

/// The length of a pointer's data.
fn length(module: &Module, call: &str, params: &[Param], p: &Param) -> String {
    let len = p.len.as_deref().unwrap_or("COMPSIZE()");
    // (The registry says 1, but `GL_CURRENT_VERTEX_ATTRIB` has four.)
    if module.is_es && matches!(call, "glGetVertexAttribIiv" | "glGetVertexAttribIuiv") { return "Len::Const(4)".into(); }
    if let Ok(n) = len.parse::<u8>() { return format!("Len::Const({n})"); }
    let place = |name: &str| params.iter().position(|o| o.name == name);
    if let Some(i) = place(len) { return format!("Len::Arg({i})"); }
    if module.is_es {
        let words = len.strip_prefix("COMPSIZE(").and_then(|l| l.strip_suffix(')'));
        if p.ty == "GLchar" { return place("length").map_or("Len::Text".into(), |i| format!("Len::TextOf({i})")); }
        if let Some((n, each)) = len.split_once('*') && let Some(i) = place(n) { return format!("Len::Times({i}, {each})"); }
        if let Some(i) = len.strip_suffix(" / 4").and_then(place) { return format!("Len::Bytes({i})"); }
        if words == Some("uniformCount,pname") && let Some(i) = place("uniformCount") { return format!("Len::Arg({i})"); }
        if words == Some("buffer") && let Some(i) = place("buffer") { return format!("Len::Name({i})"); }
        if !p.read && call.starts_with("glGet") { return "Len::Few".into(); }
    }
    match place("pname") {
        Some(i) if len == "COMPSIZE(pname)" => format!("Len::Name({i})"),
        _ => "Len::Rule".to_string(),
    }
}

/// A parameter's row in the table, its type in Rust, and the argument `i`
/// as one of it.
fn parameter(module: &Module, call: &str, params: &[Param], i: usize) -> Result<(String, String, String)> {
    let p = &params[i];
    // A pointer to pointers, one without a length, a callback, an object.
    let is_plain = p.stars == 1 && (p.ty != "void" || p.len.is_some()) || !module.is_es && p.stars > 0;
    if p.stars > 0 && !is_plain || matches!(&*p.ty, "GLsync" | "GLDEBUGPROC") {
        return Ok(("Param::Address".into(), "*const u8".into(), format!("from(a[{i}])")));
    }
    let (table, rust) = scalar(&p.ty)?;
    Ok(if p.stars > 0 {
        (format!("Param::{}(Ty::{table}, {})", if p.read { "In" } else { "Out" }, length(module, call, params, p)),
         format!("*{} {rust}", if p.read { "const" } else { "mut" }), format!("{}(a[{i}])", if p.read { "from" } else { "to" }))
    } else {
        let value = match rust { "f32" => format!("f32::from_bits(a[{i}] as u32)"), "f64" => format!("f64::from_bits(a[{i}])"), _ => format!("a[{i}] as {rust}") };
        (format!("Param::Value(Ty::{table})"), rust.to_string(), value)
    })
}

/// The `gl` calls of `module`: ordinals and names.
fn offered<'a>(def: &'a str, module: &Module) -> Result<Vec<(u32, &'a str)>> {
    let mut all = Vec::new();
    for line in def.lines().filter_map(|l| l.strip_prefix(module.name)?.strip_prefix('.')) {
        let mut words = line.split_whitespace();
        let (Some(ordinal), Some(name)) = (words.next().and_then(|o| o.parse().ok()), words.next()) else { return Err(format!("{}.{line}", module.name)) };
        if name.starts_with("gl") && !name.starts_with("glu") { all.push((ordinal, name)); }
    }
    all.sort();
    Ok(all)
}

fn generate(def: &str, xml: &str, module: &Module) -> Result<(String, String)> {
    let commands = commands(xml)?;
    let calls = offered(def, module)?;
    let (of, name_of) = (module.of, module.name);
    let head = "// SPDX-License-Identifier: GPL-3.0-or-later\n\
// Generated by gen_gl from targets/os2api.def and Khronos' OpenGL registry\n\
// (Copyright 2013-2026 The Khronos Group Inc., Apache-2.0): do not edit, run\n\
// `cargo run --bin gen_gl -- write`.\n\n";
    let (mut ordinals, mut rows, mut arms) = (String::new(), String::new(), String::new());
    for (at, &(ordinal, name)) in calls.iter().enumerate() {
        let c = commands.get(name).ok_or_else(|| format!("{name} is not in the registry"))?;
        // What the row says of the result; Rust's type of it, and what makes
        // it a number.
        let (ret, result, value) = match &*c.ret {
            "void" => ("Nothing", String::new(), "; 0"),
            "GLubyte*" => ("Text", " -> *const u8".into(), ".expose_provenance() as u64"),
            "void*" | "GLsync" => ("Value", " -> *const u8".into(), ".expose_provenance() as u64"),
            other => ("Value", format!(" -> {}", scalar(other)?.1), " as u64"),
        };
        let all = (0..c.params.len()).map(|i| parameter(module, name, &c.params, i)).collect::<Result<Vec<_>>>()?;
        let list = |of: fn(&(String, String, String)) -> &str| all.iter().map(of).collect::<Vec<_>>().join(", ");
        let _ = writeln!(ordinals, "    pub const {name}: u32 = {ordinal};");
        let _ = writeln!(rows, "    Call {{ ordinal: {ordinal}, name: \"{name}\", ret: Ret::{ret}, params: &[{}] }},", list(|p| &p.0));
        let _ = writeln!(arms, "            {ordinal} => {{ let f: extern \"C\" fn({}){result} = transmute(f[{at}]?); f({}){value} }}", list(|p| &p.1), list(|p| &p.2));
    }
    let types = if module.is_es { "super::super::gl" } else { "super" };
    let tables = format!("{head}//! Each `gl` call of `{name_of}`: its arguments and result.\n\n\
use {types}::{{Call, Len, Param, Ret, Ty}};\n\n\
/// The calls' ordinals by their names.\n#[allow(non_upper_case_globals)]\npub mod o {{\n{ordinals}}}\n\n\
pub static CALLS: [Call; {}] = [\n{rows}];\n", calls.len());
    let dispatch = format!("{head}//! Each `gl` call of `{name_of}` on the driver's function.\n\n\
use std::mem::transmute;\n\n\
use super::tables::CALLS;\n\n\
/// The driver's functions, in the order of [`CALLS`].\n\
pub type Functions = [Option<unsafe extern \"C\" fn()>; CALLS.len()];\n\n\
fn from<T>(address: u64) -> *const T {{ std::ptr::with_exposed_provenance(address as usize) }}\n\
fn to<T>(address: u64) -> *mut T {{ std::ptr::with_exposed_provenance_mut(address as usize) }}\n\n\
/// Call `ordinal` with the arguments `a`: its result, or 0. `None`: the\n\
/// driver has no such function, or there is no such call.\n\
///\n\
/// # Safety\n\
///\n\
/// `f` has the functions of these names, a context of theirs is current on\n\
/// this thread, and `a` has the call's arguments, each pointer null or to\n\
/// memory of the length {of} gives it.\n\
#[allow(clippy::unnecessary_cast, clippy::missing_transmute_annotations)]\n\
pub unsafe fn run(ordinal: u32, f: &Functions, a: &[u64]) -> Option<u64> {{\n\
    // SAFETY: each type is the function's by Khronos' registry; the rest is\n\
    // the caller's word.\n    \
    Some(unsafe {{\n        match ordinal {{\n{arms}            _ => return None,\n        }}\n    }})\n}}\n");
    Ok((tables, dispatch))
}

/// The names in `KNOWN_EXTENSIONS` of the server's source.
fn extensions(server: &str) -> Vec<&str> {
    let list = server.split_once("const KNOWN_EXTENSIONS").and_then(|(_, r)| r.split_once("];")).map_or("", |(l, _)| l);
    list.split('"').skip(1).step_by(2).collect()
}

/// The parts of a header: the constants of features and extensions, and the
/// declarations of calls.
struct Headers<'a> { doc: Document<'a>, values: BTreeMap<String, String> }

impl<'a> Headers<'a> {
    fn of(path: &str, xml: &'a str) -> Result<Headers<'a>> {
        let doc = Document::parse(xml).map_err(|e| format!("{path}: {e}"))?;
        let values = doc.root_element().children().filter(|c| c.has_tag_name("enums")).flat_map(|c| c.children().filter(|e| e.has_tag_name("enum")).collect::<Vec<_>>())
            .filter_map(|e| Some((e.attribute("name")?.to_string(), e.attribute("value")?.to_string()))).collect();
        Ok(Headers { doc, values })
    }

    fn part(&self, tag: &str, name: &str) -> Result<Node<'_, 'a>> {
        self.doc.descendants().find(|n| n.has_tag_name(tag) && n.attribute("name") == Some(name)).ok_or_else(|| format!("no {name}"))
    }

    /// The constants of these features or extensions, each under its name;
    /// those of an extension for another API alone are left out.
    fn defines(&self, tag: &str, names: &[&str], api: &str) -> Result<String> {
        let (mut defines, mut told) = (String::new(), std::collections::BTreeSet::new());
        for title in names {
            let _ = writeln!(defines, "\n/* {title} */");
            for require in self.part(tag, title)?.children().filter(|r| r.has_tag_name("require") && r.attribute("api").is_none_or(|a| a == api)) {
                for name in require.children().filter(|e| e.has_tag_name("enum")).filter_map(|e| e.attribute("name")) {
                    if !told.insert(name) { continue; }
                    let _ = writeln!(defines, "#define {name} {}", self.values.get(name).ok_or_else(|| format!("{name} has no value"))?);
                }
            }
        }
        Ok(defines)
    }

    /// The calls that `is_wanted`, declared: `convention` before the name.
    /// `pointers`: also a type of each, as `eglGetProcAddress`' users have.
    /// `link`: the macro that says what the linker calls it, if there is one.
    fn declarations(&self, is_wanted: impl Fn(&str) -> bool, convention: &str, pointers: bool, link: Option<&str>) -> Result<String> {
        let mut calls = String::new();
        let list = self.doc.root_element().children().find(|c| c.has_tag_name("commands")).ok_or("no commands")?;
        for c in list.children().filter(|c| c.has_tag_name("command")) {
            let proto = c.children().find(|p| p.has_tag_name("proto")).ok_or("a command without a prototype")?;
            let name = proto.children().find(|n| n.has_tag_name("name")).and_then(|n| n.text()).unwrap_or_default();
            if !is_wanted(name) { continue; }
            let text = all_text(&proto);
            let ret = text.trim().strip_suffix(name).unwrap_or_default().trim();
            let params: Vec<String> = c.children().filter(|p| p.has_tag_name("param")).map(|p| all_text(&p).trim().to_string()).collect();
            let params = if params.is_empty() { "void".into() } else { params.join(", ") };
            let _ = writeln!(calls, "{ret} {convention} {name}({params}){};", link.map_or(String::new(), |l| format!(" {l}({name})")));
            if pointers { let _ = writeln!(calls, "typedef {ret} ({convention} *PFN{}PROC)({params});", name.to_uppercase()); }
        }
        Ok(calls)
    }
}

/// A header's text: what it is, what it includes, and its content.
fn header_text(path: &str, from: &str, what: &str, before: &str, content: &str) -> String {
    let guard: String = path.rsplit('/').next().unwrap_or(path).chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("/* SPDX-License-Identifier: GPL-3.0-or-later AND Apache-2.0 */\n\
/* Generated by gen_gl from targets/os2api.def and Khronos' {from} registry\n \
* (Copyright 2013-2026 The Khronos Group Inc., Apache-2.0): do not edit, run\n \
* `cargo run --bin gen_gl -- write`.\n \
*\n \
* {what} */\n#ifndef __{guard}_\n#define __{guard}_\n\n{before}\n\
#ifdef __cplusplus\nextern \"C\" {{\n#endif\n{content}\n#ifdef __cplusplus\n}}\n#endif\n\n#endif /* __{guard}_ */\n")
}

/// `GL/gl.h`: OPENGL's calls and OpenGL 1.1's constants.
fn header(def: &str, xml: &str, extensions: &[&str]) -> Result<String> {
    let h = Headers::of(REGISTRY, xml)?;
    let wanted = offered(def, &GL)?;
    let content = format!("\n\
typedef unsigned int GLenum;\ntypedef unsigned char GLboolean;\ntypedef unsigned int GLbitfield;\ntypedef void GLvoid;\n\
typedef signed char GLbyte;\ntypedef short GLshort;\ntypedef int GLint;\ntypedef int GLsizei;\ntypedef unsigned char GLubyte;\n\
typedef unsigned short GLushort;\ntypedef unsigned int GLuint;\ntypedef float GLfloat;\ntypedef float GLclampf;\n\
typedef double GLdouble;\ntypedef double GLclampd;\n{}{}\n{}",
        h.defines("feature", &VERSIONS, "gl")?, h.defines("extension", extensions, "gl")?, h.declarations(|n| wanted.iter().any(|w| w.1 == n), "APIENTRY", false, None)?);
    Ok(header_text(HEADER, "OpenGL", "gl.h - OpenGL 1.1 (ADR-0217). glu.h has the utility library, pgl.h what\n * ties OpenGL to PM windows.", "#include <os2.h>\n", &content))
}

/// OpenGL ES' headers and EGL's: each path and text.
fn es_headers(def: &str, xml: &str, egl_xml: &str, extensions: &[&str]) -> Result<Vec<(String, String)>> {
    let h = Headers::of(REGISTRY, xml)?;
    let wanted = offered(def, &ES)?;
    let mut all = Vec::new();
    let path = |name: &str| format!("sdk/include/{name}");
    let platform = "#include <GLES2/gl2platform.h>\n";
    for (n, (version, name)) in ES_VERSIONS.iter().enumerate() {
        let versions: Vec<&str> = ES_VERSIONS[..=n].iter().map(|v| v.0).collect();
        let mut has = std::collections::BTreeSet::new();
        for v in &versions { has.extend(h.part("feature", v)?.descendants().filter(|c| c.has_tag_name("command")).filter_map(|c| c.attribute("name").map(str::to_string))); }
        let content = format!("{}\n{}", h.defines("feature", &versions, "gles2")?,
            h.declarations(|c| has.contains(c) && wanted.iter().any(|w| w.1 == c), "GL_APIENTRY", true, Some("GL_LINK_NAME"))?);
        let number = version.trim_start_matches("GL_ES_VERSION_").replace('_', ".");
        let what = format!("{} - OpenGL ES {number} for WE programs (ADR-0217). EGL/egl.h ties it to PM\n * windows.", name.rsplit('/').next().unwrap_or(name));
        all.push((path(name), header_text(&path(name), "OpenGL", &what, platform, &content)));
    }
    let content = h.defines("extension", extensions, "gles2")?;
    let ext = path("GLES2/gl2ext.h");
    let text = header_text(&ext, "OpenGL", "gl2ext.h - the constants of the OpenGL ES extensions a program may see\n * (ADR-0217); none of them has a call.", platform, &content);
    all.push((ext, text));

    let e = Headers::of(EGL_REGISTRY, egl_xml)?;
    let calls: Vec<&str> = def.lines().filter_map(|l| l.strip_prefix("EGL.")?.split_whitespace().nth(1)).collect();
    let content = format!("{}\n{}", e.defines("feature", &EGL_VERSIONS, "egl")?, e.declarations(|c| calls.contains(&c), "EGLAPIENTRY", true, None)?);
    let egl = path("EGL/egl.h");
    let text = header_text(&egl, "EGL", "egl.h - EGL 1.5 for WE programs (ADR-0217): it ties OpenGL ES to PM\n * windows. A native window is an HWND.", "#include <EGL/eglplatform.h>\n", &content);
    all.push((egl, text));
    Ok(all)
}

fn read(path: &str) -> Result<String> { std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}")) }

/// Each file and what it has to be.
fn all() -> Result<Vec<(String, String)>> {
    let (def, xml, egl) = (read(DEF)?, read(REGISTRY)?, read(EGL_REGISTRY)?);
    let mut files = vec![(HEADER.to_string(), header(&def, &xml, &extensions(&read(SERVER)?))?)];
    for module in [GL, ES] {
        let (tables, dispatch) = generate(&def, &xml, &module)?;
        files.extend([("tables.rs", tables), ("dispatch.rs", dispatch)].map(|(f, text)| (format!("{}/{f}", module.dir), text)));
    }
    files.extend(es_headers(&def, &xml, &egl, &extensions(&read(ES_SERVER)?))?);
    Ok(files)
}

/// Whether the registries were fetched.
fn is_there() -> bool { [REGISTRY, EGL_REGISTRY].iter().all(|p| std::path::Path::new(p).exists()) }

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if !matches!(mode.as_str(), "check" | "write") {
        eprintln!("usage: gen_gl check|write");
        return ExitCode::from(2);
    }
    if !is_there() && mode == "check" {
        println!("gen_gl: skipped, no {REGISTRY} or {EGL_REGISTRY} (vendor/setup_opengl_registry.sh)");
        return ExitCode::SUCCESS;
    }
    let done = all().and_then(|files| {
        for (path, text) in files {
            if mode == "write" { std::fs::write(&path, text).map_err(|e| format!("{path}: {e}"))?; }
            else if read(&path)? != text { return Err(format!("{path} is not what the def and the registry give: gen_gl write")); }
        }
        Ok(())
    });
    match done {
        Ok(()) => { println!("✓  the tables and headers of OpenGL, OpenGL ES and EGL follow {DEF} and Khronos' registries"); ExitCode::SUCCESS }
        Err(e) => { eprintln!("gen_gl: {e}"); ExitCode::FAILURE }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The committed tables are what the sources give; where the registry
    /// was not fetched there is nothing to compare.
    #[test]
    fn the_tables_are_current() {
        if !is_there() { return; }
        for (path, text) in all().unwrap() { assert!(text == read(&path).unwrap(), "{path}: cargo run --bin gen_gl -- write"); }
    }

    #[test]
    fn a_call_becomes_its_row() {
        let xml = "<registry><commands><command><proto>void <name>glF</name></proto>
            <param><ptype>GLsizei</ptype> <name>n</name></param><param><ptype>GLenum</ptype> <name>pname</name></param>
            <param len=\"n\">const <ptype>GLuint</ptype> *<name>a</name></param><param len=\"COMPSIZE(pname)\"><ptype>GLdouble</ptype> *<name>b</name></param>
            <param len=\"4\">const <ptype>GLfloat</ptype> *<name>c</name></param><param len=\"COMPSIZE(n)\">const void *<name>d</name></param></command></commands></registry>";
        let (tables, dispatch) = generate("OPENGL.7 glF\nOPENGL.8 gluG\n", xml, &GL).unwrap();
        assert!(tables.contains("Call { ordinal: 7, name: \"glF\", ret: Ret::Nothing, params: &[Param::Value(Ty::I32), Param::Value(Ty::U32), Param::In(Ty::U32, Len::Arg(0)), Param::Out(Ty::F64, Len::Name(1)), Param::In(Ty::F32, Len::Const(4)), Param::In(Ty::U8, Len::Rule)] },"), "{tables}");
        assert!(dispatch.contains("fn(i32, u32, *const u32, *mut f64, *const f32, *const u8) = transmute(f[0]?); f(a[0] as i32, a[1] as u32, from(a[2]), to(a[3]), from(a[4]), from(a[5])); 0 }"), "{dispatch}");
        assert!(generate("OPENGL.7 glNone\n", xml, &GL).err().unwrap().contains("not in the registry"));
    }

    /// OpenGL ES' lengths, and what only code of its own may pass on.
    #[test]
    fn an_es_call_says_what_its_pointers_are() {
        let xml = "<registry><commands><command><proto><ptype>GLsync</ptype> <name>glGetF</name></proto>
            <param><ptype>GLsizei</ptype> <name>count</name></param><param><ptype>GLsizei</ptype> <name>length</name></param>
            <param len=\"count*4\">const <ptype>GLfloat</ptype> *<name>a</name></param><param len=\"COMPSIZE(b,length)\">const <ptype>GLchar</ptype> *<name>b</name></param>
            <param len=\"count\">const <ptype>GLchar</ptype> *const*<name>c</name></param><param>const void *<name>d</name></param>
            <param><ptype>GLsync</ptype> <name>e</name></param><param len=\"COMPSIZE(pname)\"><ptype>GLint64</ptype> *<name>f</name></param></command></commands></registry>";
        let (tables, dispatch) = generate("GLESV2.3 glGetF\n", xml, &ES).unwrap();
        assert!(tables.contains("params: &[Param::Value(Ty::I32), Param::Value(Ty::I32), Param::In(Ty::F32, Len::Times(0, 4)), Param::In(Ty::U8, Len::TextOf(1)), Param::Address, Param::Address, Param::Address, Param::Out(Ty::I64, Len::Few)] },"), "{tables}");
        assert!(dispatch.contains("fn(i32, i32, *const f32, *const u8, *const u8, *const u8, *const u8, *mut i64) -> *const u8"), "{dispatch}");
    }
}
