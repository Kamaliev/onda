use onda_core::{Mode, Onda, Settings};
pub fn benchmark(file: &str) -> anyhow::Result<()> {
    let mut wav = hound::WavReader::open(file)?;
    anyhow::ensure!(
        wav.spec().channels == 1 && wav.spec().sample_rate == 48000,
        "48 kHz mono PCM16"
    );
    let raw = wav
        .samples::<i16>()
        .map(|x| x.map(|v| v as f32 / 32768.))
        .collect::<Result<Vec<_>, _>>()?;
    anyhow::ensure!(raw.len() >= 480, "WAV короче одного блока");
    let mut csv = String::from("mode,rtf,p99_ms,late_blocks\n");
    for mode in 0..3 {
        let mut settings = Settings {
            mode: Mode::try_from(mode)?,
            mix: 100.,
            on: [false; 8],
            ..Default::default()
        };
        settings.on[1] = true;
        let mut model = Onda::from_settings(settings)?;
        let mut y = Vec::with_capacity(raw.len());
        let mut times = Vec::with_capacity(raw.len() / 480);
        let start = std::time::Instant::now();
        for &chunk in raw.as_chunks::<480>().0 {
            let mut x = chunk;
            let t = std::time::Instant::now();
            model.process(&mut x)?;
            times.push(t.elapsed().as_secs_f64() * 1000.);
            y.extend(x)
        }
        let rtf = start.elapsed().as_secs_f32() * 48000. / y.len() as f32;
        times.sort_unstable_by(f64::total_cmp);
        let p99 = times[(times.len() * 99).div_ceil(100) - 1];
        let late = times.iter().filter(|&&ms| ms > 10.).count();
        csv.push_str(&format!("{:?},{rtf:.6},{p99:.4},{late}\n", settings.mode));
        let corr = (0..10)
            .map(|d| {
                raw.iter()
                    .zip(y.iter().skip(480 * d))
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
            })
            .collect::<Vec<_>>();
        println!("mode {mode} RTF {rtf:.3} correlations at 10ms steps {corr:?}");
        let mut out = hound::WavWriter::create(format!("{file}.{mode}.wav"), wav.spec())?;
        for x in y {
            out.write_sample((x * 32767.) as i16)?
        }
        out.finalize()?;
    }
    std::fs::write(format!("{file}.csv"), csv)?;
    Ok(())
}

/// Exercise the packaged model and the real 48 kHz path without opening any device.
pub fn check_voice(reference: &str, mixed: &str, strict: bool) -> anyhow::Result<()> {
    use crate::isolation::{Stage, Worker, LENGTH};
    use std::time::{Duration, Instant};
    fn read(path: &str, seconds: usize) -> anyhow::Result<Vec<f32>> {
        let mut wav = hound::WavReader::open(path)?;
        let spec = wav.spec();
        anyhow::ensure!(
            spec.channels == 1
                && spec.sample_rate == 48000
                && spec.bits_per_sample == 16
                && spec.sample_format == hound::SampleFormat::Int,
            "Expected mono 48 kHz PCM16"
        );
        Ok(wav
            .samples::<i16>()
            .take(48000 * seconds)
            .map(|s| s.map(|x| x as f32 / 32768.))
            .collect::<Result<_, _>>()?)
    }
    let sample = read(reference, 6)?;
    let input = read(mixed, 60)?;
    anyhow::ensure!(
        sample.len() == 480 * LENGTH && input.len() >= 48000,
        "Need six seconds of reference and one second of test audio"
    );
    let mut worker = Worker::default();
    worker.strict = strict;
    let mut stage = Stage::Capture(LENGTH);
    for &raw in sample.as_chunks::<480>().0 {
        let mut frame = raw;
        stage = worker.process(1, stage, &mut frame)?;
        anyhow::ensure!(frame == [0.; 480], "Enrollment audio leaked");
    }
    let start = Instant::now();
    while stage == Stage::Loading {
        anyhow::ensure!(start.elapsed() < Duration::from_secs(30), "Loading timeout");
        std::thread::sleep(Duration::from_millis(1));
        stage = worker.process(1, stage, &mut [0.; 480])?;
    }
    anyhow::ensure!(stage == Stage::On, "Model unavailable");
    let mut times = Vec::new();
    let mut peak = 0f32;
    let mut blocked = 0;
    let mut energy = 0f64;
    let clock = Instant::now();
    for &raw in input.as_chunks::<480>().0 {
        if strict {
            let deadline = clock + Duration::from_millis(times.len() as u64 * 10);
            std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        let mut x = raw;
        let t = Instant::now();
        worker.process(1, stage, &mut x)?;
        times.push(t.elapsed().as_secs_f64() * 1000.);
        blocked += usize::from(worker.attenuating());
        energy += x.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
        peak = peak.max(onda_core::peak(&x));
    }
    let dry = input.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>();
    println!(
        "attenuated {} frames, output gain {:.2} dB",
        blocked,
        10. * ((energy + 1e-12) / (dry + 1e-12)).log10()
    );
    times.sort_by(f64::total_cmp);
    println!(
        "frames {} p99 {:.3} ms >10ms {} peak {:.5}",
        times.len(),
        times[(times.len() * 99).div_ceil(100) - 1],
        times.iter().filter(|v| **v > 10.).count(),
        peak
    );
    Ok(())
}
