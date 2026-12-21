import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

const HERE = path.dirname(fileURLToPath(import.meta.url));

// ServerView against the mock Tauri bridge. Every scenario keeps its
// handlers stateful where the 3s status poll could otherwise contradict an
// assertion (the poll calls server_status continuously).
//
// window.__lmkitMock is installed by mock-bridge.ts (addInitScript before
// the app loads); the e2e/ tree is outside the TS program (tsconfig includes
// web/** only), so the untyped window property is intentional.

const BRIDGE = path.join(HERE, "mock-bridge.ts");

const STOPPED = {
  running: false,
  pid: null,
  host: "127.0.0.1",
  port: 8080,
  binary: "/usr/local/bin/litert-lm",
  binary_source: "path",
};

test.beforeEach(async ({ page }) => {
  await page.addInitScript({ path: BRIDGE });
});

test("status card renders from server_status", async ({ page }) => {
  await page.addInitScript((status) => {
    window.__lmkitMock.setScenario({
      commands: {
        server_status: () => status,
        server_logs: () => "litert-lm 0.3.0\nlistening on 127.0.0.1:8080",
      },
    });
  }, STOPPED);
  await page.goto("/");

  await expect(page.getByText("Stopped", { exact: true })).toBeVisible();
  // exact: the logs pane text also contains "127.0.0.1:8080" as a substring.
  await expect(page.getByText("127.0.0.1:8080", { exact: true })).toBeVisible();
  await expect(page.getByText("/usr/local/bin/litert-lm")).toBeVisible();
  await expect(page.getByText("(path)")).toBeVisible();
  // pid null → no pid chip.
  await expect(page.getByText(/^pid /)).toHaveCount(0);
  await expect(page.locator(".logs pre")).toContainText("listening on 127.0.0.1:8080");
});

test("Start runs the busy lifecycle, Stop returns to stopped", async ({ page }) => {
  await page.addInitScript(() => {
    let running = false;
    let pid = null;
    window.__lmkitMock.setScenario({
      commands: {
        server_status: () => ({
          running,
          pid,
          host: "127.0.0.1",
          port: 8080,
          binary: "/usr/local/bin/litert-lm",
          binary_source: "path",
        }),
        // Slow enough that the busy window is observable.
        server_start: async () => {
          await new Promise((r) => setTimeout(r, 300));
          running = true;
          pid = 4242;
          return pid;
        },
        server_stop: () => {
          running = false;
          const stopped = pid !== null;
          pid = null;
          return stopped;
        },
        server_logs: () => "log line",
      },
    });
  });
  await page.goto("/");
  await expect(page.getByText("Stopped", { exact: true })).toBeVisible();

  const start = page.getByRole("button", { name: "Start", exact: true });
  const stop = page.getByRole("button", { name: "Stop", exact: true });
  await expect(start).toBeEnabled();
  await expect(stop).toBeDisabled();

  await start.click();
  // busy: both buttons disabled while server_start is in flight.
  await expect(start).toBeDisabled();
  await expect(stop).toBeDisabled();

  await expect(page.getByText("Running", { exact: true })).toBeVisible();
  await expect(page.getByText("pid 4242")).toBeVisible();
  await expect(start).toBeDisabled(); // already running
  await expect(stop).toBeEnabled();

  await stop.click();
  await expect(page.getByText("Stopped", { exact: true })).toBeVisible();
  await expect(start).toBeEnabled();
  await expect(page.getByText("pid 4242")).toHaveCount(0);

  const cmds = await page.evaluate(() =>
    window.__lmkitMock.calls.map((c) => c.cmd),
  );
  expect(cmds).toContain("server_start");
  expect(cmds).toContain("server_stop");
});

test("logs pane renders server_logs and Refresh re-invokes it", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: {
        server_logs: () =>
          "litert-lm 0.3.0\nGET /v1/models 200\nPOST /v1/chat/completions 200",
      },
    });
  });
  await page.goto("/");
  await expect(page.locator(".logs pre")).toContainText(
    "POST /v1/chat/completions 200",
  );

  const countLogs = () =>
    page.evaluate(
      () =>
        window.__lmkitMock.calls.filter((c) => c.cmd === "server_logs").length,
    );
  const before = await countLogs();
  expect(before).toBe(1); // the mount-time refreshAll

  await page.getByRole("button", { name: "Refresh" }).click();
  // One click → two server_logs calls: the action itself, then refreshAll()
  // re-fetches status + logs on success.
  await expect.poll(countLogs).toBe(before + 2);
});

test("error banner shows a rejecting command's message", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: {
        // Rust Err(String) shape: the mock rejects with a plain string.
        server_status: () => {
          throw "status exploded";
        },
      },
    });
  });
  await page.goto("/");

  const banner = page.getByRole("alert");
  await expect(banner).toHaveText("status exploded");
  // The status card stays in its loading state — no bogus status rendered.
  await expect(page.getByText("Loading status…")).toBeVisible();
});