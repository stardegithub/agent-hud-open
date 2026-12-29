#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;

#[cfg(windows)]
fn installed_executable() -> Option<PathBuf> {
    use sha2::{Digest, Sha256};
    let owner = env!("AGENT_HUD_WINDOWS_OWNER");
    let exe = std::env::current_exe().ok()?;
    let matches = if owner == "current-user" {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
        exe == local.join(r"Agent HUD\Agent HUD.exe")
    } else {
        format!("{:x}", Sha256::digest(exe.to_str()?.as_bytes())) == owner
    };
    matches.then_some(exe)
}

#[cfg(not(windows))]
fn installed_executable() -> Option<PathBuf> {
    let fixed = PathBuf::from(option_env!("AGENT_HUD_INSTALL_EXE")?);
    (std::env::current_exe().ok()? == fixed).then_some(fixed)
}

fn main() {
    let canonical_executable = installed_executable().filter(|path| {
        path.is_absolute() && !path.components().any(|part| part.as_os_str() == "target")
    });
    let options = agent_hud_host::HostOptions {
        canonical_executable,
    };
    agent_hud_host::run_with_options(tauri::generate_context!(), None, options);
}
