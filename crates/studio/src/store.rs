//! Persistent chat sessions on disk: one JSON file per session under
//! `state_dir()/sessions/<id>.json`. Corrupt or foreign files are skipped
//! so a broken file can never stop the app from starting.

use std::path::{Path, PathBuf};

use crate::chat_state::ChatMsg;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub msgs: Vec<ChatMsg>,
    /// The folder of the project the chat belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
}

impl Session {
    /// Build a session whose title is the first 40 characters of the first
    /// user message (or "New chat" when there is none).
    pub fn from_msgs(id: impl Into<String>, msgs: Vec<ChatMsg>) -> Self {
        let title = msgs
            .iter()
            .find(|m| m.role == crate::chat_state::Role::User)
            .map(|m| m.content.chars().take(40).collect::<String>())
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| "New chat".to_string());
        Self {
            id: id.into(),
            title,
            msgs,
            project: None,
        }
    }
}

pub fn sessions_dir(dir: &Path) -> PathBuf {
    dir.join("sessions")
}

fn file_for(dir: &Path, id: &str) -> PathBuf {
    sessions_dir(dir).join(format!("{id}.json"))
}

/// Every valid session under `dir/sessions`, oldest-file-name first.
/// Missing directory => empty list; corrupt files are skipped.
pub fn load_all(dir: &Path) -> Vec<Session> {
    let Ok(entries) = std::fs::read_dir(sessions_dir(dir)) else {
        return Vec::new();
    };
    let mut sessions: Vec<Session> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|text| serde_json::from_str::<Session>(&text).ok())
        .collect();
    sessions.sort_by(|a, b| a.id.cmp(&b.id));
    sessions
}

/// Atomically write one session: temp file in the same directory, then
/// rename over the target.
pub fn save(dir: &Path, session: &Session) -> Result<(), String> {
    let sessions = sessions_dir(dir);
    std::fs::create_dir_all(&sessions)
        .map_err(|e| format!("cannot create {}: {e}", sessions.display()))?;
    let target = file_for(dir, &session.id);
    let tmp = sessions.join(format!(".{}.tmp", session.id));
    // Printing a `Value` cannot fail, unlike serializing to a `String`.
    let text = format!("{:#}", serde_json::json!(session));
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &target).map_err(|e| format!("cannot rename {}: {e}", target.display()))
}

/// Delete a session; a missing file is not an error.
pub fn delete(dir: &Path, id: &str) -> Result<(), String> {
    let target = file_for(dir, id);
    match std::fs::remove_file(&target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("cannot delete {}: {e}", target.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_load_oldest_first_and_a_blocked_write_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        for id in ["b", "a"] {
            save(dir.path(), &Session::from_msgs(id.to_string(), Vec::new())).unwrap();
        }
        let ids: Vec<String> = load_all(dir.path()).into_iter().map(|s| s.id).collect();
        assert_eq!(ids, ["a", "b"]);
        // A folder where the temporary file goes.
        std::fs::create_dir(sessions_dir(dir.path()).join(".c.tmp")).unwrap();
        let err = save(dir.path(), &Session::from_msgs("c".to_string(), Vec::new())).unwrap_err();
        assert!(err.starts_with("cannot write"), "{err}");
    }

    #[test]
    fn failures_to_write_or_delete_name_the_path() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let session = Session {
            id: "a".into(),
            title: "t".into(),
            msgs: Vec::new(),
            project: None,
        };
        let err = save(file.path(), &session).unwrap_err();
        assert!(err.starts_with("cannot create "), "{err}");
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(file_for(dir.path(), "a")).unwrap();
        let err = save(dir.path(), &session).unwrap_err();
        assert!(err.starts_with("cannot rename "), "{err}");
        let err = delete(dir.path(), "a").unwrap_err();
        assert!(err.starts_with("cannot delete "), "{err}");
    }
    use crate::chat_state::Role;

    fn msg(role: Role, content: &str) -> ChatMsg {
        ChatMsg {
            role,
            content: content.into(),
            attachments: Vec::new(),
            usage: None,
            preset: None,
            calls: Vec::new(),
            thought: String::new(),
        }
    }

    #[test]
    fn save_then_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::from_msgs("a", vec![msg(Role::User, "hello")]);
        save(dir.path(), &s).unwrap();
        assert_eq!(load_all(dir.path()), vec![s]);
    }

    #[test]
    fn corrupt_file_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let good = Session::from_msgs("b", vec![msg(Role::User, "ok")]);
        save(dir.path(), &good).unwrap();
        std::fs::write(sessions_dir(dir.path()).join("a.json"), "{garbage").unwrap();
        assert_eq!(load_all(dir.path()), vec![good]);
    }

    #[test]
    fn delete_missing_is_ok() {
        let dir = tempfile::tempdir().unwrap();
        assert!(delete(dir.path(), "nope").is_ok());
    }

    #[test]
    fn title_takes_first_40_chars_of_first_user_message() {
        let long = "x".repeat(50);
        let s = Session::from_msgs("a", vec![msg(Role::User, &long)]);
        assert_eq!(s.title.chars().count(), 40);
        let empty = Session::from_msgs("b", vec![]);
        assert_eq!(empty.title, "New chat");
    }

    #[test]
    fn delete_removes_saved_session() {
        let dir = tempfile::tempdir().unwrap();
        let s = Session::from_msgs("a", vec![msg(Role::User, "hi")]);
        save(dir.path(), &s).unwrap();
        delete(dir.path(), "a").unwrap();
        assert!(load_all(dir.path()).is_empty());
    }
}
