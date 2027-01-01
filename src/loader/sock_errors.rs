// SPDX-License-Identifier: GPL-3.0-or-later
//
// The last socket error and the resolver's last error of each thread
// (ADR-0251, decision 7): what `sock_errno` and `tcp_h_errno` give.
//
// Only a failure sets them; a call that succeeds leaves them ("the last
// error code set by a socket call in the current thread. Subsequent socket
// API calls do not reset this error code", TCP/IP Programming Reference,
// `sock_errno`). A program's thread is one host thread, so they are that
// thread's own.

use std::cell::Cell;

#[derive(Clone, Copy, Default)]
struct Errors {
    /// `SOCE*`, the BSD number (`SOCBASEERR` not added); 0 for none yet.
    sock: i32,
    /// `HOST_NOT_FOUND` …; 0 for none yet.
    host: u32,
}

thread_local! {
    static ERRORS: Cell<Errors> = const { Cell::new(Errors { sock: 0, host: 0 }) };
}

/// The calling thread's last socket error.
pub fn sock_error() -> i32 { ERRORS.get().sock }

/// A socket call of this thread failed with `code`.
pub fn set_sock_error(code: i32) {
    ERRORS.set(Errors { sock: code, ..ERRORS.get() });
}

/// The calling thread's last resolver error.
pub fn host_error() -> u32 { ERRORS.get().host }

/// A name lookup of this thread failed with `code`.
pub fn set_host_error(code: u32) {
    ERRORS.set(Errors { host: code, ..ERRORS.get() });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thread_has_its_own_and_only_a_failure_sets_it() {
        set_sock_error(35);
        set_host_error(1);
        std::thread::spawn(|| {
            assert_eq!((sock_error(), host_error()), (0, 0));
            set_sock_error(9);
        }).join().unwrap();
        assert_eq!((sock_error(), host_error()), (35, 1));
    }
}
