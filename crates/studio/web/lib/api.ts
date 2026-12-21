import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  ChatEvent,
  ChatRequest,
  FileConfig,
  ImportRequest,
  ServerStatus,
} from "./types";

export const serverStatus = () => invoke<ServerStatus>("server_status");
export const serverStart = () => invoke<number>("server_start");
export const serverStop = () => invoke<boolean>("server_stop");
export const serverLogs = (lines = 200) => invoke<string>("server_logs", { lines });

// Pinned chat wire contract (lmkit_studio::chat): the command takes `{ req }`
// and returns the turn id; the bridge streams ChatEvents on "lmkit://chat".
export const chatSend = (req: ChatRequest) => invoke<number>("chat_send", { req });
export const onChatEvent = (callback: (event: ChatEvent) => void) =>
  listen<ChatEvent>("lmkit://chat", (e) => callback(e.payload));

// M4: the models the running server serves (empty list or rejection when the
// server is down — the picker treats that as "default only"), and cancel of a
// running turn (false = turn unknown or already finished).
export const chatModels = () => invoke<string[]>("chat_models");
export const chatCancel = (turn: number) => invoke<boolean>("chat_cancel", { turn });

// Models + Settings commands. Tauri 2 camelCases top-level args
// (`new_id` → `newId`), but struct args keep their own serde casing:
// `req` is ImportRequest's camelCase, `cfg` keeps FileConfig's snake_case
// `max_tokens`. Runtime arg mapping is a GUI-smoke item (headless can't
// verify invoke plumbing).
export const modelsList = () => invoke<string>("models_list");
export const modelsImport = (req: ImportRequest) => invoke<string>("models_import", { req });
export const modelsRename = (old: string, newId: string) =>
  invoke<string>("models_rename", { old, newId });
export const modelsDelete = (id: string) => invoke<string>("models_delete", { id });
export const settingsGet = () => invoke<FileConfig>("settings_get");
export const settingsSave = (cfg: FileConfig) => invoke<void>("settings_save", { cfg });