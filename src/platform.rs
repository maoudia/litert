//! Platform process operations: liveness, termination, executable path, and
//! detached spawn. Kept thin so [`crate::server`] stays pure logic; every
//! failure arm is reachable from tests (dead pids, bad binary paths).

/// True if a process with this pid exists.
pub fn alive(pid: u32) -> bool {
    imp::alive(pid)
}

/// Send a termination request to the process.
pub fn terminate(pid: u32) -> Result<(), String> {
    imp::terminate(pid)
}

/// Executable path of the process, for the pid-reuse guard in `stop`.
pub fn image_path(pid: u32) -> Option<String> {
    imp::image_path(pid)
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

    /// macOS has no /proc; proc_pidpath (libproc) gives the executable path.
    #[cfg(target_os = "macos")]
    pub fn image_path(pid: u32) -> Option<String> {
        let mut buf = [0u8; 4096];
        // SAFETY: proc_pidpath writes at most buffersize bytes into buf.
        let n = unsafe { proc_pidpath(pid as i32, buf.as_mut_ptr(), buf.len() as u32) };
        if n <= 0 {
            return None;
        }
        Some(String::from_utf8_lossy(&buf[..n as usize]).into_owned())
    }

    #[cfg(target_os = "macos")]
    #[link(name = "proc")]
    unsafe extern "C" {
        fn proc_pidpath(pid: i32, buffer: *mut u8, buffersize: u32) -> i32;
    }

    /// Linux: /proc/<pid>/exe is a symlink to the executable.
    #[cfg(target_os = "linux")]
    pub fn image_path(pid: u32) -> Option<String> {
        std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()
            .map(|p| p.to_string_lossy().into_owned())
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
        QueryFullProcessImageNameW, STILL_ACTIVE, TerminateProcess,
    };

    pub fn alive(pid: u32) -> bool {
        // SAFETY: handle obtained from OpenProcess is closed below; pid comes
        // from our pid file.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle == 0 {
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
            if handle == 0 {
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

    pub fn image_path(pid: u32) -> Option<String> {
        // SAFETY: handle from OpenProcess, closed below; QueryFullProcessImageNameW
        // writes at most buf.len() UTF-16 units.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle == 0 {
                return None;
            }
            let mut buf = [0u16; 4096];
            let mut len = 0u32;
            // A failed query leaves len at 0, yielding "" — the pid-reuse
            // guard then refuses to kill, which is the safe direction.
            let _ = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(handle);
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        }
    }

    pub fn detached_spawn(bin: &str, args: &[&str], log_path: &Path) -> io::Result<u32> {
        use std::os::windows::process::CommandExt;
        // Detached: no console, not in our process group, survives this exit.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        let log = open_log(log_path)?;
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .stdin(Stdio::null())
            // One open, duplicated: a failed dup of a file we just opened is
            // not a recoverable state, and expect keeps it out of our code.
            .stdout(Stdio::from(log.try_clone().expect("duplicate log fd")))
            .stderr(Stdio::from(log))
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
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
        pid
    }

    #[test]
    fn live_process_is_alive_and_queryable() {
        let pid = std::process::id();
        assert!(alive(pid));
        assert!(image_path(pid).is_some());
    }

    #[test]
    fn dead_process_is_not_alive_and_cannot_be_killed() {
        let pid = dead_pid();
        assert!(!alive(pid));
        assert!(image_path(pid).is_none());
        assert!(terminate(pid).is_err());
    }
}
