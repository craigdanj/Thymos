//! The tuner's pitch detector. It runs on the editor's thread, on input
//! samples sent from the audio thread, so tuning costs the audio thread
//! nothing.

use ichos::dsp::PitchDetector;

/// The lowest note to detect, Hz: below a drop-A on a 7-string.
const MIN_HZ: f32 = 50.0;
/// The highest: past the 24th fret of the top string.
const MAX_HZ: f32 = 1_400.0;

/// A detector for a guitar at `sample_rate`.
pub fn detector(sample_rate: f32) -> PitchDetector {
    let mut detector = PitchDetector::new(f64::from(sample_rate), MIN_HZ, MAX_HZ);
    detector.set_threshold(0.12);
    detector.set_min_level_db(-70.0);
    detector
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_the_open_strings() {
        // and a 7-string's drop A
        for hz in [55.0f32, 82.41, 110.0, 146.83, 196.0, 246.94, 329.63] {
            let sr = 48_000.0;
            let mut d = super::detector(sr);
            for i in 0..8_000 {
                let t = i as f32 / sr;
                // a plucked string: fundamental plus a strong second harmonic
                let x = 0.3 * (std::f32::consts::TAU * hz * t).sin()
                    + 0.2 * (std::f32::consts::TAU * 2.0 * hz * t).sin();
                d.push(x);
            }
            let found = d.detect().expect("a pitch");
            let cents = 1200.0 * (found / hz).log2();
            assert!(cents.abs() < 1.0, "{hz} Hz detected as {found} Hz");
        }
    }
}
