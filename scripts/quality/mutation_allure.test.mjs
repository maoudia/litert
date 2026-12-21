// Tests for mutation_allure.mjs — run with: node --test "scripts/quality/*.test.mjs"
//
// Fixture shape is the REAL cargo-mutants 27.1.0 `mutants.out/outcomes.json`
// (verified against a live bounded run on this repo):
//   top level: {cargo_mutants_version, caught, missed, timeout, unviable,
//               total_mutants, success, start_time, end_time, outcomes: [...]}
//   outcomes[]: {scenario: "Baseline" | {Mutant: {name, package, file,
//               function: {function_name, return_type, span}, span,
//               replacement, genre}}, summary, log_path, diff_path,
//               phase_results: [{phase, duration, process_status, argv}]}
//   summary values (SummaryOutcome, src/outcome.rs): Success, CaughtMutant,
//   MissedMutant, Unviable, Failure, Timeout.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./mutation_allure.mjs", import.meta.url));

function mutant(name, file, genre, line, summary) {
  return {
    scenario: {
      Mutant: {
        name,
        package: "lmkit-core",
        file,
        function: {
          function_name: "load",
          return_type: "-> Result<FileConfig, String>",
          span: { start: { line: 25, column: 1 }, end: { line: 31, column: 2 } },
        },
        span: { start: { line, column: 5 }, end: { line, column: 30 } },
        replacement: "false",
        genre,
      },
    },
    summary,
    log_path: `log/${name.replaceAll(/[^a-z0-9]+/gi, "_")}.log`,
    diff_path: null,
    phase_results: [
      { phase: "Build", duration: 1.5, process_status: "Success", argv: ["cargo", "test", "--no-run"] },
      { phase: "Test", duration: 1.0, process_status: summary === "CaughtMutant" ? { Failure: 101 } : "Success", argv: ["cargo", "test"] },
    ],
  };
}

// 3 caught, 1 missed, 1 timeout, 1 unviable + a baseline => score 3/5 = 0.6
const FIXTURE = {
  cargo_mutants_version: "27.1.0",
  caught: 3,
  missed: 1,
  timeout: 1,
  unviable: 1,
  total_mutants: 6,
  success: 0,
  start_time: "2026-12-21T03:53:43.262208Z",
  end_time: "2026-12-21T03:54:16.689784Z",
  outcomes: [
    {
      scenario: "Baseline",
      summary: "Success",
      log_path: "log/baseline.log",
      diff_path: null,
      phase_results: [],
    },
    mutant("crates/core/src/config.rs:22:5: replace path -> PathBuf with Default::default()", "crates/core/src/config.rs", "FnValue", 22, "CaughtMutant"),
    mutant("crates/core/src/config.rs:26:5: replace load with Ok(Default::default())", "crates/core/src/config.rs", "FnValue", 26, "CaughtMutant"),
    mutant("crates/core/src/config.rs:28:19: replace match guard with false in load", "crates/core/src/config.rs", "MatchArmGuard", 28, "CaughtMutant"),
    mutant("crates/core/src/config.rs:38:5: replace save with Ok(())", "crates/core/src/config.rs", "FnValue", 38, "MissedMutant"),
    mutant("crates/core/src/config.rs:40:9: replace == with != in save", "crates/core/src/config.rs", "BinaryOperator", 40, "Timeout"),
    mutant("crates/core/src/config.rs:9:9: replace x with y (build failure)", "crates/core/src/config.rs", "FnValue", 9, "Unviable"),
  ],
};

function run(doc, outDir, extra = []) {
  const dir = mkdtempSync(join(tmpdir(), "mutation-allure-"));
  const input = join(dir, "outcomes.json");
  writeFileSync(input, JSON.stringify(doc));
  try {
    return execFileSync(process.execPath, [SCRIPT, input, outDir, ...extra], {
      encoding: "utf8",
      cwd: dir,
    });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function results(outDir) {
  return readdirSync(outDir)
    .filter((f) => f.endsWith("-result.json"))
    .map((f) => JSON.parse(readFileSync(join(outDir, f), "utf8")));
}

test("each mutant outcome becomes a testcase: killed->passed, survived/timed_out->failed", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "mutation-allure-out-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const out = join(dir, "results");

  const stdout = run(FIXTURE, out);
  const all = results(out);

  // Unviable + baseline produce no testcases; the 5 executed mutants do.
  assert.equal(all.length, 5, "5 executed mutants => 5 results");
  const byName = Object.fromEntries(all.map((r) => [r.name, r]));

  const caught = all.filter((r) => r.name.includes("22:5") || r.name.includes("26:5") || r.name.includes("28:19"));
  assert.equal(caught.length, 3);
  for (const r of caught) assert.equal(r.status, "passed", `${r.name} killed => passed`);

  const missed = byName["crates/core/src/config.rs:38:5: replace save with Ok(())"];
  assert.equal(missed.status, "failed", "survived => failed");
  // Failure message carries the mutant's location/kind.
  assert.ok(missed.statusDetails.message.includes("crates/core/src/config.rs:38:5"), missed.statusDetails.message);
  assert.ok(missed.statusDetails.message.includes("FnValue"), "kind in message");
  assert.ok(missed.statusDetails.trace.includes("false"), "trace carries the replacement");

  const timedOut = byName["crates/core/src/config.rs:40:9: replace == with != in save"];
  assert.equal(timedOut.status, "failed", "timed out => failed");
  assert.ok(/timed?\s?-?out/i.test(timedOut.statusDetails.message), timedOut.statusDetails.message);

  // Minimum allure shape on every result.
  for (const r of all) {
    assert.match(r.uuid, /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
    assert.ok(r.historyId);
    assert.equal(r.stage, "finished");
    assert.ok(typeof r.start === "number" && typeof r.stop === "number" && r.stop >= r.start);
    const labels = Object.fromEntries(r.labels.map((l) => [l.name, l.value]));
    assert.equal(labels.suite, "mutation");
    assert.equal(labels.feature, "crates/core/src/config.rs");
  }

  // Score summary rides along as properties.
  const props = Object.fromEntries(all[0].properties.map((p) => [p.name, p.value]));
  assert.equal(props["mutation.score"], "0.6000");
  assert.equal(props["mutation.killed"], "3");
  assert.equal(props["mutation.survived"], "1");
  assert.equal(props["mutation.timed_out"], "1");

  // stdout summary mentions the score.
  assert.ok(stdout.includes("0.6"), stdout);
});

test("stable historyId per mutant across runs", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "mutation-allure-stable-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  run(FIXTURE, join(dir, "out1"));
  run(FIXTURE, join(dir, "out2"));
  const a = results(join(dir, "out1")).sort((x, y) => x.name.localeCompare(y.name));
  const b = results(join(dir, "out2")).sort((x, y) => x.name.localeCompare(y.name));
  assert.deepEqual(a.map((r) => r.historyId), b.map((r) => r.historyId));
  assert.notDeepEqual(a.map((r) => r.uuid), b.map((r) => r.uuid));
});

test("baseline-only outcomes => exit 0, no results, warns about empty scope", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "mutation-allure-empty-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const doc = { ...FIXTURE, caught: 0, missed: 0, timeout: 0, unviable: 0, total_mutants: 0, outcomes: [FIXTURE.outcomes[0]] };
  const stdout = run(doc, join(dir, "results"));
  assert.deepEqual(results(join(dir, "results")), []);
  assert.ok(/no scored mutants/i.test(stdout), stdout);
});

test("missing input file exits non-zero with a clear message", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "mutation-allure-missing-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  try {
    execFileSync(process.execPath, [SCRIPT, join(dir, "nope.json"), join(dir, "out")], { encoding: "utf8" });
    assert.fail("expected non-zero exit");
  } catch (e) {
    assert.notEqual(e.status, 0);
    assert.ok(/nope\.json/.test(e.stderr || e.stdout), `${e.stderr}${e.stdout}`);
  }
});
