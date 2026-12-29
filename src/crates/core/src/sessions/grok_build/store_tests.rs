use super::*;
use rusqlite::{params, Connection};
use std::fs;

const ID: &str = "00000000-0000-4000-8000-000000000111";

struct Fixture {
    root: tempfile::TempDir,
    session: Value,
    writer: Connection,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("sessions").join(ID);
        fs::create_dir_all(&folder).unwrap();
        let cwd = root.path().join("项目 A");
        let meta = json!({"workspacePaths":[cwd],"sessionId":ID,"isArchived":false});
        fs::write(folder.join("meta.json"), meta.to_string()).unwrap();
        let writer = Connection::open(folder.join("session.sqlite")).unwrap();
        writer.pragma_update(None, "journal_mode", "WAL").unwrap();
        writer
            .execute("CREATE TABLE cursorDiskKV(key TEXT UNIQUE, value BLOB)", [])
            .unwrap();
        Self {
            root,
            session: json!({"id":format!("cursor:{ID}"),"cwd":cwd,"evidence":"grok-build"}),
            writer,
        }
    }

    fn insert(&self, index: usize, item: Value) {
        let key = format!("agentHost:prompt:{index:012}");
        let reference = vec![index as u8; 32];
        self.writer
            .execute(
                "INSERT INTO cursorDiskKV VALUES (?1, ?2),
                 ('agentKv:blob:' || lower(hex(?2)), ?3)",
                params![key, reference, item.to_string().as_bytes()],
            )
            .unwrap();
    }

    fn read(&self, params: Value) -> Value {
        let mut detail = json!({"session":self.session});
        add_messages(&mut detail, &params, Some(self.root.path()));
        detail
    }
}

fn text(role: &str, text: &str) -> Value {
    json!({"role":role,"content":[{"type":"text","text":text}]})
}

#[test]
fn live_wal_pages_follow_prompt_order_and_exclude_private_and_unlinked_blobs() {
    let db = Fixture::new();
    db.insert(1, text("assistant", "old"));
    db.insert(0, text("user", "<user_query>first</user_query>"));
    let before = db.read(json!({"messageTail":true,"messageLimit":1}));
    assert_eq!(before["messages"][0]["text"], "old");
    let cursor = before["endMessageCursor"].as_u64().unwrap();
    assert_eq!(cursor, store::INDEX_CURSOR + 2);
    db.insert(2, text("user", "context\n<user_query>第二轮</user_query>"));
    db.insert(
        3,
        json!({"role":"assistant","content":[{"type":"text","text":"working"},{"type":"tool-call"}]}),
    );
    db.insert(4, text("tool", "private tool result"));
    db.insert(
        5,
        json!({"role":"assistant","content":[{"type":"reasoning","text":"private reasoning"},{"type":"text","text":"answer"}]}),
    );
    db.writer
        .execute(
            "INSERT INTO cursorDiskKV VALUES ('agentKv:blob:other', ?1)",
            [text("assistant", "stale").to_string().as_bytes()],
        )
        .unwrap();
    let first = db.read(json!({"messageCursor":cursor,"messageLimit":2}));
    assert_eq!(first["messages"][0]["text"], "第二轮");
    assert_eq!(first["messages"][1]["toolCall"], true);
    assert_eq!(first["messagesComplete"], false);
    let rest = db.read(json!({"messageCursor":first["nextMessageCursor"]}));
    assert_eq!(rest["messages"].as_array().unwrap().len(), 1);
    assert_eq!(rest["messages"][0]["text"], "answer");
    assert_eq!(rest["messagesComplete"], true);
    assert!(!rest.to_string().contains("private"));
    let tail = db.read(json!({"messageTail":true,"messageLimit":2}));
    assert_eq!(tail["messages"][0]["text"], "working");
    assert_eq!(tail["messages"][1]["text"], "answer");
    assert_eq!(tail["messagesTruncatedBefore"], true);
}

#[test]
fn wrong_workspace_session_profile_and_archives_cannot_read_the_index() {
    let mut db = Fixture::new();
    db.insert(0, text("assistant", "secret"));
    let original = db.session.clone();
    let other = tempfile::tempdir().unwrap();
    assert!(session_page(other.path(), &original, &json!({})).is_none());
    for cwd in [json!(other.path()), Value::Null, json!("relative")] {
        db.session["cwd"] = cwd;
        assert_eq!(db.read(json!({}))["messages"], json!([]));
    }
    db.session = original;
    let meta = db.root.path().join("sessions").join(ID).join("meta.json");
    for (id, archived) in [("wrong", false), (ID, true)] {
        let data =
            json!({"sessionId":id,"workspacePaths":[db.session["cwd"]],"isArchived":archived});
        fs::write(&meta, data.to_string()).unwrap();
        assert_eq!(db.read(json!({}))["messages"], json!([]));
    }
}

#[test]
fn a_saved_cursor_keeps_its_source_even_when_the_other_copy_appears() {
    let db = Fixture::new();
    let project = project_name(db.session["cwd"].as_str().unwrap());
    let folder = db
        .root
        .path()
        .join("projects")
        .join(project)
        .join("agent-transcripts")
        .join(ID);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{ID}.jsonl"));
    let line = |value| {
        let row = json!({"role":"assistant","message":{"content":[{"type":"text","text":value}]}});
        format!("{row}\n")
    };
    fs::write(&path, line("legacy")).unwrap();
    let legacy = db.read(json!({"messageTail":true}));
    assert_eq!(legacy["messages"][0]["text"], "legacy");
    db.insert(0, text("assistant", "current"));
    let host = db.read(json!({"messageTail":true}));
    assert_eq!(host["messages"][0]["text"], "current");
    db.insert(1, text("assistant", "next index"));
    fs::write(&path, line("legacy") + &line("next byte")).unwrap();
    let read = |page: &Value| db.read(json!({"messageCursor":page["endMessageCursor"]}));
    assert_eq!(read(&legacy)["messages"][0]["text"], "next byte");
    assert_eq!(read(&host)["messages"][0]["text"], "next index");
}
