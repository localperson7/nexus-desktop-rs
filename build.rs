fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        // Tests look elements up by their accessible names; release builds do not need that.
        .with_debug_info(std::env::var("PROFILE").is_ok_and(|p| p == "debug"));
    slint_build::compile_with_config("ui/app.slint", config).expect("Failed to compile Slint UI");
}
