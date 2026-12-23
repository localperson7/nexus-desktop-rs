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
        crate::tr!("Не найден {}", bin)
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
            .ok_or(crate::lang::t("Не задан домашний каталог"))?;
        cmd.current_dir(home);
    }
    Ok(cmd)
}
impl Runner for Linux {
    async fn run(&self, bin: &str, args: &[&str]) -> Result<String> {
        let seconds = if matches!(bin, "slurp") {
            120
        } else if bin == "checkupdates" {
            40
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
        .map_err(|_| crate::tr!("{}: превышено время ожидания", bin))?
        .map_err(|e| error(bin, e))?;
        if !output.status.success() {
            // hyprctl prints its errors to stdout.
            let detail = if output.stderr.trim_ascii().is_empty() {
                String::from_utf8_lossy(&output.stdout)
            } else {
                String::from_utf8_lossy(&output.stderr)
            };
            let detail: String = match detail.lines().next() {
                Some(line) => line.chars().take(140).collect(),
                None => crate::tr!("код {}", output.status.code().unwrap_or(-1)),
            };
            return Err(format!("{bin}: {detail}"));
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
            let region = crate::automations::select_region().await?;
            let file = screenshot_path(r).await?;
            let name = file.to_str().ok_or(crate::lang::t("Неверный путь"))?;
            r.run("grim", &["-g", &region, name]).await?;
            Ok(crate::tr!("Снимок сохранён: {}", name))
        }
        1 | 2 => {
            let target = crate::audio::target(id == 1);
            r.run("wpctl", &["set-mute", target, "toggle"]).await?;
            let state = r.run("wpctl", &["get-volume", target]).await?;
            let (_, muted) = crate::audio::volume(&state)?;
            Ok(format!(
                "{} · {}",
                if id == 1 {
                    crate::lang::t("Микрофон")
                } else {
                    crate::lang::t("Звук")
                },
                if muted {
                    crate::lang::t("отключён")
                } else {
                    crate::lang::t("включён")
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
                .ok_or(crate::lang::t("Не найден каталог загрузок"))?;
            if !path.is_dir() {
                return Err(crate::tr!("Папки нет: {}", path.display()));
            }
            // Without a desktop portal xdg-open stays alive as long as the file manager does.
            r.launch(
                "xdg-open",
                &[path.to_str().ok_or(crate::lang::t("Неверный путь"))?],
            )
            .await?;
            Ok(crate::lang::t("Открываю папку «Загрузки»").into())
        }
        4 => {
            match r.launch("hyprlock", &[]).await {
                Err(e) if e == crate::lang::t("Не найден hyprlock") => {
                    r.run("loginctl", &["lock-session"]).await?;
                }
                x => x?,
            }
            Ok(crate::lang::t("Блокировка запрошена").into())
        }
        5 => {
            for bin in ["kitty", "alacritty", "foot", "wezterm"] {
                match r.launch(bin, &[]).await {
                    Ok(()) => return Ok(crate::tr!("Запущен терминал {}", bin)),
                    Err(e) if e == crate::tr!("Не найден {}", bin) => {
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            Err(crate::lang::t("Нет терминала kitty, alacritty, foot или wezterm").into())
        }
        6 => {
            // Safe thumbnail cache cleanup inside XDG_CACHE_HOME/thumbnails (never touches user configs)
            let cache_root = std::env::var_os("XDG_CACHE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
                .ok_or(crate::lang::t("Не найден каталог кэша"))?;
            let thumbs = cache_root.join("thumbnails");
            let freed_bytes = tokio::task::spawn_blocking(move || clean_dir_files(&thumbs))
                .await
                .map_err(|_| crate::lang::t("Ошибка очистки кэша"))?;
            let mib = freed_bytes as f64 / (1024.0 * 1024.0);
            if freed_bytes == 0 {
                Ok(crate::lang::t("Кэш миниатюр уже чист").into())
            } else {
                Ok(crate::tr!(
                    "Очищен кэш миниатюр: освобождено {} МБ",
                    format_args!("{mib:.1}")
                ))
            }
        }
        7 => {
            // Read-only: `checkupdates` syncs into its own temporary database.
            match r.run("checkupdates", &[]).await {
                Ok(list) => Ok(crate::tr!(
                    "Доступно обновлений: {}",
                    list.lines().filter(|l| !l.trim().is_empty()).count()
                )),
                // Documented exit status for "nothing to update".
                Err(e) if e == crate::lang::t("checkupdates: код 2") => {
                    Ok(crate::lang::t("Система обновлена").into())
                }
                Err(e) if e.starts_with(crate::lang::t("Не найден")) => Err(
                    crate::lang::t("Установите pacman-contrib, чтобы проверять обновления").into(),
                ),
                Err(e) => Err(crate::tr!("Не удалось проверить обновления ({})", e)),
            }
        }
        _ => Err(crate::lang::t("Неизвестное действие").into()),
    }
}

async fn screenshot_path(r: &impl Runner) -> Result<PathBuf> {
    let pictures = r
        .run("xdg-user-dir", &["PICTURES"])
        .await
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures")))
        .ok_or(crate::lang::t("Не найдена папка изображений"))?;
    let dir = pictures.join("Screenshots");
    std::fs::create_dir_all(&dir).map_err(|e| crate::tr!("Папка недоступна: {}", e))?;
    let stamp = r.run("date", &["+%Y-%m-%d_%H-%M-%S"]).await?;
    Ok(dir.join(format!("nexus_{stamp}.png")))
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
            ("kitty", "missing"),
            ("alacritty", ""),
            ("hyprlock", "missing"),
            ("loginctl lock-session", ""),
            ("xdg-user-dir DOWNLOAD", "/usr/share"),
            ("xdg-open /usr/share", ""),
            ("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", ""),
            (
                "wpctl get-volume @DEFAULT_AUDIO_SOURCE@",
                "Volume: 0.42 [MUTED]",
            ),
        ]));
        for id in [5, 4, 3, 1] {
            execute(&r, id).await.unwrap();
        }
        assert!(r.0.lock().unwrap().is_empty());
        assert!(execute(&r, 22).await.is_err());
        let missing = Mock(std::sync::Mutex::new(vec![(
            "xdg-user-dir DOWNLOAD",
            "/nonexistent/nexus",
        )]));
        assert!(execute(&missing, 3).await.is_err());
    }

    #[tokio::test]
    async fn update_check_reports_failures() {
        struct Fails(&'static str);
        impl Runner for Fails {
            async fn run(&self, _: &str, _: &[&str]) -> Result<String> {
                Err(self.0.into())
            }
            async fn launch(&self, _: &str, _: &[&str]) -> Result<()> {
                Ok(())
            }
        }
        assert!(execute(&Fails("checkupdates: код 2"), 7).await.is_ok());
        assert!(execute(&Fails("checkupdates: код 1"), 7).await.is_err());
        assert!(execute(&Fails("Не найден checkupdates"), 7).await.is_err());
    }
}
