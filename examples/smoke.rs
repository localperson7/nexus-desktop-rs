use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
fn main() -> Result<(), slint::PlatformError> {
    let _ms = std::env::var("NEXUS_SMOKE_EXIT_MS")
        .unwrap()
        .parse::<u64>()
        .unwrap();
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: false,
        threading: true,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    nexus_desktop_rs::ui::run_app(runtime.handle().clone())
}
