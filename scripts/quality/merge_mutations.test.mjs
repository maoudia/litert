// Tests for merge_mutations.mjs — run with: node --test "scripts/quality/*.test.mjs"
//
// The fixtures mirror cargo-mutants' outcomes.json shape (an "outcomes" array
// whose mutant entries carry scenario.Mutant.name + a SummaryOutcome string).
// The merge keys mutants by name and folds each mutant's per-run outcomes with
// CaughtMutant > Timeout > Unviable > MissedMutant, so a mutant killed on ONE
// platform counts as caught — the whole point of the cross-platform merge.
// Unviable outranks Missed because a replacement that does not compile fails
// the build wherever the code IS compiled (Unviable there), while the
// cfg-excluding platform reports an inert MissedMutant — the Missed side is
// noise, not a survivor.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const SCRIPT = join(HERE, "merge_mutations.mjs");

function writeDoc(dir, name, entries) {
  const outcomes = entries.map((e) =>
    e.baseline
      ? { scenario: "Baseline", summary: "Success" }
      : {
          scenario: { Mutant: { name: e.name, package: "lmkit-core" } },
          summary: e.summary,
        },
  );
  const p = join(dir, name);
  writeFileSync(p, JSON.stringify({ outcomes }));
  return p;
}

function runStdout(args) {
  return execFileSync(process.execPath, [SCRIPT, ...args], { encoding: "utf8" });
}

function mutantOf(doc, name) {
  return doc.outcomes.find((o) => o.scenario?.Mutant?.name === name);
}

test("caught on windows + missed on ubuntu merges to caught", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [
      { name: "platform.rs:147:9: replace alive -> bool with true", summary: "MissedMutant" },
    ]);
    const w = writeDoc(dir, "w.json", [
      { name: "platform.rs:147:9: replace alive -> bool with true", summary: "CaughtMutant" },
    ]);
    const doc = JSON.parse(runStdout([u, w]));
    assert.equal(
      mutantOf(doc, "platform.rs:147:9: replace alive -> bool with true").summary,
      "CaughtMutant",
    );
    assert.equal(doc.caught, 1);
    assert.equal(doc.missed, 0);
    assert.equal(doc.total_mutants, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("missed on every platform stays missed (the residual case)", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [
      { name: "supervisor.rs:161:26: replace < with <=", summary: "MissedMutant" },
    ]);
    const w = writeDoc(dir, "w.json", [
      { name: "supervisor.rs:161:26: replace < with <=", summary: "MissedMutant" },
    ]);
    const doc = JSON.parse(runStdout([u, w]));
    assert.equal(
      mutantOf(doc, "supervisor.rs:161:26: replace < with <=").summary,
      "MissedMutant",
    );
    assert.equal(doc.missed, 1);
    assert.equal(doc.caught, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("unviable on every platform stays unviable (never scored)", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [
      { name: "logs.rs:52:5: replace open with X", summary: "Unviable" },
    ]);
    const w = writeDoc(dir, "w.json", [
      { name: "logs.rs:52:5: replace open with X", summary: "Unviable" },
    ]);
    const doc = JSON.parse(runStdout([u, w]));
    assert.equal(mutantOf(doc, "logs.rs:52:5: replace open with X").summary, "Unviable");
    assert.equal(doc.unviable, 1);
    assert.equal(doc.caught, 0);
    assert.equal(doc.missed, 0);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("caught on one platform beats unviable on the other", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [
      { name: "x.rs:1:1: m", summary: "Unviable" },
    ]);
    const w = writeDoc(dir, "w.json", [
      { name: "x.rs:1:1: m", summary: "CaughtMutant" },
    ]);
    const doc = JSON.parse(runStdout([u, w]));
    assert.equal(mutantOf(doc, "x.rs:1:1: m").summary, "CaughtMutant");
    assert.equal(doc.unviable, 0);
    assert.equal(doc.caught, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("unviable beats the inert missed of the cfg-excluding platform", () => {
  // The real cross-platform case: platform.rs:122:9's `Ok(Default::default())`
  // replacement does not compile (File: !Default) where open_log IS compiled
  // (Unviable, build failure), while the other platform excludes the code by
  // cfg and reports an inert MissedMutant. The mutant never ran anywhere —
  // it must not be scored as a survivor.
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [
      {
        name: "platform.rs:122:9: replace imp::open_log with Ok(Default::default())",
        summary: "Unviable",
      },
    ]);
    const w = writeDoc(dir, "w.json", [
      {
        name: "platform.rs:122:9: replace imp::open_log with Ok(Default::default())",
        summary: "MissedMutant",
      },
    ]);
    const doc = JSON.parse(runStdout([u, w]));
    assert.equal(
      mutantOf(doc, "platform.rs:122:9: replace imp::open_log with Ok(Default::default())")
        .summary,
      "Unviable",
    );
    assert.equal(doc.missed, 0);
    assert.equal(doc.unviable, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("a mutant present in only one run keeps that run's outcome", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [
      { name: "only-ubuntu.rs:1:1: m", summary: "CaughtMutant" },
    ]);
    const w = writeDoc(dir, "w.json", []); // windows generated no such mutant
    const doc = JSON.parse(runStdout([u, w]));
    assert.equal(mutantOf(doc, "only-ubuntu.rs:1:1: m").summary, "CaughtMutant");
    assert.equal(doc.total_mutants, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("totals are recomputed across a mixed estate", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    // ubuntu: A caught, B missed, C unviable. windows: A caught, B missed, C caught.
    const u = writeDoc(dir, "u.json", [
      { baseline: true },
      { name: "A", summary: "CaughtMutant" },
      { name: "B", summary: "MissedMutant" },
      { name: "C", summary: "Unviable" },
    ]);
    const w = writeDoc(dir, "w.json", [
      { baseline: true },
      { name: "A", summary: "CaughtMutant" },
      { name: "B", summary: "MissedMutant" },
      { name: "C", summary: "CaughtMutant" },
    ]);
    const doc = JSON.parse(runStdout([u, w]));
    // A caught (both), B missed (both), C caught (windows beats ubuntu-unviable)
    assert.equal(doc.caught, 2);
    assert.equal(doc.missed, 1);
    assert.equal(doc.unviable, 0);
    assert.equal(doc.timeout, 0);
    assert.equal(doc.total_mutants, 3);
    // baseline carried through exactly once, and it is not counted as a mutant
    assert.equal(doc.outcomes.filter((o) => !o.scenario?.Mutant).length, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("-o writes the combined document to a file", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [{ name: "A", summary: "MissedMutant" }]);
    const w = writeDoc(dir, "w.json", [{ name: "A", summary: "CaughtMutant" }]);
    const out = join(dir, "combined.json");
    const r = spawnSync(process.execPath, [SCRIPT, u, w, "-o", out], {
      encoding: "utf8",
    });
    assert.equal(r.status, 0, r.stderr);
    const doc = JSON.parse(readFileSync(out, "utf8"));
    assert.equal(mutantOf(doc, "A").summary, "CaughtMutant");
    assert.match(r.stderr, /merged 2 outcome files/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("fewer than two inputs is a usage error (exit 1)", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [{ name: "A", summary: "CaughtMutant" }]);
    const r = spawnSync(process.execPath, [SCRIPT, u], { encoding: "utf8" });
    assert.equal(r.status, 1);
    assert.match(r.stderr, /usage:/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("an unreadable input file is an error (exit 1)", () => {
  const dir = mkdtempSync(join(tmpdir(), "mm-"));
  try {
    const u = writeDoc(dir, "u.json", [{ name: "A", summary: "CaughtMutant" }]);
    const r = spawnSync(
      process.execPath,
      [SCRIPT, u, join(dir, "does-not-exist.json")],
      { encoding: "utf8" },
    );
    assert.equal(r.status, 1);
    assert.match(r.stderr, /cannot read/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});