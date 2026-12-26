use crate::{db, peak, rms, Frame, Settings};
use serde::{Deserialize, Serialize};

pub const CALIBRATION_FRAMES: usize = 2500;

/// Keeps one level per 10 ms block, never the microphone samples.
pub struct Calibration {
    levels: [f32; CALIBRATION_FRAMES],
    peak: f32,
}
impl Default for Calibration {
    fn default() -> Self {
        Self {
            levels: [0.; CALIBRATION_FRAMES],
            peak: 0.,
        }
    }
}
impl Calibration {
    /// Pass remaining blocks counting down from CALIBRATION_FRAMES to 1.
    pub fn push(&mut self, remaining: usize, raw: &Frame) -> Option<Report> {
        if !(1..=CALIBRATION_FRAMES).contains(&remaining) {
            return None;
        }
        if remaining == CALIBRATION_FRAMES {
            self.peak = 0.;
        }
        self.levels[CALIBRATION_FRAMES - remaining] = db(rms(raw));
        self.peak = self.peak.max(peak(raw));
        if remaining != 1 {
            return None;
        }
        fn percentile(values: &mut [f32], p: usize) -> f32 {
            *values
                .select_nth_unstable_by(values.len() * p / 100, f32::total_cmp)
                .1
        }
        Some(Report {
            noise: percentile(&mut self.levels[..500], 80),
            speech: percentile(&mut self.levels[500..1500], 75),
            peak: db(self.peak),
            keys: percentile(&mut self.levels[2000..], 90),
            clipped: self.peak >= 0.999,
        })
    }
}
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub noise: f32,
    pub speech: f32,
    pub peak: f32,
    pub keys: f32,
    pub clipped: bool,
}
impl Report {
    pub fn advice(self) -> Option<&'static str> {
        if self.clipped {
            Some("Пики на пределе. Уменьшите усиление микрофона и повторите тест.")
        } else if self.speech < -58. {
            Some("Голос слишком тихий. Подвиньте микрофон ближе и повторите тест.")
        } else if self.speech - self.noise < 9. {
            Some("Голос сливается с фоном. Уберите источник шума и повторите тест.")
        } else {
            None
        }
    }
    pub fn apply(self, settings: &mut Settings) -> anyhow::Result<()> {
        if let Some(reason) = self.advice() {
            anyhow::bail!(reason)
        }
        let mut s = *settings;
        s.input = (-20. - self.speech).min(-4. - self.peak).clamp(-18., 20.);
        s.gate[0] = (self.noise + s.input + 6.).clamp(-75., -32.);
        s.comp[0] = (self.speech + s.input - 3.).clamp(-35., -10.);
        s.mix = if self.speech - self.keys < 12. || self.speech - self.noise < 18. {
            95.
        } else {
            70.
        };
        s.validate()?;
        *settings = s;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn measure(noise: f32, speech: f32, loud: f32, keys: f32) -> Report {
        let mut meter = Calibration::default();
        for n in (1..=CALIBRATION_FRAMES).rev() {
            let v = match n {
                2001.. => noise,
                1001.. => speech,
                501.. => loud,
                _ => keys,
            };
            if let Some(r) = meter.push(n, &[v; 480]) {
                assert_eq!(n, 1);
                return r;
            }
        }
        unreachable!()
    }
    #[test]
    fn headroom_and_keyboard() {
        let mut s = Settings::default();
        measure(0.001, 0.05, 0.5, 0.001).apply(&mut s).unwrap();
        assert!((s.input - 2.02).abs() < 0.1);
        assert_eq!(s.mix, 70.);
        measure(0.001, 0.05, 0.5, 0.04).apply(&mut s).unwrap();
        assert_eq!(s.mix, 95.);
    }
    #[test]
    fn reject_bad_recordings() {
        for r in [
            measure(0., 0., 0., 0.),
            measure(0.04, 0.05, 0.2, 0.),
            measure(0., 0.1, 1., 0.),
        ] {
            let mut s = Settings::default();
            assert!(r.apply(&mut s).is_err());
            assert!(s == Settings::default());
        }
    }
}
