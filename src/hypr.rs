//! Hyprland access through `hyprctl` for Lua-configured releases (0.55+).
//!
//! `hyprctl keyword …` answers `unknown request` with exit status 0 there, so every
//! mutation goes through `hyprctl eval` and is only trusted when it prints `ok`.

use crate::actions::{Result, Runner};
use serde_json::Value;

/// Quotes arbitrary text as a Lua string literal.
pub(crate) fn lua_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub(crate) async fn eval(r: &impl Runner, script: &str) -> Result<()> {
    let reply = r.run("hyprctl", &["eval", script]).await?;
    match reply.trim() {
        "ok" => Ok(()),
        "unknown request" => {
            Err(crate::lang::t("Нужен Hyprland 0.55 или новее (конфигурация на Lua)").into())
        }
        other => Err(format!(
            "Hyprland: {}",
            other.lines().next().unwrap_or(crate::lang::t("нет ответа"))
        )),
    }
}

/// Brings the running Untitled Desktop window to the front.
pub async fn focus_window() -> std::result::Result<(), String> {
    eval(
        &crate::actions::Linux,
        "hl.dispatch(hl.dsp.focus({ window = \"class:nexus-desktop\" }))",
    )
    .await
}

/// What the descriptions of our own binds start with.
const PREFIX: &str = "Untitled Desktop: ";

/// Global shortcuts Untitled Desktop can register for its own CLI modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    Layout,
    Word,
    Ocr,
    Picker,
    Clipboard,
}

impl Hotkey {
    pub const ALL: [Hotkey; 5] = [
        Hotkey::Layout,
        Hotkey::Word,
        Hotkey::Ocr,
        Hotkey::Picker,
        Hotkey::Clipboard,
    ];

    pub fn from_id(id: i32) -> Option<Self> {
        Self::ALL.get(usize::try_from(id).ok()?).copied()
    }

    /// (Hyprland combo, modmask, key, CLI flag, bind description, label)
    fn spec(self) -> (&'static str, u64, &'static str, &'static str, &'static str) {
        match self {
            Hotkey::Layout => (
                "SUPER + SHIFT + R",
                65,
                "R",
                "--fix-layout",
                "Untitled Desktop: исправить раскладку выделенного",
            ),
            Hotkey::Word => (
                "SUPER + SHIFT + W",
                65,
                "W",
                "--fix-word",
                "Untitled Desktop: исправить последнее слово",
            ),
            Hotkey::Ocr => (
                "SUPER + SHIFT + O",
                65,
                "O",
                "--ocr",
                "Untitled Desktop: текст с экрана",
            ),
            Hotkey::Clipboard => (
                "SUPER + ALT + V",
                72,
                "V",
                "--clip-hud",
                "Untitled Desktop: действие для буфера",
            ),
            Hotkey::Picker => (
                "SUPER + ALT + P",
                72,
                "P",
                "--color-picker",
                "Untitled Desktop: пипетка",
            ),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Hotkey::Layout => "Super+Shift+R",
            Hotkey::Word => "Super+Shift+W",
            Hotkey::Ocr => "Super+Shift+O",
            Hotkey::Clipboard => "Super+Alt+V",
            Hotkey::Picker => "Super+Alt+P",
        }
    }

    /// Line for the user's own Hyprland config. No `release` flag: a release bind is lost
    /// whenever the modifiers go up before the letter.
    pub fn bind_line(self, exe: &str) -> String {
        let (combo, _, _, flag, description) = self.spec();
        format!(
            "hl.bind({}, hl.dsp.exec_cmd({}), {{ description = {} }})",
            lua_str(combo),
            lua_str(&format!("{} {flag}", shell_quote(exe))),
            lua_str(crate::lang::t(description))
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Owner {
    Free,
    Nexus,
    Other(String),
}

/// Lua binds expose only an opaque handler number in `arg`, so ownership is decided
/// by the description Untitled Desktop sets on its own binds, in whichever language it was set.
fn owner(binds: &str, key: Hotkey) -> Result<Owner> {
    let (_, modmask, letter, _, description) = key.spec();
    let binds: Vec<Value> = serde_json::from_str(binds)
        .map_err(|_| crate::lang::t("Не удалось прочитать сочетания Hyprland"))?;
    let mut found = Owner::Free;
    for bind in &binds {
        let same = bind["modmask"].as_u64() == Some(modmask)
            && bind["key"]
                .as_str()
                .is_some_and(|k| k.eq_ignore_ascii_case(letter))
            && bind["submap"].as_str().unwrap_or_default().is_empty();
        if !same {
            continue;
        }
        let text = bind["description"].as_str().unwrap_or_default();
        // Binds made before the rename still carry the old name.
        let ours = |d: &str| text == d || text.strip_prefix("NEXUS: ") == d.strip_prefix(PREFIX);
        if !ours(description) && !crate::lang::english_of(description).is_some_and(ours) {
            return Ok(Owner::Other(text.into()));
        }
        found = Owner::Nexus;
    }
    Ok(found)
}

async fn current_owner(r: &impl Runner, key: Hotkey) -> Result<Owner> {
    owner(&r.run("hyprctl", &["-j", "binds"]).await?, key)
}

/// Registers or removes one Untitled Desktop shortcut and confirms the result with the compositor.
/// Binds that belong to the user are never touched. Returns whether the shortcut is new:
/// one that already existed may come from a line the user copied into their own config.
pub(crate) async fn set_hotkey(
    r: &impl Runner,
    key: Hotkey,
    exe: &str,
    enabled: bool,
) -> Result<bool> {
    let unbind = format!("hl.unbind({})", lua_str(key.spec().0));
    let before = current_owner(r, key).await?;
    let created = enabled && before == Owner::Free;
    match before {
        Owner::Other(_) if !enabled => return Ok(false),
        Owner::Other(what) => {
            let what = if what.is_empty() {
                String::new()
            } else {
                format!(" («{what}»)")
            };
            return Err(crate::tr!("{} уже занято в Hyprland{}", key.label(), what));
        }
        // Rebind even when present: the executable may have moved since.
        Owner::Nexus => eval(r, &unbind).await?,
        Owner::Free => {}
    }
    if !enabled {
        return Ok(false);
    }
    eval(r, &key.bind_line(exe)).await?;
    if current_owner(r, key).await? != Owner::Nexus {
        return Err(crate::tr!("Hyprland не подтвердил {}", key.label()));
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::tests::Mock;
    use std::sync::Mutex;

    // Captured from `hyprctl -j binds` on Hyprland 0.57.2.
    const OURS: &str = r#"[{"modmask":65,"submap":"","key":"R","dispatcher":"HL.Dispatcher(exec_cmd)","arg":"20","description":"Untitled Desktop: исправить раскладку выделенного"}]"#;
    const FOREIGN: &str = r#"[{"modmask":65,"submap":"","key":"r","dispatcher":"HL.Dispatcher(exec_cmd)","arg":"33","description":""}]"#;

    #[test]
    fn a_shortcut_stays_ours_in_the_other_language() {
        for english in [false, true] {
            crate::lang::speak_english(english);
            for key in Hotkey::ALL {
                let (_, mask, letter, _, name) = key.spec();
                for name in [name, crate::lang::english_of(name).unwrap()] {
                    let binds = serde_json::json!([{
                        "modmask": mask, "submap": "", "key": letter, "description": name
                    }]);
                    assert_eq!(owner(&binds.to_string(), key), Ok(Owner::Nexus), "{name}");
                    // The same shortcut, registered or copied before the rename.
                    let old = binds.to_string().replace(PREFIX, "NEXUS: ");
                    assert_eq!(owner(&old, key), Ok(Owner::Nexus), "{old}");
                }
            }
        }
        crate::lang::speak_english(false);
    }

    #[test]
    fn ownership_uses_description_not_arg() {
        assert_eq!(owner(OURS, Hotkey::Layout).unwrap(), Owner::Nexus);
        assert_eq!(
            owner(FOREIGN, Hotkey::Layout).unwrap(),
            Owner::Other(String::new())
        );
        assert_eq!(owner(FOREIGN, Hotkey::Ocr).unwrap(), Owner::Free);
        assert!(owner("unknown request", Hotkey::Layout).is_err());
    }

    #[test]
    fn bind_line_survives_quotes_and_spaces() {
        let line = Hotkey::Layout.bind_line("/opt/My \"Apps\"/it's/nexus");
        assert_eq!(
            line,
            r#"hl.bind("SUPER + SHIFT + R", hl.dsp.exec_cmd("'/opt/My \"Apps\"/it'\\''s/nexus' --fix-layout"), { description = "Untitled Desktop: исправить раскладку выделенного" })"#
        );
        assert_eq!(lua_str("a\nb"), "\"a\\010b\"");
    }

    #[tokio::test]
    async fn unknown_request_is_an_error() {
        // Exit status is 0 here, which used to be reported as success.
        let r = Mock(Mutex::new(vec![("hyprctl eval x", "unknown request")]));
        assert!(eval(&r, "x").await.is_err());
    }

    #[tokio::test]
    async fn foreign_bind_is_left_alone() {
        let r = Mock(Mutex::new(vec![
            ("hyprctl -j binds", FOREIGN),
            ("hyprctl -j binds", FOREIGN),
        ]));
        assert!(
            set_hotkey(&r, Hotkey::Layout, "/bin/n", true)
                .await
                .is_err()
        );
        assert!(
            set_hotkey(&r, Hotkey::Layout, "/bin/n", false)
                .await
                .is_ok()
        );
        assert!(r.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn registration_is_confirmed_by_compositor() {
        const BIND: &str = r#"hyprctl eval hl.bind("SUPER + SHIFT + R", hl.dsp.exec_cmd("'/bin/n' --fix-layout"), { description = "Untitled Desktop: исправить раскладку выделенного" })"#;
        let r = Mock(Mutex::new(vec![
            ("hyprctl -j binds", "[]"),
            (BIND, "ok"),
            ("hyprctl -j binds", OURS),
            ("hyprctl -j binds", "[]"),
            (BIND, "ok"),
            ("hyprctl -j binds", "[]"),
        ]));
        assert!(set_hotkey(&r, Hotkey::Layout, "/bin/n", true).await.is_ok());
        assert!(
            set_hotkey(&r, Hotkey::Layout, "/bin/n", true)
                .await
                .is_err()
        );
    }
}
