//! The editor: Ichos's Vello widgets on the skeuomorphic skin.
//!
//! Knobs, switches and segmented controls bind straight to the parameters,
//! so drags reach the host as automation gestures and right-click offers
//! MIDI learn. The preset bar, undo and the IR file pickers are egui,
//! drawn over the panel. If the GPU can't be used, the crug editor in
//! `editor_egui` opens instead.

use crate::Monitor;
use crate::dsp::cab::{CabShared, SavedIrs};
use crate::dsp::tuner::PitchDetector;
use crate::params::{Cabinet, ThymosParams};
use ichos::dsp::monitor::{MeterBallistics, TapReader};
use ichos::gui::{FileDialog, PresetBar, file_slot, undo_buttons};
use ichos::prelude::*;
use ichos::vello::paint::{alpha, mix};
use ichos::vello::skin::{ButtonLook, ButtonShape, DisplayLook, Interaction, LedLook};
use ichos::vello::{
    Accent, Align2, Chassis, Color32, Knob, Module, Pos2, Rect, Stroke, Switch, Theme, Ui, Vec2,
    VelloEditor, caption, layout,
};
use ichos::{PluginState, PresetLibrary};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Instant;

const SIZE: (u32, u32) = (1200, 720);
const AMP: Color32 = Accent::ORANGE;
const CAB: Color32 = Accent::GREEN;
const FX: Color32 = Accent::BLUE;

/// The tuner's audio feed, taken by whichever editor opens.
pub type TunerSlot = Arc<Mutex<Option<TapReader>>>;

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
    last_frame: Instant,
}

pub fn create(
    params: Arc<ThymosParams>,
    monitor: Arc<Monitor>,
    cab: Arc<CabShared>,
    tuner_tap: Option<TapReader>,
) -> Box<dyn Editor> {
    let slot: TunerSlot = Arc::new(Mutex::new(tuner_tap));
    let fallback =
        crate::editor_egui::create(params.clone(), monitor.clone(), cab.clone(), slot.clone());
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
        tuner_slot: slot,
        tuner_tap: None,
        tuner: None,
        tuner_open: false,
        pitch: None,
        pitch_hold: 0,
        last_frame: Instant::now(),
    };
    VelloEditor::new(SIZE, view, draw)
        .with_theme(Theme::skeuomorphic())
        .with_fallback(fallback)
        .boxed()
}

fn draw(ui: &mut Ui<'_>, v: &mut View) {
    let now = Instant::now();
    let dt = now.duration_since(v.last_frame).as_secs_f32();
    v.last_frame = now;
    v.input_meter.update(&v.monitor.input.take(), dt);
    v.output_meter.update(&v.monitor.output.take(), dt);
    update_tuner(v);
    let p = v.params.clone();

    let inside = Chassis::new().margin(14.0).show(ui, ui.rect());
    let (bar, rest) = layout::split_top(inside, 40.0, 10.0);
    top_bar(ui, v, &p, bar);
    let rest = if v.tuner_open {
        let (strip, rest) = layout::split_top(rest, 96.0, 10.0);
        tuner(ui, v.pitch, strip);
        rest
    } else {
        rest
    };
    let rows = layout::rows_weighted(rest, &[1.0, 1.12], 12.0);
    let top = layout::columns_weighted(rows[0], &[420.0, 720.0], 12.0);
    input_module(ui, v, &p, top[0]);
    amp_module(ui, &p, top[1]);
    let bottom = layout::columns_weighted(rows[1], &[400.0, 330.0, 230.0, 168.0], 12.0);
    cab_module(ui, v, &p, bottom[0]);
    delay_module(ui, &p, bottom[1]);
    reverb_module(ui, &p, bottom[2]);
    output_module(ui, v, &p, bottom[3]);
}

fn update_tuner(v: &mut View) {
    let sr = f32::from_bits(v.monitor.sample_rate.load(Ordering::Acquire));
    if v.tuner.as_ref().is_none_or(|t| t.sample_rate() != sr) {
        v.tuner = Some(PitchDetector::new(sr));
    }
    if v.tuner_tap.is_none() {
        v.tuner_tap = v.tuner_slot.lock().ok().and_then(|mut slot| slot.take());
    }
    let (Some(tap), Some(tuner)) = (&mut v.tuner_tap, &mut v.tuner) else {
        return;
    };
    // Always drain, so the tap doesn't fill up; detect only while shown.
    tap.drain(|frame| tuner.push(frame[0]));
    if v.tuner_open {
        // Hold the last reading for a few frames through gaps between plucks.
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

// ---- the parts ----------------------------------------------------------------

fn top_bar(ui: &mut Ui<'_>, v: &mut View, p: &Arc<ThymosParams>, bar: Rect) {
    let theme = ui.theme().clone();
    let title = theme.typography.heading(1.5).color(theme.palette.text);
    let name = ui.painter().engraved_text(
        bar.left_center() + Vec2::new(6.0, 0.0),
        Align2::LEFT_CENTER,
        "THYMOS",
        &title,
    );

    // The tuner's button at the right, then undo and the presets.
    let (rest, tuner_button) = layout::split_right(bar, 96.0, 12.0);
    let button = Rect::from_center_size(tuner_button.center(), Vec2::new(96.0, 30.0));
    if ui.pressed_in(button) {
        v.tuner_open = !v.tuner_open;
    }
    let look = ButtonLook {
        rect: button,
        shape: ButtonShape::Pill,
        on: v.tuner_open,
        accent: Accent::GREEN,
        state: Interaction {
            hovered: ui.hovers(button),
            active: false,
            focused: false,
            enabled: true,
        },
    };
    let ink = theme.skin.button(&mut ui.painter(), &look, &theme.palette);
    ui.text_in(
        button,
        Align2::CENTER_CENTER,
        "TUNER",
        &theme.typography.label().color(ink),
    );

    let (presets, undo) = layout::split_right(rest, 150.0, 12.0);
    let presets = Rect::from_min_max(Pos2::new(name.right() + 24.0, presets.top()), presets.max);
    let row = |r: Rect| Rect::from_center_size(r.center(), Vec2::new(r.width(), 24.0));
    let View {
        presets: bar_presets,
        state,
        ..
    } = v;
    ui.egui_in("presets", row(presets), |ui| {
        bar_presets.show(ui, &**p, Some(&**state))
    });
    ui.egui_in("undo", row(undo), |ui| undo_buttons(ui, &**p));
}

/// A strobe-style tuner on a lit display: the note, and how far off it is.
fn tuner(ui: &mut Ui<'_>, pitch: Option<f32>, rect: Rect) {
    let theme = ui.theme().clone();
    let pal = &theme.palette;
    let green = Accent::GREEN;
    theme.skin.display(
        &mut ui.painter(),
        &DisplayLook {
            rect,
            radius: 12.0,
            tint: green,
            lit: false,
            state: Interaction::idle(),
        },
        pal,
    );
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let reading = pitch.map(|hz| {
        let midi = 69.0 + 12.0 * (hz / 440.0).log2();
        let note = midi.round();
        let cents = (midi - note) * 100.0;
        let name = NAMES[(note as i32).rem_euclid(12) as usize];
        let octave = (note as i32).div_euclid(12) - 1;
        (format!("{name}{octave}"), cents, hz)
    });
    let inner = rect.shrink2(Vec2::new(24.0, 14.0));
    let (note_area, scale) = layout::split_left(inner, 120.0, 24.0);
    let big = theme.typography.heading(2.2);
    let dim = alpha(pal.text_dim, 0.5);
    match &reading {
        Some((name, cents, hz)) => {
            let in_tune = cents.abs() < 5.0;
            let color = if in_tune { green } else { pal.text };
            ui.text(
                note_area.center() - Vec2::new(0.0, 8.0),
                Align2::CENTER_CENTER,
                name,
                &big.color(color),
            );
            let small = theme.typography.scale().color(pal.text_dim);
            ui.text(
                note_area.center_bottom() - Vec2::new(0.0, 6.0),
                Align2::CENTER_CENTER,
                &format!("{hz:.1} Hz"),
                &small,
            );
        }
        None => {
            ui.text(
                note_area.center(),
                Align2::CENTER_CENTER,
                "—",
                &big.color(dim),
            );
        }
    }
    // The cents scale: ticks every 10 cents, the needle where the note is.
    let y = scale.center().y + 6.0;
    let x_of = |c: f32| scale.left() + scale.width() * (c + 50.0) / 100.0;
    let label = theme.typography.scale().color(pal.text_dim);
    {
        let mut painter = ui.painter();
        for i in 0..=10 {
            let c = -50.0 + i as f32 * 10.0;
            let len = if i % 5 == 0 { 16.0 } else { 8.0 };
            let col = if i == 5 {
                green
            } else {
                alpha(pal.text_dim, 0.7)
            };
            painter.line_segment(
                [Pos2::new(x_of(c), y - len), Pos2::new(x_of(c), y)],
                Stroke::new(1.5, col),
            );
        }
    }
    for (c, text) in [(-50.0, "-50"), (0.0, "0"), (50.0, "+50")] {
        ui.text(
            Pos2::new(x_of(c), y + 12.0),
            Align2::CENTER_CENTER,
            text,
            &label,
        );
    }
    if let Some((_, cents, _)) = reading {
        let x = x_of(cents.clamp(-50.0, 50.0));
        let col = if cents.abs() < 5.0 {
            green
        } else {
            mix(Accent::ORANGE, pal.text, 0.2)
        };
        let mut painter = ui.painter();
        painter.glow_line(Pos2::new(x, y - 26.0), Pos2::new(x, y + 2.0), 3.0, col, 1.0);
    }
}

fn input_module(ui: &mut Ui<'_>, v: &mut View, p: &ThymosParams, rect: Rect) {
    let body = Module::new("INPUT").show(ui, rect).body;
    let (left, rest) = layout::split_left(body, 120.0, 14.0);
    let (meter, gate) = layout::split_left(rest, 22.0, 18.0);

    let (channel, knob) = layout::split_top(left, 30.0, 6.0);
    ichos::vello::Segmented::new(&p.input_channel)
        .accent(AMP)
        .show(ui, channel);
    Knob::new(&p.input)
        .accent(AMP)
        .arc(true)
        .show_labelled(ui, knob);

    if ui.meter(v.input_meter.readings(), meter).clicked {
        v.input_meter.reset_clip();
    }

    let (switch_row, knobs) = layout::split_top(gate, 30.0, 6.0);
    Switch::new(&p.gate_on)
        .accent(AMP)
        .show(ui, switch_row.min + Vec2::new(0.0, 4.0));
    let open = f32::from_bits(v.monitor.gate.load(Ordering::Relaxed));
    let theme = ui.theme().clone();
    theme.skin.led(
        &mut ui.painter(),
        &LedLook {
            center: Pos2::new(switch_row.right() - 10.0, switch_row.center().y + 4.0),
            radius: 5.0,
            color: AMP,
            level: if p.gate_on.value() { open } else { 0.0 },
        },
        &theme.palette,
    );
    let cells = layout::columns(knobs, 2, 10.0);
    Knob::new(&p.gate_threshold)
        .label("THRESH")
        .accent(AMP)
        .arc(true)
        .show_labelled(ui, cells[0]);
    Knob::new(&p.gate_release)
        .label("RELEASE")
        .accent(AMP)
        .arc(true)
        .show_labelled(ui, cells[1]);
}

/// A 0–10 amp knob: eleven ticks for its scale.
fn amp_knob(ui: &mut Ui<'_>, param: &FloatParam, label: &str, cell: Rect) {
    Knob::new(param)
        .label(label)
        .accent(AMP)
        .ticks(11)
        .show_labelled(ui, cell);
}

fn amp_module(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let m = Module::new("AMP").show(ui, rect);
    // The voicing sits in the header, right of the title.
    let voicing = layout::split_right(m.header, 300.0, 0.0).1;
    let voicing = Rect::from_center_size(
        voicing.center() + Vec2::new(0.0, 4.0),
        Vec2::new(300.0, 30.0),
    );
    ichos::vello::Segmented::new(&p.voicing)
        .accent(AMP)
        .show(ui, voicing);

    // Gain | bass, mid, treble | presence, resonance, sag | master.
    let groups = layout::columns_weighted(m.body, &[1.0, 3.0, 3.0, 1.0], 22.0);
    amp_knob(ui, &p.gain, "GAIN", groups[0]);
    let tone = layout::columns(groups[1], 3, 6.0);
    amp_knob(ui, &p.bass, "BASS", tone[0]);
    amp_knob(ui, &p.mid, "MID", tone[1]);
    amp_knob(ui, &p.treble, "TREBLE", tone[2]);
    let power = layout::columns(groups[2], 3, 6.0);
    amp_knob(ui, &p.presence, "PRESENCE", power[0]);
    amp_knob(ui, &p.resonance, "RESO", power[1]);
    Knob::new(&p.sag)
        .label("SAG")
        .accent(AMP)
        .ticks(11)
        .show_labelled(ui, power[2]);
    amp_knob(ui, &p.master, "MASTER", groups[3]);

    // Engraved dividers between the groups.
    let ink = alpha(ui.theme().palette.text_dim, 0.25);
    let mut painter = ui.painter();
    for g in &groups[1..] {
        let x = g.left() - 11.0;
        painter.line_segment(
            [
                Pos2::new(x, g.top() + 16.0),
                Pos2::new(x, g.bottom() - 16.0),
            ],
            Stroke::new(1.0, ink),
        );
    }
}

fn cab_module(ui: &mut Ui<'_>, v: &mut View, p: &ThymosParams, rect: Rect) {
    let m = Module::new("CABINET").show(ui, rect);
    let on = layout::split_right(m.header, 110.0, 0.0).1;
    Switch::new(&p.cab_on)
        .label("ON")
        .accent(CAB)
        .show(ui, on.min + Vec2::new(0.0, 8.0));

    let (choices, knobs) = layout::split_top(m.body, 108.0, 8.0);
    let rows = layout::rows(choices, 2, 6.0);
    for (slot, param) in [&p.cab_a, &p.cab_b].into_iter().enumerate() {
        let row = rows[slot];
        let (name, rest) = layout::split_left(row, 18.0, 6.0);
        caption(
            ui,
            name.left_center() + Vec2::new(0.0, -10.0),
            Align2::LEFT_CENTER,
            if slot == 0 { "A" } else { "B" },
        );
        let seg = Rect::from_min_size(rest.min, Vec2::new(rest.width(), 26.0));
        ichos::vello::Segmented::new(param)
            .accent(CAB)
            .show(ui, seg);
        if param.value() == Cabinet::User {
            if v.dialogs[slot].current_directory().is_none()
                && let Some(folder) = v.cab.path(slot).as_deref().and_then(|p| p.parent())
            {
                v.dialogs[slot].set_directory(folder);
            }
            let status = v.cab.status(slot);
            let file = Rect::from_min_max(
                Pos2::new(rest.left(), seg.bottom() + 4.0),
                Pos2::new(rest.right(), row.bottom()),
            );
            let (dialogs, cab) = (&mut v.dialogs, &v.cab);
            ui.egui_in(("ir", slot), file, |ui| {
                if let Some(path) = file_slot(ui, &mut dialogs[slot], &status, "Load an IR…") {
                    cab.request(slot, path);
                }
            });
        }
    }
    let cells = layout::columns(knobs, 3, 8.0);
    Knob::new(&p.cab_blend)
        .label("A / B")
        .accent(CAB)
        .bipolar()
        .arc(true)
        .show_labelled(ui, cells[0]);
    Knob::new(&p.low_cut)
        .label("LOW CUT")
        .accent(CAB)
        .arc(true)
        .show_labelled(ui, cells[1]);
    Knob::new(&p.high_cut)
        .label("HIGH CUT")
        .accent(CAB)
        .arc(true)
        .show_labelled(ui, cells[2]);
}

fn delay_module(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let m = Module::new("DELAY").show(ui, rect);
    let on = layout::split_right(m.header, 110.0, 0.0).1;
    Switch::new(&p.delay_on)
        .label("ON")
        .accent(FX)
        .show(ui, on.min + Vec2::new(0.0, 8.0));

    let (switches, knobs) = layout::split_top(m.body, 28.0, 6.0);
    let s = layout::columns(switches, 2, 8.0);
    Switch::new(&p.delay_ping_pong)
        .accent(FX)
        .show(ui, s[0].min);
    Switch::new(&p.delay_sync).accent(FX).show(ui, s[1].min);
    let rows = layout::rows(knobs, 2, 4.0);
    let top = layout::columns(rows[0], 2, 8.0);
    let bottom = layout::columns(rows[1], 2, 8.0);
    // Synced: a note length at the host's tempo; free: milliseconds.
    let time = if p.delay_sync.value() {
        Knob::new(&p.delay_note).label("NOTE")
    } else {
        Knob::new(&p.delay_time).label("TIME")
    };
    time.accent(FX).arc(true).show_labelled(ui, top[0]);
    Knob::new(&p.delay_feedback)
        .label("FEEDBACK")
        .accent(FX)
        .arc(true)
        .show_labelled(ui, top[1]);
    Knob::new(&p.delay_tone)
        .label("TONE")
        .accent(FX)
        .arc(true)
        .show_labelled(ui, bottom[0]);
    Knob::new(&p.delay_mix)
        .label("MIX")
        .accent(FX)
        .arc(true)
        .show_labelled(ui, bottom[1]);
}

fn reverb_module(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let m = Module::new("REVERB").show(ui, rect);
    let on = layout::split_right(m.header, 90.0, 0.0).1;
    Switch::new(&p.reverb_on)
        .label("ON")
        .accent(FX)
        .show(ui, on.min + Vec2::new(0.0, 8.0));
    let (decay, rest) = layout::split_top(m.body, m.body.height() * 0.55, 4.0);
    Knob::new(&p.reverb_decay)
        .label("DECAY")
        .accent(FX)
        .arc(true)
        .show_labelled(ui, decay);
    let cells = layout::columns(rest, 2, 8.0);
    Knob::new(&p.reverb_damping)
        .label("DAMPING")
        .accent(FX)
        .arc(true)
        .small()
        .show_labelled(ui, cells[0]);
    Knob::new(&p.reverb_mix)
        .label("MIX")
        .accent(FX)
        .arc(true)
        .small()
        .show_labelled(ui, cells[1]);
}

fn output_module(ui: &mut Ui<'_>, v: &mut View, p: &ThymosParams, rect: Rect) {
    let m = Module::new("OUTPUT").show(ui, rect);
    let (knob, meter) = layout::split_bottom(m.body, m.body.height() * 0.58, 10.0);
    Knob::new(&p.output)
        .label("LEVEL")
        .accent(AMP)
        .arc(true)
        .show_labelled(ui, knob);
    let meter = Rect::from_center_size(meter.center(), Vec2::new(44.0, meter.height()));
    if ui.meter(v.output_meter.readings(), meter).clicked {
        v.output_meter.reset_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the editor without a window, to `target/thymos-editor.png`,
    /// tuner open (egui's preset bar, undo and file pickers aren't drawn).
    #[test]
    #[ignore = "renders on the GPU; run by hand to look at the editor"]
    fn editor_snapshot() {
        let mut plugin = crate::Thymos::default();
        let params = plugin.params.clone();
        let monitor = plugin.monitor.clone();
        let cab = plugin.cab_shared();
        let dialog = |title| FileDialog::new(title).filter("Audio", &["wav", "flac"]);
        let mut view = View {
            state: Arc::new(SavedIrs(cab.clone())),
            params,
            monitor,
            cab,
            presets: PresetBar::new(PresetLibrary::new(
                &<crate::Thymos as Plugin>::INFO,
                <crate::Thymos as Plugin>::factory_presets(),
            )),
            dialogs: [dialog("A"), dialog("B")],
            input_meter: MeterBallistics::new(1),
            output_meter: MeterBallistics::new(2),
            tuner_slot: Arc::new(Mutex::new(plugin.tuner_reader.take())),
            tuner_tap: None,
            tuner: None,
            tuner_open: true,
            pitch: Some(110.6),
            pitch_hold: 1000,
            last_frame: Instant::now(),
        };
        let shot = ichos::vello::offscreen::render(SIZE, 2.0, Theme::skeuomorphic(), |ui| {
            draw(ui, &mut view)
        });
        if let Some(shot) = shot {
            let path =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/thymos-editor.png");
            shot.save_png(&path).unwrap();
        }
    }
}
