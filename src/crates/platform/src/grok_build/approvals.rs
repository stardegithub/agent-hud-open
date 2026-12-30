//! One interaction stream per active local desktop conversation.
mod card;

use super::{bare, pipe, Sessions};
use crate::delivery::{Failure, Result};
use agent_hud_core::requests::{Requests, Ticket};
use bytes::BytesMut;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path, sync::mpsc::TryRecvError, time::Duration};
use tokio::{sync::oneshot, time};

#[derive(Default)]
pub(super) struct Watches(BTreeMap<String, oneshot::Sender<()>>);

impl Watches {
    pub(super) fn sync(&mut self, sessions: &Sessions, requests: Option<Requests>) {
        let Some(requests) = requests else {
            self.0.clear();
            return;
        };
        let active = |id: &str| {
            sessions.get(id).is_some_and(|row| {
                matches!(row.data["state"].as_str(), Some("running" | "waiting"))
            })
        };
        self.0.retain(|id, stop| !stop.is_closed() && active(id));
        for (id, row) in sessions {
            if !active(id) || self.0.contains_key(id) {
                continue;
            }
            let Some(root) = super::root() else { break };
            let mut watch = Watch {
                requests: requests.clone(),
                session: id.clone(),
                cwd: row.data["workspace"].clone(),
                pending: BTreeMap::new(),
            };
            let (stop, dropped) = oneshot::channel();
            let worker = std::thread::Builder::new()
                .name("cursor-approvals".into())
                .spawn(move || {
                    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                    else {
                        return;
                    };
                    runtime.block_on(async {
                        tokio::select! {
                            biased;
                            _ = dropped => {}
                            _ = watch.run(&root) => {}
                        }
                    });
                });
            if worker.is_ok() {
                self.0.insert(id.clone(), stop);
            }
        }
    }
}

struct Watch {
    requests: Requests,
    session: String,
    cwd: Value,
    // Keep answered IDs until Cursor withdraws them, including across reconnects.
    pending: BTreeMap<String, Option<Ticket>>,
}

impl Watch {
    fn update(&mut self, event: &Value) {
        let Some(state) = event.get("snapshot").or_else(|| event.get("state")) else {
            return;
        };
        let rows = state["interactions"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        let now = crate::hooks::now_ms();
        let mut current = BTreeMap::new();
        for ask in rows {
            let Some(id) = ask["interactionId"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(view) = card::view(&self.session, &self.cwd, ask, now) else {
                continue;
            };
            let ticket = self.pending.remove(id).unwrap_or_else(|| {
                self.requests
                    .register_native_held(format!("{}:{id}", self.session), view, now)
            });
            current.insert(id.to_owned(), ticket);
        }
        self.clear();
        self.pending = current;
    }

    fn clear(&mut self) {
        for id in self.pending.keys() {
            self.requests
                .settle_native(&format!("{}:{id}", self.session));
        }
        self.pending.clear();
    }

    fn decisions(&mut self) -> Vec<(String, Value)> {
        self.pending
            .iter_mut()
            .filter_map(|(id, slot)| {
                let result = slot.as_ref()?.response.try_recv();
                if matches!(result, Err(TryRecvError::Empty)) {
                    return None;
                }
                *slot = None;
                let decision = result.ok()??;
                let approved = match decision["kind"].as_str()? {
                    "allow" => true,
                    "deny" => false,
                    _ => return None,
                };
                let mut answer = json!({"approved":approved});
                if !approved && decision["message"].is_string() {
                    answer["reason"] = decision["message"].clone();
                }
                Some((id.clone(), answer))
            })
            .collect()
    }

    async fn run(&mut self, root: &Path) {
        let Some(session) = bare(&self.session).map(str::to_owned) else {
            return;
        };
        loop {
            let _ = self.observe(root, &session).await;
            time::sleep(Duration::from_secs(2)).await;
        }
    }

    async fn observe(&mut self, root: &Path, session: &str) -> Result<()> {
        let mut client = pipe::Client::connect(root).await?;
        let mut body = client.watch(session).await?;
        let mut frames = BytesMut::new();
        let mut initialized = false;
        loop {
            tokio::select! {
                biased;
                chunk = pipe::next_chunk(&mut body) => {
                    let Some(chunk) = chunk? else {return Ok(())};
                    frames.extend_from_slice(&chunk);
                    while let Some(event) = frame(&mut frames)? {
                        self.update(&event);
                        initialized = true;
                    }
                }
                _ = time::sleep(Duration::from_millis(75)), if initialized && self.pending.values().any(Option::is_some) => {
                    self.requests.expire(crate::hooks::now_ms());
                    for (id, answer) in self.decisions() {
                        let reply = json!({"sessionId":session,"interactionId":id,"execApproval":answer});
                        let result = time::timeout(Duration::from_secs(4), client.call("RespondToInteraction", reply)).await;
                        let (state, reason) = delivery(result.unwrap_or(Err(Failure::AcceptanceUncertain)));
                        self.requests.note_native_delivery(&format!("{}:{id}", self.session), "cursor", &self.session, state, reason, crate::hooks::now_ms());
                    }
                }
            }
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.clear();
    }
}

fn delivery(response: Result<Value>) -> (&'static str, Option<String>) {
    match response {
        Ok(value)
            if value["status"] == "AGENT_HOST_INTERACTION_RESPONSE_STATUS_ACCEPTED"
                || value["status"] == 1 =>
        {
            ("confirmed", None)
        }
        Ok(_) | Err(Failure::Rejected(_)) => (
            "failed",
            Some("Cursor no longer accepts this answer".into()),
        ),
        _ => (
            "uncertain",
            Some("Cursor did not confirm this answer".into()),
        ),
    }
}

/// Connect envelopes may span HTTP/2 data frames or share one.
fn frame(data: &mut BytesMut) -> Result<Option<Value>> {
    if data.len() < 5 {
        return Ok(None);
    }
    let size = u32::from_be_bytes([data[1], data[2], data[3], data[4]]) as usize;
    if data[0] != 0 || size > pipe::MAX_BYTES {
        return Err(Failure::AcceptanceUncertain);
    }
    if data.len() < 5 + size {
        return Ok(None);
    }
    let message = data.split_to(5 + size);
    serde_json::from_slice(&message[5..])
        .map(Some)
        .map_err(|_| Failure::AcceptanceUncertain)
}

#[cfg(test)]
mod tests;
