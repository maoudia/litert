# litert-cli

[![CI](https://github.com/maoudia/litertlm-tools/actions/workflows/ci.yml/badge.svg)](https://github.com/maoudia/litertlm-tools/actions/workflows/ci.yml)
[![Release](https://github.com/maoudia/litertlm-tools/actions/workflows/release.yml/badge.svg)](https://github.com/maoudia/litertlm-tools/actions/workflows/release.yml)

Start, stop, monitor and chat with the [LiteRT-LM](https://github.com/google-ai-edge/LiteRT-LM)
server from one command — a tiny supervisor and OpenAI-compatible client for
on-device LLMs like [Gemma 4](https://huggingface.co/litert-community).

```bash
litert-cli model import --from-huggingface-repo litert-community/gemma-4-E2B-it-litert-lm gemma-4-E2B-it.litertlm gemma4-e2b
litert-cli start --wait                 # spawn the server in the background
litert-cli status                       # running? which models?
litert-cli chat "Summarize this"        # talk to it (or: litert-cli chat for REPL)
litert-cli stop                         # terminate it
```

## Platforms

macOS (Apple Silicon / Intel), Linux (x86_64), and Windows (x86_64). The
`litert-lm` server itself supports the same three.

## Requirements

- [litert-lm](https://pypi.org/project/litert-lm/) (`pip install litert-lm`),
  or this repo's mise setup below
- [mise](https://mise.jdx.dev) for development

## Setup with mise

`mise` installs the toolchain and the Python venv with the `litert-lm` CLI on
all three platforms:

```bash
mise trust        # trust this repo's mise.toml (once)
mise install      # rust + python + cargo-llvm-cov
mise run setup    # .venv with litert-lm
```

Inside the repo, `LITERT_LM_BIN` is set to the venv's `litert-lm`
automatically, so `litert-cli start` finds the right binary.

### Accelerator backends

Optional backend packages (see the
[LiteRT accelerator guides](https://developers.google.com/edge/litert/next/nvidia)):

```bash
mise run setup-apple    # Apple Neural Engine (CoreAI), macOS
mise run setup-nvidia   # NVIDIA TensorRT RTX, Linux/Windows
mise run setup-intel    # Intel OpenVINO (NPU), Intel Core Ultra
```

Pick a backend per request with `--backend` (appended to the model the way
LiteRT-LM expects, e.g. `gemma4-e2b,npu`).

## Install the CLI

```bash
cargo install --path crates/cli   # from a checkout
# or download a release binary from the Releases page
```

## Repository layout

Cargo workspace:

- `crates/core` — `litert-core`: UI-agnostic domain logic, config, logs, the
  OpenAI-compatible client, and the process supervisor. No CLI/GUI deps.
- `crates/cli` — `litert-cli`: the clap command-line tool, a thin shell over
  the core.
- `crates/studio` — `litert-studio`: the Tauri desktop app (lands in M2).

Both binaries share one core; the CLI and the studio drive the same server
and the same `~/.litert-cli` state.

## Usage

```bash
litert-cli start [--binary PATH] [--config FILE] [--host HOST] [--port PORT] [--wait]
litert-cli stop
litert-cli status [--host HOST] [--port PORT]
litert-cli serve [--binary PATH] [--config FILE] [--host HOST] [--port PORT]
litert-cli chat [PROMPT] [--model M] [--system TEXT] [--max-tokens N] [--backend B] [--stream]
litert-cli embed [TEXT] [--model M] [--backend B]
litert-cli logs [-f]
litert-cli model list|import|delete|rename ...
litert-cli completions bash|zsh|fish|powershell|elvish
```

- The server binary is discovered as `--binary` → `$LITERT_LM_BIN` → `litert-lm`
  on `PATH`. Defaults bind `127.0.0.1:9379`.
- `start --wait` polls until the server answers; `serve` runs it in the
  foreground (no pid file).
- `chat` needs a model: `--model` → `$LITERT_LM_MODEL` → `config.toml` → the
  single registered model. No prompt and a terminal: interactive REPL
  (`/exit` to leave). `--stream` prints tokens as they arrive.
- `model` manages the local registry (`litert-cli model import --help` shows
  the Hugging Face flags) and passes through to `litert-lm`.
- Defaults live in `~/.litert-cli/config.toml`
  (`host`, `port`, `model`, `system`, `backend`, `max_tokens`).
- State lives in `~/.litert-cli/` (`server.pid`, `server.log`; override the
  directory with `$LITERT_CLI_STATE_DIR`). `stop` only kills a process whose
  executable still looks like litert, so a stale pid file can't take down an
  innocent process.

## Development

```bash
mise run setup      # deps
mise run fmt        # cargo fmt
mise run clippy     # cargo clippy -D warnings
mise run test       # cargo test
mise run coverage   # cargo llvm-cov gate
```

CI runs fmt/clippy/test/coverage on macOS, Ubuntu, and Windows; tagging `v*`
publishes release binaries (macOS arm64/x86_64, Linux x86_64, Windows
x86_64) to GitHub Releases.

Coverage is gated at **100% of functions and ≥99% of lines**
(`crates/core/src/test_io.rs` — failing IO doubles for tests — is excluded). Every error
path, including the platform process-management failures, is exercised; the
few sub-100% lines are llvm-cov partial-region artifacts on lines that do
execute.

## License

MIT
