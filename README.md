# lmkit

<p align="center">
  <b>Pipelines</b><br>
  <a href="https://github.com/maoudia/litertlm-tools/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/maoudia/litertlm-tools/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/maoudia/litertlm-tools/actions/workflows/reports.yml"><img alt="Reports" src="https://github.com/maoudia/litertlm-tools/actions/workflows/reports.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/maoudia/litertlm-tools/actions/workflows/security.yml"><img alt="Security" src="https://github.com/maoudia/litertlm-tools/actions/workflows/security.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/maoudia/litertlm-tools/actions/workflows/release.yml"><img alt="Release" src="https://github.com/maoudia/litertlm-tools/actions/workflows/release.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/maoudia/litertlm-tools/actions/workflows/fuzz.yml"><img alt="Fuzz (nightly)" src="https://github.com/maoudia/litertlm-tools/actions/workflows/fuzz.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/maoudia/litertlm-tools/actions/workflows/scorecard.yml"><img alt="Scorecard workflow" src="https://github.com/maoudia/litertlm-tools/actions/workflows/scorecard.yml/badge.svg?branch=main"></a>
  <a href="https://scorecard.dev/viewer/?uri=github.com/maoudia/litertlm-tools"><img alt="OpenSSF Scorecard" src="https://api.scorecard.dev/projects/github.com/maoudia/litertlm-tools/badge"></a>
</p>

<p align="center">
  <b>Quality — last green run on main</b><br>
  <a href="https://maoudia.github.io/litertlm-tools/"><img alt="tests" src="https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fmaoudia.github.io%2Flitertlm-tools%2Fwidgets%2Fsummary.json&query=%24.statistic.passed&suffix=%20passed&label=tests&color=2ea44f&labelColor=1d1d1f&style=flat-square&logo=qameta&logoColor=white"></a>
  <a href="https://maoudia.github.io/litertlm-tools/"><img alt="Allure report" src="https://img.shields.io/badge/Allure-test%20report-8A4FFF?labelColor=1d1d1f&style=flat-square&logo=qameta&logoColor=white"></a>
  <a href="https://github.com/maoudia/litertlm-tools/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/maoudia/litertlm-tools?display_name=tag&labelColor=1d1d1f&style=flat-square&logo=github"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-blue?labelColor=1d1d1f&style=flat-square"></a>
</p>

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

## Features

- **On-device LLM supervision** — start, stop, status and log tail for the
  `litert-lm` server: `start --wait`, background runs, pid/log state under
  `~/.lmkit`, and a `stop` that refuses to kill a stale pid that no longer
  looks like litert.
- **OpenAI-compatible chat** — one-shot or REPL, streaming tokens, model and
  backend pickers, and cancellation that keeps the partial turn.
- **Model registry management** — import from Hugging Face, list, rename,
  delete; all passed through to `litert-lm` with its raw output.
- **Desktop app** — LMKit Studio (GPUI, native): serving statistics, chat with
  a model picker, model library and downloads, harness integrations and logs,
  over the same core.
- **Hexagonal core** — `lmkit-core` holds the domain logic (process
  supervisor, OpenAI client, config, logs) with no CLI/GUI dependencies; the
  CLI and the studio are thin shells driving one protocol and one
  `~/.lmkit` state.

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
mise install      # rust + python + node + cargo-llvm-cov (node: report converters)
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
- `crates/studio` — `lmkit-studio`: the native GPUI desktop app.

Both binaries share one core; the CLI and the studio drive the same server
and the same `~/.lmkit` state.

## Architecture

```mermaid
flowchart LR
    CLI["lmkit (CLI)"] --> CORE["lmkit-core<br/>supervisor · openai · config · domain · logs"]
    STUDIO["LMKit Studio<br/>(GPUI desktop shell)"] --> CORE
    CORE -->|"OpenAI-compatible HTTP"| SERVER["litert-lm server"]
    CORE -->|"reads / writes"| STATE[("~/.lmkit<br/>server.pid · server.log · config.toml")]
```

Both frontends are thin shells over `lmkit-core`: they never touch the
server or the state files directly. The core owns the process supervisor,
talks to the server over OpenAI-compatible HTTP, and keeps the shared
`~/.lmkit` state — so the CLI and the studio always see the same server.
The crate-by-crate breakdown is in [Repository layout](#repository-layout).

## LMKit Studio (desktop app)

The native GPUI app in `crates/studio` (no webview, no Node runtime). It
keeps the command layer over `lmkit-core` and renders:

| | |
| --- | --- |
| ![Status page](docs/screenshots/status.png) | ![Chat](docs/screenshots/chat.png) |
| ![Models](docs/screenshots/models.png) | ![Downloads](docs/screenshots/downloads.png) |
| ![Server page](docs/screenshots/server.png) | |

- **Status** — server state and Restart/Stop, token counts, time to first token
  and generation speed (per session or all time), requests by hour, memory,
  GPU load and uptime.
- **Server** — listen on this computer, the local network or any address you
  type, port, which name the URLs carry (`127.0.0.1`, `localhost`, host name
  or LAN IP), endpoint URLs with Copy, and start-on-launch.
- **Logs** — one row per event, filtered by text and by level (TRACE, DEBUG,
  INFO, WARN, ERROR; a level shows itself and everything more severe).
- **Chat** — markdown replies with copyable code blocks, attachments (images,
  audio, text files; button or drag and drop), voice input, a thinking toggle,
  model picker, GPU/NPU/CPU switch that reloads the model, Regenerate, saved
  sessions, presets and Markdown export. Each reply shows the accelerator,
  prefill and decode speed, and time to first token. Voice needs `ffmpeg` and a
  model that takes audio (Gemma 4 does). The server counts thinking tokens but
  does not send the thoughts. The first run on NPU is slower while the model
  is prepared, and the app says so while you wait.
- **Models** — Load on Auto, GPU, NPU or CPU; Eject restarts the server (it
  has no unload call). Rename, delete and import.
- **Downloads** — `litert-community` models from Hugging Face, small ones
  (≤ 1 GB) by default, filterable by NPU or GPU vendor, with download
  progress.
- **Integrations** — copyable setup for OpenCode, Codex, OpenAI SDKs and curl.
  Claude Code is not supported: `litert-lm` serves no Anthropic API.
- **Settings** — a `config.toml` editor whose Save stays disabled until a load
  succeeds, so a broken file is never overwritten. System, Light and Dark
  themes switch from the sidebar.

Token statistics cover chats made in the app, which records them in
`~/.lmkit/stats.jsonl`; the server keeps none. Request counts come from
`server.log` and cover every client. Memory, CPU, GPU and power readings are macOS only; power is the whole computer.

Keyboard shortcuts: `Cmd/Ctrl+1…5` switch to Status, Chat, Models, Settings
and Logs, `Left`/`Right` and `Home`/`End` move across tabs (or the caret inside
a text field), `Cmd/Ctrl+N` starts a new chat, `Cmd/Ctrl+K` focuses the chat
input, `Enter` sends, `Shift+Enter` inserts a newline, and `Esc` cancels the
running turn.

Dev run (`mise run setup` first for the `litert-lm` venv):

```bash
mise run studio                     # cargo run -p lmkit-studio
```

On Linux the GPUI build/runtime needs the graphics development packages:

```bash
sudo apt-get install -y libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libasound2-dev libfontconfig-dev libxcb1-dev libxcb-xkb-dev libx11-xcb-dev xvfb
```

Tests: `cargo test -p lmkit-studio` (headless GPUI tests on Linux run under
`xvfb-run`). CI runs clippy and the tests on macOS, Ubuntu and Windows. GUI
behavior and real bundle builds are owner-verified: first run, walk
[docs/SMOKE.md](docs/SMOKE.md).

## Packaging & releases

The release workflow is tag-triggered: pushing a `v*` tag (the owner tags,
e.g. `v0.2.0`) builds everything and attaches it to the GitHub Release:

| Platform | CLI | LMKit Studio |
|---|---|---|
| macOS (arm64 + x86_64) | `lmkit-<target>` | `lmkit-studio-<target>.tar.gz` (contains `LMKit Studio.app`) |
| Linux x86_64 | `lmkit-x86_64-unknown-linux-gnu` | `lmkit-studio-x86_64-unknown-linux-gnu.tar.gz` + `lmkit-studio-x86_64.flatpak` |
| Windows x86_64 | `lmkit-x86_64-pc-windows-msvc.exe` | `lmkit-studio-x86_64-pc-windows-msvc.zip` |

Every release asset ships with a **cosign keyless signature** (a single
`.bundle` beside it — signature + certificate identifying this repo's release
workflow, so there is no key to manage or rotate) and an **SLSA
build-provenance attestation** binding each asset to the workflow run and
commit that built it. Verify either, for any downloaded asset:

```bash
# cosign signature (cosign v3+: https://github.com/sigstore/cosign)
cosign verify-blob \
  --bundle lmkit-x86_64-unknown-linux-gnu.bundle \
  --certificate-identity-regexp 'https://github\.com/maoudia/litertlm-tools/\.github/workflows/release\.yml@refs/(heads|tags)/' \
  --certificate-oidc-issuer 'https://token.actions.githubusercontent.com' \
  lmkit-x86_64-unknown-linux-gnu

# build provenance (GitHub CLI)
gh attestation verify lmkit-x86_64-unknown-linux-gnu -R maoudia/litertlm-tools
```

The bundles are still **not signed by an OS code-signing authority** (no paid
certificate yet — a v1 decision):

- **macOS / Gatekeeper:** right-click **LMKit Studio.app** → **Open**, or
  `xattr -d com.apple.quarantine "/Applications/LMKit Studio.app"`.
- **Windows / SmartScreen:** **More info** → **Run anyway**.

Install:

- macOS: extract `tar -xzf lmkit-studio-<target>.tar.gz`, drag
  **LMKit Studio.app** to Applications, then right-click → **Open** the
  first time.
- Linux: extract `tar -xzf lmkit-studio-<target>.tar.gz` and run
  `./lmkit-studio` (`chmod +x` first), or
  `flatpak install --user ./lmkit-studio-x86_64.flatpak` (pulls the GNOME 51
  runtime from Flathub). The flatpak sandbox does not carry the `litert-lm`
  server itself: start it on the host (`lmkit start`) and the app connects
  to it at the default `127.0.0.1:9379`.
- Windows: extract the `.zip` and run `lmkit-studio.exe`.

Flatpak local build (same bundle the release job produces):

```bash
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

Coverage is gated at **100% of functions and 0 uncovered lines** for all
three crates, `lmkit-studio` and its UI included — the region-union metric: a line covered in any
instantiation counts. Every error path, including the platform
process-management failures, is exercised:

```bash
cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 \
  --fail-uncovered-lines 0 --ignore-filename-regex test_io --show-missing-lines
cargo llvm-cov -p lmkit-studio --fail-under-functions 100 --fail-uncovered-lines 0 \
  --ignore-filename-regex 'ui/testing\.rs|crates/(core|cli)/' --show-missing-lines
```

`crates/core/src/test_io.rs` (failing IO doubles) and
`crates/studio/src/ui/testing.rs` (the UI test harness) are excluded as test
scaffolding. The Studio gate runs on macOS. Its views are tested headlessly
(clicks, keys and file drops against a fake `litert-lm` and a local stand-in
server), and `tests/launch.rs` opens the real window once. It needs
`ffmpeg`; no test records from the microphone.

### Quality tooling, locally

The quality estate runs in CI (see [Quality](#quality)); the pieces you can
run from a checkout:

```bash
node --test "scripts/quality/*.test.mjs"   # report-converter self-tests
mise run coverage                          # both coverage gates
cargo +nightly fuzz run sse_delta          # nightly fuzz targets, from the
cargo +nightly fuzz run config_toml        # repo root (cargo-fuzz resolves
                                           # ./fuzz from the cwd)
cargo mutants --dir crates/core/src --timeout 60 -o mutation-out
                                           # mutation smoke (needs
                                           # cargo-mutants; CI uses -j 4)
cargo test -p lmkit-studio                 # all Studio unit + integration
                                           # tests (Linux: xvfb-run -a)
```

To render an Allure report locally: download the
[Allure commandline zip](https://repo1.maven.org/maven2/io/qameta/allure/allure-commandline/2.46.2/allure-commandline-2.46.2.zip)
(it needs Java) and run `allure-<version>/bin/allure generate <results-dir> -o site`.
CI pins the version in [.github/workflows/reports.yml](.github/workflows/reports.yml).

## Quality

Quality runs in three layers — a push gate, post-gate reports, and a nightly
fuzz — in the spirit of a RetroBoard-style estate:

- **Push gate (CI)** — fmt / clippy / test on macOS, Ubuntu and Windows, the
  coverage gate (**100% of functions, 0 uncovered lines** for core+cli), and
  the studio job (clippy + `cargo test -p lmkit-studio`, headless under
  `xvfb-run` on Linux) on all three OSes, with the same coverage gate for the
  Studio on macOS.
- **Post-gate reports** — after every CI run on main, the
  [Reports workflow](.github/workflows/reports.yml) re-runs the test suite
  and a mutation analysis against that exact commit and publishes an
  [Allure report](https://maoudia.github.io/litertlm-tools/) to GitHub Pages
  — unit and mutation results in one place. Mutation analysis is `cargo-mutants` on `lmkit-core`
  (v1 scope — the CLI is clap wiring), ratcheted against the floor armed in
  `.quality/mutation-floor.json` (**0.8201** — 114 of 139 scored mutants
  caught): a score regression fails the reports run (visible on main, does
  not block releases). The floor tracks the achievable ceiling — when the
  estate grows with code that is unkillable on the runner it moves via a
  ledger ruling (0.8702 → 0.8201: Ruling 8 in the residuals doc), never
  silently. The 25 missed mutants are structurally unkillable on the ubuntu
  runner — 24 `#[cfg(windows)]` mutants (16 in `imp` + 8 in
  `identity_from_query`) plus one nanosecond-exact equivalent — and are
  recorded with their justifications in
  [.quality/MUTATION-RESIDUALS.md](.quality/MUTATION-RESIDUALS.md); a
  Windows mutation job is the ledgered route to killing the 24 platform
  mutants.
- **Nightly fuzz** — `cargo-fuzz` (nightly toolchain) on the two
  untrusted-input parsers: the SSE delta parser and the config TOML parser
  ([Fuzz workflow](.github/workflows/fuzz.yml)). A crash fails the nightly
  and uploads the crasher and corpus as artifacts.

Plus: dependabot (cargo / github-actions), and the report converters
themselves are unit-tested with `node:test`. The converters live in
[scripts/quality/](scripts/quality/):

```bash
node --test "scripts/quality/*.test.mjs"   # converter self-tests
```

## License

MIT
