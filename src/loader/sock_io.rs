// SPDX-License-Identifier: GPL-3.0-or-later
//
// A program's socket on the host, and the one way its calls wait
// (ADR-0251, decision 6).
//
// Every host socket is non-blocking. What the program chose (its blocking
// mode, `SO_RCVTIMEO`, `SO_SNDTIMEO`) is kept here, not on the host: a call
// tries first, waits only when the host says "would block" and the program
// wants to wait, then tries again. So a call that can never succeed says so
// at once, two threads can share a socket, and no call is ever stuck in the
// host's kernel. SO32DLL, TCPIP64, rxSock and WrpIoSubmit all use it.
//
// Warpine's own choices (unverified):
// - an accepted socket takes the listening one's blocking mode and time
//   limits (the page: "with the same properties as s");
// - a time limit holds for each wait, not for the whole call, and not for
//   `connect`;
// - a blocking `connect` on a socket already connecting waits for that
//   connection;
// - `MSG_WAITALL` means nothing for a datagram, with `MSG_PEEK` or
//   `MSG_OOB`, or to a call that does not wait.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::mutex_ext::MutexExt;
use super::tcpip::{errno_to_soce, SOCE_WOULDBLOCK};

/// How long one slice of a wait is before what ends it is looked at.
const SLICE: Duration = Duration::from_millis(100);
/// The same for a receive on a socket with `SO_RCVLOWAT` above 1: the host
/// calls it ready only once that many bytes are there, whatever the call
/// took already or has room for, so it looks itself this often.
const LOW_SLICE: Duration = Duration::from_millis(10);
/// The pause when the host calls a socket ready and the call still would
/// block (its memory is short): no busy loop.
const RETRY_PAUSE: Duration = Duration::from_millis(1);

/// `send`'s and `recv`'s flags of the program, by OS/2's numbers (Open
/// Watcom `h/os2/sys/socket.h`; the first three are Linux's too).
pub const OS2_MSG_OOB: u32 = 0x1;
pub const OS2_MSG_PEEK: u32 = 0x2;
pub const OS2_MSG_DONTROUTE: u32 = 0x4;
pub const OS2_MSG_WAITALL: u32 = 0x80;
pub const OS2_MSG_DONTWAIT: u32 = 0x100;

/// What a call on a socket waits for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way { Receive, Send, Connect }

impl Way {
    fn events(self) -> i16 {
        match self { Way::Receive => libc::POLLIN, Way::Send | Way::Connect => libc::POLLOUT }
    }
}

/// What the program chose for its socket.
#[derive(Clone, Copy, Debug)]
pub struct Modes {
    pub nonblocking: bool,
    /// `SO_RCVTIMEO` and `SO_SNDTIMEO`; zero for no limit.
    pub receive_limit: Duration,
    pub send_limit: Duration,
    /// `SO_RCVLOWAT`: the bytes a stream's `recv` waits for.
    pub receive_low: usize,
}

impl Default for Modes {
    fn default() -> Self {
        Self { nonblocking: false, receive_limit: Duration::ZERO, send_limit: Duration::ZERO, receive_low: 1 }
    }
}

/// How a call waits.
#[derive(Clone, Copy)]
pub struct Waiting<'a> {
    /// The socket error a wait ends with now (a signal, `so_cancel`,
    /// `soclose`, the process's end), if any.
    pub ends: &'a dyn Fn() -> Option<i32>,
    /// A request made in the background (`WrpIoSubmit`): it waits whatever
    /// the socket's blocking mode and time limits are.
    pub background: bool,
}

/// A program's socket: a non-blocking host descriptor and the program's
/// choices for it.
#[derive(Debug)]
pub struct Sock {
    fd: OwnedFd,
    stream: bool,
    modes: Mutex<Modes>,
}

impl AsRawFd for Sock {
    fn as_raw_fd(&self) -> RawFd { self.fd.as_raw_fd() }
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
}

/// An integer option of host socket `fd`.
fn int_option(fd: RawFd, option: libc::c_int) -> Option<libc::c_int> {
    let mut value: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
    // SAFETY: `value` and `len` are live locals of the sizes passed.
    let rc = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, option, (&raw mut value).cast(), &mut len) };
    (rc == 0).then_some(value)
}

impl Sock {
    /// The socket of host descriptor `fd`, with `modes` as the program's.
    pub fn new(fd: OwnedFd, modes: Modes) -> Self {
        // SAFETY: F_GETFL / F_SETFL on a descriptor owned here; no memory.
        unsafe {
            let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
            libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
        let stream = int_option(fd.as_raw_fd(), libc::SO_TYPE) == Some(libc::SOCK_STREAM);
        Self { fd, stream, modes: Mutex::new(modes) }
    }

    pub fn into_fd(self) -> OwnedFd { self.fd }

    pub fn is_stream(&self) -> bool { self.stream }

    pub fn modes(&self) -> Modes { *self.modes.lock_or_recover() }

    /// `FIONBIO`.
    pub fn set_nonblocking(&self, on: bool) { self.modes.lock_or_recover().nonblocking = on; }

    /// `SO_RCVTIMEO` / `SO_SNDTIMEO` (zero: no limit).
    pub fn set_limit(&self, way: Way, limit: Duration) {
        let mut modes = self.modes.lock_or_recover();
        match way {
            Way::Receive => modes.receive_limit = limit,
            Way::Send | Way::Connect => modes.send_limit = limit,
        }
    }

    /// Read `SO_RCVLOWAT` again, after the program set it.
    pub fn note_receive_low(&self) {
        let low = int_option(self.as_raw_fd(), libc::SO_RCVLOWAT).and_then(|n| usize::try_from(n).ok()).unwrap_or(1);
        self.modes.lock_or_recover().receive_low = low.max(1);
    }

    /// `SO_ERROR`: the host's `errno` of what went wrong, 0 for nothing;
    /// reading it clears it.
    pub fn take_error(&self) -> i32 { int_option(self.as_raw_fd(), libc::SO_ERROR).unwrap_or_else(errno) }

    /// Whether a call with `flags` waits on this socket.
    pub fn waits(&self, flags: u32, waiting: Waiting) -> bool {
        waiting.background || (flags & OS2_MSG_DONTWAIT == 0 && !self.modes().nonblocking)
    }

    /// Make `attempt` (a host call giving its `errno` on failure) until it
    /// does not say "would block", waiting in between when the call with
    /// `flags` waits; `Err` holds a socket error (`SOCE*`).
    pub fn retry<T>(&self, way: Way, flags: u32, waiting: Waiting, attempt: impl FnMut() -> Result<T, i32>) -> Result<T, i32> {
        self.retry_as(self.waits(flags, waiting), way, waiting, attempt)
    }

    /// [`Sock::retry`] for a call that `waits` or not.
    fn retry_as<T>(&self, waits: bool, way: Way, waiting: Waiting, mut attempt: impl FnMut() -> Result<T, i32>) -> Result<T, i32> {
        let modes = self.modes();
        let limit = match way {
            _ if waiting.background => Duration::ZERO,
            Way::Receive => modes.receive_limit,
            Way::Send => modes.send_limit,
            Way::Connect => Duration::ZERO,
        };
        // A limit past what an `Instant` holds waits as for ever.
        let deadline = if limit.is_zero() { None } else { Instant::now().checked_add(limit) };
        let mut was_ready = false;
        loop {
            match attempt() {
                Ok(value) => return Ok(value),
                Err(libc::EINTR) => {}
                Err(libc::EAGAIN) if !waits => return Err(SOCE_WOULDBLOCK),
                Err(libc::EAGAIN) => {
                    if was_ready { std::thread::sleep(RETRY_PAUSE); }
                    self.wait(way, deadline, waiting)?;
                    was_ready = true;
                }
                Err(e) => return Err(errno_to_soce(e)),
            }
        }
    }

    /// Wait in slices until the host calls the socket ready (or has an
    /// error the next attempt tells), or it is time to look again
    /// (`LOW_SLICE`), `deadline` passes (`SOCEWOULDBLOCK`,
    /// as the pages of `recv` and `send` say) or `waiting` ends it.
    fn wait(&self, way: Way, deadline: Option<Instant>, waiting: Waiting) -> Result<(), i32> {
        let looks = way == Way::Receive && self.modes().receive_low > 1;
        let slice = if looks { LOW_SLICE } else { SLICE };
        loop {
            if let Some(e) = (waiting.ends)() { return Err(e); }
            let left = deadline.map_or(slice, |d| d.saturating_duration_since(Instant::now()));
            if left.is_zero() { return Err(SOCE_WOULDBLOCK); }
            let mut p = libc::pollfd { fd: self.as_raw_fd(), events: way.events(), revents: 0 };
            // Rounded up: a wait of less than a millisecond is no busy loop.
            let ms = left.min(slice).as_micros().div_ceil(1000) as i32;
            // SAFETY: one live pollfd for the duration of the call.
            let n = unsafe { libc::poll(&mut p, 1, ms) };
            if n > 0 || (n < 0 && errno() != libc::EINTR) || (n == 0 && looks) { return Ok(()); }
        }
    }

    /// `connect` to host sockaddr `addr`.
    pub fn connect(&self, addr: &[u8], waiting: Waiting) -> Result<(), i32> {
        let waits = self.waits(0, waiting);
        let mut begun = false;
        self.retry_as(waits, Way::Connect, waiting, || {
            // SAFETY: `addr` is a host buffer whose own length is passed.
            let rc = unsafe { libc::connect(self.as_raw_fd(), addr.as_ptr().cast(), addr.len() as libc::socklen_t) };
            if rc == 0 { return Ok(()); }
            match errno() {
                // Under way: when it ends, `connect` again tells how.
                libc::EINPROGRESS | libc::EALREADY if waits => {
                    begun = true;
                    Err(libc::EAGAIN)
                }
                libc::EISCONN if begun => Ok(()),
                // A listening socket has no peer: `SOCEOPNOTSUPP`, as BSD's.
                libc::EISCONN if int_option(self.as_raw_fd(), libc::SO_ACCEPTCONN) == Some(1) => Err(libc::EOPNOTSUPP),
                // Linux's word for "no local port is free".
                libc::EAGAIN => Err(libc::EADDRNOTAVAIL),
                e => Err(e),
            }
        })
    }

    /// Send `data` with the program's `flags`, to host sockaddr `to` or the
    /// connected peer: the bytes sent. A stream's call that waits sends
    /// them all, unless something ends it after some went.
    pub fn send(&self, data: &[u8], flags: u32, to: Option<&[u8]>, waiting: Waiting) -> Result<usize, i32> {
        let host = (flags & (OS2_MSG_OOB | OS2_MSG_DONTROUTE)) as libc::c_int | libc::MSG_NOSIGNAL;
        let (addr, addr_len) = to.map_or((std::ptr::null(), 0), |a| (a.as_ptr(), a.len()));
        let whole = self.stream && self.waits(flags, waiting);
        let mut done = 0;
        loop {
            let rest = &data[done..];
            let sent = self.retry(Way::Send, flags, waiting, || {
                // SAFETY: `rest` and the address are host buffers whose own
                // lengths are passed (none: a null address of no length).
                let n = unsafe {
                    libc::sendto(self.as_raw_fd(), rest.as_ptr().cast(), rest.len(), host, addr.cast(), addr_len as libc::socklen_t)
                };
                match errno() {
                    _ if n >= 0 => Ok(n as usize),
                    libc::EPIPE if self.was_never_connected() => Err(libc::ENOTCONN),
                    e => Err(e),
                }
            });
            match sent {
                Ok(n) => done += n,
                Err(_) if done > 0 => return Ok(done),
                Err(e) => return Err(e),
            }
            if done >= data.len() || !whole { return Ok(done); }
        }
    }

    /// How long `soclose` waits for what was sent (`SO_LINGER`): None when
    /// it does not, as for a non-blocking socket. The host no longer waits
    /// then: nothing could end that (ADR-0251). A time of 0, which breaks
    /// the connection, stays the host's.
    pub fn take_linger(&self) -> Option<Duration> {
        let mut linger = libc::linger { l_onoff: 0, l_linger: 0 };
        let mut len = std::mem::size_of::<libc::linger>() as libc::socklen_t;
        // SAFETY: `linger` and `len` are live locals of the sizes passed.
        let rc = unsafe { libc::getsockopt(self.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, (&raw mut linger).cast(), &mut len) };
        if rc != 0 || linger.l_onoff == 0 || linger.l_linger <= 0 { return None; }
        let limit = Duration::from_secs(linger.l_linger as u64);
        linger.l_onoff = 0;
        // SAFETY: `linger` is a live local of the size passed.
        unsafe { libc::setsockopt(self.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, (&raw const linger).cast(), len) };
        (self.stream && !self.modes().nonblocking).then_some(limit)
    }

    /// Wait until the other side has all that was sent, at most `limit` or
    /// until `ends`.
    pub fn wait_sent(&self, limit: Duration, ends: &dyn Fn() -> bool) {
        let deadline = Instant::now().checked_add(limit);
        while !ends() && deadline.is_none_or(|d| Instant::now() < d) {
            let mut left: libc::c_int = 0;
            // SAFETY: the request writes one int to a live local.
            if unsafe { libc::ioctl(self.as_raw_fd(), libc::TIOCOUTQ, &mut left) } != 0 || left <= 0 { return; }
            std::thread::sleep(LOW_SLICE);
        }
    }

    /// Whether the socket has a peer.
    pub fn has_peer(&self) -> bool {
        // SAFETY: an all-zero sockaddr_storage is valid.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: `storage` and `len` are live locals of the sizes passed.
        unsafe { libc::getpeername(self.as_raw_fd(), (&raw mut storage).cast(), &mut len) == 0 }
    }

    /// Whether this stream never had a peer: Linux answers a send on it as
    /// on one shut down (`EPIPE`), but a receive only on it with `ENOTCONN`.
    fn was_never_connected(&self) -> bool {
        self.receive_once(&mut [0], libc::MSG_PEEK | libc::MSG_DONTWAIT).is_err_and(|e| e == libc::ENOTCONN)
    }

    /// Receive up to `len` bytes with the program's `flags`: the bytes, and
    /// the sender's host sockaddr (empty when the host gives none). A
    /// stream's call that waits does so until `SO_RCVLOWAT` bytes came, or
    /// all `len` with `MSG_WAITALL`.
    pub fn receive(&self, len: usize, flags: u32, waiting: Waiting) -> Result<(Vec<u8>, Vec<u8>), i32> {
        let host = (flags & (OS2_MSG_OOB | OS2_MSG_PEEK)) as libc::c_int;
        // Out-of-band data is there or is not: BSD's `recv` does not wait.
        let flags = if flags & OS2_MSG_OOB != 0 { flags | OS2_MSG_DONTWAIT } else { flags };
        let wanted = if !self.stream || host != 0 || !self.waits(flags, waiting) {
            0
        } else if flags & OS2_MSG_WAITALL != 0 {
            len
        } else {
            self.modes().receive_low.min(len)
        };
        let mut data = vec![0u8; len];
        let mut from = Vec::new();
        let mut done = 0;
        loop {
            let got = self.retry(Way::Receive, flags, waiting, || self.receive_once(&mut data[done..], host));
            match got {
                Ok((0, _)) if done > 0 => break,
                Ok((n, sender)) => {
                    done += n;
                    from = sender;
                    if n == 0 || done >= wanted { break; }
                }
                Err(_) if done > 0 => break,
                Err(e) => return Err(e),
            }
        }
        data.truncate(done);
        Ok((data, from))
    }

    /// One `recvfrom` of the host into `buf`.
    fn receive_once(&self, buf: &mut [u8], host_flags: libc::c_int) -> Result<(usize, Vec<u8>), i32> {
        // SAFETY: an all-zero sockaddr_storage is valid.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: `buf` and `storage` are live host buffers whose own
        // lengths are passed.
        let n = unsafe {
            libc::recvfrom(self.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len(), host_flags, (&raw mut storage).cast(), &mut len)
        };
        if n < 0 { return Err(errno()); }
        Ok((n as usize, super::tcpip::storage_bytes(&storage, len).to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::tcpip::{SOCE_INTR, SOCE_NOTCONN};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream, UdpSocket};

    fn sock(fd: impl Into<OwnedFd>) -> Sock { Sock::new(fd.into(), Modes::default()) }

    /// A connected pair: the program's end, and the peer's.
    fn pair() -> (Sock, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        (sock(listener.accept().unwrap().0), peer)
    }

    const NEVER: Waiting = Waiting { ends: &|| None, background: false };

    #[test]
    fn a_call_that_cannot_succeed_says_so_at_once() {
        // SAFETY: plain socket(2).
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
        // SAFETY: a new descriptor nothing else owns.
        let s = sock(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) });
        assert_eq!(s.receive(4, 0, NEVER), Err(SOCE_NOTCONN));
        let datagram = sock(UdpSocket::bind("127.0.0.1:0").unwrap());
        // SAFETY: accept with no address to write.
        let taken = datagram.retry(Way::Receive, 0, NEVER, || match unsafe { libc::accept(datagram.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut()) } {
            -1 => Err(errno()),
            n => Ok(n),
        });
        assert_eq!(taken, Err(super::super::tcpip::SOCE_OPNOTSUPP));
    }

    #[test]
    fn a_call_that_does_not_wait_says_would_block() {
        let (s, mut peer) = pair();
        assert_eq!(s.receive(4, OS2_MSG_DONTWAIT, NEVER), Err(SOCE_WOULDBLOCK), "MSG_DONTWAIT");
        s.set_nonblocking(true);
        assert_eq!(s.receive(4, 0, NEVER), Err(SOCE_WOULDBLOCK), "FIONBIO");
        peer.write_all(b"ab").unwrap();
        // A background request waits all the same.
        assert_eq!(s.receive(4, 0, Waiting { background: true, ..NEVER }).unwrap().0, b"ab");
        // Full: a send gives what went, then would block.
        fill(&s);
        assert_eq!(s.send(&[0], 0, None, NEVER), Err(SOCE_WOULDBLOCK));
    }

    /// Send to non-blocking `s` until it takes no more, its peer's share of
    /// it settled too.
    fn fill(s: &Sock) {
        let big = vec![0u8; 1 << 20];
        while s.send(&big, 0, None, NEVER).is_ok() {
            while s.send(&big, 0, None, NEVER).is_ok() {}
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// `SO_RCVLOWAT` counts all the call took, and no more than it has room
    /// for: the host's own count is of what it still holds.
    #[test]
    fn a_receive_waits_for_the_low_mark_and_no_longer() {
        let (s, mut peer) = pair();
        let low: libc::c_int = 4;
        // SAFETY: a live int and its size.
        let rc = unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVLOWAT, (&raw const low).cast(), 4) };
        assert_eq!(rc, 0);
        s.note_receive_low();
        // Should it wait for more, the limit ends it with fewer bytes.
        s.set_limit(Way::Receive, Duration::from_secs(2));
        for (len, flags, parts) in [(8, 0, ["ab", "cd"]), (6, OS2_MSG_WAITALL, ["abcd", "ef"]), (2, 0, ["", "ab"])] {
            peer.write_all(parts[0].as_bytes()).unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(60));
                    peer.write_all(parts[1].as_bytes()).unwrap();
                });
                assert_eq!(s.receive(len, flags, NEVER).map(|r| r.0), Ok(parts.concat().into_bytes()), "{len} bytes, flags {flags}");
            });
        }
    }

    /// `soclose`'s wait is Warpine's, which a signal ends, not the host's.
    #[test]
    fn a_close_that_waits_can_be_ended() {
        let (s, mut peer) = pair();
        let set = |l_onoff, l_linger| {
            let linger = libc::linger { l_onoff, l_linger };
            // SAFETY: a live struct and its size.
            unsafe { libc::setsockopt(s.as_raw_fd(), libc::SOL_SOCKET, libc::SO_LINGER, (&raw const linger).cast(), 8) };
        };
        assert_eq!(s.take_linger(), None);
        set(1, 0);
        assert_eq!(s.take_linger(), None, "a hard close");
        set(1, 60);
        s.set_nonblocking(true);
        assert_eq!(s.take_linger(), None, "a non-blocking socket");
        fill(&s);
        s.set_nonblocking(false);
        set(1, 60);
        assert_eq!(s.take_linger(), Some(Duration::from_secs(60)));
        assert_eq!(s.take_linger(), None, "the host does not wait any more");
        let start = Instant::now();
        s.wait_sent(Duration::from_secs(60), &|| start.elapsed() > Duration::from_millis(50));
        s.wait_sent(Duration::from_millis(50), &|| false);
        assert!((Duration::from_millis(100)..Duration::from_secs(30)).contains(&start.elapsed()));
        let reader = std::thread::spawn(move || {
            let mut buf = vec![0u8; 1 << 20];
            while peer.read(&mut buf).is_ok_and(|n| n > 0) {}
        });
        s.wait_sent(Duration::from_secs(60), &|| false);
        assert!(start.elapsed() < Duration::from_secs(30), "all was taken");
        drop(s);
        reader.join().unwrap();
    }

    #[test]
    fn a_time_limit_ends_a_wait() {
        let (s, _peer) = pair();
        s.set_limit(Way::Receive, Duration::from_millis(30));
        let start = Instant::now();
        assert_eq!(s.receive(4, 0, NEVER), Err(SOCE_WOULDBLOCK));
        assert!(start.elapsed() >= Duration::from_millis(30));
        s.set_limit(Way::Send, Duration::from_millis(30));
        let big = vec![0u8; 64 << 20];
        let sent = s.send(&big, 0, None, NEVER).unwrap();
        assert!(sent > 0 && sent < big.len(), "the bytes that went: {sent}");
        assert_eq!(s.send(&big, 0, None, NEVER), Err(SOCE_WOULDBLOCK));
    }

    #[test]
    fn a_wait_ends_when_told() {
        let (s, _peer) = pair();
        let start = Instant::now();
        let stop = || (start.elapsed() > Duration::from_millis(50)).then_some(SOCE_INTR);
        assert_eq!(s.receive(4, 0, Waiting { ends: &stop, background: false }), Err(SOCE_INTR));
        let big = vec![0u8; 64 << 20];
        let sent = s.send(&big, 0, None, Waiting { ends: &stop, background: false }).unwrap();
        assert!(sent > 0 && sent < big.len(), "the bytes that went: {sent}");
    }

    #[test]
    fn waitall_waits_for_every_byte() {
        let (s, mut peer) = pair();
        let writer = std::thread::spawn(move || {
            peer.write_all(b"abc").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            peer.write_all(b"def").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            peer.write_all(b"gh").unwrap();
        });
        assert_eq!(s.receive(6, OS2_MSG_WAITALL, NEVER).unwrap().0, b"abcdef");
        // The peer is gone before all came: what there is.
        assert_eq!(s.receive(6, OS2_MSG_WAITALL, NEVER).unwrap().0, b"gh");
        assert_eq!(s.receive(6, OS2_MSG_WAITALL, NEVER).unwrap().0, b"");
        writer.join().unwrap();
    }

    #[test]
    fn a_blocking_send_goes_whole() {
        let (s, mut peer) = pair();
        let reader = std::thread::spawn(move || { let mut v = Vec::new(); peer.read_to_end(&mut v).unwrap(); v.len() });
        let big = vec![7u8; 8 << 20];
        assert_eq!(s.send(&big, 0, None, NEVER), Ok(big.len()));
        drop(s);
        assert_eq!(reader.join().unwrap(), big.len());
    }

    /// The host sockaddr of `addr`.
    fn sockaddr(addr: std::net::SocketAddr) -> Vec<u8> {
        let std::net::SocketAddr::V4(v4) = addr else { panic!("IPv4") };
        let mut raw = (libc::AF_INET as u16).to_ne_bytes().to_vec();
        raw.extend(v4.port().to_be_bytes());
        raw.extend(v4.ip().octets());
        raw.resize(16, 0);
        raw
    }

    #[test]
    fn connect_waits_for_the_outcome_by_itself() {
        let new = || {
            // SAFETY: plain socket(2), the descriptor owned here.
            sock(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0)) })
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = sockaddr(listener.local_addr().unwrap());
        let s = new();
        assert_eq!(s.connect(&addr, NEVER), Ok(()));
        assert_eq!(s.connect(&addr, NEVER), Err(super::super::tcpip::SOCE_ISCONN));
        drop(listener);
        assert_eq!(new().connect(&addr, NEVER), Err(super::super::tcpip::SOCE_CONNREFUSED));
    }
}
