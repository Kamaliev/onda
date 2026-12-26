//! Local mono speech processing. Feed one frame at a time from a worker thread.
//! No audio devices, windows, or global event loop are required.
//!
//! ```
//! use rustcuster_core::{RustCuster, Preset, FRAME_SIZE};
//! let mut voice = RustCuster::from_settings(Preset::Gaming.settings())?;
//! voice.set_noise_suppression(0.85)?;
//! voice.enable_compressor(true);
//! let mut frame = [0.0; FRAME_SIZE];
//! voice.process(&mut frame)?;
//! # Ok::<(), anyhow::Error>(())
//! ```
mod calibration;
pub use calibration::{Calibration, Report, CALIBRATION_FRAMES};
mod dsp;
mod inference;
mod live;
mod room;
pub mod verifier;
pub mod voice;
use anyhow::{ensure, Result};
pub use dsp::{db, peak, preset, rms, Settings, NAMES};
pub use live::{LiveProcessor, Update};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
pub const SAMPLE_RATE: usize = 48_000;
pub const FRAME_SIZE: usize = SAMPLE_RATE / 100;
pub type Frame = [f32; FRAME_SIZE];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "usize", into = "usize")]
#[repr(usize)]
pub enum Mode {
    Eco,
    Balanced,
    Studio,
}
impl Mode {
    pub const ALL: [Self; 3] = [Self::Eco, Self::Balanced, Self::Studio];
    pub const fn delay_frames(self) -> usize {
        match self {
            Self::Eco => 1,
            _ => 5,
        }
    }
}
impl From<Mode> for usize {
    fn from(m: Mode) -> Self {
        m as usize
    }
}
impl TryFrom<usize> for Mode {
    type Error = anyhow::Error;
    fn try_from(i: usize) -> Result<Self> {
        Self::ALL
            .get(i)
            .copied()
            .ok_or_else(|| anyhow::anyhow!("Unknown model index {i}"))
    }
}
#[derive(Debug, Clone, Copy)]
#[repr(usize)]
pub enum Preset {
    Natural,
    Gaming,
    Studio,
    Podcast,
    NoisyRoom,
}
impl Preset {
    pub fn settings(self) -> Settings {
        preset(self as usize)
    }
}
#[derive(Debug, Clone, Copy)]
#[repr(usize)]
pub enum Effect {
    HighPass,
    NoiseSuppression,
    Expander,
    Equalizer,
    Compressor,
    DeEsser,
    AutoGain,
    Limiter,
    Room,
}
impl Settings {
    fn model_mode(&self) -> Option<Mode> {
        (!self.bypass && self.on[Effect::NoiseSuppression as usize]).then_some(self.mode)
    }
    pub fn delay_ms(&self) -> usize {
        if self.bypass || !self.on[Effect::NoiseSuppression as usize] {
            0
        } else {
            10 * self.mode.delay_frames()
        }
    }
    pub fn validate(&self) -> Result<()> {
        let bounded = |v: f32, min: f32, max: f32| (min..=max).contains(&v);
        ensure!(
            bounded(self.input, -24., 24.)
                && bounded(self.output, -24., 12.)
                && bounded(self.mix, 0., 100.)
                && bounded(self.hp, 40., 200.)
                && bounded(self.room[0], 0., 18.)
                && bounded(self.room[1], 150., 1200.)
                && bounded(self.limit, -12., 0.),
            "Invalid level or cutoff"
        );
        for [f, g, q] in self.eq {
            ensure!(
                bounded(f, 20., 20000.) && bounded(g, -12., 12.) && bounded(q, 0.2, 8.),
                "Invalid EQ band"
            )
        }
        let [t, d, a, r] = self.gate;
        ensure!(
            bounded(t, -80., -20.)
                && bounded(d, 0., 50.)
                && bounded(a, 0.5, 50.)
                && bounded(r, 20., 600.),
            "Invalid expander settings"
        );
        let [t, ratio, a, r, g] = self.comp;
        ensure!(
            bounded(t, -50., 0.)
                && bounded(ratio, 1., 12.)
                && bounded(a, 0.5, 100.)
                && bounded(r, 10., 600.)
                && bounded(g, 0., 20.),
            "Invalid compressor settings"
        );
        ensure!(
            bounded(self.de[0], 3500., 11000.)
                && bounded(self.de[1], 0., 15.)
                && bounded(self.agc[0], -35., -10.)
                && bounded(self.agc[1], 0., 20.),
            "Invalid de-esser or auto gain settings"
        );
        Ok(())
    }
}
fn model_directory() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "macos")]
    if let Some(contents) = exe
        .parent()
        .and_then(Path::parent)
        .filter(|p| p.ends_with("Contents"))
    {
        return Ok(contents.join("Resources/models"));
    }
    let path = exe.with_file_name("models");
    if path.is_dir() {
        Ok(path)
    } else {
        Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../models"))
    }
}
/// Stateful processor. Use one instance per independent stream.
pub struct RustCuster {
    chain: dsp::Chain,
    settings: Settings,
    dir: PathBuf,
}
impl RustCuster {
    pub fn new() -> Result<Self> {
        Self::from_settings(Settings::default())
    }
    pub fn from_settings(settings: Settings) -> Result<Self> {
        Self::with_models(settings, model_directory()?)
    }
    pub fn with_models(settings: Settings, dir: impl Into<PathBuf>) -> Result<Self> {
        settings.validate()?;
        let dir = dir.into();
        Ok(Self {
            chain: dsp::Chain::load(settings.model_mode(), &dir)?,
            settings,
            dir,
        })
    }
    pub fn settings(&self) -> Settings {
        self.settings
    }
    pub fn reduction_db(&self) -> f32 {
        self.chain.reduction
    }
    pub fn set_preset(&mut self, preset: Preset) -> Result<()> {
        self.configure(preset.settings())
    }
    /// Synchronously load a replacement only if the model changed. Failure keeps the old stream.
    pub fn configure(&mut self, settings: Settings) -> Result<()> {
        if settings != self.settings {
            settings.validate()?;
            if settings.model_mode().is_none() {
                self.chain.model = None;
            } else if settings.mode != self.settings.mode || self.chain.model.is_none() {
                self.chain = dsp::Chain::load(settings.model_mode(), &self.dir)?;
            }
            self.settings = settings;
        }
        Ok(())
    }
    /// Fraction between 0 (dry) and 1 (fully processed).
    pub fn set_noise_suppression(&mut self, fraction: f32) -> Result<()> {
        ensure!(
            (0.0..=1.0).contains(&fraction),
            "Expected a fraction between 0 and 1"
        );
        self.settings.mix = fraction * 100.;
        Ok(())
    }
    /// For this synchronous API, re-enabling a released model defers loading
    /// until process(). Use LiveProcessor for asynchronous mode changes.
    pub fn enable(&mut self, effect: Effect, enabled: bool) {
        if matches!(effect, Effect::NoiseSuppression) && !enabled {
            self.chain.model = None;
        }
        if matches!(effect, Effect::Room) {
            self.settings.room_on = enabled;
        } else {
            self.settings.on[effect as usize] = enabled;
        }
    }
    pub fn enable_compressor(&mut self, on: bool) {
        self.enable(Effect::Compressor, on)
    }
    pub fn process(&mut self, frame: &mut Frame) -> Result<()> {
        ensure!(frame.iter().all(|v| v.is_finite()), "Invalid sample");
        if self.chain.model.is_none() && self.settings.model_mode().is_some() {
            self.chain = dsp::Chain::load(self.settings.model_mode(), &self.dir)?;
        }
        self.chain.process(&self.settings, frame)
    }
}
