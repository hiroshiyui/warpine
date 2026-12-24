// SPDX-License-Identifier: GPL-3.0-or-later
//! The methods of `f64` that `std` adds to `core`'s, as a trait of the
//! prelude: those a ported library has needed so far.

pub trait Float {
    fn log10(self) -> Self;
    fn powf(self, by: Self) -> Self;
    fn exp2(self) -> Self;
}

impl Float for f64 {
    fn log10(self) -> f64 { libm::log10(self) }
    fn powf(self, by: f64) -> f64 { libm::pow(self, by) }
    fn exp2(self) -> f64 { libm::exp2(self) }
}
