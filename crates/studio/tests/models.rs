//! Models/settings command-layer tests: real fake `litert-lm` processes
//! (rustc-built variants of `support/fake_server.rs`, like the server
//! tests) driven through `ModelCmds`, plus config save/load round trips
//! for the Settings view. Never touches the real HOME and never mutates
//! process env — every environment-derived value goes through `ModelCmds`
//! fields.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use lmkit_core::config::{self, FileConfig};
use lmkit_studio::{ImportRequest, ModelCmds};

// ------------------------------------------------------------- fake litert-lm

/// Fake binary file name. On Windows, CreateProcess resolves extension-less
/// names by appending `.exe`, so name the artifact with its real extension.
fn fake_name(base: &str) -> String {
    #[cfg(windows)]
    {
        format!("{base}.exe")
    }
    #[cfg(not(windows))]
    {
        base.to_string()
    }
}

fn compile_fake(cfg_flag: &str, base_name: &str) -> PathBuf {
    // Unique per test process: test files run as parallel processes.
    let out = std::env::temp_dir().join(fake_name(&format!("{base_name}_{}", std::process::id())));
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/fake_server.rs");
    let status = std::process::Command::new("rustc")
        .args(["--edition", "2024", "--cfg", cfg_flag, "-o"])
        .arg(&out)
        .arg(&source)
        .status()
        .expect("run rustc to build a fake litert-lm");
    assert!(status.success(), "rustc failed to build {base_name}");
    out
}

// Each variant gets its own lazy static so variants compile independently.
macro_rules! fake_variant {
    ($name:ident, $cfg:expr, $base:expr) => {
        fn $name() -> &'static Path {
            static SLOT: OnceLock<PathBuf> = OnceLock::new();
            SLOT.get_or_init(|| compile_fake($cfg, $base)).as_path()
        }
    };
}

fake_variant!(fake_echo_stdout, "fake_echo_stdout", "fake_litert_lm_echo");
fake_variant!(fake_fail, "fake_fail", "fake_litert_lm_fail_models");

// ------------------------------------------------------------------- wiring

/// `ModelCmds` over `state_dir` with the fake as the injected binary and
/// fresh empty home/cwd temp dirs, so the resolution chain's install
/// checks find nothing and `bin_env` is what runs.
fn cmds(state_dir: &Path, bin: &Path) -> ModelCmds {
    ModelCmds {
        state_dir: state_dir.to_path_buf(),
        bin_env: Some(bin.to_str().expect("fake path is utf-8").to_string()),
        home: tempfile::tempdir().unwrap().keep(),
        cwd: tempfile::tempdir().unwrap().keep(),
    }
}

// -------------------------------------------------------------------- tests

#[test]
fn models_list_captures_stdout() {
    let dir = tempfile::tempdir().unwrap();
    // The echo fake prints its argv; `list` must reach it as exactly
    // ["list"] and the captured stdout must be exact.
    assert_eq!(
        cmds(dir.path(), fake_echo_stdout()).list().unwrap(),
        "list\n"
    );
}

#[test]
fn models_import_builds_cli_args() {
    let dir = tempfile::tempdir().unwrap();
    let cmds = cmds(dir.path(), fake_echo_stdout());
    // Full import: the args must mirror the CLI's `model import`
    // construction exactly — source, id, then the repo and token pairs.
    let full = ImportRequest {
        source: "/models/gemma.litertlm".into(),
        id: Some("gemma".into()),
        hf_repo: Some("litert-community/gemma-4-E2B-it-litert-lm".into()),
        hf_token: Some("hf-token".into()),
    };
    assert_eq!(
        cmds.import(&full).unwrap(),
        "import\n/models/gemma.litertlm\ngemma\n--from-huggingface-repo\nlitert-community/gemma-4-E2B-it-litert-lm\n--huggingface-token\nhf-token\n"
    );
    // Minimal import: source only, no id/repo/token segments.
    let minimal = ImportRequest {
        source: "phi.litertlm".into(),
        id: None,
        hf_repo: None,
        hf_token: None,
    };
    assert_eq!(cmds.import(&minimal).unwrap(), "import\nphi.litertlm\n");
}

#[test]
fn import_request_pins_camelcase_wire_shape() {
    // The wire contract: callers send camelCase keys
    // (`hfRepo`/`hfToken`) that serde maps onto the snake_case fields.
    // Removing #[serde(rename_all = "camelCase")] must fail here.
    // (i) All fields present in camelCase wire form → they land correctly.
    let full: ImportRequest = serde_json::from_str(
        r#"{"source":"gemma.litertlm","id":"gemma","hfRepo":"org/repo","hfToken":"tok"}"#,
    )
    .unwrap();
    assert_eq!(full.source, "gemma.litertlm");
    assert_eq!(full.id.as_deref(), Some("gemma"));
    assert_eq!(full.hf_repo.as_deref(), Some("org/repo"));
    assert_eq!(full.hf_token.as_deref(), Some("tok"));
    // (ii) Optional fields absent → None (source is the only required key).
    let minimal: ImportRequest = serde_json::from_str(r#"{"source":"phi.litertlm"}"#).unwrap();
    assert_eq!(minimal.source, "phi.litertlm");
    assert_eq!(minimal.id, None);
    assert_eq!(minimal.hf_repo, None);
    assert_eq!(minimal.hf_token, None);
    // (iii) Round trip: the struct re-serializes to the camelCase wire
    // shape (fields in declaration order).
    assert_eq!(
        serde_json::to_string(&full).unwrap(),
        r#"{"source":"gemma.litertlm","id":"gemma","hfRepo":"org/repo","hfToken":"tok"}"#
    );
}

#[test]
fn models_rename_and_delete_args() {
    let dir = tempfile::tempdir().unwrap();
    let cmds = cmds(dir.path(), fake_echo_stdout());
    assert_eq!(
        cmds.rename("old-id", "new-id").unwrap(),
        "rename\nold-id\nnew-id\n"
    );
    assert_eq!(cmds.delete("old-id").unwrap(), "delete\nold-id\n");
}

#[test]
fn models_run_errors_surface_code_and_stderr() {
    let dir = tempfile::tempdir().unwrap();
    // The fail fake exits 3: the error must carry the exit code (the
    // trimmed stderr tail of `passthrough_capture`'s format).
    let err = cmds(dir.path(), fake_fail()).list().unwrap_err();
    assert!(err.contains("failed (code 3)"), "{err}");
}

#[test]
fn models_resolve_config_binary() {
    let dir = tempfile::tempdir().unwrap();
    let fake = fake_echo_stdout().to_str().expect("fake path is utf-8");
    // Basic-string escaping: Windows paths carry backslashes, which are
    // invalid TOML escapes unless doubled.
    let escaped = fake.replace('\\', "\\\\").replace('"', "\\\"");
    std::fs::write(
        config::path(dir.path()),
        format!("binary = \"{escaped}\"\n"),
    )
    .unwrap();
    // No bin_env: the config `binary` key must carry the whole resolution.
    let cmds = ModelCmds {
        state_dir: dir.path().to_path_buf(),
        bin_env: None,
        home: tempfile::tempdir().unwrap().keep(),
        cwd: tempfile::tempdir().unwrap().keep(),
    };
    assert_eq!(cmds.list().unwrap(), "list\n");
}

#[test]
fn settings_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let file = config::path(dir.path());
    let cfg = FileConfig {
        host: Some("0.0.0.0".into()),
        port: Some(8080),
        model: Some("gemma4-e2b".into()),
        system: Some("be brief".into()),
        backend: Some("gpu".into()),
        max_tokens: Some(128),
        binary: Some("litert-lm".into()),
        models_dir: Some("/models".into()),
    };
    config::save(&file, &cfg).unwrap();
    // Every key lands in the file ...
    let text = std::fs::read_to_string(&file).unwrap();
    for key in [
        "host",
        "port",
        "model",
        "system",
        "backend",
        "max_tokens",
        "binary",
    ] {
        assert!(
            text.contains(&format!("{key} =")),
            "missing `{key}` in {text:?}"
        );
    }
    // ... and loads back exactly.
    assert_eq!(config::load(&file).unwrap(), cfg);
}

#[test]
fn settings_save_creates_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = config::path(dir.path());
    assert!(!file.exists());
    config::save(&file, &FileConfig::default()).unwrap();
    assert!(file.exists());
    assert_eq!(config::load(&file).unwrap(), FileConfig::default());
}
