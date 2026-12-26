//! Server process lifecycle: pid/log state under `~/.lmkit`, spawn,
//! stop, status. All paths and timings are injected so tests never touch the
//! real HOME or wait on production timeouts.

use std::ffi::OsString;
use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::{openai, platform};

pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 9379;
/// How long `start` waits for a freshly spawned server to answer.
pub const READY_TIMEOUT: Duration = Duration::from_secs(30);
/// Grace period `stop` gives the server to exit after SIGTERM.
pub const STOP_GRACE: Duration = Duration::from_secs(5);
/// How long `start` watches a new server for an immediate exit.
const START_GRACE: Duration = Duration::from_secs(1);

/// `$LMKIT_STATE_DIR`, else `$HOME/.lmkit` (or `$USERPROFILE`).
pub fn state_dir() -> Result<PathBuf, String> {
    state_dir_from(
        std::env::var_os("LMKIT_STATE_DIR"),
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
    )
}

fn state_dir_from(
    override_dir: Option<OsString>,
    home: Option<OsString>,
    profile: Option<OsString>,
) -> Result<PathBuf, String> {
    if let Some(dir) = override_dir {
        return Ok(PathBuf::from(dir));
    }
    let base =
        pick(home, profile).ok_or_else(|| "neither HOME nor USERPROFILE is set".to_string())?;
    Ok(Path::new(&base).join(".lmkit"))
}

/// Close the app's own folder to other people: it holds chats, and the tokens
/// of MCP servers. A folder the user chose keeps the rights they gave it.
pub fn keep_private(state_dir: &Path) {
    #[cfg(unix)]
    if state_dir.ends_with(".lmkit") {
        use std::os::unix::fs::PermissionsExt;
        // One that does not exist yet is closed when it is made.
        let _ = fs::set_permissions(state_dir, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = state_dir;
}

fn pick(home: Option<OsString>, profile: Option<OsString>) -> Option<OsString> {
    home.or(profile)
}

pub fn pid_file(state_dir: &Path) -> PathBuf {
    state_dir.join("server.pid")
}

pub fn log_file(state_dir: &Path) -> PathBuf {
    state_dir.join("server.log")
}

fn read_pid(state_dir: &Path) -> Option<u32> {
    let text = fs::read_to_string(pid_file(state_dir)).ok()?;
    text.trim().parse().ok()
}

/// Spawn `litert-lm serve` detached; returns the server pid.
///
/// `wait`: poll `/v1/models` for up to this long before returning Ok.
pub fn start(
    binary: Option<&str>,
    bin_env: Option<&str>,
    config: Option<&str>,
    host: &str,
    port: u16,
    wait: Option<Duration>,
    state_dir: &Path,
) -> Result<u32, String> {
    if let Some(pid) = read_pid(state_dir)
        && platform::alive(pid)
    {
        return Err(format!("server already running (pid {pid})"));
    }

    let bin = resolve_binary(binary, bin_env);
    fs::create_dir_all(state_dir)
        .map_err(|e| format!("cannot create {}: {e}", state_dir.display()))?;
    keep_private(state_dir);
    let log_path = log_file(state_dir);

    let port_s = port.to_string();
    let mut args: Vec<&str> = vec!["serve", "--host", host, "--port", &port_s];
    if let Some(config) = config {
        args.extend(["--config", config]);
    }
    let pid = platform::detached_spawn(&bin, &args, &log_path)
        .map_err(|e| format!("cannot start `{bin}`: {e}"))?;
    fs::write(pid_file(state_dir), pid.to_string())
        .map_err(|e| format!("cannot write pid file: {e}"))?;

    // Best-effort fail-fast: a bad binary path or an in-use port usually dies
    // within milliseconds; report it now instead of pretending success.
    // Polled, so a dead server is reported at once; the window is long enough
    // for a busy machine to let it die.
    let deadline = Instant::now() + START_GRACE;
    while platform::alive(pid) && !deadline_passed(Instant::now(), deadline) {
        std::thread::sleep(Duration::from_millis(20));
    }
    if !platform::alive(pid) {
        return Err(format!(
            "server exited immediately; see {}",
            log_path.display()
        ));
    }

    if let Some(timeout) = wait {
        openai::wait_ready(host, port, timeout)
            .map_err(|e| format!("{e}; see {}", log_path.display()))?;
    }
    Ok(pid)
}

/// Terminate the server; returns true if a process was actually stopped.
pub fn stop(state_dir: &Path) -> Result<bool, String> {
    stop_with_grace(state_dir, STOP_GRACE)
}

pub fn stop_with_grace(state_dir: &Path, grace: Duration) -> Result<bool, String> {
    let Some(pid) = read_pid(state_dir) else {
        return Ok(false);
    };
    // kill(0) would signal the caller's ENTIRE process group, and 0 is
    // never a real server pid: a corrupt pid file must error out before
    // anything is signalled.
    if pid == 0 {
        return Err(format!(
            "corrupt pid file {}: contains 0; remove it manually",
            pid_file(state_dir).display()
        ));
    }
    if !platform::alive(pid) {
        let _ = fs::remove_file(pid_file(state_dir));
        return Ok(false);
    }
    // Guard against pid reuse: only kill something that still looks like
    // litert. An unqueryable identity (None) is allowed through — best effort.
    let identity = platform::process_identity(pid);
    if let Some(id) = identity.as_deref().filter(|id| !id.contains("litert")) {
        return Err(format!(
            "pid {pid} does not look like litert-lm (`{id}`); remove {} manually",
            pid_file(state_dir).display()
        ));
    }
    // A terminate error here is almost always "already gone"; wait_dead below
    // makes the real decision, so the error itself needs no separate branch.
    let _ = platform::terminate(pid);
    // A server holding a loaded engine can ignore SIGTERM.
    #[cfg(unix)]
    ensure_dead(pid, &mut || wait_dead(pid, grace), &mut || {
        platform::kill(pid)
    })?;
    #[cfg(not(unix))]
    let _ = grace;
    let _ = fs::remove_file(pid_file(state_dir));
    Ok(true)
}

#[cfg(unix)]
fn wait_dead(pid: u32, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    while !deadline_passed(Instant::now(), deadline) {
        if !platform::alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Pure boundary decision for `wait_dead`: the grace window is spent once
/// `now` reaches `deadline` (inclusive). Extracted so the equality case is
/// unit-testable — in the real loop `Instant::now() == deadline` is a
/// nanosecond-exact coincidence no sleep-based test can force.
fn deadline_passed(now: Instant, deadline: Instant) -> bool {
    now >= deadline
}

/// Pid of the server we started, if it is still alive.
pub fn status(state_dir: &Path) -> Result<Option<u32>, String> {
    Ok(read_pid(state_dir).filter(|pid| platform::alive(*pid)))
}

pub fn port_open(host: &str, port: u16) -> bool {
    let Ok(mut addrs) = (crate::openai::client_host(host), port).to_socket_addrs() else {
        return false;
    };
    addrs.any(|addr| TcpStream::connect(addr).is_ok())
}

/// Escalate to `kill` if the process has not died, and report a survivor.
#[cfg(unix)]
fn ensure_dead(
    pid: u32,
    dead: &mut dyn FnMut() -> bool,
    kill: &mut dyn FnMut(),
) -> Result<(), String> {
    if dead() {
        return Ok(());
    }
    kill();
    if dead() {
        Ok(())
    } else {
        Err(format!("pid {pid} survived SIGKILL"))
    }
}

/// Run the server in the foreground, inheriting stdio (no pid file).
pub fn serve(
    binary: Option<&str>,
    bin_env: Option<&str>,
    config: Option<&str>,
    host: &str,
    port: u16,
) -> Result<(), String> {
    let bin = resolve_binary(binary, bin_env);
    let port_s = port.to_string();
    let mut args: Vec<&str> = vec!["serve", "--host", host, "--port", &port_s];
    if let Some(config) = config {
        args.extend(["--config", config]);
    }
    passthrough(&bin, &args)
}

/// Run the `litert-lm` binary with `args`, inheriting stdio. Used by
/// `lmkit model ...` and `lmkit serve`.
pub fn passthrough(bin: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(bin)
        .args(args)
        .status()
        .map_err(|e| format!("cannot run `{bin}`: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{bin} {}` failed: {status:?}", args.join(" ")))
    }
}

/// `--binary` > `$LITERT_LM_BIN` > `litert-lm` on PATH.
pub fn resolve_binary(explicit: Option<&str>, from_env: Option<&str>) -> String {
    if let Some(b) = explicit {
        return b.to_string();
    }
    if let Some(b) = from_env {
        return b.to_string();
    }
    "litert-lm".to_string()
}

/// How the effective `litert-lm` path was chosen (Server view shows this).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BinarySource {
    Explicit, // Settings override (M4 wires this; today: nothing sets it)
    Env,      // $LITERT_LM_BIN
    #[serde(rename = "config")] // wire contract: serde's lowercase rule would give "configfile"
    ConfigFile, // config.toml `binary` key
    Install,  // a common install location that exists
    Path,     // bare `litert-lm`, resolved on PATH at spawn time
}

impl std::fmt::Display for BinarySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            BinarySource::Explicit => "explicit path",
            BinarySource::Env => "environment LITERT_LM_BIN",
            BinarySource::ConfigFile => "config.toml",
            BinarySource::Install => "install location",
            BinarySource::Path => "PATH",
        };
        f.write_str(s)
    }
}

/// Resolve the litert-lm binary: explicit > env > config.toml `binary` >
/// common install locations > PATH. Pure: home/cwd are parameters, never
/// read from env here, so tests inject temp dirs. Returns (path, source).
///
/// Install candidates, first existing wins (venv layout is platform-dependent):
/// 1. `<home>/.local/bin/litert-lm[.exe]`   (pipx)
/// 2. `<cwd>/.venv/bin/litert-lm[.exe]`     (unix) / `.venv/Scripts/...` (windows)
/// 3. `<home>/.venv/bin/litert-lm[.exe]`    (unix) / `.venv/Scripts/...` (windows)
///
/// Note: the CLI keeps using the 2-arg `resolve_binary` (frozen behavior,
/// M1 anti-goal); this chain is for the studio until the CLI adopts it.
///
/// The exe suffix ("" unix / ".exe" windows) and venv dir ("bin" unix /
/// "Scripts" windows) are chosen with inline `#[cfg]` expressions inside
/// this function — no separate helper — so per-OS function coverage stays
/// at 100% (each OS only compiles its own branch).
pub fn resolve_binary_detailed(
    explicit: Option<&str>,
    bin_env: Option<&str>,
    config_binary: Option<&str>,
    home: &Path,
    cwd: &Path,
) -> (String, BinarySource) {
    if let Some(b) = explicit {
        return (b.to_string(), BinarySource::Explicit);
    }
    if let Some(b) = bin_env {
        return (b.to_string(), BinarySource::Env);
    }
    if let Some(b) = config_binary {
        return (b.to_string(), BinarySource::ConfigFile);
    }
    #[cfg(windows)]
    let (exe, venv_dir) = (".exe", "Scripts");
    #[cfg(not(windows))]
    let (exe, venv_dir) = ("", "bin");
    let name = format!("litert-lm{exe}");
    let candidates = [
        home.join(".local/bin").join(&name),
        cwd.join(".venv").join(venv_dir).join(&name),
        home.join(".venv").join(venv_dir).join(&name),
    ];
    for candidate in candidates {
        if candidate.is_file() {
            return (candidate.display().to_string(), BinarySource::Install);
        }
    }
    ("litert-lm".to_string(), BinarySource::Path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_process_is_killed_only_if_it_outlives_the_first_wait() {
        let run = |answers: &[bool]| {
            let mut answers = answers.iter().copied();
            let mut killed = false;
            let result = ensure_dead(7, &mut || answers.next().unwrap(), &mut || killed = true);
            (result, killed)
        };
        assert_eq!(run(&[true]), (Ok(()), false));
        assert_eq!(run(&[false, true]), (Ok(()), true));
        assert_eq!(
            run(&[false, false]),
            (Err("pid 7 survived SIGKILL".into()), true)
        );
    }

    #[cfg(unix)]
    #[test]
    fn only_the_apps_own_folder_is_closed_to_others() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        for (name, rights) in [(".lmkit", 0o700), ("chosen", 0o755)] {
            let dir = home.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            keep_private(&dir);
            let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, rights, "{name}");
        }
    }

    #[test]
    fn state_dir_prefers_override_then_home_then_profile() {
        let dir = state_dir_from(
            Some(OsString::from("/tmp/override")),
            Some(OsString::from("/home/x")),
            Some(OsString::from("C:\\Users\\x")),
        )
        .unwrap();
        assert_eq!(dir, PathBuf::from("/tmp/override"));

        let dir = state_dir_from(None, Some(OsString::from("/home/x")), None).unwrap();
        assert_eq!(dir, PathBuf::from("/home/x/.lmkit"));

        let dir = state_dir_from(None, None, Some(OsString::from("C:\\Users\\x"))).unwrap();
        assert_eq!(dir, PathBuf::from("C:\\Users\\x/.lmkit"));

        let err = state_dir_from(None, None, None).unwrap_err();
        assert!(err.contains("HOME"));
    }

    #[test]
    fn resolves_binary_by_priority() {
        assert_eq!(
            resolve_binary(Some("/x/litert-lm"), Some("/env")),
            "/x/litert-lm"
        );
        assert_eq!(resolve_binary(None, Some("/env")), "/env");
        assert_eq!(resolve_binary(None, None), "litert-lm");
    }

    #[test]
    fn read_pid_handles_missing_and_garbage() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_pid(dir.path()), None);
        fs::write(pid_file(dir.path()), "abc\n").unwrap();
        assert_eq!(read_pid(dir.path()), None);
        fs::write(pid_file(dir.path()), " 4242\n").unwrap();
        assert_eq!(read_pid(dir.path()), Some(4242));
    }

    #[cfg(unix)]
    #[test]
    fn deadline_boundary_is_inclusive_and_ordered() {
        let t = Instant::now();
        let later = t + Duration::from_secs(1);
        // Before the deadline: keep waiting (window not spent).
        assert!(!deadline_passed(t, later));
        // Exactly at the deadline: the grace window is spent.
        assert!(deadline_passed(t, t));
        // Past the deadline: spent.
        assert!(deadline_passed(later, t));
    }

    #[test]
    fn port_open_detects_listeners() {
        use std::time::Duration;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(port_open("127.0.0.1", port));
        drop(listener);
        // A just-closed listener can keep answering for a brief moment while
        // the kernel finishes teardown (observed under parallel load), so
        // poll briefly instead of racing it; a genuinely held port still
        // fails the test. map+position keeps the loop branch-free so every
        // line is exercised on the first pass.
        let closed_at = (0..300)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(10));
                !port_open("127.0.0.1", port)
            })
            .position(|closed| closed);
        assert!(closed_at.is_some(), "port {port} never closed");
        // Unresolvable host -> false without panic.
        assert!(!port_open("no.such.host.invalid", 1));
    }

    #[test]
    fn start_fails_when_state_dir_cannot_be_created() {
        let dir = tempfile::tempdir().unwrap();
        // A regular file blocks creating directories under it.
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "x").unwrap();
        let state = blocker.join("sub");
        let err = start(None, None, None, "127.0.0.1", 1, None, &state).unwrap_err();
        assert!(err.contains("cannot create"), "{err}");
    }

    #[test]
    fn start_fails_when_pid_file_unwritable() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the pid file should be. "true" exits at once, so
        // nothing is left running when the pid write fails.
        std::fs::create_dir(dir.path().join("server.pid")).unwrap();
        let err = start(Some("true"), None, None, "127.0.0.1", 1, None, dir.path()).unwrap_err();
        assert!(err.contains("cannot write pid file"), "{err}");
    }

    #[test]
    fn resolution_chain_order_and_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let cwd = tmp.path();
        // explicit wins over everything
        assert_eq!(
            resolve_binary_detailed(Some("/x/lm"), Some("/e/lm"), Some("/c/lm"), home, cwd),
            ("/x/lm".to_string(), BinarySource::Explicit)
        );
        // env next
        assert_eq!(
            resolve_binary_detailed(None, Some("/e/lm"), Some("/c/lm"), home, cwd),
            ("/e/lm".to_string(), BinarySource::Env)
        );
        // config next
        assert_eq!(
            resolve_binary_detailed(None, None, Some("/c/lm"), home, cwd),
            ("/c/lm".to_string(), BinarySource::ConfigFile)
        );
        // nothing set, nothing installed -> PATH name
        assert_eq!(
            resolve_binary_detailed(None, None, None, home, cwd),
            ("litert-lm".to_string(), BinarySource::Path)
        );
    }

    #[test]
    fn install_locations_are_checked_in_order() {
        // Platform-aware so the same test runs on all 3 OSes and covers both
        // cfg branches across the CI matrix (exe suffix + venv dir name).
        #[cfg(windows)]
        let (exe, venv_dir) = ("litert-lm.exe", "Scripts");
        #[cfg(not(windows))]
        let (exe, venv_dir) = ("litert-lm", "bin");
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let cwd = tmp.path().join("cwd");
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::create_dir_all(cwd.join(".venv").join(venv_dir)).unwrap();
        std::fs::write(home.join(".local/bin").join(exe), b"").unwrap();
        std::fs::write(cwd.join(".venv").join(venv_dir).join(exe), b"").unwrap();
        // pipx location wins (first in chain)
        assert_eq!(
            resolve_binary_detailed(None, None, None, &home, &cwd),
            (
                home.join(".local/bin").join(exe).display().to_string(),
                BinarySource::Install
            )
        );
        // remove pipx one; cwd/.venv wins next
        std::fs::remove_file(home.join(".local/bin").join(exe)).unwrap();
        assert_eq!(
            resolve_binary_detailed(None, None, None, &home, &cwd),
            (
                cwd.join(".venv")
                    .join(venv_dir)
                    .join(exe)
                    .display()
                    .to_string(),
                BinarySource::Install
            )
        );
        // remove it too; ~/.venv is the third candidate
        std::fs::remove_file(cwd.join(".venv").join(venv_dir).join(exe)).unwrap();
        std::fs::create_dir_all(home.join(".venv").join(venv_dir)).unwrap();
        std::fs::write(home.join(".venv").join(venv_dir).join(exe), b"").unwrap();
        assert_eq!(
            resolve_binary_detailed(None, None, None, &home, &cwd),
            (
                home.join(".venv")
                    .join(venv_dir)
                    .join(exe)
                    .display()
                    .to_string(),
                BinarySource::Install
            )
        );
    }

    #[test]
    fn binary_source_display_strings() {
        for (src, want) in [
            (BinarySource::Explicit, "explicit path"),
            (BinarySource::Env, "environment LITERT_LM_BIN"),
            (BinarySource::ConfigFile, "config.toml"),
            (BinarySource::Install, "install location"),
            (BinarySource::Path, "PATH"),
        ] {
            assert_eq!(src.to_string(), want);
        }
    }

    #[test]
    fn binary_source_wire_strings() {
        // Frontend contract (Task 3 types.ts): "explicit"|"env"|"config"|
        // "install"|"path". serde's lowercase rule maps ConfigFile to
        // "configfile", hence the per-variant rename on the enum.
        for (src, want) in [
            (BinarySource::Explicit, "explicit"),
            (BinarySource::Env, "env"),
            (BinarySource::ConfigFile, "config"),
            (BinarySource::Install, "install"),
            (BinarySource::Path, "path"),
        ] {
            assert_eq!(serde_json::to_value(src).unwrap(), serde_json::json!(want));
        }
    }

    #[test]
    fn state_dir_derives_from_the_real_environment() {
        // The public entry point reads the process env; it must return a
        // path derived from HOME (or the override), never a constant empty
        // path. Env cannot be injected in-process, so the missing-env Err
        // arm is unreachable here — its contract is exercised against
        // state_dir_from directly, and expect() keeps the uncovered-region
        // count at zero under the coverage gate.
        let dir = state_dir().expect("HOME is set in any test environment");
        assert!(
            !dir.as_os_str().is_empty(),
            "state_dir() must derive a path from the environment"
        );
    }

    #[test]
    fn config_parses_binary_key() {
        let dir = tempfile::tempdir().unwrap();
        let file = crate::config::path(dir.path());
        std::fs::write(&file, "binary = \"/opt/litert-lm\"\n").unwrap();
        let cfg = crate::config::load(&file).unwrap();
        assert_eq!(cfg.binary.as_deref(), Some("/opt/litert-lm"));
    }

    /// Windows counterpart of `lifecycle_tests::stop_refuses_a_zero_pid_file`:
    /// the pid-0 guard must reject a corrupt pid file before signalling
    /// anything. Runs the scenario DIRECTLY — no setsid child: Windows has
    /// no kill(0)-style group signalling, and even a regressed guard cannot
    /// cascade (worst case, this test's assertion fails cleanly).
    #[cfg(windows)]
    #[test]
    fn stop_refuses_a_zero_pid_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(pid_file(dir.path()), "0\n").unwrap();
        let err = stop(dir.path()).unwrap_err();
        assert!(err.contains("corrupt pid file"), "{err}");
        // Nothing was signalled and nothing was deleted: the corrupt file
        // is the owner's to fix (same contract as the unix test).
        assert!(pid_file(dir.path()).exists());
    }
}

/// Lifecycle tests needing real processes: fake `litert-lm` server scripts,
/// dead pids, and the pid-reuse identity guard. Unix-only because the fake
/// servers are `#!/bin/sh` scripts and the identity guard shells out to `ps`.
#[cfg(all(test, unix))]
mod lifecycle_tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::time::Duration;

    /// Write an executable `#!/bin/sh` script. The name must contain
    /// "litert" so the pid-reuse identity guard recognizes it as ours.
    fn fake_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A well-behaved fake server: answers SIGTERM by exiting at once.
    fn polite_server(dir: &Path) -> PathBuf {
        fake_script(dir, "litert-lm-fake", "trap 'exit 0' TERM\nsleep 5 &\nwait")
    }

    #[test]
    fn stop_reports_false_for_missing_and_stale_pids() {
        let dir = tempfile::tempdir().unwrap();
        // Nothing was ever started: nothing to stop, no error. The read-back
        // pin also guards the call: stop must only ever see what we wrote.
        assert_eq!(read_pid(dir.path()), None);
        assert!(!stop(dir.path()).unwrap());
        assert!(!stop_with_grace(dir.path(), Duration::from_secs(5)).unwrap());
        // Stale pid file: the process is gone. stop must report false and
        // clean the pid file up — not claim it stopped something.
        let mut child = Command::new("true").spawn().unwrap();
        let pid = child.id();
        child.wait().unwrap(); // exited AND reaped: a stale pid
        fs::write(pid_file(dir.path()), pid.to_string()).unwrap();
        assert_eq!(read_pid(dir.path()), Some(pid));
        assert!(!stop_with_grace(dir.path(), Duration::from_secs(5)).unwrap());
        assert!(
            !pid_file(dir.path()).exists(),
            "stale pid file must be removed"
        );
    }

    #[test]
    fn stop_terminates_a_running_server() {
        let tmp = tempfile::tempdir().unwrap();
        let script = polite_server(tmp.path());
        let dir = tempfile::tempdir().unwrap();

        // The engine: stop_with_grace kills the server, reports true, and
        // removes the pid file. The read-back pin also guards the call:
        // stop must only ever see the pid we wrote.
        let mut child = Command::new(&script).spawn().unwrap();
        fs::write(pid_file(dir.path()), child.id().to_string()).unwrap();
        assert_eq!(read_pid(dir.path()), Some(child.id()));
        assert!(stop_with_grace(dir.path(), Duration::from_secs(5)).unwrap());
        assert!(!pid_file(dir.path()).exists());
        // wait_dead already reaped the child; wait() may report ECHILD.
        let _ = child.wait();

        // The wrapper: stop() reports the same real stop.
        let mut child = Command::new(&script).spawn().unwrap();
        fs::write(pid_file(dir.path()), child.id().to_string()).unwrap();
        assert_eq!(read_pid(dir.path()), Some(child.id()));
        assert!(stop(dir.path()).unwrap());
        let _ = child.wait();
    }

    #[test]
    fn stop_refuses_a_reused_pid_that_is_not_litert() {
        // Pid reuse guard: the pid file names a live process that is not
        // litert. stop must refuse and leave that process alone.
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(pid_file(dir.path()), child.id().to_string()).unwrap();
        assert_eq!(read_pid(dir.path()), Some(child.id()));
        let err = stop_with_grace(dir.path(), Duration::from_millis(300)).unwrap_err();
        assert!(err.contains("does not look like litert-lm"), "{err}");
        assert!(
            platform::alive(child.id()),
            "the guard must not kill a non-litert pid"
        );
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// A pid file containing `0` must never reach `terminate`: kill(0,
    /// SIGTERM) signals the caller's ENTIRE process group (the SIGTERM
    /// cascade of Task 2). The scenario therefore never runs in this
    /// process: the test re-executes itself in a child that owns its
    /// process group (`setsid`), so even a regressed guard — or a
    /// cargo-mutants inversion of it — kills only the child, and this test
    /// fails cleanly on the child's death instead of taking the harness
    /// down.
    #[test]
    fn stop_refuses_a_zero_pid_file() {
        const CHILD_ENV: &str = "LMKIT_ZERO_PID_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            // Child: run the scenario for real. Own your own process
            // group first, so a regressed pid-0 guard signals only this
            // child's group, never the harness's. setsid runs here rather
            // than in a pre_exec closure because exec() discards a
            // closure's counters before any coverage profile is written —
            // the region gate would count them uncovered forever. Its only
            // failure, EPERM, means "already a group leader": a freshly
            // exec'd child never is.
            unsafe { libc::setsid() };
            let dir = tempfile::tempdir().unwrap();
            fs::write(pid_file(dir.path()), "0\n").unwrap();
            let err = stop(dir.path()).unwrap_err();
            assert!(err.contains("corrupt pid file"), "{err}");
            // Nothing was signalled and nothing was deleted: the corrupt
            // file is the owner's to fix (same contract as the pid-reuse
            // refusal).
            assert!(pid_file(dir.path()).exists());
            return;
        }
        // Parent: re-run this exact test in an isolated child. "1 passed"
        // pins that the child actually ran the scenario (a filter typo
        // would otherwise pass vacuously with 0 tests).
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("lifecycle_tests::stop_refuses_a_zero_pid_file")
            .env(CHILD_ENV, "1");
        let out = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "child must run the scenario and pass; status: {:?}\n{stdout}",
            out.status
        );
    }

    #[test]
    fn stop_force_kills_a_server_that_ignores_sigterm() {
        let tmp = tempfile::tempdir().unwrap();
        // The script marks readiness AFTER installing the TERM trap, so the
        // test never races the trap installation (a TERM before it would
        // kill the shell by default disposition).
        let script = fake_script(
            tmp.path(),
            "litert-lm-ignorer",
            "trap '' TERM\ntouch \"$(dirname \"$0\")/ready\"\nsleep 3\ntouch \"$(dirname \"$0\")/survived\"",
        );
        let mut child = Command::new(&script).spawn().unwrap();
        let dir = tempfile::tempdir().unwrap();
        fs::write(pid_file(dir.path()), child.id().to_string()).unwrap();
        assert_eq!(read_pid(dir.path()), Some(child.id()));
        let ready = tmp.path().join("ready");
        let ready_at = (0..100)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(50));
                ready.exists()
            })
            .position(|ready| ready);
        assert!(ready_at.is_some(), "ignorer script never became ready");
        assert!(stop_with_grace(dir.path(), Duration::from_millis(300)).unwrap());
        assert!(!pid_file(dir.path()).exists());
        // Killed, not left to finish its own sleep. (`alive` may already
        // have reaped it, so the wait's result says nothing.)
        let _ = child.wait();
        assert!(!tmp.path().join("survived").exists());
    }

    #[test]
    fn start_returns_the_pid_of_a_running_server() {
        let tmp = tempfile::tempdir().unwrap();
        let script = polite_server(tmp.path());
        let dir = tempfile::tempdir().unwrap();
        let pid = start(
            Some(script.to_str().unwrap()),
            None,
            None,
            "127.0.0.1",
            1,
            None,
            dir.path(),
        )
        .unwrap();
        // start must hand back a real pid — never a fabricated one.
        assert!(pid > 0, "start returned the non-pid {pid}");
        assert!(platform::alive(pid));
        assert_eq!(read_pid(dir.path()), Some(pid));
        assert_eq!(status(dir.path()).unwrap(), Some(pid));
        // Cleanup through the real stop path double-checks it.
        assert!(stop(dir.path()).unwrap());
    }

    #[test]
    fn start_fails_when_the_server_exits_immediately() {
        // Fail-fast: a binary that dies within the grace window must be
        // reported as an error, not a successful start. Absolute path: no
        // PATH dependence.
        let dir = tempfile::tempdir().unwrap();
        let err = start(
            Some("/bin/true"),
            None,
            None,
            "127.0.0.1",
            1,
            None,
            dir.path(),
        )
        .unwrap_err();
        assert!(err.contains("server exited immediately"), "{err}");
    }

    #[test]
    fn status_reflects_the_pid_file_and_liveness() {
        let dir = tempfile::tempdir().unwrap();
        // No pid file at all: no server.
        assert_eq!(status(dir.path()).unwrap(), None);
        // Live pid recorded in the file.
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        fs::write(pid_file(dir.path()), child.id().to_string()).unwrap();
        assert_eq!(status(dir.path()).unwrap(), Some(child.id()));
        // Stale pid file: process gone, so no server.
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(status(dir.path()).unwrap(), None);
    }

    #[test]
    fn passthrough_and_serve_propagate_binary_outcomes() {
        let tmp = tempfile::tempdir().unwrap();
        let ok = fake_script(tmp.path(), "litert-ok", "exit 0");
        let fail = fake_script(tmp.path(), "litert-fail", "exit 3");
        // passthrough: success is Ok, non-zero exit is Err, spawn failure is
        // Err — all three propagated to the caller.
        assert!(passthrough(ok.to_str().unwrap(), &["serve"]).is_ok());
        let err = passthrough(fail.to_str().unwrap(), &["serve"]).unwrap_err();
        assert!(err.contains("failed"), "{err}");
        let err = passthrough("/nonexistent-litert-lm", &[]).unwrap_err();
        assert!(err.contains("cannot run"), "{err}");
        // serve builds the argv and delegates to passthrough: same contract.
        assert!(serve(Some(ok.to_str().unwrap()), None, None, "127.0.0.1", 1).is_ok());
        let err = serve(Some(fail.to_str().unwrap()), None, None, "127.0.0.1", 1).unwrap_err();
        assert!(err.contains("failed"), "{err}");
    }
}

#[cfg(all(test, unix))]
mod launcher_tests {
    #[test]
    fn start_reports_unusable_launcher() {
        // On unix the server spawns through `nohup`, so a bad binary path is
        // only caught by the fail-fast check; a missing launcher is caught at
        // spawn time. The override exercises that spawn-failure arm.
        crate::platform::set_launcher_override(Some("definitely_not_a_launcher_xyz".to_string()));
        let dir = tempfile::tempdir().unwrap();
        let err = super::start(
            Some("/bin/true"),
            None,
            None,
            "127.0.0.1",
            1,
            None,
            dir.path(),
        )
        .unwrap_err();
        assert!(err.contains("cannot start"), "{err}");
        crate::platform::set_launcher_override(None);
    }
}
