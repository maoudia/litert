//! Chat view: streaming conversation, model picker, preset picker,
//! persistent sessions sidebar, copy/export buttons and tokens/sec.

use std::sync::Arc;
use std::time::Instant;

use async_channel::{Receiver, Sender};
use gpui::{
    ClipboardItem, Context, Entity, Focusable, Subscription, UniformListScrollHandle, Window, div,
    prelude::*, uniform_list,
};

use crate::chat::{ChatBridge, ChatCmds, ChatEvent};
use crate::chat_state::{ChatState, Role, reduce, tokens_per_sec};
use crate::export::to_markdown;
use crate::presets::{self, Preset};
use crate::store::{self, Session};
use crate::ui::emitter::GpuiEmitter;
use crate::ui::text_input::{TextInput, TextInputEvent};

pub struct ChatView {
    cmds: Result<ChatCmds, String>,
    bridge: Arc<ChatBridge>,
    tx: Sender<ChatEvent>,
    rx: Receiver<ChatEvent>,
    pub state: ChatState,
    input: Entity<TextInput>,
    _submit_sub: Subscription,
    pub models: Vec<String>,
    pub selected_model: Option<String>,
    pub presets: Vec<Preset>,
    pub selected_preset: Option<usize>,
    pub sessions: Vec<Session>,
    pub current_session: Option<String>,
    pub notice: Option<String>,
    pub sending: bool,
    pub stopping: bool,
    turn_started: Option<Instant>,
    token_count: usize,
    pub last_tps: Option<f64>,
    consumer_started: bool,
    scroll: UniformListScrollHandle,
    last_count: usize,
    /// Destination for Markdown exports; `None` falls back to the state dir.
    pub downloads_dir: Option<std::path::PathBuf>,
}

fn state_dir_of(cmds: &Result<ChatCmds, String>) -> Option<std::path::PathBuf> {
    cmds.as_ref().ok().map(|c| c.state_dir.clone())
}

fn event_turn(event: &ChatEvent) -> u32 {
    match event {
        ChatEvent::Token { turn, .. }
        | ChatEvent::Done { turn }
        | ChatEvent::Error { turn, .. } => *turn,
    }
}

fn now_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{:x}", nanos)
}

impl ChatView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::with_cmds(ChatCmds::live(), cx)
    }

    pub fn with_cmds(cmds: Result<ChatCmds, String>, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = async_channel::unbounded();
        let state_dir = state_dir_of(&cmds);
        let presets = state_dir
            .as_deref()
            .map(presets::load)
            .unwrap_or_else(presets::builtin);
        let sessions = state_dir
            .as_deref()
            .map(store::load_all)
            .unwrap_or_default();
        let input = cx.new(|cx| TextInput::new_multiline("Send a message…", cx));
        let submit = cx.subscribe(&input, |this, _input, event: &TextInputEvent, cx| {
            if *event == TextInputEvent::Submit {
                this.send(cx);
            }
        });
        Self {
            cmds,
            bridge: Arc::new(ChatBridge::new()),
            tx,
            rx,
            state: ChatState::new(),
            input,
            _submit_sub: submit,
            models: Vec::new(),
            selected_model: None,
            presets,
            selected_preset: None,
            sessions,
            current_session: None,
            notice: None,
            sending: false,
            stopping: false,
            turn_started: None,
            token_count: 0,
            last_tps: None,
            consumer_started: false,
            scroll: UniformListScrollHandle::new(),
            last_count: 0,
            downloads_dir: std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join("Downloads"))
                .filter(|p| p.is_dir()),
        }
    }

    /// Drain the event channel into the reducer (called once by the shell).
    pub fn start_consumer(&mut self, cx: &mut Context<Self>) {
        if self.consumer_started {
            return;
        }
        self.consumer_started = true;
        let rx = self.rx.clone();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                if this
                    .update(cx, |view, cx| {
                        view.on_event(event, cx);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// Fetch the models the running server serves (best effort: empty list
    /// when the server is down).
    pub fn refresh_models(&mut self, cx: &mut Context<Self>) {
        let Ok(cmds) = self.cmds.clone() else {
            return;
        };
        let task = cx.background_spawn(async move {
            let (host, port) = cmds.addr()?;
            lmkit_core::openai::models(&host, port)
        });
        cx.spawn(async move |this, cx| {
            let Ok(models) = task.await else {
                return;
            };
            this.update(cx, |view, cx| {
                if let Some(sel) = &view.selected_model
                    && !models.contains(sel)
                {
                    view.selected_model = None;
                }
                view.models = models;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn cycle_model(&mut self, cx: &mut Context<Self>) {
        let mut choices: Vec<Option<String>> = vec![None];
        choices.extend(self.models.iter().cloned().map(Some));
        let idx = choices
            .iter()
            .position(|c| *c == self.selected_model)
            .unwrap_or(0);
        self.selected_model = choices[(idx + 1) % choices.len()].clone();
        cx.notify();
    }

    pub fn cycle_preset(&mut self, cx: &mut Context<Self>) {
        let next = match self.selected_preset {
            None => Some(0),
            Some(i) if i + 1 < self.presets.len() => Some(i + 1),
            Some(_) => None,
        };
        self.selected_preset = next;
        cx.notify();
    }

    /// Send the composer text as a new turn.
    pub fn send(&mut self, cx: &mut Context<Self>) {
        let prompt = self.input.read(cx).content().trim().to_string();
        if prompt.is_empty() || self.state.busy || self.sending {
            return;
        }
        self.sending = true;
        let history = self.state.history();
        let model = self.selected_model.clone();
        let system = self
            .selected_preset
            .and_then(|i| self.presets.get(i))
            .map(|p| p.system.clone());
        let cmds = self.cmds.clone();
        let bridge = Arc::clone(&self.bridge);
        let tx = self.tx.clone();
        let prompt_task = prompt.clone();
        let task = cx.background_spawn(async move {
            let cmds = cmds?;
            let target = cmds.effective_with_system(model.as_deref(), system.as_deref())?;
            bridge.spawn_turn(Arc::new(GpuiEmitter(tx)), &target, &prompt_task, &history)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                view.sending = false;
                match result {
                    Ok(turn) => {
                        view.state.start_turn(turn, prompt);
                        view.turn_started = Some(Instant::now());
                        view.token_count = 0;
                        view.last_tps = None;
                        view.input.update(cx, |input, cx| input.set_content("", cx));
                    }
                    Err(e) => {
                        // The turn never started: banner only, draft stays.
                        view.state.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Cancel the running turn; partial text stays.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        let Some(turn) = self.state.turn else {
            return;
        };
        if self.stopping {
            return;
        }
        self.stopping = true;
        if !self.bridge.cancel_turn(turn) {
            self.stopping = false;
        }
        cx.notify();
    }

    pub fn focus_input(&mut self, window: &mut Window, cx: &mut gpui::App) {
        let handle = self.input.focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn on_event(&mut self, event: ChatEvent, cx: &mut Context<Self>) {
        if self.state.turn != Some(event_turn(&event)) {
            return;
        }
        let terminal = !matches!(event, ChatEvent::Token { .. });
        if let ChatEvent::Token { .. } = event {
            self.token_count += 1;
            if self.turn_started.is_none() {
                self.turn_started = Some(Instant::now());
            }
        }
        self.state = reduce(self.state.clone(), &event);
        if terminal {
            self.stopping = false;
            if let Some(started) = self.turn_started.take() {
                self.last_tps = Some(tokens_per_sec(self.token_count, started.elapsed()));
            }
            if matches!(event, ChatEvent::Done { .. }) {
                self.autosave(cx);
            }
        }
    }

    fn autosave(&mut self, _cx: &mut Context<Self>) {
        let Some(dir) = state_dir_of(&self.cmds) else {
            return;
        };
        let id = self.current_session.clone().unwrap_or_else(now_id);
        let session = Session::from_msgs(id.clone(), self.state.msgs.clone());
        if let Err(e) = store::save(&dir, &session) {
            self.notice = Some(e);
            return;
        }
        self.current_session = Some(id.clone());
        self.sessions.retain(|s| s.id != id);
        self.sessions.push(session);
        self.sessions.sort_by(|a, b| a.id.cmp(&b.id));
    }

    /// Start a blank conversation.
    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.state = ChatState::new();
        self.current_session = None;
        self.notice = None;
        self.stopping = false;
        self.last_tps = None;
        cx.notify();
    }

    /// Open a saved session.
    pub fn open_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(s) = self.sessions.iter().find(|s| s.id == id) {
            self.state = ChatState {
                msgs: s.msgs.clone(),
                ..ChatState::new()
            };
            self.current_session = Some(s.id.clone());
            self.stopping = false;
            self.last_tps = None;
            cx.notify();
        }
    }

    /// Delete a saved session.
    pub fn delete_session(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(dir) = state_dir_of(&self.cmds) {
            if let Err(e) = store::delete(&dir, id) {
                self.notice = Some(e);
            } else {
                self.sessions.retain(|s| s.id != id);
                if self.current_session.as_deref() == Some(id) {
                    self.new_chat(cx);
                }
            }
        }
        cx.notify();
    }

    /// Write the current conversation as Markdown into Downloads (falling
    /// back to the state directory).
    pub fn export_markdown(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = state_dir_of(&self.cmds) else {
            self.notice = Some("export failed: no state directory".into());
            cx.notify();
            return;
        };
        let session = Session::from_msgs(
            self.current_session.clone().unwrap_or_else(now_id),
            self.state.msgs.clone(),
        );
        let markdown = to_markdown(&session);
        let downloads = self.downloads_dir.clone().unwrap_or(dir);
        let safe: String = session
            .title
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let name = if safe.trim_matches('-').is_empty() {
            "chat".to_string()
        } else {
            safe
        };
        let path = downloads.join(format!("{name}.md"));
        match std::fs::write(&path, markdown) {
            Ok(()) => self.notice = Some(format!("Exported to {}", path.display())),
            Err(e) => self.notice = Some(format!("export failed: {e}")),
        }
        cx.notify();
    }
}

fn pill_button(
    id: &str,
    label: String,
    disabled: bool,
    theme: &super::theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.to_string())
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.card)
        .text_color(theme.fg)
        .when(disabled, |this| this.opacity(0.5))
        .when(!disabled, |this| {
            this.cursor_pointer().hover(|s| s.bg(theme.border))
        })
        .child(label)
        .on_click(move |ev, window, cx| {
            if !disabled {
                on_click(ev, window, cx);
            }
        })
}

impl gpui::Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = super::theme::Theme::new(cx);
        let messages = self.state.msgs.clone();
        let error = self.state.error.clone();
        let busy = self.state.busy;
        let draft_empty = self.input.read(cx).content().trim().is_empty();
        let model_label = self
            .selected_model
            .clone()
            .unwrap_or_else(|| "default (config)".into());
        let preset_label = self
            .selected_preset
            .and_then(|i| self.presets.get(i))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| "No preset".into());
        let sessions = self.sessions.clone();
        let current = self.current_session.clone();
        let notice = self.notice.clone();
        let tps = self.last_tps;
        if messages.len() != self.last_count {
            if messages.len() > self.last_count {
                self.scroll.scroll_to_bottom();
            }
            self.last_count = messages.len();
        }

        let sidebar = div()
            .flex()
            .flex_col()
            .gap_2()
            .w(gpui::px(180.))
            .h_full()
            .p_2()
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("chat-new")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.card)
                    .cursor_pointer()
                    .child("+ New chat")
                    .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.new_chat(cx))),
            )
            .children(sessions.into_iter().map(|session| {
                let id = session.id.clone();
                let active = current.as_deref() == Some(id.as_str());
                let title = session.title.clone();
                let del_id = id.clone();
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(
                        div()
                            .id(format!("session-{id}"))
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .overflow_hidden()
                            .bg(if active { theme.card } else { theme.bg })
                            .when(active, |this| this.border_1().border_color(theme.accent))
                            .cursor_pointer()
                            .child(title)
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.open_session(&id, cx)
                            })),
                    )
                    .child(
                        div()
                            .id(format!("session-del-{del_id}"))
                            .px_1()
                            .cursor_pointer()
                            .text_color(theme.danger)
                            .child("×")
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.delete_session(&del_id, cx)
                            })),
                    )
            }));

        let message_list = uniform_list("chat-messages", messages.len(), move |range, _w, cx| {
            let theme = super::theme::Theme::new(cx);
            range
                .map(|i| {
                    let msg = messages[i].clone();
                    let is_user = msg.role == Role::User;
                    let copy_text = msg.content.clone();
                    div()
                        .w_full()
                        .px_3()
                        .py_1()
                        .flex()
                        .when(is_user, |this| this.justify_end())
                        .child(
                            div()
                                .max_w(gpui::relative(0.85))
                                .p_2()
                                .rounded_md()
                                .bg(if is_user {
                                    theme.user_bubble
                                } else {
                                    theme.card
                                })
                                .border_1()
                                .border_color(theme.border)
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme.fg)
                                        .child(msg.content.clone()),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap_2()
                                        .child(
                                            div()
                                                .id(format!("copy-{i}"))
                                                .text_xs()
                                                .text_color(theme.accent)
                                                .cursor_pointer()
                                                .child("Copy")
                                                .on_click(move |_: &gpui::ClickEvent, _w, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            copy_text.clone(),
                                                        ),
                                                    );
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme.muted)
                                                .child(if is_user { "You" } else { "Model" }),
                                        ),
                                ),
                        )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.scroll)
        .h(gpui::px(340.))
        .w_full()
        .border_1()
        .border_color(theme.border)
        .rounded_md();

        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .flex_1()
            .p_4()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_xl().flex_1().child("Chat"))
                    .child(pill_button(
                        "chat-export",
                        "Export Markdown".into(),
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.export_markdown(cx)),
                    )),
            )
            .when(error.is_some(), |this| {
                this.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.danger)
                        .bg(theme.danger_bg)
                        .text_color(theme.danger)
                        .child(error.clone().unwrap_or_default()),
                )
            })
            .child(message_list)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(pill_button(
                        "chat-model",
                        format!("Model: {model_label}"),
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.cycle_model(cx)),
                    ))
                    .child(pill_button(
                        "chat-preset",
                        format!("Preset: {preset_label}"),
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.cycle_preset(cx)),
                    ))
                    .when(busy, |this| {
                        this.child(pill_button(
                            "chat-stop",
                            if self.stopping {
                                "Stopping…".into()
                            } else {
                                "Stop".into()
                            },
                            self.stopping,
                            &theme,
                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.cancel(cx)),
                        ))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(self.input.clone()))
                    .child(pill_button(
                        "chat-send",
                        if busy {
                            "Generating…".into()
                        } else {
                            "Send".into()
                        },
                        busy || draft_empty,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.send(cx)),
                    )),
            )
            .when(tps.is_some(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted)
                        .child(format!("{:.1} tok/s", tps.unwrap_or(0.0))),
                )
            })
            .when(notice.is_some(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted)
                        .child(notice.clone().unwrap_or_default()),
                )
            });

        div()
            .id("chat-view")
            .flex()
            .size_full()
            .text_color(theme.fg)
            .child(sidebar)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat_state::ChatMsg;

    fn test_cmds(dir: &std::path::Path) -> ChatCmds {
        ChatCmds {
            state_dir: dir.to_path_buf(),
            env_model: Some("m".into()),
        }
    }

    #[gpui::test]
    async fn send_without_server_sets_error_and_keeps_input(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.input
                .update(cx, |input, cx| input.set_content("hello", cx));
            view.send(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, cx| {
            assert!(
                view.state
                    .error
                    .as_deref()
                    .unwrap_or("")
                    .contains("server not running"),
                "{:?}",
                view.state.error
            );
            assert_eq!(view.input.read(cx).content(), "hello");
            assert!(!view.state.busy);
        });
    }

    #[gpui::test]
    async fn new_chat_clears_messages(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.state.start_turn(0, "hi".into());
            view.new_chat(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.state.msgs.is_empty());
            assert_eq!(view.current_session, None);
        });
    }

    #[gpui::test]
    async fn cycle_model_rotates_through_default_and_models(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.models = vec!["a".into(), "b".into()];
            view.cycle_model(cx);
            assert_eq!(view.selected_model.as_deref(), Some("a"));
            view.cycle_model(cx);
            assert_eq!(view.selected_model.as_deref(), Some("b"));
            view.cycle_model(cx);
            assert_eq!(view.selected_model, None);
        });
    }

    #[gpui::test]
    async fn sessions_open_delete_and_autosave(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.state.msgs.push(ChatMsg {
                role: Role::User,
                content: "hello".into(),
            });
            view.autosave(cx);
        });
        let id = view.read_with(cx, |view, _| {
            assert_eq!(view.sessions.len(), 1);
            view.current_session.clone().unwrap()
        });
        view.update(cx, |view, cx| {
            view.new_chat(cx);
            view.open_session(&id, cx);
            assert_eq!(view.state.msgs.len(), 1);
            view.delete_session(&id, cx);
            assert!(view.sessions.is_empty());
        });
        assert!(store::load_all(dir.path()).is_empty());
    }

    #[gpui::test]
    async fn export_writes_a_markdown_file(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.downloads_dir = Some(dir.path().to_path_buf());
            view.state.msgs.push(ChatMsg {
                role: Role::User,
                content: "hi".into(),
            });
            view.export_markdown(cx);
        });
        view.read_with(cx, |view, _| {
            let notice = view.notice.clone().unwrap_or_default();
            assert!(notice.starts_with("Exported to"), "{notice}");
        });
        let exported = std::fs::read_to_string(dir.path().join("hi.md")).unwrap();
        assert!(exported.contains("**You:**"));
    }
}
