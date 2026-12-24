use crate::actions::{Linux, Runner};
use crate::hypr::Hotkey;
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
                            {
                                let reply = Linux
                                    .run("hyprctl", &["switchxkblayout", "all", &idx.to_string()])
                                    .await;
                                match reply.as_deref().map(str::trim) {
                                    Ok("ok") => {}
                                    Ok(_) => on_status(crate::tr!("Раскладки №{} нет в настройках Hyprland", idx)),
                                    Err(e) => on_status(e.to_string()),
                                }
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

        // If Untitled Desktop dies the pipe breaks, and the helper stops its own parent.
        // Password managers mark their copies as `sensitive`; those are left unread.
        let mut child = match Command::new("wl-paste")
            .args([
                "--type",
                "text",
                "--watch",
                "sh",
                "-c",
                "trap '' PIPE; echo \"$CLIPBOARD_STATE\" 2>/dev/null || kill $PPID",
            ])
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
                        Ok(Some(state)) => {
                            if state != "sensitive" && super::clipboard(true, None).await.is_ok() {
                                on_cleaned(crate::lang::t("Из ссылки удалены рекламные метки").into());
                            }
                        }
                        Ok(None) | Err(_) => {
                            // The helper quit by itself: do not restart it in a tight loop.
                            tokio::select! {
                                _ = enabled_rx.changed() => {}
                                _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
                            }
                            break;
                        }
                    }
                }
            }
        }
    }
}

/// Keeps the screen on while enabled. `systemd-inhibit` covers sleep and hypridle; Caelestia
/// watches Wayland idle itself and ignores logind, so its own inhibitor is switched as well.
pub async fn watch_caffeine(
    mut enabled_rx: watch::Receiver<bool>,
    on_status: impl Fn(Result<String, String>) + Send + Sync + 'static,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    let mut lock: Option<tokio::process::Child> = None;
    let mut caelestia = false;
    loop {
        let enabled = *enabled_rx.borrow_and_update();
        if enabled && lock.is_none() {
            lock = Command::new("systemd-inhibit")
                .args([
                    "--what=idle:sleep",
                    "--who=Untitled Desktop",
                    crate::lang::t("--why=Не гасить экран"),
                    "tail",
                    "-f",
                    "/dev/null",
                ])
                // Ends together with Untitled Desktop even if it is killed.
                .arg(format!("--pid={}", std::process::id()))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .ok();
            // Leave the inhibitor alone if the user had already enabled it.
            caelestia = caelestia_inhibitor("isEnabled").await.as_deref() == Ok("false")
                && caelestia_inhibitor("enable").await.is_ok();
            on_status(if lock.is_some() || caelestia {
                Ok(crate::lang::t("Экран не погаснет, пока запущен Untitled Desktop").into())
            } else {
                Err(crate::lang::t("Не удалось запретить гашение экрана").into())
            });
        } else if !enabled && let Some(mut running) = lock.take() {
            let _ = running.kill().await;
            if std::mem::take(&mut caelestia) {
                let _ = caelestia_inhibitor("disable").await;
            }
            on_status(Ok(crate::lang::t("Экран снова гаснет по расписанию").into()));
        }
        tokio::select! {
            _ = &mut stop => break,
            changed = enabled_rx.changed() => if changed.is_err() { break },
        }
    }
    if let Some(mut running) = lock {
        let _ = running.kill().await;
    }
    if caelestia {
        let _ = caelestia_inhibitor("disable").await;
    }
}

async fn caelestia_inhibitor(action: &str) -> Result<String, String> {
    Linux
        .run("caelestia", &["shell", "idleInhibitor", action])
        .await
        .map(|s| s.trim().to_string())
}

/// Keeps the enabled global shortcuts registered. `on_problem` names the shortcut that could
/// not be switched on. `hyprctl reload` drops everything added at
/// runtime, so they are restored after each `configreloaded` event.
pub async fn watch_hotkeys(
    mut rules_rx: watch::Receiver<(super::Rules, String)>,
    exe: String,
    on_problem: impl Fn(Option<Hotkey>, String) + Send + Sync + 'static,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) {
    let mut applied = [false; Hotkey::ALL.len()];
    let mut created = applied;
    let mut events: Option<tokio::io::Lines<BufReader<UnixStream>>> = None;
    loop {
        let rules = rules_rx.borrow_and_update().0.clone();
        for (i, key) in Hotkey::ALL.into_iter().enumerate() {
            let want = rules.hotkey(key);
            if want == applied[i] {
                continue;
            }
            let mut result = crate::hypr::set_hotkey(&Linux, key, &exe, want).await;
            // Hyprland may be busy right after login or a reload; a taken shortcut stays taken.
            for _ in 0..2 {
                if !matches!(&result, Err(e) if !e.contains(crate::lang::t("занято"))) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                result = crate::hypr::set_hotkey(&Linux, key, &exe, want).await;
            }
            match result {
                Ok(new) => {
                    created[i] = new;
                    applied[i] = want;
                }
                Err(e) => {
                    // Not retried here: `created` makes the exit path try the removal again.
                    applied[i] = false;
                    // Only a combination taken by someone else is switched off for good; while
                    // Hyprland does not answer, the choice of the user stays.
                    on_problem(
                        (want && e.contains(crate::lang::t("занято"))).then_some(key),
                        e,
                    );
                }
            }
        }
        let any = applied.contains(&true);
        if !any {
            events = None;
        } else if events.is_none()
            && let Some(path) = hyprland_socket2_path()
            && let Ok(stream) = UnixStream::connect(path).await
        {
            events = Some(BufReader::new(stream).lines());
        }
        let reloaded = async {
            match &mut events {
                Some(lines) => loop {
                    match lines.next_line().await {
                        Ok(Some(l)) if l.starts_with("configreloaded>>") => return true,
                        Ok(Some(_)) => {}
                        _ => return false,
                    }
                },
                None if any => {
                    tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                    false
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = &mut stop => break,
            changed = rules_rx.changed() => if changed.is_err() { break },
            ok = reloaded => if ok { applied = [false; Hotkey::ALL.len()] } else { events = None },
        }
    }
    // Shortcuts Untitled Desktop added go with it; those from the user's config stay.
    for (i, key) in Hotkey::ALL.into_iter().enumerate() {
        if created[i] {
            let _ = crate::hypr::set_hotkey(&Linux, key, &exe, false).await;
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
