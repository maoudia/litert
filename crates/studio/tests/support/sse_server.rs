//! Scripted SSE mock server for the chat-bridge tests: a real
//! `TcpListener` on an ephemeral port serving one scripted response per
//! connection. Same house pattern as the CLI mock server and the core
//! gateway test: bind before spawning, drain the request via
//! Content-Length, reply with Content-Length + `Connection: close` so
//! clients terminate deterministically, and join the thread on shutdown —
//! no leaked threads, no port races.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

/// The token list the default and abort scripts stream.
fn default_tokens() -> Vec<String> {
    vec!["Hel".into(), "lo".into(), "héllo🌍".into(), "!".into()]
}

/// What the server replies with on each connection.
pub enum Script {
    /// One `data: {"choices":[{"delta":{"content":"<tok>"}}]}` line per
    /// token, then `data: [DONE]`.
    Tokens(Vec<String>),
    /// Stream the first N of the default tokens, then drop the connection.
    /// The response declares the full scripted body length, so the client's
    /// content-length reader errors on the premature close instead of
    /// seeing a clean end.
    AbortAfter(usize),
    /// Serve a raw JSON body with `content-type: application/json` — the
    /// `/v1/models` shape for the chat-models tests.
    Json(&'static str),
    /// Stream this body as it is, as server-sent events.
    Raw(&'static str),
    /// Stream the first default token, pause `pause`, then stream the rest
    /// and `data: [DONE]`. The pause is a deterministic mid-stream window
    /// for the cancellation test: the client has one token in hand and is
    /// blocked on the next read when cancel lands.
    SlowPause(Duration),
}

impl Default for Script {
    fn default() -> Self {
        Script::Tokens(default_tokens())
    }
}

/// A running mock server on 127.0.0.1:0, or a guaranteed-closed endpoint
/// via [`SseServer::down`].
pub struct SseServer {
    addr: (String, u16),
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SseServer {
    /// Bind, then serve `script` on a background thread until shutdown.
    pub fn start(script: Script) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock SSE server");
        let port = listener.local_addr().expect("mock addr").port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                serve_one(stream, &script);
            }
        });
        Self {
            addr: ("127.0.0.1".into(), port),
            stop,
            handle: Some(handle),
        }
    }

    /// Bind a port and immediately drop the listener: a guaranteed-closed
    /// endpoint for "server not running" checks. No thread is spawned.
    pub fn down() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind dead port");
        let port = listener.local_addr().expect("dead addr").port();
        drop(listener);
        Self {
            addr: ("127.0.0.1".into(), port),
            stop: Arc::new(AtomicBool::new(true)),
            handle: None,
        }
    }

    /// The server's address.
    pub fn addr(&self) -> (String, u16) {
        (self.addr.0.clone(), self.addr.1)
    }

    /// Stop accepting and join the server thread.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblock the thread's accept() so it observes the stop flag.
        let _ = TcpStream::connect((self.addr.0.as_str(), self.addr.1));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for SseServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Serve one connection: drain the request, then reply per the script.
fn serve_one(mut stream: TcpStream, script: &Script) {
    // A bare probe connection (the reachability check in spawn_turn) sends
    // nothing and closes immediately: nothing to serve, keep accepting.
    if !drain_request(&mut stream) {
        return;
    }
    match script {
        Script::Tokens(tokens) => {
            let mut body = String::new();
            for token in tokens {
                push_token_line(&mut body, token);
            }
            body.push_str("data: [DONE]\n");
            write_head(&mut stream, "text/event-stream", body.len());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
        }
        Script::AbortAfter(count) => {
            // Declare the full default body but send only the first
            // `count` tokens, then drop: the client sees a truncated body
            // and its content-length reader errors on the premature close.
            let tokens = default_tokens();
            let mut declared = String::new();
            for token in &tokens {
                push_token_line(&mut declared, token);
            }
            declared.push_str("data: [DONE]\n");
            let mut sent = String::new();
            for token in tokens.iter().take(*count) {
                push_token_line(&mut sent, token);
            }
            write_head(&mut stream, "text/event-stream", declared.len());
            let _ = stream.write_all(sent.as_bytes());
            let _ = stream.flush();
            // stream drops here => FIN before the declared length.
        }
        Script::Raw(body) => {
            write_head(&mut stream, "text/event-stream", body.len());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
        }
        Script::Json(body) => {
            write_head(&mut stream, "application/json", body.len());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
        }
        Script::SlowPause(pause) => {
            // Declare the full default body, send the first token, pause,
            // then send the rest: the cancel test lands inside the pause.
            let tokens = default_tokens();
            let mut declared = String::new();
            for token in &tokens {
                push_token_line(&mut declared, token);
            }
            declared.push_str("data: [DONE]\n");
            write_head(&mut stream, "text/event-stream", declared.len());
            let mut first = String::new();
            push_token_line(&mut first, &tokens[0]);
            let _ = stream.write_all(first.as_bytes());
            let _ = stream.flush();
            std::thread::sleep(*pause);
            let mut rest = String::new();
            for token in &tokens[1..] {
                push_token_line(&mut rest, token);
            }
            rest.push_str("data: [DONE]\n");
            let _ = stream.write_all(rest.as_bytes());
            let _ = stream.flush();
        }
    }
}

/// Append one SSE delta line, JSON-escaping the token.
fn push_token_line(body: &mut String, token: &str) {
    let payload = serde_json::json!({"choices": [{"delta": {"content": token}}]});
    body.push_str("data: ");
    body.push_str(&payload.to_string());
    body.push('\n');
}

fn write_head(stream: &mut TcpStream, content_type: &str, body_len: usize) {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(head.as_bytes());
}

/// Read the request: headers, then Content-Length bytes of body, so the
/// client never blocks on a full send buffer. Returns false when the
/// client closed without sending a full request (probe connections):
/// nothing to serve then.
fn drain_request(stream: &mut TcpStream) -> bool {
    const HEADER_SEP: &[u8] = b"\r\n\r\n";
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(HEADER_SEP.len()).position(|w| w == HEADER_SEP) {
            break pos + HEADER_SEP.len();
        }
        let Ok(n) = stream.read(&mut chunk) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]);
    let content_length: usize = head
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.trim().parse().ok())
        .unwrap_or(0);
    let mut body_len = buf.len() - header_end;
    while body_len < content_length {
        let Ok(n) = stream.read(&mut chunk) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        body_len += n;
    }
    true
}
