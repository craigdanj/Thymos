//! Every control, in signal order: input, gate, amp, cabinet, delay,
//! reverb, output.
//!
//! Parameter ids are saved in hosts' projects and presets: never rename one
//! once the plugin is released.

use ichos::prelude::*;

/// Which input channel carries the guitar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputChannel {
    /// The left (first) channel: an audio interface's input 1, or a mono
    /// track, which hosts feed to both channels.
    Left,
    /// The right (second) channel: an audio interface's input 2.
    Right,
    /// Both channels averaged.
    Both,
}

impl ParamEnum for InputChannel {
    const NAMES: &'static [&'static str] = &["L", "R", "L+R"];
    fn from_index(index: usize) -> Self {
        [Self::Left, Self::Right, Self::Both][index.min(2)]
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// The amp's character: how many gain stages, and how they're voiced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Voicing {
    /// One gentle stage: clean until pushed hard.
    Clean,
    /// Two stages: classic rock crunch.
    Crunch,
    /// Three stages with a tightened low end: high gain.
    Lead,
}

impl ParamEnum for Voicing {
    const NAMES: &'static [&'static str] = &["Clean", "Crunch", "Lead"];
    fn from_index(index: usize) -> Self {
        [Self::Clean, Self::Crunch, Self::Lead][index.min(2)]
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// A speaker cabinet: one of the built-in ones or an impulse response file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cabinet {
    /// Four 12" speakers in a closed back: big, tight low end.
    FourTwelve,
    /// Two 12" speakers in an open back: airy and less boomy.
    TwoTwelve,
    /// One 12" combo: focused and mid-forward.
    OneTwelve,
    /// An impulse response loaded from a file.
    User,
}

impl Cabinet {
    pub const BUILT_IN: [Cabinet; 3] = [Self::FourTwelve, Self::TwoTwelve, Self::OneTwelve];
}

impl ParamEnum for Cabinet {
    const NAMES: &'static [&'static str] = &["4x12", "2x12", "1x12", "User IR"];
    fn from_index(index: usize) -> Self {
        [Self::FourTwelve, Self::TwoTwelve, Self::OneTwelve, Self::User][index.min(3)]
    }
    fn index(self) -> usize {
        self as usize
    }
}

/// The delay time: free, in milliseconds, or a note length at the host's tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Division {
    Free,
    Quarter,
    DottedEighth,
    Eighth,
    EighthTriplet,
    Sixteenth,
}

impl Division {
    /// Length in beats (quarter notes); `None` for free time.
    pub fn beats(self) -> Option<f64> {
        match self {
            Self::Free => None,
            Self::Quarter => Some(1.0),
            Self::DottedEighth => Some(0.75),
            Self::Eighth => Some(0.5),
            Self::EighthTriplet => Some(1.0 / 3.0),
            Self::Sixteenth => Some(0.25),
        }
    }
}

impl ParamEnum for Division {
    const NAMES: &'static [&'static str] = &["ms", "1/4", "1/8.", "1/8", "1/8T", "1/16"];
    fn from_index(index: usize) -> Self {
        [
            Self::Free,
            Self::Quarter,
            Self::DottedEighth,
            Self::Eighth,
            Self::EighthTriplet,
            Self::Sixteenth,
        ][index.min(5)]
    }
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Params)]
pub struct KitharaParams {
    // input
    pub input_channel: EnumParam<InputChannel>,
    pub input: FloatParam,
    pub gate_on: BoolParam,
    pub gate_threshold: FloatParam,
    pub gate_release: FloatParam,
    // amp
    pub voicing: EnumParam<Voicing>,
    pub gain: FloatParam,
    pub bass: FloatParam,
    pub mid: FloatParam,
    pub treble: FloatParam,
    pub presence: FloatParam,
    pub resonance: FloatParam,
    pub sag: FloatParam,
    pub master: FloatParam,
    // cabinet
    pub cab_on: BoolParam,
    pub cab_a: EnumParam<Cabinet>,
    pub cab_b: EnumParam<Cabinet>,
    pub cab_blend: FloatParam,
    pub low_cut: FloatParam,
    pub high_cut: FloatParam,
    // delay
    pub delay_on: BoolParam,
    pub delay_time: FloatParam,
    pub delay_division: EnumParam<Division>,
    pub delay_feedback: FloatParam,
    pub delay_tone: FloatParam,
    pub delay_ping_pong: BoolParam,
    pub delay_mix: FloatParam,
    // reverb
    pub reverb_on: BoolParam,
    pub reverb_decay: FloatParam,
    pub reverb_damping: FloatParam,
    pub reverb_mix: FloatParam,
    // output
    pub output: FloatParam,
}

/// A 0–10 amp knob.
fn dial(id: &'static str, name: &'static str, default: f32) -> FloatParam {
    FloatParam::new(id, name, default, FloatRange::Linear { min: 0.0, max: 10.0 })
}

fn db(id: &'static str, name: &'static str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(id, name, default, FloatRange::Linear { min, max }).with_unit(" dB")
}

fn hz(id: &'static str, name: &'static str, default: f32, min: f32, max: f32) -> FloatParam {
    FloatParam::new(id, name, default, FloatRange::Skewed { min, max, factor: 0.3 }).with_unit(" Hz")
}

fn amount(id: &'static str, name: &'static str, default: f32) -> FloatParam {
    FloatParam::new(id, name, default, FloatRange::Linear { min: 0.0, max: 1.0 })
}

impl Default for KitharaParams {
    fn default() -> Self {
        Self {
            input_channel: EnumParam::new("input_channel", "Input Channel", InputChannel::Left),
            input: db("input", "Input", 0.0, -12.0, 24.0),
            gate_on: BoolParam::new("gate_on", "Gate", true),
            gate_threshold: db("gate_threshold", "Gate Threshold", -60.0, -90.0, -20.0),
            gate_release: FloatParam::new(
                "gate_release",
                "Gate Release",
                80.0,
                FloatRange::Skewed { min: 10.0, max: 500.0, factor: 0.4 },
            )
            .with_unit(" ms"),

            voicing: EnumParam::new("voicing", "Voicing", Voicing::Crunch),
            gain: dial("gain", "Gain", 5.0),
            bass: dial("bass", "Bass", 5.0),
            mid: dial("mid", "Mid", 5.0),
            treble: dial("treble", "Treble", 5.0),
            presence: dial("presence", "Presence", 5.0),
            resonance: dial("resonance", "Resonance", 3.0),
            sag: amount("sag", "Sag", 0.3),
            master: dial("master", "Master", 5.0),

            cab_on: BoolParam::new("cab_on", "Cabinet", true),
            cab_a: EnumParam::new("cab_a", "Cabinet A", Cabinet::FourTwelve),
            cab_b: EnumParam::new("cab_b", "Cabinet B", Cabinet::TwoTwelve),
            cab_blend: amount("cab_blend", "Cab Blend", 0.0),
            low_cut: hz("low_cut", "Low Cut", 70.0, 20.0, 400.0),
            high_cut: hz("high_cut", "High Cut", 9_000.0, 2_000.0, 20_000.0),

            delay_on: BoolParam::new("delay_on", "Delay", false),
            delay_time: FloatParam::new(
                "delay_time",
                "Delay Time",
                380.0,
                FloatRange::Skewed { min: 20.0, max: 2_000.0, factor: 0.4 },
            )
            .with_unit(" ms"),
            delay_division: EnumParam::new("delay_division", "Delay Sync", Division::Free),
            delay_feedback: FloatParam::new(
                "delay_feedback",
                "Feedback",
                0.35,
                FloatRange::Linear { min: 0.0, max: 0.95 },
            ),
            delay_tone: hz("delay_tone", "Delay Tone", 4_000.0, 800.0, 16_000.0),
            delay_ping_pong: BoolParam::new("delay_ping_pong", "Ping-Pong", false),
            delay_mix: amount("delay_mix", "Delay Mix", 0.25),

            reverb_on: BoolParam::new("reverb_on", "Reverb", true),
            reverb_decay: FloatParam::new(
                "reverb_decay",
                "Decay",
                1.4,
                FloatRange::Skewed { min: 0.2, max: 10.0, factor: 0.4 },
            )
            .with_unit(" s"),
            reverb_damping: hz("reverb_damping", "Damping", 5_000.0, 1_000.0, 16_000.0),
            reverb_mix: amount("reverb_mix", "Reverb Mix", 0.15),

            output: db("output", "Output", 0.0, -24.0, 12.0),
        }
    }
}
