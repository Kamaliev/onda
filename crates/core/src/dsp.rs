use crate::inference::*;
use crate::{Frame, Mode};
use serde::{Deserialize, Serialize};
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    pub input: f32,
    pub output: f32,
    pub mix: f32,
    pub hp: f32,
    pub gate: [f32; 4],
    pub comp: [f32; 5],
    pub de: [f32; 2],
    pub agc: [f32; 2],
    pub limit: f32,
    pub eq: [[f32; 3]; 6],
    pub on: [bool; 8],
    pub bypass: bool,
    #[serde(default)]
    pub room_on: bool,
    #[serde(default = "room_defaults")]
    pub room: [f32; 2],
}
pub const NAMES: [&str; 5] = ["Natural", "Gaming", "Stream", "Podcast", "Noisy Room"];
fn room_defaults() -> [f32; 2] {
    [8., 600.]
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Balanced,
            input: 0.,
            output: 0.,
            mix: 85.,
            hp: 75.,
            gate: [-52., 12., 3., 170.],
            comp: [-18., 2., 8., 140., 2.],
            de: [6500., 4.],
            agc: [-20., 8.],
            limit: -1.,
            eq: [90., 180., 350., 1100., 3600., 10000.].map(|f| [f, 0., 1.]),
            on: [true, true, true, false, true, false, false, true],
            bypass: false,
            room_on: false,
            room: room_defaults(),
        }
    }
}
pub fn preset(i: usize) -> Settings {
    let mut s = Settings::default();
    match i {
        1 => {
            s.mode = Mode::Eco;
            s.mix = 95.;
            s.gate[0] = -46.;
        }
        2 | 3 => {
            s.mode = Mode::Studio;
            s.comp = [-22., 3., 6., 115., 4.];
            s.on[3] = true;
            s.on[5] = true;
            let gains = if i == 2 {
                [0., 1., -2., 0., 2., 1.]
            } else {
                [2., 2., -3., 0., 2., -1.]
            };
            for (b, g) in s.eq.iter_mut().zip(gains) {
                b[1] = g
            }
        }
        4 => {
            s.mix = 100.;
            s.gate = [-42., 25., 2., 200.];
            s.hp = 105.;
        }
        _ => {}
    }
    s
}
pub fn db(v: f32) -> f32 {
    20. * v.max(0.00001).log10()
}
pub fn amp(d: f32) -> f32 {
    10f32.powf(d / 20.)
}
pub fn rms(x: &[f32]) -> f32 {
    (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt()
}
pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0f32, |a, b| a.max(b.abs()))
}
#[derive(Default, Copy, Clone)]
struct Filter(f32, f32);
impl Filter {
    fn apply(&mut self, x: &mut Frame, [freq, g, q]: [f32; 3], hp: bool) {
        let (sin, c) = (std::f32::consts::TAU * freq / 48000.).sin_cos();
        let a = amp(g / 2.);
        let alpha = sin / (2. * q);
        let norm = 1. + alpha / a;
        let (b0, b1, b2) = if hp {
            ((1. + c) / 2., -1. - c, (1. + c) / 2.)
        } else {
            (1. + alpha * a, -2. * c, 1. - alpha * a)
        };
        for v in x {
            let y = b0 / norm * *v + self.0;
            self.0 = (b1 * *v + 2. * c * y) / norm + self.1;
            self.1 = (b2 * *v - (1. - alpha / a) * y) / norm;
            *v = y;
        }
    }
}
// One millisecond of lookahead. Ramp towards each upcoming peak, then
// release over about 60 ms. Carry both samples and gain across 10 ms frames.
struct Limiter {
    delay: [f32; 48],
    gain: f32,
}
impl Default for Limiter {
    fn default() -> Self {
        Self {
            delay: [0.; 48],
            gain: 1.,
        }
    }
}
impl Limiter {
    fn process(&mut self, frame: &mut Frame, cap: f32) {
        let mut samples = [0.; 528];
        samples[..48].copy_from_slice(&self.delay);
        samples[48..].copy_from_slice(frame);
        self.delay.copy_from_slice(&frame[432..]);
        if peak(&samples) <= cap {
            for (v, sample) in frame.iter_mut().zip(samples) {
                self.gain += (1. - self.gain) / 2880.;
                *v = sample * self.gain;
            }
            return;
        }
        for (i, v) in frame.iter_mut().enumerate() {
            let mut gain = self.gain + (1. - self.gain) / 2880.;
            for (j, &sample) in samples[i..=i + 48].iter().enumerate() {
                if sample.abs() > cap {
                    let ceiling = cap / sample.abs();
                    let step = (ceiling - self.gain) / (j + 1) as f32;
                    gain = gain.min(self.gain + step);
                }
            }
            self.gain = gain;
            *v = (samples[i] * gain).clamp(-cap, cap);
        }
    }
}
pub struct Chain {
    pub(crate) live: bool,
    limiter: Limiter,
    de_low: f32,
    pub(crate) model: Option<Model>,
    history: [Frame; 5],
    filters: [Filter; 8],
    room: crate::room::Room,
    gain: [f32; 4],
    pub reduction: f32,
}
impl Chain {
    #[cfg(test)]
    fn new(mode: Mode) -> anyhow::Result<Self> {
        Self::load(Some(mode), &crate::model_directory()?)
    }
    pub fn load(mode: Option<Mode>, dir: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self {
            live: false,
            model: mode.map(|m| Model::load(m, dir)).transpose()?,
            history: [[0.; 480]; 5],
            limiter: Limiter::default(),
            de_low: 0.,
            filters: [Filter::default(); 8],
            gain: [1.; 4],
            room: Default::default(),
            reduction: 0.,
        })
    }
    fn smooth(&mut self, x: &mut Frame, i: usize, d: f32, ms: f32) {
        let k = 1. - (-1. / (48. * ms)).exp();
        let target = amp(d);
        for v in x {
            self.gain[i] += k * (target - self.gain[i]);
            *v *= self.gain[i];
        }
    }
    pub fn process(&mut self, s: &Settings, x: &mut Frame) -> anyhow::Result<()> {
        self.reduction = 0.;
        if !s.room_on || s.bypass {
            self.room = Default::default();
        }
        if s.bypass {
            self.limiter = Limiter::default();
            return Ok(());
        }
        let gain = amp(s.input);
        for v in &mut *x {
            *v *= gain
        }
        if s.on[0] {
            self.filters[0].apply(x, [s.hp, 0., 0.707], true)
        }
        let raw = *x;
        if s.on[1] {
            self.model
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Noise processor is unloaded"))?
                .run(&self.history, x, s.mix / 100., self.live)?
        }
        self.history.rotate_left(1);
        self.history[4] = raw;
        if s.room_on {
            self.room.process(x, s.room);
        }
        if s.on[2] {
            let [t, depth, a, r] = s.gate;
            let d = (db(rms(x)) - t).clamp(-depth, 0.);
            self.smooth(x, 0, d, if d == 0. { a } else { r })
        }
        if s.on[3] {
            for (f, b) in self.filters[1..7].iter_mut().zip(s.eq) {
                f.apply(x, b, false)
            }
        }

        if s.on[4] {
            let [t, ratio, a, r, make] = s.comp;
            let d = (db(peak(x)) - t).max(0.) * (1. - 1. / ratio);
            self.smooth(
                x,
                1,
                make - d,
                if amp(make - d) < self.gain[1] { a } else { r },
            );
            self.reduction = d
        }
        if s.on[5] {
            let mut hi = *x;
            self.filters[7].apply(&mut hi, [s.de[0], 0., 0.707], true);
            let d = ((db(rms(&hi)) - db(rms(x)) + 14.) / 14.).clamp(0., 1.) * s.de[1];
            // Complementary first-order split preserves the original at unity.
            let k = 1. - (-std::f32::consts::TAU * s.de[0] / 48000.).exp();
            for (v, h) in x.iter().zip(&mut hi) {
                self.de_low += k * (*v - self.de_low);
                *h = *v - self.de_low;
            }
            let original = hi;
            self.smooth(&mut hi, 2, -d, if d > 1. { 1. } else { 65. });
            for i in 0..480 {
                x[i] += hi[i] - original[i];
            }
        } else {
            self.de_low = 0.;
        }
        if s.on[6] {
            let level = db(rms(x));
            let [target, max] = s.agc;
            if level >= -48. {
                self.smooth(x, 3, (target - level).clamp(-15., max), 500.);
            } else {
                for v in x.iter_mut() {
                    *v *= self.gain[3];
                }
            }
        }
        let level = amp(s.output);
        for v in x.iter_mut() {
            *v *= level;
        }
        if s.on[7] {
            self.limiter.process(x, amp(s.limit));
        } else {
            self.limiter = Limiter::default();
            for v in x {
                *v = v.clamp(-1., 1.);
            }
        }
        Ok(())
    }
}
#[test]
fn ceiling() {
    for i in 0..5 {
        let mut s = preset(i);
        s.mode = Mode::Eco;
        let mut c = Chain::new(Mode::Eco).unwrap();
        for _ in 0..10 {
            let mut x = [2.; 480];
            c.process(&s, &mut x).unwrap();
            assert!(x.iter().all(|v| v.abs() <= amp(s.limit)))
        }
    }
}

#[test]
fn bypass_is_transparent() {
    let mut c = Chain::new(Mode::Eco).unwrap();
    let s = Settings {
        bypass: true,
        ..preset(1)
    };
    let mut x = [0.35; 480];
    c.process(&s, &mut x).unwrap();
    assert_eq!(x, [0.35; 480]);
}
#[test]
fn dry_mix_aligned() {
    for mode in Mode::ALL {
        let mut c = Chain::new(mode).unwrap();
        let s = Settings {
            mode,
            on: [false, true, false, false, false, false, false, false],
            mix: 0.,
            ..Default::default()
        };
        for t in 0..7 {
            let mut x = [if t == 0 { 0.25 } else { 0. }; 480];
            c.process(&s, &mut x).unwrap();
            assert_eq!(
                x,
                [if t == if mode == Mode::Eco { 1 } else { 5 } {
                    0.25
                } else {
                    0.
                }; 480]
            );
        }
    }
}

#[test]
fn limiter_anticipates_next_block() {
    let mut limiter = Limiter::default();
    let mut a = [0.25; 480];
    a[470] = 2.;
    limiter.process(&mut a, 0.5);
    assert_eq!(&a[..48], &[0.; 48]);
    assert!(a[479] < a[471] && a[471] < a[470] && a[470] < a[469]);
    let mut b = [0.25; 480];
    limiter.process(&mut b, 0.5);
    assert!(b[38] <= 0.5 && b[38] > 0.49 && b[39] < 0.07);
}
#[test]
fn agc_holds_between_words() {
    let mut s = Settings {
        on: [false; 8],
        ..Default::default()
    };
    s.on[6] = true;
    let mut c = Chain::load(None, std::path::Path::new(".")).unwrap();
    c.process(&s, &mut [0.02; 480]).unwrap();
    let before = c.gain[3];
    assert!(before > 1.);
    for _ in 0..100 {
        c.process(&s, &mut [0.; 480]).unwrap();
    }
    assert_eq!(before, c.gain[3]);
}

#[test]
fn deesser_preserves_bass_during_sibilants() {
    let mut s = Settings {
        on: [false; 8],
        de: [6500., 10.],
        ..Default::default()
    };
    s.on[5] = true;
    let mut chain = Chain::load(None, std::path::Path::new(".")).unwrap();
    let tone = |i: usize, hz: f32| (std::f32::consts::TAU * hz * i as f32 / 48000.).sin();
    let mut x = [0.; 480];
    for _ in 0..10 {
        x = std::array::from_fn(|i| 0.2 * (tone(i, 200.) + tone(i, 11000.)));
        chain.process(&s, &mut x).unwrap();
    }
    let level = |hz| {
        x.iter()
            .enumerate()
            .map(|(i, &v)| v * tone(i, hz))
            .sum::<f32>()
            / 240.
    };
    assert!(level(200.) > 0.195 && level(11000.) < 0.15);
}
