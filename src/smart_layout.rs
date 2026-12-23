//! Fixes text typed in the wrong keyboard layout (`ghbdtn` ↔ `привет`) inside the focused field.
//!
//! Wayland gives no access to another client's text, so the editor itself does the work:
//! Ctrl+C, convert, Ctrl+V. Shortcuts are addressed to one window, and only a clipboard
//! offer that appears *after* our Ctrl+C is trusted. Stale clipboard text is never pasted.

use crate::actions::{Linux, Result, Runner};
use crate::hypr;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdout, Command};

const MAX_TEXT: usize = 65_536;
const MAX_WORD: usize = 64;
const NOT_SELECTED: &str = "Сначала выделите текст в поле ввода";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Replace the current selection.
    Selection,
    /// Replace the last word before the cursor.
    LastWord,
}

/// Maps text between the US QWERTY and Russian ЙЦУКЕН key positions.
/// The direction follows whichever alphabet dominates.
pub fn convert(text: &str) -> String {
    const EN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,./~QWERTYUIOP{}ASDFGHJKL:\"ZXCVBNM<>?@#$^&|";
    const RU: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю.ЁЙЦУКЕНГШЩЗХЪФЫВАПРОЛДЖЭЯЧСМИТЬБЮ,\"№;:?/";
    let russian = text
        .chars()
        .filter(|c| c.is_alphabetic() && RU.contains(*c))
        .count();
    let latin = text.chars().filter(char::is_ascii_alphabetic).count();
    let (from, to) = if russian > latin { (RU, EN) } else { (EN, RU) };
    text.chars()
        .map(|c| {
            from.chars()
                .zip(to.chars())
                .find_map(|(a, b)| (a == c).then_some(b))
                .unwrap_or(c)
        })
        .collect()
}

/// Last word before the cursor together with the spaces typed after it.
fn last_word(line: &str) -> Option<&str> {
    let line = line.rsplit('\n').next()?;
    let word_end = line.trim_end().len();
    let start = line[..word_end]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    (start < word_end).then(|| &line[start..])
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
    address: String,
    class: String,
}

fn parse_window(json: &str) -> Result<Window> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|_| crate::lang::t("Нет активного окна"))?;
    let class = v["class"].as_str().unwrap_or_default().to_lowercase();
    let address = v["address"]
        .as_str()
        .filter(|a| {
            a.strip_prefix("0x").is_some_and(|hex| {
                u64::from_str_radix(hex, 16).is_ok_and(|n| n != 0)
                    && hex.bytes().all(|b| b.is_ascii_hexdigit())
            })
        })
        .ok_or(crate::lang::t("Нет активного окна"))?;
    Ok(Window {
        address: address.into(),
        class,
    })
}

/// Ctrl+C interrupts programs in terminals, and password managers must never be read.
fn is_unsupported(class: &str) -> bool {
    const BLOCKED: [&str; 26] = [
        "kitty",
        "alacritty",
        "foot",
        "wezterm",
        "terminal",
        "konsole",
        "ghostty",
        "xterm",
        "tilix",
        "keepass",
        "bitwarden",
        "1password",
        "pinentry",
        "polkit",
        "org.gnome.console",
        "ptyxis",
        "yakuake",
        "warp",
        "tabby",
        "blackbox",
        "secrets",
        "proton-pass",
        "protonpass",
        "enpass",
        "kwallet",
        "seahorse",
    ];
    // Too short to look for inside other names.
    const EXACT: [&str; 4] = ["st", "st-256color", "rio", "proton pass"];
    class.is_empty() || EXACT.contains(&class) || BLOCKED.iter().any(|name| class.contains(name))
}

/// These editors copy the whole line when nothing is selected.
fn copies_line_without_selection(class: &str) -> bool {
    ["code", "codium", "cursor", "zed", "jetbrains", "sublime"]
        .iter()
        .any(|name| class.contains(name))
}

type Chord = (&'static str, &'static str);
// Physical XKB keycodes: with a Russian layout active Hyprland cannot resolve "C" or "V".
const COPY: Chord = ("CTRL", "code:54");
const PASTE: Chord = ("CTRL", "code:55");
const SELECT_TO_LINE_START: Chord = ("SHIFT", "code:110");
const SELECT_LEFT: Chord = ("SHIFT", "code:113");
const COLLAPSE_RIGHT: Chord = ("", "code:114");

/// Everything the algorithm needs from the desktop; replaced by a simulated editor in tests.
const LIMIT: Duration = Duration::from_secs(6);

trait Desk {
    async fn active(&mut self) -> Result<Window>;
    async fn press(&mut self, window: &Window, chords: &[Chord]) -> Result<()>;
    /// Sends `chords`, then Ctrl+C, and returns the text only if the clipboard owner changed.
    async fn copy_after(&mut self, window: &Window, chords: &[Chord]) -> Result<Option<String>>;
    async fn clipboard(&mut self) -> Option<String>;
    async fn set_clipboard(&mut self, text: &str) -> Result<()>;
}

async fn replace(desk: &mut impl Desk, mode: Mode) -> Result<String> {
    let window = desk.active().await?;
    if is_unsupported(&window.class) {
        return Err(crate::lang::t("В терминалах и менеджерах паролей замена отключена").into());
    }
    let before = desk.clipboard().await;
    let mut selected = false;
    let work = replace_in(desk, &window, mode, &mut selected);
    let result = match tokio::time::timeout(LIMIT, work).await {
        Ok(result) => result,
        Err(_) => Err(crate::lang::t("Программа не ответила вовремя").into()),
    };
    // A selection left behind would be overwritten by the next key the user presses.
    if selected {
        let _ = desk.press(&window, &[COLLAPSE_RIGHT]).await;
    }
    // The converted text stays in the clipboard after a paste: the editor may still be
    // reading it, and restoring too early would paste the old contents.
    if !matches!(result, Ok(Outcome::Replaced(_)))
        && let Some(old) = before
        && desk.clipboard().await.as_ref() != Some(&old)
    {
        let _ = desk.set_clipboard(&old).await;
    }
    result.map(|outcome| match outcome {
        Outcome::Replaced(text) => crate::tr!("Исправлено: {}", text),
        Outcome::Unchanged => crate::lang::t("Нечего исправлять").into(),
    })
}

enum Outcome {
    Replaced(String),
    Unchanged,
}

/// `selected` tells the caller that text selected here is still selected.
async fn replace_in(
    desk: &mut impl Desk,
    window: &Window,
    mode: Mode,
    selected: &mut bool,
) -> Result<Outcome> {
    let source = match mode {
        Mode::Selection => desk
            .copy_after(window, &[])
            .await?
            .filter(|t| !(copies_line_without_selection(&window.class) && t.ends_with('\n')))
            .ok_or(crate::lang::t(NOT_SELECTED))?,
        Mode::LastWord => select_last_word(desk, window, selected).await?,
    };
    let converted = convert(&source);
    if converted == source {
        return Ok(Outcome::Unchanged);
    }
    if desk.active().await? != *window {
        return Err(crate::lang::t("Окно сменилось, текст не изменён").into());
    }
    desk.set_clipboard(&converted).await?;
    if desk.clipboard().await.as_deref() != Some(converted.as_str()) {
        return Err(
            crate::lang::t("Буфер обмена занят другой программой, текст не изменён").into(),
        );
    }
    if desk.active().await? != *window {
        return Err(crate::lang::t("Окно сменилось, текст не изменён").into());
    }
    desk.press(window, &[PASTE]).await?;
    *selected = false;
    Ok(Outcome::Replaced(converted))
}

/// Ctrl+Shift+Left is not enough here: `cj,frf` (собака) has a comma, which editors treat
/// as a word boundary. Read up to the line start, then select exactly the last word.
async fn select_last_word(
    desk: &mut impl Desk,
    window: &Window,
    selected: &mut bool,
) -> Result<String> {
    const NO_WORD: &str = "Слева от курсора нет слова";
    *selected = true;
    let line = desk
        .copy_after(window, &[SELECT_TO_LINE_START])
        .await?
        .filter(|t| !(copies_line_without_selection(&window.class) && t.ends_with('\n')))
        .ok_or(crate::lang::t(NO_WORD))?;
    desk.press(window, &[COLLAPSE_RIGHT]).await?;
    *selected = false;
    let word = last_word(&line).ok_or(crate::lang::t(NO_WORD))?;
    let length = word.chars().count();
    if length > MAX_WORD {
        return Err(crate::lang::t("Слово слишком длинное, выделите его вручную").into());
    }
    *selected = true;
    let copied = desk.copy_after(window, &vec![SELECT_LEFT; length]).await?;
    if copied.as_deref() != Some(word) {
        return Err(crate::lang::t("Не удалось выделить последнее слово").into());
    }
    Ok(word.into())
}

struct Hyprland;

impl Desk for Hyprland {
    async fn active(&mut self) -> Result<Window> {
        parse_window(&Linux.run("hyprctl", &["-j", "activewindow"]).await?)
    }

    async fn press(&mut self, window: &Window, chords: &[Chord]) -> Result<()> {
        hypr::eval(&Linux, &shortcut_script(&window.address, chords)).await
    }

    async fn copy_after(&mut self, window: &Window, chords: &[Chord]) -> Result<Option<String>> {
        let mut watch = ClipboardWatch::start().await?;
        let mut all = chords.to_vec();
        all.push(COPY);
        self.press(window, &all).await?;
        if !watch.changed(Duration::from_millis(900)).await {
            return Ok(None);
        }
        read_clipboard().await.map(Some)
    }

    async fn clipboard(&mut self) -> Option<String> {
        read_clipboard().await.ok()
    }

    async fn set_clipboard(&mut self, text: &str) -> Result<()> {
        write_clipboard(text).await
    }
}

fn shortcut_script(address: &str, chords: &[Chord]) -> String {
    let mut script = format!(
        "local w = {} ",
        hypr::lua_str(&format!("address:{address}"))
    );
    for (mods, key) in chords {
        script += &format!(
            "hl.dispatch(hl.dsp.send_shortcut({{ mods = \"{mods}\", key = \"{key}\", window = w }})) "
        );
    }
    script
}

/// Reports clipboard owner changes, including re-copies of identical text.
struct ClipboardWatch {
    _child: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

impl ClipboardWatch {
    async fn start() -> Result<Self> {
        let mut child = Command::new("wl-paste")
            .args(["--watch", "echo", "changed"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|_| crate::lang::t("Установите wl-clipboard"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(crate::lang::t("Буфер обмена недоступен"))?;
        let mut watch = Self {
            _child: child,
            lines: BufReader::new(stdout).lines(),
        };
        // The first line describes the current state; anything after it is new.
        if !watch.changed(Duration::from_secs(1)).await {
            return Err(crate::lang::t("Буфер обмена недоступен").into());
        }
        Ok(watch)
    }

    async fn changed(&mut self, limit: Duration) -> bool {
        matches!(
            tokio::time::timeout(limit, self.lines.next_line()).await,
            Ok(Ok(Some(_)))
        )
    }
}

pub(crate) async fn read_clipboard() -> Result<String> {
    let mut child = Command::new("wl-paste")
        .args(["--no-newline", "--type", "text"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| crate::lang::t("Установите wl-clipboard"))?;
    let mut raw = Vec::new();
    let read = async {
        if let Some(out) = child.stdout.take() {
            out.take(MAX_TEXT as u64 + 1).read_to_end(&mut raw).await?;
        }
        Ok::<_, std::io::Error>(())
    };
    tokio::time::timeout(Duration::from_secs(2), read)
        .await
        .map_err(|_| crate::lang::t("Буфер обмена не отвечает"))?
        .map_err(|_| crate::lang::t("Не удалось прочитать буфер обмена"))?;
    if raw.is_empty() {
        return Err(crate::lang::t("В буфере обмена нет текста").into());
    }
    if raw.len() > MAX_TEXT {
        return Err(crate::lang::t("Текст больше 64 КБ").into());
    }
    String::from_utf8(raw).map_err(|_| crate::lang::t("В буфере обмена не текст").into())
}

async fn write_clipboard(text: &str) -> Result<()> {
    // `--sensitive` asks clipboard history managers not to keep the intermediate text.
    let mut child = Command::new("wl-copy")
        .args(["--sensitive", "--type", "text/plain;charset=utf-8"])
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
    match tokio::time::timeout(Duration::from_secs(2), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        _ => Err(crate::lang::t("Не удалось записать в буфер обмена").into()),
    }
}

/// Entry point for the global hotkeys.
pub async fn run(mode: Mode) -> Result<String> {
    // A second press while the first is still running would copy half-replaced text.
    let _lock = single_instance()?;
    replace(&mut Hyprland, mode).await
}

fn single_instance() -> Result<std::fs::File> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or(crate::lang::t("Нет XDG_RUNTIME_DIR"))?;
    let file = std::fs::File::create(std::path::Path::new(&dir).join("nexus-smart-layout.lock"))
        .map_err(|e| e.to_string())?;
    file.try_lock()
        .map_err(|_| crate::lang::t("Предыдущая замена ещё выполняется"))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_both_ways() {
        for (en, ru) in [
            ("ghbdtn", "привет"),
            ("Ghbdtn\n123", "Привет\n123"),
            ("cj,frf", "собака"),
            ("rfr ltkf&", "как дела?"),
            ("`krf b T;br", "ёлка и Ежик"),
        ] {
            assert_eq!(convert(en), ru);
            assert_eq!(convert(&convert(en)), en, "round trip {en}");
        }
        assert_eq!(convert("руддщ"), "hello");
        assert_eq!(convert("🙂 123"), "🙂 123");
    }

    #[test]
    fn finds_last_word() {
        assert_eq!(last_word("ntcn cj,frf"), Some("cj,frf"));
        assert_eq!(last_word("ntcn ghbdtn  "), Some("ghbdtn  "));
        assert_eq!(last_word("ghbdtn"), Some("ghbdtn"));
        assert_eq!(last_word("a\nb"), Some("b"));
        assert_eq!(last_word("   "), None);
        assert_eq!(last_word(""), None);
    }

    #[test]
    fn window_guard() {
        assert!(parse_window("{}").is_err());
        assert!(parse_window(r#"{"address":"0x1;os.exit()","class":"a"}"#).is_err());
        let w = parse_window(r#"{"address":"0x5a","class":"Kitty"}"#).unwrap();
        assert!(is_unsupported(&w.class));
        assert!(is_unsupported(""));
        assert!(!is_unsupported("google-chrome"));
        assert!(is_unsupported("st") && is_unsupported("org.gnome.console"));
        assert!(!is_unsupported("steam"));
    }

    /// A one-line editor plus clipboard, with switches for the failures seen in practice.
    struct Editor {
        text: Vec<char>,
        anchor: usize,
        cursor: usize,
        clip: Option<String>,
        class: &'static str,
        steal_focus_after: Option<usize>,
        active_calls: usize,
        ignore_copy: bool,
    }

    impl Editor {
        fn new(text: &str, selected: std::ops::Range<usize>) -> Self {
            Self {
                text: text.chars().collect(),
                anchor: selected.start,
                cursor: selected.end,
                clip: Some("старый буфер".into()),
                class: "editor",
                steal_focus_after: None,
                active_calls: 0,
                ignore_copy: false,
            }
        }
        fn text(&self) -> String {
            self.text.iter().collect()
        }
        fn range(&self) -> std::ops::Range<usize> {
            self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
        }
        fn apply(&mut self, chord: Chord) -> bool {
            match chord {
                COPY => {
                    let r = self.range();
                    if self.ignore_copy {
                        return false;
                    }
                    if r.is_empty() {
                        if copies_line_without_selection(self.class) {
                            self.clip = Some(self.text() + "\n");
                            return true;
                        }
                        return false;
                    }
                    self.clip = Some(self.text[r].iter().collect());
                    return true;
                }
                PASTE => {
                    let r = self.range();
                    let new: Vec<char> = self.clip.clone().unwrap().chars().collect();
                    self.cursor = r.start + new.len();
                    self.anchor = self.cursor;
                    self.text.splice(r, new);
                }
                SELECT_TO_LINE_START => self.cursor = 0,
                SELECT_LEFT => self.cursor = self.cursor.saturating_sub(1),
                COLLAPSE_RIGHT => {
                    self.cursor = self.range().end;
                    self.anchor = self.cursor;
                }
                _ => unreachable!(),
            }
            false
        }
    }

    impl Desk for Editor {
        async fn active(&mut self) -> Result<Window> {
            self.active_calls += 1;
            let stolen = self
                .steal_focus_after
                .is_some_and(|n| self.active_calls > n);
            Ok(Window {
                address: if stolen { "0x2" } else { "0x1" }.into(),
                class: self.class.into(),
            })
        }
        async fn press(&mut self, _: &Window, chords: &[Chord]) -> Result<()> {
            for c in chords {
                self.apply(*c);
            }
            Ok(())
        }
        async fn copy_after(&mut self, w: &Window, chords: &[Chord]) -> Result<Option<String>> {
            self.press(w, chords).await?;
            Ok(self.apply(COPY).then(|| self.clip.clone().unwrap()))
        }
        async fn clipboard(&mut self) -> Option<String> {
            self.clip.clone()
        }
        async fn set_clipboard(&mut self, text: &str) -> Result<()> {
            self.clip = Some(text.into());
            Ok(())
        }
    }

    #[tokio::test]
    async fn replaces_only_the_selection() {
        let mut e = Editor::new("до ghbdtn после", 3..9);
        replace(&mut e, Mode::Selection).await.unwrap();
        assert_eq!(e.text(), "до привет после");
        let mut e = Editor::new("руддщ", 0..5);
        replace(&mut e, Mode::Selection).await.unwrap();
        assert_eq!(e.text(), "hello");
    }

    #[tokio::test]
    async fn never_pastes_stale_clipboard() {
        // Nothing selected.
        let mut e = Editor::new("ghbdtn", 6..6);
        assert!(replace(&mut e, Mode::Selection).await.is_err());
        // The application ignored Ctrl+C.
        let mut deaf = Editor::new("ghbdtn", 0..6);
        deaf.ignore_copy = true;
        assert!(replace(&mut deaf, Mode::Selection).await.is_err());
        // VS Code copies the whole line instead.
        let mut code = Editor::new("ghbdtn", 6..6);
        code.class = "code";
        assert!(replace(&mut code, Mode::Selection).await.is_err());
        for e in [e, deaf, code] {
            assert_eq!(e.text(), "ghbdtn");
            assert_eq!(e.clip.as_deref(), Some("старый буфер"));
        }
    }

    #[tokio::test]
    async fn focus_change_cancels() {
        for calls in 1..=2 {
            let mut e = Editor::new("ghbdtn", 0..6);
            e.steal_focus_after = Some(calls);
            assert!(replace(&mut e, Mode::Selection).await.is_err());
            assert_eq!(e.text(), "ghbdtn");
            assert_eq!(e.clip.as_deref(), Some("старый буфер"));
        }
    }

    #[tokio::test]
    async fn last_word_with_punctuation_keys() {
        let mut e = Editor::new("мой cj,frf ", 11..11);
        replace(&mut e, Mode::LastWord).await.unwrap();
        assert_eq!(e.text(), "мой собака ");
        assert_eq!(e.cursor, 11);
        let mut empty = Editor::new("", 0..0);
        assert!(replace(&mut empty, Mode::LastWord).await.is_err());
    }

    /// Regression: a slow application kept the whole line selected, and typing replaced it.
    #[tokio::test]
    async fn failed_word_fix_leaves_no_selection() {
        let mut e = Editor::new("мой ghbdtn", 10..10);
        e.ignore_copy = true;
        assert!(replace(&mut e, Mode::LastWord).await.is_err());
        assert!(e.range().is_empty());
        let mut e = Editor::new("мой ghbdtn", 10..10);
        e.steal_focus_after = Some(1);
        assert!(replace(&mut e, Mode::LastWord).await.is_err());
        assert!(e.range().is_empty());
        assert_eq!(e.text(), "мой ghbdtn");
    }

    #[tokio::test]
    async fn terminals_are_refused() {
        let mut e = Editor::new("ghbdtn", 0..6);
        e.class = "kitty";
        assert!(replace(&mut e, Mode::Selection).await.is_err());
        assert_eq!(e.text(), "ghbdtn");
    }

    #[test]
    fn script_targets_one_window() {
        assert_eq!(
            shortcut_script("0x5a", &[COPY]),
            "local w = \"address:0x5a\" hl.dispatch(hl.dsp.send_shortcut({ mods = \"CTRL\", key = \"code:54\", window = w })) "
        );
    }
}
