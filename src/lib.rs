//! Thymos: a guitar amp, cabinet and effects rack.
//!
//! ```text
//! guitar ─► input ─► gate ─► amp (4× oversampled) ─► cab A/B ─► low/high cut ─► delay ─► reverb ─► output
//!             └─► tuner (editor thread)                                (mono)  ──►  (stereo)
//! ```
//!
//! The amp and cabinet run in mono, as a real amp does, and the signal turns
//! stereo at the delay. Only the amp is oversampled, so the cabinet and the
//! effects cost what they'd cost at the host's rate.

pub mod dsp;
mod editor;
mod editor_egui;
pub mod params;

use dsp::amp::{Amp, AmpSettings};
use dsp::cab::{Cab, CabShared, SavedIrs};
use ichos::Preset;
use ichos::dsp::monitor::{LevelMeter, TapReader, TapWriter, audio_tap};
use ichos::dsp::{
    DelaySettings, FilterMode, Gate, Reverb, Smoother, StereoDelay, Svf, db_to_gain,
};
use ichos::prelude::*;
use ichos::PluginState;
use params::{Cabinet, InputChannel, ThymosParams};
use std::sync::atomic::{AtomicU32, Ordering};

/// The longest delay, in seconds.
const MAX_DELAY_SECONDS: f32 = 2.5;

/// What the audio thread shows the editor.
#[derive(Debug)]
pub struct Monitor {
    pub input: LevelMeter,
    pub output: LevelMeter,
    /// How open the gate is (f32 bits), 0..=1.
    pub gate: AtomicU32,
    /// The host's sample rate (f32 bits), for the tuner.
    pub sample_rate: AtomicU32,
}

pub struct Thymos {
    params: Arc<ThymosParams>,
    monitor: Arc<Monitor>,
    tuner_tap: TapWriter,
    tuner_reader: Option<TapReader>,
    sample_rate: f64,
    input_gain: Smoother,
    output_gain: Smoother,
    gate: Gate,
    amp: Amp,
    cab: Cab,
    low_cut: Svf,
    high_cut: Svf,
    cut_hz: (f32, f32),
    delay: StereoDelay,
    reverb: Reverb,
    mono: Vec<f32>,
}

impl Default for Thymos {
    fn default() -> Self {
        let (tuner_tap, tuner_reader) = audio_tap(1, 16_384);
        Self {
            params: Arc::new(ThymosParams::default()),
            monitor: Arc::new(Monitor {
                input: LevelMeter::new(1),
                output: LevelMeter::new(2),
                gate: AtomicU32::new(0),
                sample_rate: AtomicU32::new(48_000f32.to_bits()),
            }),
            tuner_tap,
            tuner_reader: Some(tuner_reader),
            sample_rate: 48_000.0,
            input_gain: Smoother::new(20.0),
            output_gain: Smoother::new(20.0),
            gate: dsp::gate(48_000.0),
            amp: Amp::default(),
            cab: Cab::default(),
            low_cut: Svf::new(FilterMode::HighPass),
            high_cut: Svf::new(FilterMode::LowPass),
            cut_hz: (f32::NAN, f32::NAN),
            delay: StereoDelay::default(),
            reverb: Reverb::default(),
            mono: Vec::new(),
        }
    }
}

impl Thymos {
    fn amp_settings(&self) -> AmpSettings {
        let p = &*self.params;
        AmpSettings {
            voicing: p.voicing.value(),
            gain: p.gain.value(),
            bass: p.bass.value(),
            mid: p.mid.value(),
            treble: p.treble.value(),
            presence: p.presence.value(),
            resonance: p.resonance.value(),
            sag: p.sag.value(),
            master: p.master.value(),
        }
    }

    fn delay_settings(&self, tempo: Option<f64>) -> DelaySettings {
        let p = &*self.params;
        let time_ms = match tempo {
            Some(bpm) if p.delay_sync.value() && bpm > 0.0 => {
                (p.delay_note.value().seconds(bpm) * 1_000.0) as f32
            }
            _ => p.delay_time.value(),
        };
        DelaySettings {
            time_ms,
            feedback: p.delay_feedback.value(),
            tone_hz: p.delay_tone.value(),
            level: p.delay_mix.value(),
            ..DelaySettings::default()
        }
        .with_ping_pong(p.delay_ping_pong.value())
    }

    fn cabinets(&self) -> [Cabinet; 2] {
        [self.params.cab_a.value(), self.params.cab_b.value()]
    }

    fn set_reverb(&mut self) {
        let p = &*self.params;
        let _ = self.reverb.set(
            p.reverb_decay.value(),
            p.reverb_mix.value(),
            p.reverb_damping.value(),
            12.0,
            0.7,
            0.3,
        );
    }

    /// The editor's and saved state's view of the cabinet IRs.
    pub fn cab_shared(&self) -> Arc<CabShared> {
        self.cab.shared()
    }
}

impl Plugin for Thymos {
    const INFO: PluginInfo = PluginInfo {
        name: "Thymos",
        vendor: "Thymos",
        id: "audio.thymos.guitar-amp",
        version: env!("CARGO_PKG_VERSION"),
        ..PluginInfo::effect()
    };
    type Params = ThymosParams;

    fn params(&self) -> Arc<ThymosParams> {
        self.params.clone()
    }

    fn prepare(&mut self, config: &ProcessConfig) -> bool {
        if config.output_channels != 2 {
            return false;
        }
        self.sample_rate = config.sample_rate;
        self.monitor
            .sample_rate
            .store((config.sample_rate as f32).to_bits(), Ordering::Release);
        let p = &*self.params;
        for (s, v) in [
            (&mut self.input_gain, db_to_gain(p.input.value())),
            (&mut self.output_gain, db_to_gain(p.output.value())),
        ] {
            s.set_sample_rate(config.sample_rate);
            s.reset(v);
        }
        self.gate = dsp::gate(config.sample_rate);
        let amp = self.amp_settings();
        self.amp.prepare(config.sample_rate, &amp);
        let cabs = self.cabinets();
        self.cab.prepare(config.sample_rate, config.max_block_frames, cabs);
        let delay = self.delay_settings(None);
        self.delay.prepare(config.sample_rate, MAX_DELAY_SECONDS);
        let _ = self.delay.set(&delay);
        self.reverb.prepare(config.sample_rate, 2);
        self.set_reverb();
        self.cut_hz = (f32::NAN, f32::NAN);
        self.mono = vec![0.0; config.max_block_frames.max(1)];
        self.reset();
        true
    }

    fn reset(&mut self) {
        self.gate.reset();
        self.amp.reset();
        self.cab.reset();
        self.low_cut.reset();
        self.high_cut.reset();
        self.delay.reset();
        self.reverb.reset();
    }

    fn latency_samples(&self) -> u32 {
        (self.amp.latency() + self.cab.latency()) as u32
    }

    fn tail(&self) -> Tail {
        // reverb decay plus a few seconds of echoes
        let p = &*self.params;
        let seconds = f64::from(p.reverb_decay.value()) + 6.0;
        Tail::Samples((seconds * self.sample_rate) as u32)
    }

    fn process(&mut self, buffer: &mut Buffer, context: &mut ProcessContext) -> ProcessStatus {
        if self.mono.is_empty() {
            return ProcessStatus::Error("not prepared");
        }
        let frames = buffer.frames();
        let p = &*self.params;
        let input_channel = p.input_channel.value();
        let gate_on = p.gate_on.value();
        self.gate.set_threshold_db(p.gate_threshold.value());
        self.gate.set_release_ms(p.gate_release.value());
        let amp = self.amp_settings();
        self.amp.set(&amp);
        self.input_gain.set_target(db_to_gain(p.input.value()));
        self.output_gain.set_target(db_to_gain(p.output.value()));
        let cab_on = p.cab_on.value();
        let cabs = self.cabinets();
        let blend = p.cab_blend.value();
        let cuts = (p.low_cut.value(), p.high_cut.value());
        if cuts != self.cut_hz {
            self.cut_hz = cuts;
            self.low_cut.set(cuts.0, 0.707, self.sample_rate);
            self.high_cut.set(cuts.1, 0.707, self.sample_rate);
        }
        let delay_on = p.delay_on.value();
        let delay = self.delay_settings(context.transport.tempo);
        let _ = self.delay.set(&delay); // every parameter's range is allowed
        let reverb_on = p.reverb_on.value();
        self.set_reverb();

        let chunk = self.mono.len();
        let stereo_in = buffer.channel_count() > 1;
        let mut start = 0;
        while start < frames {
            let n = chunk.min(frames - start);
            let range = start..start + n;
            // input: pick the guitar's channel
            {
                let left = &buffer.channel(0)[range.clone()];
                let mono = &mut self.mono[..n];
                match (input_channel, stereo_in) {
                    (InputChannel::Right, true) => mono.copy_from_slice(&buffer.channel(1)[range.clone()]),
                    (InputChannel::Both, true) => {
                        let right = &buffer.channel(1)[range.clone()];
                        for ((m, l), r) in mono.iter_mut().zip(left).zip(right) {
                            *m = (l + r) * 0.5;
                        }
                    }
                    _ => mono.copy_from_slice(left),
                }
                for m in mono.iter_mut() {
                    *m *= self.input_gain.next_sample();
                }
            }
            self.monitor.input.write(&[&self.mono[..n]]);
            self.tuner_tap.write(&[&self.mono[..n]]);

            // gate and amp, sample by sample
            for m in &mut self.mono[..n] {
                let x = if gate_on { self.gate.process(*m) } else { *m };
                *m = self.amp.process(x);
            }
            self.monitor.gate.store(
                if gate_on { self.gate.gain() } else { 1.0 }.to_bits(),
                Ordering::Relaxed,
            );

            if cab_on {
                self.cab.process(&mut self.mono[..n], cabs, blend);
            }
            for m in &mut self.mono[..n] {
                *m = self.high_cut.process(self.low_cut.process(*m));
            }

            // stereo from here on
            let mut channels = buffer.channels_mut();
            let (Some(left), Some(right)) = (channels.next(), channels.next()) else {
                return ProcessStatus::Error("Thymos needs a stereo output");
            };
            let (left, right) = (&mut left[range.clone()], &mut right[range]);
            left.copy_from_slice(&self.mono[..n]);
            right.copy_from_slice(&self.mono[..n]);
            if delay_on {
                self.delay.process(&mut [&mut *left, &mut *right]);
            }
            if reverb_on {
                self.reverb.process(&mut [&mut *left, &mut *right]);
            }
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let g = self.output_gain.next_sample();
                *l *= g;
                *r *= g;
            }
            self.monitor.output.write(&[&*left, &*right]);
            start += n;
        }
        ProcessStatus::Normal
    }

    fn state(&mut self) -> Option<Arc<dyn PluginState>> {
        Some(Arc::new(SavedIrs(self.cab.shared())))
    }

    fn factory_presets() -> Vec<Preset> {
        [
            include_str!("../presets/init.ichospreset"),
            include_str!("../presets/sparkle-clean.ichospreset"),
            include_str!("../presets/classic-crunch.ichospreset"),
            include_str!("../presets/tight-lead.ichospreset"),
        ]
        .iter()
        .map(|text| Preset::parse(text).expect("factory presets are valid"))
        .collect()
    }

    fn editor(&mut self) -> Option<Box<dyn Editor>> {
        Some(editor::create(
            self.params.clone(),
            self.monitor.clone(),
            self.cab.shared(),
            self.tuner_reader.take(),
        ))
    }
}

ichos::clap::export_clap!(Thymos);
ichos::vst3::export_vst3!(Thymos);
ichos::lv2::export_lv2!(Thymos);
