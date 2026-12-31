//! Workspace isolation and MCP capabilities of the native Cursor desktop bridge.
use super::*;

/// The relay supplies the caller. A named workspace is an explicit cross-project query.
pub fn grok_project(snapshot: &Value, caller: Option<&Caller>, arguments: &Value) -> Value {
    if let Some(folder) = arguments.get("grokProject") {
        return folder.clone();
    }
    caller
        .and_then(|c| find_in(snapshot, &c.client, &c.session_id))
        .and_then(|row| row["cwd"].as_str())
        .filter(|cwd| !cwd.is_empty())
        .map_or(Value::Null, |cwd| json!(cwd))
}

pub(super) fn extend_tools(tools: &mut [Value]) {
    if agent_hud_platform::brand::lists_models("cursor") != Some(true) {
        return;
    }
    for tool in tools {
        let note = match tool["name"].as_str() {
            Some("start_session") => "Cursor (client cursor) starts a local Grok Build session. Omit permission to follow HUD approval settings. Collect requested replies with get_message.",
            Some("list_models") => "Cursor lists models from the running Grok Build desktop. Select a model at session creation only.",
            Some("send_message") => "Live Grok Build sessions accept queued messages while idle. Collect requested replies with get_message.",
            _ => continue,
        };
        if let Some(clients) = tool
            .pointer_mut("/inputSchema/properties/client/enum")
            .and_then(Value::as_array_mut)
        {
            let at = clients
                .iter()
                .position(|id| id == "kimi")
                .unwrap_or(clients.len());
            clients.insert(at, json!("cursor"));
        }
        if tool["name"] == "list_models" {
            tool["inputSchema"]["properties"]["client"]["description"] =
                json!("One client, or all supported clients when omitted.");
        }
        if let Some(description) = tool["description"].as_str() {
            tool["description"] = json!(format!("{description} {note}"));
        }
    }
}
