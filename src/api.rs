//! Thin OpenAI-compatible HTTP client for the LiteRT-LM server.

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

#[derive(Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<Message<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    /// The server only streams when asked; without this it replies with a
    /// plain JSON body and the SSE parser sees nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Serialize)]
struct EmbedRequest<'a> {
    model: &'a str,
    input: &'a str,
}

fn build_messages<'a>(system: Option<&'a str>, prompt: &'a str) -> Vec<Message<'a>> {
    let mut messages = Vec::new();
    if let Some(system) = system {
        messages.push(Message {
            role: "system",
            content: system,
        });
    }
    messages.push(Message {
        role: "user",
        content: prompt,
    });
    messages
}

/// POST /v1/chat/completions and return the assistant reply.
pub fn chat(
    host: &str,
    port: u16,
    model: &str,
    prompt: &str,
    system: Option<&str>,
    max_tokens: Option<u32>,
) -> Result<String, String> {
    let url = format!("http://{host}:{port}/v1/chat/completions");
    let body = ureq::post(&url)
        .send_json(&ChatRequest {
            model,
            messages: build_messages(system, prompt),
            max_tokens,
            stream: None,
        })
        .map_err(|e| format!("{e} (is the server running? try: litert-cli start)"))?
        .body_mut()
        .read_json::<Value>()
        .map_err(|e| format!("unreadable response: {e}"))?;

    body.pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(String::from)
        .ok_or_else(|| format!("no content in response: {body}"))
}

/// POST /v1/chat/completions with streaming; writes each token to `out` as
/// it arrives.
pub fn chat_stream(
    host: &str,
    port: u16,
    model: &str,
    prompt: &str,
    system: Option<&str>,
    max_tokens: Option<u32>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let url = format!("http://{host}:{port}/v1/chat/completions");
    let response = ureq::post(&url)
        .send_json(&ChatRequest {
            model,
            messages: build_messages(system, prompt),
            max_tokens,
            stream: Some(true),
        })
        .map_err(|e| format!("{e} (is the server running? try: litert-cli start)"))?;
    let mut reader = BufReader::new(response.into_body().into_reader());
    sse_loop(&mut reader, out)
}

/// Send one chat turn, streamed or not, writing the result to `out`.
/// Shared by `litert-cli chat` and the interactive REPL.
#[allow(clippy::too_many_arguments)]
pub fn send_turn(
    host: &str,
    port: u16,
    model: &str,
    prompt: &str,
    system: Option<&str>,
    max_tokens: Option<u32>,
    stream: bool,
    out: &mut dyn Write,
) -> Result<(), Box<dyn std::error::Error>> {
    if stream {
        chat_stream(host, port, model, prompt, system, max_tokens, out)?;
        writeln!(out)?;
    } else {
        let reply = chat(host, port, model, prompt, system, max_tokens)?;
        writeln!(out, "{reply}")?;
    }
    Ok(())
}

/// Read an SSE stream, writing delta tokens to `out` until `[DONE]` or EOF.
fn sse_loop(reader: &mut dyn BufRead, out: &mut dyn Write) -> Result<(), String> {
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("failed to read stream: {e}"))?;
        if n == 0 {
            break;
        }
        let Some(payload) = line.strip_prefix("data:").map(str::trim_start) else {
            continue;
        };
        if payload.trim() == "[DONE]" {
            break;
        }
        if let Some(text) = delta_content(payload) {
            out.write_all(text.as_bytes())
                .map_err(|e| format!("failed to write output: {e}"))?;
            out.flush()
                .map_err(|e| format!("failed to write output: {e}"))?;
        }
    }
    Ok(())
}

fn delta_content(payload: &str) -> Option<String> {
    serde_json::from_str::<Value>(payload)
        .ok()?
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .map(String::from)
}

/// GET /v1/models; returns model ids/names.
pub fn models(host: &str, port: u16) -> Result<Vec<String>, String> {
    let url = format!("http://{host}:{port}/v1/models");
    let body = ureq::get(&url)
        .call()
        .map_err(|e| format!("{e} (is the server running?)"))?
        .body_mut()
        .read_json::<Value>()
        .map_err(|e| format!("unreadable response: {e}"))?;
    Ok(model_ids(&body))
}

fn model_ids(body: &Value) -> Vec<String> {
    body.get("data")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// POST /v1/embeddings; returns the embedding vector as JSON.
pub fn embed(host: &str, port: u16, model: &str, input: &str) -> Result<Value, String> {
    let url = format!("http://{host}:{port}/v1/embeddings");
    let body = ureq::post(&url)
        .send_json(&EmbedRequest { model, input })
        .map_err(|e| format!("{e} (is the server running?)"))?
        .body_mut()
        .read_json::<Value>()
        .map_err(|e| format!("unreadable response: {e}"))?;
    body.pointer("/data/0/embedding")
        .cloned()
        .ok_or_else(|| format!("no embedding in response: {body}"))
}

/// Poll GET /v1/models until it answers or `timeout` elapses.
pub fn wait_ready(host: &str, port: u16, timeout: Duration) -> Result<(), String> {
    let url = format!("http://{host}:{port}/v1/models");
    let deadline = Instant::now() + timeout;
    loop {
        if ureq::get(&url).call().is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("server not ready within {}s", timeout.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_io::{FailingReader, FailingWriter};

    #[test]
    fn chat_request_serializes_openai_shape() {
        let req = ChatRequest {
            model: "m.litertlm",
            messages: build_messages(Some("be brief"), "Hi"),
            max_tokens: None,
            stream: None,
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["model"], "m.litertlm");
        assert_eq!(value["messages"][0]["role"], "system");
        assert_eq!(value["messages"][1]["role"], "user");
        assert_eq!(value["messages"][1]["content"], "Hi");
        assert!(value.get("max_tokens").is_none());
        assert!(value.get("stream").is_none());

        // Streaming requests must ask for it explicitly.
        let req = ChatRequest {
            model: "m",
            messages: build_messages(None, "Hi"),
            max_tokens: Some(7),
            stream: Some(true),
        };
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["stream"], true);
        assert_eq!(value["max_tokens"], 7);
    }

    #[test]
    fn messages_without_system() {
        let messages = build_messages(None, "Hi");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "user");
    }

    #[test]
    fn delta_content_parses_sse_payloads() {
        // malformed JSON -> None
        assert_eq!(
            delta_content(r#"{"choices":[{"delta":{"content":"Hi"}}"#),
            None
        );
        let ok = r#"{"choices":[{"delta":{"content":"Hi"}}]}"#;
        assert_eq!(delta_content(ok), Some("Hi".to_string()));
        // valid JSON without the delta pointer -> None
        assert_eq!(delta_content(r#"{"other":1}"#), None);
    }

    #[test]
    fn model_ids_extraction() {
        let body = serde_json::json!({"data": [{"id": "a.litertlm"}, {"id": "b.litertlm"}]});
        assert_eq!(model_ids(&body), vec!["a.litertlm", "b.litertlm"]);
        assert!(model_ids(&serde_json::json!({})).is_empty());
        assert!(model_ids(&serde_json::json!({"data": "nope"})).is_empty());
    }

    #[test]
    fn sse_loop_streams_deltas_until_done() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"He\"}}]}\n\
                      : comment\n\
                      data: not-json\n\
                      data: {\"choices\":[{\"delta\":{\"content\":\"llo\"}}]}\n\
                      data: [DONE]\n\
                      data: {\"choices\":[{\"delta\":{\"content\":\"ignored\"}}]}\n";
        let mut out = Vec::new();
        sse_loop(&mut stream.as_bytes(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "Hello");
    }

    #[test]
    fn sse_loop_stops_at_eof() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n";
        let mut out = Vec::new();
        sse_loop(&mut stream.as_bytes(), &mut out).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "x");
    }

    #[test]
    fn sse_loop_read_error() {
        let mut out = Vec::new();
        let mut reader = FailingReader {
            fail_after: 0,
            calls: 0,
        };
        let err = sse_loop(&mut reader, &mut out).unwrap_err();
        assert!(err.contains("failed to read stream"));
    }

    #[test]
    fn sse_loop_write_error() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n";
        let mut writer = FailingWriter {
            fail_after: 0,
            calls: 0,
        };
        let err = sse_loop(&mut stream.as_bytes(), &mut writer).unwrap_err();
        assert!(err.contains("failed to write output"));
    }

    #[test]
    fn sse_loop_flush_error() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n";
        // Write succeeds (call 1), flush fails (call 2).
        let mut writer = FailingWriter {
            fail_after: 1,
            calls: 0,
        };
        let err = sse_loop(&mut stream.as_bytes(), &mut writer).unwrap_err();
        assert!(err.contains("failed to write output"));
        assert_eq!(writer.calls, 2);
    }
}
