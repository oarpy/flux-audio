use super::clamp;
use super::params::EQ_BANDS;
use super::peaking_bank::PeakingBank;

/// The ten-band graphic equalizer, with gains moving at most [`Equalizer::MAX_STEP_DB`] per block.
#[derive(Clone, Debug, Default)]
pub struct Equalizer {
    bank: PeakingBank<EQ_BANDS>,
}

impl Equalizer {
    pub const FREQS: [f64; EQ_BANDS] = [32.0, 63.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
    pub const Q: f64 = 1.0;
    pub const MAX_STEP_DB: f32 = 0.25;

    pub fn set_sample_rate(&mut self, rate: f64) {
        self.bank.configure(&Self::FREQS, Self::Q, rate);
    }

    pub fn set_gains(&mut self, db: &[f32; EQ_BANDS]) {
        let clamped = db.map(|g| clamp(g, -24.0, 24.0));
        self.bank.set_target(&clamped, Self::MAX_STEP_DB, 1.0);
    }

    pub fn idle(&self) -> bool {
        self.bank.idle()
    }

    pub fn process(&mut self, data: &mut [f32]) {
        self.bank.process(data);
    }
}
