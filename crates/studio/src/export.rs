//! Markdown export of a chat session.

use crate::chat_state::Role;
use crate::store::Session;

/// Render a session as Markdown: `# <title>`, then one block per message
/// with `**You:**` / `**Model:**` labels, separated by blank lines.
pub fn to_markdown(session: &Session) -> String {
    let mut out = format!("# {}\n", session.title);
    for msg in &session.msgs {
        let who = match msg.role {
            Role::User => "You",
            Role::Assistant => "Model",
        };
        out.push_str(&format!("\n**{who}:**\n\n{}\n", msg.content));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_state::{ChatMsg, Role};

    #[test]
    fn markdown_has_title_and_roles() {
        let s = Session {
            id: "a".into(),
            title: "Greeting".into(),
            msgs: vec![
                ChatMsg {
                    role: Role::User,
                    content: "Hi".into(),
                    attachments: Vec::new(),
                    usage: None,
                },
                ChatMsg {
                    role: Role::Assistant,
                    content: "Hello".into(),
                    attachments: Vec::new(),
                    usage: None,
                },
            ],
        };
        let md = to_markdown(&s);
        assert!(md.starts_with("# Greeting\n"));
        assert!(md.contains("**You:**\n\nHi"));
        assert!(md.contains("**Model:**\n\nHello"));
    }

    #[test]
    fn empty_session_is_title_only() {
        let s = Session {
            id: "a".into(),
            title: "Empty".into(),
            msgs: vec![],
        };
        assert_eq!(to_markdown(&s), "# Empty\n");
    }
}
