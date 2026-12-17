//! Options and output format of `flux-audio visualizer`, which follow cava's raw output.

use crate::dsp::{MonoOption, VisualizerOptions};
use crate::numbers::{parse_double, parse_int};

pub const USAGE: &str = "usage: flux-audio visualizer [options]

Captures the default output and prints one frame per line, a JSON array of bar heights from 0 to 1.
A frame equal to the previous one is not printed, so silence ends with a single frame of zeros.

  --bars N             number of bars, even in stereo (64)
  --framerate N        frames per second (60)
  --sensitivity N      sensitivity in percent, applied on top of autosens (100)
  --autosens 0|1       adjust the sensitivity automatically to use the full range (1)
  --noise-reduction N  0 to 100, higher is slower and smoother (77)
  --lower-cutoff HZ    lowest frequency shown (50)
  --higher-cutoff HZ   highest frequency shown (8000)
  --channels MODE      stereo: left channel mirrored on the left, right on the right, bass in the
                       centre; mono: one channel, bass first (stereo)
  --mono-option MODE   average, left or right, for mono (average)
  --reverse 0|1        show the frequencies the other way around (0)
  --monstercat N       monstercat smoothing strength, 0 is off (0)
  --waves 0|1          wave style monstercat smoothing, needs --monstercat (0)
  --eq LIST            comma separated gains spread from the lowest to the highest bars (off)
  --source NAME        auto (default output), auto_input (default input), a node name, or
                       <sink>.monitor (auto)
  --sample-rate N      capture rate in Hz (48000)
";

#[derive(Clone, Debug, PartialEq)]
pub struct VisualizerConfig {
    pub options: VisualizerOptions,
    pub source: String,
}

impl Default for VisualizerConfig {
    fn default() -> Self {
        Self { options: VisualizerOptions::default(), source: "auto".into() }
    }
}

fn parse_switch(s: &str) -> Option<bool> {
    match s {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

fn parse_list(s: &str) -> Option<Vec<f64>> {
    s.split(',').map(parse_double).collect()
}

fn set<T>(slot: &mut T, value: Option<T>) -> bool {
    match value {
        Some(v) => {
            *slot = v;
            true
        }
        None => false,
    }
}

/// Parses `--name value` and `--name=value` pairs into `cfg`, which keeps the defaults for the rest.
/// Options before a bad one are still applied, as the error ends the program anyway.
pub fn parse_visualizer_args<S: AsRef<str>>(args: &[S], cfg: &mut VisualizerConfig) -> Result<(), String> {
    let o = &mut cfg.options;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_ref();
        let (name, value) = match arg.split_once('=') {
            Some((name, value)) => (name, value),
            None if i + 1 < args.len() => {
                i += 1;
                (arg, args[i].as_ref())
            }
            None => return Err(format!("missing value for {arg}")),
        };
        i += 1;

        let ok = match name {
            "--bars" => set(&mut o.bars, parse_int(value)),
            "--framerate" => set(&mut o.framerate, parse_int(value)),
            "--sensitivity" => set(&mut o.sensitivity, parse_int(value)),
            "--autosens" => set(&mut o.autosens, parse_switch(value)),
            "--noise-reduction" => set(&mut o.noise_reduction, parse_int(value)),
            "--lower-cutoff" => set(&mut o.lower_cutoff, parse_int(value)),
            "--higher-cutoff" => set(&mut o.higher_cutoff, parse_int(value)),
            "--reverse" => set(&mut o.reverse, parse_switch(value)),
            "--monstercat" => set(&mut o.monstercat, parse_double(value)),
            "--waves" => set(&mut o.waves, parse_switch(value)),
            "--eq" => {
                // A bad list still clears the previous one.
                o.eq.clear();
                set(&mut o.eq, parse_list(value))
            }
            "--sample-rate" => set(&mut o.sample_rate, parse_int(value)),
            "--source" => {
                cfg.source = value.to_string();
                !value.is_empty()
            }
            "--channels" => {
                o.stereo = value == "stereo";
                value == "stereo" || value == "mono"
            }
            "--mono-option" => set(
                &mut o.mono_option,
                match value {
                    "average" => Some(MonoOption::Average),
                    "left" => Some(MonoOption::Left),
                    "right" => Some(MonoOption::Right),
                    _ => None,
                },
            ),
            _ => return Err(format!("unknown option {name}")),
        };
        if !ok {
            return Err(format!("invalid value for {name}: {value}"));
        }
    }
    Ok(())
}

/// One frame as a JSON array of bar heights from 0 to 1, with a newline.
pub fn format_frame(bars: &[i32], range: i32, out: &mut String) {
    out.clear();
    out.push('[');
    for (i, &v) in bars.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if v <= 0 {
            out.push('0');
        } else if v >= range {
            out.push('1');
        } else {
            let s = format!("{:.6}", f64::from(v) / f64::from(range));
            out.push_str(s.trim_end_matches('0'));
        }
    }
    out.push_str("]\n");
}
