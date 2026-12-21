//! Pitch detection for the tuner, with the YIN algorithm (de Cheveigné and
//! Kawahara, 2002). It runs on the editor's thread, on input samples sent
//! from the audio thread, so tuning costs the audio thread nothing.

/// Detects the pitch of a guitar string from a stream of samples.
#[derive(Debug, Clone)]
pub struct PitchDetector {
    /// Samples at `sample_rate / decimation`.
    window: Vec<f32>,
    pos: usize,
    filled: bool,
    diff: Vec<f32>,
    decimation: usize,
    phase: usize,
    acc: f32,
    sample_rate: f32,
}

/// The lowest note to detect, Hz: below a drop-A on a 7-string.
const MIN_HZ: f32 = 50.0;
/// YIN's dip threshold; lower is stricter.
const THRESHOLD: f32 = 0.12;

impl PitchDetector {
    pub fn new(sample_rate: f32) -> Self {
        // decimate to about 12 kHz: guitar fundamentals are all far below 6 kHz
        let decimation = ((sample_rate / 12_000.0).round() as usize).max(1);
        let rate = sample_rate / decimation as f32;
        let max_lag = (rate / MIN_HZ).ceil() as usize;
        Self {
            window: vec![0.0; max_lag * 2],
            pos: 0,
            filled: false,
            diff: vec![0.0; max_lag],
            decimation,
            phase: 0,
            acc: 0.0,
            sample_rate,
        }
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate
    }

    /// Adds one sample at the full rate.
    pub fn push(&mut self, x: f32) {
        // averaging each group is a crude low-pass, enough ahead of YIN
        self.acc += x;
        self.phase += 1;
        if self.phase == self.decimation {
            self.window[self.pos] = self.acc / self.decimation as f32;
            self.pos = (self.pos + 1) % self.window.len();
            self.filled |= self.pos == 0;
            self.phase = 0;
            self.acc = 0.0;
        }
    }

    /// The pitch in Hz, or `None` for silence or no clear pitch.
    #[allow(clippy::needless_range_loop)]
    pub fn detect(&mut self) -> Option<f32> {
        if !self.filled {
            return None;
        }
        let n = self.window.len();
        let half = n / 2;
        let at = |i: usize| self.window[(self.pos + i) % n];
        let energy: f32 = (0..n).map(|i| at(i) * at(i)).sum::<f32>() / n as f32;
        if energy < 1e-7 {
            return None; // below about −70 dBFS
        }
        // difference function and its cumulative-mean normalization
        let rate = self.sample_rate / self.decimation as f32;
        let min_lag = (rate / 1_400.0) as usize;
        self.diff[0] = 1.0;
        let mut running = 0.0;
        for lag in 1..half {
            let mut d = 0.0;
            for i in 0..half {
                let delta = at(i) - at(i + lag);
                d += delta * delta;
            }
            running += d;
            self.diff[lag] = if running > 0.0 {
                d * lag as f32 / running
            } else {
                1.0
            };
        }
        let mut lag = min_lag.max(2);
        while lag < half - 1 {
            if self.diff[lag] < THRESHOLD {
                while lag + 1 < half - 1 && self.diff[lag + 1] < self.diff[lag] {
                    lag += 1;
                }
                // parabolic interpolation around the dip
                let (a, b, c) = (self.diff[lag - 1], self.diff[lag], self.diff[lag + 1]);
                let denom = a - 2.0 * b + c;
                let shift = if denom.abs() > 1e-9 {
                    0.5 * (a - c) / denom
                } else {
                    0.0
                };
                return Some(rate / (lag as f32 + shift));
            }
            lag += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_open_strings() {
        for hz in [82.41f32, 110.0, 146.83, 196.0, 246.94, 329.63] {
            let sr = 48_000.0;
            let mut d = PitchDetector::new(sr);
            for i in 0..8_000 {
                let t = i as f32 / sr;
                // a plucked string: fundamental plus a strong second harmonic
                let x = 0.3 * (std::f32::consts::TAU * hz * t).sin()
                    + 0.2 * (std::f32::consts::TAU * 2.0 * hz * t).sin();
                d.push(x);
            }
            let found = d.detect().expect("a pitch");
            let cents = 1200.0 * (found / hz).log2();
            assert!(cents.abs() < 5.0, "{hz} Hz detected as {found} Hz");
        }
    }

    #[test]
    fn silence_has_no_pitch() {
        let mut d = PitchDetector::new(48_000.0);
        for _ in 0..8_000 {
            d.push(0.0);
        }
        assert_eq!(d.detect(), None);
    }
}
