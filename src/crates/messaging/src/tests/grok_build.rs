//! Explicit opt-in. Only the named idle test conversation receives the two text-only echoes.
use super::*;
use agent_hud_core::AgentHudCore;
use agent_hud_platform::grok_build::Monitor;
use std::{cell::RefCell, time::Instant};

#[test]
fn grok_build_start_and_model_tools_are_available_without_per_message_switching() {
    let tools = Messaging::tools(&Preferences {
        enabled: true,
        replies: Replies::WhenNeeded,
        ..Default::default()
    });
    for name in ["start_session", "list_models"] {
        let tool = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap();
        let clients = tool["inputSchema"]["properties"]["client"]["enum"]
            .as_array()
            .unwrap();
        assert_eq!(clients.iter().filter(|id| *id == "cursor").count(), 1);
        assert!(tool["description"].as_str().unwrap().contains("Grok Build"));
    }
    let mut world = World::on();
    assert!(world.messaging.starts.model_at_start(Provider::Cursor));
    assert!(!agent_hud_platform::delivery::models::per_message(
        Provider::Cursor
    ));
    let start = world.call(
        Some(("codex", CODEX)),
        "start_session",
        json!({
            "client":"cursor", "folder":"", "text":"No desktop available"
        }),
    );
    assert_eq!(start["delivered"], false);
    assert!(start["sessionId"].is_null());
}

#[test]
fn grok_build_route_needs_live_evidence() {
    let id = "00000000-0000-4000-8000-000000000001";
    let mut row = json!({"id":format!("cursor:{id}"),"source":"cursor"});
    assert_eq!(snapshot::session_target(&row).unwrap().thread_id, None);
    row["evidence"] = json!("grok-build");
    assert_eq!(
        snapshot::session_target(&row).unwrap().thread_id.as_deref(),
        Some(id)
    );
}

#[test]
fn grok_build_limits_listing_to_one_workspace() {
    let mut world = World::on();
    let own = world.fixture.home().join("project");
    let other = world.fixture.home().join("other");
    for (id, cwd) in [
        ("local", Some(&own)),
        ("remote", Some(&other)),
        ("unrooted", None),
    ] {
        world.snapshot["sessions"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "source":"cursor", "id":format!("cursor:{id}"), "cwd":cwd,
                "title":id,"model":id, "evidence":"grok-build","state":"idle"
            }));
    }
    let mut listed = |caller, args| {
        let result = world.call(caller, "list_sessions", args);
        result["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["client"] == "cursor")
            .map(|row| row["title"].clone())
            .collect::<Vec<_>>()
    };
    let caller = Some(("codex", CODEX));
    assert_eq!(listed(caller, json!({})), [json!("local")]);
    assert!(listed(None, json!({})).is_empty());
    assert_eq!(
        listed(caller, json!({"grokProject":other})),
        [json!("remote")]
    );
    assert_eq!(
        listed(caller, json!({"grokProject":""})),
        [json!("unrooted")]
    );
}

#[test]
fn a_picked_up_cursor_answer_finishes_the_execution_in_both_message_views() {
    let mut world = World::on();
    // Reuse the test driver's labelled prompt without starting a real desktop.
    let sent = world.send(("claude", CLAUDE), CODEX, "Read this");
    let id = sent["id"].as_str().unwrap();
    let prompt = world.codex.0.lock().unwrap()[0].text.clone();
    let target = "cursor:local";
    let message = world
        .messaging
        .journal
        .messages_mut()
        .find(|m| m.id == id)
        .unwrap();
    message.to.client = "cursor".into();
    message.to.session_id = target.into();
    message.pick_up = true;
    message.sent_at_ms = transcript::at("2026-10-22T01:00:00Z");
    let end = "2026-10-22T01:02:00Z";
    world.snapshot["sessions"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "source":"cursor", "id":target, "evidence":"grok-build",
            "state":"idle", "liveFacts":{"endedAt":end}
        }));
    world.transcripts.prompt(target, "turn", &prompt);
    world.transcripts.reply(target, "turn", "Done");
    world.maintain(transcript::at(end) + 5_000);
    let caller = Some(("claude", CLAUDE));
    let detail = world.call(caller, "get_message", json!({"id":id}));
    assert_eq!(detail["reply"]["state"], "replied");
    let list = world.call(caller, "list_messages", json!({"direction":"sent"}));
    for row in [&detail, &list["messages"][0]] {
        assert_eq!(row["execution"]["state"], "ended");
        assert_eq!(row["execution"]["endedAtMs"], transcript::at(end));
    }
}

fn live_core(world: &World) -> AgentHudCore {
    let mut core = AgentHudCore::new(vec![], world.fixture.root.join("core"));
    let platform = agent_hud_platform::NativePlatform::new().unwrap();
    core.set_grok_build_dir(agent_hud_platform::grok_build::daemon_dir(
        platform.home_dir(),
    ));
    core
}

#[test]
#[ignore = "read-only check of the selected Grok Build session and its visible transcript"]
fn grok_build_live_read() {
    let id = std::env::var("HUD_GROK_TEST_SESSION").expect("set HUD_GROK_TEST_SESSION");
    let world = World::on();
    let mut core = live_core(&world);
    let mut monitor = Monitor::default();
    let start = Instant::now();
    loop {
        core.ingest_hook_events(monitor.poll());
        let snapshot = core.request("snapshot", json!({})).unwrap();
        if let Some(row) = find(&snapshot, &id) {
            assert!(row["evidence"] == "grok-build");
            let args =
                json!({"id":id,"messageTail":true,"messageLimit":1,"grokProject":row["cwd"]});
            let page = core
                .request("session_detail", args)
                .unwrap_or_else(|_| panic!("selected workspace unavailable"));
            assert!(page["messages"]
                .as_array()
                .is_some_and(|messages| !messages.is_empty()));
            assert!(core
                .request("session_detail", json!({"id":id,"grokProject":null}))
                .is_err());
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "selected session unavailable"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[test]
#[ignore = "requires a running Grok Build desktop and an explicitly selected test conversation"]
fn grok_build_live_round_trip() {
    let id = std::env::var("HUD_GROK_TEST_SESSION").expect("set HUD_GROK_TEST_SESSION");
    let title = std::env::var("HUD_GROK_TEST_TITLE").expect("set HUD_GROK_TEST_TITLE");
    let mut world = World::new(Preferences {
        enabled: true,
        replies: Replies::WhenNeeded,
        ..Default::default()
    });
    let core = RefCell::new(live_core(&world));
    let mut monitor = Monitor::default();
    let query = |method: &str, params: Value| core.borrow_mut().request(method, params);
    let mut sent = Vec::<(String, String)>::new();
    let mut received = 0;
    let start = Instant::now();
    let mut previous = String::new();
    let mut snapshot = world.snapshot.clone();
    while start.elapsed() < Duration::from_secs(80) {
        let events = monitor.poll();
        if !events.is_empty() {
            core.borrow_mut().ingest_hook_events(events);
            let current = query("snapshot", json!({})).unwrap();
            snapshot["sessions"] = current["sessions"].clone();
        }
        let host = Host {
            snapshot: &snapshot,
            query: &query,
            conversations: None,
        };
        let now = chrono::Utc::now().timestamp_millis();
        let call = |name: &str, args: Value| json!({"name":name,"arguments":args,"caller":{"client":"codex","sessionId":CODEX}});
        let Some(row) = find(&snapshot, &id) else {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "daemon did not list the selected test session"
            );
            std::thread::sleep(Duration::from_millis(150));
            continue;
        };
        assert_eq!(row["evidence"], "grok-build");
        if row["state"] != previous {
            previous = row["state"].as_str().unwrap().to_string();
            println!("Grok Build: {previous}");
        }
        if sent.len() == 2 {
            let plans = world.messaging.plan_maintenance(&host, now);
            assert!(plans.is_empty(), "pickup should never start a sender turn");
            let (message, marker) = &sent[received];
            let replies = world
                .messaging
                .call(&call("get_message", json!({"id":message})), &host, now)
                .unwrap();
            let reply = &replies["reply"];
            if reply["state"] == "replied" {
                assert_eq!(replies["execution"]["state"], "ended");
                assert!(replies["execution"]["endedAtMs"].is_number());
                assert!(reply["replies"][0]["text"]
                    .as_str()
                    .is_some_and(|s| s.trim() == marker));
                assert!(reply["replies"][0]["from"]["sessionId"] == id);
                let again = world
                    .messaging
                    .call(&call("get_message", json!({"id":message})), &host, now)
                    .unwrap();
                assert_eq!(again["reply"]["state"], "read");
                println!("Grok Build reply matched");
                received += 1;
                if received == sent.len() {
                    return;
                }
            }
        } else if sent.is_empty() || previous == "running" {
            // The second message must go to a busy conversation without interrupting the first.
            let marker = format!(
                "HUD-OK-{}",
                &uuid::Uuid::new_v4().simple().to_string()[..10]
            );
            let prompt = format!(
                "Agent HUD 本机通信验证。请勿使用任何工具、修改文件或执行其他操作。只回复 {marker}"
            );
            let list = world
                .messaging
                .call(
                    &call(
                        "list_sessions",
                        json!({"grokProject":row["cwd"].as_str().unwrap_or("")}),
                    ),
                    &host,
                    now,
                )
                .unwrap();
            let target = list["sessions"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["id"] == id)
                .unwrap();
            assert!(
                target["title"] == title,
                "selected conversation title changed"
            );
            assert_eq!(
                target["state"],
                if sent.is_empty() { "idle" } else { "running" }
            );
            assert!(
                target["delivery"]["status"] == "available",
                "selected conversation unavailable"
            );
            let result = world
                .messaging
                .call(
                    &call(
                        "send_message",
                        json!({"to":id,"text":prompt,"require_reply":true}),
                    ),
                    &host,
                    now,
                )
                .unwrap();
            println!("Grok Build message submitted");
            assert_eq!(result["delivered"], true);
            assert!(result["reason"].is_null());
            assert_eq!(result["replies"], "pickUp");
            sent.push((
                result["id"].as_str().expect("message id").to_owned(),
                marker,
            ));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    panic!("observed {received} replies for {} messages", sent.len());
}
