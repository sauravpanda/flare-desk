fn main() {
    // Capabilities in `capabilities/debug/` (the phone developer screen) go
    // into debug builds only. Cargo sets `PROFILE` to "debug" or "release".
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let pattern = if release {
        "./capabilities/*.json"
    } else {
        "./capabilities/**/*.json"
    };
    println!("cargo:rerun-if-changed=capabilities");
    println!("cargo:rerun-if-changed=capabilities/debug");
    tauri_build::try_build(tauri_build::Attributes::new().capabilities_path_pattern(pattern))
        .expect("tauri-build failed");
}
