//! Chat-bridge tests: real sockets against a scripted local SSE server —
//! no mocks of the code under test. Every environment-derived value is
//! injected through `ChatCmds` fields; no test mutates process env.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lmkit_core::config;
use lmkit_core::openai::{self, HistoryMsg, Role};
use lmkit_studio::chat::ResolvedTurn;
use lmkit_studio::{ChatBridge, ChatCmds, ChatEvent, ChatRequest, Emitter};

#[path = "support/sse_server.rs"]
mod sse_server;
use sse_server::{Script, SseServer};

// ------------------------------------------------------------- test harness

/// An [`Emitter`] that records everything it receives.
#[derive(Default)]
struct CollectingEmitter {
    events: Mutex<Vec<ChatEvent>>,
}

impl Emitter for CollectingEmitter {
    fn emit(&self, event: ChatEvent) {
        self.events.lock().unwrap().push(event);
    }
}

/// A recording emitter: the concrete handle (to inspect events) and its
/// trait-object view (what the bridge takes).
fn collector() -> (Arc<CollectingEmitter>, Arc<dyn Emitter>) {
    let concrete = Arc::new(CollectingEmitter::default());
    // `.clone()` (not `Arc::clone`) so the receiver fixes the type and the
    // result coerces to the trait object.
    (Arc::clone(&concrete), concrete.clone())
}

fn turn_of(event: &ChatEvent) -> u32 {
    match event {
        ChatEvent::Token { turn, .. }
        | ChatEvent::Usage { turn, .. }
        | ChatEvent::Thought { turn, .. }
        | ChatEvent::Calls { turn, .. }
        | ChatEvent::Done { turn }
        | ChatEvent::Error { turn, .. } => *turn,
    }
}

/// Poll the collected events until a terminal event (Done or Error) for
/// `turn` shows up; bounded so a broken bridge fails instead of hanging
/// the suite.
fn wait_for_turn_end(emitter: &CollectingEmitter, turn: u32) -> Vec<ChatEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let events = emitter.events.lock().unwrap().clone();
        if events.iter().any(|e| {
            turn_of(e) == turn && matches!(e, ChatEvent::Done { .. } | ChatEvent::Error { .. })
        }) {
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "no terminal event for turn {turn} within 5s: {events:?}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Poll until the first Token event for `turn` arrives; bounded like
/// `wait_for_turn_end`.
fn wait_for_first_token(emitter: &CollectingEmitter, turn: u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let events = emitter.events.lock().unwrap().clone();
        if events
            .iter()
            .any(|e| turn_of(e) == turn && matches!(e, ChatEvent::Token { .. }))
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "no first token for turn {turn} within 5s"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn target(server: &SseServer) -> ResolvedTurn {
    let (host, port) = server.addr();
    ResolvedTurn {
        stats: None,
        thinking: None,
        sampling: Default::default(),
        tools: Vec::new(),
        host,
        port,
        model: "m".into(),
        system: None,
        max_tokens: None,
    }
}

// -------------------------------------------------------------------- tests

#[test]
fn token_stream_preserves_order_and_utf8() {
    let mut server = SseServer::start(Script::default());
    let bridge = ChatBridge::new();
    let (probe, emitter) = collector();
    let turn = bridge
        .spawn_turn(
            Arc::clone(&emitter),
            &target(&server),
            "Hi",
            &[],
            Vec::new(),
        )
        .unwrap();
    let events = wait_for_turn_end(&probe, turn);
    server.shutdown();
    assert_eq!(
        events,
        vec![
            ChatEvent::Token {
                turn,
                text: "Hel".into()
            },
            ChatEvent::Token {
                turn,
                text: "lo".into()
            },
            ChatEvent::Token {
                turn,
                text: "héllo🌍".into()
            },
            ChatEvent::Token {
                turn,
                text: "!".into()
            },
            ChatEvent::Done { turn },
        ]
    );
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Token { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Hellohéllo🌍!");
}

#[test]
fn the_reasoning_of_a_reply_arrives_before_its_end() {
    let mut server = SseServer::start(Script::Raw(concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hm\"}}]}\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n",
        "data: [DONE]\n",
    )));
    let bridge = ChatBridge::new();
    let (probe, emitter) = collector();
    let turn = bridge
        .spawn_turn(emitter, &target(&server), "Hi", &[], Vec::new())
        .unwrap();
    let events = wait_for_turn_end(&probe, turn);
    server.shutdown();
    assert_eq!(
        events,
        vec![
            ChatEvent::Token {
                turn,
                text: "ok".into()
            },
            ChatEvent::Thought {
                turn,
                text: "hm".into()
            },
            ChatEvent::Done { turn },
        ]
    );
}

#[test]
fn mid_stream_abort_yields_error_after_tokens() {
    let mut server = SseServer::start(Script::AbortAfter(2));
    let bridge = ChatBridge::new();
    let (probe, emitter) = collector();
    let turn = bridge
        .spawn_turn(
            Arc::clone(&emitter),
            &target(&server),
            "Hi",
            &[],
            Vec::new(),
        )
        .unwrap();
    let events = wait_for_turn_end(&probe, turn);
    server.shutdown();
    // Exactly the first two default tokens, then an Error — and no Done
    // after (or before) the Error.
    assert_eq!(events.len(), 3, "{events:?}");
    assert!(
        matches!(&events[0], ChatEvent::Token { text, .. } if text == "Hel"),
        "{events:?}"
    );
    assert!(
        matches!(&events[1], ChatEvent::Token { text, .. } if text == "lo"),
        "{events:?}"
    );
    match &events[2] {
        ChatEvent::Error { turn: t, message } => {
            assert_eq!(*t, turn);
            assert!(!message.is_empty());
        }
        other => panic!("expected Error, got {other:?}"),
    }
    assert!(!events.iter().any(|e| matches!(e, ChatEvent::Done { .. })));
}

#[test]
fn spawn_turn_errors_when_server_down() {
    let server = SseServer::down();
    let (probe, emitter) = collector();
    let err = ChatBridge::new()
        .spawn_turn(
            Arc::clone(&emitter),
            &target(&server),
            "Hi",
            &[],
            Vec::new(),
        )
        .unwrap_err();
    assert!(err.contains("server not running"), "{err}");
    assert!(probe.events.lock().unwrap().is_empty());
}

#[test]
fn turn_ids_increment() {
    let mut server = SseServer::start(Script::default());
    let bridge = ChatBridge::new();
    let (probe, emitter) = collector();
    let first = bridge
        .spawn_turn(
            Arc::clone(&emitter),
            &target(&server),
            "q1",
            &[],
            Vec::new(),
        )
        .unwrap();
    wait_for_turn_end(&probe, first);
    let second = bridge
        .spawn_turn(
            Arc::clone(&emitter),
            &target(&server),
            "q2",
            &[],
            Vec::new(),
        )
        .unwrap();
    assert_eq!(second, first + 1);
    let events = wait_for_turn_end(&probe, second);
    server.shutdown();
    // Every turn's events carry that turn's id and end with Done.
    for turn in [first, second] {
        let turn_events: Vec<&ChatEvent> = events.iter().filter(|e| turn_of(e) == turn).collect();
        assert!(
            turn_events
                .last()
                .is_some_and(|e| matches!(e, ChatEvent::Done { .. })),
            "turn {turn}: {events:?}"
        );
    }
}

#[test]
fn effective_resolves_model_system_and_max_tokens() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config::path(dir.path()),
        "model = \"cfg-model\"\nbackend = \"npu\"\nsystem = \"be brief\"\nmax_tokens = 128\n",
    )
    .unwrap();
    let cmds = ChatCmds {
        state_dir: dir.path().to_path_buf(),
        env_model: Some("env-model".into()),
    };
    // Core precedence is explicit > env > config:
    let resolved = cmds.effective(None).unwrap();
    assert_eq!(resolved.model, "env-model,npu"); // env beats config
    assert_eq!(resolved.system.as_deref(), Some("be brief"));
    assert_eq!(resolved.max_tokens, Some(128));
    let resolved = cmds.effective(Some("req")).unwrap();
    assert_eq!(resolved.model, "req,npu"); // explicit wins
    assert_eq!(resolved.system.as_deref(), Some("be brief"));
    assert_eq!(resolved.max_tokens, Some(128));

    // Error path: no model in env/config AND the server unreachable —
    // resolve_model's single-registered-model query fails.
    let dir = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener); // guaranteed closed port
    std::fs::write(config::path(dir.path()), format!("port = {port}\n")).unwrap();
    let cmds = ChatCmds {
        state_dir: dir.path().to_path_buf(),
        env_model: None,
    };
    let err = cmds.effective(None).unwrap_err();
    assert!(err.contains("is the server running"), "{err}");
}

#[test]
fn chat_request_round_trips_the_wire_shape() {
    let wire = r#"{"prompt": "Hi", "history": [
        {"role": "user", "content": "q1"},
        {"role": "assistant", "content": "a1"}
    ]}"#;
    let req: ChatRequest = serde_json::from_str(wire).unwrap();
    assert_eq!(req.prompt, "Hi");
    assert_eq!(req.history.len(), 2);
    assert_eq!(
        req.history[0],
        HistoryMsg {
            parts: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            role: Role::User,
            content: "q1".into()
        }
    );
    assert_eq!(
        req.history[1],
        HistoryMsg {
            parts: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            role: Role::Assistant,
            content: "a1".into()
        }
    );
    // Unknown roles are rejected: the wire only speaks user/assistant.
    let bad = r#"{"prompt": "Hi", "history": [{"role": "system", "content": "x"}]}"#;
    assert!(serde_json::from_str::<ChatRequest>(bad).is_err());
}

// ------------------------------------------------------------- M4: cancel

#[test]
fn cancel_mid_stream_keeps_partial() {
    // Token 1 goes out, the server pauses 300ms, then streams the rest:
    // the cancel below lands inside the pause, with one token in hand.
    let mut server = SseServer::start(Script::SlowPause(Duration::from_millis(300)));
    let bridge = ChatBridge::new();
    let (probe, emitter) = collector();
    let turn = bridge
        .spawn_turn(
            Arc::clone(&emitter),
            &target(&server),
            "Hi",
            &[],
            Vec::new(),
        )
        .unwrap();
    wait_for_first_token(&probe, turn);
    assert!(bridge.cancel_turn(turn));
    let events = wait_for_turn_end(&probe, turn);
    server.shutdown();
    // The terminal event is Done — NOT Error — and the partial text
    // received before the cancel is kept.
    assert!(
        matches!(events.last(), Some(ChatEvent::Done { .. })),
        "{events:?}"
    );
    assert!(
        !events.iter().any(|e| matches!(e, ChatEvent::Error { .. })),
        "{events:?}"
    );
    let text: String = events
        .iter()
        .filter_map(|e| match e {
            ChatEvent::Token { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Hel");
    // The producer finished and left the registry: a later cancel of this
    // turn finds no entry. (Done is emitted after the entry leaves, so
    // this is race-free.)
    assert!(!bridge.cancel_turn(turn));
}

#[test]
fn cancel_unknown_turn_returns_false() {
    let bridge = ChatBridge::new();
    assert!(!bridge.cancel_turn(0));
    assert!(!bridge.cancel_turn(u32::MAX));
}

// --------------------------------------------------------- M4: wire + models

#[test]
fn chat_request_model_field_round_trips() {
    // The model picker rides the wire as a nullable field: present =>
    // Some, absent or null => None (the env/config resolution then rules).
    let wire = r#"{"prompt":"q","history":[{"role":"user","content":"a"}],"model":"m"}"#;
    let req: ChatRequest = serde_json::from_str(wire).unwrap();
    assert_eq!(req.model.as_deref(), Some("m"));
    let wire = r#"{"prompt":"q","history":[]}"#;
    let req: ChatRequest = serde_json::from_str(wire).unwrap();
    assert_eq!(req.model, None);
    let wire = r#"{"prompt":"q","history":[],"model":null}"#;
    let req: ChatRequest = serde_json::from_str(wire).unwrap();
    assert_eq!(req.model, None);
}

#[test]
fn chat_models_lists_server_models() {
    let mut server = SseServer::start(Script::Json(r#"{"data":[{"id":"m1"},{"id":"m2"}]}"#));
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config::path(dir.path()),
        format!("port = {}\n", server.addr().1),
    )
    .unwrap();
    let cmds = ChatCmds {
        state_dir: dir.path().to_path_buf(),
        env_model: None,
    };
    // addr() resolves host/port from config + defaults, no model query.
    let (host, port) = cmds.addr().unwrap();
    assert_eq!(host, "127.0.0.1");
    assert_eq!(port, server.addr().1);
    assert_eq!(openai::models(&host, port).unwrap(), vec!["m1", "m2"]);
    server.shutdown();
}

#[test]
fn chat_models_server_down_errors() {
    let server = SseServer::down();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        config::path(dir.path()),
        format!("port = {}\n", server.addr().1),
    )
    .unwrap();
    let cmds = ChatCmds {
        state_dir: dir.path().to_path_buf(),
        env_model: None,
    };
    let (host, port) = cmds.addr().unwrap();
    let err = openai::models(&host, port).unwrap_err();
    assert!(err.contains("is the server running"), "{err}");
}

#[test]
fn request_system_overrides_config() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("config.toml"),
        "model = \"m\"\nsystem = \"from config\"\n",
    )
    .unwrap();
    let cmds = ChatCmds {
        state_dir: dir.path().to_path_buf(),
        env_model: None,
    };
    let from_req = cmds
        .effective_with_system(None, Some("from request"))
        .unwrap();
    assert_eq!(from_req.system.as_deref(), Some("from request"));
    let from_cfg = cmds.effective(None).unwrap();
    assert_eq!(from_cfg.system.as_deref(), Some("from config"));
}

#[test]
fn a_model_spec_with_a_backend_ignores_the_config_backend() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), "backend = \"cpu\"\n").unwrap();
    let cmds = lmkit_studio::ChatCmds {
        state_dir: dir.path().to_path_buf(),
        env_model: None,
    };
    assert_eq!(cmds.effective(Some("m,npu")).unwrap().model, "m,npu");
    assert_eq!(cmds.effective(Some("m")).unwrap().model, "m,cpu");
}
