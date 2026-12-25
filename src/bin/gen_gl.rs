// SPDX-License-Identifier: GPL-3.0-or-later
//
// gen_gl — make the graphics process's tables of OpenGL (ADR-0217).
//
// Two sources: `targets/os2api.def` has OPENGL's ordinals, Khronos' registry
// (vendor/opengl/gl.xml, fetched by `vendor/setup_opengl_registry.sh`) what
// each `gl` call is. From them:
//
//   src/gpu/gl/tables.rs     each call's arguments and result, and its
//                            ordinal by name
//   src/gpu/gl/dispatch.rs   each call on the driver's function
//   sdk/include/GL/gl.h      the header for programs built with the SDK
//
//   gen_gl check    whether they are what the sources give (exit 1 if not)
//   gen_gl write    write them
//
// GLU's and PGL's calls are Warpine's own code (`loader/opengl*.rs`) and are
// not in the tables. A length the registry only describes ("COMPSIZE") is
// told by `src/gpu/gl/sizes.rs`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;

use roxmltree::{Document, Node};

const DEF: &str = "targets/os2api.def";
const REGISTRY: &str = "vendor/opengl/gl.xml";
const TABLES: &str = "src/gpu/gl/tables.rs";
const DISPATCH: &str = "src/gpu/gl/dispatch.rs";
const HEADER: &str = "sdk/include/GL/gl.h";

/// The versions whose constants the header has.
const VERSIONS: [&str; 2] = ["GL_VERSION_1_0", "GL_VERSION_1_1"];
/// The extensions without calls whose constants it has too: those
/// `gpu/gl/server.rs` lets a program see.
const SERVER: &str = "src/gpu/gl/server.rs";

type Result<T> = std::result::Result<T, String>;

/// An argument: its name, its type without `const` and `*`, whether it is a
/// pointer, whether to what is read, and its length.
struct Param {
    name: String,
    ty: String,
    pointer: bool,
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
            Ok(Param { ty: type_of(&text, &name), pointer: text.contains('*'), read: text.contains("const"), len: p.attribute("len").map(str::to_string), name })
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
        "GLshort" => ("I16", "i16"),
        "GLushort" => ("U16", "u16"),
        "GLfloat" | "GLclampf" => ("F32", "f32"),
        "GLdouble" | "GLclampd" => ("F64", "f64"),
        "void" => ("U8", "u8"),
        _ => return Err(format!("the type {ty} is not known")),
    })
}

/// The length of a pointer's data.
fn length(params: &[Param], p: &Param) -> String {
    let len = p.len.as_deref().unwrap_or("COMPSIZE()");
    if let Ok(n) = len.parse::<u8>() { return format!("Len::Const({n})"); }
    if let Some(i) = params.iter().position(|o| o.name == len) { return format!("Len::Arg({i})"); }
    match params.iter().position(|o| o.name == "pname") {
        Some(i) if len == "COMPSIZE(pname)" => format!("Len::Name({i})"),
        _ => "Len::Rule".to_string(),
    }
}

/// The `gl` calls of OPENGL: ordinals and names.
fn offered(def: &str) -> Result<Vec<(u32, &str)>> {
    let mut all = Vec::new();
    for line in def.lines().filter_map(|l| l.strip_prefix("OPENGL.")) {
        let mut words = line.split_whitespace();
        let (Some(ordinal), Some(name)) = (words.next().and_then(|o| o.parse().ok()), words.next()) else { return Err(format!("OPENGL.{line}")) };
        if name.starts_with("gl") && !name.starts_with("glu") { all.push((ordinal, name)); }
    }
    all.sort();
    Ok(all)
}

fn generate(def: &str, xml: &str) -> Result<(String, String)> {
    let commands = commands(xml)?;
    let calls = offered(def)?;
    let head = "// SPDX-License-Identifier: GPL-3.0-or-later\n\
// Generated by gen_gl from targets/os2api.def and Khronos' OpenGL registry\n\
// (Copyright 2013-2026 The Khronos Group Inc., Apache-2.0): do not edit, run\n\
// `cargo run --bin gen_gl -- write`.\n\n";
    let (mut ordinals, mut rows, mut arms) = (String::new(), String::new(), String::new());
    for (at, &(ordinal, name)) in calls.iter().enumerate() {
        let c = commands.get(name).ok_or_else(|| format!("{name} is not in the registry"))?;
        let ret = match &*c.ret {
            "void" => "Nothing",
            "GLubyte*" => "Text",
            other => { scalar(other)?; "Value" }
        };
        let (mut params, mut types, mut args) = (Vec::new(), Vec::new(), Vec::new());
        for (i, p) in c.params.iter().enumerate() {
            let (table, rust) = scalar(&p.ty)?;
            if p.pointer {
                params.push(format!("Param::{}(Ty::{table}, {})", if p.read { "In" } else { "Out" }, length(&c.params, p)));
                types.push(format!("*{} {rust}", if p.read { "const" } else { "mut" }));
                args.push(format!("{}(a[{i}])", if p.read { "from" } else { "to" }));
            } else {
                params.push(format!("Param::Value(Ty::{table})"));
                types.push(rust.to_string());
                args.push(match rust { "f32" => format!("f32::from_bits(a[{i}] as u32)"), "f64" => format!("f64::from_bits(a[{i}])"), _ => format!("a[{i}] as {rust}") });
            }
        }
        let _ = writeln!(ordinals, "    pub const {name}: u32 = {ordinal};");
        let _ = writeln!(rows, "    Call {{ ordinal: {ordinal}, name: \"{name}\", ret: Ret::{ret}, params: &[{}] }},", params.join(", "));
        let (result, value) = match ret { "Nothing" => (String::new(), "; 0"), "Text" => (" -> *const u8".into(), ".expose_provenance() as u64"), _ => (format!(" -> {}", scalar(&c.ret)?.1), " as u64") };
        let _ = writeln!(arms, "            {ordinal} => {{ let f: extern \"C\" fn({}){result} = transmute(f[{at}]?); f({}){value} }}", types.join(", "), args.join(", "));
    }
    let tables = format!("{head}//! Each `gl` call of `OPENGL`: its arguments and result.\n\n\
use super::{{Call, Len, Param, Ret, Ty}};\n\n\
/// The calls' ordinals by their names.\n#[allow(non_upper_case_globals)]\npub mod o {{\n{ordinals}}}\n\n\
pub static CALLS: [Call; {}] = [\n{rows}];\n", calls.len());
    let dispatch = format!("{head}//! Each `gl` call of `OPENGL` on the driver's function.\n\n\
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
/// memory of the length OpenGL gives it.\n\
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

/// `GL/gl.h`: OPENGL's calls and OpenGL 1.1's constants.
fn header(def: &str, xml: &str, extensions: &[&str]) -> Result<String> {
    let doc = Document::parse(xml).map_err(|e| format!("{REGISTRY}: {e}"))?;
    let of = |n: &Node, tag: &str| n.descendants().filter(|d| d.has_tag_name(tag)).filter_map(|d| Some((d.attribute("name")?.to_string(), d.attribute("value")))
        .map(|(n, v)| (n, v.map(str::to_string)))).collect::<Vec<_>>();
    let values: BTreeMap<String, String> = doc.root_element().children().filter(|c| c.has_tag_name("enums"))
        .flat_map(|c| of(&c, "enum")).filter_map(|(n, v)| Some((n, v?))).collect();
    let mut defines = String::new();
    let mut told = std::collections::BTreeSet::new();
    let mut define = |title: &str, node: &Node| -> Result<()> {
        let _ = writeln!(defines, "\n/* {title} */");
        for (name, _) in of(node, "enum") {
            if !told.insert(name.clone()) { continue; }
            let _ = writeln!(defines, "#define {name} {}", values.get(&name).ok_or_else(|| format!("{name} has no value"))?);
        }
        Ok(())
    };
    let find = |tag: &str, name: &str| doc.descendants().find(|n| n.has_tag_name(tag) && n.attribute("name") == Some(name)).ok_or_else(|| format!("no {name}"));
    for v in VERSIONS { define(v, &find("feature", v)?)?; }
    for e in extensions { define(e, &find("extension", e)?)?; }

    let (wanted, mut calls) = (offered(def)?, String::new());
    let list = doc.root_element().children().find(|c| c.has_tag_name("commands")).ok_or("no commands")?;
    for c in list.children().filter(|c| c.has_tag_name("command")) {
        let proto = c.children().find(|p| p.has_tag_name("proto")).ok_or("a command without a prototype")?;
        let name = proto.children().find(|n| n.has_tag_name("name")).and_then(|n| n.text()).unwrap_or_default();
        if !wanted.iter().any(|w| w.1 == name) { continue; }
        let text = all_text(&proto);
        let params: Vec<String> = c.children().filter(|p| p.has_tag_name("param")).map(|p| all_text(&p).trim().to_string()).collect();
        let _ = writeln!(calls, "{} APIENTRY {name}({});", text.trim().strip_suffix(name).unwrap_or_default().trim(),
                         if params.is_empty() { "void".into() } else { params.join(", ") });
    }
    Ok(format!("/* SPDX-License-Identifier: GPL-3.0-or-later AND Apache-2.0 */\n\
/* Generated by gen_gl from targets/os2api.def and Khronos' OpenGL registry\n \
* (Copyright 2013-2026 The Khronos Group Inc., Apache-2.0): do not edit, run\n \
* `cargo run --bin gen_gl -- write`.\n \
*\n \
* gl.h - OpenGL 1.1 (ADR-0217). glu.h has the utility library, pgl.h what\n \
* ties OpenGL to PM windows. */\n#ifndef __gl_h_\n#define __gl_h_\n\n#include <os2.h>\n\n\
#ifdef __cplusplus\nextern \"C\" {{\n#endif\n\n\
typedef unsigned int GLenum;\ntypedef unsigned char GLboolean;\ntypedef unsigned int GLbitfield;\ntypedef void GLvoid;\n\
typedef signed char GLbyte;\ntypedef short GLshort;\ntypedef int GLint;\ntypedef int GLsizei;\ntypedef unsigned char GLubyte;\n\
typedef unsigned short GLushort;\ntypedef unsigned int GLuint;\ntypedef float GLfloat;\ntypedef float GLclampf;\n\
typedef double GLdouble;\ntypedef double GLclampd;\n{defines}\n{calls}\n#ifdef __cplusplus\n}}\n#endif\n\n#endif /* __gl_h_ */\n"))
}

fn read(path: &str) -> Result<String> { std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}")) }

/// Each file and what it has to be.
fn all() -> Result<[(&'static str, String); 3]> {
    let (def, xml, server) = (read(DEF)?, read(REGISTRY)?, read(SERVER)?);
    let (tables, dispatch) = generate(&def, &xml)?;
    Ok([(TABLES, tables), (DISPATCH, dispatch), (HEADER, header(&def, &xml, &extensions(&server))?)])
}

fn main() -> ExitCode {
    let mode = std::env::args().nth(1).unwrap_or_default();
    if !matches!(mode.as_str(), "check" | "write") {
        eprintln!("usage: gen_gl check|write");
        return ExitCode::from(2);
    }
    if !std::path::Path::new(REGISTRY).exists() && mode == "check" {
        println!("gen_gl: skipped, no {REGISTRY} (vendor/setup_opengl_registry.sh)");
        return ExitCode::SUCCESS;
    }
    let done = all().and_then(|files| {
        for (path, text) in files {
            if mode == "write" { std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?; }
            else if read(path)? != text { return Err(format!("{path} is not what the def and the registry give: gen_gl write")); }
        }
        Ok(())
    });
    match done {
        Ok(()) => { println!("✓  {TABLES}, {DISPATCH} and {HEADER} follow {DEF} and {REGISTRY}"); ExitCode::SUCCESS }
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
        if !std::path::Path::new(REGISTRY).exists() { return; }
        for (path, text) in all().unwrap() { assert!(text == read(path).unwrap(), "{path}: cargo run --bin gen_gl -- write"); }
    }

    #[test]
    fn a_call_becomes_its_row() {
        let xml = "<registry><commands><command><proto>void <name>glF</name></proto>
            <param><ptype>GLsizei</ptype> <name>n</name></param><param><ptype>GLenum</ptype> <name>pname</name></param>
            <param len=\"n\">const <ptype>GLuint</ptype> *<name>a</name></param><param len=\"COMPSIZE(pname)\"><ptype>GLdouble</ptype> *<name>b</name></param>
            <param len=\"4\">const <ptype>GLfloat</ptype> *<name>c</name></param><param len=\"COMPSIZE(n)\">const void *<name>d</name></param></command></commands></registry>";
        let (tables, dispatch) = generate("OPENGL.7 glF\nOPENGL.8 gluG\n", xml).unwrap();
        assert!(tables.contains("Call { ordinal: 7, name: \"glF\", ret: Ret::Nothing, params: &[Param::Value(Ty::I32), Param::Value(Ty::U32), Param::In(Ty::U32, Len::Arg(0)), Param::Out(Ty::F64, Len::Name(1)), Param::In(Ty::F32, Len::Const(4)), Param::In(Ty::U8, Len::Rule)] },"), "{tables}");
        assert!(dispatch.contains("fn(i32, u32, *const u32, *mut f64, *const f32, *const u8) = transmute(f[0]?); f(a[0] as i32, a[1] as u32, from(a[2]), to(a[3]), from(a[4]), from(a[5])); 0 }"), "{dispatch}");
        assert!(generate("OPENGL.7 glNone\n", xml).err().unwrap().contains("not in the registry"));
    }
}
