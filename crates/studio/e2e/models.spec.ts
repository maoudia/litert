import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

const HERE = path.dirname(fileURLToPath(import.meta.url));

// ModelsView against the mock Tauri bridge. All four ops share one raw
// `output` pane (the UI never parses litert-lm's stdout — pinned), which
// lives in the Registry card.
//
// window.__lmkitMock is installed by mock-bridge.ts (addInitScript before
// the app loads); the e2e/ tree is outside the TS program (tsconfig includes
// web/** only), so the untyped window property is intentional.

const BRIDGE = path.join(HERE, "mock-bridge.ts");

// One section card by its heading (Registry / Import / Rename / Delete).
function card(page: Page, heading: string) {
  return page
    .locator("section.card")
    .filter({ has: page.getByRole("heading", { name: heading, exact: true }) });
}

async function openModels(page: Page) {
  await page.goto("/");
  await page.getByRole("tab", { name: "Models" }).click();
}

function calls(page: Page, cmd: string) {
  return page.evaluate(
    (c) => window.__lmkitMock.calls.filter((x) => x.cmd === c),
    cmd,
  );
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript({ path: BRIDGE });
});

test("Refresh list renders the raw models_list output", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: {
        // Slow enough that the busy window is observable.
        models_list: async () => {
          await new Promise((r) => setTimeout(r, 300));
          return "gemini-3-pro-preview    gemini-3-pro-preview.litertlm    4.1 GB    ok\nphi-3.5-mini-instruct   phi-3.5-mini-instruct.litertlm    2.1 GB    ok";
        },
      },
    });
  });
  await openModels(page);

  const registry = card(page, "Registry");
  const refresh = registry.getByRole("button");
  await expect(refresh).toHaveText("Refresh list");
  await refresh.click();
  // Busy state while the invoke is in flight.
  await expect(refresh).toHaveText("running…");
  await expect(refresh).toBeDisabled();

  // Raw passthrough: the pane holds litert-lm's stdout verbatim.
  await expect(registry.locator("pre")).toContainText("gemini-3-pro-preview.litertlm");
  await expect(registry.locator("pre")).toContainText("phi-3.5-mini-instruct.litertlm");
  await expect(refresh).toHaveText("Refresh list");
  await expect(refresh).toBeEnabled();
  expect(await calls(page, "models_list")).toHaveLength(1);
});

test("import: required-source guard, busy state, success output", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: {
        models_import: async () => {
          await new Promise((r) => setTimeout(r, 300));
          return "imported qwen3-4b from /path/model.litertlm";
        },
      },
    });
  });
  await openModels(page);

  const importCard = card(page, "Import");
  const importBtn = importCard.getByRole("button");
  // Required-source guard: with an empty source there is nothing to import.
  await expect(importBtn).toBeDisabled();
  await importCard.getByLabel("Path or file name (required)").fill("/path/model.litertlm");
  await expect(importBtn).toBeEnabled();

  await importBtn.click();
  await expect(importBtn).toHaveText("running…");
  await expect(importBtn).toBeDisabled();

  // The success output lands in the shared Registry pane, verbatim.
  await expect(card(page, "Registry").locator("pre")).toHaveText(
    "imported qwen3-4b from /path/model.litertlm",
  );
  await expect(importBtn).toHaveText("Import");
  expect(await calls(page, "models_import")).toHaveLength(1);

  // The wire shape: struct args keep their own casing — req is ImportRequest's
  // camelCase; empty optional fields travel as null.
  const imports = await calls(page, "models_import");
  expect(imports[0].args).toEqual({
    req: { source: "/path/model.litertlm", id: null, hfRepo: null, hfToken: null },
  });
});

test("rename: empty ids never invoke", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({});
  });
  await openModels(page);

  const renameCard = card(page, "Rename");
  const renameBtn = renameCard.getByRole("button");
  // Guard: one side filled is still blocked — no invoke with a blank id.
  await renameCard.getByLabel("Current id").fill("old-model");
  await expect(renameBtn).toBeDisabled();
  await renameCard.getByLabel("New id").fill("new-model");
  await expect(renameBtn).toBeEnabled();
  expect(await calls(page, "models_rename")).toHaveLength(0);

  // Clear one side again: back to blocked.
  await renameCard.getByLabel("New id").fill("   ");
  await expect(renameBtn).toBeDisabled();
  expect(await calls(page, "models_rename")).toHaveLength(0);
});

test("delete: two-step confirm invokes once; outside click disarms", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: { models_delete: () => "deleted old-model" },
    });
  });
  await openModels(page);

  const delCard = card(page, "Delete");
  const delBtn = delCard.getByRole("button");
  await delCard.getByLabel("Model id").fill("old-model");

  // Arm: the first click only changes the label — nothing is invoked yet.
  await expect(delBtn).toHaveText("Delete");
  await delBtn.click();
  await expect(delBtn).toHaveText("Confirm delete?");
  expect(await calls(page, "models_delete")).toHaveLength(0);

  // Confirm: the second click runs the delete.
  await delBtn.click();
  await expect.poll(async () => (await calls(page, "models_delete")).length).toBe(1);
  expect((await calls(page, "models_delete"))[0].args).toEqual({ id: "old-model" });
  await expect(card(page, "Registry").locator("pre")).toHaveText("deleted old-model");
  await expect(delBtn).toHaveText("Delete"); // disarmed after running

  // Re-arm, then click outside the section: disarmed without invoking.
  await delBtn.click();
  await expect(delBtn).toHaveText("Confirm delete?");
  await page.getByRole("heading", { name: "Models", exact: true }).click();
  await expect(delBtn).toHaveText("Delete");
  expect(await calls(page, "models_delete")).toHaveLength(1);
});

test("errors surface with the backend's message and clear stale output", async ({ page }) => {
  await page.addInitScript(() => {
    let attempts = 0;
    window.__lmkitMock.setScenario({
      commands: {
        models_list: () => {
          attempts += 1;
          if (attempts === 1) return "stale output";
          // Rust Err(String) shape: the mock rejects with a plain string.
          throw "litert-lm: registry locked by another process";
        },
      },
    });
  });
  await openModels(page);

  const registry = card(page, "Registry");
  await registry.getByRole("button").click();
  await expect(registry.locator("pre")).toHaveText("stale output");

  await registry.getByRole("button").click();
  await expect(page.getByRole("alert")).toHaveText("litert-lm: registry locked by another process");
  // A failed op leaves no stale result beside the banner.
  await expect(registry.locator("pre")).toHaveText("");
});