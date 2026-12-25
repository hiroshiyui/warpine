// SPDX-License-Identifier: GPL-3.0-or-later
//
// EGL's configurations, and how a program chooses among them (EGL 1.5,
// 3.4). They are the host's, which come from the graphics process.

use crate::gpu::gles::host::CONFIG_WORDS;

pub(super) const NONE: i32 = 0x3038;
const DONT_CARE: i32 = -1;
const RGB_BUFFER: i32 = 0x308E;
const PBUFFER_BIT: i32 = 1;
const WINDOW_BIT: i32 = 4;

const BUFFER_SIZE: i32 = 0x3020;
const ALPHA_SIZE: i32 = 0x3021;
const BLUE_SIZE: i32 = 0x3022;
const GREEN_SIZE: i32 = 0x3023;
const RED_SIZE: i32 = 0x3024;
const DEPTH_SIZE: i32 = 0x3025;
const STENCIL_SIZE: i32 = 0x3026;
const CONFIG_CAVEAT: i32 = 0x3027;
pub(super) const CONFIG_ID: i32 = 0x3028;
const LEVEL: i32 = 0x3029;
const MAX_PBUFFER_HEIGHT: i32 = 0x302A;
const MAX_PBUFFER_PIXELS: i32 = 0x302B;
const MAX_PBUFFER_WIDTH: i32 = 0x302C;
const NATIVE_VISUAL_ID: i32 = 0x302E;
const NATIVE_VISUAL_TYPE: i32 = 0x302F;
const SAMPLES: i32 = 0x3031;
const SAMPLE_BUFFERS: i32 = 0x3032;
const SURFACE_TYPE: i32 = 0x3033;
const TRANSPARENT_TYPE: i32 = 0x3034;
const LUMINANCE_SIZE: i32 = 0x303D;
const ALPHA_MASK_SIZE: i32 = 0x303E;
const MIN_SWAP_INTERVAL: i32 = 0x303B;
const MAX_SWAP_INTERVAL: i32 = 0x303C;
const COLOR_BUFFER_TYPE: i32 = 0x303F;
const RENDERABLE_TYPE: i32 = 0x3040;
const MATCH_NATIVE_PIXMAP: i32 = 0x3041;
const CONFORMANT: i32 = 0x3042;

/// The most of the screen's pictures a swap waits for.
pub(super) const MOST_PERIODS: i32 = 8;

/// A configuration, in the order of `gles::host`'s attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Config(pub(super) [i32; CONFIG_WORDS]);

impl Config {
    /// Its attribute, where `id` is its number; `None` for what is none.
    pub(super) fn attribute(&self, id: i32, name: i32) -> Option<i32> {
        const MAX: i32 = crate::desktop::pixmap::MAX_PIXMAP_DIM as i32;
        let [red, green, blue, alpha, depth, stencil, samples, caveat, renderable] = self.0;
        Some(match name {
            BUFFER_SIZE => red + green + blue + alpha,
            RED_SIZE => red,
            GREEN_SIZE => green,
            BLUE_SIZE => blue,
            ALPHA_SIZE => alpha,
            DEPTH_SIZE => depth,
            STENCIL_SIZE => stencil,
            CONFIG_CAVEAT => caveat,
            CONFIG_ID => id,
            MAX_PBUFFER_HEIGHT | MAX_PBUFFER_WIDTH => MAX,
            MAX_PBUFFER_PIXELS => MAX * MAX,
            NATIVE_VISUAL_TYPE | TRANSPARENT_TYPE => NONE,
            SAMPLES => samples,
            SAMPLE_BUFFERS => i32::from(samples > 0),
            SURFACE_TYPE => WINDOW_BIT | PBUFFER_BIT,
            MAX_SWAP_INTERVAL => MOST_PERIODS,
            COLOR_BUFFER_TYPE => RGB_BUFFER,
            RENDERABLE_TYPE | CONFORMANT => renderable,
            // `EGL_NATIVE_RENDERABLE`, the transparent colours, and textures
            // of a surface, which there are none of.
            LEVEL | NATIVE_VISUAL_ID | MIN_SWAP_INTERVAL | LUMINANCE_SIZE | ALPHA_MASK_SIZE | 0x302D | 0x3035..=0x3037 | 0x3039 | 0x303A => 0,
            _ => return None,
        })
    }
}

/// Whether a value is what `eglChooseConfig` was asked for.
fn fits(name: i32, wanted: i32, has: i32) -> bool {
    match name {
        BUFFER_SIZE..=STENCIL_SIZE | SAMPLES | SAMPLE_BUFFERS | LUMINANCE_SIZE | ALPHA_MASK_SIZE => has >= wanted,
        SURFACE_TYPE | RENDERABLE_TYPE | CONFORMANT => has & wanted == wanted,
        MAX_PBUFFER_HEIGHT..=MAX_PBUFFER_WIDTH | NATIVE_VISUAL_ID => true,
        _ => has == wanted,
    }
}

/// The numbers of the configurations that fit, the best one first; `None`
/// when `wanted` has what is no attribute.
pub(super) fn choose(configs: &[Config], wanted: &[(i32, i32)]) -> Option<Vec<i32>> {
    let numbered = || configs.iter().zip(1..);
    // (No configuration is needed to tell what is an attribute.)
    let any = Config([0; CONFIG_WORDS]);
    if wanted.iter().any(|&(name, v)| match name {
        MATCH_NATIVE_PIXMAP => v != NONE,
        LEVEL => v == DONT_CARE,
        _ => any.attribute(0, name).is_none(),
    }) { return None; }
    // A number names one, whatever else is asked for.
    if let Some(&(_, id)) = wanted.iter().find(|w| w.0 == CONFIG_ID && w.1 != DONT_CARE) {
        return Some(numbered().map(|(_, i)| i).filter(|&i| i == id).collect());
    }
    // (`EGL_RENDERABLE_TYPE`'s default is OpenGL ES 1, which every host has
    // that programs were tried on and Warpine has not: any will do.)
    const DEFAULTS: [(i32, i32); 3] = [(LEVEL, 0), (COLOR_BUFFER_TYPE, RGB_BUFFER), (SURFACE_TYPE, WINDOW_BIT)];
    let defaults = DEFAULTS.into_iter().filter(|d| wanted.iter().all(|w| w.0 != d.0));
    let all: Vec<(i32, i32)> = wanted.iter().copied().filter(|w| w.0 != MATCH_NATIVE_PIXMAP && w.1 != DONT_CARE).chain(defaults).collect();
    let mut found: Vec<(&Config, i32)> = numbered().filter(|(c, i)| all.iter().all(|&(name, v)| c.attribute(*i, name).is_some_and(|has| fits(name, v, has)))).collect();
    // Table 3.4's order: the colours asked for count, the more the better,
    // then the least of everything.
    let is_asked = |name: i32| all.iter().any(|w| w.0 == name && w.1 > 0);
    found.sort_by_key(|(c, i)| {
        let of = |name: i32| c.attribute(*i, name).unwrap_or(0);
        let bits: i32 = [RED_SIZE, GREEN_SIZE, BLUE_SIZE, ALPHA_SIZE].into_iter().filter(|&n| is_asked(n)).map(of).sum();
        // (EGL_NONE is less than EGL_SLOW_CONFIG and EGL_NON_CONFORMANT_CONFIG.)
        [of(CONFIG_CAVEAT), -bits, of(BUFFER_SIZE), of(SAMPLE_BUFFERS), of(SAMPLES), of(DEPTH_SIZE), of(STENCIL_SIZE), *i]
    });
    Some(found.into_iter().map(|(_, i)| i).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ES2: i32 = 4;
    const BOTH: i32 = 0x44;

    fn configs() -> Vec<Config> {
        [[8, 8, 8, 8, 24, 8, 4, NONE, BOTH], [8, 8, 8, 8, 24, 8, 0, NONE, BOTH], [8, 8, 8, 0, 24, 8, 0, NONE, BOTH], [8, 8, 8, 0, 0, 0, 0, NONE, ES2], [8, 8, 8, 8, 16, 0, 0, 0x3050, BOTH]]
            .map(Config).to_vec()
    }

    #[test]
    fn the_best_configuration_comes_first() {
        let c = configs();
        let of = |wanted: &[(i32, i32)]| choose(&c, wanted).unwrap();
        assert_eq!(of(&[]), [4, 3, 2, 1, 5], "the least of everything, a slow one last");
        assert_eq!(of(&[(RED_SIZE, 8), (GREEN_SIZE, 8), (BLUE_SIZE, 8), (ALPHA_SIZE, 1), (DEPTH_SIZE, 16)]), [2, 1, 5]);
        assert_eq!(of(&[(RED_SIZE, 1), (DEPTH_SIZE, 1), (RENDERABLE_TYPE, 0x40)]), [3, 2, 1, 5]);
        assert_eq!(of(&[(SAMPLES, 4), (SAMPLE_BUFFERS, 1)]), [1]);
        assert_eq!(of(&[(CONFIG_CAVEAT, NONE), (STENCIL_SIZE, DONT_CARE), (ALPHA_SIZE, 8)]), [2, 1]);
        assert_eq!(of(&[(CONFIG_ID, 5), (DEPTH_SIZE, 99)]), [5]);
        assert_eq!(of(&[(CONFIG_ID, 9)]).len(), 0);
        assert_eq!(of(&[(SURFACE_TYPE, 2)]).len(), 0, "no pixmaps");
        assert_eq!(of(&[(SURFACE_TYPE, WINDOW_BIT | PBUFFER_BIT), (MATCH_NATIVE_PIXMAP, NONE)]).len(), 5);
        assert_eq!(of(&[(LEVEL, 1)]).len(), 0);
    }

    #[test]
    fn what_is_no_attribute_is_refused() {
        for bad in [(0x3098, 2), (0, 0), (MATCH_NATIVE_PIXMAP, 5), (LEVEL, DONT_CARE)] { assert_eq!(choose(&configs(), &[bad]), None, "{bad:x?}"); }
        assert_eq!(configs()[0].attribute(1, BUFFER_SIZE), Some(32));
        assert_eq!(configs()[0].attribute(1, 0x3043), None);
    }
}
