//! REPL tests: `repl::run` driven with injected readers/writers.

mod common;

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use common::{FailingReader, FailingWriter, MockRequest, MockResponse, MockServer};
use litert_cli::repl;

fn ok_reply(content: &str) -> MockResponse {
    MockResponse::json(
        200,
        serde_json::json!({"choices": [{"message": {"role": "assistant", "content": content}}]}),
    )
}

#[test]
fn repl_sends_turns_until_exit() {
    let prompts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&prompts);
    let server = MockServer::start(move |req: &MockRequest| {
        captured.lock().unwrap().push(req.body.clone());
        ok_reply("R")
    });

    let mut input = Cursor::new("hi\nagain\n/exit\n");
    let mut out = Vec::new();
    repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap();

    let out = String::from_utf8(out).unwrap();
    // Prompt prints before every read, including the /exit line.
    assert_eq!(out, "> R\n> R\n> ");
    assert_eq!(prompts.lock().unwrap().len(), 2);
}

#[test]
fn repl_quit_command_ends_the_session() {
    let server = MockServer::start(|_req| ok_reply("R"));
    let mut input = Cursor::new("/quit\n");
    let mut out = Vec::new();
    repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "> ");
}

#[test]
fn repl_skips_empty_lines() {
    let server = MockServer::start(|_req| ok_reply("R"));
    let mut input = Cursor::new("\n\n/exit\n");
    let mut out = Vec::new();
    repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap();
    // Prompts printed, but empty lines produce no reply and no newline.
    assert_eq!(String::from_utf8(out).unwrap(), "> > > ");
}

#[test]
fn repl_ends_at_eof() {
    let server = MockServer::start(|_req| ok_reply("R"));
    let mut input = Cursor::new("");
    let mut out = Vec::new();
    repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "> ");
}

#[test]
fn repl_continues_after_server_errors() {
    let server =
        MockServer::start(|_req| MockResponse::json(500, serde_json::json!({"error": "boom"})));
    let mut input = Cursor::new("hi\n/exit\n");
    let mut out = Vec::new();
    repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("error:"), "out: {out}");
    // The session survived the error: the prompt for /exit was printed.
    assert_eq!(out.matches("> ").count(), 2, "out: {out}");
}

#[test]
fn repl_streams_when_asked() {
    let server = MockServer::start(|_req| {
        MockResponse::sse(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\ndata: [DONE]\n\n",
        )
    });
    let mut input = Cursor::new("hi\n/exit\n");
    let mut out = Vec::new();
    repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        true,
        &mut input,
        &mut out,
    )
    .unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("Hi"), "out: {out}");
}

#[test]
fn repl_read_error_is_reported() {
    let server = MockServer::start(|_req| ok_reply("R"));
    let mut input = FailingReader {
        fail_after: 0,
        calls: 0,
    };
    let mut out = Vec::new();
    let err = repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap_err();
    assert!(err.contains("cannot read input"), "{err}");
}

#[test]
fn repl_prompt_write_error_is_reported() {
    let server = MockServer::start(|_req| ok_reply("R"));
    let mut input = Cursor::new("hi\n");
    let mut out = FailingWriter {
        fail_after: 0,
        calls: 0,
    };
    let err = repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap_err();
    assert!(err.contains("cannot write prompt"), "{err}");
}

#[test]
fn repl_prompt_flush_error_is_reported() {
    let server = MockServer::start(|_req| ok_reply("R"));
    let mut input = Cursor::new("hi\n");
    // Prompt write succeeds (call 1), flush fails (call 2).
    let mut out = FailingWriter {
        fail_after: 1,
        calls: 0,
    };
    let err = repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap_err();
    assert!(err.contains("cannot write prompt"), "{err}");
}

#[test]
fn repl_error_reporting_write_error_is_reported() {
    let server = MockServer::start(|_req| MockResponse::json(500, serde_json::json!({})));
    let mut input = Cursor::new("hi\n");
    // Prompt write + flush succeed; the error line write fails.
    let mut out = FailingWriter {
        fail_after: 2,
        calls: 0,
    };
    let err = repl::run(
        "127.0.0.1",
        server.port(),
        "m",
        None,
        None,
        false,
        &mut input,
        &mut out,
    )
    .unwrap_err();
    assert!(err.contains("cannot write output"), "{err}");
}
