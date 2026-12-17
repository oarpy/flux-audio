use std::f64::consts::PI;

use super::clamp;
use super::fft::Fft;

pub type Bands = [f32; ThirdOctaveAnalyzer::BANDS];

/// Third-octave band power of interleaved stereo, from Hann-windowed FFTs of [`ThirdOctaveAnalyzer::FFT_SIZE`]
/// frames every [`ThirdOctaveAnalyzer::HOP`] frames. Both channels go through one complex FFT and are summed.
#[derive(Clone, Debug)]
pub struct ThirdOctaveAnalyzer {
    fft: Fft,
    rate: f64,
    norm: f32,
    window: Vec<f32>,
    left: Vec<f32>,
    right: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    power: Vec<f32>,
    write: usize,
    since_block: usize,
    filled: usize,
}

impl Default for ThirdOctaveAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl ThirdOctaveAnalyzer {
    pub const FIRST_BAND: i32 = -14;
    pub const LAST_BAND: i32 = 12;
    pub const BANDS: usize = (Self::LAST_BAND - Self::FIRST_BAND + 1) as usize;
    pub const FFT_SIZE: usize = 16384;
    pub const HOP: usize = 8192;

    pub fn new() -> Self {
        let n = Self::FFT_SIZE;
        let mut window = vec![0.0f32; n];
        let mut sum = 0.0f64;
        for (i, w) in window.iter_mut().enumerate() {
            *w = (0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos()) as f32;
            sum += f64::from(*w) * f64::from(*w);
        }
        Self {
            fft: Fft::new(n),
            rate: 48000.0,
            norm: (1.0 / (n as f64 * sum)) as f32,
            window,
            left: vec![0.0; n],
            right: vec![0.0; n],
            re: vec![0.0; n],
            im: vec![0.0; n],
            power: vec![0.0; n / 2],
            write: 0,
            since_block: 0,
            filled: 0,
        }
    }

    pub fn band_center(band: usize) -> f64 {
        1000.0 * 2.0f64.powf(f64::from(band as i32 + Self::FIRST_BAND) / 3.0)
    }

    pub fn band_offset_octaves(band: usize) -> f64 {
        f64::from(band as i32 + Self::FIRST_BAND) / 3.0
    }

    pub fn set_sample_rate(&mut self, rate: f64) {
        self.rate = rate;
        self.reset();
    }

    pub fn reset(&mut self) {
        self.left.fill(0.0);
        self.right.fill(0.0);
        self.write = 0;
        self.since_block = 0;
        self.filled = 0;
    }

    /// Feeds interleaved stereo; `on_block` gets the band powers and the total power after every hop
    /// once a full window has been seen.
    pub fn push(&mut self, data: &[f32], mut on_block: impl FnMut(&Bands, f32)) {
        for frame in data.as_chunks::<2>().0 {
            self.left[self.write] = frame[0];
            self.right[self.write] = frame[1];
            self.write = (self.write + 1) % Self::FFT_SIZE;
            if self.filled < Self::FFT_SIZE {
                self.filled += 1;
            }
            self.since_block += 1;
            if self.since_block >= Self::HOP {
                self.since_block = 0;
                if self.filled >= Self::FFT_SIZE {
                    let mut bands = [0.0; Self::BANDS];
                    let total = self.analyze(&mut bands);
                    on_block(&bands, total);
                }
            }
        }
    }

    fn analyze(&mut self, bands: &mut Bands) -> f32 {
        let n = Self::FFT_SIZE;
        for i in 0..n {
            let src = (self.write + i) % n;
            self.re[i] = self.left[src] * self.window[i];
            self.im[i] = self.right[src] * self.window[i];
        }
        self.fft.forward(&mut self.re, &mut self.im);

        let half = n / 2;
        let (re, im) = (&self.re, &self.im);
        let power = &mut self.power;
        power.fill(0.0);
        let mut total = 0.0f32;
        for k in 1..half {
            let m = n - k;
            let lr = 0.5 * (re[k] + re[m]);
            let li = 0.5 * (im[k] - im[m]);
            let rr = 0.5 * (im[k] + im[m]);
            let ri = -0.5 * (re[k] - re[m]);
            power[k] = (lr * lr + li * li + rr * rr + ri * ri) * self.norm;
            total += power[k];
        }

        let df = self.rate / n as f64;
        for (b, band) in bands.iter_mut().enumerate() {
            let fc = Self::band_center(b);
            let lo = fc * 2.0f64.powf(-1.0 / 6.0);
            let hi = fc * 2.0f64.powf(1.0 / 6.0);
            let first = super::max(1.0, (lo / df).ceil()) as usize;
            let last = super::min((half - 1) as f64, (hi / df).floor()) as usize;
            let bins = power.get(first..=last).unwrap_or_default();
            let mut sum: f64 = bins.iter().map(|&p| f64::from(p)).sum();
            let mut count = bins.len();
            if count == 0 {
                let nearest = clamp((fc / df).round(), 1.0, (half - 1) as f64) as usize;
                sum = f64::from(power[nearest]);
                count = 1;
            }
            *band = (sum / count as f64 * (hi - lo) / df) as f32;
        }
        total
    }
}
