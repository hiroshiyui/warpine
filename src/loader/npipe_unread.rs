// SPDX-License-Identifier: GPL-3.0-or-later
//! How much of what each end of a named pipe wrote the other has not read
//! yet: what `DosResetBuffer` waits for ("until all written data has been
//! read at the other end", Control Program Reference).
//!
//! A frame that reports a read would lie unread in the writer's socket, and
//! a clean close would look like one that leaves data. So the ends share a
//! counter beside the connection: the **position** of an empty memory file.
//! Every copy of its descriptor, in whatever process, has the same
//! position, and a relative seek changes it in one step; no memory is
//! mapped, and nothing another process does to the file can fault here.
//! (In one step only where the kernel takes the file for a regular one,
//! which it does when it is opened: one straight from `memfd_create` loses
//! seeks made at the same time on some kernels from 6.13 on. So the counter
//! is the memory file opened once more, through `/proc/self/fd`.)
//!
//! A peer that is none of Warpine's can make the count wrong. Only the
//! `DosResetBuffer` of its own pipe then waits too long or too little, and
//! the wait ends with the connection, the handle or the process.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};

use crate::desktop::pixmap::{sealed_memory, sealed_size};

/// An end of a pipe, as the one that wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writer { Server, Client }

impl Writer {
    /// The client's frames are counted in the position's upper half.
    const CLIENTS_SHIFT: u32 = 32;

    /// What one unread frame of this end's adds to the position.
    fn unit(self) -> i64 {
        match self { Writer::Server => 1, Writer::Client => 1 << Self::CLIENTS_SHIFT }
    }

    pub fn other(self) -> Writer {
        match self { Writer::Server => Writer::Client, Writer::Client => Writer::Server }
    }
}

/// The frames of a connection that were written and not read.
#[derive(Debug)]
pub struct Unread(File);

impl Unread {
    /// The counter of a new connection.
    pub fn new() -> std::io::Result<Unread> {
        let memory = sealed_memory(0)?;
        File::open(format!("/proc/self/fd/{}", memory.as_raw_fd())).map(Unread)
    }

    /// The counter the connection's other end made, or a parent passed on.
    pub fn of(fd: OwnedFd) -> std::io::Result<Unread> {
        sealed_size(&fd)?;
        Ok(Unread(File::from(fd)))
    }

    /// A copy for another process that has the same end.
    pub fn try_clone(&self) -> std::io::Result<Unread> { self.0.try_clone().map(Unread) }

    pub fn into_fd(self) -> OwnedFd { self.0.into() }

    /// `writer` sends one more frame: counted before the other end can read it.
    pub fn sent(&self, writer: Writer) { self.change(writer.unit()); }

    /// `frames` of `writer`'s frames were read, or were not sent after all.
    pub fn done(&self, writer: Writer, frames: usize) {
        if frames > 0 { self.change(-writer.unit().saturating_mul(i64::try_from(frames).unwrap_or(i64::MAX))); }
    }

    /// How many of `writer`'s frames are not read yet.
    pub fn left(&self, writer: Writer) -> u32 {
        let position = (&self.0).stream_position().unwrap_or(0);
        match writer { Writer::Server => position as u32, Writer::Client => (position >> Writer::CLIENTS_SHIFT) as u32 }
    }

    /// (Below 0, which no Warpine asks for, the file refuses.)
    fn change(&self, by: i64) {
        if let Err(e) = (&self.0).seek(SeekFrom::Current(by)) { log::debug!("a pipe's count of unread frames: {e}"); }
    }
}

impl AsFd for Unread {
    fn as_fd(&self) -> BorrowedFd<'_> { self.0.as_fd() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both directions are counted apart, and every copy of the counter,
    /// passed on or cloned, counts the same frames.
    #[test]
    fn both_ends_see_one_count_for_each_direction() {
        let server = Unread::new().unwrap();
        let client = Unread::of(server.as_fd().try_clone_to_owned().unwrap()).unwrap();
        for _ in 0..3 { server.sent(Writer::Server); }
        client.sent(Writer::Client);
        assert_eq!((client.left(Writer::Server), server.left(Writer::Client)), (3, 1));
        client.done(Writer::Server, 2);
        server.try_clone().unwrap().done(Writer::Client, 1);
        assert_eq!((server.left(Writer::Server), client.left(Writer::Client)), (1, 0));
        // More than there are: refused, as the count would mean nothing.
        client.done(Writer::Server, 2);
        assert_eq!(server.left(Writer::Server), 1);
    }

    /// Two processes that share an end (here threads) lose no frame.
    #[test]
    fn counts_made_at_the_same_time_all_count() {
        const EACH: usize = 20_000;
        let count = Unread::new().unwrap();
        let together = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            for writer in [Writer::Server, Writer::Client, Writer::Server, Writer::Client] {
                let (count, together) = (count.try_clone().unwrap(), &together);
                s.spawn(move || {
                    together.wait();
                    for _ in 0..EACH { count.sent(writer); count.sent(writer); count.done(writer, 1); }
                });
            }
        });
        assert_eq!((count.left(Writer::Server), count.left(Writer::Client)), (2 * EACH as u32, 2 * EACH as u32));
    }

    /// Only a memory file is taken for a counter: another file's position
    /// may be anything's.
    #[test]
    fn another_file_is_no_counter() {
        assert!(Unread::of(tempfile::tempfile().unwrap().into()).is_err());
        assert!(Unread::of(File::open("/dev/null").unwrap().into()).is_err());
    }
}
