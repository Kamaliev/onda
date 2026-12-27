#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod adaptive;
mod audio;
mod benchmark;
mod clip;
mod health;
mod isolation;
mod legacy;
mod priority;
mod rules;
mod signal;
mod speaker;
mod tone;
mod updates;
use audio::*;
mod controls;
use controls::controls;
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode};
use std::{cell::RefCell, rc::Rc};
slint::include_modules!();
mod host;
use host::{request, Request};
use onda_core::*;
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use tray_icon::{
    menu::{Menu, MenuItem, Submenu},
    Icon, TrayIcon, TrayIconBuilder,
};
#[derive(Default, Serialize, Deserialize, PartialEq, Clone)]
struct Config {
    #[serde(default)]
    channel: u8,
    #[serde(default)]
    fixed_mode: bool,
    #[serde(default)]
    automatic: bool,
    #[serde(default)]
    rules: Vec<rules::Rule>,
    names: [String; 3],
    // None follows the preferred device. An explicit empty choice means local testing.
    #[serde(default)]
    output_choice: Option<String>,
    current: Settings,
    profiles: std::collections::BTreeMap<String, Settings>,
    #[serde(default)]
    bindings: std::collections::BTreeMap<String, String>,
}
fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_default()
        .join("Onda/settings.toml")
}
struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    mute_item: MenuItem,
    profile: MenuItem,
    profiles: Submenu,
    names: Vec<String>,
    last: String,
    last_profile: String,
}
impl Tray {
    fn refresh(&mut self, cfg: &Config, state: &State, active: bool) -> anyhow::Result<()> {
        if !cfg.profiles.keys().eq(self.names.iter()) {
            for item in self.profiles.items() {
                if let tray_icon::menu::MenuItemKind::MenuItem(entry) = item {
                    self.profiles.remove(&entry)?;
                }
            }
            self.names = cfg.profiles.keys().cloned().collect();
            for name in &self.names {
                self.profiles.append(&MenuItem::with_id(
                    format!("profile/{name}"),
                    name,
                    true,
                    None,
                ))?;
            }
            self.profiles.set_enabled(!self.names.is_empty());
        }
        let status = if !active {
            "Остановлено".to_string()
        } else if state.mute {
            "Микрофон отключён".to_string()
        } else {
            format!(
                "{} · {:.0} дБ",
                if state.status.is_empty() {
                    "Запуск…"
                } else {
                    &state.status
                },
                db(state.meters[1])
            )
        };
        let profile = cfg
            .profiles
            .iter()
            .find(|(_, s)| **s == state.s)
            .map(|(name, _)| name.as_str())
            .or_else(|| {
                NAMES
                    .iter()
                    .enumerate()
                    .find(|(i, _)| preset(*i) == state.s)
                    .map(|(_, n)| *n)
            })
            .unwrap_or(if state.s == onda_core::broadcast() {
                "FIFINE A8 · Broadcast"
            } else {
                "Свои настройки"
            });
        let route = if cfg.names[1].is_empty() {
            "Без передачи"
        } else {
            legacy::label(&cfg.names[1])
        };
        let line = format!("{profile} · {route}");
        if self.last != status || self.last_profile != line {
            self.mute_item.set_text(if state.mute {
                "Включить микрофон"
            } else {
                "Отключить микрофон"
            });
            self.status.set_text(&status);
            self.profile.set_text(&line);
            self.icon.set_tooltip(Some(format!("{status} · {line}")))?;
            self.last = status;
            self.last_profile = line;
        }
        Ok(())
    }
}
fn tray() -> anyhow::Result<Tray> {
    let menu = Menu::new();
    let status = MenuItem::new("Onda", false, None);
    let profile = MenuItem::new("Профиль", false, None);
    let profiles = Submenu::new("Мои профили", false);
    let presets = Submenu::new("Готовые профили", true);
    for (i, name) in NAMES.iter().enumerate() {
        presets.append(&MenuItem::with_id(format!("preset/{i}"), name, true, None))?;
    }
    menu.append_items(&[&status, &profile, &presets, &profiles])?;
    let mute_item = MenuItem::with_id("mute", "Отключить микрофон", true, None);
    menu.append(&mute_item)?;
    for (id, label) in [
        ("show", "Открыть Onda"),
        ("bypass", "Вкл / выкл эффекты"),
        ("stop", "Остановить обработку"),
        ("exit", "Выйти"),
    ] {
        menu.append(&MenuItem::with_id(id, label, true, None))?
    }
    #[cfg(windows)]
    let icon = Icon::from_resource(1, Some((32, 32)))?;
    #[cfg(not(windows))]
    let icon = {
        let mut icon = vec![0; 32 * 32 * 4];
        for y in 0..32usize {
            for x in 0..32 {
                if y.abs_diff(16) < [5, 11, 15, 9, 5][(x / 7).min(4)] && x % 7 < 4 {
                    icon[(y * 32 + x) * 4..][..4].copy_from_slice(&[24, 117, 230, 255])
                }
            }
        }
        Icon::from_rgba(icon, 32, 32)?
    };
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .build()?;
    Ok(Tray {
        icon,
        mute_item,
        status,
        profile,
        profiles,
        names: Vec::new(),
        last: String::new(),
        last_profile: String::new(),
    })
}
fn launch() -> anyhow::Result<auto_launch::AutoLaunch> {
    Ok(auto_launch::AutoLaunchBuilder::new()
        .set_app_name("Onda")
        .set_app_path(&std::env::current_exe()?.to_string_lossy())
        .set_use_launch_agent(true)
        .build()?)
}
#[derive(Default)]
struct App {
    updates: updates::Updates,
    levels_only: bool,
    state: State,
    active: bool,
    host_pid: u32,
    rule: String,
    health_tick: Option<u64>,
    tone: tone::Tone,
    config: Config,
    shown: Option<Settings>,
    sys: sysinfo::System,
    menus: [Vec<(String, String)>; 3],
    native_output: Option<String>,
    setup_started: Option<Instant>,
    creating_mic: bool,

    test: Option<std::thread::JoinHandle<anyhow::Result<()>>>,
}
const EMPTY: [&str; 3] = ["Выберите микрофон", "Без передачи · тест", "Не выбраны"];
fn strings(items: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::from(
        items
            .into_iter()
            .map(SharedString::from)
            .collect::<Vec<_>>()
            .as_slice(),
    )
}
fn driver_installed() -> bool {
    cfg!(target_os = "macos")
        && std::path::Path::new("/Library/Audio/Plug-Ins/HAL/Onda.driver/Contents/MacOS/OndaHAL")
            .is_file()
}
fn legacy_driver_installed() -> bool {
    cfg!(target_os = "macos") && std::path::Path::new(legacy::DRIVER).is_dir()
}
fn installer() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let path = std::env::current_exe()
        .ok()?
        .parent()?
        .join("../Resources/Onda-Microphone.pkg");
    path.is_file().then_some(path)
}
impl App {
    fn new(ui: &MainWindow) -> anyhow::Result<Self> {
        ui.set_version(env!("CARGO_PKG_VERSION").into());
        let hello = request(Request::Hello)?;
        ui.set_shortcuts(
            if hello.keys {
                "Ctrl + Shift + M / B    Микрофон / эффекты"
            } else {
                "Горячие клавиши недоступны"
            }
            .into(),
        );
        let mut app = Self {
            state: hello.state.unwrap(),
            active: hello.active,
            config: hello.config.unwrap(),
            host_pid: hello.pid,
            rule: hello.rule,
            ..Default::default()
        };
        ui.set_undo_label(hello.undo_label.into());
        if let Some(e) = hello.error {
            ui.set_message(e.into());
        }
        app.refresh(ui);
        app.profiles(ui);
        app.sync(ui);
        ui.set_autostart(launch().is_ok_and(|a| a.is_enabled().unwrap_or(false)));
        Ok(app)
    }
    fn send(&mut self, ui: &MainWindow, cmd: Request) {
        match request(cmd) {
            Ok(reply) => {
                if let Some(error) = reply.error {
                    ui.set_message(error.into())
                }
                if let Some(config) = reply.config {
                    ui.set_undo_label(reply.undo_label.into());
                    self.config = config;
                    self.profiles(ui);
                }
                self.rule = reply.rule;
                self.active = reply.active;
                self.levels_only = reply.levels.is_some();
                if let Some(levels) = reply.levels {
                    self.state.meters = levels;
                }
                if let Some(state) = reply.state {
                    self.state = state;
                }
                if reply.raise {
                    let _ = ui.show();
                    ui.window().set_minimized(false);
                }
            }
            Err(_) => {
                let _ = slint::quit_event_loop();
            }
        }
    }
    fn refresh(&mut self, ui: &MainWindow) {
        self.menus[0] = device_menu(true)
            .into_iter()
            .filter(|(key, _)| !virtual_device(key))
            .collect();
        (self.menus[1], self.menus[2]) = device_menu(false)
            .into_iter()
            .partition(|(key, _)| virtual_device(key));
        let outputs: Vec<_> = self.menus[1].iter().map(|(key, _)| key.clone()).collect();
        self.native_output = outputs.iter().find(|d| native_device(d)).cloned();
        let available = self.native_output.is_some();
        let legacy = legacy_driver_installed();
        let pending = !legacy
            && driver_installed()
            && (!available || self.native_output.as_deref() == Some(legacy::MIC));
        // Opening Installer alone does not mean installation succeeded.
        if self.creating_mic && !legacy && (available || pending) && !self.active {
            self.config.output_choice = Some(
                self.native_output
                    .clone()
                    .unwrap_or_else(|| "Onda Mic".into()),
            );
            self.creating_mic = false;
        }
        ui.set_legacy_driver(legacy);
        ui.set_on_windows(cfg!(windows));
        ui.set_has_native(available);
        ui.set_waiting_driver(pending);
        ui.set_installable((!available || legacy) && !pending && installer().is_some());
        if available {
            self.setup_started = None;
        } else if pending && self.setup_started.is_none() {
            self.setup_started = Some(Instant::now());
        }
        let names = &mut self.config.names;
        if !self.active && names[0].is_empty() {
            names[0] = self.menus[0]
                .first()
                .map(|row| row.0.clone())
                .unwrap_or_default()
        }
        if !self.active {
            names[1] = resolve_output(&outputs, self.config.output_choice.as_deref())
        }
        let labels = |i: usize| {
            strings(
                (i != 0)
                    .then(|| EMPTY[i].to_owned())
                    .into_iter()
                    .chain(self.menus[i].iter().map(|row| row.1.clone())),
            )
        };
        ui.set_inputs(labels(0));
        ui.set_outputs(labels(1));
        ui.set_phones(labels(2));
        self.selections(ui);
        if !self.active {
            self.send(
                ui,
                Request::Devices(self.config.names.clone(), self.config.output_choice.clone()),
            )
        }
    }
    fn watch_setup(&mut self, ui: &MainWindow) {
        if self.active
            || self.test.is_some()
            || (self.native_output.is_some() && !ui.get_legacy_driver())
        {
            return;
        }
        if ui.get_installable() && driver_installed() && !legacy_driver_installed() {
            self.setup_started = Some(Instant::now());
            self.refresh(ui);
        } else if self
            .setup_started
            .is_some_and(|t| t.elapsed() < Duration::from_secs(60))
            && devices(false).iter().any(|s| native_device(s))
        {
            self.refresh(ui);
        } else {
            return;
        }
        if ui.get_native() && !ui.get_waiting_driver() {
            ui.set_message("Микрофон готов. Выберите его в игре или в Discord.".into());
        } else {
            ui.set_message("".into());
        }
    }
    fn selections(&self, ui: &MainWindow) {
        ui.set_selected(strings(self.config.names.iter().enumerate().map(
            |(i, n)| {
                if n.is_empty() {
                    EMPTY[i].into()
                } else {
                    self.menus[i]
                        .iter()
                        .find(|row| &row.0 == n)
                        .map(|row| row.1.clone())
                        .unwrap_or_else(|| legacy::label(base_name(n)).to_owned())
                }
            },
        )));
        ui.set_native(native_device(&self.config.names[1]));
    }
    fn profiles(&self, ui: &MainWindow) {
        ui.set_profiles(strings(self.config.profiles.keys().cloned()));
        ui.set_duplicate(self.config.profiles.contains_key(ui.get_draft().trim()));
        ui.set_rules(strings(
            self.config
                .rules
                .iter()
                .enumerate()
                .map(|(i, r)| format!("{}.  {}   →   {}", i + 1, r.app, r.profile)),
        ));
        ui.set_automatic(self.config.automatic);
    }
    fn profile(&mut self, ui: &MainWindow, op: &str, name: &str) {
        let name = name.trim();
        match op {
            "preset" => {
                if let Some(i) = NAMES.iter().position(|v| *v == name) {
                    self.send(ui, Request::Configure(preset(i)))
                }
            }
            "apply" => {
                if let Some(s) = self.config.profiles.get(name) {
                    self.send(ui, Request::Configure(*s))
                }
            }
            "save" if self.config.profiles.contains_key(name) => {
                ui.set_message("Это имя уже занято. Нажмите «Заменить» или измените имя.".into());
                return;
            }
            "save" | "replace" if !name.is_empty() => {
                self.config.profiles.insert(name.into(), self.state.s);
            }
            "bind" => self.send(ui, Request::Bind(Some(name.to_string()))),
            "unbind" => self.send(ui, Request::Bind(None)),
            "delete" => {
                self.config.profiles.remove(name);
            }
            _ => return,
        }
        if matches!(op, "delete" | "save" | "replace") {
            self.send(ui, Request::Profiles(self.config.profiles.clone()));
            self.profiles(ui)
        }
    }
    fn choose(&mut self, ui: &MainWindow, i: i32, value: &str) {
        match i {
            0..=2 => {
                let i = i as usize;
                self.config.names[i] = if value == EMPTY[i] {
                    String::new()
                } else if let Some(row) = self.menus[i].iter().find(|row| row.1 == value) {
                    row.0.clone()
                } else {
                    return;
                };
                if i == 1 {
                    self.creating_mic = false;
                    self.config.output_choice = Some(self.config.names[1].clone());
                }
                if !self.active {
                    self.send(
                        ui,
                        Request::Devices(
                            self.config.names.clone(),
                            self.config.output_choice.clone(),
                        ),
                    )
                }
                self.selections(ui);
            }
            3 => self.send(
                ui,
                Request::Mode(match value {
                    "Eco" => Mode::Eco,
                    "Studio" => Mode::Studio,
                    _ => Mode::Balanced,
                }),
            ),
            5 => self.send(
                ui,
                Request::Channel(match value {
                    "1" => 1,
                    "2" => 2,
                    "Сумма" => 3,
                    _ => 0,
                }),
            ),
            4 => self.send(ui, Request::Play(if value == "До" { 1 } else { 2 })),
            _ => {}
        }
    }
    fn action(&mut self, ui: &MainWindow, op: &str) -> anyhow::Result<()> {
        match op {
            "check-update" => self.updates.check(ui),
            "download-update" => self.updates.download(ui)?,
            "power" if self.active => self.send(ui, Request::Stop),
            "power" => self.send(ui, Request::Start(self.config.names.clone())),
            "refresh" => self.refresh(ui),
            "undo-library" => self.send(ui, Request::UndoLibrary),
            "processes" => {
                let mut apps = rules::processes(&mut sysinfo::System::new())
                    .into_iter()
                    .filter(|n| !n.is_empty())
                    .collect::<Vec<_>>();
                apps.sort();
                ui.set_processes(strings(apps));
            }
            "test" => {
                let send = self.config.names[1].clone();
                self.test = Some(std::thread::spawn(move || check_route(send)))
            }
            "use-native" => {
                if let Some(name) = self.native_output.clone() {
                    self.choose(ui, 1, &name);
                }
            }
            "install" => {
                if let Some(p) = installer() {
                    anyhow::ensure!(
                        std::process::Command::new("/usr/bin/open")
                            .arg(p)
                            .status()?
                            .success(),
                        "Установщик недоступен"
                    );
                    self.setup_started = Some(Instant::now());
                    self.creating_mic = true;
                    ui.set_message("Завершите установку в macOS. Если микрофон не появился, перезагрузите Mac.".into())
                }
            }
            "cable" => {
                #[cfg(target_os = "windows")]
                let mut cmd = std::process::Command::new("explorer.exe");
                #[cfg(not(target_os = "windows"))]
                let mut cmd = std::process::Command::new("open");
                let mut child = cmd.arg("https://vb-audio.com/Cable/").spawn()?;
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            "auto" => {
                let l = launch()?;
                if l.is_enabled()? {
                    l.disable()?
                } else {
                    l.enable()?
                }
                ui.set_autostart(l.is_enabled()?);
            }
            "broadcast" => self.send(ui, Request::Configure(onda_core::broadcast())),
            "undo-tone" => {
                if let Some(base) = self.tone.base.take() {
                    self.tone = Default::default();
                    self.send(ui, Request::Configure(base));
                }
            }
            "export" => {
                let file = self.state.health.export()?;
                ui.set_message(format!("Отчёт сохранён · {}", file.display()).into());
            }
            "automatic" => self.send(ui, Request::Automatic),
            "adaptive" => self.send(ui, Request::Adaptive),
            "mute" => self.send(ui, Request::Mute),
            "monitor" => self.send(ui, Request::Monitor),
            "bypass" => self.send(ui, Request::Bypass),
            "effect" => self.send(ui, Request::Effect(ui.get_effect() as usize)),
            "record" => self.send(ui, Request::Record),
            "apply-calibration" => self.send(ui, Request::ApplyCalibration),
            "replay" => self.send(ui, Request::Replay),
            "freeze" => self.send(ui, Request::Freeze),
            "strict" => self.send(ui, Request::Strict),
            "voice" => self.send(ui, Request::Voice),
            "calibrate" => self.send(ui, Request::Calibrate),
            _ => {}
        }
        Ok(())
    }
    fn sync(&mut self, ui: &MainWindow) {
        if self.test.as_ref().is_some_and(|job| job.is_finished()) {
            let result = self
                .test
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Проверка прервана")));
            ui.set_message(match result {
                Ok(()) => "Сигнал получен".into(),
                Err(e) => e.to_string().into(),
            });
        }
        let a = &self.state;
        let active = self.active;
        self.config.current = a.s;
        self.tone.sync(a.s);
        ui.set_can_undo(self.tone.base.is_some());
        ui.set_warm(self.tone.values[0]);
        ui.set_clear_voice(self.tone.values[1]);
        ui.set_density(self.tone.values[2]);
        if self.shown != Some(a.s) {
            self.shown = Some(a.s);
            ui.set_studio(ModelRc::from(a.s.studio.as_slice()));
            ui.set_broadcast(a.s == onda_core::broadcast());
            ui.set_params(ModelRc::from(
                controls(&mut self.config.current, None).as_slice(),
            ));
            let mut enabled = a.s.on.to_vec();
            enabled.push(a.s.room_on);
            ui.set_enabled_fx(ModelRc::from(enabled.as_slice()));
            ui.set_mode(a.s.mode as i32);
            ui.set_preset((0..5).find(|i| preset(*i) == a.s).map_or(-1, |i| i as i32));
        }
        let current = if ui.get_broadcast() {
            "FIFINE A8 · Broadcast"
        } else if ui.get_preset() >= 0 {
            NAMES[ui.get_preset() as usize]
        } else {
            self.config
                .profiles
                .iter()
                .find(|(_, s)| **s == a.s)
                .map_or("Свои настройки", |(name, _)| name.as_str())
        };
        ui.set_rule(self.rule.as_str().into());
        ui.set_current_profile(current.into());
        ui.set_binding(
            self.config
                .bindings
                .get(&self.config.names[0])
                .map_or("", String::as_str)
                .into(),
        );
        ui.set_active(active);
        ui.set_muted(a.mute);
        use isolation::Stage;
        ui.set_strict(a.strict);
        ui.set_voice_active(a.voice != Stage::Off);
        ui.set_voice_busy(a.voice.preparing());
        ui.set_voice_ready(a.voice == Stage::On);
        ui.set_voice_title(
            match a.voice {
                Stage::Off => "Образец не записан".to_string(),
                Stage::Capture(left) => format!("Говорите как обычно · {} с", left.div_ceil(100)),
                Stage::Loading => "Подготовка модели…".to_string(),
                Stage::On if a.attenuating => "Другой голос приглушён".to_string(),
                Stage::On => "Изоляция включена".to_string(),
            }
            .into(),
        );
        ui.set_voice_progress(match a.voice {
            Stage::Capture(left) => 1. - left as f32 / isolation::LENGTH as f32,
            Stage::Off => 0.,
            _ => 1.,
        });
        ui.set_bypass(a.s.bypass);
        ui.set_testing(self.test.is_some());
        ui.set_channel(i32::from(self.config.channel));
        ui.set_monitor(a.monitor);
        ui.set_ready(active && a.ready);
        ui.set_playback(a.play as i32);
        self.levels(ui);
        let long_status = a.status.chars().count() > 30;
        ui.set_status_note(
            if !a.voice_error.is_empty() {
                a.voice_error.as_str()
            } else if long_status {
                a.status.as_str()
            } else {
                ""
            }
            .into(),
        );
        ui.set_status(
            if a.mute {
                "Микрофон отключён"
            } else if !active {
                "Остановлено"
            } else if long_status {
                "Проверьте устройство"
            } else if a.status.is_empty() {
                "Запуск…"
            } else {
                &a.status
            }
            .into(),
        );
        ui.set_replay(a.replay);
        ui.set_buffered((a.buffered / 100) as i32);
        ui.set_frozen(a.frozen);
        ui.set_can_apply(!a.applied && a.report.is_some_and(|r| r.advice().is_none()));
        ui.set_advice(match a.report {
            Some(_) if a.applied=>"Настройки применены. Сохраните их в своём профиле.".to_string(),
            Some(r)=>if let Some(msg)=r.advice(){msg.to_string()} else {
                let mut preview=a.s;
                let _=r.apply(&mut preview);
                format!("Вход {:+.0} дБ   ·   Экспандер {:.0} дБ   ·   Компрессор {:.0} дБ   ·   Шумоподавление {:.0}%",preview.input,preview.gate[0],preview.comp[0],preview.mix)
            },
            None=>"5 с тишины, 10 с обычной речи, 5 с громкой речи и 5 с набора текста.".to_string()
        }.into());
        ui.set_measurements(strings(a.report.map_or_else(
            || [const { String::new() }; 4],
            |r| [r.noise, r.speech, r.peak, r.keys].map(|v| format!("{v:.0} дБ")),
        )));
        ui.set_calibration(
            match a.calibrate {
                0 => String::new(),
                n @ 1..=500 => format!("Печатайте на клавиатуре · {} с", n.div_ceil(100)),
                n @ 501..=1000 => format!("Говорите громче · {} с", (n - 500).div_ceil(100)),
                n @ 1001..=2000 => format!("Говорите как обычно · {} с", (n - 1000).div_ceil(100)),
                n => format!("Сохраняйте тишину · {} с", (n - 2000).div_ceil(100)),
            }
            .into(),
        );
        ui.set_recording(
            if a.record == 0 {
                String::new()
            } else {
                format!("Запись · {} с", a.record.div_ceil(100))
            }
            .into(),
        );
        ui.set_adaptive(!a.fixed_mode);
        let h = a.health;
        let tick = h.frames / 100;
        if self.health_tick != Some(tick) {
            self.health_tick = Some(tick);
            if tick > 0 {
                ui.set_health(h.report().into());
            } else {
                ui.set_health(
                    "Запустите обработку. Первые измерения появятся через секунду.".into(),
                );
            }
        }
        ui.set_report_ready(h.frames >= 100);
        let mode = a.running.unwrap_or(a.s.mode);
        let actual = Settings { mode, ..a.s };
        let prefix = match a.voice {
            Stage::On => "Мой голос · модель 12 мс".to_string(),
            Stage::Capture(_) | Stage::Loading => "Образец · передача приостановлена".to_string(),
            Stage::Off => format!(
                "{}{mode:?} · модель {} мс",
                if mode != a.s.mode { "Авто · " } else { "" },
                actual.delay_ms()
            ),
        };
        ui.set_metrics(
            format!(
                "DSP {:.1} мс  ·  Сжатие {:.1} дБ  ·  Пропуски {}",
                a.meters[2], a.meters[3], a.drops
            )
            .into(),
        );
        ui.set_details(if !active {
            "".into()
        } else {
            format!(
                "{prefix}  ·  всего ≈{} мс{}",
                if a.voice == Stage::On {
                    12
                } else {
                    actual.delay_ms()
                } + actual.studio_delay_ms()
                    + h.queue_ms as usize
                    + h.buffer_ms as usize
                    + usize::from(!actual.bypass && actual.on[7]),
                if a.drops > 0 {
                    format!("  ·  Пропуски {}", a.drops)
                } else {
                    String::new()
                }
            )
            .into()
        });
    }
    fn levels(&self, ui: &MainWindow) {
        let a = &self.state;
        let active = self.active;
        let fall = |previous: f32, peak: f32| {
            let value = db(peak).max(previous - 2.4);
            if !active || value < -60. {
                -100.
            } else {
                value
            }
        };
        ui.set_input_db(fall(ui.get_input_db(), a.meters[0]));
        ui.set_output_db(if a.mute {
            -100.
        } else {
            fall(ui.get_output_db(), a.meters[1])
        });
    }
    fn stats(&mut self, ui: &MainWindow) {
        if let Ok(id) = sysinfo::get_current_pid() {
            let host = sysinfo::Pid::from_u32(self.host_pid);
            self.sys
                .refresh_processes(sysinfo::ProcessesToUpdate::Some(&[id, host]), true);
            let host_process = self.sys.process(host);
            if let Some(p) = self.sys.process(id) {
                let stats = format!(
                    "CPU  {:.1}%     RAM  {} МиБ",
                    (p.cpu_usage() + host_process.map_or(0., |h| h.cpu_usage()))
                        / std::thread::available_parallelism().map_or(1, |v| v.get()) as f32,
                    (p.memory() + host_process.map_or(0, |h| h.memory())) / 1048576
                );
                ui.set_stats(stats.into());
            }
        }
    }
}
fn main() -> anyhow::Result<()> {
    let command = std::env::args().nth(1);
    if matches!(command.as_deref(), Some("--check-voice" | "--check-strict")) {
        let files: Vec<_> = std::env::args().skip(2).collect();
        anyhow::ensure!(files.len() == 2, "--check-voice reference.wav mixed.wav");
        return benchmark::check_voice(
            &files[0],
            &files[1],
            command.as_deref() == Some("--check-strict"),
        );
    }
    if let Some(file) = std::env::args().nth(1).filter(|s| s.ends_with(".wav")) {
        return benchmark::benchmark(&file);
    }
    if std::env::args().nth(1).as_deref() != Some("--window") {
        return host::run();
    }
    let ui = MainWindow::new()?;
    let app = Rc::new(RefCell::new(App::new(&ui)?));
    // Keep callbacks independent of the window lifetime. Only the timer and
    // main function own the shared GUI state outside these closures.
    macro_rules! callback {
        ($method:ident, |$app:ident, $ui:ident, $($arg:ident),*| $body:block) => {
            let weak = ui.as_weak();
            let shared = app.clone();
            ui.$method(move |$($arg),*| {
                let Some(window) = weak.upgrade() else { return };
                let $ui = &window;
                let $app = &mut *shared.borrow_mut();
                $ui.set_message("".into());
                $body
                $app.sync($ui);
            });
        }
    }
    callback!(on_action, |app, ui, op| {
        if let Err(e) = app.action(ui, &op) {
            ui.set_message(e.to_string().into());
        }
    });
    callback!(on_choose, |app, ui, index, value| {
        app.choose(ui, index, &value);
    });
    callback!(on_studio_edit, |app, ui, i, v| {
        let mut s = app.state.s;
        s.studio[i as usize] = v;
        app.send(ui, Request::Configure(s));
    });
    callback!(on_tone, |app, ui, i, v| {
        let s = app.tone.adjust(app.state.s, i as usize, v);
        app.send(ui, Request::Configure(s));
    });
    callback!(on_edit, |app, ui, index, value| {
        app.send(ui, Request::Edit(index as usize, value));
    });
    callback!(on_add_rule, |app, ui, process, profile| {
        app.send(
            ui,
            Request::AddRule(rules::Rule {
                app: process.trim().into(),
                profile: profile.to_string(),
            }),
        );
    });
    callback!(on_rule_edit, |app, ui, i, raise| {
        app.send(ui, Request::RuleEdit(i as usize, raise));
    });
    callback!(on_check_name, |app, ui, name| {
        ui.set_duplicate(app.config.profiles.contains_key(name.trim()));
    });
    callback!(on_profile, |app, ui, op, name| {
        app.profile(ui, &op, &name);
    });
    ui.show()?;
    let timer = Rc::new(Timer::default());
    let control = Rc::downgrade(&timer);
    let mut fast = false;
    let weak = ui.as_weak();
    let shared = app.clone();
    let mut last = Instant::now() - Duration::from_secs(2);
    timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        let Some(ui) = weak.upgrade() else { return };
        let mut app = shared.borrow_mut();
        app.send(&ui, Request::Poll);
        let animate = ui.window().is_visible() && app.active;
        if fast != animate {
            fast = animate;
            if let Some(t) = control.upgrade() {
                t.set_interval(Duration::from_millis(if fast { 40 } else { 500 }));
            }
        }
        let tick = last.elapsed() >= Duration::from_secs(1);
        if ui.window().is_visible() {
            if app.levels_only && !tick && app.test.is_none() {
                app.levels(&ui);
            } else if tick || app.active || app.test.is_some() {
                app.sync(&ui);
            }
            if tick {
                app.updates.tick(&ui);
                app.watch_setup(&ui);
                app.stats(&ui)
            }
        }
        if tick {
            last = Instant::now();
        }
    });
    slint::run_event_loop()?;
    Ok(())
}
#[test]
fn profiles_round_trip() {
    let mut cfg = Config::default();
    for (i, key) in NAMES.iter().enumerate() {
        cfg.profiles.insert(key.to_string(), preset(i));
    }
    let text = toml::to_string(&cfg).unwrap();
    assert!(toml::from_str::<Config>(&text).unwrap() == cfg);
}

#[test]
fn legacy_config() {
    let old = toml::to_string(&Config::default())
        .unwrap()
        .lines()
        .filter(|s| {
            !["room", "fixed_mode", "[bindings]"]
                .iter()
                .any(|key| s.starts_with(key))
        })
        .collect::<Vec<_>>()
        .join("\n");
    let cfg: Config = toml::from_str(&old).unwrap();
    assert!(cfg == Config::default());
}
