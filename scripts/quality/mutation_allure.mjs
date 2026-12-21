#!/usr/bin/env node
// mutation_allure.mjs — convert cargo-mutants results to Allure result files.
//
// Usage: node scripts/quality/mutation_allure.mjs <outcomes.json> <out-dir>
//
// Input: cargo-mutants' JSON results file — the `outcomes.json` inside the
// `-o <dir>/mutants.out/` output directory. Schema verified against
// cargo-mutants 27.1.0 (live bounded run on this repo + src/outcome.rs):
//
//   { cargo_mutants_version, caught, missed, timeout, unviable,
//     total_mutants, success, start_time, end_time,
//     outcomes: [ {
//         scenario: "Baseline" | { Mutant: {
//           name,        // "file:line:col: replace X with Y in fn"
//           package, file, genre, replacement,
//           function: { function_name, return_type, span },
//           span: { start: {line, column}, end: {...} } } },
//         summary,       // SummaryOutcome (src/outcome.rs): Success |
//                        //   CaughtMutant | MissedMutant | Unviable |
//                        //   Failure | Timeout
//         log_path, diff_path,
//         phase_results: [ { phase, duration, process_status, argv } ]
//     } ] }
//
// Mapping — each executed mutant becomes one Allure testcase:
//   CaughtMutant (killed)    => passed
//   MissedMutant (survived)  => failed, message = the mutant's location/kind
//   Timeout    (timed out)   => failed, message = the mutant's location/kind
//   Unviable (build failure) => no testcase; baseline => no testcase.
//
// Score = killed/(killed+survived+timed_out), matching cargo-mutants' own
// caught/missed/timeout counting (unviable excluded). The score summary
// rides on every result as properties (mutation.score, mutation.killed, ...)
// and in the stdout summary. Labels: suite = "mutation", feature = the
// mutant's file. historyId = sha256 of the mutant's full name, so Allure
// history tracks a mutant flipping failed -> passed across runs.
//
// Exit 0 on success; exit 1 with a message on unreadable/invalid input.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createHash, randomUUID } from "node:crypto";
import { join } from "node:path";

const [inputPath, outDir] = process.argv.slice(2);
if (!inputPath || !outDir) {
  console.error("usage: node mutation_allure.mjs <outcomes.json> <out-dir>");
  process.exit(1);
}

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
let unviable = 0;
let unattributed = 0;
const mutants = [];
for (const o of doc.outcomes) {
  const m = o.scenario?.Mutant;
  if (!m) continue; // baseline scenario
  switch (o.summary) {
    case "CaughtMutant":
      killed += 1;
      mutants.push({ m, o, status: "passed" });
      break;
    case "MissedMutant":
      survived += 1;
      mutants.push({ m, o, status: "failed" });
      break;
    case "Timeout":
      timedOut += 1;
      mutants.push({ m, o, status: "failed" });
      break;
    case "Unviable":
      unviable += 1;
      break;
    default:
      // Success/Failure on a mutant: unattributed by cargo-mutants; skip.
      unattributed += 1;
  }
}

const denom = killed + survived + timedOut;
const score = denom === 0 ? 0 : killed / denom;
const scoreStr = score.toFixed(4);
const properties = [
  { name: "mutation.score", value: scoreStr },
  { name: "mutation.killed", value: String(killed) },
  { name: "mutation.survived", value: String(survived) },
  { name: "mutation.timed_out", value: String(timedOut) },
  { name: "mutation.unviable", value: String(unviable) },
];

const results = mutants.map(({ m, o, status }) => {
  const name = m.name ?? "unknown mutant";
  const fullName = `mutation.${name}`;
  const failed = status === "failed";
  const durationMs = (o.phase_results ?? []).reduce((a, p) => a + (p.duration ?? 0), 0) * 1000;
  const stop = Date.now();
  return {
    uuid: randomUUID(),
    historyId: createHash("sha256").update(fullName).digest("hex"),
    name,
    fullName,
    status,
    stage: "finished",
    start: stop - Math.round(durationMs),
    stop,
    labels: [
      { name: "suite", value: "mutation" },
      { name: "feature", value: m.file ?? "general" },
    ],
    properties,
    ...(failed
      ? {
          statusDetails: {
            message:
              `${o.summary === "Timeout" ? "timed-out mutant" : "survived mutant"}` +
              `${m.genre ? ` [${m.genre}]` : ""}: ${name}`,
            trace:
              `genre: ${m.genre ?? "?"}\n` +
              `replacement: ${m.replacement ?? "?"}\n` +
              `function: ${m.function?.function_name ?? "?"}\n` +
              `log: ${o.log_path ?? "-"}`,
          },
        }
      : {}),
  };
});

mkdirSync(outDir, { recursive: true });
for (const r of results) {
  writeFileSync(join(outDir, `${r.uuid}-result.json`), JSON.stringify(r, null, 2) + "\n");
}

console.log(
  `mutation -> allure: ${killed} killed, ${survived} survived, ${timedOut} timed out, ` +
    `${unviable} unviable; score ${scoreStr} (${killed}/${denom}); ` +
    `wrote ${results.length} results to ${outDir}`,
);
if (denom === 0) {
  console.log("warning: no scored mutants — check the cargo-mutants scope/filters");
}
if (unattributed > 0) {
  console.log(`note: ${unattributed} mutant outcome(s) unattributed (Success/Failure), skipped`);
}
