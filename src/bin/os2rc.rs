// SPDX-License-Identifier: GPL-3.0-or-later
//
// os2rc — the OS/2 resource compiler of Warpine's C SDK (ADR-0099).
//
//   os2rc [-I dir]... [-D name[=value]]... [--po file.po] input.rc [-o output.res]
//
// Compiles an OS/2 resource script into a `.res` file in the classic
// OS/2 format (each resource: 0xFF, type, 0xFF, name, memory flags, size,
// data), which `lx-link` embeds in the program. The binary layouts are the
// ones Warpine's loader reads, and the output matches what the Open Watcom
// resource compiler writes with `-zm` for the same script (the oracle
// test in tests/integration.rs compares them resource by resource).
//
// Statements: ICON, POINTER, BITMAP, FONT, DEFAULTICON, RESOURCE,
// DLGINCLUDE, RCDATA, MENU, ACCELTABLE, STRINGTABLE, MESSAGETABLE,
// DLGTEMPLATE / WINDOWTEMPLATE (DIALOG, FRAME, WINDOW, CONTROL and the
// control statements), CODEPAGE and RCINCLUDE; a C preprocessor
// (#define, #include, #if …) in front. Header files (.h) contribute only
// their preprocessor directives, so a script can include the SDK's os2.h.
//
// With `--po` the output is a translation (ADR-0236, 0237): the script's
// strings, menus and dialogs alone, in UTF-8, each text replaced by the
// one the PO file has for it. What it has none for, or one that lost its
// mnemonic, its key or a place for a value, is an error, and so is an
// entry that translates nothing of the script.

use std::path::PathBuf;
use std::process;

#[path = "../cpp.rs"]
#[allow(dead_code)]
mod cpp;
#[path = "../po.rs"]
#[allow(dead_code)]
mod po;
#[path = "../rc.rs"]
#[allow(dead_code)]
mod rc;

use rc::{compile, compile_translation, write_res};

fn usage() -> ! {
    eprintln!("usage: os2rc [-I dir]... [-D name[=value]]... [--po file.po] input.rc [-o output.res]");
    process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut include_dirs = Vec::new();
    let mut defines = Vec::new();
    let mut input = None;
    let mut output = None;
    let mut po = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        let mut value = |flag: &str| -> String {
            if a.len() > flag.len() { a[flag.len()..].to_string() } else { i += 1; args.get(i).cloned().unwrap_or_else(|| usage()) }
        };
        if a.starts_with("-I") { include_dirs.push(PathBuf::from(value("-I"))); }
        else if a.starts_with("-D") { defines.push(value("-D")); }
        else if a.starts_with("-o") { output = Some(PathBuf::from(value("-o"))); }
        else if a == "--po" { po = Some(PathBuf::from(value("--po"))); }
        else if a.starts_with('-') { usage(); }
        else if input.is_none() { input = Some(PathBuf::from(a)); }
        else { usage(); }
        i += 1;
    }
    let Some(input) = input else { usage() };
    let output = output.unwrap_or_else(|| input.with_extension("res"));
    let compiled = match &po {
        Some(po) => compile_translation(&input, &include_dirs, &defines, po),
        None => compile(&input, &include_dirs, &defines),
    };
    match compiled {
        Ok(resources) => {
            if let Err(e) = std::fs::write(&output, write_res(&resources)) {
                eprintln!("os2rc: {}: {e}", output.display());
                process::exit(1);
            }
        }
        Err(msg) => {
            for line in msg.lines() { eprintln!("os2rc: {line}"); }
            process::exit(1);
        }
    }
}

// ─── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::rc::*;
    use super::rc::consts::*;
    use super::*;
    use std::path::Path;

    /// Compile `script` (and `files`, written next to it) in a temporary
    /// directory, with the SDK's headers on the include path.
    fn compile_text(script: &str, files: &[(&str, &[u8])]) -> std::result::Result<Vec<Resource>, String> {
        let dir = std::env::temp_dir().join(format!("os2rc-test-{}-{:?}", process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for (name, data) in files {
            std::fs::write(dir.join(name), data).expect("write a file");
        }
        let rc = dir.join("test.rc");
        std::fs::write(&rc, script).expect("write the script");
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("sdk/include");
        let out = compile(&rc, &[sdk], &[]);
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    /// `script` with the header the C code shares, translated by `po`.
    fn translated(script: &str, po: &str) -> std::result::Result<Vec<Resource>, String> {
        let dir = std::env::temp_dir().join(format!("os2rc-po-{}-{:?}", process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let (rc, file) = (dir.join("test.rc"), dir.join("test.po"));
        std::fs::write(dir.join("texts.def"), "TEXT( 1, LOST, \"%lu lost\" )\nTEXT( 2, DASH, \"-\" )\n").expect("write the texts");
        std::fs::write(&rc, script).expect("write the script");
        std::fs::write(&file, po).expect("write the translations");
        let out = compile_translation(&rc, &[], &[], &file).map_err(|e| e.replace(&format!("{}/", dir.display()), ""));
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    const TRANSLATED: &str = "#define TEXT( n, name, s ) 1000 + n, s\nRCDATA 9\nBEGIN 1 END\nSTRINGTABLE\nBEGIN\n#include \"texts.def\"\nEND\n\
        MENU 1\nBEGIN\n  MENUITEM \"~Open...\\tCtrl+O\", 5\n  MENUITEM SEPARATOR\nEND\n\
        DLGTEMPLATE 2\nBEGIN\n  DIALOG \"Find\", 2, 0, 0, 9, 9\n  BEGIN\n    LTEXT \"\", 3, 0, 0, 9, 9\n    CONTROL \"Find\", 4, 0, 0, 9, 9, \"Find\"\n  END\nEND\n";

    #[test]
    fn a_translation_has_the_scripts_strings_menus_and_dialogs() {
        let po = "msgid \"%lu lost\"\nmsgstr \"%lu 個\"\nmsgid \"~Open...\\tCtrl+O\"\nmsgstr \"開く(~O)...\\tCtrl+O\"\nmsgid \"Find\"\nmsgstr \"検索\"\n";
        let out = translated(TRANSLATED, po).expect("compiles");
        let mut kinds: Vec<_> = out.iter().map(|r| (r.type_id, r.name)).collect();
        kinds.sort_unstable();
        let mut want = vec![(RT_MENU, 1), (RT_DIALOG, 2), (RT_STRING, 1001 / 16 + 1)];
        want.sort_unstable();
        assert_eq!(kinds, want, "and no data");
        let has = |t: u16, s: &str| out.iter().find(|r| r.type_id == t).is_some_and(|r| r.data.windows(s.len()).filter(|w| *w == s.as_bytes()).count() == 1);
        assert!(has(RT_STRING, "%lu 個\0\u{2}-\0"), "{out:?}");
        assert!(has(RT_MENU, "開く(~O)...\tCtrl+O\0"));
        // The control's class of that name is no text.
        assert!(has(RT_DIALOG, "Find\0検索\0"));
        for r in &out {
            let at = match r.type_id { RT_STRING => 0, _ => 4 };
            assert_eq!(r.data[at..at + 2], 1208u16.to_le_bytes(), "UTF-8: {r:?}");
        }
    }

    #[test]
    fn a_translations_faults_are_all_reported() {
        let faults = translated(TRANSLATED, "msgid \"%lu lost\"\nmsgstr \"個\"\nmsgid \"~Open...\\tCtrl+O\"\nmsgstr \"開く...\\tCtrl+O\"\n").unwrap_err();
        let lines: Vec<_> = faults.lines().collect();
        assert_eq!(lines, ["texts.def:1: the translation of \"%lu lost\" differs in the places for values", "test.rc:10: the translation of \"~Open...\\tCtrl+O\" differs in the mnemonic",
                           "test.rc:15: no translation of \"Find\"", "test.rc:18: no translation of \"Find\""], "{faults}");
        let unused = translated("STRINGTABLE\nBEGIN\n 1, \"One\"\nEND\n", "msgid \"One\"\nmsgstr \"一\"\nmsgid \"Two\"\nmsgstr \"二\"\n").unwrap_err();
        assert_eq!(unused, "test.po:3: \"Two\" is no text of test.rc");
    }

    /// A script compiled in memory reads no file: neither an include nor
    /// a resource's file; what it defines itself compiles.
    #[test]
    fn a_script_compiled_in_memory_reads_no_file() {
        let res = compile_in_memory(b"#define ID 7\nRCDATA ID\nBEGIN\n  1, 2\nEND\n").expect("compiles");
        // One resource: type RT_RCDATA (0xFF, 9), name 7 (0xFF, 7).
        assert_eq!(&res[..6], &[0xFF, 9, 0, 0xFF, 7, 0]);
        let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).join("sdk/include/os2.h");
        let include = format!("#include \"{}\"\n", sdk.display());
        assert!(compile_in_memory(include.as_bytes()).is_err(), "no include");
        let icon = format!("ICON 1 \"{}\"\n", sdk.display());
        assert!(compile_in_memory(icon.as_bytes()).expect_err("no resource file").contains("no files"));
    }

    /// A resource's file must be a regular file: a device such as
    /// /dev/zero would be read for ever.
    #[test]
    fn a_resource_file_must_be_a_regular_file() {
        if !Path::new("/dev/zero").exists() { return; }
        let e = compile_text("ICON 1 \"/dev/zero\"\n", &[]).expect_err("not a regular file");
        assert!(e.contains("cannot read /dev/zero"), "{e}");
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
    }

    /// The scripts below were compiled by Open Watcom's wrc -zm -bt=os2;
    /// these are the .res files it wrote.
    const WRC_MENU: &str = "ff0300ff640030104b0000004b00000052030400020011000000c8007e46696c65002c000000520304000300\
        01000000c9007e41626f75742e2e2e0004000040ffff01000040ca00457e78697400020000000800233700";
    const WRC_DIALOG: &str = "ff0400ff65003010e7000000e700000052030e000100ffff000000000400000001000500a400800000942800\
        2800b40050006500ae00aa0000000000000005000500c100010001800a002d00a0000e00ffffc700ffff0000000000000300\
        0200d700000403803c000a0032000e000100ffffffff000000000400da000000df000000008001000200030004006600ffff\
        e00000000000000005000300e4000300008001000100000000006700ffffffff41626f757400030000000f0000000f000000\
        07000000382e48656c76004c6162656c000c00000001000000040000000000ff004f4b004469616c000008000200ff0500";
    const WRC_TABLES: &str = "ff0800ff01003000160000000300b501110064000a00220024000b00110043000c00ff0900ff090030100b00\
        0000010002000000616200ffffff0500ff010030102d000000b501010001000100010001000c537472696e672066697665000\
        100010001000100010001000100010001000100ff0500ff020030102f000000b50101000e7365636f6e642062756e646c6500\
        01000100010001000100010001000100010001000100010001000100ff0a00ff0100301025000000b5010100046d73670001\
        000100010001000100010001000100010001000100010001000100";

    /// Code review 2026-12-03: submenus nest at most MAX_MENU_DEPTH deep.
    #[test]
    fn deeply_nested_submenus_are_refused() {
        let nest = |n: usize| {
            let mut t = String::from("MENU 1\nBEGIN\n");
            for i in 0..n { t += &format!("SUBMENU \"s\", {}\nBEGIN\n", i + 10); }
            t += "MENUITEM \"x\", 2\n";
            for _ in 0..=n { t += "END\n"; }
            t
        };
        assert!(compile_text(&nest(MAX_MENU_DEPTH - 1), &[]).is_ok());
        let e = compile_text(&nest(10_000), &[]).expect_err("too deep");
        assert!(e.contains("nested too deeply"), "{e}");
    }

    #[test]
    fn menus_match_wrc() {
        let r = compile_text("MENU 100\nBEGIN\n  SUBMENU \"~File\", 200\n  BEGIN\n    MENUITEM \"~About...\", 201\n\
                              MENUITEM SEPARATOR\n    MENUITEM \"E~xit\", 202, 0x0001, 0x4000\n  END\n\
                              MENUITEM \"#7\", 8, 0x0002\nEND\n", &[]).expect("compile");
        assert_eq!(write_res(&r), hex(WRC_MENU));
    }

    #[test]
    fn dialogs_with_presparams_ctldata_class_names_and_icons_match_wrc() {
        let r = compile_text("DLGTEMPLATE 101\nBEGIN\n  DIALOG \"About\", 101, 40, 40, 180, 80, 0x80000000, 3\n\
                              PRESPARAMS 15, \"8.Helv\"\n  BEGIN\n    LTEXT \"Label\", -1, 10, 45, 160, 14\n\
                              PRESPARAMS 1, 0x00FF0000L\n    DEFPUSHBUTTON \"OK\", 1, 60, 10, 50, 14, 0x00010000\n\
                              CONTROL \"\", 102, 1, 2, 3, 4, \"Dial\", 0x80000000\n      CTLDATA 8, 2L\n\
                              ICON 5, 103, 1, 1, 0, 0\n  END\nEND\n", &[]).expect("compile");
        assert_eq!(write_res(&r), hex(WRC_DIALOG));
    }

    #[test]
    fn accelerators_strings_messages_and_rcdata_match_wrc() {
        let r = compile_text("CODEPAGE 437\nACCELTABLE 1\nBEGIN\n  \"d\", 10, CONTROL\n  0x24, 11, VIRTUALKEY, ALT\n\
                              \"^C\", 12\nEND\nSTRINGTABLE\nBEGIN\n  5, \"String five\"\n  17 \"second\" \" bundle\"\nEND\n\
                              MESSAGETABLE\nBEGIN\n  1, \"msg\"\nEND\nRCDATA 9\nBEGIN\n  1, 2L, \"ab\", -1\nEND\n", &[])
            .expect("compile");
        assert_eq!(write_res(&r), hex(WRC_TABLES));
    }

    /// Help tables (IPF Programming Guide): the bytes Open Watcom's wrc
    /// writes for this script.
    #[test]
    fn help_tables_match_wrc() {
        let r = compile_text("HELPTABLE 100\nBEGIN\n  HELPITEM 1, 200, 300\n  HELPITEM 2, 201, 301\nEND\n\
                              HELPSUBTABLE 200\nBEGIN\n  HELPSUBITEM 10, 1000\n  HELPSUBITEM 11, 1001\nEND\n\
                              HELPSUBTABLE 201\nSUBITEMSIZE 3\nBEGIN\n  HELPSUBITEM 20, 2000, 7\nEND\n", &[]).expect("compile");
        assert_eq!(write_res(&r), hex("ff1200ff64003010120000000100c800ffff2c010200c900ffff2d010000ff1300ffc80030100c00000002000a00e8030b00e9030000ff1300ffc90030100a00000003001400d00707000000"));
        let e = compile_text("HELPSUBTABLE 1\nSUBITEMSIZE 1\nBEGIN\nEND\n", &[]).unwrap_err();
        assert!(e.contains("at least 2"), "{e}");
        let e = compile_text("HELPTABLE 1\nBEGIN\n  HELPSUBITEM 1, 2\nEND\n", &[]).unwrap_err();
        assert!(e.contains("expected HELPITEM"), "{e}");
    }

    #[test]
    fn the_sdk_header_gives_the_window_constants() {
        let r = compile_text("#include <os2.h>\nDLGTEMPLATE 1\nBEGIN\n  DIALOG \"\", 1, 0, 0, 1, 1, WS_VISIBLE | NOT WS_SAVEBITS, \
                              FCF_TITLEBAR | FCF_SYSMENU\n  BEGIN\n    CONTROL \"x\", 2, 0, 0, 1, 1, WC_BUTTON, BS_PUSHBUTTON | WS_VISIBLE\n\
                              END\nEND\n", &[]).expect("compile");
        let d = &r[0].data;
        let style = u32::from_le_bytes(d[26..30].try_into().unwrap());
        assert_eq!(style, WS_VISIBLE | FS_DLGBORDER | WS_CLIPSIBLINGS, "defaults, plus WS_VISIBLE, minus WS_SAVEBITS");
        assert_eq!(u16::from_le_bytes(d[44 + 6..44 + 8].try_into().unwrap()), ATOM_BUTTON, "WC_BUTTON as an atom");
    }

    #[test]
    fn the_preprocessor_handles_conditionals_and_function_like_macros() {
        let r = compile_text("#define TWICE(x) ((x) * 2)\n#define BASE 10\n#if defined(BASE) && BASE > 5\n\
                              #define ID TWICE(BASE) + 1\n#else\n#define ID 1\n#endif\n#ifndef NOT_DEFINED\n\
                              STRINGTABLE\nBEGIN\n  ID, \"twenty-one\"\nEND\n#endif\n", &[]).expect("compile");
        assert_eq!((r[0].type_id, r[0].name), (RT_STRING, 2), "string 21 is in bundle 2");
        assert_eq!(&r[0].data[2 + 5 * 2..2 + 5 * 2 + 12], b"\x0btwenty-one\0");
    }

    #[test]
    fn files_and_icons() {
        let r = compile_text("#include \"ids.h\"\nPOINTER ID_PTR ptr.ptr\nBITMAP 2 \"pic.bmp\"\nRESOURCE 300, 4 blob\n",
                             &[("ids.h", b"#define ID_PTR 1\nint ignored_c_code;\n"), ("ptr.ptr", b"PT"),
                               ("pic.bmp", b"BM"), ("blob", b"raw")]).expect("compile");
        let got: Vec<(u16, u16, u16, &[u8])> = r.iter().map(|x| (x.type_id, x.name, x.flags, x.data.as_slice())).collect();
        assert_eq!(got, [(RT_DEFAULTICON, DEFAULTICON_NAME, DEFAULT_FLAGS, &b"PT"[..]), (RT_POINTER, 1, DEFAULT_FLAGS, b"PT"),
                         (RT_BITMAP, 2, BITMAP_FLAGS, b"BM"), (300, 4, DEFAULT_FLAGS, b"raw")]);
    }

    /// A resource type given as a name, which wrc writes as a string, is
    /// refused: an OS/2 program's resources are numbered (ADR-0099
    /// addendum 2026-12-11); a #define'd one is a number.
    #[test]
    fn a_resource_type_given_as_a_name_is_refused() {
        for script in ["RESOURCE MYTYPE 7 raw.bin\n", "RESOURCE \"MyType\" 7 raw.bin\n"] {
            let e = compile_text(script, &[("raw.bin", b"raw")]).unwrap_err();
            assert!(e.contains("test.rc:1") && e.contains("is a name") && e.contains("numeric"), "{e}");
        }
        let got = compile_text("#define MYTYPE 300\nRESOURCE MYTYPE 7 raw.bin\n", &[("raw.bin", b"raw")]).expect("compile");
        assert_eq!((got[0].type_id, got[0].name), (300, 7));
    }

    #[test]
    fn mistakes_are_reported_with_their_line() {
        let e = compile_text("MENU 1\nBEGIN\n  MENUITEM \"x\", UNDEFINED_ID\nEND\n", &[]).unwrap_err();
        assert!(e.contains("test.rc:3") && e.contains("UNDEFINED_ID"), "{e}");
        let e = compile_text("TOOLBAR 1\n", &[]).unwrap_err();
        assert!(e.contains("unknown statement TOOLBAR"), "{e}");
        let e = compile_text(&format!("STRINGTABLE\nBEGIN\n 1, \"{}\"\nEND\n", "x".repeat(300)), &[]).unwrap_err();
        assert!(e.contains("longer than 254"), "{e}");
        let e = compile_text("STRINGTABLE\nBEGIN\n 1, \"a\"\n 1, \"b\"\nEND\n", &[]).unwrap_err();
        assert!(e.contains("defined twice"), "{e}");
        let e = compile_text("#if 1\nRCDATA 1\nBEGIN\nEND\n", &[]).unwrap_err();
        assert!(e.contains("#if without #endif"), "{e}");
        let e = compile_text("BITMAP 1 missing.bmp\n", &[]).unwrap_err();
        assert!(e.contains("cannot read missing.bmp"), "{e}");
    }

}
