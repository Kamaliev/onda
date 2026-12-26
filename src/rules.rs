use crate::{Config, Settings};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub app: String,
    pub profile: String,
}

pub fn key(name: &str) -> String {
    let name = name.trim().to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_owned()
}

#[derive(Default)]
pub struct Automation {
    pub baseline: Option<Settings>,
    pub current: Option<Rule>,
}

impl Automation {
    pub fn update(&mut self, config: &Config, running: &HashSet<String>, settings: &mut Settings) {
        let next = config.rules.iter().find(|r| {
            config.automatic
                && running.contains(&key(&r.app))
                && config.profiles.contains_key(&r.profile)
        });
        if next == self.current.as_ref() {
            return;
        }
        if let Some(rule) = next {
            self.baseline.get_or_insert(*settings);
            *settings = config.profiles[&rule.profile];
        } else if let Some(base) = self.baseline.take() {
            *settings = base;
        }
        self.current = next.cloned();
    }
}

pub fn processes() -> HashSet<String> {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    system
        .processes()
        .values()
        .map(|p| key(&p.name().to_string_lossy()))
        .collect()
}

#[test]
fn priority_and_restore() {
    use rustcuster_core::preset;
    let mut config = Config {
        automatic: true,
        ..Default::default()
    };
    for (app, i) in [("OBS", 2), ("Discord.exe", 1)] {
        config.rules.push(Rule {
            app: app.into(),
            profile: app.into(),
        });
        config.profiles.insert(app.into(), preset(i));
    }
    let mut auto = Automation::default();
    let mut s = preset(4);
    let mut running = HashSet::from([key("Discord")]);
    auto.update(&config, &running, &mut s);
    assert!(s == preset(1));
    running.insert(key("obs.EXE"));
    auto.update(&config, &running, &mut s);
    assert!(s == preset(2));
    s.input = 3.;
    auto.update(&config, &running, &mut s);
    assert_eq!(s.input, 3.);
    running.remove("obs");
    auto.update(&config, &running, &mut s);
    assert!(s == preset(1));
    config.automatic = false;
    auto.update(&config, &running, &mut s);
    assert!(s == preset(4));
}

#[test]
fn detect_own_process() {
    let own = std::env::current_exe().unwrap();
    let name = key(&own.file_name().unwrap().to_string_lossy());
    assert!(processes()
        .iter()
        .any(|p| p.starts_with("rustcuster") && name.starts_with(p)));
}
