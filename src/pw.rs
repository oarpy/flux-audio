//! Bindings to `csrc/pipewire.c`, a flat C interface over libpipewire: opaque pointers, scalars and
//! callbacks, so nothing here depends on a PipeWire struct layout.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::NonNull;

#[repr(C)]
pub struct MainLoop(c_void);
#[repr(C)]
pub struct Loop(c_void);
#[repr(C)]
pub struct Source(c_void);
#[repr(C)]
pub struct Context(c_void);
#[repr(C)]
pub struct Core(c_void);
#[repr(C)]
pub struct Registry(c_void);
#[repr(C)]
pub struct Metadata(c_void);
#[repr(C)]
pub struct Proxy(c_void);
#[repr(C)]
pub struct Node(c_void);
#[repr(C)]
pub struct Filter(c_void);
#[repr(C)]
pub struct Stream(c_void);
#[repr(C)]
pub struct Buffer(c_void);
#[repr(C)]
pub struct Properties(c_void);
#[repr(C)]
pub struct Dict(c_void);
#[repr(C)]
pub struct Listener(c_void);

pub const ID_CORE: u32 = 0;
pub const ID_INVALID: u32 = u32::MAX;

pub const LINK_STATE_ERROR: c_int = -2;
pub const LINK_STATE_INIT: c_int = 0;
pub const LINK_STATE_PAUSED: c_int = 3;
pub const LINK_STATE_ACTIVE: c_int = 4;

pub const FILTER_STATE_ERROR: c_int = -1;
pub const FILTER_STATE_UNCONNECTED: c_int = 0;

pub const STREAM_STATE_ERROR: c_int = -1;
pub const STREAM_STATE_UNCONNECTED: c_int = 0;
pub const STREAM_STATE_PAUSED: c_int = 2;

/// What a registry global is, as told to the global callback.
pub const GLOBAL_METADATA: c_int = 1;
pub const GLOBAL_PORT: c_int = 2;
pub const GLOBAL_NODE: c_int = 3;

pub type SignalFn = unsafe extern "C" fn(data: *mut c_void, signo: c_int);
pub type TimerFn = unsafe extern "C" fn(data: *mut c_void, expirations: u64);
pub type IoFn = unsafe extern "C" fn(data: *mut c_void, fd: c_int, mask: u32);
pub type CoreDoneFn = unsafe extern "C" fn(data: *mut c_void, id: u32, seq: c_int);
pub type CoreLostFn = unsafe extern "C" fn(data: *mut c_void, message: *const c_char);
pub type GlobalFn = unsafe extern "C" fn(data: *mut c_void, id: u32, kind: c_int, props: *const Dict);
pub type GlobalRemoveFn = unsafe extern "C" fn(data: *mut c_void, id: u32);
pub type PropertyFn = unsafe extern "C" fn(data: *mut c_void, subject: u32, key: *const c_char, value: *const c_char);
pub type RemovedFn = unsafe extern "C" fn(data: *mut c_void);
pub type ErrorFn = unsafe extern "C" fn(data: *mut c_void, message: *const c_char);
pub type StateFn = unsafe extern "C" fn(data: *mut c_void, state: c_int, error: *const c_char);
pub type NodeInfoFn = unsafe extern "C" fn(data: *mut c_void, props: *const Dict);
pub type ProcessFn = unsafe extern "C" fn(rt_data: *mut c_void, rate: u32);
pub type StreamProcessFn = unsafe extern "C" fn(data: *mut c_void);

unsafe extern "C" {
    pub fn fa_listener_free(l: *mut Listener);

    pub fn fa_init();
    pub fn fa_deinit();
    pub fn fa_main_loop_new() -> *mut MainLoop;
    pub fn fa_main_loop_get_loop(m: *mut MainLoop) -> *mut Loop;
    pub fn fa_main_loop_run(m: *mut MainLoop) -> c_int;
    pub fn fa_main_loop_quit(m: *mut MainLoop) -> c_int;
    pub fn fa_main_loop_destroy(m: *mut MainLoop);
    pub fn fa_loop_add_signal(l: *mut Loop, signo: c_int, cb: SignalFn, data: *mut c_void) -> *mut Source;
    pub fn fa_loop_add_timer(l: *mut Loop, cb: TimerFn, data: *mut c_void) -> *mut Source;
    pub fn fa_loop_add_io(l: *mut Loop, fd: c_int, cb: IoFn, data: *mut c_void) -> *mut Source;
    pub fn fa_loop_update_timer(l: *mut Loop, s: *mut Source, value_ns: i64, interval_ns: i64) -> c_int;
    pub fn fa_loop_destroy_source(l: *mut Loop, s: *mut Source);
    pub fn fa_loop_iterate(l: *mut Loop, timeout_ms: c_int) -> c_int;

    pub fn fa_props_new() -> *mut Properties;
    pub fn fa_props_set(p: *mut Properties, key: *const c_char, value: *const c_char);
    pub fn fa_props_free(p: *mut Properties);
    pub fn fa_dict_lookup(d: *const Dict, key: *const c_char) -> *const c_char;

    pub fn fa_context_new(m: *mut MainLoop) -> *mut Context;
    pub fn fa_context_destroy(c: *mut Context);
    pub fn fa_context_connect(c: *mut Context) -> *mut Core;
    pub fn fa_core_disconnect(c: *mut Core) -> c_int;
    pub fn fa_core_add_listener(
        c: *mut Core,
        done: Option<CoreDoneFn>,
        lost: CoreLostFn,
        data: *mut c_void,
    ) -> *mut Listener;
    pub fn fa_core_sync(c: *mut Core) -> c_int;
    pub fn fa_core_create_node(c: *mut Core, factory: *const c_char, props: *mut Properties) -> *mut Proxy;
    pub fn fa_core_create_link(c: *mut Core, props: *mut Properties) -> *mut Proxy;
    pub fn fa_proxy_destroy(p: *mut c_void);

    pub fn fa_core_get_registry(c: *mut Core) -> *mut Registry;
    pub fn fa_registry_add_listener(
        r: *mut Registry,
        global: GlobalFn,
        global_remove: GlobalRemoveFn,
        data: *mut c_void,
    ) -> *mut Listener;
    pub fn fa_registry_bind_metadata(r: *mut Registry, id: u32) -> *mut Metadata;
    pub fn fa_registry_bind_node(r: *mut Registry, id: u32) -> *mut Node;

    pub fn fa_metadata_add_listener(m: *mut Metadata, property: PropertyFn, data: *mut c_void) -> *mut Listener;
    pub fn fa_metadata_set(
        m: *mut Metadata,
        subject: u32,
        key: *const c_char,
        kind: *const c_char,
        value: *const c_char,
    ) -> c_int;

    pub fn fa_proxy_add_listener(p: *mut Proxy, removed: RemovedFn, error: ErrorFn, data: *mut c_void)
    -> *mut Listener;
    pub fn fa_link_add_listener(p: *mut Proxy, info: StateFn, data: *mut c_void) -> *mut Listener;
    pub fn fa_node_add_listener(n: *mut Node, info: NodeInfoFn, data: *mut c_void) -> *mut Listener;

    pub fn fa_filter_new(c: *mut Core, name: *const c_char, props: *mut Properties) -> *mut Filter;
    pub fn fa_filter_add_listener(
        f: *mut Filter,
        process: ProcessFn,
        state_changed: StateFn,
        data: *mut c_void,
        rt_data: *mut c_void,
    ) -> *mut Listener;
    pub fn fa_filter_add_port(f: *mut Filter, input: bool, name: *const c_char, channel: *const c_char) -> *mut c_void;
    pub fn fa_filter_connect(f: *mut Filter) -> c_int;
    pub fn fa_filter_destroy(f: *mut Filter);
    pub fn fa_filter_dequeue(port: *mut c_void) -> *mut Buffer;
    pub fn fa_filter_queue(port: *mut c_void, b: *mut Buffer);
    pub fn fa_filter_queue_empty(port: *mut c_void, b: *mut Buffer);

    pub fn fa_buffer_view(
        b: *mut Buffer,
        data: *mut *mut c_void,
        offset: *mut u32,
        size: *mut u32,
        maxsize: *mut u32,
        empty: *mut bool,
    ) -> bool;
    pub fn fa_buffer_commit(b: *mut Buffer, frames: u32);

    pub fn fa_stream_new(c: *mut Core, name: *const c_char, props: *mut Properties) -> *mut Stream;
    pub fn fa_stream_add_listener(
        s: *mut Stream,
        process: StreamProcessFn,
        state_changed: StateFn,
        data: *mut c_void,
    ) -> *mut Listener;
    pub fn fa_stream_connect_capture_s16(s: *mut Stream, rate: u32) -> c_int;
    pub fn fa_stream_destroy(s: *mut Stream);
    pub fn fa_stream_dequeue(s: *mut Stream) -> *mut Buffer;
    pub fn fa_stream_queue(s: *mut Stream, b: *mut Buffer);
}

/// A C string for a call; panics on an interior NUL, which none of the callers can produce.
pub fn cstr(s: &str) -> CString {
    CString::new(s).expect("no NUL in PipeWire strings")
}

/// Copies a C string from PipeWire, or None for NULL.
///
/// # Safety
/// `p` must be NULL or point to a NUL-terminated string valid for the call.
pub unsafe fn string(p: *const c_char) -> Option<String> {
    if p.is_null() { None } else { Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()) }
}

/// Looks up `key` in a property dictionary.
///
/// # Safety
/// `dict` must be NULL or a dictionary valid for the call.
pub unsafe fn lookup(dict: *const Dict, key: &str) -> Option<String> {
    let key = cstr(key);
    unsafe { string(fa_dict_lookup(dict, key.as_ptr())) }
}

/// An owned property set, handed over to the call that consumes it.
pub struct Props(NonNull<Properties>);

impl Props {
    pub fn new(pairs: &[(&str, &str)]) -> Self {
        // SAFETY: allocation only; aborts inside PipeWire on failure.
        let p = NonNull::new(unsafe { fa_props_new() }).expect("pw_properties_new");
        let props = Self(p);
        for (k, v) in pairs {
            props.set(k, v);
        }
        props
    }

    pub fn set(&self, key: &str, value: &str) {
        let (k, v) = (cstr(key), cstr(value));
        // SAFETY: the set is live and both strings are copied.
        unsafe { fa_props_set(self.0.as_ptr(), k.as_ptr(), v.as_ptr()) }
    }

    pub fn as_ptr(&self) -> *mut Properties {
        self.0.as_ptr()
    }

    /// Gives up ownership, for calls that take the properties over.
    pub fn into_raw(self) -> *mut Properties {
        let p = self.0.as_ptr();
        std::mem::forget(self);
        p
    }
}

impl Drop for Props {
    fn drop(&mut self) {
        // SAFETY: still owned here.
        unsafe { fa_props_free(self.0.as_ptr()) }
    }
}

pub mod keys {
    pub const APP_ID: &str = "application.id";
    pub const APP_NAME: &str = "application.name";
    pub const APP_PROCESS_BINARY: &str = "application.process.binary";
    pub const AUDIO_CHANNEL: &str = "audio.channel";
    pub const AUDIO_CHANNELS: &str = "audio.channels";
    pub const LINK_INPUT_NODE: &str = "link.input.node";
    pub const LINK_INPUT_PORT: &str = "link.input.port";
    pub const LINK_OUTPUT_NODE: &str = "link.output.node";
    pub const LINK_OUTPUT_PORT: &str = "link.output.port";
    pub const MEDIA_CATEGORY: &str = "media.category";
    pub const MEDIA_CLASS: &str = "media.class";
    pub const MEDIA_NAME: &str = "media.name";
    pub const MEDIA_ROLE: &str = "media.role";
    pub const MEDIA_TYPE: &str = "media.type";
    pub const METADATA_NAME: &str = "metadata.name";
    pub const NODE_AUTOCONNECT: &str = "node.autoconnect";
    pub const NODE_DESCRIPTION: &str = "node.description";
    pub const NODE_GROUP: &str = "node.group";
    pub const NODE_ID: &str = "node.id";
    pub const NODE_LATENCY: &str = "node.latency";
    pub const NODE_LINK_GROUP: &str = "node.link-group";
    pub const NODE_NAME: &str = "node.name";
    pub const NODE_PASSIVE: &str = "node.passive";
    pub const NODE_VIRTUAL: &str = "node.virtual";
    pub const OBJECT_LINGER: &str = "object.linger";
    pub const OBJECT_SERIAL: &str = "object.serial";
    pub const PORT_DIRECTION: &str = "port.direction";
    pub const PORT_ID: &str = "port.id";
    pub const PORT_MONITOR: &str = "port.monitor";
    pub const PRIORITY_SESSION: &str = "priority.session";
    pub const STREAM_CAPTURE_SINK: &str = "stream.capture.sink";
    pub const STREAM_DONT_REMIX: &str = "stream.dont-remix";
    pub const TARGET_OBJECT: &str = "target.object";
}
