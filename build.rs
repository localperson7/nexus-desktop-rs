fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent-dark".into())
        // One catalogue for the whole program: a sentence has one translation wherever it stands.
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        // Tests look elements up by their accessible names; release builds do not need that.
        .with_debug_info(std::env::var("PROFILE").is_ok_and(|p| p == "debug"));
    slint_build::compile_with_config("ui/app.slint", config).expect("Failed to compile Slint UI");
}
