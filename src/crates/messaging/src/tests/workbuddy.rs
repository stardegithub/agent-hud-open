//! Only newly created desktop tasks receive these text-only prompts.
use super::*;
use agent_hud_core::{AgentHudCore, SourceRoot};
use std::{cell::RefCell, time::Instant};

#[test]
fn workbuddy_keeps_busy_and_non_desktop_sessions_on_hooks() {
    let mut row = json!({"source":"workbuddy", "id":format!("workbuddy:{}",uuid::Uuid::new_v4()), "state":"running"});
    assert!(snapshot::session_target(&row).unwrap().thread_id.is_none());
    row["state"] = json!("idle");
    row["parentId"] = json!("parent");
    assert!(snapshot::session_target(&row).unwrap().thread_id.is_none());
    row["parentId"] = Value::Null;
    row["id"] = json!(format!("codebuddy:{}", uuid::Uuid::new_v4()));
    assert!(snapshot::session_target(&row).unwrap().thread_id.is_none());
    let mut world = World::on();
    let result = world.call(
        Some(("codex", CODEX)),
        "start_session",
        json!({"client":"workbuddy", "text":"No desktop in this fixture"}),
    );
    assert_eq!(result["delivered"], false);
}

#[test]
#[ignore = "creates two local WorkBuddy tasks and continues each one using the desktop login"]
fn workbuddy_live_round_trip() {
    let mut world = World::new(Preferences {
        enabled: true,
        replies: Replies::WhenNeeded,
        ..Default::default()
    });
    let mut config = world.fixture.config();
    config.home = agent_hud_platform::NativePlatform::new()
        .unwrap()
        .home_dir()
        .to_owned();
    let projects = config.home.join(".workbuddy/projects");
    config.task_root = std::env::temp_dir().join("workbuddy-test");
    let mut starts = SessionStarts::new(config, world.fixture.receipts()).unwrap();
    starts.set_commands(Default::default());
    world.messaging.starts = Arc::new(starts);
    let call = |name: &str, arguments: Value| json!({"name":name,"arguments":arguments,"caller":{"client":"codex","sessionId":CODEX}});
    let mut pending = Vec::new();
    let now = || chrono::Utc::now().timestamp_millis();
    let query = world.transcripts.query();
    let host = Host {
        snapshot: &world.snapshot,
        query: &query,
        conversations: None,
    };
    for label in ["A", "B"] {
        let marker = format!(
            "WB-{label}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..6]
        );
        let prompt = format!(
            "Agent HUD 联调 {label}\n不用工具，不改文件。记住代号 {marker}，只回复这个代号。"
        );
        let sent = world
            .messaging
            .call(
                &call(
                    "start_session",
                    json!({"client":"workbuddy","text":prompt,"require_reply":true}),
                ),
                &host,
                now(),
            )
            .unwrap();
        assert_eq!(sent["delivered"], true, "{sent}");
        let id = sent["sessionId"].as_str().unwrap().to_owned();
        println!("WorkBuddy {id} started");
        pending.push((id, sent["id"].clone(), marker, false));
    }
    assert_ne!(pending[0].0, pending[1].0);
    let start = Instant::now();
    while !pending.is_empty() && start.elapsed().as_secs() < 80 {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let core = RefCell::new(AgentHudCore::new(
            vec![SourceRoot {
                path: projects.clone(),
                provider: "workbuddy",
            }],
            world.fixture.root.join("core"),
        ));
        let query = |method: &str, args: Value| core.borrow_mut().request(method, args);
        let current = query("snapshot", json!({})).unwrap();
        let mut snapshot = world.snapshot.clone();
        let sessions = snapshot["sessions"].as_array_mut().unwrap();
        for (id, _, _, _) in &pending {
            if let Some(session) = find(&current, id) {
                sessions.push(session.clone());
            }
        }
        let host = Host {
            snapshot: &snapshot,
            query: &query,
            conversations: None,
        };
        world.messaging.maintain(&host, now());
        pending.retain_mut(|(id, message, marker, continued)| {
            let replies = call("get_replies", json!({"id":message}));
            let result = world.messaging.call(&replies, &host, now()).unwrap();
            let row = &result["messages"][0];
            if row["state"] != "replied" {
                return true;
            }
            let reply = &row["replies"][0];
            assert_eq!(reply["from"]["sessionId"], *id);
            assert_eq!(reply["text"].as_str().unwrap().trim(), marker);
            println!("WorkBuddy {id} matched {marker}");
            if *continued {
                return false;
            }
            let text = "不使用工具，只回复刚才记住的代号，末尾加上 -OK。";
            let send = call(
                "send_message",
                json!({"to":id,"text":text,"require_reply":true}),
            );
            let sent = world.messaging.call(&send, &host, now()).unwrap();
            assert_eq!(sent["delivered"], true, "{sent}");
            *message = sent["id"].clone();
            marker.push_str("-OK");
            *continued = true;
            true
        });
    }
    assert!(pending.is_empty(), "Missing replies: {pending:?}");
}
