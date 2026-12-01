// SPDX-License-Identifier: GPL-3.0-or-later
//
//! The command list of OS/2 1.x's `DosFileIO` (16-bit DOSCALLS 186): a
//! program's bytes, parsed here without any loader state (the `fileio16`
//! fuzz target builds this file alone).
//!
//! After the 1.x reference's `DosFileIO` as EDM/2 gives it (Open Watcom's
//! `bsedos.h` has only the `FIO_*` command numbers; the layouts below are
//! Warpine's reading, unverified): commands follow one another, each
//! starting with its USHORT `usCmd`:
//! - `FIO_LOCK` (0): `cLockCnt` USHORT, `TimeOut` ULONG, then `cLockCnt`
//!   `FIOLOCKREC`s (`fShare` USHORT, `cbStart`, `cbLength` ULONGs);
//! - `FIO_UNLOCK` (1): `cUnlockCnt` USHORT, then `FIOUNLOCKREC`s
//!   (`cbStart`, `cbLength`);
//! - `FIO_SEEK` (2): `fsMethod` USHORT, `cbDistance` LONG, `cbNewPosition`
//!   ULONG (written back);
//! - `FIO_READ` / `FIO_WRITE` (3 / 4): `pbBuffer` a far pointer,
//!   `cbBufferLen` USHORT, `cbActualLen` USHORT (written back).

/// One command; `at` fields are offsets into the list of the fields the
/// call writes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileIoCmd {
    Lock { timeout: u32, ranges: Vec<(u16, u32, u32)> },
    Unlock { ranges: Vec<(u32, u32)> },
    Seek { method: u16, distance: i32, new_position_at: usize },
    Read { buffer: u32, len: u16, actual_at: usize },
    Write { buffer: u32, len: u16, actual_at: usize },
}

/// Commands a list holds at most, and lock records a command.
pub const MAX_COMMANDS: usize = 1024;
pub const MAX_RECORDS: usize = 256;

fn u16_at(b: &[u8], at: usize) -> Option<u16> { b.get(at..at + 2).map(|x| u16::from_le_bytes([x[0], x[1]])) }
fn u32_at(b: &[u8], at: usize) -> Option<u32> { b.get(at..at + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]])) }

/// The commands of `list`, each with its offset; `Err(offset)` names the
/// command that does not parse.
pub fn parse_file_io(list: &[u8]) -> Result<Vec<(usize, FileIoCmd)>, usize> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < list.len() {
        if out.len() >= MAX_COMMANDS { return Err(at); }
        let start = at;
        let cmd = u16_at(list, at).ok_or(start)?;
        at += 2;
        let parsed = match cmd {
            0 | 1 => {
                let n = usize::from(u16_at(list, at).ok_or(start)?);
                at += 2;
                if n > MAX_RECORDS { return Err(start); }
                if cmd == 0 {
                    let timeout = u32_at(list, at).ok_or(start)?;
                    at += 4;
                    let mut ranges = Vec::with_capacity(n);
                    for _ in 0..n {
                        ranges.push((u16_at(list, at).ok_or(start)?, u32_at(list, at + 2).ok_or(start)?, u32_at(list, at + 6).ok_or(start)?));
                        at += 10;
                    }
                    FileIoCmd::Lock { timeout, ranges }
                } else {
                    let mut ranges = Vec::with_capacity(n);
                    for _ in 0..n {
                        ranges.push((u32_at(list, at).ok_or(start)?, u32_at(list, at + 4).ok_or(start)?));
                        at += 8;
                    }
                    FileIoCmd::Unlock { ranges }
                }
            }
            2 => {
                let method = u16_at(list, at).ok_or(start)?;
                let distance = u32_at(list, at + 2).ok_or(start)? as i32;
                u32_at(list, at + 6).ok_or(start)?;
                let c = FileIoCmd::Seek { method, distance, new_position_at: at + 6 };
                at += 10;
                c
            }
            3 | 4 => {
                let buffer = u32_at(list, at).ok_or(start)?;
                let len = u16_at(list, at + 4).ok_or(start)?;
                u16_at(list, at + 6).ok_or(start)?;
                let actual_at = at + 6;
                at += 8;
                if cmd == 3 { FileIoCmd::Read { buffer, len, actual_at } } else { FileIoCmd::Write { buffer, len, actual_at } }
            }
            _ => return Err(start),
        };
        out.push((start, parsed));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_every_command() {
        let mut l = Vec::new();
        l.extend([0u8, 0, 1, 0]); l.extend(100u32.to_le_bytes()); l.extend([1u8, 0]); l.extend(0u32.to_le_bytes()); l.extend(10u32.to_le_bytes());
        l.extend([2u8, 0, 0, 0]); l.extend(5i32.to_le_bytes()); l.extend(0u32.to_le_bytes());
        l.extend([4u8, 0]); l.extend(0x0087_0010u32.to_le_bytes()); l.extend([3u8, 0, 0, 0]); // len 3, actual 0
        l.extend([1u8, 0, 1, 0]); l.extend(0u32.to_le_bytes()); l.extend(10u32.to_le_bytes());
        let cmds = parse_file_io(&l).unwrap();
        assert_eq!(cmds[0], (0, FileIoCmd::Lock { timeout: 100, ranges: vec![(1, 0, 10)] }));
        assert_eq!(cmds[1], (18, FileIoCmd::Seek { method: 0, distance: 5, new_position_at: 26 }));
        assert_eq!(cmds[2], (30, FileIoCmd::Write { buffer: 0x0087_0010, len: 3, actual_at: 38 }));
        assert_eq!(cmds[3], (40, FileIoCmd::Unlock { ranges: vec![(0, 10)] }));
        assert_eq!(parse_file_io(&l[..20]), Err(18), "a cut seek command");
        assert_eq!(parse_file_io(&[9, 0]), Err(0), "no such command");
    }
}
