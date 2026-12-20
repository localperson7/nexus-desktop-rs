use regex::Regex;
use std::process::Stdio;
use std::sync::OnceLock;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

/// Extracts a 4-8 digit 2FA / OTP verification code from EN/RU notification or email text
/// (Gmail, Telegram, Discord, Steam, GitHub, Google, SMS).
/// Rejects years, timestamps, currency amounts, and non-verification messages.
pub fn extract_otp(text: &str) -> Option<String> {
    static KEYWORDS: OnceLock<Regex> = OnceLock::new();
    static GOOGLE_G: OnceLock<Regex> = OnceLock::new();
    static SPLIT_CODE: OnceLock<Regex> = OnceLock::new();
    static LABELED: OnceLock<Regex> = OnceLock::new();
    static PLAIN: OnceLock<Regex> = OnceLock::new();

    let lower = text.to_lowercase();
    let has_keyword = KEYWORDS
        .get_or_init(|| {
            Regex::new(
                r"(?i)(код|подтвержд|парол[ья]|вход[ае]?|авторизац|одноразов|провероч|вериф|otp|2fa|two[- ]factor|verification|verify|passcode|security code|login code|auth code|sign[- ]in|confirmation|pin\b|g-\d{6}|telegram|discord|steam|google|github)",
            )
            .expect("valid keyword regex")
        })
        .is_match(&lower);

    if !has_keyword {
        return None;
    }

    // 1. Google style "G-123456"
    if let Some(cap) = GOOGLE_G
        .get_or_init(|| Regex::new(r"(?i)\bG-(\d{6})\b").expect("valid G regex"))
        .captures(text)
    {
        return Some(cap[1].to_string());
    }

    // 2. Explicit keyword followed closely by 4-8 digits (including 123-456 or 123 456)
    if let Some(cap) = LABELED
        .get_or_init(|| {
            Regex::new(
                r"(?i)(?:код(?:\s+подтверждения|\s+входа|\s+доступа)?|verification\s+code|security\s+code|login\s+code|auth\s+code|passcode|otp|pin|code)\s*[:#—–\-]?\s*(\d{3}[\s\-]\d{3}|\d{4,8})\b",
            )
            .expect("valid labeled regex")
        })
        .captures(text)
    {
        let digits: String = cap[1].chars().filter(char::is_ascii_digit).collect();
        if is_plausible_otp(&digits, text) {
            return Some(digits);
        }
    }

    // 3. Split 6-digit code like "123-456" or "123 456"
    if let Some(cap) = SPLIT_CODE
        .get_or_init(|| Regex::new(r"\b(\d{3})[\-\s](\d{3})\b").expect("valid split regex"))
        .captures(text)
    {
        let digits = format!("{}{}", &cap[1], &cap[2]);
        if is_plausible_otp(&digits, text) {
            return Some(digits);
        }
    }

    // 4. Fallback: first plausible standalone 4-8 digit token in a keyword-verified message
    for m in PLAIN
        .get_or_init(|| Regex::new(r"\b(\d{4,8})\b").expect("valid plain regex"))
        .find_iter(text)
    {
        let candidate = m.as_str();
        // Reject timestamps like 12:34 or 2026-12-20 by checking immediate neighbors
        let before = text[..m.start()].chars().next_back();
        let after = text[m.end()..].chars().next();
        if matches!(before, Some(':' | '/' | '+' | '$'))
            || matches!(after, Some(':' | '/' | '₽' | '$' | '€' | '%'))
        {
            continue;
        }
        if is_plausible_otp(candidate, text) {
            return Some(candidate.to_string());
        }
    }

    None
}

fn is_plausible_otp(digits: &str, full_text: &str) -> bool {
    if !(4..=8).contains(&digits.len()) {
        return false;
    }
    // Reject bare calendar years (1990..=2039) unless explicitly preceded by "код"/"code"
    if digits.len() == 4
        && let Ok(yr) = digits.parse::<u32>()
        && (1990..=2039).contains(&yr)
        && !full_text.to_lowercase().contains(&format!("код {digits}"))
        && !full_text.to_lowercase().contains(&format!("code {digits}"))
        && !full_text.to_lowercase().contains(&format!("код: {digits}"))
        && !full_text.to_lowercase().contains(&format!("code: {digits}"))
    {
        return false;
    }
    true
}

/// Parses a `dbus-monitor` quoted string line (`   string "..."`).
pub(crate) fn parse_dbus_string_arg(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("string \"")?;
    let body = rest.strip_suffix('"')?;
    Some(body.replace("\\\"", "\"").replace("\\n", "\n"))
}

/// Watches desktop notifications on the session D-Bus (`org.freedesktop.Notifications.Notify`)
/// via lightweight `dbus-monitor`, extracting 2FA/OTP codes and auto-copying them to clipboard.
pub async fn watch_dbus_notifications(
    mut enabled_rx: watch::Receiver<bool>,
    on_code: impl Fn(String, String) + Send + Sync + 'static,
) {
    let mut last_code = String::new();
    let mut last_at = std::time::Instant::now() - std::time::Duration::from_secs(30);

    loop {
        if !*enabled_rx.borrow_and_update() {
            if enabled_rx.changed().await.is_err() {
                break;
            }
            continue;
        }

        let mut child = match Command::new("dbus-monitor")
            .args([
                "--session",
                "type='method_call',interface='org.freedesktop.Notifications',member='Notify'",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(_) => {
                // Retry calmly if dbus-monitor is unavailable
                tokio::select! {
                    r = enabled_rx.changed() => if r.is_err() { break; },
                    _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
                }
                continue;
            }
        };

        let Some(stdout) = child.stdout.take() else {
            break;
        };
        let mut lines = BufReader::new(stdout).lines();
        let mut strings: Vec<String> = Vec::with_capacity(6);

        loop {
            tokio::select! {
                changed = enabled_rx.changed() => {
                    if changed.is_err() || !*enabled_rx.borrow_and_update() {
                        let _ = child.kill().await;
                        break;
                    }
                }
                line = lines.next_line() => {
                    match line {
                        Ok(Some(l)) => {
                            if l.starts_with("method call ") {
                                strings.clear();
                                continue;
                            }
                            if let Some(s) = parse_dbus_string_arg(&l) {
                                strings.push(s);
                                // Notify(app_name[0], app_icon[1], summary[2], body[3])
                                if strings.len() == 4 {
                                    let app = strings[0].clone();
                                    let combined = format!("{} {} {}", strings[0], strings[2], strings[3]);
                                    if let Some(code) = extract_otp(&combined)
                                        && (code != last_code || last_at.elapsed().as_secs() >= 15)
                                    {
                                        last_code = code.clone();
                                        last_at = std::time::Instant::now();
                                        let _ = super::copy_text(&code, false).await;
                                        let source = if app.is_empty() {
                                            "Уведомление".to_string()
                                        } else {
                                            format!("Уведомление · {app}")
                                        };
                                        on_code(code, source);
                                    }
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

/// Performs a single read-only TLS IMAP check against Gmail (`imaps://imap.gmail.com:993/INBOX`)
/// using `curl -K -` (credentials passed via stdin only, never on argv or logs).
/// Uses `BODY.PEEK` so unread messages stay unread in Gmail.
pub async fn check_gmail_imap_once(
    email: &str,
    app_password: &str,
) -> Result<Option<(String, String)>, String> {
    let email = email.trim();
    let pass = app_password.replace(' ', "");
    if email.is_empty() || pass.is_empty() {
        return Err("Укажите Gmail и пароль приложения".into());
    }
    if email.contains('\n') || email.contains('"') || pass.contains('\n') || pass.contains('"') {
        return Err("Некорректные символы в учётных данных".into());
    }

    let search_out = run_curl_imap(
        email,
        &pass,
        "imaps://imap.gmail.com:993/INBOX",
        Some("UID SEARCH UNSEEN"),
    )
    .await?;

    // Example output: "* SEARCH 1042 1043"
    let newest_uid = search_out
        .lines()
        .find_map(|l| l.strip_prefix("* SEARCH "))
        .and_then(|rest| rest.split_whitespace().last())
        .filter(|u| u.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_string);

    let Some(uid) = newest_uid else {
        return Ok(None);
    };

    let fetch_cmd =
        format!("UID FETCH {uid} (BODY.PEEK[HEADER.FIELDS (FROM SUBJECT)] BODY.PEEK[TEXT]<0.2048>)");
    let raw_msg = run_curl_imap(
        email,
        &pass,
        "imaps://imap.gmail.com:993/INBOX",
        Some(&fetch_cmd),
    )
    .await?;

    Ok(extract_otp(&raw_msg).map(|code| (uid, code)))
}

async fn run_curl_imap(
    email: &str,
    pass: &str,
    url: &str,
    custom_request: Option<&str>,
) -> Result<String, String> {
    let mut cmd = Command::new("curl");
    cmd.args([
        "--silent",
        "--show-error",
        "--ssl-reqd",
        "--max-time",
        "10",
        "-K",
        "-",
        url,
    ]);
    if let Some(req) = custom_request {
        cmd.args(["-X", req]);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "Установите curl для проверки Gmail IMAP".to_string())?;

    if let Some(mut stdin) = child.stdin.take() {
        let cfg = format!("user = \"{email}:{pass}\"\n");
        stdin
            .write_all(cfg.as_bytes())
            .await
            .map_err(|_| "Ошибка передачи данных IMAP".to_string())?;
    }

    let output = child
        .wait_with_output()
        .await
        .map_err(|_| "Ошибка выполнения curl IMAP".to_string())?;
    if !output.status.success() {
        return Err("Ошибка подключения к Gmail IMAP (проверьте App Password)".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_multilingual_otp_formats() {
        assert_eq!(
            extract_otp("Telegram: Login code: 48291. Do not give this code to anyone."),
            Some("48291".into())
        );
        assert_eq!(
            extract_otp("Google: G-918273 — ваш код подтверждения"),
            Some("918273".into())
        );
        assert_eq!(
            extract_otp("Код подтверждения входа: 641-209. Никому не сообщайте."),
            Some("641209".into())
        );
        assert_eq!(
            extract_otp("Discord verification code is 739104"),
            Some("739104".into())
        );
        assert_eq!(
            extract_otp("Ваш одноразовый пароль для входа: 004812"),
            Some("004812".into())
        );
        assert_eq!(
            extract_otp("GitHub 2FA passcode: 1284 9501"),
            Some("1284".into())
        );
    }

    #[test]
    fn ignores_non_otp_messages_and_years() {
        assert_eq!(extract_otp("Встреча в 14:30 в офисе"), None);
        assert_eq!(extract_otp("Списание 2500 ₽ в магазине"), None);
        assert_eq!(extract_otp("Добро пожаловать в 2026 год!"), None);
        assert_eq!(
            extract_otp("Код доступа истёк в 2025 году, запросите новый."),
            None
        );
    }

    #[test]
    fn parses_dbus_monitor_string_line() {
        assert_eq!(
            parse_dbus_string_arg("   string \"Telegram Desktop\""),
            Some("Telegram Desktop".into())
        );
        assert_eq!(
            parse_dbus_string_arg("   string \"Код: \\\"554433\\\"\""),
            Some("Код: \"554433\"".into())
        );
        assert_eq!(parse_dbus_string_arg("   uint32 42"), None);
    }
}
