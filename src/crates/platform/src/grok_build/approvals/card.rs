//! Display only native tool calls that Cursor lets the user decide.
use serde_json::{json, Value};

fn protected(details: &Value) -> bool {
    ["teamControl", "blockReason", "computerUseApp", "hookSource"]
        .iter()
        .any(|key| !details[key].is_null())
        || details["reasons"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|reason| {
                let kind = reason["kind"].as_str().unwrap_or_default();
                !matches!(
                    kind.strip_prefix("AGENT_HOST_APPROVAL_REASON_KIND_")
                        .unwrap_or(kind),
                    "AUTO_REVIEW" | "SHELL_ALLOWLIST_EMPTY" | "NOT_IN_ALLOWLIST" | "MCP_TOOL"
                )
            })
}

pub(super) fn view(session: &str, cwd: &Value, ask: &Value, now: i64) -> Option<Value> {
    let op = &ask["execApproval"]["operation"];
    let (tool, field, subject) = match op["type"]
        .as_str()?
        .strip_prefix("AGENT_HOST_APPROVAL_OPERATION_TYPE_")?
    {
        "SHELL" => ("Shell", "shell", "command"),
        "READ" => ("Read", "read", "path"),
        "WRITE" => ("Write", "write", "path"),
        "DELETE" => ("Delete", "delete", "path"),
        "MCP" => ("MCP", "mcp", "toolName"),
        _ => return None,
    };
    let details = &op[field];
    if protected(details) {
        return None;
    }
    let subject = details[subject].as_str().filter(|s| !s.trim().is_empty())?;
    let detail = match field {
        "mcp" => format!(
            "{} / {subject}",
            details["providerIdentifier"].as_str().unwrap_or_default()
        ),
        "write" => format!(
            "{subject}\n{}",
            details["diffString"].as_str().unwrap_or_default()
        ),
        _ => subject.to_owned(),
    };
    let detail = detail.chars().take(4000).collect::<String>();
    let cwd = details.get("workingDirectory").unwrap_or(cwd);
    Some(json!({
        "source":"cursor","client":"cursor","vendor":"Cursor","sessionId":session,
        "title":tool,"summary":tool,"toolName":tool,"kind":"permission",
        "input":detail,"detail":detail,"cwd":cwd,"createdAt":agent_hud_agents::iso(now),
        "allowsAlways":false,"questions":[],"answersQuestion":false,"answersPlan":false,
        "plan":null,"suggestions":[]
    }))
}
