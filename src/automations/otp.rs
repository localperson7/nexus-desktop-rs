use regex::Regex;
use std::process::Stdio;
use std::sync::OnceLock;
use tokio::io::{AsyncBufReadExt, BufReader};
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
    static NOT_LOGIN: OnceLock<Regex> = OnceLock::new();

    // The sender's name proves nothing: any number in a Telegram chat would become a "code"
    // and overwrite the clipboard. The text itself has to talk about signing in.
    let mentions_code = KEYWORDS
        .get_or_init(|| {
            Regex::new(
                r"(?i)(\bкод(а|ом|у)?\b|подтвержд|\bпарол|одноразов|\botp\b|\b2fa\b|two[- ]factor|verification|verify|passcode|\bcode\b|\bpin\b|\bg-\d{6}\b)",
            )
            .expect("valid keyword regex")
        })
        .is_match(text);
    let other_code = NOT_LOGIN
        .get_or_init(|| {
            Regex::new(r"(?i)(код\s+(товара|заказа|города|домофона|региона)|(zip|area|promo|error|postal)\s+code)")
                .expect("valid exclusion regex")
        })
        .is_match(text);
    if !mentions_code || other_code {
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
                r"(?i)(?:код(?:\s+подтверждения|\s+входа|\s+доступа)?|verification\s+code|security\s+code|login\s+code|auth\s+code|passcode|otp|pin|code)\s*[:#—–\-]?\s*(\d{3}[\s\-]\d{3}|\d{4}[\s\-]\d{4}|\d{4,8})\b",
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
    for cap in SPLIT_CODE
        .get_or_init(|| Regex::new(r"\b(\d{3})[\-\s](\d{3})\b").expect("valid split regex"))
        .captures_iter(text)
    {
        if is_money(&text[cap.get_match().end()..]) {
            continue;
        }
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
            || matches!(after, Some(':' | '/' | '%'))
            || is_money(&text[m.end()..])
        {
            continue;
        }
        if is_plausible_otp(candidate, text) {
            return Some(candidate.to_string());
        }
    }

    None
}

/// The number before this text is a sum: "2500 ₽", "125 500 руб.", "40.00 USD".
fn is_money(after: &str) -> bool {
    let after = after.trim_start().to_lowercase();
    // Kopecks between the sum and the currency.
    let after = after
        .strip_prefix(['.', ','])
        .map_or(after.as_str(), |rest| {
            rest.trim_start_matches(|c: char| c.is_ascii_digit())
                .trim_start()
        });
    ["₽", "$", "€", "руб", "р.", "rub", "usd", "eur"]
        .iter()
        .any(|sign| after.starts_with(sign))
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
        && !full_text
            .to_lowercase()
            .contains(&format!("code: {digits}"))
    {
        return false;
    }
    true
}

/// Collects string arguments from `dbus-monitor` output. A value with line breaks spans
/// several lines and ends with a quote on the last one.
#[derive(Default)]
struct DbusStrings {
    done: Vec<String>,
    open: Option<String>,
}

impl DbusStrings {
    /// Returns app name, summary and body once the first four strings of a Notify call arrived:
    /// app name, icon, summary, body.
    fn feed(&mut self, line: &str) -> Option<(String, String)> {
        if line.starts_with("method call ") {
            *self = Self::default();
            return None;
        }
        let text = match self.open.take() {
            Some(open) => format!("{open}\n{line}"),
            None => line.trim_start().strip_prefix("string \"")?.to_string(),
        };
        let Some(value) = text.strip_suffix('"') else {
            if text.len() < 16 * 1024 {
                self.open = Some(text);
            }
            return None;
        };
        self.done.push(value.to_string());
        (self.done.len() == 4).then(|| {
            (
                self.done[0].clone(),
                format!("{}\n{}", self.done[2], self.done[3]),
            )
        })
    }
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
        let mut strings = DbusStrings::default();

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
                            let Some((app, text)) = strings.feed(&l) else { continue };
                            let Some(code) = extract_otp(&text) else { continue };
                            if code == last_code && last_at.elapsed().as_secs() < 15 {
                                continue;
                            }
                            last_code = code.clone();
                            last_at = std::time::Instant::now();
                            on_code(code, if app.is_empty() { crate::lang::t("Уведомление").into() } else { app });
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
            Some("12849501".into())
        );
    }

    #[test]
    fn a_sum_is_not_a_code() {
        for text in [
            "Платёж 2500 ₽ подтверждён",
            "Перевод 125 500 ₽ подтверждён",
            "Код операции: списание 4300 руб. подтверждено",
            "Payment of 1200.50 USD verified",
        ] {
            assert_eq!(extract_otp(text), None, "{text}");
        }
        let mixed = "Списание 2500 ₽. Код подтверждения 4821";
        assert_eq!(extract_otp(mixed).as_deref(), Some("4821"));
    }

    #[test]
    fn ignores_non_otp_messages_and_years() {
        assert_eq!(extract_otp("Встреча в 14:30 в офисе"), None);
        assert_eq!(
            extract_otp("Telegram Desktop Аня Заказ 45123 уже едет"),
            None
        );
        assert_eq!(extract_otp("Steam Сейчас в игре 84211 человек"), None);
        assert_eq!(extract_otp("Ваш промокод 5544 действует до пятницы"), None);
        assert_eq!(extract_otp("Код товара 889123 снова в наличии"), None);
        assert_eq!(extract_otp("Списание 2500 ₽ в магазине"), None);
        assert_eq!(extract_otp("Добро пожаловать в 2026 год!"), None);
        assert_eq!(
            extract_otp("Код доступа истёк в 2025 году, запросите новый."),
            None
        );
    }

    #[test]
    fn collects_multiline_notifications() {
        let mut d = DbusStrings::default();
        let mut got = None;
        for line in [
            "method call time=1 sender=:1.5 -> destination=:1.9 member=Notify",
            "   string \"Telegram Desktop\"",
            "   uint32 0",
            "   string \"\"",
            "   string \"Telegram\"",
            "   string \"Код для входа:",
            "",
            "55443\"",
            "   array [",
        ] {
            got = got.or(d.feed(line));
        }
        let (app, text) = got.unwrap();
        assert_eq!(app, "Telegram Desktop");
        assert_eq!(extract_otp(&text).as_deref(), Some("55443"));
    }
}
