// SPDX-License-Identifier: GPL-3.0-or-later

//! The package starter's packets (ADR-0200), pure: a relay's request read
//! packet by packet, strictly, and the answers. Shared with the fuzz
//! target `package_starter` via `#[path]`, so it uses nothing of the crate.
//!
//! A request is, one packet each, in any order up to the last:
//! - `A` + bytes: an argument (the first one the package's host path);
//! - `E` + `NAME=value`: a variable, its name one of those allowed;
//! - `F` + target (u32, little-endian), with a descriptor: an inherited
//!   descriptor and the number it has;
//! - `P`, with a descriptor: the package file, opened by the relay;
//! - `G` + process group (i32): the last packet.
//!
//! Then the helper answers `S` + the started process's PID (u32), or `N` +
//! why not; the relay may send `K` + signal (i32) + value (i64) to pass on;
//! at the end the helper sends `X` + the wait status (i32). A relay that
//! opens with `H` only holds the helper alive while its connection lasts.
//!
//! `I` + a package's ID or nothing, with a descriptor, is a request of its
//! own: the input methods' launcher (ADR-0215), the descriptor its link to
//! the desktop server. The answer is `S` or `N`. `T` + the session's thread
//! directory, with a descriptor, is the same for the process keeper
//! (ADR-0231), and `V`, with a descriptor, for a graphics process
//! (ADR-0217). `D` + an environment block starts the desktop server, and `B`
//! alone the message bus with its launcher; neither takes a descriptor.

/// The most arguments, variables and descriptors of one request.
pub const MAX_ARGS: usize = 64;
pub const MAX_VARS: usize = 64;
pub const MAX_FDS: usize = 64;
/// The most bytes of one request's packets together.
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Descriptor numbers a request may place: below this.
pub const MAX_TARGET_FD: u32 = 1024;

pub const ARG: u8 = b'A';
pub const VAR: u8 = b'E';
pub const FD: u8 = b'F';
pub const PACKAGE: u8 = b'P';
pub const GO: u8 = b'G';
pub const HOLD: u8 = b'H';
/// The holder ends (`Q`): the helper answers `Q` once it has let go,
/// having removed its socket and lock when nothing else is held or
/// running, so the session's directories go with their last process.
pub const RELEASE: u8 = b'Q';
pub const STARTED: u8 = b'S';
pub const REFUSED: u8 = b'N';
pub const SIGNAL: u8 = b'K';
pub const EXITED: u8 = b'X';
pub const INPUT: u8 = b'I';
pub const KEEPER: u8 = b'T';
pub const GRAPHICS: u8 = b'V';
pub const DESKTOP: u8 = b'D';
pub const BUS: u8 = b'B';
/// A request from inside a package's namespaces (ADR-0200 addendum
/// 2026-12-25), brought by the package's anchor: the descriptor is the
/// relay's connection, the body the restrictions the package passes on, an
/// environment block (`NAME=value`, NUL-separated).
pub const FOR_PACKAGE: u8 = b'U';
/// On a package's link to its anchor, with a descriptor: another process of
/// the package has the other end of it as its link (`L`), or a relay as its
/// connection to the helper (`R`).
pub const LINK: u8 = b'L';
pub const RELAY: u8 = b'R';
/// The longest package ID (`wap::manifest::MAX_ID`).
const MAX_ID: usize = 64;

/// A whole request, read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub args: Vec<Vec<u8>>,
    pub vars: Vec<(String, Vec<u8>)>,
    /// The targets of the descriptors, in the order they came.
    pub fds: Vec<u32>,
    pub process_group: i32,
}

/// What a packet was.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Read; more to come. `Some(target)` when it was a descriptor's
    /// packet (`u32::MAX` for the package's), whose descriptor the caller
    /// keeps in that order.
    More(Option<u32>),
    /// The last packet: the request.
    Done(Request),
}

/// Whether `name` (an argument, as given) names a package by its name.
pub fn is_package_path(name: &[u8]) -> bool {
    name.len() > 4 && name.first() == Some(&b'/') && name[name.len() - 4..].eq_ignore_ascii_case(b".wap")
        && !name.contains(&0)
}

/// A request being read.
pub struct Reader<'a> {
    allowed: &'a [&'a str],
    request: Request,
    package: bool,
    bytes: usize,
}

impl<'a> Reader<'a> {
    /// A reader taking only the variables named in `allowed`.
    pub fn new(allowed: &'a [&'a str]) -> Self {
        Reader { allowed, request: Request::default(), package: false, bytes: 0 }
    }

    /// Read `packet`, which carried a descriptor when `with_fd`. An error
    /// ends the request: the connection is closed.
    pub fn push(&mut self, packet: &[u8], with_fd: bool) -> Result<Step, &'static str> {
        self.bytes = self.bytes.checked_add(packet.len()).filter(|&n| n <= MAX_REQUEST_BYTES)
            .ok_or("the request is too large")?;
        let (&kind, body) = packet.split_first().ok_or("an empty packet")?;
        let takes_fd = kind == FD || kind == PACKAGE;
        if with_fd != takes_fd { return Err("a descriptor where none belongs, or none where one does"); }
        match kind {
            ARG => {
                if self.request.args.len() >= MAX_ARGS { return Err("too many arguments"); }
                if body.contains(&0) { return Err("a NUL in an argument"); }
                if self.request.args.is_empty() && !is_package_path(body) { return Err("not a package's path"); }
                self.request.args.push(body.to_vec());
                Ok(Step::More(None))
            }
            VAR => {
                if self.request.vars.len() >= MAX_VARS { return Err("too many variables"); }
                let eq = body.iter().position(|&b| b == b'=').ok_or("a variable without '='")?;
                let name = std::str::from_utf8(&body[..eq]).map_err(|_| "a variable's name is not text")?;
                if !self.allowed.contains(&name) { return Err("a variable not passed on"); }
                if self.request.vars.iter().any(|(n, _)| n == name) { return Err("a variable twice"); }
                if body[eq + 1..].contains(&0) { return Err("a NUL in a variable"); }
                self.request.vars.push((name.to_string(), body[eq + 1..].to_vec()));
                Ok(Step::More(None))
            }
            FD => {
                if self.request.fds.len() >= MAX_FDS { return Err("too many descriptors"); }
                let target = u32::from_le_bytes(body.try_into().map_err(|_| "a descriptor's number is four bytes")?);
                if target >= MAX_TARGET_FD { return Err("a descriptor's number is too high"); }
                if self.request.fds.contains(&target) { return Err("a descriptor's number twice"); }
                self.request.fds.push(target);
                Ok(Step::More(Some(target)))
            }
            PACKAGE => {
                if self.package || !body.is_empty() { return Err("the package's descriptor twice"); }
                self.package = true;
                Ok(Step::More(Some(u32::MAX)))
            }
            GO => {
                let group = i32::from_le_bytes(body.try_into().map_err(|_| "a process group is four bytes")?);
                if self.request.args.is_empty() || !self.package { return Err("no package"); }
                self.request.process_group = group;
                Ok(Step::Done(std::mem::take(&mut self.request)))
            }
            _ => Err("not a request's packet"),
        }
    }
}

/// The engine's ID an [`INPUT`] packet names, empty for the user's choice;
/// `None` for one that is none.
pub fn input_engine(packet: &[u8]) -> Option<&str> {
    let (&kind, id) = packet.split_first()?;
    let sound = kind == INPUT && id.len() <= MAX_ID && id.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && !id.starts_with(b"-");
    std::str::from_utf8(id).ok().filter(|_| sound)
}

/// The variables of an environment block (`NAME=value`, each ended by a
/// NUL): each name one of `allowed` and named once; `None` for any other.
pub fn block<'a>(body: &'a [u8], allowed: &[&str]) -> Option<Vec<(&'a str, &'a [u8])>> {
    if body.is_empty() { return Some(Vec::new()); }
    let mut vars: Vec<(&str, &[u8])> = Vec::new();
    for entry in body.strip_suffix(&[0])?.split(|&b| b == 0) {
        let eq = entry.iter().position(|&b| b == b'=')?;
        let name = std::str::from_utf8(&entry[..eq]).ok()?;
        if !allowed.contains(&name) || vars.iter().any(|(n, _)| *n == name) { return None; }
        vars.push((name, &entry[eq + 1..]));
    }
    Some(vars)
}

/// `kind` + `body`.
pub fn packet(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(1 + body.len());
    p.push(kind);
    p.extend_from_slice(body);
    p
}

/// An answer, read: `STARTED` and `EXITED` with their number, `REFUSED`
/// with 0. `None` for anything else.
pub fn answer(packet: &[u8]) -> Option<(u8, i64)> {
    let (&kind, body) = packet.split_first()?;
    match kind {
        STARTED => Some((kind, i64::from(u32::from_le_bytes(body.try_into().ok()?)))),
        // The wait status, and the whole code when the package reported one.
        EXITED if matches!(body.len(), 4 | 12) => Some((kind, i64::from(i32::from_le_bytes(body[..4].try_into().ok()?)))),
        REFUSED => Some((kind, 0)),
        _ => None,
    }
}

/// How the package's program ended, when it reported it (eight bytes after
/// `EXITED`'s wait status): `exit_report.rs` reads them.
pub fn end(packet: &[u8]) -> Option<[u8; 8]> {
    let (&kind, body) = packet.split_first()?;
    if kind != EXITED || body.len() != 12 { return None; }
    body[4..].try_into().ok()
}

/// A forwarded signal, read: its number and value.
pub fn signal(packet: &[u8]) -> Option<(i32, i64)> {
    let (&kind, body) = packet.split_first()?;
    if kind != SIGNAL || body.len() != 12 { return None; }
    Some((i32::from_le_bytes(body[..4].try_into().ok()?), i64::from_le_bytes(body[4..].try_into().ok()?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOWED: &[&str] = &["WARPINE_PID"];

    fn full() -> Vec<(Vec<u8>, bool)> {
        vec![
            (packet(ARG, b"/home/u/APP.WAP"), false),
            (packet(ARG, b"exit 7"), false),
            (packet(VAR, b"WARPINE_PID=12"), false),
            (packet(FD, &1u32.to_le_bytes()), true),
            (packet(PACKAGE, b""), true),
            (packet(GO, &5i32.to_le_bytes()), false),
        ]
    }

    #[test]
    fn a_whole_request_reads_back() {
        let mut r = Reader::new(ALLOWED);
        let mut steps = full().into_iter().map(|(p, fd)| r.push(&p, fd).unwrap()).collect::<Vec<_>>();
        let Some(Step::Done(req)) = steps.pop() else { panic!("not done") };
        assert_eq!(steps[3], Step::More(Some(1)));
        assert_eq!(steps[4], Step::More(Some(u32::MAX)));
        assert_eq!(req.args, [b"/home/u/APP.WAP".to_vec(), b"exit 7".to_vec()]);
        assert_eq!(req.vars, [("WARPINE_PID".to_string(), b"12".to_vec())]);
        assert_eq!((req.fds, req.process_group), (vec![1], 5));
    }

    #[test]
    fn requests_out_of_bounds_are_refused() {
        let refused = |packets: &[(Vec<u8>, bool)]| {
            let mut r = Reader::new(ALLOWED);
            packets.iter().any(|(p, fd)| r.push(p, *fd).is_err())
        };
        // Not a package, a relative path, a setting not passed on.
        assert!(refused(&[(packet(ARG, b"/bin/sh"), false)]));
        assert!(refused(&[(packet(ARG, b"APP.WAP"), false)]));
        assert!(refused(&[(packet(ARG, b"/a/B.WAP"), false), (packet(VAR, b"WARPINE_SANDBOX=off"), false)]));
        assert!(refused(&[(packet(VAR, b"WARPINE_PID=1"), false), (packet(VAR, b"WARPINE_PID=2"), false)]));
        // Descriptors: missing, extra, too high, twice.
        assert!(refused(&[(packet(FD, &1u32.to_le_bytes()), false)]));
        assert!(refused(&[(packet(ARG, b"/a/B.WAP"), true)]));
        assert!(refused(&[(packet(FD, &MAX_TARGET_FD.to_le_bytes()), true)]));
        assert!(refused(&[(packet(FD, &3u32.to_le_bytes()), true), (packet(FD, &3u32.to_le_bytes()), true)]));
        // Go without a package's descriptor; an unknown packet.
        assert!(refused(&[(packet(ARG, b"/a/B.WAP"), false), (packet(GO, &0i32.to_le_bytes()), false)]));
        assert!(refused(&[(packet(b'Z', b""), false)]));
        assert!(refused(&[(Vec::new(), false)]));
        // Too many arguments.
        let mut many = vec![(packet(ARG, b"/a/B.WAP"), false)];
        many.extend((0..MAX_ARGS).map(|_| (packet(ARG, b"x"), false)));
        assert!(refused(&many));
    }

    #[test]
    fn a_block_has_only_the_allowed_names_each_once() {
        const NAMES: &[&str] = &["A", "B"];
        assert_eq!(block(b"", NAMES), Some(Vec::new()));
        assert_eq!(block(b"A=1\0B=x=y\0", NAMES), Some(vec![("A", &b"1"[..]), ("B", &b"x=y"[..])]));
        for bad in [&b"A=1"[..], b"\0", b"A\0", b"C=1\0", b"A=1\0A=2\0", b"A=1\0\0", b"=1\0"] {
            assert_eq!(block(bad, NAMES), None, "{bad:?}");
        }
    }

    #[test]
    fn answers_and_signals_read_back() {
        assert_eq!(answer(&packet(STARTED, &42u32.to_le_bytes())), Some((STARTED, 42)));
        assert_eq!(answer(&packet(EXITED, &(-1i32).to_le_bytes())), Some((EXITED, -1)));
        let mut both = 0x2F00i32.to_le_bytes().to_vec();
        both.extend_from_slice(b"code how");
        assert_eq!(answer(&packet(EXITED, &both)), Some((EXITED, 0x2F00)));
        assert_eq!(end(&packet(EXITED, &both)), Some(*b"code how"), "the whole code");
        assert_eq!(end(&packet(EXITED, &0i32.to_le_bytes())), None, "none reported");
        assert_eq!(answer(&packet(EXITED, &[0; 6])), None, "neither length");
        assert_eq!(answer(&packet(REFUSED, b"why")), Some((REFUSED, 0)));
        assert_eq!(answer(&packet(STARTED, b"x")), None);
        let mut body = 15i32.to_le_bytes().to_vec();
        body.extend_from_slice(&7i64.to_le_bytes());
        assert_eq!(signal(&packet(SIGNAL, &body)), Some((15, 7)));
        assert_eq!(signal(&packet(SIGNAL, b"short")), None);
    }

    #[test]
    fn an_input_launchers_request_names_an_id_or_nothing() {
        let of = |id: &[u8]| input_engine(&packet(INPUT, id)).map(String::from);
        assert_eq!((of(b""), of(b"org.example.a-b")), (Some(String::new()), Some("org.example.a-b".into())));
        for bad in [&b"/etc/x.dll"[..], b"--sandbox", b"a b", b"a\0b", b"\xFF", &[b'a'; 65]] { assert_eq!(of(bad), None); }
        assert_eq!((input_engine(b""), input_engine(b"Horg")), (None, None));
    }
}
