//! Optional `config.toml` in the state directory, holding defaults for host,
//! port, model, system prompt, backend, max tokens, and the binary path. CLI
//! flags win over these; `$LITERT_LM_MODEL` wins over `model` here.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub model: Option<String>,
    pub system: Option<String>,
    pub backend: Option<String>,
    pub max_tokens: Option<u32>,
    pub binary: Option<String>,
    /// Where litert-lm keeps models and caches, in place of `~/.litert-lm`.
    pub models_dir: Option<String>,
}

/// The model folder chosen in Settings, unless `LITERT_LM_DIR` already says.
pub fn models_dir(state_dir: &Path, already_set: bool) -> Option<PathBuf> {
    let chosen = load(&path(state_dir)).ok()?.models_dir?;
    (!already_set && !chosen.is_empty()).then(|| chosen.into())
}

/// Point litert-lm, and every process started from here, at that folder, and
/// keep the app's own folder private.
/// Call first thing in `main`, before any thread starts.
pub fn apply_models_dir() {
    let set = std::env::var_os("LITERT_LM_DIR").is_some();
    let Ok(state) = crate::supervisor::state_dir() else {
        return;
    };
    crate::supervisor::keep_private(&state);
    if let Some(dir) = models_dir(&state, set) {
        // SAFETY: called before anything else runs, so nothing reads the
        // environment at the same time.
        unsafe { std::env::set_var("LITERT_LM_DIR", dir) };
    }
}

pub fn path(state_dir: &Path) -> PathBuf {
    state_dir.join("config.toml")
}

pub fn load(file: &Path) -> Result<FileConfig, String> {
    match std::fs::read_to_string(file) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("bad {}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(FileConfig::default()),
        Err(e) => Err(format!("cannot read {}: {e}", file.display())),
    }
}

/// Write `cfg` to `file` as TOML. The inverse of `load`.
pub fn save(file: &Path, cfg: &FileConfig) -> Result<(), String> {
    // FileConfig holds only simple Option scalars, so `toml::to_string`
    // cannot fail on it — an invariant of the type itself. The failure path
    // is unreachable by construction, so `expect` states the invariant
    // instead of carrying a dead error arm.
    let text = toml::to_string(cfg)
        .expect("FileConfig is Option scalars; toml::to_string cannot fail on it");
    std::fs::write(file, text).map_err(|e| format!("cannot write {}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_is_empty_config() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = load(&path(dir.path())).unwrap();
        assert_eq!(cfg, FileConfig::default());
    }

    #[test]
    fn parses_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        std::fs::write(
            &file,
            "host = \"0.0.0.0\"\nport = 8080\nmodel = \"gemma4-e2b\"\nsystem = \"be brief\"\nbackend = \"gpu\"\nmax_tokens = 128\nbinary = \"litert-lm\"\n",
        )
        .unwrap();
        let cfg = load(&file).unwrap();
        assert_eq!(
            cfg,
            FileConfig {
                host: Some("0.0.0.0".into()),
                port: Some(8080),
                model: Some("gemma4-e2b".into()),
                system: Some("be brief".into()),
                backend: Some("gpu".into()),
                max_tokens: Some(128),
                binary: Some("litert-lm".into()),
                models_dir: None,
            }
        );
    }

    #[test]
    fn bad_toml_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        std::fs::write(&file, "host = [unclosed").unwrap();
        let err = load(&file).unwrap_err();
        assert!(err.contains("bad"));
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        std::fs::write(&file, "hostz = \"x\"").unwrap();
        assert!(load(&file).is_err());
    }

    #[test]
    fn unreadable_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be read as text.
        let err = load(dir.path()).unwrap_err();
        assert!(err.contains("cannot read"));
    }

    #[test]
    fn save_then_load_round_trips_all_fields() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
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
        save(&file, &cfg).unwrap();
        assert_eq!(load(&file).unwrap(), cfg);
    }

    #[test]
    fn the_chosen_model_folder_yields_to_the_variable() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(models_dir(dir.path(), false), None);
        std::fs::write(path(dir.path()), "models_dir = \"/m\"\n").unwrap();
        assert_eq!(models_dir(dir.path(), false), Some("/m".into()));
        assert_eq!(models_dir(dir.path(), true), None);
        std::fs::write(path(dir.path()), "models_dir = \"\"\n").unwrap();
        assert_eq!(models_dir(dir.path(), false), None);
    }

    #[test]
    fn save_minimal_omits_none_fields() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        save(&file, &FileConfig::default()).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        // None fields must not appear in the file at all.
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
                !text.contains(&format!("{key} =")),
                "None field `{key}` leaked into {text:?}"
            );
        }
        assert_eq!(load(&file).unwrap(), FileConfig::default());
    }

    #[test]
    fn save_to_unwritable_target_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be written to as a file.
        let err = save(dir.path(), &FileConfig::default()).unwrap_err();
        assert!(err.contains("cannot write"));
    }
}
