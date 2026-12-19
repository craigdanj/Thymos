//! A stereo echo after the cabinet: filtered repeats that darken as they
//! fade, optional ping-pong between the sides, and a delay time that glides
//! (like tape) instead of clicking when it changes.

use ichos::dsp::{DelayLine, Smoother};
use std::f32::consts::TAU;

/// The longest delay, in seconds.
pub const MAX_SECONDS: f32 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DelaySettings {
    pub time_ms: f32,
    pub feedback: f32,
    pub tone_hz: f32,
    pub ping_pong: bool,
    pub mix: f32,
}

pub struct Delay {
    lines: [DelayLine; 2],
    damp: [f32; 2],
    damp_coef: f32,
    time: Smoother,
    mix: Smoother,
    feedback: f32,
    ping_pong: bool,
    sample_rate: f32,
}

impl Default for Delay {
    fn default() -> Self {
        Self {
            lines: [DelayLine::new(1), DelayLine::new(1)],
            damp: [0.0; 2],
            damp_coef: 1.0,
            time: Smoother::new(250.0),
            mix: Smoother::new(20.0),
            feedback: 0.0,
            ping_pong: false,
            sample_rate: 48_000.0,
        }
    }
}

impl Delay {
    /// Allocates the delay lines. Main thread.
    pub fn prepare(&mut self, sample_rate: f64, settings: &DelaySettings) {
        self.sample_rate = sample_rate as f32;
        let max = (MAX_SECONDS * self.sample_rate) as usize + 4;
        self.lines = [DelayLine::new(max), DelayLine::new(max)];
        self.time.set_sample_rate(sample_rate);
        self.mix.set_sample_rate(sample_rate);
        self.time.reset(self.samples(settings.time_ms));
        self.mix.reset(settings.mix);
        self.set(settings);
        self.reset();
    }

    fn samples(&self, ms: f32) -> f32 {
        (ms * 0.001 * self.sample_rate).clamp(1.0, MAX_SECONDS * self.sample_rate)
    }

    pub fn reset(&mut self) {
        for l in &mut self.lines {
            l.clear();
        }
        self.damp = [0.0; 2];
    }

    pub fn set(&mut self, s: &DelaySettings) {
        self.time.set_target(self.samples(s.time_ms));
        self.mix.set_target(s.mix);
        self.feedback = s.feedback.clamp(0.0, 0.95);
        self.ping_pong = s.ping_pong;
        self.damp_coef = 1.0 - (-TAU * s.tone_hz / self.sample_rate).exp();
    }

    /// Mixes the echo into `left` and `right`.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let time = self.time.next_sample();
            let mix = self.mix.next_sample();
            let wet = [self.lines[0].read(time), self.lines[1].read(time)];
            for (d, w) in self.damp.iter_mut().zip(wet) {
                *d += (w - *d) * self.damp_coef;
            }
            let fb = [self.damp[0] * self.feedback, self.damp[1] * self.feedback];
            if self.ping_pong {
                // the input goes into the left line only; each repeat swaps sides
                self.lines[0].push((*l + *r) * 0.5 + fb[1]);
                self.lines[1].push(fb[0]);
            } else {
                self.lines[0].push(*l + fb[0]);
                self.lines[1].push(*r + fb[1]);
            }
            *l += wet[0] * mix;
            *r += wet[1] * mix;
        }
    }
}
