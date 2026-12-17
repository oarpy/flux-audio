// The loops follow the formulas band by band.
#![allow(clippy::needless_range_loop)]

use std::f64::consts::PI;

use flux_audio::dsp::{BiquadCoeffs, Chain, DynamicEq, Fft, Limiter, Params, ThirdOctaveAnalyzer};

const RATE: f64 = 48000.0;
const BANDS: usize = ThirdOctaveAnalyzer::BANDS;
const BANK: usize = DynamicEq::BANK;

type Levels = [f64; BANDS];

/// Noise on the target slope plus `shape_db`, normalised to -23 dBFS RMS per channel.
fn synth(seconds: f64, shape_db: fn(f64) -> f64, seed: u32) -> Vec<f32> {
    let mut n = 1usize;
    while n < (seconds * RATE) as usize {
        n <<= 1;
    }
    let frames = (seconds * RATE) as usize;
    let mut out = vec![0.0f32; frames * 2];
    let fft = Fft::new(n);
    for ch in 0..2u32 {
        let mut re = vec![0.0f32; n];
        let mut im = vec![0.0f32; n];
        let mut state = seed.wrapping_mul(2654435761).wrapping_add(ch.wrapping_mul(40503)).wrapping_add(1);
        let mut uniform = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(state >> 8) / 16777216.0
        };
        let slope_exp = -(-f64::from(DynamicEq::TARGET_SLOPE_DB_PER_OCTAVE) + 3.0103) / 6.0206;
        for k in 1..n / 2 {
            let f = k as f64 * RATE / n as f64;
            let amp = f.powf(slope_exp) * 10.0f64.powf(shape_db(f) / 20.0);
            let phase = 2.0 * PI * uniform();
            re[k] = (amp * phase.cos()) as f32;
            im[k] = (-amp * phase.sin()) as f32;
            re[n - k] = re[k];
            im[n - k] = -im[k];
        }
        fft.forward(&mut re, &mut im);
        let sum: f64 = re[..frames].iter().map(|&r| f64::from(r) * f64::from(r)).sum();
        let gain = 10.0f64.powf(-23.0 / 20.0) / (sum / frames as f64).sqrt();
        for i in 0..frames {
            out[2 * i + ch as usize] = (f64::from(re[i]) * gain) as f32;
        }
    }
    out
}

fn band_levels(v: &[f32], from_seconds: f64, to_seconds: f64) -> Levels {
    let mut analyzer = ThirdOctaveAnalyzer::new();
    analyzer.set_sample_rate(RATE);
    let mut acc = [0.0f64; BANDS];
    let mut blocks = 0;
    let from = (from_seconds * RATE) as usize;
    let to = (v.len() / 2).min((to_seconds * RATE) as usize);
    analyzer.push(&v[from * 2..to * 2], |b, _| {
        for k in 0..BANDS {
            acc[k] += f64::from(b[k]);
        }
        blocks += 1;
    });
    acc.map(|a| 10.0 * (a / f64::from(blocks.max(1)) + 1e-20).log10())
}

fn deviation_rms(levels: &Levels) -> f64 {
    let mut dev = [0.0f64; BANDS];
    let (mut mean, mut wsum) = (0.0, 0.0);
    for k in 0..BANDS {
        let w = f64::from(DynamicEq::weight_at(ThirdOctaveAnalyzer::band_center(k)));
        dev[k] =
            levels[k] - f64::from(DynamicEq::TARGET_SLOPE_DB_PER_OCTAVE) * ThirdOctaveAnalyzer::band_offset_octaves(k);
        mean += w * dev[k];
        wsum += w;
    }
    mean /= wsum;
    let mut var = 0.0;
    for k in 0..BANDS {
        let w = f64::from(DynamicEq::weight_at(ThirdOctaveAnalyzer::band_center(k)));
        var += w * (dev[k] - mean) * (dev[k] - mean);
    }
    (var / wsum).sqrt()
}

fn ideal_residual_rms(levels: &Levels) -> f64 {
    let mut dev = [0.0f64; BANDS];
    let (mut mean, mut wsum) = (0.0, 0.0);
    for k in 0..BANDS {
        let w = f64::from(DynamicEq::weight_at(ThirdOctaveAnalyzer::band_center(k)));
        dev[k] =
            levels[k] - f64::from(DynamicEq::TARGET_SLOPE_DB_PER_OCTAVE) * ThirdOctaveAnalyzer::band_offset_octaves(k);
        mean += w * dev[k];
        wsum += w;
    }
    mean /= wsum;
    let mut corrected = [0.0f64; BANDS];
    for k in 0..BANDS {
        let w = f64::from(DynamicEq::weight_at(ThirdOctaveAnalyzer::band_center(k)));
        corrected[k] = levels[k] + f64::from(DynamicEq::shape_correction((dev[k] - mean) as f32)) * w;
    }
    deviation_rms(&corrected)
}

fn k_weighted_db(levels: &Levels) -> f64 {
    let shelf = BiquadCoeffs::high_shelf(RATE, 1681.97, 0.7072, 3.9998);
    let rlb = BiquadCoeffs::highpass(RATE, 38.13, 0.5003);
    let mut sum = 0.0;
    for k in 0..BANDS {
        let fc = ThirdOctaveAnalyzer::band_center(k);
        sum += 10.0f64.powf((levels[k] + shelf.magnitude_db(RATE, fc) + rlb.magnitude_db(RATE, fc)) / 10.0);
    }
    10.0 * sum.log10()
}

fn max_abs_diff(a: &Levels, b: &Levels, lo: f64, hi: f64) -> f64 {
    let mut worst = 0.0f64;
    for k in 0..BANDS {
        let fc = ThirdOctaveAnalyzer::band_center(k);
        if fc >= lo && fc <= hi {
            worst = worst.max((a[k] - b[k]).abs());
        }
    }
    worst
}

/// Runs the dynamic EQ alone in blocks of 512 frames, logging the applied gains about once a second.
fn run(input: &[f32], mut gain_log: Option<&mut Vec<[f32; BANK]>>) -> Vec<f32> {
    let mut eq = DynamicEq::default();
    eq.set_sample_rate(RATE);
    eq.set_enabled(true);
    let mut out = input.to_vec();
    let mut next_log = 0;
    for (index, block) in out.chunks_mut(512 * 2).enumerate() {
        let off = index * 512;
        eq.process(block);
        if let Some(log) = gain_log.as_deref_mut()
            && off >= next_log
        {
            log.push(*eq.applied_gains());
            next_log += RATE as usize;
        }
    }
    out
}

fn bass_heavy(f: f64) -> f64 {
    if f < 100.0 {
        8.0
    } else if f < 400.0 {
        8.0 * (1.0 - (f / 100.0).log2() / 2.0)
    } else {
        0.0
    }
}

fn bright(f: f64) -> f64 {
    if f > 3000.0 {
        8.0
    } else if f > 1500.0 {
        8.0 * (f / 1500.0).log2()
    } else {
        0.0
    }
}

fn balanced(_: f64) -> f64 {
    0.0
}

#[test]
fn balanced_music_is_left_alone() {
    let input = synth(40.0, balanced, 1);
    let out = run(&input, None);
    let (a, b) = (band_levels(&input, 20.0, 40.0), band_levels(&out, 20.0, 40.0));
    let worst = max_abs_diff(&a, &b, 100.0, 10000.0);
    assert!(worst < 1.2, "balanced music is left alone (max band change dB): got {worst:.3} want 1.2");
    let (mut lift, mut count) = (0.0, 0);
    for k in 0..BANDS {
        let fc = ThirdOctaveAnalyzer::band_center(k);
        if (55.0..=80.0).contains(&fc) {
            lift += b[k] - a[k];
            count += 1;
        }
    }
    lift /= f64::from(count);
    assert!(
        lift > 0.4 && lift < f64::from(DynamicEq::BASS_PREFERENCE_DB) + 0.5,
        "balanced music gets the small bass preference (dB): got {lift:.3} want {}",
        DynamicEq::BASS_PREFERENCE_DB
    );
}

fn check_tilted(variant: &str, shape: fn(f64) -> f64, seed: u32) {
    let input = synth(45.0, shape, seed);
    let mut log = Vec::new();
    let out = run(&input, Some(&mut log));
    let (a, b) = (band_levels(&input, 25.0, 45.0), band_levels(&out, 25.0, 45.0));
    let (before, after, ideal) = (deviation_rms(&a), deviation_rms(&b), ideal_residual_rms(&a));
    assert!(after < before - 0.3, "{variant}: deviation shrinks (rms dB): got {after:.3} want {:.3}", before - 0.3);
    assert!(
        after < ideal + 0.4,
        "{variant}: realized curve tracks the ideal one (rms dB): got {after:.3} want {:.3}",
        ideal + 0.4
    );

    let d_loud = k_weighted_db(&b) - k_weighted_db(&a);
    assert!(d_loud.abs() < 0.6, "{variant}: K-weighted loudness preserved (dB): got {d_loud:.3} want 0.6");

    let (mut max_cut, mut max_boost) = (0.0f64, 0.0f64);
    for k in 0..BANDS {
        let fc = ThirdOctaveAnalyzer::band_center(k);
        if !(100.0..=10000.0).contains(&fc) {
            continue;
        }
        let d = b[k] - a[k];
        max_cut = max_cut.min(d);
        max_boost = max_boost.max(d);
    }
    let cut_limit = -(f64::from(DynamicEq::CUT_LIMIT_DB) + 2.0);
    assert!(max_cut > cut_limit, "{variant}: cut within limit (dB): got {max_cut:.3} want {cut_limit:.3}");
    let boost_limit = f64::from(DynamicEq::BOOST_LIMIT_DB) + 2.0;
    assert!(max_boost < boost_limit, "{variant}: boost within limit (dB): got {max_boost:.3} want {boost_limit:.3}");

    let mut wobble = 0.0f64;
    for pair in log.windows(2).skip(30) {
        for j in 0..BANK {
            wobble = wobble.max(f64::from((pair[1][j] - pair[0][j]).abs()));
        }
    }
    assert!(wobble < 0.3, "{variant}: steady-state gain drift per second (dB): got {wobble:.3} want 0.3");
}

#[test]
fn bass_heavy_music_is_corrected() {
    check_tilted("bass-heavy", bass_heavy, 2);
}

#[test]
fn bright_music_is_corrected() {
    check_tilted("bright", bright, 3);
}

#[test]
fn track_change_adapts_within_12_s() {
    let mut input = synth(30.0, bass_heavy, 5);
    input.extend(synth(30.0, bright, 6));
    let out = run(&input, None);
    let (a, b) = (band_levels(&input, 42.0, 60.0), band_levels(&out, 42.0, 60.0));
    let (before, after) = (deviation_rms(&a), deviation_rms(&b));
    assert!(after < before * 0.8, "got {after:.3} want {:.3}", before * 0.8);
}

#[test]
fn already_improving_10_s_after_enabling() {
    let input = synth(25.0, bass_heavy, 7);
    let out = run(&input, None);
    let (a, b) = (band_levels(&input, 10.0, 25.0), band_levels(&out, 10.0, 25.0));
    let (before, after) = (deviation_rms(&a), deviation_rms(&b));
    assert!(after < before * 0.9, "got {after:.3} want {:.3}", before * 0.9);
}

#[test]
fn sub_gate_noise_never_steers_the_correction() {
    let mut quiet = vec![0.0f32; RATE as usize * 2 * 30];
    let mut state: u32 = 9;
    for s in &mut quiet {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *s = 3e-5f32 * ((state >> 8) as f32 / 8388608.0 - 1.0);
    }
    let mut eq = DynamicEq::default();
    eq.set_sample_rate(RATE);
    eq.set_enabled(true);
    for block in quiet.chunks_mut(512 * 2) {
        eq.process(block);
    }
    let worst = eq.applied_gains().iter().fold(0.0f64, |w, g| w.max(f64::from(g.abs())));
    assert!(worst == 0.0, "got {worst:.3} want 0");
}

#[test]
fn safety_limiter_engages_and_holds_minus_0_1_dbfs() {
    let p = Params { dynamic_eq: true, ..Params::default() };
    let mut c = Chain::default();
    c.set_sample_rate(RATE);
    c.set_params(&p);
    let mut out = synth(30.0, bass_heavy, 8);
    for s in &mut out {
        *s *= 14.0;
    }
    for block in out.chunks_mut(512 * 2) {
        c.process(block);
    }
    let peak = out[48000 * 2..].iter().fold(0.0f32, |p, s| p.max(s.abs()));
    let ceiling = 10.0f32.powf(Limiter::SAFETY_THRESHOLD_DB / 20.0);
    assert!(peak <= ceiling + 1e-4 && peak > ceiling - 0.05, "got {peak:.3} want {ceiling:.3}");
}

#[test]
fn disabling_returns_to_a_clean_passthrough() {
    let input = synth(20.0, bass_heavy, 10);
    let mut eq = DynamicEq::default();
    eq.set_sample_rate(RATE);
    eq.set_enabled(true);
    let mut out = input;
    for block in out.chunks_mut(512 * 2) {
        eq.process(block);
    }
    eq.set_enabled(false);
    let frames = RATE as usize * 4;
    let mut tail = vec![0.0f32; frames * 2];
    for i in 0..frames {
        let s = 0.1 * (2.0 * std::f32::consts::PI * 500.0 * i as f32 / RATE as f32).sin();
        tail[2 * i] = s;
        tail[2 * i + 1] = s;
    }
    let reference = tail.clone();
    for block in tail.chunks_mut(512 * 2) {
        eq.process(block);
    }
    let worst =
        (RATE as usize * 2 * 3..tail.len()).map(|i| f64::from((tail[i] - reference[i]).abs())).fold(0.0, f64::max);
    assert!(worst < 1e-4, "got {worst:e} want 1e-4");
}
