use super::biquad::{Biquad, BiquadCoeffs};
use super::clamp;

/// A bank of stereo peaking filters whose gains glide towards a target, one step per block of
/// [`PeakingBank::BLOCK`] frames. A band at exactly 0 dB is skipped, so a flat bank is a bit-exact passthrough.
#[derive(Clone, Debug)]
pub struct PeakingBank<const N: usize> {
    freqs: [f64; N],
    q: f64,
    rate: f64,
    max_step: f32,
    approach: f32,
    target: [f32; N],
    current: [f32; N],
    left: [Biquad; N],
    right: [Biquad; N],
}

impl<const N: usize> Default for PeakingBank<N> {
    fn default() -> Self {
        Self {
            freqs: [0.0; N],
            q: 1.0,
            rate: 48000.0,
            max_step: 0.0,
            approach: 1.0,
            target: [0.0; N],
            current: [0.0; N],
            left: [Biquad::default(); N],
            right: [Biquad::default(); N],
        }
    }
}

impl<const N: usize> PeakingBank<N> {
    pub const BLOCK: usize = 32;

    pub fn configure(&mut self, freqs: &[f64; N], q: f64, rate: f64) {
        self.freqs = *freqs;
        self.q = q;
        self.rate = rate;
        for b in 0..N {
            self.refresh(b);
        }
    }

    pub fn set_target(&mut self, db: &[f32; N], max_step_db: f32, approach: f32) {
        self.target = *db;
        self.max_step = max_step_db;
        self.approach = approach;
    }

    pub fn current(&self) -> &[f32; N] {
        &self.current
    }

    pub fn idle(&self) -> bool {
        (0..N).all(|b| self.current[b] == 0.0 && self.target[b] == 0.0)
    }

    /// Filters interleaved stereo in place.
    pub fn process(&mut self, data: &mut [f32]) {
        let frames = data.len() / 2;
        let mut done = 0;
        while done < frames {
            let n = Self::BLOCK.min(frames - done);
            for b in 0..N {
                if self.current[b] != self.target[b] {
                    let was = self.current[b];
                    let delta = self.target[b] - was;
                    let mut step = delta * self.approach;
                    if self.max_step > 0.0 {
                        step = clamp(step, -self.max_step, self.max_step);
                    }
                    self.current[b] =
                        if delta.abs() <= 1e-4 || step.abs() >= delta.abs() { self.target[b] } else { was + step };
                    if was == 0.0 {
                        self.left[b].reset();
                        self.right[b].reset();
                    }
                    self.refresh(b);
                }
                if self.current[b] == 0.0 {
                    continue;
                }
                let (left, right) = (&mut self.left[b], &mut self.right[b]);
                for frame in data[done * 2..(done + n) * 2].as_chunks_mut::<2>().0 {
                    frame[0] = left.tick(frame[0]);
                    frame[1] = right.tick(frame[1]);
                }
            }
            done += n;
        }
    }

    pub fn coeffs(&self, b: usize, gain_db: f32) -> BiquadCoeffs {
        BiquadCoeffs::peaking(self.rate, self.freqs[b], self.q, f64::from(gain_db))
    }

    fn refresh(&mut self, b: usize) {
        let c = BiquadCoeffs::peaking(self.rate, self.freqs[b], self.q, f64::from(self.current[b]));
        self.left[b].set_coeffs(c);
        self.right[b].set_coeffs(c);
    }
}
