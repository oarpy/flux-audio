//! Measures what the dynamic EQ does to real music.
//!
//! Reads interleaved stereo 32-bit float at 48 kHz on stdin (at least 20 s), runs it through the dynamic EQ
//! and the safety limiter as the daemon would, and reports the deviation from the target slope, the loudness
//! change, peaks, gain drift and the per-band correction over the last two thirds:
//!
//! ```sh
//! ffmpeg -i track.flac -f f32le -ac 2 -ar 48000 - | cargo run --release --example eval
//! ```

use std::io::Read;

use flux_audio::dsp::{BiquadCoeffs, DynamicEq, Limiter, ThirdOctaveAnalyzer};

const RATE: f64 = 48000.0;
const BANDS: usize = ThirdOctaveAnalyzer::BANDS;

type Levels = [f64; BANDS];

/// Average band levels in dB, leaving out blocks below the absolute gate.
fn levels(v: &[f32], from_frame: usize, to_frame: usize) -> Levels {
    let mut analyzer = ThirdOctaveAnalyzer::new();
    analyzer.set_sample_rate(RATE);
    let mut acc = [0.0f64; BANDS];
    let mut blocks = 0;
    analyzer.push(&v[from_frame * 2..to_frame * 2], |b, total| {
        if 10.0 * (f64::from(total) + 1e-20).log10() < -70.0 {
            return;
        }
        for (a, &x) in acc.iter_mut().zip(b) {
            *a += f64::from(x);
        }
        blocks += 1;
    });
    acc.map(|a| 10.0 * (a / f64::from(blocks.max(1)) + 1e-20).log10())
}

/// Weighted RMS deviation from the target slope, with the per-band deviations.
fn deviation(l: &Levels) -> (f64, Levels) {
    let weight = |k| f64::from(DynamicEq::weight_at(ThirdOctaveAnalyzer::band_center(k)));
    let mut dev = [0.0f64; BANDS];
    let (mut mean, mut wsum) = (0.0, 0.0);
    for (k, d) in dev.iter_mut().enumerate() {
        *d = l[k] - f64::from(DynamicEq::TARGET_SLOPE_DB_PER_OCTAVE) * ThirdOctaveAnalyzer::band_offset_octaves(k);
        mean += weight(k) * *d;
        wsum += weight(k);
    }
    mean /= wsum;
    let mut var = 0.0;
    for (k, d) in dev.iter_mut().enumerate() {
        *d -= mean;
        var += weight(k) * *d * *d;
    }
    ((var / wsum).sqrt(), dev)
}

fn k_db(l: &Levels) -> f64 {
    let shelf = BiquadCoeffs::high_shelf(RATE, 1681.97, 0.7072, 3.9998);
    let rlb = BiquadCoeffs::highpass(RATE, 38.13, 0.5003);
    let sum: f64 = (0..BANDS)
        .map(|k| {
            let fc = ThirdOctaveAnalyzer::band_center(k);
            10.0f64.powf((l[k] + shelf.magnitude_db(RATE, fc) + rlb.magnitude_db(RATE, fc)) / 10.0)
        })
        .sum();
    10.0 * sum.log10()
}

fn main() -> std::process::ExitCode {
    let mut bytes = Vec::new();
    if let Err(e) = std::io::stdin().read_to_end(&mut bytes) {
        eprintln!("cannot read stdin: {e}");
        return std::process::ExitCode::FAILURE;
    }
    let input: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)).collect();
    let frames = input.len() / 2;
    if frames < (RATE * 20.0) as usize {
        eprintln!("need at least 20 s of audio");
        return std::process::ExitCode::FAILURE;
    }
    let input = &input[..frames * 2];

    let mut eq = DynamicEq::default();
    eq.set_sample_rate(RATE);
    eq.set_enabled(true);
    let mut limiter = Limiter::default();
    limiter.set_sample_rate(RATE);
    limiter.set_threshold_db(Limiter::SAFETY_THRESHOLD_DB);
    let mut out = input.to_vec();
    let mut eq_only = input.to_vec();

    let mut log: Vec<[f32; DynamicEq::BANK]> = Vec::new();
    let mut next_log = RATE as usize * 10;
    for off in (0..frames).step_by(512) {
        let n = 512.min(frames - off);
        let block = off * 2..(off + n) * 2;
        eq.process(&mut out[block.clone()]);
        eq_only[block.clone()].copy_from_slice(&out[block.clone()]);
        limiter.process(&mut out[block]);
        if off >= next_log {
            log.push(*eq.applied_gains());
            next_log += RATE as usize * 10;
        }
    }
    let drift_max = log
        .windows(2)
        .flat_map(|w| w[1].iter().zip(&w[0]).map(|(b, a)| f64::from((b - a).abs()) / 10.0))
        .fold(0.0, f64::max);

    let from = frames / 3;
    let (a, b, e) = (levels(input, from, frames), levels(&out, from, frames), levels(&eq_only, from, frames));
    let (before, dev) = deviation(&a);
    let (after, _) = deviation(&b);
    let peak = |v: &[f32]| v.iter().fold(0.0f32, |p, s| p.max(s.abs()));
    println!("eval");
    println!("duration            {:.1} s", frames as f64 / RATE);
    println!(
        "deviation from target  before {before:.2} dB  after {after:.2} dB  ({:.0}% lower)",
        100.0 * (1.0 - after / before.max(1e-9))
    );
    println!(
        "K-weighted loudness change  EQ only {:+.2} dB   with limiter {:+.2} dB",
        k_db(&e) - k_db(&a),
        k_db(&b) - k_db(&a)
    );
    println!(
        "peak  in {:.3}  out {:.3} (limit {:.3})",
        peak(input),
        peak(&out),
        10.0f64.powf(f64::from(Limiter::SAFETY_THRESHOLD_DB) / 20.0)
    );
    println!("max gain drift      {drift_max:.3} dB/s (10 s samples)");
    println!("band   fc(Hz)  dev(dB)  applied(dB)");
    for k in 0..BANDS {
        let fc = ThirdOctaveAnalyzer::band_center(k);
        if !(60.0..=16000.0).contains(&fc) {
            continue;
        }
        println!("{fc:6.0}  {fc:7.1}  {:+6.1}   {:+6.1}", dev[k], b[k] - a[k]);
    }
    std::process::ExitCode::SUCCESS
}
