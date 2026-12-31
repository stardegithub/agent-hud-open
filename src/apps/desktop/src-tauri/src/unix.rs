use std::path::PathBuf;

pub(super) fn installed_executable() -> Option<PathBuf> {
    let fixed = PathBuf::from(option_env!("AGENT_HUD_INSTALL_EXE")?);
    (std::env::current_exe().ok()? == fixed).then_some(fixed)
}
