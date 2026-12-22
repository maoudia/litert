//! Pure chat reducer: folds streamed [`ChatEvent`]s into the conversation
//! state. Port of the former Svelte `chatState.ts` with the same behaviour.

use crate::chat::ChatEvent;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

/// One message in a conversation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChatMsg {
    pub role: Role,
    pub content: String,
}

/// The conversation plus the turn filter and busy/error flags.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatState {
    pub msgs: Vec<ChatMsg>,
    pub turn: Option<u32>,
    pub busy: bool,
    pub error: Option<String>,
}

impl ChatState {
    /// Fresh empty conversation.
    pub fn new() -> Self {
        Self::default()
    }

    /// Open a turn: the user message enters the history only once the turn
    /// started, and the state starts listening for that turn id.
    pub fn start_turn(&mut self, turn: u32, prompt: String) {
        self.msgs.push(ChatMsg {
            role: Role::User,
            content: prompt,
        });
        self.turn = Some(turn);
        self.busy = true;
        self.error = None;
    }

    /// History for the next send: every message with content, snake case on
    /// the wire.
    pub fn history(&self) -> Vec<lmkit_core::openai::HistoryMsg> {
        self.msgs
            .iter()
            .filter(|m| !m.content.is_empty())
            .map(|m| lmkit_core::openai::HistoryMsg {
                role: match m.role {
                    Role::User => lmkit_core::openai::Role::User,
                    Role::Assistant => lmkit_core::openai::Role::Assistant,
                },
                content: m.content.clone(),
            })
            .collect()
    }
}

/// Fold one streamed event into `state`. Events stamped with another turn
/// belong to an older/abandoned stream and return the state untouched. A
/// Token appends to the trailing assistant message (starting one if
/// needed), Done ends the turn, Error ends it and surfaces the message
/// while any partial text stays on screen.
pub fn reduce(mut state: ChatState, event: &ChatEvent) -> ChatState {
    let event_turn = match event {
        ChatEvent::Token { turn, .. }
        | ChatEvent::Done { turn }
        | ChatEvent::Error { turn, .. } => *turn,
    };
    if state.turn != Some(event_turn) {
        return state;
    }
    match event {
        ChatEvent::Token { text, .. } => {
            match state.msgs.last_mut() {
                Some(last) if last.role == Role::Assistant => last.content.push_str(text),
                _ => state.msgs.push(ChatMsg {
                    role: Role::Assistant,
                    content: text.clone(),
                }),
            }
            state.busy = true;
            state.error = None;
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

/// Approximate stream rate: the turn's token-event count over its elapsed
/// time. Zero elapsed time reports 0.0 instead of infinity.
pub fn tokens_per_sec(n_tokens: usize, elapsed: std::time::Duration) -> f64 {
    let secs = elapsed.as_secs_f64();
    if secs == 0.0 {
        0.0
    } else {
        n_tokens as f64 / secs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> ChatState {
        ChatState {
            msgs: vec![
                ChatMsg {
                    role: Role::User,
                    content: "q".into(),
                },
                ChatMsg {
                    role: Role::Assistant,
                    content: "Hel".into(),
                },
            ],
            turn: Some(0),
            busy: true,
            error: None,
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
            }],
            turn: Some(0),
            busy: true,
            error: None,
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
    fn tps_zero_elapsed_is_zero() {
        assert_eq!(tokens_per_sec(100, std::time::Duration::ZERO), 0.0);
    }

    #[test]
    fn tps_100_tokens_2s_is_50() {
        assert_eq!(tokens_per_sec(100, std::time::Duration::from_secs(2)), 50.0);
    }
}
