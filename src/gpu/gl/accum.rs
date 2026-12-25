// SPDX-License-Identifier: GPL-3.0-or-later

//! An accumulation buffer. No framebuffer object has one, so it is kept
//! here: signed 16 bits for each of a pel's four parts, as the hardware
//! that had them. A picture is RGBA, a byte each, the lowest row first.

/// The bits of each part.
pub const BITS: u32 = 16;
const ONE: f32 = i16::MAX as f32;

/// A part of the buffer: left, bottom, width, height.
pub type Area = [u32; 4];

/// What is there of `area`, whose corner may lie outside, in a buffer of
/// this size.
pub fn within([x, y, w, h]: [i32; 4], (width, height): (u32, u32)) -> Area {
    let cut = |at: i32, len: i32, most: u32| {
        let most = i64::from(most);
        let (from, to) = (i64::from(at).clamp(0, most), (i64::from(at) + i64::from(len.max(0))).clamp(0, most));
        (from as u32, (to - from) as u32)
    };
    let ((x, w), (y, h)) = (cut(x, w, width), cut(y, h, height));
    [x, y, w, h]
}

pub struct Accum { width: usize, values: Vec<[i16; 4]> }

impl Accum {
    pub fn new((w, h): (u32, u32)) -> Accum { Accum { width: w as usize, values: vec![[0; 4]; w as usize * h as usize] } }

    /// Change each value of `area` (inside the buffer): `change` gets it,
    /// from -1 to 1, its pel's place in the area and its part.
    fn change(&mut self, [x, y, w, h]: Area, change: impl Fn(f32, usize, usize) -> f32) {
        let (x, w) = (x as usize, w as usize);
        for (row, line) in self.values.chunks_mut(self.width.max(1)).skip(y as usize).take(h as usize).enumerate() {
            for (column, pel) in line[x..x + w].iter_mut().enumerate() {
                for (part, v) in pel.iter_mut().enumerate() {
                    // (What is past -1 or 1 is undefined: it stays there.)
                    *v = (change(f32::from(*v) / ONE, row * w + column, part).clamp(-1.0, 1.0) * ONE).round() as i16;
                }
            }
        }
    }

    pub fn clear(&mut self, area: Area, to: [f32; 4]) { self.change(area, |_, _, part| to[part]); }

    /// `GL_LOAD`, or with `adds` `GL_ACCUM`: `picture`'s values times `factor`.
    pub fn take(&mut self, area: Area, picture: &[[u8; 4]], factor: f32, adds: bool) {
        self.change(area, |was, pel, part| {
            let new = f32::from(picture.get(pel).map_or(0, |p| p[part])) / 255.0 * factor;
            if adds { was + new } else { new }
        });
    }

    pub fn multiply(&mut self, area: Area, by: f32) { self.change(area, |was, _, _| was * by); }
    pub fn add(&mut self, area: Area, bias: f32) { self.change(area, |was, _, _| was + bias); }

    /// `GL_RETURN`: the picture of `area`, each value times `factor`.
    pub fn picture(&self, [x, y, w, h]: Area, factor: f32) -> Vec<[u8; 4]> {
        let (x, w) = (x as usize, w as usize);
        self.values.chunks(self.width.max(1)).skip(y as usize).take(h as usize)
            .flat_map(|line| line[x..x + w].iter().map(|pel| pel.map(|v| (f32::from(v) / ONE * factor * 255.0).round() as u8))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_averaged() {
        let mut a = Accum::new((2, 2));
        let all = [0, 0, 2, 2];
        a.take(all, &[[255, 0, 100, 255]; 4], 0.5, false);
        a.take(all, &[[0, 255, 100, 255]; 4], 0.5, true);
        assert!(a.picture(all, 1.0).iter().all(|p| p[0].abs_diff(128) <= 1 && p[1].abs_diff(128) <= 1 && p[2] == 100 && p[3] == 255), "{:?}", a.picture(all, 1.0));
        a.multiply([1, 1, 1, 1], 0.5);
        a.add([0, 0, 1, 1], -1.0);
        let p = a.picture(all, 1.0);
        assert_eq!((p[0], p[1][3], p[3][2]), ([0; 4], 255, 50), "only the area changed, and what is below 0 is 0");
        a.clear(all, [1.0, 0.0, 0.0, 2.0]);
        assert_eq!(a.picture(all, 2.0), vec![[255, 0, 0, 255]; 4]);
        assert_eq!(a.picture(all, f32::NAN)[0], [0; 4]);
    }

    #[test]
    fn an_area_is_cut_to_the_buffer() {
        assert_eq!(within([-5, 3, 10, 100], (20, 10)), [0, 3, 5, 7]);
        assert_eq!(within([30, 0, 5, 5], (20, 10)), [20, 0, 0, 5]);
        assert_eq!(within([i32::MIN, i32::MAX, i32::MAX, i32::MAX], (20, 10)), [0, 10, 0, 0]);
        Accum::new((20, 10)).clear([20, 0, 0, 5], [0.0; 4]);
    }
}
