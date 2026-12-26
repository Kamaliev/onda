use crate::MainWindow;
use anyhow::{ensure, Context, Result};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

const LATEST: &str = "https://api.github.com/repos/Kamaliev/onda/releases/latest";
const ASSET: &str = if cfg!(windows) {
    "Onda-Setup.exe"
} else {
    "Onda-macOS.zip"
};
const MAX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Clone, Debug)]
struct Update {
    version: Version,
    size: u64,
    digest: String,
}

fn select(release: Release, current: &Version) -> Result<Option<Update>> {
    if release.draft || release.prerelease {
        return Ok(None);
    }
    let version = Version::parse(release.tag_name.strip_prefix('v').context("Тег без v")?)?;
    if !version.pre.is_empty()
        || !version.build.is_empty()
        || !version.cmp_precedence(current).is_gt()
    {
        return Ok(None);
    }
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == ASSET)
        .context("Нет сборки")?;
    ensure!((1..=MAX_BYTES).contains(&asset.size), "Неверный размер");
    let digest = asset.digest.context("Нет SHA-256")?;
    ensure!(
        digest
            .strip_prefix("sha256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
        "Неверный SHA-256"
    );
    Ok(Some(Update {
        version,
        size: asset.size,
        digest: digest.to_ascii_lowercase(),
    }))
}

fn client(seconds: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .user_agent(concat!("Onda/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(Duration::from_secs(seconds)))
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::NativeTls)
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .into()
}

fn latest(current: &str) -> Result<Option<Update>> {
    let json = client(15)
        .get(LATEST)
        .call()?
        .body_mut()
        .with_config()
        .limit(1024 * 1024)
        .read_to_vec()?;
    select(serde_json::from_slice(&json)?, &Version::parse(current)?)
}

impl Update {
    fn download(&self, dir: &Path, progress: &AtomicU64) -> Result<PathBuf> {
        let url = format!(
            "https://github.com/Kamaliev/onda/releases/download/v{}/{ASSET}",
            self.version
        );
        let mut response = client(600).get(&url).call()?;
        self.save(response.body_mut().as_reader(), dir, progress)
    }

    fn save(&self, mut source: impl Read, dir: &Path, progress: &AtomicU64) -> Result<PathBuf> {
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        let mut hash = Sha256::new();
        let mut received = 0;
        let mut buf = [0; 65536];
        loop {
            let count = source.read(&mut buf)?;
            if count == 0 {
                break;
            }
            received += count as u64;
            ensure!(received <= self.size, "Размер превышен");
            file.write_all(&buf[..count])?;
            hash.update(&buf[..count]);
            progress.store(received * 100 / self.size, Ordering::Relaxed);
        }
        ensure!(
            received == self.size && format!("sha256:{:x}", hash.finalize()) == self.digest,
            "Файл не прошёл проверку"
        );
        let (stem, ext) = ASSET.rsplit_once('.').unwrap();
        for n in 0..100 {
            let suffix = if n == 0 {
                String::new()
            } else {
                format!(" ({n})")
            };
            let path = dir.join(format!("{stem}-{}{suffix}.{ext}", self.version));
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(path),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => file = e.file,
                Err(e) => return Err(e.into()),
            }
        }
        anyhow::bail!("Имя файла занято")
    }
}

enum Outcome {
    Checked(Option<Update>),
    Saved(PathBuf),
}

#[derive(Default)]
pub struct Updates {
    last: Option<Instant>,
    available: Option<Update>,
    saved: Option<PathBuf>,
    job: Option<JoinHandle<Result<Outcome>>>,
    progress: Option<Arc<AtomicU64>>,
}

impl Updates {
    pub fn check(&mut self, ui: &MainWindow) {
        if self.job.is_some() {
            return;
        }
        self.last = Some(Instant::now());
        ui.set_update_busy(true);
        ui.set_update_status("Проверяем GitHub…".into());
        self.job = Some(std::thread::spawn(|| {
            latest(env!("CARGO_PKG_VERSION")).map(Outcome::Checked)
        }));
    }

    pub fn download(&mut self, ui: &MainWindow) -> Result<()> {
        if self.job.is_some() {
            return Ok(());
        }
        if let Some(path) = self.saved.as_ref().filter(|p| p.is_file()) {
            #[cfg(windows)]
            std::process::Command::new("explorer.exe")
                .arg("/select,")
                .arg(path)
                .spawn()?;
            #[cfg(not(windows))]
            std::process::Command::new("/usr/bin/open")
                .arg("-R")
                .arg(path)
                .spawn()?;
            return Ok(());
        }
        let Some(update) = self.available.clone() else {
            return Ok(());
        };
        let dir = dirs::download_dir().context("Не найдена папка загрузок")?;
        self.saved = None;
        ui.set_update_saved(false);
        ui.set_update_busy(true);
        ui.set_update_status("Скачивание · 0%".into());
        let progress = Arc::<AtomicU64>::default();
        self.progress = Some(progress.clone());
        self.job = Some(std::thread::spawn(move || {
            update.download(&dir, &progress).map(Outcome::Saved)
        }));
        Ok(())
    }

    pub fn tick(&mut self, ui: &MainWindow) {
        let Some(job) = &self.job else {
            if self
                .last
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(86400))
            {
                self.check(ui);
            }
            return;
        };
        if !job.is_finished() {
            if let Some(progress) = &self.progress {
                ui.set_update_status(
                    format!("Скачивание · {}%", progress.load(Ordering::Relaxed)).into(),
                );
            }
            return;
        }
        self.progress = None;
        ui.set_update_busy(false);
        let result = self
            .job
            .take()
            .unwrap()
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("Поток остановлен")));
        match result {
            Ok(Outcome::Checked(next)) => {
                if self.available.as_ref().map(|u| &u.digest) != next.as_ref().map(|u| &u.digest) {
                    self.saved = None;
                }
                self.available = next;
                ui.set_update_available(self.available.is_some());
                ui.set_update_saved(self.saved.is_some());
                ui.set_update_status(match &self.available {
                    None => "Установлена последняя версия".into(),
                    Some(u) if self.saved.is_some() => {
                        format!("Версия {} в загрузках", u.version).into()
                    }
                    Some(u) => {
                        format!("Доступна {} · {} МБ", u.version, u.size.div_ceil(1_000_000)).into()
                    }
                });
            }
            Ok(Outcome::Saved(path)) => {
                self.saved = Some(path);
                ui.set_update_saved(true);
                ui.set_update_status("Файл проверен и сохранён в загрузках".into());
            }
            Err(e) => {
                eprintln!("Onda update: {e:#}");
                ui.set_update_status("Ошибка обновления. Повторите попытку".into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease: false,
            assets: vec![Asset {
                name: ASSET.into(),
                size: 3,
                digest: Some(format!("sha256:{:x}", Sha256::digest(b"abc"))),
            }],
        }
    }

    #[test]
    fn stable_upgrades_only() {
        let v = Version::new(0, 1, 9);
        for tag in ["v0.1.8", "v0.1.9", "v0.2.0-beta.1"] {
            assert!(select(release(tag), &v).unwrap().is_none());
        }
        let mut r = release("v0.1.10");
        r.prerelease = true;
        assert!(select(r, &v).unwrap().is_none());
        assert_eq!(
            select(release("v0.1.10"), &v).unwrap().unwrap().version,
            Version::new(0, 1, 10)
        );
        assert!(select(release("v../file"), &v).is_err());
        let mut r = release("v1.0.0");
        r.assets[0].digest = None;
        assert!(select(r, &v).is_err());
        let mut r = release("v1.0.0");
        r.assets[0].name = "other".into();
        assert!(select(r, &v).is_err());
    }

    #[test]
    fn verified_download_preserves_existing_files() {
        let u = select(release("v1.0.0"), &Version::new(0, 1, 0))
            .unwrap()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let progress = AtomicU64::default();
        for bad in ["ab", "abd", "abcd"] {
            assert!(u.save(bad.as_bytes(), dir.path(), &progress).is_err());
            assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        }
        let first = u.save(&b"abc"[..], dir.path(), &progress).unwrap();
        std::fs::write(&first, b"old").unwrap();
        let second = u.save(&b"abc"[..], dir.path(), &progress).unwrap();
        assert_eq!(std::fs::read(first).unwrap(), b"old");
        assert_eq!(std::fs::read(second).unwrap(), b"abc");
        assert_eq!(progress.load(Ordering::Relaxed), 100);
    }

    #[test]
    #[ignore = "Downloads a release from GitHub"]
    fn github_download() -> Result<()> {
        let u = latest("0.0.0")?.context("Нет релиза")?;
        let dir = tempfile::tempdir()?;
        let path = u.download(dir.path(), &AtomicU64::default())?;
        assert_eq!(path.metadata()?.len(), u.size);
        println!("Verified {} ({} bytes)", u.version, u.size);
        Ok(())
    }
}
