//! Dispatch-level tests: every `litert-cli` subcommand driven through
//! `run_with` against a mock OpenAI server and in-memory IO.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use common::{
    FailingReader, FailingWriter, MockRequest, MockResponse, MockServer, SharedBuf, echo_args,
    fake_echo, fake_fail, out_str, run,
};
use litert_cli::cli::ctx_from_env;

fn chat_reply(content: &str) -> MockResponse {
    MockResponse::json(
        200,
        serde_json::json!({"choices": [{"message": {"role": "assistant", "content": content}}]}),
    )
}

fn sse_body(tokens: &[&str]) -> String {
    let mut body = String::new();
    for token in tokens {
        body.push_str(&format!(
            "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{token}\"}}}}]}}\n\n"
        ));
    }
    body.push_str("data: [DONE]\n\n");
    body
}

/// Captures requests so tests can assert on them. Arc-based so the handler
/// closure is 'static.
struct Recorder {
    requests: Arc<Mutex<Vec<MockRequest>>>,
}

impl Recorder {
    fn new() -> Recorder {
        Recorder {
            requests: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn handler(&self) -> impl Fn(&MockRequest) -> MockResponse + Send + Sync + 'static {
        let requests = Arc::clone(&self.requests);
        move |req: &MockRequest| {
            requests.lock().unwrap().push(MockRequest {
                method: req.method.clone(),
                path: req.path.clone(),
                body: req.body.clone(),
            });
            chat_reply("Hi there")
        }
    }

    fn take(&self) -> Vec<MockRequest> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

fn port_arg(server: &MockServer) -> String {
    server.port().to_string()
}

// ------------------------------------------------------------------- parsing

#[test]
fn help_and_version_go_to_stdout() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, err) = common::ctx(dir.path());

    let code = run(&mut ctx, &["litert-cli", "--help"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("Usage"), "out: {}", out_str(&out));
    assert!(out_str(&err).is_empty());

    let code = run(&mut ctx, &["litert-cli", "--version"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("litert-cli"));
}

#[test]
fn missing_subcommand_is_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli"]);
    // clap usage errors exit with 2.
    assert_eq!(code, std::process::ExitCode::from(2));
    assert!(out_str(&out).is_empty());
    assert!(!out_str(&err).is_empty());
}

#[test]
fn ctx_from_env_reads_the_real_environment() {
    // Harmless: only reads env and wires stdio.
    assert!(ctx_from_env().is_ok());
}

#[test]
fn run_with_real_environment_prints_version() {
    // Covers the real entry point; output goes to the test's stdout.
    let code = litert_cli::run(["litert-cli".into(), "--version".into()]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
}

// ---------------------------------------------------------------------- chat

#[test]
fn chat_one_shot_sends_openai_request() {
    let rec = Recorder::new();
    let server = MockServer::start(rec.handler());
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m.litertlm",
            "--port",
            &port_arg(&server),
            "Hello",
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert_eq!(out_str(&out).trim(), "Hi there");

    let requests = rec.take();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/chat/completions");
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "m.litertlm");
    assert_eq!(body["messages"][0]["role"], "user");
    assert_eq!(body["messages"][0]["content"], "Hello");
}

#[test]
fn chat_passes_system_max_tokens_and_backend() {
    let rec = Recorder::new();
    let server = MockServer::start(rec.handler());
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--system",
            "be brief",
            "--max-tokens",
            "42",
            "--backend",
            "gpu",
            "--port",
            &port_arg(&server),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);

    let requests = rec.take();
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "m,gpu");
    assert_eq!(body["max_tokens"], 42);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "be brief");
    assert_eq!(body["messages"][1]["role"], "user");
}

#[test]
fn chat_streams_tokens() {
    let rec = Recorder::new();
    let stream_requests = Arc::clone(&rec.requests);
    let server = MockServer::start(move |req: &MockRequest| {
        // The server only streams when the request asks for it.
        stream_requests.lock().unwrap().push(MockRequest {
            method: req.method.clone(),
            path: req.path.clone(),
            body: req.body.clone(),
        });
        MockResponse::sse(&sse_body(&["He", "llo"]))
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--stream",
            "--model",
            "m",
            "--port",
            &port_arg(&server),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert_eq!(out_str(&out).trim(), "Hello");

    let requests = rec.take();
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["stream"], true, "stream must be requested");
}

#[test]
fn chat_reads_prompt_from_piped_stdin() {
    let server = MockServer::start(|_req| chat_reply("R"));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    ctx.stdin = Box::new(std::io::Cursor::new("piped prompt\n"));

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--port",
            &port_arg(&server),
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert_eq!(out_str(&out).trim(), "R");
}

#[test]
fn chat_rejects_empty_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli", "chat", "--model", "m", "   "]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("empty prompt"));
}

#[test]
fn chat_reads_stdin_and_rejects_when_empty() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    ctx.stdin = Box::new(std::io::Cursor::new("  \n"));
    let code = run(&mut ctx, &["litert-cli", "chat", "--model", "m"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("empty prompt"));
}

#[test]
fn chat_with_stdin_read_error() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    ctx.stdin = Box::new(FailingReader {
        fail_after: 0,
        calls: 0,
    });
    let code = run(&mut ctx, &["litert-cli", "chat", "--model", "m"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("test: read failure"));
}

#[test]
fn chat_with_write_error() {
    let server = MockServer::start(|_req| chat_reply("R"));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    ctx.out = Box::new(FailingWriter {
        fail_after: 0,
        calls: 0,
    });
    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--port",
            &port_arg(&server),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("test: write failure"));
}

#[test]
fn chat_interactive_when_stdin_is_a_tty() {
    let server = MockServer::start(|_req| chat_reply("R1"));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    ctx.stdin_is_tty = true;
    ctx.stdin = Box::new(std::io::Cursor::new("hi\n/exit\n"));

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--port",
            &port_arg(&server),
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let out = out_str(&out);
    assert!(out.contains("> "), "got: {out}");
    assert!(out.contains("R1"), "got: {out}");
}

#[test]
fn chat_stream_fails_when_server_is_down() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--stream",
            "--model",
            "m",
            "--port",
            &port.to_string(),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("is the server running"));
}

#[test]
fn chat_unreadable_response_is_reported() {
    let server = MockServer::start(|_req| MockResponse {
        status: 200,
        content_type: "application/json",
        body: b"not json".to_vec(),
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--port",
            &port_arg(&server),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("unreadable response"));
}

#[test]
fn chat_response_without_content_is_reported() {
    let server = MockServer::start(|_req| MockResponse::json(200, serde_json::json!({})));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--port",
            &port_arg(&server),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("no content in response"));
}

#[test]
fn chat_fails_when_server_is_down() {
    // A port nothing listens on.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "chat",
            "--model",
            "m",
            "--port",
            &port.to_string(),
            "Hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("is the server running"));
}

// ----------------------------------------------------------- model resolution

#[test]
fn chat_model_from_env_wins_over_registry() {
    let rec = Recorder::new();
    let server = MockServer::start(rec.handler());
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, _err) = common::ctx(dir.path());
    ctx.model = Some("env-model".to_string());

    let code = run(
        &mut ctx,
        &["litert-cli", "chat", "--port", &port_arg(&server), "Hi"],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let requests = rec.take();
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "env-model");
}

#[test]
fn chat_model_and_endpoint_from_config_file() {
    let rec = Recorder::new();
    let server = MockServer::start(rec.handler());
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, _err) = common::ctx(dir.path());
    std::fs::write(
        dir.path().join("config.toml"),
        format!(
            "host = \"127.0.0.1\"\nport = {}\nmodel = \"cfg-model\"\nsystem = \"cfg-system\"\nbackend = \"npu\"\nmax_tokens = 7\n",
            server.port()
        ),
    )
    .unwrap();

    // No --host/--port/--model: everything comes from config.toml.
    let code = run(&mut ctx, &["litert-cli", "chat", "Hi"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let requests = rec.take();
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "cfg-model,npu");
    assert_eq!(body["max_tokens"], 7);
    assert_eq!(body["messages"][0]["content"], "cfg-system");
}

#[test]
fn chat_model_defaults_to_the_single_registered_model() {
    let rec = Recorder::new();
    let chat_requests = Arc::clone(&rec.requests);
    let server = MockServer::start(move |req| {
        if req.path == "/v1/models" {
            MockResponse::json(200, serde_json::json!({"data": [{"id": "only-one"}]}))
        } else {
            chat_requests.lock().unwrap().push(MockRequest {
                method: req.method.clone(),
                path: req.path.clone(),
                body: req.body.clone(),
            });
            chat_reply("R")
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &["litert-cli", "chat", "--port", &port_arg(&server), "Hi"],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let requests = rec.take();
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "only-one");
}

#[test]
fn chat_without_any_model_lists_what_is_registered() {
    let server = MockServer::start(|req| {
        if req.path == "/v1/models" {
            MockResponse::json(200, serde_json::json!({"data": [{"id": "a"}, {"id": "b"}]}))
        } else {
            chat_reply("R")
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &["litert-cli", "chat", "--port", &port_arg(&server), "Hi"],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("2 registered (a, b)"));
}

#[test]
fn chat_without_any_model_and_nothing_registered() {
    let server = MockServer::start(|req| {
        if req.path == "/v1/models" {
            MockResponse::json(200, serde_json::json!({"data": []}))
        } else {
            chat_reply("R")
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &["litert-cli", "chat", "--port", &port_arg(&server), "Hi"],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("nothing registered"));
}

// --------------------------------------------------------------------- embed

#[test]
fn embed_sends_input_and_prints_vector() {
    let rec = Recorder::new();
    let embed_requests = Arc::clone(&rec.requests);
    let server = MockServer::start(move |req| {
        embed_requests.lock().unwrap().push(MockRequest {
            method: req.method.clone(),
            path: req.path.clone(),
            body: req.body.clone(),
        });
        MockResponse::json(
            200,
            serde_json::json!({"data": [{"embedding": [0.1, 0.2]}]}),
        )
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "embed",
            "--model",
            "emb",
            "--backend",
            "gpu",
            "--port",
            &port_arg(&server),
            "hello world",
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(
        out_str(&out).contains("[0.1,0.2]"),
        "out: {}",
        out_str(&out)
    );

    let requests = rec.take();
    let body: serde_json::Value = serde_json::from_str(&requests[0].body).unwrap();
    assert_eq!(body["model"], "emb,gpu");
    assert_eq!(body["input"], "hello world");
}

#[test]
fn embed_reads_stdin_and_rejects_empty() {
    let server = MockServer::start(|_req| {
        MockResponse::json(200, serde_json::json!({"data": [{"embedding": [1.0]}]}))
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    ctx.stdin = Box::new(std::io::Cursor::new("from stdin\n"));

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "embed",
            "--model",
            "emb",
            "--port",
            &port_arg(&server),
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("[1.0]"));

    let (mut ctx2, _out2, err2) = common::ctx(dir.path());
    ctx2.stdin = Box::new(std::io::Cursor::new(""));
    let code = run(&mut ctx2, &["litert-cli", "embed", "--model", "emb"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err2).contains("empty prompt"));
}

// ---------------------------------------------------------------------- logs

#[test]
fn logs_prints_the_server_log() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("server.log"), "line one\nline two\n").unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let code = run(&mut ctx, &["litert-cli", "logs"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert_eq!(out_str(&out), "line one\nline two\n");
}

#[test]
fn logs_missing_file_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli", "logs"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("no log file"));
}

#[test]
fn logs_follow_stops_when_interrupted() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("server.log"), "old\n").unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    ctx.interrupt
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let code = run(&mut ctx, &["litert-cli", "logs", "--follow"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).is_empty());
}

// --------------------------------------------------------------- completions

#[test]
fn completions_for_every_shell() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let code = run(&mut ctx, &["litert-cli", "completions", shell]);
        assert_eq!(code, std::process::ExitCode::SUCCESS, "shell: {shell}");
        assert!(out_str(&out).contains("litert-cli"), "shell: {shell}");
    }
}

#[test]
fn embed_with_dead_server_fails() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "embed",
            "--model",
            "e",
            "--port",
            &port.to_string(),
            "hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("is the server running"));
}

#[test]
fn embed_unreadable_response_is_reported() {
    let server = MockServer::start(|_req| MockResponse {
        status: 200,
        content_type: "application/json",
        body: b"not json".to_vec(),
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "embed",
            "--model",
            "e",
            "--port",
            &port_arg(&server),
            "hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("unreadable response"));
}

#[test]
fn embed_response_without_embedding_is_reported() {
    let server = MockServer::start(|_req| MockResponse::json(200, serde_json::json!({})));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "embed",
            "--model",
            "e",
            "--port",
            &port_arg(&server),
            "hi",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("no embedding in response"));
}

#[test]
fn status_tolerates_unreadable_models_response() {
    let server = MockServer::start(|_req| MockResponse {
        status: 200,
        content_type: "application/json",
        body: b"not json".to_vec(),
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    // Port answers but there is no pid file; the models listing fails
    // silently and the rest of the status still prints.
    let code = run(
        &mut ctx,
        &["litert-cli", "status", "--port", &port_arg(&server)],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("answering but no pid file"));
}

#[test]
fn start_with_unwritable_out_fails_after_spawning() {
    let dir = tempfile::tempdir().unwrap();
    let fake = common::fake_sleep();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    // The "started" writeln succeeds; the "log:" writeln fails. A marker
    // writer is used because write_fmt splits one writeln! into several
    // write calls, so counting calls would fail the wrong writeln.
    ctx.out = Box::new(common::MarkerFailingWriter { marker: "log:" });

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "start",
            "--binary",
            fake.to_str().unwrap(),
            "--port",
            "19377",
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("test: write failure"));

    // The server did spawn; clean it up with a healthy context.
    let (mut ctx2, _out2, _err2) = common::ctx(dir.path());
    let _ = run(&mut ctx2, &["litert-cli", "stop"]);
}

#[test]
fn status_with_unwritable_out_fails() {
    let server = MockServer::start(|_req| MockResponse::json(200, serde_json::json!({"data": []})));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    ctx.out = Box::new(FailingWriter {
        fail_after: 0,
        calls: 0,
    });

    let code = run(
        &mut ctx,
        &["litert-cli", "status", "--port", &port_arg(&server)],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("test: write failure"));
}

// ------------------------------------------------- model / serve passthrough

fn echo_run(
    test_name: &str,
    dir: &Path,
    args: &[&str],
) -> (std::process::ExitCode, PathBuf, SharedBuf) {
    let exe = fake_echo(test_name, dir);
    let (mut ctx, _out, err) = common::ctx(dir);
    ctx.bin = Some(exe.to_string_lossy().into_owned());
    let code = run(&mut ctx, args);
    (code, exe, err)
}

#[test]
fn model_list_passes_through() {
    let dir = tempfile::tempdir().unwrap();
    let (code, exe, _err) = echo_run("list", dir.path(), &["litert-cli", "model", "list"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert_eq!(echo_args(&exe), "list");
}

#[test]
fn model_import_minimal_and_full() {
    let dir = tempfile::tempdir().unwrap();
    let (code, exe, err) = echo_run(
        "import-min",
        dir.path(),
        &["litert-cli", "model", "import", "gemma.litertlm"],
    );
    assert_eq!(
        code,
        std::process::ExitCode::SUCCESS,
        "stderr: {}",
        out_str(&err)
    );
    assert_eq!(echo_args(&exe), "import\ngemma.litertlm");

    let dir2 = tempfile::tempdir().unwrap();
    let (code, exe, err) = echo_run(
        "import-full",
        dir2.path(),
        &[
            "litert-cli",
            "model",
            "import",
            "gemma.litertlm",
            "gemma4-e2b",
            "--from-huggingface-repo",
            "litert-community/gemma-4-E2B-it-litert-lm",
            "--huggingface-token",
            "tok",
        ],
    );
    assert_eq!(
        code,
        std::process::ExitCode::SUCCESS,
        "stderr: {}",
        out_str(&err)
    );
    let args = echo_args(&exe);
    assert!(args.contains("import\n"), "{args}");
    assert!(
        args.contains("--from-huggingface-repo\nlitert-community/gemma-4-E2B-it-litert-lm"),
        "{args}"
    );
    assert!(args.contains("--huggingface-token\ntok"), "{args}");
    assert!(args.contains("gemma4-e2b"), "{args}");
}

#[test]
fn model_delete_and_rename_pass_through() {
    let dir = tempfile::tempdir().unwrap();
    let (code, exe, err) = echo_run(
        "delete",
        dir.path(),
        &["litert-cli", "model", "delete", "old-id"],
    );
    assert_eq!(
        code,
        std::process::ExitCode::SUCCESS,
        "stderr: {}",
        out_str(&err)
    );
    assert_eq!(echo_args(&exe), "delete\nold-id");

    let dir2 = tempfile::tempdir().unwrap();
    let (code, exe, err) = echo_run(
        "rename",
        dir2.path(),
        &["litert-cli", "model", "rename", "a", "b"],
    );
    assert_eq!(
        code,
        std::process::ExitCode::SUCCESS,
        "stderr: {}",
        out_str(&err)
    );
    assert_eq!(echo_args(&exe), "rename\na\nb");
}

#[test]
fn model_reports_failure_and_missing_binary() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    ctx.bin = Some(fake_fail().to_string_lossy().into_owned());
    let code = run(&mut ctx, &["litert-cli", "model", "list"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("failed"));

    let (mut ctx2, _out2, err2) = common::ctx(dir.path());
    ctx2.bin = Some("/nonexistent/litert-lm-xyz".to_string());
    let code = run(&mut ctx2, &["litert-cli", "model", "list"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err2).contains("cannot run"));
}

#[test]
fn serve_runs_in_the_foreground_with_config() {
    let dir = tempfile::tempdir().unwrap();
    let (code, exe, _err) = echo_run(
        "serve",
        dir.path(),
        &[
            "litert-cli",
            "serve",
            "--host",
            "127.0.0.1",
            "--port",
            "9379",
            "--config",
            "npus.json",
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let args = echo_args(&exe);
    assert!(args.starts_with("serve\n"), "{args}");
    assert!(args.contains("--host\n127.0.0.1"), "{args}");
    assert!(args.contains("--port\n9379"), "{args}");
    assert!(args.contains("--config\nnpus.json"), "{args}");
}

#[test]
fn serve_reports_failures() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());
    ctx.bin = Some(fake_fail().to_string_lossy().into_owned());
    let code = run(&mut ctx, &["litert-cli", "serve"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("failed"));
}
