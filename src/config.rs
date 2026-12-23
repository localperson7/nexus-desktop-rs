use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub options: Options,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default = "default_profile")]
    pub active_profile: String,
    #[serde(default)]
    pub custom_profiles: Vec<Profile>,
    #[serde(default = "default_refresh_ms")]
    pub refresh_interval_ms: u64,
}

fn default_profile() -> String {
    "Рабочий".to_string()
}

const fn default_refresh_ms() -> u64 {
    1000
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            reduced_motion: false,
            active_profile: default_profile(),
            custom_profiles: Vec::new(),
            options: Options::default(),
            refresh_interval_ms: default_refresh_ms(),
        }
    }
}

impl AppConfig {
    /// Resolves the config path under `XDG_CONFIG_HOME/nexus-rs/settings.json`
    /// (falling back to `$HOME/.config/nexus-rs/settings.json`), never touching `~/.config/nexus`.
    pub fn default_path() -> Option<PathBuf> {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
            && !xdg.trim().is_empty()
        {
            return Some(PathBuf::from(xdg).join("nexus-rs").join("settings.json"));
        }
        std::env::var("HOME")
            .ok()
            .filter(|h| !h.trim().is_empty())
            .map(|home| {
                PathBuf::from(home)
                    .join(".config")
                    .join("nexus-rs")
                    .join("settings.json")
            })
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => {
                let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
                if !cfg
                    .custom_profiles
                    .iter()
                    .any(|p| p.name == cfg.active_profile)
                {
                    let mapped = match cfg.active_profile.as_str() {
                        "Игровой режим" => "Игровой",
                        "Ночной режим" => "Ночной",
                        "Работа и код" => "Фокус / Код",
                        "Сбалансированный" => {
                            cfg.custom_profiles.push(Profile {
                                name: cfg.active_profile.clone(),
                                description: "Настройки предыдущей версии".into(),
                                volume: None,
                                quiet: false,
                                reduced: cfg.reduced_motion,
                            });
                            return cfg;
                        }
                        _ => return cfg,
                    };
                    cfg.active_profile = mapped.to_string();
                }
                cfg
            }
            Err(_) => Self::default(),
        }
    }

    pub fn load() -> Self {
        Self::default_path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    /// Where an unreadable settings file was put aside, if there is one. It may hold secrets.
    pub fn backup() -> Option<PathBuf> {
        Self::default_path()
            .map(|p| p.with_extension("broken.json"))
            .filter(|p| p.exists())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Ok(raw) = fs::read(path)
            && serde_json::from_slice::<Self>(&raw).is_err()
        {
            // Keep the unreadable file: it may hold keys and rules worth recovering by hand.
            let backup = path.with_extension("broken.json");
            if backup.exists() {
                return Err(std::io::Error::other(format!(
                    "файл настроек повреждён, копия уже есть: {}",
                    backup.display()
                )));
            }
            fs::rename(path, &backup)?;
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&backup, fs::Permissions::from_mode(0o600))?;
        }
        let tmp_path = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let payload = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        // A leftover from a crash would otherwise block saving.
        let _ = fs::remove_file(&tmp_path);
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp_path)?;
        if let Err(e) = f
            .write_all(payload.as_bytes())
            .and_then(|_| f.sync_all())
            .and_then(|_| fs::rename(&tmp_path, path))
        {
            let _ = fs::remove_file(tmp_path);
            return Err(e);
        }
        Ok(())
    }

    /// The file exists but cannot be read, so defaults are in use.
    pub fn damaged(path: &Path) -> bool {
        fs::read(path).is_ok_and(|raw| serde_json::from_slice::<Self>(&raw).is_err())
    }

    /// The profile can only switch animations off; the user's own choice stays untouched.
    pub fn motion_reduced(&self) -> bool {
        self.reduced_motion || self.active().is_some_and(|p| p.reduced)
    }

    pub fn active(&self) -> Option<Profile> {
        self.profiles()
            .into_iter()
            .find(|p| p.name == self.active_profile)
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path =
            Self::default_path().ok_or_else(|| std::io::Error::other("Нет каталога настроек"))?;
        self.save_to(&path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Output volume to set on activation; `None` leaves it alone.
    #[serde(default)]
    pub volume: Option<u8>,
    #[serde(default)]
    pub quiet: bool,
    #[serde(default)]
    pub reduced: bool,
}
impl AppConfig {
    pub fn profiles(&self) -> Vec<Profile> {
        [
            ("Игровой", "Игра и голосовая связь", 55, true, true),
            ("Рабочий", "Задачи, документы и встречи", 40, false, false),
            ("Ночной", "Тихо и без ярких цветов", 12, true, true),
            (
                "Фокус / Код",
                "Длинные сессии без отвлечений",
                40,
                true,
                true,
            ),
            ("Стрим / Медиа", "Просмотр, музыка и эфир", 45, false, false),
        ]
        .into_iter()
        .map(|(name, description, volume, quiet, reduced)| Profile {
            name: name.into(),
            description: description.into(),
            volume: Some(volume),
            quiet,
            reduced,
        })
        .chain(self.custom_profiles.iter().cloned())
        .collect()
    }
    pub fn select(&mut self, name: &str) -> Result<(), String> {
        let p = self
            .profiles()
            .into_iter()
            .find(|p| p.name == name)
            .ok_or("Нет такого профиля")?;
        self.active_profile = p.name;
        Ok(())
    }
    pub fn add(&mut self, mut p: Profile) -> Result<(), String> {
        p.name = p.name.trim().to_string();
        if p.name.is_empty() || p.name.chars().count() > 24 || p.description.chars().count() > 100 {
            return Err("Имя — 1–24 знака, описание — до 100".into());
        }
        if self
            .profiles()
            .iter()
            .any(|v| v.name.to_lowercase() == p.name.to_lowercase())
        {
            return Err("Такое имя уже есть".into());
        }
        self.active_profile = p.name.clone();
        self.custom_profiles.push(p);
        Ok(())
    }
    pub fn delete(&mut self, name: &str) -> Result<(), String> {
        let i = self
            .custom_profiles
            .iter()
            .position(|p| p.name == name)
            .ok_or("Встроенный профиль нельзя удалить")?;
        self.custom_profiles.remove(i);
        if self.active_profile == name {
            self.select(&default_profile())?
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn round_trip_isolated_config() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("nexus-rs").join("settings.json");

        let cfg = AppConfig {
            reduced_motion: true,
            active_profile: "Игровой".to_string(),
            refresh_interval_ms: 500,
            custom_profiles: Vec::new(),
            options: Options::default(),
        };
        cfg.save_to(&path).expect("save config");
        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn corrupt_config_falls_back_cleanly() {
        let dir = tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        fs::write(&path, "{ invalid json").expect("write");
        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded, AppConfig::default());
        assert!(AppConfig::damaged(&path));
        loaded.save_to(&path).unwrap();
        assert!(!AppConfig::damaged(&path));
        let backup = dir.path().join("settings.broken.json");
        assert_eq!(fs::read_to_string(backup).unwrap(), "{ invalid json");
    }

    #[test]
    fn profile_lifecycle() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("nexus-rs/settings.json");
        let mut c = AppConfig::default();
        assert_eq!(c.profiles().len(), 5);
        c.select("Ночной").unwrap();
        assert!(c.motion_reduced() && !c.reduced_motion);
        let mut p = c.profiles().remove(0);
        p.name = "Мой профиль".into();
        c.add(p.clone()).unwrap();
        assert!(c.add(p).is_err());
        c.save_to(&path).unwrap();
        let mut restored = AppConfig::load_from(&path);
        assert_eq!(restored, c);
        assert!(restored.delete("Рабочий").is_err());
        restored.delete("Мой профиль").unwrap();
        restored.save_to(&path).unwrap();
        assert_eq!(AppConfig::load_from(&path), AppConfig::default());
    }
    #[test]
    fn legacy_profile() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"active_profile":"Игровой режим","reduced_motion":false}"#,
        )
        .unwrap();
        let c = AppConfig::load_from(&path);
        assert_eq!(c.active_profile, "Игровой");
        assert!(!c.reduced_motion);
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub automation: crate::automations::Rules,
    // `theme`, `accent`, `glow`, `radius` and `opacity` belong to the interface of 0.2. They are
    // kept as they were, so an older NEXUS still finds the choices of its user.
    pub theme: i32,
    pub accent: i32,
    pub start: i32,
    pub local_model: String,
    /// Download folder; empty means the default one.
    pub media_dir: String,
    pub context: bool,
    pub processes: bool,
    pub cloud: bool,
    pub endpoint: String,
    pub key: String,
    pub model: String,
    pub user_name: String,
    /// Closing the window leaves NEXUS in the tray.
    pub tray: bool,
    /// The first trip to the tray has been explained.
    pub tray_explained: bool,
    /// 0 dark, 1 light, 2 follow the system.
    pub mode: i32,
    /// Percent.
    pub glow: i32,
    /// Pixels.
    pub radius: i32,
    /// Percent.
    pub opacity: i32,
    /// Strength of the liquid detail, percent.
    pub matter: i32,
    /// 0 maximum, 1 balanced, 2 economical.
    pub quality: i32,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            theme: 2,
            automation: Default::default(),
            accent: 0,
            start: 0,
            local_model: String::new(),
            media_dir: String::new(),
            context: false,
            processes: false,
            cloud: false,
            endpoint: "https://api.openai.com/v1".into(),
            key: String::new(),
            model: String::new(),
            user_name: String::new(),
            tray: true,
            tray_explained: false,
            mode: 0,
            glow: 40,
            radius: 12,
            opacity: 90,
            matter: 80,
            quality: 1,
        }
    }
}
impl std::fmt::Debug for Options {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Options (private)")
    }
}
#[test]
fn options_roundtrip() {
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("nexus-rs/settings.json");
    let c = AppConfig {
        options: Options {
            theme: 5,
            automation: Default::default(),
            accent: 1,
            start: 7,
            local_model: "local".into(),
            media_dir: "/tmp/media".into(),
            context: true,
            processes: true,
            cloud: true,
            endpoint: "https://example.invalid/v1".into(),
            model: "test".into(),
            key: "mock-secret".into(),
            user_name: "Тест".into(),
            tray: false,
            tray_explained: true,
            mode: 2,
            glow: 0,
            radius: 6,
            opacity: 100,
            matter: 35,
            quality: 2,
        },
        refresh_interval_ms: 2000,
        ..Default::default()
    };
    c.save_to(&path).unwrap();
    assert_eq!(AppConfig::load_from(&path), c);
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!format!("{c:?}").contains("mock-secret"));
}
