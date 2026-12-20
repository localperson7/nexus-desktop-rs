use crate::actions::{Linux, Runner};
use serde::{Deserialize, Serialize};
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub work_clean: bool,
    pub clean: bool,
    pub performance: bool,
    pub stream_mic: bool,
    pub layout: bool,
    pub rules: String,
    pub game: bool,
    pub night: bool,
    pub gpu: bool,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            layout: false,
            work_clean: false,
            clean: false,
            performance: false,
            stream_mic: false,
            rules: "kitty=0,code=0,org.telegram.desktop=1".into(),
            game: false,
            night: false,
            gpu: false,
        }
    }
}
pub fn parse(s: &str) -> Option<Vec<(String, u8)>> {
    s.split(',')
        .map(|part| {
            let (app, index) = part.trim().split_once('=')?;
            let n = index.trim().parse().ok()?;
            (!app.trim().is_empty() && n < 4).then(|| (app.trim().to_lowercase(), n))
        })
        .collect()
}
pub async fn active() -> Result<String, String> {
    let raw = Linux.run("hyprctl", &["-j", "activewindow"]).await?;
    let v: serde_json::Value = serde_json::from_str(&raw).map_err(|_| "Нет данных Hyprland")?;
    Ok(v["class"].as_str().unwrap_or("").to_lowercase())
}
#[test]
fn saved_rules() {
    let mut c = crate::config::AppConfig::default();
    c.options.automation.game = true;
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("settings.json");
    c.save_to(&p).unwrap();
    assert_eq!(crate::config::AppConfig::load_from(&p), c);
    assert!(parse("kitty=0,code=1").is_some());
    assert!(parse("kitty=next").is_none())
}

// Only a single message explicitly supplied in the foreground. No clipboard reader.
pub(crate) fn single_code(message: &str) -> Option<&str> {
    let numbers = regex::Regex::new(r"\b[0-9]{4,8}\b").ok()?;
    let mut found = numbers.find_iter(message);
    let code = found.next()?.as_str();
    found.next().is_none().then_some(code)
}
#[test]
fn manual_message() {
    assert_eq!(single_code("Код: 001234."), Some("001234"));
    for s in ["123", "123456789", "1234 5678", "ref12345"] {
        assert_eq!(single_code(s), None)
    }
}

pub fn convert_layout(text: &str) -> String {
    layout(text)
}

pub fn hyprland_bind_line(exe_path: &str) -> String {
    let escaped = exe_path.replace('"', "\\\"");
    format!("bind = SUPER SHIFT, R, exec, \"{escaped}\" --fix-layout")
}

pub async fn copy_text(text: &str, primary: bool) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let mut cmd = tokio::process::Command::new("wl-copy");
    if primary {
        cmd.arg("--primary");
    }
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Нужен wl-copy")?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(text.as_bytes())
        .await
        .map_err(|_| "Ошибка записи")?;
    child
        .wait()
        .await
        .is_ok_and(|s| s.success())
        .then_some(())
        .ok_or("Ошибка wl-copy".into())
}

async fn read_selection(primary: bool) -> Result<String, String> {
    use tokio::io::AsyncReadExt;
    let mut cmd = tokio::process::Command::new("wl-paste");
    if primary {
        cmd.arg("--primary");
    }
    let mut child = cmd
        .args(["--no-newline", "--type", "text"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Нужен wl-clipboard")?;
    let mut s = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(65537)
        .read_to_string(&mut s)
        .await
        .map_err(|_| "Нужен текст")?;
    if s.len() > 65536 || s.is_empty() || !child.wait().await.is_ok_and(|st| st.success()) {
        return Err("Нужен текст до 64 КиБ".into());
    }
    Ok(s)
}

async fn send_ctrl_key(key: &str) -> bool {
    // Prefer wtype on Wayland/Hyprland, fallback to ydotool if available
    if let Ok(st) = tokio::process::Command::new("wtype")
        .args(["-M", "ctrl", "-k", key, "-m", "ctrl"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        && st.success()
    {
        return true;
    }
    // ydotool key codes: LCtrl=29, C=46, V=47
    let code = match key {
        "c" => "29:1 46:1 46:0 29:0",
        "v" => "29:1 47:1 47:0 29:0",
        _ => return false,
    };
    let args: Vec<&str> = std::iter::once("key").chain(code.split_whitespace()).collect();
    tokio::process::Command::new("ydotool")
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok_and(|st| st.success())
}

/// Lightweight CLI handler invoked by Hyprland hotkey (`nexus-desktop-rs --fix-layout`).
/// Grabs Wayland primary selection (or falls back to Ctrl+C / clipboard), converts EN ↔ RU,
/// copies the converted text, and pastes it back if `wtype`/`ydotool` is available.
pub async fn fix_layout_cli() -> Result<String, String> {
    let source = match read_selection(true).await {
        Ok(s) => s,
        Err(_) => {
            if send_ctrl_key("c").await {
                tokio::time::sleep(std::time::Duration::from_millis(65)).await;
            }
            read_selection(false).await?
        }
    };

    let converted = convert_layout(&source);
    if converted == source {
        return Ok("Текст без изменений".into());
    }

    copy_text(&converted, false).await?;
    let _ = copy_text(&converted, true).await;

    if send_ctrl_key("v").await {
        Ok("Раскладка исправлена и вставлена".into())
    } else {
        Ok("Раскладка исправлена в буфере (установите wtype для автовставки)".into())
    }
}

/// Binds `Super+Shift+R` in the active Hyprland session via `hyprctl keyword bind`.
pub async fn register_hyprland_bind(exe_path: &str) -> Result<String, String> {
    let escaped = exe_path.replace('"', "\\\"");
    let spec = format!("SUPER SHIFT, R, exec, \"{escaped}\" --fix-layout");
    Linux.run("hyprctl", &["keyword", "bind", &spec]).await?;
    Ok("Super+Shift+R привязана в текущей сессии Hyprland".into())
}

fn layout(text: &str) -> String {
    let en = "\u{60}qwertyuiop[]asdfghjkl;'zxcvbnm,./~QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>?";
    let ru = "ёйцукенгшщзхъфывапролджэячсмитьбю.ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ,";
    let reverse = text
        .chars()
        .filter(|c| ru.contains(*c) && c.is_alphabetic())
        .count()
        > text.chars().filter(char::is_ascii_alphabetic).count();
    let (from, to) = if reverse { (ru, en) } else { (en, ru) };
    text.chars()
        .map(|c| {
            from.chars()
                .zip(to.chars())
                .find(|(a, _)| *a == c)
                .map_or(c, |(_, b)| b)
        })
        .collect()
}
fn clean_url(text: &str) -> Option<String> {
    if text.chars().any(char::is_whitespace) {
        return None;
    }
    let u = reqwest::Url::parse(text).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let (base, query) = text.split_once('?')?;
    if base.contains('#') {
        return None;
    }
    let (query, fragment) = query
        .split_once('#')
        .map_or((query, String::new()), |(q, f)| (q, format!("#{f}")));
    let kept = query
        .split('&')
        .filter(|pair| {
            let k = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            !k.starts_with("utm_")
                && !matches!(
                    k.as_str(),
                    "si" | "fbclid" | "igsh" | "igshid" | "gclid" | "mc_eid" | "mc_cid"
                )
        })
        .collect::<Vec<_>>()
        .join("&");
    (kept != query).then(|| {
        format!(
            "{base}{}{kept}{fragment}",
            if kept.is_empty() { "" } else { "?" }
        )
    })
}
async fn read_text() -> Result<String, String> {
    use tokio::io::AsyncReadExt;
    let mut child = tokio::process::Command::new("wl-paste")
        .args(["--no-newline", "--type", "text"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Нужен wl-clipboard")?;
    let mut s = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .take(65537)
        .read_to_string(&mut s)
        .await
        .map_err(|_| "Нужен текст")?;
    if s.len() > 65536 || s.is_empty() || !child.wait().await.is_ok_and(|s| s.success()) {
        return Err("Нужен текст до 64 КиБ".into());
    }
    Ok(s)
}
pub async fn clipboard(url: bool) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    let old = read_text().await?;
    let new = if url {
        clean_url(&old).ok_or("Нет меток для удаления")?
    } else {
        layout(&old)
    };
    if old == new || read_text().await? != old {
        return Err("Буфер без изменений".into());
    }
    let mut child = tokio::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Нужен wl-copy")?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(new.as_bytes())
        .await
        .map_err(|_| "Ошибка записи")?;
    child
        .wait()
        .await
        .is_ok_and(|s| s.success())
        .then_some(())
        .ok_or("Ошибка wl-copy".into())
}
#[test]
fn layouts() {
    assert_eq!(layout("Ghbdtn\n123"), "Привет\n123");
    assert_eq!(layout("руддщ"), "hello");
    assert_eq!(convert_layout("ghbdtn"), "привет");
    let bind = hyprland_bind_line("/usr/bin/nexus-desktop-rs");
    assert_eq!(
        bind,
        "bind = SUPER SHIFT, R, exec, \"/usr/bin/nexus-desktop-rs\" --fix-layout"
    );
}
#[test]
fn trackers() {
    assert_eq!(
        clean_url("https://a.test/?utm_source=x&id=a%20b&si=y#top").unwrap(),
        "https://a.test/?id=a%20b#top"
    );
    assert!(clean_url("file:///x?si=a").is_none());
}
