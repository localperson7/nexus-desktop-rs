//! The newest files of the downloads folder. Read only when asked, never opened or changed.
use crate::actions::Runner;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How many of them are shown.
pub const SHOWN: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recent {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub modified: SystemTime,
}

pub(crate) async fn folder(r: &impl Runner) -> Option<PathBuf> {
    let reported = r.run("xdg-user-dir", &["DOWNLOAD"]).await.ok();
    choose(
        reported.map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
    )
}

/// `xdg-user-dir` names the home folder itself when no downloads folder is set up.
fn choose(reported: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    reported
        .filter(|p| p.is_absolute() && home.as_ref().is_none_or(|h| p != h))
        .or_else(|| {
            let home = home.filter(|h| h.is_absolute())?;
            let russian = home.join("Загрузки");
            Some(if russian.is_dir() {
                russian
            } else {
                home.join("Downloads")
            })
        })
}

/// Files only: links, folders, hidden files and unfinished downloads are left out.
pub fn recent(dir: &Path) -> std::io::Result<Vec<Recent>> {
    const UNFINISHED: [&str; 6] = ["part", "crdownload", "download", "partial", "tmp", "aria2"];
    let mut files: Vec<Recent> = std::fs::read_dir(dir)?
        .flatten()
        .filter_map(|entry| {
            // Does not follow links.
            let meta = entry.metadata().ok().filter(|m| m.is_file())?;
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if name.starts_with('.') || UNFINISHED.contains(&kind.to_ascii_lowercase().as_str()) {
                return None;
            }
            Some(Recent {
                name: super::archive::readable(name),
                path: path.to_str()?.to_owned(),
                size: meta.len(),
                modified: meta.modified().ok()?,
            })
        })
        .collect();
    files.sort_by(|a, b| {
        b.modified
            .cmp(&a.modified)
            .then_with(|| a.name.cmp(&b.name))
    });
    files.truncate(SHOWN);
    Ok(files)
}

pub fn age(modified: SystemTime, now: SystemTime) -> String {
    let minutes = now
        .duration_since(modified)
        .map_or(0, |passed| passed.as_secs() / 60);
    match minutes {
        0 => crate::lang::t("только что").into(),
        1..60 => crate::tr!("{} мин назад", minutes),
        60..1440 => crate::tr!("{} ч назад", minutes / 60),
        _ => crate::tr!("{} дн. назад", minutes / 1440),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_folder_is_never_the_whole_home() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let own = Some(PathBuf::from("/mnt/files"));
        assert_eq!(choose(own.clone(), Some(home.clone())), own);
        let english = Some(home.join("Downloads"));
        assert_eq!(choose(Some(home.clone()), Some(home.clone())), english);
        assert_eq!(choose(Some("".into()), Some(home.clone())), english);
        std::fs::create_dir(home.join("Загрузки")).unwrap();
        assert_eq!(
            choose(None, Some(home.clone())),
            Some(home.join("Загрузки"))
        );
        assert_eq!(choose(None, None), None);
    }

    #[test]
    fn newest_finished_files_come_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let add = |name: &str, minutes: u64| {
            let file = std::fs::File::create(dir.path().join(name)).unwrap();
            file.set_modified(now - Duration::from_secs(minutes * 60))
                .unwrap();
        };
        for i in 0..8 {
            add(&format!("файл {i}.txt"), 10 + i);
        }
        add("свежий.zip", 1);
        add("Unconfirmed 1.crdownload", 0);
        add("video.mp4.PART", 0);
        add(".hidden", 0);
        std::fs::create_dir(dir.path().join("папка")).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", dir.path().join("ссылка")).unwrap();
        let found = recent(dir.path()).unwrap();
        assert_eq!(found.len(), SHOWN);
        assert_eq!(found[0].name, "свежий.zip");
        assert_eq!(found[1].name, "файл 0.txt");
        assert_eq!(Path::new(&found[0].path), dir.path().join("свежий.zip"));
        assert!(recent(&dir.path().join("нет")).is_err());
    }

    #[test]
    fn age_is_said_in_round_numbers() {
        let now = SystemTime::now();
        let ago = |minutes: u64| age(now - Duration::from_secs(minutes * 60), now);
        assert_eq!(ago(0), "только что");
        assert_eq!(ago(59), "59 мин назад");
        assert_eq!(ago(60), "1 ч назад");
        assert_eq!(ago(60 * 24 * 3), "3 дн. назад");
        // A clock that was set back is not an error.
        assert_eq!(age(now + Duration::from_secs(600), now), "только что");
    }
}
