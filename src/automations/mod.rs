pub mod archive;
pub mod downloads;
pub mod mail;
pub mod otp;
pub mod watchers;

use crate::actions::{Linux, Runner};
use crate::hypr::Hotkey;
use crate::smart_layout::{convert, read_clipboard};
use serde::{Deserialize, Serialize};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub clean: bool,
    pub performance: bool,
    pub stream_mic: bool,
    pub layout: bool,
    pub rules: String,
    pub game: bool,
    pub night: bool,
    /// Word about a load that lasts, of any part: the name in the file is older than the rule.
    pub gpu: bool,
    pub otp_dbus: bool,
    pub gmail_enabled: bool,
    pub gmail_email: String,
    pub gmail_app_password: String,
    pub caffeine: bool,
    pub hotkey_layout: bool,
    pub hotkey_word: bool,
    pub hotkey_ocr: bool,
    pub hotkey_picker: bool,
    pub hotkey_clipboard: bool,
}

impl Rules {
    pub fn hotkey(&self, key: Hotkey) -> bool {
        match key {
            Hotkey::Layout => self.hotkey_layout,
            Hotkey::Word => self.hotkey_word,
            Hotkey::Ocr => self.hotkey_ocr,
            Hotkey::Picker => self.hotkey_picker,
            Hotkey::Clipboard => self.hotkey_clipboard,
        }
    }
}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rules")
            .field("clean", &self.clean)
            .field("layout", &self.layout)
            .field("otp_dbus", &self.otp_dbus)
            .field("gmail_enabled", &self.gmail_enabled)
            .field("caffeine", &self.caffeine)
            .finish()
    }
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            layout: false,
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
            hotkey_layout: false,
            hotkey_word: false,
            hotkey_ocr: false,
            hotkey_picker: false,
            hotkey_clipboard: false,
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

/// Desktop notification for CLI modes started from a hotkey.
pub async fn notify(text: impl AsRef<str>) {
    let _ = Linux
        .run(
            "notify-send",
            &[
                "--app-name=Untitled Desktop",
                "--expire-time=3500",
                "--hint=string:x-canonical-private-synchronous:nexus",
                "Untitled Desktop",
                text.as_ref(),
            ],
        )
        .await;
}

/// Desktop notification with one button. `true` when the button was pressed; a notification that
/// is ignored or put away does nothing.
pub async fn offer(text: &str, button: &str) -> bool {
    let shown = Command::new("notify-send")
        .args([
            "--app-name=Untitled Desktop",
            "--expire-time=15000",
            "--urgency=low",
        ])
        .arg(format!("--action=open={button}"))
        .args(["--", "Untitled Desktop", text])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    // Some notification centres never report that a message is gone.
    tokio::time::timeout(std::time::Duration::from_secs(120), shown)
        .await
        .is_ok_and(|out| out.is_ok_and(|o| o.stdout.trim_ascii() == b"open"))
}

/// Puts text into the clipboard. `sensitive` asks history managers not to store it.
pub async fn copy_text(text: &str, sensitive: bool) -> Result<(), String> {
    let mut cmd = Command::new("wl-copy");
    cmd.args(["--type", "text/plain;charset=utf-8"]);
    if sensitive {
        cmd.arg("--sensitive");
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| crate::lang::t("Установите wl-clipboard"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or(crate::lang::t("Буфер обмена недоступен"))?;
    stdin
        .write_all(text.as_bytes())
        .await
        .map_err(|_| crate::lang::t("Не удалось записать в буфер обмена"))?;
    drop(stdin);
    match tokio::time::timeout(std::time::Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        _ => Err(crate::lang::t("Не удалось записать в буфер обмена").into()),
    }
}

/// Password managers mark their copies; the mark must survive a rewrite of the clipboard.
async fn clipboard_is_secret() -> bool {
    Linux
        .run("wl-paste", &["--list-types"])
        .await
        .is_ok_and(|types| types.contains("x-kde-passwordManagerHint"))
}

/// Removes a one-time code from the clipboard unless something else was copied meanwhile.
pub async fn forget_copied(code: &str) {
    if read_clipboard().await.as_deref() == Ok(code) {
        let _ = Linux.run("wl-copy", &["--clear"]).await;
    }
}

/// Selects a screen region and copies the recognised text.
pub async fn ocr_region_cli() -> Result<String, String> {
    let languages = Linux
        .run("tesseract", &["--list-langs"])
        .await
        .map_err(|_| {
            crate::lang::t("Установите tesseract, tesseract-data-rus и tesseract-data-eng")
        })?;
    let has = |lang: &str| languages.lines().any(|l| l.trim() == lang);
    let lang = match (has("rus"), has("eng")) {
        (true, true) => "rus+eng",
        (true, false) => "rus",
        (false, true) => "eng",
        (false, false) => {
            return Err(
                crate::lang::t("Установите tesseract-data-rus и tesseract-data-eng").into(),
            );
        }
    };
    let region = select_region().await?;
    let grim = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        Command::new("grim")
            // Tesseract misreads small screen fonts; a 2x capture is noticeably better.
            .args(["-s", "2", "-g", &region, "-"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| crate::lang::t("Снимок экрана не удался: grim не ответил"))?
    .map_err(|_| crate::lang::t("Установите grim"))?;
    if !grim.status.success() || grim.stdout.is_empty() {
        return Err(crate::lang::t("Не удалось снять область экрана").into());
    }
    let text = run_tesseract_stdin(&grim.stdout, lang).await?;
    let text = text.trim();
    if text.is_empty() {
        return Err(crate::lang::t("В выбранной области текст не найден").into());
    }
    copy_text(text, false).await?;
    // The text itself stays out of notifications: it may be a password or a recovery code.
    let count = text.chars().count();
    let hint = if has("rus") {
        ""
    } else {
        crate::lang::t(". Для русского текста установите tesseract-data-rus")
    };
    Ok(crate::tr!("Текст скопирован, знаков: {}{}", count, hint))
}

pub(crate) async fn select_region() -> Result<String, String> {
    let region = Linux.run("slurp", &[]).await.map_err(|e| {
        if e.starts_with(crate::lang::t("Не найден")) {
            crate::lang::t("Установите slurp")
        } else {
            crate::lang::t("Выбор области отменён")
        }
    })?;
    match region.trim() {
        "" => Err(crate::lang::t("Выбор области отменён").into()),
        r => Ok(r.into()),
    }
}

async fn run_tesseract_stdin(png: &[u8], lang: &str) -> Result<String, String> {
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", lang, "--psm", "6"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| crate::lang::t("Не удалось запустить tesseract").to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(png)
            .await
            .map_err(|_| crate::lang::t("Ошибка передачи изображения в tesseract").to_string())?;
    }
    let out = tokio::time::timeout(std::time::Duration::from_secs(15), child.wait_with_output())
        .await
        .map_err(|_| crate::lang::t("Таймаут tesseract").to_string())?
        .map_err(|_| crate::lang::t("Ошибка tesseract").to_string())?;
    if !out.status.success() {
        return Err(crate::tr!(
            "tesseract ({}): установите tesseract-data-rus / tesseract-data-eng",
            lang
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Launches `hyprpicker` to pick a pixel color from the screen, validates `#RRGGBB`,
/// copies it to clipboard, and returns the uppercase `#HEX` string.
pub async fn pick_color_hex() -> Result<String, String> {
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        Command::new("hyprpicker")
            .args(["-f", "hex"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| crate::lang::t("Таймаут пипетки цвета").to_string())?
    .map_err(|_| crate::lang::t("Установите hyprpicker (pacman -S hyprpicker)").to_string())?;

    if !out.status.success() {
        return Err(crate::lang::t("Выбор цвета отменён").into());
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_uppercase();
    if is_valid_hex_color(&raw) {
        copy_text(&raw, false).await?;
        Ok(raw)
    } else {
        Err(crate::lang::t("Не удалось определить HEX-цвет").into())
    }
}

pub fn is_valid_hex_color(s: &str) -> bool {
    let Some(hex) = s.strip_prefix('#') else {
        return false;
    };
    hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())
}

/// Rewrites the clipboard as plain text, dropping fonts, colours and HTML.
pub async fn strip_clipboard_formatting() -> Result<String, String> {
    let secret = clipboard_is_secret().await;
    let text = read_clipboard().await?;
    let plain = text
        .replace(['\u{FEFF}', '\u{200B}'], "")
        .replace("\r\n", "\n");
    copy_text(&plain, secret).await?;
    Ok(crate::lang::t("В буфере остался чистый текст").into())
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
    let host = u.host_str().unwrap_or_default().trim_start_matches("www.");
    let share_links = [
        "youtube.com",
        "youtu.be",
        "music.youtube.com",
        "open.spotify.com",
    ];
    let kept = query
        .split('&')
        .filter(|pair| {
            let k = pair.split('=').next().unwrap_or("").to_ascii_lowercase();
            !k.starts_with("utm_")
                && !matches!(
                    k.as_str(),
                    "fbclid"
                        | "igsh"
                        | "igshid"
                        | "gclid"
                        | "mc_eid"
                        | "mc_cid"
                        | "ref_src"
                        | "ref_url"
                        | "yclid"
                        | "spm"
                )
                // Short generic names mean something else on other sites.
                && !(share_links.contains(&host)
                    && matches!(k.as_str(), "si" | "feature" | "pp"))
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

pub struct ClipChange {
    before: String,
    after: String,
}

impl ClipChange {
    fn original(&self, current: &str, protected: bool) -> Option<&str> {
        (!protected && current == self.after).then_some(self.before.as_str())
    }

    pub async fn undo(self) -> Result<String, String> {
        let types = Linux.run("wl-paste", &["--list-types"]).await;
        let protected =
            types.is_err() || types.is_ok_and(|t| t.contains("x-kde-passwordManagerHint"));
        let current = read_clipboard().await?;
        let original = self
            .original(&current, protected)
            .ok_or(crate::lang::t("Буфер изменился. Отмена недоступна"))?;
        copy_text(original, false).await?;
        Ok(crate::lang::t("Исходный текст восстановлен").into())
    }
}

async fn protected_clipboard() -> bool {
    Linux
        .run("wl-paste", &["--list-types"])
        .await
        .map_or(true, |types| {
            types.trim().is_empty() || types.contains("x-kde-passwordManagerHint")
        })
}

/// Why there is no text to work with: a missing program is not the fault of the clipboard.
async fn refusal(r: &impl Runner, reason: &str) -> String {
    match r.run("wl-paste", &["--version"]).await {
        Err(e) if e.starts_with(crate::lang::t("Не найден")) => {
            crate::lang::t("Установите wl-clipboard").into()
        }
        _ => crate::lang::t(reason).into(),
    }
}

fn suitable(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    !text.trim().is_empty()
        && text.chars().count() <= 2048
        && text.chars().any(char::is_alphabetic)
        && otp::extract_otp(text).is_none()
        && ![
            "bearer ",
            "password=",
            "password:",
            "пароль:",
            "access_token",
            "api_key",
            "api-key",
            "private key",
            "sk-",
            "ghp_",
            "github_pat_",
            "authorization:",
            "cookie:",
        ]
        .iter()
        .any(|s| lower.contains(s))
        && !text.split_whitespace().any(|word| {
            reqwest::Url::parse(word)
                .is_ok_and(|url| !url.username().is_empty() || url.password().is_some())
        })
}

pub(crate) async fn text_source() -> Result<String, String> {
    let blocked =
        || crate::lang::t("Нужен обычный текст до 2048 знаков без кодов и секретов").to_owned();
    if protected_clipboard().await {
        return Err(refusal(&Linux, &blocked()).await);
    }
    let text = read_clipboard().await?;
    if !suitable(&text) || protected_clipboard().await || read_clipboard().await? != text {
        return Err(blocked());
    }
    Ok(text)
}

pub(crate) async fn replace_text(
    before: String,
    after: String,
) -> Result<Option<ClipChange>, String> {
    if after.trim().is_empty()
        || before == after
        || protected_clipboard().await
        || read_clipboard().await? != before
    {
        return Err(
            crate::lang::t("Буфер изменился или результат совпадает с исходным текстом").into(),
        );
    }
    copy_text(&after, false).await?;
    Ok(Some(ClipChange { before, after }))
}

fn suggestion(text: &str) -> Option<(String, bool)> {
    if text.is_empty()
        || text.chars().count() > 512
        || otp::extract_otp(text).is_some()
        || text.chars().all(|c| !c.is_alphabetic())
    {
        return None;
    }
    if let Ok(url) = reqwest::Url::parse(text) {
        if !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        return clean_url(text).map(|new| (new, true));
    }
    let new = convert(text);
    (new != text).then_some((new, false))
}

pub async fn preview() -> Result<(String, String, bool), String> {
    let blocked = || crate::lang::t("Нет подходящего текста или ссылки с метками").to_owned();
    if protected_clipboard().await {
        return Err(refusal(&Linux, &blocked()).await);
    }
    let old = read_clipboard().await?;
    let (new, url) = suggestion(&old).ok_or_else(blocked)?;
    if protected_clipboard().await || read_clipboard().await? != old {
        return Err(blocked());
    }
    Ok((old, new, url))
}

pub async fn clipboard(url: bool, expected: Option<String>) -> Result<Option<ClipChange>, String> {
    let secret = protected_clipboard().await;
    let old = read_clipboard().await?;
    if expected
        .as_ref()
        .is_some_and(|value| secret || value != &old)
    {
        return Err(crate::lang::t("Буфер изменился. Повторите просмотр").into());
    }
    let new = if url {
        clean_url(&old).ok_or(crate::lang::t("В буфере нет ссылки с метками"))?
    } else {
        convert(&old)
    };
    if old == new || read_clipboard().await? != old {
        return Err(crate::lang::t("В буфере нечего исправлять").into());
    }
    copy_text(&new, secret).await?;
    Ok(
        (!secret && (!url || expected.is_some())).then_some(ClipChange {
            before: old,
            after: new,
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_only_matching_unprotected_text() {
        let change = ClipChange {
            before: "ghbdtn".into(),
            after: "привет".into(),
        };
        assert_eq!(change.original("привет", false), Some("ghbdtn"));
        assert_eq!(change.original("привет", true), None);
        assert_eq!(change.original("новый текст", false), None);
    }

    #[tokio::test]
    async fn a_missing_program_is_named() {
        use crate::actions::tests::Mock;
        for (answer, said) in [
            ("missing", "Установите wl-clipboard"),
            ("2.2.1", "Нет текста"),
        ] {
            let r = Mock(std::sync::Mutex::new(vec![("wl-paste --version", answer)]));
            assert_eq!(refusal(&r, "Нет текста").await, said);
        }
    }

    #[test]
    fn preview_is_local_and_bounded() {
        assert_eq!(suggestion("Ghbdtn"), Some(("Привет".into(), false)));
        assert_eq!(
            suggestion("https://example.org/a?utm_source=x&id=42#p"),
            Some(("https://example.org/a?id=42#p".into(), true))
        );
        for input in [
            "123456",
            "Your verification code is 123456",
            "https://example.org/",
            "https://user:pass@test.org/?utm_source=x",
            &"a".repeat(513),
        ] {
            assert_eq!(suggestion(input), None);
        }
    }

    #[test]
    fn text_input_guard() {
        for s in [
            "",
            "otp code: 123456",
            "API_KEY=abc",
            "Authorization: Bearer abc",
            "https://user:pass@example.org",
            &"a".repeat(2049),
        ] {
            assert!(!suitable(s), "{s}");
        }
        assert!(suitable("File not found\nОшибка чтения"));
    }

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
    fn trackers() {
        assert_eq!(
            clean_url("https://example.invalid/v?a=1&utm_source=x&gclid=9#top"),
            Some("https://example.invalid/v?a=1#top".into())
        );
        assert_eq!(
            clean_url("https://youtu.be/abc?si=xyz&fbclid=123"),
            Some("https://youtu.be/abc".into())
        );
        assert_eq!(clean_url("https://example.invalid/v?a=1"), None);
        // `ref` selects a branch on Git hosting; `si` is only a tracker on share links.
        assert_eq!(
            clean_url("https://git.example.invalid/f?ref=main&si=2"),
            None
        );
        assert!(is_valid_hex_color("#00E5FF"));
        assert!(!is_valid_hex_color("00E5FF"));
    }
}
