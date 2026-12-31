//! The local desktop owns these sessions. Only its current, unarchived roots receive messages.
mod approvals;
mod legacy;
mod pipe;
mod profile;
pub use profile::daemon_dir;
mod start;
use crate::delivery::{Failure, Result, SendRequest};
use agent_hud_agents::HookEvent;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
pub(crate) use start::{available, models, start};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

fn root() -> Option<PathBuf> {
    daemon_dir(&crate::os::home_dir().ok()?)
}

fn bare(session: &str) -> Option<&str> {
    let id = session.strip_prefix("cursor:")?;
    (uuid::Uuid::parse_str(id).ok()?.to_string() == id).then_some(id)
}

fn listed(row: &Value) -> bool {
    row["parent"].is_null()
        && row["isArchived"] != true
        && row["archived"] != true
        && matches!(
            row["status"].as_str(),
            Some(
                "AGENT_HOST_SESSION_STATUS_IDLE"
                    | "AGENT_HOST_SESSION_STATUS_RUNNING"
                    | "AGENT_HOST_SESSION_STATUS_AWAITING_INPUT"
            )
        )
}

fn observation(row: &Value, now: i64) -> Option<HookEvent> {
    if !listed(row) {
        return None;
    }
    let id = format!("cursor:{}", row["sessionId"].as_str()?);
    bare(&id)?;
    let updated = DateTime::parse_from_rfc3339(row["updatedAt"].as_str()?)
        .ok()?
        .timestamp_millis();
    let state = match row["status"].as_str()? {
        "AGENT_HOST_SESSION_STATUS_RUNNING" => "running",
        "AGENT_HOST_SESSION_STATUS_AWAITING_INPUT" => "waiting",
        _ => "completed",
    };
    let model = row["requestedModel"]["modelId"]
        .as_str()
        .or(row["modelId"].as_str());
    let folder = row["workspace"]["workspacePaths"]
        .get(0)
        .and_then(Value::as_str)
        .or(row["workspace"]["displayPath"].as_str());
    let outcome = row["lastTurnOutcome"]
        .as_str()
        .and_then(|s| s.strip_prefix("AGENT_HOST_TURN_OUTCOME_"))
        .map(str::to_ascii_lowercase);
    Some(HookEvent {
        source: "cursor".into(),
        session_id: id,
        at_ms: if state == "completed" { updated } else { now },
        kind: "session-observation".into(),
        data: json!({"grokBuild":true,"state":state,"workspace":folder,"model":model,
            "title":row["title"],"turnId":row["runningTurnId"],"outcome":outcome,
            "updatedAtMs":updated}),
    })
}

type Sessions = BTreeMap<String, HookEvent>;

async fn list(root: &Path) -> Result<Sessions> {
    let mut client = pipe::Client::connect(root).await?;
    let now = Utc::now().timestamp_millis();
    let mut request = json!({"allWorkspaces":true,"includeChildren":false,"limit":100});
    let mut sessions = Sessions::new();
    // Page by the pair the desktop uses when several sessions have the same time.
    loop {
        let result = client.call("ListSessions", request.clone()).await?;
        let Some(rows) = result["sessions"].as_array() else {
            break;
        };
        for event in rows.iter().filter_map(|row| observation(row, now)) {
            sessions.insert(event.session_id.clone(), event);
        }
        let Some(last) = rows.last() else { break };
        if rows.len() < 100 || request["updatedBeforeSessionId"] == last["sessionId"] {
            break;
        }
        let Some(updated) = last["updatedAt"]
            .as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        else {
            break;
        };
        if now - updated.timestamp_millis() > 30 * 86_400_000 {
            break;
        }
        request["updatedBeforeMs"] = json!(updated.timestamp_millis().to_string());
        request["updatedBeforeSessionId"] = last["sessionId"].clone();
    }
    Ok(sessions)
}

/// Poll off the collector thread. A failed read never starts or restarts the desktop.
#[derive(Default)]
pub struct Monitor {
    last: Option<Instant>,
    reading: Option<Receiver<Result<Sessions>>>,
    known: Sessions,
    approvals: approvals::Watches,
    failures: u8,
}

impl Monitor {
    pub fn sync_approvals(&mut self, requests: Option<agent_hud_core::requests::Requests>) {
        self.approvals.sync(&self.known, requests);
    }

    pub fn poll(&mut self) -> Vec<HookEvent> {
        let mut updates = Vec::new();
        if let Some(rx) = &self.reading {
            let result = rx.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return updates;
            }
            self.reading = None;
            if let Ok(Ok(rows)) = result {
                self.failures = 0;
                updates = self.changes(rows);
            } else {
                self.failures = self.failures.saturating_add(1);
                if self.failures >= 2 {
                    updates = self.changes(Sessions::new());
                }
            }
        }
        let interval = if self.failures > 1 { 8 } else { 1 };
        if self
            .last
            .is_none_or(|at| at.elapsed() >= Duration::from_secs(interval))
        {
            self.last = Some(Instant::now());
            if let Some(dir) = root().filter(|dir| dir.join("daemon.json").is_file()) {
                let (tx, rx) = mpsc::channel();
                self.reading = Some(rx);
                std::thread::spawn(move || {
                    let _ = tx.send(pipe::run(list(&dir)));
                });
            } else {
                self.failures = 2;
                updates.extend(self.changes(Sessions::new()));
            }
        }
        updates
    }

    fn changes(&mut self, mut rows: Sessions) -> Vec<HookEvent> {
        let mut updates = Vec::new();
        for (id, event) in &mut rows {
            if let Some(old) = self.known.get(id) {
                if old.data == event.data && event.at_ms - old.at_ms < 30_000 {
                    event.at_ms = old.at_ms;
                    continue;
                }
            }
            updates.push(event.clone());
        }
        for (id, old) in &self.known {
            if !rows.contains_key(id) {
                let mut removed = old.clone();
                removed.kind = "session-forget".into();
                removed.at_ms = Utc::now().timestamp_millis();
                updates.push(removed);
            }
        }
        self.known = rows;
        updates
    }
}

pub(crate) fn send(request: &SendRequest, thread: &str) -> Result<String> {
    let missing = || Failure::Unavailable("Grok Build session is no longer available".into());
    let id = bare(&request.session_id)
        .filter(|id| *id == thread)
        .ok_or_else(missing)?;
    let dir = root().ok_or_else(missing)?;
    if !request.images.is_empty() || request.model.is_some() {
        return Err(Failure::Unsupported(
            "Grok Build uses the session model and accepts text only".into(),
        ));
    }
    pipe::blocking(send_text(&dir, id, &request.text))
}

async fn send_text(dir: &Path, id: &str, text: &str) -> Result<String> {
    let mut client = pipe::Client::connect(dir).await?;
    let query = json!({"sessionId":id,"allWorkspaces":true,"includeChildren":false,"limit":1});
    let result = client.call("ListSessions", query.clone()).await?;
    let row = result["sessions"]
        .get(0)
        .filter(|row| row["sessionId"] == id && listed(row))
        .ok_or_else(|| Failure::Unavailable("Grok Build session is no longer available".into()))?;
    let mut message =
        json!({"sessionId":id,"messageId":uuid::Uuid::new_v4().to_string(),"text":text});
    if row["requestedModel"].is_object() {
        message["requestedModel"] = row["requestedModel"].clone();
    } else if row["modelId"].is_string() {
        message["modelId"] = row["modelId"].clone();
    }
    // The host selects the active desktop when it queues an idle root's first owned turn.
    let desktop = if legacy::needs_repair(dir, id, row) {
        let desktop = start::desktop_id()?;
        message["clientInstanceId"] = json!(desktop);
        Some(desktop)
    } else {
        None
    };
    let accepted = client.call("SendMessage", message).await?;
    let turn = accepted["turnId"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Failure::AcceptanceUncertain)?;
    if let Some(desktop) = desktop {
        // Never change another turn's permissions or retry an already accepted message.
        let current = client.call("ListSessions", query).await;
        let ours = current.as_ref().is_ok_and(|result| {
            let active = &result["sessions"][0];
            active["sessionId"] == id && active["runningTurnId"] == turn
        });
        if !ours || !start::push_permissions(&mut client, id, &desktop).await {
            eprintln!("Cursor accepted the turn but did not confirm legacy session permissions");
        }
    }
    Ok(turn.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_only_and_no_malformed_ids() {
        let mut row = json!({
            "sessionId":"00000000-0000-4000-8000-000000000001",
            "updatedAt":"2026-10-01T00:00:00Z","status":"AGENT_HOST_SESSION_STATUS_IDLE"
        });
        assert!(observation(&row, 1).is_some());
        row["parent"] = json!({"parentSessionId":"another"});
        assert!(observation(&row, 1).is_none());
        row["parent"] = Value::Null;
        row["isArchived"] = json!(true);
        assert!(observation(&row, 1).is_none());
        row["isArchived"] = json!(false);
        row["sessionId"] = json!("../other");
        assert!(observation(&row, 1).is_none());
    }

    #[test]
    fn monitor_reports_changes_and_forgets_closed_sessions() {
        let mut monitor = Monitor::default();
        let mut row = json!({
            "sessionId":"00000000-0000-4000-8000-000000000002",
            "updatedAt":"2026-10-01T00:00:00Z","status":"AGENT_HOST_SESSION_STATUS_RUNNING",
            "runningTurnId":"turn", "requestedModel":{"modelId":"local-model"}
        });
        let sample = |row: &Value, now| {
            let event = observation(row, now).unwrap();
            Sessions::from([(event.session_id.clone(), event)])
        };
        let start = monitor.changes(sample(&row, 1));
        assert_eq!(start[0].data["state"], "running");
        assert_eq!(start[0].data["turnId"], "turn");
        assert_eq!(start[0].data["model"], "local-model");
        assert!(monitor.changes(sample(&row, 2)).is_empty());
        row["status"] = json!("AGENT_HOST_SESSION_STATUS_AWAITING_INPUT");
        assert_eq!(monitor.changes(sample(&row, 3))[0].data["state"], "waiting");
        row["status"] = json!("AGENT_HOST_SESSION_STATUS_IDLE");
        assert_eq!(
            monitor.changes(sample(&row, 4))[0].data["state"],
            "completed"
        );
        assert_eq!(monitor.changes(Sessions::new())[0].kind, "session-forget");
        assert!(monitor.changes(Sessions::new()).is_empty());
    }
}
