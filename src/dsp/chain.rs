use super::dynamic_eq::DynamicEq;
use super::dynamics::{Compressor, CompressorSettings, Limiter};
use super::equalizer::Equalizer;
use super::params::{Dynamics, EQ_BANDS, Params};
use super::stereo::StereoStage;

/// The whole processing chain: equalizer, dynamic EQ, stereo tools, compressor and limiter.
#[derive(Clone, Debug, Default)]
pub struct Chain {
    params: Params,
    eq: Equalizer,
    dyn_eq: DynamicEq,
    stereo: StereoStage,
    comp: Compressor,
    limiter: Limiter,
}

impl Chain {
    pub fn set_sample_rate(&mut self, rate: f64) {
        self.eq.set_sample_rate(rate);
        self.dyn_eq.set_sample_rate(rate);
        self.comp.set_sample_rate(rate);
        self.limiter.set_sample_rate(rate);
        self.limiter.set_threshold_db(self.limiter_threshold_db());
    }

    pub fn set_params(&mut self, p: &Params) {
        self.params = *p;
        self.eq.set_gains(if p.dynamic_eq { &[0.0; EQ_BANDS] } else { &p.gains });
        self.dyn_eq.set_enabled(p.dynamic_eq);
        self.stereo.set(p.mono, p.swap, p.balance);
        self.limiter.set_threshold_db(self.limiter_threshold_db());
        self.comp.set(if p.dynamics == Dynamics::Night {
            CompressorSettings { threshold_db: -36.0, ratio: 6.0, knee_db: 28.0, attack_ms: 6.0, release_ms: 320.0 }
        } else {
            CompressorSettings { threshold_db: -26.0, ratio: 2.8, knee_db: 20.0, attack_ms: 14.0, release_ms: 200.0 }
        });
    }

    /// Processes interleaved stereo in place.
    pub fn process(&mut self, data: &mut [f32]) {
        if self.params.bypass {
            return;
        }
        self.eq.process(data);
        self.dyn_eq.process(data);
        self.stereo.process(data);
        if self.params.dynamics != Dynamics::Off {
            self.comp.process(data);
        }
        if self.params.dynamics != Dynamics::Off || self.params.dynamic_eq {
            self.limiter.process(data);
        }
    }

    fn limiter_threshold_db(&self) -> f32 {
        if self.params.dynamics != Dynamics::Off { Limiter::THRESHOLD_DB } else { Limiter::SAFETY_THRESHOLD_DB }
    }
}
