//! Windows twin of `detached_spawn.rs`: the same property (the production
//! body spawns the binary at all and creates the log) on the windows imp.
//! Without it, the windows `detached_spawn` body-replacement mutants
//! (`Ok(1)` / `Ok(0)`) survive: nothing on the windows runner calls the
//! function, so nothing can observe the missing spawn or log.
//!
//! `pid > 1` kills both mutants: the real pid of a user-spawned process is
//! never 0 or 1 (windows reserves them for the System), and a replaced body
//! returns exactly 1 or 0. The mutant bodies never run, so the log is never
//! created either — `log.exists()` fails with or without the pid guard.

#![cfg(windows)]

#[test]
fn detached_spawn_returns_a_real_pid_and_creates_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("server.log");
    // cmd.exe always resolves on windows (System32 is unconditionally on
    // PATH); /C exit 0 ends at once — the property under test is the spawn +
    // log, not the child. Detached flags are not observable through the
    // return value (creation-flags mutants are residual-registered).
    let pid = lmkit_core::platform::detached_spawn("cmd.exe", &["/C", "exit", "0"], &log)
        .expect("detached_spawn must succeed on windows");
    assert!(
        pid > 1,
        "pid must be a real process pid, not the mutant's 0/1"
    );
    assert!(log.exists(), "the log file must be created");
}
