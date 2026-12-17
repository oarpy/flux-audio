// CavaCore and the output stage of Visualizer are ported from cava 1.0.0 (cavacore.c and cava.c):
//
// Copyright (c) 2022 Karl Stavestrand <karl@stavestrand.no>
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use std::f64::consts::PI;

use super::fft::BasicFft;
use super::{clamp, max, min};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MonoOption {
    #[default]
    Average,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VisualizerOptions {
    pub bars: i32,
    pub framerate: i32,
    pub sensitivity: i32,
    pub autosens: bool,
    pub noise_reduction: i32,
    pub lower_cutoff: i32,
    pub higher_cutoff: i32,
    pub stereo: bool,
    pub mono_option: MonoOption,
    pub reverse: bool,
    pub monstercat: f64,
    pub waves: bool,
    pub eq: Vec<f64>,
    pub sample_rate: i32,
    pub range: i32,
}

impl Default for VisualizerOptions {
    fn default() -> Self {
        Self {
            bars: 64,
            framerate: 60,
            sensitivity: 100,
            autosens: true,
            noise_reduction: 77,
            lower_cutoff: 50,
            higher_cutoff: 8000,
            stereo: true,
            mono_option: MonoOption::Average,
            reverse: false,
            monstercat: 0.0,
            waves: false,
            eq: Vec::new(),
            sample_rate: 48000,
            range: 1000,
        }
    }
}

/// cavacore: two Hann-windowed FFTs, a long one for the bars below 100 Hz and a short one for the rest,
/// log-spaced bars, gravity falloff, integral smoothing and automatic sensitivity. The input is interleaved
/// stereo in the 16-bit range.
#[derive(Clone, Debug, Default)]
pub struct CavaCore {
    bars: i32,
    rate: i32,
    bass_bars: i32,
    frame_skip: i32,
    bass_size: i32,
    size: i32,
    input_size: i32,
    autosens: bool,
    sens_init: bool,
    sens: f64,
    framerate: f64,
    noise_reduction: f64,
    bass_fft: Option<BasicFft<f64>>,
    fft: Option<BasicFft<f64>>,
    input: Vec<f64>,
    bass_window: Vec<f64>,
    window: Vec<f64>,
    bass_re: Vec<f64>,
    bass_im: Vec<f64>,
    re: Vec<f64>,
    im: Vec<f64>,
    fall: Vec<f64>,
    mem: Vec<f64>,
    peak: Vec<f64>,
    prev: Vec<f64>,
    eq: Vec<f64>,
    lower: Vec<i32>,
    upper: Vec<i32>,
    cut_off: Vec<f32>,
}

impl CavaCore {
    pub const CHANNELS: i32 = 2;

    pub fn init(
        &mut self,
        bars: i32,
        rate: i32,
        autosens: bool,
        noise_reduction: f64,
        low_cut_off: i32,
        high_cut_off: i32,
    ) -> Result<(), String> {
        let mut fft_size = 512;
        if rate > 8125 && rate <= 16250 {
            fft_size *= 2;
        } else if rate > 16250 && rate <= 32500 {
            fft_size *= 4;
        } else if rate > 32500 && rate <= 75000 {
            fft_size *= 8;
        } else if rate > 75000 && rate <= 150000 {
            fft_size *= 16;
        } else if rate > 150000 && rate <= 300000 {
            fft_size *= 32;
        } else if rate > 300000 {
            fft_size *= 64;
        }

        if !(1..=384000).contains(&rate) {
            return Err(format!("illegal sample rate: {rate}"));
        }
        if bars < 1 {
            return Err("number of bars must be a positive integer".into());
        }
        if bars > fft_size / 2 + 1 {
            return Err(format!("number of bars can't be more than {} at {rate} Hz", fft_size / 2 + 1));
        }
        if low_cut_off < 1 || high_cut_off < 1 {
            return Err("cutoff frequencies must be positive".into());
        }
        if low_cut_off >= high_cut_off {
            return Err("higher cutoff must be higher than lower cutoff".into());
        }
        if high_cut_off > rate / 2 {
            return Err("higher cutoff can't be higher than sample rate / 2".into());
        }

        self.bars = bars;
        self.rate = rate;
        self.autosens = autosens;
        self.sens = 1.0;
        self.sens_init = true;
        self.framerate = 75.0;
        self.frame_skip = 1;
        self.noise_reduction = noise_reduction;

        self.bass_size = fft_size * 2;
        self.size = fft_size;
        self.input_size = self.bass_size * Self::CHANNELS;
        let (bass_size, size) = (self.bass_size as usize, self.size as usize);
        self.input = vec![0.0; self.input_size as usize];
        self.bass_window =
            (0..bass_size).map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / f64::from(self.bass_size - 1)).cos())).collect();
        self.window = (0..size).map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / f64::from(self.size - 1)).cos())).collect();
        self.bass_fft = Some(BasicFft::new(bass_size));
        self.fft = Some(BasicFft::new(size));
        self.bass_re = vec![0.0; bass_size];
        self.bass_im = vec![0.0; bass_size];
        self.re = vec![0.0; size];
        self.im = vec![0.0; size];

        let count = (bars * Self::CHANNELS) as usize;
        self.fall = vec![0.0; count];
        self.mem = vec![0.0; count];
        self.peak = vec![0.0; count];
        self.prev = vec![0.0; count];

        let slots = bars as usize + 1;
        self.lower = vec![0; slots];
        self.upper = vec![0; slots];
        self.cut_off = vec![0.0; slots];
        self.eq = vec![0.0; slots];

        let bass_cut_off = 100.0f32;
        let frequency_constant =
            f64::from((low_cut_off as f32 / high_cut_off as f32).log10() / (1.0 / (bars as f32 + 1.0) - 1.0));
        let mut relative = vec![0.0f32; slots];
        self.bass_bars = 0;
        let mut first_bar = true;
        let min_bandwidth = (rate / self.bass_size) as f32;
        let (lower, upper, cut_off) = (&mut self.lower, &mut self.upper, &mut self.cut_off);

        for n in 0..slots {
            let mut coefficient = -frequency_constant;
            coefficient += f64::from((n as f32 + 1.0) / (bars as f32 + 1.0)) * frequency_constant;
            cut_off[n] = (f64::from(high_cut_off) * 10.0f64.powf(coefficient)) as f32;
            if n > 0 && cut_off[n - 1] >= cut_off[n] {
                cut_off[n] = cut_off[n - 1] + min_bandwidth;
            }

            relative[n] = cut_off[n] / (rate / 2) as f32;

            if cut_off[n] < bass_cut_off {
                lower[n] = (relative[n] * (self.bass_size / 2) as f32) as i32;
                self.bass_bars += 1;
                if self.bass_bars > 1 {
                    first_bar = false;
                }
                if lower[n] > self.bass_size / 2 {
                    lower[n] = self.bass_size / 2;
                }
            } else {
                lower[n] = (relative[n] * (self.size / 2) as f32).ceil() as i32;
                if n as i32 == self.bass_bars {
                    first_bar = true;
                    if n > 0 {
                        upper[n - 1] = (relative[n] * (self.bass_size / 2) as f32 - 1.0) as i32;
                    }
                } else {
                    first_bar = false;
                }
                if lower[n] > self.size / 2 {
                    lower[n] = self.size / 2;
                }
            }

            if n > 0 {
                if !first_bar {
                    upper[n - 1] = lower[n] - 1;
                    if lower[n] <= lower[n - 1] {
                        let limit =
                            if (n as i32) < self.bass_bars { self.bass_size / 2 + 1 } else { self.size / 2 + 1 };
                        if lower[n - 1] + 1 < limit {
                            lower[n] = lower[n - 1] + 1;
                            upper[n - 1] = lower[n] - 1;
                        }
                    }
                } else if upper[n - 1] < lower[n - 1] {
                    upper[n - 1] = lower[n - 1] + 1;
                }
            }

            relative[n] = if (n as i32) < self.bass_bars {
                lower[n] as f32 / (self.bass_size as f32 / 2.0)
            } else {
                lower[n] as f32 / (self.size as f32 / 2.0)
            };
            cut_off[n] = relative[n] * (rate as f32 / 2.0);
        }

        for n in 0..bars as usize {
            let mut eq = 1.0 / 2.0f64.powi(28);
            eq *= f64::from(cut_off[n + 1]).powf(0.85);
            eq /= f64::from(if (n as i32) < self.bass_bars { self.bass_size } else { self.size }).log2();
            eq /= f64::from(upper[n] - lower[n] + 1);
            self.eq[n] = eq;
        }
        Ok(())
    }

    pub fn input_size(&self) -> i32 {
        self.input_size
    }

    pub fn bars(&self) -> i32 {
        self.bars
    }

    pub fn cut_off_frequencies(&self) -> &[f32] {
        &self.cut_off
    }

    /// Writes bars() left channel values followed by bars() right channel values, lowest frequency first.
    pub fn execute(&mut self, input: &[f64], new_samples: i32, out: &mut [f64]) {
        let new_samples = new_samples.min(self.input_size);
        let input_size = self.input_size as usize;

        let mut silence = true;
        if new_samples > 0 {
            self.framerate -= self.framerate / 64.0;
            self.framerate += f64::from(self.rate * self.frame_skip) / f64::from(new_samples / Self::CHANNELS) / 64.0;
            self.frame_skip = 1;

            let fresh = new_samples as usize;
            self.input.copy_within(0..input_size - fresh, fresh);
            for n in 0..fresh {
                self.input[fresh - n - 1] = input[n];
                if input[n] != 0.0 {
                    silence = false;
                }
            }
        } else {
            self.frame_skip += 1;
        }

        for n in 0..self.bass_size as usize {
            self.bass_re[n] = self.bass_window[n] * self.input[n * 2 + 1];
            self.bass_im[n] = self.bass_window[n] * self.input[n * 2];
        }
        for n in 0..self.size as usize {
            self.re[n] = self.window[n] * self.input[n * 2 + 1];
            self.im[n] = self.window[n] * self.input[n * 2];
        }
        if let (Some(bass_fft), Some(fft)) = (&self.bass_fft, &self.fft) {
            bass_fft.forward(&mut self.bass_re, &mut self.bass_im);
            fft.forward(&mut self.re, &mut self.im);
        }

        let bars = self.bars as usize;
        for n in 0..bars {
            let bass = (n as i32) < self.bass_bars;
            let (re, im, size) =
                if bass { (&self.bass_re, &self.bass_im, self.bass_size) } else { (&self.re, &self.im, self.size) };
            let (mut left, mut right) = (0.0f64, 0.0f64);
            for i in self.lower[n]..=self.upper[n] {
                let m = ((size - i) % size) as usize;
                let i = i as usize;
                left += (0.5 * (re[i] + re[m])).hypot(0.5 * (im[i] - im[m]));
                right += (0.5 * (im[i] + im[m])).hypot(0.5 * (re[i] - re[m]));
            }
            out[n] = left * self.eq[n];
            out[n + bars] = right * self.eq[n];
        }

        let count = bars * Self::CHANNELS as usize;
        if self.autosens {
            for v in &mut out[..count] {
                *v *= self.sens;
            }
        }

        let mut overshoot = false;
        let framerate_mod = 66.0 / self.framerate;
        let gravity_mod = framerate_mod.powf(2.5) * 2.0 / self.noise_reduction;
        let integral_mod = framerate_mod.powf(0.1);

        for n in 0..count {
            if out[n] < self.prev[n] && self.noise_reduction > 0.1 {
                out[n] = self.peak[n] * (1.0 - (self.fall[n] * self.fall[n] * gravity_mod));
                if out[n] < 0.0 {
                    out[n] = 0.0;
                }
                self.fall[n] += 0.028;
            } else {
                self.peak[n] = out[n];
                self.fall[n] = 0.0;
            }
            self.prev[n] = out[n];

            out[n] += self.mem[n] * self.noise_reduction / integral_mod;
            self.mem[n] = out[n];
            if self.autosens && out[n] > 1.0 {
                overshoot = true;
                out[n] = 1.0;
            }
        }

        if self.autosens {
            if overshoot {
                self.sens *= 1.0 - (0.02 * framerate_mod);
                self.sens_init = false;
            } else if !silence {
                self.sens *= 1.0 + (0.001 * framerate_mod);
                if self.sens_init {
                    self.sens *= 1.0 + (0.1 * framerate_mod);
                }
            }
        }
    }
}

/// The rest of cava's raw output path: sensitivity, clamping to the range, the [eq] section, monstercat
/// smoothing and the channel layout. Stereo puts the left channel mirrored on the left half and the right
/// channel on the right half, with the low frequencies in the centre.
#[derive(Clone, Debug, Default)]
pub struct Visualizer {
    opt: VisualizerOptions,
    core: CavaCore,
    sens: f64,
    eq_ratio: f64,
    per_channel: i32,
    core_out: Vec<f64>,
    left: Vec<f32>,
    right: Vec<f32>,
    raw: Vec<f32>,
    bars: Vec<i32>,
}

impl Visualizer {
    pub fn init(&mut self, o: &VisualizerOptions) -> Result<(), String> {
        if o.framerate < 1 {
            return Err("framerate can't be less than 1".into());
        }
        if o.sensitivity < 1 {
            return Err("sensitivity needs to be at least 1%".into());
        }
        if o.lower_cutoff > o.higher_cutoff {
            return Err("lower cutoff can't be higher than higher cutoff".into());
        }
        if o.range < 1 {
            return Err("range must be positive".into());
        }
        if o.stereo && o.bars % 2 != 0 {
            return Err("stereo output needs an even number of bars".into());
        }
        if o.bars < if o.stereo { 2 } else { 1 } {
            return Err("too few bars".into());
        }
        self.opt = o.clone();
        if self.opt.lower_cutoff == 0 {
            self.opt.lower_cutoff = 1;
        }
        self.sens = f64::from(o.sensitivity) / 100.0;
        self.per_channel = o.bars / if o.stereo { 2 } else { 1 };
        let noise = clamp(f64::from(o.noise_reduction) / 100.0, 0.0, 1.0);
        self.core.init(self.per_channel, o.sample_rate, o.autosens, noise, self.opt.lower_cutoff, o.higher_cutoff)?;
        let per_channel = self.per_channel as usize;
        self.core_out = vec![0.0; per_channel * CavaCore::CHANNELS as usize];
        self.left = vec![0.0; per_channel];
        self.right = vec![0.0; per_channel];
        self.raw = vec![0.0; o.bars as usize];
        self.bars = vec![0; o.bars as usize];
        self.eq_ratio = if o.eq.is_empty() { 0.0 } else { o.eq.len() as f64 / f64::from(self.per_channel) };
        Ok(())
    }

    pub fn input_size(&self) -> i32 {
        self.core.input_size()
    }

    pub fn bars(&self) -> &[i32] {
        &self.bars
    }

    pub fn options(&self) -> &VisualizerOptions {
        &self.opt
    }

    pub fn execute(&mut self, input: &[f64], new_samples: i32) -> &[i32] {
        self.core.execute(input, new_samples, &mut self.core_out);
        let range = f64::from(self.opt.range);
        for v in &mut self.core_out {
            *v = (*v * self.sens).clamp(0.0, 1.0) * range;
        }
        let per_channel = self.per_channel as usize;
        for n in 0..per_channel {
            let gain =
                if self.opt.eq.is_empty() { 1.0 } else { self.opt.eq[(n as f64 * self.eq_ratio).floor() as usize] };
            self.left[n] = (self.core_out[n] * gain) as f32;
            self.right[n] = (self.core_out[n + per_channel] * gain) as f32;
        }
        if self.opt.monstercat != 0.0 {
            monstercat(&self.opt, &mut self.left);
            monstercat(&self.opt, &mut self.right);
        }

        let total = self.opt.bars as usize;
        let raw = &mut self.raw;
        if self.opt.stereo {
            let half = total / 2;
            for n in 0..total {
                raw[n] = if n < half {
                    if self.opt.reverse { self.left[n] } else { self.left[half - n - 1] }
                } else if self.opt.reverse {
                    self.right[total - n - 1]
                } else {
                    self.right[n - half]
                };
            }
        } else {
            for n in 0..total {
                let v = match self.opt.mono_option {
                    MonoOption::Left => self.left[n],
                    MonoOption::Right => self.right[n],
                    MonoOption::Average => (self.left[n] + self.right[n]) / 2.0,
                };
                raw[if self.opt.reverse { total - n - 1 } else { n }] = v;
            }
        }
        for n in 0..total {
            self.bars[n] = min(raw[n] as i32, self.opt.range);
        }
        &self.bars
    }
}

fn monstercat(opt: &VisualizerOptions, bars: &mut [f32]) {
    let count = bars.len();
    let height_normalizer = if opt.range > 1000 { f64::from(opt.range) / 912.76 } else { 1.0 };
    if opt.waves {
        for z in 0..count {
            bars[z] = (f64::from(bars[z]) / 1.25) as f32;
            for m in (0..z).rev() {
                let de = (z - m) as f64;
                bars[m] = max(f64::from(bars[z]) - height_normalizer * de.powi(2), f64::from(bars[m])) as f32;
            }
            for m in z + 1..count {
                let de = (m - z) as f64;
                bars[m] = max(f64::from(bars[z]) - height_normalizer * de.powi(2), f64::from(bars[m])) as f32;
            }
        }
    } else if opt.monstercat > 0.0 {
        for z in 0..count {
            for m in (0..z).rev() {
                let de = (z - m) as f64;
                bars[m] = max(f64::from(bars[z]) / (opt.monstercat * 1.5).powf(de), f64::from(bars[m])) as f32;
            }
            for m in z + 1..count {
                let de = (m - z) as f64;
                bars[m] = max(f64::from(bars[z]) / (opt.monstercat * 1.5).powf(de), f64::from(bars[m])) as f32;
            }
        }
    }
}
