# litert-studio M1: Workspace + Core Extraction — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Restructure `litert-cli` into a cargo workspace with a UI-agnostic `litert-core` crate, with **zero behavior change** — the CLI's 105 tests, coverage gate, and outputs stay identical.

**Architecture:** The existing single crate splits into `crates/core` (domain logic, config, logs, OpenAI client, process supervisor, platform ops — everything UI-agnostic) and `crates/cli` (clap layer, dispatch, REPL). The CLI consumes core; a temporary re-export shim keeps every task's tree compiling and green. Port traits are deferred to M2 (YAGNI: the mock-server harness already covers testability without them).

**Tech Stack:** Rust 2024 edition, cargo workspace (resolver 3), existing deps (clap, ureq, serde, toml, libc/windows-sys), llvm-cov coverage gate.

**Spec:** `docs/superpowers/specs/2026-12-20-litert-studio-design.md`

## Global Constraints

- Rust edition 2024; `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` must be clean after every task.
- Coverage gate after every task: `cargo llvm-cov --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` exits 0.
- All 105 existing tests stay green; no CLI behavior change (same stdout/stderr, exit codes, commands).
- Use `git mv` to preserve history.
- Shared dependency versions live in `[workspace.dependencies]`; member crates use `{ workspace = true }`.
- Do not introduce port traits, new error types, or async in this plan (spec defers them; YAGNI).

## Review Focus

Failure modes the spec implies that no existing test pins, most likely first:

1. **Behavior drift during the move** (output text, exit codes, arg parsing change). Pinned by: the full integration suite (cli_dispatch/lifecycle assert exact stdout/stderr/exit codes) + a post-reinstall smoke (`litert-cli --version`, `litert-cli status`). Task 3 step.
2. **Windows/Linux build breakage from the platform split** (cfg-gated code paths mis-moved). Pinned by: local cross-target `cargo check` for `x86_64-pc-windows-msvc` and `x86_64-unknown-linux-gnu` in Task 3 (CI also covers, but local check is faster feedback).
3. **Coverage gate regression** (moved code silently loses coverage or the `test_io` exclusion stops matching in the new path). Pinned by: running the gate in every task + confirming the regex matches `crates/core/src/test_io.rs`.
4. **Install path breakage** (`cargo install --path .` stops working once root has no package). Pinned by: README update + `cargo install --path crates/cli` in Task 4.

---

### Task 1: Domain extraction (within the current crate)

Move the three pure model-resolution functions out of the CLI dispatch into a `domain` module — they are UI-agnostic domain logic and belong in core later.

**Files:**
- Create: `src/domain/mod.rs`, `src/domain/model.rs`
- Modify: `src/cli.rs` (remove `resolve_model`, `pick_single`, `with_backend` + their two unit tests; import from `crate::domain`)
- Modify: `src/lib.rs` (add `pub mod domain;`)

**Interfaces:**
- Produces (used by Task 2 when this moves to core):
  - `domain::resolve_model(explicit: Option<&str>, from_env: Option<&str>, from_config: Option<&str>, host: &str, port: u16) -> Result<String, String>`
  - `domain::pick_single(ids: &[String]) -> Option<&str>`
  - `domain::with_backend(model: &str, backend: Option<&str>) -> String`

- [ ] **Step 1: Create `src/domain/model.rs`** with the three functions copied verbatim from `src/cli.rs`, plus their two unit tests (`pick_single_model`, `backend_suffix_appended`) moved into the same file's `#[cfg(test)] mod tests`. `resolve_model` keeps its `api::models` call — change it to `crate::api::models` (same crate for now).
- [ ] **Step 2: `src/domain/mod.rs`**: `pub mod model;`
- [ ] **Step 3: `src/lib.rs`**: add `pub mod domain;`
- [ ] **Step 4: `src/cli.rs`**: delete the three function definitions and their two tests; add `use crate::domain::model::{pick_single, resolve_model, with_backend};` (adjust call sites only if the import path demands it — call sites stay `resolve_model(...)` etc.).
- [ ] **Step 5: Verify** — Run: `cargo fmt && cargo clippy --all-targets -- -D warnings && cargo test`
      Expected: clean clippy, 105 tests green (2 tests relocated, none lost).
- [ ] **Step 6: Commit** — `git add -A && git commit -m "refactor: extract model-resolution domain logic"`

---

### Task 2: Workspace + both crates (with re-export shim)

Create the workspace, move every module into `crates/core` / `crates/cli`, and
keep the CLI compiling untouched via a thin re-export shim in
`crates/cli/src/lib.rs` (deleted in Task 3). Both member manifests exist from
the start, so the tree never has a manifest-less `src/`.

**Files:**
- Modify: `Cargo.toml` (root) — replace `[package]` with `[workspace]` + `[workspace.dependencies]`
- Create: `crates/core/Cargo.toml`, `crates/core/src/lib.rs`
- Create: `crates/cli/Cargo.toml`
- Move (git mv): `src/api.rs`→`crates/core/src/openai.rs`, `src/server.rs`→`crates/core/src/supervisor.rs`, `src/platform.rs`→`crates/core/src/platform.rs`, `src/config.rs`→`crates/core/src/config.rs`, `src/logs.rs`→`crates/core/src/logs.rs`, `src/test_io.rs`→`crates/core/src/test_io.rs`, `src/domain/`→`crates/core/src/domain/`
- Move (git mv): `src/cli.rs`→`crates/cli/src/cli.rs`, `src/repl.rs`→`crates/cli/src/repl.rs`, `src/main.rs`→`crates/cli/src/main.rs`, `tests/`→`crates/cli/tests/`
- Rewrite: `src/lib.rs`→`crates/cli/src/lib.rs` — becomes the shim (below)
- Modify: `crates/core/src/supervisor.rs` — `use crate::{api, platform}` → `use crate::{openai, platform}`
- Modify: `crates/core/src/domain/model.rs` — `crate::api::models` → `crate::openai::models`

**Interfaces:**
- Produces (consumed by Task 3): `litert_core::{config, domain, logs, openai, platform, supervisor}` with the same item names as today's `src` modules (`api::*` → `openai::*`, `server::*` → `supervisor::*`).

- [ ] **Step 1: Root `Cargo.toml`** — replace the whole file with:

```toml
[workspace]
resolver = "3"
members = ["crates/core", "crates/cli"]

[workspace.dependencies]
clap = { version = "4", features = ["derive"] }
clap_complete = "4"
ureq = { version = "3", features = ["json"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
toml = "0.8"
libc = "0.2"
windows-sys = { version = "0.101", features = ["Win32_Foundation", "Win32_System_Threading"] }
tempfile = "3"
```

(The root `[package]` fields — name/version/description/license/repository/keywords/categories — are preserved in Step 3's `crates/cli/Cargo.toml`.)

- [ ] **Step 2: `crates/core/Cargo.toml`**:

```toml
[package]
name = "litert-core"
version = "0.2.0"
edition = "2024"
description = "UI-agnostic core for litert-cli and litert-studio: domain logic, config, logs, OpenAI client, process supervisor"
license = "MIT"
repository = "https://github.com/aoudiamoncef/litert-cli"

[dependencies]
ureq = { workspace = true }
serde = { workspace = true }
serde_json = { workspace = true }
toml = { workspace = true }

[target.'cfg(unix)'.dependencies]
libc = { workspace = true }

[target.'cfg(windows)'.dependencies]
windows-sys = { workspace = true }

[dev-dependencies]
tempfile = { workspace = true }
```

- [ ] **Step 3: `crates/cli/Cargo.toml`** — package `litert-cli` with the old root manifest's metadata (version 0.2.0, edition 2024, description, license MIT, repository, keywords, categories) plus:

```toml
[dependencies]
litert-core = { path = "../core", version = "0.2.0" }
clap = { workspace = true }
clap_complete = { workspace = true }

[dev-dependencies]
serde_json = { workspace = true }
tempfile = { workspace = true }
```

- [ ] **Step 4: `git mv` all sources per the mapping above**, then create `crates/core/src/lib.rs`:

```rust
pub mod config;
pub mod domain;
pub mod logs;
pub mod openai;
pub mod platform;
pub mod supervisor;

#[cfg(test)]
mod test_io;
```

- [ ] **Step 5: Fix intra-core references** — `supervisor.rs`: `use crate::{api, platform}` → `use crate::{openai, platform}`; `domain/model.rs`: `crate::api::models` → `crate::openai::models`. (openai/logs/config/platform/test_io have no other intra-crate imports.)
- [ ] **Step 6: `crates/cli/src/lib.rs`** — replace the old lib.rs content with the shim (deleted in Task 3):

```rust
//! Temporary re-export shim while the CLI migrates onto `litert-core`
//! directly. Deleted in the next task.
pub mod api {
    pub use litert_core::openai::*;
}
pub mod config {
    pub use litert_core::config::*;
}
pub mod domain {
    pub use litert_core::domain::model::*;
}
pub mod logs {
    pub use litert_core::logs::*;
}
pub mod platform {
    pub use litert_core::platform::*;
}
pub mod server {
    pub use litert_core::supervisor::*;
}

pub mod cli;
pub mod repl;

pub use cli::{Ctx, run, run_with};
```

- [ ] **Step 7: Verify** — Run: `cargo fmt && cargo clippy --all-targets -- -D warnings && cargo test`
      Expected: clean clippy; **105 tests green** (core unit tests + cli integration tests, same count as before the move).
- [ ] **Step 8: Coverage gate** — Run: `cargo llvm-cov --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io`
      Expected: exit 0; no `test_io` rows in the report (regex matches the new path).
- [ ] **Step 9: Commit** — `git add -A && git commit -m "refactor: workspace with litert-core; cli sources move to crates/cli (shim)"`

---

### Task 3: Point the CLI at litert-core directly, delete the shim

**Files:**
- Modify: `crates/cli/src/lib.rs` — delete the shim; become `pub mod cli; pub mod repl; pub use cli::{Ctx, run, run_with};`
- Modify: `crates/cli/src/cli.rs` — `use crate::{api, config, domain, logs, repl, server}` → `use litert_core::{config, domain, logs, openai, supervisor};` + `use crate::repl;`; update call sites: `api::` → `openai::`, `server::` → `supervisor::`; `resolve_model/pick_single/with_backend` now from `litert_core::domain` (via `use litert_core::domain::model::{...}` or `domain::model::...` — match Task 1's module shape).
- Modify: `crates/cli/tests/lifecycle.rs` — `use litert_cli::{platform, server}` → `use litert_core::{platform, supervisor}`; `server::start/stop/status` → `supervisor::start/stop/status`.
- Modify: `crates/cli/tests/common/mod.rs`, `cli_dispatch.rs`, `repl.rs`, `bin_smoke.rs` — no changes expected (`litert_cli::cli::...`, `litert_cli::repl`, `CARGO_BIN_EXE_litert-cli` all still valid). Verify.

**Interfaces:**
- Consumes: Task 2's `litert_core` modules.
- Produces: the final M1 structure; `crates/cli` has no re-export shim.

- [ ] **Step 1: Rewrite `crates/cli/src/lib.rs`** (shim removed).
- [ ] **Step 2: Rewire `crates/cli/src/cli.rs`** imports + call sites as listed.
- [ ] **Step 3: Rewire `crates/cli/tests/lifecycle.rs`** as listed.
- [ ] **Step 4: Verify** — `cargo fmt && cargo clippy --all-targets -- -D warnings && cargo test` → 105 green, clippy clean.
- [ ] **Step 5: Cross-target check (the no-miss gate)** —
  ```bash
  rustup target add x86_64-pc-windows-msvc x86_64-unknown-linux-gnu
  cargo check --workspace --target x86_64-pc-windows-msvc
  cargo check --workspace --target x86_64-unknown-linux-gnu
  ```
  Expected: both succeed (cfg-gated Windows/Linux code compiles; no linking needed for `check`).
- [ ] **Step 6: Coverage gate** — `cargo llvm-cov --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` → exit 0.
- [ ] **Step 7: Commit** — `git add -A && git commit -m "refactor: cli consumes litert-core directly; shim removed"`

---

### Task 4: Tooling, docs, and reinstall

**Files:**
- Modify: `README.md` — `cargo install --path .` → `cargo install --path crates/cli`; note the workspace layout.
- Modify: `docs/superpowers/specs/2026-12-20-litert-studio-design.md` — add a milestone note: port traits land in M2 when a second consumer needs to mock them; M1 delivers the module structure + domain extraction (builder discretion, per "Left to the builder").
- Verify (no edit expected): `.github/workflows/ci.yml` and `release.yml` run cargo at the repo root = workspace-wide ✓; `mise.toml` tasks run cargo at root ✓.
- Modify: nothing — reinstall the installed binary from the new path.

- [ ] **Step 1: Update README** install section + add a one-line "Repository layout" note (workspace: crates/core, crates/cli; studio lands in crates/studio in M2).
- [ ] **Step 2: Update the design doc** milestone note.
- [ ] **Step 3: Reinstall + smoke** —
  ```bash
  cargo install --path crates/cli --locked --force
  litert-cli --version          # expect: litert-cli 0.2.0
  litert-cli status             # expect: "server: not running" (exit 0)
  litert-cli --help             # expect: all subcommands listed
  ```
- [ ] **Step 4: Full verification** — `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test && cargo llvm-cov --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io` → all green.
- [ ] **Step 5: Commit** — `git add -A && git commit -m "docs: workspace layout; reinstall path; M1 complete"`

---

## Out of scope (deferred, with reasons)

- **Port traits** (`ChatGateway`, `ServerSupervisor`, `ModelStore`): M2. The mock-server harness already provides testability without traits; introducing `dyn` seams now adds churn without a second consumer. The spec lists port signatures as "left to the builder."
- **`crates/studio`**: M2+. This plan's deliverable is the foundation the studio builds on.
- **Async core**: spec defers; ports would contain the change later.

## Self-review notes

- Spec coverage: M1 milestone ("workspace restructure, core extraction, CLI unchanged, tests + gate green") → Tasks 1–4. Studio surfaces (M2–M5) intentionally not in this plan (separate plan after M1).
- Type consistency: function names/paths carried verbatim from the current source (`api::`→`openai::`, `server::`→`supervisor::`); Task 2's shim guarantees the CLI compiles against the new names before Task 3 rewires it.
- Review Focus items 1–4 each have a pinning step (Task 3 Step 5 cross-check, Task 3/4 gate runs, Task 4 Step 3 smoke).
