# litert-cli

Start, stop, monitor and chat with the [LiteRT-LM](https://github.com/google-ai-edge/LiteRT-LM)
server from one command — a tiny supervisor and OpenAI-compatible client for
on-device LLMs.

```bash
litert-cli start --config npu_config.json   # spawn the server in the background
litert-cli status                           # running? which models?
litert-cli chat --model model.litertlm "Hi" # talk to it
litert-cli stop                             # terminate it
```

## Requirements

- macOS or Linux (the server is spawned with `nohup`; Windows is not supported)
- [litert-lm](https://pypi.org/project/litert-lm/) installed (`pip install litert-lm`),
  or this repo's mise setup below

## Setup with mise

[mise](https://mise.jdx.dev) installs the toolchain and the Python venv with the
`litert-lm` CLI:

```bash
mise trust        # trust this repo's mise.toml (once)
mise run setup    # rust + python + .venv with litert-lm
```

Inside the repo, `LITERT_LM_BIN` is set to `.venv/bin/litert-lm` automatically,
so `litert-cli start` finds the right binary. For the Apple NPU (CoreAI)
backend on macOS, also run `mise run setup-npu` and pass a backend config, e.g.
`{"default": {"backend": "npu"}}` via `--config`.

## Install the CLI

```bash
cargo install --path .          # from a checkout
# or download a release binary from the Releases page
```

## Usage

```bash
litert-cli start [--binary PATH] [--config FILE] [--host HOST] [--port PORT]
litert-cli stop
litert-cli status [--host HOST] [--port PORT]
litert-cli chat [PROMPT] [--model MODEL] [--system TEXT] [--max-tokens N]
```

- The server binary is discovered as `--binary` → `$LITERT_LM_BIN` → `litert-lm`
  on `PATH`. Defaults bind `127.0.0.1:9379`.
- `chat` needs a model: `--model /path/to/model.litertlm` or `$LITERT_LM_MODEL`.
  The prompt can also come from stdin: `echo "Hi" | litert-cli chat --model m.litertlm`.
- State lives in `~/.litert-cli/` (`server.pid`, `server.log`). `stop` only kills
  a process that still looks like litert-lm, so a stale pid file can't take
  down an innocent process.

## Development

```bash
mise run setup      # deps
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs fmt/clippy/test on macOS and Ubuntu; tagging `v*` publishes release
binaries (macOS arm64/x86_64, Linux x86_64) to GitHub Releases.

## License

MIT
