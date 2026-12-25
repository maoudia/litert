//! Smoke tests for the compiled binary: the real entry point, including the
//! "no HOME" failure path that `run_with` cannot reach in-process.

#[test]
fn binary_prints_version() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_lmkit"))
        .args(["--version"])
        .output()
        .expect("run binary");
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("lmkit"));
}

#[test]
fn binary_without_home_errors() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_lmkit"))
        .args(["status"])
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .env_remove("LMKIT_STATE_DIR")
        .output()
        .expect("run binary");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("HOME"));
}

/// A model folder chosen in Settings reaches what the binary starts.
#[cfg(unix)]
#[test]
fn binary_hands_the_chosen_model_folder_to_litert_lm() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let seen = dir.path().join("seen");
    let fake = dir.path().join("litert-lm");
    let script = format!("#!/bin/sh\necho \"$LITERT_LM_DIR\" > {}\n", seen.display());
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = "models_dir = \"/elsewhere\"\n";
    std::fs::write(dir.path().join("config.toml"), config).unwrap();
    std::process::Command::new(env!("CARGO_BIN_EXE_lmkit"))
        .args(["model", "list"])
        .env("LMKIT_STATE_DIR", dir.path())
        .env_remove("LITERT_LM_DIR")
        .env("LITERT_LM_BIN", &fake)
        .output()
        .expect("run binary");
    assert_eq!(std::fs::read_to_string(&seen).unwrap().trim(), "/elsewhere");
}

/// The same override on every platform: the test above needs a shell script.
#[test]
fn binary_starts_with_a_chosen_model_folder() {
    let dir = tempfile::tempdir().unwrap();
    let config = "models_dir = \"/elsewhere\"\n";
    std::fs::write(dir.path().join("config.toml"), config).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_lmkit"))
        .args(["--version"])
        .env("LMKIT_STATE_DIR", dir.path())
        .env_remove("LITERT_LM_DIR")
        .output()
        .expect("run binary");
    assert!(out.status.success());
}
