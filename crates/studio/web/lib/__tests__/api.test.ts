import { describe, expect, it, vi, beforeEach } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
import { invoke } from "@tauri-apps/api/core";
import {
  serverStatus, serverStart, serverStop, serverLogs, chatSend, chatModels, chatCancel,
  modelsImport, modelsRename, modelsDelete, settingsGet, settingsSave,
} from "../api";

const mocked = vi.mocked(invoke);

describe("api wrappers", () => {
  // Braces: a bare `() => mocked.mockReset()` would return the mock, and
  // vitest >= 4 runs a beforeEach hook's return value as a cleanup function
  // — it would call the mock after the test, tripping mockRejectedValue.
  beforeEach(() => {
    mocked.mockReset();
  });

  it("calls the right commands with the right args", async () => {
    mocked.mockResolvedValue({} as never);
    await serverStatus(); await serverStart(); await serverStop(); await serverLogs();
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
    mocked.mockResolvedValue(0 as never);
    const req = { prompt: "hi", history: [], model: null };
    await chatSend(req); await chatModels(); await chatCancel(7);
    expect(mocked).toHaveBeenNthCalledWith(1, "chat_send", { req });
    expect(mocked).toHaveBeenNthCalledWith(2, "chat_models");
    expect(mocked).toHaveBeenNthCalledWith(3, "chat_cancel", { turn: 7 });
  });

  // The M4 models/settings wire contract: models_import passes the
  // camelCase ImportRequest through as `{ req }`, rename/delete carry
  // `{ old, newId }` / `{ id }`, settings_get takes no args and
  // settings_save the FileConfig as `{ cfg }`.
  it("models/settings wrappers pin the M4 wire contract", async () => {
    mocked.mockResolvedValue({} as never);
    const req = { source: "phi.litertlm", id: "phi", hfRepo: "org/phi", hfToken: "tok" };
    await modelsImport(req); await modelsRename("old", "new"); await modelsDelete("old");
    await settingsGet(); await settingsSave({});
    expect(mocked).toHaveBeenNthCalledWith(1, "models_import", { req });
    expect(mocked).toHaveBeenNthCalledWith(2, "models_rename", { old: "old", newId: "new" });
    expect(mocked).toHaveBeenNthCalledWith(3, "models_delete", { id: "old" });
    expect(mocked).toHaveBeenNthCalledWith(4, "settings_get");
    expect(mocked).toHaveBeenNthCalledWith(5, "settings_save", { cfg: {} });
  });
});