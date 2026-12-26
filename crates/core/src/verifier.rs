//! CPU-only WeSpeaker verification. Run outside the real-time processing thread.
use anyhow::{ensure, Result};
use ort::{session::Session, value::TensorRef};
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::sync::Arc;

const BANDS: usize = 80;
const WINDOW: usize = 400;
const HOP: usize = 160;

struct Encoder {
    model: Session,
    fft: Arc<dyn Fft<f32>>,
    window: [f32; WINDOW],
    filters: Vec<Vec<(usize, f32)>>,
    scratch: Vec<Complex32>,
}

impl Encoder {
    fn new() -> Result<Self> {
        let model = Session::builder()?
            .with_intra_threads(1)?
            .with_inter_threads(1)?
            .commit_from_file(crate::model_directory()?.join("voice/verify.onnx"))?;
        let fft = FftPlanner::new().plan_fft_forward(512);
        let scratch = vec![Complex32::default(); fft.get_inplace_scratch_len()];
        let window = std::array::from_fn(|i| {
            let angle = std::f32::consts::TAU * i as f32 / (WINDOW - 1) as f32;
            (0.5 - 0.5 * angle.cos()).powf(0.85)
        });
        let mel = |hz: f32| (1. + hz / 700.).ln();
        let delta = (mel(8000.) - mel(20.)) / (BANDS + 1) as f32;
        let filters = (1..=BANDS)
            .map(|k| {
                let center = mel(20.) + delta * k as f32;
                (0..256)
                    .filter_map(|i| {
                        let weight = 1. - (mel(i as f32 * 31.25) - center).abs() / delta;
                        (weight > 0.).then_some((i, weight))
                    })
                    .collect()
            })
            .collect();
        Ok(Self {
            model,
            fft,
            window,
            filters,
            scratch,
        })
    }
    fn encode(&mut self, signal: &[f32]) -> Result<[f32; 256]> {
        ensure!(
            (6400..=160000).contains(&signal.len()) && signal.iter().all(|v| v.is_finite()),
            "Неверная длина или формат записи"
        );
        let frames = (signal.len() - WINDOW) / HOP + 1;
        let mut features = vec![0f32; frames * BANDS];
        let mut means = [0f32; BANDS];
        for (frame, row) in signal
            .windows(WINDOW)
            .step_by(HOP)
            .zip(features.as_chunks_mut::<BANDS>().0)
        {
            let mut bins = [Complex32::default(); 512];
            let dc = frame.iter().sum::<f32>() / WINDOW as f32;
            let mut prev = frame[0] - dc;
            for (i, &sample) in frame.iter().enumerate() {
                let x = sample - dc;
                bins[i].re = (x - 0.97 * prev) * self.window[i] * 32768.;
                prev = x;
            }
            self.fft.process_with_scratch(&mut bins, &mut self.scratch);
            for (k, filter) in self.filters.iter().enumerate() {
                row[k] = filter
                    .iter()
                    .map(|&(i, w)| bins[i].norm_sqr() * w)
                    .sum::<f32>()
                    .max(1e-7)
                    .ln();
                means[k] += row[k] / frames as f32;
            }
        }
        for (x, m) in features.iter_mut().zip(means.iter().cycle()) {
            *x -= m;
        }
        let output = self.model.run(ort::inputs![TensorRef::from_array_view((
            [1, frames, BANDS],
            features.as_slice()
        ))?])?;
        let v = output[0].try_extract_tensor::<f32>()?.1;
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        ensure!(
            v.len() == 256 && norm.is_finite() && norm > 0.,
            "Не удалось сравнить голос"
        );
        Ok(std::array::from_fn(|i| v[i] / norm))
    }
}
pub struct SpeakerVerifier {
    encoder: Encoder,
    owner: [f32; 256],
}
impl SpeakerVerifier {
    /// Floating point 16 kHz mono samples. Retains only the speaker vector.
    pub fn enroll(reference: &[f32]) -> Result<Self> {
        let mut encoder = Encoder::new()?;
        let owner = encoder.encode(reference)?;
        Ok(Self { encoder, owner })
    }
    pub fn similarity(&mut self, signal: &[f32]) -> Result<f32> {
        let probe = self.encoder.encode(signal)?;
        Ok(probe.iter().zip(self.owner).map(|(x, y)| x * y).sum())
    }
}

/// 10 ms control frames. Avoid hard cuts, hold through short dips in confidence.
pub struct SpeechGain {
    gain: f32,
    target: f32,
    misses: usize,
}
impl Default for SpeechGain {
    fn default() -> Self {
        Self {
            gain: 1.,
            target: 1.,
            misses: 0,
        }
    }
}
impl SpeechGain {
    pub fn observe(&mut self, similarity: f32) {
        if similarity >= 0.39 {
            self.target = 1.;
            self.misses = 0;
        } else if similarity < 0.33 {
            self.misses += 1;
            if self.misses >= 2 || similarity < 0.21 {
                self.target = 0.045;
            }
        } else {
            self.misses = 0;
        }
    }
    pub fn apply(&mut self, block: &mut crate::voice::VoiceBlock) {
        let rate = if self.target > self.gain {
            0.016
        } else {
            0.002
        };
        for v in block {
            self.gain += (self.target - self.gain) * rate;
            *v *= self.gain;
        }
    }
    pub fn attenuating(&self) -> bool {
        self.target < 1.
    }
}
#[test]
fn rejects_persistent_mismatch_and_recovers() {
    let mut gain = SpeechGain::default();
    gain.observe(0.29);
    assert!(!gain.attenuating());
    gain.observe(0.31);
    assert!(gain.attenuating());
    for _ in 0..15 {
        gain.apply(&mut [1.; 160]);
    }
    assert!(gain.gain < 0.06);
    gain.observe(0.6);
    gain.apply(&mut [1.; 160]);
    assert!(gain.gain > 0.9);
}

/// Only verify when the separator mostly passed a single voice through.
/// Compare against the previous dry hop to account for Scicom's 10 ms delay.
pub struct MatchWindow {
    prev: crate::voice::VoiceBlock,
    samples: Vec<f32>,
    energy: [(f32, f32); 80],
    count: usize,
    reset: usize,
    protect_until: usize,
    gain: SpeechGain,
}
impl Default for MatchWindow {
    fn default() -> Self {
        Self {
            prev: [0.; 160],
            samples: vec![0.; 12800],
            energy: [(0., 0.); 80],
            count: 0,
            reset: 0,
            protect_until: 0,
            gain: SpeechGain::default(),
        }
    }
}
impl MatchWindow {
    pub fn attenuating(&self) -> bool {
        self.gain.attenuating()
    }
    pub fn observe(&mut self, at: usize, score: f32) {
        if at > self.reset && at <= self.count && self.count - at < 25 {
            // Do not mistake a short pause or a quiet ending for a speaker change.
            if score >= 0.46 {
                self.protect_until = at + 80;
            }
            if at >= self.protect_until || score >= 0.39 {
                self.gain.observe(score);
            }
        }
    }
    /// Reuse a caller-owned buffer. Return the timestamp for a new job, if any.
    pub fn process(
        &mut self,
        raw: &crate::voice::VoiceBlock,
        out: &mut crate::voice::VoiceBlock,
        buffer: Option<&mut Vec<f32>>,
    ) -> Option<usize> {
        let idx = self.count % 80;
        let pos = idx * 160;
        self.samples[pos..pos + 160].copy_from_slice(&self.prev);
        let dry = self.prev.iter().map(|x| x * x).sum::<f32>();
        let removed = self
            .prev
            .iter()
            .zip(out.iter())
            .map(|(x, y)| (x - y).powi(2))
            .sum::<f32>();
        self.energy[idx] = (dry, removed);
        self.prev = *raw;
        self.count += 1;
        let (total, residual) = self
            .energy
            .iter()
            .fold((0., 0.), |(a, b), (x, y)| (a + x, b + y));
        let check = total > 0.0128 && residual < total * 0.10;
        if !check {
            self.gain.observe(1.);
            self.reset = self.count;
        }
        self.gain.apply(out);
        let buf = buffer?;
        // While a confirmed owner is protected, mismatches cannot change
        // the gain. Restore the 150 ms cadence before protection expires.
        let stride = if self.count + 15 < self.protect_until {
            30
        } else {
            15
        };
        if !check || self.count < 45 || !self.count.is_multiple_of(stride) {
            return None;
        }
        buf.clear();
        let end = pos + 160;
        if self.count >= 80 {
            buf.extend_from_slice(&self.samples[end..]);
        }
        buf.extend_from_slice(&self.samples[..end]);
        Some(self.count)
    }
}
#[test]
fn separation_cancels_stale_mismatch() {
    let mut m = MatchWindow::default();
    let mut job = Vec::new();
    for _ in 0..60 {
        m.process(&[0.1; 160], &mut [0.1; 160], Some(&mut job));
    }
    assert_eq!(job.len(), 9600);
    m.observe(60, 0.);
    assert!(m.attenuating());
    for _ in 0..12 {
        m.process(&[0.1; 160], &mut [0.; 160], None);
    }
    m.observe(60, 0.);
    assert!(!m.attenuating());
}

#[test]
fn hold_owner_through_brief_uncertainty() {
    let mut m = MatchWindow::default();
    for _ in 0..45 {
        m.process(&[0.1; 160], &mut [0.1; 160], None);
    }
    m.observe(45, 0.65);
    for _ in 0..5 {
        for _ in 0..15 {
            m.process(&[0.1; 160], &mut [0.1; 160], None);
        }
        m.observe(m.count, 0.15);
        assert!(!m.attenuating());
    }
    for _ in 0..15 {
        m.process(&[0.1; 160], &mut [0.1; 160], None);
    }
    m.observe(m.count, 0.15);
    assert!(m.attenuating());
}

#[test]
fn confirmed_owner_reduces_checks_only_during_protection() {
    let mut m = MatchWindow::default();
    let mut jobs = Vec::new();
    let mut buf = Vec::new();
    for i in 1..=150 {
        if let Some(at) = m.process(&[0.1; 160], &mut [0.1; 160], Some(&mut buf)) {
            jobs.push(at);
        }
        if i == 45 {
            m.observe(i, 0.65);
        }
    }
    assert_eq!(jobs, [45, 60, 90, 120, 135, 150]);
}
