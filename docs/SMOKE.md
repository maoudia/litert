# LMKit Studio — owner smoke checklist

The project's verification ruling (spec Q3) is **headless-only**: CI verifies
fmt/clippy/test/coverage and the frontend, but GUI behavior and real bundle
builds are verified by the **owner** with this checklist. Walk it on the
owner's machine after any change that touches the app or its packaging. Any
failure: note the console error text (devtools) and stop — don't patch around
it.

One line per item; check it off as you go.

## Packaging (M5)

- [ ] `cd crates/studio && npm ci && npx tauri build` completes on the
  owner's mac (the build command runs `npm run build` first, so `web/dist`
  is embedded). Bad: build failure, or a bundle missing from
  `crates/studio/target/release/bundle/`.
- [ ] Install the `.dmg` (drag to Applications) and launch it. Bad: Gatekeeper
  blocks — unsigned default, right-click → Open (README documents the
  workarounds).
- [ ] The brand icon renders in the dock and the window. Bad: generic Tauri
  or blank icon.
- [ ] The UI renders under the hardened CSP: status card, chat bubbles and
  styles all intact; devtools console clean. Bad: unstyled page, CSP
  violations in the console.
- [ ] Launch the app twice: the second launch focuses the already-running
  window instead of opening a second one (single-instance focus). Bad: a
  second window, or nothing happening.
- [ ] Optional: local Flatpak build per the README (`flatpak-builder` +
  `flatpak build-bundle`), then `flatpak install --user` and launch. Bad:
  build or launch failure; note extension-resolution errors.
- [ ] **Flatpak mode caveat:** in-app Start/Stop is **inert inside the
  flatpak sandbox** (no `litert-lm` there) — the supported mode is connecting
  to a host server at `127.0.0.1:9379`. Smoke the flatpak build + launch +
  server connection, not Start/Stop. Bad: expecting Start/Stop to work
  inside the sandbox.
- [ ] **deb on Ubuntu 24.04+:** if the `.deb` fails to install due to the
  `libgtk-3-0t64` transition, that is a known packaging note — deps are
  pinned `libgtk-3-0` per the Tauri docs; the `t64` variant is the fix if it
  bites. Bad: install aborts on a missing `libgtk-3-0t64`.
- [ ] **First tag run:** once the owner is happy with the local
  `npx tauri build`, tagging `v0.2.0` triggers the full release pipeline
  (4-target CLI + studio bundles + flatpak) — watch the run. Known risk
  spots: rpm (timeout mitigation), NSIS/WiX/linuxdeploy bootstraps,
  flatpak-builder extension resolution, x86_64 dmg on the arm runner. Bad:
  a job red on one of those spots.

## Server view (M2)

- [ ] Start the server with the real `litert-lm`, then stop it. Bad: buttons
  dead, or the process lingers after Stop.
- [ ] The status card shows the binary and its source. Bad: wrong/blank
  binary path or source label.
- [ ] The log tail refreshes (button). Bad: stale logs after a refresh.

## Chat (M3)

- [ ] Stream a turn against the real server; tokens arrive incrementally.
  Bad: no reply, or one big blob with no streaming.
- [ ] Stop mid-stream: the partial text is kept and the turn ends normally —
  no error banner. Bad: an error banner, or the partial text discarded.
- [ ] Switch tab mid-stream: the conversation and the in-progress turn
  survive the switch. Bad: the stream or conversation resets.
- [ ] The model picker lists the server's models. Bad: empty picker while the
  server is up (server down = "default (config)", that's expected).
- [ ] Enter sends; Shift+Enter inserts a newline. Bad: either inverted.
- [ ] Arrow keys (Left/Right, Home/End) move between tabs and activate.
  Bad: focus stuck on one tab.

## Models + Settings (M4)

- [ ] Registry round-trip against the real registry: list → import → rename →
  delete. Bad: any step errors, or `litert-lm` raw output is wrong.
- [ ] Settings save → the CLI sees the same `config.toml` (single source of
  truth, `~/.lmkit/config.toml`). Bad: CLI ignores a studio-saved change.
- [ ] Broken-config error path: with a malformed `config.toml`, the editor
  shows the error, Save stays disabled, and **Retry** re-attempts the load.
  Bad: Save enabled over a broken file, or no Retry.

## Wire/invoke mapping (the headless blind spot)

- [ ] Any cryptic invoke error anywhere above is the camelCase mapping blind
  spot (Tauri 2 camelCases top-level args; struct args keep their own serde
  casing). Report it with the console error text.
