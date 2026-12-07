//! Compile the macOS AppKit bridge with ARC and link its system frameworks.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/window.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("meterwindow");
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=objc");
        println!("cargo:rerun-if-changed=src/window.m");
    }
}
