# Mutation residuals — the documented ceiling

Companion to `.quality/mutation-floor.json`. The ratchet
(`scripts/quality/mutation_floor.mjs`, run by the `mutation` job in
`.github/workflows/reports.yml`) scores
`killed / (killed + survived + timeout)` over the outcomes of
`cargo mutants --dir crates/core/src -j 4 --timeout 60`. This file records
every mutant expected to SURVIVE that run and why. The floor is armed at
the achieved score so that these residuals are the ceiling, not a silent
regression.

**The never-silently-lowered rule:** the floor only ever moves UP. A run
below the floor is a regression to fix (a killed mutant came back). Adding
a residual here requires the justification below and a ledger ruling — a
residual is "this mutant cannot be killed by any test in this
configuration", never "this mutant is inconvenient".

## Ceiling arithmetic

Verification run (2026-12-21, `cargo mutants --dir crates/core/src -j 4
--timeout 60`, cargo-mutants 27.1.0, local; outcomes at
`/tmp/mutants-ci/verify-c/mutants.out/outcomes.json`):

| | count |
|---|---|
| Mutants generated (estate) | 140 |
| Unviable (build failures — pre-existing, cfg-related) | 9 |
| Scored | 131 |
| **Caught** | **114** |
| Missed (= the residuals below) | 17 |
| Timeout | 0 |
| Failure (signal/crash) | 0 |

**Score: 114/131 = 0.8702** (`node scripts/quality/mutation_floor.mjs`),
armed in `.quality/mutation-floor.json`.

Caught breakdown: 71 baseline + 24 campaign A kills + 2 campaign-A test-code
catches + 16 campaign B kills (openai 11 + model 4 + the former timeout
mutant) + 1 (the pid-0 guard's own `!=` mutant). The estate grew 139 → 140
with campaign B's single new mutation site (the guard); the new test code
added no mutants (helpers return tuples — not FnValue targets — and the
watchdog loops are operator-free, per the Task 2 guidance).

**The ceiling is 0.8702, not 1.0**: the 17 residuals below cannot be killed
by any test in this configuration. Reaching 1.0 requires one of: a Windows
mutation job in CI (kills the 16), a product-code cfg-restructure of
`platform::imp`, or an `Instant` injection seam for the boundary case (not
worth it — see B). Until then, the floor stays at 0.8702 and the ratchet
gates regressions against it.

## A. 16 mutants in `#[cfg(windows)] mod imp` (platform.rs) — never compiled on the mutation runner

The CI mutation job (`.github/workflows/reports.yml`, `mutation:`) runs on
`ubuntu-latest`. cargo-mutants applies mutants syntactically, so mutants
inside the `#[cfg(windows)]` module are generated — but on ubuntu that
module is excluded by cfg: the crate builds fine and every test passes
unchanged, which makes each of them a structurally `MissedMutant`. The CI
artifact itself shows each one with `Build Success / Test Success`. No test
that executes on ubuntu can observe them; killing them would require a
product-code restructure (e.g. moving the platform impls into
cfg-selected files) or a Windows mutation job — both outside this
milestone's binding rules (additive tests only).

Line:col positions are against the current tree (the `#[cfg(windows)]`
block has not changed since the first CI mutation run).

| platform.rs | function | mutations |
|---|---|---|
| 147:9 | `alive` | body → `true`; body → `false` |
| 155:16 | `alive` | `ok != 0` → `ok == 0` |
| 155:21 | `alive` | `&&` → `\|\|` |
| 155:29 | `alive` | `code == STILL_ACTIVE` → `!=` |
| 162:9 | `terminate` | body → `Ok(())` |
| 172:15 | `terminate` | `ok == 0` → `!=` |
| 182:9 | `process_identity` | body → `None`; → `Some("")`; → `Some("xyzzy")` |
| 193:19 | `process_identity` | `ok == 0` → `!=` |
| 203:9 | `detached_spawn` | body → `Ok(0)`; → `Ok(1)` |
| 215:46 | `detached_spawn` | `\|` → `&`; → `^` (creation flags) |
| 220:9 | `open_log` | body → `Ok(default)` |

Total: 16.

## B. supervisor.rs:161 — `while Instant::now() < deadline` → `<=` : boundary-equivalent

In `wait_dead`, `<` vs `<=` differ only when `Instant::now()` equals the
deadline EXACTLY (nanosecond resolution): the `<=` variant runs one extra
iteration (one `alive` check + one 100ms sleep) before exiting with the
same `false`, and can only return a different result if the process dies
inside that single extra check — a measure-zero instant no test can force
deterministically. Forcing a kill would require observing/injecting
`Instant::now()`, i.e. a contorted test against a non-property.
Equivalent mutant ⇒ residual, per the equivalent-mutant rule.

Line moved 152 → 161 when the pid-0 guard landed (campaign B commit);
same mutant, same reasoning.

Total: 1.