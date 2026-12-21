//! The speaker cabinet: two impulse-response slots (A and B) blended
//! together, each a built-in cabinet or a user's IR file.
//!
//! Files load on a worker thread ([`Loader`]); `process` picks them up
//! without blocking and crossfades over 60 ms. Built-in cabinets are made in
//! `prepare`, and handed back and forth between a pool and the convolver, so
//! switching between them never allocates on the audio thread.

use crate::params::Cabinet;
use ichos::dsp::fx::{ConvolutionReverb, Impulse};
use ichos::dsp::{EqBand, EqShape};
use ichos::prelude::ParamEnum;
use ichos::{LoadReceiver, LoadStatus, Loader, PluginState, loader};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

/// A cabinet's impulse response at `sample_rate`: a speaker's band-pass
/// response (resonant low end, presence peaks, steep cone break-up roll-off)
/// with a short, dark cone ring after it.
pub fn built_in_ir(cab: Cabinet, sample_rate: u32) -> Vec<f32> {
    let sr = f64::from(sample_rate);
    // (shape, Hz, Q, dB)
    let bands: &[(EqShape, f32, f32, f32)] = match cab {
        Cabinet::FourTwelve | Cabinet::User => &[
            (EqShape::HighPass, 75.0, 1.4, 0.0),
            (EqShape::Bell, 110.0, 1.2, 3.0),
            (EqShape::Bell, 450.0, 1.0, -2.5),
            (EqShape::Bell, 2_600.0, 1.6, 4.5),
            (EqShape::LowPass, 5_200.0, 0.9, 0.0),
            (EqShape::LowPass, 6_000.0, 0.6, 0.0),
        ],
        Cabinet::TwoTwelve => &[
            (EqShape::HighPass, 90.0, 0.8, 0.0),
            (EqShape::Bell, 800.0, 0.9, -1.5),
            (EqShape::Bell, 2_200.0, 1.3, 3.0),
            (EqShape::Bell, 4_000.0, 2.0, 2.0),
            (EqShape::LowPass, 6_500.0, 0.8, 0.0),
            (EqShape::LowPass, 7_500.0, 0.6, 0.0),
        ],
        Cabinet::OneTwelve => &[
            (EqShape::HighPass, 110.0, 0.9, 0.0),
            (EqShape::Bell, 1_500.0, 1.0, 2.5),
            (EqShape::Bell, 3_400.0, 1.8, 4.0),
            (EqShape::LowPass, 5_000.0, 0.9, 0.0),
            (EqShape::LowPass, 5_800.0, 0.6, 0.0),
        ],
    };
    let mut filters: Vec<EqBand> = bands
        .iter()
        .map(|&(shape, hz, q, gain)| {
            let mut f = EqBand::new();
            f.set(shape, hz, q, gain, sr);
            f
        })
        .collect();
    let len = (0.05 * sr) as usize;
    let ring = (0.012 * sr) as f32;
    let mut seed = 0x2545_F491u32 ^ (cab as u32).wrapping_mul(0x9E37_79B9);
    let mut ring_filter = EqBand::new();
    ring_filter.set(EqShape::LowPass, 1_800.0, 0.7, 0.0, sr);
    (0..len)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            let cone = ring_filter.process(noise) * 0.04 * (-(i as f32) / ring).exp();
            let x = if i == 0 { 1.0 } else { 0.0 } + cone;
            filters.iter_mut().fold(x, |s, f| f.process(s))
        })
        .collect()
}

/// Output gain of the cabinet stage.
const CAB_GAIN: f32 = 0.5;

fn built_in_impulse(cab: Cabinet, sample_rate: u32) -> Impulse {
    Impulse::new(&[built_in_ir(cab, sample_rate)], 1).expect("a mono IR")
}

/// One slot's user IR, shared by the editor, saved state and the audio thread.
#[derive(Debug)]
pub struct UserIr {
    loader: Loader<Impulse>,
    path: Mutex<Option<PathBuf>>,
}

/// What the editor, the saved state and the plugin share.
#[derive(Debug)]
pub struct CabShared {
    slots: [UserIr; 2],
    /// The rate IRs are prepared at; 0 until the first `prepare`.
    sample_rate: AtomicU32,
}

impl CabShared {
    /// Loads an IR file into slot `slot` (0 = A, 1 = B) on the loader's thread.
    pub fn request(&self, slot: usize, path: PathBuf) {
        let user = &self.slots[slot];
        *user.path.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
        let sr = self.sample_rate.load(Ordering::Acquire);
        if sr == 0 {
            return; // `prepare` loads it once the sample rate is known
        }
        let label = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        user.loader.load(label, move || {
            let ir = ichos::io::read_impulse_response(&path, sr).map_err(|e| e.to_string())?;
            Impulse::new(&ir.channels, 1).map_err(|e| e.to_string())
        });
    }

    pub fn path(&self, slot: usize) -> Option<PathBuf> {
        self.slots[slot]
            .path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn status(&self, slot: usize) -> LoadStatus {
        self.slots[slot].loader.status()
    }
}

/// Saves both slots' IR paths with the host's project, one per line.
pub struct SavedIrs(pub std::sync::Arc<CabShared>);

impl PluginState for SavedIrs {
    fn save(&self) -> Vec<u8> {
        let line = |slot| {
            self.0
                .path(slot)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        format!("{}\n{}", line(0), line(1)).into_bytes()
    }

    fn load(&self, data: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(data) else {
            return false;
        };
        for (slot, line) in text.lines().take(2).enumerate() {
            if !line.is_empty() {
                self.0.request(slot, PathBuf::from(line));
            }
        }
        true
    }
}

/// Which impulse a slot is playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    BuiltIn(usize),
    User,
}

/// One slot on the audio thread.
struct Slot {
    reverb: ConvolutionReverb,
    receiver: LoadReceiver<Impulse>,
    active: Source,
    /// What the convolver is fading out, until it hands it back.
    fading: Option<Source>,
    /// Built-in impulses not playing right now.
    pool: [Option<Impulse>; 3],
    /// The user's impulse, when loaded and not playing.
    user: Option<Impulse>,
    /// A new user impulse arrived while the user IR was playing.
    reload: bool,
}

impl Slot {
    fn new(receiver: LoadReceiver<Impulse>, sample_rate: u32, want: Cabinet) -> Self {
        let mut pool = Cabinet::BUILT_IN.map(|c| Some(built_in_impulse(c, sample_rate)));
        let start = match want {
            Cabinet::User => 0,
            c => c.index(),
        };
        let first = pool[start].take().expect("just built");
        let mut reverb = ConvolutionReverb::new(first, f64::from(sample_rate));
        let _ = reverb.set(1.0);
        reverb.reset();
        Self {
            reverb,
            receiver,
            active: Source::BuiltIn(start),
            fading: None,
            pool,
            user: None,
            reload: false,
        }
    }

    fn update(&mut self, want: Cabinet) {
        if let Some(arrived) = self.receiver.try_recv() {
            if let Some(old) = self.user.replace(arrived) {
                self.receiver.retire(old);
            }
            self.reload |= self.active == Source::User;
        }
        let want = match want {
            Cabinet::User => Source::User,
            c => Source::BuiltIn(c.index()),
        };
        if want != self.active || (self.reload && want == Source::User) {
            let next = match want {
                Source::BuiltIn(i) => self.pool[i].take(),
                Source::User => self.user.take(),
            };
            if let Some(next) = next {
                match self.reverb.load(next) {
                    Ok(()) => {
                        self.fading = Some(self.active);
                        self.active = want;
                        self.reload = false;
                    }
                    // still fading from the last change: try again next block
                    Err(busy) => match want {
                        Source::BuiltIn(i) => self.pool[i] = Some(busy),
                        Source::User => self.user = Some(busy),
                    },
                }
            }
        }
        if let Some(old) = self.reverb.take_retired() {
            match self.fading.take() {
                Some(Source::BuiltIn(i)) => self.pool[i] = Some(old),
                // keep the user's IR to switch back to, unless a newer one replaced it
                Some(Source::User) if self.user.is_none() => self.user = Some(old),
                _ => self.receiver.retire(old),
            }
        }
    }
}

/// Both cabinet slots, blended.
pub struct Cab {
    shared: std::sync::Arc<CabShared>,
    receivers: [Option<LoadReceiver<Impulse>>; 2],
    slots: Vec<Slot>,
    scratch: [Vec<f32>; 2],
}

impl Default for Cab {
    fn default() -> Self {
        let (loader_a, receiver_a) = loader();
        let (loader_b, receiver_b) = loader();
        Self {
            shared: std::sync::Arc::new(CabShared {
                slots: [
                    UserIr {
                        loader: loader_a,
                        path: Mutex::new(None),
                    },
                    UserIr {
                        loader: loader_b,
                        path: Mutex::new(None),
                    },
                ],
                sample_rate: AtomicU32::new(0),
            }),
            receivers: [Some(receiver_a), Some(receiver_b)],
            slots: Vec::new(),
            scratch: [Vec::new(), Vec::new()],
        }
    }
}

impl Cab {
    pub fn shared(&self) -> std::sync::Arc<CabShared> {
        self.shared.clone()
    }

    /// Builds the convolvers. Main thread; allocates.
    pub fn prepare(&mut self, sample_rate: f64, max_block: usize, want: [Cabinet; 2]) {
        let sr = sample_rate.round() as u32;
        self.shared.sample_rate.store(sr, Ordering::Release);
        // the receivers live in the slots once made; take them back to rebuild
        for (i, slot) in self.slots.drain(..).enumerate() {
            self.receivers[i] = Some(slot.receiver);
        }
        for (i, receiver) in self.receivers.iter_mut().enumerate() {
            let mut receiver = receiver.take().expect("each receiver is in one place");
            let _ = receiver.try_recv(); // made for the old rate
            self.slots.push(Slot::new(receiver, sr, want[i]));
        }
        self.scratch = [vec![0.0; max_block.max(1)], vec![0.0; max_block.max(1)]];
        // reload any user IRs at the new rate
        for slot in 0..2 {
            if let Some(path) = self.shared.path(slot) {
                self.shared.request(slot, path);
            }
        }
    }

    pub fn latency(&self) -> usize {
        self.slots.first().map_or(0, |s| s.reverb.latency())
    }

    pub fn reset(&mut self) {
        for s in &mut self.slots {
            s.reverb.reset();
        }
    }

    /// Runs `mono` (in place) through A and B, mixed by `blend` (0 = A, 1 = B).
    pub fn process(&mut self, mono: &mut [f32], want: [Cabinet; 2], blend: f32) {
        if self.slots.len() < 2 {
            return;
        }
        for (slot, want) in self.slots.iter_mut().zip(want) {
            slot.update(want);
        }
        let chunk = self.scratch[0].len();
        for block in mono.chunks_mut(chunk) {
            let n = block.len();
            let [a, b] = &mut self.scratch;
            a[..n].copy_from_slice(block);
            b[..n].copy_from_slice(block);
            self.slots[0].reverb.process(&mut [&mut a[..n]]);
            self.slots[1].reverb.process(&mut [&mut b[..n]]);
            // equal-power blend, less the ~6 dB a speaker's band-pass gains
            // from being normalized to unit energy
            let angle = blend * std::f32::consts::FRAC_PI_2;
            let (ga, gb) = (angle.cos() * CAB_GAIN, angle.sin() * CAB_GAIN);
            for i in 0..n {
                block[i] = a[i] * ga + b[i] * gb;
            }
        }
    }
}
