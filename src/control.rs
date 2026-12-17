//! The control protocol: one command per line over the daemon's socket, and the same `set` line as the
//! saved state.

use crate::dsp::{Dynamics, EQ_BANDS, Params};
use crate::numbers::{format_g, parse_float};

pub const MAX_GAIN_DB: f32 = 24.0;

pub fn dynamics_name(d: Dynamics) -> &'static str {
    match d {
        Dynamics::Balanced => "balanced",
        Dynamics::Night => "night",
        Dynamics::Off => "off",
    }
}

pub fn parse_dynamics(s: &str) -> Option<Dynamics> {
    match s {
        "off" => Some(Dynamics::Off),
        "balanced" => Some(Dynamics::Balanced),
        "night" => Some(Dynamics::Night),
        _ => None,
    }
}

pub fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

/// `set <10 gains> <balance> <mono> <swap> <dynamics> <bypass> <dynamic eq>`.
pub fn serialize(p: &Params) -> String {
    let mut o = String::from("set");
    for g in p.gains {
        o.push(' ');
        o.push_str(&format_g(f64::from(g)));
    }
    o.push(' ');
    o.push_str(&format_g(f64::from(p.balance)));
    for part in [
        if p.mono { "1" } else { "0" },
        if p.swap { "1" } else { "0" },
        dynamics_name(p.dynamics),
        if p.bypass { "1" } else { "0" },
        if p.dynamic_eq { "1" } else { "0" },
    ] {
        o.push(' ');
        o.push_str(part);
    }
    o
}

/// Applies one command to `p`. On any error `p` is left as it was and false is returned.
pub fn apply_command(p: &mut Params, line: &str) -> bool {
    // Split on the blanks of the C locale, as a stream extraction would.
    let mut words = line.split([' ', '\t', '\n', '\x0b', '\x0c', '\r']).filter(|w| !w.is_empty());
    let cmd = words.next().unwrap_or("");
    let args: Vec<&str> = words.collect();
    match parse_into(*p, cmd, &args) {
        Some(next) => {
            *p = next;
            true
        }
        None => false,
    }
}

fn parse_into(mut next: Params, cmd: &str, args: &[&str]) -> Option<Params> {
    let single = || if args.len() == 1 { Some(args[0]) } else { None };
    match cmd {
        "set" => {
            if args.len() != EQ_BANDS + 5 && args.len() != EQ_BANDS + 6 {
                return None;
            }
            for (gain, arg) in next.gains.iter_mut().zip(args) {
                *gain = parse_float(arg)?;
            }
            next.balance = parse_float(args[EQ_BANDS])?;
            next.mono = parse_bool(args[EQ_BANDS + 1])?;
            next.swap = parse_bool(args[EQ_BANDS + 2])?;
            next.dynamics = parse_dynamics(args[EQ_BANDS + 3])?;
            next.bypass = parse_bool(args[EQ_BANDS + 4])?;
            if args.len() == EQ_BANDS + 6 {
                next.dynamic_eq = parse_bool(args[EQ_BANDS + 5])?;
            }
        }
        "eq" => {
            if args.len() != EQ_BANDS {
                return None;
            }
            for (gain, arg) in next.gains.iter_mut().zip(args) {
                *gain = parse_float(arg)?;
            }
        }
        "band" => {
            if args.len() != 2 {
                return None;
            }
            let index = parse_float(args[0])?;
            let gain = parse_float(args[1])?;
            let i = index as i32;
            if !(1..=EQ_BANDS as i32).contains(&i) {
                return None;
            }
            next.gains[(i - 1) as usize] = gain;
        }
        "balance" => next.balance = parse_float(single()?)?,
        "mono" => next.mono = parse_bool(single()?)?,
        "swap" => next.swap = parse_bool(single()?)?,
        "dyneq" => next.dynamic_eq = parse_bool(single()?)?,
        "bypass" => next.bypass = parse_bool(single()?)?,
        "dynamics" => next.dynamics = parse_dynamics(single()?)?,
        _ => return None,
    }

    for g in &mut next.gains {
        *g = g.clamp(-MAX_GAIN_DB, MAX_GAIN_DB);
    }
    next.balance = next.balance.clamp(-1.0, 1.0);
    Some(next)
}
