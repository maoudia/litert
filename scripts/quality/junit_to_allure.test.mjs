// Tests for junit_to_allure.mjs — run with: node --test "scripts/quality/*.test.mjs"
//
// The fixture mirrors the JUnit XML that `cargo nextest run --junit` emits:
// a <testsuites> root, one <testsuite> per test binary/crate, <testcase>
// children that are self-closing when passed and carry <failure>/<skipped>
// children otherwise.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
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

const SCRIPT = fileURLToPath(new URL("./junit_to_allure.mjs", import.meta.url));

const FIXTURE = `<?xml version="1.0" encoding="UTF-8"?>
<!-- nextest-style junit -->
<testsuites>
  <testsuite name="lmkit-core" tests="3" failures="1" errors="0" skipped="1" time="0.500" timestamp="2026-12-21T09:00:00">
    <testcase name="config::tests::load_ok" classname="lmkit-core" time="0.001"/>
    <testcase name="config::tests::load_bad" classname="lmkit-core" time="0.002">
      <failure message="assertion \`left == right\` failed">thread &#39;main&#39; panicked: left != right &amp;&amp; done</failure>
    </testcase>
    <testcase name="net::tests::ignored_one" classname="lmkit-core" time="0">
      <skipped message="todo: needs network"/>
    </testcase>
  </testsuite>
</testsuites>
`;

// Edge fixture: bare <testsuite> root (maven style), CDATA failure text,
// and an <error> element (suite-level error maps to failed).
const EDGE_FIXTURE = `<?xml version="1.0" encoding="UTF-8"?>
<testsuite name="edge-bin" tests="2" failures="1" errors="1" skipped="0" time="0.100">
  <testcase name="alpha::tests::boom" classname="edge-bin" time="0.001">
    <failure message="kaboom"><![CDATA[raw <text> & "stuff"]]></failure>
  </testcase>
  <testcase name="beta::tests::explode" classname="edge-bin" time="0.001">
    <error message="harness blew up">no such test binary</error>
  </testcase>
</testsuite>
`;

function run(junit, outDir) {
  return execFileSync(process.execPath, [SCRIPT, junit, outDir], {
    encoding: "utf8",
  });
}

function results(outDir) {
  return readdirSync(outDir)
    .filter((f) => f.endsWith("-result.json"))
    .map((f) => JSON.parse(readFileSync(join(outDir, f), "utf8")));
}

test("converts a nextest junit: pass/fail/skip map to allure statuses", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "junit-allure-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const junit = join(dir, "junit.xml");
  const out = join(dir, "results");
  writeFileSync(junit, FIXTURE);

  run(junit, out);

  const all = results(out);
  assert.equal(all.length, 3, "one result.json per testcase");

  const byName = Object.fromEntries(all.map((r) => [r.name, r]));
  const passed = byName["config::tests::load_ok"];
  const failed = byName["config::tests::load_bad"];
  const skipped = byName["net::tests::ignored_one"];

  // Every result carries the minimum allure shape.
  for (const r of all) {
    assert.match(r.uuid, /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/);
    assert.ok(typeof r.historyId === "string" && r.historyId.length > 0);
    assert.equal(r.stage, "finished");
    assert.equal(typeof r.start, "number");
    assert.equal(typeof r.stop, "number");
    assert.ok(r.stop >= r.start, "stop >= start");
    const labels = Object.fromEntries(r.labels.map((l) => [l.name, l.value]));
    assert.equal(labels.suite, "lmkit-core");
    assert.equal(labels.feature, r.name.split("::")[0], "feature = first :: segment");
    assert.ok(Array.isArray(r.labels));
  }

  // Statuses.
  assert.equal(passed.status, "passed");
  assert.equal(failed.status, "failed");
  assert.equal(skipped.status, "skipped");

  // fullName identifies the test across suites.
  assert.ok(failed.fullName.includes("config::tests::load_bad"));
  assert.ok(failed.fullName.includes("lmkit-core"));

  // Failure carries message + trace, entities decoded.
  assert.ok(failed.statusDetails, "failed result has statusDetails");
  assert.ok(
    failed.statusDetails.message.includes("assertion `left == right` failed"),
    `message: ${failed.statusDetails.message}`,
  );
  assert.ok(failed.statusDetails.trace.includes("left != right && done"));

  // Skipped carries its message when present.
  assert.ok(skipped.statusDetails?.message?.includes("needs network"));

  // Counts: exactly one of each.
  const counts = { passed: 0, failed: 0, skipped: 0 };
  for (const r of all) counts[r.status] += 1;
  assert.deepEqual(counts, { passed: 1, failed: 1, skipped: 1 });
});

test("edge junit: bare testsuite root, CDATA text, <error> maps to failed", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "junit-allure-edge-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const junit = join(dir, "junit.xml");
  const out = join(dir, "results");
  writeFileSync(junit, EDGE_FIXTURE);

  run(junit, out);

  const all = results(out);
  assert.equal(all.length, 2);
  const byName = Object.fromEntries(all.map((r) => [r.name, r]));
  assert.equal(byName["alpha::tests::boom"].status, "failed");
  assert.ok(byName["alpha::tests::boom"].statusDetails.message.includes("kaboom"));
  assert.ok(byName["alpha::tests::boom"].statusDetails.trace.includes('raw <text> & "stuff"'));
  assert.equal(byName["beta::tests::explode"].status, "failed");
  assert.ok(byName["beta::tests::explode"].statusDetails.message.includes("harness blew up"));
});

test("historyId is stable across runs; uuid is not", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "junit-allure-stable-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const junit = join(dir, "junit.xml");
  writeFileSync(junit, FIXTURE);
  run(junit, join(dir, "out1"));
  run(junit, join(dir, "out2"));

  const a = results(join(dir, "out1")).sort((x, y) => x.name.localeCompare(y.name));
  const b = results(join(dir, "out2")).sort((x, y) => x.name.localeCompare(y.name));
  assert.deepEqual(
    a.map((r) => r.historyId),
    b.map((r) => r.historyId),
    "historyId stable (allure history across runs)",
  );
  assert.notDeepEqual(
    a.map((r) => r.uuid),
    b.map((r) => r.uuid),
    "uuid fresh per run",
  );
});

test("creates the out dir and exits 0 on an empty (no testcase) junit", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "junit-allure-empty-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const junit = join(dir, "junit.xml");
  const out = join(dir, "nested", "results");
  writeFileSync(junit, `<?xml version="1.0"?>\n<testsuites><testsuite name="x" tests="0" time="0"/></testsuites>\n`);

  run(junit, out); // must not throw => exit 0
  assert.deepEqual(results(out), []);
});

test("malformed XML: exits 1 with an error message, no stack trace", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "junit-allure-bad-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const junit = join(dir, "junit.xml");
  // Truncated mid-CDATA: the parser must reject it, not hang or half-write.
  writeFileSync(
    junit,
    `<?xml version="1.0"?>\n<testsuites><testsuite name="x"><testcase name="a"><![CDATA[unclosed`,
  );

  const r = spawnSync(process.execPath, [SCRIPT, junit, join(dir, "out")], {
    encoding: "utf8",
  });
  assert.equal(r.status, 1, "non-zero exit on malformed XML");
  assert.match(r.stderr, /error: cannot parse .*junit\.xml: unterminated CDATA/);
  assert.doesNotMatch(r.stderr + r.stdout, /at \S+\.mjs:\d+/, "no stack trace");
});
