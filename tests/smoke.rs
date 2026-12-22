//! Starts the whole window the way `main` does, lets it live for a moment and closes it.
use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};

#[test]
fn starts_and_quits() {
    let dir = tempfile::tempdir().unwrap();
    // SAFETY: this binary has a single test, and no other thread is running yet.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", dir.path());
        std::env::set_var("NEXUS_SMOKE_EXIT_MS", "700");
    }
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: false,
        threading: true,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    nexus_desktop_rs::ui::run_app(runtime.handle().clone(), Default::default()).unwrap();
    assert!(
        !dir.path().join("nexus-rs").exists(),
        "запуск не должен сам создавать настройки"
    );
}
