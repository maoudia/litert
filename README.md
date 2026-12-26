# LMKit: on-device LLMs with LiteRT-LM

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

Run open models such as [Gemma 4](https://huggingface.co/litert-community) on
your own computer, on its GPU, NPU or CPU, with the
[LiteRT-LM](https://github.com/google-ai-edge/LiteRT-LM) server. `lmkit` is the
command line; **LMKit Studio** is the native desktop app, with chat, tools,
helpers, a terminal and model downloads. Both drive the same server.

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
  thinking levels and voice, tools, helpers for big tasks, web search, MCP
  servers, skills, local and SSH terminals, projects, model downloads, harness
  integrations and logs.
- **One shared core** — `lmkit-core` holds the process supervisor, OpenAI
  client, config and logs, with no CLI or GUI dependencies. The CLI and the
  studio share it and one `~/.lmkit` state.

## Platforms

macOS (Apple Silicon), Linux (x86_64), and Windows (x86_64). The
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

`litert-lm` counts a model's reasoning but does not send it. The setup tasks
run `scripts/show_reasoning.py` so that LMKit Studio can show it; after
upgrading `litert-lm` another way, run that script with the venv's Python and
restart the server.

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

With [Homebrew](https://brew.sh) (macOS on Apple Silicon, Linux x86_64):

```bash
brew trust maoudia/tap                         # once, for a third-party tap
brew install maoudia/tap/lmkit
brew install --cask maoudia/tap/lmkit-studio   # desktop app, macOS only
```

The app is not notarized: if macOS blocks it on first launch, allow it in
System Settings > Privacy & Security.

Or without Homebrew:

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
flowchart TB
    subgraph front["You"]
        CLI["lmkit<br/>command line"]
        STUDIO["LMKit Studio<br/>native desktop app"]
    end
    CORE["lmkit-core<br/>supervisor · OpenAI client · config · logs"]
    subgraph tools["Studio tools, run only when allowed"]
        SHELL["Files, shell<br/>local and SSH terminals"]
        EXT["Web search · MCP servers · skills"]
        HELPER["Helpers<br/>own context window"]
    end
    subgraph device["On your machine"]
        SERVER["litert-lm server<br/>127.0.0.1:9379"]
        HW["GPU · NPU · CPU"]
        STATE[("~/.lmkit<br/>config · logs · pid")]
    end
    HF["Hugging Face<br/>litert-community"]

    CLI --> CORE
    STUDIO --> CORE
    STUDIO --> SHELL
    STUDIO --> EXT
    STUDIO --> HELPER
    HELPER -->|same model| SERVER
    CORE -->|OpenAI-compatible HTTP| SERVER
    CORE <--> STATE
    SERVER --> HW
    HF -->|model downloads| SERVER

    classDef you fill:#2563eb,stroke:#1e40af,color:#fff
    classDef core fill:#7c3aed,stroke:#5b21b6,color:#fff
    classDef tool fill:#ea580c,stroke:#9a3412,color:#fff
    classDef local fill:#059669,stroke:#065f46,color:#fff
    classDef cloud fill:#facc15,stroke:#a16207,color:#111
    class CLI,STUDIO you
    class CORE core
    class SHELL,EXT,HELPER tool
    class SERVER,HW,STATE local
    class HF cloud
```

The CLI and the studio manage the server and its state through `lmkit-core`,
so both always see the same server. The crates are listed in
[Repository layout](#repository-layout).

## LMKit Studio (desktop app)

The native GPUI app in `crates/studio` (no webview, no Node runtime). It
keeps the command layer over `lmkit-core` and renders:

| | |
| --- | --- |
| ![Status page](docs/screenshots/status.png) | ![Chat](docs/screenshots/chat.png) |
| ![Models](docs/screenshots/models.png) | ![Downloads](docs/screenshots/downloads.png) |
| ![Server page](docs/screenshots/server.png) | ![Logs](docs/screenshots/logs.png) |

- **Status** — server state and Restart/Stop, token counts, time to first token
  and generation speed (per session or all time), requests by hour, memory,
  GPU load, whether the Neural Engine is active, and uptime.
- **Server** — listen on this computer, the local network or any address you
  type, port, which name the URLs carry (`127.0.0.1`, `localhost`, host name
  or LAN IP), endpoint URLs with Copy, start-on-launch, and per-model
  parameters (sampling, context window, thinking budget, CPU threads,
  speculative decoding, KV cache) written to litert-lm's `config.json`. The
  ones marked ↻ take effect after a restart. An empty field shows what the
  model or the server does with it.
- **Logs** — one row per event with full date and time (`≈` when the line
  carries none and it is estimated), newest or oldest first, levels TRACE to
  ERROR with counts, a 1 h / 24 h range, search with words, `-exclude`, status
  codes and dates, and Copy.
  Levels are colour coded, and **Delete logs** (two clicks) empties the
  server log, which also resets the activity heatmap drawn from it.
- **Chat** — markdown replies, copyable code, rendered Mermaid diagrams, HTML
  opened in the browser, attachments (images, audio, text files; button or
  drag and drop), voice input with a choice of audio model, a thinking level,
  model picker, GPU/NPU/CPU switch that reloads the model, regenerate, saved
  sessions, presets and Markdown export. Each reply shows the accelerator,
  prefill and decode speed, and time to first token, opens a token count
  (cached and new input, output, thinking, context used) and can be read aloud
  with the system's voice (`say` on macOS, `spd-say` on Linux), or with your own:
  put a program and its arguments on one line in `voice-command` in the state
  folder and it reads the text on standard input. A thinking level menu
  (Off, Budget, Full) sits on the chat bar, and a model's reasoning unfolds
  under "Thought for N tokens". Tool calls take
  one line each; a click shows the arguments and result, or the pages a search
  found, in the side panel. **Search**, **Tools** (files and shell), **MCP**
  and **Skills** are on the chat bar; attachments and presets are behind **+**.
  **Helpers** (in Tools) lets the model hand a big task to a helper that works
  in a window of its own, on the same model, and returns a short answer; a
  helper's calls follow the same approval rules: what the chat would ask
  about, the helper's card asks (Allow once or Deny). While it works, its
  card lists its steps and has a **Stop** button.
  The context meter (used / maximum) sits at the top, and marks beside the
  transcript preview each question and jump to it. A reply can be branched into
  a new chat. Voice needs `ffmpeg` and a
  model that takes audio (Gemma 4 does). The text shows only if the server sends
  it; otherwise you see the token count. The first run on NPU is slower while the model
  is prepared, and the app says so while you wait.
- **Slash skills** — type `/` and a skill's name (`/grill-me`, or `/grill me`)
  to call it; a list narrows as you type and **Tab** completes. Its
  instructions, and those of the skills it names, go with every request of
  that chat until you call another. It need not be switched on in Skills.
- **Side panel** — how full the context window is and what fills it (the total
  is the server's count, the split an estimate), a live monitor, the model's
  parameters and the terminal.
- **Tools** — web search (DuckDuckGo, or your own SearXNG), files and shell
  commands, skills (`SKILL.md` folders under `.lmkit`, `.claude`, `.agents`,
  `.codex` or opencode, in your home or the project), and MCP servers. **Settings → MCP servers** adds a
  well-known one in a click, takes your own URL or command, and copies those of
  Claude, opencode, Copilot, VS Code or Cursor only when you press Import. They
  are kept in `~/.lmkit/mcp.json` and start off.
- **Terminal** — your shell, or `ssh` to a host, on a real pseudo-terminal:
  type into it, answer password prompts, run `vim` or `top`, select and copy,
  paste, scroll back. Several stay open side by side, typed hosts are
  remembered (`user@host` or `user@host:port`), those of `~/.ssh/config` are
  listed, and a dropped connection reconnects in one click. The app never sees
  or stores a password: `ssh` itself asks for it.
  - **Track commands** — once pressed, the shell reports each command, its
    output, its exit status and the folder (zsh, or bash 4.4 and newer, local
    or remote). It lasts as long as the shell and writes nothing to the host.
    Your own shell here does it from the start.
  - **Blocks** — the **Commands** tab has a card per command: copy, add to the
    message, put back at the prompt, **Show all**. A failed one has
    **Explain**, also under the screen, which sends the model that command and
    its output alone.
  - **Files** — browse the machine the terminal was opened on, read a file into
    the message, download, or upload without overwriting. On a host this uses
    the connection you already opened, so nothing is asked twice (not on
    Windows, whose `ssh` cannot share one).
  - **The model** knows which host and folder it is on and can propose a
    command; once allowed it is typed into the same terminal, where you watch
    it and can stop it with Ctrl-C. It is never typed into a password prompt.
- **Projects** — a folder the chat works in: its `AGENTS.md` or `CLAUDE.md`
  goes with the request, its chats are listed together, and projects known to
  Claude Code, opencode and Codex can be picked.

### What the model may run

A model can be wrong, or be told what to do by a page it read, so what it asks
to run waits for **Allow** unless you say otherwise. Four levels: **Ask** (the
default), **Reads** (ordinary files of the working folder and tools an MCP
server marks read-only are read without asking; hidden files and anything
outside the folder still ask), **Auto** (everything runs but terminal commands,
which still ask) and **Full auto**. **Full auto is dangerous**: nothing asks,
commands on your server included, and a page or a command's output can trick the
model into deleting or sending data. A red line above the message box says it is
on. Both Auto levels go back to Ask when the app restarts. Turning Search on or
enabling a skill lets those run at any level. Three skills for work on a Linux
server come with the app, **disk-full**, **service-down** and **read-logs**: turn
them on in the Skills menu. One of yours with the same name replaces it.
Each request offers **Deny**, **Allow once** and **Always allow**. The last
lasts until the app restarts or you pick a level again, and covers the same
command for `run_command`, the same file for `write_file`, and the whole tool
otherwise. A reply stops after 10 rounds of tool calls.

With DuckDuckGo, the search panel also gets each site's icon from DuckDuckGo's
icon service, which tells it which results you opened the panel on. With a
SearXNG server set, no icons are fetched.

- **Models** — Load on Auto, GPU, NPU or CPU; Eject restarts the server (it
  has no unload call). Rename, delete and import.
- **Downloads** — `litert-community` models from Hugging Face, small ones
  (≤ 1 GB) by default, filterable by NPU or GPU vendor, with download
  progress. Tags say whether a file runs on this computer or which device
  it was made for, and which models do not chat; one already installed is not
  offered again. Paste any Hugging Face `owner/name` in the search box and
  press Enter to get a model published outside `litert-community`.
- **Integrations** — copyable setup for OpenCode, Codex, Aider, goose, Cline,
  Zed, Open WebUI, LangChain, the OpenAI SDKs and curl.
  Claude Code is not supported: `litert-lm` serves no Anthropic API.
- **Settings** — MCP servers; **Storage**, which shows what models, compiled
  caches, downloads, recordings, logs and statistics take on disk, clears the
  ones that can be rebuilt or thrown away, and chooses the model folder
  (`models_dir` in `config.toml`; nothing is moved); and a `config.toml` editor whose Save stays disabled until a load
  succeeds, so a broken file is never overwritten. System, Light and Dark
  themes switch from the sidebar.

On macOS the app also puts a bolt in the menu bar (faint while the server is
stopped). A click opens a panel: pick and load a model, Start, Stop or Restart
the server, copy its address, and see memory use, token speeds and CPU and GPU
load. **Quit** leaves the server running; **Stop & quit** takes it down too. A
right click keeps a plain menu with the same actions.

Token statistics cover chats made in the app, which records them in
`~/.lmkit/stats.jsonl`; the server keeps none. Request counts come from
`server.log` and cover every client. Memory, CPU, GPU and power readings are macOS only; power is the whole computer.

The window opens filling the screen; on macOS a double click on its title bar\nfills it again.\n\nKeyboard shortcuts: `Cmd/Ctrl+1…5` switch to Status, Chat, Models, Settings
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

After each release, the `homebrew` job in `release.yml` writes the new version to
[maoudia/homebrew-tap](https://github.com/maoudia/homebrew-tap) with
`scripts/homebrew.sh`.

Releases are automatic: [release-please](https://github.com/googleapis/release-please)
reads the Conventional Commits on `main` and opens a release PR; merging it
tags the version, and the release workflow attaches the builds to the GitHub
Release:

| Platform | CLI | LMKit Studio |
|---|---|---|
| macOS (Apple Silicon) | `lmkit-<target>` | `lmkit-studio-<target>.tar.gz` (contains `LMKit Studio.app`) |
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

CI runs fmt/clippy/test/coverage on macOS, Ubuntu, and Windows; a release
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
  --ignore-filename-regex 'ui/(testing|tray)\.rs|crates/(core|cli)/' --show-missing-lines
```

`crates/core/src/test_io.rs` (failing IO doubles) and
`crates/studio/src/ui/testing.rs` (the UI test harness) are excluded as test
scaffolding, and `ui/tray.rs` because it only wires the native menu bar item,
which a headless test cannot create. The Studio gate runs on macOS. Its views are tested headlessly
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
cargo mutants -p lmkit-cli -p lmkit-studio -- -- --skip the_app_opens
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
  — unit and mutation results in one place. Mutation analysis is
  `cargo-mutants` on the whole project. `lmkit-core` runs on Ubuntu and
  Windows (so each platform's `#[cfg]` code is compiled somewhere) and the
  merged score is ratcheted against `.quality/mutation-floor.json` (**1.0**);
  the history is in
  [.quality/MUTATION-RESIDUALS.md](.quality/MUTATION-RESIDUALS.md). The CLI
  and the Studio, UI included, run on macOS in the
  [Mutation workflow](.github/workflows/mutation.yml), where any surviving
  mutant fails the job; it keeps to three runners so CI and releases still get
  one, and a newer push cancels it. A failure does not block releases.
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
