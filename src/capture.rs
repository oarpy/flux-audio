//! `flux-audio visualizer`: captures the default output (or another source) and prints cava-style frames.

use std::ffi::{c_char, c_int, c_void};
use std::ptr;
use std::time::{Duration, Instant};

use flux_audio::dsp::{CavaCore, Visualizer};
use flux_audio::visualizer_cli::{VisualizerConfig, format_frame};

use crate::pw::{self, Props, cstr, keys};

/// Frames per buffer the capture asks for at 48 kHz.
const BUFFER_FRAMES: i32 = 512;
/// With no input for this long, the bars are let fall as if the stream had paused.
const STALL: Duration = Duration::from_millis(250);

/// Runs until a signal, a closed stdout or a lost stream. Returns the exit status.
pub fn run(cfg: VisualizerConfig) -> i32 {
    let mut vis = Visualizer::default();
    if let Err(error) = vis.init(&cfg.options) {
        eprintln!("flux-audio: {error}");
        return 64;
    }
    let o = vis.options();
    let samples_per_frame = o.sample_rate / o.framerate;
    let capture = Box::into_raw(Box::new(Capture {
        source: cfg.source,
        input: vec![0.0; vis.input_size() as usize],
        vis,
        last: Vec::new(),
        line: String::new(),
        count: 0,
        samples_per_frame,
        high_framerate: samples_per_frame < BUFFER_FRAMES,
        sleeping: true,
        stalled: false,
        last_input: None,
        status: 0,
        main_loop: ptr::null_mut(),
        stream: ptr::null_mut(),
        stream_listener: ptr::null_mut(),
        timer: ptr::null_mut(),
    }));
    // SAFETY: `capture` is live until it is freed below, after PipeWire is shut down.
    let status = unsafe { Capture::run(capture) };
    // SAFETY: allocated above.
    drop(unsafe { Box::from_raw(capture) });
    status
}

struct Capture {
    source: String,
    vis: Visualizer,
    /// Interleaved samples not yet shown, `count` of them.
    input: Vec<f64>,
    last: Vec<i32>,
    line: String,
    count: i32,
    samples_per_frame: i32,
    high_framerate: bool,
    sleeping: bool,
    stalled: bool,
    last_input: Option<Instant>,
    status: i32,

    main_loop: *mut pw::MainLoop,
    stream: *mut pw::Stream,
    stream_listener: *mut pw::Listener,
    timer: *mut pw::Source,
}

impl Capture {
    /// # Safety
    /// `this` must be a live capture from `Box::into_raw` that outlives the call.
    unsafe fn run(this: *mut Capture) -> i32 {
        let data = this.cast::<c_void>();
        unsafe {
            pw::fa_init();
            let main_loop = pw::fa_main_loop_new();
            if main_loop.is_null() {
                return 1;
            }
            (*this).main_loop = main_loop;
            let lp = pw::fa_main_loop_get_loop(main_loop);
            for signo in [libc::SIGINT, libc::SIGTERM] {
                pw::fa_loop_add_signal(lp, signo, on_signal, data);
            }

            let context = pw::fa_context_new(main_loop);
            let core = if context.is_null() { ptr::null_mut() } else { pw::fa_context_connect(context) };
            if core.is_null() {
                eprintln!("flux-audio: cannot connect to PipeWire");
                return 1;
            }
            let core_listener = pw::fa_core_add_listener(core, None, on_core_lost, data);

            (*this).timer = pw::fa_loop_add_timer(lp, on_timer, data);
            // Connecting reports the first state change at once, so no borrow may be held across it.
            let stream = (*this).create_stream(core);
            let connected = !stream.is_null() && {
                let rate = (*this).vis.options().sample_rate as u32;
                pw::fa_stream_connect_capture_s16(stream, rate) == 0
            };
            if !connected {
                eprintln!("flux-audio: cannot connect the capture stream");
                (*this).status = 1;
            } else {
                (*this).wake();
                pw::fa_main_loop_run(main_loop);
            }

            if !stream.is_null() {
                pw::fa_listener_free((*this).stream_listener);
                pw::fa_stream_destroy(stream);
            }
            if !(*this).timer.is_null() {
                pw::fa_loop_destroy_source(lp, (*this).timer);
            }
            pw::fa_listener_free(core_listener);
            pw::fa_core_disconnect(core);
            pw::fa_context_destroy(context);
            pw::fa_main_loop_destroy(main_loop);
            pw::fa_deinit();
            (*this).status
        }
    }

    fn create_stream(&mut self, core: *mut pw::Core) -> *mut pw::Stream {
        let o = self.vis.options();
        let props = Props::new(&[
            (keys::MEDIA_TYPE, "Audio"),
            (keys::MEDIA_CATEGORY, "Capture"),
            (keys::MEDIA_ROLE, "Music"),
            (keys::NODE_NAME, "flux_visualizer"),
            (keys::NODE_DESCRIPTION, "Flux visualizer"),
            (keys::APP_NAME, "Flux visualizer"),
            (keys::APP_ID, "flux"),
            (keys::NODE_PASSIVE, "true"),
            (keys::NODE_VIRTUAL, "true"),
            (keys::STREAM_DONT_REMIX, "false"),
            ("channelmix.upmix", "true"),
        ]);
        let mut source = self.source.as_str();
        if let Some(sink) = source.strip_suffix(".monitor") {
            source = sink;
            props.set(keys::STREAM_CAPTURE_SINK, "true");
        }
        if source == "auto" {
            props.set(keys::STREAM_CAPTURE_SINK, "true");
        } else if source != "auto_input" {
            props.set(keys::TARGET_OBJECT, source);
        }
        // The power of two closest above BUFFER_FRAMES at 48 kHz, scaled to the capture rate.
        let wanted = (i64::from(BUFFER_FRAMES) * i64::from(o.sample_rate) / 48000) as u32;
        let mut quantum: u32 = 1;
        while quantum < wanted {
            quantum <<= 1;
        }
        props.set(keys::NODE_LATENCY, &format!("{quantum}/{}", o.sample_rate));

        let name = cstr("flux-visualizer");
        // SAFETY: the core is live; the stream takes the properties over.
        let stream = unsafe { pw::fa_stream_new(core, name.as_ptr(), props.into_raw()) };
        if stream.is_null() {
            return stream;
        }
        self.stream = stream;
        // SAFETY: the stream is live and the capture outlives the listener.
        self.stream_listener =
            unsafe { pw::fa_stream_add_listener(stream, on_process, on_state, (self as *mut Capture).cast()) };
        stream
    }

    fn quit(&mut self, status: i32) {
        self.status = status;
        // SAFETY: the main loop lives until the end of `run`.
        unsafe { pw::fa_main_loop_quit(self.main_loop) };
    }

    /// Like cava when its stream pauses: fill the input with silence so the bars fall instead of freezing.
    fn reset_input(&mut self) {
        self.input.fill(0.0);
        self.count = self.input.len() as i32;
        self.wake();
    }

    fn capture(&mut self) {
        // SAFETY: the stream is live and only dequeued here, on the main loop.
        unsafe {
            let b = pw::fa_stream_dequeue(self.stream);
            if b.is_null() {
                return;
            }
            let (mut data, mut offset, mut size, mut maxsize, mut empty) = (ptr::null_mut(), 0, 0, 0, false);
            if pw::fa_buffer_view(b, &mut data, &mut offset, &mut size, &mut maxsize, &mut empty) {
                let samples = (size / 2) as usize;
                let src = data.cast::<u8>().add(offset as usize).cast::<i16>();
                let audible = (0..samples).any(|i| src.add(i).read_unaligned() != 0);
                if audible {
                    self.wake();
                }
                if !self.sleeping {
                    self.push(src, samples);
                }
                self.last_input = Some(Instant::now());
                self.stalled = false;
            }
            pw::fa_stream_queue(self.stream, b);
        }
    }

    /// # Safety
    /// `src` must hold `samples` readable samples.
    unsafe fn push(&mut self, src: *const i16, samples: usize) {
        if samples == 0 {
            return;
        }
        let size = self.input.len();
        if self.count as usize + samples > size {
            self.input.fill(0.0);
            self.count = 0;
        }
        let n = samples.min(size);
        let start = self.count as usize;
        for (i, slot) in self.input[start..start + n].iter_mut().enumerate() {
            *slot = f64::from(unsafe { src.add(i).read_unaligned() });
        }
        self.count += n as i32;
    }

    fn wake(&mut self) {
        if !self.sleeping {
            return;
        }
        self.sleeping = false;
        let period = 1_000_000_000 / i64::from(self.vis.options().framerate);
        // SAFETY: the loop and the timer are live.
        unsafe { pw::fa_loop_update_timer(pw::fa_main_loop_get_loop(self.main_loop), self.timer, 1, period) };
    }

    fn sleep(&mut self) {
        self.sleeping = true;
        self.count = 0;
        // SAFETY: the loop and the timer are live.
        unsafe { pw::fa_loop_update_timer(pw::fa_main_loop_get_loop(self.main_loop), self.timer, 0, 0) };
    }

    fn frame(&mut self) {
        if self.count == 0 && !self.stalled && self.last_input.is_some_and(|t| t.elapsed() > STALL) {
            self.stalled = true;
            self.reset_input();
        }

        let count = self.count as usize;
        let silence = self.input[..count].iter().all(|&v| v == 0.0);

        let mut use_ = self.count;
        if self.high_framerate {
            let buffered = BUFFER_FRAMES * CavaCore::CHANNELS;
            use_ = self.samples_per_frame * CavaCore::CHANNELS;
            if self.count < use_ {
                use_ = self.count;
            }
            if self.count > buffered + use_ {
                use_ = self.count - buffered;
            }
        }
        let bars = self.vis.execute(&self.input, use_);
        let changed = bars != self.last.as_slice();
        if changed {
            self.last = bars.to_vec();
        }
        self.count -= use_;
        if self.count > 0 {
            self.input.copy_within(use_ as usize..(use_ + self.count) as usize, 0);
        }

        if changed {
            format_frame(&self.last, self.vis.options().range, &mut self.line);
            let bytes = self.line.as_bytes();
            // SAFETY: writes from a live buffer to stdout.
            let written = unsafe { libc::write(libc::STDOUT_FILENO, bytes.as_ptr().cast(), bytes.len()) };
            if written != bytes.len() as isize {
                self.quit(0);
                return;
            }
        }

        if silence && self.last.iter().all(|&v| v == 0) {
            self.sleep();
        }
    }
}

// --- Callbacks; `data` is the capture. ---

/// # Safety
/// `data` must be the live capture, with no other reference to it in use.
unsafe fn capture<'a>(data: *mut c_void) -> &'a mut Capture {
    unsafe { &mut *data.cast::<Capture>() }
}

unsafe extern "C" fn on_signal(data: *mut c_void, _signo: c_int) {
    unsafe { capture(data) }.quit(0);
}

unsafe extern "C" fn on_core_lost(data: *mut c_void, message: *const c_char) {
    let message = unsafe { pw::string(message) }.unwrap_or_default();
    eprintln!("flux-audio: PipeWire connection lost: {message}");
    unsafe { capture(data) }.quit(1);
}

unsafe extern "C" fn on_state(data: *mut c_void, state: c_int, error: *const c_char) {
    let c = unsafe { capture(data) };
    if state == pw::STREAM_STATE_PAUSED {
        c.reset_input();
    } else if state == pw::STREAM_STATE_ERROR || state == pw::STREAM_STATE_UNCONNECTED {
        let what = if state == pw::STREAM_STATE_ERROR { "error" } else { "disconnected" };
        let detail = unsafe { pw::string(error) }.map(|e| format!(": {e}")).unwrap_or_default();
        eprintln!("flux-audio: capture stream {what}{detail}");
        c.quit(1);
    }
}

unsafe extern "C" fn on_process(data: *mut c_void) {
    unsafe { capture(data) }.capture();
}

unsafe extern "C" fn on_timer(data: *mut c_void, _expirations: u64) {
    unsafe { capture(data) }.frame();
}
