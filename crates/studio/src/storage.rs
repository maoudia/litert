//! Everything on disk that can grow large: what it takes and how to clear it.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A file written this recently may belong to a download still running.
const SETTLED: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Clear {
    /// The user's own work, or what another screen manages.
    Never,
    Remove,
    /// Emptied in place: the server holds it open.
    Truncate,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub key: &'static str,
    pub name: &'static str,
    pub about: String,
    /// The folder to open.
    pub folder: PathBuf,
    pub bytes: u64,
    /// What clearing touches.
    pub files: Vec<PathBuf>,
    pub clear: Clear,
}

struct File {
    path: PathBuf,
    bytes: u64,
    /// Another name, such as an installed model, holds the same data.
    shared: bool,
    settled: bool,
}

/// The files under `dir`; links are neither followed nor listed.
fn walk(dir: &Path, now: SystemTime, out: &mut Vec<File>) {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let found = entries.filter_map(|entry| {
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).ok()?;
        Some((path, meta))
    });
    for (path, meta) in found {
        if meta.is_dir() {
            walk(&path, now, out);
        } else if meta.is_file() {
            #[cfg(unix)]
            let shared = std::os::unix::fs::MetadataExt::nlink(&meta) > 1;
            // Unknown here, so nothing downloaded is ever offered for removal.
            #[cfg(not(unix))]
            let shared = true;
            let settled = meta
                .modified()
                .ok()
                .and_then(|at| now.duration_since(at).ok())
                .is_some_and(|age| age >= SETTLED);
            out.push(File {
                path,
                bytes: meta.len(),
                shared,
                settled,
            });
        }
    }
}

fn files(dir: &Path, now: SystemTime) -> Vec<File> {
    let mut out = Vec::new();
    walk(dir, now, &mut out);
    out
}

fn item(
    key: &'static str,
    name: &'static str,
    about: impl Into<String>,
    folder: PathBuf,
    found: Vec<File>,
    clear: Clear,
) -> Item {
    Item {
        key,
        name,
        about: about.into(),
        folder,
        bytes: found.iter().map(|f| f.bytes).sum(),
        files: found.into_iter().map(|f| f.path).collect(),
        clear,
    }
}

/// `litert-lm`'s folder.
fn engine(base: &Path, now: SystemTime) -> [Item; 4] {
    let models = base.join("models");
    let (caches, weights): (Vec<File>, Vec<File>) =
        files(&models, now).into_iter().partition(|f| {
            let name = f.path.file_name().unwrap_or_default().to_string_lossy();
            name.contains("xnnpack_cache") || name.contains("mldrift")
        });
    // A model that is a link into the downloads keeps its download in use.
    let linked: Vec<PathBuf> = std::fs::read_dir(&models)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|model| std::fs::canonicalize(model.path().join("model.litertlm")).ok())
        .collect();
    let (shared, unused): (Vec<File>, Vec<File>) =
        files(&base.join("cache"), now).into_iter().partition(|f| {
            f.shared || std::fs::canonicalize(&f.path).is_ok_and(|real| linked.contains(&real))
        });
    let unused = unused.into_iter().filter(|f| f.settled).collect();
    let kept: u64 = shared.iter().map(|f| f.bytes).sum();
    let partial = files(&base.join("downloading"), now)
        .into_iter()
        .filter(|f| f.settled)
        .collect();
    [
        item(
            "models",
            "Models",
            "Delete them one by one in Models.",
            models.clone(),
            weights,
            Clear::Never,
        ),
        item(
            "caches",
            "Compiled caches",
            "Built again when a model loads; that first load is slower.",
            models,
            caches,
            Clear::Remove,
        ),
        item(
            "downloads",
            "Unused downloads",
            format!(
                "Downloaded files no model uses. {} more is shared with installed models and takes no extra space.",
                crate::ui::system::gigabytes(kept)
            ),
            base.join("cache"),
            unused,
            Clear::Remove,
        ),
        item(
            "partial",
            "Partial downloads",
            "Left by downloads that stopped more than 10 minutes ago.",
            base.join("downloading"),
            partial,
            Clear::Remove,
        ),
    ]
}

/// The app's own folder.
fn app(state: &Path, now: SystemTime) -> [Item; 4] {
    let only = |name: &str| -> Vec<File> {
        files(state, now)
            .into_iter()
            .filter(|f| f.path == state.join(name))
            .collect()
    };
    [
        item(
            "chats",
            "Chats",
            "Delete them one by one in the chat list.",
            state.join("sessions"),
            files(&state.join("sessions"), now),
            Clear::Never,
        ),
        item(
            "recordings",
            "Voice recordings",
            "Audio recorded for messages.",
            state.join("recordings"),
            files(&state.join("recordings"), now),
            Clear::Remove,
        ),
        item(
            "log",
            "Server log",
            "What the server printed.",
            state.to_path_buf(),
            only("server.log"),
            Clear::Truncate,
        ),
        item(
            "stats",
            "Usage statistics",
            "Speeds and token counts of past replies.",
            state.to_path_buf(),
            only("stats.jsonl"),
            Clear::Remove,
        ),
    ]
}

pub fn scan(base: Option<&Path>, state: Option<&Path>, now: SystemTime) -> Vec<Item> {
    let engine = base.into_iter().flat_map(|base| engine(base, now));
    let app = state.into_iter().flat_map(|state| app(state, now));
    engine.chain(app).collect()
}

/// Do what `item` offers; the first failure is reported.
pub fn clear(item: &Item) -> Result<(), String> {
    for file in &item.files {
        let done = match item.clear {
            Clear::Never => Ok(()),
            Clear::Remove => std::fs::remove_file(file),
            Clear::Truncate => std::fs::write(file, ""),
        };
        done.map_err(|e| format!("cannot clear {}: {e}", file.display()))?;
    }
    Ok(())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    fn put(path: PathBuf, bytes: usize) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![0; bytes]).unwrap();
        path
    }

    #[test]
    fn only_what_nothing_uses_is_offered_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let (base, state) = (dir.path().join("cli"), dir.path().join("app"));
        let model = put(base.join("models/a/model.litertlm"), 10);
        let cache = put(base.join("models/a/model.litertlm_1.xnnpack_cache"), 3);
        let shared = base.join("cache/huggingface/o/r/shared.litertlm");
        std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
        std::fs::hard_link(&model, &shared).unwrap();
        let linked = put(base.join("cache/huggingface/o/r/linked.litertlm"), 7);
        std::fs::create_dir_all(base.join("models/b")).unwrap();
        std::os::unix::fs::symlink(&linked, base.join("models/b/model.litertlm")).unwrap();
        let old = put(base.join("cache/huggingface/o/r/old.litertlm"), 5);
        put(base.join("downloading/part"), 2);
        put(state.join("sessions/s.json"), 1);
        put(state.join("recordings/r.wav"), 4);
        let log = put(state.join("server.log"), 6);
        put(state.join("stats.jsonl"), 8);

        let sizes = |items: &[Item]| -> Vec<(&str, u64)> {
            items.iter().map(|i| (i.key, i.bytes)).collect()
        };
        // Just written: it may be a download in progress.
        let now = scan(Some(&base), Some(&state), SystemTime::now());
        assert_eq!(sizes(&now)[2..4], [("downloads", 0), ("partial", 0)]);

        let soon = SystemTime::now() + Duration::from_secs(5 * 60);
        assert_eq!(scan(Some(&base), Some(&state), soon)[3].bytes, 0);
        let later = SystemTime::now() + SETTLED * 2;
        let items = scan(Some(&base), Some(&state), later);
        assert_eq!(
            sizes(&items),
            [
                ("models", 10),
                ("caches", 3),
                ("downloads", 5),
                ("partial", 2),
                ("chats", 1),
                ("recordings", 4),
                ("log", 6),
                ("stats", 8),
            ]
        );
        for item in &items {
            clear(item).unwrap();
        }
        assert!(model.exists() && shared.exists() && linked.exists());
        assert!(!cache.exists() && !old.exists());
        assert!(state.join("sessions/s.json").exists());
        assert_eq!(std::fs::metadata(&log).unwrap().len(), 0, "kept, but empty");
        // Already gone.
        assert!(clear(&items[1]).unwrap_err().contains("cannot clear"));
        assert!(scan(None, None, later).is_empty());
    }
}
