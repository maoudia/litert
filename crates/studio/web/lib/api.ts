import { invoke } from "@tauri-apps/api/core";
import type { ServerStatus } from "./types";

export const serverStatus = () => invoke<ServerStatus>("server_status");
export const serverStart = () => invoke<number>("server_start");
export const serverStop = () => invoke<boolean>("server_stop");
export const serverLogs = (lines = 200) => invoke<string>("server_logs", { lines });