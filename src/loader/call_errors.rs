// SPDX-License-Identifier: GPL-3.0-or-later
//! What becomes of each error on the pages of the kernel's calls (ADR-0247),
//! of Warpine's own, of PM's (ADR-0249), of the text console's and of the
//! sockets' (ADR-0251), and of Unicode's:
//! `targets/call_errors.toml` read; and what the C library's functions do
//! when they fail (ADR-0248), `targets/libc_errors.toml` in the same form. Debug builds hold the calls' answers to
//! it (`table_checks.rs`), `gen_compat` makes the manual's lists from it and
//! the integration test compares it with what the samples (`kernel_errors`,
//! `pm_errors`, `console_errors`, `socket_errors`, `libc_errors`) show: each
//! includes this file.
#![allow(dead_code, reason = "each of the programs that include it uses its part")]

use std::collections::BTreeMap;

/// The file.
pub const LIST: &str = "targets/call_errors.toml";
/// The C library's.
pub const LIBRARY_LIST: &str = "targets/libc_errors.toml";
/// The key that names the call whose errors a call has too.
const LIKE: &str = "like";

/// The key that says whose errors a call may leave besides its own.
const ANY: &str = "any";

/// The key that says what a function of the C library returns when it fails.
const FAILS: &str = "fails";
/// Its value for one that cannot.
pub const NEVER_FAILS: &str = "never";

/// Whose a call is. The list has the calls of each kind after the table of
/// what holds for every one of them ([`Kind::every`]); the kernel's come
/// first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Kernel,
    /// PM's: their errors are those `WinGetLastError` gives.
    Pm,
    /// GPI's, which have every PM call's errors too.
    Gpi,
    /// VIOCALLS, KBDCALLS and MOUCALLS.
    Console,
    /// A 32-bit program's socket calls: their errors are those `sock_errno`
    /// and `h_errno` give, or the `EAI_*` they answer.
    Sockets,
    /// A WE program's (TCPIP64), in POSIX's names.
    WeSockets,
    /// UCONV's and LIBUNI's (Universal Language Support), in `ULS_*`.
    Uls,
    /// The C library's functions: their errors are `errno`'s.
    Library,
}

impl Kind {
    pub const ALL: [Kind; 8] = [Kind::Kernel, Kind::Pm, Kind::Gpi, Kind::Console, Kind::Sockets, Kind::WeSockets, Kind::Uls, Kind::Library];

    /// The table whose errors are every such call's.
    pub fn every(self) -> &'static str {
        match self {
            Kind::Kernel => "every call",
            Kind::Pm => "every PM call",
            Kind::Gpi => "every GPI call",
            Kind::Console => "every console call",
            Kind::Sockets => "every socket call",
            Kind::WeSockets => "every WE socket call",
            Kind::Uls => "every ULS call",
            Kind::Library => "every C library function",
        }
    }
}

/// What becomes of an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The call gives it, as its page lists it.
    Answers,
    /// The call gives it, and its page does not list it.
    Own,
    /// It cannot happen.
    Never,
    /// Its page names no case, and the call does not give it.
    Unsaid,
}

impl Fate {
    const ALL: [(Fate, &str); 4] = [(Fate::Answers, "answers"), (Fate::Own, "own"), (Fate::Never, "never"), (Fate::Unsaid, "unsaid")];
    /// Whether the call gives the error.
    pub fn is_given(self) -> bool { matches!(self, Fate::Answers | Fate::Own) }
}

/// A line of a call's table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub fate: Fate,
    /// The unit test that shows it, for one no program can provoke.
    pub test: Option<&'a str>,
    /// When, or why not.
    pub text: &'a str,
}

/// A call's table.
#[derive(Debug, Default, PartialEq)]
pub struct Call<'a> {
    /// The call whose errors are this one's too.
    pub like: Option<&'a str>,
    /// Whose errors, any of them, it may leave too: a window's it calls.
    pub any: Option<&'a str>,
    /// What it returns when it fails (the C library's).
    pub fails: Option<&'a str>,
    pub kind: Kind,
    pub errors: BTreeMap<&'a str, Entry<'a>>,
}

impl Call<'_> {
    /// Whether it is a call of PM's that answers its error (the spooler's
    /// queries), instead of leaving it for `WinGetLastError`.
    pub fn answers_codes(&self) -> bool { self.kind == Kind::Pm && self.errors.keys().any(|e| !e.starts_with("PMERR_") && !e.starts_with(DDF_ERROR)) }
}

/// The tables, by their calls.
#[derive(Debug, Default)]
pub struct CallErrors<'a> { pub calls: BTreeMap<&'a str, Call<'a>> }

impl<'a> CallErrors<'a> {
    /// The list `text` holds. An error names its line.
    pub fn parse(text: &'a str) -> Result<Self, String> { Self::parse_named(LIST, text) }

    /// The C library's list.
    pub fn parse_library(text: &'a str) -> Result<Self, String> {
        let list = Self::parse_named(LIBRARY_LIST, text)?;
        for (name, call) in list.calls.iter().filter(|(n, _)| !is_for_all(n)) {
            let wrong = match call.fails {
                None => "does not say what it returns when it fails",
                Some(NEVER_FAILS) if call.like.is_some() || !call.errors.is_empty() => "has errors, and never fails",
                Some(_) => continue,
            };
            return Err(format!("{LIBRARY_LIST}: [{name}] {wrong}"));
        }
        Ok(list)
    }

    /// The list `text`, which the file `list` holds.
    fn parse_named(list: &str, text: &'a str) -> Result<Self, String> {
        let mut calls: BTreeMap<&str, Call> = BTreeMap::new();
        // The calls the table is for.
        let mut current: Vec<&str> = Vec::new();
        let mut kind = Kind::default();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            let bad = |what: &str| format!("{list}:{}: {what}: {line}", n + 1);
            if line.is_empty() || line.starts_with('#') { continue; }
            if let Some(name) = line.strip_prefix('[') {
                let name = name.strip_suffix(']').ok_or_else(|| bad("no closing bracket"))?;
                if let Some(begun) = Kind::ALL.into_iter().find(|k| k.every() == name) { kind = begun; }
                current = name.split(", ").collect();
                for &name in &current {
                    if calls.insert(name, Call { kind, ..Call::default() }).is_some() { return Err(bad("a call twice")); }
                }
                continue;
            }
            if current.is_empty() { return Err(bad("before the first call")); }
            let (name, value) = line.split_once(" = ").ok_or_else(|| bad("not ERROR = \"fate: text\""))?;
            let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).ok_or_else(|| bad("a value not in quotes"))?;
            if name == LIKE || name == ANY || name == FAILS {
                for call in &current {
                    let Some(call) = calls.get_mut(call) else { continue };
                    let of = match name { LIKE => &mut call.like, ANY => &mut call.any, _ => &mut call.fails };
                    if of.replace(value).is_some() { return Err(bad("twice")); }
                }
                continue;
            }
            let (fate, text) = value.split_once(": ").filter(|(_, t)| !t.trim().is_empty()).ok_or_else(|| bad("no text"))?;
            let (word, test) = match fate.split_once(" (") {
                Some((word, test)) => (word, Some(test.strip_suffix(')').ok_or_else(|| bad("no closing parenthesis"))?)),
                None => (fate, None),
            };
            let fate = Fate::ALL.iter().find(|(_, w)| *w == word).ok_or_else(|| bad("no such fate"))?.0;
            if test.is_some() && !fate.is_given() { return Err(bad("a test of what does not happen")); }
            for call in &current {
                let twice = calls.get_mut(call).and_then(|c| c.errors.insert(name, Entry { fate, test, text })).is_some();
                if twice { return Err(bad("an error twice")); }
            }
        }
        for (name, call) in &calls {
            let Some(like) = call.like else { continue };
            if calls.get(like).is_none_or(|c| c.like.is_some()) || is_for_all(like) {
                return Err(format!("{list}: [{name}] is like {like}, which has no table of its own"));
            }
        }
        Ok(CallErrors { calls })
    }

    /// What the list says of `error` for `call`: the call's own line, that
    /// of the one it is like, or that of every call of its kind.
    pub fn entry(&self, call: &str, error: &str) -> Option<Entry<'a>> {
        let own = self.calls.get(call)?;
        let like = own.like.and_then(|l| self.calls.get(l));
        let every = self.calls.get(own.kind.every());
        let pms = self.calls.get(Kind::Pm.every()).filter(|_| own.kind == Kind::Gpi);
        [Some(own), like, every, pms].into_iter().flatten().find_map(|c| c.errors.get(error)).copied()
    }
}

/// Where the network's errors begin (`NERR_BASE`).
const NERR_BASE: u32 = 2100;

/// Whether the table `name` is one for all calls, instead of a call's.
pub fn is_for_all(name: &str) -> bool { Kind::ALL.iter().any(|k| k.every() == name) }

/// Where the sockets' errors begin (`SOCBASEERR`). Their numbers are given
/// without it here, as Warpine keeps them.
const SOCKET_BASE: &str = "(SOCBASEERR+";

/// What the errors of the `Ddf…` calls begin with.
const DDF_ERROR: &str = "HMERR_DDF_";

/// Whether a header's `name` is an error's. (Of the help manager's those of
/// the `Ddf…` calls: the others are what its messages answer, and share
/// PM's numbers.)
fn is_error(name: &str) -> bool {
    ["ERROR_", "PMERR_", DDF_ERROR, "NERR_", "SOCE", "EAI_", "ULS_"].iter().any(|p| name.starts_with(p))
        || ["HOST_NOT_FOUND", "TRY_AGAIN", "NO_RECOVERY", "NO_DATA"].contains(&name)
        || (name.starts_with('E') && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()))
}

/// The names and numbers of the errors (`ERROR_*`, `PMERR_*`, `NERR_*`,
/// `ULS_*`; of sockets `SOCE*`, `E*`, `EAI_*` and `h_errno`'s) in a header of the SDK.
pub fn numbers(header: &str) -> BTreeMap<&str, u32> {
    header.lines().filter_map(|line| {
        let mut words = line.strip_prefix("#define ")?.split_whitespace();
        let name = words.next().filter(|n| is_error(n))?;
        let number = words.next()?;
        // The network's are offsets: (NERR_BASE + 23).
        if number == "(NERR_BASE" { return Some((name, NERR_BASE + words.nth(1)?.strip_suffix(')')?.parse::<u32>().ok()?)); }
        if let Some(n) = number.strip_prefix(SOCKET_BASE) { return Some((name, n.strip_suffix(')')?.parse().ok()?)); }
        Some((name, number.strip_prefix("0x").map_or_else(|| number.parse(), |hex| u32::from_str_radix(hex, 16)).ok()?))
    }).collect()
}
