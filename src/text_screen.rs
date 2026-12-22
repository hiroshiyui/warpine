// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a text program (one that uses VIO, KBD and MOU, or only its
//! standard streams) opens a window on the PM desktop or runs on its
//! standard input and output, without a screen (ADR-0221).
//!
//! A window is the default. A program runs on its streams when:
//! - the user asks for it ([`HEADLESS_ENV`]), which wins over the rest;
//! - its parent gave it streams ([`streams_for`]): a child of `DosExecPgm`
//!   or CMD.EXE, whose output its parent shows, and what has no screen at
//!   all, a detached program or a service (the bus's, the session's);
//! - its standard output is a pipe or a regular file, unless the launcher
//!   asked for a window ([`VIO_ENV`]; [`window_for`]).

use std::process::Command;

/// Set by the user: text programs run on their standard streams.
pub const HEADLESS_ENV: &str = "WARPINE_HEADLESS";
/// `window`: the text program opens a window, whatever its standard output
/// is (menu entries, `START`, `WinStartApp`, the Shell).
pub const VIO_ENV: &str = "WARPINE_VIO";
/// [`VIO_ENV`]'s one value.
pub const VIO_WINDOW: &str = "window";
/// Set by a Warpine parent for a child it gave streams. Its standard output
/// is read by OS/2 programs then (the parent's screen, a file, a pipe), so
/// what it writes stays in its codepage ([`in_codepage`]).
pub const STREAMS_ENV: &str = "WARPINE_STREAMS";
/// [`STREAMS_ENV`]'s value when the child's standard error is the host's.
const STREAMS_OUTPUT: &str = "1";
/// Its value when OS/2 programs read the child's standard error too.
const STREAMS_AND_ERRORS: &str = "2";

/// Whether this process's text program runs on its standard streams.
pub fn on_streams() -> bool {
    let set = |name: &str| std::env::var_os(name).is_some();
    let window = std::env::var_os(VIO_ENV).is_some_and(|v| v.eq_ignore_ascii_case(VIO_WINDOW));
    wants_streams(set(HEADLESS_ENV), set(STREAMS_ENV), window, stdout_is_a_stream())
}

/// [`on_streams`]'s rule: `headless` the user's word, `by_parent` the
/// parent's, `window` a launcher's, `stream` standard output's kind.
fn wants_streams(headless: bool, by_parent: bool, window: bool, stream: bool) -> bool {
    headless || by_parent || (stream && !window)
}

/// Whether standard output is a pipe or a regular file. A terminal,
/// `/dev/null`, a socket (a desktop session's journal) and a closed one are
/// not.
fn stdout_is_a_stream() -> bool {
    use std::os::fd::AsFd;
    std::io::stdout().as_fd().try_clone_to_owned().is_ok_and(|fd| is_a_stream(&std::fs::File::from(fd)))
}

/// Whether `file` is a pipe or a regular file.
fn is_a_stream(file: &std::fs::File) -> bool {
    use std::os::unix::fs::FileTypeExt;
    file.metadata().is_ok_and(|m| m.file_type().is_file() || m.file_type().is_fifo())
}

/// `cmd` starts a child on the streams it is given.
pub fn streams_for(cmd: &mut Command) {
    cmd.env(STREAMS_ENV, STREAMS_OUTPUT).env_remove(VIO_ENV);
}

/// `cmd`, a child on streams, has its standard error in a file or a pipe
/// OS/2 programs read ([`in_codepage`]).
pub fn errors_in_codepage(cmd: &mut Command) {
    cmd.env(STREAMS_ENV, STREAMS_AND_ERRORS);
}

/// Whether what this process writes to the host's stream `stream` (1 or 2)
/// is for OS/2 programs, and stays in its codepage; the host's own files,
/// pipes and terminals get UTF-8.
pub fn in_codepage(stream: u32) -> bool {
    static STREAMS: std::sync::OnceLock<Option<std::ffi::OsString>> = std::sync::OnceLock::new();
    codepage_stream(STREAMS.get_or_init(|| std::env::var_os(STREAMS_ENV)).as_deref(), stream)
}

/// [`in_codepage`]'s rule for `STREAMS_ENV`'s value.
fn codepage_stream(streams: Option<&std::ffi::OsStr>, stream: u32) -> bool {
    streams.is_some_and(|v| stream == 1 || v == STREAMS_AND_ERRORS)
}

/// `cmd` starts a program of its own session: a text one opens a window.
/// Where the user wants none ([`HEADLESS_ENV`]) it writes to this process's
/// own streams, so it keeps the mark that says who reads them.
pub fn window_for(cmd: &mut Command) {
    window_unless(std::env::var_os(HEADLESS_ENV).is_some(), cmd);
}

fn window_unless(headless: bool, cmd: &mut Command) {
    cmd.env(VIO_ENV, VIO_WINDOW);
    if !headless { cmd.env_remove(STREAMS_ENV); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_opens_unless_something_says_streams() {
        for (headless, by_parent, window, stream, streams) in [
            (false, false, false, false, false),
            (false, false, false, true, true),
            // A launcher whose output is a log file.
            (false, false, true, true, false),
            (false, false, true, false, false),
            // A child's streams, whatever they are: a detached one's is
            // /dev/null.
            (false, true, false, false, true),
            (false, true, false, true, true),
            // The user's word wins.
            (true, false, true, false, true),
            (true, false, false, false, true),
        ] {
            assert_eq!(wants_streams(headless, by_parent, window, stream), streams,
                       "headless {headless}, by_parent {by_parent}, window {window}, stream {stream}");
        }
    }

    #[test]
    fn a_childs_output_stays_in_its_codepage() {
        let of = |v: Option<&str>| [1, 2].map(|s| codepage_stream(v.map(std::ffi::OsStr::new), s));
        assert_eq!(of(None), [false, false], "the user's own terminal, file or pipe");
        assert_eq!(of(Some(STREAMS_OUTPUT)), [true, false]);
        assert_eq!(of(Some(STREAMS_AND_ERRORS)), [true, true]);
    }

    #[test]
    fn pipes_and_files_are_streams_and_the_null_device_and_sockets_are_not() {
        use std::fs::File;
        use std::os::fd::OwnedFd;
        assert!(is_a_stream(&tempfile::tempfile().unwrap()));
        let (_read, write) = std::io::pipe().unwrap();
        assert!(is_a_stream(&File::from(OwnedFd::from(write))));
        assert!(!is_a_stream(&File::options().write(true).open("/dev/null").unwrap()));
        let (socket, _other) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(!is_a_stream(&File::from(OwnedFd::from(socket))));
    }

    /// Each start sets one of the two and drops the other: a program
    /// started from a menu passes no window on to its children, nor a
    /// child its streams to what it starts in a session of its own.
    #[test]
    fn a_start_drops_what_its_parent_was_told() {
        let set = |cmd: &Command| {
            let of = |name: &str| cmd.get_envs().find(|(k, _)| *k == name).expect("set or dropped").1.is_some();
            (of(STREAMS_ENV), of(VIO_ENV))
        };
        let mut cmd = Command::new("true");
        streams_for(&mut cmd);
        assert_eq!(set(&cmd), (true, false));
        window_unless(false, &mut cmd);
        assert_eq!(set(&cmd), (false, true));
        // Without windows it inherits this process's streams and their mark.
        let mut cmd = Command::new("true");
        window_unless(true, &mut cmd);
        assert!(cmd.get_envs().all(|(k, _)| k != STREAMS_ENV));
    }
}
