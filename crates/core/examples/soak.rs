//! Accelerated synthetic stream, independent of OS device permissions.
use rustcuster_core::{Frame, Mode, RustCuster, Settings};
use std::time::Instant;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let name = args.next().unwrap_or_else(|| "eco".into());
    let seconds: usize = args.next().unwrap_or_else(|| "60".into()).parse()?;
    anyhow::ensure!((1..=86400).contains(&seconds), "Expected 1..86400 seconds");
    let mut s = Settings {
        mode: match name.as_str() {
            "eco" => Mode::Eco,
            "balanced" => Mode::Balanced,
            "studio" | "disabled" | "bypass" => Mode::Studio,
            _ => anyhow::bail!("Expected eco, balanced, studio, disabled or bypass"),
        },
        ..Default::default()
    };
    s.on[1] = name != "disabled";
    s.bypass = name == "bypass";
    let mut model = RustCuster::from_settings(s)?;
    let input: Frame = std::array::from_fn(|i| 0.09 * (i as f32 * 0.063).sin());
    let mut worst = 0f32;
    let mut late = 0;
    let mut total = 0.;
    let start = Instant::now();
    for i in 0..seconds * 100 {
        let mut frame = if i % 300 < 240 { input } else { [0.; 480] };
        let t = Instant::now();
        model.process(&mut frame)?;
        let ms = t.elapsed().as_secs_f32() * 1000.;
        worst = worst.max(ms);
        late += usize::from(ms > 10.);
        anyhow::ensure!(
            frame.iter().all(|v| v.is_finite() && v.abs() <= 1.),
            "Invalid output at {i}"
        );
        total += f64::from(frame[i % 480].abs());
    }
    anyhow::ensure!(total > 0., "Silent output");
    println!(
        "{name} seconds={seconds} RTF={:.5} max_ms={worst:.3} late={late}",
        start.elapsed().as_secs_f64() / seconds as f64
    );
    Ok(())
}
