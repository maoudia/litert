# lmkit

[![CI](https://github.com/maoudia/litertlm-tools/actions/workflows/ci.yml/badge.svg)](https://github.com/maoudia/litertlm-tools/actions/workflows/ci.yml)
[![Release](https://github.com/maoudia/litertlm-tools/actions/workflows/release.yml/badge.svg)](https://github.com/maoudia/litertlm-tools/actions/workflows/release.yml)

Start, stop, monitor and chat with the [LiteRT-LM](https://github.com/google-ai-edge/LiteRT-LM)
server from one command — a tiny supervisor and OpenAI-compatible client for
on-device LLMs like [Gemma 4](https://huggingface.co/litert-community).

```bash
lmkit model import --from-huggingface-repo litert-community/gemma-4-E2B-it-litert-lm gemma-4-E2B-it.litertlm gemma4-e2b
lmkit start --wait                 # spawn the server in the background
lmkit status                       # running? which models?
lmkit chat "Summarize this"        # talk to it (or: lmkit chat for REPL)
lmkit stop                         # terminate it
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
mise install      # rust + python + node + cargo-llvm-cov
mise run setup    # .venv with litert-lm
```

Inside the repo, `LITERT_LM_BIN` is set to the venv's `litert-lm`
automatically, so `lmkit start` finds the right binary.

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

- `crates/core` — `lmkit-core`: UI-agnostic domain logic, config, logs, the
  OpenAI-compatible client, and the process supervisor. No CLI/GUI deps.
- `crates/cli` — `lmkit`: the clap command-line tool, a thin shell over
  the core.
- `crates/studio` — `lmkit-studio`: the Tauri desktop app (M2: Server view,
  M3: Chat view, M4: Models + Settings views).

Both binaries share one core; the CLI and the studio drive the same server
and the same `~/.lmkit` state.

## LMKit Studio (desktop app)

The Tauri desktop app in `crates/studio`. M2 ships the **Server view**:
a status card (running state, pid, `host:port`, effective binary and its
source), Start/Stop buttons, and the server log tail with a refresh button.
M3 adds the **Chat view** with streaming replies. M4 adds the **Models
view** — registry ops (list, import, rename, delete) that pass through to
`litert-lm` and show its raw output — and the **Settings view**, a
`config.toml` editor whose Save stays disabled until a load succeeds, so
a broken file is never overwritten. Chat gains a model picker and a Stop
button: cancelling aborts the stream at the next token boundary and keeps
the partial text (the turn ends normally). Imports have no cancel — a
running import runs to completion.

Dev run (Node.js comes from `mise install`; `mise run setup` first for the
`litert-lm` venv):

```bash
cd crates/studio && npm ci          # once
mise run studio                     # from the repo root; opens the app
```

The Rust side embeds the built frontend (`generate_context!` reads
`crates/studio/web/dist`), so build it once with `mise run studio-frontend`
(`npm ci && npm run build`). `mise run test`, `mise run clippy` and
`mise run coverage` build it first automatically — on a fresh clone,
`cargo test` works with no manual step.

Frontend tests run with vitest (`cd crates/studio && npm test`) and the
Svelte/TypeScript layer is type-checked with `npm run check`
(svelte-check); the Rust command layer with `cargo test -p lmkit-studio`.
CI builds and tests the app — vitest plus svelte-check — on macOS, Ubuntu
and Windows. GUI behavior and real bundle builds are owner-verified: first
run, walk [docs/SMOKE.md](docs/SMOKE.md).

## Packaging & releases

The release workflow is tag-triggered: pushing a `v*` tag (the owner tags,
e.g. `v0.2.0`) builds everything and attaches it to the GitHub Release:

| Platform | CLI | LMKit Studio |
|---|---|---|
| macOS (arm64 + x86_64) | `lmkit-<target>` | `lmkit-studio-<target>.dmg` |
| Linux x86_64 | `lmkit-x86_64-unknown-linux-gnu` | `.deb` + `.AppImage` + `lmkit-studio-x86_64.flatpak` |
| Windows x86_64 | `lmkit-x86_64-pc-windows-msvc.exe` | `.msi` + `-setup.exe` (NSIS) |

The bundles are **unsigned**:

- **macOS / Gatekeeper:** right-click **LMKit Studio.app** → **Open**, or
  `xattr -d com.apple.quarantine "/Applications/LMKit Studio.app"`.
- **Windows / SmartScreen:** **More info** → **Run anyway**.

Install:

- macOS: open the `.dmg` and drag the app to Applications.
- Linux: install the `.deb` with your package manager, or run the
  `.AppImage` (`chmod +x` first), or
  `flatpak install --user ./lmkit-studio-x86_64.flatpak` (pulls the GNOME 51
  runtime from Flathub). The flatpak sandbox does not carry the `litert-lm`
  server itself: start it on the host (`lmkit start`) and the app connects
  to it at the default `127.0.0.1:9379`.
- Windows: run the `.msi` or the `-setup.exe`.

Flatpak local build (same bundle the release job produces):

```bash
cd crates/studio && npm ci && npm run build && cd ../..   # frontend is embedded
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak-builder --user --repo=repo build flatpak/com.github.maoudia.lmkit.studio.yml
flatpak build-bundle repo lmkit-studio-x86_64.flatpak com.github.maoudia.lmkit.studio \
  --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo
```

## Usage

```bash
lmkit start [--binary PATH] [--config FILE] [--host HOST] [--port PORT] [--wait]
lmkit stop
lmkit status [--host HOST] [--port PORT]
lmkit serve [--binary PATH] [--config FILE] [--host HOST] [--port PORT]
lmkit chat [PROMPT] [--model M] [--system TEXT] [--max-tokens N] [--backend B] [--stream]
lmkit embed [TEXT] [--model M] [--backend B]
lmkit logs [-f]
lmkit model list|import|delete|rename ...
lmkit completions bash|zsh|fish|powershell|elvish
```

- The server binary is discovered as `--binary` → `$LITERT_LM_BIN` → `litert-lm`
  on `PATH`. Defaults bind `127.0.0.1:9379`.
- `start --wait` polls until the server answers; `serve` runs it in the
  foreground (no pid file).
- `chat` needs a model: `--model` → `$LITERT_LM_MODEL` → `config.toml` → the
  single registered model. No prompt and a terminal: interactive REPL
  (`/exit` to leave). `--stream` prints tokens as they arrive.
- `model` manages the local registry (`lmkit model import --help` shows
  the Hugging Face flags) and passes through to `litert-lm`.
- Defaults live in `~/.lmkit/config.toml`
  (`host`, `port`, `model`, `system`, `backend`, `max_tokens`).
- State lives in `~/.lmkit/` (`server.pid`, `server.log`; override the
  directory with `$LMKIT_STATE_DIR`). `stop` only kills a process whose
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
publishes the CLI binaries, the LMKit Studio bundles and a Flatpak bundle to
GitHub Releases — see [Packaging & releases](#packaging--releases).

Coverage is gated at **100% of functions and ≥99% of lines**
(`crates/core/src/test_io.rs` — failing IO doubles for tests — is excluded). Every error
path, including the platform process-management failures, is exercised; the
few sub-100% lines are llvm-cov partial-region artifacts on lines that do
execute.

## License

MIT
