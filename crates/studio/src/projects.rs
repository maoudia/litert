//! Projects: a folder the chats are about. The model's tools work there, the
//! folder's instructions go with each question and its chats are listed
//! apart. Folders other coding tools already know can be picked up.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

/// Longest instructions sent along, so a small context window survives them.
const INSTRUCTION_CHARS: usize = 4000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub folder: PathBuf,
    /// Where it was found, such as `Claude Code`; empty when opened here.
    #[serde(default)]
    pub from: String,
}

impl Project {
    pub fn new(folder: PathBuf, from: &str) -> Self {
        let name = folder
            .file_name()
            .unwrap_or(folder.as_os_str())
            .to_string_lossy()
            .into_owned();
        Self {
            name,
            folder,
            from: from.into(),
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let text = format!("{} {}", self.name, self.folder.display()).to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|word| text.contains(word))
    }
}

/// The user's own list and the one in use.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Projects {
    #[serde(default)]
    pub list: Vec<Project>,
    #[serde(default)]
    pub current: Option<PathBuf>,
}

impl Projects {
    fn file(state_dir: &Path) -> PathBuf {
        state_dir.join("projects.json")
    }

    pub fn load(state_dir: &Path) -> Self {
        std::fs::read_to_string(Self::file(state_dir))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, state_dir: &Path) -> Result<(), String> {
        let file = Self::file(state_dir);
        std::fs::write(&file, format!("{:#}", serde_json::json!(self)))
            .map_err(|e| format!("cannot write {}: {e}", file.display()))
    }

    pub fn active(&self) -> Option<&Project> {
        let current = self.current.as_ref()?;
        self.list.iter().find(|p| &p.folder == current)
    }

    /// Use `project`, adding it to the list if it is new.
    pub fn choose(&mut self, project: Project) {
        self.current = Some(project.folder.clone());
        if !self.list.iter().any(|p| p.folder == project.folder) {
            self.list.push(project);
        }
    }

    /// Forget a project. Its folder and chats stay.
    pub fn remove(&mut self, folder: &Path) {
        self.list.retain(|p| p.folder != folder);
        if self.current.as_deref() == Some(folder) {
            self.current = None;
        }
    }
}

/// The keys of `projects` in Claude Code's `~/.claude.json`.
fn claude(home: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(home.join(".claude.json")) else {
        return Vec::new();
    };
    let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    value["projects"]
        .as_object()
        .map_or_else(Vec::new, |all| all.keys().map(PathBuf::from).collect())
}

/// opencode's database, read with the `sqlite3` program; none without it.
fn opencode(home: &Path) -> Vec<PathBuf> {
    let database = home.join(".local/share/opencode/opencode.db");
    if !database.is_file() {
        return Vec::new();
    }
    Command::new("sqlite3")
        .arg("-readonly")
        .arg(database)
        .arg("select worktree from project order by time_updated desc")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map_or_else(Vec::new, |out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(PathBuf::from)
                .collect()
        })
}

/// The `[projects."…"]` tables of Codex's configuration.
fn codex(home: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(home.join(".codex/config.toml")) else {
        return Vec::new();
    };
    let value: toml::Table = text.parse().unwrap_or_default();
    value
        .get("projects")
        .and_then(toml::Value::as_table)
        .map_or_else(Vec::new, |all| all.keys().map(PathBuf::from).collect())
}

/// Tools keep their own throwaway work folders in hidden places under home.
fn hidden(folder: &Path, home: &Path) -> bool {
    folder.strip_prefix(home).is_ok_and(|rest| {
        rest.components()
            .any(|part| part.as_os_str().to_string_lossy().starts_with('.'))
    })
}

/// The folders other tools work in that still exist, each once. The home
/// folder, the root and hidden folders under home are not projects.
pub fn discover(home: &Path) -> Vec<Project> {
    let mut found: Vec<Project> = Vec::new();
    for (from, folders) in [
        ("Claude Code", claude(home)),
        ("OpenCode", opencode(home)),
        ("Codex", codex(home)),
    ] {
        for folder in folders {
            if folder != home
                && folder.parent().is_some()
                && !hidden(&folder, home)
                && folder.is_dir()
                && !found.iter().any(|p| p.folder == folder)
            {
                found.push(Project::new(folder, from));
            }
        }
    }
    found.sort_by_key(|p| p.name.to_lowercase());
    found
}

/// What the system prompt says about the project: where it is, and its
/// `AGENTS.md` (or `CLAUDE.md`), cut to a budget.
pub fn prompt(folder: &Path) -> String {
    let mut text = format!(
        "You are working in the project folder {}.",
        folder.display()
    );
    let found = ["AGENTS.md", "CLAUDE.md"].into_iter().find_map(|name| {
        let body = std::fs::read_to_string(folder.join(name)).ok()?;
        (!body.trim().is_empty()).then_some((name, body))
    });
    if let Some((name, body)) = found {
        let kept: String = body.chars().take(INSTRUCTION_CHARS).collect();
        text.push_str(&format!("\n\nThe project's {name}:\n{kept}"));
        if kept.len() < body.len() {
            text.push_str("\n… (cut short)");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn the_list_is_kept_and_removing_forgets_only_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let mut projects = Projects::load(dir.path());
        assert_eq!(projects, Projects::default());
        projects.choose(Project::new(dir.path().join("one"), ""));
        projects.choose(Project::new(dir.path().join("two"), "Codex"));
        projects.choose(Project::new(dir.path().join("one"), "Codex"));
        assert_eq!(projects.list.len(), 2);
        assert_eq!(projects.active().unwrap().name, "one");
        projects.save(dir.path()).unwrap();
        assert_eq!(Projects::load(dir.path()), projects);
        projects.remove(&dir.path().join("two"));
        assert!(projects.active().is_some());
        projects.remove(&dir.path().join("one"));
        assert!(projects.active().is_none() && projects.list.is_empty());
        assert!(projects.save(&dir.path().join("no/such")).is_err());
    }

    #[test]
    fn folders_of_other_tools_are_found_once_and_only_if_they_exist() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let [a, b] = ["a", "B"].map(|n| dir.path().join(n));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let scratch = home.join(".tool/scratch/one");
        std::fs::create_dir_all(&scratch).unwrap();
        assert!(discover(&home).is_empty());
        let claude = serde_json::json!({"projects": {
            a.to_str().unwrap(): {}, home.to_str().unwrap(): {}, scratch.to_str().unwrap(): {}, "/": {}, "/no/such/place": {},
        }});
        put(&home.join(".claude.json"), &claude.to_string());
        let toml = format!(
            "[projects.'{}']\n[projects.'{}']\n",
            a.display(),
            b.display()
        );
        put(&home.join(".codex/config.toml"), &toml);
        // Not a database: opencode's list is simply empty.
        put(
            &home.join(".local/share/opencode/opencode.db"),
            "not sqlite",
        );
        let found = discover(&home);
        assert_eq!(
            found
                .iter()
                .map(|p| (p.name.as_str(), p.from.as_str()))
                .collect::<Vec<_>>(),
            [("a", "Claude Code"), ("B", "Codex")]
        );
        assert!(found[1].matches("b ") && !found[1].matches("b zzz"));
    }

    #[test]
    fn the_prompt_names_the_folder_and_carries_its_instructions() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!prompt(dir.path()).contains(".md"));
        put(&dir.path().join("CLAUDE.md"), "Use tabs.");
        assert!(prompt(dir.path()).ends_with("The project's CLAUDE.md:\nUse tabs."));
        put(&dir.path().join("AGENTS.md"), &"x".repeat(5000));
        let text = prompt(dir.path());
        assert!(text.contains("AGENTS.md") && text.ends_with("(cut short)"));
        assert!(text.len() < INSTRUCTION_CHARS + 300);
    }

    #[cfg(unix)]
    #[test]
    fn opencode_folders_are_read_from_its_database() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join(".local/share/opencode");
        std::fs::create_dir_all(&data).unwrap();
        let folder = dir.path().join("made");
        std::fs::create_dir(&folder).unwrap();
        let sql = format!(
            "create table project(worktree text, time_updated integer);\
             insert into project values ('{}', 1);",
            folder.display()
        );
        let made = Command::new("sqlite3")
            .arg(data.join("opencode.db"))
            .arg(sql)
            .status()
            .unwrap();
        assert!(made.success());
        assert_eq!(discover(dir.path()), [Project::new(folder, "OpenCode")]);
    }
}
