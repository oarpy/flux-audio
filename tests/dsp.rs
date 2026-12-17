use std::f64::consts::PI;

use flux_audio::dsp::{Chain, Dynamics, Equalizer, Limiter, Params};

const RATE: f64 = 48000.0;

fn tone(freq: f64, amp: f64, frames: usize, l: f64, r: f64) -> Vec<f32> {
    let mut v = vec![0.0f32; frames * 2];
    for i in 0..frames {
        let s = amp * (2.0 * PI * freq * i as f64 / RATE).sin();
        v[2 * i] = (s * l) as f32;
        v[2 * i + 1] = (s * r) as f32;
    }
    v
}

fn rms_db(v: &[f32], from: usize, ch: usize) -> f64 {
    let mut sum = 0.0f64;
    let mut n = 0usize;
    for i in from..v.len() / 2 {
        sum += f64::from(v[2 * i + ch] * v[2 * i + ch]);
        n += 1;
    }
    10.0 * (sum / n as f64 + 1e-20).log10()
}

fn make_chain(p: &Params) -> Chain {
    let mut c = Chain::default();
    c.set_sample_rate(RATE);
    c.set_params(p);
    c
}

fn process(c: &mut Chain, v: &mut [f32]) {
    for block in v.chunks_mut(480 * 2) {
        c.process(block);
    }
}

fn noise(frames: usize, lowpass_hz: f64, low_mix: f64, seed: u32) -> Vec<f32> {
    let mut v = vec![0.0f32; frames * 2];
    let mut state = seed;
    let mut white = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        f64::from(state >> 8) / 8388608.0 - 1.0
    };
    let a = 1.0 - (-2.0 * PI * lowpass_hz / RATE).exp();
    let mut lp = 0.0;
    for i in 0..frames {
        let w = white();
        lp += a * (w - lp);
        let s = 0.05 * (low_mix * lp * 6.0 + (1.0 - low_mix) * w);
        v[2 * i] = s as f32;
        v[2 * i + 1] = s as f32;
    }
    v
}

fn peak(v: &[f32]) -> f32 {
    v.iter().fold(0.0f32, |p, s| p.max(s.abs()))
}

#[test]
fn flat_is_bit_exact_passthrough() {
    let mut c = make_chain(&Params::default());
    let input = tone(1000.0, 0.5, 48000, 1.0, 1.0);
    let mut out = input.clone();
    process(&mut c, &mut out);
    assert!(input == out);
}

#[test]
fn band_boost_at_center() {
    for band in [0, 2, 5, 7, 9] {
        let mut p = Params::default();
        p.gains[band] = 6.0;
        let mut c = make_chain(&p);
        let input = tone(Equalizer::FREQS[band], 0.1, 96000, 1.0, 1.0);
        let mut out = input.clone();
        process(&mut c, &mut out);
        let gain = rms_db(&out, 48000, 0) - rms_db(&input, 48000, 0);
        assert!((gain - 6.0).abs() < 0.15, "band {band} +6 dB at center: got {gain:.4} want 6");
    }
}

#[test]
fn boost_at_1k_leaves_100hz_flat() {
    let mut p = Params::default();
    p.gains[5] = 6.0;
    let mut c = make_chain(&p);
    let input = tone(100.0, 0.1, 96000, 1.0, 1.0);
    let mut out = input.clone();
    process(&mut c, &mut out);
    let gain = rms_db(&out, 48000, 0) - rms_db(&input, 48000, 0);
    assert!(gain.abs() < 1.0, "got {gain:.4} want 0");
}

#[test]
fn mono_sums_to_both_channels() {
    let p = Params { mono: true, ..Params::default() };
    let mut c = make_chain(&p);
    let mut v = tone(500.0, 0.4, 9600, 1.0, 0.0);
    let input = v.clone();
    process(&mut c, &mut v);
    for i in 2400..9600 {
        assert!((v[2 * i] - 0.5 * input[2 * i]).abs() < 1e-5 && v[2 * i] == v[2 * i + 1], "frame {i}");
    }
}

#[test]
fn swap_exchanges_channels() {
    let p = Params { swap: true, ..Params::default() };
    let mut c = make_chain(&p);
    let mut v = tone(500.0, 0.4, 9600, 1.0, 0.0);
    let input = v.clone();
    process(&mut c, &mut v);
    for i in 0..9600 {
        assert!(v[2 * i] == input[2 * i + 1] && v[2 * i + 1] == input[2 * i], "frame {i}");
    }
}

#[test]
fn balance_attenuates_left_by_half() {
    let p = Params { balance: 0.5, ..Params::default() };
    let mut c = make_chain(&p);
    let mut v = tone(500.0, 0.4, 48000, 1.0, 1.0);
    process(&mut c, &mut v);
    let (l, r) = (rms_db(&v, 24000, 0), rms_db(&v, 24000, 1));
    let want = 20.0 * 0.5f64.log10();
    assert!(((l - r) - want).abs() < 0.05, "got {:.4} want {want:.4}", l - r);
}

#[test]
fn balanced_compressor_steady_state_gain() {
    let p = Params { dynamics: Dynamics::Balanced, ..Params::default() };
    let mut c = make_chain(&p);
    let input = tone(1000.0, 0.5, 96000, 1.0, 1.0);
    let mut out = input.clone();
    process(&mut c, &mut out);
    let level_db = rms_db(&input, 48000, 0);
    let want = -26.0 + (level_db + 26.0) / 2.8 - level_db;
    let gain = rms_db(&out, 72000, 0) - rms_db(&input, 72000, 0);
    assert!((gain - want).abs() < 0.4, "got {gain:.4} want {want:.4}");
}

#[test]
fn quiet_signal_below_knee_is_untouched() {
    let p = Params { dynamics: Dynamics::Night, ..Params::default() };
    let mut c = make_chain(&p);
    let input = tone(1000.0, 0.002, 96000, 1.0, 1.0);
    let mut out = input.clone();
    process(&mut c, &mut out);
    let gain = rms_db(&out, 72000, 0) - rms_db(&input, 72000, 0);
    assert!(gain.abs() < 0.1, "got {gain:.4} want 0");
}

#[test]
fn limiter_never_exceeds_minus_1_dbfs() {
    let p = Params { dynamics: Dynamics::Balanced, ..Params::default() };
    let mut c = make_chain(&p);
    let mut v = tone(220.0, 0.1, 48000, 1.0, 1.0);
    let burst = tone(220.0, 3.0, 9600, 1.0, 1.0);
    v[24000 * 2..24000 * 2 + burst.len()].copy_from_slice(&burst);
    process(&mut c, &mut v);
    let peak = peak(&v);
    let ceiling = 10.0f64.powf(-1.0 / 20.0);
    assert!(f64::from(peak) <= ceiling + 1e-6, "got {peak:.4} want {ceiling:.4}");
}

#[test]
fn bypass_leaves_audio_untouched() {
    let mut p = Params { bypass: true, ..Params::default() };
    p.gains[3] = 12.0;
    let mut c = make_chain(&p);
    let input = tone(250.0, 0.3, 4800, 1.0, 1.0);
    let mut out = input.clone();
    process(&mut c, &mut out);
    assert!(input == out);
}

#[test]
fn dynamic_eq_leaves_silence_silent() {
    let p = Params { dynamic_eq: true, ..Params::default() };
    let mut c = make_chain(&p);
    let mut out = vec![0.0f32; 48000 * 2 * 10];
    process(&mut c, &mut out);
    assert!(out.iter().all(|&s| s == 0.0));
}

#[test]
fn manual_eq_is_ignored_while_dynamic_eq_is_on() {
    let mut with_manual = Params { dynamic_eq: true, ..Params::default() };
    with_manual.gains[5] = 12.0;
    let without_manual = Params { dynamic_eq: true, ..Params::default() };
    let mut a = make_chain(&with_manual);
    let mut b = make_chain(&without_manual);
    let input = noise(48000 * 6, 180.0, 0.9, 3);
    let mut out_a = input.clone();
    let mut out_b = input.clone();
    process(&mut a, &mut out_a);
    process(&mut b, &mut out_b);
    let worst = (48000 * 2 * 2..out_a.len()).map(|i| f64::from((out_a[i] - out_b[i]).abs())).fold(0.0, f64::max);
    assert!(worst < 1e-4, "got {worst:.4} want 0");
}

#[test]
fn turning_dynamic_eq_off_returns_to_flat() {
    let mut p = Params { dynamic_eq: true, ..Params::default() };
    let mut c = make_chain(&p);
    let mut warm = noise(48000 * 20, 180.0, 0.9, 5);
    process(&mut c, &mut warm);
    p.dynamic_eq = false;
    c.set_params(&p);
    let input = tone(500.0, 0.1, 96000, 1.0, 1.0);
    let mut out = input.clone();
    process(&mut c, &mut out);
    let gain = rms_db(&out, 72000, 0) - rms_db(&input, 72000, 0);
    assert!(gain.abs() < 0.05, "got {gain:.4} want 0");
}

/// Varying block sizes (simulating dynamic quantum switches) match fixed-block processing after ramp-in.
#[test]
fn varying_block_sizes_match_fixed() {
    let mut p = Params { balance: 0.2, dynamics: Dynamics::Balanced, ..Params::default() };
    p.gains[2] = 4.5;
    p.gains[5] = -3.0;
    let mut fixed = make_chain(&p);
    let mut varying = make_chain(&p);
    let warm = tone(997.0, 0.4, 4800, 1.0, 1.0);
    let (mut warm_a, mut warm_b) = (warm.clone(), warm);
    process(&mut fixed, &mut warm_a);
    process(&mut varying, &mut warm_b);
    let input = tone(997.0, 0.4, 48000, 1.0, 1.0);
    let mut out_fixed = input.clone();
    let mut out_var = input;
    process(&mut fixed, &mut out_fixed);
    let blocks = [128, 1024, 512, 2048, 256, 128, 2048, 64, 512, 17, 1024];
    let (mut off, mut idx) = (0, 0);
    while off < out_var.len() / 2 {
        let n = blocks[idx % blocks.len()].min(out_var.len() / 2 - off);
        idx += 1;
        varying.process(&mut out_var[off * 2..(off + n) * 2]);
        off += n;
    }
    let worst = out_fixed.iter().zip(&out_var).map(|(a, b)| f64::from((a - b).abs())).fold(0.0, f64::max);
    assert!(worst < 1e-6, "got {worst:e} want 0");
}

/// Runtime sample rate changes preserve EQ gains and the limiter's safety threshold.
#[test]
fn rate_change_preserves_eq_and_safety_limiter() {
    let mut p = Params { dynamics: Dynamics::Off, ..Params::default() };
    p.gains[5] = 6.0;
    let mut c = make_chain(&p);
    c.set_sample_rate(44100.0);
    let frames = 88200;
    let mut input = vec![0.0f32; frames * 2];
    for i in 0..frames {
        let s = (0.1 * (2.0 * PI * Equalizer::FREQS[5] * i as f64 / 44100.0).sin()) as f32;
        input[2 * i] = s;
        input[2 * i + 1] = s;
    }
    let mut out = input.clone();
    process(&mut c, &mut out);
    let gain = rms_db(&out, 44100, 0) - rms_db(&input, 44100, 0);
    assert!((gain - 6.0).abs() < 0.15, "rate change preserves +6 dB eq: got {gain:.4} want 6");

    p.dynamic_eq = true;
    c.set_params(&p);
    c.set_sample_rate(96000.0);
    let mut hot = vec![2.0f32; 9600 * 2];
    process(&mut c, &mut hot);
    let peak = f64::from(peak(&hot));
    let safety = 10.0f64.powf(f64::from(Limiter::SAFETY_THRESHOLD_DB) / 20.0);
    assert!(
        peak <= safety + 1e-5 && peak > 10.0f64.powf(f64::from(Limiter::THRESHOLD_DB) / 20.0) + 0.02,
        "rate change keeps safety limiter: got {peak:.4} want {safety:.4}"
    );
}
