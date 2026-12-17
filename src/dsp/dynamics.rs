use super::{clamp, max, min};

#[inline]
pub fn db_to_lin(db: f32) -> f32 {
    10.0f32.powf(db / 20.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompressorSettings {
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
}

impl Default for CompressorSettings {
    fn default() -> Self {
        Self { threshold_db: -26.0, ratio: 2.8, knee_db: 20.0, attack_ms: 14.0, release_ms: 200.0 }
    }
}

/// A soft-knee RMS compressor, linked across both channels.
#[derive(Clone, Debug)]
pub struct Compressor {
    rate: f64,
    settings: CompressorSettings,
    detect_coef: f32,
    attack_coef: f32,
    release_coef: f32,
    power: f32,
    reduction_state: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self {
            rate: 48000.0,
            settings: CompressorSettings::default(),
            detect_coef: 0.0,
            attack_coef: 0.0,
            release_coef: 0.0,
            power: 0.0,
            reduction_state: 0.0,
        }
    }
}

impl Compressor {
    const DETECT_MS: f32 = 10.0;

    pub fn set_sample_rate(&mut self, rate: f64) {
        self.rate = rate;
        self.detect_coef = self.coef_for(Self::DETECT_MS);
        self.configure();
    }

    pub fn set(&mut self, s: CompressorSettings) {
        self.settings = s;
        self.configure();
    }

    pub fn process(&mut self, data: &mut [f32]) {
        for frame in data.as_chunks_mut::<2>().0 {
            let (l, r) = (frame[0], frame[1]);
            self.power += self.detect_coef * (0.5 * (l * l + r * r) - self.power);
            let level_db = 10.0 * (self.power + 1e-12f32).log10();
            let want_db = self.reduction_db(level_db);
            let coef = if want_db > self.reduction_state { self.attack_coef } else { self.release_coef };
            self.reduction_state += coef * (want_db - self.reduction_state);
            let gain = db_to_lin(-self.reduction_state);
            frame[0] = l * gain;
            frame[1] = r * gain;
        }
    }

    pub fn reset(&mut self) {
        self.power = 0.0;
        self.reduction_state = 0.0;
    }

    fn coef_for(&self, ms: f32) -> f32 {
        1.0 - (-1.0 / (0.001 * ms * self.rate as f32)).exp()
    }

    fn configure(&mut self) {
        self.attack_coef = self.coef_for(max(self.settings.attack_ms, 0.1));
        self.release_coef = self.coef_for(max(self.settings.release_ms, 1.0));
    }

    fn reduction_db(&self, level_db: f32) -> f32 {
        let s = &self.settings;
        let over = level_db - s.threshold_db;
        let half = s.knee_db * 0.5;
        let slope = 1.0 - 1.0 / s.ratio;
        if over <= -half {
            return 0.0;
        }
        if over >= half {
            return over * slope;
        }
        let x = over + half;
        slope * x * x / (2.0 * s.knee_db)
    }
}

/// A look-ahead brickwall limiter: the gain is the minimum over the look-ahead window, held, released
/// exponentially and smoothed by a box filter as long as the window, so peaks are caught before they pass.
#[derive(Clone, Debug)]
pub struct Limiter {
    look: usize,
    mask: usize,
    pos: usize,
    release_coef: f32,
    threshold: f32,
    held: f32,
    box_sum: f32,
    delay: Vec<f32>,
    boxes: Vec<f32>,
    dq_value: Vec<f32>,
    dq_index: Vec<usize>,
    dq_head: usize,
    dq_count: usize,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            look: 240,
            mask: 255,
            pos: 0,
            release_coef: 0.0,
            threshold: 0.89,
            held: 1.0,
            box_sum: 0.0,
            delay: Vec::with_capacity(Self::MAX_PREALLOC_CAP * 2),
            boxes: Vec::with_capacity(Self::MAX_PREALLOC_CAP),
            dq_value: Vec::with_capacity(Self::MAX_PREALLOC_CAP),
            dq_index: Vec::with_capacity(Self::MAX_PREALLOC_CAP),
            dq_head: 0,
            dq_count: 0,
        }
    }
}

impl Limiter {
    pub const THRESHOLD_DB: f32 = -1.0;
    pub const SAFETY_THRESHOLD_DB: f32 = -0.1;
    pub const LOOKAHEAD_MS: f32 = 5.0;
    pub const RELEASE_MS: f32 = 50.0;
    /// Buffers up to this many frames are reserved up front, which covers the look-ahead up to 384 kHz.
    pub const MAX_PREALLOC_CAP: usize = 2048;

    pub fn set_sample_rate(&mut self, rate: f64) {
        self.look = 2.max((f64::from(Self::LOOKAHEAD_MS) * 0.001 * rate) as usize);
        self.release_coef = 1.0 - (-1.0 / (0.001 * Self::RELEASE_MS * rate as f32)).exp();
        self.threshold = db_to_lin(Self::THRESHOLD_DB);
        let mut cap = 1;
        while cap < self.look + 1 {
            cap <<= 1;
        }
        self.mask = cap - 1;
        assign(&mut self.delay, cap * 2, 0.0);
        assign(&mut self.dq_index, cap, 0);
        assign(&mut self.dq_value, cap, 1.0);
        assign(&mut self.boxes, cap, 1.0);
        self.reset();
    }

    pub fn set_threshold_db(&mut self, db: f32) {
        self.threshold = db_to_lin(db);
    }

    pub fn latency_frames(&self) -> usize {
        self.look - 1
    }

    pub fn process(&mut self, data: &mut [f32]) {
        let mask = self.mask;
        let look = self.look;
        for frame in data.as_chunks_mut::<2>().0 {
            let (l, r) = (frame[0], frame[1]);
            let peak = max(l.abs(), r.abs());
            let raw = if peak > self.threshold { self.threshold / peak } else { 1.0 };

            while self.dq_count > 0 && self.dq_value[(self.dq_head + self.dq_count - 1) & mask] >= raw {
                self.dq_count -= 1;
            }
            let tail = (self.dq_head + self.dq_count) & mask;
            self.dq_index[tail] = self.pos;
            self.dq_value[tail] = raw;
            self.dq_count += 1;
            while self.pos - self.dq_index[self.dq_head] >= look {
                self.dq_head = (self.dq_head + 1) & mask;
                self.dq_count -= 1;
            }
            let window_min = self.dq_value[self.dq_head];

            self.held = min(window_min, self.held + (1.0 - self.held) * self.release_coef);

            self.box_sum += self.held - self.boxes[(self.pos - look) & mask];
            self.boxes[self.pos & mask] = self.held;
            let gain = min(1.0, self.box_sum / look as f32);

            let slot = self.pos & mask;
            let out_slot = (self.pos - (look - 1)) & mask;
            self.delay[2 * slot] = l;
            self.delay[2 * slot + 1] = r;
            let ol = self.delay[2 * out_slot] * gain;
            let or = self.delay[2 * out_slot + 1] * gain;
            frame[0] = clamp(ol, -self.threshold, self.threshold);
            frame[1] = clamp(or, -self.threshold, self.threshold);
            self.pos += 1;
        }
    }

    pub fn reset(&mut self) {
        self.delay.fill(0.0);
        self.boxes.fill(1.0);
        self.box_sum = self.look as f32;
        self.held = 1.0;
        self.dq_head = 0;
        self.dq_count = 0;
        self.pos = self.look;
    }
}

/// Resizes and fills without giving back the reserved capacity, so no allocation happens below it.
fn assign<T: Copy>(v: &mut Vec<T>, len: usize, value: T) {
    v.clear();
    v.resize(len, value);
}
