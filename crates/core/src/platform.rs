//! Platform process operations: liveness, termination, executable path, and
//! detached spawn. Kept thin so [`crate::supervisor`] stays pure logic; every
//! failure arm is reachable from tests (dead pids, bad binary paths).

/// True if a process with this pid exists.
pub fn alive(pid: u32) -> bool {
    imp::alive(pid)
}

/// Send a termination request to the process.
pub fn terminate(pid: u32) -> Result<(), String> {
    imp::terminate(pid)
}

/// Force the process to exit, for one that ignored `terminate`.
#[cfg(unix)]
pub fn kill(pid: u32) {
    // SAFETY: SIGKILL to the pid `stop` already identified as our server.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

/// Identity string for the pid-reuse guard in `stop`: the command line on
/// unix (a server started through a shebang script runs under the
/// interpreter, so the executable path is not enough), the executable path
/// on Windows (console scripts are native exes named after the tool).
pub fn process_identity(pid: u32) -> Option<String> {
    imp::process_identity(pid)
}

/// Spawn `bin args...` detached from the terminal, logging to `log_path`.
/// Returns the child pid.
pub fn detached_spawn(
    bin: &str,
    args: &[&str],
    log_path: &std::path::Path,
) -> std::io::Result<u32> {
    imp::detached_spawn(bin, args, log_path)
}

#[cfg(unix)]
mod imp {
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};

    // Test seam: on unix the server is spawned through `nohup`, which hides a
    // bad binary path until the fail-fast check. Tests override the launcher
    // to exercise the spawn-failure arm. Thread-local: no cross-test races.
    #[cfg(test)]
    thread_local! {
        pub(crate) static LAUNCHER_OVERRIDE: std::cell::RefCell<Option<String>> =
            const { std::cell::RefCell::new(None) };
    }

    #[cfg(test)]
    pub(crate) fn launcher_override() -> Option<String> {
        LAUNCHER_OVERRIDE.with(|l| l.borrow().clone())
    }

    #[cfg(not(test))]
    fn launcher_override() -> Option<String> {
        None
    }

    pub fn alive(pid: u32) -> bool {
        // Reap our own exited children first: a zombie still answers kill -0,
        // and a server that crashed while we are its parent would otherwise
        // look alive. waitpid only succeeds for our own children; anything
        // else falls through to the kill -0 probe.
        // SAFETY: waitpid with WNOHANG never blocks; pid comes from our pid
        // file or a freshly spawned child.
        let reaped =
            unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) };
        if reaped > 0 {
            return false;
        }
        // SAFETY: kill(2) with signal 0 only probes existence; no side effects.
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }

    pub fn terminate(pid: u32) -> Result<(), String> {
        // SAFETY: SIGTERM to the pid recorded in our pid file.
        let rc = unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!(
                "cannot terminate {pid}: {}",
                io::Error::last_os_error()
            ))
        }
    }

    /// `ps -o command=` shows the full argv, which is what identifies a
    /// server started through a shebang script (its executable is the
    /// interpreter, not the script).
    pub fn process_identity(pid: u32) -> Option<String> {
        command_line_with("ps", pid)
    }

    /// The command name is a parameter so tests can exercise the
    /// spawn-failure arm with a command that cannot exist.
    pub(super) fn command_line_with(cmd: &str, pid: u32) -> Option<String> {
        let out = Command::new(cmd)
            .args(["-p", &pid.to_string(), "-o", "command="])
            .output()
            .ok()?;
        let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if line.is_empty() { None } else { Some(line) }
    }

    pub fn detached_spawn(bin: &str, args: &[&str], log_path: &Path) -> io::Result<u32> {
        // nohup detaches from the terminal; it execs into `bin`, so the pid
        // we record is the server's own pid.
        let launcher = launcher_override().unwrap_or_else(|| "nohup".to_string());
        let log = open_log(log_path)?;
        let mut cmd = Command::new(launcher);
        cmd.arg(bin)
            .args(args)
            .stdin(Stdio::null())
            // One open, duplicated: a failed dup of a file we just opened is
            // not a recoverable state, and expect keeps it out of our code.
            .stdout(Stdio::from(log.try_clone().expect("duplicate log fd")))
            .stderr(Stdio::from(log));
        Ok(cmd.spawn()?.id())
    }

    fn open_log(log_path: &Path) -> io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        QueryFullProcessImageNameW, TerminateProcess,
    };

    /// GetExitCodeProcess returns this while a process is still running.
    /// windows-sys does not re-export the constant, so pin the WinNT.h value.
    const STILL_ACTIVE: u32 = 259;

    /// Detached: no console, not in our process group, survives this exit.
    /// Win32 DETACHED_PROCESS (0x0008) | CREATE_NEW_PROCESS_GROUP (0x0200),
    /// disjoint bits ORed at compile time. Kept as the folded literal so the
    /// `|` operator is not a mutation site: `|` and `^` are identical on
    /// disjoint bits and `&` is unobservable from the parent (Ruling 10).
    pub(super) const DETACHED_CREATION_FLAGS: u32 = 0x0000_0208;

    pub fn alive(pid: u32) -> bool {
        // SAFETY: handle obtained from OpenProcess is closed below; pid comes
        // from our pid file.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(handle, &mut code);
            CloseHandle(handle);
            ok != 0 && code == STILL_ACTIVE
        }
    }

    pub fn terminate(pid: u32) -> Result<(), String> {
        // SAFETY: OpenProcess/TerminateProcess on the pid from our pid file;
        // the handle is closed on every path.
        let ok = unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if handle.is_null() {
                0
            } else {
                let r = TerminateProcess(handle, 1);
                CloseHandle(handle);
                r
            }
        };
        if ok == 0 {
            Err(format!("cannot terminate {pid}"))
        } else {
            Ok(())
        }
    }

    pub fn process_identity(pid: u32) -> Option<String> {
        // SAFETY: handle from OpenProcess, closed below; QueryFullProcessImageNameW
        // writes at most buf.len() UTF-16 units.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return None;
            }
            let mut buf = [0u16; 4096];
            // lpdwSize is the buffer capacity on INPUT — it must start at
            // buf.len(); starting at 0 leaves the function nowhere to write.
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            identity_from_query(ok != 0, &buf, len as usize)
        }
    }

    /// Pure decision for the identity query result. Extracted so the failure
    /// arm is unit-testable on every platform that compiles it — the FFI call
    /// itself cannot be made to fail deterministically in CI (OpenProcess
    /// succeeds for the queryable same-user pids a runner has, where the
    /// query then succeeds too). `len > buf.len()` is a defensive bound (the
    /// API guarantees len <= capacity on success); None means "unknown
    /// identity" — the caller treats it as best-effort-kill-allowed, matching
    /// the unix path.
    pub(super) fn identity_from_query(ok: bool, buf: &[u16], len: usize) -> Option<String> {
        if !ok || len > buf.len() {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    pub fn detached_spawn(bin: &str, args: &[&str], log_path: &Path) -> io::Result<u32> {
        use std::os::windows::process::CommandExt;
        let log = open_log(log_path)?;
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .stdin(Stdio::null())
            // One open, duplicated: a failed dup of a file we just opened is
            // not a recoverable state, and expect keeps it out of our code.
            .stdout(Stdio::from(log.try_clone().expect("duplicate log fd")))
            .stderr(Stdio::from(log))
            .creation_flags(DETACHED_CREATION_FLAGS);
        Ok(cmd.spawn()?.id())
    }

    fn open_log(log_path: &Path) -> io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
    }
}

/// Test-only: override the unix spawn launcher (see `imp::launcher_override`).
#[cfg(all(test, unix))]
pub(crate) fn set_launcher_override(launcher: Option<String>) {
    imp::LAUNCHER_OVERRIDE.with(|l| *l.borrow_mut() = launcher);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Spawn and reap a process, returning its (now dead) pid.
    fn dead_pid() -> u32 {
        #[cfg(unix)]
        let mut cmd = Command::new("true");
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd");
            c.args(["/C", "exit", "0"]);
            c
        };
        let mut child = cmd.spawn().expect("spawn helper");
        let pid = child.id();
        child.wait().expect("wait helper");
        // windows: keep the process handle open so the process object outlives
        // the test. alive()'s exit-code path (GetExitCodeProcess on a dead
        // pid) is then deterministic — without the pin, OpenProcess may fail
        // after teardown and the && -> || mutant of alive() survives the
        // !alive assertion by the early return instead of the exit code.
        #[cfg(windows)]
        std::mem::forget(child);
        pid
    }

    #[test]
    fn live_process_is_alive_and_queryable() {
        let pid = std::process::id();
        assert!(alive(pid));
        assert!(process_identity(pid).is_some());
    }

    #[test]
    fn dead_process_is_not_alive_and_cannot_be_killed() {
        let pid = dead_pid();
        assert!(!alive(pid));
        assert!(process_identity(pid).is_none());
        assert!(terminate(pid).is_err());
    }

    /// The null-handle arms of terminate/process_identity need a pid
    /// OpenProcess REJECTS, not one it merely fails to kill: on windows a
    /// just-exited process object can linger (async teardown), so
    /// OpenProcess succeeds on a dead pid and the failure surfaces through
    /// the query/TerminateProcess paths instead. A pid outside the
    /// allocation range is rejected unconditionally.
    #[cfg(all(test, windows))]
    #[test]
    fn terminate_and_identity_fail_for_a_never_existing_pid() {
        let pid = u32::MAX;
        assert!(terminate(pid).is_err());
        assert!(process_identity(pid).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn alive_reports_truthfully_for_unreaped_children() {
        // waitpid(WNOHANG) returning 0 means "child still running", not
        // "dead": alive() must report a live child alive, and must reap an
        // exited-but-not-yet-waited child and report it dead.
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        assert!(alive(pid), "a live child must be reported alive");
        child.kill().unwrap();
        let dead_at = (0..100)
            .map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                !alive(pid)
            })
            .position(|dead| dead);
        assert!(
            dead_at.is_some(),
            "a killed child must be reaped and reported dead"
        );
        // Reap so the test leaves no zombie behind (clippy's
        // zombie-processes lint). The child is dead by this point, so
        // wait() cannot block: alive()'s internal waitpid may have
        // already reaped it — then wait() returns ECHILD, ignored.
        let _ = child.wait();
    }

    #[cfg(unix)]
    #[test]
    fn command_line_lookup_with_missing_tool_is_none() {
        // Exercises the spawn-failure arm of the ps lookup.
        assert!(super::imp::command_line_with("definitely_not_a_command", 1).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn identity_from_query_is_none_when_the_query_fails() {
        let buf = [0u16; 4];
        assert_eq!(super::imp::identity_from_query(false, &buf, 0), None);
        // The short-len case is the one a `||` -> `&&` condition mutant
        // turns into Some (the second operand alone is false, so `&&`
        // falls through to the decode).
        assert_eq!(super::imp::identity_from_query(false, &buf, 2), None);
    }

    #[cfg(windows)]
    #[test]
    fn identity_from_query_decodes_a_full_buffer() {
        // Boundary: len == buf.len() must decode — kills a `>` -> `>=`
        // condition mutant.
        let buf = [b'l' as u16, b'm' as u16, b'k' as u16];
        assert_eq!(
            super::imp::identity_from_query(true, &buf, buf.len()),
            Some("lmk".to_string())
        );
    }

    #[cfg(windows)]
    #[test]
    fn identity_from_query_decodes_a_partial_result() {
        let buf = [b'l' as u16, b'm' as u16, b'k' as u16];
        assert_eq!(
            super::imp::identity_from_query(true, &buf, 2),
            Some("lm".to_string())
        );
    }

    #[cfg(windows)]
    #[test]
    fn identity_from_query_rejects_an_over_capacity_len() {
        // Defensive bound: len > buf.len() is None, never a panic.
        let buf = [0u16; 2];
        assert_eq!(super::imp::identity_from_query(true, &buf, 3), None);
    }

    #[cfg(windows)]
    #[test]
    fn detached_creation_flags_pin_the_win32_values() {
        // DETACHED_PROCESS (0x0008) | CREATE_NEW_PROCESS_GROUP (0x0200).
        assert_eq!(
            super::imp::DETACHED_CREATION_FLAGS,
            0x0000_0008 | 0x0000_0200
        );
    }
}
