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
}
#[test]
fn trackers() {
    assert_eq!(
        clean_url("https://a.test/?utm_source=x&id=a%20b&si=y#top").unwrap(),
        "https://a.test/?id=a%20b#top"
    );
    assert!(clean_url("file:///x?si=a").is_none());
}
