// SPDX-License-Identifier: GPL-3.0-or-later
// build.rs — Code generation. (SDL3 is located by the `sdl3` crate's
// `use-pkg-config` feature; no linker setup is needed here.)
//
// 1. GNU Unifont SBCS glyph table: parses vendor/unifont/unifont.hex and
//    emits $OUT_DIR/font_unifont_sbcs.rs containing a sorted
//    `pub static UNIFONT_SBCS: &[(u32, [u8; 16])]` array of (Unicode
//    codepoint, 8×16 glyph) pairs for all half-width (8-pixel-wide) entries.
//    Only 8-wide entries (32 hex chars of pixel data) are included; 16-wide
//    CJK entries are handled by (2).
//
// 2. GNU Unifont wide glyph table (DBCS Phase B5): parses the same
//    vendor/unifont/unifont.hex file and emits:
//      - $OUT_DIR/font_unifont_wide.bin — sorted packed (u32_le, [u8;32])
//        entries for all 16×16 full-width glyphs (~49,804 entries, ~1.8 MB).
//      - $OUT_DIR/font_unifont_wide.rs — Rust source that includes the binary
//        and exposes `pub fn get_glyph_dbcs(ch: char) -> [u8; 32]` via
//        binary search.
//
// 3. The names of the PMWIN and PMGPI calls Warpine implements: read from
//    their sub-dispatchers' arms (`N => {` followed by `// Name(`), and
//    emitted as $OUT_DIR/pm_dispatch_names.rs, two name-sorted
//    `&[(&str, u32)]` tables for `DosQueryProcAddr` by name. The arms are
//    the one source: the tables cannot list a call that is not dispatched.
//
// 4. The public names of ordinals ($OUT_DIR/public_names.rs), from the
//    tables of doc/compat, for messages about calls Warpine does not have;
//    and the VIO, KBD and MOU calls ($OUT_DIR/text_names.rs), from
//    targets/os2api.def.

fn main() {
    generate_rom_fonts();
    generate_unifont_sbcs();
    generate_unifont_wide();
    generate_pm_dispatch_names();
    generate_public_names();
}

/// Emit $OUT_DIR/public_names.rs, `PUBLIC_NAMES`: (module, ordinal, name)
/// of every public call with a known ordinal, sorted; and
/// $OUT_DIR/text_names.rs, `TEXT_NAMES`: (module, name, ordinal) of the
/// text modules' calls.
fn generate_public_names() {
    let read = |path: &str| {
        println!("cargo:rerun-if-changed={path}");
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"))
    };
    let mut names = std::collections::BTreeMap::new();
    for path in ["doc/compat/os2_api_versions.tsv", "doc/compat/other_api_versions.tsv"] {
        for line in read(path).lines().skip(1) {
            let mut cols = line.split('\t');
            let (Some(module), Some(ordinal), Some(name)) = (cols.next(), cols.next(), cols.next()) else { continue };
            let Ok(ordinal) = ordinal.parse::<u32>() else { continue };
            names.entry((module.to_string(), ordinal)).or_insert_with(|| name.to_string());
        }
    }
    let rows: String = names.iter().map(|((m, o), n)| format!("    (\"{m}\", {o}, \"{n}\"),\n")).collect();
    let text: String = read("targets/os2api.def").lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let (module, ordinal) = words.next()?.split_once('.')?;
        let (ordinal, name) = (ordinal.parse::<u32>().ok()?, words.next()?);
        ["VIOCALLS", "KBDCALLS", "MOUCALLS"].contains(&module).then(|| format!("    (\"{module}\", \"{name}\", {ordinal}),\n"))
    }).collect();
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    std::fs::write(format!("{out_dir}/public_names.rs"), format!("pub static PUBLIC_NAMES: &[(&str, u32, &str)] = &[\n{rows}];\n")).expect("write public_names.rs");
    std::fs::write(format!("{out_dir}/text_names.rs"), format!("pub static TEXT_NAMES: &[(&str, &str, u32)] = &[\n{text}];\n")).expect("write text_names.rs");
}

/// The source files of the PMWIN and PMGPI sub-dispatchers' arms. The
/// dispatch-ordinal and count tests read the same lists.
const PMWIN_SOURCES: &[&str] = &["src/loader/pm_win.rs", "src/loader/pm_winutil.rs"];
const PMGPI_SOURCES: &[&str] = &[
    "src/loader/pm_gpi.rs", "src/loader/pm_region.rs", "src/loader/pm_area.rs",
    "src/loader/pm_text.rs", "src/loader/pmspl.rs", "src/loader/pm_coords.rs",
    "src/loader/pm_psstate.rs",
    "src/loader/pm_attrs.rs",
    "src/loader/pm_palette.rs",
    "src/loader/pm_segment.rs",
    "src/loader/pm_drawctl.rs",
    "src/loader/pm_marker.rs",
    "src/loader/pm_setids.rs",
    "src/loader/pm_color.rs",
    "src/loader/pm_image.rs",
];

/// The ROM fonts of the cell sizes the screen's Unifont lacks (ADR-0012
/// addendum 2026-12-16): unscii-8's 8 × 8 entries (`HHHH:` and 16 hex
/// digits) and Terminus's 8 × 14 face (a BDF file whose glyphs all fill
/// the 8 × 14 box), as $OUT_DIR/font_rom.rs: `ROM_8X8` and `ROM_8X14`,
/// sorted `(codepoint, rows)` tables.
fn generate_rom_fonts() {
    let unscii = "vendor/unscii/unscii-8.hex";
    let terminus = "vendor/terminus/ter-u14n.bdf";
    println!("cargo:rerun-if-changed={unscii}");
    println!("cargo:rerun-if-changed={terminus}");
    let hex = std::fs::read_to_string(unscii).unwrap_or_else(|e| panic!("read {unscii}: {e}"));
    let mut eight: Vec<(u32, Vec<u8>)> = hex.lines().filter_map(|line| {
        let (cp, rows) = line.split_once(':')?;
        if rows.len() != 16 { return None; }
        Some((u32::from_str_radix(cp, 16).ok()?, hex_bytes(rows)?))
    }).collect();
    let bdf = std::fs::read_to_string(terminus).unwrap_or_else(|e| panic!("read {terminus}: {e}"));
    let mut fourteen: Vec<(u32, Vec<u8>)> = Vec::new();
    let (mut code, mut boxed, mut rows): (Option<u32>, bool, Option<Vec<u8>>) = (None, false, None);
    for line in bdf.lines() {
        if let Some(n) = line.strip_prefix("ENCODING ") { code = n.trim().parse().ok(); }
        else if line.starts_with("BBX ") { boxed = line == "BBX 8 14 0 -2"; }
        else if line == "BITMAP" { rows = Some(Vec::new()); }
        else if line == "ENDCHAR" {
            if let (Some(c), true, Some(r)) = (code, boxed, rows.take()) && r.len() == 14 { fourteen.push((c, r)); }
            code = None;
        } else if let Some(r) = rows.as_mut() {
            r.push(hex_bytes(line.trim()).and_then(|b| b.first().copied()).expect("a BDF row"));
        }
    }
    let mut out = String::new();
    for (name, table, height) in [("ROM_8X8", &mut eight, 8), ("ROM_8X14", &mut fourteen, 14)] {
        table.sort_by_key(|e| e.0);
        table.dedup_by_key(|e| e.0);
        assert!(table.len() > 256, "{name}: too few glyphs");
        out.push_str(&format!("pub static {name}: &[(u32, [u8; {height}])] = &[\n"));
        for (cp, rows) in table.iter() {
            out.push_str(&format!("    ({cp:#x}, {rows:?}),\n"));
        }
        out.push_str("];\n");
    }
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    std::fs::write(format!("{out_dir}/font_rom.rs"), out).expect("write font_rom.rs");
}

/// The bytes of an even-length hex string.
fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) { return None; }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// Emit $OUT_DIR/pm_dispatch_names.rs: `PMWIN_NAMES` and `PMGPI_NAMES`.
fn generate_pm_dispatch_names() {
    let mut out = String::new();
    for (table, sources) in [("PMWIN_NAMES", PMWIN_SOURCES), ("PMGPI_NAMES", PMGPI_SOURCES)] {
        let mut names: Vec<(String, u32)> = Vec::new();
        for path in sources {
            println!("cargo:rerun-if-changed={}", path);
            let src = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("read {path}: {e}"));
            names.extend(dispatched_names(&src));
        }
        names.sort();
        names.dedup();
        out.push_str(&format!("pub static {table}: &[(&str, u32)] = &[\n"));
        for (name, ord) in &names {
            out.push_str(&format!("    (\"{name}\", {ord}),\n"));
        }
        out.push_str("];\n");
    }
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    std::fs::write(format!("{out_dir}/pm_dispatch_names.rs"), out).expect("write pm_dispatch_names.rs");
}

/// The (name, ordinal) pairs of a sub-dispatcher's `N => {` arms whose next
/// line is a `// Name(` comment.
fn dispatched_names(src: &str) -> Vec<(String, u32)> {
    let lines: Vec<&str> = src.lines().map(str::trim).collect();
    let mut names = Vec::new();
    for pair in lines.windows(2) {
        let Some(ord) = pair[0].strip_suffix(" => {").and_then(|o| o.parse::<u32>().ok()) else { continue };
        let Some(rest) = pair[1].strip_prefix("// ") else { continue };
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if name.starts_with(|c: char| c.is_ascii_uppercase()) {
            names.push((name, ord));
        }
    }
    names
}

/// Parse vendor/unifont/unifont.hex and emit $OUT_DIR/font_unifont_sbcs.rs.
///
/// The Unifont hex format is `HHHH:XXXX…` where HHHH is the Unicode codepoint
/// in hex and XXXX… is either 32 hex chars (8×16 half-width glyph = 16 bytes)
/// or 64 hex chars (16×16 full-width glyph = 32 bytes).  Only half-width
/// entries are included in the generated table.
fn generate_unifont_sbcs() {
    let hex_path = "vendor/unifont/unifont.hex";
    println!("cargo:rerun-if-changed={}", hex_path);

    let content = std::fs::read_to_string(hex_path)
        .unwrap_or_default(); // tolerate absence during `cargo publish`

    let mut entries: Vec<(u32, [u8; 16])> = Vec::with_capacity(8192);

    for line in content.lines() {
        let Some((cp_str, data_str)) = line.split_once(':') else { continue };
        if data_str.len() != 32 { continue; } // skip 16×16 wide glyphs
        let Ok(cp) = u32::from_str_radix(cp_str, 16) else { continue };

        let bytes = data_str.as_bytes();
        let mut glyph = [0u8; 16];
        let mut ok = true;
        for (i, chunk) in bytes.chunks(2).enumerate() {
            let Ok(hi) = hex_nibble(chunk[0]) else { ok = false; break };
            let Ok(lo) = hex_nibble(chunk[1]) else { ok = false; break };
            glyph[i] = (hi << 4) | lo;
        }
        if ok {
            entries.push((cp, glyph));
        }
    }

    entries.sort_unstable_by_key(|&(cp, _)| cp);

    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");
    let out_path = format!("{}/font_unifont_sbcs.rs", out_dir);

    let mut s = String::with_capacity(entries.len() * 64);
    s.push_str("pub static UNIFONT_SBCS: &[(u32, [u8; 16])] = &[\n");
    for (cp, g) in &entries {
        s.push_str(&format!(
            "    (0x{:04X}, [{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}]),\n",
            cp,
            g[0],  g[1],  g[2],  g[3],
            g[4],  g[5],  g[6],  g[7],
            g[8],  g[9],  g[10], g[11],
            g[12], g[13], g[14], g[15],
        ));
    }
    s.push_str("];\n");

    std::fs::write(&out_path, s).expect("write font_unifont_sbcs.rs");
}

/// Parse vendor/unifont/unifont.hex and emit font_unifont_wide.bin + font_unifont_wide.rs.
///
/// Only 16×16 entries (64 hex chars of pixel data = 32 bytes) are included.
/// The binary layout per entry is: `[u8; 4]` codepoint (little-endian) + `[u8; 32]` glyph.
/// Entries are sorted by codepoint for O(log N) binary search at runtime.
fn generate_unifont_wide() {
    let hex_path = "vendor/unifont/unifont.hex";
    // rerun-if-changed already emitted by generate_unifont_sbcs for the same file.

    let content = std::fs::read_to_string(hex_path)
        .unwrap_or_default(); // tolerate absence during `cargo publish`

    let mut entries: Vec<(u32, [u8; 32])> = Vec::with_capacity(50_000);

    for line in content.lines() {
        let Some((cp_str, data_str)) = line.split_once(':') else { continue };
        if data_str.len() != 64 { continue; } // only 16×16 wide glyphs
        let Ok(cp) = u32::from_str_radix(cp_str, 16) else { continue };

        let bytes = data_str.as_bytes();
        let mut glyph = [0u8; 32];
        let mut ok = true;
        for (i, chunk) in bytes.chunks(2).enumerate() {
            let Ok(hi) = hex_nibble(chunk[0]) else { ok = false; break };
            let Ok(lo) = hex_nibble(chunk[1]) else { ok = false; break };
            glyph[i] = (hi << 4) | lo;
        }
        if ok {
            entries.push((cp, glyph));
        }
    }

    entries.sort_unstable_by_key(|&(cp, _)| cp);

    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR not set");

    // Write the binary blob: sorted (u32_le codepoint, [u8;32] glyph) pairs.
    const ENTRY_SIZE: usize = 36; // 4 + 32
    let mut bin: Vec<u8> = Vec::with_capacity(entries.len() * ENTRY_SIZE);
    for (cp, glyph) in &entries {
        bin.extend_from_slice(&cp.to_le_bytes());
        bin.extend_from_slice(glyph);
    }
    let bin_path = format!("{}/font_unifont_wide.bin", out_dir);
    std::fs::write(&bin_path, &bin).expect("write font_unifont_wide.bin");

    // Write the Rust wrapper that exposes get_glyph_dbcs().
    let rs = r#"// Auto-generated by build.rs — do not edit.
static WIDE_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/font_unifont_wide.bin"));

/// Look up a 16×16 Unifont glyph for a wide (DBCS) Unicode character.
///
/// Returns a 32-byte array: 16 rows × 2 bytes per row (left 8 pixels, right 8 pixels).
/// Returns `[0u8; 32]` (blank) if the codepoint is not present in the table.
pub fn get_glyph_dbcs(ch: char) -> [u8; 32] {
    const ENTRY_SIZE: usize = 36; // 4 bytes codepoint + 32 bytes glyph
    let target = ch as u32;
    let n = WIDE_BIN.len() / ENTRY_SIZE;
    let mut lo = 0usize;
    let mut hi = n;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let off = mid * ENTRY_SIZE;
        let cp = u32::from_le_bytes([
            WIDE_BIN[off],
            WIDE_BIN[off + 1],
            WIDE_BIN[off + 2],
            WIDE_BIN[off + 3],
        ]);
        match cp.cmp(&target) {
            std::cmp::Ordering::Equal => {
                let mut g = [0u8; 32];
                g.copy_from_slice(&WIDE_BIN[off + 4..off + 36]);
                return g;
            }
            std::cmp::Ordering::Less    => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
        }
    }
    [0u8; 32] // codepoint not found in Unifont wide table
}
"#;
    let rs_path = format!("{}/font_unifont_wide.rs", out_dir);
    std::fs::write(&rs_path, rs).expect("write font_unifont_wide.rs");
}

fn hex_nibble(b: u8) -> Result<u8, ()> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(()),
    }
}
