# LMKit Studio M4: Models + Settings — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Registry management (list/import/rename/delete via `litert-lm` passthrough), a Settings editor over `config.toml`, and chat integration (model picker + Stop button with mid-stream cancellation) — closing the M3 ledger's M4 backlog.

**Architecture:** Studio stays a thin shell over `lmkit-core`. Core gains additive pieces: `config::save` (FileConfig becomes Serialize), `passthrough_capture` (stdout-capturing sibling of `passthrough`), a 5-min per-read timeout on `chat_stream_with_history` only (ureq `timeout_per_read`), and the gateway test asserting history rides the wire. Studio gains `ModelCmds` (resolution chain → captured passthrough), settings commands, a per-turn cancel registry on `ChatBridge` (Write-flag abort → silent channel close → Done with partial text; `catch_unwind` maps panics to Error), and the `ChatRequest.model` wire field. Frontend: Models + Settings views, 4-tab shell, chat picker + Stop, tablist a11y, svelte-check.

**Tech Stack:** Rust 2024; ureq 3.6 (`timeout_per_read`); Tauri 2 commands (inline `pub mod commands` in `crates/studio/src/lib.rs`, camelCase JS args per Tauri 2); Svelte 5 + TS + vitest; svelte-check.

**Spec:** `docs/superpowers/specs/2026-12-20-litert-studio-design.md` — M4 = "Models + Settings". M3 ledger backlog folded in (cancellation/timeout + catch_unwind; model picker; stop button; svelte-check; mock request-body assertion; logs revisit; tablist a11y; error-partial decision). Carried rulings: Q2 (studio exempt from coverage gate; real tests), Q3 (headless e2e; GUI smoke = owner), Q4 (unsigned).

## Global Constraints

- Rust edition 2024; `cargo clippy --all-targets -- -D warnings` and `cargo fmt` clean workspace-wide.
- Coverage gate scoped: `cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` — new CORE code must be fully covered by core's own tests (CLI can't cover new fns; studio is excluded). Never workspace-wide llvm-cov.
- No CLI behavior change: `crates/cli` untouched; existing `openai::passthrough`/`chat`/`chat_stream`/`send_turn` byte-identical (additive only).
- `config.toml` is the single source of truth (shared with the CLI): Settings saves the WHOLE `FileConfig`; `deny_unknown_fields` means a hand-edited config with unknown keys must ERROR VISIBLY in the UI — never silently dropped or rewritten away.
- Registry output is displayed RAW — no parsing of `litert-lm` stdout (fragile against upstream changes).
- Core stays synchronous; no UI code in core; commands are thin ports.
- Tests never mutate process env; no PATH-dependent tests.
- Wire contract pinned at BOTH ends (Rust serde ↔ TS types ↔ vitest): new/changed types this milestone: `ChatRequest.model: Option<String>` (wire `model`, nullable); `ImportRequest { source, id: Option<String>, hf_repo: Option<String>, hf_token: Option<String> }` — JS args camelCase per Tauri 2: `{ source, id, hfRepo, hfToken }`; rename args `{ old, newId }` → Rust `{ old, new_id }`; `FileConfig` wire = all 7 keys (host, port, model, system, backend, max_tokens, binary).
- Import has NO cancel/timeout in v1 (CLI parity; long downloads block the invoke — known limitation, documented).
- Ruled decisions (do not re-litigate): logs stay poll-and-reread (M3 revisit: no data showing a limit); error-partial text STAYS in history (continuity); cancel = user stop → Done with partial text (no Error banner, no new event variant).

## Review Focus

Inputs the spec implies but no existing test exercises; each gets a test or an explicit smoke item in the owning task:

1. **Failed registry op (import/delete on a bad model id, missing binary)** — the error must surface code + stderr, never a silent success. → T2 test `models_run_errors_surface_code_and_stderr`; UI error area (T3, smoke).
2. **Settings save round-trip** — save→load preserves all 7 fields; a hand-edited config with an unknown key errors visibly (never silently drops data). → T1 round-trip tests; T3 error display (smoke).
3. **Cancel mid-stream** — partial text kept, `Done` (not `Error`) fires, producer thread exits (no leak); cancel on unknown/finished turn → `false`, no panic. → T2 tests `cancel_mid_stream_keeps_partial`, `cancel_unknown_turn_returns_false`.
4. **Server down for chat extras** — `chat_models` errors gracefully; picker falls back to "default (config)"; chat still sends (model None → resolution chain). → T2 test `chat_models_server_down_errors`; T4 UI fallback (smoke).
5. **Double-fire / accidental delete** — op buttons busy-guarded; delete requires an explicit confirm step. Rust commands are stateless (no double-fire hazard); the guard is frontend. → T3 behavior pin (smoke item; the M3 send-guard pattern is the precedent).

## File Structure

```
crates/core/src/config.rs            # T1: Serialize derive on FileConfig (+ skip_serializing_if if toml-rs needs it), save()
crates/core/src/openai.rs            # T1: passthrough_capture; STREAM_READ_TIMEOUT (300s) agent for chat_stream_with_history; gateway test body assertion
crates/studio/src/models.rs          # T2: ModelCmds, ImportRequest
crates/studio/src/chat.rs            # T2: cancel registry + TokenWriter flag + catch_unwind + ChatRequest.model + ChatCmds::addr
crates/studio/src/lib.rs             # T2: pub mod models + re-exports; commands module += models_*, settings_*, chat_models, chat_cancel; chat_send uses req.model
crates/studio/tests/support/fake_server.rs  # T2: + echo-stdout variant, + Json script variant
crates/studio/tests/models.rs        # T2: ModelCmds + settings tests
crates/studio/tests/chat.rs          # T2: cancel + model-field + chat_models tests (extends existing)
crates/studio/web/lib/types.ts       # T3/T4: FileConfig, ImportRequest, ChatRequest.model
crates/studio/web/lib/api.ts         # T3/T4: models*/settings*/chatModels/chatCancel wrappers
crates/studio/web/lib/ModelsView.svelte   # T3
crates/studio/web/lib/SettingsView.svelte # T3
crates/studio/web/App.svelte         # T3: 4 tabs; T4: tablist a11y
crates/studio/web/lib/ChatView.svelte     # T4: model picker + Stop button
crates/studio/package.json           # T4: svelte-check devDep + "check" script
.github/workflows/ci.yml             # T4: studio job += npm run check
README.md                            # T5: M4 status
```

## Task 1: Core — config save, captured passthrough, stream timeout, wire-body proof

**Files:**
- Modify: `crates/core/src/config.rs`, `crates/core/src/openai.rs`
- Test: in-file `#[cfg(test)]` mods

**Interfaces:**
- Consumes: nothing new.
- Produces (Tasks 2-3 depend on these exact names):
  ```rust
  // config.rs — FileConfig gains `serde::Serialize` (with
  // #[serde(skip_serializing_if = "Option::is_none")] on Option fields IF the
  // toml crate needs it — verify empirically: toml-rs may skip None natively;
  // the round-trip test is the arbiter).
  pub fn save(file: &Path, cfg: &FileConfig) -> Result<(), String>;
  // toml::to_string + write; error format consistent with load ("cannot write {file}: {e}" style)

  // openai.rs
  pub const STREAM_READ_TIMEOUT: Duration = Duration::from_secs(300);
  pub fn passthrough_capture(bin: &str, args: &[&str]) -> Result<String, String>;
  // Success: Ok(stdout as String). Non-zero exit:
  //   Err(format!("`{bin} {args_joined}` failed (code {code}): {stderr_trimmed}"))
  // Spawn failure: Err(format!("cannot run `{bin}`: {e}")) — same contract as passthrough.
  // chat_stream_with_history: builds its own ureq Agent with
  //   .timeout_per_read(Some(STREAM_READ_TIMEOUT)) (ureq 3.6 ConfigBuilder —
  //   verified present at src/config.rs:793) and sends through it.
  //   chat/chat_stream/serve/passthrough UNTOUCHED (no timeout — CLI frozen).
  ```

- [ ] **Step 1: Write the failing tests** (in-file):

```rust
// config.rs tests:
#[test] fn save_then_load_round_trips_all_fields() {
    // full FileConfig (all 7 Some); save; load; assert equal.
}
#[test] fn save_minimal_omits_none_fields() {
    // FileConfig::default() (all None); save; read the raw file;
    // assert it does NOT contain "host ="/"port =" etc. (None skipped);
    // load returns default.
}

// openai.rs tests:
#[test] fn passthrough_capture_returns_stdout() {
    // cfg(unix): /bin/echo hello -> Ok("hello\n");
    // cfg(windows): cmd /C echo hello -> Ok containing "hello".
}
#[test] fn passthrough_capture_reports_failure() {
    // cfg(unix): /bin/false -> Err containing "failed (code 1)";
    // cfg(windows): cmd /C exit 3 -> Err containing "failed (code 3)".
}
#[test] fn passthrough_capture_spawn_failure() {
    // nonexistent absolute path -> Err containing "cannot run".
}
// gateway test (extends the existing chat_stream_with_history_writes_tokens):
// the mock captures the request body (Content-Length bytes after headers);
// assert the body JSON contains the history content ("q1"/"assistant" from a
// non-empty history) — history proven to ride the wire end-to-end.
```

- [ ] **Step 2: Run to verify failure** — `cargo test -p lmkit-core` → FAIL (names missing).

- [ ] **Step 3: Implement** per the Interfaces block. Notes: `save` uses `toml::to_string` (error: `format!("cannot serialize config: {e}")`) + `std::fs::write` (error style matching `load`). `passthrough_capture` uses `Command::new(bin).args(args).output()`; trim trailing whitespace from stderr in the error; stdout decoded lossy. The timeout agent: build once per call (or a `OnceLock<ureq::Agent>` — your call, note it); send via `agent.post(&url)...`.

- [ ] **Step 4: Verify** — `cargo test -p lmkit-core`, gate `cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` (new fns MUST be covered by these core tests — the CLI never calls them), `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`.

- [ ] **Step 5: Commit** — `feat(core): config save, captured passthrough, stream read timeout (studio M4)`

## Task 2: Studio — models commands, settings commands, chat cancellation

**Files:**
- Create: `crates/studio/src/models.rs`, `crates/studio/tests/models.rs`
- Modify: `crates/studio/src/chat.rs`, `crates/studio/src/lib.rs`, `crates/studio/tests/chat.rs`, `crates/studio/tests/support/fake_server.rs`
- Test: `crates/studio/tests/models.rs`, `crates/studio/tests/chat.rs`

**Interfaces:**
- Consumes (Task 1): `config::{save, load, path, FileConfig}`, `openai::passthrough_capture`, `openai::models`; existing `supervisor::resolve_binary_detailed`, `BinarySource`, `domain::model::resolve_model/with_backend`, `chat_stream_with_history` (now timeout-backed).
- Produces (Tasks 3-4 depend on these exact names):
  ```rust
  // models.rs
  #[derive(Clone, Debug, serde::Deserialize)]
  pub struct ImportRequest {
      pub source: String,
      pub id: Option<String>,
      pub hf_repo: Option<String>,      // JS: hfRepo
      pub hf_token: Option<String>,     // JS: hfToken
  }

  pub struct ModelCmds { pub state_dir: PathBuf, pub bin_env: Option<String>, pub home: PathBuf, pub cwd: PathBuf }
  impl ModelCmds {
      pub fn live() -> Result<Self, String>;
      /// Resolve the binary via the detailed chain (config `binary` key included),
      /// run `litert-lm <args>` through passthrough_capture.
      pub fn run(&self, args: &[&str]) -> Result<String, String>;
      pub fn list(&self) -> Result<String, String>;                       // run(&["list"])
      pub fn import(&self, req: &ImportRequest) -> Result<String, String>; // args mirror cli.rs ModelCmd::Import exactly
      pub fn rename(&self, old: &str, new_id: &str) -> Result<String, String>;
      pub fn delete(&self, id: &str) -> Result<String, String>;
  }

  // chat.rs additions:
  // ChatRequest gains: pub model: Option<String>   (wire: "model", nullable)
  // ChatCmds gains:  pub fn addr(&self) -> Result<(String, u16), String>;  // host/port from config + defaults; NO model resolution
  // ChatBridge: per-turn cancel registry (Mutex<HashMap<u32, Arc<AtomicBool>>>);
  //   spawn_turn registers the flag; TokenWriter checks it per write -> on set,
  //   return Err(BrokenPipe) so the stream aborts; producer: catch_unwind around
  //   chat_stream_with_history; on Err -> if the turn's cancel flag is set, close
  //   the channel SILENTLY (no Error event; consumer emits Done); else emit
  //   Error{message}. On panic -> Error{message: "internal error"} (never a
  //   silent Done). Flag entry removed when the producer thread finishes.
  //   pub fn cancel_turn(&self, turn: u32) -> bool;  // true if flag set this call
  ```

- [ ] **Step 1: Extend the fake** — `fake_server.rs`: add `--cfg fake_echo_stdout` variant (writes args joined by `\n` to STDOUT, exit 0) and a `Json(&'static str)` script variant for the SSE server (serves a raw JSON body with `content-type: application/json`). House pattern as before (bind-before-spawn, Content-Length, Connection: close, join on stop).

- [ ] **Step 2: Write the failing tests**:

`tests/models.rs` (CollectingEmitter not needed here; ModelCmds built directly with temp state_dir/home/cwd):
```rust
#[test] fn models_list_captures_stdout()      // bin_env = echo-stdout fake; list() == "list\n" (exact stdout)
#[test] fn models_import_builds_cli_args()    // fake records argv? — echo-stdout fake prints args; assert the printed args == CLI's exact construction for a full import (source, id, --from-huggingface-repo, --huggingface-token) and for a minimal import
#[test] fn models_rename_and_delete_args()    // "rename\nold\nnew" / "delete\nid" via echo-stdout
#[test] fn models_run_errors_surface_code_and_stderr()  // fail fake (exit 3) -> Err contains "failed (code 3)"
#[test] fn models_resolve_config_binary()     // config.toml binary = echo-stdout fake -> list() works through the chain
#[test] fn settings_round_trip()              // save full FileConfig; settings via load == saved; file content has all keys
#[test] fn settings_save_creates_file()       // missing config.toml -> save -> exists + loads back
```

`tests/chat.rs` additions:
```rust
#[test] fn cancel_mid_stream_keeps_partial()
// Slow JSON/SSE script: server sends token 1, waits (e.g. 300ms), then more.
// spawn_turn; wait (bounded poll) for the first Token event; cancel_turn(turn)
// == true; assert terminal event is Done (NOT Error) and collected tokens ==
// the partial text received before cancel. Producer thread exits (bounded wait
// on a completion probe — e.g. the map entry disappears, or just assert no
// further events arrive after 1s).
#[test] fn cancel_unknown_turn_returns_false()
#[test] fn chat_request_model_field_round_trips()
// wire JSON {"prompt":"q","history":[...],"model":"m"} -> ChatRequest.model == Some("m");
// JSON without "model" -> None.
#[test] fn chat_models_lists_server_models()
// Json script {"data":[{"id":"m1"},{"id":"m2"}]}; ChatCmds::addr + openai::models -> ["m1","m2"]
#[test] fn chat_models_server_down_errors()
// closed port -> Err (propagated from openai::models)
```

- [ ] **Step 3: Run to verify failure** — `cargo test -p lmkit-studio` → FAIL (names missing).

- [ ] **Step 4: Implement** per the Interfaces block. Command wrappers (inline `pub mod commands` in lib.rs, camelCase JS args per Tauri 2):
  ```rust
  models_list() -> Result<String, String>            // ModelCmds::live()?.list()
  models_import(req: ImportRequest) -> Result<String, String>
  models_rename(old: String, new_id: String) -> Result<String, String>   // JS { old, newId }
  models_delete(id: String) -> Result<String, String>
  settings_get() -> Result<FileConfig, String>       // config::load(path(state_dir()?)) — thin
  settings_save(cfg: FileConfig) -> Result<(), String>  // config::save — thin
  chat_models() -> Result<Vec<String>, String>       // ChatCmds::live()?.addr() -> openai::models
  chat_cancel(turn: u32) -> Result<bool, String>     // managed ChatBridge -> cancel_turn
  // chat_send: effective(req.model.as_deref()) instead of None
  ```
  All registered in `generate_handler!`; re-exported at root like the M2/M3 pattern. `ImportRequest` arg construction mirrors `crates/cli/src/cli.rs` `ModelCmd::Import` EXACTLY (source, then id if Some, then --from-huggingface-repo/--huggingface-token pairs if Some).

- [ ] **Step 5: Verify** — `cargo test -p lmkit-studio`, `cargo test --workspace`, gate command, `cargo fmt`, `cargo clippy --all-targets -- -D warnings`.

- [ ] **Step 6: Commit** — `feat(studio): models/settings commands + chat cancellation (M4)`

## Task 3: Frontend — Models view + Settings view

**Files:**
- Create: `crates/studio/web/lib/ModelsView.svelte`, `crates/studio/web/lib/SettingsView.svelte`
- Modify: `crates/studio/web/lib/types.ts`, `crates/studio/web/lib/api.ts`, `crates/studio/web/App.svelte`
- Test: none new (structural; build + tsc + existing vitest are the verification — component tests would need a DOM env, deferred by ruling)

**Interfaces:**
- Consumes: Task 2 commands (`models_list/import/rename/delete`, `settings_get/save`) + wire types.
- Produces: the two views; `types.ts` additions (FileConfig, ImportRequest); api wrappers.

- [ ] **Step 1: types.ts + api.ts**

```ts
// types.ts
export interface FileConfig {
  host?: string | null; port?: number | null; model?: string | null;
  system?: string | null; backend?: string | null;
  max_tokens?: number | null; binary?: string | null;
}
export interface ImportRequest {
  source: string; id?: string | null; hfRepo?: string | null; hfToken?: string | null;
}
// api.ts
export const modelsList = () => invoke<string>("models_list");
export const modelsImport = (req: ImportRequest) => invoke<string>("models_import", { req });
export const modelsRename = (old: string, newId: string) => invoke<string>("models_rename", { old, newId });
export const modelsDelete = (id: string) => invoke<string>("models_delete", { id });
export const settingsGet = () => invoke<FileConfig>("settings_get");
export const settingsSave = (cfg: FileConfig) => invoke<void>("settings_save", { cfg });
```
Note: Tauri 2 maps JS camelCase → Rust snake_case (`hfRepo`→`hf_repo`, `newId`→`new_id`). Runtime mapping is a GUI-smoke item (headless can't verify invoke arg mapping); note it in the report.

- [ ] **Step 2: ModelsView.svelte** — behavior pinned:
  - "Refresh list" button → `modelsList()` → raw output in a `<pre>` (verbatim, no parsing).
  - Import form: source (required), id (optional), HF repo (optional), HF token (optional, `type="password"`); Submit → busy state on the button (guard double-fire — the M3 `sending` pattern), `modelsImport` → output/error area. Long imports block the invoke (known limitation) — button stays busy with a "running…" label.
  - Rename form: old + new id → `modelsRename`.
  - Delete: id field + TWO-STEP confirm (button becomes "Confirm delete?" for the action; a second click runs `modelsDelete`, clicking elsewhere/again resets — simple state machine, no dialog plugin).
  - Error banner pattern identical to ServerView/ChatView (`role="alert"`); output area shows the raw result of every op.

- [ ] **Step 3: SettingsView.svelte** — behavior pinned:
  - On mount: `settingsGet()` → form fields for all 7 keys (host, port, model, system, backend, max_tokens, binary — text inputs; empty = null/None).
  - Load error (e.g. hand-edited config with unknown keys → `deny_unknown_fields` error) → prominent error banner, form NOT populated with garbage, no silent overwrite (the Save button disabled until a successful load, OR save sends only what loaded — pin: Save disabled until load succeeds; the error banner tells the user to fix config.toml).
  - Save → `settingsSave(form)` → success flash / error banner. Port/max_tokens parsed as numbers (invalid → banner, no send).

- [ ] **Step 4: App.svelte** — four tabs: Server | Chat | Models | Settings, keep-alive pattern (all views mounted, `.hidden` CSS toggle — the M3 ruling), active state on tabs. (Tablist ARIA/arrow keys land in Task 4.)

- [ ] **Step 5: Verify** — `cd crates/studio && npx vitest run` (5/5 unchanged), `npm run build`, `npx tsc --noEmit -p .`; repo root: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` (no Rust changes expected).

- [ ] **Step 6: Commit** — `feat(studio): Models and Settings views`

## Task 4: Frontend — chat picker + Stop button + a11y + svelte-check

**Files:**
- Modify: `crates/studio/web/lib/ChatView.svelte`, `crates/studio/web/lib/types.ts`, `crates/studio/web/lib/api.ts`, `crates/studio/web/App.svelte`, `crates/studio/package.json`, `crates/studio/package-lock.json`, `.github/workflows/ci.yml`
- Test: existing vitest must stay green (reducer untouched); `npm run check` (new) must pass

**Interfaces:**
- Consumes: Task 2's `ChatRequest.model` field + `chat_cancel`/`chat_models` commands; Task 3's tab shell.
- Produces: the completed chat UX; the a11y tablist; svelte-check in CI.

- [ ] **Step 1: Wire + api** — `types.ts`: `ChatRequest` gains `model?: string | null`. `api.ts`: `chatModels = () => invoke<string[]>("chat_models")`; `chatCancel = (turn: number) => invoke<boolean>("chat_cancel", { turn })`. `chatSend` unchanged in shape (req now may carry model).

- [ ] **Step 2: ChatView.svelte** — behavior pinned:
  - Model picker: on mount, `chatModels()` best-effort — success → `<select>` with "default (config)" + server models; failure (server down) → select shows only "default (config)" (graceful, no banner — Review Focus #4). Selection sets a `selectedModel`; send includes `model: selectedModel === "default" ? null : selectedModel`.
  - Stop button: visible while busy; click → `chatCancel(currentTurn)`; button label → "Stopping…" until the Done event arrives (then busy=false, button hidden). Partial text stays (Done semantics). Cancel returning false (turn finished) → just refresh state, no error.
  - Keep the M3 send guard + first-token-race deferral AS IS.

- [ ] **Step 3: Tablist a11y (App.svelte)** — `role="tablist"` on the tab bar, `role="tab"` + `aria-selected` on buttons, arrow-key navigation (Left/Right cycles, Home/End), `role="tabpanel"` + `aria-labelledby` on the view wrappers. Keep-alive hiding stays (`.hidden`); hidden panels get `aria-hidden` via the hidden attr already in place.

- [ ] **Step 4: svelte-check** — `package.json`: devDep `svelte-check`, script `"check": "svelte-check --tsconfig ./tsconfig.json"`; run it (must pass — fix any type findings it surfaces in web/); CI studio job: add `npm run check` after `npm test` (`.github/workflows/ci.yml`, studio job Frontend step).

- [ ] **Step 5: Verify** — `cd crates/studio && npx vitest run && npm run build && npm run check && npx tsc --noEmit -p .`; repo root: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test --workspace`.

- [ ] **Step 6: Commit** — `feat(studio): chat model picker + stop button; tablist a11y; svelte-check in CI`

## Task 5: Whole-branch gate + docs

**Files:**
- Modify: `README.md`
- Test: none (verification task)

- [ ] **Step 1: Whole-branch gate**

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io
cd crates/studio && npm ci && npm run build && npm test && npm run check
```
All green.

- [ ] **Step 2: README** — Studio section status line: M4 adds Models (registry ops), Settings (config.toml editor), chat model picker + Stop; note the import-has-no-cancel limitation and the cancel semantics (partial text kept). Keep the first-time setup section current.

- [ ] **Step 3: Commit** — `docs: M4 status + gate`

## Self-Review Notes (run after writing)

1. **Spec coverage:** M4 = "Models + Settings" → T2/T3. M3 backlog: cancellation/timeout + catch_unwind → T2 (cancel registry + timeout via T1's STREAM_READ_TIMEOUT + catch_unwind); model picker + stop button → T4; svelte-check → T4; mock request-body assertion → T1 (gateway test); logs revisit → ruled (stays poll-and-reread, recorded in Global Constraints); tablist a11y → T4; error-partial decision → ruled (stays, recorded). Q2/Q3/Q4 honored (scoped gate; headless tests + smoke items; nothing about signing).
2. **Step scan:** every step one action with a checkable result; test code is the contract; bodies only where tests don't pin them. T1 Step 3 has one judgment (OnceLock agent vs per-call) — both fine, implementer notes it.
3. **Type consistency:** `ImportRequest` field names + camelCase JS mapping consistent T2↔T3; `FileConfig` wire consistent T1↔T3; `ChatRequest.model` consistent T2↔T4; command names consistent T2↔T3/T4; `cancel_turn`/`chat_cancel`/`addr` names consistent.
4. **Review Focus:** #1→T2 test + T3 smoke; #2→T1 tests + T3 display; #3→T2 tests; #4→T2 test + T4 fallback; #5→T3 smoke (Rust side stateless, covered by T2 command tests).
5. **Proportion:** plan ≈ spec-sized; code blocks are contracts.
## Deferred to later milestones (from M4 execution + final review)

- **M5 polish:** stale `selectedModel` guard when a refresh drops it (one-liner); `renameModel` empty-field guard (raw backend errors surface today); stale raw output beside error banner (cosmetic); `as never` cast in api.test.ts; repo-wide trailing-newline cleanup; `passthrough`/`passthrough_capture` consolidation + `live()` body extraction + test-fake helpers into `tests/support/` (when the CLI freeze lifts); gateway body assertions JSON-parse hardening (optional).
- **Awareness:** svelte-check's TS7 backend is experimental (caret ranges mitigate); `code().unwrap_or(-1)` signal-kill branch untestable-portable; `effective()` double config load (theoretical TOCTOU); test tempdir `.keep()` leaks (hygiene).
- **Tracked issue:** https://github.com/maoudia/litertlm-tools/issues/1 — cli_dispatch serve/echo-fake flake family under load (frozen crate; CI is the evidence path; file-fix owned by next milestone).
- **M5 (carried from M2/M3):** packaging (dmg/AppImage/deb, msi/nsis, Flatpak with own WebKit runtime), real icons (32×32 placeholders ship), `csp` hardening, single-instance window-focus, code signing/notarization decision (spec Q4, owner pending).
