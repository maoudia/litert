//! Integration tests build the crate WITHOUT `cfg(test)`, so they exercise
//! production-only code paths — here: the real `nohup` launcher that
//! `platform::detached_spawn` uses when the test-only override seam is
//! absent (unit tests cannot reach it: the override function they use is
//! `#[cfg(test)]`, the production one is `#[cfg(not(test))]`).

#![cfg(unix)]

#[test]
fn detached_spawn_uses_the_real_launcher() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("server.log");
    // Absolute path: no PATH dependence. /bin/true exits at once — the
    // property under test is that the production launcher spawns the
    // binary at all (and creates the log), not what the child does.
    let pid = lmkit_core::platform::detached_spawn("/bin/true", &[], &log)
        .expect("detached_spawn must succeed via the real launcher");
    assert!(pid > 0);
    assert!(log.exists(), "the log file must be created");
}
