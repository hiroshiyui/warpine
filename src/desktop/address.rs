// SPDX-License-Identifier: GPL-3.0-or-later

//! The address of a session's server that no package may reach by itself
//! (ADR-0167 amendment): an abstract socket name with 128 random bits, kept
//! in a file of the services directory. Who starts the server chooses it. A
//! package's process can neither read the file nor, by its Landlock scope,
//! connect: it has only the links opened before its sandbox closed.

use std::io::{Error, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

/// A server's address file, and what its addresses begin with.
pub struct Address {
    pub file: &'static str,
    pub prefix: &'static str,
}

impl Address {
    /// A new address.
    pub fn new_one(&self) -> std::io::Result<String> {
        let mut bits = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bits)?;
        Ok(format!("{}{}", self.prefix, bits.iter().map(|b| format!("{b:02x}")).collect::<String>()))
    }

    /// The address in `dir`, checked to be one of ours.
    pub fn read(&self, dir: &Path) -> std::io::Result<String> {
        let text = std::fs::read_to_string(dir.join(self.file))?;
        let a = text.trim();
        let ok = a.strip_prefix(self.prefix).is_some_and(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        if !ok { return Err(Error::other(format!("a bad address in {}", self.file))); }
        Ok(a.to_string())
    }

    /// Write `address` in `dir` (mode 0600, whole: written aside, then
    /// renamed).
    pub fn write(&self, dir: &Path, address: &str) -> std::io::Result<()> {
        let tmp = dir.join(format!("{}.{}", self.file, std::process::id()));
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600)
            .custom_flags(libc::O_NOFOLLOW).open(&tmp)?;
        f.write_all(address.as_bytes())?;
        std::fs::rename(&tmp, dir.join(self.file))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_kept_and_a_bad_one_refused() {
        let dir = tempfile::tempdir().unwrap();
        let place = Address { file: "x.address", prefix: "warpine-x-" };
        let one = place.new_one().unwrap();
        assert_ne!(one, place.new_one().unwrap());
        place.write(dir.path(), &one).unwrap();
        assert_eq!(place.read(dir.path()).unwrap(), one);
        assert!(Address { prefix: "warpine-y-", ..place }.read(dir.path()).is_err(), "another server's");
        std::fs::write(dir.path().join("x.address"), "warpine-x-nothex").unwrap();
        assert!(Address { file: "x.address", prefix: "warpine-x-" }.read(dir.path()).is_err());
    }
}
