use nexus_desktop_rs::{automations, smart_layout, ui};

const USAGE: &str = "NEXUS Desktop

  nexus-desktop-rs                 открыть окно
  nexus-desktop-rs --fix-layout    исправить раскладку выделенного текста
  nexus-desktop-rs --fix-word      исправить последнее слово перед курсором
  nexus-desktop-rs --ocr           скопировать текст с области экрана
  nexus-desktop-rs --color-picker  скопировать цвет с экрана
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
    let result = match std::env::args().nth(1).as_deref() {
        None => return open_window(),
        Some(flag @ ("--fix-layout" | "--fix-word" | "--ocr" | "--color-picker")) => run_cli(flag),
        Some("--version" | "-V") => Ok(format!("nexus-desktop-rs {}", env!("CARGO_PKG_VERSION"))),
        Some("--help" | "-h") => Ok(USAGE.into()),
        Some(other) => Err(format!("Неизвестный параметр: {other}\n\n{USAGE}")),
    };
    match result {
        Ok(text) => {
            println!("{text}");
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
fn only_window() -> Result<Option<std::fs::File>, String> {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else {
        return Ok(None);
    };
    let path = std::path::Path::new(&dir).join("nexus-desktop.lock");
    let Ok(file) = std::fs::File::create(path) else {
        return Ok(None);
    };
    match file.try_lock() {
        Err(std::fs::TryLockError::WouldBlock) => Err("NEXUS уже открыт".into()),
        _ => Ok(Some(file)),
    }
}

fn open_window() -> std::process::ExitCode {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("nexus-tokio")
        .build()
        .expect("Failed to initialize Tokio runtime");
    let _lock = match only_window() {
        Ok(lock) => lock,
        Err(text) => {
            println!("{text}");
            runtime.block_on(async {
                if nexus_desktop_rs::hypr::focus_window().await.is_err() {
                    automations::notify(&text).await;
                }
            });
            return std::process::ExitCode::SUCCESS;
        }
    };
    match ui::run_app(runtime.handle().clone()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Не удалось открыть окно: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
