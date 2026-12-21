import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "@playwright/test";

const HERE = path.dirname(fileURLToPath(import.meta.url));

// E2E config for the built frontend (web/dist) in real Chromium against the
// mock Tauri bridge (e2e/mock-bridge.ts). Run via `npm run e2e` from
// crates/studio; build the frontend first (`npm run build` — CI does).
const PORT = 4173;
const BASE_URL = `http://127.0.0.1:${PORT}`;

export default defineConfig({
  // This config lives in e2e/; the specs sit next to it. mock-bridge.ts and
  // capture.mjs are not tests — testMatch keeps vitest-style discovery out.
  testDir: ".",
  testMatch: "**/*.spec.ts",
  timeout: 30_000,
  // The ServerView polls server_status every 3s and the specs assert busy
  // lifecycles; one worker keeps timing deterministic. The suite is small.
  workers: 1,
  retries: 1,
  reporter: [
    ["list"],
    // CWD-independent so CI's artifact path (crates/studio/e2e/results/junit.xml)
    // holds no matter where playwright is invoked from.
    ["junit", { outputFile: path.join(HERE, "results", "junit.xml") }],
  ],
  use: {
    baseURL: BASE_URL,
    viewport: { width: 1280, height: 800 },
  },
  projects: [{ name: "chromium", use: { browserName: "chromium" } }],
  webServer: {
    // vite preview serves web/dist (build.outDir) at "/"; the app talks to
    // the mock bridge via addInitScript, never to a real Tauri host.
    // --host 127.0.0.1: without it vite binds "localhost", which resolves
    // per the runner's DNS order — a ::1 bind while BASE_URL polls IPv4
    // leaves the process alive and the URL dead (60s webServer timeout on
    // CI). Pinning both sides to IPv4 is deterministic everywhere.
    command: `npx vite preview --host 127.0.0.1 --port ${PORT} --strictPort`,
    cwd: "..",
    url: BASE_URL,
    reuseExistingServer: !process.env.CI,
    timeout: 60_000,
    stdout: "ignore",
  },
});