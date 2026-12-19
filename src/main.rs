use nexus_desktop_rs::ui;

fn main() -> Result<(), slint::PlatformError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .thread_name("nexus-tokio")
        .build()
        .expect("Failed to initialize Tokio runtime");

    ui::run_app(runtime.handle().clone())
}
