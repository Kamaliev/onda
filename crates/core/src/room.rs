use crate::{dsp::amp, rms, Frame, FRAME_SIZE};

/// Attenuate decaying energy in three complementary bands. A fresh onset
/// opens each band quickly. No lookahead beyond the current 10 ms block.
pub(crate) struct Room {
    low: f32,
    mid: f32,
    envelope: [f32; 3],
    gain: [f32; 3],
}
impl Default for Room {
    fn default() -> Self {
        Self {
            low: 0.,
            mid: 0.,
            envelope: [0.; 3],
            gain: [1.; 3],
        }
    }
}
impl Room {
    pub fn process(&mut self, frame: &mut Frame, [depth, decay]: [f32; 2]) {
        if depth == 0. {
            *self = Self::default();
            return;
        }
        let mut bands = [[0.; FRAME_SIZE]; 3];
        for (i, &sample) in frame.iter().enumerate() {
            // One-pole low passes near 300 Hz and 3 kHz at 48 kHz.
            self.low += 0.03851 * (sample - self.low);
            self.mid += 0.32477 * (sample - self.mid);
            bands[0][i] = self.low;
            bands[1][i] = self.mid - self.low;
            bands[2][i] = sample - self.mid;
        }
        let fall = amp(-600. / decay);
        frame.fill(0.);
        for (i, band) in bands.iter().enumerate() {
            let level = rms(band);
            let reference = self.envelope[i] * fall;
            self.envelope[i] = level.max(reference);
            // Do not suppress a steady signal, or chase the noise floor.
            let amount = if reference > 0.0001 {
                (1. - level / (0.55 * reference)).clamp(0., 1.)
            } else {
                0.
            };
            let target = amp(-depth * amount);
            let gain = &mut self.gain[i];
            let rate = if target > *gain { 0.04 } else { 0.002 };
            for (v, x) in frame.iter_mut().zip(band) {
                *gain += rate * (target - *gain);
                *v += x * *gain;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(level: f32) -> Frame {
        std::array::from_fn(|i| level * (std::f32::consts::TAU * i as f32 / 48.).sin())
    }
    #[test]
    fn decay_and_new_onset() {
        let mut room = Room::default();
        for n in 0..25 {
            let input = tone(if !(10..20).contains(&n) {
                0.5
            } else {
                0.07 * 0.9f32.powi(n - 10)
            });
            let mut out = input;
            room.process(&mut out, [12., 800.]);
            let ratio = rms(&out) / rms(&input);
            if n == 15 {
                assert!(ratio < 0.6, "{ratio}");
            }
            if !(10..20).contains(&n) {
                assert!(ratio > 0.93 && ratio < 1.01, "{ratio}");
            }
        }
        let mut out = tone(0.1);
        room.process(&mut out, [0., 500.]);
        assert_eq!(out, tone(0.1));
    }
}
