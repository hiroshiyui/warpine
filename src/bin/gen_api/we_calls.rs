// SPDX-License-Identifier: GPL-3.0-or-later
//! The calls WE programs may make (ADR-0180 point 4), from the SDK's
//! headers: each `APIENTRY` prototype's parameters classified by what a
//! 64-bit caller passes, written as `src/loader/we_calls.rs`.
//!
//! A WE program passes System V arguments; Warpine's handlers take 32-bit
//! values and addresses below 4 GB. So, per parameter:
//! - a 32-bit (or narrower) value: its register's low half;
//! - a pointer to data laid out alike in 32-bit and 64-bit code (bytes,
//!   scalars, structures of scalars without `long` or 64-bit fields): the
//!   address, checked whole (`pointers`);
//! - a pointer to a pointer the call writes (`DosAllocMem`'s `PPVOID`; the
//!   calls of `POINTER_OUT_CALLS`, as their references describe them): the
//!   address, checked whole; the place it points to is 8 bytes in 64-bit
//!   code, the handler writing its low half, so Warpine clears the upper
//!   half first (`pointer_outs`; its low half, an input there, is kept). A
//!   pointer to pointers the call reads (a table of strings: an array of
//!   8-byte entries in 64-bit code) is NULL only, as other pointers to
//!   pointers are;
//! - a pointer to data whose 64-bit layout differs (a structure holding
//!   pointers, `long` or 64-bit fields; a pointer to a function pointer):
//!   only NULL until those layouts are defined (`null_only`).
//!
//! A call is left out when a parameter is a function pointer (callbacks
//! into WE code do not exist yet), a 64-bit or structure value (two stack
//! slots for a 32-bit caller), a variable argument list, or a type the
//! headers do not define; and when its handler reads the caller's
//! registers itself (`VCPU_HANDLERS`). Warpine's own design (unverified).

use std::collections::HashMap;

/// Registry handlers that read the vCPU's registers or stack themselves,
/// so they cannot serve a WE caller (`api_registry.rs`'s `|l,v,…|`
/// handlers; a test in `we_exec.rs` keeps this list complete).
pub const VCPU_HANDLERS: &[&str] = &["DosDumpProcess", "DosGetInfoBlocks", "DosRaiseException",
                                     "DosFlatToSel", "DosSelToFlat", "TypeCodeNew", "WrpSOMClass_somInitMIClass"];

/// The calls whose pointer-to-pointer parameters are pointers they write
/// (or update in place), as IBM's Control Program, Unicode and Warpine's
/// references describe them; any other pointer to a pointer (an input
/// table of pointers, such as `DosInsertMessage`'s or `DrgDragFiles`') is
/// NULL only. Warpine's own reading (unverified).
pub const POINTER_OUT_CALLS: &[&str] = &[
    "DosAllocMem", "DosAllocSharedMem", "DosGetNamedSharedMem", "DosSubAllocMem", "DosGetResource",
    "DosAllocThreadLocalMemory", "DosScanEnv", "DosReadQueue", "DosPeekQueue",
    "UniCreateUconvObject", "UniUconvToUcs", "UniUconvFromUcs",
    "WrpQueryUnwindTables", "WrpQueryRuntimeBlock",
    // A WE DLL's entry point (ADR-0198).
    "DosQueryProcAddr",
];

/// Modules whose calls go to sub-dispatchers that read the stack directly
/// (`api_dispatch.rs`): not for WE programs yet.
pub const STACK_MODULES: &[&str] = &[];

/// The parameter types that are 64-bit values narrowed to 32 bits rather
/// than pointers (ADR-0188): window and dialog procedures (code, in the
/// program's objects below 4 GB).
pub const NARROW_VALUE_TYPES: &[&str] = &["PFNWP"];

/// The calls whose `PFN` parameter is a procedure Warpine calls back as it
/// calls a window procedure (narrowed, code below 4 GB): the hooks (round
/// eight W2; which kinds a WE program may set is the handler's to say).
pub const NARROW_PFN_CALLS: &[&str] = &["WinSetHook", "WinReleaseHook"];

/// The structures the kernel lays out at the caller's width itself
/// (ADR-0189), so a pointer to one is passed as any pointer: SOM's `any`
/// (the bus calls' arguments and results).
pub const KERNEL_LAID_OUT: &[&str] = &["any"];

/// The parameter types that are message parameters (`MPARAM`, ADR-0188
/// addendum 2): 64-bit values, pointers or integers, never lowered at the
/// call boundary; the PM handlers take them whole.
pub const MPARAM_TYPES: &[&str] = &["MPARAM"];

/// TCP/IP's modules (ADR-0181): SO32DLL and TCP32DLL hand back 32-bit
/// records (`hostent`, `addrinfo` …), so WE programs use TCPIP64, whose
/// calls `tcpip64.rs` reads itself (its own pointer masks and results).
pub const SOCKET_MODULES: &[&str] = &["SO32DLL", "TCP32DLL", "TCPIP64", "TCPIP32"];

/// What a C type is, as far as a WE caller is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    /// `void`.
    Void,
    /// An integer or floating type of the same size in both models.
    Scalar,
    /// A plain `long`: 32-bit for LX programs, 64-bit for WE ones.
    Long,
    /// A 64-bit integer: one register for WE, two slots for LX.
    Wide,
    /// A pointer to the type.
    Ptr(Box<Ty>),
    /// A structure or union: whether it is laid out alike in both models.
    Struct { same_layout: bool },
    /// A function type (pointers to it are code addresses).
    Func,
    /// A name the headers do not define.
    Unknown(String),
}

/// How a call's result reaches a WE program in RAX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetKind {
    /// Zero-extended (an `APIRET`, a handle, an unsigned value).
    Plain,
    /// Sign-extended: a signed `long`, `int` or `short` (a 64-bit `long`
    /// that is -1 stays -1; ADR-0189).
    Signed,
    /// A data pointer, raised to the high-memory window when it lies in
    /// the pool (ADR-0187).
    Pointer,
}

/// The modules whose calls fail as PM's do: a failure value (FALSE,
/// NULLHANDLE, `GPI_ERROR`: all 0) with the thread's PM error set, read by
/// `WinGetLastError`. A refused call of theirs answers so (ADR-0188
/// addendum 7), but for those returning an error code ([`CODE_RESULTS`]).
pub const PM_FAILURE_MODULES: &[&str] = &["PMWIN", "PMGPI", "PMSHAPI", "HELPMGR", "PMSPL", "PMCTLS", "PMDRAG", "PMWP"];

/// Calls of other modules that fail as PM's do: window procedures, whose
/// answer is an `MRESULT` that an error code would read as TRUE or an
/// index (`WrpBuiltinWindowProc`, round thirteen's review).
pub const PM_FAILURE_CALLS: &[&str] = &["WrpBuiltinWindowProc"];

/// The return types that are error codes, which a refused call answers
/// with `ERROR_INVALID_PARAMETER` in any module.
pub const CODE_RESULTS: &[&str] = &["APIRET", "APIRET16", "SPLERR"];

/// Whether a call returning `ret` (its type's words) returns an error code.
pub fn returns_code(ret: &str) -> bool {
    ret.split_whitespace().last().is_some_and(|w| CODE_RESULTS.contains(&w))
}

/// The return types whose values are signed.
const SIGNED_RESULTS: &[&str] = &["long", "int", "short", "integer4", "LONG", "SHORT", "INT"];

/// How the result of a call returning `ret` (its type's words) reaches
/// the program.
pub fn ret_kind(ret: &str, types: &Types) -> RetKind {
    match types.resolve(ret) {
        Ty::Ptr(to) if !matches!(*to, Ty::Func) => RetKind::Pointer,
        _ if ret.split_whitespace().any(|w| w == "unsigned") => RetKind::Plain,
        _ if ret.split_whitespace().last().is_some_and(|w| SIGNED_RESULTS.contains(&w)) => RetKind::Signed,
        _ => RetKind::Plain,
    }
}

/// One classified call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeCallSpec {
    pub name: String,
    /// Bit i: argument i is a pointer, checked whole.
    pub pointers: u16,
    /// Bit i: argument i is a pointer to data whose 64-bit layout differs:
    /// NULL only.
    pub null_only: u16,
    /// Bit i: argument i points to a pointer: its place's upper half is
    /// cleared before the call.
    pub pointer_outs: u16,
    /// Bit i: argument i is a value of 64 bits that must fit in 32 and is
    /// never lowered: a window or dialog procedure (`PFNWP`, code below
    /// 4 GB; ADR-0188).
    pub narrow_values: u16,
    /// Bit i: argument i is a message parameter (`MPARAM`), a 64-bit value
    /// the PM handlers take whole (ADR-0188 addendum 2).
    pub mparams: u16,
    /// How many arguments the prototype takes.
    pub args: u8,
    /// How its result reaches the program.
    pub ret: RetKind,
    /// Whether its result is an error code (`APIRET`, `SPLERR`).
    pub ret_code: bool,
    /// Bit i: argument i is a string the call only reads (`PCSZ`, `const
    /// char *`): copied whole, up to its NUL, when it lies past 4 GB
    /// (ADR-0210 stage 6, the generated buffer marks).
    pub strings: u16,
    /// Buffers and their lengths, told by their names (`pInfoBuf` with
    /// `cbInfoBuf`): the buffer's argument, its length's, and whether the
    /// call may write it (not `const`).
    pub buffers: Vec<(u8, u8, bool)>,
    /// Pointers to data of a size the type gives (`PULONG`, a plain
    /// structure): the argument, the size in bytes, and whether the call
    /// may write it (ADR-0210 stage 6, the second slice).
    pub fixed: Vec<(u8, u32, bool)>,
    /// Pointers to arrays of a type laid out alike at both widths, whose
    /// length another parameter gives ([`ARRAY_PARAMS`]): the argument,
    /// how its length is told, the element's size, and whether the call
    /// may write it (round fourteen W1).
    pub arrays: Vec<(u8, ArrayCount, u32, bool)>,
}

/// How an array's length is told (`we_exec::WeCount` in the rows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayCount {
    /// One record the call only reads (a `FILELOCK`), which its type
    /// alone would mark as written back.
    One,
    /// Argument i is the number of elements.
    Count(u8),
    /// Argument i is the length in bytes.
    Bytes(u8),
    /// Argument i points to the number of elements (a `ULONG` the call
    /// reads, and may write back).
    Through(u8),
    /// Two strings, one after the other (`DosExecPgm`'s argument block).
    Pair,
    /// Strings up to an empty one (`DosExecPgm`'s environment).
    List,
}

/// How [`ARRAY_PARAMS`] names an array's length: by its parameter's name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrayLen {
    One,
    Count(&'static str),
    Bytes(&'static str),
    Through(&'static str),
    Pair,
    List,
}

/// Parameters that point to more than one of their type (or to one the
/// call may take NULL for), which the type does not say, with what gives
/// their length (the Control Program Reference's pages of each call). By
/// call and parameter name, from the prototypes of the calls whose module
/// takes the copies (`we_exec::BOUNCE_MODULES`), and whether the call
/// writes the array (the references' input and output parameters; the
/// prototypes say nothing, having no `const`). Past 4 GB they are copied
/// whole below it for the call (round fourteen W1; they were refused
/// there).
pub const ARRAY_PARAMS: &[(&str, &str, ArrayLen, bool)] = &[
    ("DosQueryCp", "arCP", ArrayLen::Bytes("cb"), true),
    ("DosQueryNPipeSemState", "pnpss", ArrayLen::Bytes("cbBuf"), true),
    ("DosCreateMuxWaitSem", "pSemRec", ArrayLen::Count("cSemRec"), false),
    ("DosQueryMuxWaitSem", "pSemRec", ArrayLen::Through("pcSemRec"), true),
    ("DosSetFileLocks", "pflUnlock", ArrayLen::One, false),
    ("DosSetFileLocks", "pflLock", ArrayLen::One, false),
    ("DosProtectSetFileLocks", "pflUnlock", ArrayLen::One, false),
    ("DosProtectSetFileLocks", "pflLock", ArrayLen::One, false),
    // Strings lists a PCSZ hides: the first NUL is not their end.
    ("DosExecPgm", "pArg", ArrayLen::Pair, false),
    ("DosExecPgm", "pEnv", ArrayLen::List, false),
];

/// [`ARRAY_PARAMS`]' entry for parameter `param` of call `call`: how its
/// length is told, and whether the call writes it.
fn array_param(call: &str, param: &str) -> Option<(ArrayLen, bool)> {
    ARRAY_PARAMS.iter().find(|(c, p, _, _)| *c == call && *p == param).map(|e| (e.2, e.3))
}

/// The prefixes a buffer's parameter name starts with before the part its
/// length's name repeats after `cb` (`pInfoBuf` / `cbInfoBuf`, `pvData` /
/// `cbData`).
const BUFFER_PREFIXES: &[&str] = &["pv", "pb", "pch", "p"];

/// A parameter's name: the identifier after its type's words.
fn param_name<'a>(p: &'a str, ty_words: &str) -> &'a str {
    if ty_words.len() >= p.len() { return ""; }
    ident(p[ty_words.len()..].trim_start_matches(['*', ' ']))
}

/// Whether a parameter's type words name a string only read: `PCSZ` or a
/// `const` pointer to characters.
fn read_only_string(ty_words: &str) -> bool {
    let words: Vec<&str> = ty_words.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').filter(|w| !w.is_empty()).collect();
    words.contains(&"PCSZ")
        || (words.contains(&"const") && ty_words.matches('*').count() == 1 && words.iter().any(|w| matches!(*w, "char" | "CHAR")))
}

/// Pair each buffer with its length by their names (see [`BUFFER_PREFIXES`];
/// `cb`, or for a pointer to bytes `cch`, before the rest of the buffer's
/// name): `names[i]` and whether parameter i is a plain pointer
/// (`pointer`), one to single bytes (`bytes`), a value (`value`), `const`
/// (`constant`).
fn pair_buffers(names: &[&str], pointer: u16, bytes: u16, value: u16, constant: u16) -> Vec<(u8, u8, bool)> {
    let mut out = Vec::new();
    for (b, name) in names.iter().enumerate().filter(|&(b, _)| pointer & (1 << b) != 0) {
        let Some(rest) = BUFFER_PREFIXES.iter().find_map(|p| name.strip_prefix(p).filter(|r| r.starts_with(|c: char| c.is_ascii_uppercase())))
        else { continue };
        // Its length in bytes (`cb`), or in characters (`cch`) when each is
        // a byte (round fourteen W1; a wider character's count is no
        // length in bytes).
        let cch = format!("cch{rest}");
        let wants = |n: &str| n.strip_prefix("cb") == Some(rest) || (bytes & (1 << b) != 0 && n == cch);
        if let Some(l) = names.iter().position(|n| wants(n)).filter(|&l| value & (1 << l) != 0) {
            out.push((b as u8, l as u8, constant & (1 << b) == 0));
        }
    }
    out
}

/// The headers' types: typedef names and structure tags.
#[derive(Default)]
pub struct Types {
    names: HashMap<String, Ty>,
    tags: HashMap<String, Ty>,
    /// Sizes and alignments, in bytes, of the typedef names and structure
    /// tags laid out alike at both widths; a type missing here has no
    /// size this reader vouches for.
    sizes: HashMap<String, (u32, u32)>,
    tag_sizes: HashMap<String, (u32, u32)>,
    /// What a pointer typedef (`PULONG`) points to, sized.
    pointee_sizes: HashMap<String, (u32, u32)>,
    /// Integer `#define`s, for array bounds (`CCHMAXPATH`).
    consts: HashMap<String, u32>,
    /// The structures declared under a `#pragma pack(n)`, by tag and by
    /// typedef name, with their `n`: their members align to at most it.
    packs: HashMap<String, u32>,
}

/// An integer literal: decimal or hexadecimal, with its suffixes and
/// parentheses.
fn integer(text: &str) -> Option<u32> {
    let t = text.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let t = t.trim_end_matches(['u', 'U', 'l', 'L']);
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) => t.parse().ok(),
        None => None,
    }
}

/// The text without comments and preprocessor lines.
pub fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        rest = rest[i + 2..].split_once("*/").map_or("", |(_, after)| after);
        out.push(' ');
    }
    out.push_str(rest);
    // C++ blocks (`extern "C" {` … `}` under `#ifdef __cplusplus`) go
    // whole, so their braces do not hide the declarations between them.
    let mut kept = Vec::new();
    let mut in_cplusplus = false;
    // A directive's continuation lines (a multi-line `#define`) go with it.
    let mut continued = false;
    for line in out.lines() {
        let l = line.trim_start();
        if continued {
            continued = line.trim_end().ends_with('\\');
            continue;
        }
        if let Some(directive) = l.strip_prefix('#') {
            continued = line.trim_end().ends_with('\\');
            let directive = directive.trim_start();
            if directive.starts_with("ifdef __cplusplus") || directive.starts_with("if defined(__cplusplus)") {
                in_cplusplus = true;
            } else if in_cplusplus && directive.starts_with("endif") {
                in_cplusplus = false;
            }
            continue;
        }
        if !in_cplusplus {
            kept.push(line.split_once("//").map_or(line, |(code, _)| code));
        }
    }
    kept.join("\n")
}

/// The statements of `text` (stripped): split at `;` outside braces, and
/// after each `OS2_PASCAL_API(…)` invocation, which ends without one, so
/// the declaration that follows it is a statement of its own.
pub fn statements(text: &str) -> Vec<String> {
    let text = &end_pascal_invocations(text);
    let (mut out, mut cur, mut depth) = (Vec::new(), String::new(), 0i32);
    for c in text.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ';' if depth == 0 => {
                out.push(std::mem::take(&mut cur).split_whitespace().collect::<Vec<_>>().join(" "));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    out
}

/// `text` with a `;` after each `OS2_PASCAL_API(…)` invocation.
fn end_pascal_invocations(text: &str) -> String {
    const MACRO: &str = "OS2_PASCAL_API(";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(MACRO) {
        out.push_str(&rest[..i + MACRO.len()]);
        rest = &rest[i + MACRO.len()..];
        let mut depth = 0i32;
        let end = rest.char_indices().find_map(|(k, c)| {
            match c { '(' => depth += 1, ')' if depth == 0 => return Some(k), ')' => depth -= 1, _ => {} }
            None
        });
        let Some(end) = end else { break };
        out.push_str(&rest[..=end]);
        out.push(';');
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Words that qualify a type without changing it.
const QUALIFIERS: &[&str] = &["const", "volatile", "signed", "extern", "static", "inline", "register",
                              "APIENTRY", "EXPENTRY", "_System", "SOMLINK", "SOMDLINK"];

impl Types {
    /// Before a header's statements are learned: its integer `#define`s
    /// (from the text before [`strip`]), and whether it packs structures.
    pub fn begin_header(&mut self, raw: &str) {
        // `#pragma pack(push, n)` … `pack(pop)`, `pack(n)`, `pack()`.
        let (mut stack, mut pack): (Vec<Option<u32>>, Option<u32>) = (Vec::new(), None);
        for line in raw.lines().map(str::trim) {
            if let Some(args) = line.strip_prefix("#pragma pack").and_then(|r| r.trim().strip_prefix('(')).and_then(|r| r.split(')').next()) {
                let args: Vec<&str> = args.split(',').map(str::trim).collect();
                match args.as_slice() {
                    ["push"] => stack.push(pack),
                    ["push", n] => { stack.push(pack); pack = integer(n); }
                    ["pop"] => pack = stack.pop().flatten(),
                    [n] => pack = integer(n),
                    _ => {}
                }
                continue;
            }
            let Some(n) = pack else { continue };
            for key in ["struct ", "union "] {
                for (i, _) in line.match_indices(key) {
                    let tag = ident(line[i + key.len()..].trim_start());
                    if !tag.is_empty() { self.packs.insert(tag.to_owned(), n); }
                }
            }
            if let Some(names) = line.strip_prefix('}') {
                for d in names.split([',', ';']) {
                    let name = ident(d.trim().trim_start_matches(['*', ' ']));
                    if !name.is_empty() { self.packs.insert(name.to_owned(), n); }
                }
            }
        }
        for line in raw.lines() {
            let Some(rest) = line.trim_start().strip_prefix("#define ") else { continue };
            let mut words = rest.splitn(2, char::is_whitespace);
            let (Some(name), Some(value)) = (words.next(), words.next()) else { continue };
            let value = value.split("/*").next().unwrap_or(value);
            if let Some(v) = integer(value) { self.consts.entry(name.to_owned()).or_insert(v); }
        }
    }

    /// The size and alignment of the type `words` name, when it is laid
    /// out alike at both widths and this reader knows it: no pointer, no
    /// `long`, no packed or unknown structure.
    pub fn size_of(&self, words: &str) -> Option<(u32, u32)> {
        if words.contains('*') { return None; }
        let base: Vec<&str> = words.split_whitespace().filter(|w| !QUALIFIERS.contains(w)).collect();
        let has = |w: &str| base.contains(&w);
        if let Some(i) = base.iter().position(|w| *w == "struct" || *w == "union") {
            return base.get(i + 1).and_then(|tag| self.tag_sizes.get(*tag)).copied();
        }
        if base.iter().filter(|w| **w == "long").count() >= 2 { return Some((8, 8)); }
        if has("long") || has("void") || has("VOID") { return None; }
        if has("char") || has("_Bool") { return Some((1, 1)); }
        if has("short") { return Some((2, 2)); }
        if has("double") { return Some((8, 8)); }
        if has("int") || has("unsigned") || has("float") { return Some((4, 4)); }
        match base.as_slice() {
            [name] => match *name {
                "int8_t" | "uint8_t" => Some((1, 1)),
                "int16_t" | "uint16_t" => Some((2, 2)),
                "int32_t" | "uint32_t" => Some((4, 4)),
                "int64_t" | "uint64_t" => Some((8, 8)),
                _ => self.sizes.get(*name).copied(),
            },
            _ => None,
        }
    }

    /// The size of what a parameter of type `words` points to: one `*`
    /// after a sized type, or a pointer typedef to one.
    pub fn pointee_size(&self, words: &str) -> Option<u32> {
        let size = match words.matches('*').count() {
            0 => {
                let base: Vec<&str> = words.split_whitespace().filter(|w| !QUALIFIERS.contains(w)).collect();
                match base.as_slice() { [name] => self.pointee_sizes.get(*name).copied(), _ => None }
            }
            1 => self.size_of(&words.replace('*', " ")),
            _ => None,
        };
        size.map(|(s, _)| s)
    }

    /// A structure's (or union's) size and alignment from its body, laid
    /// out as the C compilers do without packing; None for a member this
    /// reader cannot size (a pointer, a `long`, a bit field, a bound that
    /// is no known constant).
    /// `pack` is the `#pragma pack` value it is declared under, the most
    /// its members (and it) align to.
    fn record_size(&self, body: &str, union: bool, pack: Option<u32>) -> Option<(u32, u32)> {
        let (mut end, mut align) = (0u32, 1u32);
        let mut place = |size: u32, a: u32, count: u32| -> Option<()> {
            let a = pack.map_or(a, |p| a.min(p.max(1)));
            align = align.max(a);
            let bytes = size.checked_mul(count)?;
            if union { end = end.max(bytes); } else { end = end.next_multiple_of(a).checked_add(bytes)?; }
            Some(())
        };
        // A declarator's count: 1, or its array bounds' product.
        let count = |d: &str| -> Option<u32> {
            if d.contains('*') || d.contains(':') { return None; }
            let mut n = 1u32;
            for bound in d.split('[').skip(1) {
                let b = bound.split(']').next()?.trim();
                n = n.checked_mul(integer(b).or_else(|| self.consts.get(b).copied())?)?;
            }
            Some(n)
        };
        let mut any = false;
        for member in statements(body).iter().filter(|m| !m.is_empty()) {
            any = true;
            if let Some((head, inner_rest)) = member.split_once('{') {
                let (inner, declarators) = inner_rest.rsplit_once('}')?;
                let (size, a) = self.record_size(inner, head.trim_start().starts_with("union"), pack)?;
                if declarators.trim().is_empty() { place(size, a, 1)?; }
                for d in declarators.split(',').filter(|d| !d.trim().is_empty()) { place(size, a, count(d)?)?; }
                continue;
            }
            let mut declarators = member.split(',');
            let first = declarators.next()?.trim();
            let plain = first.split('[').next()?.trim_end();
            let split = plain.rfind([' ', '*'])?;
            let (size, a) = self.size_of(&plain[..=split])?;
            place(size, a, count(&first[split + 1..])?)?;
            for d in declarators { place(size, a, count(d)?)?; }
        }
        any.then(|| (end.next_multiple_of(align), align))
    }

    /// The type that `words` (a declaration's type, `*`s separate) name.
    pub fn resolve(&self, words: &str) -> Ty {
        let stars = words.matches('*').count();
        let unstarred = words.replace('*', " ");
        let base: Vec<&str> = unstarred.split_whitespace().filter(|w| !QUALIFIERS.contains(w)).collect();
        let mut ty = self.base(&base);
        for _ in 0..stars { ty = Ty::Ptr(Box::new(ty)); }
        ty
    }

    fn base(&self, words: &[&str]) -> Ty {
        let has = |w: &str| words.contains(&w);
        if let Some(i) = words.iter().position(|w| *w == "struct" || *w == "union") {
            return words.get(i + 1).and_then(|tag| self.tags.get(*tag)).cloned()
                .unwrap_or_else(|| Ty::Unknown(words.join(" ")));
        }
        if words.iter().filter(|w| **w == "long").count() >= 2 { return Ty::Wide; }
        if has("long") && !has("double") { return Ty::Long; }
        if has("void") || has("VOID") { return Ty::Void; }
        if words.iter().any(|w| matches!(*w, "char" | "short" | "int" | "unsigned" | "float" | "double" | "_Bool")) {
            return Ty::Scalar;
        }
        match words {
            [name] => match *name {
                "int8_t" | "uint8_t" | "int16_t" | "uint16_t" | "int32_t" | "uint32_t" => Ty::Scalar,
                "int64_t" | "uint64_t" => Ty::Wide,
                // Pointer-sized: whole in either model.
                "intptr_t" | "uintptr_t" | "size_t" | "ssize_t" | "ptrdiff_t" | "__INTPTR_TYPE__" | "__UINTPTR_TYPE__" =>
                    Ty::Ptr(Box::new(Ty::Void)),
                _ => self.names.get(*name).cloned().unwrap_or_else(|| Ty::Unknown((*name).to_owned())),
            },
            _ => Ty::Unknown(words.join(" ")),
        }
    }

    /// Learn the typedefs and structures of one statement.
    pub fn learn(&mut self, stmt: &str) {
        let Some(rest) = stmt.strip_prefix("typedef ") else {
            // `struct tag { … }` on its own.
            if let Some((head, body)) = stmt.split_once('{')
                && let Some(tag) = head.trim().strip_prefix("struct ").or_else(|| head.trim().strip_prefix("union ")) {
                let body = body.rsplit_once('}').map_or(body, |(b, _)| b);
                let ty = self.record(body);
                if let Some(size) = self.record_size(body, head.trim().starts_with("union"), self.packs.get(tag.trim()).copied()) {
                    self.tag_sizes.entry(tag.trim().to_owned()).or_insert(size);
                }
                self.tags.insert(tag.trim().to_owned(), ty);
            }
            return;
        };
        // A structure or union: `struct _X { … } X, *PX`; an enum's
        // names are integers.
        if let Some((head, body_rest)) = rest.split_once('{') {
            let Some((body, declarators)) = body_rest.rsplit_once('}') else { return };
            let is_enum = head.trim_start().starts_with("enum");
            let ty = if is_enum { Ty::Scalar } else { self.record(body) };
            // Packed when its tag or one of its names was declared so.
            let pack = head.split_whitespace().nth(1).into_iter()
                .chain(declarators.split(',').map(|d| ident(d.trim().trim_start_matches(['*', ' ']))))
                .find_map(|n| self.packs.get(n).copied());
            let size = if is_enum { Some((4, 4)) } else { self.record_size(body, head.trim_start().starts_with("union"), pack) };
            if let Some(tag) = head.split_whitespace().nth(1) {
                if let Some(size) = size { self.tag_sizes.entry(tag.to_owned()).or_insert(size); }
                self.tags.insert(tag.to_owned(), ty.clone());
            }
            for d in declarators.split(',') { self.declare(d, ty.clone(), size, None); }
            return;
        }
        // A function type or function pointer type.
        if let Some((before, after)) = rest.split_once('(') {
            // `(*NAME)` or `(APIENTRY *NAME)`: a pointer; else `NAME(…)`, a
            // function type.
            // A pointer only when a parameter list follows the first
            // group: `typedef void F(SOMClass *p)` is a function type,
            // though its parameters hold a `*`.
            let (inner, past) = after.split_once(')').unwrap_or((after, ""));
            let pointer = inner.contains('*') && past.trim_start().starts_with('(');
            let name = if pointer {
                inner.rsplit_once('*').map(|(_, n)| ident(n.trim_start()))
            } else {
                before.split_whitespace().last().map(|w| ident(w.trim_start_matches('*')))
            };
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                let ty = if pointer { Ty::Ptr(Box::new(Ty::Func)) } else { Ty::Func };
                self.names.entry(name.to_owned()).or_insert(ty);
            }
            return;
        }
        // `typedef TYPE D1, *D2, …`: the type is the first declarator's
        // words but its name.
        let mut parts = rest.split(',');
        let first = parts.next().unwrap_or("").trim();
        let Some(split) = first.rfind([' ', '*']) else { return };
        let (base_words, name) = first.split_at(split + 1);
        let base_stars = base_words.matches('*').count();
        let base_ty = self.resolve(base_words.trim_end_matches('*'));
        let wrap = |mut t: Ty, n: usize| { for _ in 0..n { t = Ty::Ptr(Box::new(t)); } t };
        // Sizes: the base type's, and for an alias of a pointer typedef
        // what that points to.
        let base_plain = base_words.trim_end_matches('*');
        let size = self.size_of(base_plain);
        let pointee = self.pointee_size_of_name(base_plain);
        match base_stars {
            0 => self.declare(name, base_ty.clone(), size, pointee),
            1 => self.declare(name, wrap(base_ty.clone(), 1), None, size),
            n => self.declare(name, wrap(base_ty.clone(), n), None, None),
        }
        for d in parts { self.declare(d, base_ty.clone(), size, pointee); }
    }

    /// `name` (with its `*`s and array suffix) as a typedef of `ty`; the
    /// first definition stays (os2def.h gives WE's first).
    ///
    /// `size` is the type's size when known and `pointee` what it points
    /// to (a pointer typedef's alias): a declarator without `*` keeps
    /// both, one with a single `*` points to `size`.
    fn declare(&mut self, declarator: &str, ty: Ty, size: Option<(u32, u32)>, pointee: Option<(u32, u32)>) {
        let stars = declarator.matches('*').count();
        let name = ident(declarator.trim().trim_start_matches(['*', ' ']));
        if name.is_empty() || self.names.contains_key(name) { return; }
        let mut t = ty;
        for _ in 0..stars { t = Ty::Ptr(Box::new(t)); }
        self.names.insert(name.to_owned(), t);
        // An array typedef has another size: left out.
        if declarator.contains('[') { return; }
        match stars {
            0 => {
                if let Some(s) = size { self.sizes.insert(name.to_owned(), s); }
                if let Some(p) = pointee { self.pointee_sizes.insert(name.to_owned(), p); }
            }
            1 => if let Some(s) = size { self.pointee_sizes.insert(name.to_owned(), s); },
            _ => {}
        }
    }

    /// What the pointer typedef `words` name points to, if they name one.
    fn pointee_size_of_name(&self, words: &str) -> Option<(u32, u32)> {
        let base: Vec<&str> = words.split_whitespace().filter(|w| !QUALIFIERS.contains(w)).collect();
        match base.as_slice() { [name] => self.pointee_sizes.get(*name).copied(), _ => None }
    }

    /// A structure's body: laid out alike when every member is a scalar
    /// (or an array of them) or a structure laid out alike.
    fn record(&self, body: &str) -> Ty {
        let same = statements(body).iter().filter(|m| !m.is_empty()).all(|member| {
            // A nested structure or union.
            if let Some((_, inner)) = member.split_once('{') {
                return matches!(self.record(inner.rsplit_once('}').map_or(inner, |(b, _)| b)), Ty::Struct { same_layout: true });
            }
            let words = member.split('[').next().unwrap_or(member);
            let decl = words.split(',').next().unwrap_or(words);
            let Some(split) = decl.trim().rfind([' ', '*']) else { return false };
            let ty = self.resolve(&decl.trim()[..=split]);
            matches!(ty, Ty::Scalar | Ty::Struct { same_layout: true })
        });
        Ty::Struct { same_layout: same }
    }
}

/// The identifier at the start of `s`.
fn ident(s: &str) -> &str {
    let end = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(s.len());
    &s[..end]
}

/// How a WE caller passes a parameter of type `ty`: `Some(0)` a value,
/// `Some(1)` a pointer checked whole, `Some(2)` NULL only, `Some(3)` a
/// pointer to a pointer; None leaves the call out.
fn pass(ty: &Ty) -> Option<u8> {
    match ty {
        Ty::Scalar => Some(0),
        Ty::Ptr(to) => match to.as_ref() {
            Ty::Void | Ty::Scalar | Ty::Wide | Ty::Struct { same_layout: true } => Some(1),
            Ty::Func => None,
            // A pointer to a data or code pointer: the place is 8 bytes
            // (code, a WE DLL's entry point, is below 4 GB; ADR-0198).
            Ty::Ptr(inner) if !matches!(inner.as_ref(), Ty::Unknown(_)) => Some(3),
            Ty::Ptr(_) | Ty::Long | Ty::Struct { same_layout: false } => Some(2),
            Ty::Unknown(_) => None,
        },
        _ => None,
    }
}

/// The calls of the stripped header `text` that WE programs may make, by
/// name, given the headers' `types`.
pub fn classify(text: &str, types: &Types) -> Vec<WeCallSpec> {
    let mut out = Vec::new();
    for stmt in statements(text) {
        if stmt.starts_with("typedef") { continue; }
        let Some((_, after)) = stmt.split_once("APIENTRY ").or_else(|| stmt.split_once("EXPENTRY ")) else { continue };
        let name = ident(after.trim_start());
        let Some(params) = after.trim_start()[name.len()..].trim_start().strip_prefix('(') else { continue };
        // Up to the `)` that closes the list (an `__attribute__((…))` may
        // follow it).
        let mut depth = 0i32;
        let Some(end) = params.char_indices().find_map(|(i, c)| {
            match c { '(' => depth += 1, ')' if depth == 0 => return Some(i), ')' => depth -= 1, _ => {} }
            None
        }) else { continue };
        let params = &params[..end];
        // An import under another C name links as OS2_IMPORT's.
        let name = stmt.split_once("OS2_IMPORT(").map_or(name, |(_, n)| ident(n.trim_start()));
        if name.is_empty() { continue; }
        // The return type: the words before the calling convention.
        let head = stmt.split_once("APIENTRY ").or_else(|| stmt.split_once("EXPENTRY ")).map_or("", |(h, _)| h);
        let ret = head.split_whitespace().filter(|w| !matches!(*w, "extern" | "static" | "__inline__" | "inline")).collect::<Vec<_>>().join(" ");
        if let Some(mut spec) = spec_of(name, params, types, false) {
            spec.ret = ret_kind(&ret, types);
            spec.ret_code = returns_code(&ret);
            out.push(spec);
        }
    }
    out
}

/// The SOM calls of the stripped header `text` (`somapi.h`, `som.h`) that
/// WE programs may make (ADR-0189): the kernel's functions
/// (`SOMEXTERN ret SOMLINK name( params )`) and the root classes' methods,
/// thunks named `Wrp<Class>_<method>` in the registry, from their types
/// (`typedef ret SOMLINK somTP_<Class>_<method>( params )`). Every data
/// pointer is a pointer, since the kernel reads SOM's structures at the
/// caller's width itself; procedures are code below 4 GB; varargs
/// functions and a structure passed by value are left out.
pub fn classify_som(text: &str, types: &Types) -> Vec<WeCallSpec> {
    let mut out: Vec<WeCallSpec> = Vec::new();
    // `typedef somTP_X *somTD_Class_method;` gives method Class_method X's
    // type (somRenewNoInit takes somRenew's).
    let mut aliases = Vec::new();
    for stmt in statements(text) {
        if let Some(rest) = stmt.strip_prefix("typedef somTP_")
            && let Some((tp, td)) = rest.split_once('*')
            && let Some(td) = td.trim().strip_prefix("somTD_") {
            let (tp, td) = (ident(tp.trim()), ident(td));
            if tp != td { aliases.push((format!("Wrp{tp}"), format!("Wrp{td}"))); }
        }
    }
    for stmt in statements(text) {
        // A statement may begin with the bodies of static functions
        // before it: from its last declaration on.
        let (decl, method) = match (stmt.rfind("SOMEXTERN "), stmt.rfind("typedef ")) {
            (Some(i), t) if t.is_none_or(|t| t < i) => (&stmt[i + "SOMEXTERN ".len()..], false),
            (_, Some(t)) if stmt[t..].contains("SOMLINK somTP_") || stmt[t..].contains("SOMLINK somTD_SOM") =>
                (&stmt[t + "typedef ".len()..], true),
            _ => continue,
        };
        let Some((ret, after)) = decl.split_once("SOMLINK ") else { continue };
        let name = ident(after.trim_start());
        let Some(params) = after.trim_start()[name.len()..].trim_start().strip_prefix('(') else { continue };
        let Some(params) = params.rsplit_once(')').map(|(p, _)| p) else { continue };
        let name = if method {
            match (name.strip_prefix("somTP_"), name.strip_prefix("somTD_")) {
                (Some(m), _) => format!("Wrp{m}"),
                // A runtime variable's procedure (`SOMMalloc` …): the
                // kernel's default, whose thunk the variable holds.
                (_, Some(v)) => match SOM_VARIABLE_PROCS.iter().find(|(var, _)| *var == v) {
                    Some((_, proc)) => (*proc).to_owned(),
                    None => continue,
                },
                _ => continue,
            }
        } else { name.to_owned() };
        if let Some(mut spec) = spec_of(&name, params, types, true) {
            spec.ret = ret_kind(ret.trim(), types);
            spec.ret_code = returns_code(ret.trim());
            out.push(spec);
        }
    }
    for (from, to) in aliases {
        if let Some(spec) = out.iter().find(|s| s.name == from).cloned() {
            out.push(WeCallSpec { name: to, ..spec });
        }
    }
    out
}

/// The SOM runtime variables holding procedures (`somapi.h`'s
/// `somTD_<variable>` types) and the kernel's default procedures, whose
/// thunks they hold.
const SOM_VARIABLE_PROCS: &[(&str, &str)] = &[
    ("SOMMalloc", "WrpSomMalloc"), ("SOMCalloc", "WrpSomCalloc"), ("SOMRealloc", "WrpSomRealloc"),
    ("SOMFree", "WrpSomFree"), ("SOMOutCharRoutine", "WrpSomOutChar"), ("SOMLoadModule", "WrpSomLoadModule"),
    ("SOMDeleteModule", "WrpSomDeleteModule"), ("SOMError", "WrpSomError"),
    ("SOMClassInitFuncName", "WrpSomClassInitFuncName"),
];

/// How a WE caller passes a SOM parameter of type `ty` (its words
/// `words`): `Some(0)` a value (a `long` too: SOM's integers fit in 32
/// bits), `Some(1)` a pointer, `Some(4)` code (below 4 GB, a narrow
/// value); None leaves the call out (a structure by value, a 64-bit
/// integer).
fn pass_som(ty: &Ty, words: &str) -> Option<u8> {
    if words.split_whitespace().any(|w| w == "va_list") { return Some(1); }
    match ty {
        Ty::Scalar | Ty::Long | Ty::Unknown(_) => Some(0),
        Ty::Ptr(to) if matches!(to.as_ref(), Ty::Func) => Some(4),
        Ty::Ptr(_) => Some(1),
        _ => None,
    }
}

/// The spec of call `name` whose parameter list (without its parentheses)
/// is `params`; None when a parameter cannot be passed.
fn spec_of(name: &str, params: &str, types: &Types, som: bool) -> Option<WeCallSpec> {
    let params: Vec<&str> = params.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    let params = if params == ["void"] || params == ["VOID"] { Vec::new() } else { params };
    // At most 16 arguments: the rows' masks are `u16`, as is `we_exec.rs`'s
    // MAX_ARGS (it was 12, leaving `WinCreateWindow`'s 13 out).
    if params.len() > 16 || params.contains(&"...") { return None; }
    let mut spec = WeCallSpec { name: name.to_owned(), pointers: 0, null_only: 0, pointer_outs: 0, narrow_values: 0, mparams: 0, args: params.len() as u8, ret: RetKind::Plain, ret_code: false, strings: 0, buffers: Vec::new(), fixed: Vec::new(), arrays: Vec::new() };
    // For the buffer marks: each parameter's name, which are values, which
    // `const` (ADR-0210 stage 6).
    let mut names = vec![""; params.len()];
    let (mut values, mut constant) = (0u16, 0u16);
    // What each parameter points to, sized (more than a byte: a pointer
    // to characters or bytes is a buffer, whose length the type hides).
    let mut pointees = vec![None; params.len()];
    let mut array_marks: Vec<(usize, (ArrayLen, bool), u32)> = Vec::new();
    let mut bytes = 0u16;
    let all = params.iter().enumerate().all(|(i, p)| {
        // The type is the parameter but its name (when it has one).
        let p = p.split('[').next().unwrap_or(p);
        let ty_words = match p.rfind([' ', '*']) {
            Some(split) if !types_name_only(p, types) => &p[..=split],
            _ => p,
        };
        let array = p.len() != params[i].len();
        names[i] = param_name(p, ty_words);
        if ty_words.contains("const") || ty_words.trim() == "PCSZ" || ty_words.trim() == "PCVOID" { constant |= 1 << i; }
        let listed = if array { None } else { array_param(name, names[i]) };
        if !array && listed.is_none() && read_only_string(ty_words) { spec.strings |= 1 << i; }
        if !array && types.pointee_size(ty_words) == Some(1) { bytes |= 1 << i; }
        if let Some(len) = listed {
            // Its element: a type laid out alike at both widths, else the
            // array stays unmarked (refused past 4 GB); a list of strings
            // is bytes.
            let size = if matches!(len.0, ArrayLen::Pair | ArrayLen::List) { Some(1) } else { types.pointee_size(ty_words) };
            if let Some(size) = size { array_marks.push((i, len, size)); }
        } else if !array {
            pointees[i] = types.pointee_size(ty_words).filter(|&s| s > 1);
        }
        if !array && (NARROW_VALUE_TYPES.contains(&ty_words.trim())
                      || (ty_words.trim() == "PFN" && NARROW_PFN_CALLS.contains(&name))) {
            spec.narrow_values |= 1 << i;
            return true;
        }
        if !array && MPARAM_TYPES.contains(&ty_words.trim()) {
            spec.mparams |= 1 << i;
            return true;
        }
        let ty = if array { Ty::Ptr(Box::new(types.resolve(ty_words))) } else { types.resolve(ty_words) };
        // A structure the kernel reads at the caller's width itself (the
        // bus calls' `any`, ADR-0189): a pointer.
        if !array && ty_words.contains('*') && ty_words.replace('*', " ").split_whitespace()
            .any(|w| KERNEL_LAID_OUT.contains(&w)) {
            spec.pointers |= 1 << i;
            return true;
        }
        if som {
            return match pass_som(&ty, ty_words) {
                Some(1) => { spec.pointers |= 1 << i; true }
                Some(4) => { spec.narrow_values |= 1 << i; true }
                Some(_) => true,
                None => false,
            };
        }
        match pass(&ty) {
            Some(1) => { spec.pointers |= 1 << i; true }
            Some(2) => { spec.null_only |= 1 << i; true }
            Some(3) if POINTER_OUT_CALLS.contains(&name) => { spec.pointers |= 1 << i; spec.pointer_outs |= 1 << i; true }
            Some(3) => { spec.null_only |= 1 << i; true }
            Some(_) => { values |= 1 << i; true }
            None => false,
        }
    });
    // Strings and buffers among the plain pointers only.
    spec.strings &= spec.pointers & !spec.pointer_outs;
    spec.buffers = pair_buffers(&names, spec.pointers & !spec.pointer_outs & !spec.strings, bytes, values, constant);
    let plain = spec.pointers & !spec.pointer_outs & !spec.strings;
    spec.fixed = pointees.iter().enumerate()
        .filter(|&(i, _)| plain & (1 << i) != 0 && !spec.buffers.iter().any(|b| usize::from(b.0) == i))
        .filter_map(|(i, size)| size.map(|s| (i as u8, s, constant & (1 << i) == 0)))
        .collect();
    // Each array's length by its parameter's name; one whose length's
    // parameter is not there, or is not a value (a pointer for `Through`),
    // stays unmarked.
    let index = |n: &str| names.iter().position(|m| *m == n);
    spec.arrays = array_marks.into_iter().filter(|&(i, _, _)| plain & (1 << i) != 0).filter_map(|(i, (len, written), size)| {
        let count = match len {
            ArrayLen::One => ArrayCount::One,
            ArrayLen::Count(n) => ArrayCount::Count(index(n).filter(|&l| values & (1 << l) != 0)? as u8),
            ArrayLen::Bytes(n) => ArrayCount::Bytes(index(n).filter(|&l| values & (1 << l) != 0)? as u8),
            ArrayLen::Through(n) => ArrayCount::Through(index(n).filter(|&l| plain & (1 << l) != 0)? as u8),
            ArrayLen::Pair => ArrayCount::Pair,
            ArrayLen::List => ArrayCount::List,
        };
        Some((i as u8, count, size, written))
    }).collect();
    all.then_some(spec)
}

/// The VIO, KBD and MOU calls of the stripped header `text` (`os2/sub.h`)
/// that WE programs may make (ADR-0180 addendum, part 17): each
/// `OS2_PASCAL_API(ret, Name, (params), (rparams), (rargs))` classified by
/// its reversed parameters (`rparams`), the order a WE caller passes them
/// in (`OS2_PASCAL` is empty under `__x86_64__`), which is the order of
/// the Pascal stack slots the sub-dispatchers read (the last documented
/// argument nearest the return address).
pub fn classify_pascal(text: &str, types: &Types) -> Vec<WeCallSpec> {
    const MACRO: &str = "OS2_PASCAL_API(";
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find(MACRO) {
        rest = &rest[i + MACRO.len()..];
        // The macro's arguments, split at the commas outside parentheses.
        let (mut depth, mut args, mut cur, mut end) = (0i32, Vec::new(), String::new(), None);
        for (k, c) in rest.char_indices() {
            match c {
                '(' => { depth += 1; cur.push(c); }
                ')' if depth == 0 => { args.push(std::mem::take(&mut cur)); end = Some(k); break; }
                ')' => { depth -= 1; cur.push(c); }
                ',' if depth == 0 => args.push(std::mem::take(&mut cur)),
                _ => cur.push(c),
            }
        }
        let Some(end) = end else { break };
        rest = &rest[end..];
        let [_, name, _, rparams, _] = args.as_slice() else { continue };
        let name = name.trim();
        let Some(inner) = rparams.trim().strip_prefix('(').and_then(|r| r.strip_suffix(')')) else { continue };
        if let Some(spec) = spec_of(name, inner, types, false) { out.push(spec); }
    }
    out
}

/// Whether the parameter `p` is a type alone, without a name (`PVOID`).
fn types_name_only(p: &str, types: &Types) -> bool {
    !p.contains(' ') && !p.contains('*') && types.names.contains_key(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The result types a refused call answers with an error code
    /// (ADR-0188 addendum 7): the last word of the type, so `const APIRET`
    /// is one and `PAPIRET` or `BOOL` are not.
    #[test]
    fn error_code_results_are_told_apart() {
        for ret in ["APIRET", "APIRET16", "SPLERR", "const APIRET"] { assert!(returns_code(ret), "{ret}"); }
        for ret in ["BOOL", "HWND", "LONG", "ULONG", "PAPIRET", "PVOID", ""] { assert!(!returns_code(ret), "{ret}"); }
    }

    const HEADER: &str = r#"
#ifdef __cplusplus
extern "C" {
#endif
typedef unsigned int ULONG;
typedef unsigned long ULONG32BIT;  /* a plain long */
typedef void *PVOID;
typedef PVOID *PPVOID;
typedef ULONG *PULONG;
typedef char *PSZ;
typedef const char *PCSZ;
typedef struct _DT { unsigned char h, m; unsigned short y; } DT, *PDT;
typedef struct _EA { PVOID list; ULONG n; } EA, *PEA;
typedef struct _WIDE { long long v; } WIDE, *PWIDE;
typedef VOID APIENTRY FNTHREAD(ULONG);
typedef FNTHREAD *PFNTHREAD;
typedef void (APIENTRY *PFNX)(void);
ULONG APIENTRY DosWrite(ULONG hf, PVOID buf, ULONG cb, PULONG written);
ULONG APIENTRY DosOpen(PCSZ name, PEA eaop);
ULONG APIENTRY DosAllocMem(PPVOID ppb, ULONG cb, ULONG flags);
ULONG APIENTRY DosTable(PCSZ *table, ULONG count);
ULONG APIENTRY DosGetDateTime(PDT pdt);
ULONG APIENTRY DosWide(PWIDE p);
ULONG APIENTRY DosThread(PFNTHREAD f);
ULONG APIENTRY DosX(PFNX f);
ULONG APIENTRY DosLong(ULONG32BIT v);
ULONG APIENTRY DosByValue(long long v);
ULONG APIENTRY DosUnknown(HWHAT h);
ULONG APIENTRY DosNone(VOID);
void APIENTRY DosQuit(ULONG a, ULONG b) __attribute__((__noreturn__));
ULONG APIENTRY DosPrintf(PCSZ f, ...);
ULONG APIENTRY DosArray(ULONG a[4]);
#ifdef __cplusplus
}
#endif
"#;

    fn calls() -> HashMap<String, WeCallSpec> {
        let text = strip(HEADER);
        let mut types = Types::default();
        for s in statements(&text) { types.learn(&s); }
        classify(&text, &types).into_iter().map(|c| (c.name.clone(), c)).collect()
    }

    /// Pointers to bytes, scalars and structures laid out alike are
    /// checked whole; values pass as they are.
    #[test]
    fn pointers_and_values_are_told_apart() {
        let c = calls();
        assert_eq!((c["DosWrite"].pointers, c["DosWrite"].null_only, c["DosWrite"].args), (0b1010, 0, 4));
        assert_eq!(c["DosNone"].args, 0, "(VOID)");
        assert_eq!(c["DosGetDateTime"].pointers, 0b1, "a structure of scalars");
        assert_eq!(c["DosNone"].pointers, 0);
        assert_eq!(c["DosArray"].pointers, 0b1, "an array is a pointer");
        assert_eq!(c["DosQuit"].pointers, 0, "an attribute after the parameters");
    }

    /// Pointers to data laid out otherwise in 64-bit code are NULL only.
    #[test]
    fn layout_dependent_pointers_are_null_only() {
        let c = calls();
        assert_eq!((c["DosOpen"].pointers, c["DosOpen"].null_only), (0b01, 0b10), "a structure holding a pointer");
        assert_eq!((c["DosAllocMem"].pointers, c["DosAllocMem"].null_only, c["DosAllocMem"].pointer_outs), (0b1, 0, 0b1),
                   "a pointer to a pointer: checked, its place's upper half cleared");
        assert_eq!(c["DosWide"].null_only, 0b1, "a structure with a 64-bit member");
        assert_eq!((c["DosTable"].null_only, c["DosTable"].pointer_outs), (0b01, 0), "a table of pointers the call reads");
    }

    /// Function pointers, 64-bit and long values, unknown types and
    /// variable arguments leave a call out.
    /// VIO, KBD and MOU calls (ADR-0180 addendum, part 17): an
    /// `OS2_PASCAL_API` invocation is classified by its reversed
    /// parameters; the `typedef` after it (with no `;` between) is still
    /// learned, and a multi-line `#define`'s body is no declaration.
    #[test]
    fn pascal_calls_are_classified_by_their_reversed_parameters() {
        const SUB: &str = r#"
#define OS2_PASCAL_API(ret, name, params, rparams, rargs) \
    OS2_PASCAL ret _os2p_##name rparams OS2_IMPORT(name); \
    OS2_SUB_INLINE ret name params { return _os2p_##name rargs; }
typedef unsigned int ULONG;
typedef unsigned short USHORT;
typedef char *PCH;
OS2_PASCAL_API(USHORT, VioWrtTTY, (PCH pch, USHORT cb, USHORT hvio),
               (ULONG hvio, ULONG cb, PCH pch), (hvio, cb, pch))
typedef struct _KEY { USHORT a; ULONG b; } KEY, *PKEY;
OS2_PASCAL_API(USHORT, KbdGet, (PKEY p, USHORT h), (ULONG h, PKEY p), (h, p))
"#;
        let text = strip(SUB);
        assert!(!text.contains("_os2p_##name"), "the #define's body goes with it");
        let mut types = Types::default();
        for stmt in statements(&text) { types.learn(&stmt); }
        let c: HashMap<String, WeCallSpec> = classify_pascal(&text, &types).into_iter().map(|s| (s.name.clone(), s)).collect();
        assert_eq!((c["VioWrtTTY"].args, c["VioWrtTTY"].pointers, c["VioWrtTTY"].null_only), (3, 0b100, 0), "pch is the last");
        assert_eq!((c["KbdGet"].args, c["KbdGet"].pointers), (2, 0b10), "KEY learned after an invocation");
        assert!(classify(&text, &types).is_empty(), "no APIENTRY prototypes");
    }

    /// The generated buffer marks (ADR-0210 stage 6): a `PCSZ` or `const
    /// char *` is a string only read, a `PSZ` is not; a buffer and its
    /// length pair by their names (`pInfoBuf` / `cbInfoBuf`, `pvData` /
    /// `cbData`), written unless `const`, and only with a value length (a
    /// `PULONG pcbBuf` is no length); unnamed parameters pair with nothing.
    #[test]
    fn strings_and_buffers_are_marked_by_their_types_and_names() {
        const DOS: &str = r#"
typedef unsigned int ULONG, *PULONG;
typedef unsigned char BYTE, *PBYTE;
typedef void *PVOID;
typedef const void *PCVOID;
typedef char *PSZ;
typedef const char *PCSZ;
typedef ULONG APIRET;
APIRET APIENTRY DosQueryPathInfo(PCSZ pszPathName, ULONG ulInfoLevel, PVOID pInfoBuf, ULONG cbInfoBuf);
APIRET APIENTRY DosSetData(const char *name, PCVOID pvData, ULONG cbData);
APIRET APIENTRY DosQueryCurrentDir(ULONG disknum, PBYTE pBuf, PULONG pcbBuf);
APIRET APIENTRY DosNameOnly(PSZ pszOut, ULONG cbOut);
APIRET APIENTRY DosUnnamed(PVOID, ULONG);
"#;
        let text = strip(DOS);
        let mut types = Types::default();
        for stmt in statements(&text) { types.learn(&stmt); }
        let c: HashMap<String, WeCallSpec> = classify(&text, &types).into_iter().map(|s| (s.name.clone(), s)).collect();
        assert_eq!((c["DosQueryPathInfo"].strings, c["DosQueryPathInfo"].buffers.clone()), (0b0001, vec![(2, 3, true)]));
        assert_eq!((c["DosSetData"].strings, c["DosSetData"].buffers.clone()), (0b001, vec![(1, 2, false)]), "const: only read");
        assert_eq!((c["DosQueryCurrentDir"].strings, c["DosQueryCurrentDir"].buffers.clone()), (0, vec![]), "a count's place is no length");
        assert_eq!(c["DosNameOnly"].strings, 0, "a PSZ may be written");
        assert!(c["DosNameOnly"].buffers.is_empty(), "psz with cb pairs no name");
        assert!(c["DosUnnamed"].buffers.is_empty() && c["DosUnnamed"].strings == 0);
    }

    /// Pointers to data of a size the type gives (ADR-0210 stage 6, the
    /// second slice): a scalar's, a plain structure's laid out as the C
    /// compilers do (padding, arrays with constant bounds, nested
    /// structures and unions), through pointer typedefs and their aliases;
    /// not a byte's (a buffer), a `long`'s, a bit field's, a packed
    /// header's or a listed array parameter's.
    #[test]
    fn pointees_are_sized_from_their_types() {
        const DOS: &str = r#"
#define CCHNAME 13
#define BIG (0x20)
typedef unsigned int ULONG, *PULONG;
typedef unsigned short USHORT;
typedef unsigned char UCHAR, BYTE, *PBYTE;
typedef long long LONGLONG;
typedef ULONG HFILE;
typedef HFILE *PHFILE;
typedef PHFILE PMYFILE;
typedef ULONG APIRET;
typedef struct _DT { UCHAR h; UCHAR m; USHORT year; short tz; UCHAR weekday; } DT, *PDT;
typedef struct _MIX { UCHAR c; LONGLONG wide; char name[CCHNAME]; USHORT pair[2][3]; union { ULONG a; UCHAR b[BIG]; } u; } MIX, *PMIX;
typedef struct _BITS { USHORT day : 5; USHORT month : 4; } BITS, *PBITS;
typedef struct _LNG { long l; } LNG, *PLNG;
typedef struct _REC { ULONG h; ULONG user; } REC, *PREC;
APIRET APIENTRY DosOne(PHFILE phf, PMYFILE phf2, ULONG *pul, const DT *pdtIn, PDT pdt, PMIX pmix);
APIRET APIENTRY DosNot(PBYTE pb, PBITS pbits, PLNG plng, void *pv, ULONG **ppul, ULONG aul[]);
APIRET APIENTRY DosCreateMuxWaitSem(ULONG c, PREC pSemRec, PREC pOther);
"#;
        let text = strip(DOS);
        let mut types = Types::default();
        types.begin_header(DOS);
        for stmt in statements(&text) { types.learn(&stmt); }
        assert_eq!((types.size_of("DT"), types.size_of("MIX"), types.size_of("BITS"), types.size_of("LNG")),
                   (Some((8, 2)), Some((80, 8)), None, None), "1+1+2+2+1 padded; 1, 8 at 8, 13, 12 at 30, a union of 32 at 44");
        let c: HashMap<String, WeCallSpec> = classify(&text, &types).into_iter().map(|s| (s.name.clone(), s)).collect();
        assert_eq!(c["DosOne"].fixed, vec![(0, 4, true), (1, 4, true), (2, 4, true), (3, 8, false), (4, 8, true)],
                   "MIX holds a 64-bit member: NULL only, as before");
        assert!(c["DosNot"].fixed.is_empty(), "{:?}", c["DosNot"].fixed);
        assert_eq!(c["DosCreateMuxWaitSem"].fixed, vec![(2, 8, true)], "pSemRec is a listed array");
        // Under `#pragma pack`: members align to at most its value, until
        // its pop.
        const PACKED: &str = "typedef unsigned int ULONG;\ntypedef unsigned char UCHAR;\n#pragma pack(push, 1)\n\
            typedef struct _P1 {\n UCHAR c;\n ULONG l;\n} P1, *PP1;\n#pragma pack(push, 2)\ntypedef struct {\n UCHAR c;\n ULONG l;\n} P2;\n\
            #pragma pack(pop)\n#pragma pack(pop)\ntypedef struct _N {\n UCHAR c;\n ULONG l;\n} N;\n";
        let mut packed = Types::default();
        packed.begin_header(PACKED);
        for stmt in statements(&strip(PACKED)) { packed.learn(&stmt); }
        assert_eq!((packed.size_of("P1"), packed.size_of("P2"), packed.size_of("N")), (Some((5, 1)), Some((6, 2)), Some((8, 4))));
    }

    /// Round fourteen W1: a listed array parameter is marked with its
    /// length, told by a count, a length in bytes, a count behind a
    /// pointer or a single record, its element's size, and whether the
    /// call writes it as the list says; one whose length's parameter is
    /// missing, or whose element is laid out otherwise at 64 bits, stays
    /// unmarked; a list of strings is marked as one. A buffer of bytes
    /// pairs with a `cch` length as with a `cb` one.
    #[test]
    fn listed_arrays_are_marked_with_their_lengths() {
        const DOS: &str = r#"
typedef unsigned int ULONG, *PULONG;
typedef char CHAR, *PCHAR;
typedef const char *PCSZ;
typedef ULONG APIRET;
typedef struct _REC { ULONG h; ULONG user; } REC, *PREC;
typedef struct _FL { ULONG off; ULONG range; } FL, *PFL;
typedef struct _WIDE { void *p; } WIDE, *PWIDE;
APIRET APIENTRY DosQueryCp(ULONG cb, PULONG arCP, PULONG pcCP);
APIRET APIENTRY DosCreateMuxWaitSem(PCSZ pszName, PULONG phmux, ULONG cSemRec, PREC pSemRec, ULONG flAttr);
APIRET APIENTRY DosQueryMuxWaitSem(ULONG hmux, PULONG pcSemRec, PREC pSemRec, PULONG pflAttr);
APIRET APIENTRY DosSetFileLocks(ULONG hFile, PFL pflUnlock, PFL pflLock, ULONG timeout, ULONG flags);
APIRET APIENTRY DosQueryNPipeSemState(ULONG hsem, PREC pnpss, ULONG cbWrong);
APIRET APIENTRY DosProtectSetFileLocks(ULONG hFile, PWIDE pflUnlock, PFL pflLock, ULONG timeout, ULONG flags, ULONG id);
APIRET APIENTRY DosGetName(PCHAR pchName, ULONG cchName);
APIRET APIENTRY DosGetWide(PULONG pchName, ULONG cchName, ULONG cbName);
APIRET APIENTRY DosExecPgm(PCHAR pObjname, ULONG cbObjname, ULONG execFlag, PCSZ pArg, PCSZ pEnv, PULONG pRes, PCSZ pName);
"#;
        let text = strip(DOS);
        let mut types = Types::default();
        types.begin_header(DOS);
        for stmt in statements(&text) { types.learn(&stmt); }
        let c: HashMap<String, WeCallSpec> = classify(&text, &types).into_iter().map(|s| (s.name.clone(), s)).collect();
        assert_eq!(c["DosQueryCp"].arrays, vec![(1, ArrayCount::Bytes(0), 4, true)]);
        assert_eq!(c["DosQueryCp"].fixed, vec![(2, 4, true)], "the count's place stays a single ULONG");
        assert_eq!(c["DosCreateMuxWaitSem"].arrays, vec![(3, ArrayCount::Count(2), 8, false)], "only read");
        assert_eq!(c["DosQueryMuxWaitSem"].arrays, vec![(2, ArrayCount::Through(1), 8, true)]);
        assert!(c["DosQueryMuxWaitSem"].fixed.contains(&(1, 4, true)), "the count itself is copied too");
        assert_eq!(c["DosSetFileLocks"].arrays, vec![(1, ArrayCount::One, 8, false), (2, ArrayCount::One, 8, false)]);
        assert!(c["DosQueryNPipeSemState"].arrays.is_empty() && c["DosQueryNPipeSemState"].fixed.is_empty(),
                "no cbBuf: unmarked, not a single record");
        assert_eq!(c["DosProtectSetFileLocks"].arrays, vec![(2, ArrayCount::One, 8, false)], "a pointer member: unmarked");
        assert_eq!(c["DosGetName"].buffers, vec![(0, 1, true)], "pch with cch");
        assert_eq!(c["DosGetWide"].buffers, vec![(0, 2, true)], "a count of wider characters is no length: cb");
        assert_eq!(c["DosExecPgm"].arrays, vec![(3, ArrayCount::Pair, 1, false), (4, ArrayCount::List, 1, false)]);
        assert_eq!(c["DosExecPgm"].strings, 1 << 6, "the lists are no plain strings, the name is");
    }

    /// SOM's calls (ADR-0189): the kernel's functions and the root
    /// classes' methods by their types, named as the registry names their
    /// thunks; every data pointer a pointer (the kernel reads SOM's
    /// structures itself), procedures narrowed, a long a value, varargs and
    /// a structure by value left out; the result's kind; an alias typedef
    /// and a runtime variable's procedure.
    #[test]
    fn som_calls_are_classified_by_their_types() {
        const SOM: &str = r#"
typedef long integer4;
typedef unsigned long somMToken;
typedef char **somId;
typedef char *zString;
typedef void somMethodProc( void );
typedef struct SOMAny_struct { void *mtab; } SOMAny;
typedef SOMAny SOMObject;
typedef SOMAny SOMClass;
typedef struct { unsigned long _maximum; unsigned long _length; SOMClass **_buffer; } SOMClassSequence;
typedef enum TCKind { tk_null, tk_void } TCKind;
SOMEXTERN somMethodProc * SOMLINK somResolve( SOMObject *obj, somMToken method );
SOMEXTERN int SOMLINK somVprintf( zString fmt, va_list ap );
SOMEXTERN int SOMLINK somPrintf( zString fmt, ... );
SOMEXTERN void * SOMLINK WrpTypeCodeConstant( TCKind kind );
typedef SOMObject *SOMLINK somTP_SOMClass_somNew( SOMClass * );
typedef long SOMLINK somTP_SOMClass_somGetMethodIndex( SOMClass *, somId );
typedef void SOMLINK somTP_SOMClass_somOverrideSMethod( SOMClass *, somId, somMethodProc * );
typedef void SOMLINK somTP_SOMClass_somInitMIClass( SOMClass *, long, zString, SOMClassSequence, long );
typedef SOMObject *SOMLINK somTP_SOMClass_somRenew( SOMClass *, void * );
typedef somTP_SOMClass_somRenew *somTD_SOMClass_somRenewNoInit;
typedef void * SOMLINK somTD_SOMMalloc( unsigned long size );
typedef struct { SOMClass *classObject; } somClassDataStructure;
typedef void SOMLINK somTD_classInitRoutine( SOMClass *parentClass, SOMClass *metaClass );
SOMEXTERN void SOMLINK somConstructClass( somTD_classInitRoutine *init, SOMClass *parent, SOMClass *meta, somClassDataStructure *cds );
"#;
        let text = strip(SOM);
        let mut types = Types::default();
        for stmt in statements(&text) { types.learn(&stmt); }
        let c: HashMap<String, WeCallSpec> = classify_som(&text, &types).into_iter().map(|s| (s.name.clone(), s)).collect();
        assert_eq!((c["somResolve"].pointers, c["somResolve"].ret), (0b01, RetKind::Plain), "a procedure: code");
        assert_eq!(c["somVprintf"].pointers, 0b11, "a va_list is a pointer");
        assert!(!c.contains_key("somPrintf"), "varargs");
        assert_eq!((c["WrpTypeCodeConstant"].pointers, c["WrpTypeCodeConstant"].ret), (0, RetKind::Pointer), "an enum is a value");
        assert_eq!((c["WrpSOMClass_somNew"].pointers, c["WrpSOMClass_somNew"].ret), (0b1, RetKind::Pointer));
        assert_eq!((c["WrpSOMClass_somGetMethodIndex"].pointers, c["WrpSOMClass_somGetMethodIndex"].ret), (0b11, RetKind::Signed));
        assert_eq!((c["WrpSOMClass_somOverrideSMethod"].pointers, c["WrpSOMClass_somOverrideSMethod"].narrow_values), (0b011, 0b100));
        assert!(!c.contains_key("WrpSOMClass_somInitMIClass"), "a structure by value");
        assert_eq!(c["WrpSOMClass_somRenewNoInit"].pointers, 0b11, "somRenew's type");
        assert_eq!((c["WrpSomMalloc"].args, c["WrpSomMalloc"].ret), (1, RetKind::Pointer), "SOMMalloc's procedure");
        assert_eq!(ret_kind("unsigned long", &types), RetKind::Plain);
        assert_eq!(ret_kind("integer4", &types), RetKind::Signed);
        // A function type whose parameters hold a `*` is no pointer: a
        // pointer to it is a procedure, narrowed (round eight W6).
        assert_eq!((c["somConstructClass"].pointers, c["somConstructClass"].narrow_values), (0b1110, 0b0001));
    }

    /// A window procedure and message parameters are 64-bit values that
    /// must fit in 32 bits (ADR-0188), not pointers.
    #[test]
    fn window_procedures_are_narrowed_and_mparams_taken_whole() {
        const PM: &str = r#"
typedef unsigned int ULONG;
typedef void *MPARAM;
typedef MPARAM MRESULT;
typedef MRESULT (APIENTRY *PFNWP)(ULONG, ULONG, MPARAM, MPARAM);
ULONG APIENTRY WinRegisterClass(ULONG hab, const char *name, PFNWP proc, ULONG style, ULONG extra);
MRESULT APIENTRY WinSendMsg(ULONG hwnd, ULONG msg, MPARAM mp1, MPARAM mp2);
"#;
        let text = strip(PM);
        let mut types = Types::default();
        for stmt in statements(&text) { types.learn(&stmt); }
        let c: HashMap<String, WeCallSpec> = classify(&text, &types).into_iter().map(|s| (s.name.clone(), s)).collect();
        assert_eq!((c["WinRegisterClass"].pointers, c["WinRegisterClass"].narrow_values), (0b10, 0b100));
        assert_eq!((c["WinSendMsg"].pointers, c["WinSendMsg"].narrow_values, c["WinSendMsg"].mparams), (0, 0, 0b1100));
    }

    #[test]
    fn calls_that_cannot_be_made_are_left_out() {
        let c = calls();
        for name in ["DosThread", "DosX", "DosLong", "DosByValue", "DosUnknown", "DosPrintf"] {
            assert!(!c.contains_key(name), "{name} left out");
        }
    }
}
