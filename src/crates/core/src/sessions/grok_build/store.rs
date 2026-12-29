//! Read only the ordered prompt entries of the selected Agent Host session.
use super::{visible_message, PAGE_BYTES};
use agent_hud_agents::sqlite::ReadOnlyDatabase;
use rusqlite::params;
use serde_json::{json, Value};
use std::{fs, path::Path};

// Keep index positions distinct from JSONL byte offsets and safe in JavaScript.
pub(super) const INDEX_CURSOR: u64 = 1 << 48;

fn local_file(path: &Path) -> Option<std::path::PathBuf> {
    let resolved = path.canonicalize().ok()?;
    (resolved == path && resolved.is_file()).then_some(resolved)
}

fn open(dir: &Path, id: &str, workspace: Option<&str>) -> Option<ReadOnlyDatabase> {
    let folder = dir.canonicalize().ok()?.join("sessions").join(id);
    let meta = local_file(&folder.join("meta.json"))?;
    if meta.metadata().ok()?.len() > 1024 * 1024 {
        return None;
    }
    let meta: Value = serde_json::from_slice(&fs::read(meta).ok()?).ok()?;
    let roots = meta["workspacePaths"].as_array()?;
    let matches = match workspace {
        Some(cwd) => Path::new(cwd).is_absolute() && roots.first()?.as_str()? == cwd,
        None => roots.is_empty(),
    };
    if !matches || meta["sessionId"] != id || meta["isArchived"] == true {
        return None;
    }
    ReadOnlyDatabase::open(&local_file(&folder.join("session.sqlite"))?).ok()
}

fn position(key: &str) -> Option<u64> {
    let suffix = key.strip_prefix("agentHost:prompt:")?;
    if suffix.len() != 12 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    suffix.parse().ok()
}

pub(super) fn page(dir: &Path, id: &str, workspace: Option<&str>, params: &Value) -> Option<Value> {
    let mut db = open(dir, id, workspace)?;
    let tx = db.connection.transaction().ok()?;
    let last: String = tx
        .query_row(
            "SELECT key FROM cursorDiskKV WHERE key GLOB 'agentHost:prompt:*'
             ORDER BY key DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok()?;
    let end = position(&last)? + 1;
    let tail = params["messageTail"] == true;
    let limit = params["messageLimit"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
    let mut start = params["messageCursor"]
        .as_u64()
        .unwrap_or(0)
        .saturating_sub(INDEX_CURSOR)
        .min(end);
    if tail {
        start = 0;
    }
    let order = if tail { "DESC" } else { "ASC" };
    // The prompt index stores binary references. Unreferenced blobs include
    // internal context and older versions of messages.
    let mut statement = tx
        .prepare(&format!(
            "SELECT p.key, CASE WHEN length(b.value) <= ?2 THEN b.value END
             FROM cursorDiskKV p LEFT JOIN cursorDiskKV b
               ON b.key = 'agentKv:blob:' || lower(hex(p.value)) AND length(p.value) = 32
             WHERE p.key GLOB 'agentHost:prompt:*' AND p.key >= ?1
             ORDER BY p.key {order} LIMIT 512"
        ))
        .ok()?;
    let key = format!("agentHost:prompt:{start:012}");
    let mut rows = statement.query(params![key, PAGE_BYTES as i64]).ok()?;
    let mut messages = Vec::new();
    let mut next = start;
    let mut bytes = 0;
    while let Some(row) = rows.next().ok()? {
        let index = position(row.get_ref(0).ok()?.as_str().ok()?)?;
        let value = row.get_ref(1).ok()?.as_bytes_or_null().ok()?;
        if let Some(blob) = value {
            bytes += blob.len() as u64;
            if bytes > PAGE_BYTES {
                break;
            }
            if let Ok(item) = serde_json::from_slice::<Value>(blob) {
                if let Some(message) =
                    visible_message(&item, &item["content"], INDEX_CURSOR + index)
                {
                    messages.push(message);
                }
            }
        }
        if tail {
            start = index;
        }
        next = index + 1;
        if messages.len() == limit {
            break;
        }
    }
    if tail {
        messages.reverse();
        next = end;
    }
    let complete = next >= end;
    Some(json!({
        "messages": messages, "messageCursor": INDEX_CURSOR + start,
        "endMessageCursor": INDEX_CURSOR + end,
        "nextMessageCursor": (!complete && next > start).then_some(INDEX_CURSOR + next),
        "messagesComplete": complete, "messagesTruncatedBefore": start > 0,
    }))
}
