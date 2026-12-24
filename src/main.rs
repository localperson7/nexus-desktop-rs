use nexus_desktop_rs::{automations, config::AppConfig, smart_layout, ui};

const USAGE: &str = "Untitled Desktop

  nexus-desktop-rs                 открыть окно
  nexus-desktop-rs --tray          запустить в трее, без окна
  nexus-desktop-rs --fix-layout    исправить раскладку выделенного текста
  nexus-desktop-rs --fix-word      исправить последнее слово перед курсором
  nexus-desktop-rs --ocr           скопировать текст с области экрана
  nexus-desktop-rs --color-picker  скопировать цвет с экрана
  nexus-desktop-rs --clip-hud      показать действие для буфера
  nexus-desktop-rs --version       показать версию";

fn run_cli(flag: &str) -> Result<String, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let result = match flag {
            "--fix-layout" => smart_layout::run(smart_layout::Mode::Selection).await,
            "--fix-word" => smart_layout::run(smart_layout::Mode::LastWord).await,
            "--ocr" => automations::ocr_region_cli().await,
            "--color-picker" => automations::pick_color_hex().await,
            _ => unreachable!("flag list is checked by the caller"),
        };
        // Hotkeys have no terminal: without a notification a failure looks like nothing happened.
        let quiet = result.is_ok() && flag.starts_with("--fix");
        if !quiet {
            let text = result.as_ref().unwrap_or_else(|e| e);
            automations::notify(text).await;
        }
        result
    })
}

fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    let config = AppConfig::load();
    config.speak();
    let result = match std::env::args().nth(1).as_deref() {
        None => return open_window(false),
        Some("--clip-hud") => nexus_desktop_rs::hud::run(config.options.mode == 1),
        Some("--tray") => return open_window(true),
        Some(flag @ ("--fix-layout" | "--fix-word" | "--ocr" | "--color-picker")) => run_cli(flag),
        Some("--version" | "-V") => Ok(format!("nexus-desktop-rs {}", env!("CARGO_PKG_VERSION"))),
        Some("--help" | "-h") => Ok(nexus_desktop_rs::lang::t(USAGE).into()),
        Some(other) => Err(nexus_desktop_rs::tr!(
            "Неизвестный параметр: {}\n\n{}",
            other,
            nexus_desktop_rs::lang::t(USAGE)
        )),
    };
    match result {
        Ok(text) => {
            // The corrected text may be a password and must not reach the system journal.
            let shown = match text.split_once(": ") {
                Some((word, _)) if word == nexus_desktop_rs::lang::t("Исправлено") => {
                    word
                }
                _ => &text,
            };
            println!("{shown}");
            ExitCode::SUCCESS
        }
        Err(text) => {
            eprintln!("{text}");
            ExitCode::FAILURE
        }
    }
}

/// Two windows would overwrite each other's settings, so the second one shows the first.
/// Without a runtime directory there is nothing to lock, and the window simply opens.
///
/// `Err` holds the process number of the running copy, if it is already known.
fn only_window() -> Result<Option<std::fs::File>, String> {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Ok(None);
    };
    let path = std::path::Path::new(&dir).join("nexus-desktop.lock");
    // Not truncated: the file may belong to the running copy.
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path);
    let Ok(file) = file else {
        return Ok(None);
    };
    match file.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(std::fs::read_to_string(path).unwrap_or_default())
        }
        _ => {
            // Until the new number is written, nobody may signal the process that had the old one.
            let _ = file.set_len(0);
            Ok(Some(file))
        }
    }
}

fn open_window(hidden: bool) -> std::process::ExitCode {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("nexus-tokio")
        .build()
        .expect("Failed to initialize Tokio runtime");
    let lock = match only_window() {
        Ok(lock) => lock,
        Err(pid) => {
            println!(
                "{}",
                nexus_desktop_rs::tr!("Untitled Desktop уже запущен, показываю его окно")
            );
            let shown = pid.parse::<u32>().is_ok()
                && std::process::Command::new("kill")
                    .args(["-USR1", &pid])
                    .status()
                    .is_ok_and(|s| s.success());
            if !shown {
                runtime.block_on(automations::notify(nexus_desktop_rs::lang::t(
                    "Untitled Desktop уже запущен",
                )));
            }
            return std::process::ExitCode::SUCCESS;
        }
    };
    match ui::run_app(runtime.handle().clone(), ui::Launch { hidden, lock }) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!(
                "{}",
                nexus_desktop_rs::tr!("Не удалось открыть окно: {}", e)
            );
            std::process::ExitCode::FAILURE
        }
    }
}
