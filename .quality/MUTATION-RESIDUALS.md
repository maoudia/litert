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
configuration", never "this mutant is inconvenient". The one movement DOWN
(0.8702 → 0.8201, Ruling 8 below) is not a lowering of the gate: the estate
grew with new `cfg(windows)` product code that is unkillable on the ubuntu
runner, the caught count did not regress (114 → 114), and the ceiling moved
with the estate. The rule's protection — a killed mutant coming back fails
the ratchet — is fully intact at the new floor.

## Ceiling arithmetic

### Current ceiling — first CI mutation run (2026-12-21, Reports run 50881171952)

`cargo mutants --dir crates/core/src -j 4 --timeout 60`, cargo-mutants
27.1.0, ubuntu-latest (the CI mutation job's own environment — the
authoritative one), outcomes artifact of run 50881171952:

| | count |
|---|---|
| Mutants generated (estate) | 148 |
| Unviable (build failures — pre-existing, cfg-related) | 9 |
| Scored | 139 |
| **Caught** | **114** (unchanged from the local run — zero regressions) |
| Missed (= the residuals below) | 25 |
| Timeout | 0 |

**Score: 114/139 = 0.8201** — the floor re-armed at this score (Ruling 8).
The estate grew 140 → 148 with the M6 windows-coverage fix: the new
`imp::identity_from_query` (platform.rs, `#[cfg(windows)]`) contributed 8
mutants that are structurally unkillable on ubuntu (section C — same
mechanism as section A). Caught is unchanged, so nothing regressed; the
ceiling moved because the estate did.

### Historical — local verification run (2026-12-21, campaign B)

`cargo mutants --dir crates/core/src -j 4 --timeout 60`, cargo-mutants
27.1.0, local macOS (the run the 0.8702 floor was armed from):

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

**The ceiling is 0.8201, not 1.0** (moved from 0.8702 by Ruling 8 — estate
growth, not regression): the 25 residuals below cannot be killed by any test
in this configuration. Reaching 1.0 requires one of: a Windows mutation job
in CI (kills the 24), a product-code cfg-restructure of `platform::imp`, or
an `Instant` injection seam for the boundary case (not worth it — see B).
Until then, the floor stays at 0.8201 and the ratchet gates regressions
against it.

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

Line:col positions are against the current tree. The identity-restructure
(Ruling 8's fix wave) shifted four rows (`process_identity`'s operator
mutant, `detached_spawn` body + flags, `open_log` body) without changing
the imp block's mutant count (16).

| platform.rs | function | mutations |
|---|---|---|
| 147:9 | `alive` | body → `true`; body → `false` |
| 155:16 | `alive` | `ok != 0` → `ok == 0` |
| 155:21 | `alive` | `&&` → `\|\|` |
| 155:29 | `alive` | `code == STILL_ACTIVE` → `!=` |
| 162:9 | `terminate` | body → `Ok(())` |
| 172:15 | `terminate` | `ok == 0` → `!=` |
| 182:9 | `process_identity` | body → `None`; → `Some("")`; → `Some("xyzzy")` |
| 193:36 | `process_identity` | `ok != 0` → `==` (delegation call) |
| 213:9 | `detached_spawn` | body → `Ok(0)`; → `Ok(1)` |
| 225:46 | `detached_spawn` | `\|` → `&`; → `^` (creation flags) |
| 230:9 | `open_log` | body → `Ok(default)` |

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

## C. 8 mutants in `imp::identity_from_query` (platform.rs:206) — same mechanism as A

Added by the M6 windows-coverage fix (the testability restructure of the
windows `process_identity` failure arm): a `#[cfg(windows)]` pure fn whose
decision logic the windows unit tests kill natively — but which cargo-mutants
still mutates syntactically on the ubuntu runner, where the cfg excludes it
from the build exactly as in section A. Each mutant builds to a binary
identical to baseline; every test passes; each is a structurally
`MissedMutant` on ubuntu (CI outcomes artifact, run 50881171952:
`Build Success / Test Success`). Killed on Windows by the fix wave's
`#[cfg(all(test, windows))]` unit tests (None arm, len boundary, exact
content, over-capacity bound).

| platform.rs:206 | mutation |
|---|---|
| 206:9 | body → `None`; → `Some("xyzzy")`; → `Some(String::new())` |
| 206:12 | delete `!` (in `!ok`) |
| 206:16 | `\|\|` → `&&` |
| 206:23 | `>` → `<`; → `==`; → `>=` |

Total: 8. With section A's 16, the `#[cfg(windows)]` residual class is now
24 mutants; the ratchet ceiling absorbs all of them on ubuntu.

## Ruling 8 (2026-12-21): floor re-armed 0.8702 → 0.8201

The first CI mutation run (the authoritative environment) generated 148
mutants, not 140: the M6 windows-coverage fix added `identity_from_query`
(`cfg(windows)` product code, section C — 8 structurally unkillable mutants
on ubuntu). Caught stayed at 114 (zero regressions — every previously killed
mutant is still killed); the denominator grew with unkillable code, moving
the achievable ceiling from 114/131 = 0.8702 to 114/139 = 0.8201. The floor
was re-armed at the CI-verified ceiling. This is the residuals mechanism
working as designed — an estate change documented, justified, and ratcheted —
not a lowering of the gate: a future killed-mutant regression still fails
the ratchet at 0.8201.