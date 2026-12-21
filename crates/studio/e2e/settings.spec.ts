import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";

const HERE = path.dirname(fileURLToPath(import.meta.url));

// SettingsView against the mock Tauri bridge. The view loads on mount (the
// app keep-alives all four views), so each test navigates to the Settings
// tab and asserts from there.

const BRIDGE = path.join(HERE, "mock-bridge.ts");

const CFG = {
  host: "0.0.0.0",
  port: 8765,
  model: "gemini-3-pro-preview",
  system: "You are a concise assistant.",
  backend: "cpu",
  max_tokens: 2048,
  binary: "/opt/litert-lm/bin/litert-lm",
};

test.beforeEach(async ({ page }) => {
  await page.addInitScript({ path: BRIDGE });
});

test("load populates all seven fields", async ({ page }) => {
  await page.addInitScript((cfg) => {
    window.__lmkitMock.setScenario({
      commands: { settings_get: () => cfg },
    });
  }, CFG);
  await page.goto("/");
  await page.getByRole("tab", { name: "Settings" }).click();

  await expect(page.getByLabel("Host", { exact: true })).toHaveValue("0.0.0.0");
  await expect(page.getByLabel("Port", { exact: true })).toHaveValue("8765");
  await expect(page.getByLabel("Model", { exact: true })).toHaveValue("gemini-3-pro-preview");
  await expect(page.getByLabel("System prompt", { exact: true })).toHaveValue("You are a concise assistant.");
  await expect(page.getByLabel("Backend", { exact: true })).toHaveValue("cpu");
  await expect(page.getByLabel("Max tokens", { exact: true })).toHaveValue("2048");
  await expect(page.getByLabel("Binary path", { exact: true })).toHaveValue("/opt/litert-lm/bin/litert-lm");
  await expect(page.getByRole("button", { name: "Save" })).toBeEnabled();
});

test("edit + save sends the edited config and flashes Saved.", async ({ page }) => {
  await page.addInitScript((cfg) => {
    window.__lmkitMock.setScenario({
      commands: {
        settings_get: () => cfg,
        settings_save: () => undefined,
      },
    });
  }, CFG);
  await page.goto("/");
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByLabel("Host", { exact: true })).toHaveValue("0.0.0.0");

  await page.getByLabel("Host", { exact: true }).fill("127.0.0.1");
  await page.getByRole("button", { name: "Save" }).click();

  // The flash is transient (2s) — assert it while it is up, before anything
  // else can consume the window.
  await expect(page.getByRole("status")).toHaveText("Saved.");

  const saved = await page.evaluate(() =>
    window.__lmkitMock.calls.filter((c) => c.cmd === "settings_save"),
  );
  expect(saved).toHaveLength(1);
  // Empty fields drop out; numbers travel as numbers (port u16, max_tokens u32).
  expect(saved[0].args.cfg).toEqual({ ...CFG, host: "127.0.0.1" });
});

test("load error disables Save; Retry reloads", async ({ page }) => {
  await page.addInitScript((cfg) => {
    let attempts = 0;
    window.__lmkitMock.setScenario({
      commands: {
        settings_get: () => {
          attempts += 1;
          if (attempts === 1) {
            // deny_unknown_fields shape: a hand-edited config.toml fails the load.
            throw "unknown field `portt` (config.toml has a typo)";
          }
          return cfg;
        },
      },
    });
  }, CFG);
  await page.goto("/");
  await page.getByRole("tab", { name: "Settings" }).click();

  await expect(page.getByRole("alert")).toContainText("unknown field `portt`");
  // Data protection: Save stays disabled until a load succeeds.
  await expect(page.getByRole("button", { name: "Save" })).toBeDisabled();

  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByLabel("Host", { exact: true })).toHaveValue("0.0.0.0");
  await expect(page.getByRole("button", { name: "Save" })).toBeEnabled();

  const loads = await page.evaluate(() =>
    window.__lmkitMock.calls.filter((c) => c.cmd === "settings_get").length,
  );
  expect(loads).toBe(2);
});

test("invalid numbers block the save with a banner", async ({ page }) => {
  await page.addInitScript((cfg) => {
    window.__lmkitMock.setScenario({
      commands: {
        settings_get: () => cfg,
        settings_save: () => undefined,
      },
    });
  }, CFG);
  await page.goto("/");
  await page.getByRole("tab", { name: "Settings" }).click();
  await expect(page.getByLabel("Port", { exact: true })).toHaveValue("8765");

  const save = page.getByRole("button", { name: "Save" });
  const saves = () =>
    page.evaluate(
      () =>
        window.__lmkitMock.calls.filter((c) => c.cmd === "settings_save").length,
    );

  // Out of u16 range.
  await page.getByLabel("Port", { exact: true }).fill("99999");
  await save.click();
  await expect(page.getByRole("alert")).toContainText(
    'port: "99999" must be a whole number from 1 to 65535',
  );
  expect(await saves()).toBe(0);

  // Not a whole number — the banner replaces the previous one, nothing sent.
  await page.getByLabel("Port", { exact: true }).fill("80.5");
  await save.click();
  await expect(page.getByRole("alert")).toContainText(
    'port: "80.5" must be a whole number from 1 to 65535',
  );
  expect(await saves()).toBe(0);

  // Valid again: the save goes through.
  await page.getByLabel("Port", { exact: true }).fill("9000");
  await save.click();
  await expect(page.getByRole("status")).toHaveText("Saved.");
  expect(await saves()).toBe(1);
});