//! The amp's bass/mid/treble controls, modelled on the passive tone stack of
//! a classic American tweed amp (the 1959 Bassman's, used in countless amps
//! since).
//!
//! The three pots interact: turning up the bass also changes the mids, and
//! with everything at 0 the stack is nearly silent. That interaction is much
//! of why real amps sound the way they do, so instead of three EQ bands this
//! is the circuit's own third-order transfer function (after D. T. Yeh and
//! J. O. Smith, "Discretization of the '59 Fender Bassman Tone Stack", DAFx
//! 2006), discretized with the bilinear transform.

// Component values of the '59 Bassman stack.
const C1: f64 = 250e-12;
const C2: f64 = 20e-9;
const C3: f64 = 20e-9;
const R1: f64 = 250e3;
const R2: f64 = 1e6;
const R3: f64 = 25e3;
const R4: f64 = 56e3;

#[derive(Debug, Clone, Default)]
pub struct ToneStack {
    b: [f64; 4],
    a: [f64; 3],
    s: [f64; 3],
    /// Makes up the stack's insertion loss, so noon on every knob is about 0 dB in the mids.
    makeup: f64,
}

impl ToneStack {
    /// Knobs 0..=10, as on the amp.
    pub fn set(&mut self, bass: f32, mid: f32, treble: f32, sample_rate: f64) {
        // the bass pot is logarithmic (audio taper); mid and treble are linear
        let l = {
            let x = f64::from(bass / 10.0).clamp(0.0, 1.0);
            ((x - 1.0) * 3.5).exp()
        };
        let m = f64::from(mid / 10.0).clamp(0.0, 1.0);
        let t = f64::from(treble / 10.0).clamp(0.0, 1.0);

        let b1 = t * C1 * R1 + m * C3 * R3 + l * (C1 * R2 + C2 * R2) + (C1 * R3 + C2 * R3);
        let b2 = t * (C1 * C2 * R1 * R4 + C1 * C3 * R1 * R4)
            - m * m * (C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + m * (C1 * C3 * R1 * R3 + C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + l * (C1 * C2 * R1 * R2 + C1 * C2 * R2 * R4 + C1 * C3 * R2 * R4)
            + l * m * (C1 * C3 * R2 * R3 + C2 * C3 * R2 * R3)
            + (C1 * C2 * R1 * R3 + C1 * C2 * R3 * R4 + C1 * C3 * R3 * R4);
        let b3 = l * m * (C1 * C2 * C3 * R1 * R2 * R3 + C1 * C2 * C3 * R2 * R3 * R4)
            - m * m * (C1 * C2 * C3 * R1 * R3 * R3 + C1 * C2 * C3 * R3 * R3 * R4)
            + m * (C1 * C2 * C3 * R1 * R3 * R3 + C1 * C2 * C3 * R3 * R3 * R4)
            + t * C1 * C2 * C3 * R1 * R3 * R4
            - t * m * C1 * C2 * C3 * R1 * R3 * R4
            + t * l * C1 * C2 * C3 * R1 * R2 * R4;
        let a0 = 1.0;
        let a1 = (C1 * R1 + C1 * R3 + C2 * R3 + C2 * R4 + C3 * R4)
            + m * C3 * R3
            + l * (C1 * R2 + C2 * R2 + C3 * R2);
        let a2 = m
            * (C1 * C3 * R1 * R3 - C2 * C3 * R3 * R4 + C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + l * m * (C1 * C3 * R2 * R3 + C2 * C3 * R2 * R3)
            - m * m * (C1 * C3 * R3 * R3 + C2 * C3 * R3 * R3)
            + l * (C1 * C2 * R2 * R4 + C1 * C2 * R1 * R2 + C1 * C3 * R2 * R4 + C2 * C3 * R2 * R4)
            + (C1 * C2 * R1 * R4
                + C1 * C3 * R1 * R4
                + C1 * C2 * R3 * R4
                + C1 * C2 * R1 * R3
                + C1 * C3 * R3 * R4
                + C2 * C3 * R3 * R4);
        let a3 = l * m * (C1 * C2 * C3 * R1 * R2 * R3 + C1 * C2 * C3 * R2 * R3 * R4)
            - m * m * (C1 * C2 * C3 * R1 * R3 * R3 + C1 * C2 * C3 * R3 * R3 * R4)
            + m * (C1 * C2 * C3 * R3 * R3 * R4 + C1 * C2 * C3 * R1 * R3 * R3
                - C1 * C2 * C3 * R1 * R3 * R4)
            + l * C1 * C2 * C3 * R1 * R2 * R4
            + C1 * C2 * C3 * R1 * R3 * R4;

        // bilinear transform, s = c (1 − z⁻¹) / (1 + z⁻¹)
        let c = 2.0 * sample_rate;
        let (c2, c3) = (c * c, c * c * c);
        let bz = [
            -b1 * c - b2 * c2 - b3 * c3,
            -b1 * c + b2 * c2 + 3.0 * b3 * c3,
            b1 * c + b2 * c2 - 3.0 * b3 * c3,
            b1 * c - b2 * c2 + b3 * c3,
        ];
        let az = [
            -a0 - a1 * c - a2 * c2 - a3 * c3,
            -3.0 * a0 - a1 * c + a2 * c2 + 3.0 * a3 * c3,
            -3.0 * a0 + a1 * c + a2 * c2 - 3.0 * a3 * c3,
            -a0 + a1 * c - a2 * c2 + a3 * c3,
        ];
        let norm = 1.0 / az[0];
        self.b = bz.map(|v| v * norm);
        self.a = [az[1] * norm, az[2] * norm, az[3] * norm];
        // the stack loses about 11 dB in the mids at noon; put it back so the
        // knobs cut and boost around unity
        self.makeup = 3.8;
    }

    pub fn reset(&mut self) {
        self.s = [0.0; 3];
    }

    /// Gain at `hz`, in dB, including the makeup gain (for tests and a response display).
    pub fn response_db(&self, hz: f64, sample_rate: f64) -> f64 {
        let w = std::f64::consts::TAU * hz / sample_rate;
        let eval = |coefs: &[f64]| {
            coefs
                .iter()
                .enumerate()
                .fold((0.0, 0.0), |(re, im), (k, &v)| {
                    let phase = -(k as f64) * w;
                    (re + v * phase.cos(), im + v * phase.sin())
                })
        };
        let (nr, ni) = eval(&self.b);
        let (dr, di) = eval(&[1.0, self.a[0], self.a[1], self.a[2]]);
        let mag = ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt() * self.makeup;
        20.0 * mag.max(1e-12).log10()
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        // transposed direct form II
        let x = f64::from(x);
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y + self.s[2];
        self.s[2] = self.b[3] * x - self.a[2] * y;
        (y * self.makeup) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 192_000.0;

    fn stack(bass: f32, mid: f32, treble: f32) -> ToneStack {
        let mut t = ToneStack::default();
        t.set(bass, mid, treble, SR);
        t
    }

    #[test]
    fn each_knob_moves_its_band() {
        let noon = stack(5.0, 5.0, 5.0);
        // the bass pot is audio taper: most of its range is below noon
        assert!(
            stack(10.0, 5.0, 5.0).response_db(60.0, SR)
                > stack(0.0, 5.0, 5.0).response_db(60.0, SR) + 3.0
        );
        assert!(stack(5.0, 10.0, 5.0).response_db(600.0, SR) > noon.response_db(600.0, SR) + 2.0);
        assert!(
            stack(5.0, 5.0, 10.0).response_db(5_000.0, SR) > noon.response_db(5_000.0, SR) + 2.0
        );
    }

    #[test]
    fn noon_is_near_unity_and_stable() {
        let mut t = stack(5.0, 5.0, 5.0);
        let db = t.response_db(1_000.0, SR);
        assert!((-3.0..3.0).contains(&db), "{db} dB at 1 kHz");
        // an impulse dies away: the filter is stable at every corner of the knobs
        for (b, m, tr) in [
            (0.0, 0.0, 0.0),
            (10.0, 10.0, 10.0),
            (10.0, 0.0, 10.0),
            (0.0, 10.0, 0.0),
        ] {
            t.set(b, m, tr, SR);
            t.reset();
            let mut y = t.process(1.0);
            for _ in 0..200_000 {
                y = t.process(0.0);
            }
            assert!(y.abs() < 1e-6 && y.is_finite(), "{b} {m} {tr}: {y}");
        }
    }
}
