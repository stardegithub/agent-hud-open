//! Only an idle, ownerless HUD launch with the host's pre-initialization denials qualifies.
use agent_hud_agents::sqlite::ReadOnlyDatabase;
use serde_json::Value;
use std::path::Path;

pub(super) fn needs_repair(dir: &Path, id: &str, row: &Value) -> bool {
    if agent_hud_core::starters::of("cursor", &format!("cursor:{id}")).is_none()
        || row["status"] != "AGENT_HOST_SESSION_STATUS_IDLE"
        || !row["runningTurnId"].is_null()
        || row
            .get("queuedTurnIds")
            .is_some_and(|ids| ids.as_array().is_none_or(|a| !a.is_empty()))
        || !row["cloud"].is_null()
        || !row["sideChat"].is_null()
        || row["marks"]["isArchived"] == true
    {
        return false;
    }
    let roots = &row["workspace"]["workspacePaths"];
    roots.as_array().is_some_and(|paths| paths.len() == 1)
        && owner_missing(dir, id, roots)
        && last_turn_blocked(dir, id) == Some(true)
}

fn owner_missing(dir: &Path, id: &str, roots: &Value) -> bool {
    let Ok(db) = ReadOnlyDatabase::open(&dir.join("data.sqlite")) else {
        return false;
    };
    let Ok(raw) = db.connection.query_row(
        "SELECT value FROM ItemTable WHERE key = 'agentHostDaemon:execConfig:' || ?1",
        [id],
        |row| row.get::<_, String>(0),
    ) else {
        return false;
    };
    serde_json::from_str::<Value>(&raw).is_ok_and(|config| {
        config.get("owningClientInstanceId").is_none()
            && config.get("parent").is_none()
            && config["interactionPolicy"] == super::start::HUD_INTERACTION_POLICY
            && config["workspacePaths"] == *roots
    })
}

// Only inspect referenced prompts, newest first. Never combine errors across user turns.
fn last_turn_blocked(dir: &Path, id: &str) -> Option<bool> {
    let path = dir.join("sessions").join(id).join("session.sqlite");
    let db = ReadOnlyDatabase::open(&path).ok()?;
    let mut query = db
        .connection
        .prepare(
            "SELECT CASE WHEN length(b.value) <= 1048576 THEN b.value END
             FROM cursorDiskKV p LEFT JOIN cursorDiskKV b
               ON b.key = 'agentKv:blob:' || lower(hex(p.value)) AND length(p.value) = 32
             WHERE p.key GLOB 'agentHost:prompt:*' ORDER BY p.key DESC LIMIT 64",
        )
        .ok()?;
    let mut rows = query.query([]).ok()?;
    let mut shell = false;
    let mut mcp = false;
    while let Some(row) = rows.next().ok()? {
        let item: Value = serde_json::from_slice(row.get_ref(0).ok()?.as_blob().ok()?).ok()?;
        match item["role"].as_str()? {
            "user" => return Some(shell && mcp),
            "tool" => {}
            _ => continue,
        }
        let denied = &item["providerOptions"]["cursor"]["highLevelToolCallResult"]["output"]
            ["permissionDenied"];
        let error = denied["error"].as_str().unwrap_or_default();
        match item["content"][0]["toolName"].as_str()? {
            "Shell"
                if denied["isReadonly"] == true
                    && error == "Command blocked by permissions configuration" =>
            {
                shell = true
            }
            // A configured read-only policy marks the MCP refusal as read-only too.
            "CallDynamicTool"
                if denied.get("isReadonly").is_none()
                    && error.starts_with("MCP tool execution blocked: ")
                    && error.ends_with(" - Blocked by permissions configuration") =>
            {
                mcp = true
            }
            "Shell" | "CallDynamicTool" => return Some(false),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;
    use serde_json::json;

    #[test]
    fn only_missing_owner_in_the_same_workspace_qualifies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let db = Connection::open(path.join("data.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE ItemTable(key TEXT PRIMARY KEY, value TEXT)",
            [],
        )
        .unwrap();
        let roots = json!([path.join("project")]);
        let mut config = json!({"workspacePaths":roots, "interactionPolicy":3});
        let save = |value: &Value| {
            db.execute(
                "INSERT OR REPLACE INTO ItemTable VALUES ('agentHostDaemon:execConfig:s',?1)",
                [value.to_string()],
            )
            .unwrap();
        };
        assert!(!owner_missing(path, "s", &roots));
        save(&config);
        assert!(owner_missing(path, "s", &roots));
        assert!(!owner_missing(path, "s", &json!([path.join("other")])));
        config["owningClientInstanceId"] = json!("desktop");
        save(&config);
        assert!(!owner_missing(path, "s", &roots));
    }

    #[test]
    fn only_the_latest_turns_paired_host_denials_qualify() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("sessions/s");
        std::fs::create_dir_all(&folder).unwrap();
        let db = Connection::open(folder.join("session.sqlite")).unwrap();
        db.execute(
            "CREATE TABLE cursorDiskKV(key TEXT PRIMARY KEY, value BLOB)",
            [],
        )
        .unwrap();
        let append = |n: u8, item: &Value| {
            let key = format!("agentHost:prompt:{n:012}");
            db.execute(
                "INSERT INTO cursorDiskKV VALUES (?1, ?2), ('agentKv:blob:' || lower(hex(?2)), ?3)",
                rusqlite::params![key, [n; 32], item.to_string().as_bytes()],
            )
            .unwrap();
        };
        let tool = |name: &str, denial: Value| {
            json!({
                "role":"tool","content":[{"toolName":name}],
                "providerOptions":{"cursor":{"highLevelToolCallResult":{"output":{"permissionDenied":denial}}}}
            })
        };
        let user = json!({"role":"user"});
        let shell = tool(
            "Shell",
            json!({"error":"Command blocked by permissions configuration","isReadonly":true}),
        );
        let mut mcp = json!({"error":"MCP tool execution blocked: example - Blocked by permissions configuration"});
        let blocked = || last_turn_blocked(dir.path(), "s") == Some(true);
        append(1, &user);
        append(2, &shell);
        assert!(!blocked());
        append(3, &user);
        append(4, &tool("CallDynamicTool", mcp.clone()));
        assert!(!blocked());
        append(5, &shell);
        assert!(blocked());
        append(6, &tool("Shell", Value::Null));
        assert!(!blocked());
        append(7, &user);
        append(8, &shell);
        mcp["isReadonly"] = json!(true);
        append(9, &tool("CallDynamicTool", mcp));
        assert!(!blocked());
    }
}
