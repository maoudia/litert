export type BinarySource = "explicit" | "env" | "config" | "install" | "path";

// Mirrors lmkit_studio::chat::ChatEvent exactly (serde tag "kind", lowercase
// variants) — the pinned wire contract on channel "lmkit://chat".
export type ChatEvent =
  | { kind: "token"; turn: number; text: string }
  | { kind: "done"; turn: number }
  | { kind: "error"; turn: number; message: string };

// Mirrors lmkit_studio::chat::ChatRequest (prompt + history of lowercase
// roles). No model field in M3 — the model picker is M4.
export interface ChatRequest {
  prompt: string;
  history: { role: "user" | "assistant"; content: string }[];
}
export interface ServerStatus {
  running: boolean;
  pid: number | null;
  host: string;
  port: number;
  binary: string;
  binary_source: BinarySource;
}