#!/usr/bin/env node
// mutation_floor.mjs — mutation-score ratchet (floor check).
//
// Usage: node scripts/quality/mutation_floor.mjs <outcomes.json> [floor-file]
//
// Input: cargo-mutants' outcomes.json — same file mutation_allure.mjs
// consumes (schema documented in its header; verified against
// cargo-mutants 27.1.0).
//
// Score = killed/(killed+survived+timed_out), where killed=CaughtMutant,
// survived=MissedMutant, timed_out=Timeout (cargo-mutants' SummaryOutcome
// values). Unviable mutants (build failures) and the baseline are excluded —
// the same denominator cargo-mutants' own caught/missed/timeout counts use.
// Scores are compared and displayed rounded to 4 decimals, so committing a
// floor from this script's printed score can never false-regress on an
// identical rerun. If no mutants were scored (0 viable), the score is 0
// with a warning: against an existing floor that fails loudly (zero signal
// is a regression), and at bootstrap it commits a harmless floor of 0.
//
// Floor file: JSON {"score": <number>} — default .quality/mutation-floor.json
// relative to the cwd. Behaviour:
//   floor file absent  => print the score + bootstrap notice, exit 0
//   score >= floor     => exit 0
//   score <  floor     => print a regression message, exit 1
//   unreadable/invalid input or floor file => exit 1 with a message
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";

const [inputPath, floorArg] = process.argv.slice(2);
if (!inputPath) {
  console.error("usage: node mutation_floor.mjs <outcomes.json> [floor-file]");
  process.exit(1);
}
const floorPath = floorArg ?? join(".quality", "mutation-floor.json");

let doc;
try {
  doc = JSON.parse(readFileSync(inputPath, "utf8"));
} catch (e) {
  console.error(`error: cannot read ${inputPath}: ${e.message}`);
  process.exit(1);
}
if (!Array.isArray(doc.outcomes)) {
  console.error(
    `error: ${inputPath} has no "outcomes" array — pass cargo-mutants' mutants.out/outcomes.json`,
  );
  process.exit(1);
}

let killed = 0;
let survived = 0;
let timedOut = 0;
for (const o of doc.outcomes) {
  if (!o.scenario?.Mutant) continue; // baseline
  if (o.summary === "CaughtMutant") killed += 1;
  else if (o.summary === "MissedMutant") survived += 1;
  else if (o.summary === "Timeout") timedOut += 1;
}

const denom = killed + survived + timedOut;
const round4 = (x) => Math.round(x * 10000) / 10000;
const score = denom === 0 ? 0 : round4(killed / denom);
const scoreStr = score.toFixed(4);
console.log(`mutation score: ${scoreStr} (${killed}/${denom} scored mutants killed)`);
if (denom === 0) {
  console.log("warning: no scored mutants — check the cargo-mutants scope/filters");
}

if (!existsSync(floorPath)) {
  console.log(
    `NO FLOOR — first score ${scoreStr}; commit ${floorPath} to activate the ratchet`,
  );
  process.exit(0);
}

let floor;
try {
  const parsed = JSON.parse(readFileSync(floorPath, "utf8"));
  if (
    parsed === null ||
    typeof parsed !== "object" ||
    typeof parsed.score !== "number" ||
    !Number.isFinite(parsed.score)
  ) {
    throw new Error('expected {"score": <number>}');
  }
  floor = round4(parsed.score);
} catch (e) {
  console.error(`error: invalid floor file ${floorPath}: ${e.message}`);
  process.exit(1);
}
const floorStr = floor.toFixed(4);

if (score >= floor) {
  console.log(`OK: mutation score ${scoreStr} >= floor ${floorStr}`);
  process.exit(0);
}
console.error(
  `MUTATION REGRESSION: score ${scoreStr} < floor ${floorStr} — ` +
    `mutants the tests used to catch now survive; fix the tests, or if the ` +
    `drop is intentional, commit the new score to ${floorPath}`,
);
process.exit(1);
