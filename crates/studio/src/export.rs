//! Markdown export of a chat session.

use crate::chat_state::Role;
use crate::store::Session;

/// The name the save dialog suggests for a chat called `title`.
pub fn file_name(title: &str) -> String {
    let safe: String = title
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    let name = if safe.trim_matches('-').is_empty() {
        "chat"
    } else {
        &safe
    };
    format!("{name}.md")
}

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
        for call in &msg.calls {
            let result = call.result.as_deref().unwrap_or("not run");
            out.push_str(&format!(
                "\nTool `{}` `{}`:\n\n```\n{result}\n```\n",
                call.call.name, call.call.arguments
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_state::{ChatMsg, Role};

    #[test]
    fn file_names_keep_letters_and_never_end_up_empty() {
        assert_eq!(file_name("Hello, world!"), "Hello--world-.md");
        assert_eq!(file_name("???"), "chat.md");
    }

    #[test]
    fn markdown_has_title_and_roles() {
        let s = Session {
            id: "a".into(),
            title: "Greeting".into(),
            project: None,
            msgs: vec![
                ChatMsg {
                    role: Role::User,
                    content: "Hi".into(),
                    attachments: Vec::new(),
                    usage: None,
                    preset: None,
                    calls: Vec::new(),
                    thought: String::new(),
                },
                ChatMsg {
                    role: Role::Assistant,
                    content: "Hello".into(),
                    attachments: Vec::new(),
                    usage: None,
                    preset: None,
                    calls: Vec::new(),
                    thought: String::new(),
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
            project: None,
        };
        assert_eq!(to_markdown(&s), "# Empty\n");
    }

    #[test]
    fn tool_calls_are_written_with_their_results() {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;
        let call = |result: Option<&str>| Call {
            call: ToolCall {
                id: "1".into(),
                name: "run".into(),
                arguments: "{}".into(),
            },
            result: result.map(String::from),
            running: false,
        };
        let mut reply = ChatMsg::new(Role::Assistant, "");
        reply.calls = vec![call(Some("out")), call(None)];
        let text = to_markdown(&Session::from_msgs("a", vec![reply]));
        assert!(text.contains("Tool `run` `{}`:\n\n```\nout\n```"), "{text}");
        assert!(text.contains("not run"));
    }
}
