use nexus_desktop_rs::{automations, ui};

fn run_cli_mode(flag: &str) -> ! {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Failed to initialize Tokio runtime");
    let result = match flag {
        "--fix-layout" => rt.block_on(automations::fix_layout_cli()),
        "--ocr" => rt.block_on(automations::ocr_region_cli()),
        "--color-picker" => rt.block_on(automations::pick_color_hex()),
        _ => unreachable!(),
    };
    match result {
        Ok(msg) => {
            println!("{msg}");
            std::process::exit(0);
        }
        Err(err) => {
            eprintln!("{err}");
            std::process::exit(1);
        }
    }
}

fn main() -> Result<(), slint::PlatformError> {
    for flag in ["--fix-layout", "--ocr", "--color-picker"] {
        if std::env::args().any(|arg| arg == flag) {
            run_cli_mode(flag);
        }
    }

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("nexus-tokio")
        .build()
        .expect("Failed to initialize Tokio runtime");

    ui::run_app(runtime.handle().clone())
}
