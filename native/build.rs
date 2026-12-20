fn main() {
    // The libmpv built in vendor/ (mpv master + PR #19011) when present,
    // otherwise Homebrew's.
    let vendor = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/mpv/lib");
    if vendor.join("libmpv.2.dylib").exists() {
        println!("cargo:rustc-link-search=native={}", vendor.display());
    }
    println!("cargo:rustc-link-search=native=/opt/homebrew/lib");
    println!("cargo:rustc-link-lib=dylib=mpv");
    println!("cargo:rustc-link-lib=framework=OpenGL");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=CoreMedia");
    println!("cargo:rerun-if-changed=vendor/mpv/lib/libmpv.2.dylib");
}
