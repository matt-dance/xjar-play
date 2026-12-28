//! Embeds `NIGHTJAR_VERSION` from `client/app/build.gradle` for `nightjar-desktop-config`.

#[path = "src/version_name.rs"]
mod version_name;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_MANIFEST_DIR");
    println!("cargo:rerun-if-env-changed=XJAR_VERSION");
    if let Ok(v) = std::env::var("XJAR_VERSION") {
        if !v.trim().is_empty() {
            println!("cargo:rustc-env=NIGHTJAR_VERSION={}", v.trim());
            return;
        }
    }
    let manifest_dir = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
    );
    let gradle = manifest_dir.join("../../app/build.gradle");
    if let Ok(gradle_text) = std::fs::read_to_string(&gradle) {
        println!("cargo:rerun-if-changed=../../app/build.gradle");
        println!("cargo:rerun-if-changed=src/version_name.rs");
        let version = version_name::parse(&gradle_text)
            .unwrap_or_else(|| panic!("no versionName \"<version>\" line in {}", gradle.display()));
        println!("cargo:rustc-env=NIGHTJAR_VERSION={version}");
    } else {
        println!("cargo:rustc-env=NIGHTJAR_VERSION=0.1.0-xjar");
    }
}
