//! Thin OpenAI-compatible HTTP client for the LiteRT-LM server.

use std::io::{BufRead, BufReader, Write};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;

/// Per-transport-read timeout for streaming chat requests. Model generation
/// can pause between tokens; a generous per-read cap keeps a wedged server
/// from hanging the stream forever without cutting off long generations.
pub const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(300);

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
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    /// `"none"` turns thinking off, any level turns it on.
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
    /// Sampling settings, written beside the fields above.
    #[serde(flatten)]
    sampling: serde_json::Map<String, Value>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<Value>,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

/// Token counts the server reports for one response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cached_tokens: u64,
    pub reasoning_tokens: u64,
}

#[derive(Serialize)]
struct Message<'a> {
    role: &'a str,
    content: Content<'a>,
    /// What an assistant message asked to run.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tool_calls: Vec<Value>,
    /// Which call a `tool` message answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<&'a str>,
}

impl<'a> Message<'a> {
    fn new(role: &'a str, content: Content<'a>) -> Self {
        Self {
            role,
            content,
            tool_calls: Vec::new(),
            tool_call_id: None,
        }
    }
}

/// A tool the model asked for; `arguments` is JSON text.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

impl ToolCall {
    fn to_wire(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "type": "function",
            "function": {"name": self.name, "arguments": self.arguments},
        })
    }
}

/// How a streamed reply ended, beside its text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub usage: Option<Usage>,
    pub calls: Vec<ToolCall>,
    /// What the model reasoned before it answered, when the server sends it.
    pub thought: String,
}

/// Plain text, or the parts array multimodal messages need.
#[derive(Serialize)]
#[serde(untagged)]
enum Content<'a> {
    Text(&'a str),
    Parts(Vec<Value>),
}

impl<'a> Content<'a> {
    fn new(text: &'a str, attached: &[Value]) -> Self {
        if attached.is_empty() {
            return Content::Text(text);
        }
        let mut parts = vec![serde_json::json!({"type": "text", "text": text})];
        parts.extend_from_slice(attached);
        Content::Parts(parts)
    }
}

/// Speaker of a conversation-history message. Deserializes from the
/// studio's lowercase wire values (`"user"` / `"assistant"`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
    /// The result of a tool call.
    Tool,
}

/// One prior conversation turn, as received from the studio command wire.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
pub struct HistoryMsg {
    pub role: Role,
    pub content: String,
    /// Images and audio, as OpenAI content parts.
    #[serde(default)]
    pub parts: Vec<Value>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub tool_call_id: Option<String>,
}

/// What a turn carries beyond its text.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    pub parts: Vec<Value>,
    /// `None` leaves the model's default.
    pub thinking: Option<bool>,
    /// `temperature`, `top_p` and the like, sent as they are.
    pub sampling: serde_json::Map<String, Value>,
    /// Definitions of the tools the model may ask for.
    pub tools: Vec<Value>,
}

#[derive(Serialize)]
struct EmbedRequest<'a> {
    model: &'a str,
    input: &'a str,
}

fn build_messages<'a>(system: Option<&'a str>, prompt: &'a str) -> Vec<Message<'a>> {
    let mut messages = Vec::new();
    if let Some(system) = system {
        messages.push(Message::new("system", Content::Text(system)));
    }
    messages.push(Message::new("user", Content::Text(prompt)));
    messages
}

/// Like `build_messages`, but resends prior conversation turns between the
/// optional system prompt and the new prompt:
/// `[system?, history..., user prompt]`. With nothing new to say (a tool has
/// just answered) the history is all there is.
fn build_messages_with_history<'a>(
    system: Option<&'a str>,
    history: &'a [HistoryMsg],
    prompt: &'a str,
    attached: &[Value],
) -> Vec<Message<'a>> {
    let mut messages = Vec::new();
    if let Some(system) = system {
        messages.push(Message::new("system", Content::Text(system)));
    }
    for msg in history {
        let role = match msg.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };
        messages.push(Message {
            tool_calls: msg.tool_calls.iter().map(ToolCall::to_wire).collect(),
            tool_call_id: msg.tool_call_id.as_deref(),
            ..Message::new(role, Content::new(&msg.content, &msg.parts))
        });
    }
    if !prompt.is_empty() || !attached.is_empty() {
        messages.push(Message::new("user", Content::new(prompt, attached)));
    }
    messages
}

/// The address to connect to for a server listening on `host`. A wildcard
/// is not connectable everywhere (Windows refuses it), so it means loopback.
pub fn client_host(host: &str) -> &str {
    match host {
        "0.0.0.0" => "127.0.0.1",
        "::" => "::1",
        _ => host,
    }
}

fn url(host: &str, port: u16, path: &str) -> String {
    let host = client_host(host);
    if host.contains(':') {
        format!("http://[{host}]:{port}{path}")
    } else {
        format!("http://{host}:{port}{path}")
    }
}

/// The reply of a chat request, or why there is none: unreachable, or the
/// server's own reason for refusing.
fn accepted(
    sent: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut response =
        sent.map_err(|e| format!("{e} (is the server running? try: lmkit start)"))?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.body_mut().read_json::<Value>().ok();
    let why = body
        .as_ref()
        .and_then(|b| b.pointer("/error/message"))
        .and_then(Value::as_str)
        .unwrap_or("the server gave no reason");
    Err(format!("{why} (HTTP {})", status.as_u16()))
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
    let url = url(host, port, "/v1/chat/completions");
    let request = ureq::post(&url).config().http_status_as_error(false);
    let body = accepted(request.build().send_json(&ChatRequest {
        model,
        messages: build_messages(system, prompt),
        max_tokens,
        stream: None,
        stream_options: None,
        reasoning_effort: None,
        sampling: Default::default(),
        tools: Vec::new(),
    }))?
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
    let url = url(host, port, "/v1/chat/completions");
    let request = ureq::post(&url).config().http_status_as_error(false);
    let response = accepted(request.build().send_json(&ChatRequest {
        model,
        messages: build_messages(system, prompt),
        max_tokens,
        stream: Some(true),
        stream_options: None,
        reasoning_effort: None,
        sampling: Default::default(),
        tools: Vec::new(),
    }))?;
    let mut reader = BufReader::new(response.into_body().into_reader());
    sse_loop(&mut reader, out).map(|_| ())
}

/// Like `chat_stream`, but resends prior conversation turns so the model
/// keeps context. Writes each token to `out` as it arrives; same error
/// contract as `chat_stream`.
#[allow(clippy::too_many_arguments)]
pub fn chat_stream_with_history(
    host: &str,
    port: u16,
    model: &str,
    history: &[HistoryMsg],
    prompt: &str,
    system: Option<&str>,
    max_tokens: Option<u32>,
    extras: &Extras,
    out: &mut dyn Write,
) -> Result<Reply, String> {
    let url = url(host, port, "/v1/chat/completions");
    // Per-call agent applying STREAM_READ_TIMEOUT to each transport read.
    // Only this history-streaming path carries the timeout; the CLI's
    // `chat`/`chat_stream`/`serve` keep ureq's defaults (frozen behavior).
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_per_read(Some(STREAM_READ_TIMEOUT))
            .http_status_as_error(false)
            .build(),
    );
    let response = accepted(agent.post(&url).send_json(&ChatRequest {
        model,
        messages: build_messages_with_history(system, history, prompt, &extras.parts),
        max_tokens,
        stream: Some(true),
        stream_options: Some(StreamOptions {
            include_usage: true,
        }),
        reasoning_effort: extras.thinking.map(|on| if on { "high" } else { "none" }),
        sampling: extras.sampling.clone(),
        tools: extras.tools.clone(),
    }))?;
    let mut reader = BufReader::new(response.into_body().into_reader());
    sse_loop(&mut reader, out)
}

/// Send one chat turn, streamed or not, writing the result to `out`.
/// Shared by `lmkit chat` and the interactive REPL.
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

fn usage(payload: &str) -> Option<Usage> {
    let value: Value = serde_json::from_str(payload).ok()?;
    let count = |path: &str| value.pointer(path).and_then(Value::as_u64);
    Some(Usage {
        prompt_tokens: count("/usage/prompt_tokens")?,
        completion_tokens: count("/usage/completion_tokens")?,
        cached_tokens: count("/usage/prompt_tokens_details/cached_tokens").unwrap_or(0),
        reasoning_tokens: count("/usage/completion_tokens_details/reasoning_tokens").unwrap_or(0),
    })
}

/// Read an SSE stream, writing delta tokens to `out` until `[DONE]` or EOF.
/// Returns the usage chunk when the server sent one, and the tools asked for.
fn sse_loop(reader: &mut dyn BufRead, out: &mut dyn Write) -> Result<Reply, String> {
    let mut line = String::new();
    let mut reply = Reply::default();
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
        reply.usage = usage(payload).or(reply.usage);
        add_calls(payload, &mut reply.calls);
        reply.thought.extend(delta_thought(payload));
        if let Some(text) = delta_content(payload) {
            out.write_all(text.as_bytes())
                .map_err(|e| format!("failed to write output: {e}"))?;
            out.flush()
                .map_err(|e| format!("failed to write output: {e}"))?;
        }
    }
    Ok(reply)
}

/// Collect the tool calls of one delta; a later piece of a call with the same
/// index extends its arguments.
fn add_calls(payload: &str, calls: &mut Vec<ToolCall>) {
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return;
    };
    let Some(deltas) = value
        .pointer("/choices/0/delta/tool_calls")
        .and_then(Value::as_array)
    else {
        return;
    };
    for delta in deltas {
        let text = |path: &str| {
            delta
                .pointer(path)
                .and_then(Value::as_str)
                .unwrap_or_default()
        };
        let index = delta
            .get("index")
            .and_then(Value::as_u64)
            .map_or(calls.len(), |i| i as usize);
        match calls.get_mut(index) {
            Some(call) => call.arguments.push_str(text("/function/arguments")),
            None => calls.push(ToolCall {
                id: text("/id").to_string(),
                name: text("/function/name").to_string(),
                arguments: text("/function/arguments").to_string(),
            }),
        }
    }
}

/// Public for the fuzz target (`fuzz/fuzz_targets/sse_delta.rs`); behavior
/// unchanged.
pub fn delta_content(payload: &str) -> Option<String> {
    serde_json::from_str::<Value>(payload)
        .ok()?
        .pointer("/choices/0/delta/content")
        .and_then(Value::as_str)
        .map(String::from)
}

/// The reasoning piece of a delta: servers name it `reasoning_content` or
/// `reasoning`.
pub fn delta_thought(payload: &str) -> Option<String> {
    let value = serde_json::from_str::<Value>(payload).ok()?;
    ["reasoning_content", "reasoning"]
        .iter()
        .find_map(|key| value.pointer(&format!("/choices/0/delta/{key}")))
        .and_then(Value::as_str)
        .map(String::from)
}

/// GET /v1/models; returns model ids/names.
pub fn models(host: &str, port: u16) -> Result<Vec<String>, String> {
    let url = url(host, port, "/v1/models");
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
    let url = url(host, port, "/v1/embeddings");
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
///
/// The deadline is checked BEFORE the probe: on some runners the first
/// connect to a closed port is delayed past the whole timeout (EDR /
/// firewall inspection), and a check-after-probe loop would exit on its
/// first iteration without ever reaching the sleep — a real execution
/// pattern the coverage gate must see. For every `timeout > 0` (all
/// reachable inputs) the two orders are identical; at `timeout <= 0` this
/// returns Err immediately instead of making one probe attempt.
pub fn wait_ready(host: &str, port: u16, timeout: Duration) -> Result<(), String> {
    let url = url(host, port, "/v1/models");
    let deadline = Instant::now() + timeout;
    loop {
        if Instant::now() >= deadline {
            return Err(format!("server not ready within {}s", timeout.as_secs()));
        }
        if ureq::get(&url).call().is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Like `supervisor::passthrough`, but captures stdout instead of inheriting
/// stdio, so the caller gets the binary's output as a string. Spawn failure
/// keeps `passthrough`'s contract; a non-zero exit reports the code and the
/// trimmed stderr.
pub fn passthrough_capture(bin: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(bin)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run `{bin}`: {e}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "`{bin} {}` failed (code {}): {}",
        args.join(" "),
        output.status.code().unwrap_or(-1),
        stderr.trim_end()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_is_asked_for_only_when_chosen() {
        for (thinking, effort) in [(Some(true), "high"), (Some(false), "none")] {
            let (port, handle) = spawn_sse_server(&["ok"]);
            let extras = Extras {
                parts: Vec::new(),
                thinking,
                sampling: Default::default(),
                tools: Vec::new(),
            };
            let mut out = Collector::default();
            chat_stream_with_history(
                "127.0.0.1",
                port,
                "m",
                &[],
                "q",
                None,
                None,
                &extras,
                &mut out,
            )
            .unwrap();
            let request: String = handle.join().unwrap().split_whitespace().collect();
            assert!(
                request.contains(&format!(r#""reasoning_effort":"{effort}""#)),
                "{request}"
            );
        }
    }

    #[test]
    fn attachments_follow_the_text_as_content_parts() {
        let part = serde_json::json!({"type": "image_url"});
        let content = |parts: &[Value]| serde_json::to_value(Content::new("hi", parts)).unwrap();
        assert_eq!(content(&[]), serde_json::json!("hi"));
        assert_eq!(
            content(std::slice::from_ref(&part)),
            serde_json::json!([{"type": "text", "text": "hi"}, part])
        );
    }
    use crate::test_io::{FailingReader, FailingWriter, spawn_json_server};

    #[test]
    fn a_wildcard_listen_address_connects_to_loopback() {
        assert_eq!(url("0.0.0.0", 1, "/v1"), "http://127.0.0.1:1/v1");
        assert_eq!(url("::", 1, "/v1"), "http://[::1]:1/v1");
        assert_eq!(url("example", 1, "/v1"), "http://example:1/v1");
    }

    #[test]
    fn chat_request_serializes_openai_shape() {
        let req = ChatRequest {
            model: "m.litertlm",
            messages: build_messages(Some("be brief"), "Hi"),
            max_tokens: None,
            stream: None,
            stream_options: None,
            reasoning_effort: None,
            sampling: Default::default(),
            tools: Vec::new(),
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
            stream_options: None,
            reasoning_effort: None,
            sampling: serde_json::Map::from_iter([("top_k".to_string(), Value::from(4))]),
            tools: Vec::new(),
        };
        let value = serde_json::to_value(&req).unwrap();
        // Sampling settings sit beside the other fields.
        assert_eq!(value["top_k"], 4);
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
    fn delta_thought_reads_both_server_spellings() {
        let a = r#"{"choices":[{"delta":{"reasoning_content":"hm"}}]}"#;
        let b = r#"{"choices":[{"delta":{"reasoning":"ok"}}]}"#;
        assert_eq!(delta_thought(a), Some("hm".into()));
        assert_eq!(delta_thought(b), Some("ok".into()));
        assert_eq!(
            delta_thought(r#"{"choices":[{"delta":{"content":"x"}}]}"#),
            None
        );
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

    #[test]
    fn history_messages_serialize_in_order() {
        // system first, then history (user/assistant alternating), then the
        // new prompt — pinned as the serialized messages array.
        let history = vec![
            HistoryMsg {
                role: Role::User,
                content: "q1".into(),
                parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            },
            HistoryMsg {
                role: Role::Assistant,
                content: "a1".into(),
                parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            },
        ];
        let messages = build_messages_with_history(Some("be brief"), &history, "q2", &[]);
        let value = serde_json::to_value(messages).unwrap();
        assert_eq!(value[0]["role"], "system");
        assert_eq!(value[1]["role"], "user");
        assert_eq!(value[1]["content"], "q1");
        assert_eq!(value[2]["role"], "assistant");
        assert_eq!(value[2]["content"], "a1");
        assert_eq!(value[3]["role"], "user");
        assert_eq!(value[3]["content"], "q2");
        assert_eq!(value.as_array().unwrap().len(), 4);
    }

    #[test]
    fn history_without_system_or_history_matches_plain_shape() {
        let messages = build_messages_with_history(None, &[], "Hi", &[]);
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].role, "user");
    }

    // The 100%-functions gate counts lmkit-core, and the CLI tests in the
    // gate scope never call chat_stream_with_history (CLI is frozen) — so
    // the CORE tests must exercise it directly. Mini SSE server (std only,
    // test-only): bind 127.0.0.1:0, accept one connection, read the request,
    // write a raw scripted HTTP response, exit the thread.

    /// In-memory write sink for tests.
    #[derive(Default)]
    struct Collector(Vec<u8>);

    impl Write for Collector {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// One-shot SSE server on an ephemeral port: accepts a single connection,
    /// drains the request (the join handle resolves to the captured request
    /// body), and replies with one `data:` line per token followed by
    /// `data: [DONE]`. The thread exits after serving once.
    fn spawn_sse_server(tokens: &[&'static str]) -> (u16, std::thread::JoinHandle<String>) {
        use std::io::Read;
        use std::net::TcpListener;

        const HEADER_SEP: &[u8] = b"\r\n\r\n";
        // Copy into an owned Vec so the spawned thread can own it.
        let tokens = tokens.to_vec();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            // Watchdog: if no client connects within ~10s — e.g. a mutant
            // that skips the request entirely — fail the mock thread
            // instead of blocking join() forever, so the suite fails FAST
            // on such mutants instead of timing out.
            listener.set_nonblocking(true).unwrap();
            let mut accepted = None;
            for _ in 0..500 {
                if let Ok((stream, _)) = listener.accept() {
                    accepted = Some(stream);
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let mut stream = accepted.expect("test SSE server: no client connected within 10s");
            // macOS lets an accepted socket inherit the listener's
            // non-blocking flag: put the stream back to blocking, or the
            // drain reads below fail with WouldBlock instead of waiting
            // for data.
            stream.set_nonblocking(false).unwrap();
            // Drain the request: headers, then Content-Length bytes of body.
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = buf.windows(HEADER_SEP.len()).position(|w| w == HEADER_SEP) {
                    break pos + HEADER_SEP.len();
                }
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0, "client closed before end of headers");
                buf.extend_from_slice(&chunk[..n]);
            };
            let head = String::from_utf8_lossy(&buf[..header_end]);
            let content_length: usize = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse().ok())
                .unwrap_or(0);
            let mut request = Vec::new();
            let mut body_len = buf.len() - header_end;
            request.extend_from_slice(&buf[header_end..]);
            while body_len < content_length {
                let n = stream.read(&mut chunk).unwrap();
                assert!(n > 0, "client closed before end of body");
                request.extend_from_slice(&chunk[..n]);
                body_len += n;
            }
            let mut body = String::new();
            for token in tokens {
                body.push_str(&format!(
                    "data: {{\"choices\":[{{\"delta\":{{\"content\":\"{token}\"}}}}]}}\n"
                ));
            }
            body.push_str("data: [DONE]\n");
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
            String::from_utf8_lossy(&request).into_owned()
        });
        (port, handle)
    }

    #[test]
    fn the_usage_chunk_is_returned_and_adds_no_text() {
        let stream = "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}],\"usage\":null}\n\
                      data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3}}\n\
                      data: [DONE]\n";
        let mut out = Vec::new();
        let counted = sse_loop(&mut stream.as_bytes(), &mut out).unwrap();
        assert_eq!(out, b"a");
        assert_eq!(
            counted
                .usage
                .map(|u| (u.prompt_tokens, u.completion_tokens)),
            Some((12, 3))
        );
    }

    #[test]
    fn chat_stream_with_history_writes_tokens() {
        let (port, handle) = spawn_sse_server(&["Hel", "lo", "héllo🌍", "!"]);
        let history = vec![
            HistoryMsg {
                role: Role::User,
                content: "q1".into(),
                parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            },
            HistoryMsg {
                role: Role::Assistant,
                content: "a1".into(),
                parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            },
        ];
        let mut out = Collector::default();
        chat_stream_with_history(
            "127.0.0.1",
            port,
            "m",
            &history,
            "q2",
            Some("be brief"),
            None,
            &Extras::default(),
            &mut out,
        )
        .unwrap();
        let request = handle.join().unwrap();
        // Order + UTF-8 intact end to end.
        assert_eq!(String::from_utf8(out.0).unwrap(), "Hellohéllo🌍!");
        // History proven to ride the wire: the captured request body carries
        // the prior turns and the new prompt.
        assert!(request.contains("q1"));
        assert!(request.contains("a1"));
        assert!(request.contains("assistant"));
        assert!(request.contains("q2"));
    }

    /// Forces the mock server's multi-chunk body drain
    /// (`while body_len < content_length`) to iterate: the request body is
    /// ~32KB, far past the mock's 4096-byte chunk buffer, and `read()` caps
    /// each call at the buffer size — so the body cannot arrive in one read
    /// and the loop runs many times. Proves the drain loop (not just its
    /// zero-iteration exit) reassembles a split body correctly.
    #[test]
    fn gateway_body_split_across_reads() {
        let (port, handle) = spawn_sse_server(&["big", "-", "body", "!"]);
        // 60 turns of 500 chars: ~32KB of JSON on the wire.
        let turn = "x".repeat(500);
        let history: Vec<HistoryMsg> = (0..60)
            .map(|i| HistoryMsg {
                role: if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                },
                content: turn.clone(),
                parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: None,
            })
            .collect();
        let mut out = Collector::default();
        chat_stream_with_history(
            "127.0.0.1",
            port,
            "m",
            &history,
            "q",
            None,
            None,
            &Extras::default(),
            &mut out,
        )
        .unwrap();
        let request = handle.join().unwrap();
        // Stream completed; tokens concatenated exactly, as with a small body.
        assert_eq!(String::from_utf8(out.0).unwrap(), "big-body!");
        // The captured body is body-only (no headers) and exceeds 16KB, so
        // the drain loop necessarily ran more than once.
        assert!(
            request.len() > 16 * 1024,
            "request body only {} bytes; the loop never split",
            request.len()
        );
    }

    #[test]
    fn chat_stream_with_history_connection_refused_errors() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener); // guaranteed closed port
        let mut out = Collector::default();
        let err = chat_stream_with_history(
            "127.0.0.1",
            port,
            "m",
            &[],
            "Hi",
            None,
            None,
            &Extras::default(),
            &mut out,
        )
        .unwrap_err();
        assert!(err.contains("is the server running"));
    }

    // The non-streaming HTTP surface (chat / models / embed / send_turn)
    // and wait_ready, exercised against the one-shot JSON mock server:
    // each test pins what the function must hand BACK, so a body-swapping
    // mutant (Ok(""), Ok("xyzzy"), Ok(vec![]), Ok(Default)) fails on the
    // value, not on a shape.

    #[test]
    fn chat_returns_the_server_reply() {
        let (port, handle) = spawn_json_server(
            r#"{"choices":[{"message":{"content":"Hi from server"}}]}"#.to_string(),
        );
        let reply = chat("127.0.0.1", port, "m", "prompt", Some("be brief"), None).unwrap();
        assert_eq!(reply, "Hi from server");
        handle.join().unwrap();
    }

    #[test]
    fn chat_stream_writes_tokens() {
        let (port, handle) = spawn_sse_server(&["st", "ream"]);
        let mut out = Collector::default();
        chat_stream("127.0.0.1", port, "m", "prompt", None, None, &mut out).unwrap();
        assert_eq!(String::from_utf8(out.0).unwrap(), "stream");
        handle.join().unwrap();
    }

    /// One canned HTTP reply.
    fn refusing(reply: &'static str) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Read;
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            stream.write_all(reply.as_bytes()).unwrap();
            // Closing with request bytes unread resets the connection on
            // Windows, and the reply is lost.
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let _ = std::io::copy(&mut stream, &mut std::io::sink());
        });
        port
    }

    #[test]
    fn a_refused_chat_reports_the_servers_reason() {
        let port = refusing(
            "HTTP/1.1 500 X\r\nContent-Length: 33\r\n\r\n{\"error\":{\"message\":\"no decode\"}}",
        );
        let err = chat("127.0.0.1", port, "m", "hi", None, None).unwrap_err();
        assert_eq!(err, "no decode (HTTP 500)");
        let port = refusing("HTTP/1.1 404 X\r\nContent-Length: 0\r\n\r\n");
        let mut out = Vec::new();
        let err = chat_stream("127.0.0.1", port, "m", "hi", None, None, &mut out).unwrap_err();
        assert_eq!(err, "the server gave no reason (HTTP 404)");
    }

    #[test]
    fn send_turn_writes_either_way() {
        // Streaming: the SSE tokens, plus send_turn's trailing newline.
        let (port, handle) = spawn_sse_server(&["ok"]);
        let mut out = Collector::default();
        send_turn("127.0.0.1", port, "m", "p", None, None, true, &mut out).unwrap();
        assert_eq!(String::from_utf8(out.0).unwrap(), "ok\n");
        handle.join().unwrap();
        // Non-streaming: the chat reply + newline.
        let (port, handle) =
            spawn_json_server(r#"{"choices":[{"message":{"content":"plain"}}]}"#.to_string());
        let mut out = Collector::default();
        send_turn("127.0.0.1", port, "m", "p", None, None, false, &mut out).unwrap();
        assert_eq!(String::from_utf8(out.0).unwrap(), "plain\n");
        handle.join().unwrap();
    }

    #[test]
    fn models_returns_the_server_ids() {
        let (port, handle) =
            spawn_json_server(r#"{"data":[{"id":"a.litertlm"},{"id":"b.litertlm"}]}"#.to_string());
        assert_eq!(
            models("127.0.0.1", port).unwrap(),
            vec!["a.litertlm", "b.litertlm"]
        );
        handle.join().unwrap();
    }

    #[test]
    fn embed_returns_the_embedding() {
        let (port, handle) =
            spawn_json_server(r#"{"data":[{"embedding":[0.5,0.25]}]}"#.to_string());
        // embed() hands back the vector at /data/0/embedding, not the body.
        let value = embed("127.0.0.1", port, "m", "input").unwrap();
        assert_eq!(value[0].as_f64(), Some(0.5));
        assert_eq!(value[1].as_f64(), Some(0.25));
        handle.join().unwrap();
    }

    #[test]
    fn wait_ready_polls_until_the_deadline() {
        // Closed port: wait_ready must keep polling until the deadline and
        // only then report "not ready". The elapsed-time pin kills the
        // give-up-early mutants (an Ok(()) body, `-` in the deadline
        // arithmetic, `<` in the deadline check): they answer within
        // milliseconds, never giving a server about to come up its window.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener); // guaranteed closed port
        let timeout = Duration::from_millis(600);
        let start = Instant::now();
        let err = wait_ready("127.0.0.1", port, timeout).unwrap_err();
        assert!(err.contains("not ready"), "{err}");
        assert!(
            start.elapsed() >= timeout,
            "wait_ready gave up before the deadline"
        );
    }

    #[test]
    fn wait_ready_succeeds_when_the_server_answers() {
        let (port, handle) = spawn_json_server("{}".to_string());
        wait_ready("127.0.0.1", port, Duration::from_secs(5)).unwrap();
        handle.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn passthrough_capture_returns_stdout() {
        assert_eq!(
            passthrough_capture("/bin/echo", &["hello"]).unwrap(),
            "hello\n"
        );
    }

    #[cfg(windows)]
    #[test]
    fn passthrough_capture_returns_stdout() {
        let out = passthrough_capture("cmd", &["/C", "echo", "hello"]).unwrap();
        assert!(out.contains("hello"));
    }

    #[cfg(unix)]
    #[test]
    fn passthrough_capture_reports_failure() {
        // /usr/bin/false, not /bin/false: macOS ships no /bin/false.
        let err = passthrough_capture("/usr/bin/false", &[]).unwrap_err();
        assert!(err.contains("failed (code 1)"));
    }

    #[cfg(windows)]
    #[test]
    fn passthrough_capture_reports_failure() {
        let err = passthrough_capture("cmd", &["/C", "exit", "3"]).unwrap_err();
        assert!(err.contains("failed (code 3)"));
    }

    #[test]
    fn passthrough_capture_spawn_failure() {
        // Nonexistent absolute path: same spawn-failure contract as
        // supervisor::passthrough, on every platform.
        let err = passthrough_capture("/definitely/not/a/real/binary", &[]).unwrap_err();
        assert!(err.contains("cannot run"));
    }

    #[test]
    fn tool_calls_are_collected_and_answered() {
        let stream = [
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"sh","arguments":"{\"a\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"id":"c2","function":{"name":"ls","arguments":"{}"}}]}}]}"#,
            "data: not json",
            "data: [DONE]",
        ]
        .join("\n");
        let mut out = Collector::default();
        let reply = sse_loop(&mut stream.as_bytes(), &mut out).unwrap();
        let call = |id: &str, name: &str, arguments: &str| ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        };
        assert_eq!(
            reply.calls,
            [call("c1", "sh", r#"{"a":1}"#), call("c2", "ls", "{}")]
        );

        // The exchange goes back with the calls and their results, and no
        // new question.
        let said = |role, content: &str| HistoryMsg {
            role,
            content: content.into(),
            parts: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
        };
        let mut asked = said(Role::Assistant, "");
        asked.tool_calls = vec![reply.calls[0].clone()];
        let mut answer = said(Role::Tool, "done");
        answer.tool_call_id = Some("c1".into());
        let history = [said(Role::User, "go"), asked, answer];
        let sent =
            serde_json::to_value(build_messages_with_history(None, &history, "", &[])).unwrap();
        assert_eq!(sent.as_array().unwrap().len(), 3);
        assert_eq!(sent[1]["tool_calls"][0]["function"]["name"], "sh");
        assert_eq!(sent[1]["tool_calls"][0]["type"], "function");
        assert_eq!(
            (&sent[2]["role"], &sent[2]["tool_call_id"]),
            (&"tool".into(), &"c1".into())
        );
        assert!(sent[0].get("tool_calls").is_none());
    }
}
