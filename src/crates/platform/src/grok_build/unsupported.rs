use crate::delivery::{models::Models, StartReceipt, StartRequest};
use crate::delivery::{Failure, Result, SendRequest};
use agent_hud_agents::HookEvent;
use std::path::{Path, PathBuf};

pub fn daemon_dir(_: &Path) -> Option<PathBuf> {
    None
}

pub(crate) fn available(_: &Path) -> bool {
    false
}

pub(crate) fn models(_: &Path) -> Result<Models> {
    Err(Failure::Unsupported(
        "Grok Build desktop is unavailable".into(),
    ))
}

pub(crate) fn start(_: &Path, _: &Path, _: &StartRequest) -> Result<StartReceipt> {
    Err(Failure::Unsupported(
        "Grok Build desktop is unavailable".into(),
    ))
}

#[derive(Default)]
pub struct Monitor;

impl Monitor {
    pub fn sync_approvals(&mut self, _: Option<agent_hud_core::requests::Requests>) {}

    pub fn poll(&mut self) -> Vec<HookEvent> {
        Vec::new()
    }
}

pub(crate) fn send(_: &SendRequest, _: &str) -> Result<String> {
    Err(Failure::Unsupported(
        "Grok Build desktop is unavailable".into(),
    ))
}
