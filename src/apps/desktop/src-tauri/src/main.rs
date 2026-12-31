#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "unix.rs")]
mod owner;

fn main() {
    let canonical_executable = owner::installed_executable().filter(|path| {
        path.is_absolute() && !path.components().any(|part| part.as_os_str() == "target")
    });
    let options = agent_hud_host::HostOptions {
        canonical_executable,
    };
    agent_hud_host::run_with_options(tauri::generate_context!(), None, options);
}
