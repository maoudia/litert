//! Which Hugging Face repo each installed model came from. The `litert-lm`
//! registry keeps only an id, and two suppliers can publish the same one.

use std::collections::BTreeMap;
use std::path::Path;

/// Model id to `org/repo`.
pub type Map = BTreeMap<String, String>;

const FILE: &str = "sources.json";

/// Empty when nothing was recorded yet or the file cannot be read.
pub fn load(state_dir: &Path) -> Map {
    std::fs::read_to_string(state_dir.join(FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Record where `id` came from, or forget it. Losing the record only loses
/// the supplier's name, so a failed write is let pass.
pub fn set(state_dir: &Path, id: &str, repo: Option<&str>) {
    let mut map = load(state_dir);
    match repo {
        Some(repo) => map.insert(id.into(), repo.into()),
        None => map.remove(id),
    };
    let _ = std::fs::create_dir_all(state_dir);
    let _ = std::fs::write(state_dir.join(FILE), serde_json::json!(map).to_string());
}

/// A renamed model keeps its origin.
pub fn rename(state_dir: &Path, old: &str, new: &str) {
    let repo = load(state_dir).remove(old);
    set(state_dir, old, None);
    set(state_dir, new, repo.as_deref());
}

fn org(repo: &str) -> Option<&str> {
    repo.split_once('/').map(|(org, _)| org)
}

/// `org/id`, or the id alone when nothing says where it came from.
pub fn name(map: &Map, id: &str) -> String {
    map.get(id)
        .and_then(|repo| org(repo))
        .map_or_else(|| id.to_string(), |org| format!("{org}/{id}"))
}

/// [`name`] for a spec such as `gemma,gpu`, keeping what follows the id.
pub fn named_spec(map: &Map, spec: &str) -> String {
    match spec.split_once(',') {
        Some((id, rest)) => format!("{},{rest}", name(map, id)),
        None => name(map, spec),
    }
}

/// The id to install a file of `repo` under: the usual one, unless another
/// supplier's model already has it.
pub fn local_id(map: &Map, id: &str, repo: &str) -> String {
    match (map.get(id), org(repo)) {
        (Some(other), Some(org)) if other != repo => format!("{}-{id}", org.to_lowercase()),
        _ => id.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_kept_renamed_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        assert!(load(&state).is_empty());
        set(&state, "gemma", Some("litert-community/gemma-lm"));
        rename(&state, "gemma", "mine");
        assert_eq!(load(&state).keys().collect::<Vec<_>>(), ["mine"]);
        set(&state, "mine", None);
        assert!(load(&state).is_empty());
        std::fs::write(state.join(FILE), "nonsense").unwrap();
        assert!(load(&state).is_empty());
    }

    #[test]
    fn a_name_says_who_supplied_the_model() {
        let map = Map::from([("g".into(), "org/repo".into()), ("h".into(), "flat".into())]);
        assert_eq!(name(&map, "g"), "org/g");
        assert_eq!(name(&map, "h"), "h");
        assert_eq!(name(&map, "other"), "other");
        assert_eq!(named_spec(&map, "g,gpu,4"), "org/g,gpu,4");
        assert_eq!(named_spec(&map, "g"), "org/g");
        assert_eq!(local_id(&map, "g", "org/repo"), "g");
        assert_eq!(local_id(&map, "g", "Other/repo"), "other-g");
        assert_eq!(local_id(&map, "g", "flat"), "g");
        assert_eq!(local_id(&map, "new", "Other/repo"), "new");
    }
}
