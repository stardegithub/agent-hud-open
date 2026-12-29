//! Connect JSON over the local HTTP/2 pipe of the running Grok Build desktop.
use crate::delivery::{Failure, Result};
use bytes::Bytes;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, future::Future, os::windows::io::AsRawHandle, path::Path, time::Duration};
use tokio::net::windows::named_pipe::ClientOptions;
use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;

fn unavailable() -> Failure {
    Failure::Unavailable("Grok Build desktop is not connected".into())
}

fn endpoint(root: &Path, user: &str) -> String {
    let user: String = user
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || "._-".contains(ch) {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let hash = format!(
        "{:x}",
        Sha256::digest(root.to_string_lossy().replace('/', "\\").to_lowercase())
    );
    format!(r"\\.\pipe\grok-build-desktop-{user}-{}", &hash[..12])
}

pub(super) fn available(root: &Path) -> bool {
    let Ok(user) = std::env::var("USERNAME") else {
        return false;
    };
    if !root.join("daemon.json").is_file() {
        return false;
    }
    let name: Vec<u16> = endpoint(root, &user)
        .encode_utf16()
        .chain(Some(0))
        .collect();
    // SAFETY: name is a NUL-terminated UTF-16 pipe path. This probe never starts a server.
    unsafe { windows_sys::Win32::System::Pipes::WaitNamedPipeW(name.as_ptr(), 1) != 0 }
}

/// The caller may already be inside a Tokio runtime.
pub(super) fn blocking<T: Send>(work: impl Future<Output = Result<T>> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        scope
            .spawn(|| run(work))
            .join()
            .unwrap_or(Err(Failure::AcceptanceUncertain))
    })
}

pub(super) struct Client(h2::client::SendRequest<Bytes>);

impl Client {
    pub(super) async fn connect(root: &Path) -> Result<Self> {
        let info = fs::read(root.join("daemon.json")).map_err(|_| unavailable())?;
        let pid = serde_json::from_slice::<Value>(&info)
            .ok()
            .and_then(|v| v["pid"].as_u64())
            .filter(|pid| *pid > 0)
            .ok_or_else(unavailable)?;
        let user = std::env::var("USERNAME").map_err(|_| unavailable())?;
        let pipe = ClientOptions::new()
            .open(endpoint(root, &user))
            .map_err(|_| unavailable())?;
        let mut server_pid = 0;
        // SAFETY: the pipe owns its handle throughout the call, and the output is writable.
        let verified =
            unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut server_pid) };
        if verified == 0 || u64::from(server_pid) != pid {
            return Err(unavailable());
        }
        let (sender, connection) = h2::client::handshake(pipe)
            .await
            .map_err(|_| unavailable())?;
        tokio::spawn(connection);
        Ok(Self(sender))
    }

    pub(super) async fn call(&mut self, method: &str, data: Value) -> Result<Value> {
        let request = http::Request::post(format!(
            "http://localhost/agent.v1.AgentHostService/{method}"
        ))
        .header("content-type", "application/json")
        .header("connect-protocol-version", "1")
        .body(())
        .map_err(|_| unavailable())?;
        std::future::poll_fn(|cx| self.0.poll_ready(cx))
            .await
            .map_err(|_| unavailable())?;
        let (response, mut stream) = self
            .0
            .send_request(request, false)
            .map_err(|_| unavailable())?;
        stream
            .send_data(Bytes::from(data.to_string()), true)
            .map_err(|_| unavailable())?;
        // Once a body has gone out, a lost response cannot justify resubmission.
        let response = response.await.map_err(|_| Failure::AcceptanceUncertain)?;
        let status = response.status();
        let mut body = response.into_body();
        let mut bytes = Vec::new();
        while let Some(next) = body.data().await {
            let part = next.map_err(|_| Failure::AcceptanceUncertain)?;
            if bytes.len() + part.len() > 4 * 1024 * 1024 {
                return Err(Failure::AcceptanceUncertain);
            }
            bytes.extend_from_slice(&part);
            body.flow_control()
                .release_capacity(part.len())
                .map_err(|_| Failure::AcceptanceUncertain)?;
        }
        if !status.is_success() {
            return Err(Failure::Rejected(format!("Grok Build {method}: {status}")));
        }
        serde_json::from_slice(&bytes).map_err(|_| Failure::AcceptanceUncertain)
    }
}

pub(super) fn run<T>(work: impl Future<Output = Result<T>>) -> Result<T> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| unavailable())?;
    runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(4), work)
            .await
            .map_err(|_| Failure::AcceptanceUncertain)?
    })
}

#[test]
fn desktop_pipe_uses_the_normalized_profile_path() {
    let root = std::env::temp_dir().join("Test Profile").join("Daemon");
    let lower = root.to_string_lossy().to_lowercase();
    let mixed = lower.replace('\\', "/");
    let name = endpoint(&root, "User A");
    assert!(name == endpoint(Path::new(&mixed), "User A"));
    assert!(name == endpoint(Path::new(&lower), "User_A"));
    assert!(name.starts_with(r"\\.\pipe\grok-build-desktop-User_A-"));
}
