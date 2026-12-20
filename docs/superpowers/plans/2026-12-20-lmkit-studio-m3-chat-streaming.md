# LMKit Studio M3: Chat + Streaming Bridge — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Streaming chat in the studio: each turn runs on a worker thread that pumps SSE tokens through `std::sync::mpsc` into Tauri events (the spec's bridge), with the frontend rendering tokens incrementally and resending conversation history each turn.

**Architecture:** Core stays synchronous and stateless: a new `chat_stream_with_history` sends `[system?, history..., user]` to `/v1/chat/completions` with `"stream": true` and writes tokens to a `Write`. The studio bridge wraps that `Write` in an mpsc-backed adapter; a producer thread runs the turn, a consumer thread drains the channel into an injectable `Emitter` trait (Tauri `AppHandle` in prod, a collecting vector in tests) — ordering is guaranteed by the single channel. The frontend owns conversation state (the core stays stateless) and filters events by turn id.

**Tech Stack:** Rust 2024; existing `lmkit_core::openai` (ureq SSE); `std::sync::mpsc`; Tauri 2 events (`app.emit` / `listen`); Svelte 5 + TypeScript; vitest.

**Spec:** `docs/superpowers/specs/2026-12-20-litert-studio-design.md` — M3 = "Chat + streaming bridge (spiked first)"; builder defaults: single-conversation context, quitting the studio leaves the server running. Binding rulings carried in: Q2 (studio exempt from the coverage gate; bridge logic tested with an injectable event emitter), Q3 (headless e2e; no GUI automation), M2 deferrals addressed in Task 4 (fresh-clone papercut; logs stays poll-and-reread for M3 — decided here, revisit in M4 with data).

## Global Constraints

- Rust edition 2024; `cargo clippy --all-targets -- -D warnings` and `cargo fmt` clean for every crate.
- Coverage gate (100% functions / ≥99% lines) covers `lmkit-core` + `lmkit-cli` — **new core code must be fully covered** by core unit tests. Gate command: `cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` (never workspace-wide).
- No CLI behavior change: `crates/cli` untouched; existing `openai::chat`/`chat_stream`/`send_turn` signatures untouched (history support is purely additive).
- Core stays synchronous (ureq + std threads); no tokio; no UI code in core; Tauri commands are thin ports (no domain logic beyond resolution/composition).
- Tests never mutate process env; all env-derived values injected. Tests verify real behavior: the bridge tests run against a real local SSE server, not a mock of the bridge itself.
- Event contract pinned at BOTH ends: Rust `ChatEvent` serde test + frontend `types.ts` union + vitest.
- Single conversation, stateless core (frontend resends history); no stop-generation button in v1 (deferred); no model picker in M3 (model resolved from request > `$LITERT_LM_MODEL` > `config.toml`, with `config.toml` backend suffix; picker is M4).
- `config.toml` `system` and `max_tokens` keys feed chat turns (existing keys).
- Stay on branch `feat/m3-chat-streaming`; commit locally; do not push (controller merges at milestone end).

## Review Focus

Inputs the spec implies but no existing test exercises; each gets a test in the owning task:

1. **Server not running at send time** — `chat_send` must fail fast with an actionable error ("server not running"), not hang or spawn a dead turn. → T2 test `spawn_turn_errors_when_server_down` (pre-spawn port check).
2. **Server dies mid-stream** — partial tokens must be preserved in the UI and an `Error` event delivered; no silent truncation, no `Done` after `Error`. → T2 test `mid_stream_abort_yields_error_after_tokens`.
3. **Token boundary integrity** — multi-byte UTF-8 tokens ("héllo🌍") arrive exactly, in order; concatenation of all `Token` events equals the server's full text. → T2 test `token_stream_preserves_order_and_utf8`.
4. **Stale turn events** — if a new turn starts while an old one drains, the frontend must ignore events from the old turn id. → T3 reducer test `stale_turn_events_ignored`.
5. **Message array order** — `[system?, history..., user]` with correct roles (`user`/`assistant`), system first, history before the new prompt. → T1 serde-shape test pins the serialized array.

## File Structure

```
crates/core/src/openai.rs          # T1: HistoryMsg, Role, build_messages_with_history, chat_stream_with_history (+ unit tests)
crates/studio/src/chat.rs          # T2: ChatEvent, Emitter, ChatRequest, ChatCmds, spawn_turn, TokenWriter (+ tests in tests/chat.rs)
crates/studio/src/lib.rs           # T2: pub mod chat; re-exports; T3: chat_send command
crates/studio/src/commands.rs      # T3: #[tauri::command] chat_send (thin)
crates/studio/tests/support/sse_server.rs  # T2: local SSE mock server (scripted streams, abort, refused)
crates/studio/tests/chat.rs        # T2: bridge integration tests
crates/studio/web/lib/types.ts     # T3: ChatEvent/ChatRequest unions (mirror Rust)
crates/studio/web/lib/api.ts       # T3: chatSend + chat event listener helper
crates/studio/web/lib/chatState.ts # T3: pure reducer applyChatEvent (testable)
crates/studio/web/lib/ChatView.svelte     # T3: message list, input, streaming render, busy/error states
crates/studio/web/App.svelte       # T3: Server view + Chat view (tab switch)
crates/studio/web/lib/__tests__/chatState.test.ts  # T3: reducer tests
mise.toml / README.md              # T4: studio-frontend task + deps + node tool + first-time note
.github/workflows/ci.yml           # T4: no change expected (studio job already covers npm+clippy+test)
```

## Task 1: Core — history-aware streaming

Additive core support for resending conversation history. The existing `chat_stream` stays byte-identical (CLI frozen).

**Files:**
- Modify: `crates/core/src/openai.rs` (new types + function + tests)
- Test: in-file `#[cfg(test)]` mod (existing unit style: serde shape + `test_io` doubles)

**Interfaces:**
- Consumes: nothing new (`ChatRequest`, `build_messages`, `sse_loop`, `Message` all exist).
- Produces (Task 2 depends on these exact names):
  ```rust
  #[derive(Debug, Clone, PartialEq, serde::Deserialize)]
  #[serde(rename_all = "lowercase")]
  pub enum Role { User, Assistant }

  #[derive(Debug, Clone, PartialEq, serde::Deserialize)]
  pub struct HistoryMsg { pub role: Role, pub content: String }

  pub fn chat_stream_with_history(
      host: &str,
      port: u16,
      model: &str,
      history: &[HistoryMsg],
      prompt: &str,
      system: Option<&str>,
      max_tokens: Option<u32>,
      out: &mut dyn Write,
  ) -> Result<(), String>;   // same error contract as chat_stream
  ```

  (`Deserialize` on `HistoryMsg`/`Role` is for the studio command wire — Task 3's `ChatRequest`; `Role` lowercase matches the wire. The private `Message` type is already `Serialize` — the existing `chat_request_serializes_openai_shape` test proves it; no new derive there.)

- [ ] **Step 1: Write the failing tests** (in-file):

```rust
#[test]
fn history_messages_serialize_in_order() {
    // system first, then history (user/assistant alternating), then the new
    // prompt — pinned as the serialized messages array.
    let history = vec![
        HistoryMsg { role: Role::User, content: "q1".into() },
        HistoryMsg { role: Role::Assistant, content: "a1".into() },
    ];
    let messages = build_messages_with_history(Some("be brief"), &history, "q2");
    let value = serde_json::to_value(messages).unwrap();
    assert_eq!(value[0]["role"], "system");
    assert_eq!(value[1]["role"], "user");   assert_eq!(value[1]["content"], "q1");
    assert_eq!(value[2]["role"], "assistant"); assert_eq!(value[2]["content"], "a1");
    assert_eq!(value[3]["role"], "user");   assert_eq!(value[3]["content"], "q2");
    assert_eq!(value.as_array().unwrap().len(), 4);
}

#[test]
fn history_without_system_or_history_matches_plain_shape() {
    let messages = build_messages_with_history(None, &[], "Hi");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].role, "user");
}

// The 100%-functions gate counts lmkit-core, and the CLI tests in the gate
// scope never call chat_stream_with_history (CLI is frozen) — so the CORE
// tests must exercise it directly. Mini SSE server (std only, test-only):
// bind 127.0.0.1:0, accept one connection, read the request, write a raw
// scripted HTTP response, exit the thread.

#[test]
fn chat_stream_with_history_writes_tokens() {
    // Script: data: {"choices":[{"delta":{"content":"Hel"}}]} / "lo" /
    // "héllo🌍" / "!" then data: [DONE]. Collect into a Vec<u8>-backed
    // Write (small local collector struct). Assert collected ==
    // "Hellohéllo🌍!" exactly (order + UTF-8 intact end to end).
}

#[test]
fn chat_stream_with_history_connection_refused_errors() {
    // Bind 127.0.0.1:0, drop the listener (guaranteed closed port),
    // call with that port -> Err containing "is the server running".
}
```

(The `Message` type is private; `build_messages_with_history` returns `Vec<Message>` like `build_messages`. The serde test serializes it — `Message` is already `Serialize` (verified by the existing `chat_request_serializes_openai_shape` test); no new derive needed.)

- [ ] **Step 2: Run to verify failure** — `cargo test -p lmkit-core history` → FAIL (names do not exist).

- [ ] **Step 3: Implement** in `crates/core/src/openai.rs`:

```rust
pub enum Role { User, Assistant }        // lowercase serde; maps to "user"/"assistant"
pub struct HistoryMsg { pub role: Role, pub content: String }

fn build_messages_with_history<'a>(
    system: Option<&'a str>,
    history: &'a [HistoryMsg],
    prompt: &'a str,
) -> Vec<Message<'a>> {
    // [system?, history (role mapped User->"user", Assistant->"assistant"), user prompt]
}

pub fn chat_stream_with_history(host, port, model, history, prompt, system, max_tokens, out)
    -> Result<(), String>
{
    // Identical body to chat_stream except messages:
    // build_messages_with_history(system, history, prompt). Do not touch chat_stream.
}
```

Plus the test-only mini SSE server + collector struct (std only, inside `#[cfg(test)]`; the gateway test proves the function is covered for the 100%-functions gate — see Step 1 tests).

- [ ] **Step 4: Verify** — `cargo test -p lmkit-core`, then the gate `cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io`, then `cargo fmt && cargo clippy --all-targets -- -D warnings`. All green.

- [ ] **Step 5: Commit** — `feat(core): history-aware chat streaming (studio M3)`

## Task 2: Studio — the streaming bridge (the spec's spike)

The bridge mechanism proven headlessly BEFORE any UI consumes it: worker thread + `std::sync::mpsc` → injectable `Emitter`. Tests run against a real local SSE server.

**Files:**
- Create: `crates/studio/src/chat.rs`, `crates/studio/tests/chat.rs`, `crates/studio/tests/support/sse_server.rs`
- Modify: `crates/studio/src/lib.rs` (`pub mod chat;` + re-exports)
- Test: `crates/studio/tests/chat.rs`

**Interfaces:**
- Consumes (Task 1): `lmkit_core::openai::{chat_stream_with_history, HistoryMsg, Role}`; existing `lmkit_core::domain::model::{resolve_model, with_backend}`, `lmkit_core::{config, supervisor}` (host/port defaults + `state_dir`).
- Produces (Task 3 depends on these exact names — the wire contract):
  ```rust
  #[derive(Clone, Debug, PartialEq, serde::Serialize)]
  #[serde(tag = "kind", rename_all = "lowercase")]
  pub enum ChatEvent {
      Token { turn: u32, text: String },
      Done  { turn: u32 },
      Error { turn: u32, message: String },
  }
  // Event channel name (pinned): "lmkit://chat"

  pub trait Emitter: Send + Sync { fn emit(&self, event: ChatEvent); }

  #[derive(Clone, Debug, serde::Deserialize)]
  pub struct ChatRequest {
      pub prompt: String,
      pub history: Vec<HistoryMsg>,
  }
  // M3 wire is prompt+history only: no model picker yet (M4), system/max_tokens
  // come from config.toml server-side. Do NOT add fields nobody sends.

  /// Everything `chat_stream_with_history` needs, resolved from config/env/request.
  #[derive(Debug, Clone)]
  pub struct ResolvedTurn {
      pub host: String,
      pub port: u16,
      pub model: String,
      pub system: Option<String>,
      pub max_tokens: Option<u32>,
  }

  pub struct ChatCmds { pub state_dir: PathBuf, pub env_model: Option<String> }
  impl ChatCmds {
      pub fn live() -> Result<Self, String>;
      /// Resolves host/port (config.toml, DEFAULT_HOST/DEFAULT_PORT fallbacks),
      /// model = with_backend(resolve_model(req_model, env_model, cfg.model, host, port)?, cfg.backend),
      /// system/max_tokens from cfg. NOTE: core's `resolve_model` precedence is
      /// explicit > env > config > single-registered-model (a server query that
      /// can Err — "no model" / server unreachable — and that Err propagates).
      pub fn effective(&self, req_model: Option<&str>) -> Result<ResolvedTurn, String>;
  }

  pub struct ChatBridge { /* turn counter */ }
  impl ChatBridge {
      pub fn new() -> Self;
      /// Pre-check (host:port reachable), then spawn producer+consumer threads.
      /// Returns the turn id. Err => nothing spawned.
      pub fn spawn_turn(
          &self,
          emitter: std::sync::Arc<dyn Emitter>,
          turn_target: &ResolvedTurn,
          prompt: &str,
          history: &[HistoryMsg],
      ) -> Result<u32, String>;
  }
  ```

- [ ] **Step 1: SSE mock server** — `crates/studio/tests/support/sse_server.rs`: a `std::net::TcpListener` on port 0 serving one scripted response per connection on a thread: reads the request (drain to headers), replies `200` with `content-type: text/event-stream` and scripted `data: {"choices":[{"delta":{"content":"<tok>"}}]}` lines + `data: [DONE]`. Variants via a `Script` enum: `Tokens(Vec<String>)` (default; tests use `["Hel", "lo", "héllo🌍", "!"]`), `AbortAfter(usize)` (write N tokens then drop the connection), and a `down()` constructor that binds then immediately drops the listener (connection refused). Expose `addr()` -> `(String host, u16 port)` and `join()`/shutdown handle. Follow the CLI harness house style (no crates.io deps beyond std+serde_json dev-dep already present).

- [ ] **Step 2: Write the failing tests** — `crates/studio/tests/chat.rs` (CollectingEmitter = `Arc<Mutex<Vec<ChatEvent>>>` implementing `Emitter`):

```rust
#[test] fn token_stream_preserves_order_and_utf8() {
    // Script Tokens(["Hel","lo","héllo🌍","!"]); spawn_turn(...);
    // wait for Done (bounded: 5s poll of the collected vec);
    // assert events == [Token x4 in order with exact texts, Done];
    // concatenation == "Hellohéllo🌍!".
}

#[test] fn mid_stream_abort_yields_error_after_tokens() {
    // Script AbortAfter(2): first 2 Token events, then Error{message non-empty};
    // NO Done event after the Error.
}

#[test] fn spawn_turn_errors_when_server_down() {
    // server.down(); spawn_turn -> Err containing "server not running";
    // emitter collected nothing.
}

#[test] fn turn_ids_increment() {
    // two sequential spawn_turns (same or different scripts) -> ids 0 then 1
    // (or first-then-second as returned); events carry the right turn.
}

#[test] fn effective_resolves_model_system_and_max_tokens() {
    // temp state_dir with config.toml: model="cfg-model", backend="npu",
    // system="be brief", max_tokens=128; ChatCmds{env_model: Some("env-model")}.
    // Core precedence is explicit > env > config:
    //   effective(None)          -> model == "env-model,npu"   (env beats config)
    //   effective(Some("req"))   -> model == "req,npu"         (explicit wins)
    // system == Some("be brief"), max_tokens == Some(128) in both.
    // Error path: no model in env/config AND an unreachable host:port ->
    //   Err (resolve_model's server query fails; message contains "no model"
    //   or the ureq error) — use a closed port (bind :0, drop the listener).
}
```

- [ ] **Step 3: Run to verify failure** — `cargo test -p lmkit-studio --test chat` → FAIL (chat.rs does not exist).

- [ ] **Step 4: Implement `crates/studio/src/chat.rs`**:

- `ChatEvent` (serde shape above) + a serde unit test pinning the three wire shapes: `{"kind":"token","turn":0,"text":"x"}`, `{"kind":"done","turn":0}`, `{"kind":"error","turn":0,"message":"m"}`.
- `Emitter` trait; `TauriEmitter(AppHandle)` impl (`app.emit("lmkit://chat", event)`) lives here too (used by the command in Task 3).
- `ChatCmds::live()` — `state_dir` via `lmkit_core::supervisor::state_dir()`, `env_model = env::var("LITERT_LM_MODEL").ok()` (no env mutation in tests: tests construct `ChatCmds` directly).
- `ChatCmds::effective(req_model)` — loads `config.toml` (missing -> defaults), returns `ResolvedTurn` per the Interfaces note using `domain::model::{resolve_model, with_backend}` (note: `resolve_model` takes host/port and can Err).
- `ChatBridge::spawn_turn`:
  1. Pre-check reachability with `lmkit_core::supervisor::port_open(&turn_target.host, turn_target.port)`; Err `"server not running ({host}:{port}) — start it in the Server view"` on failure. Nothing spawned.
  2. `turn = self.next.fetch_add(1, Ordering::SeqCst)`.
  3. `std::sync::mpsc::channel::<ChatEvent>()`; producer thread: `TokenWriter { tx, turn }` implementing `std::io::Write` — `write` maps bytes->`String::from_utf8_lossy`, sends `ChatEvent::Token{turn, text}`, Ok(n) on success (send error => `io::Error::new(BrokenPipe, ...)` so `chat_stream` aborts); `flush` Ok. Runs `chat_stream_with_history(&turn_target.host, turn_target.port, &turn_target.model, history, prompt, turn_target.system.as_deref(), turn_target.max_tokens, &mut writer)`; on `Err(e)` sends `ChatEvent::Error{turn, message: e}`; drops tx.
  4. Consumer (second thread): `while let Ok(ev) = rx.recv() { if let Error = ev { saw_error = true } emitter.emit(ev) }`; after close, `if !saw_error { emitter.emit(Done{turn}) }`. (Single channel => ordering guaranteed; Done never follows Error.)
  5. Return `turn`.
- `pub mod chat;` + re-exports in `lib.rs` (`pub use chat::{ChatBridge, ChatCmds, ChatEvent, ChatRequest, Emitter};`).

- [ ] **Step 5: Verify** — `cargo test -p lmkit-studio`, `cargo test --workspace`, `cargo fmt && cargo clippy --all-targets -- -D warnings`. (Coverage gate is core+cli scoped; studio exempt — but these tests must be real.)

- [ ] **Step 6: Commit** — `feat(studio): streaming chat bridge (worker thread + mpsc -> injectable emitter)`

## Task 3: Frontend — Chat view

**Files:**
- Create: `crates/studio/web/lib/chatState.ts`, `crates/studio/web/lib/ChatView.svelte`, `crates/studio/web/lib/__tests__/chatState.test.ts`
- Modify: `crates/studio/web/lib/types.ts`, `crates/studio/web/lib/api.ts`, `crates/studio/web/App.svelte`, `crates/studio/src/commands.rs` (or `lib.rs` — wherever M2 put the commands module), `crates/studio/src/lib.rs` (`run()` handler list += `chat_send`)
- Test: `chatState.test.ts` (vitest)

**Interfaces:**
- Consumes: Task 2's `chat_send` command (added this task: `#[tauri::command] pub fn chat_send(app: tauri::AppHandle, req: ChatRequest) -> Result<u32, String>` — resolves via `ChatCmds::live()?.effective(&req)`, `ChatBridge::spawn_turn(TauriEmitter(app), ...)`, returns turn id; Err surfaces to the invoke caller) and the `ChatEvent` wire shapes.
- Produces: the Chat UI; `applyChatEvent` reducer; `chatSend`/`onChatEvent` api helpers.

- [ ] **Step 1: Failing vitest test** — `chatState.test.ts`:

```ts
import { describe, expect, it } from "vitest";
import { applyChatEvent, type ChatMsg } from "../chatState";

const base = (): ChatMsg[] => [{ role: "user", text: "q" }, { role: "assistant", text: "Hel" }];

it("appends tokens to the current assistant message", () => {
  const next = applyChatEvent(base(), { kind: "token", turn: 0, text: "lo" }, 0);
  expect(next[1].text).toBe("Hello");
  expect(next).toHaveLength(2);
});

it("ignores events from stale turns", () => {
  const next = applyChatEvent(base(), { kind: "token", turn: 7, text: "x" }, 0);
  expect(next).toEqual(base());
});

it("done and error end the busy state (error keeps partial text)", () => {
  const d = applyChatEvent(base(), { kind: "done", turn: 0 }, 0);
  expect(d.busy).toBe(false);
  const e = applyChatEvent(base(), { kind: "error", turn: 0, message: "boom" }, 0);
  expect(e.busy).toBe(false);
  expect(e.error).toBe("boom");
  expect(e[1].text).toBe("Hel"); // partial text preserved
});
```

(`ChatMsg`/state shape: the reducer returns `{ messages: ChatMsg[]; busy: boolean; error: string | null }` or an equivalent pinned object — the test above is the contract; adjust the implementation to match exactly, not the test.)

Run: `cd crates/studio && npx vitest run chatState` → FAIL (module missing).

- [ ] **Step 2: Implement frontend**:

`web/lib/types.ts` additions (mirror the Rust serde exactly):
```ts
export type ChatEvent =
  | { kind: "token"; turn: number; text: string }
  | { kind: "done"; turn: number }
  | { kind: "error"; turn: number; message: string };
export interface ChatRequest {
  prompt: string;
  history: { role: "user" | "assistant"; content: string }[];
}
```

`web/lib/chatState.ts`: pure `applyChatEvent(state, event, currentTurn)` per the test contract (token append/ignore-stale/done/error semantics; `currentTurn` filter: events with `turn !== currentTurn` are ignored).

`web/lib/api.ts` additions:
```ts
export const chatSend = (req: ChatRequest) => invoke<number>("chat_send", { req });
// listener helper: onChatEvent(cb) => listen<ChatEvent>("lmkit://chat", (e) => cb(e.payload)); returns unlisten
```

`web/lib/ChatView.svelte`: messages list (user right / assistant left bubbles, `<pre>`-wrapped text), textarea + Send (Enter sends, Shift+Enter newline), busy state (Send disabled while busy; label "Generating…"), error banner (reuses the ServerView banner pattern), on send: push user msg, `chatSend({ prompt, history })` with history = prior turns as `{role, content}` pairs, set currentTurn + busy, register `onChatEvent` once (unlisten on destroy), `applyChatEvent` on each event, busy=false on done/error. Server-down error from `chatSend` rejection => banner, no busy.

`web/App.svelte`: two tabs (Server | Chat) with simple state switching; both views mount/unmount cleanly (ChatView's listener registers on mount, unregisters on destroy).

`commands.rs`/`lib.rs`: add `chat_send` command (thin: `let cmds = ChatCmds::live()?; let turn_target = cmds.effective(None)?;` → `ChatBridge::spawn_turn(Arc::new(TauriEmitter(app)), &turn_target, &req.prompt, &req.history)`, add to `generate_handler!`).

- [ ] **Step 3: Verify** — `cd crates/studio && npx vitest run` (all green), `npm run build` (web/dist regenerates), `cargo check -p lmkit-studio --all-targets`, `cargo test --workspace`, `cargo fmt && cargo clippy --all-targets -- -D warnings`.

- [ ] **Step 4: Commit** — `feat(studio): Chat view with streaming events`

## Task 4: Fresh-clone fix + docs + whole-branch gate

Closes the M2-deferred papercut (fresh clone: `cargo test`/`clippy` fail before the frontend is built once) and runs the milestone gate.

**Files:**
- Modify: `mise.toml`, `README.md`

**Interfaces:**
- Consumes: nothing. Produces: a working `mise run test/clippy/coverage` on a fresh clone.

- [ ] **Step 1: mise — frontend build dependency + node tool**

Add to `[tools]`: `node = "22"` (matches CI's setup-node 22). Add a task:
```toml
[tasks.studio-frontend]
description = "Build the studio frontend once (required by generate_context!)"
run = "cd crates/studio && npm ci && npm run build"
```
Make `test`, `clippy`, and `coverage` depend on it (`depends = ["studio-frontend"]` on each task table; npm ci is idempotent — seconds after the first run).

- [ ] **Step 2: Verify the fresh-clone path**

```bash
rm -rf crates/studio/web/dist
mise run test        # must build the frontend first, then pass
```
Expected: `studio-frontend` runs, then `cargo test --workspace` green.

- [ ] **Step 3: README** — update the Studio section: first-time setup (`mise setup` installs node; `mise run studio` builds the frontend automatically via the task graph — or document `mise run studio-frontend`); note that `mise run test/clippy/coverage` now build the frontend first.

- [ ] **Step 4: Whole-branch gate**

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io
cd crates/studio && npm ci && npm run build && npm test
```
All green.

- [ ] **Step 5: Commit** — `fix(dev): build studio frontend before cargo tasks; node tool; README`

## Self-Review Notes (run after writing)

1. **Spec coverage:** M3 = "Chat + streaming bridge (spiked first)" → T2 is the spike (bridge proven headlessly before UI), T1 enables real chat (history), T3 is the Chat view, T4 closes M2-deferred items (fresh-clone papercut fixed; logs-decision ruled: stays poll-and-reread in M3, revisit M4). Single-conversation (frontend state), stateless core, no stop button / no model picker (deferred, ruled). Q2 injectable emitter → `Emitter` trait + CollectingEmitter tests. Q3 headless → SSE-server tests + vitest; GUI smoke = owner.
2. **Step scan:** every step is one action with a checkable result; test code is the contract; bodies only where tests don't pin them (bridge thread choreography is described but its observable behavior is fully pinned by the four tests).
3. **Type consistency:** `ChatEvent`/`ChatRequest`/`ChatCmds`/`ChatBridge` names + serde shapes identical across T2 (Rust), T3 (TS unions, vitest), and the command; `HistoryMsg`/`Role` shared T1→T2; channel name "lmkit://chat" pinned in both ends.
4. **Review Focus:** all 5 items have named tests (T1: #5; T2: #1,#2,#3; T3: #4).
5. **Proportion:** plan ≈ spec-sized; code blocks are contracts.
## Deferred to later milestones (from M3 execution + final review)

- **M4 backlog:** turn cancellation/timeout + producer `catch_unwind` (panic currently closes the channel and the consumer emits Done for a dead turn — theoretical, core is Result-based); mock request-body assertion (history-on-wire proven link-by-link, not end-to-end); `svelte-check` typecheck in frontend CI (M2 carry); model picker for chat + stop-generation button (M3 carry); logs event-stream revisit (M2 carry — poll-and-reread survived M3); tablist a11y (`role=tab`/`tabpanel` + arrow keys); error-partial-enters-history decision (comment pinned in `chatState.ts`); unbounded history growth / context overflow (server error surfaces as banner; stateless-core design).
- **When the CLI freeze lifts:** collapse `chat_stream`/`chat_stream_with_history` duplication (have `chat_stream` delegate with empty history) — plan-mandated duplication today, drift hazard later.
- **Someday:** README footnote on `npm install` (dev-run) vs `npm ci` (task) lockfile desync.
- **Owner GUI-smoke items:** window/Chat flow, tab-switch keep-alive feel, scroll-on-show timing, a11y glance.
- **M5 (carried):** real icons, `csp` hardening, single-instance window-focus.
