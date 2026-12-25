//! lmkit-studio command layer: thin ports over lmkit-core for the Server,
//! Models, Settings and chat views. All environment-derived values are
//! injected (ServerCmds/ModelCmds/ChatCmds fields), so tests never mutate
//! process env. The GPUI views construct the live command structs from the
//! real environment.

pub mod address;
pub mod agent;
pub mod attach;
pub mod catalog;
pub mod chat;
pub mod engine;
pub mod integrations;
pub mod record;
pub use chat::{ChatBridge, ChatCmds, ChatEvent, ChatRequest, Emitter};

pub mod chat_state;
pub mod export;
pub mod logfilter;
pub mod markdown;
pub mod mcp;
pub mod modelconfig;
pub mod models;
pub mod presets;
pub mod preview;
pub mod projects;
pub mod remote;
pub mod skills;
pub mod sources;
pub mod speak;
pub mod stats;
pub mod storage;
pub mod store;
pub mod term;
pub mod tools;
pub mod ui;
pub mod web;
pub use models::{ImportRequest, ModelCmds};

use std::path::PathBuf;
use std::time::Duration;

use lmkit_core::{config, supervisor};

/// Re-exported so the integration tests and the frontend contract reference
/// one type.
pub use lmkit_core::supervisor::BinarySource;

/// Serializable snapshot of the server for the Server view.
#[derive(Clone, Debug, serde::Serialize)]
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
#[derive(Clone, Debug)]
pub struct ServerCmds {
    pub state_dir: PathBuf,
    pub bin_env: Option<String>,
    pub home: PathBuf,
    pub cwd: PathBuf,
}

/// `HOME`, else `USERPROFILE`, else the working directory.
pub(crate) fn home_dir(
    var: impl Fn(&str) -> Option<std::ffi::OsString>,
    cwd: &std::path::Path,
) -> PathBuf {
    var("HOME")
        .or_else(|| var("USERPROFILE"))
        .map_or_else(|| cwd.to_path_buf(), PathBuf::from)
}

impl ServerCmds {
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

    /// Empty the server log. A running server appends, so it carries on.
    pub fn logs_clear(&self) -> Result<(), String> {
        let file = supervisor::log_file(&self.state_dir);
        match std::fs::File::options()
            .write(true)
            .truncate(true)
            .open(&file)
        {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("cannot delete {}: {e}", file.display()))
            }
            _ => Ok(()),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_falls_back_to_the_profile_then_the_working_directory() {
        let home = |set: &'static [(&str, &str)]| {
            home_dir(
                |name| set.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()),
                std::path::Path::new("/cwd"),
            )
        };
        assert_eq!(
            home(&[("HOME", "/h"), ("USERPROFILE", "/u")]),
            PathBuf::from("/h")
        );
        assert_eq!(home(&[("USERPROFILE", "/u")]), PathBuf::from("/u"));
        assert_eq!(home(&[]), PathBuf::from("/cwd"));
    }

    #[test]
    fn a_log_that_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(supervisor::log_file(dir.path())).unwrap();
        let cmds = ServerCmds {
            state_dir: dir.path().to_path_buf(),
            bin_env: None,
            home: dir.path().to_path_buf(),
            cwd: dir.path().to_path_buf(),
        };
        let err = cmds.logs_tail(1).unwrap_err();
        assert!(err.starts_with("cannot read "), "{err}");
    }
}
