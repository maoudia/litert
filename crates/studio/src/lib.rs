//! lmkit-studio command layer: thin ports over lmkit-core for the Server
//! view and the chat bridge. All environment-derived values are injected
//! (ServerCmds/ChatCmds fields), so tests never mutate process env. The
//! `#[tauri::command]` wrappers fill the injections from the real
//! environment.

pub mod chat;
pub use chat::{ChatBridge, ChatCmds, ChatEvent, ChatRequest, Emitter};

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

/// The Tauri command wrappers for the Server view. They live in a module
/// because tauri's command macro collides with itself (`#[macro_export]`
/// vs. the generated re-export) when a `pub` command sits at the lib crate
/// root; the re-export below keeps the flat `lmkit_studio::server_status`
/// path for `generate_handler!`.
pub mod commands {
    use lmkit_core::supervisor;

    use super::{ServerCmds, ServerStatus};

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
}

pub use commands::{server_logs, server_start, server_status, server_stop};

/// Run the desktop app: single instance, the four Server commands wired to
/// the Tauri invoke handler, and the frontend embedded from `web/dist`.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|_app, _args, _cwd| {}))
        .invoke_handler(tauri::generate_handler![
            server_status,
            server_start,
            server_stop,
            server_logs
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
