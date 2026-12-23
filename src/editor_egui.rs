//! The egui editor, built from crug widgets on crug's vintage skin: the
//! fallback for when the Vello editor can't open (no usable GPU, or
//! `ICHOS_GUI=egui`).
//!
//! The `param_*` helpers bind crug controls to Ichos parameters: drags are
//! sent to the host as one automation gesture, clicks and scrolls as single
//! edits, and right-click offers MIDI learn. A custom skin can replace this
//! file later; the plugin side doesn't depend on it.

use crate::Monitor;
use crate::dsp::cab::{CabShared, SavedIrs};
use crate::dsp::tuner::detector;
use crate::editor::TunerSlot;
use crate::params::{Cabinet, ThymosParams};
use crug::{Accent, Knob, Meter, Module, PillButton, Segmented, Selector, Switch, Tuner};
use ichos::dsp::PitchDetector;
use ichos::dsp::monitor::{MeterBallistics, TapReader};
use ichos::gui::egui::{self, Color32, Ui};
use ichos::gui::{FileDialog, PresetBar, file_slot, gui_host, midi_learn_menu, undo_buttons};
use ichos::prelude::*;
use ichos::{PluginState, PresetLibrary};
use std::sync::atomic::Ordering;

const SIZE: (u32, u32) = (1200, 720);
const AMP: Color32 = Accent::ORANGE;
const CAB: Color32 = Accent::GREEN;
const FX: Color32 = Accent::BLUE;

fn edit_once(ui: &Ui, param: &dyn Param, normalized: f32) {
    let host = gui_host(ui.ctx());
    host.begin_edit(param);
    host.set_param(param, normalized);
    host.end_edit(param);
}

/// A crug knob for a parameter, working in the parameter's normalized range
/// so skewed ranges feel the same as they automate.
fn param_knob(ui: &mut Ui, param: &FloatParam, label: &str, accent: Color32) -> egui::Response {
    let mut normalized = param.normalized();
    let response = ui.add(
        Knob::new(&mut normalized, 0.0..=1.0)
            .label(label)
            .accent(accent)
            .default_value(param.default_normalized())
            .formatter(|v| format!("{}{}", param.format_normalized(v), param.unit())),
    );
    let host = gui_host(ui.ctx());
    if response.drag_started() {
        host.begin_edit(param);
        host.set_param(param, normalized);
    } else if response.dragged() && response.changed() {
        host.set_param(param, normalized);
    } else if response.drag_stopped() {
        host.set_param(param, normalized);
        host.end_edit(param);
    } else if response.changed() {
        // double-click to reset, arrow keys, or the scroll wheel
        edit_once(ui, param, normalized);
    }
    midi_learn_menu(ui, &response, param);
    response
}

/// An on/off switch with its name beside it.
fn param_switch(ui: &mut Ui, param: &BoolParam) -> egui::Response {
    ui.horizontal(|ui| {
        let mut on = param.value();
        let response = ui.add(Switch::new(&mut on));
        if response.changed() {
            edit_once(ui, param, if on { 1.0 } else { 0.0 });
        }
        midi_learn_menu(ui, &response, param);
        crug::caption(ui, param.name());
        response
    })
    .inner
}

/// A segmented switch for a choice parameter.
fn param_segmented<E: ParamEnum + PartialEq>(
    ui: &mut Ui,
    param: &EnumParam<E>,
    accent: Color32,
) -> egui::Response {
    let mut index = param.value().index();
    let response = ui.add(Segmented::new(&mut index, E::NAMES).accent(accent));
    if response.changed() {
        let steps = (E::NAMES.len() - 1).max(1) as f32;
        edit_once(ui, param, index as f32 / steps);
    }
    midi_learn_menu(ui, &response, param);
    response
}

/// A `‹ value ›` stepper for a choice with too many options for a segmented switch.
fn param_selector<E: ParamEnum + PartialEq>(
    ui: &mut Ui,
    param: &EnumParam<E>,
    accent: Color32,
) -> egui::Response {
    let mut index = param.value().index();
    let response = ui.add(
        Selector::new(&mut index, E::NAMES)
            .size(egui::vec2(136.0, 28.0))
            .tint(accent),
    );
    if response.changed() {
        let steps = (E::NAMES.len() - 1).max(1) as f32;
        edit_once(ui, param, index as f32 / steps);
    }
    midi_learn_menu(ui, &response, param);
    response
}

fn meter(ui: &mut Ui, peak_db: f32) {
    ui.add(Meter::db(peak_db, -60.0).size(egui::vec2(14.0, 110.0)));
}

struct View {
    params: Arc<ThymosParams>,
    monitor: Arc<Monitor>,
    cab: Arc<CabShared>,
    state: Arc<dyn PluginState>,
    presets: PresetBar,
    dialogs: [FileDialog; 2],
    input_meter: MeterBallistics,
    output_meter: MeterBallistics,
    tuner_slot: TunerSlot,
    tuner_tap: Option<TapReader>,
    tuner: Option<PitchDetector>,
    tuner_open: bool,
    pitch: Option<f32>,
    /// Frames left to keep showing `pitch` without a new reading.
    pitch_hold: u32,
    themed: bool,
}

pub fn create(
    params: Arc<ThymosParams>,
    monitor: Arc<Monitor>,
    cab: Arc<CabShared>,
    tuner_slot: TunerSlot,
) -> Box<dyn Editor> {
    let dialog = |title| FileDialog::new(title).filter("Audio", &["wav", "flac"]);
    let view = View {
        params,
        monitor,
        state: Arc::new(SavedIrs(cab.clone())),
        cab,
        presets: PresetBar::new(PresetLibrary::new(
            &<crate::Thymos as Plugin>::INFO,
            <crate::Thymos as Plugin>::factory_presets(),
        )),
        dialogs: [
            dialog("Cabinet A impulse response"),
            dialog("Cabinet B impulse response"),
        ],
        input_meter: MeterBallistics::new(1),
        output_meter: MeterBallistics::new(2),
        tuner_slot,
        tuner_tap: None,
        tuner: None,
        tuner_open: false,
        pitch: None,
        pitch_hold: 0,
        themed: false,
    };
    ichos::gui::create_editor(SIZE, view, draw)
}

fn draw(ui: &mut Ui, v: &mut View) {
    if !v.themed {
        crug::set_theme(ui.ctx(), crug::Theme::vintage());
        v.themed = true;
    }
    update_meters(ui, v);
    update_tuner(v);
    let p = v.params.clone();

    // the amp's body: walnut cheeks either side, panels inside
    let size = ui.available_size();
    crug::Chassis::new()
        .radius(14.0)
        .margin(10)
        .min_size(size)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(
                    egui::RichText::new("THYMOS")
                        .strong()
                        .color(crug::theme(ui.ctx()).palette.text),
                );
                ui.add_space(12.0);
                v.presets.show(ui, &*p, Some(&*v.state));
                undo_buttons(ui, &*p);
                ui.add_space(8.0);
                ui.add(PillButton::toggle("TUNER", &mut v.tuner_open).accent(Accent::GREEN));
            });
            ui.add_space(6.0);

            if v.tuner_open {
                ui.horizontal(|ui| {
                    ui.add(Tuner::new(v.pitch).size(egui::vec2(ui.available_width(), 90.0)));
                });
                ui.add_space(6.0);
            }

            ui.horizontal_top(|ui| {
                input_module(ui, v, &p);
                amp_module(ui, &p);
            });
            ui.add_space(6.0);
            ui.horizontal_top(|ui| {
                cab_module(ui, v, &p);
                delay_module(ui, &p);
                reverb_module(ui, &p);
                output_module(ui, v, &p);
            });
        });
}

fn update_meters(ui: &Ui, v: &mut View) {
    let dt = ui.input(|i| i.unstable_dt);
    v.input_meter.update(&v.monitor.input.take(), dt);
    v.output_meter.update(&v.monitor.output.take(), dt);
    ui.ctx().request_repaint();
}

fn update_tuner(v: &mut View) {
    let sr = f32::from_bits(v.monitor.sample_rate.load(Ordering::Acquire));
    if v.tuner.as_ref().is_none_or(|t| t.sample_rate() != f64::from(sr)) {
        v.tuner = Some(detector(sr));
    }
    if v.tuner_tap.is_none() {
        v.tuner_tap = v.tuner_slot.lock().ok().and_then(|mut slot| slot.take());
    }
    let (Some(tap), Some(tuner)) = (&mut v.tuner_tap, &mut v.tuner) else {
        return;
    };
    // always drain, so the tap doesn't fill up; detect only while shown
    tap.drain(|frame| tuner.push(frame[0]));
    if v.tuner_open {
        // hold the last reading for a few frames through gaps between plucks
        match tuner.detect() {
            Some(hz) => {
                v.pitch = Some(hz);
                v.pitch_hold = 20;
            }
            None if v.pitch_hold > 0 => v.pitch_hold -= 1,
            None => v.pitch = None,
        }
    }
}

fn input_module(ui: &mut Ui, v: &View, p: &ThymosParams) {
    Module::new("INPUT").show(ui, |ui| {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                param_segmented(ui, &p.input_channel, AMP);
                param_knob(ui, &p.input, "INPUT", AMP);
            });
            meter(ui, v.input_meter.readings()[0].peak_db);
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    param_switch(ui, &p.gate_on);
                    let open = f32::from_bits(v.monitor.gate.load(Ordering::Relaxed));
                    ui.add(crug::Led::new(if p.gate_on.value() { open } else { 0.0 }));
                });
                ui.horizontal(|ui| {
                    param_knob(ui, &p.gate_threshold, "THRESH", AMP);
                    param_knob(ui, &p.gate_release, "RELEASE", AMP);
                });
            });
        });
    });
}

fn amp_module(ui: &mut Ui, p: &ThymosParams) {
    Module::new("AMP").show(ui, |ui| {
        param_segmented(ui, &p.voicing, AMP);
        ui.horizontal(|ui| {
            param_knob(ui, &p.gain, "GAIN", AMP);
            ui.add_space(8.0);
            param_knob(ui, &p.bass, "BASS", AMP);
            param_knob(ui, &p.mid, "MID", AMP);
            param_knob(ui, &p.treble, "TREBLE", AMP);
            ui.add_space(8.0);
            param_knob(ui, &p.presence, "PRESENCE", AMP);
            param_knob(ui, &p.resonance, "RESO", AMP);
            param_knob(ui, &p.sag, "SAG", AMP);
            ui.add_space(8.0);
            param_knob(ui, &p.master, "MASTER", AMP);
        });
    });
}

fn cab_module(ui: &mut Ui, v: &mut View, p: &ThymosParams) {
    Module::new("CABINET").show(ui, |ui| {
        param_switch(ui, &p.cab_on);
        for (slot, param) in [&p.cab_a, &p.cab_b].into_iter().enumerate() {
            ui.horizontal(|ui| {
                crug::caption(ui, if slot == 0 { "A" } else { "B" });
                param_segmented(ui, param, CAB);
            });
            if param.value() == Cabinet::User {
                if v.dialogs[slot].current_directory().is_none()
                    && let Some(folder) = v.cab.path(slot).as_deref().and_then(|p| p.parent())
                {
                    v.dialogs[slot].set_directory(folder);
                }
                let status = v.cab.status(slot);
                if let Some(path) = file_slot(ui, &mut v.dialogs[slot], &status, "Load an IR…") {
                    v.cab.request(slot, path);
                }
            }
        }
        ui.horizontal(|ui| {
            param_knob(ui, &p.cab_blend, "A / B", CAB);
            param_knob(ui, &p.low_cut, "LOW CUT", CAB);
            param_knob(ui, &p.high_cut, "HIGH CUT", CAB);
        });
    });
}

fn delay_module(ui: &mut Ui, p: &ThymosParams) {
    Module::new("DELAY").show(ui, |ui| {
        ui.horizontal(|ui| {
            param_switch(ui, &p.delay_on);
            param_switch(ui, &p.delay_ping_pong);
            param_switch(ui, &p.delay_sync);
        });
        ui.horizontal(|ui| {
            // synced: a note length at the host's tempo; free: milliseconds
            if p.delay_sync.value() {
                ui.vertical(|ui| {
                    ui.add_space(24.0);
                    param_selector(ui, &p.delay_note, FX);
                });
            } else {
                param_knob(ui, &p.delay_time, "TIME", FX);
            }
            param_knob(ui, &p.delay_feedback, "FEEDBACK", FX);
        });
        ui.horizontal(|ui| {
            param_knob(ui, &p.delay_tone, "TONE", FX);
            param_knob(ui, &p.delay_mix, "MIX", FX);
        });
    });
}

fn reverb_module(ui: &mut Ui, p: &ThymosParams) {
    Module::new("REVERB").show(ui, |ui| {
        param_switch(ui, &p.reverb_on);
        param_knob(ui, &p.reverb_decay, "DECAY", FX);
        ui.horizontal(|ui| {
            param_knob(ui, &p.reverb_damping, "DAMPING", FX);
            param_knob(ui, &p.reverb_mix, "MIX", FX);
        });
    });
}

fn output_module(ui: &mut Ui, v: &View, p: &ThymosParams) {
    Module::new("OUTPUT").show(ui, |ui| {
        ui.horizontal_top(|ui| {
            param_knob(ui, &p.output, "LEVEL", AMP);
            let readings = v.output_meter.readings();
            meter(ui, readings[0].peak_db);
            meter(ui, readings[1].peak_db);
        });
    });
}
