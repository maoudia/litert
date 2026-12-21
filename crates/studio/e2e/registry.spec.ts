import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

const HERE = path.dirname(fileURLToPath(import.meta.url));

// Drift guard (CI-run): the mock bridge's command surface must equal the
// Rust `generate_handler!` list in crates/studio/src/lib.rs — a command added
// to the handler without a mock entry (or a mock entry for a command that no
// longer exists) fails this spec. No browser needed: both sides are read as
// text (the brief's suggested Node-side route).

test("mock command keys == generate_handler! list in lib.rs", () => {
  const libRs = readFileSync(path.join(HERE, "..", "src", "lib.rs"), "utf8");
  const block = libRs.match(/generate_handler!\[([\s\S]*?)\]/);
  expect(block, "generate_handler![...] block not found in lib.rs").not.toBeNull();
  const rustCommands = block![1]
    .split(",")
    .map((s) => s.trim())
    .filter((s) => s.length > 0)
    .sort();
  expect(rustCommands.length).toBeGreaterThan(0);

  // The mock's table between its markers; keys sit at a 2-space indent. If
  // the markers or the formatting ever change, the extractions below come up
  // empty and this spec fails loudly rather than passing silently.
  const bridge = readFileSync(path.join(HERE, "mock-bridge.ts"), "utf8");
  const from = bridge.indexOf("// DEFAULT_COMMANDS_START");
  const to = bridge.indexOf("// DEFAULT_COMMANDS_END");
  expect(from, "DEFAULT_COMMANDS_START marker missing").not.toBe(-1);
  expect(to, "DEFAULT_COMMANDS_END marker missing").not.toBe(-1);
  const mockCommands = [...bridge.slice(from, to).matchAll(/^  (\w+):/gm)]
    .map((m) => m[1])
    .sort();
  expect(mockCommands.length).toBeGreaterThan(0);

  expect(mockCommands, "mock-bridge.ts DEFAULT_COMMANDS must match generate_handler!").toEqual(rustCommands);
});