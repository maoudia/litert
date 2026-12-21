import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";

const HERE = path.dirname(fileURLToPath(import.meta.url));

// ChatView against the mock Tauri bridge. The stream is driven from the
// spec: chat_send resolves a turn id, then the test emits the turn's
// ChatEvents one at a time on "lmkit://chat" via the mock's emit() —
// incremental render, cancel and error paths are all deterministic.
//
// window.__lmkitMock is installed by mock-bridge.ts (addInitScript before
// the app loads); the e2e/ tree is outside the TS program (tsconfig includes
// web/** only), so the untyped window property is intentional.

const BRIDGE = path.join(HERE, "mock-bridge.ts");
const CHAT = "lmkit://chat";

// One ChatEvent on the pinned channel — the same shape the Rust producer
// emits (serde tag "kind", lowercase variants).
type ChatEventPayload =
  | { kind: "token"; turn: number; text: string }
  | { kind: "done"; turn: number }
  | { kind: "error"; turn: number; message: string };

function emit(page: Page, payload: ChatEventPayload) {
  // The channel rides along in the arg object: evaluate serializes the
  // function only, so a closure constant would be undefined in the page.
  return page.evaluate(
    ({ p, channel }) => window.__lmkitMock.emit(channel, p),
    { p: payload, channel: CHAT },
  );
}

// goto + Chat tab + wait until the view's event listener is registered, so
// emitted events are never dropped (the mock delivers to existing listeners).
async function openChat(page: Page) {
  await page.goto("/");
  await page.getByRole("tab", { name: "Chat" }).click();
  await expect
    .poll(() =>
      page.evaluate(
        (channel) =>
          window.__lmkitMock.calls.some(
            (c) => c.cmd === "plugin:event|listen" && c.args.event === channel,
          ),
        CHAT,
      ),
    )
    .toBe(true);
}

// Send `prompt` and wait for the user bubble — the signal that chat_send
// resolved and the turn is open. Returns the turn id the mock handed back
// (a counter in the page: call count == turn id).
async function send(page: Page, prompt: string) {
  await page.getByPlaceholder("Send a message…").fill(prompt);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.locator(".bubble.user pre").last()).toHaveText(prompt);
  return page.evaluate(() =>
    window.__lmkitMock.calls.filter((c) => c.cmd === "chat_send").length,
  );
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript({ path: BRIDGE });
});

test("streaming: tokens render incrementally; busy until done", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: { chat_send: () => 1 },
    });
  });
  await openChat(page);

  const turn = await send(page, "hello");
  expect(turn).toBe(1);
  // The send carried the pinned wire shape: { req } with the default-model
  // sentinel mapped to null.
  const sent = await page.evaluate(() =>
    window.__lmkitMock.calls.filter((c) => c.cmd === "chat_send"),
  );
  expect(sent[0].args).toEqual({ req: { prompt: "hello", history: [], model: null } });

  // Busy lifecycle: the turn is open — Send became "Generating…" (disabled),
  // Stop appeared.
  await expect(page.getByRole("button", { name: "Generating…" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeVisible();

  // Token chunks append incrementally — including multi-byte text.
  const assistant = page.locator(".bubble.assistant pre");
  await emit(page, { kind: "token", turn, text: "Hi" });
  await expect(assistant).toHaveText("Hi");
  await emit(page, { kind: "token", turn, text: " there 🦙 " });
  await expect(assistant).toHaveText("Hi there 🦙 ");
  await emit(page, { kind: "token", turn, text: "世界 — litert-lm works." });
  await expect(assistant).toHaveText("Hi there 🦙 世界 — litert-lm works.");
  // Still busy mid-stream.
  await expect(page.getByRole("button", { name: "Generating…" })).toBeDisabled();

  // Done ends the turn: Stop disappears, the composer is back.
  await emit(page, { kind: "done", turn });
  await expect(page.getByRole("button", { name: "Stop" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Generating…" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("Stop cancels the turn: chat_cancel, partial text stays, no banner", async ({ page }) => {
  await page.addInitScript(() => {
    let turn = 0;
    window.__lmkitMock.setScenario({
      commands: {
        chat_send: () => ++turn,
        chat_cancel: () => true,
      },
    });
  });
  await openChat(page);

  const turn = await send(page, "a long question");
  await emit(page, { kind: "token", turn, text: "partial answer" });

  await page.getByRole("button", { name: "Stop", exact: true }).click();
  // While the turn has not ended, the button reports the in-flight cancel.
  await expect(page.getByRole("button", { name: "Stopping…" })).toBeDisabled();
  const cancels = await page.evaluate(() =>
    window.__lmkitMock.calls.filter((c) => c.cmd === "chat_cancel"),
  );
  expect(cancels).toHaveLength(1);
  expect(cancels[0].args).toEqual({ turn });

  // The producer ends the cancelled turn with Done — partial text stays,
  // and a cancel is NOT an error: no banner.
  await emit(page, { kind: "done", turn });
  await expect(page.locator(".bubble.assistant pre")).toHaveText("partial answer");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Stop" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeVisible();
});

test("error event ends the turn, shows the banner; partial text stays", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: { chat_send: () => 1 },
    });
  });
  await openChat(page);

  const turn = await send(page, "hello");
  await emit(page, { kind: "token", turn, text: "partial" });
  await emit(page, {
    kind: "error",
    turn,
    message: "stream broke: connection reset by peer",
  });

  await expect(page.getByRole("alert")).toHaveText("stream broke: connection reset by peer");
  // The cut-off reply stays on screen (it enters the next send's history).
  await expect(page.locator(".bubble.assistant pre")).toHaveText("partial");
  await expect(page.getByRole("button", { name: "Stop" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeVisible();
});

test("stale-turn events after a new turn started are ignored", async ({ page }) => {
  await page.addInitScript(() => {
    let turn = 0;
    window.__lmkitMock.setScenario({
      commands: { chat_send: () => ++turn },
    });
  });
  await openChat(page);

  const first = await send(page, "first");
  await emit(page, { kind: "token", turn: first, text: "one " });
  await emit(page, { kind: "done", turn: first });

  const second = await send(page, "second");
  expect(second).toBe(2);
  await emit(page, { kind: "token", turn: second, text: "two" });

  // A late token from the finished first turn must not touch the new one.
  await emit(page, { kind: "token", turn: first, text: "STALE" });
  await expect(page.getByText("STALE")).toHaveCount(0);
  await expect(page.locator(".bubble.assistant pre").last()).toHaveText("two");
});

test("picker: chat_models success renders the options and the selection rides along", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: {
        chat_send: () => 1,
        chat_models: () => ["gemini-3-pro", "gemma-4-4b-it"],
      },
    });
  });
  await openChat(page);

  const picker = page.getByRole("combobox");
  await expect(picker.locator("option")).toHaveCount(3);
  await expect(picker).toContainText("default (config)");
  await expect(picker).toContainText("gemini-3-pro");
  await expect(picker).toContainText("gemma-4-4b-it");

  // The chosen model overrides the sentinel on the wire.
  await picker.selectOption("gemma-4-4b-it");
  await send(page, "hi");
  const sent = await page.evaluate(() =>
    window.__lmkitMock.calls.filter((c) => c.cmd === "chat_send"),
  );
  expect(sent[0].args).toEqual({
    req: { prompt: "hi", history: [], model: "gemma-4-4b-it" },
  });
});

test("picker: chat_models failure keeps default (config) only — no banner", async ({ page }) => {
  await page.addInitScript(() => {
    window.__lmkitMock.setScenario({
      commands: {
        // The common case: the server is not up yet. A rejection here is
        // expected, so the picker silently keeps the sentinel (Review #4).
        chat_models: () => {
          throw "the server is not running";
        },
      },
    });
  });
  await openChat(page);

  const picker = page.getByRole("combobox");
  await expect(picker.locator("option")).toHaveCount(1);
  await expect(picker).toContainText("default (config)");
  await expect(page.getByRole("alert")).toHaveCount(0);
});