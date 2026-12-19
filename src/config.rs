use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default = "default_profile")]
    pub active_profile: String,
    #[serde(default = "default_refresh_ms")]
    pub refresh_interval_ms: u64,
}

fn default_profile() -> String {
    "Сбалансированный".to_string()
}

const fn default_refresh_ms() -> u64 {
    1000
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            reduced_motion: false,
            active_profile: default_profile(),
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
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn load() -> Self {
        Self::default_path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_path = path.with_extension("json.tmp");
        let payload = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(&tmp_path, payload)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    pub fn save(&self) -> std::io::Result<()> {
        if let Some(path) = Self::default_path() {
            self.save_to(&path)?;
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
            active_profile: "Игровой режим".to_string(),
            refresh_interval_ms: 500,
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
    }
}
