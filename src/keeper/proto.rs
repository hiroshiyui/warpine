// SPDX-License-Identifier: GPL-3.0-or-later

//! What the desktop server and its process keeper say to each other
//! (ADR-0231), a packet each, little-endian and strictly decoded.

use crate::loader::session_threads::Identity;

/// The most rows of one packet, and the longest text in one.
pub const ROWS_TO_A_PACKET: usize = 32;
pub const MAX_NAME: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// `XCPT_SIGNAL_KILLPROC`: the program may end in order.
    Asked = 0,
    /// At once.
    Forced = 1,
}

/// What the server asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// The session's processes, answered with one [`Reply`] or more.
    List,
    /// End one, which is not answered: the next list shows it.
    End { who: Identity, how: How },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Program = 0,
    /// A part of Warpine, which cannot be ended here.
    Service = 1,
}

/// A process of the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub who: Identity,
    /// The host process that started it, listed or not.
    pub parent: u32,
    pub kind: Kind,
    /// Its OS/2 process ID, 0 for a service.
    pub os2pid: u32,
    /// Its OS/2 threads, 0 for a service.
    pub threads: u32,
    /// What it alone keeps in memory, in KB: no file's pages.
    pub memory: u64,
    /// Its share of one processor since the last list, in thousandths.
    pub cpu: u32,
    pub name: String,
    /// The ID of its package, empty without one.
    pub package: String,
    /// The same for all processes of a package that run together, started
    /// once; 0 for one of no package.
    pub run: u64,
}

/// A part of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub last: bool,
    pub rows: Vec<Row>,
}

const LIST: u8 = b'L';
const END: u8 = b'E';
const ROWS: u8 = b'R';

/// A packet that says nothing known.
#[derive(Debug, PartialEq, Eq)]
pub struct Malformed;

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("a malformed packet") }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Malformed> {
        let (head, rest) = self.0.split_at_checked(n).ok_or(Malformed)?;
        self.0 = rest;
        Ok(head)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Malformed> { self.take(N)?.try_into().map_err(|_| Malformed) }
    fn u8(&mut self) -> Result<u8, Malformed> { Ok(u8::from_le_bytes(self.array()?)) }
    fn u32(&mut self) -> Result<u32, Malformed> { Ok(u32::from_le_bytes(self.array()?)) }
    fn u64(&mut self) -> Result<u64, Malformed> { Ok(u64::from_le_bytes(self.array()?)) }
    fn who(&mut self) -> Result<Identity, Malformed> { Ok(Identity { pid: self.u32()?, start: self.u64()? }) }
    fn text(&mut self) -> Result<String, Malformed> {
        let n = usize::from(self.u8()?);
        if n > MAX_NAME { return Err(Malformed); }
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| Malformed)
    }
    fn end(self) -> Result<(), Malformed> { if self.0.is_empty() { Ok(()) } else { Err(Malformed) } }
}

fn put_who(out: &mut Vec<u8>, who: Identity) {
    out.extend(who.pid.to_le_bytes());
    out.extend(who.start.to_le_bytes());
}

/// `text`, cut to [`MAX_NAME`] bytes at a character.
fn put_text(out: &mut Vec<u8>, text: &str) {
    let text = &text[..text.floor_char_boundary(MAX_NAME)];
    out.push(text.len() as u8);
    out.extend(text.as_bytes());
}

impl Request {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            Request::List => vec![LIST],
            Request::End { who, how } => {
                let mut out = vec![END, *how as u8];
                put_who(&mut out, *who);
                out
            }
        }
    }

    pub fn decode(packet: &[u8]) -> Result<Request, Malformed> {
        let mut r = Reader(packet);
        let request = match r.u8()? {
            LIST => Request::List,
            END => {
                let how = match r.u8()? { 0 => How::Asked, 1 => How::Forced, _ => return Err(Malformed) };
                Request::End { how, who: r.who()? }
            }
            _ => return Err(Malformed),
        };
        r.end()?;
        Ok(request)
    }
}

impl Reply {
    /// The packets that say `rows`: one at least.
    pub fn list(mut rows: Vec<Row>) -> Vec<Reply> {
        let mut out = Vec::new();
        while rows.len() > ROWS_TO_A_PACKET {
            let rest = rows.split_off(ROWS_TO_A_PACKET);
            out.push(Reply { last: false, rows: std::mem::replace(&mut rows, rest) });
        }
        out.push(Reply { last: true, rows });
        out
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![ROWS, u8::from(self.last), self.rows.len() as u8];
        for row in &self.rows {
            put_who(&mut out, row.who);
            out.push(row.kind as u8);
            for v in [row.parent, row.os2pid, row.threads, row.cpu] { out.extend(v.to_le_bytes()); }
            out.extend(row.memory.to_le_bytes());
            put_text(&mut out, &row.name);
            put_text(&mut out, &row.package);
            out.extend(row.run.to_le_bytes());
        }
        out
    }

    pub fn decode(packet: &[u8]) -> Result<Reply, Malformed> {
        let mut r = Reader(packet);
        if r.u8()? != ROWS { return Err(Malformed); }
        let last = match r.u8()? { 0 => false, 1 => true, _ => return Err(Malformed) };
        let n = usize::from(r.u8()?);
        if n > ROWS_TO_A_PACKET { return Err(Malformed); }
        let rows = (0..n).map(|_| {
            let who = r.who()?;
            let kind = match r.u8()? { 0 => Kind::Program, 1 => Kind::Service, _ => return Err(Malformed) };
            let (parent, os2pid, threads, cpu) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
            Ok(Row { who, kind, parent, os2pid, threads, cpu, memory: r.u64()?, name: r.text()?, package: r.text()?, run: r.u64()? })
        }).collect::<Result<_, _>>()?;
        r.end()?;
        Ok(Reply { last, rows })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32) -> Row {
        Row { who: Identity { pid, start: 1 << 40 }, parent: 9, kind: Kind::Program, os2pid: 5, threads: 2, memory: 1 << 33, cpu: 1500,
              name: "EDIT.EXE".into(), package: "org.example.edit".into(), run: 77 }
    }

    #[test]
    fn what_is_said_is_read_as_said() {
        let who = Identity { pid: 4_000_000, start: u64::MAX };
        for r in [Request::List, Request::End { who, how: How::Asked }, Request::End { who, how: How::Forced }] {
            let packet = r.encode();
            assert_eq!(Request::decode(&packet), Ok(r));
            assert_eq!(Request::decode(&packet[..packet.len() - 1]), Err(Malformed));
            assert_eq!(Request::decode(&[&packet[..], b"x"].concat()), Err(Malformed));
        }
        let r = Reply { last: true, rows: vec![row(1), Row { kind: Kind::Service, package: String::new(), ..row(2) }] };
        let packet = r.encode();
        assert_eq!(Reply::decode(&packet), Ok(r));
        for n in 0..packet.len() { assert_eq!(Reply::decode(&packet[..n]), Err(Malformed), "{n}"); }
        assert_eq!(Reply::decode(&[&packet[..], b"x"].concat()), Err(Malformed));
        assert_eq!(Request::decode(&[END, 2]), Err(Malformed));
        assert_eq!(Reply::decode(&[ROWS, 1, 33]), Err(Malformed));
    }

    #[test]
    fn a_long_list_comes_in_parts_and_a_long_name_is_cut() {
        let parts = Reply::list((1..=70).map(row).collect());
        assert_eq!(parts.iter().map(|p| (p.rows.len(), p.last)).collect::<Vec<_>>(), [(32, false), (32, false), (6, true)]);
        assert_eq!(parts.iter().flat_map(|p| &p.rows).map(|r| r.who.pid).collect::<Vec<_>>(), (1..=70).collect::<Vec<_>>());
        assert_eq!(Reply::list(Vec::new()), [Reply { last: true, rows: Vec::new() }]);
        assert_eq!(Reply::list((1..=32).map(row).collect()).len(), 1);
        let long = Reply { last: true, rows: vec![Row { name: "あ".repeat(100), ..row(1) }] };
        assert_eq!(Reply::decode(&long.encode()).unwrap().rows[0].name, "あ".repeat(42));
    }
}
