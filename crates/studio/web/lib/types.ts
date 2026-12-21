export type BinarySource = "explicit" | "env" | "config" | "install" | "path";

// Mirrors lmkit_studio::chat::ChatEvent exactly (serde tag "kind", lowercase
// variants) — the pinned wire contract on channel "lmkit://chat".
export type ChatEvent =
  | { kind: "token"; turn: number; text: string }
  | { kind: "done"; turn: number }
  | { kind: "error"; turn: number; message: string };

// Mirrors lmkit_studio::chat::ChatRequest (prompt + history of lowercase
// roles). `model` is the M4 picker's override: a nullable wire field —
// absent or null means "resolve from env/config server-side".
export interface ChatRequest {
  prompt: string;
  history: { role: "user" | "assistant"; content: string }[];
  model?: string | null;
}
export interface ServerStatus {
  running: boolean;
  pid: number | null;
  host: string;
  port: number;
  binary: string;
  binary_source: BinarySource;
}

// Mirrors lmkit_core::config::FileConfig — the optional config.toml
// defaults. None fields arrive omitted (or null) on the wire, so every key
// is optional/nullable. `max_tokens` keeps Rust's snake_case: struct fields
// carry their own serde casing, not Tauri's top-level camelCase mapping.
export interface FileConfig {
  host?: string | null;
  port?: number | null;
  model?: string | null;
  system?: string | null;
  backend?: string | null;
  max_tokens?: number | null;
  binary?: string | null;
}

// Mirrors lmkit_studio::models::ImportRequest (struct-level
// #[serde(rename_all = "camelCase")]): hfRepo/hfToken are camelCase on the
// wire even though the Rust fields are snake_case.
export interface ImportRequest {
  source: string;
  id?: string | null;
  hfRepo?: string | null;
  hfToken?: string | null;
}