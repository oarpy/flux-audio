use std::f64::consts::PI;

use super::biquad::BiquadCoeffs;
use super::peaking_bank::PeakingBank;
use super::spectrum::{Bands, ThirdOctaveAnalyzer};
use super::{clamp, max, min};

const BANK: usize = DynamicEq::BANK;
const BAND_COUNT: usize = DynamicEq::BAND_COUNT;
const GRID: usize = DynamicEq::GRID;

/// Tilts the long-term spectrum towards a gentle downward slope: third-octave analysis, a deadzone and
/// limits on the correction, a least-squares fit onto a bank of peaking filters, and makeup gain that keeps
/// the K-weighted loudness. Short-term averages take over after a big change, so a new track is caught fast.
#[derive(Clone, Debug)]
pub struct DynamicEq {
    analyzer: ThirdOctaveAnalyzer,
    state: State,
}

#[derive(Clone, Debug)]
struct State {
    rate: f64,
    enabled: bool,
    approach: f32,
    mean_power: f32,
    change: f32,
    makeup: f32,
    makeup_target: f32,
    blocks: usize,

    bank: PeakingBank<BANK>,
    freqs: [f64; BANK],
    grid: [f64; GRID],
    unit: [[f64; BANK]; GRID],
    chol: [[f64; BANK]; BANK],
    fit_weight: [f32; GRID],
    weights: [f32; BAND_COUNT],
    k_weight: [f32; BAND_COUNT],
    slow: [f32; BAND_COUNT],
    fast: [f32; BAND_COUNT],
    gains: [f32; BANK],
}

impl Default for DynamicEq {
    fn default() -> Self {
        Self {
            analyzer: ThirdOctaveAnalyzer::new(),
            state: State {
                rate: 48000.0,
                enabled: false,
                approach: 0.01,
                mean_power: 0.0,
                change: 0.0,
                makeup: 1.0,
                makeup_target: 1.0,
                blocks: 0,
                bank: PeakingBank::default(),
                freqs: [0.0; BANK],
                grid: [0.0; GRID],
                unit: [[0.0; BANK]; GRID],
                chol: [[0.0; BANK]; BANK],
                fit_weight: [0.0; GRID],
                weights: [0.0; BAND_COUNT],
                k_weight: [0.0; BAND_COUNT],
                slow: [0.0; BAND_COUNT],
                fast: [0.0; BAND_COUNT],
                gains: [0.0; BANK],
            },
        }
    }
}

impl DynamicEq {
    pub const BANK: usize = 17;
    pub const BAND_COUNT: usize = ThirdOctaveAnalyzer::BANDS;
    pub const GRID: usize = 54;

    pub const TARGET_SLOPE_DB_PER_OCTAVE: f32 = -2.5;
    pub const DEADZONE_DB: f32 = 2.5;
    pub const STRENGTH: f32 = 0.5;
    pub const CUT_LIMIT_DB: f32 = 6.0;
    pub const BOOST_LIMIT_DB: f32 = 3.0;
    pub const BASS_PREFERENCE_DB: f32 = 1.0;
    pub const BASS_FULL_HZ: f64 = 80.0;
    pub const BASS_ZERO_HZ: f64 = 250.0;
    pub const MAKEUP_MIN_DB: f32 = -6.0;
    pub const MAKEUP_MAX_DB: f32 = 3.0;
    pub const GATE_ABSOLUTE_DB: f32 = -70.0;
    pub const GATE_RELATIVE_DB: f32 = -10.0;
    pub const SLOW_SECONDS: f32 = 8.0;
    pub const FAST_SECONDS: f32 = 1.5;
    pub const MEAN_POWER_SECONDS: f32 = 30.0;
    pub const CHANGE_LOW_DB: f32 = 3.0;
    pub const CHANGE_HIGH_DB: f32 = 8.0;
    pub const CATCH_UP: f32 = 0.3;
    pub const WARMUP_SECONDS: f32 = 4.0;
    pub const SLEW_SECONDS: f32 = 0.25;
    pub const BANK_Q: f64 = 2.0;
    pub const FIT_RIDGE: f32 = 0.02;
    pub const FIT_SMOOTH: f32 = 0.1;
    pub const FIT_CLAMP_LOW: f32 = -8.0;
    pub const FIT_CLAMP_HIGH: f32 = 4.0;

    /// How much a band counts, raised-cosine tapered to zero below 50 Hz and above 16 kHz.
    pub fn weight_at(freq: f64) -> f32 {
        const LOW_ZERO: f64 = 50.0;
        const LOW_FULL: f64 = 100.0;
        const HIGH_FULL: f64 = 10000.0;
        const HIGH_ZERO: f64 = 16000.0;
        if freq <= LOW_ZERO || freq >= HIGH_ZERO {
            return 0.0;
        }
        if freq < LOW_FULL {
            return (0.5 - 0.5 * (PI * (freq / LOW_ZERO).log2() / (LOW_FULL / LOW_ZERO).log2()).cos()) as f32;
        }
        if freq <= HIGH_FULL {
            return 1.0;
        }
        (0.5 + 0.5 * (PI * (freq / HIGH_FULL).log2() / (HIGH_ZERO / HIGH_FULL).log2()).cos()) as f32
    }

    pub fn bass_preference(freq: f64) -> f32 {
        if freq <= Self::BASS_FULL_HZ {
            return Self::BASS_PREFERENCE_DB;
        }
        if freq >= Self::BASS_ZERO_HZ {
            return 0.0;
        }
        Self::BASS_PREFERENCE_DB
            * (0.5
                + 0.5
                    * (PI * (freq / Self::BASS_FULL_HZ).log2() / (Self::BASS_ZERO_HZ / Self::BASS_FULL_HZ).log2())
                        .cos()) as f32
    }

    /// The correction for a deviation from the target: none inside the deadzone, then half of it, with cuts
    /// and boosts softly limited.
    pub fn shape_correction(deviation_db: f32) -> f32 {
        let sq = deviation_db * deviation_db;
        let soft = deviation_db * sq / (sq + Self::DEADZONE_DB * Self::DEADZONE_DB);
        let wanted = -Self::STRENGTH * soft;
        if wanted >= 0.0 {
            Self::BOOST_LIMIT_DB * (wanted / Self::BOOST_LIMIT_DB).tanh()
        } else {
            Self::CUT_LIMIT_DB * (wanted / Self::CUT_LIMIT_DB).tanh()
        }
    }

    pub fn bank_frequencies() -> [f64; BANK] {
        std::array::from_fn(|j| 1000.0 * 2.0f64.powf((j as i32 - 8) as f64 / 2.0))
    }

    pub fn set_sample_rate(&mut self, rate: f64) {
        let s = &mut self.state;
        s.rate = rate;
        self.analyzer.set_sample_rate(rate);
        s.freqs = Self::bank_frequencies();
        s.bank.configure(&s.freqs, Self::BANK_Q, rate);
        s.approach = 1.0 - (-(PeakingBank::<BANK>::BLOCK as f32) / (Self::SLEW_SECONDS * rate as f32)).exp();
        s.prepare_fit();
        s.prepare_weights();
        self.reset();
    }

    pub fn set_enabled(&mut self, on: bool) {
        if on == self.state.enabled {
            return;
        }
        self.state.enabled = on;
        if on {
            self.reset_analysis();
        } else {
            let s = &mut self.state;
            s.gains = [0.0; BANK];
            s.makeup_target = 1.0;
            s.bank.set_target(&s.gains, 0.0, s.approach);
        }
    }

    pub fn reset(&mut self) {
        self.reset_analysis();
        let s = &mut self.state;
        s.gains = [0.0; BANK];
        s.bank.set_target(&s.gains, 0.0, s.approach);
        s.makeup = 1.0;
        s.makeup_target = 1.0;
    }

    pub fn process(&mut self, data: &mut [f32]) {
        let s = &mut self.state;
        if !s.enabled {
            if !s.bank.idle() {
                s.bank.process(data);
            }
            s.apply_makeup(data);
            return;
        }
        self.analyzer.push(data, |bands, total| s.on_block(bands, total));
        s.bank.process(data);
        s.apply_makeup(data);
    }

    pub fn gains(&self) -> &[f32; BANK] {
        &self.state.gains
    }

    pub fn applied_gains(&self) -> &[f32; BANK] {
        self.state.bank.current()
    }

    pub fn makeup_db(&self) -> f32 {
        20.0 * self.state.makeup_target.log10()
    }

    pub fn change_score(&self) -> f32 {
        self.state.change
    }

    fn reset_analysis(&mut self) {
        self.analyzer.reset();
        let s = &mut self.state;
        s.slow = [0.0; BAND_COUNT];
        s.fast = [0.0; BAND_COUNT];
        s.mean_power = 0.0;
        s.blocks = 0;
        s.change = 0.0;
    }
}

impl State {
    fn prepare_weights(&mut self) {
        let shelf = BiquadCoeffs::high_shelf(self.rate, 1681.97, 0.7072, 3.9998);
        let rlb = BiquadCoeffs::highpass(self.rate, 38.13, 0.5003);
        for k in 0..BAND_COUNT {
            let fc = ThirdOctaveAnalyzer::band_center(k);
            self.weights[k] = DynamicEq::weight_at(fc);
            let db = shelf.magnitude_db(self.rate, fc) + rlb.magnitude_db(self.rate, fc);
            self.k_weight[k] = 10.0f64.powf(db / 10.0) as f32;
        }
    }

    fn prepare_fit(&mut self) {
        self.grid = std::array::from_fn(|i| 40.0 * 2.0f64.powf(i as f64 / 6.0));
        let mut a = [[0.0f64; BANK]; GRID];
        for j in 0..BANK {
            let unit = BiquadCoeffs::peaking(self.rate, self.freqs[j], DynamicEq::BANK_Q, 1.0);
            for i in 0..GRID {
                a[i][j] = unit.magnitude_db(self.rate, self.grid[i]);
            }
        }
        self.unit = a;
        for i in 0..GRID {
            self.fit_weight[i] = max(0.1f32, DynamicEq::weight_at(self.grid[i]));
        }

        let mut m = [[0.0f64; BANK]; BANK];
        for p in 0..BANK {
            for q in 0..BANK {
                let mut acc = 0.0;
                for i in 0..GRID {
                    acc += f64::from(self.fit_weight[i]) * a[i][p] * a[i][q];
                }
                m[p][q] = acc;
            }
        }
        let ridge = f64::from(DynamicEq::FIT_RIDGE);
        let smooth = f64::from(DynamicEq::FIT_SMOOTH);
        for (p, row) in m.iter_mut().enumerate() {
            row[p] += ridge;
        }
        for p in 0..BANK - 1 {
            m[p][p] += smooth;
            m[p + 1][p + 1] += smooth;
            m[p][p + 1] -= smooth;
            m[p + 1][p] -= smooth;
        }
        self.chol = [[0.0; BANK]; BANK];
        for i in 0..BANK {
            for j in 0..=i {
                let mut sum = m[i][j];
                for k in 0..j {
                    sum -= self.chol[i][k] * self.chol[j][k];
                }
                self.chol[i][j] = if i == j { max(sum, 1e-9).sqrt() } else { sum / self.chol[j][j] };
            }
        }
    }

    fn solve(&self, rhs: &[f64; BANK], out: &mut [f64; BANK]) {
        let mut y = [0.0f64; BANK];
        for i in 0..BANK {
            let mut sum = rhs[i];
            for k in 0..i {
                sum -= self.chol[i][k] * y[k];
            }
            y[i] = sum / self.chol[i][i];
        }
        for i in (0..BANK).rev() {
            let mut sum = y[i];
            for k in i + 1..BANK {
                sum -= self.chol[k][i] * out[k];
            }
            out[i] = sum / self.chol[i][i];
        }
    }

    fn project_residual(&self, residual: &[f64; GRID], rhs: &mut [f64; BANK]) {
        for j in 0..BANK {
            let mut acc = 0.0;
            for i in 0..GRID {
                acc += f64::from(self.fit_weight[i]) * self.unit[i][j] * residual[i];
            }
            rhs[j] = acc;
        }
    }

    fn fit_gains(&self, desired: &[f32; BAND_COUNT]) -> [f32; BANK] {
        let mut target = [0.0f64; GRID];
        for i in 0..GRID {
            let pos = (self.grid[i] / 1000.0).log2() * 3.0 - f64::from(ThirdOctaveAnalyzer::FIRST_BAND);
            target[i] = if pos <= 0.0 {
                f64::from(desired[0])
            } else if pos >= (BAND_COUNT - 1) as f64 {
                f64::from(desired[BAND_COUNT - 1])
            } else {
                let lo = pos as usize;
                let t = pos - lo as f64;
                f64::from(desired[lo]) * (1.0 - t) + f64::from(desired[lo + 1]) * t
            };
        }
        let (low, high) = (f64::from(DynamicEq::FIT_CLAMP_LOW), f64::from(DynamicEq::FIT_CLAMP_HIGH));
        let mut g = [0.0f64; BANK];
        let mut rhs = [0.0f64; BANK];
        let mut step = [0.0f64; BANK];
        self.project_residual(&target, &mut rhs);
        self.solve(&rhs, &mut g);
        for _ in 0..2 {
            let mut residual = [0.0f64; GRID];
            for i in 0..GRID {
                let mut h = 0.0;
                for j in 0..BANK {
                    h += BiquadCoeffs::peaking(self.rate, self.freqs[j], DynamicEq::BANK_Q, g[j])
                        .magnitude_db(self.rate, self.grid[i]);
                }
                residual[i] = target[i] - h;
            }
            self.project_residual(&residual, &mut rhs);
            self.solve(&rhs, &mut step);
            for j in 0..BANK {
                g[j] = clamp(g[j] + step[j], low, high);
            }
        }
        g.map(|v| clamp(v, low, high) as f32)
    }

    fn realized_db(&self, g: &[f32; BANK], freq: f64) -> f32 {
        let mut h = 0.0f64;
        for j in 0..BANK {
            h += BiquadCoeffs::peaking(self.rate, self.freqs[j], DynamicEq::BANK_Q, f64::from(g[j]))
                .magnitude_db(self.rate, freq);
        }
        h as f32
    }

    fn on_block(&mut self, bands: &Bands, total: f32) {
        let total_db = 10.0 * (total + 1e-20f32).log10();
        if total_db < DynamicEq::GATE_ABSOLUTE_DB {
            return;
        }
        if self.mean_power > 0.0 && total_db < 10.0 * self.mean_power.log10() + DynamicEq::GATE_RELATIVE_DB {
            return;
        }

        let hop = ThirdOctaveAnalyzer::HOP as f32;
        let rate = self.rate as f32;
        self.mean_power = if self.mean_power == 0.0 {
            total
        } else {
            self.mean_power + (1.0 - (-hop / (DynamicEq::MEAN_POWER_SECONDS * rate)).exp()) * (total - self.mean_power)
        };
        self.blocks += 1;
        let uniform = 1.0 / self.blocks as f32;
        let alpha_slow = max(uniform, 1.0 - (-hop / (DynamicEq::SLOW_SECONDS * rate)).exp());
        let alpha_fast = max(uniform, 1.0 - (-hop / (DynamicEq::FAST_SECONDS * rate)).exp());
        for k in 0..BAND_COUNT {
            self.slow[k] += alpha_slow * (bands[k] - self.slow[k]);
            self.fast[k] += alpha_fast * (bands[k] - self.fast[k]);
        }

        let mut weight_sum = 0.0f32;
        let mut mean_diff = 0.0f32;
        let mut diff = [0.0f32; BAND_COUNT];
        for k in 0..BAND_COUNT {
            diff[k] = 10.0 * ((self.fast[k] + 1e-20) / (self.slow[k] + 1e-20)).log10();
            mean_diff += self.weights[k] * diff[k];
            weight_sum += self.weights[k];
        }
        mean_diff /= max(weight_sum, 1e-6);
        let mut rms = 0.0f32;
        for k in 0..BAND_COUNT {
            rms += self.weights[k] * (diff[k] - mean_diff) * (diff[k] - mean_diff);
        }
        self.change = (rms / max(weight_sum, 1e-6)).sqrt();
        let blend = clamp(
            (self.change - DynamicEq::CHANGE_LOW_DB) / (DynamicEq::CHANGE_HIGH_DB - DynamicEq::CHANGE_LOW_DB),
            0.0,
            1.0,
        );

        let mut effective = [0.0f32; BAND_COUNT];
        for k in 0..BAND_COUNT {
            effective[k] = (1.0 - blend) * self.slow[k] + blend * self.fast[k];
            self.slow[k] += blend * DynamicEq::CATCH_UP * (self.fast[k] - self.slow[k]);
        }

        let mut deviation = [0.0f32; BAND_COUNT];
        let mut mean = 0.0f32;
        for k in 0..BAND_COUNT {
            let level = 10.0 * (effective[k] + 1e-20).log10();
            deviation[k] =
                level - DynamicEq::TARGET_SLOPE_DB_PER_OCTAVE * ThirdOctaveAnalyzer::band_offset_octaves(k) as f32;
            mean += self.weights[k] * deviation[k];
        }
        mean /= max(weight_sum, 1e-6);

        let mut smooth = [0.0f32; BAND_COUNT];
        for k in 0..BAND_COUNT {
            let prev = deviation[k.saturating_sub(1)];
            let next = deviation[min(BAND_COUNT - 1, k + 1)];
            smooth[k] = 0.25 * prev + 0.5 * deviation[k] + 0.25 * next - mean;
        }

        let warm = min(1.0, self.blocks as f32 * hop / (DynamicEq::WARMUP_SECONDS * rate));
        let mut desired = [0.0f32; BAND_COUNT];
        for k in 0..BAND_COUNT {
            desired[k] = (DynamicEq::shape_correction(smooth[k]) * self.weights[k]
                + DynamicEq::bass_preference(ThirdOctaveAnalyzer::band_center(k)))
                * warm;
        }

        let fitted = self.fit_gains(&desired);
        self.gains = fitted;

        let mut num = 0.0f32;
        let mut den = 0.0f32;
        for k in 0..BAND_COUNT {
            let response = self.realized_db(&fitted, ThirdOctaveAnalyzer::band_center(k));
            let p = effective[k] * self.k_weight[k];
            num += p * 10.0f32.powf(response / 10.0);
            den += p;
        }
        let delta_db = 10.0 * (max(num, 1e-20) / max(den, 1e-20)).log10();
        self.makeup_target = 10.0f32.powf(clamp(-delta_db, DynamicEq::MAKEUP_MIN_DB, DynamicEq::MAKEUP_MAX_DB) / 20.0);

        self.bank.set_target(&self.gains, 0.0, self.approach);
    }

    fn apply_makeup(&mut self, data: &mut [f32]) {
        if self.makeup == self.makeup_target {
            if self.makeup != 1.0 {
                for s in data.iter_mut() {
                    *s *= self.makeup;
                }
            }
            return;
        }
        let coef = 1.0 - (-1.0 / (DynamicEq::SLEW_SECONDS * self.rate as f32)).exp();
        for frame in data.as_chunks_mut::<2>().0 {
            self.makeup += coef * (self.makeup_target - self.makeup);
            frame[0] *= self.makeup;
            frame[1] *= self.makeup;
        }
        if (self.makeup - self.makeup_target).abs() < 1e-5 {
            self.makeup = self.makeup_target;
        }
    }
}
