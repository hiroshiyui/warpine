// SPDX-License-Identifier: GPL-3.0-or-later
//! The file an input method engine keeps what it learned in (ADR-0227), in
//! its current directory. The engine can be ended at any moment, so a new
//! one is written whole before it takes the old one's place; between the
//! two, the new one is what there is, and takes the place when it is read:
//! the next one is written over it.
//!
//! What a newer engine kept (ADR-0252) is neither read nor written over: this
//! one begins with nothing, and keeps nothing.

use alloc::vec::Vec;
use warpine_os2::{file, sys};

/// What was learned, and the same being written.
const KEPT: &[u8] = b"LEARNED.DAT";
const FRESH: &[u8] = b"LEARNED.NEW";
const MAX_KEPT: usize = 64 << 20;

/// Whether a file is there that may not be written over: a newer engine's
/// (`head` is what this one's begins with), or one that cannot be looked at.
fn is_kept_from_us(head: &[u8]) -> bool {
    [KEPT, FRESH].into_iter().any(|name| {
        let mut begin = [0; 16];
        let mut file = match file::File::open(name) {
            Ok(file) => file,
            Err(rc) => return !matches!(rc, sys::ERROR_FILE_NOT_FOUND | sys::ERROR_PATH_NOT_FOUND | sys::ERROR_OPEN_FAILED),
        };
        file.read(&mut begin).map_or(true, |n| super::newer::is_newer(&begin[..n], head))
    })
}

/// What `whole` makes of the file, if one is there that it takes: it says
/// `None` for one cut short. `head` is what the file begins with.
pub fn read<T>(head: &[u8], whole: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
    if is_kept_from_us(head) {
        // To the log: typing goes on all the same.
        let _ = file::write_stderr(b"LEARNED.DAT needs a newer Warpine, or cannot be read: nothing learned is used or kept\n");
        return None;
    }
    let read = |name| whole(&file::read_whole(name, MAX_KEPT).ok()?);
    read(KEPT).or_else(|| {
        let fresh = read(FRESH)?;
        settle();
        Some(fresh)
    })
}

/// The new file takes the old one's place. A failure leaves the new one.
fn settle() {
    if matches!(file::delete(KEPT), Ok(()) | Err(sys::ERROR_FILE_NOT_FOUND | sys::ERROR_PATH_NOT_FOUND)) {
        let _ = file::rename(FRESH, KEPT);
    }
}

/// Keep `bytes`, which begin with `head`. Without a place for them typing
/// goes on all the same. Looked at each time: a newer engine may have run
/// since.
pub fn write(head: &[u8], bytes: &[u8]) {
    if is_kept_from_us(head) { return; }
    if file::write_whole(FRESH, bytes).is_ok() { settle(); }
}

/// File `name` of at most `most` bytes, beside the engine.
pub fn beside(name: &str, most: usize) -> Result<Vec<u8>, alloc::string::String> {
    let engine = warpine_os2::process::program_file().map_err(|rc| alloc::format!("its own name: SYS{rc:04}"))?;
    let folder = engine.iter().rposition(|&b| b == b'\\').map_or(0, |i| i + 1);
    file::read_whole(&[&engine[..folder], name.as_bytes()].concat(), most).map_err(|rc| alloc::format!("{name}: SYS{rc:04}"))
}
