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
- No model downloading, no streaming, no multi-server profiles, no Windows support.

## Constraints

- litert-lm serve exposes `/v1/models`, `/v1/chat/completions`, `/v1/embeddings`;
  the model is passed per request as a path/name, not at server start.
- macOS/Linux: detaching uses `nohup` (Windows lacks it).

## Approaches considered

1. **Supervisor + client with pid file (chosen).** CLI spawns `litert-lm serve`
   detached via `nohup`, records pid in `~/.litert-cli/server.pid`, logs to
   `~/.litert-cli/server.log`. `stop` verifies the pid still looks like litert
   before killing (guards against pid reuse). Self-contained, testable, no pattern
   matching against unrelated processes.
2. Foreground-only start + `pkill` for stop. Rejected: `stop` could kill the wrong
   process; no state to check.
3. CLI manages its own venv/installer. Rejected: owner asked for mise; keeps the
   crate a pure supervisor/client.

## Decisions (owner-approved shape, builder calls marked)

- Name `litert-cli`, MIT license (builder call).
- Stack: clap (derive) + ureq 3 (blocking, json feature) + serde/serde_json. No async.
- Binary discovery: `--binary` > `LITERT_LM_BIN` > `litert-lm` on PATH.
- Model: `--model` > `LITERT_LM_MODEL`; required for `chat`, no default.
- Defaults bind `127.0.0.1:9379` (server's own defaults).
- mise.toml: rust + python tools; `setup` task creates `.venv` and installs
  `litert-lm`; `setup-npu` adds nightly + Apple CoreAI backend for the NPU;
  `[env] LITERT_LM_BIN` points at the venv binary inside the repo.
- CI: fmt + clippy `-D warnings` + test on macOS and Ubuntu.
- CD: tag `v*` builds macos arm64/x86_64 + linux x86_64 binaries into a GitHub
  Release (plain Actions; cargo-dist rejected as overkill at this size).

## Left to the builder

Exact error messages, wait/timeout values, response parsing robustness.
