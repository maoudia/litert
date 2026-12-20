//! Server command-layer tests: real processes spawned through the platform
//! layer against fake `litert-lm` binaries, with pid files in temp state
//! dirs. Never touches the real HOME and never mutates process env — every
//! environment-derived value goes through `ServerCmds` fields.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use lmkit_core::{config, supervisor};
use lmkit_studio::{BinarySource, ServerCmds};

// ------------------------------------------------------------- fake litert-lm

/// Fake binary file name. On Windows, CreateProcess resolves extension-less
/// names by appending `.exe`, so name the artifact with its real extension.
fn fake_name(base: &str) -> String {
    #[cfg(windows)]
    {
        format!("{base}.exe")
    }
    #[cfg(not(windows))]
    {
        base.to_string()
    }
}

fn compile_fake(cfg_flag: &str, base_name: &str) -> PathBuf {
    // Unique per test process: test files run as parallel processes.
    let out = std::env::temp_dir().join(fake_name(&format!("{base_name}_{}", std::process::id())));
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_server.rs");
    let status = std::process::Command::new("rustc")
        .args(["--edition", "2024", "--cfg", cfg_flag, "-o"])
        .arg(&out)
        .arg(&source)
        .status()
        .expect("run rustc to build a fake litert-lm");
    assert!(status.success(), "rustc failed to build {base_name}");
    out
}

// Each variant gets its own lazy static so variants compile independently.
macro_rules! fake_variant {
    ($name:ident, $cfg:expr, $base:expr) => {
        fn $name() -> &'static Path {
            static SLOT: OnceLock<PathBuf> = OnceLock::new();
            SLOT.get_or_init(|| compile_fake($cfg, $base)).as_path()
        }
    };
}

fake_variant!(fake_sleep, "fake_sleep", "fake_litert_lm_sleep");
fake_variant!(fake_fail, "fake_fail", "fake_litert_lm_fail");

// ------------------------------------------------------------------- wiring

/// `ServerCmds` over `state_dir` with fresh empty home/cwd temp dirs, so the
/// resolution chain's install-location checks find nothing and the PATH
/// fallback is exercised deterministically.
fn cmds(state_dir: &Path) -> ServerCmds {
    ServerCmds {
        state_dir: state_dir.to_path_buf(),
        bin_env: None,
        home: tempfile::tempdir().unwrap().keep(),
        cwd: tempfile::tempdir().unwrap().keep(),
    }
}

/// Same, with `$LITERT_LM_BIN` injected as `bin`.
fn cmds_with_bin(state_dir: &Path, bin: &Path) -> ServerCmds {
    ServerCmds {
        bin_env: Some(bin.to_str().expect("fake path is utf-8").to_string()),
        ..cmds(state_dir)
    }
}

// -------------------------------------------------------------------- tests

#[test]
fn status_when_never_started() {
    let dir = tempfile::tempdir().unwrap();
    let s = cmds(dir.path()).status().unwrap();
    assert!(!s.running);
    assert_eq!(s.pid, None);
    assert_eq!(s.host, "127.0.0.1");
    assert_eq!(s.port, 9379);
    assert_eq!(s.binary, "litert-lm"); // empty home/cwd -> PATH
    assert_eq!(s.binary_source, BinarySource::Path);
}

#[test]
fn start_stop_cycle() {
    let dir = tempfile::tempdir().unwrap();
    let cmds = cmds_with_bin(dir.path(), fake_sleep()); // wait=None: fast tests
    let pid = cmds.start(None).unwrap();
    assert!(pid > 0);
    let s = cmds.status().unwrap();
    assert!(s.running && s.pid == Some(pid));
    assert!(cmds.stop().unwrap()); // true: a process was stopped
    assert!(!cmds.status().unwrap().running);
}

#[test]
fn start_twice_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cmds = cmds_with_bin(dir.path(), fake_sleep());
    cmds.start(None).unwrap();
    let err = cmds.start(None).unwrap_err();
    assert!(err.contains("already running"), "{err}");
    cmds.stop().unwrap();
}

#[test]
fn start_fails_when_binary_dies() {
    // Warm the fake's first exec (a cold first exec of a fresh binary can
    // outlast the 300ms fail-fast window); the run below is what is timed.
    let _ = std::process::Command::new(fake_fail()).status();
    let dir = tempfile::tempdir().unwrap();
    let cmds = cmds_with_bin(dir.path(), fake_fail());
    let err = cmds.start(None).unwrap_err();
    assert!(err.contains("exited immediately"), "{err}");
}

#[test]
fn start_names_binary_when_spawn_fails() {
    // Determinism rule: no test may depend on PATH contents. Use a
    // nonexistent absolute path; the PATH-fallback name itself is pinned by
    // status_when_never_started and by the core resolver tests.
    let dir = tempfile::tempdir().unwrap();
    let missing = "/definitely/not/here/litert-lm";
    let cmds = cmds_with_bin(dir.path(), Path::new(missing));
    let err = cmds.start(None).unwrap_err();
    #[cfg(windows)]
    // Direct spawn fails up front, naming the binary.
    assert!(
        err.contains("cannot start") && err.contains(missing),
        "{err}"
    );
    #[cfg(unix)]
    // The server spawns through nohup, which execs the missing binary and
    // dies; the fail-fast check reports it (same split as the CLI lifecycle
    // tests).
    assert!(err.contains("exited immediately"), "{err}");
}

#[test]
fn status_reports_config_binary_and_source() {
    let dir = tempfile::tempdir().unwrap();
    let fake = fake_sleep().to_str().expect("fake path is utf-8");
    // Basic-string escaping: Windows paths carry backslashes, which are
    // invalid TOML escapes unless doubled.
    let escaped = fake.replace('\\', "\\\\").replace('"', "\\\"");
    std::fs::write(
        config::path(dir.path()),
        format!("binary = \"{escaped}\"\n"),
    )
    .unwrap();
    let s = cmds(dir.path()).status().unwrap();
    assert_eq!(s.binary, fake);
    assert_eq!(s.binary_source, BinarySource::ConfigFile);
    // $LITERT_LM_BIN wins over the config file (never spawned here: status
    // only resolves).
    let s = cmds_with_bin(dir.path(), Path::new("/env/wins/litert-lm"))
        .status()
        .unwrap();
    assert_eq!(s.binary, "/env/wins/litert-lm");
    assert_eq!(s.binary_source, BinarySource::Env);
}

#[test]
fn status_after_stale_pid_is_stopped() {
    // Spawn and reap a trivial child, then plant its dead pid in the pid
    // file: status must report not running.
    #[cfg(unix)]
    let mut cmd = std::process::Command::new("true");
    #[cfg(windows)]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "exit", "0"]);
        c
    };
    let mut child = cmd.spawn().expect("spawn helper");
    let pid = child.id();
    child.wait().expect("wait helper");
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(supervisor::pid_file(dir.path()), pid.to_string()).unwrap();
    let s = cmds(dir.path()).status().unwrap();
    assert!(!s.running);
    assert_eq!(s.pid, None);
}

#[test]
fn logs_missing_is_empty() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(cmds(dir.path()).logs_tail(200).unwrap(), "");
}

#[test]
fn logs_tail_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let text: String = (0..500).map(|i| format!("line {i}\n")).collect();
    std::fs::write(supervisor::log_file(dir.path()), &text).unwrap();
    let want: String = (490..500)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(cmds(dir.path()).logs_tail(10).unwrap(), want);
}
