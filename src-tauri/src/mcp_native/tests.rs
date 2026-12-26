use super::*;

fn server() -> Server<Vec<u8>> {
    Server::new(mpsc::sync_channel(1).0, Vec::new(), scrub::Scrubber::fixture())
}

fn replies(server: &Server<Vec<u8>>) -> Vec<Value> {
    std::str::from_utf8(&server.writer)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn start(server: &mut Server<Vec<u8>>) {
    server.run = Some(Run {
        id: json!(1),
        task: None,
        wait: true,
        begin_mode: None,
        deadline: Instant::now() + ACCEPT,
    });
}

#[test]
fn borrowed_envelopes_keep_the_strict_frame_rules() {
    let frame = br#"{"id":"ok","jsonrpc":"2.0","method":"tools/call","params":{"name":"task_status"}}"#;
    let (method, id, params) = rpc::envelope(frame).unwrap();
    assert_eq!(method, "tools/call");
    assert_eq!(id, "ok");
    assert_eq!(params["name"], "task_status");
    for bad in [
        r#"["2.0","ping",1,{}]"#,
        r#"{"jsonrpc":"2.0","method":"ping","id":1,"id":2,"params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"ping","id":1,"params":{"a":[{"x":1,"\u0078":2}]}}"#,
        r#"{"jsonrpc":"2.0","method":"ping","id":false,"params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"ping","id":null,"params":{}}"#,
    ] {
        assert!(rpc::envelope(bad.as_bytes()).is_none());
        let mut s = server();
        s.client(bad.as_bytes()).unwrap();
        assert!(replies(&s)[0].get("error").is_some());
    }
    // Extensions and escaped method names keep working through the full parser.
    let mut s = server();
    s.client(br#"{"jsonrpc":"2.0","method":"p\u0069ng","extra":{},"id":7,"params":{}}"#)
        .unwrap();
    assert_eq!(replies(&s)[0]["result"], json!({}));
}

#[test]
fn timer_expires_an_unanswered_start_and_eof_wakes_the_waiter() {
    let mut server = server();
    start(&mut server);
    server.run.as_mut().unwrap().deadline = Instant::now() + Duration::from_millis(50);
    let dispatch = Arc::new(Dispatcher::new(server));
    let waiting = dispatch.clone();
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || tx.send(waiting.wait()).unwrap());
    let limit = Instant::now() + Duration::from_secs(3);
    while dispatch.state.lock().unwrap().server.run.is_some() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(dispatch.send(Input::Eof).is_err());
    rx.recv_timeout(Duration::from_secs(3)).unwrap().unwrap();
    worker.join().unwrap();
    let state = dispatch.state.lock().unwrap();
    assert!(state.server.run.is_none());
    assert!(replies(&state.server)[0].to_string().contains(TIMEOUT));
}

#[test]
fn blocked_readers_cannot_keep_connection_requests_alive_after_shutdown() {
    let (open, requests) = mpsc::sync_channel(1);
    let owner = Arc::new(Dispatcher::new(Server::new(
        open,
        io::stdout(),
        scrub::Scrubber::fixture(),
    )));
    let _reader = transport::Sender::new(&owner);
    assert!(owner.send(Input::Eof).is_err());
    owner.wait().unwrap();
    drop(owner);
    assert_eq!(requests.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[test]
fn dispatcher_retires_expired_slots_before_handling_frames_and_stops_at_eof() {
    let mut server = server();
    start(&mut server);
    server.run.as_mut().unwrap().deadline = Instant::now();
    let dispatch = Dispatcher::new(server);
    dispatch.send(Input::Closed(40)).unwrap();
    assert!(dispatch.send(Input::Eof).is_err());
    dispatch.wait().unwrap();
    assert!(dispatch.send(Input::Client(b"{}")).is_err());
    let state = dispatch.state.lock().unwrap();
    assert!(state.server.run.is_none());
    let messages = replies(&state.server);
    assert_eq!(messages.len(), 1);
    assert!(messages[0].to_string().contains(TIMEOUT));
}

#[test]
fn only_the_explicit_handoff_filter_limits_discovery_to_handoff() {
    for args in [
        vec!["--tools", "handoff"],
        vec!["--tools=handoff"],
        vec!["--tools", ", handoff,"],
    ] {
        assert_eq!(
            Scope::parse(&args.into_iter().map(String::from).collect::<Vec<_>>()),
            Some(Scope::HANDOFF)
        );
    }
    for args in [
        vec![],
        vec!["--tools=drive"],
        vec!["--tools", "drive,handoff"],
        vec!["--tools", "handoff", "--help"],
    ] {
        assert_ne!(
            Scope::parse(&args.into_iter().map(String::from).collect::<Vec<_>>()),
            Some(Scope::HANDOFF)
        );
    }
}

#[test]
fn discovery_never_needs_the_app() {
    for version in ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"] {
        let mut s = server();
        for rpc in [
            json!({"jsonrpc":"2.0","id":0,"method":"tools/call","params":{"name":"stop"}}),
            json!({"jsonrpc":"2.0","id":"i","method":"initialize","params":{"protocolVersion":version,
              "capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0","id":"t","method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"act"}}),
            json!({"jsonrpc":"2.0","method":"tools/call","params":{"name":"stop"}}),
        ] {
            s.client(&serde_json::to_vec(&rpc).unwrap()).unwrap();
        }
        let out = replies(&s);
        assert_eq!(out.len(), 4);
        assert!(out[0]["error"].is_object());
        assert_eq!(out[1]["result"]["protocolVersion"], version);
        assert_eq!(out[2]["result"]["tools"].as_array().unwrap().len(), 4);
        assert_eq!(out[3]["result"]["isError"], true);
        assert_eq!(s.generation, 0);
    }
}

#[test]
fn reject_duplicate_keys_before_opening_a_socket() {
    let mut s = server();
    s.phase = Phase::Ready;
    for frame in [
        r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_task","arguments":{"text":"x","mode":"dry","mode":"act"}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"run_task","arguments":{"mode":"dry"},"arguments":{"text":"x"}}}"#,
        r#"{"jsonrpc":"2.0","id":"x","result":{"action":"accept","content":{"allow":false,"allow":true}}}"#,
    ] {
        s.client(frame.as_bytes()).unwrap();
    }
    assert_eq!(s.generation, 0);
    assert_eq!(replies(&s).len(), 3);
    assert!(replies(&s).iter().all(|r| r["error"]["code"] == -32700));
}

#[test]
fn cancellation_during_authentication_drops_the_pending_request() {
    let mut s = server();
    s.opening = true;
    s.first = Some((json!(4), Tool::Mode("dry".into())));
    s.cancel(&json!(4)).unwrap();
    assert!(s.first.is_none());
    s.opened(Err(UNAVAILABLE)).unwrap();
    assert_eq!(replies(&s), vec![error(&json!(4), 0, "Request cancelled")]);
}

#[test]
fn cancelled_start_cannot_approve_or_claim_the_next_reply() {
    let mut s = server();
    start(&mut s);
    s.cancel(&json!(2)).unwrap();
    assert_eq!(s.run.as_ref().unwrap().id, 1);
    s.cancel(&json!(1)).unwrap();
    assert!(s.run.is_some());
    s.app(json!({"type":"accepted","task":"early"})).unwrap();
    assert!(s.run.is_none());
    assert_eq!(replies(&s), vec![error(&json!(1), 0, "Request cancelled")]);
    assert_eq!(serde_json::to_value(s.state.status()).unwrap()["task"], "early");
}

#[test]
fn detached_handoff_only_answers_status_after_a_valid_acceptance() {
    let detached = || {
        let mut s = server();
        start(&mut s);
        s.run.as_mut().unwrap().wait = false;
        s
    };
    let mut s = detached();
    s.app(json!({"dir":"event","type":"accepted","task":"foreign"}))
        .unwrap();
    assert!(replies(&s).is_empty());
    s.accept_task(Some("owned")).unwrap();
    assert!(s.run.is_none());
    assert_eq!(replies(&s)[0]["result"]["structuredContent"]["task"], "owned");
    s.accept_task(Some("extra")).unwrap();
    assert_eq!(replies(&s).len(), 1);
    assert_eq!(serde_json::to_value(s.state.status()).unwrap()["task"], "owned");

    for task in [None, Some("")] {
        let mut s = detached();
        s.accept_task(task).unwrap();
        assert!(s.run.is_none());
        assert_eq!(replies(&s), vec![fail(&json!(1), UNAVAILABLE)]);
    }
    let mut s = detached();
    s.cancel(&json!(1)).unwrap();
    s.accept_task(Some("late")).unwrap();
    assert!(s.run.is_none());
    assert_eq!(replies(&s), vec![error(&json!(1), 0, "Request cancelled")]);
}

#[test]
fn immediate_drive_begin_still_returns_its_own_task() {
    let mut s = server();
    start(&mut s);
    let pending = s.run.as_mut().unwrap();
    pending.wait = false;
    pending.begin_mode = Some("dry".to_owned());
    s.accept_task(Some("drive")).unwrap();
    let result = &replies(&s)[0]["result"]["structuredContent"];
    assert_eq!(result["task"], "drive");
    assert_eq!(result["mode"], "dry");
    assert_eq!(result["phase"], "working");
    assert!(s.state.eligible("drive"));
    assert!(s.run.is_none());
}

#[test]
fn lost_status_and_stop_have_separate_replies() {
    let mut s = server();
    start(&mut s);
    s.app(json!({"type":"accepted","task":"a"})).unwrap();
    s.stop = Some((json!(2), Instant::now() + ACCEPT));
    s.disconnected().unwrap();
    let out = replies(&s);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0]["result"]["structuredContent"]["outcome"], "lost");
    assert_eq!(out[1]["result"]["structuredContent"]["phase"], "lost");
    assert!(s.deadline().is_none());
}

#[test]
fn the_start_and_completion_deadlines_do_not_replay() {
    let mut s = server();
    start(&mut s);
    s.expire(Instant::now() + ACCEPT).unwrap();
    assert!(s.run.is_none());
    s.app(json!({"type":"accepted","task":"late"})).unwrap();
    assert_eq!(serde_json::to_value(s.state.status()).unwrap()["phase"], "idle");
    start(&mut s);
    s.app(json!({"type":"accepted","task":"a"})).unwrap();
    s.expire(Instant::now() + WAIT).unwrap();
    let out = replies(&s);
    assert_eq!(out[0]["result"]["isError"], true);
    assert_eq!(out[1]["result"]["structuredContent"]["outcome"], "still_running");
    assert!(s.run.is_none() && s.state.busy());
}
