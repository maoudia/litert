// README screenshot capture (user directive): drives the BUILT frontend in
// headless Chromium against the mock Tauri bridge (the same harness as the
// e2e specs) and writes docs/screenshots/{server,chat,models,settings}.png —
// viewport 1280x800 at deviceScaleFactor 2 (2560x1600 PNGs), committed.
//
// This is a script, not a test: it only waits for "the view rendered";
// correctness lives in the specs. Run:
//   cd crates/studio && npm run build && node e2e/capture.mjs

import { chromium } from "@playwright/test";
import { createServer } from "node:http";
import { readFile, mkdir, stat } from "node:fs/promises";
import { existsSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const DIST = path.resolve(HERE, "..", "web", "dist");
const OUT_DIR = path.resolve(HERE, "..", "..", "..", "docs", "screenshots");
const BRIDGE = path.join(HERE, "mock-bridge.ts");
const PORT = 4179;
const VIEWS = ["server", "chat", "models", "settings"];

if (!existsSync(path.join(DIST, "index.html"))) {
  console.error("web/dist is not built — run `npm run build` in crates/studio first.");
  process.exit(1);
}
await mkdir(OUT_DIR, { recursive: true });

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript",
  ".css": "text/css",
  ".json": "application/json",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
  ".woff2": "font/woff2",
  ".wasm": "application/wasm",
};

const server = createServer(async (req, res) => {
  const url = new URL(req.url, "http://127.0.0.1");
  const rel = url.pathname === "/" ? "index.html" : url.pathname.slice(1);
  const file = path.join(DIST, rel);
  if (!file.startsWith(DIST + path.sep)) {
    res.writeHead(403);
    res.end();
    return;
  }
  try {
    const body = await readFile(file);
    res.writeHead(200, { "content-type": MIME[path.extname(file)] ?? "application/octet-stream" });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end("not found");
  }
});
await new Promise((resolve) => server.listen(PORT, "127.0.0.1", resolve));

// The RICH scenario — everything must be a literal inside this function:
// addInitScript stringifies it and it runs in the page with no module scope.
// A running server (binary path + explicit source), a models registry, a
// filled config, and a stateful chat_send (turn counter) to stream against.
function richScenario() {
  let turn = 0;
  window.__lmkitMock.setScenario({
    commands: {
      server_status: () => ({
        running: true,
        pid: 4242,
        host: "127.0.0.1",
        port: 8765,
        binary: "/opt/litert-lm/bin/litert-lm",
        binary_source: "explicit",
      }),
      server_start: () => 4242,
      server_stop: () => true,
      server_logs: () =>
        "2026-12-21T09:14:02Z  INFO litert_lm::server: listening on 127.0.0.1:8765\n" +
        "2026-12-21T09:14:07Z  INFO litert_lm::server: model gemini-3-pro-preview loaded (cpu)\n" +
        "2026-12-21T09:15:44Z  INFO litert_lm::openai: POST /v1/chat/completions 200 1.24s\n" +
        "2026-12-21T09:16:03Z  INFO litert_lm::openai: POST /v1/chat/completions 200 0.87s",
      chat_send: () => {
        turn += 1;
        return turn;
      },
      chat_cancel: () => false,
      chat_models: () => ["gemini-3-pro-preview", "gemma-4-4b-it", "phi-3.5-mini-instruct"],
      models_list: () =>
        "gemini-3-pro-preview    gemini-3-pro-preview.litertlm    4.1 GB    ok\n" +
        "gemma-4-4b-it           gemma-4-4b-it.litertlm           3.2 GB    ok\n" +
        "phi-3.5-mini-instruct   phi-3.5-mini-instruct.litertlm   2.1 GB    ok",
      models_import: () => "",
      models_rename: () => "",
      models_delete: () => "",
      settings_get: () => ({
        host: "127.0.0.1",
        port: 8765,
        model: "gemini-3-pro-preview",
        system: "You are a concise, helpful assistant.",
        backend: "cpu",
        max_tokens: 2048,
        binary: "/opt/litert-lm/bin/litert-lm",
      }),
      settings_save: () => undefined,
    },
  });
}

const browser = await chromium.launch();
try {
  const context = await browser.newContext({
    viewport: { width: 1280, height: 800 },
    deviceScaleFactor: 2,
  });
  const page = await context.newPage();
  await page.addInitScript({ path: BRIDGE });
  await page.addInitScript(richScenario);
  await page.goto(`http://127.0.0.1:${PORT}/`);

  // --- Server (the default tab): running status + logs ---------------------
  await page.waitForFunction(() => document.body.innerText.includes("Running"));
  await page.waitForFunction(() => {
    const pre = document.querySelector(".logs pre");
    return !!pre && pre.textContent.includes("listening on 127.0.0.1:8765");
  });
  await page.screenshot({ path: path.join(OUT_DIR, "server.png") });

  // --- Chat: two exchanges, streamed token by token -------------------------
  await page.getByRole("tab", { name: "Chat" }).click();
  // The picker populates from chat_models once the tab is visible.
  await page.waitForFunction(
    () => document.querySelectorAll(".model-picker select option").length === 4,
  );

  const composer = page.getByPlaceholder("Send a message…");
  const emit = (payload) =>
    page.evaluate((p) => window.__lmkitMock.emit("lmkit://chat", p), payload);

  async function exchange(prompt, tokens) {
    await composer.fill(prompt);
    await page.getByRole("button", { name: "Send" }).click();
    // The user bubble appears only after chat_send resolved — from then on
    // the view accepts events for this turn.
    await page.waitForFunction((p) => {
      const bubbles = document.querySelectorAll(".bubble.user pre");
      return Array.from(bubbles).some((el) => el.textContent === p);
    }, prompt);
    // chat_send is a counter in the page: call count == the turn id it returned.
    const turn = await page.evaluate(
      () => window.__lmkitMock.calls.filter((c) => c.cmd === "chat_send").length,
    );
    for (const text of tokens) await emit({ kind: "token", turn, text });
    await emit({ kind: "done", turn });
    await page.waitForFunction((full) => {
      const bubbles = document.querySelectorAll(".bubble.assistant pre");
      return bubbles.length > 0 && bubbles[bubbles.length - 1].textContent === full;
    }, tokens.join(""));
  }

  await exchange("How do I run Gemma on a Pixel tablet?", [
    "Open the Server tab, set the backend to ",
    "\"npu\", and press Start. The server binds ",
    "127.0.0.1:8765 and the chat picker lists gemma-4-4b-it.",
  ]);
  await exchange("Does the same config work on desktop?", [
    "Yes — the same config.toml works; without a ",
    "discrete GPU it falls back to CPU automatically.",
  ]);
  await page.screenshot({ path: path.join(OUT_DIR, "chat.png") });

  // --- Models: registry list after an explicit Refresh ----------------------
  await page.getByRole("tab", { name: "Models" }).click();
  await page.getByRole("button", { name: "Refresh list" }).click();
  await page.waitForFunction(() =>
    document.body.innerText.includes("gemini-3-pro-preview.litertlm"),
  );
  await page.screenshot({ path: path.join(OUT_DIR, "models.png") });

  // --- Settings: the filled form (loaded on mount) ---------------------------
  await page.getByRole("tab", { name: "Settings" }).click();
  await page.waitForFunction(() => {
    const inputs = document.querySelectorAll("#panel-settings input");
    return inputs.length === 7 && inputs[0].value === "127.0.0.1";
  });
  await page.screenshot({ path: path.join(OUT_DIR, "settings.png") });
} finally {
  await browser.close();
  server.close();
}

let failed = false;
for (const view of VIEWS) {
  const file = path.join(OUT_DIR, `${view}.png`);
  const { size } = await stat(file);
  const kb = Math.round(size / 1024);
  console.log(`${file}  ${kb} KB`);
  if (size < 20 * 1024) {
    console.error(`  ^ under the 20 KB floor — the view probably did not render.`);
    failed = true;
  }
}
process.exit(failed ? 1 : 0);