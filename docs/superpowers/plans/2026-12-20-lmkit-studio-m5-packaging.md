# LMKit Studio M5: Packaging + Release Pipeline — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship-ready distribution: real brand icons, complete Tauri bundle configuration (dmg/AppImage/deb/msi/nsis), Flatpak manifest carrying the WebKit runtime, hardened CSP, single-instance window focus, the M3/M4 frontend polish batch, and a tag-triggered release pipeline that builds and attaches every artifact — plus an owner smoke checklist closing the headless-verification gap.

**Architecture:** Packaging is configuration + pipeline work on the existing `crates/studio` crate; no runtime behavior changes beyond the single-instance focus callback and the polish batch. Icons: one hand-authored SVG source rasterized to 1024×1024 PNG, expanded by `npx tauri icon` into the full platform set. Release: extend `release.yml` with a studio bundle matrix feeding the existing `softprops/action-gh-release` flow; Flatpak as a separate release-only job (manifest + `flatpak-builder`).

**Tech Stack:** Tauri 2 bundler (`tauri build`, bundle config), `@tauri-apps/cli` icon generator, sharp-cli (SVG→PNG; fallbacks documented), flatpak-builder + GNOME/GNOME-SDK runtime (carries WebKitGTK), GitHub Actions (macos/ubuntu/windows runners), Svelte 5/TS frontend.

**Spec:** `docs/superpowers/specs/2026-12-20-litert-studio-design.md` — M5 = "Packaging: dmg/AppImage (macOS), AppImage/deb (Linux), msi/nsis (Windows); Flatpak for Linux carrying its own WebKit runtime". Binding rulings: Q4 = v1 ships UNSIGNED (documented Gatekeeper + SmartScreen workarounds; signing/notarization is an owner-gated fast-follow needing Apple ID + CI secrets — NOT in this plan); Q3 = headless verification, GUI/packaging smoke = owner. Carried deferrals folded in: real icons, `csp` hardening, single-instance window focus, stale-selectedModel guard, renameModel empty-field guard, stale-output-beside-banner, `as never` cast, trailing newlines on M4 files.

## Global Constraints

- Rust edition 2024; `cargo clippy --all-targets -- -D warnings` + `cargo fmt` clean workspace-wide; coverage gate stays scoped (`-p lmkit-core -p lmkit-cli`, 100% functions / ≥99% lines — **no new core/cli code in this milestone**; if a task seems to need it, stop and report).
- No CLI behavior change; `crates/cli` and `crates/core` untouched (the CLI-freeze-lift cleanups — passthrough consolidation, `live()` extraction, test-fake helpers — stay DEFERRED, explicitly out of M5).
- v1 unsigned: no signing keys, no notarization, no `tauri sign` hooks. README documents the Gatekeeper right-click/`xattr` workaround and the Windows SmartScreen note (spec Q4 default).
- Versions stay 0.2.0 everywhere (workspace Cargo.tomls + tauri.conf.json); tagging a release is the OWNER's action (plan notes the command).
- Icon source: hand-authored SVG (geometric, no font dependency, no AI-generated imagery). Rasterization order: `npx sharp-cli` → `rsvg-convert` → `magick/convert` → if ALL fail, report BLOCKED (controller will ask the owner; do not silently substitute other imagery). Output: `crates/studio/icons/` full set via `npx tauri icon` (run from `crates/studio` so the CLI resolves the conf); placeholders replaced.
- Bundle identity pinned: identifier `com.github.maoudia.lmkit.studio`, productName `LMKit Studio`; bundle metadata: category `DeveloperTool`, homepage `https://github.com/maoudia/litertlm-tools`, authors = git `user.name` + the GitHub noreply email `<username>@users.noreply.github.com` (never a real email), license from Cargo.toml (MIT).
- CSP pinned (owner smoke verifies rendering): `default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; script-src 'self'; object-src 'none'; base-uri 'self'; frame-ancestors 'none'`.
- Release pipeline changes are tag-triggered only (`release.yml`); push-CI (`ci.yml`) is NOT extended with bundle builds (too slow) — its studio job stays as-is.
- Flatpak: manifest + release-only job; runtime choice (GNOME Platform/SDK carrying WebKitGTK) verified against current flathub docs via web search at implementation time, choice + version recorded in the manifest comment. `--share=network` in finish-args (the app connects to a localhost server; flatpak isolates network by default). If `flatpak-builder` proves unavailable/broken on the runner, the job fails loudly on the first tag run — README documents the local build fallback (`flatpak-builder --repo=repo flatpak.json && flatpak build-bundle ...`); do not add continue-on-error.
- Frontend polish batch keeps existing behavior pins (busy guards, keep-alive, wire contract) — vitest stays green; `npm run check` clean.
- Stay on branch `feat/m5-packaging`; commit locally; do NOT push (controller merges at milestone end).

## Review Focus

Inputs the spec implies but no headless test exercises; each gets a verification step or an explicit owner-smoke item:

1. **Bundle config actually bundles** — `cargo check` proves tauri parses the config, but only a real `tauri build` proves the bundle metadata/targets work. → T2 pins a local debug bundle smoke (`npx tauri build --debug --bundles app` on the owner's mac is the T5 checklist item; CI proves it on the first tag run). The plan accepts this gap EXPLICITLY (Q3 ruling) and lists it in SMOKE.md.
2. **Icons render at every size** — a 32×32 favicon-quality read of the 1024 source. → T1 verification: generated set contains all platform files + spot-check dimensions; owner eyeballs in SMOKE.md.
3. **CSP doesn't brick the UI** — a wrong CSP shows a blank webview with console errors only. → T2 pins the exact CSP; SMOKE.md item: UI renders (status card, chat bubbles, styles intact) with devtools console clean.
4. **Single-instance focus works** — second launch focuses the existing window. → T2 implements per pin; SMOKE.md item: launch twice, second launch focuses/raises the first window, no second instance.
5. **Release artifacts are complete + installable** — missing bundle types or a broken installer only surface at a real release. → T4 pins the artifact matrix + staging script; the FIRST TAG RUN is the verification (owner-triggered); SMOKE.md includes a local `npm run tauri build` (full bundles) before tagging.

## File Structure

```
crates/studio/icons/                  # T1: generated full set (replaces 2 placeholders; ~15 files)
crates/studio/icon-src.svg            # T1: the hand-authored 1024x1024 source (kept in-repo)
crates/studio/tauri.conf.json         # T2: bundle section, csp, icon list, metadata
crates/studio/src/lib.rs              # T2: run() single-instance focus callback
crates/studio/web/lib/ChatView.svelte       # T3: selectedModel guard
crates/studio/web/lib/ModelsView.svelte     # T3: rename empty-field guard; clear stale output on error
crates/studio/web/lib/__tests__/api.test.ts # T3: `as never` typing cleanup
crates/studio/web/** (trailing newlines)    # T3: normalize the M4-introduced files only
.github/workflows/release.yml         # T4: studio bundle matrix + staging + flatpak job
flatpak/com.github.maoudia.lmkit.studio.yml  # T4: manifest (+ flatpak/*.json build files if needed)
README.md                             # T4/T5: packaging + signing workarounds + version/tag note
docs/SMOKE.md                         # T5: the consolidated owner checklist (M2-M5)
```

## Task 1: Brand icons

**Files:**
- Create: `crates/studio/icon-src.svg` (source), `crates/studio/icons/*` (generated set; the two placeholders replaced)
- Test: verification commands only (no test framework for assets)

**Interfaces:**
- Consumes: nothing.
- Produces: `crates/studio/icons/` full Tauri set (icon.png 1024+, icon.icns, icon.ico, 32x32.png, 128x128.png, 128x128@2x.png, Square*Logo*, StoreLogo.png — whatever `tauri icon` emits); T2's `bundle.icon` list references them.

- [ ] **Step 1: Author the SVG source** — `crates/studio/icon-src.svg`, 1024×1024 viewBox. Design pinned: dark rounded-square background (deep indigo/near-black, e.g. `#16162a`) with a centered geometric lightning-bolt motif (LiteRT = lightning; two-tone gradient, e.g. amber `#ffb454` → coral `#ff6b6b`, or a cool cyan variant — implementer's choice, must be high-contrast at 32×32). NO text/fonts (font dependency breaks rasterizers), no thin strokes below ~24 units, no photographic/AI imagery.

- [ ] **Step 2: Rasterize to 1024×1024 PNG** — try in order: `npx --yes sharp-cli@latest -i crates/studio/icon-src.svg -o crates/studio/icon-src.png resize width 1024 height 1024` (check sharp-cli's actual flag syntax via `npx sharp-cli --help` first); fallback `rsvg-convert -w 1024 -h 1024 ...`; fallback `magick convert ...`. If all fail: report BLOCKED with the errors (controller asks the owner; do not substitute other imagery).

- [ ] **Step 3: Generate the full set** — `cd crates/studio && npx tauri icon icon-src.png` (the CLI writes the platform set into `./icons/`, replacing the placeholders; verify the output file list). Keep `icon-src.svg` + `icon-src.png` out of the commit ONLY if .gitignore'd sensibly — ruling: commit `icon-src.svg` (the source of truth), do NOT commit `icon-src.png` (add to .gitignore).

- [ ] **Step 4: Verify** — `ls crates/studio/icons/` shows the full set (icns + ico + pngs incl. 32x32); `cargo check -p lmkit-studio` passes (tauri-build/codegen accepts the new .ico/.png); `cargo fmt`/`clippy` unaffected. Spot-check: `sips -g pixelWidth -g pixelHeight crates/studio/icons/32x32.png` → 32.

- [ ] **Step 5: Commit** — `feat(studio): real brand icons (SVG source + generated Tauri set)`

## Task 2: Bundle config + CSP + single-instance focus

**Files:**
- Modify: `crates/studio/tauri.conf.json`, `crates/studio/src/lib.rs`
- Test: `cargo check` (config parse) + the pinned commands below

**Interfaces:**
- Consumes: Task 1's icon set.
- Produces: bundle metadata the release pipeline (Task 4) relies on; the focus callback; the CSP.

- [ ] **Step 1: tauri.conf.json** — add/extend (keep every existing key):
  ```json
  "bundle": {
    "active": true,
    "icon": ["icons/icon.png", "icons/icon.icns", "icons/icon.ico"],
    "category": "DeveloperTool",
    "homepage": "https://github.com/maoudia/litertlm-tools",
    "authors": ["<git user.name> <<username>@users.noreply.github.com>"],
    "license": "MIT",
    "targets": "all",
    "windows": { "webviewInstallMode": "downloadBootstrapper" },
    "linux": { "deb": { "depends": ["libwebkit2gtk-4.1-0", "libgtk-3-0"] } }
  }
  ```
  (`targets: "all"` = platform defaults per OS — dmg/app on mac, deb/appimage/rpm on linux, msi/nsis on win; the release matrix selects explicitly. `webviewInstallMode` explicit = the Tauri 2 default, pinned for determinism. deb depends: verify against tauri 2 docs/current defaults via web search; adjust if the current tauri expects different package names.)
  And under `app.security`: replace `"csp": null` with the pinned CSP string from Global Constraints.

- [ ] **Step 2: Single-instance focus** — in `run()`'s `tauri_plugin_single_instance::init` callback (currently a no-op `|_app, _args, _cwd| {}`): focus the existing main window —
  ```rust
  |_app, _args, _cwd| {
      if let Some(win) = _app.get_webview_window("main") {
          let _ = win.unminimize();
          let _ = win.set_focus();
      }
  }
  ```
  (match the actual window label from tauri.conf.json; if the window has no explicit label, add `"label": "main"` to the window config so the capability + focus target agree.)

- [ ] **Step 3: Verify** — `cargo check -p lmkit-studio --all-targets` (tauri-build parses the new bundle config + CSP; schema errors surface here); `cargo fmt`; `cargo clippy --all-targets -- -D warnings`; `cargo test --workspace`. NOTE: full bundle validity needs a real build — that is the T5 owner-smoke item (SMOKE.md), accepted per Q3.

- [ ] **Step 4: Commit** — `feat(studio): bundle config, hardened CSP, single-instance focus`

## Task 3: Frontend polish batch (M3/M4 deferrals)

**Files:**
- Modify: `crates/studio/web/lib/ChatView.svelte`, `crates/studio/web/lib/ModelsView.svelte`, `crates/studio/web/lib/__tests__/api.test.ts`, trailing newlines on the M4-introduced files (`tsconfig.svelte.json`, `web/svelte-shims.d.ts` — and any other M4 file the repo lacks a newline on)
- Test: existing vitest must stay green

**Interfaces:**
- Consumes: nothing new. Produces: the polish batch (no interface changes).

- [ ] **Step 1: ChatView selectedModel guard** — after a picker refresh, if `selectedModel` is not in the refreshed list and not the default sentinel, reset it to the default sentinel ("default"). One-line-ish; keep the refresh-on-show behavior.

- [ ] **Step 2: ModelsView guards** — (a) `renameModel`: disable/guard when old or new id is empty after trim (no invoke, inline hint or disabled button — match the import-source guard pattern); (b) clear the raw `output` when an op errors (stale result beside the banner was the ledger finding — on error, output clears; on success, output shows the result).

- [ ] **Step 3: api.test.ts typing** — replace `0 as never` mocks with properly-typed resolved values per wrapper (the wrappers' return types are known generics — use `mockResolvedValue<...>` with the right literal types; keep the exact `toHaveBeenNthCalledWith` assertions).

- [ ] **Step 4: Trailing newlines** — ensure the M4-introduced files end with a newline (tsconfig.svelte.json, svelte-shims.d.ts, and any other file from commits 6abb2c3/b211c08 flagged). Do NOT repo-wide normalize (ledger: that's a separate cleanup).

- [ ] **Step 5: Verify** — `cd crates/studio && npx vitest run && npm run build && npm run check && npx tsc --noEmit -p .`; repo root `cargo fmt`, `cargo clippy --all-targets -- -D warnings`.

- [ ] **Step 6: Commit** — `fix(studio): M4 polish batch (picker guard, rename guard, stale output, test typing, newlines)`

## Task 4: Release pipeline + Flatpak

**Files:**
- Modify: `.github/workflows/release.yml`
- Create: `flatpak/com.github.maoudia.lmkit.studio.yml` (+ any flatpak json modules it needs), `.gitignore` tweak if the source png needs it (done in T1)
- Test: YAML parse + the pinned review commands; the FIRST TAG RUN is the real verification (owner-triggered)

**Interfaces:**
- Consumes: Task 2's bundle config; Task 1's icons.
- Produces: release artifacts named for the gh-release attach step; the flatpak manifest.

- [ ] **Step 1: Studio bundle matrix in release.yml** — new job `studio-bundle` (runs AFTER/alongside the existing `build` job; both feed `release`):
  ```yaml
  matrix:
    include:
      - { target: aarch64-apple-darwin,     os: macos-latest }
      - { target: x86_64-apple-darwin,      os: macos-latest }
      - { target: x86_64-unknown-linux-gnu, os: ubuntu-latest }
      - { target: x86_64-pc-windows-msvc,   os: windows-latest }
  ```
  Steps per job: checkout@v4 → dtolnay/rust-toolchain@stable (with `targets: ${{ matrix.target }}`) → setup-node@v4 (node 22) → ubuntu-only: the WebKitGTK apt deps (same list as ci.yml's studio job) → `npm ci` in crates/studio → `npx tauri build --target ${{ matrix.target }}` (beforeBuildCommand runs the vite build; bundle targets = platform defaults from `targets: "all"`) → staging step (shell script, mirror the CLI job's staging pattern): collect `target/${{ matrix.target }}/release/bundle/{dmg,deb,appimage,msi,nsis}/*` (mac: dmg only — skip .app dirs; windows: .msi + .exe installer; linux: .deb + .AppImage) into `dist/` with names suffixed `lmkit-studio-${{ matrix.target }}` → upload-artifact@v4 `name: lmkit-studio-${{ matrix.target }}`.
  `release` job: `needs: [build, studio-bundle]` (and the flatpak job if separate); its download-artifact `merge-multiple: true` + `softprops/action-gh-release@v2 files: dist/*` already attaches everything — verify the pattern still holds.

- [ ] **Step 2: Flatpak manifest** — `flatpak/com.github.maoudia.lmkit.studio.yml`: app id = the bundle identifier; runtime: verify the CURRENT stable org.gnome.Platform/SDK version that carries WebKitGTK (webkit2gtk-4.1) via web search (flathub docs); buildsystem: simple (npm ci + npm run build + cargo/tauri build inside, or a pre-built staging — implementer's choice, must be reproducible); finish-args: `["--share=network"]` (localhost server) + any sandbox needs verified by a LOCAL flatpak-builder dry run if the tooling is available on the dev machine (if not, the release job is the verification and the README documents it). Module that installs the built app into /app (share/litert-studio + bin wrapper). Record the runtime choice + version + verification date in a manifest comment.

- [ ] **Step 3: Flatpak release job** — separate job `flatpak` (ubuntu-latest): checkout → install flatpak/flatpak-builder if missing (ubuntu runners ship both — verify via `flatpak --version` step output in the job log; if the image lacks them, `sudo apt-get install -y flatpak flatpak-builder`) → add the flathub remote + download the GNOME runtime → `flatpak-builder --repo=repo build flatpak/com.github.maoudia.lmkit.studio.yml` → `flatpak build-bundle repo lmkit-studio.flatpak com.github.maoudia.lmkit.studio` → upload-artifact. NO continue-on-error (a broken flatpak build must fail the release loudly; README documents the local fallback command).

- [ ] **Step 4: README packaging section** — what ships per OS (dmg/AppImage+deb/msi/nsis + flatpak bundle); the UNSIGNED notes per spec Q4: macOS Gatekeeper (right-click → Open, or `xattr -d com.apple.quarantine /Applications/LMKit\ Studio.app`) and Windows SmartScreen (More info → Run anyway); how to install a release artifact; the flatpak local-build fallback command; the tag/release note (owner tags `v0.2.0`; the workflow is tag-triggered).

- [ ] **Step 5: Verify** — `python3 -c "import yaml,sys; yaml.safe_load(open('.github/workflows/release.yml'))"` (parse check); review the workflow diff end-to-end (the release job's needs/artifact flow); `cargo fmt`/`clippy` unaffected (no Rust changes); README renders (no broken markdown).

- [ ] **Step 6: Commit** — `ci: studio bundles + flatpak in the release pipeline; README packaging docs`

## Task 5: Owner smoke checklist + whole-branch gate

**Files:**
- Create: `docs/SMOKE.md`
- Modify: `README.md` (link the checklist)

**Interfaces:**
- Consumes: everything above. Produces: the consolidated verification checklist closing the Q3 headless gap.

- [ ] **Step 1: docs/SMOKE.md** — the consolidated owner checklist, grouped:
  - **Packaging (M5):** `cd crates/studio && npm ci && npx tauri build` (full bundles on the owner's mac) → install the dmg → launch → icons render in the dock/window → UI renders with the new CSP (status card, chat bubbles, styles; devtools console clean) → launch twice (single-instance focus) → optional: flatpak local build per README.
  - **Server view (M2):** start/stop with the real litert-lm; status card binary+source; logs refresh.
  - **Chat (M3):** stream a turn (real server); Stop mid-stream (partial kept, no error banner); tab-switch mid-stream (conversation + progress survive); picker lists server models; Enter/Shift+Enter; arrow-key tab nav.
  - **Models/Settings (M4):** list/import/rename/delete round-trip against the real registry; settings save → CLI sees the same config.toml (single source of truth); broken-config error path (Save disabled + Retry).
  - **Wire/invoke mapping (the headless-blind spot):** any cryptic invoke error here = the camelCase mapping item — report it with the console error text.
  Each item: one line, checkbox, "what bad looks like" where non-obvious.

- [ ] **Step 2: README** — link SMOKE.md from the Studio section ("first run: walk docs/SMOKE.md").

- [ ] **Step 3: Whole-branch gate** —
  ```bash
  cargo fmt --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo llvm-cov -p lmkit-core -p lmkit-cli --fail-under-functions 100 --fail-under-lines 99 --ignore-filename-regex test_io
  cd crates/studio && npm ci && npm run build && npm test && npm run check
  ```
  All green. (No Rust product code changed in M5 except T2's focus callback — the gate still runs.)

- [ ] **Step 4: Commit** — `docs: M5 smoke checklist + gate`

## Self-Review Notes (run after writing)

1. **Spec coverage:** M5 = packaging (dmg/AppImage/deb/msi/nsis → T2/T4 matrix; Flatpak w/ WebKit runtime → T4 manifest+job), real icons → T1, csp hardening → T2, single-instance focus → T2, release pipeline → T4, signing = Q4 unsigned default + documented workarounds (T4 README). M3/M4 deferrals folded: icons/csp/focus (spec) + T3 polish batch. CLI-freeze-lift cleanups explicitly deferred (Global Constraints). Owner-gated items surfaced in SMOKE.md + the tag note.
2. **Step scan:** every step one action with a checkable result; the two genuinely runtime-only verifications (bundle build, flatpak build) are pinned to the first tag run / owner smoke EXPLICITLY (Q3), not hand-waved.
3. **Type consistency:** icon paths (T1 → T2 bundle.icon → T4 staging globs); bundle identifier = flatpak app id; artifact names feed the release job's merge-multiple; CSP string identical between constraint and T2.
4. **Review Focus:** all 5 items have a verification step or an explicit SMOKE.md line (accepted gap per Q3).
5. **Proportion:** plan ≈ spec-sized; configs are contracts, not transcripts.
## Deferred to later milestones (from M5 execution + final review)

- **First tag run (owner-triggered, `v0.2.0`):** watch for the documented risk spots — rpm build (timeout mitigation in place; one-line `--bundles deb,appimage` switch on the ubuntu leg if it bites), NSIS/WiX/linuxdeploy bootstrap downloads, flatpak-builder extension resolution, x86_64 dmg on the arm runner. All fail loudly.
- **Owner:** walk `docs/SMOKE.md` (22 items) before tagging; then tag `v0.2.0` to trigger the release pipeline.
- **Signing/notarization fast-follow (owner-gated):** Apple Developer ID + CI secrets (spec Q4); v1 ships unsigned with documented Gatekeeper/SmartScreen workarounds.
- **Flatpak candidates:** bundling litert-lm or flatpak-spawn for in-sandbox Start/Stop (new task); `skip: dist` manifest semantics (fails loudly on first run if wrong).
- **Cosmetics/next-touch:** api.test.ts trailing newline; tauri.conf.json pre-existing trailing newline; rename-button disabled hint; `tauri icon` accepts SVG directly (future convenience — no PNG intermediate needed).
- **deb on Ubuntu 24.04+:** libgtk-3-0t64 transition — fix deps only if a real install fails (documented in SMOKE.md).
- **Process note (adopted from the final review):** whole-branch reviews get a "every job that runs a build command has its dependency-install step" check — the studio-bundle npm ci omission was caught by the broad seat, not the task seat.
