use super::*;

fn watch(settings: Value) -> Watch {
    let requests = Requests::default();
    requests.apply_settings(&settings);
    Watch {
        requests,
        session: "cursor:example".into(),
        cwd: json!("workspace"),
        pending: BTreeMap::new(),
    }
}

fn shell() -> Value {
    json!({"interactionId":"call","turnId":"turn","execApproval":{"operation":{
        "type":"AGENT_HOST_APPROVAL_OPERATION_TYPE_SHELL","shell":{"command":"echo test"}
    }}})
}

#[test]
fn global_and_cursor_specific_approval_use_the_same_settings_as_the_hud() {
    let event = json!({"snapshot":{"interactions":[shell()]}});
    for (settings, automatic) in [
        (json!({"autoApprove":true}), true),
        (json!({"autoApprove":false}), false),
        (
            json!({"autoApprove":true,"autoApproveOff":["cursor"]}),
            false,
        ),
        (
            json!({"autoApprove":false,"autoApproveOn":["cursor"]}),
            true,
        ),
        (json!({"autoApprove":true,"autoApproveOff":["codex"]}), true),
    ] {
        let mut watch = watch(settings);
        watch.update(&event);
        let now = crate::hooks::now_ms();
        if !automatic {
            let views = watch.requests.views(now);
            assert_eq!(views.len(), 1);
            assert_eq!(views[0]["detail"], "echo test");
            assert_eq!(views[0]["sessionId"], "cursor:example");
            let id = views[0]["id"].as_str().unwrap();
            assert!(watch
                .requests
                .answer(id, &json!({"kind":"always"}), now)
                .is_err());
            watch
                .requests
                .answer(id, &json!({"kind":"deny","message":"skip"}), now)
                .unwrap();
        }
        let answer = if automatic {
            json!({"approved":true})
        } else {
            json!({"approved":false,"reason":"skip"})
        };
        assert_eq!(watch.decisions(), vec![("call".into(), answer)]);
        watch.update(&event);
        assert!(watch.decisions().is_empty());
        assert!(watch.requests.views(now).is_empty());
    }
}

#[test]
fn leave_timeout_and_withdrawal_do_not_send_an_answer() {
    let event = json!({"state":{"interactions":[shell()]}});
    for action in ["leave", "timeout", "withdraw"] {
        let mut watch = watch(json!({"approvalWaitMinutes":1}));
        watch.update(&event);
        let now = crate::hooks::now_ms();
        let cards = watch.requests.views(now);
        let id = cards[0]["id"].as_str().unwrap();
        match action {
            "leave" => watch
                .requests
                .answer(id, &json!({"kind":"leave"}), now)
                .unwrap(),
            "timeout" => watch.requests.expire(now + 60_001),
            _ => watch.update(&json!({"state":{}})),
        }
        assert!(watch.requests.views(now).is_empty());
        assert!(watch.decisions().is_empty());
    }
}

#[test]
fn protected_actions_questions_and_elicitations_stay_in_cursor() {
    let mut watch = watch(json!({"autoApprove":true}));
    for guard in [
        json!({"teamControl":{}}),
        json!({"hookSource":{}}),
        json!({"reasons":[{"kind":"AGENT_HOST_APPROVAL_REASON_KIND_IN_BLOCKLIST"}]}),
    ] {
        let mut ask = shell();
        ask["execApproval"]["operation"]["shell"]
            .as_object_mut()
            .unwrap()
            .extend(guard.as_object().unwrap().clone());
        watch.update(&json!({"snapshot":{"interactions":[ask,
            {"interactionId":"question","interactionQuery":{}},
            {"interactionId":"login","mcpElicitation":{}}
        ]}}));
        assert!(watch.pending.is_empty());
    }
}

#[test]
fn connect_frames_handle_split_data_multiple_messages_and_limits() {
    let mut data = BytesMut::from(&b"\0\0\0\0\x02{"[..]);
    assert!(frame(&mut data).unwrap().is_none());
    data.extend_from_slice(b"}\0\0\0\0\x02{}");
    assert_eq!(frame(&mut data).unwrap(), Some(json!({})));
    assert_eq!(frame(&mut data).unwrap(), Some(json!({})));
    assert!(data.is_empty());
    assert!(frame(&mut BytesMut::from(&b"\0\x7f\0\0\0"[..])).is_err());
    assert!(frame(&mut BytesMut::from(&b"\x02\0\0\0\0"[..])).is_err());
}

#[test]
fn only_an_accepted_reply_is_confirmed() {
    assert_eq!(
        delivery(Ok(
            json!({"status":"AGENT_HOST_INTERACTION_RESPONSE_STATUS_ACCEPTED"})
        ))
        .0,
        "confirmed"
    );
    assert_eq!(
        delivery(Ok(
            json!({"status":"AGENT_HOST_INTERACTION_RESPONSE_STATUS_ALREADY_RESOLVED"})
        ))
        .0,
        "failed"
    );
    assert_eq!(delivery(Err(Failure::AcceptanceUncertain)).0, "uncertain");
}
