// Windows releases bind the owner without publishing the builder's install path.
fn windows_owner() {
    use sha2::{Digest, Sha256};
    const KEY: &str = "AGENT_HUD_INSTALL_EXE";
    println!("cargo:rerun-if-env-changed={KEY}");
    let value = std::env::var(KEY).unwrap_or_default();
    let owner = if value == r"%LOCALAPPDATA%\Agent HUD\Agent HUD.exe" {
        "current-user".to_owned()
    } else if value.is_empty() && std::env::var("PROFILE").as_deref() != Ok("release") {
        String::new()
    } else {
        let path = std::path::Path::new(&value);
        assert!(
            path.is_absolute()
                && path.file_name().is_some_and(|name| name == "Agent HUD.exe")
                && !path.components().any(|part| {
                    part.as_os_str().eq_ignore_ascii_case(std::ffi::OsStr::new("target"))
                        || part == std::path::Component::ParentDir
                }),
            "Set AGENT_HUD_INSTALL_EXE to a fixed absolute Agent HUD.exe path outside target, or use pnpm run build:windows with .env.install.local."
        );
        format!("{:x}", Sha256::digest(value.replace('/', "\\").as_bytes()))
    };
    println!("cargo:rustc-env=AGENT_HUD_WINDOWS_OWNER={owner}");
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_owner();
    }
    tauri_build::build()
}
