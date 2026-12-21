#!/usr/bin/env node
// junit_to_allure.mjs — convert a JUnit XML report to Allure result files.
//
// Usage: node scripts/quality/junit_to_allure.mjs <junit.xml> <out-dir>
//
// Writes one <uuid>-result.json per <testcase> into <out-dir> (created if
// missing) and exits 0. Zero runtime dependencies: the XML is parsed by the
// small tokenizer below (Jenkins/JUnit subset: elements, attributes, text,
// comments, CDATA, processing instructions).
//
// Status mapping: a <failure> or <error> child => failed, a <skipped> child
// => skipped, otherwise passed. (nextest flaky retries emit <flakyFailure>
// which is deliberately not treated as a failure.) The failure message is
// the element's message attribute when present (older JUnit dialects);
// current nextest emits <failure type="...">text</failure>, so the first
// text line is used instead.
//
// Allure mapping: suite label = enclosing <testsuite> name; feature label =
// the testcase name's first "::" segment (module), else "general";
// fullName = "<classname>.<name>"; historyId = sha256(fullName), stable per
// test identity — cross-run Trends carry the previous report's history
// forward: reports.yml fetches the deployed history.jsonl into
// allure-results/history/ before `allure generate` (wired up in the estate
// batch); uuid is fresh per result. start/stop are conversion-time
// milliseconds — JUnit only carries per-test durations, so
// durations are preserved (stop - start = time attribute) but absolute
// times cluster at conversion.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createHash, randomUUID } from "node:crypto";
import { join } from "node:path";

const [junitPath, outDir] = process.argv.slice(2);
if (!junitPath || !outDir) {
  console.error("usage: node junit_to_allure.mjs <junit.xml> <out-dir>");
  process.exit(1);
}

// --- tiny XML parser -------------------------------------------------------

const NAMED_ENTITIES = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };

function decodeEntities(s) {
  return s.replace(/&(#x[0-9a-fA-F]+|#\d+|amp|lt|gt|quot|apos);/g, (m, e) => {
    if (e[0] === "#") {
      const code =
        e[1] === "x" || e[1] === "X" ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
      return String.fromCodePoint(code);
    }
    return NAMED_ENTITIES[e];
  });
}

function parseXml(text) {
  const root = { name: "#root", attrs: {}, children: [], text: "" };
  const stack = [root];
  const top = () => stack[stack.length - 1];
  let i = 0;
  while (i < text.length) {
    const lt = text.indexOf("<", i);
    if (lt === -1) {
      top().text += decodeEntities(text.slice(i));
      break;
    }
    if (lt > i) top().text += decodeEntities(text.slice(i, lt));
    if (text.startsWith("<!--", lt)) {
      const end = text.indexOf("-->", lt);
      if (end === -1) throw new Error("unterminated comment");
      i = end + 3;
    } else if (text.startsWith("<![CDATA[", lt)) {
      const end = text.indexOf("]]>", lt);
      if (end === -1) throw new Error("unterminated CDATA");
      top().text += text.slice(lt + 9, end); // CDATA is raw, not entity-decoded
      i = end + 3;
    } else if (text.startsWith("<?", lt)) {
      const end = text.indexOf("?>", lt);
      if (end === -1) throw new Error("unterminated processing instruction");
      i = end + 2;
    } else if (text.startsWith("</", lt)) {
      const end = text.indexOf(">", lt);
      if (end === -1) throw new Error("unterminated close tag");
      const name = text.slice(lt + 2, end).trim();
      if (top().name !== name) {
        throw new Error(`mismatched close tag </${name}> (open: <${top().name}>)`);
      }
      stack.pop();
      i = end + 1;
    } else {
      let j = lt + 1;
      const nameMatch = /^[_a-zA-Z:_][-._a-zA-Z0-9]*/.exec(text.slice(j));
      if (!nameMatch) throw new Error(`malformed tag at offset ${lt}`);
      const name = nameMatch[0];
      j += name.length;
      const attrs = {};
      let selfClose = false;
      while (j < text.length) {
        while (j < text.length && /\s/.test(text[j])) j++;
        if (text[j] === ">") {
          j++;
          break;
        }
        if (text[j] === "/" && text[j + 1] === ">") {
          selfClose = true;
          j += 2;
          break;
        }
        const attrMatch = /^([^\s=/>]+)(\s*=\s*("([^"]*)"|'([^']*)'))?/.exec(text.slice(j));
        if (!attrMatch) {
          throw new Error(`malformed attribute in <${name}> at offset ${j}`);
        }
        attrs[attrMatch[1]] = decodeEntities(attrMatch[4] ?? attrMatch[5] ?? "");
        j += attrMatch[0].length;
      }
      const node = { name, attrs, children: [], text: "" };
      top().children.push(node);
      if (!selfClose) stack.push(node);
      i = j;
    }
  }
  if (stack.length !== 1) throw new Error(`unclosed tag <${top().name}>`);
  return root;
}

// --- JUnit -> Allure -------------------------------------------------------

function collectTestCases(node, suiteName, out) {
  if (node.name === "testsuite") suiteName = node.attrs.name ?? suiteName;
  if (node.name === "testcase") {
    out.push({ node, suiteName });
    return;
  }
  for (const c of node.children) collectTestCases(c, suiteName, out);
}

const child = (node, name) => node.children.find((c) => c.name === name);

let xml;
try {
  xml = readFileSync(junitPath, "utf8");
} catch (e) {
  console.error(`error: cannot read ${junitPath}: ${e.message}`);
  process.exit(1);
}

let tree;
try {
  tree = parseXml(xml);
} catch (e) {
  console.error(`error: cannot parse ${junitPath}: ${e.message}`);
  process.exit(1);
}

const testCases = [];
collectTestCases(tree, null, testCases);

const counts = { passed: 0, failed: 0, skipped: 0 };
const results = testCases.map(({ node, suiteName }) => {
  const name = node.attrs.name ?? "";
  const classname = node.attrs.classname ?? suiteName ?? "";
  const timeSec = Number.parseFloat(node.attrs.time ?? "0") || 0;
  const failure = child(node, "failure") ?? child(node, "error");
  const skippedEl = child(node, "skipped");

  let status = "passed";
  let statusDetails;
  if (failure) {
    status = "failed";
    const trace = failure.text.trim();
    const message =
      (failure.attrs.message ?? "").trim() ||
      trace.split("\n").find((l) => l.trim())?.trim() ||
      name;
    statusDetails = { message, trace };
  } else if (skippedEl) {
    status = "skipped";
    if (skippedEl.attrs.message) statusDetails = { message: skippedEl.attrs.message };
  }
  counts[status] += 1;

  const fullName = classname ? `${classname}.${name}` : name;
  const stop = Date.now();
  return {
    uuid: randomUUID(),
    historyId: createHash("sha256").update(fullName).digest("hex"),
    name,
    fullName,
    status,
    stage: "finished",
    start: stop - Math.round(timeSec * 1000),
    stop,
    labels: [
      { name: "suite", value: suiteName ?? classname ?? "general" },
      { name: "feature", value: name.includes("::") ? name.split("::")[0] : "general" },
    ],
    ...(statusDetails ? { statusDetails } : {}),
  };
});

mkdirSync(outDir, { recursive: true });
for (const r of results) {
  writeFileSync(join(outDir, `${r.uuid}-result.json`), JSON.stringify(r, null, 2) + "\n");
}
console.log(
  `junit -> allure: wrote ${results.length} results ` +
    `(${counts.passed} passed, ${counts.failed} failed, ${counts.skipped} skipped) to ${outDir}`,
);
