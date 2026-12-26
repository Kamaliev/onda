//! Evaluate the verification gain with a simulated one-hop response time.
use anyhow::Result;
use rustcuster_core::{
    verifier::{MatchWindow, SpeakerVerifier},
    voice::{VoiceBlock, VoiceIsolator},
};
use std::path::Path;
fn load(path: &Path, name: &str) -> Result<Vec<f32>> {
    let mut file = hound::WavReader::open(path.join(format!("{name}.wav")))?;
    anyhow::ensure!(
        file.spec().sample_rate == 16000 && file.spec().channels == 1,
        "16 kHz mono"
    );
    let mut x = file
        .samples::<i16>()
        .map(|v| v.map(f32::from))
        .collect::<Result<Vec<_>, _>>()?;
    let scale = 0.05 / rustcuster_core::rms(&x);
    for v in &mut x {
        *v *= scale;
    }
    Ok(x)
}
fn main() -> Result<()> {
    let dir = std::env::args().nth(1).expect("fixture directory");
    let path = Path::new(&dir);
    let names = ["Samantha", "Daniel", "Fred", "Kathy", "Milena"];
    println!("owner,speaker,scenario,old_db,new_db,after_first_second_db");
    for name in names {
        let reference = load(path, &format!("{name}-ref"))?;
        let reference = &reference[..96000];
        let mut verifier = SpeakerVerifier::enroll(reference)?;
        let owner = load(path, name)?;
        for other in names {
            let other_voice = load(path, other)?;
            for mixed in [false, true] {
                if name == other && mixed {
                    continue;
                }
                let scenario = if mixed {
                    "overlap"
                } else if name == other {
                    "owner"
                } else {
                    "other"
                };
                let mut iso = VoiceIsolator::enroll(reference)?;
                let x: Vec<f32> = if mixed {
                    owner.iter().zip(&other_voice).map(|(a, b)| a + b).collect()
                } else {
                    other_voice.clone()
                };
                let mut window = MatchWindow::default();
                let mut buf = Vec::new();
                let mut old = vec![];
                let mut new = vec![];
                for b in x
                    .as_chunks::<160>()
                    .0
                    .iter()
                    .chain(std::iter::once(&[0.; 160]))
                {
                    let mut out: VoiceBlock = iso.process(b)?;
                    old.extend(out);
                    if let Some(at) = window.process(b, &mut out, Some(&mut buf)) {
                        window.observe(at, verifier.similarity(&buf)?);
                    }
                    new.extend(out);
                }
                let n = x.len() / 160 * 160;
                let db = |y: &[f32], start: usize| {
                    let y = &y[160 + start..160 + n];
                    if !mixed {
                        return rustcuster_core::db(
                            rustcuster_core::rms(y) / rustcuster_core::rms(&x[start..n]),
                        );
                    }
                    let clean = &owner[start..n];
                    let dot =
                        |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>();
                    let alpha = dot(clean, y) / dot(clean, clean);
                    let err = clean
                        .iter()
                        .zip(y)
                        .map(|(x, y)| (x * alpha - y).powi(2))
                        .sum::<f32>();
                    10. * ((alpha * alpha * dot(clean, clean) + 1e-10) / (err + 1e-10)).log10()
                };
                println!(
                    "{name},{other},{scenario},{:.2},{:.2},{:.2}",
                    db(&old, 0),
                    db(&new, 0),
                    db(&new, 16000)
                );
            }
        }
    }
    Ok(())
}
