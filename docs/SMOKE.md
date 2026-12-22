# LMKit Studio — owner smoke checklist

The project's verification ruling (spec Q3) is **headless-only**: CI verifies
fmt/clippy/test/coverage, but GUI behavior and real bundle builds are verified
by the **owner** with this checklist. Walk it on the owner's machine after any
change that touches the app or its packaging. Any failure: note the console
error text and stop — don't patch around it.

One line per item; check it off as you go.

## Packaging (GPUI app)

- [ ] `cargo build --release -p lmkit-studio` completes on the owner's mac.
  Bad: build failure.
- [ ] Stage and install the macOS bundle the release workflow produces:
  create `LMKit Studio.app/Contents/{MacOS,Resources}`, copy the release
  `lmkit-studio` binary and `crates/studio/icons/icon.icns`, add the
  `Info.plist` (identifier `com.maoudia.lmkit.studio`), ad-hoc `codesign`,
  tar it, extract, and drag to Applications. Bad: bundle missing files or
  launch failure.
- [ ] Launch the installed app. Bad: Gatekeeper blocks — unsigned ad-hoc
  default, right-click → Open (README documents the workaround).
- [ ] The brand icon renders in the dock and the window. Bad: generic icon.
- [ ] Every sidebar page renders in both Light and Dark; no blank pane. Bad: panic, missing view or unstyled/wrong-sized text fields.
- [ ] Launch the app twice: the second launch exits quietly (exclusive
  `~/.lmkit/studio.lock`; it does not open a second window or focus the
  first). Bad: a second window or a crash.
- [ ] Optional: local Flatpak build per the README (`flatpak-builder` +
  `flatpak build-bundle`), then `flatpak install --user` and launch. Bad:
  build or launch failure; note extension-resolution errors (the manifest
  expects the GNOME 51 runtime + freedesktop 26.08 rust-stable SDK extension).
- [ ] **Flatpak mode caveat:** in-app Start/Stop is **inert inside the
  flatpak sandbox** (no `litert-lm` there) — the supported mode is connecting
  to a host server at `127.0.0.1:9379`. Smoke the flatpak build + launch +
  server connection, not Start/Stop. Bad: expecting Start/Stop to work
  inside the sandbox.
- [ ] **First tag run:** once the owner is happy with the local release
  build, tagging triggers the full release pipeline (4-target CLI + studio
  bundles + flatpak) — watch the run. Expected studio assets:
  `lmkit-studio-<target>.tar.gz` on macOS/Linux, `.zip` on Windows and
  `lmkit-studio-x86_64.flatpak`. Bad: a job red on one of those spots.

## Status, Server and Logs

- [ ] Start the server with the real `litert-lm`, then stop it. Bad: buttons
  dead, or the process lingers after Stop.
- [ ] Server page shows the binary and its source, and Copy puts an endpoint
  URL on the clipboard. Bad: wrong or blank values.
- [ ] Change the port and Save: a running server restarts on it. Bad: the old
  port still answers, or other `config.toml` keys are lost.
- [ ] After a chat, Status shows its tokens and a filled hour cell; the trash
  button asks before clearing. Bad: zeros, or cleared on the first click.
- [ ] Turn "Start the server when the app opens" on, stop the server, relaunch.
  Bad: the server stays stopped.
- [ ] The log tail refreshes (button and live follow every second). Bad:
  stale logs after a refresh.
- [ ] Type a filter in the log box and switch the minimum level TRACE/DEBUG/INFO/WARN/ERROR (each shows that level and above; TRACE includes the status polling).
  Bad: filter not applied, case-sensitive match, or wrong lines hidden.
- [ ] Scroll the log up while new lines arrive: auto-follow stops; scroll
  back to the bottom and it resumes.

## Chat (M3 + sessions/export/presets)

- [ ] Stream a turn against the real server; tokens arrive incrementally.
  Bad: no reply, or one big blob with no streaming.
- [ ] Stop mid-stream (`Stop` or `Esc`): the partial text is kept and the
  turn ends normally — no error banner. Bad: an error banner, or the partial
  text discarded.
- [ ] Switch tab mid-stream: the conversation and the in-progress turn
  survive the switch. Bad: the stream or conversation resets.
- [ ] The model picker lists installed models; Load on a chosen backend shows
  "Loading…" then the model name. Bad: empty list, or the button stays busy.
- [ ] Enter sends; Shift+Enter inserts a newline in the multiline composer.
  Bad: inverted, or newline submits.
- [ ] Preset menu offers "No preset" and the system-prompt presets
  (`~/.lmkit/presets.toml`, with built-in defaults). Bad: no effect on the
  request system prompt.
- [ ] A reply with a list and a code block renders as such, and the code Copy
  works. Bad: raw markdown markers.
- [ ] A completed reply shows the accelerator, prefill and decode tok/s and
  first-token time. Bad: absent or NaN.
- [ ] Attach an image and a text file (`+` and drag and drop), send. Bad: the
  model ignores them, or a failed send drops them.
- [ ] Press the mic, speak, press stop: macOS asks for the microphone once,
  then the clip is sent and answered. Bad: no prompt, or a silent clip.
- [ ] Turn Think on: the reply reports thinking tokens. Bad: no difference.
- [ ] Loading a model, and the first NPU reply, show the "first run on NPU
  is slower" line. Bad: a silent wait, or the line stays after the reply.
- [ ] GPU, NPU and CPU above the chat reload the model. Bad: the highlight and
  the next reply's label disagree.
- [ ] Regenerate replaces the last reply; with the server stopped it keeps the
  old one and shows an error. Bad: the old reply vanishes.
- [ ] Copy on a message puts its text on the clipboard. Bad: nothing copied.
- [ ] Export Markdown writes `<title>.md` into `~/Downloads` (fallback:
  state dir) and the notice names the path. Bad: no file or wrong content.
- [ ] Start a turn, then `New chat` and send another: the first session is
  listed in the sidebar, survives an app restart, opens with its messages,
  and deletes cleanly. Bad: session lost, duplicated, or restart crashes.
- [ ] Keyboard shortcuts: Cmd/Ctrl+1…5 switch tabs, Cmd/Ctrl+N new chat,
  Cmd/Ctrl+K focus chat input, Left/Right/Home/End move between tabs or the
  caret in a text field. Bad: focus stuck or tab not activated.

## Models, Downloads, Integrations and Settings

- [ ] Registry round-trip against the real registry: list → import → rename →
  delete. Bad: any step errors, or `litert-lm` raw output is wrong.
- [ ] Downloads opens on the ≤ 1 GB filter; Get shows a rising percentage, then imports the model. Bad: nothing
  appears in Models.
- [ ] Each Integrations command runs in a terminal. Bad: connection error.
- [ ] Settings save → the CLI sees the same `config.toml` (single source of
  truth, `~/.lmkit/config.toml`). Bad: CLI ignores a studio-saved change.
- [ ] Broken-config error path: with a malformed `config.toml`, the editor
  shows the error, Save stays disabled, and **Retry** re-attempts the load.
  Bad: Save enabled over a broken file, or no Retry.
- [ ] Invalid port in Settings shows an error and does not save. Bad: bad
  value written to `config.toml`.
