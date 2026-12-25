// SPDX-License-Identifier: GPL-3.0-or-later

//! What a program's process and the graphics process say to each other
//! (ADR-0217).
//!
//! **The link** is a `SOCK_SEQPACKET` socket. The client says [`Hello`]
//! with the descriptor of a buffer in shared memory (a sealed memfd of
//! [`BUFFER_COLUMNS`] × [`BUFFER_ROWS`] words), and is answered by a
//! [`Hello`]. It writes a batch of calls there, one after the other, and
//! sends the batch's length; the server copies the batch out before it
//! reads any of it, runs the calls in order and answers with the last one's
//! [`Answer`], whose outputs it puts into the same buffer: the client copies
//! them out in turn. One batch is under way at a time, so neither side
//! trusts a position the other keeps in shared memory.
//!
//! **A call** is its ordinal in `VULKAN`, its length and its arguments as
//! [`super::layout`] writes them.
//!
//! **Handles** are numbers the server gives out, its own for each client:
//! none is a pointer, and one that names nothing, or something else than
//! the call wants, ends the client's link, as a broken message does. They
//! begin at the number the client's `Hello` asks for, so that a handle of a
//! process that is gone never names an object of the next one.

/// Raised with every change of the messages or the tables' meaning.
pub const VERSION: u32 = 3;

/// The buffer's size, as a pixmap's (`desktop::pixmap`): 1 MB.
pub const BUFFER_COLUMNS: u32 = 8192;
pub const BUFFER_ROWS: u32 = 32;
/// The longest batch, in bytes.
pub const MAX_BATCH: usize = BUFFER_COLUMNS as usize * BUFFER_ROWS as usize * 4;

/// The longest arguments of one call: a batch has its number and length too.
pub const MAX_CALL: usize = MAX_BATCH - 8;

/// A handle as the server numbers it; 0 is `VK_NULL_HANDLE`.
pub type Handle = u64;

fn u32_of(b: &[u8]) -> Option<u32> { Some(u32::from_le_bytes(b.try_into().ok()?)) }
fn u64_of(b: &[u8]) -> Option<u64> { Some(u64::from_le_bytes(b.try_into().ok()?)) }

/// Both sides' first packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hello {
    pub version: u32,
    /// The client's first handle; the server's answer repeats it.
    pub first: Handle,
}

impl Hello {
    pub fn encode(&self) -> Vec<u8> { [&self.version.to_le_bytes()[..], &self.first.to_le_bytes()].concat() }
    pub fn decode(b: &[u8]) -> Option<Hello> {
        let (version, first) = b.split_at_checked(4)?;
        Some(Hello { version: u32_of(version)?, first: u64_of(first)? })
    }
}

/// The packet that says a batch of `bytes` bytes is in the buffer.
pub fn run(bytes: usize) -> Vec<u8> { (bytes as u64).to_le_bytes().to_vec() }
pub fn run_length(packet: &[u8]) -> Option<usize> { usize::try_from(u64_of(packet)?).ok().filter(|&n| n <= MAX_BATCH) }

/// Add call `ordinal` to `batch`.
pub fn add(batch: &mut Vec<u8>, ordinal: u32, arguments: &[u8]) {
    batch.extend_from_slice(&ordinal.to_le_bytes());
    batch.extend_from_slice(&(arguments.len() as u32).to_le_bytes());
    batch.extend_from_slice(arguments);
}

/// The calls of `batch`: their ordinals and arguments.
pub fn calls(mut batch: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut calls = Vec::new();
    while !batch.is_empty() {
        let (ordinal, rest) = batch.split_at_checked(4)?;
        let (length, rest) = rest.split_at_checked(4)?;
        let (arguments, rest) = rest.split_at_checked(u32_of(length)? as usize)?;
        calls.push((u32_of(ordinal)?, arguments));
        batch = rest;
    }
    Some(calls)
}

/// The most bytes of outputs an answer has.
pub const MAX_OUTPUTS: usize = MAX_BATCH;

/// What a call came to: its result (a `VkResult` sign-extended) and how
/// many bytes of outputs ([`super::layout::answer`]) are in the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Answer {
    pub value: u64,
    /// Past every handle given out so far.
    pub next: Handle,
    pub outputs: usize,
}

impl Answer {
    pub fn encode(&self) -> Vec<u8> { [self.value, self.next, self.outputs as u64].iter().flat_map(|v| v.to_le_bytes()).collect() }
    pub fn decode(b: &[u8]) -> Option<Answer> {
        let (value, rest) = b.split_at_checked(8)?;
        let (next, outputs) = rest.split_at_checked(8)?;
        let outputs = usize::try_from(u64_of(outputs)?).ok().filter(|&n| n <= MAX_OUTPUTS)?;
        Some(Answer { value: u64_of(value)?, next: u64_of(next)?, outputs })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_comes_back_as_it_was_and_a_damaged_one_does_not() {
        let mut batch = Vec::new();
        for (o, a) in [(1, &b"abc"[..]), (7, b""), (u32::MAX, b"z")] { add(&mut batch, o, a); }
        assert_eq!(calls(&batch), Some(vec![(1, &b"abc"[..]), (7, b""), (u32::MAX, b"z")]));
        assert_eq!(calls(&batch[..batch.len() - 1]), None);
        assert_eq!(calls(&[1, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF]), None, "longer than what is there");
        let hello = Hello { version: 3, first: 9 };
        assert_eq!(Hello::decode(&hello.encode()), Some(hello));
        assert_eq!(Hello::decode(&hello.encode()[1..]), None);
        let answer = Answer { value: -4i64 as u64, next: 7, outputs: 2 };
        assert_eq!(Answer::decode(&answer.encode()), Some(answer));
        assert_eq!(Answer::decode(&Answer { outputs: MAX_OUTPUTS + 1, ..answer }.encode()), None, "more than the buffer holds");
        assert_eq!((run_length(&run(MAX_BATCH)), run_length(&run(MAX_BATCH + 1))), (Some(MAX_BATCH), None));
    }
}
