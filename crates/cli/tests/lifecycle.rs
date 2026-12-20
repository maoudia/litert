//! Lifecycle tests: real processes spawned through the platform layer, with
//! pid files in temp state dirs. Never touches the real HOME.

mod common;

use std::process::Command;

#[cfg(unix)]
use common::fake_ignore_term;
use common::{MockResponse, MockServer, fake_fail, fake_sleep, out_str, run};
use litert_core::{platform, supervisor};

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

fn fake_sleep_bin() -> &'static str {
    // Paths are UTF-8 on all supported targets.
    fake_sleep().to_str().expect("fake path is utf-8")
}

#[test]
fn start_status_stop_flow() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    let port = free_port();

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "start",
            "--binary",
            fake_sleep_bin(),
            "--port",
            &port.to_string(),
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(
        out_str(&out).contains("started (pid"),
        "out: {}",
        out_str(&out)
    );
    assert!(dir.path().join("server.pid").exists());

    let code = run(
        &mut ctx,
        &["litert-cli", "status", "--port", &port.to_string()],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(
        out_str(&out).contains("running (pid"),
        "out: {}",
        out_str(&out)
    );

    let code = run(&mut ctx, &["litert-cli", "stop"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("stopped"));
    assert!(!dir.path().join("server.pid").exists());

    let code = run(
        &mut ctx,
        &["litert-cli", "status", "--port", &port.to_string()],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(
        out_str(&out).contains("not running"),
        "out: {}",
        out_str(&out)
    );
}

#[test]
fn server_stop_works_directly() {
    // The library-level `stop`, not just the dispatch path.
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let pid = supervisor::start(
        Some(fake_sleep_bin()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap();
    assert!(supervisor::status(dir.path()).unwrap().is_some());
    assert!(supervisor::stop(dir.path()).unwrap());
    assert!(!dir.path().join("server.pid").exists());
    let _ = pid;
}

#[test]
fn start_twice_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    supervisor::start(
        Some(fake_sleep_bin()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap();
    let err = supervisor::start(
        Some(fake_sleep_bin()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap_err();
    assert!(err.contains("already running"), "{err}");
    supervisor::stop(dir.path()).unwrap();
}

#[test]
fn start_with_missing_binary_fails() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let err = supervisor::start(
        Some("/nonexistent/litert-lm-xyz"),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap_err();
    #[cfg(unix)]
    // nohup execs the missing binary and dies; the fail-fast check reports it.
    assert!(err.contains("exited immediately"), "{err}");
    #[cfg(windows)]
    // Direct spawn fails up front.
    assert!(err.contains("cannot start"), "{err}");
}

#[test]
fn start_with_immediately_dying_binary_fails() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    // Warm the fake's first exec (a cold first exec of a fresh binary can
    // outlast the 300ms fail-fast window); the run below is what is timed.
    let _ = Command::new(fake_fail()).status();
    let err = supervisor::start(
        Some(fake_fail().to_str().unwrap()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap_err();
    assert!(err.contains("exited immediately"), "{err}");
}

#[test]
fn start_with_unwritable_log_path_fails() {
    let dir = tempfile::tempdir().unwrap();
    // A directory where the log file should be.
    std::fs::create_dir(dir.path().join("server.log")).unwrap();
    let port = free_port();
    let err = supervisor::start(
        Some(fake_sleep_bin()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap_err();
    assert!(err.contains("cannot start"), "{err}");
}

#[test]
fn start_wait_reports_ready() {
    let server = MockServer::start(|_req| MockResponse::json(200, serde_json::json!({"data": []})));
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "start",
            "--binary",
            fake_sleep_bin(),
            "--wait",
            "--port",
            &server.port().to_string(),
        ],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("ready at"), "out: {}", out_str(&out));
    // Leave the fake server running; the tempdir cleanup removes the pid file.
    let pid: u32 = std::fs::read_to_string(dir.path().join("server.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    platform::terminate(pid).ok();
}

#[test]
fn start_wait_times_out() {
    let port = free_port();
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, _out, err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &[
            "litert-cli",
            "start",
            "--binary",
            fake_sleep_bin(),
            "--wait",
            "--port",
            &port.to_string(),
        ],
    );
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(
        out_str(&err).contains("not ready"),
        "err: {}",
        out_str(&err)
    );
    // The fake is still running; stop it through the CLI.
    let (mut ctx2, _out2, _err2) = common::ctx(dir.path());
    let _ = run(&mut ctx2, &["litert-cli", "stop"]);
}

#[test]
fn start_passes_config_to_the_server() {
    let dir = tempfile::tempdir().unwrap();
    let exe = common::fake_echo("config", dir.path());
    let port = free_port();
    // The echo fake records its args and exits. Whether start returns Err
    // (fake died inside the fail-fast window) or Ok (fake still alive when
    // the window elapsed) depends on process-exec timing, so the result is
    // not asserted here — fail-fast detection is covered by
    // start_with_immediately_dying_binary_fails. The assertion is that
    // --config reached the server's argument list.
    let _ = supervisor::start(
        Some(exe.to_str().unwrap()),
        None,
        Some("npu.json"),
        "127.0.0.1",
        port,
        None,
        dir.path(),
    );
    // Wait for the fake to record its args (it writes them before exiting).
    let mut args = String::new();
    for _ in 0..50 {
        args = common::echo_args(&exe);
        if !args.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(args.contains("--config\nnpu.json"), "args: {args}");
}

#[test]
fn start_proceeds_when_pid_file_is_stale() {
    let dir = tempfile::tempdir().unwrap();
    // A dead pid in the pid file must not block a fresh start.
    let mut cmd = if cfg!(unix) {
        Command::new("true")
    } else {
        let mut c = Command::new("cmd");
        c.args(["/C", "exit", "0"]);
        c
    };
    let mut child = cmd.spawn().unwrap();
    let dead_pid = child.id();
    child.wait().unwrap();
    std::fs::write(dir.path().join("server.pid"), dead_pid.to_string()).unwrap();

    let port = free_port();
    let pid = supervisor::start(
        Some(fake_sleep_bin()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap();
    // The stale file was replaced by the new server's pid.
    let recorded: u32 = std::fs::read_to_string(dir.path().join("server.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(recorded, pid);
    assert_ne!(recorded, dead_pid);
    supervisor::stop(dir.path()).unwrap();
}

#[test]
fn status_reports_nothing_for_a_stale_pid_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = if cfg!(unix) {
        Command::new("true")
    } else {
        let mut c = Command::new("cmd");
        c.args(["/C", "exit", "0"]);
        c
    };
    let mut child = cmd.spawn().unwrap();
    let dead_pid = child.id();
    child.wait().unwrap();
    std::fs::write(dir.path().join("server.pid"), dead_pid.to_string()).unwrap();

    assert!(supervisor::status(dir.path()).unwrap().is_none());
    // And stop cleans the stale file up.
    assert!(!supervisor::stop(dir.path()).unwrap());
    assert!(!dir.path().join("server.pid").exists());
}

#[test]
fn stop_without_server_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli", "stop"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("server was not running"));
}

#[test]
fn stop_cleans_up_a_stale_pid_file() {
    let dir = tempfile::tempdir().unwrap();
    // Spawn a process and reap it: its pid is now dead.
    let mut cmd = if cfg!(unix) {
        Command::new("true")
    } else {
        let mut c = Command::new("cmd");
        c.args(["/C", "exit", "0"]);
        c
    };
    let mut child = cmd.spawn().unwrap();
    let pid = child.id();
    child.wait().unwrap();
    std::fs::write(dir.path().join("server.pid"), pid.to_string()).unwrap();

    let (mut ctx, out, _err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli", "stop"]);
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    assert!(out_str(&out).contains("server was not running"));
    assert!(!dir.path().join("server.pid").exists());
}

#[test]
fn stop_refuses_a_pid_that_is_not_litert() {
    let dir = tempfile::tempdir().unwrap();
    // A live process whose executable is not litert.
    let child = if cfg!(unix) {
        Command::new("sleep").arg("30").spawn().unwrap()
    } else {
        Command::new("cmd")
            .args(["/C", "ping", "-n", "30", "127.0.0.1"])
            .spawn()
            .unwrap()
    };
    let pid = child.id();
    std::fs::write(dir.path().join("server.pid"), pid.to_string()).unwrap();

    let (mut ctx, _out, err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli", "stop"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(out_str(&err).contains("does not look like litert-lm"));
    // Clean up the stranger.
    platform::terminate(pid).ok();
}

#[cfg(unix)]
#[test]
fn stop_reports_a_process_that_ignores_sigterm() {
    let dir = tempfile::tempdir().unwrap();
    let port = free_port();
    let pid = supervisor::start(
        Some(fake_ignore_term().to_str().unwrap()),
        None,
        None,
        "127.0.0.1",
        port,
        None,
        dir.path(),
    )
    .unwrap();

    let (mut ctx, _out, err) = common::ctx(dir.path());
    let code = run(&mut ctx, &["litert-cli", "stop"]);
    assert_eq!(code, std::process::ExitCode::FAILURE);
    assert!(
        out_str(&err).contains("ignored SIGTERM"),
        "err: {}",
        out_str(&err)
    );

    // SIGTERM is ignored; force-kill for cleanup.
    Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status()
        .unwrap();
}

#[test]
fn status_reports_an_external_server_and_its_models() {
    let server = MockServer::start(|req| {
        if req.path == "/v1/models" {
            MockResponse::json(200, serde_json::json!({"data": [{"id": "m1"}]}))
        } else {
            MockResponse::json(200, serde_json::json!({}))
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let code = run(
        &mut ctx,
        &["litert-cli", "status", "--port", &server.port().to_string()],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let out = out_str(&out);
    assert!(out.contains("answering but no pid file"), "out: {out}");
    assert!(out.contains("models:"), "out: {out}");
    assert!(out.contains("m1"), "out: {out}");
}

#[test]
fn status_lists_models_of_a_managed_server() {
    let server = MockServer::start(|req| {
        if req.path == "/v1/models" {
            MockResponse::json(200, serde_json::json!({"data": [{"id": "managed"}]}))
        } else {
            MockResponse::json(200, serde_json::json!({}))
        }
    });
    let dir = tempfile::tempdir().unwrap();
    let (mut ctx, out, _err) = common::ctx(dir.path());

    let _ = run(
        &mut ctx,
        &[
            "litert-cli",
            "start",
            "--binary",
            fake_sleep_bin(),
            "--port",
            &server.port().to_string(),
        ],
    );
    let code = run(
        &mut ctx,
        &["litert-cli", "status", "--port", &server.port().to_string()],
    );
    assert_eq!(code, std::process::ExitCode::SUCCESS);
    let out = out_str(&out);
    assert!(out.contains("running (pid"), "out: {out}");
    assert!(out.contains("managed"), "out: {out}");

    let _ = run(&mut ctx, &["litert-cli", "stop"]);
}
