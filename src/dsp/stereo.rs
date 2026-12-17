use super::clamp;

/// Mono downmix, channel swap and balance, with the balance gains ramped across each block.
#[derive(Clone, Debug)]
pub struct StereoStage {
    mono: bool,
    swap: bool,
    balance: f32,
    gain_l: f32,
    gain_r: f32,
}

impl Default for StereoStage {
    fn default() -> Self {
        Self { mono: false, swap: false, balance: 0.0, gain_l: 1.0, gain_r: 1.0 }
    }
}

impl StereoStage {
    pub fn set(&mut self, mono: bool, swap: bool, balance: f32) {
        self.mono = mono;
        self.swap = swap;
        self.balance = clamp(balance, -1.0, 1.0);
    }

    pub fn process(&mut self, data: &mut [f32]) {
        let frames = data.len() / 2;
        let target_l = if !self.mono && self.balance > 0.0 { 1.0 - self.balance } else { 1.0 };
        let target_r = if !self.mono && self.balance < 0.0 { 1.0 + self.balance } else { 1.0 };
        let divisor = frames.max(1) as f32;
        let step_l = (target_l - self.gain_l) / divisor;
        let step_r = (target_r - self.gain_r) / divisor;
        for frame in data.as_chunks_mut::<2>().0 {
            let (mut l, mut r) = (frame[0], frame[1]);
            if self.mono {
                l = 0.5 * (l + r);
                r = l;
            } else if self.swap {
                std::mem::swap(&mut l, &mut r);
            }
            self.gain_l += step_l;
            self.gain_r += step_r;
            frame[0] = l * self.gain_l;
            frame[1] = r * self.gain_r;
        }
        self.gain_l = target_l;
        self.gain_r = target_r;
    }
}
