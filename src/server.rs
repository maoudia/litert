use std::fs;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runtime state lives in ~/.litert-cli (pid + log files).
fn runtime_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or_else(|| "HOME is not set".to_string())?;
    Ok(Path::new(&home).join(".litert-cli"))
}

pub fn pid_file() -> Result<PathBuf, String> {
    Ok(runtime_dir()?.join("server.pid"))
}

pub fn log_file() -> Result<PathBuf, String> {
    Ok(runtime_dir()?.join("server.log"))
}

fn parse_pid(s: &str) -> Option<u32> {
    s.trim().parse().ok()
}

fn read_pid() -> Option<u32> {
    parse_pid(&fs::read_to_string(pid_file().ok()?).ok()?)
}

fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn process_command(pid: u32) -> Option<String> {
    let out = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "command="])
        .output()
        .ok()?;
    String::from_utf8(out.stdout)
        .ok()
        .map(|s| s.trim().to_string())
}

fn resolve_binary(explicit: Option<&str>) -> String {
    explicit
        .map(String::from)
        .or_else(|| std::env::var("LITERT_LM_BIN").ok())
        .unwrap_or_else(|| "litert-lm".to_string())
}

/// Spawn `litert-lm serve` detached; returns the server pid.
pub fn start(
    binary: Option<&str>,
    config: Option<&str>,
    host: &str,
    port: u16,
) -> Result<u32, String> {
    if let Some(pid) = read_pid()
        && process_alive(pid)
    {
        return Err(format!("server already running (pid {pid})"));
    }

    let bin = resolve_binary(binary);
    let dir = runtime_dir()?;
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let log = fs::File::create(log_file()?).map_err(|e| format!("cannot write log: {e}"))?;

    // shortcut: nohup detaches on macOS/Linux; Windows unsupported, upgrade path is a proper setsid/launchd wrapper
    let mut cmd = Command::new("nohup");
    cmd.arg(&bin)
        .args(["serve", "--host", host, "--port", &port.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::from(log.try_clone().map_err(|e| e.to_string())?))
        .stderr(Stdio::from(log));
    if let Some(config) = config {
        cmd.args(["--config", config]);
    }

    let child = cmd
        .spawn()
        .map_err(|e| format!("cannot start `{bin}`: {e}"))?;
    let pid = child.id();
    fs::write(pid_file()?, pid.to_string()).map_err(|e| format!("cannot write pid file: {e}"))?;

    // Catch fail-fast errors (bad binary path, port in use) before reporting success.
    std::thread::sleep(Duration::from_millis(300));
    if !process_alive(pid) {
        return Err(format!(
            "server exited immediately; see {}",
            log_file()?.display()
        ));
    }
    Ok(pid)
}

/// Terminate the server; returns true if a process was actually stopped.
pub fn stop() -> Result<bool, String> {
    let Some(pid) = read_pid() else {
        return Ok(false);
    };
    if !process_alive(pid) {
        let _ = fs::remove_file(pid_file()?);
        return Ok(false);
    }
    // Guard against pid reuse: only kill something that looks like litert.
    if let Some(cmdline) = process_command(pid)
        && !cmdline.contains("litert")
    {
        return Err(format!(
            "pid {pid} does not look like litert-lm (`{cmdline}`); remove {} manually",
            pid_file()?.display()
        ));
    }
    Command::new("kill")
        .args(["-TERM", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("cannot kill {pid}: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if !process_alive(pid) {
            let _ = fs::remove_file(pid_file()?);
            return Ok(true);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(format!(
        "pid {pid} ignored SIGTERM; force with: kill -9 {pid}"
    ))
}

/// Pid of the server we started, if it is still alive.
pub fn status() -> Result<Option<u32>, String> {
    Ok(read_pid().filter(|pid| process_alive(*pid)))
}

pub fn port_open(host: &str, port: u16) -> bool {
    let Ok(mut addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    addrs.any(|addr| TcpStream::connect(addr).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pid() {
        assert_eq!(parse_pid("4242"), Some(4242));
        assert_eq!(parse_pid(" 4242\n"), Some(4242));
        assert_eq!(parse_pid("abc"), None);
        assert_eq!(parse_pid(""), None);
    }
}
