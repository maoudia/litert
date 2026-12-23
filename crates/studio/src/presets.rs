//! System-prompt presets: `state_dir()/presets.toml` with `[[preset]]`
//! entries. Missing or invalid files fall back to the built-in presets.

use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Preset {
    pub name: String,
    pub system: String,
}

#[derive(Default, serde::Deserialize)]
struct PresetFile {
    #[serde(default)]
    preset: Vec<Preset>,
}

/// Built-in presets returned when no valid `presets.toml` exists.
pub fn builtin() -> Vec<Preset> {
    vec![
        Preset {
            name: "Concise".into(),
            system: "Answer as briefly as possible while staying complete.".into(),
        },
        Preset {
            name: "Code reviewer".into(),
            system: "Review the code for bugs, risks and simpler alternatives.".into(),
        },
        Preset {
            name: "Translator".into(),
            system: "Translate the user's message into the language they ask for.".into(),
        },
    ]
}

/// Load presets from `dir/presets.toml`; a missing, invalid or empty file
/// yields [`builtin`].
pub fn load(dir: &Path) -> Vec<Preset> {
    let path = dir.join("presets.toml");
    let parsed = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| toml::from_str::<PresetFile>(&text).ok());
    match parsed {
        Some(file) if !file.preset.is_empty() => file.preset,
        _ => builtin(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_list_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("presets.toml"), "preset = []").unwrap();
        assert_eq!(load(dir.path()), builtin());
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), builtin());
    }

    #[test]
    fn invalid_toml_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("presets.toml"), "not = [toml").unwrap();
        assert_eq!(load(dir.path()), builtin());
    }

    #[test]
    fn parses_two_presets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("presets.toml"),
            "[[preset]]\nname = \"A\"\nsystem = \"One\"\n[[preset]]\nname = \"B\"\nsystem = \"Two\"\n",
        )
        .unwrap();
        let got = load(dir.path());
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].name, "A");
        assert_eq!(got[1].system, "Two");
    }
}
