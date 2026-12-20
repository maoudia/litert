# litert-cli design

Date: 2026-12-20
Status: approved in chat; builder review skipped (owner directed immediate build)

## Intent

Control the [LiteRT-LM](https://github.com/google-ai-edge/LiteRT-LM) server from a
single command instead of hand-rolling `nohup` + venv paths + `pkill` + raw `curl`.

## Goals

- `litert-cli start | stop | status | chat` for an OpenAI-compatible LiteRT-LM server.
- Open-source crate layout: README, MIT license, mise dev environment, CI + release CD.
- No hardcoded personal paths; discovery via flags and env vars.

## Non-goals

- Not installing/managing litert-lm itself from the CLI (mise tasks own that).
- No model downloading in the CLI proper (`model` is a passthrough to
  `litert-lm import`), no multi-server profiles.

## Constraints

- litert-lm serve exposes `/v1/models`, `/v1/chat/completions` (streaming),
  `/v1/embeddings`; the model is passed per request as a path/name, not at
  server start. The model field accepts a `,backend` suffix.

## Approaches considered

1. **Supervisor + client with pid file (chosen).** CLI spawns `litert-lm serve`
   detached, records pid in `~/.litert-cli/server.pid`, logs to
   `~/.litert-cli/server.log`. `stop` verifies the pid's executable still looks
   like litert before killing (guards against pid reuse). Self-contained,
   testable, no pattern matching against unrelated processes.
2. Foreground-only start + `pkill` for stop. Rejected: `stop` could kill the
   wrong process; no state to check.
3. CLI manages its own venv/installer. Rejected: owner asked for mise; keeps
   the crate a pure supervisor/client.

## Decisions (owner-approved shape, builder calls marked)

- Name `litert-cli`, MIT license (builder call).
- Stack: clap (derive) + clap_complete + ureq 3 (blocking, json) +
  serde/serde_json + toml. No async.
- Binary discovery: `--binary` > `$LITERT_LM_BIN` > `litert-lm` on PATH.
- Model: `--model` > `$LITERT_LM_MODEL` > `config.toml` > the single
  registered model; `--backend` appends the `,backend` suffix.
- Defaults bind `127.0.0.1:9379`; `~/.litert-cli/config.toml` overrides them
  (`host`, `port`, `model`, `system`, `backend`, `max_tokens`); state dir
  overridable with `$LITERT_CLI_STATE_DIR`.
- mise.toml: rust + python + cargo-llvm-cov tools; `setup` creates the venv
  and installs litert-lm (Windows-aware paths via `os_family()` templating);
  `setup-apple` / `setup-nvidia` / `setup-intel` add the accelerator backends;
  dev tasks for fmt/clippy/test/coverage.
- CI: fmt + clippy `-D warnings` + test + coverage gate on macOS, Ubuntu, and
  Windows. CD: tag `v*` builds macos arm64/x86_64 + linux x86_64 + windows
  x86_64 binaries into a GitHub Release.

## v2 (2026-12-20, owner: "target macos linux and windows, add tests, use mise
to install all dependencies" + feature proposal approval)

- **Windows support** (was a non-goal in v1): process management is
  platform-split — unix uses `nohup` + `libc::kill`/`waitpid` + `proc_pidpath`
  (macOS) or `/proc/<pid>/exe` (Linux); Windows uses `DETACHED_PROCESS` spawn
  + `OpenProcess`/`TerminateProcess`/`GetExitCodeProcess` +
  `QueryFullProcessImageNameW`. The pid-reuse guard checks the executable
  path on all platforms.
- **Features**: `start --wait` (readiness poll), `logs [-f]`, interactive
  chat REPL (tty detection), `chat --stream` (SSE), `serve` (foreground),
  `embed`, `model list|import|delete|rename` (passthrough), `completions`,
  default-model resolution, `config.toml` defaults.
- **Testability seam**: the dispatcher runs against an injected `Ctx` (state
  dir, env values, stdin/stdout/stderr, timeouts), so tests drive every
  subcommand without touching the real HOME or network. Failing IO doubles
  live in `src/test_io.rs` (excluded from coverage) and
  `tests/common` (mock HTTP server, rustc-compiled fake `litert-lm` variants).
- **Coverage**: 100% of functions, ≥99% of lines, gated in CI on all three
  OSes. Every error arm is reachable: dead pids (ESRCH), bad binary paths,
  unwritable state files, failing IO, mock-server error responses.
  Known artifacts: three lines register as partial (uncovered sub-regions on
  lines that execute); lcov reports zero uncovered lines.

## Left to the builder

Exact error messages, wait/timeout values, response parsing robustness.
