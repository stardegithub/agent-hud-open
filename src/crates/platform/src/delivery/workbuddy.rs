//! WorkBuddy Desktop publishes a stateless local task MCP for its current login.
use super::{valid_uuid, Failure, Provider, Result, StartReceipt, StartRequest};
use agent_hud_agents::brand::Means;
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::{
    fs,
    net::TcpStream,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

struct Desktop {
    port: u16,
    authorization: String,
}

fn desktop(home: &Path) -> Option<Desktop> {
    if !cfg!(windows) {
        return None;
    }
    let file = home.join(".workbuddy/wb-env/host-http-mcp.json");
    let config: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    let server = &config["mcpServers"]["local_threads_management"];
    let port = server["url"]
        .as_str()?
        .strip_prefix("http://127.0.0.1:")?
        .strip_suffix("/mcp")?
        .parse::<u16>()
        .ok()?;
    let authorization = server["headers"]["Authorization"].as_str()?;
    (port != 0 && !authorization.is_empty()).then(|| Desktop {
        port,
        authorization: authorization.into(),
    })
}

pub(super) fn available(home: &Path) -> bool {
    // A snapshot can contain hundreds of tasks. Cache only readiness, never the login.
    static LAST: Mutex<Option<(PathBuf, Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((path, at, ready)) = last.as_ref() {
        if path == home && at.elapsed() < Duration::from_secs(2) {
            return *ready;
        }
    }
    let ready = desktop(home).is_some_and(|server| {
        let address = ([127, 0, 0, 1], server.port).into();
        TcpStream::connect_timeout(&address, Duration::from_millis(100)).is_ok()
    });
    *last = Some((home.to_owned(), Instant::now(), ready));
    ready
}

/// Only a main, idle WorkBuddy desktop task may bypass the stop hook.
pub fn idle_thread(session: &Value) -> Option<&str> {
    if session["source"] != "workbuddy"
        || session["state"] != "idle"
        || !session["parentId"].is_null()
    {
        return None;
    }
    let id = session["id"].as_str()?.strip_prefix("workbuddy:")?;
    (valid_uuid(id) && available(&crate::os::home_dir().ok()?)).then_some(id)
}

fn unavailable() -> Failure {
    Failure::Unavailable("WorkBuddy Desktop local tasks unavailable".into())
}

impl Desktop {
    fn call(&self, name: &str, arguments: Value) -> Result<Value> {
        // A lost acknowledgement must not cause a second task or a hook retry.
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| unavailable())?;
        let response = client
            .post(format!("http://127.0.0.1:{}/mcp", self.port))
            .header("Authorization", &self.authorization)
            .header("Accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name, "arguments": arguments}
            }))
            .send()
            .map_err(|error| {
                if error.is_connect() || name == "read" {
                    unavailable()
                } else {
                    Failure::AcceptanceUncertain
                }
            })?;
        if response.status().is_client_error() {
            return Err(unavailable());
        }
        let body: Value = response.json().map_err(|_| Failure::AcceptanceUncertain)?;
        if body["id"] != 1 {
            return Err(Failure::AcceptanceUncertain);
        }
        let result = &body["result"];
        if !body["error"].is_null() || result["isError"] == true {
            return Err(Failure::Rejected(format!("WorkBuddy rejected {name}")));
        }
        let task = &result["structuredContent"];
        if !task["threadId"].as_str().is_some_and(valid_uuid) {
            return Err(Failure::AcceptanceUncertain);
        }
        Ok(task.clone())
    }
}

pub(super) fn start(home: &Path, folder: &Path, request: &StartRequest) -> Result<StartReceipt> {
    let title: String = request
        .title
        .as_deref()
        .unwrap_or(&request.text)
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(64)
        .collect();
    let task = desktop(home).ok_or_else(unavailable)?.call(
        "create",
        json!({"prompt": request.text, "title": title, "cwd": folder}),
    )?;
    if task["admissionOutcome"] != "started" || !task["turnId"].is_string() {
        return Err(Failure::AcceptanceUncertain);
    }
    let id = task["threadId"]
        .as_str()
        .ok_or(Failure::AcceptanceUncertain)?;
    let mut receipt = StartReceipt::blank(Provider::WorkBuddy, request.request_id.clone());
    receipt.channel = Some(Means::Queue);
    receipt.state = "started".into();
    receipt.session_id = Some(format!("workbuddy:{id}"));
    Ok(receipt)
}

pub(super) fn send(id: &str, text: &str) -> Result<String> {
    if !valid_uuid(id) {
        return Err(Failure::InvalidInput("WorkBuddy thread".into()));
    }
    let home = crate::os::home_dir().map_err(|_| unavailable())?;
    let desktop = desktop(&home).ok_or_else(unavailable)?;
    // send_message would steer a running turn. Recheck under the session gate.
    let task = desktop.call("read", json!({"thread_id": id, "limit": 1}))?;
    if task["threadId"] != id || task["latestTurn"]["status"] != "completed" {
        return Err(Failure::Rejected("WorkBuddy task is not idle".into()));
    }
    let task = desktop.call("send_message", json!({"thread_id": id, "prompt": text}))?;
    if task["threadId"] != id || task["admissionOutcome"] != "started" {
        return Err(Failure::AcceptanceUncertain);
    }
    task["turnId"]
        .as_str()
        .map(str::to_owned)
        .ok_or(Failure::AcceptanceUncertain)
}
