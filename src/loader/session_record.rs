// SPDX-License-Identifier: GPL-3.0-or-later
//! The session-restore record (ADR-0199): one program to start again in the
//! next session, as `KEY=value` lines in the user profile. Pure and
//! bounded, so the fuzz target `pm_records` includes it by `#[path]`;
//! `apps/wpshell/session.c` reads the same lines with the same checks.

/// The user profile's application of the records and the setting.
pub const SESSION_APP: &[u8] = b"WrpWPS:Session";
/// Set to `1` by the Shell's Shut down while programs are asked to close.
pub const RECORDING_KEY: &[u8] = b"Recording";
/// Records are keyed `P<n>`, at most this many (Warpine's own bound).
pub const MAX_SESSION_ENTRIES: usize = 32;
/// The longest program path, argument string and directory kept.
pub const MAX_PROGRAM: usize = 260;
pub const MAX_PARAMS: usize = 1024;
pub const MAX_DIR: usize = 260;
/// The largest record (its lines and their names).
pub const MAX_RECORD: usize = MAX_PROGRAM + MAX_PARAMS + MAX_DIR + 128;
/// Coordinates beyond this are refused (`MAX_WINDOW_COORD`'s bound; a test
/// holds them equal, as this file stands alone for the fuzz target).
pub const MAX_COORD: i32 = 1 << 20;

/// One program to start again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    /// Its OS/2 path, on a drive (`C:\APPS\EDIT.EXE`).
    pub program: String,
    /// Its arguments as one string.
    pub params: String,
    /// Its current directory (`C:\WORK`).
    pub dir: String,
    /// Its first frame's normal place (PM coordinates) and state: 0
    /// normal, 1 minimized, 2 maximized.
    pub x: i32,
    pub y: i32,
    pub cx: i32,
    pub cy: i32,
    pub state: u32,
}

/// The folder of installed packages, whose `.WAP` files a record may name
/// (ADR-0199 addendum).
pub const APPS_FOLDER: &str = "C:\\WARPINE\\APPS\\";

/// Whether `path` may be recorded and started again: an absolute OS/2 path
/// on a drive (`X:\…`) in its plain form ([`canonical`]), an `.EXE` (one in
/// a package too, through its `.WAP`) or an installed package's `.WAP`
/// (`C:\WARPINE\APPS\X.WAP`), not in the Shell's own folder, and no
/// character that could split the record.
pub fn allowed_program(path: &str) -> bool {
    let upper = path.to_ascii_uppercase();
    let package = upper.strip_prefix(APPS_FOLDER).is_some_and(|name| name.ends_with(".WAP") && !name.contains('\\'));
    path.len() > 3 && path.len() <= MAX_PROGRAM && canonical(path)
        && (upper.ends_with(".EXE") || package)
        && !upper.starts_with("C:\\WARPINE\\SHELL\\")
        && one_line(path)
}

/// Whether `path` is `X:\` followed by parts joined by single backslashes,
/// none empty, `.` or `..`, and no `/`: the one spelling of its file, so a
/// check on its folder (the Shell's) cannot be passed by another spelling
/// the drives would accept (`C:\WARPINE/SHELL`, `C:\WARPINE\.\SHELL`,
/// `C:\A\..\WARPINE\SHELL`, doubled backslashes; round six's final
/// review).
fn canonical(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\' && !path.contains('/')
        && (b.len() == 3 || path[3..].split('\\').all(|p| !p.is_empty() && p != "." && p != ".."))
}

/// Whether `s` holds no line break or other control character.
fn one_line(s: &str) -> bool {
    !s.chars().any(|c| c.is_control())
}

/// A directory to start in: empty, or absolute on a drive (`X:\…`).
fn allowed_dir(d: &str) -> bool {
    let b = d.as_bytes();
    d.is_empty() || (b.len() >= 3 && b.len() <= MAX_DIR && canonical(d) && one_line(d))
}

/// The record of `e`: `KEY=value` lines; `None` for an entry that may not be
/// recorded (`allowed_program`, a field too long or holding a line break).
pub fn encode(e: &SessionEntry) -> Option<Vec<u8>> {
    if !valid(e) { return None; }
    let text = format!("PROGRAM={}\nPARAMETERS={}\nSTARTUPDIR={}\nPOS={},{},{},{},{}\n",
                       e.program, e.params, e.dir, e.x, e.y, e.cx, e.cy, e.state);
    Some(text.into_bytes())
}

fn valid(e: &SessionEntry) -> bool {
    let coord = |v: i32| v.unsigned_abs() <= MAX_COORD as u32;
    allowed_program(&e.program) && e.params.len() <= MAX_PARAMS && one_line(&e.params) && allowed_dir(&e.dir)
        && coord(e.x) && coord(e.y) && coord(e.cx) && coord(e.cy) && e.cx >= 0 && e.cy >= 0 && e.state <= 2
}

/// A record read back, checked as [`encode`] checks it; `None` for junk.
pub fn decode(bytes: &[u8]) -> Option<SessionEntry> {
    if bytes.len() > MAX_RECORD { return None; }
    // A profile string may end with its NUL.
    let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
    let text = std::str::from_utf8(bytes).ok()?;
    let (mut program, mut params, mut dir, mut pos) = (None, None, None, None);
    for line in text.split('\n').filter(|l| !l.is_empty()) {
        let (k, v) = line.split_once('=')?;
        let slot = match k {
            "PROGRAM" => &mut program,
            "PARAMETERS" => &mut params,
            "STARTUPDIR" => &mut dir,
            "POS" => &mut pos,
            _ => return None,
        };
        if slot.replace(v).is_some() { return None; }
    }
    let nums: Vec<i32> = pos?.split(',').map(|n| n.parse::<i32>().ok()).collect::<Option<_>>()?;
    let [x, y, cx, cy, state] = nums.as_slice() else { return None };
    let e = SessionEntry {
        program: program?.to_string(), params: params.unwrap_or("").to_string(), dir: dir.unwrap_or("").to_string(),
        x: *x, y: *y, cx: *cx, cy: *cy, state: u32::try_from(*state).ok()?,
    };
    valid(&e).then_some(e)
}

/// The key of record `n`.
pub fn record_key(n: usize) -> Vec<u8> {
    format!("P{n}").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> SessionEntry {
        SessionEntry { program: "C:\\APPS\\EDIT.EXE".into(), params: "notes.txt".into(), dir: "C:\\WORK".into(),
                       x: 40, y: 50, cx: 400, cy: 300, state: 0 }
    }

    #[test]
    fn the_coordinate_bound_is_pms() {
        assert_eq!(MAX_COORD, crate::loader::constants::MAX_WINDOW_COORD);
    }

    #[test]
    fn a_record_round_trips() {
        let e = entry();
        let r = encode(&e).unwrap();
        assert_eq!(decode(&r), Some(e.clone()));
        let mut with_nul = r.clone();
        with_nul.push(0);
        assert_eq!(decode(&with_nul), Some(e), "as a profile string");
    }

    #[test]
    fn programs_off_the_drives_or_the_shells_are_refused() {
        for p in ["/usr/bin/x.exe", "C:APP.EXE", "C:\\WARPINE\\SHELL\\WPSHELL.EXE", "c:\\warpine\\shell\\wpshell.exe",
                  "C:\\A\\..\\B.EXE", "C:\\NOTES.TXT", "C:\\A\nPOS=1.EXE"] {
            assert!(!allowed_program(p), "{p}");
            assert!(encode(&SessionEntry { program: p.into(), ..entry() }).is_none(), "{p}");
        }
        assert!(allowed_program("D:\\TOOLS\\VIEW.EXE"));
        // A package installed in C:\WARPINE\APPS, and a program in one
        // (ADR-0199 addendum); a .WAP elsewhere is not.
        for p in ["C:\\WARPINE\\APPS\\EDIT.WAP", "c:\\warpine\\apps\\edit.wap", "C:\\WARPINE\\APPS\\EDIT.WAP\\BIN\\TOOL.EXE"] {
            assert!(allowed_program(p), "{p}");
        }
        for p in ["C:\\TOOLS\\EDIT.WAP", "C:\\WARPINE\\APPS\\SUB\\EDIT.WAP", "C:\\WARPINE\\APPS\\.WAP\\..\\X.WAP"] {
            assert!(!allowed_program(p), "{p}");
        }
        // Other spellings of the Shell's folder the drives would accept
        // (round six's final review), and of any path: only the plain one.
        for p in ["C:\\WARPINE/SHELL/WPSHELL.EXE", "C:\\WARPINE\\.\\SHELL\\WPSHELL.EXE", "C:\\WARPINE\\\\SHELL\\WPSHELL.EXE",
                  "C:\\A/../WARPINE\\SHELL\\X.EXE", "C:\\TOOLS\\.\\VIEW.EXE", "C:\\TOOLS\\\\VIEW.EXE", "C:\\TOOLS\\..\\VIEW.EXE"] {
            assert!(!allowed_program(p), "{p}");
        }
        for d in ["C:\\", "C:\\WORK", "D:\\A\\B"] {
            assert!(encode(&SessionEntry { dir: d.into(), ..entry() }).is_some(), "{d}");
        }
        for d in ["C:\\WORK\\", "C:\\A/B", "C:\\A\\.\\B", "C:\\A\\..", "C:WORK"] {
            assert!(encode(&SessionEntry { dir: d.into(), ..entry() }).is_none(), "{d}");
        }
    }

    #[test]
    fn junk_records_are_refused() {
        let good = String::from_utf8(encode(&entry()).unwrap()).unwrap();
        for bad in [
            good.replace("POS=40,50,400,300,0", "POS=40,50,400,300"),
            good.replace("POS=40,50,400,300,0", "POS=40,50,-4,300,0"),
            good.replace("POS=40,50,400,300,0", "POS=99999999999,50,400,300,0"),
            good.replace("POS=40,50,400,300,0", "POS=2000000,50,400,300,0"),
            good.replace("POS=40,50,400,300,0", "POS=40,50,400,300,7"),
            good.replace("PROGRAM=C:\\APPS\\EDIT.EXE", "PROGRAM=C:\\WARPINE\\SHELL\\X.EXE"),
            good.replace("STARTUPDIR=C:\\WORK", "STARTUPDIR=/tmp"),
            good.clone() + "PROGRAM=C:\\B.EXE\n",
            good.clone() + "OTHER=1\n",
            "no equals sign".into(),
            String::new(),
        ] {
            assert!(decode(bad.as_bytes()).is_none(), "{bad:?}");
        }
        assert!(decode(&[0xFF, 0xFE]).is_none(), "not UTF-8");
        assert!(decode(&vec![b'A'; MAX_RECORD + 1]).is_none(), "too long");
        assert!(encode(&SessionEntry { params: "a\nb".into(), ..entry() }).is_none());
        assert!(encode(&SessionEntry { params: "x".repeat(MAX_PARAMS + 1), ..entry() }).is_none());
    }
}
