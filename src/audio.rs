use crate::clip::Clip;
use crate::isolation::{Stage, Worker};
use anyhow::{Context, Result};
use cpal::{traits::*, Device, SampleFormat, Stream};
use crossbeam_queue::ArrayQueue;
use onda_core::*;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
#[derive(Default, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct State {
    pub s: Settings,
    pub mute: bool,
    pub voice: Stage,
    pub strict: bool,
    pub attenuating: bool,
    pub voice_error: String,
    #[serde(skip)]
    pub voice_epoch: u64,
    pub fixed_mode: bool,
    pub running: Option<Mode>,
    pub monitor: bool,
    pub status: String,
    pub meters: [f32; 4],
    pub drops: usize,
    pub health: crate::health::Health,
    pub calibrate: usize,
    pub report: Option<Report>,
    pub applied: bool,
    pub replay: bool,
    pub buffered: usize,
    pub freeze: bool,
    pub frozen: bool,
    pub record: usize,
    pub play: usize,
    pub ready: bool,
}
impl State {
    fn stop_monitor(&mut self) {
        self.monitor = false;
        self.play = 0;
    }
    pub fn toggle_replay(&mut self) {
        self.replay = !self.replay;
        if !self.replay {
            self.buffered = 0;
            self.freeze = false;
            if self.frozen {
                self.play = 0;
                self.ready = false;
            }
        }
    }
}
pub type Shared = Arc<Mutex<State>>;
fn windows_label<'a>(
    name: &'a str,
    friendly: Option<&'a str>,
    interface: Option<&'a str>,
    input: bool,
) -> &'a str {
    [friendly, Some(name), interface]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|s| {
            let id = s.trim_matches(['{', '}']);
            !(id.is_empty()
                || (id.len() >= 5 && id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')))
        })
        .unwrap_or(if input {
            "Микрофон"
        } else {
            "Выход"
        })
}

#[test]
fn windows_prefers_friendly_names_and_hides_ids() {
    assert_eq!(
        windows_label("Микрофон", Some("Микрофон (USB)"), None, true),
        "Микрофон (USB)"
    );
    assert_eq!(
        windows_label("2FA32B08C001D4AA", None, Some("Realtek"), true),
        "Realtek"
    );
    assert_eq!(windows_label("2FA32", None, None, true), "Микрофон");
}

fn endpoints(input: bool) -> Vec<(String, String, Device, String)> {
    let Ok(all) = cpal::default_host().devices() else {
        return Vec::new();
    };
    let mut list = all
        .filter_map(|d| {
            if input {
                d.default_input_config().ok()?;
            } else {
                d.default_output_config().ok()?;
            }
            let desc = d.description().ok()?;
            let name = desc.name();
            // WASAPI puts PKEY_Device_FriendlyName in the first extended line.
            let display = if cfg!(windows) {
                windows_label(
                    name,
                    desc.extended().first().map(String::as_str),
                    desc.driver(),
                    input,
                )
            } else {
                name
            };
            // Keep existing physical routing and calibration keys.
            let key = if !virtual_device(name) && virtual_device(display) {
                display
            } else {
                name
            };
            Some((
                key.to_owned(),
                d.id().ok()?.to_string(),
                d,
                display.to_owned(),
            ))
        })
        .collect::<Vec<_>>();
    let mut counts = std::collections::HashMap::new();
    for (name, _, _, _) in &list {
        *counts.entry(name.clone()).or_insert(0) += 1;
    }
    for (name, id, _, _) in &mut list {
        if counts[name] > 1 {
            *name = qualified(name, id);
        }
    }
    list
}
fn qualified(name: &str, id: &str) -> String {
    let tag = id
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619));
    format!("{name} · {tag:08X}")
}
pub fn devices(input: bool) -> Vec<String> {
    endpoints(input)
        .into_iter()
        .map(|(name, _, _, _)| name)
        .collect()
}
pub fn device_menu(input: bool) -> Vec<(String, String)> {
    let mut rows: Vec<_> = endpoints(input)
        .into_iter()
        .map(|(key, _, _, display)| {
            let label = if crate::legacy::device(base_name(&key)) {
                crate::legacy::LABEL.to_owned()
            } else {
                display
            };
            (key, label)
        })
        .collect();
    number_duplicates(&mut rows);
    rows
}

fn number_duplicates(rows: &mut [(String, String)]) {
    let mut used = std::collections::HashSet::new();
    let mut ordered: Vec<_> = rows.iter_mut().collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, label) in ordered {
        let original = label.clone();
        let mut i = 1;
        while !used.insert(label.clone()) {
            i += 1;
            *label = format!("{original} ({i})");
        }
    }
}

#[test]
fn menu_numbers_follow_keys_when_devices_reorder() {
    let mut rows = [
        ("USB · FFFFFFFF".into(), "Микрофон (USB)".into()),
        ("USB · AAAAAAAA".into(), "Микрофон (USB)".into()),
    ];
    number_duplicates(&mut rows);
    assert_eq!(rows[0].1, "Микрофон (USB) (2)");
    assert_eq!(rows[1].1, "Микрофон (USB)");
    assert_eq!(rows[0].0, "USB · FFFFFFFF");
}

pub fn base_name(name: &str) -> &str {
    name.rsplit_once(" · ")
        .filter(|(_, tag)| tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit()))
        .map_or(name, |(n, _)| n)
}
pub fn native_device(name: &str) -> bool {
    let name = base_name(name);
    let n = name.to_ascii_lowercase();
    n == "onda mic"
        || n.starts_with("onda mic (")
        || n.ends_with("(onda mic)")
        || n == "onda send"
        || n.starts_with("onda send (")
        || n.ends_with("(onda send)")
        || n == "onda audio"
        || n.ends_with("(onda audio)")
        || crate::legacy::device(name)
}
pub fn resolve_output(outputs: &[String], choice: Option<&str>) -> String {
    match choice {
        None => preferred_output(outputs),
        Some(name) if native_device(name) && base_name(name) == name => outputs
            .iter()
            .find(|s| native_device(s))
            .cloned()
            .unwrap_or_default(),
        Some(name) => outputs
            .iter()
            .find(|s| s.as_str() == name && virtual_device(s))
            .cloned()
            .unwrap_or_default(),
    }
}
#[test]
fn output_appears_after_setup_and_respects_test_mode() {
    let native = "Onda Mic";
    let cable = "BlackHole 2ch";
    let both = [cable.into(), native.into()];
    assert_eq!(resolve_output(&[], None), "");
    assert_eq!(resolve_output(&both, None), native);
    assert_eq!(resolve_output(&both, Some("")), "");
    assert_eq!(resolve_output(&both, Some(cable)), cable);
    assert_eq!(resolve_output(&[cable.into()], Some(native)), "");
    assert_eq!(resolve_output(&both, Some(native)), native);
}
pub fn preferred_output(outputs: &[String]) -> String {
    outputs
        .iter()
        .find(|s| native_device(s))
        .or_else(|| outputs.iter().find(|s| virtual_device(s)))
        .cloned()
        .unwrap_or_default()
}
pub fn virtual_device(name: &str) -> bool {
    if native_device(name) {
        return true;
    }
    let n = name.to_lowercase();
    ["cable", "blackhole", "loopback", "soundflower"]
        .iter()
        .any(|a| n.contains(a))
}
#[derive(Clone)]
struct Pipe {
    id: Arc<std::sync::OnceLock<String>>,
    channel: u8,
    q: Arc<ArrayQueue<f32>>,
    buffer_ms: Arc<AtomicUsize>,
    errors: Arc<AtomicUsize>,
    failed: Arc<AtomicBool>,
}
impl Pipe {
    fn new() -> Self {
        Self {
            channel: 0,
            id: Default::default(),
            q: Arc::new(ArrayQueue::new(9600)),
            buffer_ms: Default::default(),
            errors: Default::default(),
            failed: Default::default(),
        }
    }
    fn stream(&self, name: &str, input: bool) -> Result<Stream> {
        let (_, id, d, _) = endpoints(input)
            .into_iter()
            .find(|(label, id, _, _)| {
                self.id.get().map_or_else(
                    || label == name || qualified(label, id) == name,
                    |known| known == id,
                )
            })
            .context("Устройство отключено")?;
        let _ = self.id.set(id);
        let c = if input {
            d.default_input_config()?
        } else {
            d.default_output_config()?
        };
        match c.sample_format() {
            SampleFormat::F32 => self.open::<f32>(d, c.into(), input),
            SampleFormat::I16 => self.open::<i16>(d, c.into(), input),
            SampleFormat::I32 => self.open::<i32>(d, c.into(), input),
            _ => anyhow::bail!("Формат устройства не поддерживается"),
        }
    }
    fn open<T: cpal::SizedSample + cpal::FromSample<f32>>(
        &self,
        d: Device,
        c: cpal::StreamConfig,
        input: bool,
    ) -> Result<Stream>
    where
        f32: cpal::FromSample<T>,
    {
        let p = self.clone();
        let bad = self.failed.clone();
        let err = move |_| bad.store(true, Relaxed);
        let n = c.channels as usize;
        let rate = c.sample_rate as f64;
        let mut pos = 0.;
        let mut prev = 0.;
        let stream = if input {
            let mut select = crate::signal::Channel::default();
            let mut filter = (rate != 48000.).then(|| crate::signal::Converter::new(rate, 48000.));
            let dsp = thread::current();
            d.build_input_stream(
                &c,
                move |data: &[T], info| {
                    let ts = info.timestamp();
                    if let Some(duration) = ts.callback.duration_since(&ts.capture) {
                        p.buffer_ms.store(duration.as_millis() as usize, Relaxed);
                    }
                    let channel = select.select(data, n, rate as usize, p.channel);
                    for f in data.chunks_exact(n) {
                        let v = channel.map_or_else(
                            || f.iter().map(|x| x.to_sample::<f32>()).sum::<f32>() / n as f32,
                            |i| f[i].to_sample::<f32>(),
                        );
                        if let Some(c) = &mut filter {
                            c.push(v);
                        }
                        while pos < 1. {
                            if p.q.push(filter.as_ref().map_or(v, |c| c.at(pos))).is_err() {
                                p.errors.fetch_add(1, Relaxed);
                            }
                            pos += rate / 48000.
                        }

                        pos -= 1.;
                    }
                    if p.q.len() >= 480 {
                        dsp.unpark();
                    }
                },
                err,
                None,
            )?
        } else {
            let mut filter = (rate != 48000.).then(|| crate::signal::Converter::new(48000., rate));
            let mut fade = 0usize;
            let mut from = 0.;
            let mut primed = false;
            let mut next = 0.;
            d.build_output_stream(
                &c,
                move |data: &mut [T], info| {
                    let ts = info.timestamp();
                    if let Some(duration) = ts.playback.duration_since(&ts.callback) {
                        p.buffer_ms.store(duration.as_millis() as usize, Relaxed);
                    }
                    let mut count = p.q.len();
                    let target =
                        (data.len() / n * 48000 / c.sample_rate as usize + 480).clamp(960, 7200);
                    if count > target + 2400 {
                        from = prev;
                        fade = 240;
                        for _ in 0..count - target {
                            p.q.pop();
                        }
                        count = p.q.len();
                    }
                    if !primed && count >= target {
                        primed = true;
                    }
                    let step = 48000. / rate
                        * (1. + ((count as f64 - target as f64) / 500000.).clamp(-0.002, 0.002));
                    for f in data.chunks_exact_mut(n) {
                        let value = if primed {
                            let mut y = filter
                                .as_ref()
                                .map_or_else(|| prev + (next - prev) * pos as f32, |c| c.at(pos));
                            if fade > 0 {
                                y += (from - y) * fade as f32 / 240.;
                                fade -= 1;
                            }
                            pos += step;
                            while pos >= 1. {
                                pos -= 1.;
                                prev = next;
                                if let Some(v) = p.q.pop() {
                                    if let Some(c) = &mut filter {
                                        c.push(v);
                                    }
                                    next = v
                                } else {
                                    p.errors.fetch_add(1, Relaxed);
                                    primed = false;
                                    prev = 0.;
                                    next = 0.;
                                    pos = 0.;
                                    break;
                                }
                            }
                            y
                        } else {
                            0.
                        };
                        f.fill(T::from_sample(value))
                    }
                },
                err,
                None,
            )?
        };
        stream.play()?;
        Ok(stream)
    }
}
pub struct Engine(Arc<AtomicBool>, Option<thread::JoinHandle<()>>);
impl Drop for Engine {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
        if let Some(h) = self.1.take() {
            let _ = h.join();
        }
    }
}
impl Engine {
    pub fn start(state: Shared, names: [String; 3], channel: u8) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        let job = thread::spawn(move || {
            let _priority = crate::priority::raise();
            let mut voice_worker = Worker::default();
            let input_id = Arc::default();
            while !quit.load(Relaxed) {
                if let Err(e) = run(
                    &state,
                    &names,
                    &quit,
                    channel,
                    Arc::clone(&input_id),
                    &mut voice_worker,
                ) {
                    {
                        let mut a = state.lock().unwrap();
                        *a = State {
                            s: a.s,
                            mute: a.mute || a.voice.preparing(),
                            voice: if a.voice == Stage::On {
                                Stage::On
                            } else {
                                Stage::Off
                            },
                            voice_epoch: a.voice_epoch.wrapping_add(u64::from(a.voice.preparing())),
                            fixed_mode: a.fixed_mode,
                            strict: a.strict,
                            status: format!("{e} · повтор через 3 с"),
                            ..Default::default()
                        };
                    }
                    let mut released = false;
                    for _ in 0..30 {
                        if !released && state.lock().unwrap().voice == Stage::Off {
                            released = true;
                            voice_worker = Worker::default();
                        }
                        if quit.load(Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(100))
                    }
                }
            }
        });
        Self(stop, Some(job))
    }
}
fn run(
    shared: &Shared,
    names: &[String; 3],
    quit: &AtomicBool,
    channel: u8,
    id: Arc<std::sync::OnceLock<String>>,
    voice_worker: &mut Worker,
) -> Result<()> {
    anyhow::ensure!(
        !virtual_device(&names[0])
            && (names[1].is_empty() || virtual_device(&names[1]))
            && !virtual_device(&names[2]),
        "Проверьте выбор устройств"
    );
    let initial = shared.lock().unwrap().s;
    let mut chain = LiveProcessor::new(Onda::from_settings(initial)?);
    let mut warning = String::new();
    let input = Pipe {
        channel,
        id,
        ..Pipe::new()
    };
    let output = Pipe::new();
    let phones = Pipe::new();
    let _mic = input.stream(&names[0], true)?;
    let _cable = if names[1].is_empty() {
        None
    } else {
        Some(output.stream(&names[1], false)?)
    };
    let mut monitor = None;
    let mut idle = Instant::now();
    let mut adaptive = crate::adaptive::Adaptive::new(initial.mode);
    let mut timing = crate::health::Timing::default();
    let mut meter = Calibration::default();
    let mut overloaded = 0u8;
    let mut silence = 0usize;
    let mut monitor_error = false;
    let mut fade = crate::signal::Fade::default();
    let mut muted_blocks = 0usize;
    let mut recent = Clip::default();
    let mut samples = Clip::default();
    let mut cursor = 0;
    let mut playback = 0;
    let mut scale = [1.; 2];
    {
        let mut a = shared.lock().unwrap();
        a.record = 0;
        a.play = 0;
        a.ready = false;
        a.calibrate = 0;
        a.report = None;
        a.applied = false;
        a.buffered = 0;
        a.freeze = false;
        a.frozen = false;
    }
    while !quit.load(Relaxed) {
        anyhow::ensure!(
            ![&input, &output].iter().any(|p| p.failed.load(Relaxed))
                && idle.elapsed().as_secs() < 2,
            "Сбой аудиопотока"
        );
        if input.q.len() < 480 {
            thread::park_timeout(Duration::from_millis(20));
            continue;
        }
        let interval = idle.elapsed().as_secs_f32() * 1000.;
        idle = Instant::now();
        let (preferred, fixed, mute, listen, mut play, voice, epoch, strict, local) = {
            let a = shared.lock().unwrap();
            (
                a.s,
                a.fixed_mode,
                a.mute,
                a.monitor,
                a.play,
                a.voice,
                a.voice_epoch,
                a.strict,
                a.record > 0 || a.replay || a.calibrate > 0,
            )
        };
        let mut failed = phones.failed.swap(false, Relaxed);
        if !failed && (listen || play != 0) && monitor.is_none() {
            match phones.stream(&names[2], false) {
                Ok(stream) => {
                    monitor = Some(stream);
                    monitor_error = false;
                }
                Err(_) => failed = true,
            }
        }
        if failed {
            monitor_error = true;
            phones.errors.fetch_add(1, Relaxed);
            let mut a = shared.lock().unwrap();
            a.stop_monitor();
            play = 0;
        }
        if failed || (!listen && play == 0 && monitor.is_some()) {
            monitor = None;
            while phones.q.pop().is_some() {}
        }
        let raw: Frame = std::array::from_fn(|_| input.q.pop().unwrap());
        silence = if raw.iter().all(|&v| v == 0.) {
            silence.saturating_add(1)
        } else {
            0
        };
        let pause = mute && !listen && play == 0 && !local && !voice.preparing();
        muted_blocks = if pause {
            muted_blocks.saturating_add(1)
        } else {
            0
        };
        // Drain the delayed signal with zeroes, never queue muted speech for later.
        // On wake the first new frame goes directly into the warmed pipeline.
        let skip = !voice.preparing() && (muted_blocks > 10 || silence >= 50);
        let mut x = if muted_blocks > 1 { [0.; 480] } else { raw };
        let mut s = preferred;
        s.mode = adaptive.target(preferred.mode, !fixed);
        let t = Instant::now();
        // Voice isolation replaces the generic denoiser for this stream only.
        if voice != Stage::Off {
            s.on[1] = false;
        }
        voice_worker.strict = strict;
        let progress = if skip && voice == Stage::On {
            Ok(voice)
        } else {
            voice_worker.process(epoch, voice, &mut x)
        };
        let suppress = voice.preparing() || progress.is_err();
        if suppress {
            x.fill(0.);
        }
        let isolated = x;
        let update = if skip {
            x.fill(0.);
            Update::Ready
        } else {
            match chain.process(s, &mut x) {
                Ok(update) => update,
                Err(error) => {
                    let old = chain.active().settings();
                    if old == s {
                        return Err(error);
                    }
                    let mut a = shared.lock().unwrap();
                    if old.delay_ms() == 0 && a.s == preferred {
                        // A failed re-enable must not start a new load every 10 ms.
                        a.s.on[1] = false;
                    } else if fixed && a.s == preferred {
                        a.s.mode = old.mode;
                    } else {
                        adaptive.failed(old.mode);
                    }
                    drop(a);
                    warning = format!("Сохранён прежний режим · {error}");
                    x = isolated;
                    chain.process(old, &mut x)?
                }
            }
        };
        let mode = chain.active().settings().mode;
        if update == Update::Switched {
            warning.clear();
        }
        let ms = t.elapsed().as_secs_f32() * 1000.;
        if !skip && update == Update::Ready && !fixed && !s.bypass && s.on[1] {
            adaptive.observe(ms);
        }
        overloaded = if voice != Stage::On {
            0
        } else if ms >= 8. {
            overloaded.saturating_add(1)
        } else {
            overloaded.saturating_sub(1)
        };
        if overloaded >= 10 && strict {
            voice_worker.disable_check();
            let mut a = shared.lock().unwrap();
            if a.voice_epoch == epoch {
                a.strict = false;
                a.voice_error =
                    "Высокая нагрузка. Строгая проверка отключена, изоляция работает.".into();
            }
            overloaded = 0;
        }
        if suppress {
            x.fill(0.);
        }
        if _cable.is_some() {
            let mut send = x;
            fade.apply(&mut send, mute);
            for v in send {
                if output.q.force_push(v).is_some() {
                    output.errors.fetch_add(1, Relaxed);
                }
            }
        }
        if play != playback {
            playback = play;
            cursor = 0
        }
        if monitor.is_some() {
            let frame = if play != 0 {
                let mut out = samples.get(cursor, play - 1).copied().unwrap_or([0.; 480]);
                cursor += 1;
                for v in &mut out {
                    *v *= scale[play - 1];
                }
                out
            } else {
                x
            };
            for val in frame {
                if phones.q.force_push(val.clamp(-1., 1.)).is_some() {
                    phones.errors.fetch_add(1, Relaxed);
                }
            }
        }
        let mut health = timing.push(
            ms,
            mode,
            [
                input.errors.load(Relaxed),
                output.errors.load(Relaxed),
                phones.errors.load(Relaxed),
            ],
        );
        let mut a = shared.lock().unwrap();
        if a.voice_epoch == epoch {
            a.attenuating = voice_worker.attenuating();
            match progress {
                Ok(next) => a.voice = next,
                Err(err) => {
                    a.voice = Stage::Off;
                    a.voice_epoch = a.voice_epoch.wrapping_add(1);
                    a.mute = true;
                    a.voice_error = format!("Передача выключена. {err}");
                }
            }
        }
        a.running = Some(mode);
        if play != 0 && a.play == play && cursor >= samples.len() {
            a.play = 0;
            playback = 0;
        }
        if !suppress && !a.voice.preparing() {
            update_clips(
                &mut a,
                &mut recent,
                &mut samples,
                &mut scale,
                [raw, x],
                mute,
            );
        }
        if a.calibrate > 0 {
            a.report = meter.push(a.calibrate, &raw);
            a.calibrate -= 1;
        }
        health.queue_ms = ((input.q.len() + output.q.len()) / 48) as u32;
        health.buffer_ms = (input.buffer_ms.load(Relaxed) + output.buffer_ms.load(Relaxed)) as u32;
        health.interval_ms = interval;
        a.health = health;
        a.drops = health.errors.iter().sum();
        a.meters = [
            peak(&raw),
            if mute { 0. } else { peak(&x) },
            ms,
            chain.active().reduction_db(),
        ];
        let msg = if monitor_error {
            "Наушники отключены. Выберите их заново для мониторинга."
        } else if silence >= 250 {
            "Нет сигнала. Проверьте доступ к микрофону и кнопку Mute гарнитуры."
        } else if overloaded >= 10 {
            "Перегрузка процессора. Изоляция голоса остаётся включённой."
        } else if a.voice.preparing() {
            "Запись без передачи"
        } else if a.voice == Stage::On && _cable.is_some() {
            "В эфире · мой голос"
        } else if update == Update::Loading {
            "Загрузка модели…"
        } else if !warning.is_empty() {
            warning.as_str()
        } else if _cable.is_none() {
            "Проверка без передачи"
        } else {
            "В эфире"
        };
        if a.status != msg {
            a.status = msg.into()
        }
    }
    Ok(())
}

#[test]
fn route_our_driver_before_external_cables() {
    assert_eq!(
        resolve_output(&["Onda Mic".into()], Some(crate::legacy::MIC)),
        "Onda Mic"
    );
    assert_eq!(
        resolve_output(&[crate::legacy::MIC.into()], Some("Onda Mic")),
        crate::legacy::MIC
    );
    assert!(!native_device("Honda Mic"));
    for name in [
        "Onda Mic",
        "Динамики (Onda Send)",
        "Speakers (Onda Audio)",
        crate::legacy::MIC,
    ] {
        assert_eq!(preferred_output(&["VB-Cable".into(), name.into()]), name);
        assert!(virtual_device(name));
    }
    assert_eq!(preferred_output(&["MacBook Pro Speakers".into()]), "");
    assert_eq!(preferred_output(&["BlackHole 2ch".into()]), "BlackHole 2ch");
}

// A short swept tone distinguishes a working route from a non-silent endpoint.
fn probe() -> Frame {
    std::array::from_fn(|i| {
        let t = i as f32 / 480.;
        0.06 * (std::f32::consts::PI * t).sin()
            * (std::f32::consts::TAU * (4. * t + 14. * t * t)).sin()
    })
}
fn detected(data: &[f32]) -> bool {
    let signal = probe();
    let norm = rms(&signal);
    data.windows(signal.len()).any(|window| {
        let energy = rms(window);
        if energy < 0.0001 {
            return false;
        }
        let score = window.iter().zip(&signal).map(|(x, y)| x * y).sum::<f32>();
        score > 0.85 * energy * norm * signal.len() as f32
    })
}
pub fn check_route(send: String) -> Result<()> {
    anyhow::ensure!(native_device(&send), "Выберите Onda Mic");
    let name = devices(true)
        .into_iter()
        .find(|n| native_device(n))
        .context("Нет входа Onda Mic")?;
    let rx = Pipe::new();
    let tx = Pipe::new();
    let _capture = rx.stream(&name, true)?;
    let _render = tx.stream(&send, false)?;
    // Drain input as we go so slow startup cannot overflow the capture queue.
    let mut data = Vec::with_capacity(48000);
    let start = Instant::now();
    let mut sent = false;
    while start.elapsed() < Duration::from_secs(1) {
        while let Some(x) = rx.q.pop() {
            data.push(x)
        }
        if !sent && data.len() >= 2400 {
            for x in probe() {
                tx.q.force_push(x);
            }
            sent = true;
        }
        while tx.q.len() < 7200 {
            tx.q.force_push(0.);
        }
        thread::sleep(Duration::from_millis(5));
    }
    drop(_render);
    drop(_capture);
    anyhow::ensure!(
        detected(&data),
        "Тестовый сигнал не получен. Проверьте драйвер и разрешение микрофона"
    );
    Ok(())
}
#[test]
fn detect_only_our_probe() {
    let mut samples = [0.; 2048];
    assert!(!detected(&samples));
    samples.fill(0.02);
    assert!(!detected(&samples));
    samples[317..797].copy_from_slice(&probe().map(|x| x * 0.1));
    assert!(detected(&samples));
}

fn update_clips(
    a: &mut State,
    recent: &mut Clip,
    samples: &mut Clip,
    scale: &mut [f32; 2],
    pair: [Frame; 2],
    mute: bool,
) {
    if a.buffered == 0 && recent.len() > 0 {
        *recent = Clip::default();
    }
    if a.frozen && !a.ready && !a.freeze {
        *samples = Clip::default();
        a.frozen = false;
    }
    if a.replay {
        if a.freeze {
            *samples = std::mem::take(recent);
            *scale = samples.scale();
            a.freeze = false;
            a.frozen = true;
            a.ready = true;
        }
        if !mute && !a.mute {
            recent.push(pair, 1500);
        }
        a.buffered = recent.len();
    }
    if a.record > 0 {
        if a.record == 1000 {
            *samples = Clip::default();
            a.frozen = false;
            a.ready = false;
        }
        samples.push(pair, 1000);
        a.record -= 1;
        if a.record == 0 {
            *scale = samples.scale();
            a.ready = true;
        }
    }
}

#[test]
fn replay_is_opt_in_and_clears_on_disable() {
    let mut a = State::default();
    let mut recent = Clip::default();
    let mut samples = Clip::default();
    let mut scale = [1.; 2];
    let mut tick = |a: &mut State| {
        update_clips(
            a,
            &mut recent,
            &mut samples,
            &mut scale,
            [[0.1; 480]; 2],
            a.mute,
        );
        (recent.len(), samples.len())
    };
    assert_eq!(tick(&mut a), (0, 0));
    a.replay = true;
    for _ in 0..1510 {
        tick(&mut a);
    }
    assert_eq!(a.buffered, 1500);
    a.freeze = true;
    a.mute = true;
    assert_eq!(tick(&mut a), (0, 1500));
    assert!(a.ready && a.frozen);
    a.toggle_replay();
    assert_eq!(tick(&mut a), (0, 0));
    assert!(!a.ready && !a.frozen);
    a.record = 1000;
    for _ in 0..1000 {
        tick(&mut a);
    }
    a.toggle_replay();
    a.toggle_replay();
    assert_eq!(tick(&mut a), (0, 1000));
    assert!(a.ready);
}

#[test]
fn failed_monitor_keeps_voice_and_cable_active() {
    let mut a = State {
        voice: Stage::On,
        voice_epoch: 12,
        strict: true,
        monitor: true,
        play: 2,
        running: Some(Mode::Balanced),
        ..Default::default()
    };
    a.stop_monitor();
    assert!(!a.monitor && !a.mute && a.play == 0 && a.strict);
    assert_eq!(a.voice, Stage::On);
    assert_eq!(a.voice_epoch, 12);
    assert_eq!(a.running, Some(Mode::Balanced));
}

#[test]
fn stable_device_labels_preserve_routing() {
    let first = qualified("Onda Mic", "id-a");
    let second = qualified("Onda Mic", "id-b");
    assert_eq!(
        resolve_output(&[first, second.clone()], Some(&second)),
        second
    );
    assert_ne!(qualified("USB", "id-a"), qualified("USB", "id-b"));
    assert!(native_device(&qualified("Onda Mic", "id-a")));
    assert!(!virtual_device(&qualified("USB", "id-b")));
}
