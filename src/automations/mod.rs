use crate::actions::{Linux, Runner};
use serde::{Deserialize, Serialize};
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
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
