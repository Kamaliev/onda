//! Session-local enrollment. Only progress and a possible failure cross IPC.
use crate::speaker::SpeakerCheck;
use anyhow::{ensure, Context, Result};
use onda_core::{
    rms,
    voice::{VoiceBlock, VoiceIsolator},
    Frame,
};
use serde::{Deserialize, Serialize};
use std::sync::mpsc::{self, Receiver, TryRecvError};

pub const LENGTH: usize = 600;
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Stage {
    #[default]
    Off,
    Capture(usize),
    Loading,
    On,
}
impl Stage {
    pub fn preparing(self) -> bool {
        matches!(self, Self::Capture(_) | Self::Loading)
    }
}

// 7.2 kHz low-pass at 48 kHz. Each 97-tap filter adds one millisecond.
// Preserve the preceding frame's last 96 samples across callbacks.
struct Rate {
    taps: [f32; 97],
    history: [f32; 96],
}
impl Default for Rate {
    fn default() -> Self {
        let mut taps = std::array::from_fn(|i| {
            let x = i as f64 - 48.;
            let a = std::f64::consts::PI * x;
            let sinc = if i == 48 { 0.3 } else { (0.3 * a).sin() / a };
            (sinc * (0.42 + 0.5 * (a / 48.).cos() + 0.08 * (a / 24.).cos())) as f32
        });
        let total: f32 = taps.iter().sum();
        for t in &mut taps {
            *t /= total;
        }
        Self {
            taps,
            history: [0.; 96],
        }
    }
}
impl Rate {
    fn down(&mut self, frame: &Frame) -> VoiceBlock {
        let mut data = [0.; 576];
        data[..96].copy_from_slice(&self.history);
        data[96..].copy_from_slice(frame);
        self.history.copy_from_slice(&frame[384..]);
        std::array::from_fn(|i| {
            self.taps
                .iter()
                .zip(&data[3 * i..])
                .map(|(h, x)| h * x)
                .sum()
        })
    }
    fn up(&mut self, block: &VoiceBlock) -> Frame {
        let mut data = [0.; 192];
        data[..32].copy_from_slice(&self.history[..32]);
        data[32..].copy_from_slice(block);
        self.history[..32].copy_from_slice(&block[128..]);
        std::array::from_fn(|i| {
            3. * self.taps[i % 3..]
                .iter()
                .step_by(3)
                .enumerate()
                .map(|(j, h)| h * data[32 + i / 3 - j])
                .sum::<f32>()
        })
    }
}

struct Session {
    iso: VoiceIsolator,
    check: Option<SpeakerCheck>,
}
impl Session {
    fn prepare(reference: &[f32], strict: bool) -> Result<Box<Self>> {
        ensure!(
            reference.iter().all(|v| v.is_finite()),
            "Проверьте сигнал микрофона"
        );
        let levels: Vec<_> = reference
            .as_chunks::<160>()
            .0
            .iter()
            .map(|b| rms(b))
            .collect();
        ensure!(
            levels.iter().filter(|&&v| v > 0.003).count() >= 150,
            "Слишком тихо. Говорите не менее двух секунд и повторите запись."
        );
        let mut sorted = levels.clone();
        sorted.sort_unstable_by(f32::total_cmp);
        ensure!(
            sorted[sorted.len() * 9 / 10] > sorted[sorted.len() / 10] * 1.8,
            "Уровень почти не меняется. Уберите постоянный шум и прочитайте фразу с паузами."
        );
        let iso = VoiceIsolator::enroll(reference)?;
        let check = if strict {
            Some(SpeakerCheck::new(reference)?)
        } else {
            None
        };
        Ok(Box::new(Self { iso, check }))
    }
}

#[derive(Default)]
pub struct Worker {
    epoch: u64,
    reference: Vec<f32>,
    pending: Option<Receiver<Result<Box<Session>>>>,
    pub strict: bool,
    clipped: usize,
    active: Option<Box<Session>>,
    down: Rate,
    up: Rate,
}
impl Worker {
    pub fn disable_check(&mut self) {
        if let Some(session) = self.active.as_mut() {
            session.check = None;
        }
    }
    pub fn attenuating(&self) -> bool {
        self.active
            .as_ref()
            .and_then(|s| s.check.as_ref())
            .is_some_and(SpeakerCheck::attenuating)
    }
    fn release(&mut self) {
        if let Some(model) = self.active.take() {
            let _ = std::thread::Builder::new()
                .name("voice-release".into())
                .spawn(move || drop(model));
        }
        self.pending = None;
        self.reference = Vec::new();
    }
    pub fn process(&mut self, epoch: u64, stage: Stage, x: &mut Frame) -> Result<Stage> {
        if self.epoch != epoch {
            self.release();
            self.down = Rate::default();
            self.up = Rate::default();
            self.epoch = epoch;
        }
        match stage {
            Stage::Off => Ok(Stage::Off),
            Stage::Capture(left) => {
                if left == LENGTH {
                    self.clipped = 0;
                    self.reference = Vec::with_capacity(LENGTH * 160);
                }
                self.clipped += x.iter().filter(|v| v.abs() >= 0.999).count();
                self.reference.extend(self.down.down(x));
                x.fill(0.);
                if left > 1 {
                    return Ok(Stage::Capture(left - 1));
                }
                self.down = Rate::default();
                let reference = std::mem::take(&mut self.reference);
                ensure!(
                    self.clipped < 48,
                    "Перегрузка микрофона. Уменьшите усиление и повторите запись."
                );
                let strict = self.strict;
                let (tx, rx) = mpsc::sync_channel(1);
                std::thread::Builder::new()
                    .name("voice-enroll".into())
                    .spawn(move || {
                        let result = Session::prepare(&reference, strict);
                        let _ = tx.send(result);
                    })?;
                self.pending = Some(rx);
                Ok(Stage::Loading)
            }
            Stage::Loading => {
                x.fill(0.);
                match self.pending.as_ref().context("Нет образца")?.try_recv() {
                    Err(TryRecvError::Empty) => Ok(Stage::Loading),
                    result => {
                        self.pending = None;
                        self.active = Some(result.context("Подготовка прервана")??);
                        Ok(Stage::On)
                    }
                }
            }
            Stage::On => {
                let block = self.down.down(x);
                let session = self.active.as_mut().context("Потерян образец голоса")?;
                let mut isolated = session.iso.process(&block)?;
                if let Some(check) = session.check.as_mut() {
                    check.apply(&block, &mut isolated)?;
                }
                *x = self.up.up(&isolated);
                Ok(Stage::On)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tone(freq: f32) -> Frame {
        std::array::from_fn(|i| 0.1 * (std::f32::consts::TAU * freq * i as f32 / 48000.).sin())
    }
    #[test]
    fn filter_preserves_speech_rejects_aliases() {
        let mut down = Rate::default();
        let mut up = Rate::default();
        let x = tone(1000.);
        up.up(&down.down(&x));
        let out = up.up(&down.down(&x));
        assert!(out.iter().zip(x).all(|(a, b)| (a - b).abs() < 0.0002));
        let high = tone(12000.);
        down.down(&high);
        assert!(rms(&down.down(&high)) < 0.0001);
        // The narrow low-pass spreads an impulse over multiple samples.
        // Check the position of its peak and the integrated gain.
        let mut down = Rate::default();
        let mut up = Rate::default();
        let mut impulse = [0.; 480];
        impulse[420] = 1.;
        let head = up.up(&down.down(&impulse));
        let tail = up.up(&down.down(&[0.; 480]));
        let response: Vec<_> = head.into_iter().chain(tail).collect();
        let peak = response
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap()
            .0;
        assert_eq!(peak, 420 + 96);
        assert!((response.iter().sum::<f32>() - 1.).abs() < 0.001);
    }
    #[test]
    fn cancel_drops_reference_and_silences_enrollment() {
        let mut w = Worker::default();
        let mut x = tone(600.);
        assert_eq!(
            w.process(1, Stage::Capture(LENGTH), &mut x).unwrap(),
            Stage::Capture(LENGTH - 1)
        );
        assert_eq!(x, [0.; 480]);
        assert_eq!(w.reference.len(), 160);
        w.process(2, Stage::Off, &mut x).unwrap();
        assert_eq!(w.reference.capacity(), 0);
    }
    #[test]
    fn silent_sample_is_rejected() {
        let mut w = Worker::default();
        let mut x = [0.; 480];
        for left in (1..=LENGTH).rev() {
            w.process(1, Stage::Capture(left), &mut x).unwrap();
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let r = w.process(1, Stage::Loading, &mut x);
            if let Err(e) = r {
                assert!(e.to_string().contains("тихо"));
                break;
            }
            assert_eq!(r.unwrap(), Stage::Loading);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(w.active.is_none());
    }
    #[test]
    fn rejects_steady_noise_and_clipping() {
        assert!(Session::prepare(&vec![0.05; 96000], false).is_err());
        let mut w = Worker::default();
        assert!(w.process(1, Stage::Capture(1), &mut [1.; 480]).is_err());
    }
    #[test]
    fn full_session() {
        let mut w = Worker {
            strict: true,
            ..Default::default()
        };
        let mut stage = Stage::Capture(LENGTH);
        for i in 0..LENGTH {
            let mut x = if i % 100 < 25 { [0.; 480] } else { tone(500.) };
            stage = w.process(1, stage, &mut x).unwrap();
            assert_eq!(x, [0.; 480]);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while stage == Stage::Loading {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(5));
            stage = w.process(1, stage, &mut tone(500.)).unwrap();
        }
        assert_eq!(stage, Stage::On);
        let mut x = tone(500.);
        w.process(1, stage, &mut x).unwrap();
        assert!(x.iter().all(|v| v.is_finite()));
        w.process(2, Stage::Off, &mut x).unwrap();
        assert!(w.active.is_none());
    }
}
