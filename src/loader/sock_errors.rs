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

/// A thread's two errors, to be put back.
#[derive(Clone, Copy, Default)]
pub struct Errors {
    /// `SOCE*`, the BSD number (`SOCBASEERR` not added); 0 for none yet.
    sock: i32,
    /// `HOST_NOT_FOUND` …; 0 for none yet.
    host: u32,
    /// Set since `begin_call`.
    sock_set: bool,
    host_set: bool,
    /// The program has `host` in a place of its own (`tcp_h_errno1`), and
    /// no look-up failed since it was put there.
    host_given: bool,
}

thread_local! {
    static ERRORS: Cell<Errors> = const { Cell::new(Errors { sock: 0, host: 0, sock_set: false, host_set: false, host_given: false }) };
}

/// The calling thread's errors now.
pub fn errors() -> Errors { ERRORS.get() }

/// A call that tried more than one way succeeded: its thread's errors are
/// again what they were before.
pub fn put_back(before: Errors) { ERRORS.set(before); }

/// The calling thread's last socket error.
pub fn sock_error() -> i32 { ERRORS.get().sock }

/// A socket call of this thread failed with `code`.
pub fn set_sock_error(code: i32) {
    ERRORS.set(Errors { sock: code, sock_set: true, ..ERRORS.get() });
}

/// The program sets the error itself (TCPIP32's `set_errno`).
pub fn store_sock_error(code: i32) {
    ERRORS.set(Errors { sock: code, ..ERRORS.get() });
}

/// The calling thread's last resolver error.
pub fn host_error() -> u32 { ERRORS.get().host }

/// A name lookup of this thread failed with `code`.
pub fn set_host_error(code: u32) {
    ERRORS.set(Errors { host: code, host_set: true, host_given: false, ..ERRORS.get() });
}

/// The program sets the resolver's error itself (`h_errno = 0`).
pub fn store_host_error(code: u32) {
    ERRORS.set(Errors { host: code, ..ERRORS.get() });
}

/// The program has the resolver's error in its own place now.
pub fn give_host_error() {
    ERRORS.set(Errors { host_given: true, ..ERRORS.get() });
}

/// The error the program was given there, while it is the last one.
pub fn given_host_error() -> Option<u32> {
    let e = ERRORS.get();
    e.host_given.then_some(e.host)
}

/// A call begins: nothing failed in it yet.
pub fn begin_call() {
    ERRORS.set(Errors { sock_set: false, host_set: false, ..ERRORS.get() });
}

/// What the call since [`begin_call`] failed with: the socket error, and
/// the resolver's.
pub fn of_this_call() -> (Option<i32>, Option<u32>) {
    let e = ERRORS.get();
    (e.sock_set.then_some(e.sock), e.host_set.then_some(e.host))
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
        begin_call();
        assert_eq!(of_this_call(), (None, None));
        assert_eq!(sock_error(), 35, "the next call leaves it");
        store_sock_error(0);
        assert_eq!((sock_error(), of_this_call()), (0, (None, None)));
        let before = errors();
        set_sock_error(4);
        assert_eq!(of_this_call(), (Some(4), None));
        put_back(before);
        assert_eq!((sock_error(), host_error(), of_this_call()), (0, 1, (None, None)));
    }
}
