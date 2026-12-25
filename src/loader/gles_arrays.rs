// SPDX-License-Identifier: GPL-3.0-or-later
//
// OpenGL ES' draws: what they reach of a program's memory is sent with them
// (`gpu/gles/draw.rs`).

use super::egl::Context;
use super::gles::{INVALID_ENUM, INVALID_VALUE, OUT_OF_MEMORY};
use super::opengl::Program;
use crate::gpu::gl::sizes::MAX_DATA;
use crate::gpu::gl::Call;
use crate::gpu::gles::draw::{self, Draw, Head, Indices, Layout};
use crate::gpu::gles::tables::o;
use crate::gpu::gles::{message, own, NO_RANGE};

const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
/// Below it no program has memory: an array "there" is an offset into a
/// buffer that is not bound, or is gone.
const FIRST_ADDRESS: u64 = 0x1_0000;

/// What a call draws, and where its indices are if it has some.
fn head(ordinal: u32, a: &[u64]) -> (Head, Option<u64>) {
    let int = |i: usize| a[i] as u32 as i32;
    let h = Head { mode: a[0] as u32, first: 0, count: 0, instances: None, base: None, ty: 0 };
    let elements = |count: usize| Head { count: int(count), ty: a[count + 1] as u32, ..h };
    match ordinal {
        o::glDrawArrays => (Head { first: int(1), count: int(2), ..h }, None),
        o::glDrawArraysInstanced => (Head { first: int(1), count: int(2), instances: Some(int(3)), ..h }, None),
        o::glDrawElementsInstanced => (Head { instances: Some(int(4)), ..elements(1) }, Some(a[3])),
        o::glDrawElementsBaseVertex => (Head { base: Some(int(4)), ..elements(1) }, Some(a[3])),
        o::glDrawElementsInstancedBaseVertex => (Head { instances: Some(int(4)), base: Some(int(5)), ..elements(1) }, Some(a[3])),
        // (The range is a hint.)
        o::glDrawRangeElements => (elements(3), Some(a[5])),
        o::glDrawRangeElementsBaseVertex => (Head { base: Some(int(6)), ..elements(3) }, Some(a[5])),
        _ => (elements(1), Some(a[3])),
    }
}

/// `n` elements of an array at `at` from `first` on, tightly packed.
fn elements(program: Program, layout: &Layout, at: u64, (first, n): (u32, u32)) -> Option<Vec<u8>> {
    if at < FIRST_ADDRESS { return None; }
    let size = layout.element()?;
    let stride = if layout.stride == 0 { size } else { layout.stride as usize };
    let (first, n) = (first as usize, n as usize);
    let span = (n - 1).checked_mul(stride)?.checked_add(size)?;
    let bytes = program.read(at.checked_add(first.checked_mul(stride)? as u64)?, span)?;
    if stride == size { return Some(bytes); }
    if n.checked_mul(size)? > MAX_DATA { return None; }
    Some((0..n).flat_map(|i| &bytes[i * stride..i * stride + size]).copied().collect())
}

impl Context {
    pub(super) fn draw(&mut self, c: &Call, a: &[u64], program: Program) {
        let (head, at) = head(c.ordinal, a);
        let is_range = matches!(c.ordinal, o::glDrawRangeElements | o::glDrawRangeElementsBaseVertex);
        if head.first < 0 || head.count < 0 || head.instances.is_some_and(|n| n < 0) || is_range && (a[2] as u32) < a[1] as u32 { return self.fail(INVALID_VALUE); }
        if head.count == 0 || head.instances == Some(0) { return; }
        let size = match at { Some(_) => match draw::index_size(head.ty) { Some(n) => n, None => return self.fail(INVALID_ENUM) }, None => 0 };
        let bytes = head.count as usize * size;
        let is_bound = self.client.bound(ELEMENT_ARRAY_BUFFER) != 0;
        let read = match at {
            Some(at) if !is_bound => match program.read(at, bytes).filter(|_| at >= FIRST_ADDRESS) { Some(i) => Some(i), None => { self.unreadable(c); return; } },
            _ => None,
        };
        let indices = match (at, &read) { (None, _) => Indices::None, (_, Some(i)) => Indices::Here(&i[..]), (Some(at), None) => Indices::Buffer(at) };
        // The arrays in no buffer.
        let ours: Vec<(u32, u32, Layout, u64)> = if self.client.vertex_array != 0 { Vec::new() } else {
            (0..).zip(&self.client.attributes).filter(|(_, x)| x.is_on && x.buffer == 0).filter_map(|(i, x)| Some((i, x.divisor, x.layout?, x.at))).collect()
        };
        let mut arrays = Vec::new();
        if !ours.is_empty() {
            let range = match &indices {
                Indices::None => None,
                Indices::Here(i) => draw::range(i, head.ty, self.client.restarts),
                Indices::Buffer(at) => {
                    let mut m = message(own::RANGE);
                    m.long(*at);
                    for w in [head.count as u32, head.ty] { m.word(w); }
                    self.ask(m).map(|r| r.answer.value).filter(|&v| v != NO_RANGE).map(|v| (v as u32, (v >> 32) as u32))
                }
            };
            // (Nothing but restarts, or indices outside their buffer.)
            if at.is_some() && range.is_none() { return; }
            for (i, divisor, layout, at) in ours {
                let Some(reach) = draw::reach(&head, range, divisor) else { self.unreadable(c); return };
                // One the shaders do not use may be left on with nothing
                // there any more: the draw is made without it.
                match elements(program, &layout, at, reach) {
                    Some(data) => arrays.push((i, layout, reach.0, data)),
                    None => log::warn!("[gles] {}: the array {i} cannot be read and is left out", c.name),
                }
            }
            if arrays.iter().map(|x| x.3.len()).sum::<usize>() + bytes > MAX_DATA { return self.fail(OUT_OF_MEMORY); }
        }
        self.queue(Draw::message(&head, indices, &arrays));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::guest_ptr::GuestPtr;
    use super::super::Loader;

    #[test]
    fn each_draw_says_what_it_draws() {
        let h = Head { mode: 4, first: 0, count: 9, instances: None, base: None, ty: 0x1403 };
        assert_eq!(head(o::glDrawArraysInstanced, &[4, 2, 9, 3]), (Head { first: 2, instances: Some(3), ty: 0, ..h }, None));
        assert_eq!(head(o::glDrawElements, &[4, 9, 0x1403, 77]), (h, Some(77)));
        assert_eq!(head(o::glDrawRangeElementsBaseVertex, &[4, 0, 5, 9, 0x1403, 77, 0xFFFF_FFFF]), (Head { base: Some(-1), ..h }, Some(77)));
        assert_eq!(head(o::glDrawElementsInstancedBaseVertex, &[4, 9, 0x1403, 77, 2, 8]), (Head { instances: Some(2), base: Some(8), ..h }, Some(77)));
    }

    /// Of interleaved arrays only what the draw reaches is read, and packed.
    #[test]
    fn elements_are_packed() {
        let l = Loader::new_mock();
        let at = l.alloc_for_warpine(64).unwrap();
        l.write_bytes_at(GuestPtr::narrow(at), &(0..64).collect::<Vec<u8>>()).unwrap();
        let program = Program { loader: &l, is_wide: true };
        let layout = Layout { size: 2, ty: 0x1401, stride: 5, ..Layout::default() };
        assert_eq!(elements(program, &layout, at.into(), (2, 3)).unwrap(), [10, 11, 15, 16, 20, 21]);
        assert_eq!(elements(program, &Layout { stride: 0, ..layout }, at.into(), (2, 2)).unwrap(), [4, 5, 6, 7]);
        assert_eq!(elements(program, &layout, at.into(), (0, u32::MAX)), None);
        assert_eq!(elements(program, &layout, 16, (0, 1)), None, "an offset");
    }
}
