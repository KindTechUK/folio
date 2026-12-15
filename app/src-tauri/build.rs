mod build_support;

fn main() {
    println!("cargo:rerun-if-env-changed=VENDOR_PUBKEY_SPKI_PEM");
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let vendor_key = std::env::var("VENDOR_PUBKEY_SPKI_PEM").ok();
    if let Err(reason) = build_support::validate_vendor_key(&profile, vendor_key.as_deref()) {
        panic!("{reason}");
    }
    embed_manifest_for_tests();
    tauri_build::build();
}

/// On Windows, a program that runs a Tauri app needs Common Controls v6
/// (`TaskDialogIndirect` and others), which Windows loads only when the
/// program's manifest asks for it. tauri-build embeds that manifest in the app
/// alone, so integration tests that build an app (`tauri::test::mock_app`)
/// would fail to start with STATUS_ENTRYPOINT_NOT_FOUND. This gives them the
/// same manifest, as Tauri does for its own tests.
fn embed_manifest_for_tests() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("windows-test-manifest.xml");
    println!("cargo:rerun-if-changed={}", manifest.display());
    println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-tests=/MANIFESTINPUT:{}", manifest.display());
}
