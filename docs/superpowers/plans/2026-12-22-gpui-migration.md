# LMKit Studio: Tauri → GPUI Migration + Features Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the Tauri + Svelte desktop shell of `lmkit-studio` with a native GPUI app (no webview, no Node), then add five small features that make it a better daily driver.

**Architecture:** The command layer (`ServerCmds`, `ModelCmds`, `ChatCmds`, `ChatBridge`, `Emitter`) is already Tauri-free; only `lib.rs::commands`, `chat.rs::TauriEmitter` and `lib.rs::run` touch Tauri. Keep that layer untouched and its Rust tests green. Add a `ui` module tree (GPUI views: Server, Chat, Models, Settings) that calls the same structs from background threads and feeds results into GPUI `Entity` models. `ChatEvent` stays the wire contract; a `GpuiEmitter` implements `Emitter` by sending into an `async_channel` the chat view drains.

**Tech Stack:** Rust 2024, `gpui` (crates.io, pin exact version in Task 1), `lmkit-core`, `async-channel`. Removed: `tauri`, `tauri-build`, `tauri-plugin-single-instance`, Svelte/Vite/Vitest/Playwright, `crates/studio/web`, `e2e`, `capabilities`, `tauri.conf.json`.

**Spec:** `docs/superpowers/specs/2026-12-20-litert-studio-design.md` (views and behaviour stay identical; this plan only swaps the shell).

## Global Constraints

- Command-layer public API (`ServerCmds`, `ModelCmds`, `ChatCmds`, `ChatBridge`, `ChatEvent`, `ChatRequest`, `ImportRequest`, `ServerStatus`) must not change signature, except additions. `crates/studio/tests/{chat,models,server}.rs` stay green unmodified through Tasks 1–6.
- Crate name stays `lmkit-studio`, lib name `lmkit_studio`, binary stays what `main.rs` builds today (release.yml and flatpak reference it).
- No blocking I/O on the GPUI main thread: every `ServerCmds`/`ModelCmds`/`ChatCmds` call runs via `cx.background_executor().spawn(...)`.
- Repo quality gate from M6 (100% coverage + mutation) applies to non-UI Rust; UI view files are excluded from coverage (add to the existing exclude list in `mise.toml`/CI) but every view has a headless `#[gpui::test]` smoke test.
- Conventional Commits; one commit per task.

## Review Focus

- Server not running when chat is sent → inline error row, no panic, input stays enabled.
- Chat cancel mid-stream → partial text kept, no trailing error row.
- 10k-line server log → log view stays scrollable (use `uniform_list`, not one giant text element).
- Second app launch → focuses existing window (single-instance parity with the Tauri plugin).
- Corrupt/missing persisted chat file (Task 8) → app starts with empty history, never crashes.

---

## File Structure

```
crates/studio/
  Cargo.toml            # modify: drop tauri deps, add gpui + async-channel
  build.rs              # delete
  src/lib.rs            # modify: remove `commands` mod + `run()`; keep structs
  src/chat.rs           # modify: remove TauriEmitter + `tauri::Emitter` import
  src/main.rs           # modify: calls ui::run()
  src/ui/mod.rs         # create: run(), single-instance, window, tab bar
  src/ui/theme.rs       # create: colours/spacing constants (light+dark)
  src/ui/emitter.rs     # create: GpuiEmitter(async_channel::Sender<ChatEvent>)
  src/ui/server.rs      # create: ServerView
  src/ui/chat.rs        # create: ChatView (+ chat state reducer from chatState.ts)
  src/ui/models.rs      # create: ModelsView
  src/ui/settings.rs    # create: SettingsView
  src/ui/logs.rs        # create: LogView (Task 7)
  src/store.rs          # create: chat session persistence (Task 8, UI-agnostic, fully tested)
  src/export.rs         # create: markdown export (Task 9, UI-agnostic, fully tested)
  web/ e2e/ capabilities/ tauri.conf.json build.rs package*.json vite/vitest/tsconfig*  # delete (Task 6)
```

UI-agnostic logic (reducer, store, export, presets) lives outside `ui/` so it keeps 100% coverage.

---

### Task 1: Decouple the command layer from Tauri

**Files:** Modify `Cargo.toml` (workspace + studio), `src/lib.rs`, `src/chat.rs`, `src/main.rs`; delete `build.rs`.

**Interfaces:**
- Produces: `lmkit_studio` exposing only plain structs (no `commands` mod, no `run`). `Emitter` trait unchanged.

- [ ] **Step 1:** Create branch `feat/gpui`. Run `cargo test -p lmkit-studio` and record the green baseline.
- [ ] **Step 2:** In `src/lib.rs` delete `pub mod commands`, the `pub use commands::{...}` block and `pub fn run()`. In `src/chat.rs` delete `TauriEmitter` and `use tauri::Emitter as _;`; keep `CHAT_CHANNEL` only if a test references it (otherwise delete).
- [ ] **Step 3:** In `crates/studio/Cargo.toml` remove `tauri*` deps and `[build-dependencies]`; delete `build.rs`; remove the three `tauri*` lines from root `Cargo.toml` `[workspace.dependencies]`. Add `gpui = "=<latest 0.2.x from crates.io>"` and `async-channel = "2"` to studio. Check `cargo search gpui` first; if the crates.io release lacks an API used below, switch to a git dep pinned to a commit SHA of `zed-industries/zed` and note it in the commit.
- [ ] **Step 4:** `src/main.rs` becomes `fn main() { println!("gpui shell pending"); }` so the workspace builds.
- [ ] **Step 5:** Run `cargo test -p lmkit-studio` → same tests as the baseline pass. Run `cargo build --workspace`.
- [ ] **Step 6:** Commit `refactor(studio): decouple command layer from tauri`.

### Task 2: GPUI shell — window, tab bar, theme, single instance

**Files:** Create `src/ui/mod.rs`, `src/ui/theme.rs`; modify `src/lib.rs` (`pub mod ui;`), `src/main.rs`.

**Interfaces:**
- Produces: `pub fn ui::run()`; `enum Tab { Server, Chat, Models, Settings }`; `struct Shell { tab: Tab, server: Entity<ServerView>, chat: Entity<ChatView>, models: Entity<ModelsView>, settings: Entity<SettingsView> }` implementing `Render`. Views are stubbed `div().child("<Name>")` until Tasks 3–5.
- Produces: `theme::{BG, FG, ACCENT, MUTED, DANGER}` as `gpui::Hsla` fns taking `&App` and honouring `cx.window_appearance()`.

- [ ] **Step 1:** Test `shell_switches_tab` (`#[gpui::test]`): create `Shell`, call `set_tab(Tab::Chat)`, assert `shell.tab == Tab::Chat`.
- [ ] **Step 2:** Run `cargo test -p lmkit-studio ui::` → fails (not defined).
- [ ] **Step 3:** Implement `Shell`, `ui::run()` (`Application::new().run(|cx| cx.open_window(...))`, 1000×700 window titled "LMKit Studio"), tab bar with four clickable labels.
- [ ] **Step 4:** Single instance: take an exclusive lock on `state_dir()/studio.lock` (`std::fs::File::try_lock`); if already held, write nothing and exit 0. Test `second_lock_fails` on the lock helper `fn acquire(dir:&Path)->Option<File>`. (Shortcut: second launch does not focus the first window; upgrade to a socket ping if that matters.)
- [ ] **Step 5:** `cargo test -p lmkit-studio` green; `cargo run -p lmkit-studio` shows the window (manual check).
- [ ] **Step 6:** Commit `feat(studio): gpui shell with tab bar`.

### Task 3: ServerView (status, start/stop)

**Files:** Create `src/ui/server.rs`.

**Interfaces:**
- Consumes: `ServerCmds::live()`, `.status() -> Result<ServerStatus,String>`, `.start(Some(READY_TIMEOUT))`, `.stop()`.
- Produces: `struct ServerView { status: Option<ServerStatus>, busy: bool, error: Option<String> }`; `fn refresh(&mut self, cx: &mut Context<Self>)`, `fn toggle(&mut self, cx: &mut Context<Self>)`. Polls `refresh` every 2 s via `cx.spawn` + `Timer`.

- [ ] **Step 1:** Test `refresh_populates_status` using an injected `ServerCmds` (add `ServerView::with_cmds(ServerCmds)` for tests, temp `state_dir`): after `refresh` + `cx.run_until_parked()`, `status.running == false` and `status.port == 8000` (the default).
- [ ] **Step 2:** Test `toggle_when_stopped_sets_busy_then_error_on_missing_binary`: with `bin_env = Some("/nonexistent")`, after parked, `error.is_some()` and `busy == false`.
- [ ] **Step 3:** Implement; render a status dot (green/grey), host:port, pid, binary + `binary_source`, one Start/Stop button (disabled while `busy`), error text in `DANGER`.
- [ ] **Step 4:** Tests pass; commit `feat(studio): gpui server view`.

### Task 4: ChatView (streaming)

**Files:** Create `src/ui/emitter.rs`, `src/ui/chat.rs`, `src/chat_state.rs` (pure reducer, port of `web/lib/chatState.ts`).

**Interfaces:**
- Produces (pure): `pub struct ChatState { pub msgs: Vec<ChatMsg>, pub turn: Option<u32>, pub error: Option<String> }`, `pub struct ChatMsg { pub role: Role, pub content: String }`, `pub fn reduce(state: ChatState, ev: &ChatEvent) -> ChatState`. Behaviour = `chatState.ts` (read it and its `__tests__/chatState.test.ts`; port every test case 1:1 as Rust tests, including events for stale turn ids being ignored).
- Produces: `GpuiEmitter(pub async_channel::Sender<ChatEvent>)` implementing `Emitter` (`let _ = self.0.send_blocking(event)`).
- Produces: `ChatView::send(&mut self, prompt: String, cx)`: builds `ChatRequest{prompt, history, model}`, calls `ChatCmds::live()?.effective(model)` then `ChatBridge::spawn_turn(Arc<GpuiEmitter>, &target, &prompt, &history)`; a `cx.spawn` loop drains the receiver into `reduce` and `cx.notify()`. `ChatView::cancel(&mut self)` calls `ChatBridge::cancel_turn`.

- [ ] **Step 1:** Port reducer tests first (red) → implement `reduce` (green). Commit separately: `feat(studio): port chat reducer to rust`.
- [ ] **Step 2:** Test `emitter_forwards_events` (send Token, recv equals).
- [ ] **Step 3:** Test `send_without_server_sets_error_and_keeps_input` (`#[gpui::test]`, `ChatCmds` pointing at an empty temp state dir): `state.error` contains "server not running", input text not cleared.
- [ ] **Step 4:** Implement the view: scrollable message list (`uniform_list`), a text input (use GPUI's `TextInput` pattern from the `gpui` `examples/input.rs`; copy that file into `src/ui/text_input.rs` and note its Apache-2.0 origin in the header), model picker fed by `openai::models` (`chat_models` equivalent), Enter sends, Shift+Enter newline, Esc cancels.
- [ ] **Step 5:** Manual check against a running server: tokens stream, cancel keeps partial text. Commit `feat(studio): gpui chat view`.

### Task 5: ModelsView + SettingsView

**Files:** Create `src/ui/models.rs`, `src/ui/settings.rs`.

**Interfaces:**
- Consumes: `ModelCmds::{list, import(&ImportRequest), rename, delete}`; `config::{load, save, path}` and `FileConfig` (fields `host, port, model, system, backend, max_tokens, binary`).
- Produces: `ModelsView { raw: String, error: Option<String>, busy: bool }` (raw `litert-lm list` output rendered in a monospace list, one row per line, with Rename/Delete buttons parsed from the first whitespace-delimited token — match what `ModelsView.svelte` does); `SettingsView { cfg: FileConfig, dirty: bool }` with a labelled input per field and Save → `config::save`.

- [ ] **Step 1:** Test `settings_roundtrip`: set port field to "9000", save into temp dir, reload → `cfg.port == Some(9000)`; empty field saves as `None`; non-numeric port sets an error and does not save.
- [ ] **Step 2:** Test `models_delete_calls_registry` using `ModelCmds` with a stub binary script (reuse `tests/support`) that records its argv; assert `delete("x")` ran with `["delete","x"]` (check `models.rs::delete` for the real argv).
- [ ] **Step 3:** Implement both views; port field validation from `SettingsView.svelte`.
- [ ] **Step 4:** Commit `feat(studio): gpui models and settings views`.

### Task 6: Remove the web stack; fix CI, release, packaging

**Files:** Delete `crates/studio/{web,e2e,capabilities,tauri.conf.json,package.json,package-lock.json,vite.config.ts,vitest.config.ts,tsconfig*.json,index.html,gen,test-results,node_modules}`; modify `.github/workflows/{ci,release}.yml`, `mise.toml`, `flatpak/com.github.maoudia.lmkit.studio.yml`, `README.md`, `docs/SMOKE.md`, `CHANGELOG` untouched (release-please owns it).

- [ ] **Step 1:** Delete the web files above; `cargo build --workspace` still green.
- [ ] **Step 2:** `ci.yml`: remove Node/vitest/Playwright jobs; studio job = `cargo test -p lmkit-studio` with `xvfb-run` on Linux and system deps (`libxkbcommon-x11-dev libwayland-dev libvulkan-dev libasound2-dev libfontconfig-dev`). Keep Allure merge only for Rust results.
- [ ] **Step 3:** `release.yml` studio-bundle: build `cargo build --release -p lmkit-studio`, bundle with `cargo-bundle` (macOS `.app` from `icons/`, ad-hoc sign as today), tar.gz on Linux, zip on Windows. Keep asset names identical to the Tauri release so the updater/README links survive. Keep the "serialize studio-bundle after build" ordering.
- [ ] **Step 4:** Flatpak manifest: drop the node/webkit modules, add the Vulkan/Wayland runtime.
- [ ] **Step 5:** `gh-axi pr` open the PR; verify CI on all three OSes. Commit `chore(studio): drop tauri/svelte toolchain`.

### Task 7: Feature — live-follow log view with filter

**Files:** Create `src/ui/logs.rs`, `src/logfilter.rs` (pure).

**Interfaces:**
- Produces: `pub fn filter_lines<'a>(text: &'a str, needle: &str, level: Option<&str>) -> Vec<&'a str>` (case-insensitive substring; `level` matches a line containing `level` upper-cased). `LogView` polls `ServerCmds::logs_tail(2000)` every 1 s, auto-scrolls to bottom unless the user scrolled up.

- [ ] **Step 1:** Tests: `empty_needle_returns_all`, `case_insensitive_match`, `level_filter_excludes_other_levels`.
- [ ] **Step 2:** Implement `filter_lines`, then `LogView` embedded under the ServerView.
- [ ] **Step 3:** Commit `feat(studio): live server log with filter`.

### Task 8: Feature — persistent chat sessions

**Files:** Create `src/store.rs`; modify `src/ui/chat.rs`.

**Interfaces:**
- Produces: `pub struct Session { pub id: String, pub title: String, pub msgs: Vec<ChatMsg> }`; `pub fn load_all(dir:&Path)->Vec<Session>`; `pub fn save(dir:&Path, s:&Session)->Result<(),String>`; `pub fn delete(dir:&Path, id:&str)->Result<(),String>`. Files: `state_dir()/sessions/<id>.json`. Title = first 40 chars of first user message. `ChatMsg`/`Role` gain `Serialize, Deserialize`.

- [ ] **Step 1:** Tests: `save_then_load_roundtrip`; `corrupt_file_is_skipped` (write `{garbage` to `sessions/a.json`, `load_all` returns the other valid session only); `delete_missing_is_ok`.
- [ ] **Step 2:** Implement with atomic write (write `.tmp`, rename).
- [ ] **Step 3:** ChatView: left sidebar of sessions, "New chat", delete; autosave on `Done`.
- [ ] **Step 4:** Commit `feat(studio): persistent chat sessions`.

### Task 9: Feature — export chat to Markdown + copy message

**Files:** Create `src/export.rs`; modify `src/ui/chat.rs`.

**Interfaces:**
- Produces: `pub fn to_markdown(s:&Session)->String` — `# <title>` then per message `**You:**`/`**Model:**` blocks separated by blank lines. UI: per-message Copy button (`cx.write_to_clipboard(ClipboardItem::new_string(..))`) and an Export button writing `<title>.md` to the user's Downloads dir (`HOME/Downloads`, fall back to state_dir).

- [ ] **Step 1:** Tests: `markdown_has_title_and_roles`, `empty_session_is_title_only`.
- [ ] **Step 2:** Implement + buttons; commit `feat(studio): export and copy chat`.

### Task 10: Feature — system-prompt presets

**Files:** Create `src/presets.rs`; modify `src/ui/chat.rs`, `src/ui/settings.rs`.

**Interfaces:**
- Produces: `pub struct Preset { pub name: String, pub system: String }`; `pub fn load(dir:&Path)->Vec<Preset>` reading `state_dir()/presets.toml` (`[[preset]] name=… system=…`); built-in defaults `["Concise","Code reviewer","Translator"]` returned when the file is missing/invalid. `ChatRequest` gains `system: Option<String>` (additive; `ChatCmds::effective` prefers it over config `system`).

- [ ] **Step 1:** Tests in `tests/chat.rs`: `request_system_overrides_config`; in `presets.rs`: `missing_file_gives_defaults`, `invalid_toml_gives_defaults`, `parses_two_presets`.
- [ ] **Step 2:** Implement; chat header gets a preset dropdown.
- [ ] **Step 3:** Commit `feat(studio): system prompt presets`.

### Task 11: Feature — tokens/sec and keyboard shortcuts

**Files:** Modify `src/chat_state.rs`, `src/ui/chat.rs`, `src/ui/mod.rs`.

**Interfaces:**
- Produces: `ChatState` gains `started: Option<Instant>`-free design: pass time in — `pub fn tokens_per_sec(n_tokens: usize, elapsed: Duration) -> f64` (0.0 when elapsed is zero). Token count = number of `Token` events in the turn (documented approximation). Shortcuts: `cmd/ctrl-1..4` switch tabs, `cmd/ctrl-n` new chat, `cmd/ctrl-k` focus input.

- [ ] **Step 1:** Tests: `tps_zero_elapsed_is_zero`, `tps_100_tokens_2s_is_50`.
- [ ] **Step 2:** Implement, show "NN tok/s" under the last reply; register `actions!` and `cx.bind_keys`.
- [ ] **Step 3:** Commit `feat(studio): tokens per second and shortcuts`.

### Task 12: Final gate

- [ ] **Step 1:** `cargo fmt --check && cargo clippy --workspace -- -D warnings && cargo test --workspace`.
- [ ] **Step 2:** Run the M6 coverage/mutation commands (see `mise.toml`) with `src/ui/**` excluded; non-UI code at 100%.
- [ ] **Step 3:** Manual smoke per updated `docs/SMOKE.md` on macOS (and Linux if available).
- [ ] **Step 4:** Update `README.md` screenshots/build instructions; commit `docs(studio): gpui build and usage`.

---

## Executing with Qwen

`opencode` provider is available; the catalog has no "Qwen 4". Best match: `openrouter/qwen/qwen3.8-max-prime` (or `qwen2.5-coder-32b-instruct` for cheaper single-file tasks). Run **one `delegate_task` per task, sequentially** (each task depends on the previous), `runtimeMode: auto-accept-edits`, with the task text + Global Constraints + Interfaces pasted verbatim, and a Claude review of each diff before the next task. Tasks 7, 9, 10, 11 are independent after Task 5 and can run in parallel worktrees.

## Self-review notes

- Coverage: all four views, wire contract, CI/release/flatpak, and five features have tasks.
- Risk (largest): `gpui` on crates.io is young and its API moves; Task 1 pins it, and Task 4's text input is the most API-sensitive piece. Fallback is a pinned Zed git SHA.
- Risk: lost parity — single instance does not focus the first window (Task 2 shortcut); Windows packaging unverified.
