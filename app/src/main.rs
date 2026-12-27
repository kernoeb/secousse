#[cfg(not(target_os = "android"))]
fn main() -> impl std::process::Termination {
    #[cfg(target_os = "macos")]
    use nsh_platform_macos as platform;
    #[cfg(target_os = "linux")]
    use nsh_platform_linux as platform;
    #[cfg(windows)]
    use nsh_platform_windows as platform;
    platform::set_components(secousse_nsh::components);
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<secousse_nsh::App>()),
        platform::AppOptions {
            title: "Secousse".to_owned(),
            size: (1440, 900),
            appearance: nsh_core::element::Appearance::Dark,
            ..Default::default()
        },
    )
}

/// On Android, NSH's own activity loads the library.
#[cfg(target_os = "android")]
fn main() {}
