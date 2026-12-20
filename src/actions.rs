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
            Ok("Снимок сохранён".into())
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
            Ok("Открыты загрузки".into())
        }
        4 => {
            match r.launch("hyprlock", &[]).await {
                Err(e) if e == "Не найден hyprlock" => {
                    r.run("loginctl", &["lock-session"]).await?;
                }
                x => x?,
            }
            Ok("Отправлен запрос блокировки".into())
        }
        5 => {
            for bin in ["kitty", "alacritty", "foot", "wezterm"] {
                match r.launch(bin, &[]).await {
                    Ok(()) => return Ok(format!("Запущен {bin}")),
                    Err(e) if e == format!("Не найден {bin}") => continue,
                    Err(e) => return Err(e),
                }
            }
            Err("Нет терминала kitty, alacritty, foot или wezterm".into())
        }
        _ => Err("Неизвестное действие".into()),
    }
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
