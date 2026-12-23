//! Thymos's signal chain, one module per stage.

use ichos::dsp::Gate;

pub mod amp;
pub mod cab;
pub mod delay;
pub mod tonestack;
pub mod tuner;

/// The noise gate for the guitar input, before the amp: high gain turns
/// string and pickup hiss into a roar, so silence it between notes. Set for
/// a guitar: a long hold, and a detector slow enough not to dip between the
/// cycles of a low string.
pub fn gate(sample_rate: f64) -> Gate {
    let mut gate = Gate::new(sample_rate);
    gate.set_hysteresis_db(4.0);
    gate.set_attack_ms(0.8);
    gate.set_hold_ms(40.0);
    gate.set_detector_release_ms(15.0);
    gate
}
