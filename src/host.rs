//! The tray process owns the streams. Only its direct child can use the
//! inherited pipes. No socket, raw samples or periodic messages without a UI.
use crate::{
    audio::{Engine, Shared, State},
    path, tray, Config,
};
use anyhow::{ensure, Context, Result};
use global_hotkey::{
    hotkey::{Code, HotKey, Modifiers},
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
};
use onda_core::Settings;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
use tray_icon::menu::MenuEvent;
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::WindowId,
};

#[derive(Serialize, Deserialize)]
pub enum Request {
    Hello,
    Poll,
    Channel(u8),
    Start([String; 3]),
    Stop,
    Mute,
    Bypass,
    Monitor,
    Record,
    Play(usize),
    Adaptive,
    Voice,
    Strict,
    Calibrate,
    ApplyCalibration,
    Replay,
    Freeze,
    Configure(Settings),
    Edit(usize, f32),
    Effect(usize),
    Mode(onda_core::Mode),
    Devices([String; 3], Option<String>),
    Automatic,
    AddRule(crate::rules::Rule),
    RuleEdit(usize, i32),
    UndoLibrary,
    Bind(Option<String>),
    Profiles(std::collections::BTreeMap<String, Settings>),
}
#[derive(Serialize, Deserialize, Default)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub levels: Option<[f32; 4]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<State>,
    pub active: bool,
    pub undo_label: String,
    pub config: Option<Config>,
    pub rule: String,
    pub pid: u32,
    pub keys: bool,
    pub error: Option<String>,
    pub raise: bool,
}
pub fn request(cmd: Request) -> Result<Reply> {
    let line = serde_json::to_string(&cmd)?;
    {
        let mut output = std::io::stdout().lock();
        writeln!(output, "{line}")?;
        output.flush()?;
    }
    let mut reply = String::new();
    ensure!(
        std::io::stdin().read_line(&mut reply)? > 0,
        "Движок завершил работу"
    );
    Ok(serde_json::from_str(&reply)?)
}
#[derive(Default)]
struct Controller {
    config: Config,
    saved: Config,
    undo: Option<(&'static str, Config)>,
    readonly: bool,
    last_view: Option<(State, String, bool)>,
    automation: crate::rules::Automation,
    state: Shared,
    engine: Option<Engine>,
    raise: bool,
}
fn read_config(file: &std::path::Path) -> Result<(Config, Option<String>)> {
    let bytes = match fs::read(file) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.into()),
    };
    let parsed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| toml::from_str::<Config>(text).ok());
    if let Some(mut config) = parsed {
        if config.channel <= 3
            && config.current.validate().is_ok()
            && config.profiles.values().all(|s| s.validate().is_ok())
        {
            config
                .bindings
                .retain(|_, name| config.profiles.contains_key(name));
            return Ok((config, None));
        }
    }
    for i in 0u64.. {
        let suffix = if i == 0 {
            "bad.toml".into()
        } else {
            format!("bad.{i}.toml")
        };
        let backup = file.with_extension(suffix);
        if !backup.try_exists()? {
            fs::rename(file, &backup)?;
            let name = backup.file_name().unwrap_or_default().to_string_lossy();
            let warning=format!("Настройки повреждены. Оригинал сохранён в {name}. Загружены стандартные настройки.");
            return Ok((Config::default(), Some(warning)));
        }
    }
    unreachable!()
}

impl Controller {
    fn load() -> (Self, Option<String>) {
        let (config, warning, readonly) = match read_config(&path()) {
            Ok((c, w)) => (c, w, false),
            Err(e) => (
                Config::default(),
                Some(format!(
                    "Ошибка чтения настроек. Сохранение отключено до перезапуска. {e}"
                )),
                true,
            ),
        };
        let control = Self {
            readonly,
            saved: config.clone(),
            config,
            ..Default::default()
        };
        control.state.lock().unwrap().s = control.config.current;
        control.state.lock().unwrap().fixed_mode = control.config.fixed_mode;
        (control, warning)
    }
    fn save(&mut self) -> Result<()> {
        if self.readonly {
            return Ok(());
        }
        self.config.current = self
            .automation
            .baseline
            .unwrap_or_else(|| self.state.lock().unwrap().s);
        if self.saved != self.config {
            let p = path();
            fs::create_dir_all(p.parent().unwrap())?;
            let tmp = p.with_extension("tmp");
            fs::write(&tmp, toml::to_string(&self.config)?)?;
            fs::rename(tmp, p)?;
            self.saved = self.config.clone();
        }
        Ok(())
    }
    fn select_devices(&mut self, names: [String; 3]) {
        if names[0] != self.config.names[0] {
            if let Some(s) = self
                .config
                .bindings
                .get(&names[0])
                .and_then(|name| self.config.profiles.get(name))
            {
                if let Some(base) = self.automation.baseline.as_mut() {
                    *base = *s;
                } else {
                    self.state.lock().unwrap().s = *s;
                }
            }
        }
        self.config.names = names;
    }
    fn apply(&mut self, cmd: Request) -> Result<()> {
        use Request::*;
        match cmd {
            Poll | Hello => {}
            Channel(channel) => {
                ensure!(
                    self.engine.is_none() && channel <= 3,
                    "Канал можно менять только после остановки"
                );
                self.config.channel = channel;
            }
            Start(names) => {
                ensure!(
                    self.engine.is_none() && !names[0].is_empty(),
                    "Выберите микрофон"
                );
                self.select_devices(names.clone());
                self.engine = Some(Engine::start(
                    self.state.clone(),
                    names,
                    self.config.channel,
                ));
            }
            Stop => {
                self.engine = None;
                let mut a = self.state.lock().unwrap();
                *a = State {
                    s: a.s,
                    mute: a.mute,
                    fixed_mode: a.fixed_mode,
                    strict: a.strict,
                    ..Default::default()
                };
            }
            Devices(names, choice) => {
                ensure!(self.engine.is_none(), "Сначала остановите обработку");
                self.config.output_choice = choice;
                self.select_devices(names);
            }
            Automatic => {
                self.config.automatic = !self.config.automatic;
            }
            UndoLibrary => {
                let (_, previous) = self.undo.take().context("Нет изменений для отмены")?;
                self.config.rules = previous.rules;
                self.config.bindings = previous.bindings;
                self.config.profiles = previous.profiles;
            }
            AddRule(rule) => {
                let key = crate::rules::key(&rule.app);
                ensure!(
                    !key.is_empty() && self.config.profiles.contains_key(&rule.profile),
                    "Выберите программу и профиль"
                );
                self.undo = Some(("Правила обновлены", self.config.clone()));
                self.config
                    .rules
                    .retain(|r| crate::rules::key(&r.app) != key);
                self.config.rules.insert(0, rule);
            }
            RuleEdit(i, direction) => {
                ensure!(i < self.config.rules.len(), "Выберите правило");
                if direction == 0 {
                    self.undo = Some(("Правило удалено", self.config.clone()));
                    self.config.rules.remove(i);
                } else {
                    let j = i
                        .checked_add_signed(direction as isize)
                        .context("Нельзя переместить правило выше")?;
                    ensure!(
                        matches!(direction, -1 | 1) && j < self.config.rules.len(),
                        "Нельзя переместить правило ниже"
                    );
                    self.undo = Some(("Приоритет изменён", self.config.clone()));
                    self.config.rules.swap(i, j);
                }
            }
            Bind(profile) => {
                let mic = self.config.names[0].clone();
                ensure!(!mic.is_empty(), "Выберите микрофон");
                if let Some(name) = profile {
                    let settings = self
                        .config
                        .profiles
                        .get(&name)
                        .context("Выберите сохранённый профиль")?;
                    if let Some(base) = self.automation.baseline.as_mut() {
                        *base = *settings;
                    } else {
                        self.state.lock().unwrap().s = *settings;
                    }
                    self.undo = None;
                    self.config.bindings.insert(mic, name);
                } else {
                    self.undo = None;
                    self.config.bindings.remove(&mic);
                }
            }
            Profiles(items) => {
                for s in items.values() {
                    s.validate()?
                }
                let label = if items.len() < self.config.profiles.len() {
                    "Профиль удалён"
                } else if items.len() == self.config.profiles.len() {
                    "Профиль заменён"
                } else {
                    "Профиль сохранён"
                };
                self.undo = Some((label, self.config.clone()));
                self.config
                    .bindings
                    .retain(|_, name| items.contains_key(name));
                self.config.rules.retain(|r| items.contains_key(&r.profile));
                self.config.profiles = items;
            }
            op => {
                let mut a = self.state.lock().unwrap();
                match op {
                    Adaptive => {
                        a.fixed_mode = !a.fixed_mode;
                        self.config.fixed_mode = a.fixed_mode;
                    }
                    Mute => {
                        a.mute = !a.mute;
                        a.voice_error.clear();
                    }
                    Bypass => a.s.bypass = !a.s.bypass,
                    Configure(settings) => {
                        settings.validate()?;
                        a.s = settings;
                    }
                    Edit(i, value) => {
                        let mut s = a.s;
                        crate::controls::controls(&mut s, Some((i, value)));
                        s.validate()?;
                        a.s = s;
                    }
                    Mode(mode) => a.s.mode = mode,
                    Effect(i) if i == onda_core::Effect::Room as usize => {
                        a.s.room_on = !a.s.room_on
                    }
                    Effect(i) => {
                        let flag = a.s.on.get_mut(i).context("Неизвестный эффект")?;
                        *flag = !*flag;
                    }
                    Play(_) if a.voice.preparing() => anyhow::bail!("Дождитесь подготовки голоса"),
                    Monitor | Play(_) => {
                        ensure!(
                            self.engine.is_some() && !self.config.names[2].is_empty(),
                            "Выберите наушники"
                        );
                        if let Play(i) = op {
                            ensure!(a.ready && (1..=2).contains(&i), "Сначала запишите голос");
                            a.play = if a.play == i { 0 } else { i };
                        } else {
                            a.monitor = !a.monitor
                        }
                    }
                    Strict => {
                        ensure!(
                            a.voice == crate::isolation::Stage::Off,
                            "Сначала отключите изоляцию"
                        );
                        a.strict = !a.strict;
                    }
                    Voice => {
                        use crate::isolation::{Stage, LENGTH};
                        ensure!(self.engine.is_some(), "Запустите обработку");
                        if a.voice == Stage::Off {
                            ensure!(
                                a.record == 0 && a.calibrate == 0,
                                "Завершите запись или калибровку"
                            );
                            a.play = 0;
                            a.voice = Stage::Capture(LENGTH);
                        } else {
                            a.voice = Stage::Off;
                        }
                        a.voice_error.clear();
                        a.voice_epoch = a.voice_epoch.wrapping_add(1);
                    }
                    Record | Calibrate | Freeze if a.voice.preparing() => {
                        anyhow::bail!("Дождитесь подготовки голоса")
                    }
                    Record => {
                        ensure!(self.engine.is_some(), "Запустите обработку");
                        a.ready = false;
                        a.freeze = false;
                        a.record = 1000;
                        a.play = 0;
                    }
                    Calibrate => {
                        ensure!(self.engine.is_some(), "Запустите обработку");
                        a.report = None;
                        a.applied = false;
                        a.calibrate = if a.calibrate > 0 {
                            0
                        } else {
                            onda_core::CALIBRATION_FRAMES
                        };
                    }
                    ApplyCalibration => {
                        let report = a.report.context("Сначала пройдите тест")?;
                        report.apply(&mut a.s)?;
                        a.applied = true;
                    }
                    Replay => {
                        ensure!(self.engine.is_some(), "Запустите обработку");
                        a.toggle_replay();
                    }
                    Freeze => {
                        ensure!(
                            a.replay && a.buffered >= 100 && a.record == 0,
                            "Подождите секунду"
                        );
                        a.freeze = true;
                        a.ready = false;
                        a.play = 0;
                    }
                    _ => unreachable!(),
                }
            }
        }
        Ok(())
    }
    fn handle(&mut self, cmd: Request, keys: bool) -> Reply {
        let poll = matches!(cmd, Request::Poll);
        let send_config = matches!(
            cmd,
            Request::Hello
                | Request::Devices(..)
                | Request::UndoLibrary
                | Request::Profiles(_)
                | Request::Bind(_)
                | Request::Channel(_)
                | Request::Automatic
                | Request::RuleEdit(..)
                | Request::AddRule(_)
        );
        let error = self.apply(cmd).err().map(|e| e.to_string());
        let state = self.state.lock().unwrap().clone();
        self.config.current = self.automation.baseline.unwrap_or(state.s);
        let rule = self
            .automation
            .current
            .as_ref()
            .map(|r| r.app.clone())
            .unwrap_or_default();
        let active = self.engine.is_some();
        let mut view = state.clone();
        view.meters = [0.; 4];
        // Timing and queue depth are displayed once per second.
        view.health.frames /= 100;
        view.health.interval_ms = 0.;
        view.health.queue_ms = 0;
        view.health.buffer_ms = 0;
        view.buffered /= 100;
        view.record = view.record.div_ceil(100);
        view.calibrate = view.calibrate.div_ceil(100);
        let snapshot = (view, rule.clone(), active);
        let delta = poll && self.last_view.as_ref() == Some(&snapshot);
        self.last_view = Some(snapshot);
        Reply {
            undo_label: self.undo.as_ref().map_or("", |x| x.0).into(),
            levels: delta.then_some(state.meters),
            state: (!delta).then_some(state),
            active,
            config: send_config.then(|| self.config.clone()),
            rule,
            pid: std::process::id(),
            keys,
            error,
            raise: std::mem::take(&mut self.raise),
        }
    }
}

enum Event {
    Show,
    Exit,
    Mute,
    Bypass,
    Stop,
    Profile(String),
    Closed(u32),
    Query(u32, Box<Request>, mpsc::Sender<Reply>),
}
struct Host {
    control: Controller,
    proxy: EventLoopProxy<Event>,
    child: Option<Child>,
    tray: Option<crate::Tray>,
    keys: Option<GlobalHotKeyManager>,
    initialized: bool,
    processes: sysinfo::System,
    scan: Option<Instant>,
    last: Instant,
    warning: Option<String>,
}
impl Host {
    fn show(&mut self) -> Result<()> {
        if let Some(child) = self.child.as_mut() {
            if child.try_wait()?.is_none() {
                self.control.raise = true;
                return Ok(());
            }
        }
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--window")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let id = child.id();
        let mut output = child.stdin.take().unwrap();
        let input = BufReader::new(child.stdout.take().unwrap());
        self.child = Some(child);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            for line in input.lines().map_while(Result::ok) {
                let Ok(cmd) = serde_json::from_str(&line) else {
                    continue;
                };
                let (tx, rx) = mpsc::channel();
                if proxy
                    .send_event(Event::Query(id, Box::new(cmd), tx))
                    .is_err()
                {
                    break;
                }
                let Ok(reply) = rx.recv() else { break };
                if serde_json::to_writer(&mut output, &reply).is_err()
                    || output.write_all(b"\n").is_err()
                    || output.flush().is_err()
                {
                    break;
                }
            }
            drop(output);
            let _ = proxy.send_event(Event::Closed(id));
        });
        Ok(())
    }
    fn flush(&mut self) {
        if let Err(e) = self.control.save() {
            self.warning = Some(format!("Не удалось сохранить настройки · {e}"))
        }
    }
}
impl ApplicationHandler<Event> for Host {
    fn resumed(&mut self, events: &ActiveEventLoop) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        self.tray = tray().ok();
        let proxy = self.proxy.clone();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let _ = proxy.send_event(match event.id.0.as_str() {
                "show" => Event::Show,
                "stop" => Event::Stop,
                "bypass" => Event::Bypass,
                "exit" => Event::Exit,
                "mute" => Event::Mute,
                id => Event::Profile(id.into()),
            });
        }));
        let mods = Some(Modifiers::CONTROL | Modifiers::SHIFT);
        let mute = HotKey::new(mods, Code::KeyM);
        self.keys = GlobalHotKeyManager::new().ok().filter(|k| {
            k.register_all(&[mute, HotKey::new(mods, Code::KeyB)])
                .is_ok()
        });
        let proxy = self.proxy.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
            if event.state == HotKeyState::Pressed {
                let _ = proxy.send_event(if event.id == mute.id() {
                    Event::Mute
                } else {
                    Event::Bypass
                });
            }
        }));
        if let Err(e) = self.show() {
            eprintln!("{e}");
            events.exit()
        }
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Show => {
                if let Err(e) = self.show() {
                    eprintln!("{e}")
                }
            }
            Event::Exit => events.exit(),
            Event::Profile(id) => {
                let settings = if let Some(name) = id.strip_prefix("profile/") {
                    self.control.config.profiles.get(name).copied()
                } else {
                    id.strip_prefix("preset/")
                        .and_then(|v| v.parse::<usize>().ok())
                        .filter(|&i| i < onda_core::NAMES.len())
                        .map(onda_core::preset)
                };
                if let Some(s) = settings {
                    let _ = self.control.apply(Request::Configure(s));
                }
            }
            Event::Stop => {
                let _ = self.control.apply(Request::Stop);
            }
            Event::Mute => {
                let _ = self.control.apply(Request::Mute);
            }
            Event::Bypass => {
                let _ = self.control.apply(Request::Bypass);
            }
            Event::Closed(pid) if self.child.as_ref().is_some_and(|c| c.id() == pid) => {
                if let Some(mut child) = self.child.take() {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
                self.flush();
                if self.tray.is_none() {
                    events.exit()
                }
            }
            Event::Closed(_) => {}
            Event::Query(pid, cmd, tx) => {
                if self.child.as_ref().is_some_and(|c| c.id() == pid) {
                    let mut reply = self.control.handle(*cmd, self.keys.is_some());
                    if reply.error.is_none() {
                        reply.error = self.warning.take()
                    }
                    let _ = tx.send(reply);
                }
            }
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if self.last.elapsed() >= Duration::from_secs(1) {
            self.last = Instant::now();
            let c = &mut self.control;
            let enabled = c.config.automatic && !c.config.rules.is_empty();
            if !enabled {
                self.scan = None;
            }
            if (!enabled && c.automation.current.is_some())
                || (enabled
                    && self
                        .scan
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(3)))
            {
                let running = if c.config.automatic && !c.config.rules.is_empty() {
                    self.scan = Some(Instant::now());
                    crate::rules::processes(&mut self.processes)
                } else {
                    Default::default()
                };
                c.automation
                    .update(&c.config, &running, &mut c.state.lock().unwrap().s);
            }
            if let Some(tray) = self.tray.as_mut() {
                let snapshot = c.state.lock().unwrap().clone();
                if let Err(e) = tray.refresh(&c.config, &snapshot, c.engine.is_some()) {
                    self.warning = Some(e.to_string());
                }
            }
            self.flush();
            if fs::remove_file(path().with_extension("show")).is_ok() {
                let _ = self.show();
            }
        }
        events.set_control_flow(ControlFlow::WaitUntil(self.last + Duration::from_secs(1)));
    }
    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.flush();
        self.control.engine = None;
        // The child's next request sees EOF when the event loop drops.
    }
}
pub fn run() -> Result<()> {
    let path = path();
    fs::create_dir_all(path.parent().unwrap())?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path.with_extension("lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            fs::write(path.with_extension("show"), "")?;
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    }
    crate::legacy::migrate(&path)?;
    let mut builder = EventLoop::<Event>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let events = builder.build()?;
    let (control, warning) = Controller::load();
    let mut host = Host {
        control,
        processes: sysinfo::System::new(),
        scan: None,
        proxy: events.create_proxy(),
        child: None,
        tray: None,
        keys: None,
        initialized: false,
        last: Instant::now(),
        warning,
    };
    events.run_app(&mut host)?;
    Ok(())
}

#[test]
fn reconnect_and_stop() {
    let mut c = Controller::default();
    for cmd in [Request::Mute, Request::Edit(2, 4.), Request::Stop] {
        let wire = serde_json::to_string(&cmd).unwrap();
        assert!(c
            .handle(serde_json::from_str(&wire).unwrap(), true)
            .error
            .is_none());
    }
    let wire = serde_json::to_string(&c.handle(Request::Hello, true)).unwrap();
    let reply: Reply = serde_json::from_str(&wire).unwrap();
    assert!(reply.state.unwrap().mute && !reply.active);
    assert_eq!(reply.config.unwrap().current.input, 4.);
    for cmd in [
        Request::Freeze,
        Request::Replay,
        Request::ApplyCalibration,
        Request::Calibrate,
    ] {
        assert!(c.apply(cmd).is_err());
    }
}

#[test]
fn mic_profile_changes_only_on_input_switch() {
    use Request::*;
    let mut c = Controller::default();
    let devices = |mic: &str, out: &str| Devices([mic.into(), out.into(), String::new()], None);
    let s = onda_core::preset(1);
    c.apply(Profiles([("Игра".into(), s)].into())).unwrap();
    c.apply(devices("USB", "")).unwrap();
    c.apply(Bind(Some("Игра".into()))).unwrap();
    assert!(c.state.lock().unwrap().s == s);
    c.apply(Edit(2, 7.)).unwrap();
    c.apply(devices("USB", "cable")).unwrap();
    assert_eq!(c.state.lock().unwrap().s.input, 7.);
    let saved = toml::to_string(&c.config).unwrap();
    c.config = toml::from_str(&saved).unwrap();
    c.apply(devices("Headset", "")).unwrap();
    c.apply(devices("USB", "")).unwrap();
    assert!(c.state.lock().unwrap().s == s);
    c.apply(Profiles(Default::default())).unwrap();
    assert!(c.config.bindings.is_empty());
    assert!(c.apply(Bind(Some("Игра".into()))).is_err());
}

#[test]
fn rules_survive_reconnect_but_temporary_profile_does_not_replace_baseline() {
    let mut c = Controller::default();
    let before = c.state.lock().unwrap().s;
    let profile = onda_core::preset(2);
    c.apply(Request::Profiles([("Стрим".into(), profile)].into()))
        .unwrap();
    c.apply(Request::AddRule(crate::rules::Rule {
        app: "OBS".into(),
        profile: "Стрим".into(),
    }))
    .unwrap();
    c.apply(Request::Automatic).unwrap();
    c.automation.update(
        &c.config,
        &["obs".into()].into(),
        &mut c.state.lock().unwrap().s,
    );
    let reply = c.handle(Request::Hello, false);
    assert!(reply.state.unwrap().s == profile);
    let saved = toml::to_string(&reply.config.unwrap()).unwrap();
    let cfg: Config = toml::from_str(&saved).unwrap();
    assert!(cfg.current == before && cfg.automatic && cfg.rules.len() == 1);
    c.apply(Request::Profiles(Default::default())).unwrap();
    assert!(c.config.rules.is_empty());
}

#[test]
fn explicit_local_test_survives_relaunch_and_device_refresh() {
    let mut c = Controller::default();
    let names = ["USB".into(), String::new(), String::new()];
    c.apply(Request::Devices(names, Some(String::new())))
        .unwrap();
    let saved = toml::to_string(&c.config).unwrap();
    let restored: Config = toml::from_str(&saved).unwrap();
    let outputs = ["Onda Mic".to_owned()];
    assert_eq!(
        crate::audio::resolve_output(&outputs, restored.output_choice.as_deref()),
        ""
    );
    let legacy = saved
        .lines()
        .filter(|l| !l.starts_with("output_choice"))
        .collect::<Vec<_>>()
        .join("\n");
    let restored: Config = toml::from_str(&legacy).unwrap();
    assert_eq!(
        crate::audio::resolve_output(&outputs, restored.output_choice.as_deref()),
        outputs[0]
    );
}

#[test]
fn broken_settings_are_never_overwritten() {
    let dir = std::env::temp_dir().join(format!("onda-bad-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("settings.toml");
    assert!(read_config(&file).unwrap().1.is_none());
    for bytes in [b"bad = [".as_slice(), &[255]] {
        fs::write(&file, bytes).unwrap();
        assert!(read_config(&file).unwrap().1.is_some());
        assert!(!file.exists());
    }
    assert_eq!(fs::read(dir.join("settings.bad.toml")).unwrap(), b"bad = [");
    assert_eq!(fs::read(dir.join("settings.bad.1.toml")).unwrap(), [255]);
    assert!(read_config(&dir).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn polls_send_levels_until_a_control_changes() {
    let mut c = Controller::default();
    assert!(c.handle(Request::Hello, false).state.is_some());
    c.state.lock().unwrap().meters = [0.1; 4];
    let reply = c.handle(Request::Poll, false);
    assert!(reply.state.is_none());
    assert_eq!(reply.levels, Some([0.1; 4]));
    c.state.lock().unwrap().mute = true;
    assert!(c.handle(Request::Poll, false).state.unwrap().mute);
}

#[test]
fn undo_deletion_keeps_rules_bindings_and_subsequent_audio_edits() {
    use Request::*;
    let mut c = Controller::default();
    c.config.names[0] = "USB".into();
    c.apply(Profiles([("A".into(), onda_core::preset(1))].into()))
        .unwrap();
    c.apply(Bind(Some("A".into()))).unwrap();
    for app in ["first", "second"] {
        c.apply(AddRule(crate::rules::Rule {
            app: app.into(),
            profile: "A".into(),
        }))
        .unwrap();
    }
    assert!(c.apply(RuleEdit(0, -1)).is_err());
    c.apply(RuleEdit(0, 1)).unwrap();
    assert_eq!(c.config.rules[0].app, "first");
    c.apply(RuleEdit(0, 0)).unwrap();
    assert_eq!(c.config.rules.len(), 1);
    c.apply(UndoLibrary).unwrap();
    assert_eq!(c.config.rules[0].app, "first");
    let previous = c.config.clone();
    c.apply(Profiles(Default::default())).unwrap();
    assert!(c.config.rules.is_empty() && c.config.bindings.is_empty());
    c.apply(Edit(1, -8.)).unwrap();
    c.apply(UndoLibrary).unwrap();
    assert!(
        c.config.profiles == previous.profiles
            && c.config.rules == previous.rules
            && c.config.bindings == previous.bindings
    );
    assert_eq!(c.state.lock().unwrap().s.output, -8.);
    assert!(c.apply(UndoLibrary).is_err());
}

#[test]
fn denied_device_selection_returns_the_authoritative_value() {
    let mut c = Controller::default();
    c.apply(Request::Channel(2)).unwrap();
    let result = c.handle(Request::Channel(5), false);
    assert!(result.error.is_some());
    assert_eq!(result.config.unwrap().channel, 2);
    let result = c.handle(Request::Monitor, false);
    assert!(result.error.is_some() && !result.state.unwrap().monitor);
}
