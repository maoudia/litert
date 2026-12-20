# litert-studio design

Date: 2026-12-20
Status: approved in chat (owner: "let's go for it using tauri … deliver the
product no mistake"); builder review pending

## Intent

`litert-cli` proved the supervisor + OpenAI-client shape for LiteRT-LM. The
studio puts the same capabilities in a desktop window: chat with on-device
models, manage the model registry, and control the server — without touching
a terminal. The architecture is the point: one UI-agnostic core that both the
CLI and the GUI sit on, in the DDD/hexagonal sense — the domain never imports
clap, ureq, or any GUI crate.

## Goals

- `litert-studio`: a Tauri 2 desktop app (Svelte + TypeScript frontend) with
  four surfaces: Chat (streaming), Models (registry management), Server
  (start/stop/status/logs), Settings (config defaults).
- Cargo workspace `crates/core` (litert-core): domain + ports + adapters,
  zero UI and zero runtime deps beyond std/ureq/tokio-free primitives.
- `litert-cli` restructured onto the same core with **no behavior change**.
- One server, two controllers: CLI and studio share `~/.litert-cli` state
  (pid/log/config); the pid-reuse guard protects both.
- Quality bar: tests per layer (domain unit, adapter integration with the
  existing mock-server harness, e2e), coverage gate preserved through M1,
  CI builds and tests the studio on macOS/Linux/Windows.
- Packaging: dmg/AppImage (macOS), AppImage/deb (Linux), msi/nsis (Windows);
  Flatpak for Linux carrying its own WebKit runtime (mitigates WebKitGTK
  distro variance).

## Non-goals

- No benchmarks UI, no multimodal attachments, no tool-calling UI, no
  multi-conversation history in v1 (all plausible v2; the core ports do not
  preclude them).
- No auto-update mechanism in v1.
- No async rewrite of the core (see Constraints; ports make it a contained
  future change).

## Anti-goals

- Do not change CLI behavior during M1 (the 105 tests + coverage gate are
  the safety net).
- Do not put UI code in core, and do not put domain logic in Tauri commands
  (commands are thin ports).
- Do not fork the supervisor: the studio drives the same pid-file protocol,
  it does not spawn its own server lifecycle implementation.

## Constraints

- **Core stays synchronous** (ureq, std threads). The CLI keeps running
  without a tokio runtime; the studio bridges: each streaming turn runs on a
  worker thread pushing tokens through a channel into Tauri events. Ports
  keep an async adapter swap contained for later.
- **Linux WebKitGTK risk** (2026): system webkit bugs (Fedora Wayland launch
  crash, Ubuntu child-webview bounds, Debian DMA-BUF paint). Mitigations:
  Flatpak runtime, documented `WEBKIT_DISABLE_DMABUF_RENDERER`-style escape
  hatches, distro testing in M5.
- litert-lm server semantics (from the live server, verified 2026-12-20):
  `/v1/models`, `/v1/chat/completions` (requires explicit `"stream": true`),
  `/v1/embeddings`; model field accepts a `,backend` suffix; registry via
  `litert-lm list|import|rename|delete`; server config JSON selects the
  default backend (`{"default": {"backend": "npu"}}`).
- Tauri 2 + Svelte + Vite + TypeScript frontend; Rust 2024 edition; the
  existing workspace tooling (mise, clippy -D warnings, llvm-cov gate) applies
  to all crates.

## Approaches considered

1. **Workspace + hexagonal core (chosen).** `crates/core` holds domain,
   ports (traits), and adapters (OpenAI HTTP, process supervisor, registry);
   `crates/cli` and `crates/studio` are thin shells. The CLI's proven
   api/server/config code moves into core adapters; the studio's Tauri
   commands call the same ports. Trade-off: M1 refactor effort before any
   studio pixels — accepted because the CLI is already validated and the
   guard/registry logic must not be duplicated.
2. Studio-only repo, vendoring copies of the client/supervisor. Rejected:
   two supervisors drift; the pid-file protocol must stay single-sourced.
3. Async core (tokio + reqwest) from the start. Rejected for v1: forces the
   CLI onto a runtime and rewrites validated code; ports keep the option open.
4. egui/Dioxus UI. Rejected by owner after maturity comparison (Tauri has
   the ecosystem and the chat-UI ceiling; Linux webkit risk mitigated above).

## Decisions (owner-approved in chat)

- Name `litert-studio`; Tauri 2; Svelte frontend (owner picked Tauri;
  builder calls: Svelte over React — smaller, faster to build; workspace
  inside the existing repo — keeps git history; shared state dir — one
  server, two controllers).
- Milestones: M1 workspace + core extraction (CLI unchanged) → M2 studio
  skeleton + Server view → M3 Chat + streaming bridge (spiked first) →
  M4 Models + Settings → M5 packaging + CI.
- Streaming bridge: worker thread + `std::sync::mpsc` → Tauri event channel;
  spike at the start of M3.

## Left to the builder

- Exact port trait signatures and event payload shapes.
- Frontend component structure and styling.
- Tauri capability/permission config specifics.
- Flatpak manifest details; which installer formats ship per platform first.
- Whether `config.toml` keys gain a studio section or stay flat.
