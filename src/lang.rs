//! Russian and English. The interface is written in Russian; `lang/en_US` holds the English of
//! every sentence once, for the pages (through `@tr`) and for the messages made here.
use std::collections::HashMap;
use std::sync::LazyLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicBool, Ordering};

const CATALOGUE: &str = include_str!("../lang/en_US/LC_MESSAGES/nexus-desktop-rs.po");
#[cfg(not(test))]
static ENGLISH: AtomicBool = AtomicBool::new(false);
static WORDS: LazyLock<HashMap<String, String>> = LazyLock::new(|| read(CATALOGUE));

#[cfg(not(test))]
pub fn speak_english(yes: bool) {
    ENGLISH.store(yes, Ordering::Relaxed);
}

#[cfg(not(test))]
pub fn english() -> bool {
    ENGLISH.load(Ordering::Relaxed)
}

// Tests run side by side and must not change each other's language.
#[cfg(test)]
thread_local! {
    static ENGLISH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub fn speak_english(yes: bool) {
    ENGLISH.set(yes);
}

#[cfg(test)]
pub fn english() -> bool {
    ENGLISH.get()
}

/// What a new user most likely reads, from the locale of the session.
pub fn of_the_system() -> &'static str {
    let set = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let locale = set("LC_ALL")
        .or_else(|| set("LC_MESSAGES"))
        .or_else(|| set("LANG"))
        .unwrap_or_default();
    // Neighbours who usually read Russian better than English.
    let russian = ["ru", "be", "uk", "kk", "ky", "uz", "tg"];
    if locale.is_empty() || russian.iter().any(|l| locale.starts_with(l)) {
        "ru"
    } else {
        "en"
    }
}

/// The sentence in the chosen language. Without a translation the original is shown.
pub fn t(russian: &str) -> &str {
    if english() {
        WORDS.get(russian).map_or(russian, String::as_str)
    } else {
        russian
    }
}

/// The English of a sentence, whatever language is spoken now.
pub fn english_of(russian: &str) -> Option<&'static str> {
    WORDS.get(russian).map(String::as_str)
}

/// `t` with values put in the places of `{}`.
#[macro_export]
macro_rules! tr {
    ($text:literal $(, $value:expr)* $(,)?) => {
        $crate::lang::fill($crate::lang::t($text), &[$(&$value as &dyn std::fmt::Display),*])
    };
}

pub fn fill(pattern: &str, values: &[&dyn std::fmt::Display]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(pattern.len() + 16);
    let mut values = values.iter();
    let mut parts = pattern.split("{}");
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        if let Some(value) = values.next() {
            let _ = write!(out, "{value}");
        }
        out.push_str(part);
    }
    out
}

/// Reads `msgid` and `msgstr` pairs of a gettext catalogue; one line each, no plural forms.
fn read(po: &str) -> HashMap<String, String> {
    let quoted = |line: &str| {
        let inner = line.trim().strip_prefix('"')?.strip_suffix('"')?;
        Some(inner.replace("\\n", "\n").replace("\\\"", "\""))
    };
    let mut words = HashMap::new();
    let mut original = None;
    for line in po.lines() {
        if let Some(text) = line.strip_prefix("msgid ") {
            original = quoted(text).filter(|t| !t.is_empty());
        } else if let Some(text) = line.strip_prefix("msgstr ")
            && let (Some(from), Some(to)) = (original.take(), quoted(text))
            && !to.is_empty()
        {
            words.insert(from, to);
        }
    }
    words
}

/// Letters of both alphabets grouped by width, in the two typefaces of the interface. A letter is
/// only ever replaced by one of its own group, so a line keeps its length while it changes. Large
/// words keep their small letters and those with tails, which would strike what stands below.
const LARGE: [&str; 8] = [
    "LFEЕ",
    "ZPРЬTТSБ",
    "ЗRЯXХKКBUВЧ",
    "УYDVПCС",
    "HНЭAАGOОN",
    "ИЛЪ",
    "MМФ",
    "WШЖ",
];
const SMALL: [&str; 13] = [
    "ij",
    "Il",
    "fr",
    "гт",
    "zзьscсэ",
    "xхJчvyГуakавLякeел",
    "FбZoопuдъEЕийнbdghnpqрTТц",
    "SYЗPРЬXХБABVАВУЧCRСЭ",
    "ЯKDКGЛмUДы",
    "ЪOQОфПHNИЙНЦю",
    "жwшщ",
    "MМФmЫ",
    "ЮWЖШЩ",
];

fn noise(a: u32, b: u32) -> u32 {
    let mut x = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^ (x >> 13)
}

/// Another letter as wide as `c`. Digits, signs and spaces stay what they are.
fn stranger(c: char, large: bool, seed: u32) -> char {
    let groups: &[&str] = if large { &LARGE } else { &SMALL };
    let Some(group) = groups.iter().find(|g| g.contains(c)) else {
        return c;
    };
    let many = group.chars().count() as u32;
    group.chars().nth((seed % many) as usize).unwrap_or(c)
}

/// The text on its way: letters settle from left to right while `phase` goes from 0 to 1.
pub fn scramble(text: &str, phase: f32, large: bool) -> String {
    if phase >= 1.0 {
        return text.into();
    }
    let phase = phase.max(0.0);
    let wave = if phase < 0.5 {
        4.0 * phase.powi(3)
    } else {
        1.0 - (2.0 - 2.0 * phase).powi(3) / 2.0
    };
    let last = text.chars().count().saturating_sub(1).max(1) as f32;
    // A new letter every 75 ms or so.
    let tick = (phase * if large { 6.0 } else { 10.0 }) as u32;
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            if wave >= 0.16 + 0.78 * i as f32 / last {
                c
            } else {
                stranger(c, large, noise(i as u32 + 1, tick + 1))
            }
        })
        .collect()
}

/// Empty room left of the first letter in the large typeface, in parts of its size.
pub fn bearing(text: &str) -> f32 {
    match text.chars().next() {
        Some('А' | 'A' | 'Ж' | 'У' | 'Х' | 'X' | 'Y' | 'V' | 'W') => 0.003,
        Some('Д' | 'Л' | 'Т' | 'T' | 'З' | 'J' | 'Ф' | 'Я') => 0.020,
        Some('Э' | 'С' | 'C' | 'О' | 'O' | 'S' | 'G' | 'Q' | 'Z' | 'Ч') => 0.038,
        Some('Б' | 'В' | 'B' | 'Е' | 'E') => 0.050,
        _ => 0.070,
    }
}

/// A word that the matter is laying down or taking away: only the letters up to `front` are
/// shown, and the last of them have not found their form yet.
pub fn veil(text: &str, front: f32) -> String {
    let many = text.chars().count().max(1) as f32;
    let tick = (front * 24.0) as u32;
    text.chars()
        .enumerate()
        .map(|(i, c)| {
            if front < 1.0 && (i as f32 + 0.5) / many > front - 0.20 {
                stranger(c, true, noise(i as u32 + 1, tick + 1))
            } else {
                c
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_settle_in_order_and_keep_their_width() {
        let text = "СПРОСИТЕ 24%, Ask";
        assert_eq!(scramble(text, 1.0, true), text);
        assert_eq!(scramble(text, 0.97, true), text, "к концу всё на месте");
        let width = |s: &str, large: bool| -> Vec<_> {
            let groups: &[&str] = if large { &LARGE } else { &SMALL };
            s.chars()
                .map(|c| groups.iter().position(|g| g.contains(c)))
                .collect()
        };
        let mut changed = 0;
        for large in [true, false] {
            for i in 0..100 {
                let now = scramble(text, i as f32 / 100.0, large);
                assert_eq!(width(&now, large), width(text, large));
                assert!(now.contains(" 24%, "), "{now}");
                changed += i32::from(now != text);
            }
        }
        assert!(changed > 100);
        assert_eq!(scramble("", 0.3, true), "");
    }

    #[test]
    fn letters_next_to_the_front_are_not_ready_yet() {
        assert_eq!(veil("КОД ЕСТЬ", 1.0), "КОД ЕСТЬ");
        let half = veil("НННННННННН", 0.5);
        assert!(half.starts_with("ННН") && half != "НННННННННН", "{half}");
    }

    #[test]
    fn values_go_where_the_braces_are() {
        assert_eq!(fill("{} из {}", &[&1, &"2 ГБ"]), "1 из 2 ГБ");
        assert_eq!(fill("ничего", &[&1]), "ничего");
        let po = "msgid \"\"\nmsgstr \"\"\n\nmsgid \"Да \\\"нет\\\"\"\nmsgstr \"Yes\\n\"\n";
        assert_eq!(read(po)["Да \"нет\""], "Yes\n");
    }

    /// Every sentence of the program has its English, and it takes the same values.
    #[test]
    fn sentences_that_are_compared_agree_in_both_languages() {
        for english in [false, true] {
            speak_english(english);
            assert_eq!(
                crate::tr!("Не найден {}", "hyprlock"),
                t("Не найден hyprlock")
            );
            assert!(crate::tr!("Не найден {}", "slurp").starts_with(t("Не найден")));
            assert_eq!(
                format!("checkupdates: {}", crate::tr!("код {}", 2)),
                t("checkupdates: код 2")
            );
        }
        speak_english(true);
        for text in [
            crate::converter::STOPPED,
            crate::automations::mail::OFFLINE,
            "Соединение с почтой прервано",
            "Сначала выделите текст в поле ввода",
            "Слева от курсора нет слова",
            "Пн",
            "Вс",
        ] {
            assert_ne!(t(text), text);
        }
        speak_english(false);
    }

    #[test]
    fn nothing_is_left_untranslated() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    files(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs" || e == "slint") {
                    out.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut all = Vec::new();
        files(&root.join("ui"), &mut all);
        files(&root.join("src"), &mut all);
        let russian = |s: &str| {
            s.chars()
                .any(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'))
        };
        let mut missing = Vec::new();
        for path in all {
            if path.ends_with("lang.rs") {
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            let slint = path.extension().is_some_and(|e| e == "slint");
            let marks: &[&str] = if slint {
                &["@tr("]
            } else {
                &["tr!(", "lang::t("]
            };
            for mark in marks {
                for (_, rest) in code.split(mark).enumerate().skip(1) {
                    // The formatter may put the sentence on the next line.
                    let Some(rest) = rest.trim_start().strip_prefix('"') else {
                        continue;
                    };
                    let text = rest.split('"').next().unwrap().replace("\\n", "\n");
                    let text = text.as_str();
                    if russian(text) {
                        match WORDS.get(text) {
                            Some(en) if en.matches("{}").count() == text.matches("{}").count() => {}
                            Some(_) => missing.push(format!("другие значения: {text}")),
                            None => missing.push(text.to_string()),
                        }
                    }
                }
            }
            if slint {
                // Russian outside `@tr` would stay Russian for everyone.
                for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                    let bare = line.split("@tr(\"").enumerate().map(|(i, part)| {
                        if i == 0 {
                            part
                        } else {
                            part.split_once('"').map_or("", |p| p.1)
                        }
                    });
                    for part in bare {
                        for text in part.split('"').skip(1).step_by(2) {
                            // How the settings file knows a profile, and a language that names itself.
                            let known = ["Ночной", "Русский"].contains(&text);
                            if russian(text) && !known && text.chars().count() > 1 {
                                missing.push(format!("{}: без @tr: {text}", path.display()));
                            }
                        }
                    }
                }
            }
        }
        let named = crate::config::AppConfig::default().profiles();
        for text in named.iter().flat_map(|p| [&p.name, &p.description]) {
            if !WORDS.contains_key(text) {
                missing.push(text.clone());
            }
        }
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "\n{}", missing.join("\n"));
    }
}
