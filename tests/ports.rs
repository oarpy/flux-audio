use std::collections::BTreeMap;

use flux_audio::ports::{PortInfo, match_input_ports, match_monitor_ports, match_output_ports};

fn ports(list: &[(u32, u32, u32, &str, bool, bool)]) -> BTreeMap<u32, PortInfo> {
    list.iter()
        .map(|&(id, node_id, port_id, channel, input, monitor)| {
            (id, PortInfo { id, node_id, port_id, channel: channel.into(), input, monitor })
        })
        .collect()
}

#[test]
fn stereo_sink_with_monitor_ports() {
    let p = ports(&[
        (10, 1, 1, "FR", true, false),
        (11, 1, 0, "FL", true, false),
        (12, 1, 0, "FL", false, true),
        (13, 1, 1, "FR", false, true),
    ]);
    let input = match_input_ports(&p, 1, true);
    assert!(input.valid() && input.left == 11 && input.right == 10);
    let monitor = match_monitor_ports(&p, 1);
    assert!(monitor.valid() && monitor.left == 12 && monitor.right == 13);
    // Non-monitor output ports should not match monitor ports
    assert!(!match_output_ports(&p, 1).valid());
}

#[test]
fn surround_sink_picks_front_left_and_right() {
    let p = ports(&[
        (20, 2, 0, "FC", true, false),
        (21, 2, 1, "LFE", true, false),
        (22, 2, 2, "FL", true, false),
        (23, 2, 3, "FR", true, false),
        (24, 2, 4, "RL", true, false),
        (25, 2, 5, "RR", true, false),
    ]);
    let input = match_input_ports(&p, 2, true);
    assert!(input.valid() && input.left == 22 && input.right == 23);
}

#[test]
fn mono_sink_takes_both_channels() {
    // E.g. Bluetooth HFP
    let p = ports(&[(30, 3, 0, "MONO", true, false)]);
    let input = match_input_ports(&p, 3, true);
    assert!(input.valid() && input.left == 30 && input.right == 30);
    // The filter's own inputs need two distinct channels, so no mono fallback there
    assert!(!match_input_ports(&p, 3, false).valid());
}

#[test]
fn unlabeled_ports_fall_back_to_port_order() {
    let p = ports(&[(40, 4, 1, "AUX1", true, false), (41, 4, 0, "AUX0", true, false), (42, 4, 2, "AUX2", true, false)]);
    let input = match_input_ports(&p, 4, true);
    assert!(input.valid() && input.left == 41 && input.right == 40);
}

#[test]
fn single_unnamed_port_falls_back_to_mono() {
    let p = ports(&[(50, 5, 0, "AUX0", true, false)]);
    let input = match_input_ports(&p, 5, true);
    assert!(input.valid() && input.left == 50 && input.right == 50);
}

#[test]
fn output_ports_ignore_other_nodes_and_inputs() {
    let p = ports(&[
        (60, 6, 0, "FL", true, false),
        (61, 6, 1, "FR", true, false),
        (62, 6, 0, "FL", false, false),
        (63, 6, 1, "FR", false, false),
        (70, 7, 0, "FL", false, false),
    ]);
    let out = match_output_ports(&p, 6);
    assert!(out.valid() && out.left == 62 && out.right == 63);
    assert!(!match_input_ports(&p, 99, true).valid());
}
