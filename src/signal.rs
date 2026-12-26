use onda_core::Frame;

#[derive(Default)]
pub struct Channel {
    selected: usize,
    hold: usize,
}
impl Channel {
    pub fn select<T: cpal::Sample>(
        &mut self,
        data: &[T],
        n: usize,
        rate: usize,
        choice: u8,
    ) -> Option<usize>
    where
        f32: cpal::FromSample<T>,
    {
        match choice {
            1 | 2 => return Some((choice as usize - 1).min(n - 1)),
            3 => return None,
            _ if n == 1 => return Some(0),
            _ => {}
        }
        let mut best = 0.;
        let mut index = self.selected;
        let mut current = 0.;
        for ch in 0..n {
            let energy = data
                .iter()
                .skip(ch)
                .step_by(n)
                .map(|v| v.to_sample::<f32>().powi(2))
                .sum::<f32>();
            if ch == self.selected {
                current = energy;
            }
            if energy > best {
                index = ch;
                best = energy;
            }
        }
        let frames = data.len() / n;
        if self.hold == 0 && best > current * 2. {
            self.selected = index;
            current = best;
        }
        if current > frames as f32 * 0.00001 {
            self.hold = rate / 3;
        } else {
            self.hold = self.hold.saturating_sub(frames);
        }
        Some(self.selected)
    }
}

// Fractional delay FIR with a Blackman window. Coefficients are built outside callbacks.
pub struct Converter {
    taps: Vec<[f32; 64]>,
    history: [f32; 128],
    head: usize,
}
impl Converter {
    pub fn new(input: f64, output: f64) -> Self {
        let cutoff = 0.93 * (output / input).min(1.);
        let taps = (0..256)
            .map(|phase| {
                std::array::from_fn(|i| {
                    let x = (i as f64 - 31. - phase as f64 / 256.) * std::f64::consts::PI;
                    let w = 0.42 + 0.5 * (x / 32.).cos() + 0.08 * (x / 16.).cos();
                    (w * if x == 0. {
                        cutoff
                    } else {
                        (x * cutoff).sin() / x
                    }) as f32
                })
            })
            .collect();
        Self {
            taps,
            history: [0.; 128],
            head: 0,
        }
    }
    pub fn push(&mut self, v: f32) {
        self.history[self.head] = v;
        self.history[self.head + 64] = v;
        self.head = (self.head + 1) % 64;
    }
    pub fn at(&self, pos: f64) -> f32 {
        self.taps[((pos * 256.) as usize).min(255)]
            .iter()
            .zip(&self.history[self.head..])
            .map(|(a, b)| a * b)
            .sum()
    }
}

#[derive(Default)]
pub struct Fade {
    muted: bool,
}
impl Fade {
    pub fn apply(&mut self, x: &mut Frame, mute: bool) {
        if self.muted != mute {
            for (i, v) in x.iter_mut().enumerate() {
                let t = ((i + 1) as f32 / 240.).min(1.);
                *v *= if mute { 1. - t } else { t };
            }
        } else if mute {
            x.fill(0.)
        }
        self.muted = mute;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_holds_channel() {
        let mut c = Channel::default();
        assert_eq!(c.select(&[0f32, 0.2], 2, 48000, 0), Some(1));
        assert_eq!(c.select(&[0.8f32, 0.1], 2, 48000, 0), Some(1));
        assert_eq!(c.select(&[0f32; 32000], 2, 48000, 0), Some(1));
        assert_eq!(c.select(&[0.8f32, 0.1], 2, 48000, 0), Some(0));
    }
    #[test]
    fn mute_is_silent_after_5ms() {
        let mut x = [1.; 480];
        Fade::default().apply(&mut x, true);
        assert!(x[0] > 0.99 && x[239..].iter().all(|&x| x == 0.));
    }
    #[test]
    fn suppress_aliases() {
        for (freq, pass) in [(1000., true), (32000., false)] {
            let mut c = Converter::new(96000., 48000.);
            let mut peak = 0f32;
            for i in 0..960 {
                c.push((std::f32::consts::TAU * freq * i as f32 / 96000.).sin());
                if i > 64 && i % 2 == 0 {
                    peak = peak.max(c.at(0.).abs());
                }
            }
            if pass {
                assert!(peak > 0.98)
            } else {
                assert!(peak < 0.002)
            }
        }
    }
}
