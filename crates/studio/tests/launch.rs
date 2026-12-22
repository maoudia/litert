//! Starts the real binary: the one path no headless test can reach.

use std::process::Command;

fn studio(state_dir: &std::path::Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_lmkit-studio"));
    command
        .env("LMKIT_STATE_DIR", state_dir)
        .env("LMKIT_STUDIO_QUIT_MS", "1500");
    command
}

/// Needs a desktop session (on Linux, run under `xvfb-run`).
#[test]
fn the_app_opens_and_quits() {
    let dir = tempfile::tempdir().unwrap();
    let status = studio(dir.path()).status().unwrap();
    assert!(status.success(), "{status}");
}

#[test]
fn a_second_instance_leaves_quietly() {
    let dir = tempfile::tempdir().unwrap();
    let held = lmkit_studio::ui::acquire(dir.path()).unwrap();
    let out = studio(dir.path()).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    drop(held);
}

#[test]
fn without_a_home_directory_it_says_so() {
    let out = Command::new(env!("CARGO_BIN_EXE_lmkit-studio"))
        .env_remove("LMKIT_STATE_DIR")
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&out.stderr).starts_with("lmkit-studio: "),
        "{out:?}"
    );
}
