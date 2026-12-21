//! lmkit-studio command layer: thin ports over lmkit-core for the Server,
//! Models, Settings and chat views. All environment-derived values are
//! injected (ServerCmds/ModelCmds/ChatCmds fields), so tests never mutate
//! process env. The `#[tauri::command]` wrappers fill the injections from
//! the real environment.

pub mod chat;
pub use chat::{ChatBridge, ChatCmds, ChatEvent, ChatRequest, Emitter};

pub mod models;
pub use models::{ImportRequest, ModelCmds};

use std::path::PathBuf;
use std::time::Duration;

use lmkit_core::{config, supervisor};

/// Re-exported so the integration tests and the frontend contract reference
/// one type.
pub use lmkit_core::supervisor::BinarySource;

/// Serializable snapshot of the server for the Server view.
#[derive(serde::Serialize)]
pub struct ServerStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub host: String,
    pub port: u16,
    pub binary: String,
    pub binary_source: BinarySource,
}

/// Server commands with every environment-derived value injected, so tests
/// never mutate process env: `state_dir` holds pid/log/config state,
/// `bin_env` stands in for `$LITERT_LM_BIN`, and `home`/`cwd` feed the
/// binary resolution chain.
pub struct ServerCmds {
    pub state_dir: PathBuf,
    pub bin_env: Option<String>,
    pub home: PathBuf,
    pub cwd: PathBuf,
}

impl ServerCmds {
    /// Live instance from the real environment: HOME else USERPROFILE else
    /// cwd (same home resolution as `supervisor::state_dir`, so the state
    /// dir and the binary resolution chain agree); `LMKIT_STATE_DIR`
    /// respected via lmkit_core.
    pub fn live() -> Result<Self, String> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| cwd.clone());
        Ok(Self {
            state_dir: supervisor::state_dir()?,
            bin_env: std::env::var("LITERT_LM_BIN").ok(),
            home,
            cwd,
        })
    }

    /// Config + binary resolution in one pass — (binary, source, host,
    /// port), config fallbacks applied — so `status` and `start` cannot
    /// disagree about what the server will run.
    fn effective(&self) -> Result<(String, BinarySource, String, u16), String> {
        let cfg = config::load(&config::path(&self.state_dir))?;
        let (binary, binary_source) = supervisor::resolve_binary_detailed(
            None,
            self.bin_env.as_deref(),
            cfg.binary.as_deref(),
            &self.home,
            &self.cwd,
        );
        let host = cfg
            .host
            .unwrap_or_else(|| supervisor::DEFAULT_HOST.to_string());
        let port = cfg.port.unwrap_or(supervisor::DEFAULT_PORT);
        Ok((binary, binary_source, host, port))
    }

    /// Config, effective binary and pid in one shot.
    pub fn status(&self) -> Result<ServerStatus, String> {
        let (binary, binary_source, host, port) = self.effective()?;
        let pid = supervisor::status(&self.state_dir)?;
        Ok(ServerStatus {
            running: pid.is_some(),
            pid,
            host,
            port,
            binary,
            binary_source,
        })
    }

    /// Start the resolved binary; `wait` polls `/v1/models` for at most that
    /// long before returning the pid.
    pub fn start(&self, wait: Option<Duration>) -> Result<u32, String> {
        let (binary, _, host, port) = self.effective()?;
        supervisor::start(
            Some(&binary),
            None,
            None,
            &host,
            port,
            wait,
            &self.state_dir,
        )
    }

    /// Terminate the server; true if a process was actually stopped.
    pub fn stop(&self) -> Result<bool, String> {
        supervisor::stop(&self.state_dir)
    }

    /// The last `lines` lines of the server log, oldest first; empty when
    /// there is no log yet.
    pub fn logs_tail(&self, lines: usize) -> Result<String, String> {
        let file = supervisor::log_file(&self.state_dir);
        let text = match std::fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
            Err(e) => return Err(format!("cannot read {}: {e}", file.display())),
        };
        // Slice from the end: `lines().rev().take(n).rev()` does not compile
        // (Take is not DoubleEndedIterator).
        let all: Vec<&str> = text.lines().collect();
        let start = all.len().saturating_sub(lines);
        Ok(all[start..].join("\n"))
    }
}

/// The Tauri command wrappers for the Server, Models, Settings and chat
/// views. They live in a module because tauri's command macro collides
/// with itself (`#[macro_export]` vs. the generated re-export) when a
/// `pub` command sits at the lib crate root; the re-export below keeps the
/// flat `lmkit_studio::server_status` path for `generate_handler!`.
pub mod commands {
    use std::sync::Arc;

    use lmkit_core::config::{self, FileConfig};
    use lmkit_core::{openai, supervisor};
    use tauri::Manager as _;

    use super::chat::{ChatBridge, ChatCmds, ChatRequest, TauriEmitter};
    use super::models::ImportRequest;
    use super::{ModelCmds, ServerCmds, ServerStatus};

    /// The Server view's status: running state, pid, effective host/port
    /// and binary.
    #[tauri::command]
    pub fn server_status() -> Result<ServerStatus, String> {
        ServerCmds::live()?.status()
    }

    /// Start the server and wait for readiness.
    #[tauri::command]
    pub fn server_start() -> Result<u32, String> {
        ServerCmds::live()?.start(Some(supervisor::READY_TIMEOUT))
    }

    /// Stop the server; true if a process was actually stopped.
    #[tauri::command]
    pub fn server_stop() -> Result<bool, String> {
        ServerCmds::live()?.stop()
    }

    /// Tail of the server log, oldest first (200 lines by default).
    #[tauri::command]
    pub fn server_logs(lines: Option<usize>) -> Result<String, String> {
        ServerCmds::live()?.logs_tail(lines.unwrap_or(200))
    }

    /// Start one chat turn: resolve host/port/model/system/max_tokens from
    /// config/env (the request's `model` wins when set), hand the turn to
    /// the managed bridge (which spawns the streaming threads), and return
    /// the turn id the frontend filters streamed events by. `Err` (e.g. the
    /// server is not running) surfaces to the invoke caller; nothing was
    /// spawned then.
    #[tauri::command]
    pub fn chat_send(app: tauri::AppHandle, req: ChatRequest) -> Result<u32, String> {
        let cmds = ChatCmds::live()?;
        let turn_target = cmds.effective(req.model.as_deref())?;
        let emitter = Arc::new(TauriEmitter(app.clone()));
        app.state::<ChatBridge>()
            .spawn_turn(emitter, &turn_target, &req.prompt, &req.history)
    }

    /// Cancel a running chat turn: the producer aborts the stream, the turn
    /// ends with `Done`, and the partial text is kept. False when the turn
    /// is unknown or already finished.
    #[tauri::command]
    pub fn chat_cancel(app: tauri::AppHandle, turn: u32) -> Result<bool, String> {
        Ok(app.state::<ChatBridge>().cancel_turn(turn))
    }

    /// Models the running server serves (no model resolution: this works
    /// before any model is registered).
    #[tauri::command]
    pub fn chat_models() -> Result<Vec<String>, String> {
        let cmds = ChatCmds::live()?;
        let (host, port) = cmds.addr()?;
        openai::models(&host, port)
    }

    /// List the local model registry (passthrough to litert-lm).
    #[tauri::command]
    pub fn models_list() -> Result<String, String> {
        ModelCmds::live()?.list()
    }

    /// Import a model into the registry.
    #[tauri::command]
    pub fn models_import(req: ImportRequest) -> Result<String, String> {
        ModelCmds::live()?.import(&req)
    }

    /// Rename a registry id.
    #[tauri::command]
    pub fn models_rename(old: String, new_id: String) -> Result<String, String> {
        ModelCmds::live()?.rename(&old, &new_id)
    }

    /// Delete a model from the registry.
    #[tauri::command]
    pub fn models_delete(id: String) -> Result<String, String> {
        ModelCmds::live()?.delete(&id)
    }

    /// The Settings view's config (a missing file reads as defaults).
    #[tauri::command]
    pub fn settings_get() -> Result<FileConfig, String> {
        config::load(&config::path(&supervisor::state_dir()?))
    }

    /// Persist the Settings view's config.
    #[tauri::command]
    pub fn settings_save(cfg: FileConfig) -> Result<(), String> {
        config::save(&config::path(&supervisor::state_dir()?), &cfg)
    }
}

pub use commands::{
    chat_cancel, chat_models, chat_send, models_delete, models_import, models_list, models_rename,
    server_logs, server_start, server_status, server_stop, settings_get, settings_save,
};

/// Run the desktop app: single instance, the managed chat bridge, the
/// Server/Models/Settings commands and the chat commands wired to the
/// Tauri invoke handler, and the frontend embedded from `web/dist`.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            use tauri::Manager as _;
            // A second launch just focuses the running window (capability
            // file and config both key the window as "main").
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        }))
        // One bridge for the app's lifetime: its turn counter must keep
        // increasing across sends so the frontend can tell turns apart.
        .manage(ChatBridge::new())
        .invoke_handler(tauri::generate_handler![
            server_status,
            server_start,
            server_stop,
            server_logs,
            chat_send,
            chat_cancel,
            chat_models,
            models_list,
            models_import,
            models_rename,
            models_delete,
            settings_get,
            settings_save
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
