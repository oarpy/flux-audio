//! `flux-audio daemon`: the Flux sink, the processing filter behind it, and the routing of app streams.
//!
//! The graph is `flux_sink` (a null sink apps play into) → its monitor ports → `flux_output` (a pw_filter
//! running the chain in the graph's own cycle, so quantum changes never starve it) → the current output.
//! Streams are moved onto the sink through the default metadata only once that whole path is up, and moved
//! back when it breaks for longer than a grace period.
//!
//! Every PipeWire callback lands on the main loop except the filter's process callback, which runs on the
//! data thread and owns [`Rt`]; parameters reach it through [`Shared`]. Objects that receive callbacks
//! (links, probes, the daemon) are heap-allocated and handed to C as raw pointers, and no Rust reference
//! to the daemon is held across a call that can call back into it.

use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::Duration;

use flux_audio::control::{apply_command, serialize};
use flux_audio::dsp::{Chain, Params};
use flux_audio::exclude::is_excluded_stream;
use flux_audio::numbers::{leading_i32, leading_u64};
use flux_audio::ports::{PortInfo, StereoPorts, match_input_ports, match_monitor_ports, match_output_ports};

use crate::client::{make_dirs, request, runtime_dir, socket_path, state_dir};
use crate::pw::{self, Props, cstr, keys, lookup};

const SINK_NAME: &str = "flux_sink";
const OUTPUT_NAME: &str = "flux_output";
const CONFIGURED_KEY: &str = "default.configured.audio.sink";
const RESOLVED_KEY: &str = "default.audio.sink";
const TARGET_OBJECT_KEY: &str = "target.object";
const TARGET_NODE_KEY: &str = "target.node";
const DEFAULT_RATE: u32 = 48000;
const MAX_BLOCK_FRAMES: u32 = 32768;
const GRAPH_GRACE: Duration = Duration::from_secs(1);

/// Runs the daemon until a signal, `quit` or the loss of PipeWire. Returns the exit status.
pub fn run() -> i32 {
    if request("ping").is_some() {
        eprintln!("flux-audio: already running");
        return 1;
    }
    let daemon = Box::into_raw(Box::new(Daemon::new()));
    // SAFETY: `daemon` is live until it is freed below, after PipeWire is shut down.
    let status = unsafe { Daemon::run(daemon) };
    // SAFETY: allocated above; when `run` failed early, PipeWire may still hold the pointer, but nothing
    // dispatches its callbacks any more.
    drop(unsafe { Box::from_raw(daemon) });
    status
}

/// The `name` field of a JSON object such as `{ "name": "alsa_output.pci" }`, which is how the metadata
/// names the default sink.
pub fn json_name(value: Option<&str>) -> String {
    let Some(value) = value else { return String::new() };
    let Some(key) = value.find("\"name\"") else { return String::new() };
    let rest = &value[key + 6..];
    let Some(open) = rest.find('"') else { return String::new() };
    let rest = &rest[open + 1..];
    let Some(close) = rest.find('"') else { return String::new() };
    rest[..close].to_string()
}

fn is_true(value: Option<&str>) -> bool {
    matches!(value, Some("true" | "1"))
}

/// Parameters on their way from the control socket to the data thread.
struct Shared {
    pending: Mutex<Params>,
    has_pending: AtomicBool,
}

/// What the filter's process callback owns, on the data thread.
struct Rt {
    /// Input FL, input FR, output FL, output FR.
    ports: [*mut c_void; 4],
    work: Vec<f32>,
    sample_rate: u32,
    chain: Chain,
    shared: Arc<Shared>,
}

#[derive(Clone, Copy, Debug, Default)]
struct StreamState {
    routed: bool,
    pinned: bool,
}

#[derive(Clone, Debug, Default)]
struct SinkInfo {
    name: String,
    serial: String,
    priority: i32,
}

/// A link this daemon created, with its last known state.
struct ManagedLink {
    daemon: *mut Daemon,
    proxy: *mut pw::Proxy,
    listener: *mut pw::Listener,
    link_listener: *mut pw::Listener,
    out_port: u32,
    in_port: u32,
    internal: bool,
    state: c_int,
}

/// A bound app stream node, waiting for its first info to decide whether to route it.
struct Probe {
    daemon: *mut Daemon,
    id: u32,
    proxy: *mut pw::Node,
    listener: *mut pw::Listener,
    decided: bool,
}

struct Daemon {
    main_loop: *mut pw::MainLoop,
    context: *mut pw::Context,
    core: *mut pw::Core,
    registry: *mut pw::Registry,
    metadata: *mut pw::Metadata,
    sink_proxy: *mut pw::Proxy,
    filter: *mut pw::Filter,
    rt: *mut Rt,
    core_listener: *mut pw::Listener,
    registry_listener: *mut pw::Listener,
    metadata_listener: *mut pw::Listener,
    filter_listener: *mut pw::Listener,
    socket_source: *mut pw::Source,
    grace_timer: *mut pw::Source,
    socket: Option<UnixListener>,

    sinks: BTreeMap<u32, SinkInfo>,
    streams: BTreeMap<u32, StreamState>,
    probes: BTreeMap<u32, NonNull<Probe>>,
    stream_targets: BTreeMap<u32, String>,
    ports: BTreeMap<u32, PortInfo>,
    internal_links: Vec<NonNull<ManagedLink>>,
    output_links: Vec<NonNull<ManagedLink>>,
    linked_internal_src: StereoPorts,
    linked_internal_dst: StereoPorts,
    linked_output_src: StereoPorts,
    linked_output_dst: StereoPorts,
    target: String,
    default_name: String,
    configured_name: String,
    own_id: u32,
    filter_id: u32,
    linked_target_id: u32,
    own_serial: String,
    sync_seq: c_int,
    sync_rounds: c_int,
    shutdown_seq: c_int,
    synced: bool,
    shutdown_done: bool,
    shutting_down: bool,
    filter_failed: bool,
    grace_armed: bool,

    params: Params,
    shared: Arc<Shared>,
}

impl Daemon {
    fn new() -> Self {
        Self {
            main_loop: ptr::null_mut(),
            context: ptr::null_mut(),
            core: ptr::null_mut(),
            registry: ptr::null_mut(),
            metadata: ptr::null_mut(),
            sink_proxy: ptr::null_mut(),
            filter: ptr::null_mut(),
            rt: ptr::null_mut(),
            core_listener: ptr::null_mut(),
            registry_listener: ptr::null_mut(),
            metadata_listener: ptr::null_mut(),
            filter_listener: ptr::null_mut(),
            socket_source: ptr::null_mut(),
            grace_timer: ptr::null_mut(),
            socket: None,
            sinks: BTreeMap::new(),
            streams: BTreeMap::new(),
            probes: BTreeMap::new(),
            stream_targets: BTreeMap::new(),
            ports: BTreeMap::new(),
            internal_links: Vec::new(),
            output_links: Vec::new(),
            linked_internal_src: StereoPorts::default(),
            linked_internal_dst: StereoPorts::default(),
            linked_output_src: StereoPorts::default(),
            linked_output_dst: StereoPorts::default(),
            target: String::new(),
            default_name: String::new(),
            configured_name: String::new(),
            own_id: pw::ID_INVALID,
            filter_id: pw::ID_INVALID,
            linked_target_id: pw::ID_INVALID,
            own_serial: String::new(),
            sync_seq: -1,
            sync_rounds: 0,
            shutdown_seq: -1,
            synced: false,
            shutdown_done: false,
            shutting_down: false,
            filter_failed: false,
            grace_armed: false,
            params: Params::default(),
            shared: Arc::new(Shared { pending: Mutex::new(Params::default()), has_pending: AtomicBool::new(false) }),
        }
    }

    /// # Safety
    /// `this` must be a live daemon from `Box::into_raw` that outlives the call.
    unsafe fn run(this: *mut Daemon) -> i32 {
        let data = this.cast::<c_void>();
        unsafe {
            pw::fa_init();
            let main_loop = pw::fa_main_loop_new();
            if main_loop.is_null() {
                return 1;
            }
            (*this).main_loop = main_loop;
            let lp = pw::fa_main_loop_get_loop(main_loop);
            for signo in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
                pw::fa_loop_add_signal(lp, signo, on_signal, data);
            }

            let context = pw::fa_context_new(main_loop);
            (*this).context = context;
            let core = if context.is_null() { ptr::null_mut() } else { pw::fa_context_connect(context) };
            if core.is_null() {
                eprintln!("flux-audio: cannot connect to PipeWire");
                return 1;
            }
            (*this).core = core;
            (*this).core_listener = pw::fa_core_add_listener(core, Some(on_core_done), on_core_lost, data);

            (*this).prepare_rt();
            (*this).load_state();
            (*this).push_params();

            if !(*this).open_socket(lp) {
                return 1;
            }
            (*this).grace_timer = pw::fa_loop_add_timer(lp, on_grace_timer, data);

            let registry = pw::fa_core_get_registry(core);
            (*this).registry = registry;
            (*this).registry_listener = pw::fa_registry_add_listener(registry, on_global, on_global_remove, data);
            (*this).sync_seq = pw::fa_core_sync(core);

            (*this).create_sink();
            // Connecting reports the first state change at once, so no borrow may be held across it.
            let filter = (*this).create_filter();
            if !filter.is_null() && pw::fa_filter_connect(filter) != 0 {
                eprintln!("flux-audio: filter connect failed");
            }

            pw::fa_main_loop_run(main_loop);

            Daemon::shutdown(this);
        }
        0
    }

    fn quit(&self) {
        // SAFETY: the main loop lives until shutdown.
        unsafe { pw::fa_main_loop_quit(self.main_loop) };
    }

    fn prepare_rt(&mut self) {
        let mut chain = Chain::default();
        chain.set_sample_rate(f64::from(DEFAULT_RATE));
        self.rt = Box::into_raw(Box::new(Rt {
            ports: [ptr::null_mut(); 4],
            work: vec![0.0; MAX_BLOCK_FRAMES as usize * 2],
            sample_rate: DEFAULT_RATE,
            chain,
            shared: Arc::clone(&self.shared),
        }));
    }

    fn on_synced(&mut self) {
        if !self.metadata.is_null() && self.configured_name == SINK_NAME {
            let key = cstr(CONFIGURED_KEY);
            // SAFETY: the metadata proxy is live; NULL type and value clear the key.
            unsafe { pw::fa_metadata_set(self.metadata, pw::ID_CORE, key.as_ptr(), ptr::null(), ptr::null()) };
        }
        self.refresh_target();
        self.sync_internal_links();
        self.sync_output_links();
        self.update_routing();
    }

    fn load_state(&mut self) {
        let Ok(bytes) = std::fs::read(format!("{}/audio.state", state_dir())) else { return };
        let text = String::from_utf8_lossy(&bytes);
        if let Some(line) = text.split('\n').next().filter(|_| !bytes.is_empty()) {
            apply_command(&mut self.params, line);
        }
    }

    fn save_state(&self) {
        let dir = state_dir();
        make_dirs(&dir);
        let tmp = format!("{dir}/audio.state.tmp");
        let _ = std::fs::write(&tmp, format!("{}\n", serialize(&self.params)));
        let _ = std::fs::rename(&tmp, format!("{dir}/audio.state"));
    }

    fn push_params(&self) {
        let mut pending = self.shared.pending.lock().unwrap_or_else(|e| e.into_inner());
        *pending = self.params;
        self.shared.has_pending.store(true, Ordering::Release);
    }

    fn open_socket(&mut self, lp: *mut pw::Loop) -> bool {
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path).and_then(|l| l.set_nonblocking(true).map(|()| l)) {
            Ok(l) => l,
            Err(_) => {
                eprintln!("flux-audio: cannot bind {path}");
                return false;
            }
        };
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        // SAFETY: the loop is live and the descriptor stays open until the source is destroyed.
        self.socket_source =
            unsafe { pw::fa_loop_add_io(lp, listener.as_raw_fd(), on_socket, (self as *mut Daemon).cast()) };
        self.socket = Some(listener);
        true
    }

    /// Answers one client: a single line, read for at most 200 ms.
    fn serve(&mut self) {
        let Some(Ok((mut stream, _))) = self.socket.as_ref().map(UnixListener::accept) else { return };
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
        let mut buf = [0u8; 511];
        let n = stream.read(&mut buf).unwrap_or(0);
        let line = String::from_utf8_lossy(&buf[..n]);
        let line = line.trim_end_matches(['\n', '\r', ' ']);
        let reply = format!("{}\n", self.handle(line));
        let _ = stream.write(reply.as_bytes());
    }

    fn handle(&mut self, line: &str) -> String {
        match line {
            "ping" => "ok".into(),
            "quit" => {
                self.quit();
                "ok".into()
            }
            "status" => {
                let routed = self.streams.values().filter(|s| s.routed).count();
                // The filter never runs short of input (it is driven by the graph), so underruns stay 0; the
                // field is kept for the clients that parse it.
                format!(
                    "ok sink={SINK_NAME} target={} streams={routed} underruns=0 {}",
                    if self.target.is_empty() { "-" } else { &self.target },
                    serialize(&self.params)
                )
            }
            "get" => serialize(&self.params),
            _ => {
                if !apply_command(&mut self.params, line) {
                    return "error".into();
                }
                self.push_params();
                self.save_state();
                "ok".into()
            }
        }
    }

    fn create_sink(&mut self) {
        let props = Props::new(&[
            ("factory.name", "support.null-audio-sink"),
            (keys::NODE_NAME, SINK_NAME),
            (keys::NODE_DESCRIPTION, "Flux"),
            (keys::MEDIA_CLASS, "Audio/Sink"),
            (keys::NODE_VIRTUAL, "true"),
            (keys::PRIORITY_SESSION, "0"),
            (keys::MEDIA_NAME, "Flux sink"),
            (keys::APP_NAME, "Flux audio"),
            (keys::NODE_GROUP, "flux-audio"),
            (keys::NODE_LINK_GROUP, "flux-audio"),
            (keys::AUDIO_CHANNELS, "2"),
            ("audio.position", "[ FL FR ]"),
            ("monitor.passthrough", "true"),
            ("monitor.channel-volumes", "true"),
            (keys::OBJECT_LINGER, "false"),
        ]);
        let factory = cstr("adapter");
        // SAFETY: the core is live; the properties are copied.
        self.sink_proxy = unsafe { pw::fa_core_create_node(self.core, factory.as_ptr(), props.as_ptr()) };
        if self.sink_proxy.is_null() {
            eprintln!("flux-audio: sink create failed");
        }
    }

    /// Creates the filter and its ports, and returns it for connecting (or NULL).
    fn create_filter(&mut self) -> *mut pw::Filter {
        let props = Props::new(&[
            (keys::NODE_NAME, OUTPUT_NAME),
            (keys::NODE_DESCRIPTION, "Flux output"),
            (keys::MEDIA_CLASS, "Filter/Audio"),
            (keys::MEDIA_TYPE, "Audio"),
            (keys::MEDIA_CATEGORY, "Filter"),
            (keys::MEDIA_ROLE, "DSP"),
            (keys::MEDIA_NAME, "Flux output"),
            (keys::APP_NAME, "Flux audio"),
            (keys::NODE_GROUP, "flux-audio"),
            (keys::NODE_LINK_GROUP, "flux-audio"),
            (keys::NODE_PASSIVE, "true"),
        ]);
        let name = cstr(OUTPUT_NAME);
        // SAFETY: the core is live; the filter takes the properties over.
        let filter = unsafe { pw::fa_filter_new(self.core, name.as_ptr(), props.into_raw()) };
        if filter.is_null() {
            eprintln!("flux-audio: filter create failed");
            return filter;
        }
        self.filter = filter;
        let data = (self as *mut Daemon).cast();
        // SAFETY: the filter is live and `rt` outlives it; ports are set before processing can start.
        unsafe {
            self.filter_listener =
                pw::fa_filter_add_listener(filter, on_filter_process, on_filter_state, data, self.rt.cast());
            let port = |input: bool, name: &str, channel: &str| {
                let (name, channel) = (cstr(name), cstr(channel));
                pw::fa_filter_add_port(filter, input, name.as_ptr(), channel.as_ptr())
            };
            (*self.rt).ports = [
                port(true, "input_FL", "FL"),
                port(true, "input_FR", "FR"),
                port(false, "output_FL", "FL"),
                port(false, "output_FR", "FR"),
            ];
        }
        filter
    }

    fn create_link(
        &mut self,
        out_node: u32,
        out_port: u32,
        in_node: u32,
        in_port: u32,
        internal: bool,
    ) -> Option<NonNull<ManagedLink>> {
        let props = Props::new(&[
            (keys::LINK_OUTPUT_NODE, &out_node.to_string()),
            (keys::LINK_OUTPUT_PORT, &out_port.to_string()),
            (keys::LINK_INPUT_NODE, &in_node.to_string()),
            (keys::LINK_INPUT_PORT, &in_port.to_string()),
            (keys::OBJECT_LINGER, "false"),
        ]);
        // SAFETY: the core is live; the properties are copied.
        let proxy = unsafe { pw::fa_core_create_link(self.core, props.as_ptr()) };
        if proxy.is_null() {
            return None;
        }
        let link = NonNull::from(Box::leak(Box::new(ManagedLink {
            daemon: self,
            proxy,
            listener: ptr::null_mut(),
            link_listener: ptr::null_mut(),
            out_port,
            in_port,
            internal,
            state: pw::LINK_STATE_INIT,
        })));
        let data = link.as_ptr().cast();
        // SAFETY: the proxy is live and the link record outlives both listeners.
        unsafe {
            (*link.as_ptr()).listener = pw::fa_proxy_add_listener(proxy, on_link_removed, on_link_error, data);
            (*link.as_ptr()).link_listener = pw::fa_link_add_listener(proxy, on_link_info, data);
        }
        Some(link)
    }

    fn clear_links(&mut self, internal: bool) {
        let links = std::mem::take(self.links_mut(internal));
        if links.is_empty() {
            return;
        }
        for link in links {
            release_link(link);
        }
        self.update_routing();
    }

    fn drop_links_using_port(&mut self, internal: bool, port_id: u32) -> bool {
        let links = self.links_mut(internal);
        let mut dropped = Vec::new();
        links.retain(|&link| {
            // SAFETY: every link in the list is live.
            let l = unsafe { link.as_ref() };
            if l.out_port == port_id || l.in_port == port_id {
                dropped.push(link);
                false
            } else {
                true
            }
        });
        let any = !dropped.is_empty();
        for link in dropped {
            release_link(link);
        }
        if any {
            self.update_routing();
        }
        any
    }

    fn links_mut(&mut self, internal: bool) -> &mut Vec<NonNull<ManagedLink>> {
        if internal { &mut self.internal_links } else { &mut self.output_links }
    }

    fn reset_internal_links(&mut self) {
        self.linked_internal_src = StereoPorts::default();
        self.linked_internal_dst = StereoPorts::default();
    }

    fn reset_output_links(&mut self) {
        self.linked_output_src = StereoPorts::default();
        self.linked_output_dst = StereoPorts::default();
        self.linked_target_id = pw::ID_INVALID;
    }

    fn sync_internal_links(&mut self) {
        if self.own_id == pw::ID_INVALID || self.filter_id == pw::ID_INVALID {
            return;
        }
        let src = match_monitor_ports(&self.ports, self.own_id);
        let dst = match_input_ports(&self.ports, self.filter_id, false);
        if !src.valid() || !dst.valid() {
            return;
        }
        if self.internal_links.len() == 2 && self.linked_internal_src == src && self.linked_internal_dst == dst {
            return;
        }
        self.clear_links(true);
        self.reset_internal_links();
        let (own, filter) = (self.own_id, self.filter_id);
        let l = self.create_link(own, src.left, filter, dst.left, true);
        let r = self.create_link(own, src.right, filter, dst.right, true);
        self.internal_links.extend(l.into_iter().chain(r));
        if self.internal_links.len() == 2 {
            self.linked_internal_src = src;
            self.linked_internal_dst = dst;
        }
    }

    fn sync_output_links(&mut self) {
        let target_id = if self.filter_id == pw::ID_INVALID || self.target.is_empty() {
            None
        } else {
            self.sinks.iter().rev().find(|(_, s)| s.name == self.target).map(|(&id, _)| id)
        };
        let Some(target_id) = target_id else {
            self.clear_links(false);
            self.reset_output_links();
            return;
        };
        let src = match_output_ports(&self.ports, self.filter_id);
        let dst = match_input_ports(&self.ports, target_id, true);
        if !src.valid() || !dst.valid() {
            return;
        }
        if self.output_links.len() == 2
            && self.linked_target_id == target_id
            && self.linked_output_src == src
            && self.linked_output_dst == dst
        {
            return;
        }
        self.clear_links(false);
        self.reset_output_links();
        let filter = self.filter_id;
        let l = self.create_link(filter, src.left, target_id, dst.left, false);
        let r = self.create_link(filter, src.right, target_id, dst.right, false);
        self.output_links.extend(l.into_iter().chain(r));
        if self.output_links.len() == 2 {
            self.linked_output_src = src;
            self.linked_output_dst = dst;
            self.linked_target_id = target_id;
        }
    }

    /// Writes the current output's name and id to `$XDG_RUNTIME_DIR/flux/audio-target`.
    fn publish_target(&self) {
        let dir = runtime_dir();
        make_dirs(&dir);
        let tmp = format!("{dir}/audio-target.tmp");
        let id = self.sinks.iter().rev().find(|(_, s)| s.name == self.target).map_or(0, |(&id, _)| id);
        let mut text = format!("{}\n", self.target);
        if id != 0 {
            text.push_str(&format!("{id}\n"));
        }
        let _ = std::fs::write(&tmp, text);
        let _ = std::fs::rename(&tmp, format!("{dir}/audio-target"));
    }

    fn on_global(&mut self, id: u32, kind: c_int, props: *const pw::Dict) {
        if props.is_null() {
            return;
        }
        // SAFETY: the dictionary is valid for the duration of the callback.
        let get = |key: &str| unsafe { lookup(props, key) };
        match kind {
            pw::GLOBAL_METADATA => {
                if get(keys::METADATA_NAME).as_deref() == Some("default") && self.metadata.is_null() {
                    // SAFETY: the registry is live; the listener is freed before the proxy.
                    unsafe {
                        self.metadata = pw::fa_registry_bind_metadata(self.registry, id);
                        if self.metadata.is_null() {
                            return;
                        }
                        self.metadata_listener = pw::fa_metadata_add_listener(
                            self.metadata,
                            on_metadata_property,
                            (self as *mut Daemon).cast(),
                        );
                    }
                    if self.synced {
                        self.synced = false;
                        self.sync_rounds = 1;
                        // SAFETY: the core is live.
                        self.sync_seq = unsafe { pw::fa_core_sync(self.core) };
                    }
                }
            }
            pw::GLOBAL_PORT => {
                let (Some(node), Some(dir)) = (get(keys::NODE_ID), get(keys::PORT_DIRECTION)) else { return };
                let info = PortInfo {
                    id,
                    node_id: leading_u64(&node) as u32,
                    port_id: get(keys::PORT_ID).map_or(0, |p| leading_u64(&p) as u32),
                    channel: get(keys::AUDIO_CHANNEL).unwrap_or_default(),
                    input: dir == "in",
                    monitor: is_true(get(keys::PORT_MONITOR).as_deref()),
                };
                let node_id = info.node_id;
                self.ports.insert(id, info);
                if self.synced {
                    if node_id == self.own_id || node_id == self.filter_id {
                        self.sync_internal_links();
                    }
                    if node_id == self.filter_id || self.sinks.contains_key(&node_id) {
                        self.sync_output_links();
                    }
                }
            }
            pw::GLOBAL_NODE => {
                let class = get(keys::MEDIA_CLASS);
                let name = get(keys::NODE_NAME);
                let serial = get(keys::OBJECT_SERIAL);
                if name.as_deref() == Some(OUTPUT_NAME) {
                    self.filter_id = id;
                    if self.synced {
                        self.sync_internal_links();
                        self.sync_output_links();
                    }
                    return;
                }
                let (Some(class), Some(name)) = (class, name) else { return };
                if class == "Audio/Sink" {
                    if name == SINK_NAME {
                        self.own_id = id;
                        self.own_serial = serial.unwrap_or_default();
                        if self.synced {
                            self.sync_internal_links();
                        }
                        return;
                    }
                    let priority = get(keys::PRIORITY_SESSION).map_or(0, |p| leading_i32(&p));
                    self.sinks.insert(id, SinkInfo { name, serial: serial.unwrap_or_default(), priority });
                    if self.synced {
                        self.refresh_target();
                    }
                } else if class == "Stream/Output/Audio" && name != OUTPUT_NAME {
                    self.probe(id);
                }
            }
            _ => {}
        }
    }

    fn probe(&mut self, id: u32) {
        // SAFETY: the registry is live.
        let proxy = unsafe { pw::fa_registry_bind_node(self.registry, id) };
        if proxy.is_null() {
            return;
        }
        let probe = NonNull::from(Box::leak(Box::new(Probe {
            daemon: self,
            id,
            proxy,
            listener: ptr::null_mut(),
            decided: false,
        })));
        // SAFETY: the proxy is live and the probe outlives the listener.
        unsafe { (*probe.as_ptr()).listener = pw::fa_node_add_listener(proxy, on_node_info, probe.as_ptr().cast()) };
        // A global id is not announced twice while it exists, but release a leftover rather than leak it.
        if let Some(old) = self.probes.insert(id, probe) {
            release_probe(old);
        }
    }

    fn drop_probe(&mut self, id: u32) {
        if let Some(probe) = self.probes.remove(&id) {
            release_probe(probe);
        }
    }

    fn on_node_info(&mut self, id: u32, props: *const pw::Dict) {
        if !self.routable(props) {
            return;
        }
        self.streams.insert(id, StreamState::default());
        if self.synced {
            self.route(id);
        }
    }

    fn routable(&self, props: *const pw::Dict) -> bool {
        // SAFETY: the dictionary is valid for the duration of the callback.
        let get = |key: &str| unsafe { lookup(props, key) };
        if get(keys::NODE_NAME).as_deref() == Some(OUTPUT_NAME) {
            return false;
        }
        if get(keys::NODE_LINK_GROUP).is_some() {
            return false;
        }
        let (app, binary, role) = (get(keys::APP_NAME), get(keys::APP_PROCESS_BINARY), get(keys::MEDIA_ROLE));
        if is_excluded_stream(app.as_deref(), binary.as_deref(), role.as_deref()) {
            return false;
        }
        for key in [TARGET_OBJECT_KEY, TARGET_NODE_KEY, "node.target"] {
            if let Some(target) = get(key)
                && !self.is_own_target(&target)
                && !self.is_current_output(&target)
            {
                return false;
            }
        }
        if let Some(autoconnect) = get(keys::NODE_AUTOCONNECT)
            && !is_true(Some(&autoconnect))
        {
            return false;
        }
        !is_true(get("node.dont-move").as_deref())
    }

    fn is_own_target(&self, value: &str) -> bool {
        if value.is_empty() {
            return false;
        }
        value == SINK_NAME
            || (!self.own_serial.is_empty() && value == self.own_serial)
            || (self.own_id != pw::ID_INVALID && value == self.own_id.to_string())
    }

    fn is_other_sink(&self, value: &str) -> bool {
        self.sinks.iter().any(|(&id, s)| matches_sink(value, id, s))
    }

    fn is_current_output(&self, value: &str) -> bool {
        if self.target.is_empty() {
            return false;
        }
        self.sinks.iter().any(|(&id, s)| s.name == self.target && matches_sink(value, id, s))
    }

    fn links_ready(links: &[NonNull<ManagedLink>]) -> bool {
        links.len() == 2
            && links.iter().all(|link| {
                // SAFETY: every link in the list is live.
                let state = unsafe { link.as_ref() }.state;
                state == pw::LINK_STATE_PAUSED || state == pw::LINK_STATE_ACTIVE
            })
    }

    fn graph_ready(&self) -> bool {
        !self.filter_failed
            && self.own_id != pw::ID_INVALID
            && self.filter_id != pw::ID_INVALID
            && Self::links_ready(&self.internal_links)
            && Self::links_ready(&self.output_links)
    }

    /// Streams move onto the sink only once the whole path to the output is up: sink, filter and every link
    /// negotiated. If the path breaks and is not back within the grace period, routed streams go back to the
    /// routing they had before, so they keep playing instead of falling silent inside the sink.
    fn update_routing(&mut self) {
        if !self.synced || self.shutting_down {
            return;
        }
        if self.graph_ready() {
            self.set_grace_timer(false);
            let ids: Vec<u32> = self.streams.keys().copied().collect();
            for id in ids {
                self.route(id);
            }
        } else {
            self.set_grace_timer(true);
        }
    }

    fn set_grace_timer(&mut self, armed: bool) {
        if self.grace_timer.is_null() || armed == self.grace_armed {
            return;
        }
        let value = if armed { GRAPH_GRACE.as_nanos() as i64 } else { 0 };
        // SAFETY: the loop and the timer are live.
        unsafe { pw::fa_loop_update_timer(pw::fa_main_loop_get_loop(self.main_loop), self.grace_timer, value, 0) };
        self.grace_armed = armed;
    }

    fn on_grace_timer(&mut self) {
        self.grace_armed = false;
        if self.shutting_down || self.graph_ready() {
            return;
        }
        self.unroute_all();
        self.sync_internal_links();
        self.sync_output_links();
    }

    fn route(&mut self, id: u32) {
        if self.metadata.is_null() || !self.graph_ready() {
            return;
        }
        let pinned_elsewhere = self.stream_targets.get(&id).is_some_and(|t| self.is_other_sink(t));
        let Some(s) = self.streams.get_mut(&id) else { return };
        if s.routed || s.pinned {
            return;
        }
        if pinned_elsewhere {
            s.pinned = true;
            return;
        }
        s.routed = true;
        let (key, kind, value) = (cstr(TARGET_OBJECT_KEY), cstr("Spa:String"), cstr(SINK_NAME));
        // SAFETY: the metadata proxy is live; the strings are copied.
        unsafe { pw::fa_metadata_set(self.metadata, id, key.as_ptr(), kind.as_ptr(), value.as_ptr()) };
    }

    fn unroute_all(&mut self) {
        if self.metadata.is_null() {
            return;
        }
        let key = cstr(TARGET_OBJECT_KEY);
        for (&id, s) in self.streams.iter_mut() {
            if !s.routed {
                continue;
            }
            // SAFETY: the metadata proxy is live; NULL type and value clear the key.
            unsafe { pw::fa_metadata_set(self.metadata, id, key.as_ptr(), ptr::null(), ptr::null()) };
            s.routed = false;
        }
    }

    fn on_stream_target(&mut self, subject: u32, value: Option<String>) {
        let v = value.unwrap_or_default();
        if v.is_empty() {
            self.stream_targets.remove(&subject);
        } else {
            self.stream_targets.insert(subject, v.clone());
        }
        let Some(&s) = self.streams.get(&subject) else { return };
        if self.is_own_target(&v) {
            self.streams.insert(subject, StreamState { routed: true, pinned: false });
            self.update_routing();
        } else if self.is_other_sink(&v) {
            self.streams.insert(subject, StreamState { routed: false, pinned: true });
        } else if v.is_empty() && (s.routed || s.pinned) {
            self.streams.insert(subject, StreamState::default());
            if self.synced {
                self.route(subject);
            }
        }
    }

    fn on_global_remove(&mut self, id: u32) {
        self.drop_probe(id);
        self.streams.remove(&id);
        self.stream_targets.remove(&id);
        if self.ports.remove(&id).is_some() {
            if self.drop_links_using_port(true, id) {
                self.reset_internal_links();
                if self.synced {
                    self.sync_internal_links();
                }
            }
            if self.drop_links_using_port(false, id) {
                self.reset_output_links();
                if self.synced {
                    self.sync_output_links();
                }
            }
        }
        if (id == self.own_id || id == self.filter_id) && !self.shutting_down {
            self.unroute_all();
        }
        if id == self.own_id {
            self.own_id = pw::ID_INVALID;
            self.own_serial.clear();
            self.clear_links(true);
            self.reset_internal_links();
        }
        if id == self.filter_id {
            self.filter_id = pw::ID_INVALID;
            self.clear_links(true);
            self.clear_links(false);
            self.reset_internal_links();
            self.reset_output_links();
        }
        let Some(gone) = self.sinks.remove(&id) else { return };
        if gone.name == self.target && self.synced {
            self.refresh_target();
        }
    }

    fn on_metadata_property(&mut self, subject: u32, key: Option<String>, value: Option<String>) {
        let Some(key) = key else {
            if subject != pw::ID_CORE {
                self.on_stream_target(subject, None);
            }
            return;
        };
        if subject != pw::ID_CORE {
            if key == TARGET_OBJECT_KEY || key == TARGET_NODE_KEY {
                self.on_stream_target(subject, value);
            }
            return;
        }
        if key == CONFIGURED_KEY {
            self.configured_name = json_name(value.as_deref());
        } else if key == RESOLVED_KEY {
            self.default_name = json_name(value.as_deref());
            if self.synced {
                self.refresh_target();
            }
        }
    }

    fn has_sink(&self, name: &str) -> bool {
        self.sinks.values().any(|s| s.name == name)
    }

    /// The highest-priority sink, the newest (highest serial) among equals.
    fn best_sink(&self) -> String {
        let mut best: Option<&SinkInfo> = None;
        for s in self.sinks.values() {
            let better = match best {
                None => true,
                Some(b) => {
                    s.priority > b.priority
                        || (s.priority == b.priority && leading_u64(&s.serial) > leading_u64(&b.serial))
                }
            };
            if better {
                best = Some(s);
            }
        }
        best.map(|s| s.name.clone()).unwrap_or_default()
    }

    /// Plays on the default output. When the default is this daemon's own sink, or there is no default at all,
    /// the highest-priority real output is used instead. When the default output has just disappeared, the
    /// output stays closed until WirePlumber announces the next default, so audio never lands on a device
    /// the session manager would not have chosen.
    fn refresh_target(&mut self) {
        let want = if self.default_name.is_empty() || self.default_name == SINK_NAME {
            self.best_sink()
        } else if self.has_sink(&self.default_name) {
            self.default_name.clone()
        } else {
            String::new()
        };
        if want != self.target {
            self.target = want;
            self.linked_target_id = pw::ID_INVALID;
            self.publish_target();
        }
        self.sync_output_links();
    }

    /// # Safety
    /// `this` must be live, and the main loop must have stopped.
    unsafe fn shutdown(this: *mut Daemon) {
        unsafe {
            let lp = pw::fa_main_loop_get_loop((*this).main_loop);
            {
                let d = &mut *this;
                d.shutting_down = true;
                if !d.grace_timer.is_null() {
                    pw::fa_loop_destroy_source(lp, d.grace_timer);
                    d.grace_timer = ptr::null_mut();
                }
            }
            if !(*this).metadata.is_null() {
                {
                    let d = &mut *this;
                    d.unroute_all();
                    d.shutdown_done = false;
                    d.shutdown_seq = pw::fa_core_sync(d.core);
                }
                // Give the server up to a second to apply the unrouting before the sink goes away.
                for _ in 0..20 {
                    if (*this).shutdown_done {
                        break;
                    }
                    pw::fa_loop_iterate(lp, 50);
                }
            }

            let d = &mut *this;
            for id in d.probes.keys().copied().collect::<Vec<_>>() {
                d.drop_probe(id);
            }
            d.clear_links(false);
            d.clear_links(true);
            if !d.filter.is_null() {
                pw::fa_listener_free(d.filter_listener);
                d.filter_listener = ptr::null_mut();
                pw::fa_filter_destroy(d.filter);
                d.filter = ptr::null_mut();
            }
            if !d.rt.is_null() {
                drop(Box::from_raw(d.rt));
                d.rt = ptr::null_mut();
            }
            if !d.sink_proxy.is_null() {
                pw::fa_proxy_destroy(d.sink_proxy.cast());
                d.sink_proxy = ptr::null_mut();
            }
            if !d.metadata.is_null() {
                pw::fa_listener_free(d.metadata_listener);
                pw::fa_proxy_destroy(d.metadata.cast());
            }
            if !d.registry.is_null() {
                pw::fa_listener_free(d.registry_listener);
                pw::fa_proxy_destroy(d.registry.cast());
            }
            if !d.socket_source.is_null() {
                pw::fa_loop_destroy_source(lp, d.socket_source);
            }
            d.socket = None;
            let _ = std::fs::remove_file(socket_path());
            let _ = std::fs::remove_file(format!("{}/audio-target", runtime_dir()));
            if !d.core.is_null() {
                pw::fa_listener_free(d.core_listener);
                pw::fa_core_disconnect(d.core);
            }
            if !d.context.is_null() {
                pw::fa_context_destroy(d.context);
            }
            pw::fa_main_loop_destroy(d.main_loop);
            pw::fa_deinit();
        }
    }
}

fn matches_sink(value: &str, id: u32, sink: &SinkInfo) -> bool {
    !value.is_empty()
        && (value == sink.name || value == id.to_string() || (!sink.serial.is_empty() && value == sink.serial))
}

fn release_link(link: NonNull<ManagedLink>) {
    // SAFETY: the link was leaked from a Box, is no longer in any list, and its listeners go before the proxy.
    unsafe {
        let link = Box::from_raw(link.as_ptr());
        pw::fa_listener_free(link.link_listener);
        pw::fa_listener_free(link.listener);
        pw::fa_proxy_destroy(link.proxy.cast());
    }
}

fn release_probe(probe: NonNull<Probe>) {
    // SAFETY: the probe was leaked from a Box and is no longer in the map; the listener goes before the proxy.
    unsafe {
        let probe = Box::from_raw(probe.as_ptr());
        pw::fa_listener_free(probe.listener);
        pw::fa_proxy_destroy(probe.proxy.cast());
    }
}

// --- Callbacks. `data` is the daemon unless noted. ---

/// # Safety
/// `data` must be the live daemon, with no other reference to it in use.
unsafe fn daemon<'a>(data: *mut c_void) -> &'a mut Daemon {
    unsafe { &mut *data.cast::<Daemon>() }
}

unsafe extern "C" fn on_signal(data: *mut c_void, _signo: c_int) {
    unsafe { daemon(data) }.quit();
}

unsafe extern "C" fn on_core_done(data: *mut c_void, id: u32, seq: c_int) {
    let d = unsafe { daemon(data) };
    if id != pw::ID_CORE {
        return;
    }
    if seq == d.shutdown_seq {
        d.shutdown_done = true;
    }
    if d.synced || seq != d.sync_seq {
        return;
    }
    // Two round trips, so the globals bound in the first one have sent their state too.
    d.sync_rounds += 1;
    if d.sync_rounds < 2 {
        // SAFETY: the core is live.
        d.sync_seq = unsafe { pw::fa_core_sync(d.core) };
        return;
    }
    d.synced = true;
    d.on_synced();
}

unsafe extern "C" fn on_core_lost(data: *mut c_void, message: *const c_char) {
    let message = unsafe { pw::string(message) }.unwrap_or_default();
    eprintln!("flux-audio: PipeWire connection lost: {message}");
    unsafe { daemon(data) }.quit();
}

unsafe extern "C" fn on_socket(data: *mut c_void, _fd: c_int, _mask: u32) {
    unsafe { daemon(data) }.serve();
}

unsafe extern "C" fn on_grace_timer(data: *mut c_void, _expirations: u64) {
    unsafe { daemon(data) }.on_grace_timer();
}

unsafe extern "C" fn on_global(data: *mut c_void, id: u32, kind: c_int, props: *const pw::Dict) {
    unsafe { daemon(data) }.on_global(id, kind, props);
}

unsafe extern "C" fn on_global_remove(data: *mut c_void, id: u32) {
    unsafe { daemon(data) }.on_global_remove(id);
}

unsafe extern "C" fn on_metadata_property(data: *mut c_void, subject: u32, key: *const c_char, value: *const c_char) {
    let (key, value) = unsafe { (pw::string(key), pw::string(value)) };
    unsafe { daemon(data) }.on_metadata_property(subject, key, value);
}

unsafe extern "C" fn on_filter_state(data: *mut c_void, state: c_int, error: *const c_char) {
    let d = unsafe { daemon(data) };
    if state == pw::FILTER_STATE_ERROR {
        let error = unsafe { pw::string(error) }.unwrap_or_else(|| "(null)".into());
        eprintln!("flux-audio: filter error: {error}");
    }
    d.filter_failed = state == pw::FILTER_STATE_ERROR || state == pw::FILTER_STATE_UNCONNECTED;
    if d.filter_failed && !d.shutting_down {
        d.unroute_all();
    }
    d.update_routing();
}

/// `data` is the probe.
unsafe extern "C" fn on_node_info(data: *mut c_void, props: *const pw::Dict) {
    let probe = data.cast::<Probe>();
    // SAFETY: the probe is live while its listener is registered.
    let (daemon, id) = unsafe {
        if (*probe).decided || props.is_null() {
            return;
        }
        (*probe).decided = true;
        ((*probe).daemon, (*probe).id)
    };
    unsafe { &mut *daemon }.on_node_info(id, props);
}

/// `data` is the link.
unsafe extern "C" fn on_link_info(data: *mut c_void, state: c_int, error: *const c_char) {
    let link = data.cast::<ManagedLink>();
    // SAFETY: the link is live while its listener is registered.
    let daemon = unsafe {
        if state == pw::LINK_STATE_ERROR && (*link).state != pw::LINK_STATE_ERROR {
            let error = pw::string(error).unwrap_or_else(|| "unknown".into());
            eprintln!("flux-audio: link error: {error}");
        }
        (*link).state = state;
        (*link).daemon
    };
    unsafe { &mut *daemon }.update_routing();
}

/// `data` is the link.
unsafe extern "C" fn on_link_error(data: *mut c_void, message: *const c_char) {
    let link = data.cast::<ManagedLink>();
    // SAFETY: the link is live while its listener is registered.
    let daemon = unsafe {
        if (*link).state != pw::LINK_STATE_ERROR {
            let message = pw::string(message).unwrap_or_else(|| "unknown".into());
            eprintln!("flux-audio: link error: {message}");
        }
        (*link).state = pw::LINK_STATE_ERROR;
        (*link).daemon
    };
    unsafe { &mut *daemon }.update_routing();
}

/// `data` is the link. The server removed it, so the record is dropped and the path rebuilt on the next sync.
unsafe extern "C" fn on_link_removed(data: *mut c_void) {
    let link = data.cast::<ManagedLink>();
    // SAFETY: the link is live while its listener is registered; it is released below and not touched after.
    let (daemon, internal) = unsafe { ((*link).daemon, (*link).internal) };
    let d = unsafe { &mut *daemon };
    if d.shutting_down {
        return;
    }
    let list = d.links_mut(internal);
    let Some(index) = list.iter().position(|l| l.as_ptr() == link) else { return };
    let link = list.remove(index);
    release_link(link);
    if internal {
        d.reset_internal_links();
    } else {
        d.reset_output_links();
    }
    d.update_routing();
}

/// `rt_data` is the [`Rt`]; runs on the data thread once per graph cycle.
unsafe extern "C" fn on_filter_process(rt_data: *mut c_void, rate: u32) {
    // SAFETY: only this callback touches `Rt` while the filter exists.
    let rt = unsafe { &mut *rt_data.cast::<Rt>() };
    unsafe { rt.process(rate) };
}

/// One plane of a mapped buffer.
struct View {
    data: *mut c_void,
    offset: u32,
    size: u32,
    maxsize: u32,
    empty: bool,
}

/// # Safety
/// `b` must be a dequeued buffer.
unsafe fn view(b: *mut pw::Buffer) -> Option<View> {
    let mut v = View { data: ptr::null_mut(), offset: 0, size: 0, maxsize: 0, empty: false };
    let ok = unsafe { pw::fa_buffer_view(b, &mut v.data, &mut v.offset, &mut v.size, &mut v.maxsize, &mut v.empty) };
    ok.then_some(v)
}

impl Rt {
    /// # Safety
    /// Must run on the filter's data thread, from its process callback.
    unsafe fn process(&mut self, rate: u32) {
        let [in_l, in_r, out_l, out_r] = self.ports;
        if in_l.is_null() || in_r.is_null() || out_l.is_null() || out_r.is_null() {
            return;
        }
        if (8000..=384000).contains(&rate) && rate != self.sample_rate {
            self.sample_rate = rate;
            self.chain.set_sample_rate(f64::from(rate));
        }

        unsafe {
            let b_in_l = pw::fa_filter_dequeue(in_l);
            let b_in_r = pw::fa_filter_dequeue(in_r);
            let b_out_l = pw::fa_filter_dequeue(out_l);
            let b_out_r = pw::fa_filter_dequeue(out_r);
            let give_back = || {
                if !b_in_l.is_null() {
                    pw::fa_filter_queue(in_l, b_in_l);
                }
                if !b_in_r.is_null() {
                    pw::fa_filter_queue(in_r, b_in_r);
                }
                pw::fa_filter_queue_empty(out_l, b_out_l);
                pw::fa_filter_queue_empty(out_r, b_out_r);
            };
            if b_in_l.is_null() || b_in_r.is_null() || b_out_l.is_null() || b_out_r.is_null() {
                give_back();
                return;
            }
            let (Some(s_l), Some(s_r), Some(d_l), Some(d_r)) =
                (view(b_in_l), view(b_in_r), view(b_out_l), view(b_out_r))
            else {
                give_back();
                return;
            };

            let off_l = s_l.offset.min(s_l.maxsize);
            let off_r = s_r.offset.min(s_r.maxsize);
            let n_in_l = s_l.size.min(s_l.maxsize - off_l) / 4;
            let n_in_r = s_r.size.min(s_r.maxsize - off_r) / 4;
            let max_out = d_l.maxsize.min(d_r.maxsize) / 4;
            let frames = n_in_l.max(n_in_r).min(max_out.min(MAX_BLOCK_FRAMES));
            if frames == 0 {
                give_back();
                return;
            }

            let p_l = s_l.data.cast::<u8>().add(off_l as usize).cast::<f32>();
            let p_r = s_r.data.cast::<u8>().add(off_r as usize).cast::<f32>();
            let work = &mut self.work[..frames as usize * 2];
            for (i, frame) in work.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                let n = i as u32;
                frame[0] = if !s_l.empty && n < n_in_l { p_l.add(i).read_unaligned() } else { 0.0 };
                frame[1] = if !s_r.empty && n < n_in_r { p_r.add(i).read_unaligned() } else { 0.0 };
            }
            pw::fa_filter_queue(in_l, b_in_l);
            pw::fa_filter_queue(in_r, b_in_r);

            if self.shared.has_pending.load(Ordering::Acquire) {
                let pending = match self.shared.pending.try_lock() {
                    Ok(p) => Some(p),
                    Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
                    Err(TryLockError::WouldBlock) => None,
                };
                if let Some(p) = pending {
                    self.chain.set_params(&p);
                    self.shared.has_pending.store(false, Ordering::Release);
                }
            }
            self.chain.process(work);

            let o_l = d_l.data.cast::<f32>();
            let o_r = d_r.data.cast::<f32>();
            for (i, frame) in work.as_chunks::<2>().0.iter().enumerate() {
                o_l.add(i).write_unaligned(frame[0]);
                o_r.add(i).write_unaligned(frame[1]);
            }
            pw::fa_buffer_commit(b_out_l, frames);
            pw::fa_buffer_commit(b_out_r, frames);
            pw::fa_filter_queue(out_l, b_out_l);
            pw::fa_filter_queue(out_r, b_out_r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::json_name;

    #[test]
    fn json_name_reads_the_metadata_value() {
        assert_eq!(json_name(Some(r#"{ "name": "alsa_output.pci-0000" }"#)), "alsa_output.pci-0000");
        assert_eq!(json_name(Some(r#"{"name":"flux_sink"}"#)), "flux_sink");
        assert_eq!(json_name(Some(r#"{ "other": 1 }"#)), "");
        assert_eq!(json_name(Some(r#"{ "name": "unterminated }"#)), "");
        assert_eq!(json_name(None), "");
    }
}
