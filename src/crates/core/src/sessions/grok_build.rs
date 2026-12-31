//! Read the Agent Host session index or a desktop transcript from the same project.
mod store;
#[cfg(test)]
mod store_tests;

use serde_json::{json, Value};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const PAGE_BYTES: u64 = 2 * 1024 * 1024;

pub(super) fn visible(row: &Value, params: &Value) -> bool {
    params
        .get("grokProject")
        .is_none_or(|scope| crate::projects::grok_visible(row, scope))
}

impl crate::AgentHudCore {
    /// Check the workspace before pagination. Imported Cursor history without
    /// desktop evidence remains subject to the ordinary project filters.
    pub(super) fn grok_log_visible(
        &self,
        presentation: &crate::presentation::Presentation<'_>,
        log: &crate::LogHead,
        params: &Value,
    ) -> bool {
        params.get("grokProject").is_none()
            || log.source != "cursor"
            || !self.hook_events.has_evidence("cursor", &log.id)
            || visible(&presentation.session(log, None), params)
    }
}

/// Grok Build uses a sanitized workspace name, with a digest for long or non-ASCII names.
fn project_name(workspace: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = || format!("{:x}", Sha256::digest(workspace.as_bytes()));
    let name = workspace
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if name.is_empty() {
        hash()[..7].to_owned()
    } else if name.len() > 255 {
        let tail = name[name.len() - 238..].trim_start_matches('-');
        format!("{tail}-{}", &hash()[..16])
    } else {
        name
    }
}

fn valid_session(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn transcript(dir: &Path, id: &str, workspace: Option<&str>) -> Option<PathBuf> {
    if !valid_session(id) {
        return None;
    }
    let project = match workspace {
        Some(path) if Path::new(path).is_absolute() => project_name(path),
        Some(_) => return None,
        None => format!("unrooted-{id}"),
    };
    let path = dir
        .canonicalize()
        .ok()?
        .join("projects")
        .join(project)
        .join("agent-transcripts")
        .join(id)
        .join(format!("{id}.jsonl"));
    let resolved = path.canonicalize().ok()?;
    (resolved == path && resolved.is_file()).then_some(resolved)
}

fn message(line: &[u8], offset: u64) -> Option<Value> {
    let row: Value = serde_json::from_slice(line).ok()?;
    visible_message(&row, &row["message"]["content"], offset)
}

fn visible_message(row: &Value, content: &Value, offset: u64) -> Option<Value> {
    let role = row["role"].as_str()?;
    if !matches!(role, "assistant" | "user") {
        return None;
    }
    let items = content.as_array()?;
    let mut text = items
        .iter()
        .filter(|item| item["type"] == "text")
        .filter_map(|item| item["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if role == "user" {
        if let Some((_, query)) = text.split_once("<user_query>") {
            text = query
                .trim_end()
                .strip_suffix("</user_query>")?
                .trim()
                .to_owned();
        }
    }
    if text.trim().is_empty() {
        return None;
    }
    let mut value =
        json!({"id":format!("grok-{offset}"),"role":role,"text":text,"isPrompt":role=="user"});
    if items
        .iter()
        .any(|item| matches!(item["type"].as_str(), Some("tool_use" | "tool-call")))
    {
        value["toolCall"] = json!(true);
    }
    Some(value)
}

fn page(file: &mut File, params: &Value) -> std::io::Result<Value> {
    let end = file.metadata()?.len();
    let limit = params["messageLimit"].as_u64().unwrap_or(100).clamp(1, 200) as usize;
    let tail = params["messageTail"] == true;
    let mut start = if tail {
        end.saturating_sub(PAGE_BYTES)
    } else {
        params["messageCursor"].as_u64().unwrap_or(0).min(end)
    };
    let mut data = Vec::new();
    file.seek(SeekFrom::Start(start))?;
    file.take((end - start).min(PAGE_BYTES))
        .read_to_end(&mut data)?;
    let mut next = start;
    let mut messages = std::collections::VecDeque::new();
    for line in data.split_inclusive(|b| *b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        let offset = next;
        next += line.len() as u64;
        if let Some(row) = message(line, offset) {
            messages.push_back((offset, row));
            if tail && messages.len() > limit {
                messages.pop_front();
            } else if !tail && messages.len() == limit {
                break;
            }
        }
    }
    if tail {
        start = messages.front().map_or(start, |(offset, _)| *offset);
    }
    let rows: Vec<_> = messages.into_iter().map(|(_, row)| row).collect();
    let complete = next == end;
    Ok(
        json!({"messages":rows,"messageCursor":start,"endMessageCursor":end,
        "nextMessageCursor":(!complete && next > start).then_some(next),
        "messagesComplete":complete,"messagesTruncatedBefore":start>0}),
    )
}

fn session_page(dir: &Path, session: &Value, params: &Value) -> Option<Value> {
    let id = session["id"].as_str()?.strip_prefix("cursor:")?;
    if !valid_session(id) {
        return None;
    }
    let workspace = session["cwd"].as_str();
    let cursor = params["messageCursor"].as_u64().unwrap_or(0);
    // A saved cursor belongs to one source even if the other appears mid-turn.
    let jsonl = || {
        let path = transcript(dir, id, workspace)?;
        page(&mut File::open(path).ok()?, params).ok()
    };
    match cursor {
        0 => store::page(dir, id, workspace, params).or_else(jsonl),
        store::INDEX_CURSOR.. => store::page(dir, id, workspace, params),
        _ => jsonl(),
    }
}

pub(super) fn add_messages(detail: &mut Value, params: &Value, dir: Option<&Path>) {
    if detail["session"]["evidence"] != "grok-build" {
        return;
    }
    let page = dir.and_then(|dir| session_page(dir, &detail["session"], params));
    if let Some(Value::Object(fields)) = page {
        let detail = detail.as_object_mut().expect("session detail");
        detail.remove("messageNotice");
        detail.extend(fields);
    } else {
        detail["messages"] = json!([]);
        detail["endMessageCursor"] = json!(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn transcript_is_bound_to_the_observed_workspace_and_profile() {
        let base = tempfile::tempdir().unwrap();
        let dir = base.path();
        let id = "00000000-0000-4000-8000-000000000001";
        let folder = dir.join("first project");
        let other = dir.join("second project");
        let write = |project: &str| {
            let parent = dir
                .join("projects")
                .join(project)
                .join("agent-transcripts")
                .join(id);
            std::fs::create_dir_all(&parent).unwrap();
            let file = parent.join(format!("{id}.jsonl"));
            std::fs::write(&file, b"").unwrap();
            file.canonicalize().unwrap()
        };
        let first = write(&project_name(folder.to_str().unwrap()));
        assert!(transcript(dir, id, other.to_str()).is_none());
        assert!(transcript(dir, id, None).is_none());
        write(&project_name(other.to_str().unwrap()));
        assert_eq!(transcript(dir, id, folder.to_str()), Some(first));
        let unrooted = write(&format!("unrooted-{id}"));
        assert_eq!(transcript(dir, id, None), Some(unrooted));
        assert!(transcript(dir, id, Some("relative")).is_none());
        assert!(transcript(dir, &"-".repeat(36), None).is_none());
        assert_eq!(project_name("one/-- two..three"), "one-two-three");
        assert_eq!(project_name("项目").len(), 7);
        assert_eq!(project_name(&"x".repeat(270)).len(), 255);
    }

    #[test]
    fn reads_only_visible_text_from_the_sent_offset() {
        let mut file = tempfile::tempfile().unwrap();
        writeln!(
            file,
            "{}",
            json!({"role":"assistant","message":{"content":[{"type":"text","text":"old"}]}})
        )
        .unwrap();
        let cursor =
            page(&mut file, &json!({"messageTail":true})).unwrap()["endMessageCursor"].clone();
        for (role, kind, text) in [
            (
                "user",
                "text",
                "<timestamp>today</timestamp>\n<user_query>\nnew\n</user_query>",
            ),
            ("assistant", "thinking", "private"),
            ("user", "tool_result", "ignored"),
            ("assistant", "text", "answer"),
        ] {
            writeln!(
                file,
                "{}",
                json!({"role":role,"message":{"content":[{"type":kind,"text":text}]}})
            )
            .unwrap();
        }
        let result = page(&mut file, &json!({"messageCursor":cursor})).unwrap();
        assert_eq!(result["messages"].as_array().unwrap().len(), 2);
        assert_eq!(result["messages"][0]["text"], "new");
        assert_eq!(result["messages"][1]["text"], "answer");
        assert!(transcript(Path::new("."), "../bad-id", None).is_none());
    }
}
