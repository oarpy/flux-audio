//! The audio processing chain and the spectrum analysis behind the dynamic EQ and the visualizer.
//!
//! The arithmetic keeps the precision of each step as it is (single or double), so results match bit for bit
//! across block sizes and rebuilds; see the tests for the tolerances that are held.

pub mod biquad;
pub mod chain;
pub mod dynamic_eq;
pub mod dynamics;
pub mod equalizer;
pub mod fft;
pub mod params;
pub mod peaking_bank;
pub mod spectrum;
pub mod stereo;
pub mod visualizer;

pub use biquad::{Biquad, BiquadCoeffs};
pub use chain::Chain;
pub use dynamic_eq::DynamicEq;
pub use dynamics::{Compressor, CompressorSettings, Limiter, db_to_lin};
pub use equalizer::Equalizer;
pub use fft::{BasicFft, Fft};
pub use params::{Dynamics, EQ_BANDS, Params};
pub use peaking_bank::PeakingBank;
pub use spectrum::{Bands, ThirdOctaveAnalyzer};
pub use stereo::StereoStage;
pub use visualizer::{CavaCore, MonoOption, Visualizer, VisualizerOptions};

/// `a < b ? b : a`, which keeps the first argument when either is NaN, unlike `f32::max`.
#[inline]
pub(crate) fn max<T: PartialOrd>(a: T, b: T) -> T {
    if a < b { b } else { a }
}

/// `b < a ? b : a`, which keeps the first argument when either is NaN, unlike `f32::min`.
#[inline]
pub(crate) fn min<T: PartialOrd>(a: T, b: T) -> T {
    if b < a { b } else { a }
}

/// `v < lo ? lo : hi < v ? hi : v`, which passes NaN through and never panics.
#[inline]
pub(crate) fn clamp<T: PartialOrd>(v: T, lo: T, hi: T) -> T {
    if v < lo {
        lo
    } else if hi < v {
        hi
    } else {
        v
    }
}
