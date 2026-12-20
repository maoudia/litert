import { describe, expect, it } from "vitest";
import { applyChatEvent, type ChatMsg } from "../chatState";

const base = (): ChatMsg[] => [{ role: "user", text: "q" }, { role: "assistant", text: "Hel" }];

it("appends tokens to the current assistant message", () => {
  const next = applyChatEvent(base(), { kind: "token", turn: 0, text: "lo" }, 0);
  expect(next[1].text).toBe("Hello");
  expect(next).toHaveLength(2);
});

it("ignores events from stale turns", () => {
  const next = applyChatEvent(base(), { kind: "token", turn: 7, text: "x" }, 0);
  expect(next).toEqual(base());
});

it("done and error end the busy state (error keeps partial text)", () => {
  const d = applyChatEvent(base(), { kind: "done", turn: 0 }, 0);
  expect(d.busy).toBe(false);
  const e = applyChatEvent(base(), { kind: "error", turn: 0, message: "boom" }, 0);
  expect(e.busy).toBe(false);
  expect(e.error).toBe("boom");
  expect(e[1].text).toBe("Hel"); // partial text preserved
});