import { describe, expect, it, vi, beforeEach } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import {
  serverStatus, serverStart, serverStop, serverLogs, chatSend, chatModels, chatCancel,
  modelsImport, modelsRename, modelsDelete, settingsGet, settingsSave,
} from "../api";
import type { FileConfig, ServerStatus } from "../types";

const mocked = vi.mocked(invoke);

describe("api wrappers", () => {
  // Braces: a bare `() => mocked.mockReset()` would return the mock, and
  // vitest >= 4 runs a beforeEach hook's return value as a cleanup function
  // — it would call the mock after the test, tripping mockRejectedValue.
  beforeEach(() => {
    mocked.mockReset();
  });

  it("calls the right commands with the right args", async () => {
    // One resolved value per wrapper, typed as that wrapper's return type
    // (ServerStatus, pid, boolean, log string) — no `as never` lie.
    mocked.mockResolvedValue({
      running: false,
      pid: null,
      host: "127.0.0.1",
      port: 1420,
      binary: "lmkit-lm",
      binary_source: "config",
    } satisfies ServerStatus);
    await serverStatus();
    mocked.mockResolvedValue(42);
    await serverStart();
    mocked.mockResolvedValue(true);
    await serverStop();
    mocked.mockResolvedValue("log line");
    await serverLogs();
    expect(mocked).toHaveBeenNthCalledWith(1, "server_status");
    expect(mocked).toHaveBeenNthCalledWith(2, "server_start");
    expect(mocked).toHaveBeenNthCalledWith(3, "server_stop");
    expect(mocked).toHaveBeenNthCalledWith(4, "server_logs", { lines: 200 });
  });

  it("propagates backend rejections", async () => {
    mocked.mockRejectedValue(new Error("server already running (pid 42)"));
    await expect(serverStart()).rejects.toThrow("server already running (pid 42)");
  });

  // The M4 chat wire contract: chat_send passes the request through as `{ req }`
  // (model nullable), chat_models takes no args, chat_cancel takes `{ turn }`.
  it("chat wrappers pin the M4 wire contract", async () => {
    // Typed per wrapper: turn id (number), model list (string[]), cancel
    // result (boolean).
    const req = { prompt: "hi", history: [], model: null };
    mocked.mockResolvedValue(1);
    await chatSend(req);
    mocked.mockResolvedValue(["phi"]);
    await chatModels();
    mocked.mockResolvedValue(true);
    await chatCancel(7);
    expect(mocked).toHaveBeenNthCalledWith(1, "chat_send", { req });
    expect(mocked).toHaveBeenNthCalledWith(2, "chat_models");
    expect(mocked).toHaveBeenNthCalledWith(3, "chat_cancel", { turn: 7 });
  });

  // The M4 models/settings wire contract: models_import passes the
  // camelCase ImportRequest through as `{ req }`, rename/delete carry
  // `{ old, newId }` / `{ id }`, settings_get takes no args and
  // settings_save the FileConfig as `{ cfg }`.
  it("models/settings wrappers pin the M4 wire contract", async () => {
    const req = { source: "phi.litertlm", id: "phi", hfRepo: "org/phi", hfToken: "tok" };
    // Typed per wrapper: raw output strings, the FileConfig, and the void
    // save result. FileConfig's fields are all optional — `{}` is valid.
    const cfg: FileConfig = {};
    mocked.mockResolvedValue("imported");
    await modelsImport(req);
    mocked.mockResolvedValue("renamed");
    await modelsRename("old", "new");
    mocked.mockResolvedValue("deleted");
    await modelsDelete("old");
    mocked.mockResolvedValue(cfg);
    await settingsGet();
    mocked.mockResolvedValue(undefined);
    await settingsSave({});
    expect(mocked).toHaveBeenNthCalledWith(1, "models_import", { req });
    expect(mocked).toHaveBeenNthCalledWith(2, "models_rename", { old: "old", newId: "new" });
    expect(mocked).toHaveBeenNthCalledWith(3, "models_delete", { id: "old" });
    expect(mocked).toHaveBeenNthCalledWith(4, "settings_get");
    expect(mocked).toHaveBeenNthCalledWith(5, "settings_save", { cfg: {} });
  });
});