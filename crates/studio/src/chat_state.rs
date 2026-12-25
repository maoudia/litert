//! Pure chat reducer: folds streamed [`ChatEvent`]s into the conversation
//! state. Port of the former Svelte `chatState.ts` with the same behaviour.

use crate::attach::Attachment;
use crate::chat::ChatEvent;
use crate::stats::Record;
use lmkit_core::openai::ToolCall;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

/// A tool the model asked for, and what came of it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Call {
    #[serde(flatten)]
    pub call: ToolCall,
    /// `None` until it ran or was refused.
    pub result: Option<String>,
    /// Running right now.
    #[serde(skip)]
    pub running: bool,
}

/// One message in a conversation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatMsg {
    pub role: Role,
    pub content: String,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// What the server counted for this reply.
    #[serde(default)]
    pub usage: Option<Record>,
    /// The preset a reply was written under.
    #[serde(default)]
    pub preset: Option<String>,
    /// Tools this reply asked for.
    #[serde(default)]
    pub calls: Vec<Call>,
    /// What the model reasoned before it answered.
    #[serde(default)]
    pub thought: String,
}

/// The conversation plus the turn filter and busy/error flags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatState {
    pub msgs: Vec<ChatMsg>,
    pub turn: Option<u32>,
    pub busy: bool,
    pub error: Option<String>,
    /// The preset of the running turn.
    pub preset: Option<String>,
}

impl ChatState {
    /// Fresh empty conversation.
    pub fn new() -> Self {
        Self::default()
    }

    /// Open a turn: the user message enters the history only once the turn
    /// started, and the state starts listening for that turn id.
    pub fn start_turn(&mut self, turn: u32, prompt: String, attachments: Vec<Attachment>) {
        self.msgs.push(ChatMsg {
            role: Role::User,
            content: prompt,
            attachments,
            usage: None,
            preset: None,
            calls: Vec::new(),
            thought: String::new(),
        });
        self.turn = Some(turn);
        self.busy = true;
        self.error = None;
    }

    /// Listen for a turn that carries on from the tool results.
    pub fn resume(&mut self, turn: u32) {
        self.turn = Some(turn);
        self.busy = true;
        self.error = None;
    }

    /// The calls of the newest reply that nothing has answered yet.
    pub fn unanswered(&self) -> bool {
        self.msgs
            .last()
            .is_some_and(|m| m.calls.iter().any(|c| c.result.is_none()))
    }

    /// History for the next send: every message with content or calls, each
    /// call followed by its result.
    pub fn history(&self) -> Vec<lmkit_core::openai::HistoryMsg> {
        use lmkit_core::openai::{HistoryMsg, Role as Wire};
        let mut history = Vec::new();
        for m in &self.msgs {
            if m.content.is_empty() && m.calls.is_empty() {
                continue;
            }
            history.push(HistoryMsg {
                role: match m.role {
                    Role::User => Wire::User,
                    Role::Assistant => Wire::Assistant,
                },
                content: m.content.clone(),
                // A file moved since it was sent is left out of the history.
                parts: m.attachments.iter().filter_map(|a| a.part().ok()).collect(),
                tool_calls: m.calls.iter().map(|c| c.call.clone()).collect(),
                tool_call_id: None,
            });
            history.extend(m.calls.iter().map(|c| HistoryMsg {
                role: Wire::Tool,
                // The server wants an answer to every call.
                content: c.result.clone().unwrap_or_else(|| "Not run.".into()),
                parts: Vec::new(),
                tool_calls: Vec::new(),
                tool_call_id: Some(c.call.id.clone()),
            }));
        }
        history
    }
}

impl ChatMsg {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self {
            role,
            content: content.into(),
            attachments: Vec::new(),
            usage: None,
            preset: None,
            calls: Vec::new(),
            thought: String::new(),
        }
    }
}

/// The reply being written: the newest message while it is still open (none
/// of its calls answered, and `more` holds), else a new one.
fn open_reply(state: &mut ChatState, more: fn(&ChatMsg) -> bool) -> &mut ChatMsg {
    let open = state.msgs.last().is_some_and(|m| {
        m.role == Role::Assistant && m.calls.iter().all(|c| c.result.is_none()) && more(m)
    });
    if !open {
        let mut msg = ChatMsg::new(Role::Assistant, "");
        msg.preset = state.preset.clone();
        state.msgs.push(msg);
    }
    let last = state.msgs.len() - 1;
    &mut state.msgs[last]
}

/// Fold one streamed event into `state`. Events stamped with another turn
/// belong to an older/abandoned stream and return the state untouched. A
/// Token appends to the trailing assistant message (starting one if
/// needed), Done ends the turn, Error ends it and surfaces the message
/// while any partial text stays on screen.
pub fn reduce(mut state: ChatState, event: &ChatEvent) -> ChatState {
    let event_turn = match event {
        ChatEvent::Token { turn, .. }
        | ChatEvent::Usage { turn, .. }
        | ChatEvent::Thought { turn, .. }
        | ChatEvent::Calls { turn, .. }
        | ChatEvent::Done { turn }
        | ChatEvent::Error { turn, .. } => *turn,
    };
    if state.turn != Some(event_turn) {
        return state;
    }
    match event {
        ChatEvent::Token { text, .. } => {
            open_reply(&mut state, |m| m.calls.is_empty() && m.usage.is_none())
                .content
                .push_str(text);
            state.busy = true;
            state.error = None;
        }
        // A reply that was all thinking or all calls still needs a bubble.
        ChatEvent::Usage { record, .. } => {
            open_reply(&mut state, |_| true).usage = Some(record.clone());
        }
        ChatEvent::Thought { text, .. } => {
            open_reply(&mut state, |m| m.calls.is_empty() && m.usage.is_none()).thought =
                text.clone();
            state.busy = true;
        }
        ChatEvent::Calls { calls, .. } => {
            open_reply(&mut state, |m| m.calls.is_empty() && m.usage.is_none()).calls = calls
                .iter()
                .map(|call| Call {
                    call: call.clone(),
                    result: None,
                    running: false,
                })
                .collect();
        }
        ChatEvent::Done { .. } => {
            state.busy = false;
            state.error = None;
        }
        ChatEvent::Error { message, .. } => {
            state.busy = false;
            state.error = Some(message.clone());
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_carries_files_that_still_exist() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("n.txt");
        std::fs::write(&file, "x").unwrap();
        let mut state = ChatState::new();
        let files = vec![
            Attachment::new(file),
            Attachment::new(dir.path().join("moved.txt")),
            Attachment::new(dir.path().join("moved.png")),
        ];
        state.start_turn(1, "hi".into(), files);
        let history = state.history();
        assert_eq!(history[0].parts.len(), 1);
        assert_eq!(history[0].content, "hi");
    }

    #[test]
    fn usage_lands_on_the_reply_or_makes_an_empty_one() {
        let record = crate::stats::Record::default();
        let mut state = ChatState::new();
        state.start_turn(1, "hi".into(), Vec::new());
        let usage = ChatEvent::Usage {
            turn: 1,
            record: record.clone(),
        };
        let state = reduce(state, &usage);
        assert_eq!(state.msgs.len(), 2);
        assert_eq!(
            (state.msgs[1].content.as_str(), &state.msgs[1].usage),
            ("", &Some(record))
        );
        let state = reduce(state, &usage);
        assert_eq!(state.msgs.len(), 2);
    }

    #[test]
    fn the_thought_lands_on_the_reply_it_came_with() {
        let mut state = ChatState::new();
        state.start_turn(1, "hi".into(), Vec::new());
        let token = ChatEvent::Token {
            turn: 1,
            text: "ok".into(),
        };
        let thought = ChatEvent::Thought {
            turn: 1,
            text: "hmm".into(),
        };
        let state = reduce(reduce(state, &token), &thought);
        assert_eq!(state.msgs.len(), 2);
        assert_eq!(state.msgs[1].thought, "hmm");
    }

    #[test]
    fn calls_wait_on_their_reply_and_the_answer_goes_in_a_new_one() {
        let mut state = ChatState::new();
        state.start_turn(1, "go".into(), Vec::new());
        let call = ToolCall {
            id: "c".into(),
            name: "sh".into(),
            arguments: "{}".into(),
        };
        let events = [
            ChatEvent::Calls {
                turn: 1,
                calls: vec![call],
            },
            ChatEvent::Usage {
                turn: 1,
                record: Default::default(),
            },
            ChatEvent::Done { turn: 1 },
        ];
        let mut state = events.iter().fold(state, reduce);
        assert_eq!(state.msgs.len(), 2);
        assert!(state.msgs[1].usage.is_some() && state.unanswered());
        // Unanswered calls still go back with an answer.
        let history = state.history();
        assert_eq!(history.len(), 3);
        assert_eq!(history[2].content, "Not run.");
        assert_eq!(history[2].tool_call_id.as_deref(), Some("c"));

        state.msgs[1].calls[0].result = Some("ok".into());
        assert!(!state.unanswered());
        state.resume(2);
        assert!(state.busy);
        let events = [
            ChatEvent::Usage {
                turn: 2,
                record: Default::default(),
            },
            ChatEvent::Token {
                turn: 2,
                text: "done".into(),
            },
        ];
        let state = events.iter().fold(state, reduce);
        assert_eq!(state.msgs.len(), 4);
        assert_eq!(state.msgs[3].content, "done");
        assert_eq!(state.history()[2].content, "ok");
    }

    fn base() -> ChatState {
        ChatState {
            msgs: vec![
                ChatMsg {
                    role: Role::User,
                    content: "q".into(),
                    attachments: Vec::new(),
                    usage: None,
                    preset: None,
                    calls: Vec::new(),
                    thought: String::new(),
                },
                ChatMsg {
                    role: Role::Assistant,
                    content: "Hel".into(),
                    attachments: Vec::new(),
                    usage: None,
                    preset: None,
                    calls: Vec::new(),
                    thought: String::new(),
                },
            ],
            turn: Some(0),
            busy: true,
            error: None,
            preset: None,
        }
    }

    #[test]
    fn appends_tokens_to_the_current_assistant_message() {
        let next = reduce(
            base(),
            &ChatEvent::Token {
                turn: 0,
                text: "lo".into(),
            },
        );
        assert_eq!(next.msgs[1].content, "Hello");
        assert_eq!(next.msgs.len(), 2);
    }

    #[test]
    fn ignores_events_from_stale_turns() {
        let next = reduce(
            base(),
            &ChatEvent::Token {
                turn: 7,
                text: "x".into(),
            },
        );
        assert_eq!(next, base());
    }

    #[test]
    fn done_and_error_end_the_busy_state_and_error_keeps_partial_text() {
        let d = reduce(base(), &ChatEvent::Done { turn: 0 });
        assert!(!d.busy);
        let e = reduce(
            base(),
            &ChatEvent::Error {
                turn: 0,
                message: "boom".into(),
            },
        );
        assert!(!e.busy);
        assert_eq!(e.error.as_deref(), Some("boom"));
        assert_eq!(e.msgs[1].content, "Hel");
    }

    #[test]
    fn token_after_user_starts_an_assistant_message() {
        let state = ChatState {
            msgs: vec![ChatMsg {
                role: Role::User,
                content: "q".into(),
                attachments: Vec::new(),
                usage: None,
                preset: None,
                calls: Vec::new(),
                thought: String::new(),
            }],
            turn: Some(0),
            busy: true,
            error: None,
            preset: None,
        };
        let next = reduce(
            state,
            &ChatEvent::Token {
                turn: 0,
                text: "a".into(),
            },
        );
        assert_eq!(next.msgs.len(), 2);
        assert_eq!(next.msgs[1].role, Role::Assistant);
        assert_eq!(next.msgs[1].content, "a");
    }

    #[test]
    fn token_clears_a_previous_error() {
        let state = ChatState {
            error: Some("old".into()),
            ..base()
        };
        let next = reduce(
            state,
            &ChatEvent::Token {
                turn: 0,
                text: "!".into(),
            },
        );
        assert_eq!(next.error, None);
    }

    #[test]
    fn calls_join_the_reply_already_being_written() {
        let mut state = ChatState {
            busy: true,
            turn: Some(1),
            ..Default::default()
        };
        for event in [
            ChatEvent::Token {
                turn: 1,
                text: "Looking.".into(),
            },
            ChatEvent::Calls {
                turn: 1,
                calls: Vec::new(),
            },
        ] {
            state = reduce(state, &event);
        }
        assert_eq!(state.msgs.len(), 1);
        // A reply whose usage is in has ended: later calls are a new one.
        state.msgs[0].usage = Some(Default::default());
        let calls = Vec::new();
        state = reduce(state, &ChatEvent::Calls { turn: 1, calls });
        assert_eq!(state.msgs.len(), 2);
    }
}
