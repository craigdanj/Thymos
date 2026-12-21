//! The amp: preamp gain stages, the tone stack and a power amp with sag,
//! run mono at 4× the sample rate so the distortion doesn't alias.
//!
//! ```text
//! in ─► [stage 1] ─► [stage 2] ─► [stage 3] ─► tone stack ─► power amp ─► presence/resonance ─► out
//!        └─────── 1, 2 or 3 stages, by voicing ──┘             (sag)          (base rate)
//! ```
//!
//! Each preamp stage is a coupling high-pass, gain, an asymmetric "triode"
//! curve (biased so it makes even harmonics) and a low-pass for the valve's
//! Miller capacitance. The high-passes between stages set how tight the low
//! end stays as the gain goes up; the Lead voicing cuts more there so palm
//! mutes don't turn to mush.

use crate::params::Voicing;
use ichos::dsp::{EqBand, EqShape, Oversampler, Phase, Smoother, db_to_gain};
use std::f32::consts::TAU;

/// The oversampling factor of the amp.
pub const OVERSAMPLE: usize = 4;

/// A one-pole filter, as a high-pass or a low-pass.
#[derive(Debug, Clone, Copy, Default)]
struct OnePole {
    coef: f32,
    state: f32,
}

impl OnePole {
    fn set(&mut self, hz: f32, sample_rate: f32) {
        self.coef = 1.0 - (-TAU * hz / sample_rate).exp();
    }
    #[inline]
    fn low(&mut self, x: f32) -> f32 {
        self.state += (x - self.state) * self.coef;
        self.state
    }
    #[inline]
    fn high(&mut self, x: f32) -> f32 {
        x - self.low(x)
    }
}

/// A triode-like curve: tanh shifted off-centre so its positive and negative
/// halves clip differently, scaled so quiet signals pass at unity gain.
#[inline]
fn triode(x: f32, bias: f32) -> f32 {
    let tb = bias.tanh();
    ((x + bias).tanh() - tb) / (1.0 - tb * tb)
}

#[derive(Debug, Clone, Copy)]
struct StageVoice {
    /// Coupling high-pass before the stage, Hz.
    high_pass: f32,
    /// The stage's top-end roll-off, Hz.
    low_pass: f32,
    bias: f32,
    /// Gain at 0 and the dB added per step of the gain knob.
    base_db: f32,
    db_per_step: f32,
}

const fn stage(
    high_pass: f32,
    low_pass: f32,
    bias: f32,
    base_db: f32,
    db_per_step: f32,
) -> StageVoice {
    StageVoice {
        high_pass,
        low_pass,
        bias,
        base_db,
        db_per_step,
    }
}

/// The stages of each voicing, and its power-amp drive offset in dB.
fn voice(v: Voicing) -> (&'static [StageVoice], f32) {
    const CLEAN: [StageVoice; 1] = [stage(30.0, 12_000.0, 0.15, -8.0, 2.8)];
    const CRUNCH: [StageVoice; 2] = [
        stage(40.0, 11_000.0, 0.25, -2.0, 2.4),
        stage(120.0, 8_500.0, 0.3, 4.0, 1.6),
    ];
    const LEAD: [StageVoice; 3] = [
        stage(60.0, 11_000.0, 0.3, 4.0, 2.4),
        stage(280.0, 9_000.0, 0.35, 10.0, 1.4),
        stage(150.0, 6_500.0, 0.3, 6.0, 1.2),
    ];
    match v {
        Voicing::Clean => (&CLEAN, 3.0),
        Voicing::Crunch => (&CRUNCH, 0.0),
        Voicing::Lead => (&LEAD, -3.0),
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Stage {
    high_pass: OnePole,
    low_pass: OnePole,
    bias: f32,
}

/// Knob settings, as on the amp's front panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmpSettings {
    pub voicing: Voicing,
    pub gain: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub presence: f32,
    pub resonance: f32,
    pub sag: f32,
    pub master: f32,
}

#[derive(Debug, Clone)]
pub struct Amp {
    oversampler: Oversampler,
    /// The base sample rate.
    sample_rate: f64,
    stages: [Stage; 3],
    stage_count: usize,
    voicing: Option<Voicing>,
    tone: super::tonestack::ToneStack,
    tone_knobs: (f32, f32, f32),
    presence: EqBand,
    resonance: EqBand,
    post_knobs: (f32, f32),
    gain: Smoother,
    master: Smoother,
    sag: f32,
    sag_env: f32,
    sag_attack: f32,
    sag_release: f32,
    dc: OnePole,
}

impl Default for Amp {
    fn default() -> Self {
        Self {
            oversampler: Oversampler::new(OVERSAMPLE, OVERSAMPLE, Phase::Minimum),
            sample_rate: 48_000.0,
            stages: [Stage::default(); 3],
            stage_count: 1,
            voicing: None,
            tone: Default::default(),
            tone_knobs: (f32::NAN, f32::NAN, f32::NAN),
            presence: EqBand::new(),
            resonance: EqBand::new(),
            post_knobs: (f32::NAN, f32::NAN),
            gain: Smoother::new(30.0),
            master: Smoother::new(30.0),
            sag: 0.0,
            sag_env: 0.0,
            sag_attack: 0.0,
            sag_release: 0.0,
            dc: OnePole::default(),
        }
    }
}

impl Amp {
    pub fn prepare(&mut self, sample_rate: f64, settings: &AmpSettings) {
        self.sample_rate = sample_rate;
        let os_rate = (sample_rate * OVERSAMPLE as f64) as f32;
        self.sag_attack = 1.0 - (-1.0 / (0.004 * os_rate)).exp();
        self.sag_release = 1.0 - (-1.0 / (0.150 * os_rate)).exp();
        self.dc.set(12.0, os_rate);
        self.gain.set_sample_rate(sample_rate);
        self.master.set_sample_rate(sample_rate);
        self.gain.reset(settings.gain);
        self.master.reset(settings.master);
        self.voicing = None;
        self.tone_knobs = (f32::NAN, f32::NAN, f32::NAN);
        self.post_knobs = (f32::NAN, f32::NAN);
        self.set(settings);
        self.reset();
    }

    /// Round-trip latency of the oversampling, in base-rate samples.
    pub fn latency(&self) -> usize {
        self.oversampler.latency()
    }

    pub fn reset(&mut self) {
        self.oversampler.reset();
        for s in &mut self.stages {
            s.high_pass.state = 0.0;
            s.low_pass.state = 0.0;
        }
        self.tone.reset();
        self.presence.reset();
        self.resonance.reset();
        self.sag_env = 0.0;
        self.dc.state = 0.0;
    }

    /// Takes new knob settings; cheap when nothing changed. Call once a block.
    pub fn set(&mut self, s: &AmpSettings) {
        let os_rate = self.sample_rate * OVERSAMPLE as f64;
        if self.voicing != Some(s.voicing) {
            self.voicing = Some(s.voicing);
            let (voices, _) = voice(s.voicing);
            self.stage_count = voices.len();
            for (stage, v) in self.stages.iter_mut().zip(voices) {
                stage.high_pass.set(v.high_pass, os_rate as f32);
                stage.low_pass.set(v.low_pass, os_rate as f32);
                stage.bias = v.bias;
            }
        }
        let tone = (s.bass, s.mid, s.treble);
        if tone != self.tone_knobs {
            self.tone_knobs = tone;
            self.tone.set(s.bass, s.mid, s.treble, os_rate);
        }
        let post = (s.presence, s.resonance);
        if post != self.post_knobs {
            self.post_knobs = post;
            let presence_db = (s.presence - 5.0) * 1.4;
            self.presence.set(
                EqShape::HighShelf,
                3_500.0,
                0.7,
                presence_db,
                self.sample_rate,
            );
            let resonance_db = s.resonance * 0.9;
            self.resonance
                .set(EqShape::Bell, 105.0, 1.1, resonance_db, self.sample_rate);
        }
        self.gain.set_target(s.gain);
        self.master.set_target(s.master);
        self.sag = s.sag;
    }

    /// One base-rate sample in, one out.
    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let voicing = self.voicing.unwrap_or(Voicing::Crunch);
        let (voices, power_offset) = voice(voicing);
        let gain = self.gain.next_sample();
        let master = self.master.next_sample();
        // per-stage drive and the power amp's, worked out once per base-rate sample
        let mut drives = [0.0f32; 3];
        for (d, v) in drives.iter_mut().zip(voices) {
            *d = db_to_gain(v.base_db + v.db_per_step * gain);
        }
        let power_drive = db_to_gain(power_offset - 12.0 + master * 2.4);
        let sag_depth = self.sag * 2.5;

        let Self {
            oversampler,
            stages,
            stage_count,
            tone,
            sag_env,
            sag_attack,
            sag_release,
            dc,
            ..
        } = self;
        let stages = &mut stages[..*stage_count];
        let y = oversampler.process(x, |mut s| {
            for (stage, drive) in stages.iter_mut().zip(drives) {
                s = stage.high_pass.high(s);
                s = triode(s * drive, stage.bias);
                s = stage.low_pass.low(s);
            }
            s = tone.process(s);
            // power amp: push-pull (symmetric) saturation; the supply sags under
            // load, lowering the drive as the output works harder
            let p = s * power_drive / (1.0 + sag_depth * *sag_env);
            let out = p.tanh();
            let load = out.abs();
            let rate = if load > *sag_env {
                *sag_attack
            } else {
                *sag_release
            };
            *sag_env += (load - *sag_env) * rate;
            dc.high(out)
        });
        let y = self.resonance.process(self.presence.process(y));
        // leaves headroom: around −17 dBFS RMS at noon, peaks under 0 dBFS flat out
        y * 0.25
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(voicing: Voicing, gain: f32) -> AmpSettings {
        AmpSettings {
            voicing,
            gain,
            bass: 5.0,
            mid: 5.0,
            treble: 5.0,
            presence: 5.0,
            resonance: 3.0,
            sag: 0.3,
            master: 5.0,
        }
    }

    fn peak_after(amp: &mut Amp, amplitude: f32) -> f32 {
        let mut peak = 0.0f32;
        for i in 0..48_000 {
            let x = amplitude * (TAU * 110.0 * i as f32 / 48_000.0).sin();
            let y = amp.process(x);
            assert!(y.is_finite());
            if i > 24_000 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn every_voicing_is_bounded_and_audible() {
        for v in [Voicing::Clean, Voicing::Crunch, Voicing::Lead] {
            for gain in [0.0, 5.0, 10.0] {
                let mut amp = Amp::default();
                amp.prepare(48_000.0, &settings(v, gain));
                let peak = peak_after(&mut amp, 0.3);
                assert!(peak > 0.01 && peak < 1.0, "{v:?} gain {gain}: peak {peak}");
            }
        }
    }

    #[test]
    fn more_gain_compresses_more() {
        // at high gain, a 20 dB quieter note comes out far less than 20 dB quieter
        let ratio = |gain| {
            let mut amp = Amp::default();
            amp.prepare(48_000.0, &settings(Voicing::Lead, gain));
            let loud = peak_after(&mut amp, 0.3);
            amp.reset();
            let quiet = peak_after(&mut amp, 0.03);
            loud / quiet
        };
        assert!(ratio(10.0) < ratio(0.0));
        assert!(ratio(10.0) < 3.0);
    }
}
