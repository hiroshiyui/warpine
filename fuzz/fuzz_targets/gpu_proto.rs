// SPDX-License-Identifier: GPL-3.0-or-later
//! The graphics process's messages (ADR-0217): the batches a program's
//! process puts into the buffer they share, which a hostile one fills as it
//! likes. Each call's arguments are rebuilt for the driver: whatever comes,
//! every pointer in them is null or into memory made for them, and what
//! goes back is as long as it says.
#![no_main]

use libfuzzer_sys::fuzz_target;

#[allow(dead_code)]
#[path = "../../src/gpu"]
mod gpu {
    pub mod changes;
    pub mod layout;
    pub mod memory;
    pub mod proto;
    #[allow(deprecated)]
    pub mod tables;
    pub mod gl {
        mod calls;
        pub mod dispatch;
        pub mod egl;
        pub mod pixels;
        pub mod sizes;
        pub mod tables;
        pub mod wire;
        pub use calls::*;
    }
    pub mod gles;
}

#[allow(dead_code)]
#[path = "../../src/desktop"]
mod desktop {
    pub mod pixmap;
}

use gpu::gl::{self, own, wire};
use gpu::{changes, gles, layout, memory, proto, tables};

/// A batch's OpenGL ES, on a server that never opened a driver: it reads
/// every message to its end, and makes no call. What it tells the driver
/// lies within what came along.
fn opengl_es(ordinal: u32, arguments: &[u8], pending: &[u8]) -> Option<()> {
    if ordinal == gles::own::OPEN { return Some(()); }
    if ordinal == gles::own::DRAW && let Some(d) = gles::draw::Draw::read(&mut wire::Reader::new(arguments, pending)) {
        let range = match &d.indices { gles::draw::Indices::Here(i) => gles::draw::range(i.bytes(), d.head.ty, true), _ => None };
        for a in &d.arrays {
            let size = a.layout.element().unwrap() as u64;
            for divisor in [0, 1, 3] {
                let Some((first, n)) = gles::draw::reach(&d.head, range, divisor).filter(|r| a.has(*r)) else { continue };
                let (from, to) = (a.origin().wrapping_add(u64::from(first) * size), u64::from(n) * size);
                let at = from.wrapping_sub(a.data.address());
                assert!(at <= a.data.len as u64 && to <= a.data.len as u64 - at);
            }
        }
    }
    // A picture's rows are in it, wherever the state has it begin.
    if let (Some(words), Some((_, call))) = (arguments.get(..56), gles::call(ordinal)) {
        let v: Vec<u64> = words.chunks(4).map(|w| u32::from_le_bytes(w.try_into().unwrap()).into()).collect();
        let store = gles::pixels::Store::of(std::array::from_fn(|i| if i == 5 { 1 << (v[13] % 4) } else { v[8 + i] as u32 }));
        if let Some((p, _)) = gles::pixels::picture(call.ordinal, &v) && let Some(place) = p.place(&store) {
            assert!(place.rows().take(64).all(|r| r.end <= place.bytes()));
        }
    }
    gles::server::Server::default().run(ordinal, arguments, pending).map(|_| ())
}

/// A batch's OpenGL, as `gl/server.rs` reads it.
fn opengl(pending: &mut Vec<u8>, ordinal: u32, arguments: &[u8]) -> Option<()> {
    if ordinal == own::UPLOAD { return wire::upload(pending, arguments); }
    let pending = std::mem::take(pending);
    if let Some(es) = ordinal.checked_sub(gles::FIRST) { return opengl_es(es, arguments, &pending); }
    let mut r = wire::Reader::new(arguments, &pending);
    if ordinal == own::DRAW {
        let d = wire::Draw::read(&mut r)?;
        for a in &d.arrays { assert_eq!(a.data.len, wire::element(a.kind, a.size, a.ty).unwrap() * d.vertices as usize); }
        if let Some(i) = d.indices { assert!(i.bytes().chunks(4).all(|i| u32::from_le_bytes(i.try_into().unwrap()) < d.vertices)); }
        return Some(());
    }
    if ordinal == own::PUT { return wire::picture(&mut r).map(|([_, _, w, h], pels)| assert_eq!(pels.len, w as usize * h as usize * 4)); }
    let (_, call) = gl::call(ordinal)?;
    let (args, data) = wire::arguments(call, &mut r)?;
    assert_eq!(args.len(), call.params.len());
    // An evaluator's last point is within the data, by the strides sent.
    let is_double = [gl::tables::o::glMap1d, gl::tables::o::glMap2d].contains(&ordinal);
    if is_double || [gl::tables::o::glMap1f, gl::tables::o::glMap2f].contains(&ordinal) {
        let n = |i: usize| args[i] as u32 as i32 as i64;
        let point = gl::sizes::control_point(args[0] as u32).unwrap() as i64;
        let last = (n(4) - 1) * n(3) + if args.len() > 6 { (n(8) - 1) * n(7) } else { 0 };
        let is_none = n(4) < 1 || args.len() > 6 && n(8) < 1;
        assert!(is_none || (last + point) * if is_double { 8 } else { 4 } <= data[0].len as i64);
    }
    // Every pointer is null or to one of the data.
    for (p, arg) in call.params.iter().zip(&args) {
        assert!(matches!(p, gl::Param::Value(_)) || *arg == 0 || data.iter().any(|d| d.address() == *arg));
    }
    Some(())
}

fuzz_target!(|data: &[u8]| {
    if let Some(m) = proto::Hello::decode(data) { assert_eq!(m.encode(), data); }
    if let Some(m) = proto::Answer::decode(data) { assert_eq!(m.encode(), data); }
    let _ = proto::run_length(data);
    // What changed in mapped memory, and what comes back of it.
    if let Some(runs) = changes::read(data) { assert!(runs.iter().map(|r| r.1.len()).sum::<usize>() <= data.len()); }
    if let Some(parts) = memory::parts(data) { assert_eq!(parts.1.iter().map(|p| p.1.len() + 12).sum::<usize>() + 8, data.len()); }
    let Some(calls) = proto::calls(data) else { return };
    let mut pending = Vec::new();
    for (ordinal, arguments) in calls {
        if let Some(ordinal) = ordinal.checked_sub(gl::BASE) {
            if opengl(&mut pending, ordinal, arguments).is_none() { return; }
            continue;
        }
        let Some(call) = tables::CALLS.iter().find(|c| c.ordinal == ordinal) else { continue };
        // Handles below 64 are the client's.
        let Some(r) = layout::rebuild(call, arguments, &|_, h| (h < 64).then(|| h + 1000)) else { continue };
        assert_eq!(r.args.len(), call.params.len());
        let back = layout::answer(call, &r, &mut |_, raw| raw);
        // The program's side takes it, whatever room it gave.
        let memory = layout::Buffer::new(64);
        let mut rest = &back[..];
        while !rest.is_empty() {
            let n = u32::from_le_bytes(rest[..4].try_into().unwrap()) as usize;
            rest = &rest[4 + n..];
        }
        let _ = layout::scatter(&layout::Outputs::default(), &back, &memory);
    }
});
