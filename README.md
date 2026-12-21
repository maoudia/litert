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
- **Desktop app** — LMKit Studio (Tauri): server, chat, models and settings
  views over the same core.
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

## Architecture

```mermaid
flowchart LR
    CLI["lmkit (CLI)"] --> CORE["lmkit-core<br/>supervisor · openai · config · domain · logs"]
    STUDIO["LMKit Studio<br/>(Tauri desktop shell)"] --> CORE
    CORE -->|"OpenAI-compatible HTTP"| SERVER["litert-lm server"]
    CORE -->|"reads / writes"| STATE[("~/.lmkit<br/>server.pid · server.log · config.toml")]
```

Both frontends are thin shells over `lmkit-core`: they never touch the
server or the state files directly. The core owns the process supervisor,
talks to the server over OpenAI-compatible HTTP, and keeps the shared
`~/.lmkit` state — so the CLI and the studio always see the same server.
The crate-by-crate breakdown is in [Repository layout](#repository-layout).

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

<p align="center">
  <img src="docs/screenshots/server.png" alt="Server view: status card, Start/Stop buttons, server log tail" width="48%">
  <img src="docs/screenshots/chat.png" alt="Chat view: streaming reply, model picker, Stop button" width="48%">
  <img src="docs/screenshots/models.png" alt="Models view: registry list, import, rename, delete" width="48%">
  <img src="docs/screenshots/settings.png" alt="Settings view: config.toml editor with the Save guard" width="48%">
</p>
<p align="center"><i>Server · Chat · Models · Settings</i></p>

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

Every release asset ships with a **cosign keyless signature** (`.sig` + `.pem`
beside it — the certificate identifies this repo's release workflow, so there
is no key to manage or rotate) and an **SLSA build-provenance attestation**
binding each asset to the workflow run and commit that built it. Verify
either, for any downloaded asset:

```bash
# cosign signature (install cosign: https://github.com/sigstore/cosign)
cosign verify-blob \
  --signature lmkit-x86_64-unknown-linux-gnu.sig \
  --certificate lmkit-x86_64-unknown-linux-gnu.pem \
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

Coverage is gated at **100% of functions and 0 uncovered lines** for
`lmkit-core` + `lmkit-cli` — the region-union metric: a line covered in any
instantiation counts. Every error path, including the platform
process-management failures, is exercised:

```bash
cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 \
  --fail-uncovered-lines 0 --ignore-filename-regex test_io --show-missing-lines
```

`crates/core/src/test_io.rs` — failing IO doubles for tests — is excluded as
test scaffolding; `lmkit-studio` is out of the coverage gate by spec ruling
(its tests run in the studio job).

### Quality tooling, locally

The quality estate runs in CI (see [Quality](#quality)); the pieces you can
run from a checkout:

```bash
node --test "scripts/quality/*.test.mjs"   # report-converter self-tests
mise run coverage                          # the coverage gate (core+cli)
cargo +nightly fuzz run sse_delta          # nightly fuzz targets, from the
cargo +nightly fuzz run config_toml        # repo root (cargo-fuzz resolves
                                           # ./fuzz from the cwd)
cargo mutants --dir crates/core/src --timeout 60 -o mutation-out
                                           # mutation smoke (needs
                                           # cargo-mutants; CI uses -j 4)
cd crates/studio && npm run e2e            # Playwright e2e: the built
                                           # frontend in real Chromium
                                           # against the mock Tauri bridge
node crates/studio/e2e/capture.mjs         # re-capture the Studio
                                           # screenshots above (needs web/
                                           # dist built: npm run build)
```

To render an Allure report locally: download the
[Allure commandline zip](https://repo1.maven.org/maven2/io/qameta/allure/allure-commandline/2.46.2/allure-commandline-2.46.2.zip)
(it needs Java) and run `allure-<version>/bin/allure generate <results-dir> -o site`.
CI pins the version in [.github/workflows/reports.yml](.github/workflows/reports.yml).

## Quality

Quality runs in three layers — a push gate, post-gate reports, and a nightly
fuzz — in the spirit of a RetroBoard-style estate:

- **Push gate (CI)** — fmt / clippy / test on macOS, Ubuntu and Windows, the
  coverage gate (**100% of functions, 0 uncovered lines** for core+cli), the
  studio job (build + vitest + svelte-check) on all three OSes, and the
  Playwright **e2e job**: 20 tests driving the built frontend in real
  Chromium against the mock Tauri boundary (app logic real; only the bridge
  mocked).
- **Post-gate reports** — after every CI run on main, the
  [Reports workflow](.github/workflows/reports.yml) re-runs the test suite
  and a mutation analysis against that exact commit and publishes an
  [Allure report](https://maoudia.github.io/litertlm-tools/) to GitHub Pages
  — unit, mutation and, via a cross-run artifact download, the e2e suite
  results in one place. Mutation analysis is `cargo-mutants` on `lmkit-core`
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

Plus: dependabot (cargo / npm / github-actions), and the report converters
themselves are unit-tested with `node:test`. The converters live in
[scripts/quality/](scripts/quality/):

```bash
node --test "scripts/quality/*.test.mjs"   # converter self-tests
```

## License

MIT
