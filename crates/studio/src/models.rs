//! Models command layer: thin ports over lmkit-core for the Models view.
//! Every environment-derived value is injected (like `ServerCmds`), so
//! tests never mutate process env; the GPUI views fill the injections from
//! the real environment.

use std::path::PathBuf;

use lmkit_core::{config, openai::passthrough_capture, supervisor};

/// One import request as it arrives on the command wire. The JS side
/// sends `hfRepo`/`hfToken` (camelCase wire convention); serde maps
/// them onto the snake_case fields.
#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportRequest {
    /// Path to a .litertlm file, or the file name when `hf_repo` is set.
    pub source: String,
    /// Registry id (default: the source file name).
    pub id: Option<String>,
    /// Hugging Face repo, e.g. litert-community/gemma-4-E2B-it-litert-lm.
    pub hf_repo: Option<String>,
    /// Hugging Face token for private repos.
    pub hf_token: Option<String>,
}

/// Models commands with the environment-derived values injected:
/// `state_dir` holds config state, `bin_env` stands in for
/// `$LITERT_LM_BIN`, and `home`/`cwd` feed the binary resolution chain.
#[derive(Clone, Debug)]
pub struct ModelCmds {
    pub state_dir: PathBuf,
    pub bin_env: Option<String>,
    pub home: PathBuf,
    pub cwd: PathBuf,
}

impl ModelCmds {
    /// Resolve the binary via the detailed chain (the config `binary` key
    /// included) and run `litert-lm <args>`, capturing stdout. A non-zero
    /// exit surfaces the code and the trimmed stderr.
    pub fn run(&self, args: &[&str]) -> Result<String, String> {
        let cfg = config::load(&config::path(&self.state_dir))?;
        let (binary, _) = supervisor::resolve_binary_detailed(
            None,
            self.bin_env.as_deref(),
            cfg.binary.as_deref(),
            &self.home,
            &self.cwd,
        );
        passthrough_capture(&binary, args)
    }

    /// List the local model registry.
    pub fn list(&self) -> Result<String, String> {
        self.run(&["list"])
    }

    /// What a model can do, as `litert-lm describe` prints it.
    pub fn describe(&self, id: &str) -> Result<String, String> {
        self.run(&["describe", id])
    }

    /// Import a model into the registry; the args mirror the CLI's
    /// `model import` construction exactly (source, id if given, then the
    /// `--from-huggingface-repo` / `--huggingface-token` pairs if given).
    pub fn import(&self, req: &ImportRequest) -> Result<String, String> {
        let mut a = vec!["import", req.source.as_str()];
        if let Some(id) = req.id.as_deref() {
            a.push(id);
        }
        if let Some(repo) = req.hf_repo.as_deref() {
            a.extend(["--from-huggingface-repo", repo]);
        }
        if let Some(token) = req.hf_token.as_deref() {
            a.extend(["--huggingface-token", token]);
        }
        self.run(&a)
    }

    /// Rename a registry id.
    pub fn rename(&self, old: &str, new_id: &str) -> Result<String, String> {
        self.run(&["rename", old, new_id])
    }

    /// Delete a model from the registry.
    pub fn delete(&self, id: &str) -> Result<String, String> {
        self.run(&["delete", id])
    }
}
