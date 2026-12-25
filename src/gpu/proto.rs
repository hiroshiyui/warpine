// SPDX-License-Identifier: GPL-3.0-or-later

//! What a program's process and the graphics process say to each other
//! (ADR-0217).
//!
//! **The link** is a `SOCK_SEQPACKET` socket. The client says [`Hello`]
//! with the descriptor of a buffer in shared memory (a sealed memfd of
//! [`BUFFER_COLUMNS`] × [`BUFFER_ROWS`] words), and is answered by a
//! [`Hello`]. It writes a batch of [`Call`]s there, one after the other,
//! and sends a [`Run`] with its length; the server copies the batch out
//! before it reads any of it, runs the calls in order and answers with the
//! last one's [`Reply`]. One batch is under way at a time, so neither side
//! trusts a position the other keeps in shared memory.
//!
//! **Handles** are numbers the server gives out, its own for each client:
//! none is a pointer, and one that names nothing, or something else than
//! the call wants, ends the client's link, as a broken message does.

use super::wire::{self, message, Malformed, Wire};

/// Raised with every change of the messages.
pub const VERSION: u32 = 1;

/// The buffer's size, as a pixmap's (`desktop::pixmap`): 1 MB.
pub const BUFFER_COLUMNS: u32 = 8192;
pub const BUFFER_ROWS: u32 = 32;
/// The longest batch, in bytes.
pub const MAX_BATCH: usize = BUFFER_COLUMNS as usize * BUFFER_ROWS as usize * 4;

/// A Vulkan handle, as the server numbers it; 0 is `VK_NULL_HANDLE`.
pub type Handle = u64;

message! {
    /// Both sides' first packet.
    struct Hello { version: u32 }
}

message! {
    /// A batch of `bytes` bytes of calls is in the buffer.
    struct Run { bytes: u32 }
}

message! {
    /// `VkInstanceCreateInfo` with its `VkApplicationInfo`.
    struct NewInstance {
        application: Option<String>,
        application_version: u32,
        engine: Option<String>,
        engine_version: u32,
        api_version: u32,
    }
}

message! {
    /// A call, named as Vulkan names it.
    enum Call {
        1 = InstanceVersion,
        2 = CreateInstance(NewInstance),
        3 = DestroyInstance { instance: Handle },
        4 = PhysicalDevices { instance: Handle },
        5 = DeviceProperties { device: Handle },
    }
}

message! {
    /// What a call came to.
    enum Reply {
        /// A `VkResult`: `VK_SUCCESS` for a call that has none.
        1 = Result(i32),
        2 = Number(u32),
        3 = Handle(Handle),
        4 = Handles(Vec<Handle>),
        /// A Vulkan structure without pointers, or several, as the
        /// program's own compiler lays them out: both are x86-64's.
        5 = Bytes(Vec<u8>),
    }
}

impl Call {
    /// Add this call to `batch`.
    pub fn add_to(&self, batch: &mut Vec<u8>) { self.put(batch); }
}

/// The calls of `batch`.
pub fn calls(mut batch: &[u8]) -> Result<Vec<Call>, Malformed> {
    let mut calls = Vec::new();
    while !batch.is_empty() { calls.push(Call::get(&mut batch)?); }
    Ok(calls)
}

pub fn encode<T: Wire>(v: &T) -> Vec<u8> { wire::encode(v) }
pub fn decode<T: Wire>(bytes: &[u8]) -> Result<T, Malformed> { wire::decode(bytes) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_comes_back_as_it_was() {
        let sent = vec![
            Call::InstanceVersion,
            Call::CreateInstance(NewInstance { application: Some("a".into()), application_version: 1, engine: None, engine_version: 2, api_version: 3 }),
            Call::PhysicalDevices { instance: 1 }, Call::DeviceProperties { device: 2 }, Call::DestroyInstance { instance: u64::MAX },
        ];
        let mut batch = Vec::new();
        for c in &sent { c.add_to(&mut batch); }
        assert_eq!(calls(&batch), Ok(sent));
        assert_eq!(calls(&batch[..batch.len() - 1]), Err(Malformed));
        assert_eq!(calls(&[0xFF]), Err(Malformed), "no such call");
        for r in [Reply::Result(-4), Reply::Number(7), Reply::Handle(9), Reply::Handles(vec![1, 2]), Reply::Bytes(vec![3; 9])] {
            assert_eq!(decode(&encode(&r)), Ok(r));
        }
    }
}
