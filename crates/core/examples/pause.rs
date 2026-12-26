//! Run a minute of PCM16 speech followed by a minute of zeros with the same model.
use onda_core::{Frame, LiveProcessor, Mode, Onda, Settings};

fn main() -> anyhow::Result<()> {
    let path = std::env::args()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("Expected a mono WAV, PCM16 at 48 kHz"))?;
    let mut wav = hound::WavReader::open(path)?;
    let spec = wav.spec();
    anyhow::ensure!(
        spec.channels == 1 && spec.sample_rate == 48000 && spec.bits_per_sample == 16,
        "Expected mono PCM16 at 48 kHz"
    );
    let samples = wav
        .samples::<i16>()
        .map(|v| v.map(|s| s as f32 / 32768.))
        .collect::<Result<Vec<_>, _>>()?;
    let blocks = samples.as_chunks::<480>().0;
    anyhow::ensure!(!blocks.is_empty(), "No complete frames");
    println!("mode,path,section,rtf,p99_ms,late_blocks");
    for mode in Mode::ALL {
        let s = Settings {
            mode,
            ..Default::default()
        };
        for live in [false, true] {
            let mut plain = Onda::from_settings(s)?;
            let mut stream = LiveProcessor::new(Onda::from_settings(s)?);
            for section in ["speech", "silence"] {
                let mut times = Vec::with_capacity(6000);
                for i in 0..6000 {
                    let mut frame: Frame = if section == "speech" {
                        blocks[i % blocks.len()]
                    } else {
                        [0.; 480]
                    };
                    let start = std::time::Instant::now();
                    if live {
                        stream.process(s, &mut frame)?;
                    } else {
                        plain.process(&mut frame)?;
                    }
                    times.push(start.elapsed().as_secs_f64() * 1000.);
                    std::hint::black_box(frame);
                }
                times.sort_unstable_by(f64::total_cmp);
                println!(
                    "{mode:?},{},{section},{:.6},{:.4},{}",
                    if live { "live" } else { "core" },
                    times.iter().sum::<f64>() / 60000.,
                    times[5939],
                    times.iter().filter(|&&t| t > 10.).count()
                );
            }
        }
    }
    Ok(())
}
