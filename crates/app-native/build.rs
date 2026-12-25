fn main() {
    println!("cargo:rerun-if-changed=app.manifest");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os == "windows" && target_env == "msvc" {
        let manifest = std::path::PathBuf::from(
            std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"),
        )
        .join("app.manifest");
        println!("cargo:rustc-link-arg-bin=db-studio-next=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=db-studio-next=/MANIFESTINPUT:{}",
            manifest.display()
        );
    }
}
