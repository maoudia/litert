# CI Quality Uplift Implementation Plan (RetroBoard-inspired: Allure on Pages, mutation, fuzz)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** RetroBoard-quality CI estate for `litertlm-tools`: Allure test reports published to GitHub Pages after every main CI run, mutation testing with a regression ratchet, nightly libFuzz fuzzing of the untrusted-input parsers, a README with a Quality/Features/Architecture story, and RetroBoard-style workflow hygiene (timeouts, concurrency, minimal permissions).

**Architecture:** Two new workflows + one new workflow + scripts. `reports.yml` (workflow_run after CI on main, dispatch fallback — RetroBoard's quality-reports pattern) runs nextest→JUnit→Allure conversion and sharded cargo-mutants with a floor ratchet, then publishes the combined Allure report to Pages (`if: always()` — "the reports are how humans see why"). `fuzz.yml` (nightly cron + dispatch) runs cargo-fuzz targets over the two untrusted-input parsers. Node `.mjs` scripts under `scripts/quality/` (RetroBoard convention, zero runtime deps, `node:test` unit tests). One product-code change total: `delta_content` becomes `pub` (fuzz boundary, additive).

**Tech Stack:** GitHub Actions; cargo-nextest 0.9.154 (pinned); Allure commandline 2.46.2 (Maven Central, pinned); cargo-mutants (taiki-e/install-action, cargo-binstall fallback); cargo-fuzz/libFuzzer on nightly; node 22 `.mjs` scripts + `node --test`; GitHub Pages (deploy-pages, environment `github-pages` — site enabled: https://maoudia.github.io/litertlm-tools/).

**Spec:** No design-doc spec for this goal; the binding sources are the user directive ("get inspired by https://github.com/maoudia/RetroBoard … allure tests report via GitHub pages, add mutation test and fuzz … etc") and RetroBoard's own workflows (studied: `quality.yml` ALLURE_RESULTS_DIR pattern; `quality-reports.yml` workflow_run-after-gate + mutation sharding + ratchet + `if: always()` Pages; `nightly.yml` schedule; deploy.yml green-commit gating). Repo conventions: M1-M5 plan docs, ledger flow, headless verification with owner smoke where GUI is involved.

## Global Constraints

- Product code changes: EXACTLY ONE — `crates/core/src/openai.rs`: `fn delta_content` → `pub fn delta_content` + doc comment noting the fuzz boundary. No behavior change anywhere.
- Existing CI must stay green: coverage gate (`-p lmkit-core -p lmkit-cli`, 100% functions / ≥99% lines), clippy `-D warnings`, fmt — the house-style pass must not alter gate commands.
- Pinned versions (verified 2026-12-21): allure-commandline **2.46.2** (`https://repo1.maven.org/maven2/io/qameta/allure/allure-commandline/2.46.2/allure-commandline-2.46.2.zip`); cargo-nextest **0.9.154**.
- Action versions: use major tags (repo convention) + a new `dependabot.yml` (github-actions + cargo, weekly) — RetroBoard's full SHA-pinning is noted as a deferred policy option, NOT adopted now.
- workflow_run triggers (reports.yml): checkout ONLY the event's `head_sha`, read ONLY that run's artifacts — never execute PR code (RetroBoard's safety argument; carry the comment).
- Reports/fuzz never gate releases: `release.yml` keeps gating on tags only; a reports/fuzz failure shows on main and in the report, it does not block (RetroBoard's stated policy).
- Mutation ratchet bootstrap: no floor file → job SUCCEEDS with a notice + score in the job summary (owner commits `.quality/mutation-floor.json` after the first run to activate the ratchet); floor present → score regression FAILS the job.
- Fuzz nightly: crashes FAIL the nightly run and upload `fuzz/artifacts` (a crash is a real signal — no continue-on-error); timeout per target 300s.
- Scripts: `scripts/quality/*.mjs`, zero runtime deps, `node --test` unit tests with fixtures (`scripts/quality/__tests__/` or `*.test.mjs` colocated — follow whichever the repo's frontend style suggests; node 22 built-in test runner).
- Local verification is required where feasible (this repo's evidence culture): nextest via `brew install cargo-nextest`; allure via the Maven Central zip + local java 27; nightly + cargo-fuzz installed locally for `cargo fuzz check` + 15s target runs; mutation command shape via `cargo mutants --help` + a bounded smoke if `--in-dirs` accepts a single file (else first CI run is the verification, documented).
- Branch-level workflow verification: push the feature branch, `gh workflow run <file> --ref <branch> -f sha=<sha>` (dispatch inputs), watch the runs — before merging.
- Stay on branch `feat/ci-quality-uplift`; commit locally; do NOT push (controller pushes/merges).

## Review Focus

Inputs the goal implies but no existing check exercises; each gets a test or explicit verification in the owning task:

1. **Allure report actually renders** — a converter that emits plausible-but-invalid JSON fails only at `allure generate`. → T3: converter tested against a fixture JUnit, then REAL `allure generate` locally (exit 0 + report files) — the tool is the arbiter.
2. **JUnit conversion fidelity** — failed tests must show as failed WITH the failure message; skipped as skipped; a converter that maps everything to passed silently hides regressions. → T3: fixture with pass+fail+skip, node:test asserts statuses; real nextest junit from a deliberately failing scratch test during T3 verification.
3. **Ratchet bootstrap vs enforcement** — first run must not block (no floor → succeed + notice); with a floor, a regression must fail. → T3: node:test both paths with fixture mutant JSON.
4. **Fuzz targets reach the real parsers** — a target that fuzzes a wrapper or compiles but never calls `delta_content`/`FileConfig` is theater. → T4: targets call the real functions; local `cargo fuzz check` + 15s runs; seed corpus committed.
5. **Pages deploy publishes even when tests fail** — RetroBoard's "the reports are how humans see why": a `needs`-only-on-success Pages job hides the failure it exists to explain. → T4: `if: always()` (except cancelled) pinned; branch-dispatch verification includes a deliberately failing test leg? (optional — at minimum verify the happy path deploys and the job graph permits always-publish.)

## File Structure

```
scripts/quality/junit_to_allure.mjs      # T3: JUnit XML -> allure-results/*.json (zero deps)
scripts/quality/mutation_allure.mjs      # T3: cargo-mutants JSON -> allure-results (mutation suite)
scripts/quality/mutation_floor.mjs       # T3: ratchet — compare score vs .quality/mutation-floor.json; bootstrap when absent
scripts/quality/*.test.mjs               # T3: node:test fixtures for all three scripts
.quality/mutation-floor.json             # T3 (placeholder absent until first run; ratchet reads it)
.github/dependabot.yml                   # T1: github-actions + cargo weekly
.github/workflows/ci.yml                 # T1: house-style pass (timeouts, concurrency, permissions)
.github/workflows/release.yml            # T1: house-style pass (timeouts, concurrency=never-cancel)
.github/workflows/reports.yml            # T4: tests + mutation + pages jobs
.github/workflows/fuzz.yml               # T2: nightly fuzz matrix
fuzz/Cargo.toml                          # T2: standalone workspace ([workspace], path dep lmkit-core)
fuzz/fuzz_targets/sse_delta.rs           # T2: fuzzes delta_content
fuzz/fuzz_targets/config_toml.rs         # T2: fuzzes toml::from_str::<FileConfig>
fuzz/corpus/sse_delta/*, fuzz/corpus/config_toml/*  # T2: seed inputs (committed)
crates/core/src/openai.rs                # T1: delta_content -> pub (+ doc comment)
README.md                                # T5: Features / Quality / Architecture sections
```

## Task 1: Groundwork — dependabot, workflow hygiene, fuzz boundary

**Files:**
- Create: `.github/dependabot.yml`
- Modify: `.github/workflows/ci.yml`, `.github/workflows/release.yml`, `crates/core/src/openai.rs` (one word + doc)

**Interfaces:**
- Consumes: nothing.
- Produces: `delta_content` as `pub fn delta_content(payload: &str) -> Option<String>` (T4's fuzz target calls it); house-styled workflows (T4's reports.yml mirrors their shape).

- [ ] **Step 1: `delta_content` pub** — in `crates/core/src/openai.rs` change `fn delta_content` to `pub fn delta_content`, extend its doc comment with: "Public for the fuzz target (`fuzz/fuzz_targets/sse_delta.rs`); behavior unchanged." Verify: `cargo test -p lmkit-core`, `cargo clippy --all-targets -- -D warnings`, coverage gate still exit 0 (a pub fn with existing tests — no coverage change).

- [ ] **Step 2: dependabot.yml** — two ecosystems, weekly: `github-actions` (directory `/`) and `cargo` (directory `/`), each grouped: patch+minor grouped, major individual. (RetroBoard has dependabot-automerge; automerge is NOT adopted — reports only.)

- [ ] **Step 3: ci.yml house-style pass** — ADD (no command changes): job-level `timeout-minutes: 30` (check), `timeout-minutes: 45` (studio); `concurrency: { group: ci-${{ github.ref }}, cancel-in-progress: true }` (a gate cares about the latest commit); top-level `permissions: contents: read`. Keep every step byte-identical otherwise.

- [ ] **Step 4: release.yml house-style pass** — `timeout-minutes`: build 60, studio-bundle 120 (ledger ruling: M5 rpm mitigation; the original 90 in this plan was a controller error), flatpak 60, release 15; `concurrency: { group: release-${{ github.ref }}, cancel-in-progress: false }` (a release run in progress is never cancelled — RetroBoard's rule); `permissions` stays `contents: write` for the release job, add `permissions: contents: read` at top level (jobs override).

- [ ] **Step 5: Verify + commit** — `python3 -c "import yaml..."` hmm node instead: `node -e "const y=require('yaml')..."` no — use `python3 -c "import yaml,sys; [yaml.safe_load(open(f)) for f in ['.github/workflows/ci.yml','.github/workflows/release.yml','.github/dependabot.yml']]; print('yaml ok')"` (pyyaml present on mac? verify; else `node --input-type=module -e "import {readFileSync} from 'fs'; ..."` with a JSON-ish sanity check or install nothing and rely on `gh workflow lint`… simplest: python3 yaml if available, else `ruby -ryaml -e ...` (macOS ruby has yaml). Rust side: gate + clippy + fmt. Commit: `chore(ci): dependabot, workflow timeouts/concurrency/permissions; delta_content pub for fuzzing`.

## Task 2: Fuzzing — cargo-fuzz crate, targets, seeds, nightly workflow

**Files:**
- Create: `fuzz/Cargo.toml`, `fuzz/fuzz_targets/sse_delta.rs`, `fuzz/fuzz_targets/config_toml.rs`, `fuzz/corpus/sse_delta/`, `fuzz/corpus/config_toml/`, `.github/workflows/fuzz.yml`
- Modify: `.gitignore` (fuzz/artifacts, fuzz/target if not scaffold-ignored)

**Interfaces:**
- Consumes: T1's `pub delta_content`; existing `lmkit_core::config::FileConfig` (pub, Deserialize).
- Produces: `cargo fuzz run sse_delta` / `cargo fuzz run config_toml` invocations the nightly workflow uses; fuzz.yml (controller dispatch-verifies).

- [ ] **Step 1: Scaffold** — `cd fuzz && cargo +nightly fuzz init` if nightly+cargo-fuzz available locally (T2 Step 5 installs them; if scaffolding order matters, hand-write the standard cargo-fuzz layout instead — it is fixed: `fuzz/Cargo.toml` with `[package] name = "lmkit-fuzz"`, `[workspace]` (standalone), `[dependencies] lmkit-core = { path = "../crates/core" }`, `toml = "0.8"`, `libfuzzer-sys = "0.4"`; `[package.metadata]` none needed). Hand-writing is acceptable and deterministic.

- [ ] **Step 2: Targets**:
  - `fuzz/fuzz_targets/sse_delta.rs`:
    ```rust
    #![no_main]
    #[libfuzzer_sys::fuzz_target]
    |data: &[u8]| {
        let Ok(s) = std::str::from_utf8(data) else { return };
        let _ = lmkit_core::openai::delta_content(s);
    }
    ```
  - `fuzz/fuzz_targets/config_toml.rs`: same shape, body: `let _ = toml::from_str::<lmkit_core::config::FileConfig>(&s);` (str::from_utf8 guard as above). NOTE: `FileConfig` has `deny_unknown_fields` — fuzzing it exercises the error path too (that is the point: robustness, not success).

- [ ] **Step 3: Seeds** — `fuzz/corpus/sse_delta/`: 3-4 files — a valid SSE delta line (`data: {"choices":[{"delta":{"content":"Hi"}}]}`), `data: [DONE]`, a malformed-JSON line, an empty line. `fuzz/corpus/config_toml/`: a valid config (`host = "127.0.0.1"\nport = 9379\n`), a wrong-type field (`port = "x"`), an unknown key (`bogus = 1` — exercises deny_unknown_fields), an empty file.

- [ ] **Step 4: fuzz.yml** — nightly: `schedule: [{cron: '53 4 * * *'}]` + `workflow_dispatch`; `permissions: contents: read`; `concurrency: {group: fuzz, cancel-in-progress: false}`; job `fuzz` matrix `target: [sse_delta, config_toml]`, ubuntu-latest, `timeout-minutes: 30`: checkout (persist-credentials: false) → `dtolnay/rust-toolchain@nightly` → `taiki-e/install-action@v2 {tool: cargo-fuzz}` → run `cargo fuzz run ${{ matrix.target }} -- -max_total_time=300 -max_len=8192` → upload-artifact `if: always()` name `fuzz-artifacts-${{ matrix.target }}` path `fuzz/artifacts` `if-no-files-found: ignore` retention-days 14. A crash fails the job (no continue-on-error — a crash is a signal).

- [ ] **Step 5: Local verification (required)** — `rustup toolchain install nightly` + `cargo install cargo-fuzz --locked` (or `cargo +nightly install`); then `cd fuzz && cargo +nightly fuzz check` (both targets compile) and `cargo +nightly fuzz run sse_delta -- -max_total_time=15` + same for config_toml (both survive 15s on the seeds; any immediate crash = fix the target/seed now). Record outputs in the report. If the local cargo-fuzz install fails (network/toolchain), say so in the report and mark local verification INCOMPLETE (first nightly run becomes the verification, fail-loudly).

- [ ] **Step 6: Commit** — `feat(ci): nightly cargo-fuzz for the SSE + config parsers`

## Task 3: Quality scripts — JUnit→Allure, mutation→Allure, ratchet (node:test)

**Files:**
- Create: `scripts/quality/junit_to_allure.mjs`, `scripts/quality/mutation_allure.mjs`, `scripts/quality/mutation_floor.mjs`, `scripts/quality/junit_to_allure.test.mjs`, `scripts/quality/mutation_allure.test.mjs`, `scripts/quality/mutation_floor.test.mjs`
- Test: `node --test scripts/quality/`

**Interfaces:**
- Consumes: JUnit XML (nextest `--junit`), cargo-mutants JSON output (shape verified via `cargo mutants --help`/docs at implementation time).
- Produces (T4's workflow calls these exact CLIs):
  - `node scripts/quality/junit_to_allure.mjs <junit.xml> <out-dir>` → writes `<out-dir>/*-result.json` (allure results); exit 0.
  - `node scripts/quality/mutation_allure.mjs <mutants.json> <out-dir>` → allure results for the mutation suite (each mutant = a testcase: killed→passed, survived/timed_out→failed with the mutant location as the failure message; plus score summary as a label/property); exit 0.
  - `node scripts/quality/mutation_floor.mjs <mutants.json> [floor-file]` → prints the score; exit 0 when floor absent (bootstrap: prints "NO FLOOR — first score X; commit .quality/mutation-floor.json to activate the ratchet") or when score >= floor; exit 1 on regression (score < floor) with a clear message. Score = killed/(killed+survived+timed_out) per cargo-mutants' own score semantics (verify against `cargo mutants` output format at implementation time; document the mapping in the script header).

- [ ] **Step 1: TDD the converters** — write `junit_to_allure.test.mjs` FIRST with a fixture JUnit (pass + fail + skip cases; the fail case carries a `<failure message="...">text</failure>`): assert the produced result.json has status passed/failed/skipped respectively, the failed one carries the message, counts match, and every result has uuid/historyId/start/stop/labels(suite). Run `node --test scripts/quality/junit_to_allure.test.mjs` → FAIL (script absent). Implement → GREEN.
  Allure result.json minimum shape (verify against `allure generate` acceptance in Step 4): `{uuid, historyId, name, fullName, status, stage: "finished", start, stop, labels: [{name:"suite",...},{name:"feature",...}], statusDetails?: {message, trace}}`.

- [ ] **Step 2: TDD the mutation scripts** — `mutation_allure.test.mjs` (fixture mutants JSON → allure results: killed→passed, survived→failed, count assertions) and `mutation_floor.test.mjs` (three cases: no floor → exit 0 + bootstrap notice; score ≥ floor → exit 0; score < floor → exit 1). Fixture JSON shaped from `cargo mutants --output-json` docs/help (verify flag name + schema at implementation time; if the real schema differs from the fixture, adjust the fixture and note it). RED → implement → GREEN.

- [ ] **Step 3: Real-junit verification** — `brew install cargo-nextest` (0.9.154); ensure `crates/studio/web/dist` exists (`cd crates/studio && npm ci && npm run build` if not); `cargo nextest run --workspace --junit --junit-path /tmp/junit.xml` (all suites green); `node scripts/quality/junit_to_allure.mjs /tmp/junit.xml /tmp/allure-results` → files exist.

- [ ] **Step 4: Real allure generate verification** — download `https://repo1.maven.org/maven2/io/qameta/allure/allure-commandline/2.46.2/allure-commandline-2.46.2.zip`, unzip to /tmp; `/tmp/allure-2.46.2/bin/allure generate /tmp/allure-results -o /tmp/allure-report --clean` → exit 0 + report files exist (local java 27 runs it). THIS is the converter's arbiter. Record the command + exit code.

- [ ] **Step 5: Commit** — `feat(ci): quality scripts — junit/mutation to allure + floor ratchet (node:test)`

## Task 4: reports.yml — tests + mutation + Pages (the RetroBoard quality-reports pattern)

**Files:**
- Create: `.github/workflows/reports.yml`
- Test: YAML parse + branch-dispatch verification (controller-assisted after push)

**Interfaces:**
- Consumes: T3's scripts (exact CLIs above); T1's workflow house style; the enabled Pages site.
- Produces: the published report at https://maoudia.github.io/litertlm-tools/ (after first main run).

- [ ] **Step 1: Trigger + safety** — `on: workflow_run: {workflows: [CI], types: [completed], branches: [main]}` + `workflow_dispatch` with inputs `sha` + `quality_run` (RetroBoard's dispatch shape; the dispatch path runs tests fresh instead of reading artifacts — simpler than artifact plumbing and cheap here: our suites run in ~2 min). Carried safety comment: the run only checks out and tests the main commit the CI run was for (branches: main), never PR code; artifacts of that run are read-only inputs. `concurrency: {group: quality-reports, cancel-in-progress: false}` (a run in progress is never cancelled — the Pages history is read by the next one). Top-level `permissions: contents: read`.

- [ ] **Step 2: `tests` job** (ubuntu, timeout 30): checkout `ref: ${{ github.event.workflow_run.head_sha || inputs.sha }}`, persist-credentials: false → rust stable (components clippy not needed; plain) → setup-node 22 → `cd crates/studio && npm ci && npm run build` (studio tests need web/dist for generate_context!) → install cargo-nextest (taiki-e/install-action `tool: cargo-nextest`; version note: let it resolve latest or pin 0.9.154 via the action's version input if supported — note the choice) → `cargo nextest run --workspace --junit --junit-path junit.xml` → `node scripts/quality/junit_to_allure.mjs junit.xml allure-results-unit` → upload-artifact `allure-results-unit` (path allure-results-unit, retention 14, if-no-files-found: ignore). Also upload `junit.xml` (retention 7) for forensics.

- [ ] **Step 3: `mutation` job** (ubuntu, timeout 90, parallel with tests): checkout (same ref pattern) → rust stable → taiki-e/install-action `tool: cargo-mutants` (binstall fallback covers it; if the action errors on first run, fall back to `cargo install cargo-mutants --locked` and note it) → run `cargo mutants --in-dirs crates/core/src -j 4 --timeout 60 --output-json mutants.json` (VERIFY flags against `cargo mutants --help` at implementation time; adjust names, keep semantics: core-only scope for v1 — cli/src is clap wiring, low mutation value, high cost; note the scope decision in a workflow comment) → `node scripts/quality/mutation_allure.mjs mutants.json allure-results-mutation` → `node scripts/quality/mutation_floor.mjs mutants.json .quality/mutation-floor.json` (exit 1 on regression fails the job — visible on main, does NOT block releases) → upload-artifact `allure-results-mutation` (if the hashFiles guard RetroBoard uses is easy, mirror it; else always) + `mutants.json` (retention 30).

- [ ] **Step 4: `pages` job** (needs [tests, mutation]; `if: always() && github.event.workflow_run.conclusion != 'cancelled'`; permissions contents: read, actions: read, pages: write, id-token: write; environment github-pages): checkout (ref pattern, persist-credentials: false) → download-artifact pattern `allure-results-*` path `allure-results` merge-multiple → setup-java temurin 21 → download allure 2.46.2 zip (curl, pinned URL, unzip) → `allure generate allure-results -o site --clean` → add a tiny `site/index.html`? (allure generate's output already serves index.html — no extra page) → upload-pages-artifact@v4 `path: site` → deploy-pages@v4 (id-token, environment url from steps.deploy.outputs.page_url).

- [ ] **Step 5: Verify** — YAML parse (ruby -ryaml on mac); read the whole workflow end-to-end (needs/if/permissions coherent); commit `ci: quality reports — allure on GitHub Pages + mutation ratchet (RetroBoard pattern)`. Branch-dispatch verification is the CONTROLLER's step after push (gh workflow run reports.yml --ref feat/ci-quality-uplift -f sha=<sha>); the implementer records the dispatch command in the report.

## Task 5: README — Features, Quality, Architecture

**Files:**
- Modify: `README.md`

**Interfaces:**
- Consumes: everything above (report URL, scripts, fuzz workflow, mutation policy).
- Produces: the uplifted README.

- [ ] **Step 1: Features section** — short bullets after the intro: on-device LLM supervision (start/stop/status/logs), OpenAI-compatible chat (streaming), registry management, desktop studio, hexagonal core, CLI+GUI sharing one protocol. (Content exists in the repo today — consolidate, don't invent.)

- [ ] **Step 2: Quality section** — badges row (CI status badge — exists; Allure report link https://maoudia.github.io/litertlm-tools/; license MIT — exists): explain the estate in RetroBoard's spirit: push gate (3-OS check + studio), post-gate reports (Allure on Pages, mutation ratchet with floor bootstrap), nightly fuzz (SSE + config parsers), coverage gate (100% functions core+cli), svelte-check, dependabot. Link `scripts/quality/` + the local commands (`node --test scripts/quality/`, `mise run coverage`).

- [ ] **Step 3: Architecture section** — a mermaid flowchart (GitHub renders it): CLI/Studio → lmkit-core (supervisor/openai/config/domain/logs) → litert-lm server; shared `~/.lmkit` state (pid/log/config); studio = Tauri shell over the same core. Keep the existing Repository layout section; cross-link.

- [ ] **Step 4: Development section additions** — reports + fuzz local commands (allure zip + java note; `cargo +nightly fuzz run <target>`; mutation local smoke command), SMOKE.md link already exists — keep.

- [ ] **Step 5: Verify + commit** — markdown renders sanely (no broken links: check every URL in the new sections with curl -sI | head -1); `git diff --stat` = README only. Commit `docs: README features/quality/architecture sections`.

## Self-Review Notes (run after writing)

1. **Goal coverage:** RetroBoard inspiration → workflow_run-after-gate pattern, mutation ratchet, `if: always()` Pages, nightly schedule, house-style comments/timeouts/concurrency ✓ (T1/T4). Allure via Pages ✓ (T3/T4). Mutation ✓ (T3/T4). Fuzz ✓ (T2). "etc." → dependabot, README Quality/Architecture, workflow hygiene ✓ (T1/T5). Signing/deploy-gating (RetroBoard's Cloudflare deploy) = N/A for this repo (releases are tag-triggered already; no production deploy target) — noted, not built.
2. **Step scan:** every step one action with a checkable result; the two genuinely runtime-only verifications (mutation full run, first main reports run) are routed to first-run fail-loudly EXPLICITLY; scripts are locally testable (node:test + real allure generate + real nextest junit).
3. **Type consistency:** script CLIs identical between T3 Interfaces and T4 workflow invocations; `delta_content` signature consistent T1→T2; allure results dir names consistent (`allure-results-unit`/`-mutation`) between T3 outputs and T4 pages merge; floor file path consistent (`.quality/mutation-floor.json`).
4. **Review Focus:** #1→T3 Step 4 (real allure generate); #2→T3 Steps 1+3; #3→T3 Step 2 (node:test both paths); #4→T2 Steps 2+5; #5→T4 Step 4 (`if: always()` pinned) + dispatch verification.
5. **Proportion:** plan ≈ goal-sized; workflow YAML is written by implementers against pinned references, not transcribed here.

## Deferred to later (from execution + final review + first runs)

- **Mutation gap campaign:** first main run scored 0.5547 (71/128 killed; 56 survived, 1 timeout, 9 unviable) — floor committed at .quality/mutation-floor.json; the ratchet now gates regressions. Killing the 56 survivors = future test-strengthening work (each survivor is a real test gap; the Allure report lists them under the mutation suite).
- **Future fuzz targets:** the /v1/models JSON parser + chat error paths in openai.rs (same trust-boundary class as delta_content).
- **zizmor** workflow audit in CI (RetroBoard annotates for it; the dangerous-triggers class is exactly what the final review caught manually).
- **dependabot cargo coverage:** may not see the standalone fuzz/ workspace (not a root member) — confirm on the first dependabot run; fuzz/Cargo.lock keeps it reproducible meanwhile.
- **rust-cache on the mutation job** (deferred minor; first run fit comfortably — watch durations).
- **tests timeout** 30 min held on the first run (~3 min of tests); raise to 45 only if a cold-cache run ever bites.
- **Allure history carry-forward** (history.jsonl across deploys) for the Trends tab — future work (noted in the converter header).
