//! Renders Thymos offline and checks what comes out. Debug builds also fail
//! a test if `process` allocates.

use ichos::prelude::*;
use ichos::{OfflineRender, Rendered, render_offline};

use thymos::Thymos;

const SR: usize = 48_000;

/// A plucked-string stand-in: a decaying A2 with harmonics, on both channels.
fn pluck(seconds: f32, amplitude: f32) -> Vec<Vec<f32>> {
    let n = (seconds * SR as f32) as usize;
    let wave: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f32 / SR as f32;
            let env = amplitude * (-t * 1.5).exp();
            (1..=6)
                .map(|h| (std::f32::consts::TAU * 110.0 * h as f32 * t).sin() / h as f32)
                .sum::<f32>()
                * env
        })
        .collect();
    vec![wave.clone(), wave]
}

fn set(plugin: &Thymos, values: &[(&str, f32)]) {
    let params = plugin.params();
    for (id, value) in values {
        let param = params
            .list()
            .into_iter()
            .find(|p| p.id() == *id)
            .unwrap_or_else(|| panic!("no parameter {id}"));
        param.set_normalized(param.normalized_of(*value));
    }
}

fn render(plugin: &mut Thymos, input: &[Vec<f32>]) -> Rendered {
    let before = ichos::audio_thread::violations();
    let out = render_offline(
        plugin,
        &OfflineRender {
            sample_rate: SR as f64,
            frames: input[0].len(),
            input,
            ..OfflineRender::default()
        },
    );
    assert_eq!(ichos::audio_thread::violations(), before, "process allocated");
    out
}

fn run(input: &[Vec<f32>], values: &[(&str, f32)]) -> Rendered {
    let mut plugin = Thymos::default();
    set(&plugin, values);
    render(&mut plugin, input)
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt()
}

#[test]
fn parameters_are_valid() {
    ichos::params::validate(&*Thymos::default().params()).unwrap();
}

#[test]
fn factory_presets_load_and_sound() {
    let presets = Thymos::factory_presets();
    assert_eq!(presets.len(), 4);
    let input = pluck(1.0, 0.3);
    for preset in &presets {
        let mut plugin = Thymos::default();
        let params = plugin.params();
        let values = preset.values(&*params).unwrap();
        for (param, value) in params.list().into_iter().zip(values) {
            param.set_normalized(value);
        }
        let out = render(&mut plugin, &input).audio;
        assert!(
            out.iter().flatten().all(|s| s.is_finite() && s.abs() < 2.0),
            "{}: out of bounds",
            preset.name
        );
        let level = rms(&out[0]);
        assert!(level > 0.005, "{}: too quiet ({level})", preset.name);
    }
}

#[test]
fn every_voicing_and_cabinet_is_bounded() {
    let input = pluck(0.5, 0.5);
    for voicing in 0..3 {
        for cab in 0..3 {
            let out = run(
                &input,
                &[("voicing", voicing as f32), ("gain", 10.0), ("cab_a", cab as f32), ("master", 10.0)],
            )
            .audio;
            assert!(
                out.iter().flatten().all(|s| s.is_finite() && s.abs() < 2.0),
                "voicing {voicing} cab {cab}"
            );
        }
    }
}

#[test]
fn the_gate_silences_hiss_between_notes() {
    // −80 dB hiss: the gate keeps the high-gain amp from roaring
    let mut seed = 1u32;
    let noise: Vec<f32> = (0..SR)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * 0.000_1
        })
        .collect();
    let hiss = vec![noise.clone(), noise];
    let settings = [("voicing", 2.0), ("gain", 10.0), ("reverb_on", 0.0), ("gate_threshold", -60.0)];
    let gated = run(&hiss, &settings).audio;
    let mut open = settings.to_vec();
    open.push(("gate_on", 0.0));
    let ungated = run(&hiss, &open).audio;
    let (g, u) = (rms(&gated[0][SR / 2..]), rms(&ungated[0][SR / 2..]));
    assert!(g < u * 0.01, "gated {g}, ungated {u}");
}

#[test]
fn latency_is_reported() {
    let out = run(&pluck(0.2, 0.3), &[]);
    // the amp's oversampling filters delay the sound a little
    assert!(out.latency > 0 && out.latency < 64, "latency {}", out.latency);
}

#[test]
fn delay_repeats_after_the_note() {
    // a short burst, then silence: with the delay on, echoes keep coming
    let mut input = pluck(0.05, 0.3);
    for c in &mut input {
        c.resize(SR, 0.0);
    }
    let base = [("gate_on", 0.0), ("reverb_on", 0.0), ("delay_time", 300.0), ("delay_mix", 0.5)];
    let mut with_delay = base.to_vec();
    with_delay.push(("delay_on", 1.0));
    let echoes = run(&input, &with_delay).audio;
    let dry = run(&input, &base).audio;
    let window = |a: &[f32]| rms(&a[(0.3 * SR as f32) as usize..(0.36 * SR as f32) as usize]);
    assert!(window(&echoes[0]) > window(&dry[0]) * 4.0);
}

#[test]
fn presets_choose_the_right_note_lengths() {
    let plugin = Thymos::default();
    let params = plugin.params();
    for (name, note) in [("Tight Lead", NoteValue::QUARTER), ("Sparkle Clean", NoteValue::new(1, 8, Feel::Dotted))] {
        let preset = Thymos::factory_presets().into_iter().find(|p| p.name == name).unwrap();
        let values = preset.values(&*params).unwrap();
        for (param, value) in params.list().into_iter().zip(values) {
            param.set_normalized(value);
        }
        assert!(params.delay_sync.value(), "{name}");
        assert_eq!(params.delay_note.value(), note, "{name}");
    }
}

#[test]
fn a_synced_delay_lands_on_the_beat() {
    // a short burst at 120 BPM with a 1/4 delay: the echo comes 0.5 s later
    let mut input = pluck(0.02, 0.3);
    for c in &mut input {
        c.resize(SR, 0.0);
    }
    let mut plugin = Thymos::default();
    set(
        &plugin,
        &[("gate_on", 0.0), ("reverb_on", 0.0), ("delay_on", 1.0), ("delay_sync", 1.0), ("delay_mix", 1.0), ("delay_feedback", 0.0)],
    );
    plugin.params().delay_note.set_normalized(7.0 / 18.0); // 1/4 in NoteValue::ALL
    let out = render_offline(
        &mut plugin,
        &OfflineRender {
            sample_rate: SR as f64,
            frames: SR,
            input: &input,
            transport: Transport { tempo: Some(120.0), ..Transport::default() },
            ..OfflineRender::default()
        },
    )
    .audio;
    let window = |from: f32, to: f32| rms(&out[0][(from * SR as f32) as usize..(to * SR as f32) as usize]);
    // loud right after half a second, quiet just before it
    assert!(window(0.50, 0.53) > window(0.40, 0.48) * 10.0);
}
