//! Optional `config.toml` in the state directory, holding defaults for host,
//! port, model, system prompt, backend, max tokens, and the binary path. CLI
//! flags win over these; `$LITERT_LM_MODEL` wins over `model` here.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub host: Option<String>,
    pub port: Option<u16>,
    pub model: Option<String>,
    pub system: Option<String>,
    pub backend: Option<String>,
    pub max_tokens: Option<u32>,
    pub binary: Option<String>,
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
}
