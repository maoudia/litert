# LMKit Studio M2: Skeleton + Server View — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Stand up the `lmkit-studio` Tauri 2 crate (Svelte + TypeScript frontend) with a working Server view: status, start, stop, logs — all driven through the existing `lmkit-core` supervisor, sharing the CLI's `~/.lmkit` pid-file protocol.

**Architecture:** The studio is a thin shell over `lmkit-core` (domain never grows UI code). Rust side: a `ServerCmds` struct with injected paths (headlessly testable, no Tauri runtime needed for logic) plus thin `#[tauri::command]` wrappers. Frontend: Vite + Svelte calling those commands via `invoke`. Binary resolution gains the builder-approved chain (explicit > env > config > install locations > PATH) as a pure, injectable core function.

**Tech Stack:** Rust 2024 edition; Tauri 2; Svelte 5 + Vite + TypeScript; vitest; tauri-plugin-single-instance; existing harness pattern (rustc-compiled fake `litert-lm` binaries, temp state dirs, no process-env mutation in tests).

**Spec:** `docs/superpowers/specs/2026-12-20-litert-studio-design.md` (approved). Naming note: the spec predates the repo rename — `litert-studio` → crate `lmkit-studio`, `litert-core` → `lmkit-core`, state dir `~/.lmkit`, binary `lmkit`. Builder rulings that bind this plan: Q1 (binary resolution chain), Q2 (no coverage gate for studio; unit+integration tests only), Q3 (headless e2e on 3 OSes, no GUI automation in v1).

## Global Constraints

- Rust edition 2024; workspace resolver "3"; crates: `lmkit-core`, `lmkit-cli` (bin `lmkit`), `lmkit-studio`.
- `cargo clippy --all-targets -- -D warnings` must pass for every crate.
- Coverage gate (100% functions / ≥99% lines) stays for `lmkit-core` + `lmkit-cli` only — studio is exempt (spec builder ruling Q2) but must have real unit + integration tests.
- Core stays synchronous (std threads + ureq); no tokio, no async in core or studio command logic.
- Tests never mutate process env; all env-derived values are injected (struct fields or function params).
- No CLI behavior change in this milestone: the existing `supervisor::resolve_binary(explicit, env)` (2-arg) stays untouched; the CLI keeps using it.
- Do not fork the supervisor: studio drives the same pid-file protocol (`~/.lmkit`, `LMKIT_STATE_DIR`).
- No UI code in `lmkit-core`; no domain logic in Tauri commands (commands are thin ports).
- v1 ships unsigned (builder ruling Q4); no auto-update; single-instance enforcement on.
- Frontend deps installed via npm; `package-lock.json` is committed (CI uses `npm ci`).

## Review Focus

Inputs the spec implies but no existing test exercises; each gets a test in the owning task:

1. **Server already running (e.g. started from the CLI)** — studio `start` must surface core's "server already running (pid N)" error, not spawn a second server. → T2 test `start_twice_refused`.
2. **Stale pid file (server died on its own)** — status must report stopped, not crash or claim running. → T2 test `status_after_stale_pid_is_stopped`.
3. **Missing or huge server log** — `logs_tail` on a missing log returns empty (UI shows an empty pane, not an error); a large log is bounded by the `lines` cap. → T2 tests `logs_missing_is_empty`, `logs_tail_is_bounded`.
4. **No `litert-lm` installed anywhere** — start must fail with an error naming the binary it tried (`cannot start ...`), not hang or panic. → T2 test `start_names_binary_when_spawn_fails`.
5. **Backend command errors must reach the UI** — an `invoke` rejection (server stopped, bad binary) must surface as an error message, not a silent/blank view. → T3 test `api.test.ts` rejection propagation + `ServerView` error banner.

## File Structure

```
crates/studio/
  Cargo.toml                  # package lmkit-studio; deps: lmkit-core, tauri, tauri-plugin-single-instance, serde
  build.rs                    # tauri_build::build()  (T3)
  tauri.conf.json             # Tauri 2 app config; frontendDist web/dist, devUrl :1420  (T3)
  capabilities/default.json   # core:default for window "main"  (T3)
  package.json                # npm root lives here (vite dev/build, vitest, tauri CLI)  (T3)
  vite.config.ts              # svelte plugin, port 1420 strictPort  (T3)
  tsconfig.json               # strict, bundler resolution  (T3)
  index.html                  # loads /web/main.ts  (T3)
  web/
    main.ts                   # mounts App.svelte into #app  (T3)
    App.svelte                # renders <ServerView />  (T3)
    lib/types.ts              # ServerStatus + BinarySource union (mirror of Rust)  (T3)
    lib/api.ts                # invoke wrappers: serverStatus/Start/Stop/Logs  (T3)
    lib/ServerView.svelte     # status card, Start/Stop, logs pane + refresh, 3s status poll  (T3)
    lib/__tests__/api.test.ts # vitest: command names + rejection propagation (mocked invoke)  (T3)
  src/
    lib.rs                    # ServerCmds, ServerStatus, #[tauri::command] wrappers, run()  (T2/T3)
    main.rs                   # fn main() { lmkit_studio::run(); }  (T3)
  tests/
    server.rs                 # headless command-layer tests against fake binaries  (T2)
    support/fake_server.rs    # rustc-compiled fake: sleep + fail variants (studio-local copy)  (T2)
```

Root changes: `Cargo.toml` (workspace member + deps), `.gitignore` (node_modules, web/dist), `.github/workflows/ci.yml` (T2: scope main job; T3: add studio job), `mise.toml` (T3: `studio` dev task), `README.md` (T3: Studio section), `crates/core/src/{supervisor.rs,config.rs}` (T1).

## Task 1: Core — binary resolution chain + config `binary` key

Builder ruling Q1: explicit path > `$LITERT_LM_BIN` > `config.toml` `binary` key > common install locations (pipx `~/.local/bin`, `./.venv/bin`, `~/.venv/bin`; Windows venv `Scripts` instead of `bin`, `.exe` suffix) > `litert-lm` on PATH. The Server view shows the effective path and how it was found, so the resolver returns both.

**Files:**
- Modify: `crates/core/src/supervisor.rs` (add `BinarySource`, `resolve_binary_detailed`; leave `resolve_binary` untouched)
- Modify: `crates/core/src/config.rs` (add `binary` field)
- Test: in-file `#[cfg(test)]` mods (same style as existing code)

**Interfaces:**
- Consumes: nothing new.
- Produces (Task 2 depends on these exact names):
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
  #[serde(rename_all = "lowercase")]
  pub enum BinarySource {
      Explicit,   // Settings override (M4 wires this; today: nothing sets it)
      Env,        // $LITERT_LM_BIN
      #[serde(rename = "config")] // wire contract pins "config", not "configfile"
      ConfigFile, // config.toml `binary` key
      Install,    // a common install location that exists
      Path,       // bare `litert-lm`, resolved on PATH at spawn time
  }
  // impl std::fmt::Display for BinarySource — see step 3 for exact strings.
  // A serde test pins all 5 wire strings: explicit/env/config/install/path.

  pub fn resolve_binary_detailed(
      explicit: Option<&str>,
      bin_env: Option<&str>,
      config_binary: Option<&str>,
      home: &Path,
      cwd: &Path,
  ) -> (String, BinarySource)

  // config.rs FileConfig gains:
  pub binary: Option<String>,
  ```

- [ ] **Step 1: Write the failing tests** in `crates/core/src/supervisor.rs` tests mod:

```rust
#[test]
fn resolution_chain_order_and_sources() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let cwd = tmp.path();
    // explicit wins over everything
    assert_eq!(
        resolve_binary_detailed(Some("/x/lm"), Some("/e/lm"), Some("/c/lm"), home, cwd),
        ("/x/lm".to_string(), BinarySource::Explicit)
    );
    // env next
    assert_eq!(
        resolve_binary_detailed(None, Some("/e/lm"), Some("/c/lm"), home, cwd),
        ("/e/lm".to_string(), BinarySource::Env)
    );
    // config next
    assert_eq!(
        resolve_binary_detailed(None, None, Some("/c/lm"), home, cwd),
        ("/c/lm".to_string(), BinarySource::ConfigFile)
    );
    // nothing set, nothing installed -> PATH name
    assert_eq!(
        resolve_binary_detailed(None, None, None, home, cwd),
        ("litert-lm".to_string(), BinarySource::Path)
    );
}

#[test]
fn install_locations_are_checked_in_order() {
    // Platform-aware so the same test runs on all 3 OSes and covers both
    // cfg branches across the CI matrix (exe suffix + venv dir name).
    #[cfg(windows)]
    let (exe, venv_dir) = ("litert-lm.exe", "Scripts");
    #[cfg(not(windows))]
    let (exe, venv_dir) = ("litert-lm", "bin");
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let cwd = tmp.path().join("cwd");
    std::fs::create_dir_all(home.join(".local/bin")).unwrap();
    std::fs::create_dir_all(cwd.join(".venv").join(venv_dir)).unwrap();
    std::fs::write(home.join(".local/bin").join(exe), b"").unwrap();
    std::fs::write(cwd.join(".venv").join(venv_dir).join(exe), b"").unwrap();
    // pipx location wins (first in chain)
    assert_eq!(
        resolve_binary_detailed(None, None, None, &home, &cwd),
        (home.join(".local/bin").join(exe).display().to_string(), BinarySource::Install)
    );
    // remove pipx one; cwd/.venv wins next
    std::fs::remove_file(home.join(".local/bin").join(exe)).unwrap();
    assert_eq!(
        resolve_binary_detailed(None, None, None, &home, &cwd),
        (cwd.join(".venv").join(venv_dir).join(exe).display().to_string(), BinarySource::Install)
    );
    // remove it too; ~/.venv is the third candidate
    std::fs::remove_file(cwd.join(".venv").join(venv_dir).join(exe)).unwrap();
    std::fs::create_dir_all(home.join(".venv").join(venv_dir)).unwrap();
    std::fs::write(home.join(".venv").join(venv_dir).join(exe), b"").unwrap();
    assert_eq!(
        resolve_binary_detailed(None, None, None, &home, &cwd),
        (home.join(".venv").join(venv_dir).join(exe).display().to_string(), BinarySource::Install)
    );
}

#[test]
fn binary_source_display_strings() {
    use std::fmt::Write as _;
    for (src, want) in [
        (BinarySource::Explicit, "explicit path"),
        (BinarySource::Env, "environment LITERT_LM_BIN"),
        (BinarySource::ConfigFile, "config.toml"),
        (BinarySource::Install, "install location"),
        (BinarySource::Path, "PATH"),
    ] {
        assert_eq!(src.to_string(), want);
    }
}

#[test]
fn config_parses_binary_key() {
    let dir = tempfile::tempdir().unwrap();
    let file = crate::config::path(dir.path());
    std::fs::write(&file, "binary = \"/opt/litert-lm\"\n").unwrap();
    let cfg = crate::config::load(&file).unwrap();
    assert_eq!(cfg.binary.as_deref(), Some("/opt/litert-lm"));
}
```

Also extend the existing `parses_all_fields` test in `config.rs` with `binary = "litert-lm"` in the TOML and `binary: Some("litert-lm".into())` in the expected struct.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p lmkit-core`
Expected: FAIL — `cannot find `resolve_binary_detailed` in `crate::supervisor`` (and `binary` field missing on `FileConfig`).

- [ ] **Step 3: Implement**

In `crates/core/src/supervisor.rs`:

```rust
/// How the effective `litert-lm` path was chosen (Server view shows this).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BinarySource {
    Explicit,   // Settings override (M4 wires this; today: nothing sets it)
    Env,        // $LITERT_LM_BIN
    ConfigFile, // config.toml `binary` key
    Install,    // a common install location that exists
    Path,       // bare `litert-lm`, resolved on PATH at spawn time
}

impl std::fmt::Display for BinarySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            BinarySource::Explicit => "explicit path",
            BinarySource::Env => "environment LITERT_LM_BIN",
            BinarySource::ConfigFile => "config.toml",
            BinarySource::Install => "install location",
            BinarySource::Path => "PATH",
        };
        f.write_str(s)
    }
}

/// Resolve the litert-lm binary: explicit > env > config.toml `binary` >
/// common install locations > PATH. Pure: home/cwd are parameters, never
/// read from env here, so tests inject temp dirs. Returns (path, source).
///
/// Install candidates, first existing wins (venv layout is platform-dependent):
/// 1. `<home>/.local/bin/litert-lm[.exe]`   (pipx)
/// 2. `<cwd>/.venv/bin/litert-lm[.exe]`     (unix) / `.venv/Scripts/...` (windows)
/// 3. `<home>/.venv/bin/litert-lm[.exe]`    (unix) / `.venv/Scripts/...` (windows)
///
/// Note: the CLI keeps using the 2-arg `resolve_binary` (frozen behavior,
/// M1 anti-goal); this chain is for the studio until the CLI adopts it.
///
/// The exe suffix ("" unix / ".exe" windows) and venv dir ("bin" unix /
/// "Scripts" windows) are chosen with inline `#[cfg]` expressions inside
/// this function — no separate helper — so per-OS function coverage stays
/// at 100% (each OS only compiles its own branch).
pub fn resolve_binary_detailed(
    explicit: Option<&str>,
    bin_env: Option<&str>,
    config_binary: Option<&str>,
    home: &Path,
    cwd: &Path,
) -> (String, BinarySource) {
    // body: if explicit -> (to_string, Explicit); else if bin_env -> (.., Env);
    // else if config_binary -> (.., ConfigFile); else build the 3 candidates
    // with the platform venv dir ("bin" unix / "Scripts" windows) and the
    // platform exe suffix ("" unix / ".exe" windows — same cfg pattern as
    // crates/cli/tests/common/mod.rs fake_name()), first existing ->
    // (path.display().to_string(), Install); else ("litert-lm", Path).
}
```

In `crates/core/src/config.rs`: add `pub binary: Option<String>,` to `FileConfig` (keeps `deny_unknown_fields`; old configs without the key still parse).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p lmkit-core && cargo llvm-cov -p lmkit-core --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io`
Expected: PASS, gate green (every `BinarySource` arm and both install-candidate branches are exercised; the Display impl's 5 arms are pinned by `binary_source_display_strings`).

- [ ] **Step 5: Commit**

```bash
git add crates/core/src/supervisor.rs crates/core/src/config.rs
git commit -m "feat(core): detailed binary resolution chain with source (studio M2, spec ruling Q1)"
```

## Task 2: Studio crate — command layer (Rust, headless-tested) + CI scoping

The Tauri app skeleton minus pixels: `lmkit-studio` compiles, its command logic is tested headlessly against fake `litert-lm` binaries, and CI keeps passing on all 3 OSes (main job scoped to core+cli while the frontend does not exist yet).

**Files:**
- Create: `crates/studio/Cargo.toml`, `crates/studio/src/lib.rs`, `crates/studio/tests/server.rs`, `crates/studio/tests/support/fake_server.rs`
- Modify: `Cargo.toml` (root: workspace member + deps), `.github/workflows/ci.yml` (scope main job)
- Test: `crates/studio/tests/server.rs`

**Interfaces:**
- Consumes (from Task 1): `supervisor::resolve_binary_detailed`, `supervisor::BinarySource`, `config::FileConfig.binary`. From existing core: `supervisor::{state_dir, start, stop, status, log_file, DEFAULT_HOST, DEFAULT_PORT, READY_TIMEOUT}`, `config::{load, path}`, `config::FileConfig` fields `host/port/binary`.
- Produces (Task 3 depends on these exact names):
  ```rust
  #[derive(serde::Serialize)]
  pub struct ServerStatus {
      pub running: bool,
      pub pid: Option<u32>,
      pub host: String,
      pub port: u16,
      pub binary: String,
      pub binary_source: BinarySource, // lmkit_core::supervisor::BinarySource
  }

  pub struct ServerCmds {
      pub state_dir: PathBuf,
      pub bin_env: Option<String>, // $LITERT_LM_BIN, injected
      pub home: PathBuf,           // injected (resolution chain)
      pub cwd: PathBuf,            // injected (resolution chain)
  }
  impl ServerCmds {
      pub fn live() -> Result<Self, String>;               // fills from env/HOME/cwd; state_dir via lmkit_core
      pub fn status(&self) -> Result<ServerStatus, String>;
      pub fn start(&self, wait: Option<Duration>) -> Result<u32, String>;
      pub fn stop(&self) -> Result<bool, String>;
      pub fn logs_tail(&self, lines: usize) -> Result<String, String>;
  }

  #[tauri::command] pub fn server_status() -> Result<ServerStatus, String>;
  #[tauri::command] pub fn server_start() -> Result<u32, String>;
  #[tauri::command] pub fn server_stop() -> Result<bool, String>;
  #[tauri::command] pub fn server_logs(lines: Option<usize>) -> Result<String, String>;
  ```

- [ ] **Step 1: Crate skeleton**

`crates/studio/Cargo.toml`:
```toml
[package]
name = "lmkit-studio"
version = "0.2.0"
edition = "2024"
description = "Desktop studio for the LiteRT-LM server: server control, chat, models, settings"
license = "MIT"
repository = "https://github.com/maoudia/litertlm-tools"

[lib]
name = "lmkit_studio"
path = "src/lib.rs"

[dependencies]
lmkit-core = { path = "../core", version = "0.2.0" }
tauri = { workspace = true }
tauri-plugin-single-instance = { workspace = true }
serde = { workspace = true }

[dev-dependencies]
tempfile = { workspace = true }
```

Root `Cargo.toml`: add `"crates/studio"` to `members`; add to `[workspace.dependencies]`:
```toml
tauri = { version = "2" }
tauri-build = { version = "2" }
tauri-plugin-single-instance = { version = "2" }
```

`crates/studio/src/lib.rs`: minimal stub so the crate compiles (`pub use` nothing yet). Run `cargo check -p lmkit-studio` — Expected: compiles (first Tauri compile pulls many crates; on Linux CI this needs the webkit deps added in Task 3's studio job — this task's CI change only *excludes* studio from the main job, so the main job stays green).

- [ ] **Step 2: Write the failing tests** — `crates/studio/tests/support/fake_server.rs` (studio-local copy of the CLI harness fake, only the two variants studio needs):

```rust
//! Stand-in for the `litert-lm` binary (studio tests): compiled with plain
//! rustc, one variant per --cfg flag. Names contain "litert" so the
//! pid-reuse guard in stop accepts them.
//! - --cfg fake_sleep: stay alive 60s (a "server")
//! - --cfg fake_fail:  exit immediately with code 3
fn main() {
    #[cfg(fake_sleep)]
    {
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    #[cfg(fake_fail)]
    {
        std::process::exit(3);
    }
    std::process::exit(0);
}
```

`crates/studio/tests/server.rs` — helper (same pattern as `crates/cli/tests/common/mod.rs`): `compile_fake(cfg_flag, base_name)` via `rustc --edition 2024 --cfg <flag> -o <temp_dir>/<name>`, per-test `OnceLock` variants, and a `cmds(state_dir)` helper returning `ServerCmds { state_dir, bin_env: None, home: <fresh tempdir>, cwd: <fresh tempdir> }` with fresh tempdirs so install-location checks find nothing.

Tests (exact names + assertions):

```rust
#[test] fn status_when_never_started() {
    // ServerCmds in a fresh temp state dir:
    let s = cmds(&dir).status().unwrap();
    assert!(!s.running);
    assert_eq!(s.pid, None);
    assert_eq!(s.host, "127.0.0.1");
    assert_eq!(s.port, 9379);
    assert_eq!(s.binary, "litert-lm");           // empty home/cwd -> PATH
    assert_eq!(s.binary_source, BinarySource::Path);
}

#[test] fn start_stop_cycle() {
    let cmds = cmds_with_bin(&dir, fake_sleep()); // bin_env=Some(sleep fake)
    let pid = cmds.start(None).unwrap();          // wait=None: fast tests
    assert!(pid > 0);
    let s = cmds.status().unwrap();
    assert!(s.running && s.pid == Some(pid));
    assert!(cmds.stop().unwrap());                 // true: a process was stopped
    assert!(!cmds.status().unwrap().running);
}

#[test] fn start_twice_refused() {
    // start succeeds; second start returns Err containing "already running"
}

#[test] fn start_fails_when_binary_dies() {
    // bin_env = fail fake -> Err containing "exited immediately"
}

#[test] fn start_names_binary_when_spawn_fails() {
    // Determinism rule: no test may depend on PATH contents. Use
    // bin_env=Some("/definitely/not/here/litert-lm") (nonexistent absolute
    // path): start must return Err containing "cannot start" and that path.
    // The PATH-fallback name itself is pinned by status_when_never_started
    // (binary == "litert-lm") and by Task 1's resolver tests.
}

#[test] fn status_reports_config_binary_and_source() {
    // write config.toml with binary = "<sleep fake>"; status().binary == that path,
    // binary_source == ConfigFile. Also: bin_env set -> source Env wins over config.
}

#[test] fn status_after_stale_pid_is_stopped() {
    // spawn a trivial child (e.g. `true` / `cmd /C exit 0` on windows), reap it,
    // write its pid to the pid file; status() -> running == false.
}

#[test] fn logs_missing_is_empty() {
    assert_eq!(cmds(&dir).logs_tail(200).unwrap(), "");
}

#[test] fn logs_tail_is_bounded() {
    // write 500 lines to the log file; logs_tail(10) == last 10 lines joined by \n
}
```

- [ ] **Step 3: Run tests to verify they fail**

Run: `cargo test -p lmkit-studio`
Expected: FAIL — `ServerCmds`/`ServerStatus` do not exist.

- [ ] **Step 4: Implement `crates/studio/src/lib.rs`**

```rust
//! lmkit-studio command layer: thin ports over lmkit-core for the Server
//! view. All environment-derived values are injected (ServerCmds fields),
//! so tests never mutate process env. The #[tauri::command] wrappers fill
//! the injections from the real environment.

use std::path::PathBuf;
use std::time::Duration;

use lmkit_core::{config, supervisor};

pub use lmkit_core::supervisor::BinarySource;

pub struct ServerCmds { pub state_dir: PathBuf, pub bin_env: Option<String>, pub home: PathBuf, pub cwd: PathBuf }

impl ServerCmds {
    /// Live instance from the real environment. HOME (or USERPROFILE on
    /// Windows) else cwd; LMKIT_STATE_DIR respected via lmkit_core.
    pub fn live() -> Result<Self, String> { /* env::var_os("HOME").or_else(USERPROFILE) else cwd; bin_env = env::var("LITERT_LM_BIN").ok(); state_dir = supervisor::state_dir()? */ }

    pub fn status(&self) -> Result<ServerStatus, String> {
        // cfg = config::load(&config::path(&self.state_dir))?  (missing file -> default)
        // (bin, src) = supervisor::resolve_binary_detailed(None, self.bin_env.as_deref(), cfg.binary.as_deref(), &self.home, &self.cwd)
        // pid = supervisor::status(&self.state_dir)?
        // Ok(ServerStatus { running: pid.is_some(), pid, host: cfg.host.unwrap_or(DEFAULT_HOST), port: cfg.port.unwrap_or(DEFAULT_PORT), binary: bin, binary_source: src })
    }

    pub fn start(&self, wait: Option<Duration>) -> Result<u32, String> {
        // cfg = load(...)?; (bin, _) = resolve_binary_detailed(...same...);
        // supervisor::start(Some(&bin), None, None, &host, port, wait, &self.state_dir)
        // host/port from cfg with DEFAULT_HOST/DEFAULT_PORT fallbacks.
    }

    pub fn stop(&self) -> Result<bool, String> { supervisor::stop(&self.state_dir) }

    pub fn logs_tail(&self, lines: usize) -> Result<String, String> {
        // file = supervisor::log_file(&self.state_dir);
        // read_to_string: NotFound -> Ok(String::new()); other Err -> Err;
        // Ok(text) -> last `lines` lines joined with "\n" (text.lines().rev().take(lines).rev())
    }
}

#[derive(serde::Serialize)]
pub struct ServerStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub host: String,
    pub port: u16,
    pub binary: String,
    pub binary_source: BinarySource,
}

#[tauri::command] pub fn server_status() -> Result<ServerStatus, String> { ServerCmds::live()?.status() }
#[tauri::command] pub fn server_start() -> Result<u32, String> { ServerCmds::live()?.start(Some(supervisor::READY_TIMEOUT)) }
#[tauri::command] pub fn server_stop() -> Result<bool, String> { ServerCmds::live()?.stop() }
#[tauri::command] pub fn server_logs(lines: Option<usize>) -> Result<String, String> { ServerCmds::live()?.logs_tail(lines.unwrap_or(200)) }
```

Note: `BinarySource` is re-exported from the studio lib (`pub use lmkit_core::supervisor::BinarySource;`) so the integration test and the frontend contract reference one type.

- [ ] **Step 5: Run tests to verify they pass**

Run: `cargo test -p lmkit-studio && cargo clippy -p lmkit-studio --all-targets -- -D warnings && cargo fmt`
Expected: PASS; clippy clean. (GUI cannot run headlessly — the command logic is what this task verifies; the frontend in Task 3 exercises the same commands through `invoke`.)

- [ ] **Step 6: CI scoping (same commit)**

In `.github/workflows/ci.yml` main `check` job:
- `cargo clippy --all-targets -- -D warnings` → `cargo clippy --all-targets --workspace --exclude lmkit-studio -- -D warnings`
- `cargo test` → `cargo test --workspace --exclude lmkit-studio`
- coverage: `cargo llvm-cov --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` → `cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io`
- `cargo fmt --check` stays workspace-wide (no compile; covers studio formatting).

- [ ] **Step 7: Commit**

```bash
git add crates/studio Cargo.toml Cargo.lock .github/workflows/ci.yml
git commit -m "feat(studio): command layer over lmkit-core (Server view logic, headless-tested)"
```

## Task 3: Frontend + app wiring + studio CI job + docs

The visible deliverable: a running desktop window with the Server view, built and tested on all 3 OSes.

**Files:**
- Create: `crates/studio/build.rs`, `tauri.conf.json`, `capabilities/default.json`, `package.json`, `vite.config.ts`, `tsconfig.json`, `index.html`, `web/main.ts`, `web/App.svelte`, `web/lib/{types.ts,api.ts,ServerView.svelte}`, `web/lib/__tests__/api.test.ts`, `crates/studio/src/main.rs`
- Modify: `crates/studio/src/lib.rs` (add `run()`), `.github/workflows/ci.yml` (studio job), `.gitignore`, `mise.toml`, `README.md`
- Test: `crates/studio/web/lib/__tests__/api.test.ts` (vitest)

**Interfaces:**
- Consumes: Task 2's commands (`server_status`, `server_start`, `server_stop`, `server_logs`) and `ServerStatus` shape.
- Produces: `lmkit_studio::run()` (called by `src/main.rs`); the `tauri` script (`npm run tauri dev`) for developers.

- [ ] **Step 1: Failing vitest test** — `web/lib/__tests__/api.test.ts`:

```ts
import { describe, expect, it, vi, beforeEach } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import { serverStatus, serverStart, serverStop, serverLogs } from "../api";

const mocked = vi.mocked(invoke);

describe("api wrappers", () => {
  beforeEach(() => mocked.mockReset());

  it("calls the right commands with the right args", async () => {
    mocked.mockResolvedValue({} as never);
    await serverStatus(); await serverStart(); await serverStop(); await serverLogs();
    expect(mocked).toHaveBeenNthCalledWith(1, "server_status");
    expect(mocked).toHaveBeenNthCalledWith(2, "server_start");
    expect(mocked).toHaveBeenNthCalledWith(3, "server_stop");
    expect(mocked).toHaveBeenNthCalledWith(4, "server_logs", { lines: 200 });
  });

  it("propagates backend rejections", async () => {
    mocked.mockRejectedValue(new Error("server already running (pid 42)"));
    await expect(serverStart()).rejects.toThrow("server already running (pid 42)");
  });
});
```

Run: `cd crates/studio && npm test` (after Step 2 scaffold) — Expected: FAIL (api.ts does not exist).

- [ ] **Step 2: Scaffold frontend + app files** (exact contents pinned by the test above and the spec):

`package.json` — name `lmkit-studio-frontend`, private, type module; scripts: `dev: vite`, `build: vite build`, `test: vitest run`, `tauri: tauri`; dependencies: `@tauri-apps/api` (latest 2.x); devDependencies: `svelte`, `@sveltejs/vite-plugin-svelte`, `vite`, `typescript`, `vitest`, `@tauri-apps/cli` (install latest stable; commit the generated `package-lock.json`).

`vite.config.ts`:
```ts
import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  // tauri.conf.json expects frontendDist "web/dist"; vite's default outDir
  // ("dist") would not match.
  build: { outDir: "web/dist" },
  server: { port: 1420, strictPort: true },
});
```

`tsconfig.json`: strict; `"moduleResolution": "bundler"`; `"module": "esnext"`; `"target": "es2022"`; include `web/**/*.ts`, `web/**/*.svelte`.

`index.html`: standard Vite+Svelte shell; `<script type="module" src="/web/main.ts"></script>`; title `LMKit Studio`.

`web/main.ts`: mount `App` from `./App.svelte` into `#app`.

`web/App.svelte`: renders `<ServerView />`.

`web/lib/types.ts`:
```ts
export type BinarySource = "explicit" | "env" | "config" | "install" | "path";
export interface ServerStatus {
  running: boolean;
  pid: number | null;
  host: string;
  port: number;
  binary: string;
  binary_source: BinarySource;
}
```

`web/lib/api.ts`:
```ts
import { invoke } from "@tauri-apps/api/core";
import type { ServerStatus } from "./types";

export const serverStatus = () => invoke<ServerStatus>("server_status");
export const serverStart = () => invoke<number>("server_start");
export const serverStop = () => invoke<boolean>("server_stop");
export const serverLogs = (lines = 200) => invoke<string>("server_logs", { lines });
```

`web/lib/ServerView.svelte` — behavior pinned:
- `onMount`: load status + logs; `setInterval` 3000ms polls `serverStatus`; `onDestroy` clears the interval.
- Status card: pill (`Running` green when `running`, `Stopped` otherwise), pid, `host:port`, binary path + source label.
- Buttons: `Start` (disabled while `running` or `busy`), `Stop` (disabled while `!running` or `busy`); on click set `busy`, call api, refresh status+logs, on error show error banner (`$state`/runes or plain `let` — Svelte 5 runes allowed).
- Logs: `<pre>` (scrollable, monospace) + `Refresh` button calling `serverLogs()`.
- Error banner: last error string, dismissed on next successful action.

- [ ] **Step 3: Run vitest to verify it passes**

Run: `cd crates/studio && npm test`
Expected: PASS (2 tests).

- [ ] **Step 4: Rust bin + Tauri config**

`crates/studio/build.rs`:
```rust
fn main() {
    tauri_build::build()
}
```
(add `tauri-build = { workspace = true }` under `[build-dependencies]` in `crates/studio/Cargo.toml`.)

`crates/studio/tauri.conf.json`:
```json
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "LMKit Studio",
  "version": "0.2.0",
  "identifier": "com.github.maoudia.lmkit.studio",
  "build": {
    "frontendDist": "web/dist",
    "devUrl": "http://localhost:1420",
    "beforeDevCommand": "npm run dev",
    "beforeBuildCommand": "npm run build"
  },
  "app": {
    "windows": [{ "title": "LMKit Studio", "width": 980, "height": 720 }],
    "security": { "csp": null }
  }
}
```

`crates/studio/capabilities/default.json`:
```json
{
  "identifier": "default",
  "description": "Capabilities for the main window",
  "windows": ["main"],
  "permissions": ["core:default"]
}
```

`crates/studio/src/lib.rs` — add:
```rust
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .invoke_handler(tauri::generate_handler![
            server_status, server_start, server_stop, server_logs
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
```

`crates/studio/src/main.rs`:
```rust
#[cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn main() {
    lmkit_studio::run();
}
```

- [ ] **Step 5: Build + verify (no GUI in CI)**

Run:
```bash
cd crates/studio
npm ci && npm run build        # produces web/dist (required by generate_context!)
npm test
cd ../..
cargo check -p lmkit-studio --all-targets   # bin compiles against web/dist
cargo fmt && cargo clippy --workspace -- -D warnings 2>&1 | tail -5
```
Expected: build OK, tests pass, clippy clean. (`cargo tauri dev` needs a display — verified manually by the owner; headless verification is commands + frontend build + vitest per spec ruling Q3.)

- [ ] **Step 6: Studio CI job + docs**

Add to `.github/workflows/ci.yml`:
```yaml
  studio:
    strategy:
      matrix:
        os: [macos-latest, ubuntu-latest, windows-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - uses: actions/setup-node@v4
        with:
          node-version: 22
      - name: Install Linux WebKit deps
        if: matrix.os == 'ubuntu-latest'
        run: sudo apt-get update && sudo apt-get install -y libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev
      - name: Frontend
        working-directory: crates/studio
        run: |
          npm ci
          npm run build
          npm test
      - run: cargo clippy -p lmkit-studio --all-targets -- -D warnings
      - run: cargo test -p lmkit-studio
```

`.gitignore`: add `crates/studio/node_modules/` and `crates/studio/web/dist/`.

`mise.toml` — add:
```toml
[tasks.studio]
description = "Run the LMKit Studio desktop app in dev mode"
run = "cd crates/studio && npm run tauri dev"
```

`README.md` — add a Studio section: what it is (Server view in M2), dev run (`mise setup` then `cd crates/studio && npm install && mise run studio` from repo root — adjust to actual task path), status (M2: server control; chat/models/settings in later milestones).

- [ ] **Step 7: Commit**

```bash
git add -A
git commit -m "feat(studio): Server view frontend, app wiring, studio CI job"
```

## Task 4: Whole-branch verification + review gate

- [ ] **Step 1: Full local gate**

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io
cd crates/studio && npm ci && npm run build && npm test
```
Expected: all green.

- [ ] **Step 2: Push and watch CI on all jobs (check + studio, 3 OSes each)**

Run: `git push origin main` then `gh run watch <id>`.
Expected: every job green — this is the first 3-OS validation of the studio (spec ruling Q3: headless e2e; the ubuntu job installs WebKitGTK deps; Windows compiles Tauri against the runner's WebView2).

- [ ] **Step 3: Ledger + report**

Append to `.superpowers/sdd/2026-12-20-litert-studio-m1-workspace-core/progress.md` (or a new `...-m2-server-view/progress.md`): milestone summary, port-trait deferral ruling (traits stay deferred — the studio consumes core's injectable API directly; no mocking need arose), and anything the fresh-eyes review flagged.

## Self-Review Notes (run after writing)

1. **Spec coverage:** M2 = "studio skeleton + Server view" → Tasks 1-3. Resolution chain (Q1) → Task 1. No coverage gate for studio (Q2) → Global Constraints + Task 4 gate scopes core+cli only. Headless e2e on 3 OSes (Q3) → Task 3 studio job. Single-instance (builder default) → Task 3 `run()`. Unsigned (Q4) → nothing to do in M2. Chat/Models/Settings/streaming bridge → explicitly M3/M4 (not this plan). CLI behavior frozen → Task 1 keeps 2-arg `resolve_binary`; Task 2/3 add no CLI changes.
2. **Step scan:** every step is one action with a checkable result; bodies only where the signature+tests don't determine the code (resolution-chain internals, ServerCmds method bodies are sketched but the tests pin behavior).
3. **Type consistency:** `ServerStatus` fields, `ServerCmds` methods, command names (`server_status` etc.), vitest expectations (`{ lines: 200 }`), tauri.conf `frontendDist: "web/dist"` vs vite output — checked consistent.
4. **Review Focus:** all 5 items have named tests in owning tasks (T2: 1,2,3,4; T3: 5).
5. **Proportion:** plan ~ spec-sized; code blocks are contracts (signatures, tests, config), not transcripts.
## Deferred to later milestones (from M2 execution + final review)

- **M3:** fresh-clone papercut — `mise run test`/`clippy` (workspace-wide) fail before the frontend is built once (`generate_context!` needs `web/dist`); add README first-time note or a mise dependency. Streaming bridge: decide early whether `logs` becomes an event-stream command (poll-and-reread shows its limits with a chatty server); `effective()` tuple is the reuse point for chat/models commands. Parked observation: mac `cli_dispatch` echo-fake single-shot flake under heavy load (unreproducible: 6/6 clean, base-window hypothesis 0/800 in podman); stderr-hardened asserts capture text if it recurs — diagnose with evidence then.
- **M4:** wire `svelte-check` (or a typecheck script) into frontend CI — `vite build` transpiles without typechecking.
- **M5:** replace 32×32 placeholder icons (`crates/studio/icons/`) with real branding; harden `csp: null` in tauri.conf.json for bundled assets; single-instance plugin: focus existing window on second launch (currently no-op callback).
