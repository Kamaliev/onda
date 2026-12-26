//! Run a complete 16 kHz fixture including the final overlap.
use rustcuster_core::voice::VoiceIsolator;
use std::{fs, time::Instant};
fn samples(path: &str) -> anyhow::Result<Vec<f32>> {
    let bytes = fs::read(path)?;
    anyhow::ensure!(bytes.len() % 4 == 0, "Expected f32le");
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f32::from_le_bytes(*x))
        .collect())
}
fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    anyhow::ensure!(
        args.len() == 3,
        "voice_compare reference.f32 mixed.f32 result.f32"
    );
    let mut iso = VoiceIsolator::enroll(&samples(&args[0])?)?;
    let x = samples(&args[1])?;
    let mut out = Vec::new();
    let mut times = Vec::new();
    for frame in x.chunks(160).chain(std::iter::once(&[][..])) {
        let mut block = [0.; 160];
        block[..frame.len()].copy_from_slice(frame);
        let start = Instant::now();
        out.extend(iso.process(&block)?);
        times.push(start.elapsed().as_secs_f64() * 1000.);
    }
    times.sort_by(f64::total_cmp);
    println!(
        "{} frames p99 {:.3}ms",
        times.len(),
        times[(times.len() * 99).div_ceil(100) - 1]
    );
    let bytes: Vec<_> = out[160..160 + x.len()]
        .iter()
        .flat_map(|x| x.to_le_bytes())
        .collect();
    fs::write(&args[2], bytes)?;
    Ok(())
}
