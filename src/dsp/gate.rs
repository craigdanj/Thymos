//! A noise gate for the guitar input, before the amp: high gain turns string
//! and pickup hiss into a roar, so silence it between notes.
//!
//! A peak detector opens the gate above the threshold and closes it a few dB
//! below (hysteresis, so it doesn't chatter as a note dies away), after a
//! short hold. The gain fades in over about a millisecond and out over the
//! release time.

const HYSTERESIS_DB: f32 = 4.0;
const ATTACK_MS: f32 = 0.8;
const HOLD_MS: f32 = 40.0;
const DETECTOR_RELEASE_MS: f32 = 15.0;

#[derive(Debug, Clone)]
pub struct Gate {
    sample_rate: f32,
    open_level: f32,
    close_level: f32,
    detector: f32,
    detector_fall: f32,
    gain: f32,
    attack: f32,
    release: f32,
    hold: u32,
    hold_left: u32,
    open: bool,
}

impl Default for Gate {
    fn default() -> Self {
        let mut gate = Self {
            sample_rate: 48_000.0,
            open_level: 0.0,
            close_level: 0.0,
            detector: 0.0,
            detector_fall: 0.0,
            gain: 0.0,
            attack: 0.0,
            release: 0.0,
            hold: 0,
            hold_left: 0,
            open: false,
        };
        gate.set_sample_rate(48_000.0);
        gate.set(-60.0, 80.0);
        gate
    }
}

/// The per-sample coefficient of a one-pole that settles in about `ms`.
fn coefficient(ms: f32, sample_rate: f32) -> f32 {
    1.0 - (-1.0 / (ms.max(0.01) * 0.001 * sample_rate)).exp()
}

impl Gate {
    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        self.sample_rate = sample_rate as f32;
        self.attack = coefficient(ATTACK_MS, self.sample_rate);
        self.detector_fall = coefficient(DETECTOR_RELEASE_MS, self.sample_rate);
        self.hold = (HOLD_MS * 0.001 * self.sample_rate) as u32;
    }

    /// Threshold in dBFS and release in milliseconds.
    pub fn set(&mut self, threshold_db: f32, release_ms: f32) {
        self.open_level = ichos::dsp::db_to_gain(threshold_db);
        self.close_level = ichos::dsp::db_to_gain(threshold_db - HYSTERESIS_DB);
        self.release = coefficient(release_ms, self.sample_rate);
    }

    pub fn reset(&mut self) {
        self.detector = 0.0;
        self.gain = 0.0;
        self.hold_left = 0;
        self.open = false;
    }

    /// How open the gate is, 0 (shut) to 1, for the editor's light.
    pub fn gain(&self) -> f32 {
        self.gain
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let level = x.abs();
        if level > self.detector {
            self.detector = level;
        } else {
            self.detector += (level - self.detector) * self.detector_fall;
        }
        if self.detector > self.open_level {
            self.open = true;
            self.hold_left = self.hold;
        } else if self.detector < self.close_level {
            if self.hold_left > 0 {
                self.hold_left -= 1;
            } else {
                self.open = false;
            }
        }
        let (target, rate) = if self.open {
            (1.0, self.attack)
        } else {
            (0.0, self.release)
        };
        self.gain += (target - self.gain) * rate;
        x * self.gain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_for_a_loud_note_and_closes_on_hiss() {
        let mut gate = Gate::default();
        gate.set_sample_rate(48_000.0);
        gate.set(-50.0, 50.0);
        for i in 0..4_800 {
            gate.process(0.3 * (i as f32 * 0.05).sin());
        }
        assert!(gate.gain() > 0.99);
        // hiss at -70 dB: the gate shuts after hold + release
        for _ in 0..48_000 {
            gate.process(0.000_3);
        }
        assert!(gate.gain() < 0.001);
    }
}
