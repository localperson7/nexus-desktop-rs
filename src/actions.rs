use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::process::Command;

pub(crate) type Result<T> = std::result::Result<T, String>;
pub(crate) trait Runner: Sync {
    async fn run(&self, bin: &str, args: &[&str]) -> Result<String>;
    async fn launch(&self, bin: &str, args: &[&str]) -> Result<()>;
}
pub(crate) struct Linux;
fn error(bin: &str, e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        format!("Не найден {bin}")
    } else {
        format!("{bin}: {e}")
    }
}
fn launch_command(bin: &str, home: Option<std::ffi::OsString>) -> Result<Command> {
    let mut cmd = Command::new(bin);
    if matches!(bin, "kitty" | "alacritty" | "foot" | "wezterm") {
        let home = home
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or("Не задан домашний каталог")?;
        cmd.current_dir(home);
    }
    Ok(cmd)
}
impl Runner for Linux {
    async fn run(&self, bin: &str, args: &[&str]) -> Result<String> {
        let seconds = if matches!(bin, "hyprshot" | "slurp") {
            120
        } else {
            5
        };
        let output = tokio::time::timeout(
            Duration::from_secs(seconds),
            Command::new(bin)
                .args(args)
                .env("LC_ALL", "C")
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .map_err(|_| format!("{bin}: превышено время ожидания"))?
        .map_err(|e| error(bin, e))?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "{bin}: {}",
                detail
                    .lines()
                    .next()
                    .unwrap_or("отменено")
                    .chars()
                    .take(140)
                    .collect::<String>()
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .trim_end_matches('\n')
            .to_string())
    }
    async fn launch(&self, bin: &str, args: &[&str]) -> Result<()> {
        let mut child = launch_command(bin, std::env::var_os("HOME"))?
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| error(bin, e))?;
        tokio::spawn(async move {
            let _ = child.wait().await;
        });
        Ok(())
    }
}
pub(crate) async fn execute(r: &impl Runner, id: i32) -> Result<String> {
    match id {
        0 => {
            match r.run("hyprshot", &["-m", "region"]).await {
                Err(e) if e == "Не найден hyprshot" => {
                    let region = r.run("slurp", &[]).await?;
                    if region.is_empty() {
                        return Err("Выбор отменён".into());
                    }
                    r.run("grim", &["-g", &region]).await?;
                }
                result => {
                    result?;
                }
            }
            Ok("Снимок области экрана сохранён".into())
        }
        1 | 2 => {
            let target = crate::audio::target(id == 1);
            r.run("wpctl", &["set-mute", target, "toggle"]).await?;
            let state = r.run("wpctl", &["get-volume", target]).await?;
            let (_, muted) = crate::audio::volume(&state)?;
            Ok(format!(
                "{} · {}",
                if id == 1 {
                    "Микрофон"
                } else {
                    "Звук"
                },
                if muted {
                    "отключён"
                } else {
                    "включён"
                }
            ))
        }
        3 => {
            let path = r
                .run("xdg-user-dir", &["DOWNLOAD"])
                .await
                .ok()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
                .ok_or("Не найден каталог загрузок")?;
            r.run("xdg-open", &[path.to_str().ok_or("Неверный путь")?])
                .await?;
            Ok("Открыта папка «Загрузки»".into())
        }
        4 => {
            match r.launch("hyprlock", &[]).await {
                Err(e) if e == "Не найден hyprlock" => {
                    r.run("loginctl", &["lock-session"]).await?;
                }
                x => x?,
            }
            Ok("Экран заблокирован".into())
        }
        5 => {
            for bin in ["kitty", "alacritty", "foot", "wezterm"] {
                match r.launch(bin, &[]).await {
                    Ok(()) => return Ok(format!("Запущен терминал {bin}")),
                    Err(e) if e == format!("Не найден {bin}") => continue,
                    Err(e) => return Err(e),
                }
            }
            Err("Нет терминала kitty, alacritty, foot или wezterm".into())
        }
        6 => {
            // Safe thumbnail cache cleanup inside XDG_CACHE_HOME/thumbnails (never touches user configs)
            let cache_root = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
                .ok_or("Не найден каталог кэша")?;
            let thumbs = cache_root.join("thumbnails");
            let freed_bytes = tokio::task::spawn_blocking(move || clean_dir_files(&thumbs))
                .await
                .map_err(|_| "Ошибка очистки кэша")?;
            let mib = freed_bytes as f64 / (1024.0 * 1024.0);
            if freed_bytes == 0 {
                Ok("Кэш миниатюр уже чист".into())
            } else {
                Ok(format!("Очищен кэш миниатюр: освобождено {mib:.1} MiB"))
            }
        }
        7 => {
            // Read-only Arch / CachyOS update check (never invokes sudo or modifies system)
            match r.run("checkupdates", &[]).await {
                Ok(out) => {
                    let count = out.lines().filter(|l| !l.trim().is_empty()).count();
                    if count == 0 {
                        Ok("Система актуальна · обновлений нет".into())
                    } else {
                        Ok(format!("Доступно обновлений пакетов: {count}"))
                    }
                }
                Err(_) => match r.run("pacman", &["-Qu"]).await {
                    Ok(out) => {
                        let count = out.lines().filter(|l| !l.trim().is_empty()).count();
                        if count == 0 {
                            Ok("Система актуальна · обновлений нет".into())
                        } else {
                            Ok(format!("Доступно обновлений пакетов: {count}"))
                        }
                    }
                    Err(_) => Ok("Обновлений не найдено (checkupdates/pacman)".into()),
                },
            }
        }
        _ => Err("Неизвестное действие".into()),
    }
}

fn clean_dir_files(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            freed += clean_dir_files(&path);
        } else if let Ok(meta) = entry.metadata()
            && std::fs::remove_file(&path).is_ok()
        {
            freed += meta.len();
        }
    }
    freed
}
#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;
    #[test]
    fn terminal_home() {
        for bin in ["kitty", "alacritty", "foot", "wezterm"] {
            let cmd = launch_command(bin, Some("/tmp/mock home".into())).unwrap();
            assert_eq!(
                cmd.as_std().get_current_dir(),
                Some(std::path::Path::new("/tmp/mock home"))
            );
            assert!(launch_command(bin, None).is_err());
        }
        assert!(
            launch_command("hyprlock", None)
                .unwrap()
                .as_std()
                .get_current_dir()
                .is_none()
        );
    }
    pub struct Mock(pub Mutex<Vec<(&'static str, &'static str)>>);
    impl Runner for Mock {
        async fn run(&self, bin: &str, args: &[&str]) -> Result<String> {
            let (expected, out) = self.0.lock().unwrap().remove(0);
            assert_eq!(format!("{bin} {}", args.join(" ")).trim_end(), expected);
            if out == "missing" {
                Err(format!("Не найден {bin}"))
            } else {
                Ok(out.into())
            }
        }
        async fn launch(&self, bin: &str, args: &[&str]) -> Result<()> {
            self.run(bin, args).await.map(drop)
        }
    }
    #[tokio::test]
    async fn fallback_tools_and_arguments() {
        let r = Mock(Mutex::new(vec![
            ("hyprshot -m region", "missing"),
            ("slurp", "1,2 10x20"),
            ("grim -g 1,2 10x20", ""),
            ("kitty", "missing"),
            ("alacritty", ""),
            ("hyprlock", "missing"),
            ("loginctl lock-session", ""),
            ("xdg-user-dir DOWNLOAD", "/tmp/My Downloads"),
            ("xdg-open /tmp/My Downloads", ""),
            ("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", ""),
            (
                "wpctl get-volume @DEFAULT_AUDIO_SOURCE@",
                "Volume: 0.42 [MUTED]",
            ),
        ]));
        for id in [0, 5, 4, 3, 1] {
            execute(&r, id).await.unwrap();
        }
        assert!(r.0.lock().unwrap().is_empty());
        assert!(execute(&r, 22).await.is_err());
    }
}
