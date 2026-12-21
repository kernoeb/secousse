#[cfg(target_os = "macos")]
fn main() -> impl std::process::Termination {
    use nsh_platform_macos as platform;
    env_logger::init();
    platform::set_components(secousse_nsh::components);
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<secousse_nsh::App>()),
        platform::AppOptions {
            title: "Secousse".to_owned(),
            size: (1280, 800),
            appearance: nsh_core::element::Appearance::Dark,
            ..Default::default()
        },
    )
}

#[cfg(not(target_os = "macos"))]
compile_error!("The player only exists for macOS so far.");
