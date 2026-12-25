// SPDX-License-Identifier: GPL-3.0-or-later

//! How a Vulkan call goes from the program to the graphics process and
//! back (ADR-0217). Vulkan's structures are the same in WE code and in the
//! host's x86-64 code, so their bytes go as they are; what cannot, the
//! pointers and the handles in them, the generated tables
//! ([`super::tables`], from Khronos' registry) name.
//!
//! **There** ([`gather`]): each argument in order. A value or a handle is
//! 8 bytes. What a pointer names is a byte 1 and then its elements' bytes,
//! followed by what the pointers of each element name, in the same way; a
//! null pointer is a byte 0. How many elements there are is not sent: the
//! reader counts as the writer did, by a value or a member that is.
//!
//! **In the graphics process** ([`rebuild`]) everything is copied into
//! memory of its own. Every pointer is replaced by one into that memory and
//! every handle by the driver's, so no address of the program's and no
//! handle it was not given reaches a driver. An extension of a structure
//! (`pNext`) that the tables do not have is left out by the program's side,
//! as the specification lets an implementation do.
//!
//! **Back** ([`answer`], [`scatter`]): for each output its elements. A
//! structure to fill in ([`Param::Fill`]) goes there as one to read does,
//! with the extensions the program wants filled; of each, all after its
//! `pNext` comes back, in the same order.

use ash::vk;

pub use vk::ObjectType as Kind;

/// What an array is made of.
#[derive(Debug)]
pub enum Elem {
    /// So many bytes, no pointer or handle among them.
    Bytes(usize),
    Handle(Kind),
    Struct(&'static Struct),
    /// A string the program ended with a NUL.
    Text,
}

/// How many elements a member's pointer names.
#[derive(Debug)]
pub enum Count {
    One,
    /// The `uint32_t` at this offset of the same structure.
    U32(usize),
    /// As [`Count::U32`] when the `VkSharingMode` at the second offset is
    /// `CONCURRENT`: else the pointer may be anything, and is not followed.
    Shared(usize, usize),
    /// The `size_t` at this offset.
    Size(usize),
    /// As many words as the `size_t` at this offset has bytes for.
    Words(usize),
    /// As many words as the `uint32_t` at this offset has bits for.
    Bits(usize),
    /// As [`Count::U32`] of the third when the enumeration at the first
    /// offset is one of the second: else the pointer is not followed.
    When(usize, &'static [i32], usize),
    /// As [`Count::U32`] of the third when the flags at the first offset
    /// have none of the second.
    Unless(usize, u32, usize),
}

/// The `VkDescriptorType`s whose descriptors `VkWriteDescriptorSet` takes
/// from `pImageInfo`, from `pBufferInfo` and from `pTexelBufferView`, and
/// those that may have immutable samplers.
pub const OF_IMAGES: &[i32] = &[
    vk::DescriptorType::SAMPLER.as_raw(), vk::DescriptorType::COMBINED_IMAGE_SAMPLER.as_raw(), vk::DescriptorType::SAMPLED_IMAGE.as_raw(),
    vk::DescriptorType::STORAGE_IMAGE.as_raw(), vk::DescriptorType::INPUT_ATTACHMENT.as_raw(),
];
pub const OF_BUFFERS: &[i32] = &[
    vk::DescriptorType::UNIFORM_BUFFER.as_raw(), vk::DescriptorType::STORAGE_BUFFER.as_raw(),
    vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC.as_raw(), vk::DescriptorType::STORAGE_BUFFER_DYNAMIC.as_raw(),
];
pub const OF_TEXELS: &[i32] = &[vk::DescriptorType::UNIFORM_TEXEL_BUFFER.as_raw(), vk::DescriptorType::STORAGE_TEXEL_BUFFER.as_raw()];
pub const OF_SAMPLERS: &[i32] = &[vk::DescriptorType::SAMPLER.as_raw(), vk::DescriptorType::COMBINED_IMAGE_SAMPLER.as_raw()];

impl Count {
    /// How many a structure's `bytes` say there are.
    fn of(&self, bytes: &[u8]) -> Option<usize> {
        match *self {
            Count::One => Some(1),
            Count::U32(at) => u32_at(bytes, at).map(|n| n as usize),
            Count::Shared(at, mode) if u32_at(bytes, mode)? == vk::SharingMode::CONCURRENT.as_raw() as u32 => u32_at(bytes, at).map(|n| n as usize),
            Count::Shared(..) => Some(0),
            Count::Size(at) => usize::try_from(u64_at(bytes, at)?).ok(),
            Count::Words(at) => usize::try_from(u64_at(bytes, at)?.div_ceil(4)).ok(),
            Count::Bits(at) => u32_at(bytes, at).map(|n| n.div_ceil(u32::BITS) as usize),
            Count::When(at, those, n) if those.contains(&(u32_at(bytes, at)? as i32)) => u32_at(bytes, n).map(|n| n as usize),
            Count::When(..) => Some(0),
            Count::Unless(at, flags, n) if u32_at(bytes, at)? & flags == 0 => u32_at(bytes, n).map(|n| n as usize),
            Count::Unless(..) => Some(0),
        }
    }
}

/// A member that does not go as it is.
#[derive(Debug)]
pub enum Member {
    Handle(Kind),
    /// A `VkImageLayout`.
    Layout,
    /// A structure with such members itself.
    Here(&'static Struct),
    Pointer(Elem, Count),
    /// A pointer Vulkan has ignored in cases this side does not tell apart
    /// (a pipeline's viewports when they are dynamic): it may be anything
    /// then, so one that names nothing of its kind goes as a null one.
    Loose(Elem, Count),
    /// A handle that may be ignored in the same way: one the client has not
    /// is a null one to the driver.
    LooseHandle(Kind),
}

#[derive(Debug)]
pub struct Struct {
    pub name: &'static str,
    pub size: usize,
    /// Its `sType`; it begins with that and `pNext` then.
    pub s_type: Option<vk::StructureType>,
    /// The members that do not go as they are, by their offsets.
    pub members: &'static [(usize, Member)],
    /// The structures that may extend it.
    pub chain: &'static [&'static Struct],
}

/// How many elements an argument's pointer names.
#[derive(Debug, Clone, Copy)]
pub enum Many {
    One,
    /// As this argument before it says, a `uint32_t`.
    Argument(usize),
    /// As this argument before it says, of 64 bits.
    Wide(usize),
    /// As the number that argument, a [`Param::Count`], points at.
    Counted(usize),
    /// As the `uint32_t` at this offset of the structure that argument
    /// points at.
    Member(usize, usize),
}

/// One argument of a call.
#[derive(Debug)]
pub enum Param {
    Value,
    /// A `float`, by its bits: it comes in a register of its own kind.
    Float,
    /// A `VkImageLayout`.
    Layout,
    Handle(Kind),
    /// A handle the call ends.
    Ends(Kind),
    In(Elem, Many),
    /// Handles the call ends.
    EndsMany(Kind, Many),
    Out(Elem, Many),
    /// As [`Param::Out`], of which the driver may leave parts as they are:
    /// it begins as the program has it.
    Over(Elem, Many),
    /// Structures the driver fills in, and those that extend them: nothing
    /// in them but `pNext` is a pointer.
    Fill(&'static Struct, Many),
    /// A `uint32_t`: the room of the array after it, and how many came.
    Count,
    /// As [`Param::Count`], a `size_t`.
    Size,
    /// Not passed on (the program's allocator).
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ret {
    /// `void`.
    Nothing,
    /// A `VkResult`.
    Result,
    /// A function's address, or a value.
    Value,
}

#[derive(Debug)]
pub struct Call {
    /// Its ordinal in `VULKAN`.
    pub ordinal: u32,
    pub name: &'static str,
    pub params: &'static [Param],
    pub ret: Ret,
}

impl Call {
    /// Whether the program waits for nothing of it: it goes with the next
    /// call that has an answer.
    pub fn is_silent(&self) -> bool {
        self.ret == Ret::Nothing && !self.params.iter().any(|p| matches!(p, Param::Out(..) | Param::Over(..) | Param::Fill(..) | Param::Count | Param::Size))
    }
}

/// Where `pNext` is, and the size of a pointer or a handle.
const NEXT: usize = 8;
const WORD: usize = 8;
/// The most structures that extend one.
const MAX_CHAIN: usize = 32;
/// Where a structure to fill in begins, after its `sType` and `pNext`.
const FILLED_FROM: usize = NEXT + WORD;
/// The most bytes an array sent has, and one that comes back: what the
/// buffer both sides share holds, beside the little that goes with it.
const MAX_IN: usize = super::proto::MAX_CALL;
pub const MAX_OUT: usize = super::proto::MAX_OUTPUTS - 4096;
/// The most structures one call fills in, without their extensions: a
/// driver has no more queue families or tools than that.
const MAX_FILLED: usize = 64;
/// The longest string.
const MAX_TEXT: usize = 4096;
/// Ends the list of a structure's extensions.
const NO_MORE: u8 = u8::MAX;

/// `VK_IMAGE_LAYOUT_PRESENT_SRC_KHR`, a layout only the program has: its
/// swapchain's images are ordinary ones in the graphics process.
const PRESENT_SRC: i32 = vk::ImageLayout::PRESENT_SRC_KHR.as_raw();

impl Elem {
    fn size(&self) -> usize {
        match self { Elem::Bytes(n) => *n, Elem::Handle(_) | Elem::Text => WORD, Elem::Struct(s) => s.size }
    }
    /// The bytes of `n` elements, if so many are taken.
    fn bytes(&self, n: usize, most: usize) -> Option<usize> { n.checked_mul(self.size()).filter(|&b| b <= most) }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> { Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?)) }
fn u64_at(b: &[u8], at: usize) -> Option<u64> { Some(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?)) }

// ── The program's side ───────────────────────────────────────────────────────

/// The program's memory.
pub trait Memory {
    fn read(&self, at: u64, len: usize) -> Option<Vec<u8>>;
    /// The string at `at`, without its NUL.
    fn text(&self, at: u64) -> Option<Vec<u8>>;
    fn write(&self, at: u64, bytes: &[u8]) -> bool;
}

/// Memory of one buffer, as a program's: for the calls Warpine makes
/// itself, and for tests.
pub struct Buffer(std::cell::RefCell<Vec<u8>>);

impl Buffer {
    /// The address of its first byte.
    pub const BASE: u64 = 0x1000;
    pub fn new(bytes: usize) -> Buffer { Buffer(std::cell::RefCell::new(vec![0; bytes])) }
    fn range(at: u64, len: usize) -> Option<std::ops::Range<usize>> {
        let start = usize::try_from(at.checked_sub(Self::BASE)?).ok()?;
        Some(start..start.checked_add(len)?)
    }
}

impl Memory for Buffer {
    fn read(&self, at: u64, len: usize) -> Option<Vec<u8>> { Some(self.0.borrow().get(Self::range(at, len)?)?.to_vec()) }
    fn text(&self, at: u64) -> Option<Vec<u8>> {
        let all = self.0.borrow();
        let from = all.get(Self::range(at, 0)?.start..)?;
        Some(from[..from.iter().position(|&b| b == 0)?].to_vec())
    }
    fn write(&self, at: u64, bytes: &[u8]) -> bool {
        let Some(range) = Self::range(at, bytes.len()) else { return false };
        self.0.borrow_mut().get_mut(range).map(|to| to.copy_from_slice(bytes)).is_some()
    }
}

/// Where a call's outputs go: the program's pointers and the bytes each has
/// room for.
#[derive(Debug, Default)]
pub struct Outputs(Vec<(u64, usize)>);

/// Why a call is not sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// A pointer is no memory of the program's, or of another kind.
    Unreadable,
    /// It names more than one message holds.
    TooLong,
}

/// A message as it grows: never longer than [`MAX_IN`], but for the few
/// bytes that no array brings.
struct Message { bytes: Vec<u8>, too_long: bool }

impl Message {
    fn push(&mut self, b: u8) { self.bytes.push(b); }
    fn extend_from_slice(&mut self, b: &[u8]) { self.bytes.extend_from_slice(b); }
    /// Whether `more` bytes find room.
    fn fits(&mut self, more: usize) -> Option<()> {
        self.too_long |= more > MAX_IN.saturating_sub(self.bytes.len()) || self.bytes.len() > MAX_IN;
        (!self.too_long).then_some(())
    }
    /// The bytes of `n` elements, if they find room.
    fn room_for(&mut self, elem: &Elem, n: usize) -> Option<usize> {
        let bytes = n.saturating_mul(elem.size());
        self.fits(bytes).map(|()| bytes)
    }
}

/// The arguments `args` of `call` as they are sent.
pub fn gather(call: &Call, args: &[u64], memory: &dyn Memory) -> Result<(Vec<u8>, Outputs), Refused> {
    let mut out = Message { bytes: Vec::with_capacity(64), too_long: false };
    let mut outputs = Outputs::default();
    match gather_arguments(call, args, memory, &mut out, &mut outputs).and_then(|()| out.fits(0)) {
        Some(()) => Ok((out.bytes, outputs)),
        None if out.too_long => Err(Refused::TooLong),
        None => Err(Refused::Unreadable),
    }
}

fn gather_arguments(call: &Call, args: &[u64], memory: &dyn Memory, out: &mut Message, outputs: &mut Outputs) -> Option<()> {
    for (param, &arg) in call.params.iter().zip(args) {
        // As the reader does it (`rebuild`), but of the program's memory.
        let many = |many: &Many| match *many {
            Many::One => Some(1),
            Many::Argument(i) => Some(args[i] as u32 as usize),
            Many::Wide(i) => usize::try_from(args[i]).ok(),
            Many::Counted(i) if matches!(call.params[i], Param::Size) => usize::try_from(u64_at(&memory.read(args[i], WORD)?, 0)?).ok(),
            Many::Counted(i) => u32_at(&memory.read(args[i], 4)?, 0).map(|n| n as usize),
            Many::Member(i, at) => u32_at(&memory.read(args[i].checked_add(at as u64)?, 4)?, 0).map(|n| n as usize),
        };
        match param {
            Param::Nothing => {}
            Param::Value | Param::Float | Param::Layout | Param::Handle(_) | Param::Ends(_) => out.extend_from_slice(&arg.to_le_bytes()),
            Param::In(elem, m) => gather_array(elem, many(m)?, arg, memory, out)?,
            Param::EndsMany(kind, m) => gather_array(&Elem::Handle(*kind), many(m)?, arg, memory, out)?,
            Param::Out(elem, m) => {
                out.push(u8::from(arg != 0));
                let room = if arg == 0 { 0 } else { elem.size().checked_mul(many(m)?)? };
                // (An array that is counted is as long as what comes.)
                if room > MAX_OUT && !matches!(m, Many::Counted(_)) { return None; }
                outputs.0.push((arg, room));
            }
            Param::Over(elem, m) => {
                let n = many(m)?;
                gather_array(elem, n, arg, memory, out)?;
                outputs.0.push((arg, elem.bytes(n, MAX_OUT)?));
            }
            Param::Fill(s, m) => {
                out.push(u8::from(arg != 0));
                let n = if arg == 0 { 0 } else { many(m)?.min(MAX_FILLED) };
                for i in 0..n {
                    let at = arg.checked_add((i * s.size) as u64)?;
                    out.fits(s.size)?;
                    let bytes = memory.read(at, s.size)?;
                    out.extend_from_slice(&bytes);
                    gather_struct(s, &bytes, memory, out)?;
                    outputs.0.push((at + FILLED_FROM as u64, s.size - FILLED_FROM));
                    for (ext, at) in chain(s, &bytes, memory)? { outputs.0.push((at + FILLED_FROM as u64, ext.size - FILLED_FROM)); }
                }
            }
            Param::Count => {
                out.push(u8::from(arg != 0));
                if arg != 0 { out.extend_from_slice(&memory.read(arg, 4)?); }
                outputs.0.push((arg, 4));
            }
            Param::Size => {
                out.push(u8::from(arg != 0));
                if arg != 0 { out.extend_from_slice(&memory.read(arg, WORD)?); }
                outputs.0.push((arg, WORD));
            }
        }
    }
    Some(())
}

fn gather_array(elem: &Elem, n: usize, at: u64, memory: &dyn Memory, out: &mut Message) -> Option<()> {
    if at == 0 || n == 0 { out.push(0); return Some(()); }
    out.push(1);
    if let Elem::Text = elem {
        // One string, or an array of pointers to them (`gather_struct`).
        return gather_text(at, memory, out);
    }
    let bytes = memory.read(at, out.room_for(elem, n)?)?;
    out.extend_from_slice(&bytes);
    if let Elem::Struct(s) = elem {
        for one in bytes.chunks(s.size) { gather_struct(s, one, memory, out)?; }
    }
    Some(())
}

fn gather_text(at: u64, memory: &dyn Memory, out: &mut Message) -> Option<()> {
    let text = memory.text(at).filter(|t| t.len() <= MAX_TEXT)?;
    // (Many names may be of one string.)
    out.fits(4 + text.len())?;
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&text);
    Some(())
}

/// What the members of structure `s`, whose bytes went before, point at.
fn gather_struct(s: &Struct, bytes: &[u8], memory: &dyn Memory, out: &mut Message) -> Option<()> {
    if s.s_type.is_some_and(|t| u32_at(bytes, 0) != Some(t.as_raw() as u32)) { return None; }
    for (at, member) in s.members {
        match member {
            Member::Handle(_) | Member::LooseHandle(_) | Member::Layout => {}
            Member::Here(inner) => gather_struct(inner, bytes.get(*at..at + inner.size)?, memory, out)?,
            Member::Pointer(Elem::Text, Count::U32(count)) => {
                let (n, list) = (u32_at(bytes, *count)? as usize, u64_at(bytes, *at)?);
                if n == 0 || list == 0 { out.push(0); continue; }
                out.push(1);
                for p in memory.read(list, out.room_for(&Elem::Text, n)?)?.chunks(WORD) { gather_text(u64_at(p, 0)?, memory, out)?; }
            }
            Member::Pointer(elem, count) => {
                let n = count.of(bytes)?;
                gather_array(elem, n, u64_at(bytes, *at)?, memory, out)?;
            }
            Member::Loose(elem, count) => {
                let (n, before) = (count.of(bytes)?, out.bytes.len());
                if gather_array(elem, n, u64_at(bytes, *at)?, memory, out).is_none() {
                    // What only finds no room may well count.
                    if out.too_long { return None; }
                    log::debug!("[gpu] {}: the pointer at {at} names nothing", s.name);
                    out.bytes.truncate(before);
                    out.push(0);
                }
            }
        }
    }
    if s.s_type.is_none() { return Some(()); }
    for (ext, at) in chain(s, bytes, memory)? {
        out.fits(ext.size)?;
        let mut bytes = memory.read(at, ext.size)?;
        out.push(s.chain.iter().position(|c| std::ptr::eq(*c, ext))? as u8);
        out.extend_from_slice(&bytes);
        // Its own list goes on where this one does.
        bytes.get_mut(NEXT..NEXT + WORD)?.fill(0);
        gather_struct(ext, &bytes, memory, out)?;
    }
    out.push(NO_MORE);
    Some(())
}

/// The structures that extend `s`, whose bytes are `bytes`, and where the
/// program has them; those the tables do not know are left out.
fn chain(s: &Struct, bytes: &[u8], memory: &dyn Memory) -> Option<Vec<(&'static Struct, u64)>> {
    let mut found = Vec::new();
    let mut next = u64_at(bytes, NEXT)?;
    for _ in 0..MAX_CHAIN {
        if next == 0 { break; }
        let head = memory.read(next, NEXT + WORD)?;
        match s.chain.iter().find(|c| c.s_type.map(|t| t.as_raw() as u32) == u32_at(&head, 0)) {
            Some(ext) => found.push((*ext, next)),
            None => log::debug!("[gpu] {}: an extension with sType {:?} is left out", s.name, u32_at(&head, 0)),
        }
        next = u64_at(&head, NEXT)?;
    }
    Some(found)
}

/// Put what came back (`data`) where the program wants it.
pub fn scatter(outputs: &Outputs, mut data: &[u8], memory: &dyn Memory) -> Option<()> {
    for &(at, room) in &outputs.0 {
        let n = u32_at(data, 0)? as usize;
        let bytes = data.get(4..4usize.checked_add(n)?)?;
        data = &data[4 + n..];
        if at != 0 && n != 0 && !memory.write(at, &bytes[..n.min(room)]) { return None; }
    }
    data.is_empty().then_some(())
}

// ── The graphics process's side ──────────────────────────────────────────────

/// A call's arguments as the driver takes them, and the memory they point
/// into.
#[derive(Default)]
pub struct Rebuilt {
    pub args: Vec<u64>,
    /// The client's handles among them, in the order they came.
    pub named: Vec<(Kind, u64)>,
    /// The client's handles the call ends.
    pub ended: Vec<u64>,
    /// 8-byte words, as aligned as any structure of Vulkan's.
    blocks: Vec<Vec<u64>>,
    /// The block of each output, in order; `None` for a null pointer.
    outputs: Vec<Option<usize>>,
    /// The block of each argument that points at one.
    inputs: Vec<Option<usize>>,
    /// The structures to fill in, in the order the program's side has them:
    /// the block, where in it and how many bytes.
    filled: Vec<(usize, usize, usize)>,
    /// The blocks of the extensions kept last, and their sizes.
    chained: Vec<(usize, usize)>,
}

/// A handle of the client's as the driver's; `None`: it has none such.
pub type Resolve<'a> = &'a dyn Fn(Kind, u64) -> Option<u64>;

fn take<'a>(from: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    let (head, rest) = from.split_at_checked(n)?;
    *from = rest;
    Some(head)
}
fn flag(from: &mut &[u8]) -> Option<bool> { match take(from, 1)? { [0] => Some(false), [1] => Some(true), _ => None } }
fn put(b: &mut [u8], at: usize, v: u64) -> Option<()> { b.get_mut(at..at.checked_add(8)?)?.copy_from_slice(&v.to_le_bytes()); Some(()) }

/// The arguments of `call` from what [`gather`] sent; `None` when it is
/// nothing that function sends, or names a handle the client has not.
pub fn rebuild(call: &Call, mut from: &[u8], resolve: Resolve) -> Option<Rebuilt> {
    let mut r = Rebuilt::default();
    for param in call.params {
        let mut block = None;
        let many = |r: &Rebuilt, many: &Many| match *many {
            Many::One => Some(1),
            Many::Argument(i) => Some(*r.args.get(i)? as u32 as usize),
            Many::Wide(i) => usize::try_from(*r.args.get(i)?).ok(),
            Many::Counted(i) | Many::Member(i, _) => {
                let at = if let Many::Member(_, at) = *many { at } else { 0 };
                let block = (*r.inputs.get(i)?)?;
                let bytes = bytemuck::cast_slice(&r.blocks[block]);
                if let Param::Size = call.params[i] { return usize::try_from(u64_at(bytes, at)?).ok(); }
                u32_at(bytes, at).map(|n| n as usize)
            }
        };
        let arg = match param {
            Param::Nothing => 0,
            Param::Value | Param::Float => u64_at(take(&mut from, 8)?, 0)?,
            Param::Layout => layout(u64_at(take(&mut from, 8)?, 0)? as u32 as i32) as u32 as u64,
            Param::Handle(kind) | Param::Ends(kind) => {
                let h = u64_at(take(&mut from, 8)?, 0)?;
                if let Param::Ends(_) = param { r.ended.push(h); }
                r.handle(*kind, h, resolve)?
            }
            Param::In(elem, m) => { let n = many(&r, m)?; block = r.array(elem, n, &mut from, resolve)?; r.address(block) }
            Param::EndsMany(kind, m) => {
                let (n, before) = (many(&r, m)?, r.named.len());
                block = r.array(&Elem::Handle(*kind), n, &mut from, resolve)?;
                let ended: Vec<u64> = r.named[before..].iter().map(|h| h.1).collect();
                r.ended.extend(ended);
                r.address(block)
            }
            Param::Out(elem, m) => {
                if flag(&mut from)? {
                    let n = many(&r, m)?;
                    block = Some(r.block(elem.bytes(n, MAX_OUT)?));
                }
                r.outputs.push(block);
                r.address(block)
            }
            Param::Over(elem, m) => {
                let n = many(&r, m)?;
                elem.bytes(n, MAX_OUT)?;
                block = r.array(elem, n, &mut from, resolve)?;
                r.outputs.push(block);
                r.address(block)
            }
            Param::Fill(s, m) => {
                if flag(&mut from)? {
                    let n = many(&r, m)?.min(MAX_FILLED);
                    let whole = r.block(n * s.size);
                    for i in 0..n {
                        let mut one = take(&mut from, s.size)?.to_vec();
                        r.chained.clear();
                        r.members(s, &mut one, &mut from, resolve)?;
                        let to = i * s.size;
                        bytemuck::cast_slice_mut::<u64, u8>(&mut r.blocks[whole])[to..to + s.size].copy_from_slice(&one);
                        r.filled.push((whole, to + FILLED_FROM, s.size - FILLED_FROM));
                        let chained = std::mem::take(&mut r.chained);
                        r.filled.extend(chained.iter().rev().map(|&(b, size)| (b, FILLED_FROM, size - FILLED_FROM)));
                    }
                    block = Some(whole);
                }
                r.address(block)
            }
            Param::Count => {
                if flag(&mut from)? {
                    let room = u32_at(take(&mut from, 4)?, 0)?;
                    let b = r.block(4);
                    // No more than an answer holds: the driver says
                    // VK_INCOMPLETE then, by its own rules.
                    r.blocks[b][0] = u64::from(room.min(room_of_next(call, r.inputs.len())));
                    block = Some(b);
                }
                r.outputs.push(block);
                r.address(block)
            }
            Param::Size => {
                if flag(&mut from)? {
                    let room = u64_at(take(&mut from, WORD)?, 0)?;
                    let b = r.block(WORD);
                    // (`vkGetPipelineCacheData`'s; see `vulkan::cut_cache`.)
                    r.blocks[b][0] = room.min(MAX_OUT as u64);
                    block = Some(b);
                }
                r.outputs.push(block);
                r.address(block)
            }
        };
        r.inputs.push(block);
        r.args.push(arg);
    }
    from.is_empty().then_some(r)
}

/// How many elements of the array that argument `i` counts come back.
fn room_of_next(call: &Call, i: usize) -> u32 {
    call.params.iter().find_map(|p| match p {
        Param::Out(elem, Many::Counted(c)) if *c == i => Some((MAX_OUT / elem.size()) as u32),
        Param::Fill(_, Many::Counted(c)) if *c == i => Some(MAX_FILLED as u32),
        _ => None,
    }).unwrap_or(0)
}

/// A layout as the driver knows it.
fn layout(raw: i32) -> i32 { if raw == PRESENT_SRC { vk::ImageLayout::GENERAL.as_raw() } else { raw } }

impl Rebuilt {
    /// A new block of `bytes` zeroed bytes.
    fn block(&mut self, bytes: usize) -> usize {
        self.blocks.push(vec![0; bytes.div_ceil(WORD).max(1)]);
        self.blocks.len() - 1
    }

    /// The address of a block, for the driver.
    fn address(&mut self, block: Option<usize>) -> u64 {
        block.map_or(0, |b| self.blocks[b].as_mut_ptr().expose_provenance() as u64)
    }

    fn handle(&mut self, kind: Kind, h: u64, resolve: Resolve) -> Option<u64> {
        let raw = resolve(kind, h)?;
        self.named.push((kind, h));
        Some(raw)
    }

    /// The bytes of the call's output `i`, `None` for a null pointer.
    pub fn output(&mut self, i: usize) -> Option<&mut [u8]> {
        let block = (*self.outputs.get(i)?)?;
        Some(bytemuck::cast_slice_mut(&mut self.blocks[block]))
    }

    /// Each structure the call fills in, from after its `pNext`, by its
    /// `sType`.
    pub fn filled(&mut self, mut change: impl FnMut(vk::StructureType, &mut [u8])) {
        for &(block, at, size) in &self.filled {
            let bytes = bytemuck::cast_slice_mut::<u64, u8>(&mut self.blocks[block]);
            let s_type = u32_at(bytes, at - FILLED_FROM).unwrap_or(0) as i32;
            change(vk::StructureType::from_raw(s_type), &mut bytes[at..at + size]);
        }
    }

    /// The words argument `i` points at; none for a null pointer or another
    /// kind of argument.
    pub fn input(&self, i: usize) -> &[u64] {
        self.inputs.get(i).copied().flatten().map_or(&[], |b| &self.blocks[b])
    }

    /// The `uint32_t` at `at` of what argument `i` points at; 0 when that is
    /// nothing.
    pub fn input_u32(&self, i: usize, at: usize) -> u32 { u32_at(bytemuck::cast_slice(self.input(i)), at).unwrap_or(0) }

    /// The elements of a pointer: `Some(None)` for a null one.
    fn array(&mut self, elem: &Elem, n: usize, from: &mut &[u8], resolve: Resolve) -> Option<Option<usize>> {
        if !flag(from)? { return Some(None); }
        if n == 0 { return None; }
        if let Elem::Text = elem { return self.text(from).map(Some); }
        let mut bytes = take(from, elem.bytes(n, MAX_IN)?)?.to_vec();
        match elem {
            Elem::Handle(kind) => for one in bytes.chunks_mut(WORD) {
                let raw = self.handle(*kind, u64_at(one, 0)?, resolve)?;
                put(one, 0, raw)?;
            },
            Elem::Struct(s) => for one in bytes.chunks_mut(s.size) { self.members(s, one, from, resolve)?; },
            Elem::Bytes(_) | Elem::Text => {}
        }
        Some(Some(self.keep(&bytes)))
    }

    /// `bytes` in a block of its own.
    fn keep(&mut self, bytes: &[u8]) -> usize {
        let b = self.block(bytes.len());
        bytemuck::cast_slice_mut::<u64, u8>(&mut self.blocks[b])[..bytes.len()].copy_from_slice(bytes);
        b
    }

    fn text(&mut self, from: &mut &[u8]) -> Option<usize> {
        let n = u32_at(take(from, 4)?, 0)? as usize;
        let text = take(from, n).filter(|t| n <= MAX_TEXT && !t.contains(&0))?;
        Some(self.keep(&[text, &[0]].concat()))
    }

    /// Make the members of one structure of the client's the driver's.
    fn members(&mut self, s: &Struct, bytes: &mut [u8], from: &mut &[u8], resolve: Resolve) -> Option<()> {
        if s.s_type.is_some_and(|t| u32_at(bytes, 0) != Some(t.as_raw() as u32)) { return None; }
        for (at, member) in s.members {
            match member {
                Member::Handle(kind) => { let raw = self.handle(*kind, u64_at(bytes, *at)?, resolve)?; put(bytes, *at, raw)?; }
                Member::LooseHandle(kind) => {
                    let h = u64_at(bytes, *at)?;
                    let raw = resolve(*kind, h);
                    self.named.push((*kind, raw.map_or(0, |_| h)));
                    put(bytes, *at, raw.unwrap_or(0))?;
                }
                Member::Layout => {
                    let known = layout(u32_at(bytes, *at)? as i32);
                    bytes.get_mut(*at..at + 4)?.copy_from_slice(&known.to_le_bytes());
                }
                Member::Here(inner) => self.members(inner, bytes.get_mut(*at..at + inner.size)?, from, resolve)?,
                Member::Pointer(Elem::Text, Count::U32(count)) => {
                    let n = u32_at(bytes, *count)? as usize;
                    let mut list = None;
                    if flag(from)? {
                        if n == 0 || n > from.len() { return None; }
                        let mut texts = Vec::with_capacity(n * WORD);
                        for _ in 0..n { let t = self.text(from)?; texts.extend_from_slice(&self.address(Some(t)).to_le_bytes()); }
                        list = Some(self.keep(&texts));
                    }
                    let address = self.address(list);
                    put(bytes, *at, address)?;
                }
                Member::Pointer(elem, count) | Member::Loose(elem, count) => {
                    let n = count.of(bytes)?;
                    let block = self.array(elem, n, from, resolve)?;
                    let address = self.address(block);
                    put(bytes, *at, address)?;
                }
            }
        }
        if s.s_type.is_none() { return Some(()); }
        let mut chain = Vec::new();
        loop {
            let i = take(from, 1)?[0];
            if i == NO_MORE { break; }
            let ext = s.chain.get(usize::from(i)).filter(|_| chain.len() < MAX_CHAIN)?;
            let mut one = take(from, ext.size)?.to_vec();
            put(&mut one, NEXT, 0)?;
            self.members(ext, &mut one, from, resolve)?;
            chain.push(one);
        }
        // From the last one, each names the one after it.
        let mut next = None;
        for mut one in chain.into_iter().rev() {
            let address = self.address(next);
            put(&mut one, NEXT, address)?;
            let block = self.keep(&one);
            self.chained.push((block, one.len()));
            next = Some(block);
        }
        let address = self.address(next);
        put(bytes, NEXT, address)
    }
}

/// What `call` gave, as it goes back: each output's bytes after their
/// number. `register` makes a new handle of the driver's the client's.
pub fn answer(call: &Call, r: &Rebuilt, register: &mut dyn FnMut(Kind, u64) -> u64) -> Vec<u8> {
    let mut data = Vec::new();
    let (mut outputs, mut filled) = (r.outputs.iter(), r.filled.iter());
    let bytes = |block: usize| bytemuck::cast_slice::<u64, u8>(&r.blocks[block]);
    // Of an array that a number counts, only so many came.
    let mut came = vec![None; call.params.len()];
    let mut here = true;
    for (i, param) in call.params.iter().enumerate() {
        if let Param::Fill(s, many) = param {
            // As many as the program's side has, those that did not come
            // with nothing in them. (A call fills in no other structures.)
            let came = match many { Many::Counted(c) => came[*c].unwrap_or(0), _ => usize::MAX };
            for &(block, at, size) in filled.by_ref() {
                let whole = r.inputs.get(i).copied().flatten();
                let first = Some(block) == whole;
                if first { here = (at - FILLED_FROM) / s.size < came; }
                let part = if here { &bytes(block)[at..at + size] } else { &[] };
                data.extend_from_slice(&(part.len() as u32).to_le_bytes());
                data.extend_from_slice(part);
            }
            continue;
        }
        let block = match param { Param::Out(..) | Param::Over(..) | Param::Count | Param::Size => outputs.next().copied().flatten(), _ => continue };
        let Some(block) = block else { data.extend_from_slice(&0u32.to_le_bytes()); continue };
        let whole = bytes(block);
        let part = match param {
            Param::Count => { came[i] = u32_at(whole, 0).map(|n| n as usize); whole[..4].to_vec() }
            Param::Size => { came[i] = u64_at(whole, 0).and_then(|n| usize::try_from(n).ok()); whole[..WORD].to_vec() }
            Param::Out(elem, many) | Param::Over(elem, many) => {
                let n = match many {
                    Many::Counted(c) => came[*c].unwrap_or(0),
                    Many::Argument(a) => r.args[*a] as u32 as usize,
                    Many::Wide(a) => r.args[*a] as usize,
                    _ => usize::MAX,
                };
                let n = if let Many::One = many { 1 } else { n.min(whole.len() / elem.size()) };
                let part = &whole[..n * elem.size()];
                match elem {
                    Elem::Handle(kind) => part.chunks(WORD).flat_map(|h| {
                        let raw = u64_at(h, 0).unwrap_or(0);
                        if raw == 0 { 0 } else { register(*kind, raw) }.to_le_bytes()
                    }).collect(),
                    _ => part.to_vec(),
                }
            }
            _ => continue,
        };
        data.extend_from_slice(&(part.len() as u32).to_le_bytes());
        data.extend_from_slice(&part);
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::tables;
    use std::ffi::{CStr, c_char};
    use std::mem::offset_of;

    fn call(name: &str) -> &'static Call { tables::CALLS.iter().find(|c| c.name == name).unwrap() }
    fn word(v: u64) -> [u8; 8] { v.to_le_bytes() }

    /// Handles of a test: the driver's is the client's times 16.
    fn times_16(_: Kind, h: u64) -> Option<u64> { (h < 100).then_some(h * 16) }

    /// A submission of two batches, one with an extension: structures in
    /// structures, handles and strings arrive, addresses of the driver's
    /// side in place of the program's.
    #[test]
    fn a_submission_arrives_whole() {
        let m = Buffer::new(4096);
        let at = |offset: usize| Buffer::BASE + offset as u64;
        let put = |offset: usize, bytes: &[u8]| assert!(m.write(at(offset), bytes));
        // Two semaphores, their stages, three command buffers.
        put(0x400, &[word(5), word(6)].concat());
        put(0x420, &[1u32.to_le_bytes(), 2u32.to_le_bytes()].concat());
        put(0x440, &[word(7), word(8), word(9)].concat());
        let first = 0;
        put(first, &vk::StructureType::SUBMIT_INFO.as_raw().to_le_bytes());
        put(first + offset_of!(vk::SubmitInfo, wait_semaphore_count), &2u32.to_le_bytes());
        put(first + offset_of!(vk::SubmitInfo, p_wait_semaphores), &word(at(0x400)));
        put(first + offset_of!(vk::SubmitInfo, p_wait_dst_stage_mask), &word(at(0x420)));
        let second = size_of::<vk::SubmitInfo>();
        put(second, &vk::StructureType::SUBMIT_INFO.as_raw().to_le_bytes());
        put(second + NEXT, &word(at(0x600)));
        put(second + offset_of!(vk::SubmitInfo, command_buffer_count), &3u32.to_le_bytes());
        put(second + offset_of!(vk::SubmitInfo, p_command_buffers), &word(at(0x440)));
        // An extension nobody knows, then a known one.
        put(0x600, &word(0x7FFF_0000));
        put(0x608, &word(at(0x620)));
        put(0x620, &vk::StructureType::PROTECTED_SUBMIT_INFO.as_raw().to_le_bytes());
        put(0x620 + offset_of!(vk::ProtectedSubmitInfo, protected_submit), &1u32.to_le_bytes());

        let (data, _) = gather(call("vkQueueSubmit"), &[3, 2, at(0), 4], &m).unwrap();
        let r = rebuild(call("vkQueueSubmit"), &data, &times_16).unwrap();
        assert_eq!((r.args[0], r.args[1], r.args[3]), (48, 2, 64));
        assert_eq!(r.named.iter().map(|n| n.1).collect::<Vec<_>>(), [3, 5, 6, 7, 8, 9, 4]);
        // SAFETY: what `rebuild` made for the call, `r` alive.
        unsafe {
            let s = std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<vk::SubmitInfo>(r.args[2] as usize), 2);
            let raw = |h: vk::Semaphore| vk::Handle::as_raw(h);
            assert_eq!((raw(*s[0].p_wait_semaphores), raw(*s[0].p_wait_semaphores.add(1))), (80, 96));
            assert_eq!((*s[0].p_wait_dst_stage_mask.add(1)).as_raw(), 2);
            assert!(s[0].p_next.is_null() && s[0].p_command_buffers.is_null());
            assert_eq!(vk::Handle::as_raw(*s[1].p_command_buffers.add(2)), 144);
            let ext = &*s[1].p_next.cast::<vk::ProtectedSubmitInfo>();
            assert_eq!((ext.s_type, ext.protected_submit, ext.p_next.is_null()), (vk::StructureType::PROTECTED_SUBMIT_INFO, 1, true));
        }
        // Every shorter message, and a handle the client has not, is refused.
        for n in 0..data.len() { assert!(rebuild(call("vkQueueSubmit"), &data[..n], &times_16).is_none(), "{n} bytes"); }
        assert!(rebuild(call("vkQueueSubmit"), &data, &|_, h| (h != 9).then_some(h)).is_none());
        // A pointer that is no memory, or a structure of another type, is not sent.
        assert!(gather(call("vkQueueSubmit"), &[3, 2, at(5000), 4], &m).is_err());
        put(second, &word(0));
        assert!(gather(call("vkQueueSubmit"), &[3, 2, at(0), 4], &m).is_err());
    }

    #[test]
    fn strings_arrive() {
        let m = Buffer::new(4096);
        let at = |offset: usize| Buffer::BASE + offset as u64;
        let put = |offset: usize, bytes: &[u8]| assert!(m.write(at(offset), bytes));
        put(0, &vk::StructureType::INSTANCE_CREATE_INFO.as_raw().to_le_bytes());
        put(offset_of!(vk::InstanceCreateInfo, p_application_info), &word(at(0x100)));
        put(offset_of!(vk::InstanceCreateInfo, enabled_extension_count), &2u32.to_le_bytes());
        put(offset_of!(vk::InstanceCreateInfo, pp_enabled_extension_names), &word(at(0x200)));
        put(0x100 + offset_of!(vk::ApplicationInfo, p_application_name), &word(at(0x300)));
        put(0x200, &[word(at(0x300)), word(at(0x310))].concat());
        put(0x300, b"one\0");
        put(0x310, b"two\0");
        // (VK_STRUCTURE_TYPE_APPLICATION_INFO is 0.)
        put(0x100, &[1]);
        let c = call("vkCreateInstance");
        assert!(gather(c, &[at(0), 0, at(0x400)], &m).is_err(), "a VkApplicationInfo without its sType");
        let (data, _) = gather(c, &[at(0), 0xBAD, at(0x400)], &{ put(0x100, &[0; 4]); m }).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        assert_eq!((r.args[1], r.output(0).unwrap().len()), (0, 8), "no allocator of the program's");
        // SAFETY: as above.
        unsafe {
            let info = &*std::ptr::with_exposed_provenance::<vk::InstanceCreateInfo>(r.args[0] as usize);
            let text = |p: *const c_char| CStr::from_ptr(p).to_str().unwrap();
            assert_eq!(text((*info.p_application_info).p_application_name), "one");
            assert_eq!(text(*info.pp_enabled_extension_names.add(1)), "two");
        }
    }

    /// The two-call idiom: the room goes there, what came goes back, no
    /// more than there was room for; handles are the client's own.
    #[test]
    fn an_array_comes_back() {
        let m = Buffer::new(256);
        let (count, list) = (Buffer::BASE, Buffer::BASE + 8);
        let c = call("vkEnumeratePhysicalDevices");
        m.write(count, &2u32.to_le_bytes());
        let (data, outputs) = gather(c, &[1, count, list], &m).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        assert_eq!(r.output(1).unwrap().len(), 16);
        r.output(1).unwrap()[8..].copy_from_slice(&word(77));
        let back = answer(c, &r, &mut |kind, raw| { assert_eq!((kind, raw), (Kind::PHYSICAL_DEVICE, 77)); 5 });
        scatter(&outputs, &back, &m).unwrap();
        assert_eq!(m.read(list, 16).unwrap(), [word(0), word(5)].concat());
        // Only asked how many: no array.
        let (data, outputs) = gather(c, &[1, count, 0], &m).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        assert_eq!((r.args[2], r.output(1).is_none()), (0, true));
        r.output(0).unwrap()[0] = 9;
        scatter(&outputs, &answer(c, &r, &mut |_, _| 0), &m).unwrap();
        assert_eq!(m.read(count, 4).unwrap(), 9u32.to_le_bytes());
        // A program that asks for more than an answer holds gets that many.
        m.write(count, &u32::MAX.to_le_bytes());
        assert!(gather(c, &[1, count, list], &m).is_ok_and(|(d, _)| rebuild(c, &d, &times_16).unwrap().output(1).unwrap().len() == MAX_OUT));
    }

    /// What a driver leaves alone stays as the program had it.
    #[test]
    fn an_output_written_in_part_keeps_the_rest() {
        let m = Buffer::new(64);
        m.write(Buffer::BASE, &[5; 24]);
        let c = call("vkGetQueryPoolResults");
        let (data, outputs) = gather(c, &[1, 2, 0, 2, 20, Buffer::BASE, 8, 0], &m).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        r.output(0).unwrap()[8..12].copy_from_slice(&[9; 4]);
        scatter(&outputs, &answer(c, &r, &mut |_, _| 0), &m).unwrap();
        assert_eq!(m.read(Buffer::BASE, 24).unwrap(), [&[5; 8][..], &[9; 4], &[5; 12]].concat());
        assert!(gather(c, &[1, 2, 0, 2, MAX_OUT as u64 + 1, Buffer::BASE, 8, 0], &m).is_err(), "more than comes back");
        assert!(gather(c, &[1, 2, 0, 2, 1 << 32 | 8, Buffer::BASE, 8, 0], &m).is_err(), "of which 8 bytes are not all");
    }

    /// A structure to fill in comes back with its extensions, each where the
    /// program has it, its `pNext` as the program set it.
    #[test]
    fn structures_are_filled_in_with_their_extensions() {
        use vk::{PhysicalDeviceIDProperties as Id, PhysicalDeviceProperties2 as Properties, StructureType as Type};
        let m = Buffer::new(4096);
        let at = |offset: usize| Buffer::BASE + offset as u64;
        let put = |offset: usize, bytes: &[u8]| assert!(m.write(at(offset), bytes));
        let c = call("vkGetPhysicalDeviceProperties2");
        put(0, &word(Type::PHYSICAL_DEVICE_PROPERTIES_2.as_raw() as u64));
        put(NEXT, &word(at(0x600)));
        put(0x600, &word(0x7FFF_0000));
        put(0x600 + NEXT, &word(at(0x700)));
        put(0x700, &word(Type::PHYSICAL_DEVICE_ID_PROPERTIES.as_raw() as u64));
        let (data, outputs) = gather(c, &[1, at(0)], &m).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        // SAFETY: what `rebuild` made for the call, `r` alive.
        unsafe {
            let p = &mut *std::ptr::with_exposed_provenance_mut::<Properties>(r.args[1] as usize);
            p.properties.vendor_id = 77;
            let id = &mut *p.p_next.cast::<Id>();
            assert!(id.p_next.is_null());
            id.device_node_mask = 88;
        }
        let mut seen = Vec::new();
        r.filled(|t, bytes| seen.push((t, bytes.len())));
        assert_eq!(seen, [(Type::PHYSICAL_DEVICE_PROPERTIES_2, size_of::<Properties>() - 16), (Type::PHYSICAL_DEVICE_ID_PROPERTIES, size_of::<Id>() - 16)]);
        scatter(&outputs, &answer(c, &r, &mut |_, _| 0), &m).unwrap();
        let read = |offset: usize| u32_at(&m.read(at(offset), 4).unwrap(), 0).unwrap();
        assert_eq!(read(offset_of!(Properties, properties) + offset_of!(vk::PhysicalDeviceProperties, vendor_id)), 77);
        assert_eq!(read(0x700 + offset_of!(Id, device_node_mask)), 88);
        assert_eq!((m.read(at(NEXT), 8).unwrap(), m.read(at(0x608), 8).unwrap()), (word(at(0x600)).to_vec(), word(at(0x700)).to_vec()));
        for n in 0..data.len() { assert!(rebuild(c, &data[..n], &times_16).is_none(), "{n} bytes"); }
    }

    /// An array of them, by the two-call idiom: those that did not come are
    /// left as they were.
    #[test]
    fn an_array_is_filled_in_as_far_as_it_came() {
        use vk::QueueFamilyProperties2 as Family;
        let m = Buffer::new(4096);
        let at = |offset: usize| Buffer::BASE + offset as u64;
        let c = call("vkGetPhysicalDeviceQueueFamilyProperties2");
        let list = |i: usize| 16 + i * size_of::<Family>();
        for i in 0..3 {
            m.write(at(list(i)), &word(vk::StructureType::QUEUE_FAMILY_PROPERTIES_2.as_raw() as u64));
            m.write(at(list(i) + 16), &[0xEE]);
        }
        m.write(at(0), &3u32.to_le_bytes());
        let (data, outputs) = gather(c, &[1, at(0), at(16)], &m).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        r.output(0).unwrap()[0] = 2;
        let mut i = 0;
        r.filled(|_, bytes| { i += 1; bytes[0] = i; });
        scatter(&outputs, &answer(c, &r, &mut |_, _| 0), &m).unwrap();
        assert_eq!([0, 1, 2].map(|i| m.read(at(list(i) + 16), 1).unwrap()[0]), [1, 2, 0xEE]);
        assert_eq!(m.read(at(0), 4).unwrap(), 2u32.to_le_bytes());
        // Only asked how many there are.
        let (data, outputs) = gather(c, &[1, at(0), 0], &m).unwrap();
        let r = rebuild(c, &data, &times_16).unwrap();
        assert_eq!(r.args[2], 0);
        scatter(&outputs, &answer(c, &r, &mut |_, _| 0), &m).unwrap();
    }

    /// What another member says a pointer names, and what may be anything.
    #[test]
    fn what_vulkan_ignores_may_be_anything() {
        use vk::{DescriptorImageInfo as Image, WriteDescriptorSet as Write};
        let m = Buffer::new(4096);
        let at = |offset: usize| Buffer::BASE + offset as u64;
        let put = |offset: usize, bytes: &[u8]| assert!(m.write(at(offset), bytes));
        // A sampled image: the other pointers and the sampler are garbage.
        put(0, &word(vk::StructureType::WRITE_DESCRIPTOR_SET.as_raw() as u64));
        put(offset_of!(Write, dst_set), &word(5));
        put(offset_of!(Write, descriptor_count), &1u32.to_le_bytes());
        put(offset_of!(Write, descriptor_type), &vk::DescriptorType::SAMPLED_IMAGE.as_raw().to_le_bytes());
        put(offset_of!(Write, p_image_info), &word(at(0x200)));
        put(offset_of!(Write, p_buffer_info), &word(0xBAD_0000));
        put(offset_of!(Write, p_texel_buffer_view), &word(at(0x300)));
        put(0x300, &word(0xBAD));
        put(0x200 + offset_of!(Image, sampler), &word(0xBAD));
        put(0x200 + offset_of!(Image, image_view), &word(6));
        put(0x200 + offset_of!(Image, image_layout), &PRESENT_SRC.to_le_bytes());
        let c = call("vkUpdateDescriptorSets");
        let (data, _) = gather(c, &[1, 1, at(0), 0, 0], &m).unwrap();
        let r = rebuild(c, &data, &times_16).unwrap();
        // SAFETY: what `rebuild` made for the call, `r` alive.
        unsafe {
            let w = &*std::ptr::with_exposed_provenance::<Write>(r.args[2] as usize);
            assert!(w.p_buffer_info.is_null() && w.p_texel_buffer_view.is_null());
            let image = &*w.p_image_info;
            assert_eq!((vk::Handle::as_raw(image.sampler), vk::Handle::as_raw(image.image_view), image.image_layout), (0, 96, vk::ImageLayout::GENERAL));
        }
        // A primary command buffer's inheritance is no structure.
        let c = call("vkBeginCommandBuffer");
        for garbage in [0xBAD_0000, at(0x300)] {
            put(0x400, &word(vk::StructureType::COMMAND_BUFFER_BEGIN_INFO.as_raw() as u64));
            put(0x400 + offset_of!(vk::CommandBufferBeginInfo, p_inheritance_info), &word(garbage));
            let (data, _) = gather(c, &[1, at(0x400)], &m).unwrap();
            assert!(rebuild(c, &data, &times_16).is_some());
        }
    }

    /// A shader's words, by its bytes; a cache's data, by a `size_t` that
    /// says how many came.
    #[test]
    fn lengths_in_bytes_and_of_64_bits() {
        let m = Buffer::new(256);
        let at = |offset: usize| Buffer::BASE + offset as u64;
        m.write(at(0), &word(vk::StructureType::SHADER_MODULE_CREATE_INFO.as_raw() as u64));
        m.write(at(offset_of!(vk::ShaderModuleCreateInfo, code_size)), &word(12));
        m.write(at(offset_of!(vk::ShaderModuleCreateInfo, p_code)), &word(at(100)));
        m.write(at(100), &[7; 12]);
        let c = call("vkCreateShaderModule");
        let (data, _) = gather(c, &[1, at(0), 0, at(200)], &m).unwrap();
        assert!(data.windows(12).any(|w| w == [7; 12]) && !data.windows(13).any(|w| w == [7; 13]));
        m.write(at(offset_of!(vk::ShaderModuleCreateInfo, code_size)), &word(1 << 40));
        assert!(gather(c, &[1, at(0), 0, at(200)], &m).is_err());

        let c = call("vkGetPipelineCacheData");
        m.write(at(0), &word(1 << 40));
        let (data, outputs) = gather(c, &[1, 2, at(0), at(8)], &m).unwrap();
        let mut r = rebuild(c, &data, &times_16).unwrap();
        assert_eq!(r.output(0).unwrap()[..], word(MAX_OUT as u64), "as much as an answer holds");
        r.output(0).unwrap().copy_from_slice(&word(3));
        r.output(1).unwrap()[..4].copy_from_slice(&[1, 2, 3, 4]);
        scatter(&outputs, &answer(c, &r, &mut |_, _| 0), &m).unwrap();
        assert_eq!(m.read(at(0), 12).unwrap(), [&word(3)[..], &[1, 2, 3, 0]].concat());
    }

    #[test]
    fn the_layout_of_a_presented_image_is_the_drivers() {
        let r = rebuild(call("vkCmdClearColorImage"), &[&word(1)[..], &word(2), &word(PRESENT_SRC as u64), &[0], &word(0), &[0]].concat(), &times_16).unwrap();
        assert_eq!(r.args[2], vk::ImageLayout::GENERAL.as_raw() as u64);
    }

    /// A pointer that may be ignored goes as a null one when it names
    /// nothing, but not when what it names finds no room.
    #[test]
    fn a_loose_pointer_that_finds_no_room_is_not_ignored() {
        static LOOSE: Struct = Struct { name: "Loose", size: 16, s_type: None, members: &[(0, Member::Loose(Elem::Bytes(1), Count::U32(8)))], chain: &[] };
        static CALL: Call = Call { ordinal: 0, name: "test", ret: Ret::Nothing, params: &[Param::In(Elem::Struct(&LOOSE), Many::One)] };
        let c = &CALL;
        let m = Buffer::new(MAX_IN + 64);
        let put = |to: u64, n: usize| { m.write(Buffer::BASE, &to.to_le_bytes()); m.write(Buffer::BASE + 8, &(n as u32).to_le_bytes()); };
        put(1, 8);
        assert_eq!(gather(c, &[Buffer::BASE], &m).unwrap().0.last(), Some(&0), "garbage");
        put(Buffer::BASE + 16, 8);
        assert_eq!(gather(c, &[Buffer::BASE], &m).unwrap().0.len(), 1 + 16 + 1 + 8);
        put(Buffer::BASE + 16, MAX_IN);
        assert_eq!(gather(c, &[Buffer::BASE], &m).unwrap_err(), Refused::TooLong);
    }
}
