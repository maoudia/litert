//! Streaming chat bridge: worker thread + `std::sync::mpsc` into an
//! injectable [`Emitter`], proven headlessly before any UI consumes it.
//! The wire contract is pinned here (Task 3 mirrors it in TypeScript):
//! [`ChatEvent`] serializes with `tag = "kind"` on the `"lmkit://chat"`
//! channel, and [`ChatRequest`] arrives as `{prompt, history}`.

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, mpsc};

use lmkit_core::domain::model::{resolve_model, with_backend};
use lmkit_core::openai::{HistoryMsg, chat_stream_with_history};
use lmkit_core::{config, supervisor};
use tauri::Emitter as _;

/// The Tauri event channel the frontend listens on (pinned wire contract).
pub const CHAT_CHANNEL: &str = "lmkit://chat";

/// One event of a streamed chat turn. The serde shape is pinned
/// (Task 3 mirrors it in TypeScript): `{"kind":"token","turn":N,"text":"..."}`,
/// `{"kind":"done","turn":N}`, `{"kind":"error","turn":N,"message":"..."}`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChatEvent {
    Token { turn: u32, text: String },
    Done { turn: u32 },
    Error { turn: u32, message: String },
}

/// Sink for [`ChatEvent`]s. The bridge emits from a worker thread, so the
/// trait must be `Send + Sync`; [`TauriEmitter`] is the production
/// implementation, tests inject a collector.
pub trait Emitter: Send + Sync {
    fn emit(&self, event: ChatEvent);
}

/// One chat request as it arrives on the command wire:
/// `{"prompt": "...", "history": [{"role": "user"|"assistant", "content": "..."}]}`.
/// The M3 wire is prompt+history only — no model picker yet (M4); system
/// and max_tokens come from config.toml server-side. Do NOT add fields
/// nobody sends.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct ChatRequest {
    pub prompt: String,
    pub history: Vec<HistoryMsg>,
}

/// Everything `chat_stream_with_history` needs, resolved from config/env/request.
#[derive(Debug, Clone)]
pub struct ResolvedTurn {
    pub host: String,
    pub port: u16,
    pub model: String,
    pub system: Option<String>,
    pub max_tokens: Option<u32>,
}

/// Chat commands with the environment-derived values injected, so tests
/// never mutate process env: `state_dir` holds config/pid state and
/// `env_model` stands in for `$LITERT_LM_MODEL`.
pub struct ChatCmds {
    pub state_dir: PathBuf,
    pub env_model: Option<String>,
}

impl ChatCmds {
    /// Live instance from the real environment.
    pub fn live() -> Result<Self, String> {
        Ok(Self {
            state_dir: supervisor::state_dir()?,
            env_model: std::env::var("LITERT_LM_MODEL").ok(),
        })
    }

    /// Resolves host/port (config.toml, DEFAULT_HOST/DEFAULT_PORT fallbacks),
    /// model = `with_backend(resolve_model(req_model, env_model, cfg.model,
    /// host, port)?, cfg.backend)`, system/max_tokens from cfg. Core's
    /// `resolve_model` precedence is explicit > env > config >
    /// single-registered-model — the last is a server query that can Err
    /// ("no model" / server unreachable), and that Err propagates.
    pub fn effective(&self, req_model: Option<&str>) -> Result<ResolvedTurn, String> {
        let cfg = config::load(&config::path(&self.state_dir))?;
        let host = cfg
            .host
            .unwrap_or_else(|| supervisor::DEFAULT_HOST.to_string());
        let port = cfg.port.unwrap_or(supervisor::DEFAULT_PORT);
        let model = resolve_model(
            req_model,
            self.env_model.as_deref(),
            cfg.model.as_deref(),
            &host,
            port,
        )?;
        Ok(ResolvedTurn {
            host,
            port,
            model: with_backend(&model, cfg.backend.as_deref()),
            system: cfg.system,
            max_tokens: cfg.max_tokens,
        })
    }
}

/// Production [`Emitter`]: forwards events to the frontend on the pinned
/// channel via the Tauri event system. Compiled in this task; Task 3 wires
/// it into the chat command.
pub struct TauriEmitter(pub tauri::AppHandle);

impl Emitter for TauriEmitter {
    fn emit(&self, event: ChatEvent) {
        // A failed emit (no window listening yet) must not kill the bridge.
        let _ = self.0.emit(CHAT_CHANNEL, event);
    }
}

/// `io::Write` adapter turning each written chunk into a `Token` event on
/// the bridge's channel. A send failure becomes `BrokenPipe` so
/// `chat_stream` aborts instead of spinning against a dead consumer.
struct TokenWriter {
    tx: mpsc::Sender<ChatEvent>,
    turn: u32,
}

impl Write for TokenWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // The SSE layer calls write() once per complete UTF-8 token string,
        // so the lossy conversion never corrupts here.
        let text = String::from_utf8_lossy(buf);
        self.tx
            .send(ChatEvent::Token {
                turn: self.turn,
                text: text.into_owned(),
            })
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "chat event channel closed"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Drives chat turns: one [`ChatBridge::spawn_turn`] per user message, with
/// events flowing producer → channel → consumer → [`Emitter`]. A single
/// mpsc channel guarantees ordering, and `Done` is only emitted when the
/// turn saw no `Error`.
pub struct ChatBridge {
    next: AtomicU32,
}

impl ChatBridge {
    pub fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
        }
    }

    /// Pre-check (host:port reachable), then spawn producer+consumer
    /// threads. Returns the turn id; `Err` => nothing was spawned.
    pub fn spawn_turn(
        &self,
        emitter: Arc<dyn Emitter>,
        turn_target: &ResolvedTurn,
        prompt: &str,
        history: &[HistoryMsg],
    ) -> Result<u32, String> {
        if !supervisor::port_open(&turn_target.host, turn_target.port) {
            return Err(format!(
                "server not running ({}:{}) — start it in the Server view",
                turn_target.host, turn_target.port
            ));
        }
        let turn = self.next.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel::<ChatEvent>();
        let producer_tx = tx.clone();
        let target = turn_target.clone();
        let history = history.to_vec();
        let prompt = prompt.to_string();
        // Producer: streams the turn into the channel as tokens arrive; on
        // stream error, sends Error so the consumer never emits Done.
        std::thread::spawn(move || {
            let mut writer = TokenWriter { tx, turn };
            let result = chat_stream_with_history(
                &target.host,
                target.port,
                &target.model,
                &history,
                &prompt,
                target.system.as_deref(),
                target.max_tokens,
                &mut writer,
            );
            if let Err(message) = result {
                // Best effort: a send failure only means the consumer —
                // and the UI behind it — is already gone.
                let _ = producer_tx.send(ChatEvent::Error { turn, message });
            }
            // writer + producer_tx drop here => the channel closes.
        });
        // Consumer: re-emits in channel order; Done only when no Error was
        // seen (Done never follows Error).
        std::thread::spawn(move || {
            let mut saw_error = false;
            while let Ok(event) = rx.recv() {
                if matches!(event, ChatEvent::Error { .. }) {
                    saw_error = true;
                }
                emitter.emit(event);
            }
            if !saw_error {
                emitter.emit(ChatEvent::Done { turn });
            }
        });
        Ok(turn)
    }
}

impl Default for ChatBridge {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_event_wire_shapes_are_pinned() {
        let token = serde_json::to_value(ChatEvent::Token {
            turn: 0,
            text: "x".into(),
        })
        .unwrap();
        assert_eq!(
            token,
            serde_json::json!({"kind": "token", "turn": 0, "text": "x"})
        );
        let done = serde_json::to_value(ChatEvent::Done { turn: 0 }).unwrap();
        assert_eq!(done, serde_json::json!({"kind": "done", "turn": 0}));
        let error = serde_json::to_value(ChatEvent::Error {
            turn: 0,
            message: "m".into(),
        })
        .unwrap();
        assert_eq!(
            error,
            serde_json::json!({"kind": "error", "turn": 0, "message": "m"})
        );
    }
}
