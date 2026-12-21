// Tests for mutation_floor.mjs — run with: node --test "scripts/quality/*.test.mjs"
//
// Input schema: the REAL cargo-mutants 27.1.0 mutants.out/outcomes.json
// (see mutation_allure.test.mjs for the shape note).
// Score = killed / (killed + survived + timed_out) over cargo-mutants
// SummaryOutcome values: killed=CaughtMutant, survived=MissedMutant,
// timed_out=Timeout. Unviable (build failures) and the baseline are excluded.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  mkdtempSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SCRIPT = fileURLToPath(new URL("./mutation_floor.mjs", import.meta.url));

function mutant(summary) {
  return {
    scenario: {
      Mutant: {
        name: `crates/core/src/config.rs:2:${summary}: mutant`,
        package: "lmkit-core",
        file: "crates/core/src/config.rs",
        replacement: "false",
        genre: "FnValue",
      },
    },
    summary,
  };
}

// 3 caught, 1 missed, 1 timeout, 1 unviable => score 3/5 = 0.6
const FIXTURE = {
  cargo_mutants_version: "27.1.0",
  caught: 3,
  missed: 1,
  timeout: 1,
  unviable: 1,
  total_mutants: 6,
  outcomes: [
    { scenario: "Baseline", summary: "Success" },
    mutant("CaughtMutant"),
    mutant("CaughtMutant"),
    mutant("CaughtMutant"),
    mutant("MissedMutant"),
    mutant("Timeout"),
    mutant("Unviable"),
  ],
};

function setup(t, doc = FIXTURE) {
  const dir = mkdtempSync(join(tmpdir(), "mutation-floor-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const input = join(dir, "outcomes.json");
  writeFileSync(input, JSON.stringify(doc));
  return { dir, input };
}

function runFloor(input, args = [], cwd) {
  try {
    const stdout = execFileSync(process.execPath, [SCRIPT, input, ...args], {
      encoding: "utf8",
      cwd,
    });
    return { status: 0, stdout, stderr: "" };
  } catch (e) {
    return { status: e.status ?? 1, stdout: e.stdout ?? "", stderr: e.stderr ?? "" };
  }
}

test("no floor file => exit 0 + bootstrap notice with the first score", (t) => {
  const { dir, input } = setup(t);
  // cwd has no .quality/mutation-floor.json
  const r = runFloor(input, [], dir);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /0\.6/, `score printed: ${r.stdout}`);
  assert.match(r.stdout, /NO FLOOR/);
  assert.match(r.stdout, /commit \.quality\/mutation-floor\.json to activate the ratchet/);
});

test("explicit floor path that does not exist also bootstraps", (t) => {
  const { dir, input } = setup(t);
  const r = runFloor(input, [join(dir, ".quality", "mutation-floor.json")], dir);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /NO FLOOR/);
});

test("score >= floor => exit 0 (inclusive)", (t) => {
  const { dir, input } = setup(t);
  const floor = join(dir, "floor.json");
  writeFileSync(floor, JSON.stringify({ score: 0.6 }));
  const r = runFloor(input, [floor], dir);
  assert.equal(r.status, 0, `${r.stdout}${r.stderr}`);
  assert.match(r.stdout, /0\.6/);

  // Lower floor also passes.
  writeFileSync(floor, JSON.stringify({ score: 0.5 }));
  assert.equal(runFloor(input, [floor], dir).status, 0);
});

test("score < floor => exit 1 with a clear regression message", (t) => {
  const { dir, input } = setup(t);
  const floor = join(dir, "floor.json");
  writeFileSync(floor, JSON.stringify({ score: 0.7 }));
  const r = runFloor(input, [floor], dir);
  assert.equal(r.status, 1);
  const out = r.stdout + r.stderr;
  assert.match(out, /REGRESSION/i, out);
  assert.match(out, /0\.6/, out);
  assert.match(out, /0\.7/, out);
});

test("default floor location is .quality/mutation-floor.json under cwd", (t) => {
  const { dir, input } = setup(t);
  mkdirSync(join(dir, ".quality"));
  const floor = join(dir, ".quality", "mutation-floor.json");
  writeFileSync(floor, JSON.stringify({ score: 0.9 }));
  const r = runFloor(input, [], dir); // no explicit arg => default path
  assert.equal(r.status, 1);
  assert.match(r.stdout + r.stderr, /REGRESSION/i);
});

test("improving past the floor passes; float rounding does not cause false regressions", (t) => {
  // 2 killed, 0 missed, 0 timed_out => 1.0; floor 1.0 must pass exactly.
  const doc = { ...FIXTURE, caught: 2, missed: 0, timeout: 0, unviable: 0, outcomes: FIXTURE.outcomes.slice(0, 3) };
  const { dir, input } = setup(t, doc);
  const floor = join(dir, "floor.json");
  writeFileSync(floor, JSON.stringify({ score: 1 }));
  assert.equal(runFloor(input, [floor], dir).status, 0);

  // 2 caught + 1 missed => 2/3 = 0.666...; a floor stored as the printed
  // 4-digit 0.6667 must NOT regress on the next identical run.
  const doc23 = {
    ...FIXTURE,
    caught: 2,
    missed: 1,
    timeout: 0,
    unviable: 0,
    // baseline + 2 caught + the MissedMutant (index 4)
    outcomes: [FIXTURE.outcomes[0], FIXTURE.outcomes[1], FIXTURE.outcomes[2], FIXTURE.outcomes[4]],
  };
  const { dir: d2, input: i2 } = setup(t, doc23);
  const f2 = join(d2, "floor.json");
  writeFileSync(f2, JSON.stringify({ score: 0.6667 }));
  const r = runFloor(i2, [f2], d2);
  assert.equal(r.status, 0, `${r.stdout}${r.stderr}`);
});

test("no scored mutants (0 viable) => exit 0 with a warning, score treated as 0", (t) => {
  const doc = { ...FIXTURE, caught: 0, missed: 0, timeout: 0, unviable: 2, outcomes: [FIXTURE.outcomes[0], mutant("Unviable")] };
  const { dir, input } = setup(t, doc);
  const r = runFloor(input, [], dir);
  assert.equal(r.status, 0, `${r.stdout}${r.stderr}`);
  assert.match(r.stdout, /no scored mutants/i, r.stdout);
});

test("invalid floor file => exit 1 with a clear message", (t) => {
  const { dir, input } = setup(t);
  const floor = join(dir, "floor.json");
  writeFileSync(floor, "{not json");
  const r = runFloor(input, [floor], dir);
  assert.equal(r.status, 1);
  assert.match(r.stdout + r.stderr, /floor/i);
});
