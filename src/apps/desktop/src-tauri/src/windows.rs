use std::path::PathBuf;

pub(super) fn installed_executable() -> Option<PathBuf> {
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
