//! Single-reference streaming experiment. Only enrollment audio reaches train().
use anyhow::{ensure, Result};
use rustfft::{num_complex::Complex32 as C, Fft, FftPlanner};
use std::{path::Path, sync::Arc, time::Instant};

const H: usize = 320;
const N: usize = 2 * H;
const B: usize = H + 1;
type Spectrum = [f32; B];
type Block = [f32; H];

struct Filter {
    atoms: Vec<Spectrum>,
    residual_weight: f32,
    window: [f32; N],
    prev: Block,
    tail: Block,
    fft: Arc<dyn Fft<f32>>,
    inverse: Arc<dyn Fft<f32>>,
    scratch: Vec<C>,
}

fn dot(x: &[f32], y: &[f32]) -> f32 {
    x.iter().zip(y).map(|(a, b)| a * b).sum()
}

impl Filter {
    fn train(reference: &[f32]) -> Result<Self> {
        let mut plan = FftPlanner::new();
        let fft = plan.plan_fft_forward(N);
        let inverse = plan.plan_fft_inverse(N);
        let scratch = vec![
            C::default();
            fft.get_inplace_scratch_len()
                .max(inverse.get_inplace_scratch_len())
        ];
        let mut f = Self {
            atoms: Vec::new(),
            residual_weight: 1.,
            prev: [0.; H],
            tail: [0.; H],
            fft,
            inverse,
            scratch,
            window: std::array::from_fn(|i| {
                (std::f32::consts::PI * (i as f32 + 0.5) / N as f32).sin()
            }),
        };
        let mut rows = Vec::new();
        for frame in reference.windows(N).step_by(H) {
            let mut bins: [C; N] = std::array::from_fn(|i| C::new(frame[i] * f.window[i], 0.));
            f.fft.process_with_scratch(&mut bins, &mut f.scratch);
            let mut row: Spectrum = std::array::from_fn(|i| bins[i].norm());
            let norm = dot(&row, &row).sqrt();
            if norm > 0. {
                for v in &mut row {
                    *v /= norm;
                }
                rows.push((norm, row));
            }
        }
        let max = rows.iter().map(|r| r.0).fold(0., f32::max);
        rows.retain(|(n, _)| *n > 0.03 * max);
        ensure!(rows.len() >= 25, "Too little active enrollment audio");
        // Greedy coverage of normalized spectra, bounded to 128 templates.
        let mut nearest = vec![0f32; rows.len()];
        let mut idx = 0;
        for _ in 0..rows.len().min(128) {
            let atom = rows[idx].1;
            f.atoms.push(atom);
            for (s, (_, row)) in nearest.iter_mut().zip(&rows) {
                *s = s.max(dot(row, &atom));
            }
            idx = nearest
                .iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0;
            if nearest[idx] > 0.9999 {
                break;
            }
        }
        Ok(f)
    }
    fn reset(&mut self) {
        self.prev.fill(0.);
        self.tail.fill(0.);
    }
    // Fit a nonnegative combination of owner templates to each incoming block.
    // Residual energy provides an estimate of previously unseen sounds.
    fn process(&mut self, input: Block, strength: f32) -> Block {
        let mut bins: [C; N] = std::array::from_fn(|i| {
            let x = if i < H { self.prev[i] } else { input[i - H] };
            C::new(x * self.window[i], 0.)
        });
        self.prev = input;
        self.fft.process_with_scratch(&mut bins, &mut self.scratch);
        let mag: Spectrum = std::array::from_fn(|i| bins[i].norm());
        let mut residual = mag;
        for _ in 0..5 {
            let mut best = 0.;
            let mut selected = 0;
            for (i, atom) in self.atoms.iter().enumerate() {
                let score = dot(&residual, atom);
                if score > best {
                    best = score;
                    selected = i;
                }
            }
            if best < 1e-6 {
                break;
            }
            for (r, v) in residual.iter_mut().zip(&self.atoms[selected]) {
                *r -= best * v;
            }
        }
        for i in 0..B {
            let wanted = (mag[i] - residual[i]).max(0.);
            let other = self.residual_weight * residual[i].max(0.);
            let mask = wanted * wanted / (wanted * wanted + other * other + 1e-12);
            bins[i] *= 1. - strength * (1. - mask);
            if i > 0 && i < H {
                bins[N - i] = bins[i].conj();
            }
        }
        self.inverse
            .process_with_scratch(&mut bins, &mut self.scratch);
        std::array::from_fn(|i| {
            let y = self.tail[i] + bins[i].re * self.window[i] / N as f32;
            self.tail[i] = bins[i + H].re * self.window[i + H] / N as f32;
            y
        })
    }
}

fn read(path: &Path) -> Result<Vec<f32>> {
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    ensure!(
        spec.channels == 1
            && spec.sample_rate == 16000
            && spec.bits_per_sample == 16
            && spec.sample_format == hound::SampleFormat::Int,
        "Expected mono 16 kHz PCM16"
    );
    let mut data = wav
        .samples::<i16>()
        .take(480000)
        .map(|s| s.map(f32::from))
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(data.len() >= 16000, "Need at least one second");
    let mean = data.iter().sum::<f32>() / data.len() as f32;
    for v in &mut data {
        *v -= mean;
    }
    let rms = (dot(&data, &data) / data.len() as f32).sqrt();
    ensure!(rms >= 1., "Silent input");
    for v in &mut data {
        *v /= rms;
    }
    Ok(data)
}

fn run(f: &mut Filter, x: &[f32], strength: f32) -> (Vec<f32>, Vec<f64>) {
    f.reset();
    let mut out = Vec::new();
    let mut times = Vec::new();
    for chunk in x.chunks(H).chain(std::iter::once(&[][..])) {
        let mut block = [0.; H];
        block[..chunk.len()].copy_from_slice(chunk);
        let start = Instant::now();
        let y = f.process(block, strength);
        times.push(start.elapsed().as_secs_f64() * 1000.);
        out.extend(y);
    }
    (out[H..H + x.len()].to_vec(), times)
}
fn score(y: &[f32], x: &[f32]) -> f32 {
    let alpha = dot(x, y) / dot(x, x);
    let error: f32 = y.iter().zip(x).map(|(v, s)| (v - alpha * s).powi(2)).sum();
    10. * ((alpha * alpha * dot(x, x) + 1e-10) / (error + 1e-10)).log10()
}
fn gain(y: &[f32], x: &[f32]) -> f32 {
    10. * (dot(y, y) / dot(x, x)).max(1e-12).log10()
}
fn level_pair(x: &[f32], y: &[f32], db: f32) -> Result<(Vec<f32>, Vec<f32>)> {
    let n = x.len().min(y.len());
    let norm = |a: &[f32]| (dot(&a[..n], &a[..n]) / n as f32).sqrt();
    let (a, b) = (norm(x), norm(y));
    ensure!(a > 0. && b > 0., "Silent overlap");
    let ratio = 10f32.powf(db / 20.);
    let mut clean: Vec<_> = x[..n].iter().map(|v| v / a).collect();
    let mut mix: Vec<_> = clean
        .iter()
        .zip(y)
        .map(|(v, w)| v + w / b * ratio)
        .collect();
    let peak = mix.iter().map(|v| v.abs()).fold(0., f32::max);
    ensure!(peak > 0., "Cancelled mixture");
    for v in clean.iter_mut().chain(&mut mix) {
        *v *= 0.9 / peak;
    }
    Ok((clean, mix))
}
fn main() -> Result<()> {
    let levels = std::env::args_os().nth(1).is_some_and(|a| a == "--levels");
    let paths = std::env::args_os()
        .skip(1 + usize::from(levels))
        .map(std::fs::canonicalize)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(
        paths.len() == 3 && paths[0] != paths[1] && paths[0] != paths[2] && paths[1] != paths[2],
        "Usage: owner_lab REF.wav OWNER_TEST.wav OTHER_TEST.wav (three different files)"
    );
    let mut f = Filter::train(&read(&paths[0])?)?;
    let x = read(&paths[1])?;
    let other = read(&paths[2])?;
    let prefix = if levels { "model,other_db" } else { "mode" };
    println!(
        "{prefix},before_db,after_db,delta_db,solo_si_sdr_db,solo_gain_db,other_gain_db,p99_ms,rtf"
    );
    let levels_db: &[i32] = if levels { &[0, -6, 6] } else { &[0] };
    for (mode, weight) in [("gentle", 1.), ("strong", 2.)] {
        f.residual_weight = weight;
        let (solo, _) = run(&mut f, &x, 0.85);
        let (leak, _) = run(&mut f, &other, 0.85);
        for db in levels_db {
            let (clean, mix) = if levels {
                level_pair(&x, &other, *db as f32)?
            } else {
                let n = x.len().min(other.len());
                (
                    x[..n].to_vec(),
                    x.iter().zip(&other).map(|(a, b)| a + b).collect(),
                )
            };
            let before = score(&mix, &clean);
            let name = if levels {
                format!("{mode},{db}")
            } else {
                mode.to_owned()
            };
            let (out, mut times) = run(&mut f, &mix, 0.85);
            times.sort_unstable_by(f64::total_cmp);
            let after = score(&out, &clean);
            let p99 = times[(times.len() * 99).div_ceil(100) - 1];
            let rtf = times.iter().sum::<f64>() * 16. / mix.len() as f64;
            println!(
                "{name},{before:.2},{after:.2},{:.2},{:.2},{:.2},{:.2},{p99:.3},{rtf:.4}",
                after - before,
                score(&solo, &x),
                gain(&solo, &x),
                gain(&leak, &other)
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn signal(freq: f32) -> Vec<f32> {
        (0..16037)
            .map(|i| (i as f32 * freq * std::f32::consts::TAU / 16000.).sin())
            .collect()
    }
    #[test]
    fn levels_match_after_trimming() {
        let x = signal(250.);
        let y = signal(1200.);
        for db in [-6., 0., 6.] {
            let (clean, mix) = level_pair(&x, &y[..10001], db).unwrap();
            let other: Vec<_> = mix.iter().zip(&clean).map(|(a, b)| a - b).collect();
            assert!((gain(&other, &clean) - db).abs() < 0.01);
        }
        assert!(level_pair(&x, &[0.; 20], 0.).is_err());
    }
    #[test]
    fn reconstruction_and_reset() {
        let x = signal(250.);
        let mut f = Filter::train(&x).unwrap();
        let (y, _) = run(&mut f, &x, 0.);
        assert_eq!(y.len(), x.len());
        assert!(x.iter().zip(&y).all(|(a, b)| (a - b).abs() < 1e-5));
        assert!(run(&mut f, &[0.; 721], 0.85).0.iter().all(|v| *v == 0.));
        assert!(Filter::train(&[0.; 16000]).is_err());
    }
    #[test]
    fn unseen_tone() {
        let x = signal(250.);
        let other = signal(1200.);
        let mut f = Filter::train(&x).unwrap();
        assert!(gain(&run(&mut f, &other, 0.85).0, &other) < -12.);
        assert!(gain(&run(&mut f, &x, 0.85).0, &x) > -1.);
    }
}
