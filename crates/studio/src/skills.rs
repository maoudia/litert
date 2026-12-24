//! Agent skills: folders holding a `SKILL.md`, as Claude Code, Codex and
//! opencode write them. The model is told each enabled skill's name and
//! purpose, and reads the rest only when it asks.

use std::path::{Path, PathBuf};

/// Where skills are looked for, under the home directory; the first of a name
/// wins.
const FOLDERS: [&str; 5] = [
    ".lmkit/skills",
    ".claude/skills",
    ".agents/skills",
    ".codex/skills",
    ".config/opencode/skills",
];

/// The skills that come with the app, for working on a server. One of the
/// user's or the project's with the same name takes its place.
const BUILT_IN: [&str; 3] = [
    include_str!("../skills/disk-full/SKILL.md"),
    include_str!("../skills/service-down/SKILL.md"),
    include_str!("../skills/read-logs/SKILL.md"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The `SKILL.md`; empty for one that comes with the app.
    pub file: PathBuf,
    /// The folder it was found under, such as `.claude/skills`.
    pub from: &'static str,
}

/// `name:` and `description:` of a front matter block; a folded (`>`, `|`)
/// description takes the indented lines below it.
fn front_matter(text: &str) -> (Option<String>, String) {
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return (None, String::new());
    }
    let (mut name, mut description, mut folding) = (None, String::new(), false);
    for line in lines.take_while(|l| l.trim_end() != "---") {
        if folding && line.starts_with([' ', '\t']) {
            if !description.is_empty() {
                description.push(' ');
            }
            description.push_str(line.trim());
            continue;
        }
        folding = false;
        let value = |key: &str| {
            line.strip_prefix(key)
                .map(|v| v.trim().trim_matches(['"', '\'']).to_string())
        };
        if let Some(v) = value("name:") {
            name = Some(v);
        } else if let Some(v) = value("description:") {
            folding = v.is_empty() || v.starts_with(['>', '|']);
            if !folding {
                description = v;
            }
        }
    }
    (name, description)
}

impl Skill {
    /// The whole `SKILL.md`.
    pub fn text(&self) -> std::io::Result<String> {
        let own = BUILT_IN
            .iter()
            .find(|text| front_matter(text).0.as_ref() == Some(&self.name));
        match own.filter(|_| self.file.as_os_str().is_empty()) {
            Some(text) => Ok((*text).to_string()),
            None => std::fs::read_to_string(&self.file),
        }
    }
}

fn built_in() -> impl Iterator<Item = Skill> {
    BUILT_IN.iter().filter_map(|text| {
        let (name, description) = front_matter(text);
        Some(Skill {
            name: name?,
            description,
            file: PathBuf::new(),
            from: "built in",
        })
    })
}

fn read(folder: &Path, from: &'static str) -> Option<Skill> {
    let file = folder.join("SKILL.md");
    let text = std::fs::read_to_string(&file).ok()?;
    let (name, description) = front_matter(&text);
    let name = name
        .filter(|n| !n.is_empty())
        .or_else(|| Some(folder.file_name()?.to_string_lossy().into_owned()))?;
    Some(Skill {
        name,
        description,
        file,
        from,
    })
}

/// Every skill installed under `home`, by name.
pub fn find(home: &Path) -> Vec<Skill> {
    let mut found: Vec<Skill> = Vec::new();
    for from in FOLDERS {
        let Ok(entries) = std::fs::read_dir(home.join(from)) else {
            continue;
        };
        for skill in entries.flatten().filter_map(|e| read(&e.path(), from)) {
            if !found.iter().any(|s| s.name == skill.name) {
                found.push(skill);
            }
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// The user's own skills, then the project's, then the app's; the first of a
/// name wins.
pub fn find_in(home: &Path, folder: &Path) -> Vec<Skill> {
    let mut found = find(home);
    if folder != home {
        let own: Vec<Skill> = find(folder)
            .into_iter()
            .filter(|s| !found.iter().any(|f| f.name == s.name))
            .collect();
        found.extend(own);
    }
    let rest: Vec<Skill> = built_in()
        .filter(|s| !found.iter().any(|f| f.name == s.name))
        .collect();
    found.extend(rest);
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// What the system prompt says about `skills`: one line each, cut short so a
/// small context window is not spent on the catalog.
pub fn catalog(skills: &[&Skill]) -> Option<String> {
    if skills.is_empty() {
        return None;
    }
    let mut text = String::from(
        "You have skills. When one fits the request, call load_skill with its name and follow it.\n",
    );
    for skill in skills {
        let short: String = skill.description.chars().take(160).collect();
        text.push_str(&format!("- {}: {short}\n", skill.name));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_without_a_name_is_no_skill() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("SKILL.md"), "---\nname:\n---\n").unwrap();
        // Named by its folder when the front matter names none.
        assert!(read(dir.path(), "test").is_some());
        // Read through "sub/..": its last part has no name, so no skill.
        assert!(read(&dir.path().join("sub").join(".."), "test").is_none());
    }

    fn write(home: &Path, folder: &str, text: &str) {
        let dir = home.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), text).unwrap();
    }

    #[test]
    fn skills_are_found_once_each_and_listed_briefly() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        write(
            h,
            ".claude/skills/b",
            "---\nname: beta\ndescription: \"Second.\"\n---\nbody",
        );
        write(
            h,
            ".lmkit/skills/x",
            "---\nname: beta\ndescription: Mine.\n---\n",
        );
        write(
            h,
            ".agents/skills/alpha",
            "---\ndescription: >\n  Folded over\n  two lines.\nlicense: x\n---\n",
        );
        write(h, ".codex/skills/plain", "# no front matter");
        std::fs::create_dir_all(h.join(".claude/skills/empty")).unwrap();
        let found = find(h);
        let brief: Vec<(&str, &str, &str)> = found
            .iter()
            .map(|s| (s.name.as_str(), s.description.as_str(), s.from))
            .collect();
        assert_eq!(
            brief,
            [
                ("alpha", "Folded over two lines.", ".agents/skills"),
                ("beta", "Mine.", ".lmkit/skills"),
                ("plain", "", ".codex/skills"),
            ]
        );
        let text = catalog(&found.iter().collect::<Vec<_>>()).unwrap();
        assert!(text.contains("- beta: Mine.\n"), "{text}");
        assert_eq!(catalog(&[]), None);
    }

    #[test]
    fn a_projects_skills_join_the_users_which_win() {
        let dir = tempfile::tempdir().unwrap();
        let (home, project) = (dir.path().join("h"), dir.path().join("p"));
        let skill =
            |name: &str, what: &str| format!("---\nname: {name}\ndescription: {what}\n---\n");
        write(&home, ".claude/skills/one", &skill("one", "mine"));
        write(&project, ".claude/skills/one", &skill("one", "theirs"));
        write(&project, ".claude/skills/two", &skill("two", "theirs"));
        let found = find_in(&home, &project);
        assert_eq!(
            found
                .iter()
                .map(|s| (s.name.as_str(), s.description.as_str()))
                .collect::<Vec<_>>(),
            [
                ("disk-full", find_in(&home, &home)[0].description.as_str()),
                ("one", "mine"),
                ("read-logs", find_in(&home, &home)[2].description.as_str()),
                (
                    "service-down",
                    find_in(&home, &home)[3].description.as_str()
                ),
                ("two", "theirs")
            ]
        );
        assert_eq!(find_in(&home, &home).len(), 1 + BUILT_IN.len());
    }

    #[test]
    fn the_apps_skills_are_there_until_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let found = find_in(dir.path(), dir.path());
        assert_eq!(found.len(), BUILT_IN.len());
        for skill in &found {
            let text = skill.text().unwrap();
            assert!(text.contains(&format!("name: {}\n", skill.name)), "{text}");
            // All of it reaches the model, and the catalog does not cut it.
            assert!(skill.description.chars().count() <= 160, "{}", skill.name);
            assert!(
                skill.text().unwrap().contains("terminal_run"),
                "{}",
                skill.name
            );
        }
        write(
            dir.path(),
            ".lmkit/skills/mine",
            "---\nname: read-logs\ndescription: Mine.\n---\nmy way",
        );
        let found = find_in(dir.path(), dir.path());
        let logs = found.iter().find(|s| s.name == "read-logs").unwrap();
        assert_eq!((found.len(), logs.from), (BUILT_IN.len(), ".lmkit/skills"));
        assert!(logs.text().unwrap().ends_with("my way"));
    }
}
