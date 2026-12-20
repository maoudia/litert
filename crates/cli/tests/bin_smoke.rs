//! Smoke tests for the compiled binary: the real entry point, including the
//! "no HOME" failure path that `run_with` cannot reach in-process.

#[test]
fn binary_prints_version() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_litert-cli"))
        .args(["--version"])
        .output()
        .expect("run binary");
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("litert-cli"));
}

#[test]
fn binary_without_home_errors() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_litert-cli"))
        .args(["status"])
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .env_remove("LITERT_CLI_STATE_DIR")
        .output()
        .expect("run binary");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("HOME"));
}
