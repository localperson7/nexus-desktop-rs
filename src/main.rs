use nexus_desktop_rs::{automations, ui};

fn main() -> Result<(), slint::PlatformError> {
    if std::env::args().any(|arg| arg == "--fix-layout") {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("Failed to initialize Tokio runtime");
        match rt.block_on(automations::fix_layout_cli()) {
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

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("nexus-tokio")
        .build()
        .expect("Failed to initialize Tokio runtime");

    ui::run_app(runtime.handle().clone())
}
