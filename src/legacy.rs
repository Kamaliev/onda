// Names registered by previous installations. Keep them out of the UI.
use std::{fs, io, path::Path};

pub const DRIVER: &str = "/Library/Audio/Plug-Ins/HAL/RustCuster.driver";
pub const MIC: &str = "RustCuster Microphone";
pub const LABEL: &str = "Onda Mic (предыдущая версия)";

pub fn device(name: &str) -> bool {
    [MIC, "RustCuster Send", "RustCuster Audio"]
        .iter()
        .any(|old| {
            name.eq_ignore_ascii_case(old)
                || name
                    .strip_suffix(')')
                    .and_then(|s| s.rsplit_once('('))
                    .is_some_and(|(_, inner)| inner.eq_ignore_ascii_case(old))
        })
}

pub fn label(name: &str) -> &str {
    if device(name) {
        LABEL
    } else {
        name
    }
}

// Called under the Onda settings lock. Keep the original for rollback.
pub fn migrate(path: &Path) -> io::Result<()> {
    let Some(base) = path.parent().and_then(Path::parent) else {
        return Ok(());
    };
    let old = base.join("RustCuster/settings.toml");
    if !path.try_exists()? && old.is_file() {
        let tmp = path.with_extension("tmp");
        fs::copy(old, &tmp)?;
        fs::rename(tmp, path)?;
    }
    Ok(())
}

#[test]
fn migrate_once() {
    let base = std::env::temp_dir().join(format!("onda-settings-{}", std::process::id()));
    let old = base.join("RustCuster/settings.toml");
    let new = base.join("Onda/settings.toml");
    fs::create_dir(&base).unwrap();
    fs::create_dir(old.parent().unwrap()).unwrap();
    fs::create_dir(new.parent().unwrap()).unwrap();
    fs::write(&old, "profile = 2").unwrap();
    migrate(&new).unwrap();
    assert_eq!(fs::read(&old).unwrap(), fs::read(&new).unwrap());
    fs::write(&new, "profile = 3").unwrap();
    migrate(&new).unwrap();
    assert_eq!(fs::read_to_string(new).unwrap(), "profile = 3");
    fs::remove_dir_all(base).unwrap();
}
