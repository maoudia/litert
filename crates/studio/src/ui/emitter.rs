//! Production [`Emitter`] for the GPUI shell: sends chat events into the
//! async channel the chat view drains.

use async_channel::Sender;

use crate::chat::{ChatEvent, Emitter};

pub struct GpuiEmitter(pub Sender<ChatEvent>);

impl Emitter for GpuiEmitter {
    fn emit(&self, event: ChatEvent) {
        // A closed receiver just means the view went away mid-stream.
        let _ = self.0.send_blocking(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitter_forwards_events() {
        let (tx, rx) = async_channel::unbounded();
        let emitter = GpuiEmitter(tx);
        emitter.emit(ChatEvent::Token {
            turn: 3,
            text: "hi".into(),
        });
        assert_eq!(
            rx.recv_blocking().unwrap(),
            ChatEvent::Token {
                turn: 3,
                text: "hi".into()
            }
        );
    }
}
