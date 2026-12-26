//! Streaming Scicom 10M INT8. The 16 kHz API consumes one 10 ms hop.
//! Enrollment and the attention cache belong to one stream only.
use anyhow::{ensure, Context, Result};
use ort::{
    session::{Session, SessionInputValue},
    value::TensorRef,
};
use rustfft::{num_complex::Complex32 as C, Fft, FftPlanner};
use std::{path::Path, sync::Arc};

const H: usize = 160;
const N: usize = 320;
const B: usize = 161;
const R: usize = 999;
const HEADS: usize = 4;
const D: usize = 64;
const L: usize = 6;
pub type VoiceBlock = [f32; H];

fn session(path: &Path) -> Result<Session> {
    Session::builder()?
        .with_intra_threads(1)?
        .with_inter_threads(1)?
        .commit_from_file(path)
        .with_context(|| format!("Не удалось открыть {}", path.display()))
}

struct Transform {
    fft: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    scratch: Vec<C>,
    window: [f32; N],
}
impl Transform {
    fn new() -> Self {
        let mut plan = FftPlanner::new();
        let fft = plan.plan_fft_forward(N);
        let inv = plan.plan_fft_inverse(N);
        let scratch = vec![
            C::default();
            fft.get_inplace_scratch_len()
                .max(inv.get_inplace_scratch_len())
        ];
        let window =
            std::array::from_fn(|i| (std::f64::consts::PI * i as f64 / N as f64).sin() as f32);
        Self {
            fft,
            inv,
            scratch,
            window,
        }
    }
    fn analyze(&mut self, prev: &VoiceBlock, next: &VoiceBlock) -> [C; N] {
        let mut bins = std::array::from_fn(|i| {
            C::new(
                self.window[i] * if i < H { prev[i] } else { next[i - H] },
                0.,
            )
        });
        self.fft.process_with_scratch(&mut bins, &mut self.scratch);
        bins
    }
    fn embed(&mut self, path: &Path, reference: &[f32]) -> Result<Vec<f32>> {
        ensure!(
            (16000..=480000).contains(&reference.len()) && reference.iter().all(|v| v.is_finite()),
            "Нужен образец голоса от 1 до 30 секунд"
        );
        let frames = reference.len().div_ceil(H) + 1;
        let mut logpow = Vec::with_capacity(frames * B);
        let mut mask = vec![0f32; frames];
        mask[..reference.len() / H].fill(1.);
        let mut prev = [0.; H];
        for chunk in reference.chunks(H).chain(std::iter::once(&[][..])) {
            let mut next = [0.; H];
            next[..chunk.len()].copy_from_slice(chunk);
            let bins = self.analyze(&prev, &next);
            logpow.extend(bins[..B].iter().map(|z| (z.norm_sqr() + 1e-8).ln()));
            prev = next;
        }
        let mut encoder = session(&path.join("enroll.onnx"))?;
        let output = encoder.run(ort::inputs![
            TensorRef::from_array_view(([1, frames, B], logpow.as_slice()))?,
            TensorRef::from_array_view(([1, frames], mask.as_slice()))?
        ])?;
        let emb = output[0].try_extract_tensor::<f32>()?.1;
        ensure!(
            emb.len() == 256 && emb.iter().all(|v| v.is_finite()),
            "Некорректный образец голоса"
        );
        Ok(emb.to_vec())
    }
}

pub struct VoiceIsolator {
    session: Session,
    transform: Transform,
    emb: Vec<f32>,
    rings: Vec<Vec<f32>>,
    states: Vec<Vec<f32>>,
    prev: VoiceBlock,
    tail: VoiceBlock,
    t: u64,
    inv_freq: [f64; 32],
}
impl VoiceIsolator {
    /// Load on a background worker. Input is mono 16 kHz floating point PCM.
    pub fn enroll(reference: &[f32]) -> Result<Self> {
        let path = crate::model_directory()?.join("voice");
        let mut transform = Transform::new();
        let emb = transform.embed(&path, reference)?;
        let session = session(&path.join("step.onnx"))?;
        ensure!(
            session.inputs.len() == 24 && session.outputs.len() == 10,
            "Неожиданная версия модели изоляции"
        );
        Ok(Self {
            session,
            transform,
            emb,
            rings: vec![vec![0.; HEADS * R * D]; L * 2],
            states: (0..6)
                .map(|i| vec![0.; if i < 4 { 4096 } else { 256 }])
                .collect(),
            prev: [0.; H],
            tail: [0.; H],
            t: 0,
            inv_freq: std::array::from_fn(|i| 10000f64.powf(-(i as f64) / 32.)),
        })
    }
    pub fn process(&mut self, input: &VoiceBlock) -> Result<VoiceBlock> {
        ensure!(input.iter().all(|x| x.is_finite()), "Некорректный звук");
        let mut bins = self.transform.analyze(&self.prev, input);
        let re: [f32; B] = std::array::from_fn(|i| bins[i].re);
        let im: [f32; B] = std::array::from_fn(|i| bins[i].im);
        let mut cos = [0f32; 32];
        let mut sin = [0f32; 32];
        for i in 0..32 {
            let (s, c) = (self.t as f64 * self.inv_freq[i]).sin_cos();
            cos[i] = c as f32;
            sin[i] = s as f32;
        }
        // Every slot is valid once the ring is full. The last column is the current hop.
        let mut bias = [0f32; R + 1];
        bias[(self.t.min(R as u64) as usize)..R].fill(-1e9);
        let mut feed: Vec<SessionInputValue<'_>> = Vec::with_capacity(24);
        for values in [&re, &im] {
            feed.push(TensorRef::from_array_view(([1, 1, B], values.as_slice()))?.into());
        }
        feed.push(TensorRef::from_array_view(([1, 256], self.emb.as_slice()))?.into());
        for values in [&cos, &sin] {
            feed.push(TensorRef::from_array_view(([1, 32], values.as_slice()))?.into());
        }
        feed.push(TensorRef::from_array_view(([1, 1, 1, R + 1], bias.as_slice()))?.into());
        for ring in &self.rings {
            feed.push(TensorRef::from_array_view(([1, HEADS, R, D], ring.as_slice()))?.into());
        }
        for (i, state) in self.states.iter().enumerate() {
            let shape = if i < 4 { [1, 32, 128] } else { [1, 1, 256] };
            feed.push(TensorRef::from_array_view((shape, state.as_slice()))?.into());
        }
        let out = self.session.run(feed.as_slice())?;
        drop(feed);
        let real = out[0].try_extract_tensor::<f32>()?.1;
        let imag = out[1].try_extract_tensor::<f32>()?.1;
        ensure!(real.len() == B && imag.len() == B, "Invalid voice spectrum");
        let slot = (self.t % R as u64) as usize;
        for kind in 0..2 {
            let new = out[2 + kind].try_extract_tensor::<f32>()?.1;
            ensure!(new.len() == L * HEADS * D, "Invalid voice cache");
            for (i, head) in new.as_chunks::<D>().0.iter().enumerate() {
                let start = (i % HEADS * R + slot) * D;
                self.rings[2 * (i / HEADS) + kind][start..start + D].copy_from_slice(head);
            }
        }
        for (i, state) in self.states.iter_mut().enumerate() {
            let data = out[4 + i].try_extract_tensor::<f32>()?.1;
            ensure!(data.len() == state.len(), "Invalid voice state");
            state.copy_from_slice(data);
        }
        for i in 0..B {
            bins[i] = C::new(real[i], imag[i]);
            if i > 0 && i < H {
                bins[N - i] = bins[i].conj();
            }
        }
        self.transform
            .inv
            .process_with_scratch(&mut bins, &mut self.transform.scratch);
        let output: VoiceBlock = std::array::from_fn(|i| {
            let y = self.tail[i] + bins[i].re * self.transform.window[i] / N as f32;
            self.tail[i] = bins[i + H].re * self.transform.window[i + H] / N as f32;
            y
        });
        ensure!(output.iter().all(|v| v.is_finite()), "Сбой изоляции голоса");
        self.prev = *input;
        self.t += 1;
        Ok(output)
    }
}
