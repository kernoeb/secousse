#[cfg(target_os = "macos")]
fn main() -> impl std::process::Termination {
    use nsh_platform_macos as platform;
    env_logger::init();
    platform::set_components(secousse_nsh::components);
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<secousse_nsh::App>()),
        platform::AppOptions {
            title: match std::env::var("SECOUSSE_VO").as_deref() {
                Ok("sbuf") => "A · sample buffers (our demuxer)".to_owned(),
                Ok("avplayer") => "B · AVPlayer (Apple)".to_owned(),
                Ok("metal") => "mpv · Metal".to_owned(),
                _ => "mpv · OpenGL".to_owned(),
            },
            size: (1280, 800),
            appearance: nsh_core::element::Appearance::Dark,
            ..Default::default()
        },
    )
}

#[cfg(not(target_os = "macos"))]
compile_error!("This prototype only has the macOS player.");
