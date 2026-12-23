//! The editor: Ichos's Vello widgets on the chroma-metallic skin, each section
//! glowing in its own colour.
//!
//! Knobs, switches and segmented controls bind straight to the parameters,
//! so drags reach the host as automation gestures and right-click offers
//! MIDI learn. The preset bar, undo and the IR file pickers are egui,
//! drawn over the panel. If the GPU can't be used, the crug editor in
//! `editor_egui` opens instead.

use crate::Monitor;
use crate::dsp::cab::{CabShared, SavedIrs};
use crate::dsp::tuner::detector;
use crate::params::{Cabinet, ThymosParams};
use ichos::dsp::PitchDetector;
use ichos::dsp::monitor::{MeterBallistics, TapReader};
use ichos::gui::{FileDialog, PresetBar, file_slot, undo_buttons};
use ichos::prelude::*;
use ichos::vello::paint::{alpha, mix};
use ichos::vello::skin::{ButtonLook, ButtonShape, DisplayLook, Interaction, LedLook, SurfaceKind};
use ichos::vello::{
    Align2, Chassis, Color32, Icon, Knob, KnobStyle, LevelMeter, Module, Pos2, Rect, Segmented,
    Stroke, Switch, Theme, Ui, Vec2, VelloEditor, caption, layout, paint_icon,
    paint_surface_tinted,
};
use ichos::{PluginState, PresetLibrary};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Instant;

const SIZE: (u32, u32) = (1200, 720);
/// The smallest the panel scales to, as a fraction of [`SIZE`].
const MIN_SCALE: f32 = 0.75;

const INPUT: Color32 = Color32::from_rgb(53, 224, 138);
const AMP: Color32 = Color32::from_rgb(255, 138, 31);
const CAB: Color32 = Color32::from_rgb(176, 92, 255);
const DELAY: Color32 = Color32::from_rgb(46, 139, 255);
const REVERB: Color32 = Color32::from_rgb(255, 63, 180);
const OUTPUT: Color32 = AMP;
const LCD: Color32 = Color32::from_rgb(60, 255, 120);
/// The voicings' own colours: clean, crunch, lead.
const VOICINGS: [Color32; 3] = [
    Color32::from_rgb(40, 170, 255),
    Color32::from_rgb(200, 180, 40),
    Color32::from_rgb(255, 70, 50),
];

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
        // resizable, the whole panel scaling to fit, down to 75%
        .with_scaling(MIN_SCALE)
        .with_theme(Theme::chroma_metallic())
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
    let (bar, rest) = layout::split_top(inside, 58.0, 12.0);
    top_bar(ui, v, &p, bar);
    let rows = layout::rows_weighted(rest, &[1.0, 1.1], 14.0);
    let top = layout::columns_weighted(rows[0], &[700.0, 1200.0], 14.0);
    input_module(ui, v, &p, top[0]);
    amp_module(ui, &p, top[1]);
    let bottom = layout::columns_weighted(rows[1], &[660.0, 540.0, 375.0, 280.0], 14.0);
    cab_module(ui, v, &p, bottom[0]);
    delay_module(ui, &p, bottom[1]);
    reverb_module(ui, &p, bottom[2]);
    output_module(ui, v, &p, bottom[3]);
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
    // Always drain, so the tap doesn't fill up; detect only while on.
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
    } else {
        v.pitch = None;
    }
}

// ---- small parts ---------------------------------------------------------------

/// Sets a parameter as one gesture, as a click does.
fn set(ui: &Ui<'_>, param: &dyn Param, normalized: f32) {
    let host = ui.host();
    host.begin_edit(param);
    host.set_param(param, normalized);
    host.end_edit(param);
}

/// An ON switch at the right of a module's header.
fn header_switch(ui: &mut Ui<'_>, param: &BoolParam, accent: Color32, header: Rect) {
    let at = Pos2::new(header.right() - 104.0, header.center().y - 6.0);
    Switch::new(param)
        .label("ON")
        .accent(accent)
        .tooltip("Turns this module on or off")
        .show(ui, at);
}

/// A knob with a glowing value arc.
fn knob<'a>(param: &'a FloatParam, label: &str, accent: Color32) -> Knob<'a> {
    Knob::new(param).label(label).accent(accent).arc(true)
}

/// A meter of LED ladders, `bar` wide per channel, centred in `rect`.
fn ladder(ui: &mut Ui<'_>, meter: &mut MeterBallistics, rect: Rect, bar: f32) {
    let n = meter.readings().len() as f32;
    let width = n * bar + (n - 1.0) * 6.0;
    let rect = Rect::from_center_size(rect.center(), Vec2::new(width, rect.height()));
    let ladder = LevelMeter {
        segments: Some(36),
        gap: 6.0,
        ..LevelMeter::default()
    };
    if ladder.show(ui, meter.readings(), rect).clicked {
        meter.reset_clip();
    }
}

// ---- the header ----------------------------------------------------------------

fn top_bar(ui: &mut Ui<'_>, v: &mut View, p: &Arc<ThymosParams>, bar: Rect) {
    let theme = ui.theme().clone();
    // the name, in lit orange over a dark drop
    let title = theme.typography.heading(1.75).weight(850.0);
    let at = Pos2::new(bar.left() + 4.0, bar.top() + 22.0);
    ui.text(
        at + Vec2::new(0.0, 2.0),
        Align2::LEFT_CENTER,
        "THYMOS",
        &title.color(Color32::from_black_alpha(200)),
    );
    let name = ui.text(
        at,
        Align2::LEFT_CENTER,
        "THYMOS",
        &title.color(Color32::from_rgb(255, 150, 40)),
    );
    ui.text(
        Pos2::new(name.left() + 1.0, name.bottom() + 9.0),
        Align2::LEFT_CENTER,
        "GUITAR AMPLIFIER & EFFECTS",
        &theme.typography.scale().color(theme.palette.text_dim),
    );

    // From the right: the tuner's button, its display, then presets and undo.
    let (rest, button) = layout::split_right(bar, 140.0, 16.0);
    let (rest, lcd) = layout::split_right(rest, 300.0, 24.0);
    tuner_button(
        ui,
        v,
        Rect::from_center_size(button.center(), Vec2::new(140.0, 40.0)),
    );
    tuner(
        ui,
        v.pitch,
        v.tuner_open,
        Rect::from_center_size(lcd.center(), Vec2::new(300.0, 56.0)),
    );

    let row = Rect::from_min_max(
        Pos2::new(name.right() + 28.0, bar.center().y - 13.0),
        Pos2::new(rest.right(), bar.center().y + 13.0),
    );
    let (presets, undo) = layout::split_right(row, 140.0, 16.0);
    let View {
        presets: bar_presets,
        state,
        ..
    } = v;
    ui.egui_in("presets", presets, |ui| {
        bar_presets.show(ui, &**p, Some(&**state))
    });
    ui.egui_in("undo", undo, |ui| {
        ui.horizontal(|ui| undo_buttons(ui, &**p));
    });
}

fn tuner_button(ui: &mut Ui<'_>, v: &mut View, rect: Rect) {
    if ui.pressed_in(rect) {
        v.tuner_open = !v.tuner_open;
    }
    let theme = ui.theme().clone();
    let look = ButtonLook {
        rect,
        shape: ButtonShape::Pill,
        on: false,
        accent: INPUT,
        state: Interaction {
            hovered: ui.hovers(rect),
            ..Interaction::idle()
        },
    };
    let ink = theme.skin.button(&mut ui.painter(), &look, &theme.palette);
    let icon = Rect::from_center_size(rect.left_center() + Vec2::new(24.0, 0.0), Vec2::splat(18.0));
    paint_icon(&mut ui.painter(), Icon::Waveform, icon, INPUT);
    ui.text(
        rect.left_center() + Vec2::new(42.0, 0.0),
        Align2::LEFT_CENTER,
        "TUNER",
        &theme.typography.label().size(13.0).color(ink),
    );
    theme.skin.led(
        &mut ui.painter(),
        &LedLook {
            center: rect.right_center() - Vec2::new(20.0, 0.0),
            radius: 5.0,
            color: AMP,
            level: if v.tuner_open { 1.0 } else { 0.0 },
        },
        &theme.palette,
    );
}

/// The tuner's LCD: the note in green segments and a ladder of cents.
fn tuner(ui: &mut Ui<'_>, pitch: Option<f32>, on: bool, rect: Rect) {
    let theme = ui.theme().clone();
    theme.skin.display(
        &mut ui.painter(),
        &DisplayLook {
            rect,
            radius: 8.0,
            tint: LCD,
            lit: on,
            state: Interaction::idle(),
        },
        &theme.palette,
    );
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let reading = pitch.map(|hz| {
        let midi = 69.0 + 12.0 * (hz / 440.0).log2();
        let note = midi.round();
        let name = NAMES[(note as i32).rem_euclid(12) as usize];
        let octave = (note as i32).div_euclid(12) - 1;
        (format!("{name}{octave}"), (midi - note) * 100.0)
    });
    let (note_area, scale) = layout::split_left(rect.shrink2(Vec2::new(12.0, 6.0)), 70.0, 12.0);
    let big = theme.typography.heading(1.6).weight(700.0);
    let dim = alpha(LCD, 0.12);
    let text = reading.as_ref().map_or("--", |(n, _)| n.as_str());
    let lit = if reading.is_some() {
        LCD
    } else {
        alpha(LCD, if on { 0.35 } else { 0.15 })
    };
    ui.text(
        note_area.center(),
        Align2::CENTER_CENTER,
        "88",
        &big.color(dim),
    );
    {
        let mut painter = ui.painter();
        if reading.is_some() {
            painter.soft_rect(
                Rect::from_center_size(note_area.center(), Vec2::new(50.0, 26.0)),
                6.0,
                alpha(LCD, 0.12),
                10.0,
            );
        }
        // the separator between note and ladder
        let x = scale.left() - 6.0;
        painter.line_segment(
            [
                Pos2::new(x, rect.top() + 6.0),
                Pos2::new(x, rect.bottom() - 6.0),
            ],
            Stroke::new(1.0, alpha(LCD, 0.15)),
        );
    }
    ui.text(
        note_area.center(),
        Align2::CENTER_CENTER,
        text,
        &big.color(lit),
    );

    // the ladder: a bar per 2.5 cents, the one nearest the note lit
    let n = 41;
    let base = scale.bottom() - 6.0;
    let step = scale.width() / (n - 1) as f32;
    let needle = reading.map(|(_, c)| ((c.clamp(-50.0, 50.0) + 50.0) / 2.5).round() as i32);
    let small = theme.typography.scale().size(10.0);
    let mut painter = ui.painter();
    for i in 0..n {
        let x = scale.left() + i as f32 * step;
        let major = i % 10 == 0;
        let centre = i == 20;
        let h = if centre {
            26.0
        } else if major {
            20.0
        } else {
            13.0
        };
        let hit = needle == Some(i);
        let col = if hit {
            if centre { LCD } else { AMP }
        } else if centre {
            alpha(LCD, if on { 0.8 } else { 0.35 })
        } else {
            alpha(LCD, if on { 0.3 } else { 0.15 })
        };
        let w = if hit { 3.0 } else { 1.6 };
        if hit {
            painter.glow_line(
                Pos2::new(x, base - h - 4.0),
                Pos2::new(x, base),
                w,
                col,
                1.0,
            );
        } else {
            painter.line_segment(
                [Pos2::new(x, base - h), Pos2::new(x, base)],
                Stroke::new(w, col),
            );
        }
    }
    let top = scale.top() + 6.0;
    ui.text(
        Pos2::new(scale.left(), top),
        Align2::CENTER_CENTER,
        "−",
        &small.color(AMP),
    );
    ui.text(
        Pos2::new(scale.center().x, top),
        Align2::CENTER_CENTER,
        "0",
        &small.color(LCD),
    );
    ui.text(
        Pos2::new(scale.right(), top),
        Align2::CENTER_CENTER,
        "+",
        &small.color(AMP),
    );
}

// ---- the modules ---------------------------------------------------------------

fn input_module(ui: &mut Ui<'_>, v: &mut View, p: &ThymosParams, rect: Rect) {
    let body = Module::new("INPUT").tint(INPUT).show(ui, rect).body;
    let (controls, knobs) = layout::split_top(body, 30.0, 10.0);

    // channel, gate switch, and the gate's lamp
    let channel = Rect::from_min_size(controls.min, Vec2::new(190.0, 30.0));
    Segmented::new(&p.input_channel)
        .accent(INPUT)
        .tooltip("Which input channel the guitar comes in on")
        .show(ui, channel);
    Switch::new(&p.gate_on)
        .label("GATE")
        .accent(INPUT)
        .tooltip("A noise gate: silences hiss and hum when you're not playing")
        .show(ui, Pos2::new(channel.right() + 28.0, controls.top() + 4.0));
    let open = f32::from_bits(v.monitor.gate.load(Ordering::Relaxed));
    let lamp = Pos2::new(controls.right() - 12.0, controls.center().y);
    let theme = ui.theme().clone();
    theme.skin.led(
        &mut ui.painter(),
        &LedLook {
            center: lamp,
            radius: 5.0,
            color: AMP,
            level: if p.gate_on.value() { open } else { 0.0 },
        },
        &theme.palette,
    );
    ui.text(
        lamp - Vec2::new(14.0, 0.0),
        Align2::RIGHT_CENTER,
        "OPEN",
        &theme.typography.label().color(AMP),
    );

    let cols = layout::columns_weighted(knobs, &[1.1, 0.3, 1.0, 1.0], 8.0);
    knob(&p.input, "INPUT", INPUT).tooltip("How hot the guitar hits the amp").show_labelled(ui, cols[0]);
    let meter = Rect::from_min_max(
        Pos2::new(cols[1].left(), cols[1].top() + 4.0),
        Pos2::new(cols[1].right(), cols[1].bottom() - 6.0),
    );
    ladder(ui, &mut v.input_meter, meter, 14.0);
    let gate = |r: Rect| Rect::from_min_max(Pos2::new(r.left(), r.top() + 18.0), r.max);
    knob(&p.gate_threshold, "THRESH", INPUT).tooltip("The noise gate closes below this level, silencing hiss between notes").show_labelled(ui, gate(cols[2]));
    knob(&p.gate_release, "RELEASE", INPUT).tooltip("How quickly the noise gate closes once you stop playing").show_labelled(ui, gate(cols[3]));
}

/// A 0–10 amp knob: copper cap, eleven ticks.
fn amp_knob(ui: &mut Ui<'_>, param: &FloatParam, label: &str, tip: &str, cell: Rect) {
    Knob::new(param)
        .label(label)
        .tooltip(tip)
        .accent(AMP)
        .style(KnobStyle::Brass)
        .ticks(11)
        .show_labelled(ui, cell);
}

fn amp_module(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let m = Module::new("AMP").tint(AMP).show(ui, rect);
    let voicing = Rect::from_min_size(
        Pos2::new(m.header.right() - 470.0, m.header.center().y - 15.0),
        Vec2::new(470.0, 30.0),
    );
    voicing_switch(ui, p, voicing);

    // the valve window, the knob row, and a darker kick plate
    let window = Rect::from_min_max(
        Pos2::new(m.rect.left(), m.header.bottom() + 6.0),
        Pos2::new(m.rect.right(), m.header.bottom() + 62.0),
    );
    valves(ui, window);
    let plate = Rect::from_min_max(
        Pos2::new(m.rect.left() + 2.0, m.rect.bottom() - 46.0),
        Pos2::new(m.rect.right() - 2.0, m.rect.bottom() - 20.0),
    );
    {
        let mut painter = ui.painter();
        painter.rect_filled(plate, 0.0, alpha(Color32::BLACK, 0.22));
        painter.line_segment(
            [plate.left_top(), plate.right_top()],
            Stroke::new(1.5, alpha(Color32::BLACK, 0.5)),
        );
        painter.line_segment(
            [
                plate.left_top() + Vec2::new(0.0, 1.5),
                plate.right_top() + Vec2::new(0.0, 1.5),
            ],
            Stroke::new(1.0, alpha(AMP, 0.35)),
        );
    }
    let knobs = Rect::from_min_max(
        Pos2::new(m.body.left(), window.bottom() + 14.0),
        Pos2::new(m.body.right(), plate.top() - 6.0),
    );

    // Gain | bass, mid, treble | presence, reso, sag | master.
    let groups = layout::columns_weighted(knobs, &[1.0, 3.0, 3.0, 1.0], 22.0);
    amp_knob(ui, &p.gain, "GAIN", "How hard the preamp is driven: from clean to heavy distortion", groups[0]);
    let tone = layout::columns(groups[1], 3, 6.0);
    amp_knob(ui, &p.bass, "BASS", "Low end", tone[0]);
    amp_knob(ui, &p.mid, "MID", "Midrange: turn it down to scoop, up to push through a mix", tone[1]);
    amp_knob(ui, &p.treble, "TREBLE", "High end", tone[2]);
    let power = layout::columns(groups[2], 3, 6.0);
    amp_knob(ui, &p.presence, "PRESENCE", "The power amp's top end: bite and air above the treble", power[0]);
    amp_knob(ui, &p.resonance, "RESO", "The power amp's low end: the thump of the speaker cabinet", power[1]);
    amp_knob(ui, &p.sag, "SAG", "How much the power supply droops when you hit hard: a softer, more compressed feel", power[2]);
    amp_knob(ui, &p.master, "MASTER", "The amp's overall volume, and power amp drive", groups[3]);

    let mut painter = ui.painter();
    for g in &groups[1..] {
        let x = g.left() - 11.0;
        for (dx, c) in [(0.0, alpha(Color32::BLACK, 0.45)), (1.0, alpha(AMP, 0.25))] {
            painter.line_segment(
                [
                    Pos2::new(x + dx, g.top() + 8.0),
                    Pos2::new(x + dx, g.bottom() - 8.0),
                ],
                Stroke::new(1.0, c),
            );
        }
    }
}

/// Clean, crunch and lead, each lit in its own colour.
fn voicing_switch(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let theme = ui.theme().clone();
    let current = p.voicing.value() as usize;
    let cells = layout::columns(rect, 3, 0.0);
    ui.tooltip(
        rect,
        "The preamp's voicing. Clean: one gentle stage. Crunch: two, classic rock. Lead: three, high gain with a tight low end",
    );
    for (i, cell) in cells.iter().enumerate() {
        if ui.pressed_in(*cell) && i != current {
            set(ui, &p.voicing, i as f32 / 2.0);
        }
    }
    let mut painter = ui.painter();
    painter.rect_filled(rect.expand(2.0), 17.0, Color32::from_rgb(10, 11, 13));
    for (i, cell) in cells.iter().enumerate() {
        let c = VOICINGS[i];
        let on = i == current;
        let r = cell.shrink(1.5);
        let radius = 14.0;
        painter.rrect_gradient(
            r,
            radius,
            mix(c, Color32::BLACK, if on { 0.35 } else { 0.72 }),
            mix(c, Color32::BLACK, if on { 0.55 } else { 0.82 }),
        );
        if on {
            painter.rect_stroke(
                r.expand(1.0),
                radius + 1.0,
                Stroke::new(5.0, alpha(c, 0.25)),
            );
            painter.rect_stroke(r, radius, Stroke::new(1.8, mix(c, Color32::WHITE, 0.2)));
        } else {
            painter.rect_stroke(r, radius, Stroke::new(1.0, alpha(c, 0.35)));
        }
    }
    for (i, cell) in cells.iter().enumerate() {
        let on = i == current;
        let ink = if on {
            Color32::WHITE
        } else {
            mix(VOICINGS[i], theme.palette.text, 0.55)
        };
        let name = ["Clean", "Crunch", "Lead"][i];
        ui.text_in(
            *cell,
            Align2::CENTER_CENTER,
            name,
            &theme.typography.label().size(14.0).color(ink),
        );
    }
}

/// The valve window: a dark grille with six glowing output valves.
fn valves(ui: &mut Ui<'_>, band: Rect) {
    let mut painter = ui.painter();
    let slope = 46.0;
    let (l, r, t, b) = (
        band.left() + 170.0,
        band.right() - 170.0,
        band.top(),
        band.bottom(),
    );
    let outer = [
        Pos2::new(l, t),
        Pos2::new(r, t),
        Pos2::new(r - slope, b),
        Pos2::new(l + slope, b),
    ];
    // the bezel, a little larger, then the dark window
    let grow = 5.0;
    let bezel = [
        Pos2::new(l - grow * 1.6, t - grow),
        Pos2::new(r + grow * 1.6, t - grow),
        Pos2::new(r - slope + grow * 0.6, b + grow),
        Pos2::new(l + slope - grow * 0.6, b + grow),
    ];
    painter.polygon(&bezel, Color32::from_rgb(40, 24, 12));
    painter.closed_line(&bezel, Stroke::new(1.5, alpha(AMP, 0.45)));
    painter.polygon(&outer, Color32::from_rgb(10, 9, 9));
    // hex-perforated grille
    let mut y = t + 4.0;
    let mut row = 0;
    while y < b - 2.0 {
        let frac = (y - t) / (b - t);
        let (x0, x1) = (l + slope * frac + 4.0, r - slope * frac - 4.0);
        let mut x = x0 + if row % 2 == 0 { 0.0 } else { 3.5 };
        while x < x1 {
            painter.circle_filled(Pos2::new(x, y), 1.6, Color32::from_rgb(34, 30, 28));
            x += 7.0;
        }
        y += 6.0;
        row += 1;
    }
    // six valves glowing through
    let n = 6;
    for i in 0..n {
        let x = l + slope + (r - l - 2.0 * slope) * (i as f32 + 0.5) / n as f32;
        let c = Pos2::new(x, (t + b) / 2.0 + 2.0);
        painter.soft_circle(c, 18.0, alpha(AMP, 0.28), 16.0);
        painter.soft_circle(
            c + Vec2::new(0.0, 4.0),
            7.0,
            alpha(Color32::from_rgb(255, 190, 90), 0.55),
            6.0,
        );
        // the glass and its plate
        let glass = Rect::from_center_size(c, Vec2::new(22.0, 40.0));
        painter.rect_stroke(
            glass,
            10.0,
            Stroke::new(1.2, alpha(Color32::from_rgb(255, 210, 160), 0.18)),
        );
        painter.rect_filled(
            Rect::from_center_size(c + Vec2::new(0.0, 2.0), Vec2::new(10.0, 14.0)),
            2.0,
            alpha(Color32::from_rgb(60, 40, 30), 0.7),
        );
        painter.line_round(
            [c + Vec2::new(-3.0, 6.0), c + Vec2::new(3.0, 6.0)],
            Stroke::new(1.6, Color32::from_rgb(255, 200, 110)),
        );
    }
    // the window's shadowed upper edge
    painter.line_segment(
        [outer[0], outer[1]],
        Stroke::new(3.0, alpha(Color32::BLACK, 0.6)),
    );
}

fn cab_module(ui: &mut Ui<'_>, v: &mut View, p: &ThymosParams, rect: Rect) {
    let m = Module::new("CABINET").tint(CAB).show(ui, rect);
    header_switch(ui, &p.cab_on, CAB, m.header);

    // a darker band across the module for the two cabinets
    let (choices, knobs) = layout::split_top(m.body, 150.0, 10.0);
    let band = Rect::from_min_max(
        Pos2::new(m.rect.left() + 2.0, choices.top() - 4.0),
        Pos2::new(m.rect.right() - 2.0, choices.bottom() + 4.0),
    );
    paint_surface_tinted(ui, band, 0.0, SurfaceKind::Well, Some(CAB));
    let rows = layout::rows(choices, 2, 8.0);
    for (slot, param) in [&p.cab_a, &p.cab_b].into_iter().enumerate() {
        let row = rows[slot];
        let (name, rest) = layout::split_left(row, 22.0, 8.0);
        caption(
            ui,
            name.left_top() + Vec2::new(2.0, 15.0),
            Align2::LEFT_CENTER,
            if slot == 0 { "A" } else { "B" },
        );
        let seg = Rect::from_min_size(rest.min, Vec2::new(rest.width(), 30.0));
        Segmented::new(param)
            .accent(CAB)
            .tooltip("The speaker cabinet. User plays an impulse response loaded from a file")
            .show(ui, seg);
        // a slot for the IR file under each choice
        let well = Rect::from_min_size(
            Pos2::new(name.left(), seg.bottom() + 8.0),
            Vec2::new(26.0, 26.0),
        );
        paint_surface_tinted(ui, well, 4.0, SurfaceKind::Well, None);
        if v.dialogs[slot].current_directory().is_none()
            && let Some(folder) = v.cab.path(slot).as_deref().and_then(|p| p.parent())
        {
            v.dialogs[slot].set_directory(folder);
        }
        let status = v.cab.status(slot);
        let file = Rect::from_min_max(
            Pos2::new(rest.left(), seg.bottom() + 9.0),
            Pos2::new(rest.right(), seg.bottom() + 33.0),
        );
        let dialogs = &mut v.dialogs;
        let picked = ui.egui_in(("ir", slot), file, |ui| {
            file_slot(ui, &mut dialogs[slot], &status, "Load an IR…")
        });
        if let Some(path) = picked {
            v.cab.request(slot, path);
            // choosing a file means you want to hear it
            if param.value() != Cabinet::User {
                set(ui, param, 1.0);
            }
        }
    }
    let cells = layout::columns(knobs, 3, 8.0);
    knob(&p.cab_blend, "A / B", CAB)
        .tooltip("The mix between cabinets A and B")
        .bipolar()
        .show_labelled(ui, cells[0]);
    knob(&p.low_cut, "LOW CUT", CAB).tooltip("Cuts the low end below this frequency").show_labelled(ui, cells[1]);
    knob(&p.high_cut, "HIGH CUT", CAB).tooltip("Cuts the fizz above this frequency").show_labelled(ui, cells[2]);
}

fn delay_module(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let m = Module::new("DELAY").tint(DELAY).show(ui, rect);
    header_switch(ui, &p.delay_on, DELAY, m.header);

    let (switches, knobs) = layout::split_top(m.body, 28.0, 4.0);
    let s = layout::columns(switches, 2, 8.0);
    Switch::new(&p.delay_ping_pong)
        .accent(DELAY)
        .tooltip("Echoes bounce between left and right")
        .show(ui, s[0].min);
    Switch::new(&p.delay_sync)
        .accent(DELAY)
        .tooltip("Times the echoes to the song's tempo, in note lengths")
        .show(ui, s[1].min);
    let rows = layout::rows(knobs, 2, 4.0);
    let top = layout::columns(rows[0], 2, 8.0);
    let bottom = layout::columns(rows[1], 2, 8.0);
    // Synced: a note length at the host's tempo; free: milliseconds.
    let time = if p.delay_sync.value() {
        Knob::new(&p.delay_note).label("NOTE")
    } else {
        Knob::new(&p.delay_time).label("TIME")
    };
    time.accent(DELAY)
        .tooltip("The time between echoes")
        .arc(true)
        .ticks(11)
        .show_labelled(ui, top[0]);
    knob(&p.delay_feedback, "FEEDBACK", DELAY)
        .tooltip("How many times the echo repeats")
        .ticks(11)
        .show_labelled(ui, top[1]);
    knob(&p.delay_tone, "TONE", DELAY)
        .tooltip("Darker or brighter repeats")
        .ticks(11)
        .show_labelled(ui, bottom[0]);
    knob(&p.delay_mix, "MIX", DELAY)
        .tooltip("How loud the echoes are")
        .ticks(11)
        .show_labelled(ui, bottom[1]);
}

fn reverb_module(ui: &mut Ui<'_>, p: &ThymosParams, rect: Rect) {
    let m = Module::new("REVERB").tint(REVERB).show(ui, rect);
    header_switch(ui, &p.reverb_on, REVERB, m.header);
    let (decay, rest) = layout::split_top(m.body, m.body.height() * 0.6, 4.0);
    knob(&p.reverb_decay, "DECAY", REVERB).tooltip("How long the reverb rings on").show_labelled(ui, decay);
    let cells = layout::columns(rest, 2, 8.0);
    knob(&p.reverb_damping, "DAMPING", REVERB)
        .tooltip("How quickly the reverb's top end fades")
        .small()
        .show_labelled(ui, cells[0]);
    knob(&p.reverb_mix, "MIX", REVERB)
        .tooltip("How much reverb you hear")
        .small()
        .show_labelled(ui, cells[1]);
}

fn output_module(ui: &mut Ui<'_>, v: &mut View, p: &ThymosParams, rect: Rect) {
    let m = Module::new("OUTPUT").tint(OUTPUT).show(ui, rect);
    let (knob_cell, meter) = layout::split_top(m.body, m.body.height() * 0.42, 10.0);
    knob(&p.output, "LEVEL", OUTPUT).tooltip("Output level").show_labelled(ui, knob_cell);
    let meter = Rect::from_min_max(meter.min, meter.max - Vec2::new(0.0, 6.0));
    ladder(ui, &mut v.output_meter, meter, 16.0);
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
            pitch: Some(82.9),
            pitch_hold: 1000,
            last_frame: Instant::now(),
        };
        let shot = ichos::vello::offscreen::render(SIZE, 2.0, Theme::chroma_metallic(), |ui| {
            draw(ui, &mut view)
        });
        if let Some(shot) = shot {
            let path =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/thymos-editor.png");
            shot.save_png(&path).unwrap();
        }
    }
}
