//! Picking the left and right ports of a node out of the registry's ports.

use std::collections::BTreeMap;

pub const INVALID_PORT: u32 = u32::MAX;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub id: u32,
    pub node_id: u32,
    pub port_id: u32,
    pub channel: String,
    pub input: bool,
    pub monitor: bool,
}

impl Default for PortInfo {
    fn default() -> Self {
        Self {
            id: INVALID_PORT,
            node_id: INVALID_PORT,
            port_id: 0,
            channel: String::new(),
            input: false,
            monitor: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StereoPorts {
    pub left: u32,
    pub right: u32,
}

impl Default for StereoPorts {
    fn default() -> Self {
        Self { left: INVALID_PORT, right: INVALID_PORT }
    }
}

impl StereoPorts {
    pub fn valid(&self) -> bool {
        self.left != INVALID_PORT && self.right != INVALID_PORT
    }
}

/// The node's ports of one direction and kind, in port id order.
pub fn collect_ports(ports: &BTreeMap<u32, PortInfo>, node_id: u32, input: bool, monitor: bool) -> Vec<&PortInfo> {
    let mut result: Vec<&PortInfo> =
        ports.values().filter(|p| p.node_id == node_id && p.input == input && p.monitor == monitor).collect();
    result.sort_by_key(|p| (p.port_id, p.id));
    result
}

/// FL and FR when both are there; otherwise MONO on both sides (if allowed), the first two ports, or a
/// single port on both sides (if allowed).
pub fn match_stereo(list: &[&PortInfo], allow_mono_fallback: bool) -> StereoPorts {
    let (mut fl, mut fr, mut mono) = (INVALID_PORT, INVALID_PORT, INVALID_PORT);
    for p in list {
        if p.channel == "FL" && fl == INVALID_PORT {
            fl = p.id;
        } else if p.channel == "FR" && fr == INVALID_PORT {
            fr = p.id;
        } else if p.channel == "MONO" && mono == INVALID_PORT {
            mono = p.id;
        }
    }
    if fl != INVALID_PORT && fr != INVALID_PORT {
        return StereoPorts { left: fl, right: fr };
    }
    if allow_mono_fallback && mono != INVALID_PORT {
        return StereoPorts { left: mono, right: mono };
    }
    if list.len() >= 2 {
        return StereoPorts { left: list[0].id, right: list[1].id };
    }
    if allow_mono_fallback && list.len() == 1 {
        return StereoPorts { left: list[0].id, right: list[0].id };
    }
    StereoPorts::default()
}

pub fn match_monitor_ports(ports: &BTreeMap<u32, PortInfo>, node_id: u32) -> StereoPorts {
    match_stereo(&collect_ports(ports, node_id, false, true), false)
}

pub fn match_output_ports(ports: &BTreeMap<u32, PortInfo>, node_id: u32) -> StereoPorts {
    match_stereo(&collect_ports(ports, node_id, false, false), false)
}

pub fn match_input_ports(ports: &BTreeMap<u32, PortInfo>, node_id: u32, allow_mono_fallback: bool) -> StereoPorts {
    match_stereo(&collect_ports(ports, node_id, true, false), allow_mono_fallback)
}
