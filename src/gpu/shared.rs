// SPDX-License-Identifier: GPL-3.0-or-later

//! The buffer a program's process and its graphics process share
//! (ADR-0217): batches go there, outputs come back. The other side may
//! write in it at any time, so what is read is a copy.

use std::os::fd::{BorrowedFd, OwnedFd};

use super::proto::{BUFFER_COLUMNS, BUFFER_ROWS, MAX_BATCH};
use crate::desktop::pixmap::SharedPixmap;

/// The bytes of a row.
const ROW: usize = BUFFER_COLUMNS as usize * 4;

pub struct Shared(SharedPixmap);

impl Shared {
    pub fn create() -> std::io::Result<Shared> { Ok(Shared(SharedPixmap::create(BUFFER_COLUMNS, BUFFER_ROWS)?)) }
    /// The one the other side made.
    pub fn open(fd: OwnedFd) -> std::io::Result<Shared> { Ok(Shared(SharedPixmap::open_writable(fd, BUFFER_COLUMNS, BUFFER_ROWS)?)) }
    pub fn fd(&self) -> Option<BorrowedFd<'_>> { self.0.fd() }

    /// Put `bytes` at its beginning; false when they do not fit.
    pub fn put(&self, bytes: &[u8]) -> bool {
        bytes.len() <= MAX_BATCH && bytes.chunks(ROW).enumerate().all(|(row, part)| {
            if let Ok(words) = bytemuck::try_cast_slice(part) { return self.0.write_row(0, row as i64, words); }
            let mut words = vec![0u32; part.len().div_ceil(4)];
            bytemuck::cast_slice_mut::<u32, u8>(&mut words)[..part.len()].copy_from_slice(part);
            self.0.write_row(0, row as i64, &words)
        })
    }

    /// A copy of its first `n` bytes.
    pub fn take(&self, n: usize) -> Option<Vec<u8>> {
        if n > MAX_BATCH { return None; }
        let mut bytes = vec![0; n];
        bytes.chunks_mut(ROW).enumerate().all(|(row, part)| {
            if let Ok(words) = bytemuck::try_cast_slice_mut(part) { return self.0.read_row(0, row as i64, words); }
            let mut words = vec![0u32; part.len().div_ceil(4)];
            let read = self.0.read_row(0, row as i64, &mut words);
            part.copy_from_slice(&bytemuck::cast_slice::<u32, u8>(&words)[..part.len()]);
            read
        }).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_are_copied_across_rows() {
        let ours = Shared::create().unwrap();
        let theirs = Shared::open(ours.fd().unwrap().try_clone_to_owned().unwrap()).unwrap();
        for n in [0, 1, 7, ROW - 1, ROW, ROW + 3, MAX_BATCH] {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 7 + i / ROW) as u8).collect();
            assert!(ours.put(&bytes));
            assert!(theirs.take(n).unwrap() == bytes, "{n}");
        }
        assert!(!ours.put(&vec![0; MAX_BATCH + 1]) && ours.take(MAX_BATCH + 1).is_none());
        assert!(theirs.put(b"back") && ours.take(4).unwrap() == b"back");
    }
}
