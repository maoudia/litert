//! Streaming chat bridge: worker thread + `std::sync::mpsc` into an
//! injectable [`Emitter`], proven headlessly before any UI consumes it.
//! [`ChatEvent`] serializes with `tag = "kind"`, and [`ChatRequest`]
//! carries `{prompt, history, model}`.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Instant;

use lmkit_core::domain::model::{resolve_model, with_backend};
use lmkit_core::openai::{Extras, HistoryMsg, Reply, ToolCall, chat_stream_with_history};
use lmkit_core::{config, supervisor};

/// One event of a streamed chat turn. The serde shape is pinned
/// (Task 3 mirrors it in TypeScript): `{"kind":"token","turn":N,"text":"..."}`,
/// `{"kind":"done","turn":N}`, `{"kind":"error","turn":N,"message":"..."}`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ChatEvent {
    Token {
        turn: u32,
        text: String,
    },
    Usage {
        turn: u32,
        record: crate::stats::Record,
    },
    /// What the model reasoned, once the stream has ended.
    Thought {
        turn: u32,
        text: String,
    },
    /// The model asks to run these before it can go on.
    Calls {
        turn: u32,
        calls: Vec<ToolCall>,
    },
    Done {
        turn: u32,
    },
    Error {
        turn: u32,
        message: String,
    },
}

/// Sink for [`ChatEvent`]s. The bridge emits from a worker thread, so the
/// trait must be `Send + Sync`; the GPUI shell delivers events into the
/// chat view, tests inject a collector.
pub trait Emitter: Send + Sync {
    fn emit(&self, event: ChatEvent);
}

/// One chat request as it arrives on the command wire:
/// `{"prompt": "...", "history": [...], "model": "..."}`. `model` is the
/// M4 model picker's override and a nullable wire field: absent or null
/// => None, and the turn resolves the model from env/config as before.
/// System and max_tokens come from config.toml server-side. Do NOT add
/// fields nobody sends.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct ChatRequest {
    pub prompt: String,
    pub history: Vec<HistoryMsg>,
    pub model: Option<String>,
    /// Optional per-request system prompt; wins over config.toml `system`.
    #[serde(default)]
    pub system: Option<String>,
}

/// Everything `chat_stream_with_history` needs, resolved from config/env/request.
#[derive(Debug, Clone)]
pub struct ResolvedTurn {
    pub host: String,
    pub port: u16,
    pub model: String,
    pub system: Option<String>,
    pub max_tokens: Option<u32>,
    /// Where to record the turn's usage; `None` records nothing.
    pub stats: Option<PathBuf>,
    pub thinking: Option<bool>,
    /// Sampling settings of the model, sent with the message.
    pub sampling: serde_json::Map<String, serde_json::Value>,
    /// Definitions of the tools offered to the model.
    pub tools: Vec<serde_json::Value>,
}

/// Chat commands with the environment-derived values injected, so tests
/// never mutate process env: `state_dir` holds config/pid state and
/// `env_model` stands in for `$LITERT_LM_MODEL`.
#[derive(Clone, Debug)]
pub struct ChatCmds {
    pub state_dir: PathBuf,
    pub env_model: Option<String>,
}

impl ChatCmds {
    /// host/port from config.toml with DEFAULT_HOST/DEFAULT_PORT
    /// fallbacks — NO model resolution, so the server's model list works
    /// before any model is registered.
    pub fn addr(&self) -> Result<(String, u16), String> {
        let cfg = config::load(&config::path(&self.state_dir))?;
        let host = cfg
            .host
            .unwrap_or_else(|| supervisor::DEFAULT_HOST.to_string());
        let port = cfg.port.unwrap_or(supervisor::DEFAULT_PORT);
        Ok((host, port))
    }

    /// Resolves host/port via [`ChatCmds::addr`], model =
    /// `with_backend(resolve_model(req_model, env_model, cfg.model,
    /// host, port)?, cfg.backend)`, system/max_tokens from cfg. Core's
    /// `resolve_model` precedence is explicit > env > config >
    /// single-registered-model — the last is a server query that can Err
    /// ("no model" / server unreachable), and that Err propagates.
    pub fn effective(&self, req_model: Option<&str>) -> Result<ResolvedTurn, String> {
        self.effective_with_system(req_model, None)
    }

    /// Like [`ChatCmds::effective`] with an optional per-request system
    /// prompt overriding config.toml `system`.
    pub fn effective_with_system(
        &self,
        req_model: Option<&str>,
        req_system: Option<&str>,
    ) -> Result<ResolvedTurn, String> {
        let (host, port) = self.addr()?;
        let cfg = config::load(&config::path(&self.state_dir))?;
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
            // A picked spec ("id,npu") already names its backend.
            model: if model.contains(',') {
                model
            } else {
                with_backend(&model, cfg.backend.as_deref())
            },
            system: req_system.map(str::to_string).or(cfg.system),
            max_tokens: cfg.max_tokens,
            stats: Some(crate::stats::file(&self.state_dir)),
            thinking: None,
            sampling: Default::default(),
            tools: Vec::new(),
        })
    }
}

/// `io::Write` adapter turning each written chunk into a `Token` event on
/// the bridge's channel. A send failure becomes `BrokenPipe` so
/// `chat_stream` aborts instead of spinning against a dead consumer. The
/// turn's cancel flag is checked per write: once set, the stream aborts
/// at the next token boundary with `BrokenPipe` (the producer turns that
/// into a silent channel close — see `ChatBridge::spawn_turn`).
struct TokenWriter {
    tx: mpsc::Sender<ChatEvent>,
    turn: u32,
    cancel: Arc<AtomicBool>,
    first_token: Option<Instant>,
}

impl Write for TokenWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "turn cancelled"));
        }
        self.first_token.get_or_insert_with(Instant::now);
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

/// The event that closes a finished stream, if any; `turn` is stamped on by
/// the caller. `timing` is (first token, total) in milliseconds.
fn outcome(
    result: std::thread::Result<Result<Reply, String>>,
    cancelled: bool,
    target: &ResolvedTurn,
    (first_token_ms, total_ms): (u64, u64),
) -> Option<ChatEvent> {
    let error = |message| Some(ChatEvent::Error { turn: 0, message });
    match result {
        // User cancel: the writer aborted the stream with BrokenPipe. Close
        // silently — no Error event.
        Ok(Err(_)) if cancelled => None,
        // A real stream error: surface it; Done never follows Error.
        Ok(Err(message)) => error(message),
        Ok(Ok(reply)) => reply.usage.map(|usage| ChatEvent::Usage {
            turn: 0,
            record: crate::stats::Record {
                at: crate::stats::now(),
                model: target.model.clone(),
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                cached_tokens: usage.cached_tokens,
                reasoning_tokens: usage.reasoning_tokens,
                first_token_ms,
                total_ms,
            },
        }),
        // Panic inside the stream call: Error, never a silent Done.
        Err(_) => error("internal error".into()),
    }
}

type Cancels = Mutex<HashMap<u32, Arc<AtomicBool>>>;

fn lock(cancels: &Cancels) -> MutexGuard<'_, HashMap<u32, Arc<AtomicBool>>> {
    cancels.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Drives chat turns: one [`ChatBridge::spawn_turn`] per user message, with
/// events flowing producer → channel → consumer → [`Emitter`]. A single
/// mpsc channel guarantees ordering, and `Done` is only emitted when the
/// turn saw no `Error`. Each turn also registers a cancel flag so
/// [`ChatBridge::cancel_turn`] can abort a running stream.
pub struct ChatBridge {
    next: AtomicU32,
    /// Per-turn cancel flags, keyed by turn id. The entry goes in when the
    /// turn spawns and out when its producer finishes, so cancelling an
    /// unknown or already-finished turn finds nothing and returns false.
    /// Arc-shared so the producer thread can remove its own entry.
    cancels: Arc<Mutex<HashMap<u32, Arc<AtomicBool>>>>,
}

impl ChatBridge {
    pub fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
            cancels: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// The cancel registry, tolerating a poisoned lock: a cancel path must
    /// never panic, even if a producer ever panicked while holding it.
    fn registry(&self) -> MutexGuard<'_, HashMap<u32, Arc<AtomicBool>>> {
        lock(&self.cancels)
    }

    /// Cancel a running turn: sets its producer's flag so the stream
    /// aborts at the next token boundary and the turn ends with `Done`
    /// (the partial text is kept). Returns true if the flag was armed by
    /// this call; unknown or already-finished turns have no entry, so they
    /// return false without panicking.
    pub fn cancel_turn(&self, turn: u32) -> bool {
        match self.registry().get(&turn) {
            Some(flag) => {
                flag.store(true, Ordering::SeqCst);
                true
            }
            None => false,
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
        parts: Vec<serde_json::Value>,
    ) -> Result<u32, String> {
        if !supervisor::port_open(&turn_target.host, turn_target.port) {
            return Err(format!(
                "server not running ({}:{}) — start it in the Server view",
                turn_target.host, turn_target.port
            ));
        }
        let turn = self.next.fetch_add(1, Ordering::SeqCst);
        let cancel = Arc::new(AtomicBool::new(false));
        self.registry().insert(turn, Arc::clone(&cancel));
        let (tx, rx) = mpsc::channel::<ChatEvent>();
        let producer_tx = tx.clone();
        let registry = Arc::clone(&self.cancels);
        let target = turn_target.clone();
        let history = history.to_vec();
        let prompt = prompt.to_string();
        // Producer: streams the turn into the channel as tokens arrive. A
        // real stream error sends Error (the consumer then never emits
        // Done); a user cancel closes the channel SILENTLY so the consumer
        // emits Done and the UI keeps the partial text; a panic inside the
        // stream call surfaces as Error{"internal error"} — never a
        // silent Done.
        std::thread::spawn(move || {
            let mut writer = TokenWriter {
                tx,
                turn,
                cancel: Arc::clone(&cancel),
                first_token: None,
            };
            let started = Instant::now();
            // catch_unwind: a panic must become an Error event, not a
            // silent channel close (which the consumer reads as Done).
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                chat_stream_with_history(
                    &target.host,
                    target.port,
                    &target.model,
                    &history,
                    &prompt,
                    target.system.as_deref(),
                    target.max_tokens,
                    &Extras {
                        parts,
                        thinking: target.thinking,
                        sampling: target.sampling.clone(),
                        tools: target.tools.clone(),
                    },
                    &mut writer,
                )
            }));
            let ms = |until: Instant| until.duration_since(started).as_millis() as u64;
            let end = Instant::now();
            let timing = (ms(writer.first_token.unwrap_or(end)), ms(end));
            if let Ok(Ok(reply)) = &result
                && !reply.thought.is_empty()
            {
                let text = reply.thought.clone();
                let _ = producer_tx.send(ChatEvent::Thought { turn, text });
            }
            // The calls go first, so the counts land on the same message.
            if let Ok(Ok(reply)) = &result
                && !reply.calls.is_empty()
            {
                let calls = reply.calls.clone();
                let _ = producer_tx.send(ChatEvent::Calls { turn, calls });
            }
            if let Some(event) = outcome(result, cancel.load(Ordering::SeqCst), &target, timing) {
                // Best effort: a send failure only means the consumer — and
                // the UI behind it — is already gone.
                if let ChatEvent::Usage { record, .. } = &event
                    && let Some(file) = &target.stats
                {
                    crate::stats::append(file, record);
                }
                let _ = producer_tx.send(event.stamped(turn));
            }
            // Registry lifecycle: the entry leaves with the producer, so a
            // later cancel of this finished turn finds nothing.
            lock(&registry).remove(&turn);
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

impl ChatEvent {
    fn stamped(mut self, id: u32) -> Self {
        match &mut self {
            ChatEvent::Token { turn, .. }
            | ChatEvent::Usage { turn, .. }
            | ChatEvent::Thought { turn, .. }
            | ChatEvent::Calls { turn, .. }
            | ChatEvent::Done { turn }
            | ChatEvent::Error { turn, .. } => *turn = id,
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_stream_closes_with_usage_an_error_or_nothing() {
        let target = ResolvedTurn {
            host: "h".into(),
            port: 1,
            model: "m,npu".into(),
            system: None,
            max_tokens: None,
            thinking: None,
            sampling: Default::default(),
            tools: Vec::new(),
            stats: None,
        };
        let usage = lmkit_core::openai::Usage {
            prompt_tokens: 3,
            completion_tokens: 4,
            cached_tokens: 1,
            reasoning_tokens: 2,
        };
        let run = |result, cancelled| outcome(result, cancelled, &target, (5, 9));
        let counted = Reply {
            usage: Some(usage),
            ..Reply::default()
        };
        let event = run(Ok(Ok(counted)), false);
        assert!(
            matches!(
                &event,
                Some(ChatEvent::Usage { record: r, .. })
                    if (r.model.as_str(), r.prompt_tokens, r.completion_tokens) == ("m,npu", 3, 4)
                        && (r.cached_tokens, r.reasoning_tokens) == (1, 2)
                        && (r.first_token_ms, r.total_ms) == (5, 9)
            ),
            "{event:?}"
        );
        assert_eq!(run(Ok(Ok(Reply::default())), false), None);
        assert_eq!(run(Ok(Err("x".into())), true), None);
        let error = |message: &str| {
            Some(ChatEvent::Error {
                turn: 0,
                message: message.into(),
            })
        };
        assert_eq!(run(Ok(Err("x".into())), false), error("x"));
        assert_eq!(run(Err(Box::new("boom")), false), error("internal error"));
        assert_eq!(
            ChatEvent::Done { turn: 0 }.stamped(8),
            ChatEvent::Done { turn: 8 }
        );
    }

    #[test]
    fn a_token_for_a_closed_channel_is_a_broken_pipe() {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let mut writer = TokenWriter {
            tx,
            turn: 0,
            cancel: Arc::new(AtomicBool::new(false)),
            first_token: None,
        };
        let err = writer.write(b"x").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn flushing_tokens_and_a_default_bridge_work() {
        let (tx, _rx) = mpsc::channel();
        let mut writer = TokenWriter {
            tx,
            turn: 0,
            cancel: Arc::default(),
            first_token: None,
        };
        assert!(writer.flush().is_ok());
        assert!(!ChatBridge::default().cancel_turn(0));
    }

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
