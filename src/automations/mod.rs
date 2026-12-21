pub mod otp;
pub mod watchers;

use crate::actions::{Linux, Runner};
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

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
    pub otp_dbus: bool,
    pub gmail_enabled: bool,
    pub gmail_email: String,
    pub gmail_app_password: String,
    pub caffeine: bool,
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules")
            .field("clean", &self.clean)
            .field("layout", &self.layout)
            .field("otp_dbus", &self.otp_dbus)
            .field("gmail_enabled", &self.gmail_enabled)
            .field("gmail_email", &self.gmail_email)
            .field(
                "gmail_app_password",
                &if self.gmail_app_password.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("caffeine", &self.caffeine)
            .finish()
    }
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
            otp_dbus: false,
            gmail_enabled: false,
            gmail_email: String::new(),
            gmail_app_password: String::new(),
            caffeine: false,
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

/// Matches a Hyprland window class against configured `class=layout_index` rules
/// (exact match first, then case-insensitive substring fallback such as `telegram` -> `org.telegram.desktop`).
pub fn match_window_rule(class: &str, rules: &str) -> Option<u8> {
    let class_low = class.trim().to_lowercase();
    if class_low.is_empty() {
        return None;
    }
    let parsed = parse(rules)?;
    if let Some((_, idx)) = parsed.iter().find(|(pat, _)| *pat == class_low) {
        return Some(*idx);
    }
    parsed
        .iter()
        .find(|(pat, _)| class_low.contains(pat.as_str()))
        .map(|(_, idx)| *idx)
}

pub(crate) fn single_code(message: &str) -> Option<&str> {
    let numbers = regex::Regex::new(r"\b[0-9]{4,8}\b").ok()?;
    let mut found = numbers.find_iter(message);
    let code = found.next()?.as_str();
    found.next().is_none().then_some(code)
}

pub fn convert_layout(text: &str) -> String {
    layout(text)
}

pub fn hyprland_bind_line(exe_path: &str) -> String {
    let escaped = exe_path.replace('"', "\\\"");
    format!("bind = SUPER SHIFT, R, exec, \"{escaped}\" --fix-layout")
}

pub async fn copy_text(text: &str, primary: bool) -> Result<(), String> {
    let mut cmd = Command::new("wl-copy");
    if primary {
        cmd.arg("--primary");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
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
    let mut cmd = Command::new("wl-paste");
    if primary {
        cmd.arg("--primary");
    }
    let mut child = cmd
        .args(["--no-newline", "--type", "text"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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
    if let Ok(st) = Command::new("wtype")
        .args(["-M", "ctrl", "-k", key, "-m", "ctrl"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        && st.success()
    {
        return true;
    }
    let code = match key {
        "c" => "29:1 46:1 46:0 29:0",
        "v" => "29:1 47:1 47:0 29:0",
        _ => return false,
    };
    let args: Vec<&str> = std::iter::once("key").chain(code.split_whitespace()).collect();
    Command::new("ydotool")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await
        .is_ok_and(|st| st.success())
}

/// CLI handler invoked by Hyprland hotkey (`nexus-desktop-rs --fix-layout`).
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
        Ok("Раскладка исправлена в буфере (установите wtype/ydotool для автовставки)".into())
    }
}

/// Checks `hyprctl binds -j` JSON output for an existing conflicting binding on `(modmask, key)`
/// that does NOT already invoke `nexus-desktop-rs`.
pub fn has_hyprland_bind_conflict(binds_json: &str, modmask: u32, key: &str) -> bool {
    let Ok(binds) = serde_json::from_str::<Vec<serde_json::Value>>(binds_json) else {
        return false;
    };
    binds.iter().any(|b| {
        let same_mod = b["modmask"].as_u64() == Some(u64::from(modmask));
        let same_key = b["key"]
            .as_str()
            .is_some_and(|k| k.eq_ignore_ascii_case(key));
        let already_nexus = b["arg"]
            .as_str()
            .is_some_and(|a| a.contains("nexus-desktop-rs"));
        same_mod && same_key && !already_nexus
    })
}

/// Binds a NEXUS CLI hotkey in the active Hyprland session via `hyprctl keyword bind`.
/// `kind`: 0 = Super+Shift+R (--fix-layout), 1 = Super+Shift+O (--ocr), 2 = Super+Alt+P (--color-picker).
/// Uses `Super+Alt+P` instead of `Super+Shift+P` because `Super+Shift+P` commonly conflicts with Hyprland/DE binds.
pub async fn register_hyprland_hotkey(exe_path: &str, kind: i32) -> Result<String, String> {
    let escaped = exe_path.replace('"', "\\\"");
    let (combo, modmask, key, flag, label) = match kind {
        1 => ("SUPER SHIFT, O", 65u32, "O", "--ocr", "Super+Shift+O (OCR)"),
        2 => (
            "SUPER ALT, P",
            72u32,
            "P",
            "--color-picker",
            "Super+Alt+P (Пипетка)",
        ),
        _ => (
            "SUPER SHIFT, R",
            65u32,
            "R",
            "--fix-layout",
            "Super+Shift+R (EN ↔ RU)",
        ),
    };
    let spec = format!("{combo}, exec, \"{escaped}\" {flag}");
    let bind_line = format!("bind = {spec}");

    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        let _ = copy_text(&bind_line, false).await;
        return Err(format!(
            "Hyprland не обнаружен · строка для {label} скопирована в буфер (внутри окна работает Ctrl+Shift)"
        ));
    }

    if let Ok(binds_json) = Linux.run("hyprctl", &["binds", "-j"]).await
        && has_hyprland_bind_conflict(&binds_json, modmask, key)
    {
        let _ = copy_text(&bind_line, false).await;
        return Err(format!(
            "Конфликт в Hyprland: {label} уже занята системой. Строка bind скопирована в буфер."
        ));
    }

    Linux.run("hyprctl", &["keyword", "bind", &spec]).await?;
    let _ = copy_text(&bind_line, false).await;
    Ok(format!(
        "{label} включена в этой сессии Hyprland (строка для hyprland.conf скопирована)"
    ))
}

pub async fn register_hyprland_bind(exe_path: &str) -> Result<String, String> {
    register_hyprland_hotkey(exe_path, 0).await
}

/// Screen Region OCR (`slurp` + `grim` -> `tesseract stdin stdout -l rus+eng` -> `wl-copy`).
pub async fn ocr_region_cli() -> Result<String, String> {
    // Check tesseract upfront for clear feedback
    if Linux.run("tesseract", &["--version"]).await.is_err() {
        return Err("Установите tesseract и tesseract-data-rus (pacman -S tesseract tesseract-data-rus tesseract-data-eng)".into());
    }

    let region = Linux.run("slurp", &[]).await.map_err(|e| {
        if e.contains("Не найден") {
            "Установите slurp и grim для выбора области экрана".to_string()
        } else {
            "Выбор области OCR отменён".to_string()
        }
    })?;
    if region.trim().is_empty() {
        return Err("Выбор области OCR отменён".into());
    }

    let grim_out = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        Command::new("grim")
            .args(["-g", region.trim(), "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "Таймаут grim".to_string())?
    .map_err(|_| "Установите grim для захвата области экрана".to_string())?;

    if !grim_out.status.success() || grim_out.stdout.is_empty() {
        return Err("Не удалось захватить область экрана".into());
    }

    // Try rus+eng first, gracefully fallback to eng if Russian traineddata isn't installed
    let png_bytes = grim_out.stdout;
    let text = match run_tesseract_stdin(&png_bytes, "rus+eng").await {
        Ok(t) => t,
        Err(_) => run_tesseract_stdin(&png_bytes, "eng").await?,
    };
    let cleaned = text.trim();
    if cleaned.is_empty() {
        return Err("Текст в выбранной области не распознан".into());
    }
    copy_text(cleaned, false).await?;
    let preview: String = cleaned
        .replace('\n', " ")
        .chars()
        .take(72)
        .collect();
    Ok(format!("OCR скопирован: {preview}"))
}

async fn run_tesseract_stdin(png: &[u8], lang: &str) -> Result<String, String> {
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", lang, "--psm", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Не удалось запустить tesseract".to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(png)
            .await
            .map_err(|_| "Ошибка передачи изображения в tesseract".to_string())?;
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(15), child.wait_with_output())
        .await
        .map_err(|_| "Таймаут tesseract".to_string())?
        .map_err(|_| "Ошибка tesseract".to_string())?;
    if !out.status.success() {
        return Err(format!(
            "tesseract ({lang}): установите tesseract-data-rus / tesseract-data-eng"
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Launches `hyprpicker -a` to pick a pixel color from the screen, validates `#RRGGBB`,
/// copies it to clipboard, and returns the uppercase `#HEX` string.
pub async fn pick_color_hex() -> Result<String, String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        Command::new("hyprpicker")
            .args(["-a", "-f", "hex"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| "Таймаут пипетки цвета".to_string())?
    .map_err(|_| "Установите hyprpicker (pacman -S hyprpicker)".to_string())?;

    if !out.status.success() {
        return Err("Выбор цвета отменён".into());
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_uppercase();
    if is_valid_hex_color(&raw) {
        let _ = copy_text(&raw, false).await;
        Ok(raw)
    } else {
        Err("Не удалось определить HEX-цвет".into())
    }
}

pub fn is_valid_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

/// Strips rich HTML/RTF formatting from the Wayland clipboard by re-writing pure UTF-8 plain text.
pub async fn strip_clipboard_formatting() -> Result<String, String> {
    let text = read_text().await?;
    let plain = text
        .replace(['\u{FEFF}', '\u{200B}'], "")
        .replace("\r\n", "\n");
    let mut child = Command::new("wl-copy")
        .args(["--type", "text/plain;charset=utf-8"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Нужен wl-copy".to_string())?;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(plain.as_bytes())
        .await
        .map_err(|_| "Ошибка записи в буфер".to_string())?;
    if child.wait().await.is_ok_and(|s| s.success()) {
        Ok("Форматирование очищено — в буфере чистый текст".into())
    } else {
        Err("Ошибка wl-copy".into())
    }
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

pub fn clean_url(text: &str) -> Option<String> {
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
                    "si" | "fbclid"
                        | "igsh"
                        | "igshid"
                        | "gclid"
                        | "mc_eid"
                        | "mc_cid"
                        | "ref"
                        | "ref_src"
                        | "ref_url"
                        | "yclid"
                        | "spm"
                        | "feature"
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
    let mut child = Command::new("wl-paste")
        .args(["--no-newline", "--type", "text"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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
    let old = read_text().await?;
    let new = if url {
        clean_url(&old).ok_or("Нет меток для удаления")?
    } else {
        layout(&old)
    };
    if old == new || read_text().await? != old {
        return Err("Буфер без изменений".into());
    }
    copy_text(&new, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_rules() {
        let mut c = crate::config::AppConfig::default();
        c.options.automation.game = true;
        c.options.automation.otp_dbus = true;
        c.options.automation.caffeine = true;
        c.options.automation.gmail_app_password = "secret-app-password".into();
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("settings.json");
        c.save_to(&p).unwrap();
        assert_eq!(crate::config::AppConfig::load_from(&p), c);
        assert!(!format!("{:?}", c.options.automation).contains("secret-app-password"));
        assert!(parse("kitty=0,code=1").is_some());
        assert!(parse("kitty=next").is_none());
    }

    #[test]
    fn window_rule_matching() {
        let rules = "kitty=0,code=0,telegram=1";
        assert_eq!(match_window_rule("kitty", rules), Some(0));
        assert_eq!(match_window_rule("org.telegram.desktop", rules), Some(1));
        assert_eq!(match_window_rule("firefox", rules), None);
    }

    #[test]
    fn manual_message() {
        assert_eq!(single_code("Код: 001234."), Some("001234"));
        for s in ["123", "123456789", "1234 5678", "ref12345"] {
            assert_eq!(single_code(s), None)
        }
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
    fn detects_hyprland_bind_conflicts() {
        let sample = r#"[
            {"modmask": 65, "key": "P", "dispatcher": "exec", "arg": "other-tool"},
            {"modmask": 65, "key": "O", "dispatcher": "exec", "arg": "\"/bin/nexus-desktop-rs\" --ocr"}
        ]"#;
        assert!(has_hyprland_bind_conflict(sample, 65, "P"));
        assert!(!has_hyprland_bind_conflict(sample, 65, "O"));
        assert!(!has_hyprland_bind_conflict(sample, 72, "P"));
    }

    #[test]
    fn trackers() {
        assert_eq!(
            clean_url("https://example.invalid/v?a=1&utm_source=x&si=9&ref=share#top"),
            Some("https://example.invalid/v?a=1#top".into())
        );
        assert_eq!(
            clean_url("https://youtu.be/abc?si=xyz&fbclid=123"),
            Some("https://youtu.be/abc".into())
        );
        assert_eq!(clean_url("https://example.invalid/v?a=1"), None);
        assert!(is_valid_hex_color("#00E5FF"));
        assert!(!is_valid_hex_color("00E5FF"));
    }
}
