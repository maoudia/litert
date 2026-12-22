#!/usr/bin/env node
// merge_mutations.mjs — merge cargo-mutants outcomes across platforms.
//
// Usage: node scripts/quality/merge_mutations.mjs <out1.json> <out2.json> [...] [-o <combined.json>]
//        (with no -o, the combined document is written to stdout)
//
// cargo-mutants mutates ONE platform's build per invocation. A
// #[cfg(windows)] mutant is only ever compiled on windows and a #[cfg(unix)]
// mutant only on unix, so a single-platform run marks the other platform's
// mutants Missed — not because the tests are weak, but because the mutated
// code is not compiled there at all. Merging the per-platform outcomes by
// mutant name (caught on ANY platform => caught) yields the true
// cross-platform mutation score; that is the number the floor ratchet should
// gate on once a windows mutation job exists.
//
// Merge rule per mutant (keyed by scenario.Mutant.name, which cargo-mutants
// derives from the source and so is identical across platforms):
//   CaughtMutant in any run        -> CaughtMutant   (killed somewhere)
//   else Timeout in any run        -> Timeout        (ran somewhere and hung)
//   else Unviable in any run       -> Unviable       (never built where compiled)
//   else MissedMutant in any run   -> MissedMutant   (scored, survived everywhere)
// The Unviable-over-Missed order is the cross-platform truth: a mutant whose
// replacement does not compile (e.g. `File: !Default`) fails the build on
// EVERY platform that compiles it — cargo-mutants calls that Unviable — while
// the platform that does NOT compile it (cfg-excluded) reports an inert
// MissedMutant with Build+Test success. Broken Rust fails wherever it is
// compiled, so an Unviable side proves compilation happened there and the
// Missed side is the inert one; Missed must not outrank it. (In this repo a
// genuine-Missed + Unviable pair would require a cfg-dependent type error —
// a defect the Unviable label still surfaces.) Baseline entries (no
// scenario.Mutant) carry through from the first input unchanged; the
// top-level totals are recomputed from the merged set.
//
// Exit codes: 0 on success; 1 on unreadable/invalid input or bad usage.
import { readFileSync, writeFileSync } from "node:fs";

const argv = process.argv.slice(2);
let outPath = null;
const inputs = [];
for (let i = 0; i < argv.length; i++) {
  if (argv[i] === "-o" || argv[i] === "--output") {
    outPath = argv[++i];
    if (outPath === undefined) {
      console.error("error: -o requires a path");
      process.exit(1);
    }
  } else {
    inputs.push(argv[i]);
  }
}
if (inputs.length < 2) {
  console.error(
    "usage: node merge_mutations.mjs <out1.json> <out2.json> [...] [-o <combined.json>]",
  );
  process.exit(1);
}

function readOutcomes(path) {
  let doc;
  try {
    doc = JSON.parse(readFileSync(path, "utf8"));
  } catch (e) {
    console.error(`error: cannot read ${path}: ${e.message}`);
    process.exit(1);
  }
  if (!Array.isArray(doc.outcomes)) {
    console.error(
      `error: ${path} has no "outcomes" array — pass cargo-mutants' mutants.out/outcomes.json`,
    );
    process.exit(1);
  }
  return doc;
}

const docs = inputs.map(readOutcomes);

// Worst-to-best ordering for a mutant seen with different outcomes across runs.
// Caught > Timeout > Unviable > Missed: a real run beats a build failure beats
// an inert pass (see the header comment for why Missed is last).
const RANK = { CaughtMutant: 4, Timeout: 3, Unviable: 2, MissedMutant: 1 };
function combine(summaries) {
  let best = null;
  for (const s of summaries) {
    if (!(s in RANK)) continue; // ignore unknown summaries
    if (best === null || RANK[s] > RANK[best]) best = s;
  }
  // No recognised outcome at all (e.g. only Unviable, or nothing) => Unviable.
  return best ?? "Unviable";
}

const merged = new Map(); // name -> { entries: [], summaries: [] }
let baseline = null;
let firstDoc = null;

for (const doc of docs) {
  if (firstDoc === null) firstDoc = doc;
  for (const o of doc.outcomes) {
    const m = o.scenario?.Mutant;
    if (!m?.name) {
      if (baseline === null) baseline = o; // carry the first baseline through
      continue;
    }
    let rec = merged.get(m.name);
    if (!rec) {
      rec = { entries: [], summaries: [] };
      merged.set(m.name, rec);
    }
    rec.entries.push(o);
    rec.summaries.push(o.summary);
  }
}

const outcomes = [];
if (baseline !== null) outcomes.push(baseline);
let caught = 0;
let missed = 0;
let timedOut = 0;
let unviable = 0;
for (const [, rec] of merged) {
  const summary = combine(rec.summaries);
  if (summary === "CaughtMutant") caught += 1;
  else if (summary === "MissedMutant") missed += 1;
  else if (summary === "Timeout") timedOut += 1;
  else unviable += 1;
  // Keep the entry from the run that decided the outcome, so phase_results
  // are the deciding run's evidence (e.g. the build failure of an Unviable).
  const chosen =
    rec.entries.find((e) => e.summary === summary) ?? rec.entries[0];
  outcomes.push({ ...chosen, summary });
}

const combined = {
  outcomes,
  total_mutants: merged.size,
  missed,
  caught,
  timeout: timedOut,
  unviable,
  success: 0,
  start_time: firstDoc?.start_time ?? null,
  end_time: firstDoc?.end_time ?? null,
  cargo_mutants_version: firstDoc?.cargo_mutants_version ?? null,
};

const json = JSON.stringify(combined, null, 2);
if (outPath === null) {
  process.stdout.write(json + "\n");
} else {
  writeFileSync(outPath, json);
  console.error(
    `merged ${inputs.length} outcome files -> ${outPath}: ` +
      `${caught} caught / ${combined.total_mutants} mutants ` +
      `(${missed} missed, ${timedOut} timeout, ${unviable} unviable)`,
  );
}