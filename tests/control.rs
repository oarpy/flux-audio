use flux_audio::control::{MAX_GAIN_DB, apply_command, serialize};
use flux_audio::dsp::{Dynamics, Params};

#[test]
fn set_parses_every_field() {
    let mut p = Params::default();
    assert!(apply_command(&mut p, "set 5 7 5 2 1 0 0 0 1 2 -0.35 0 1 night 0"));
    assert!(p.dynamics == Dynamics::Night && p.swap && !p.mono && p.balance < -0.34 && p.gains[1] == 7.0);
}

#[test]
fn bad_commands_change_nothing() {
    let mut p = Params::default();
    assert!(apply_command(&mut p, "set 5 7 5 2 1 0 0 0 1 2 -0.35 0 1 night 0"));
    let mut q = p;
    assert!(!apply_command(&mut q, "set 1 2 3"));
    assert!(!apply_command(&mut q, "dynamics loud"));
    assert!(!apply_command(&mut q, "band 11 3"));
    assert!(!apply_command(&mut q, "unknown"));
    assert!(!apply_command(&mut q, ""));
    assert_eq!(q.gains, p.gains);

    assert!(apply_command(&mut q, "balance 7"));
    assert_eq!(q.balance, 1.0);
    assert!(apply_command(&mut q, "band 3 -4.5"));
    assert_eq!(q.gains[2], -4.5);

    assert!(apply_command(&mut q, "dyneq 1"));
    assert!(q.dynamic_eq);
    assert!(!apply_command(&mut q, "dyneq maybe"));
}

#[test]
fn serialize_round_trips() {
    let mut p = Params::default();
    assert!(apply_command(&mut p, "set 5 7 5 2 1 0 0 0 1 2 -0.35 0 1 night 0"));
    assert_eq!(serialize(&p), "set 5 7 5 2 1 0 0 0 1 2 -0.35 0 1 night 0 0");
    let mut r = Params::default();
    assert!(apply_command(&mut r, &serialize(&p)));
    assert!(r.gains == p.gains && r.dynamics == p.dynamics && r.swap == p.swap && r.balance == p.balance);
}

#[test]
fn dynamic_eq_field_is_optional() {
    let mut legacy = Params::default();
    assert!(apply_command(&mut legacy, "set 0 0 0 0 0 0 0 0 0 0 0 0 0 off 0"));
    assert!(!legacy.dynamic_eq);
    let mut with_dyn = Params::default();
    assert!(apply_command(&mut with_dyn, "set 0 0 0 0 0 0 0 0 0 0 0 0 0 off 0 1"));
    assert!(with_dyn.dynamic_eq);
    let mut round = Params::default();
    assert!(apply_command(&mut round, &serialize(&with_dyn)));
    assert!(round.dynamic_eq);
}

#[test]
fn non_finite_values_are_refused_and_gains_clamped() {
    let mut safe = Params::default();
    assert!(!apply_command(&mut safe, "band 1 nan"));
    assert!(!apply_command(&mut safe, "band 1 inf"));
    assert!(!apply_command(&mut safe, "balance nan"));
    assert!(safe.gains[0] == 0.0 && safe.balance == 0.0);
    assert!(apply_command(&mut safe, "band 1 1000"));
    assert_eq!(safe.gains[0], MAX_GAIN_DB);
    assert!(apply_command(&mut safe, "band 2 -1000"));
    assert_eq!(safe.gains[1], -MAX_GAIN_DB);
}
