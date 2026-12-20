use crate::actions::{Linux, Runner};
use std::path::PathBuf;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::watch;

/// Parses a Hyprland `socket2` event line (`activewindow>>CLASS,TITLE`) into lowercase window class.
pub fn parse_hyprland_activewindow(line: &str) -> Option<String> {
    let rest = line.strip_prefix("activewindow>>")?;
    let class = rest.split(',').next()?.trim();
    (!class.is_empty()).then(|| class.to_lowercase())
}

/// Resolves the active Hyprland `socket2` IPC path from environment variables.
pub fn hyprland_socket2_path() -> Option<PathBuf> {
    let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
        .ok()
        .filter(|s| !s.trim().is_empty())?;
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/tmp".to_string());
    let candidate = PathBuf::from(&runtime_dir)
        .join("hypr")
        .join(&sig)
        .join(".socket2.sock");
    if candidate.exists() {
        Some(candidate)
    } else {
        let legacy = PathBuf::from("/tmp")
            .join("hypr")
            .join(&sig)
            .join(".socket2.sock");
        legacy.exists().then_some(legacy)
    }
}

/// Event-driven Hyprland `socket2` IPC listener for instant per-window keyboard layout switching
/// and automatic Steam Gaming profile switching.
pub async fn watch_hyprland_socket2(
    mut rules_rx: watch::Receiver<(super::Rules, String)>,
    on_profile: impl Fn(&'static str) + Send + Sync + 'static,
    on_status: impl Fn(String) + Send + Sync + 'static,
) {
    loop {
        let (r, _) = rules_rx.borrow_and_update().clone();
        if !(r.layout || r.game) {
            if rules_rx.changed().await.is_err() {
                break;
            }
            continue;
        }

        let Some(sock_path) = hyprland_socket2_path() else {
            tokio::select! {
                res = rules_rx.changed() => if res.is_err() { break; },
                _ = tokio::time::sleep(std::time::Duration::from_secs(8)) => {}
            }
            continue;
        };

        let Ok(stream) = UnixStream::connect(&sock_path).await else {
            tokio::select! {
                res = rules_rx.changed() => if res.is_err() { break; },
                _ = tokio::time::sleep(std::time::Duration::from_secs(5)) => {}
            }
            continue;
        };

        let mut lines = BufReader::new(stream).lines();
        let mut last_class = String::new();

        loop {
            tokio::select! {
                res = rules_rx.changed() => {
                    if res.is_err() { return; }
                    let (next, _) = rules_rx.borrow_and_update().clone();
                    if !(next.layout || next.game) {
                        break;
                    }
                    last_class.clear();
                }
                ev = lines.next_line() => {
                    match ev {
                        Ok(Some(line)) => {
                            let Some(class) = parse_hyprland_activewindow(&line) else {
                                continue;
                            };
                            if class == last_class {
                                continue;
                            }
                            last_class = class.clone();
                            let (cur, _) = rules_rx.borrow().clone();
                            if cur.game && class.starts_with("steam_app_") {
                                on_profile("Игровой");
                            }
                            if cur.layout
                                && let Some(idx) = super::match_window_rule(&class, &cur.rules)
                                && let Err(e) = Linux
                                    .run("hyprctl", &["switchxkblayout", "all", &idx.to_string()])
                                    .await
                            {
                                on_status(e);
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            }
        }
    }
}

/// Real event-driven `wl-paste --watch` clipboard cleaner that strips tracking query parameters
/// immediately whenever a URL is copied, without polling.
pub async fn watch_clipboard_clean_urls(
    mut enabled_rx: watch::Receiver<bool>,
    on_cleaned: impl Fn(String) + Send + Sync + 'static,
) {
    loop {
        if !*enabled_rx.borrow_and_update() {
            if enabled_rx.changed().await.is_err() {
                break;
            }
            continue;
        }

        // `wl-paste --watch` invokes a lightweight `printf tick\n` on every clipboard owner change.
        let mut child = match Command::new("wl-paste")
            .args(["--type", "text", "--watch", "printf", "tick\n"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(_) => {
                tokio::select! {
                    res = enabled_rx.changed() => if res.is_err() { break; },
                    _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
                }
                continue;
            }
        };

        let Some(stdout) = child.stdout.take() else {
            break;
        };
        let mut lines = BufReader::new(stdout).lines();

        loop {
            tokio::select! {
                res = enabled_rx.changed() => {
                    if res.is_err() || !*enabled_rx.borrow_and_update() {
                        let _ = child.kill().await;
                        break;
                    }
                }
                tick = lines.next_line() => {
                    match tick {
                        Ok(Some(_)) => {
                            if super::clipboard(true).await.is_ok() {
                                on_cleaned("Ссылка автоматически очищена от трекеров".into());
                            }
                        }
                        Ok(None) | Err(_) => break,
                    }
                }
            }
        }
    }
}

/// Holds a Wayland/systemd idle+sleep inhibit lock (`systemd-inhibit`) while Caffeine is active,
/// releasing it immediately when toggled off or when NEXUS exits (`kill_on_drop(true)`).
pub async fn watch_caffeine(
    mut enabled_rx: watch::Receiver<bool>,
    on_status: impl Fn(String) + Send + Sync + 'static,
) {
    loop {
        if !*enabled_rx.borrow_and_update() {
            if enabled_rx.changed().await.is_err() {
                break;
            }
            continue;
        }

        let mut child = match Command::new("systemd-inhibit")
            .args([
                "--what=idle:sleep",
                "--who=NEXUS Desktop",
                "--why=Режим Кофеин (не гасить экран)",
                "sleep",
                "infinity",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => {
                on_status("Кофеин включён: экран и сон заблокированы".into());
                c
            }
            Err(_) => {
                on_status("Не найден systemd-inhibit для режима Кофеин".into());
                if enabled_rx.changed().await.is_err() {
                    break;
                }
                continue;
            }
        };

        loop {
            tokio::select! {
                res = enabled_rx.changed() => {
                    if res.is_err() || !*enabled_rx.borrow_and_update() {
                        let _ = child.kill().await;
                        on_status("Кофеин отключён".into());
                        break;
                    }
                }
                _ = child.wait() => {
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_socket2_activewindow_events() {
        assert_eq!(
            parse_hyprland_activewindow("activewindow>>org.telegram.desktop,Telegram (3)"),
            Some("org.telegram.desktop".into())
        );
        assert_eq!(
            parse_hyprland_activewindow("activewindow>>Kitty,~/projects"),
            Some("kitty".into())
        );
        assert_eq!(parse_hyprland_activewindow("workspace>>2"), None);
        assert_eq!(parse_hyprland_activewindow("activewindow>>,"), None);
    }
}
