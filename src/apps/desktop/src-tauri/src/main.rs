#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut options = agent_hud_host::HostOptions::default();
    // 只有部署到构建时指定位置的副本可以管理客户端组件。
    if let Some(path) = option_env!("AGENT_HUD_INSTALL_EXE") {
        let fixed = std::path::Path::new(path);
        if fixed.is_absolute()
            && !fixed.components().any(|part| part.as_os_str() == "target")
            && std::env::current_exe().ok().as_deref() == Some(fixed)
        {
            options.canonical_executable = Some(fixed.to_owned());
        }
    }
    agent_hud_host::run_with_options(tauri::generate_context!(), None, options);
}
