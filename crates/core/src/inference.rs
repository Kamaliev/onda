use crate::Frame;
use crate::Mode;
use anyhow::{Context, Result};
use ort::{session::Session, value::TensorRef};
use rustfft::{num_complex::Complex32 as C, Fft, FftPlanner};
use std::sync::Arc;
pub enum Model {
    Eco(Box<nnnoiseless::DenoiseState<'static>>),
    Net(Box<Net>),
}
struct Silence {
    vad: Box<nnnoiseless::DenoiseState<'static>>,
    quiet: u8,
    warm: u8,
    delayed: [Frame; 4],
}
impl Default for Silence {
    fn default() -> Self {
        Self {
            vad: nnnoiseless::DenoiseState::new(),
            quiet: 0,
            warm: 0,
            delayed: [[0.; 480]; 4],
        }
    }
}
impl Silence {
    // RNNoise delays by one frame, DPDFNet by five. Keep their timelines aligned.
    fn observe(&mut self, input: &Frame) -> (Frame, bool) {
        let mut eco = [0.; 480];
        let probability = self.vad.process_frame(&mut eco, &input.map(|v| v * 32768.));
        let out = self.delayed[0];
        self.delayed.rotate_left(1);
        self.delayed[3] = eco.map(|v| v / 32768.);
        if probability < 0.15 && crate::peak(input) < 0.002 {
            self.quiet = self.quiet.saturating_add(1);
        } else {
            self.quiet = 0;
        }
        let idle = self.quiet >= 40;
        if idle {
            self.warm = 5;
        }
        (out, idle)
    }
}
pub struct Net {
    silence: Silence,
    session: Session,
    state: Vec<f32>,
    shape: Vec<i64>,
    fft: Arc<dyn Fft<f32>>,
    inv: Arc<dyn Fft<f32>>,
    window: [f32; 960],
    tail: Frame,
    scratch: Vec<C>,
}
impl Model {
    pub fn load(mode: Mode, dir: &std::path::Path) -> Result<Self> {
        if mode == Mode::Eco {
            return Ok(Self::Eco(nnnoiseless::DenoiseState::new()));
        }
        let file = format!(
            "dpdfnet{}_48khz_hr.onnx",
            if mode == Mode::Balanced { 2 } else { 8 }
        );
        let path = dir.join(file);
        let session = Session::builder()?
            .with_intra_threads(1)?
            .with_inter_threads(1)?
            .commit_from_file(&path)
            .with_context(|| format!("Не удалось открыть {}", path.display()))?;
        let meta = session.metadata()?;
        let get = |key| meta.custom(key)?.context("DPDFNet metadata");
        let mut state = vec![0.; get("state_size")?.parse()?];
        for (i, s) in format!("{},{}", get("erb_norm_init")?, get("spec_norm_init")?)
            .split(',')
            .filter(|s| !s.is_empty())
            .enumerate()
        {
            *state.get_mut(i).context("Invalid normalization state")? = s.parse()?
        }
        drop(meta);
        anyhow::ensure!(
            session.inputs.len() == 2 && session.outputs.len() == 2,
            "Expected a streaming DPDFNet model"
        );
        let mut shape = session.inputs[1]
            .input_type
            .tensor_shape()
            .context("Expected a state tensor")?
            .to_vec();
        for d in &mut shape {
            if *d < 0 {
                *d = 1
            }
        }
        let mut plan = FftPlanner::new();
        let fft = plan.plan_fft_forward(960);
        let inv = plan.plan_fft_inverse(960);
        let scratch = vec![
            C::default();
            fft.get_inplace_scratch_len()
                .max(inv.get_inplace_scratch_len())
        ];
        let window = std::array::from_fn(|i| {
            let p = std::f32::consts::PI;
            (p * 0.5 * ((i as f32 + 0.5) * p / 960.).sin().powi(2)).sin()
        });
        Ok(Self::Net(Box::new(Net {
            silence: Silence::default(),
            session,
            state,
            shape,
            fft,
            inv,
            window,
            tail: [0.; 480],
            scratch,
        })))
    }
    pub fn run(&mut self, history: &[Frame; 5], x: &mut Frame, mix: f32, live: bool) -> Result<()> {
        let mut y = [0.; 480];
        let delay = match self {
            Self::Eco(m) => {
                m.process_frame(&mut y, &x.map(|v| v * 32768.));
                for v in &mut y {
                    *v /= 32768.
                }
                1
            }
            Self::Net(n) => {
                let (eco, idle) = if live {
                    n.silence.observe(x)
                } else {
                    ([0.; 480], false)
                };
                if idle {
                    for i in 0..480 {
                        x[i] = history[0][i] * (1. - mix) + mix * eco[i];
                    }
                    return Ok(());
                }
                let mut buf: [C; 960] = std::array::from_fn(|i| {
                    C::new(
                        n.window[i] * if i < 480 { history[4][i] } else { x[i - 480] },
                        0.,
                    )
                });
                n.fft.process_with_scratch(&mut buf, &mut n.scratch);
                let spec: [f32; 962] = std::array::from_fn(|i| {
                    if i % 2 == 0 {
                        buf[i / 2].re
                    } else {
                        buf[i / 2].im
                    }
                });
                let result = n.session.run(ort::inputs![
                    TensorRef::from_array_view(([1, 1, 481, 2], &spec[..]))?,
                    TensorRef::from_array_view((n.shape.as_slice(), n.state.as_slice()))?
                ])?;
                let out = result[0].try_extract_tensor::<f32>()?.1;
                let next = result[1].try_extract_tensor::<f32>()?.1;
                anyhow::ensure!(
                    out.len() == 962 && next.len() == n.state.len(),
                    "Invalid DPDFNet output"
                );
                n.state.copy_from_slice(next);
                for i in 0..481 {
                    buf[i] = C::new(out[2 * i], out[2 * i + 1]);
                    if i > 0 && i < 480 {
                        buf[960 - i] = buf[i].conj()
                    }
                }
                n.inv.process_with_scratch(&mut buf, &mut n.scratch);
                for i in 0..480 {
                    y[i] = n.tail[i] + buf[i].re * n.window[i] / 960.;
                    n.tail[i] = buf[i + 480].re * n.window[i + 480] / 960.
                }
                if n.silence.warm > 0 {
                    n.silence.warm -= 1;
                    y = eco;
                }
                5
            }
        };
        for i in 0..480 {
            x[i] = history[5 - delay][i] * (1. - mix) + mix * y[i]
        }
        Ok(())
    }
}
#[test]
fn smoke() {
    for mode in Mode::ALL {
        let mut m = Model::load(mode, &crate::model_directory().unwrap()).unwrap();
        let mut h = [[0.; 480]; 5];
        let mut sum = 0.;
        let start = std::time::Instant::now();
        for t in 0..100 {
            let raw = std::array::from_fn(|i| ((i + t * 480) as f32 * 0.05).sin() * 0.1);
            let mut x = raw;
            m.run(&h, &mut x, 1., false).unwrap();
            sum += x.iter().map(|x| x.abs()).sum::<f32>();
            h.rotate_left(1);
            h[4] = raw;
        }
        println!("{mode:?}: {:?} per second, sum {sum}", start.elapsed());
        assert!(sum.is_finite() && sum > 0.);
    }
}

#[test]
fn silence_holds_then_wakes_immediately() {
    let mut gate = Silence::default();
    for _ in 0..39 {
        assert!(!gate.observe(&[0.; 480]).1);
    }
    for _ in 0..120 {
        gate.observe(&[0.; 480]);
    }
    assert!(gate.observe(&[0.; 480]).1);
    let mut onset = [0.; 480];
    onset[0] = 0.0021;
    assert!(!gate.observe(&onset).1);
    assert_eq!(gate.warm, 5);
}
