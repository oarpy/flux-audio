use std::f64::consts::PI;

use flux_audio::dsp::{CavaCore, MonoOption, Visualizer, VisualizerOptions};
use flux_audio::visualizer_cli::{VisualizerConfig, format_frame, parse_visualizer_args};

/// Interleaved 16-bit-range stereo, continuing from time `t`.
fn tone(left_hz: f64, right_hz: f64, frames: usize, t: &mut f64) -> Vec<f64> {
    let mut out = vec![0.0; frames * 2];
    for i in 0..frames {
        out[2 * i] = (12000.0 * (2.0 * PI * left_hz * *t).sin()).trunc();
        out[2 * i + 1] = (12000.0 * (2.0 * PI * right_hz * *t).sin()).trunc();
        *t += 1.0 / 48000.0;
    }
    out
}

fn peak(bars: &[i32], from: usize, to: usize) -> usize {
    let mut best = from;
    for i in from..to {
        if bars[i] > bars[best] {
            best = i;
        }
    }
    best
}

fn feed(vis: &mut Visualizer, left_hz: f64, right_hz: f64, frames: usize) -> Vec<i32> {
    let mut t = 0.0;
    let mut bars = Vec::new();
    for _ in 0..frames {
        let input = tone(left_hz, right_hz, 800, &mut t);
        bars = vis.execute(&input, input.len() as i32).to_vec();
    }
    bars
}

#[test]
fn cut_offs_match_cava() {
    let cava_cut_offs: [f32; 33] = [
        46.88, 52.73, 64.45, 76.17, 93.75, 117.19, 140.62, 152.34, 187.50, 210.94, 246.09, 292.97, 339.84, 398.44,
        468.75, 550.78, 632.81, 750.00, 878.91, 1019.53, 1195.31, 1406.25, 1640.62, 1921.88, 2250.00, 2636.72, 3093.75,
        3621.09, 4242.19, 4980.47, 5835.94, 6832.03, 8003.91,
    ];
    let mut core = CavaCore::default();
    assert!(core.init(32, 48000, true, 0.77, 50, 8000).is_ok());
    assert_eq!(core.input_size(), 16384);
    for (n, want) in cava_cut_offs.iter().enumerate() {
        assert!((core.cut_off_frequencies()[n] - want).abs() < 0.01, "bar {n}");
    }
    assert!(core.init(32, 48000, true, 0.77, 50, 30000).is_err());
    assert!(core.init(5000, 48000, true, 0.77, 50, 8000).is_err());
}

#[test]
fn stereo_tones_peak_on_their_side() {
    let mut vis = Visualizer::default();
    let o = VisualizerOptions { bars: 32, ..VisualizerOptions::default() };
    assert!(vis.init(&o).is_ok());
    let bars = feed(&mut vis, 100.0, 2000.0, 120);
    assert!(bars.iter().all(|&v| (0..=1000).contains(&v)));
    let (left, right) = (peak(&bars, 0, 16), peak(&bars, 16, 32));
    assert!(bars[left] > 300 && bars[right] > 300);
    assert!(left > 8 && right > 24);
}

#[test]
fn mono_reversed_puts_bass_last_and_silence_falls_to_zero() {
    let o = VisualizerOptions { bars: 32, stereo: false, reverse: true, ..VisualizerOptions::default() };
    let mut mono = Visualizer::default();
    assert!(mono.init(&o).is_ok());
    let bars = feed(&mut mono, 100.0, 100.0, 120);
    assert!(peak(&bars, 0, 32) > 24);

    let silence = vec![0.0; 1600];
    let mut bars = Vec::new();
    for _ in 0..300 {
        bars = mono.execute(&silence, silence.len() as i32).to_vec();
    }
    assert!(bars.iter().all(|&v| v == 0));
}

#[test]
fn bad_options_are_refused() {
    let mut vis = Visualizer::default();
    let mut o = VisualizerOptions { bars: 31, ..VisualizerOptions::default() };
    assert!(vis.init(&o).is_err());
    o.bars = 32;
    o.sensitivity = 0;
    assert!(vis.init(&o).is_err());
}

#[test]
fn arguments_parse_like_cava_options() {
    let mut cfg = VisualizerConfig::default();
    let args = [
        "--bars",
        "48",
        "--framerate=30",
        "--channels",
        "mono",
        "--mono-option",
        "left",
        "--eq",
        "1,0.5,2",
        "--monstercat",
        "1.5",
        "--autosens",
        "0",
        "--source",
        "foo.monitor",
    ];
    assert!(parse_visualizer_args(&args, &mut cfg).is_ok());
    let o = &cfg.options;
    assert!(o.bars == 48 && o.framerate == 30 && !o.stereo && !o.autosens);
    assert!(o.mono_option == MonoOption::Left && o.eq.len() == 3 && o.eq[1] == 0.5);
    assert!(o.monstercat == 1.5 && cfg.source == "foo.monitor");
    assert!(parse_visualizer_args(&["--bars"], &mut cfg).is_err());
    assert!(parse_visualizer_args(&["--bars", "x"], &mut cfg).is_err());
    assert!(parse_visualizer_args(&["--channels", "quad"], &mut cfg).is_err());
    assert!(parse_visualizer_args(&["--eq", "1,,2"], &mut cfg).is_err());
    assert!(parse_visualizer_args(&["--colors", "1"], &mut cfg).is_err());
}

#[test]
fn eq_gains_spread_over_the_bars() {
    let mut cfg = VisualizerConfig::default();
    assert!(parse_visualizer_args(&["--bars", "4", "--channels", "mono", "--eq", "0,1"], &mut cfg).is_ok());
    let mut vis = Visualizer::default();
    assert!(vis.init(&cfg.options).is_ok());
    let bars = feed(&mut vis, 70.0, 70.0, 60);
    assert!(bars[0] == 0 && bars[1] == 0);
}

#[test]
fn frames_are_json_arrays() {
    let mut line = String::new();
    format_frame(&[0, 1000, 5, 120, 999, 1200], 1000, &mut line);
    assert_eq!(line, "[0,1,0.005,0.12,0.999,1]\n");
}
