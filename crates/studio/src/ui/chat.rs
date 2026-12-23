//! Chat view: streaming conversation, model picker, preset picker,
//! persistent sessions sidebar, copy/export buttons and tokens/sec.

use std::sync::Arc;

use async_channel::{Receiver, Sender};
use gpui::{
    ClipboardItem, Context, Entity, ExternalPaths, Focusable, FontWeight, HighlightStyle,
    ScrollHandle, StyledText, Subscription, Window, div, prelude::*, px,
};

use crate::attach::{self, Attachment};
use crate::chat::{ChatBridge, ChatCmds, ChatEvent};
use crate::chat_state::{ChatMsg, ChatState, Role, reduce};
use crate::engine::{self, Backend};
use crate::export::to_markdown;
use crate::markdown::{self, Block, Inline, Style};
use crate::presets::{self, Preset};
use crate::record::{self, Recording};
use crate::store::{self, Session};
use crate::ui::emitter::GpuiEmitter;
use crate::ui::models::ModelsView;
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Models,
    Presets,
}

const STARTERS: [&str; 4] = [
    "Explain how a neural network learns",
    "Write a Python function that reverses a list",
    "Draft a short, friendly follow-up email",
    "Give me three ideas for dinner tonight",
];

pub struct ChatView {
    cmds: Result<ChatCmds, String>,
    bridge: Arc<ChatBridge>,
    tx: Sender<ChatEvent>,
    rx: Receiver<ChatEvent>,
    pub state: ChatState,
    input: Entity<TextInput>,
    _submit_sub: Subscription,
    pub presets: Vec<Preset>,
    pub selected_preset: Option<usize>,
    pub sessions: Vec<Session>,
    pub current_session: Option<String>,
    pub notice: Option<String>,
    pub sending: bool,
    pub stopping: bool,
    /// Files waiting to go with the next message.
    pub pending: Vec<Attachment>,
    thinking: bool,
    recording: Option<Recording>,
    /// Starts a recording; swapped in tests, which never open the microphone.
    recorder: fn(&std::path::Path, &str) -> Result<Recording, String>,
    consumer_started: bool,
    scroll: ScrollHandle,
    /// Library and loading state for the model picker.
    pub library: Option<Entity<ModelsView>>,
    menu: Option<Menu>,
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
        | ChatEvent::Usage { turn, .. }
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
        let input = cx.new(|cx| {
            let mut input = TextInput::new_multiline("Ask anything…", cx);
            input.bare = true;
            input
        });
        cx.observe(&input, |_, _, cx| cx.notify()).detach();
        // Submit is the only event an input has.
        let submit = cx.subscribe(&input, |this, _, _: &TextInputEvent, cx| this.send(cx));
        Self {
            cmds,
            bridge: Arc::new(ChatBridge::new()),
            tx,
            rx,
            state: ChatState::new(),
            input,
            _submit_sub: submit,
            presets,
            selected_preset: None,
            sessions,
            current_session: None,
            notice: None,
            sending: false,
            stopping: false,
            pending: Vec::new(),
            thinking: false,
            recording: None,
            recorder: record::start,
            consumer_started: false,
            scroll: ScrollHandle::new(),
            library: None,
            menu: None,
            last_count: 0,
            downloads_dir: std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join("Downloads"))
                .filter(|p| p.is_dir()),
        }
    }

    pub fn attach_library(&mut self, library: Entity<ModelsView>, cx: &mut Context<Self>) {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        self.library = Some(library);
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

    /// Send the composer text as a new turn.
    pub fn send(&mut self, cx: &mut Context<Self>) {
        let mut prompt = self.input.read(cx).content().trim().to_string();
        if prompt.is_empty() && !self.pending.is_empty() {
            let voice = self.pending.iter().any(|a| a.kind == attach::Kind::Audio);
            prompt = if voice {
                "Answer what is said in the audio."
            } else {
                "Describe the attached files."
            }
            .into();
        }
        self.start(prompt, None, cx);
    }

    /// Ask the last question again. The old exchange is only replaced once
    /// the new turn has started, so a failed retry loses nothing.
    pub fn regenerate(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.state.msgs.iter().rposition(|m| m.role == Role::User) else {
            return;
        };
        let prompt = self.state.msgs[at].content.clone();
        self.start(prompt, Some(at), cx);
    }

    /// `replace_from` drops that message and what follows; `None` appends the
    /// composer's draft.
    fn start(&mut self, prompt: String, replace_from: Option<usize>, cx: &mut Context<Self>) {
        if prompt.is_empty() || self.state.busy || self.sending {
            return;
        }
        self.sending = true;
        let mut kept = self.state.clone();
        kept.msgs.truncate(replace_from.unwrap_or(kept.msgs.len()));
        let history = kept.history();
        let model = crate::ui::active_model(cx);
        let attachments = match replace_from {
            Some(at) => self.state.msgs[at].attachments.clone(),
            None => self.pending.clone(),
        };
        let thinking = self.thinking;
        let system = self
            .selected_preset
            .and_then(|i| self.presets.get(i))
            .map(|p| p.system.clone());
        let cmds = self.cmds.clone();
        let bridge = Arc::clone(&self.bridge);
        let tx = self.tx.clone();
        let prompt_task = prompt.clone();
        let sent = attachments.clone();
        let task = cx.background_spawn(async move {
            let cmds = cmds?;
            let mut target = cmds.effective_with_system(model.as_deref(), system.as_deref())?;
            target.thinking = Some(thinking);
            let parts = sent
                .iter()
                .map(Attachment::part)
                .collect::<Result<Vec<_>, _>>()?;
            bridge.spawn_turn(
                Arc::new(GpuiEmitter(tx)),
                &target,
                &prompt_task,
                &history,
                parts,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                view.sending = false;
                match result {
                    Ok(turn) => {
                        if let Some(at) = replace_from {
                            view.state.msgs.truncate(at);
                        }
                        view.state.start_turn(turn, prompt, attachments);
                        if replace_from.is_none() {
                            view.pending.clear();
                            view.input.update(cx, |input, cx| input.set_content("", cx));
                        }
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

    pub fn attach(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        for path in paths.into_iter().filter(|p| p.is_file()) {
            let attachment = Attachment::new(path);
            if !self.pending.contains(&attachment) {
                self.pending.push(attachment);
            }
        }
        cx.notify();
    }

    fn browse(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |view, cx| view.attach(paths, cx));
            }
        })
        .detach();
    }

    /// Start recording, or stop and send what was said.
    fn toggle_recording(&mut self, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.take() else {
            let started = state_dir_of(&self.cmds)
                .ok_or_else(|| "no state directory".to_string())
                .and_then(|dir| (self.recorder)(&dir.join("recordings"), &now_id()));
            match started {
                Ok(recording) => self.recording = Some(recording),
                Err(e) => self.state.error = Some(e),
            }
            cx.notify();
            return;
        };
        let task = cx.background_spawn(async move { recording.stop() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(path) => {
                        view.attach(vec![path], cx);
                        // A typed draft stays for the user to send with the clip.
                        if view.input.read(cx).content().trim().is_empty() {
                            view.send(cx);
                        }
                    }
                    Err(e) => view.state.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reload the model on another accelerator.
    fn switch_backend(&mut self, backend: Backend, cx: &mut Context<Self>) {
        let Some(library) = self.library.clone() else {
            return;
        };
        let id = crate::ui::active_model(cx)
            .map(|spec| engine::split_spec(&spec).0.to_string())
            .or_else(|| library.read(cx).rows.first().map(|row| row.id.clone()));
        let Some(id) = id else {
            self.state.error = Some("No models yet. Get one in Downloads.".into());
            cx.notify();
            return;
        };
        library.update(cx, |library, cx| {
            library.choice.insert(id.clone(), backend);
            library.load_model(id, cx);
        });
        cx.notify();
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
        let done = matches!(event, ChatEvent::Done { .. });
        let terminal = done || matches!(event, ChatEvent::Error { .. });
        self.state = reduce(self.state.clone(), &event);
        if terminal {
            self.stopping = false;
            if done {
                self.autosave(cx);
            }
        }
        cx.notify();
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

impl ChatView {
    fn history_list(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current_session.clone();
        div()
            .id("chat-sessions")
            .flex()
            .flex_col()
            .flex_none()
            .gap_1()
            .w(px(200.))
            .h_full()
            .p_3()
            .pt(px(36.))
            .overflow_y_scroll()
            .border_r_1()
            .border_color(theme.border)
            .child(widgets::button(
                "chat-new",
                Some("plus"),
                "New chat",
                Kind::Plain,
                false,
                theme,
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.new_chat(cx)),
            ))
            .children(self.sessions.iter().rev().map(|session| {
                let id = session.id.clone();
                let del_id = id.clone();
                let active = current.as_deref() == Some(id.as_str());
                let selected = widgets::mark(active, format!("on:session-{id}"));
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded_lg()
                    .when(active, |this| this.bg(theme.accent_soft))
                    .hover(|s| s.bg(theme.hover))
                    .children(selected)
                    .child(
                        div()
                            .id(format!("session-{id}"))
                            .debug_selector({
                                let id = id.clone();
                                move || format!("session-{id}")
                            })
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1p5()
                            .text_sm()
                            .truncate()
                            .cursor_pointer()
                            .child(session.title.clone())
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.open_session(&id, cx)
                            })),
                    )
                    .child(
                        div()
                            .id(format!("session-del-{del_id}"))
                            .debug_selector({
                                let id = del_id.clone();
                                move || format!("session-del-{id}")
                            })
                            .px_2()
                            .cursor_pointer()
                            .text_color(theme.muted)
                            .child("×")
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.delete_session(&del_id, cx)
                            })),
                    )
            }))
    }
}

fn styled(inline: &Inline, theme: &Theme) -> StyledText {
    let highlights: Vec<_> = inline
        .spans
        .iter()
        .map(|(range, style)| (range.clone(), highlight(*style, theme)))
        .collect();
    StyledText::new(inline.text.clone()).with_highlights(highlights)
}

fn copy_link(id: (&'static str, usize), text: String, theme: &Theme) -> impl IntoElement {
    let hover = theme.accent;
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .text_xs()
        .text_color(theme.muted)
        .cursor_pointer()
        .hover(move |s| s.text_color(hover))
        .child("Copy")
        .on_click(move |_, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        })
}

fn reply(message: usize, content: &str, theme: &Theme) -> gpui::Div {
    let blocks = markdown::parse(content);
    div()
        .flex()
        .flex_col()
        .gap_3()
        .children(blocks.into_iter().enumerate().map(|(i, block)| {
            match block {
                Block::Heading(t) => div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .child(styled(&t, theme))
                    .into_any_element(),
                Block::Paragraph(t) => div().child(styled(&t, theme)).into_any_element(),
                Block::Bullet { marker, text } => div()
                    .flex()
                    .gap_2()
                    .pl_2()
                    .child(div().flex_none().text_color(theme.muted).child(marker))
                    .child(div().flex_1().min_w_0().child(styled(&text, theme)))
                    .into_any_element(),
                Block::Code { language, code } => div()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.card)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(theme.border)
                            .text_xs()
                            .text_color(theme.muted)
                            .child(if language.is_empty() {
                                "code".to_string()
                            } else {
                                language
                            })
                            .child(copy_link(
                                ("code-copy", message * 1000 + i),
                                code.clone(),
                                theme,
                            )),
                    )
                    .child(div().p_3().font_family("Menlo").text_sm().child(code))
                    .into_any_element(),
            }
        }))
}

fn highlight(style: Style, theme: &Theme) -> HighlightStyle {
    match style {
        Style::Bold => HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        },
        Style::Code => HighlightStyle {
            color: Some(theme.accent),
            background_color: Some(theme.accent_soft),
            ..Default::default()
        },
    }
}

fn attachment_icon(kind: attach::Kind) -> &'static str {
    match kind {
        attach::Kind::Audio => "mic",
        _ => "clip",
    }
}

fn attachment_view(a: &Attachment, theme: &Theme) -> gpui::AnyElement {
    if a.kind == attach::Kind::Image && a.path.exists() {
        return gpui::img(a.path.clone())
            .max_w(px(260.))
            .max_h(px(200.))
            .rounded_lg()
            .into_any_element();
    }
    let name = a.name();
    div()
        .debug_selector(move || format!("chip-{name}"))
        .flex()
        .gap_1()
        .items_center()
        .px_2()
        .py_1()
        .rounded_lg()
        .bg(theme.accent_soft)
        .text_xs()
        .child(widgets::icon(attachment_icon(a.kind), 13., theme.accent))
        .child(a.name())
        .into_any_element()
}

fn turn(i: usize, m: ChatMsg, theme: &Theme) -> impl IntoElement {
    let row = div().flex().flex_none().w_full().gap_3();
    if m.role == Role::User {
        return row
            .flex_col()
            .items_end()
            .gap_1()
            .children(m.attachments.iter().map(|a| attachment_view(a, theme)))
            .child(
                div()
                    .max_w(gpui::relative(0.85))
                    .px_4()
                    .py_2()
                    .rounded_xl()
                    .bg(theme.hover)
                    .child(m.content),
            );
    }
    let content = m.content;
    let pending = if m.usage.is_some() {
        "Only thinking, no answer."
    } else {
        "Thinking…"
    };
    row.child(gpui::img(widgets::APP_ICON).size(px(26.)).flex_none())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap_2()
                .child(if content.is_empty() {
                    div().text_color(theme.muted).child(pending)
                } else {
                    reply(i, &content, theme)
                })
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .items_center()
                        .child(copy_link(("chat-copy", i), content, theme))
                        .children(
                            m.usage.map(|u| {
                                div().text_xs().text_color(theme.muted).child(u.summary())
                            }),
                        ),
                ),
        )
}

impl ChatView {
    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = (self.menu != Some(menu)).then_some(menu);
        if self.menu == Some(Menu::Models)
            && let Some(library) = &self.library
        {
            library.update(cx, |library, cx| library.refresh(cx));
        }
        cx.notify();
    }

    fn model_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let panel = menu_panel(theme);
        let Some(library) = self.library.clone() else {
            return panel;
        };
        let active = crate::ui::active_model(cx);
        let (rows, choice) = {
            let library = library.read(cx);
            (library.rows.clone(), library.choice.clone())
        };
        if rows.is_empty() {
            return panel.child(menu_hint("No models yet. Get one in Downloads.", theme));
        }
        panel.children(rows.into_iter().map(|row| {
            let id = row.id.clone();
            let loaded = active
                .as_deref()
                .is_some_and(|spec| engine::split_spec(spec).0 == id);
            let chosen = choice.get(&id).copied();
            let backends = widgets::segmented(theme).children(
                [
                    (None, "spark", "Auto"),
                    (Some(Backend::Gpu), "gpu", "GPU"),
                    (Some(Backend::Npu), "npu", "NPU"),
                    (Some(Backend::Cpu), "cpu", "CPU"),
                ]
                .map(|(backend, icon, label)| {
                    let (id, library) = (id.clone(), library.clone());
                    widgets::segment(
                        format!("pick-{id}-{label}"),
                        icon,
                        label,
                        chosen == backend,
                        theme,
                        cx.listener(move |_, _: &gpui::ClickEvent, _w, cx| {
                            library.update(cx, |library, _| match backend {
                                Some(b) => {
                                    library.choice.insert(id.clone(), b);
                                }
                                None => {
                                    library.choice.remove(&id);
                                }
                            });
                            cx.notify();
                        }),
                    )
                }),
            );
            let (load_id, library) = (id.clone(), library.clone());
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_lg()
                .when(loaded, |this| this.bg(theme.accent_soft))
                .children(widgets::mark(loaded, format!("on:pick-{id}")))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().truncate().child(id.clone()))
                        .child(div().text_xs().text_color(theme.muted).child(row.size)),
                )
                .child(backends)
                .child(widgets::button(
                    format!("pick-load-{id}"),
                    None,
                    if loaded { "Reload" } else { "Load" },
                    Kind::Primary,
                    false,
                    theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.menu = None;
                        library.update(cx, |library, cx| library.load_model(load_id.clone(), cx));
                        cx.notify();
                    }),
                ))
        }))
    }

    fn preset_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let choices = std::iter::once((None, "No preset".to_string())).chain(
            self.presets
                .iter()
                .enumerate()
                .map(|(i, p)| (Some(i), p.name.clone())),
        );
        menu_panel(theme).children(choices.map(|(choice, name)| {
            div()
                .id(format!("preset-{name}"))
                .debug_selector({
                    let name = name.clone();
                    move || format!("preset-{name}")
                })
                .px_2()
                .py_1()
                .rounded_lg()
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .when(self.selected_preset == choice, |this| {
                    this.bg(theme.accent_soft)
                })
                .children(widgets::mark(
                    self.selected_preset == choice,
                    format!("on:preset-{name}"),
                ))
                .child(name)
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.selected_preset = choice;
                    this.menu = None;
                    cx.notify();
                }))
        }))
    }
}

impl ChatView {
    fn pending_chips(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.pending.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .children(self.pending.iter().enumerate().map(|(i, a)| {
                    let gone = a.clone();
                    widgets::button(
                        format!("unattach-{i}"),
                        Some(attachment_icon(a.kind)),
                        format!("{}  ✕", a.name()),
                        Kind::Plain,
                        false,
                        theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.pending.retain(|a| *a != gone);
                            cx.notify();
                        }),
                    )
                })),
        )
    }

    /// The accelerator of the loaded model; a click reloads on another.
    fn backend_toggle(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let current = crate::ui::active_model(cx).and_then(|spec| engine::split_spec(&spec).1);
        widgets::segmented(theme).children(
            [
                (Backend::Gpu, "GPU"),
                (Backend::Npu, "NPU"),
                (Backend::Cpu, "CPU"),
            ]
            .map(|(backend, label)| {
                widgets::segment(
                    format!("chat-{}", backend.id()),
                    backend.id(),
                    label,
                    current == Some(backend),
                    theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        let loading = this
                            .library
                            .as_ref()
                            .is_some_and(|l| l.read(cx).loading.is_some());
                        if !loading && !this.state.busy && current != Some(backend) {
                            this.switch_backend(backend, cx);
                        }
                    }),
                )
            }),
        )
    }
}

fn menu_panel(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_1()
        .p_2()
        .rounded_xl()
        .border_1()
        .border_color(theme.field_border)
        .bg(theme.card)
        .shadow_lg()
}

fn menu_hint(text: &'static str, theme: &Theme) -> gpui::Div {
    div().p_2().text_sm().text_color(theme.muted).child(text)
}

/// Keeps the transcript and composer at a readable width.
fn column() -> gpui::Div {
    div().flex().flex_col().w_full().max_w(px(760.)).mx_auto()
}

impl gpui::Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let messages = self.state.msgs.clone();
        let busy = self.state.busy;
        let draft_empty =
            self.input.read(cx).content().trim().is_empty() && self.pending.is_empty();
        let (loading, load_error) = self.library.as_ref().map_or((None, None), |l| {
            let l = l.read(cx);
            (l.loading.clone(), l.error.clone())
        });
        let active = crate::ui::active_model(cx);
        let (model_icon, model_label) = model_label(active.as_deref(), loading.as_deref());
        let preset_label = self
            .selected_preset
            .and_then(|i| self.presets.get(i))
            .map(|p| p.name.clone())
            .unwrap_or_default();
        let slow = slow_hint(loading.is_some(), busy, &messages, active.as_deref());
        let hint = if slow {
            engine::SLOW_FIRST_RUN
        } else {
            "Enter to send · Shift+Enter for a new line · Esc to stop · Drop files to attach"
        };
        // Stay at the newest message unless the user scrolled up.
        if messages.len() > self.last_count
            || (busy
                && widgets::near_end(self.scroll.offset().y, self.scroll.max_offset().y, px(40.)))
        {
            self.scroll.scroll_to_bottom();
        }
        self.last_count = messages.len();

        let empty = messages.is_empty();
        let count = messages.len();
        let transcript = div()
            .id("chat-messages")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                column()
                    .gap_6()
                    .py_4()
                    .when(empty, |this| {
                        this.items_center()
                            .gap_3()
                            .pt(px(80.))
                            .child(gpui::img(widgets::APP_ICON).size(px(72.)))
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child("What can I help with?"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted)
                                    .child("Everything runs on this computer."),
                            )
                            .child(div().flex().flex_wrap().justify_center().gap_2().children(
                                STARTERS.map(|starter| {
                                    widgets::button(
                                        starter,
                                        Some("spark"),
                                        starter,
                                        Kind::Plain,
                                        false,
                                        &theme,
                                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                            this.input.update(cx, |input, cx| {
                                                input.set_content(starter, cx)
                                            });
                                        }),
                                    )
                                }),
                            ))
                    })
                    .children(messages.into_iter().enumerate().map(|(i, m)| {
                        let retry = can_retry(busy, i + 1 == count, &m.role);
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .gap_1()
                            .child(turn(i, m, &theme))
                            .when(retry, |this| {
                                this.child(div().pl(px(38.)).flex().child(widgets::button(
                                    "chat-regenerate",
                                    Some("refresh"),
                                    "Regenerate",
                                    Kind::Plain,
                                    self.sending,
                                    &theme,
                                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                        this.regenerate(cx)
                                    }),
                                )))
                            })
                    })),
            );

        let send = if busy {
            widgets::button(
                "chat-stop",
                Some("stop"),
                "",
                Kind::Danger,
                self.stopping,
                &theme,
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.cancel(cx)),
            )
            .into_any_element()
        } else {
            widgets::button(
                "chat-send",
                Some("send"),
                "",
                Kind::Primary,
                draft_empty || self.sending,
                &theme,
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.send(cx)),
            )
            .into_any_element()
        };
        let menu = match self.menu {
            Some(Menu::Models) => Some(self.model_menu(&theme, cx)),
            Some(Menu::Presets) => Some(self.preset_menu(&theme, cx)),
            None => None,
        };
        let composer = column()
            .flex_none()
            .gap_2()
            .children(menu)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_2xl()
                    .border_1()
                    .border_color(theme.field_border)
                    .bg(theme.field)
                    .shadow_md()
                    .children(self.pending_chips(&theme, cx))
                    .child(div().w_full().child(self.input.clone()))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(widgets::button(
                                "chat-attach",
                                Some("plus"),
                                "",
                                Kind::Plain,
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.browse(cx)),
                            ))
                            .child(widgets::button(
                                "chat-think",
                                Some("brain"),
                                "",
                                if self.thinking {
                                    Kind::Primary
                                } else {
                                    Kind::Plain
                                },
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.thinking = !this.thinking;
                                    cx.notify();
                                }),
                            ))
                            .child(widgets::button(
                                "chat-preset",
                                Some("sliders"),
                                preset_label,
                                Kind::Plain,
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.toggle_menu(Menu::Presets, cx)
                                }),
                            ))
                            .child(div().flex_1())
                            .child(widgets::button(
                                "chat-model",
                                Some(model_icon),
                                model_label,
                                Kind::Plain,
                                loading.is_some(),
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.toggle_menu(Menu::Models, cx)
                                }),
                            ))
                            .child(widgets::button(
                                "chat-mic",
                                Some(if self.recording.is_some() {
                                    "stop"
                                } else {
                                    "mic"
                                }),
                                if self.recording.is_some() {
                                    "Stop and send"
                                } else {
                                    ""
                                },
                                if self.recording.is_some() {
                                    Kind::Danger
                                } else {
                                    Kind::Plain
                                },
                                busy && self.recording.is_none(),
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.toggle_recording(cx)
                                }),
                            ))
                            .child(send),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(if slow { theme.warn } else { theme.muted })
                    .child(hint),
            );

        let body = div()
            .id("chat-body")
            .on_drop(cx.listener(|this, files: &ExternalPaths, _w, cx| {
                this.attach(files.paths().to_vec(), cx)
            }))
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_3()
            .px_6()
            .pb_3()
            .pt(px(36.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .child(self.backend_toggle(&theme, cx))
                    .child(widgets::button(
                        "chat-export",
                        Some("download"),
                        "Export",
                        Kind::Plain,
                        empty,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.export_markdown(cx)),
                    )),
            )
            .when_some(self.state.error.clone().or(load_error), |this, e| {
                this.child(
                    column()
                        .flex_none()
                        .child(widgets::error_banner(&e, &theme)),
                )
            })
            .child(transcript)
            .children(self.notice.clone().map(|n| {
                column()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(n)
            }))
            .child(composer);

        div()
            .id("chat-view")
            .flex()
            .size_full()
            .text_color(theme.fg)
            .child(self.history_list(&theme, cx))
            .child(body)
    }
}

/// Icon and text of the model picker.
fn model_label(active: Option<&str>, loading: Option<&str>) -> (&'static str, String) {
    if let Some(id) = loading {
        return ("bolt", format!("Loading {id}…"));
    }
    match active.map(engine::split_spec) {
        Some((id, Some(b))) => (b.id(), format!("{id} · {}", b.label())),
        Some((id, None)) => ("cube", id.to_string()),
        None => ("cube", "Choose a model".to_string()),
    }
}

/// Whether to warn that the first reply of an NPU model is slow.
fn slow_hint(loading: bool, busy: bool, messages: &[ChatMsg], active: Option<&str>) -> bool {
    // Waiting for the first words of a reply.
    let waiting = busy && messages.last().is_none_or(|m| m.role == Role::User);
    let answered = messages
        .iter()
        .any(|m| m.usage.as_ref().map(|u| u.model.as_str()) == active);
    engine::slow_first_run(loading, waiting, active, answered)
}

/// Only the newest reply can be asked again, once the turn is over.
fn can_retry(busy: bool, last: bool, role: &Role) -> bool {
    !busy && last && *role == Role::Assistant
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn a_failed_regenerate_keeps_the_old_answer(cx: &mut gpui::TestAppContext) {
        let view = cx.new(|cx| ChatView::with_cmds(Err("unset".into()), cx));
        let dir = tempfile::tempdir().unwrap();
        // Nothing listens on port 1, so the turn cannot start.
        std::fs::write(dir.path().join("config.toml"), "port = 1\nmodel = \"m\"\n").unwrap();
        let msgs = vec![
            ChatMsg {
                role: Role::User,
                content: "q".into(),
                attachments: Vec::new(),
                usage: None,
            },
            ChatMsg {
                role: Role::Assistant,
                content: "a".into(),
                attachments: Vec::new(),
                usage: None,
            },
        ];
        view.update(cx, |view, cx| {
            view.cmds = Ok(ChatCmds {
                state_dir: dir.path().to_path_buf(),
                env_model: None,
            });
            view.state.msgs = msgs.clone();
            view.regenerate(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.state.msgs, msgs);
            assert!(view.state.error.is_some());
        });
    }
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
        // Port 1: the developer's own server may hold the default port.
        std::fs::write(dir.path().join("config.toml"), "port = 1\n").unwrap();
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
    async fn a_failed_send_keeps_the_attached_files(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "hi").unwrap();
        std::fs::write(dir.path().join("config.toml"), "port = 1\nmodel = \"m\"\n").unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.attach(vec![file.clone(), file.clone()], cx);
            view.send(cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.pending.len(), 1);
            assert!(view.state.error.is_some());
        });
    }

    #[gpui::test]
    async fn new_chat_clears_messages(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ChatView::with_cmds(Ok(test_cmds(dir.path())), cx));
        view.update(cx, |view, cx| {
            view.state.start_turn(0, "hi".into(), Vec::new());
            view.new_chat(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.state.msgs.is_empty());
            assert_eq!(view.current_session, None);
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
                attachments: Vec::new(),
                usage: None,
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
                attachments: Vec::new(),
                usage: None,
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

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[gpui::test]
    fn the_model_menu_marks_the_loaded_model_and_its_backend(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        with_library(&sandbox, &view, cx);
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,gpu".into()), &sandbox.state(), cx)
        });
        click(cx, "chat-model");
        settle(cx, |cx| shown(cx, "on:pick-alpha"));
        assert!(!shown(cx, "on:pick-beta"));
        assert!(shown(cx, "on:pick-alpha-Auto") && !shown(cx, "on:pick-alpha-GPU"));
        assert!(shown(cx, "on:chat-gpu") && !shown(cx, "on:chat-npu"));

        click(cx, "chat-preset");
        view.update(cx, |v, cx| {
            v.selected_preset = Some(0);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!shown(cx, "on:preset-No preset"));
    }

    #[gpui::test]
    fn text_and_file_chips_are_styled_by_kind(cx: &mut TestAppContext) {
        let theme = cx.update(|cx| Theme::new(cx));
        assert_eq!(
            highlight(Style::Bold, &theme).font_weight,
            Some(FontWeight::BOLD)
        );
        let code = highlight(Style::Code, &theme);
        assert_eq!(
            (code.color, code.background_color),
            (Some(theme.accent), Some(theme.accent_soft))
        );
        assert_eq!(attachment_icon(attach::Kind::Audio), "mic");
        assert_eq!(attachment_icon(attach::Kind::Text), "clip");
    }

    #[test]
    fn the_picker_and_the_hints_follow_the_conversation() {
        assert_eq!(model_label(Some("a,gpu"), None), ("gpu", "a · GPU".into()));
        assert_eq!(model_label(Some("a"), None), ("cube", "a".into()));
        assert_eq!(model_label(None, None), ("cube", "Choose a model".into()));
        assert_eq!(
            model_label(Some("a"), Some("b")),
            ("bolt", "Loading b…".into())
        );

        let npu = Some("a,npu");
        let question = [msg(Role::User, "q")];
        let mut reply = msg(Role::Assistant, "r");
        reply.usage = Some(crate::stats::Record {
            model: "a,npu".into(),
            ..crate::stats::Record::default()
        });
        assert!(slow_hint(false, true, &question, npu));
        assert!(
            !slow_hint(false, false, &question, npu),
            "nothing is running"
        );
        assert!(!slow_hint(false, true, &[msg(Role::Assistant, "r")], npu));
        assert!(!slow_hint(false, true, &[reply, msg(Role::User, "q")], npu));

        assert!(can_retry(false, true, &Role::Assistant));
        assert!(!can_retry(true, true, &Role::Assistant));
        assert!(!can_retry(false, false, &Role::Assistant));
        assert!(!can_retry(false, true, &Role::User));
    }

    #[gpui::test]
    fn choices_are_marked_and_unusable_buttons_are_off(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        assert!(shown(cx, "off:chat-send"), "nothing typed");

        view.update(cx, |v, cx| {
            v.state.busy = true;
            v.start("again".into(), None, cx);
            assert!(!v.sending, "a reply is still being written");
            v.state.busy = false;
        });

        let file = sandbox.dir.path().join("here.png");
        std::fs::write(&file, include_bytes!("../../icons/128x128@2x.png")).unwrap();
        let mut question = msg(Role::User, "q");
        question.attachments = ["here.png", "gone.png", "here.txt"]
            .map(|name| Attachment::new(sandbox.dir.path().join(name)))
            .into();
        set_msgs(&view, vec![question], cx);
        assert!(!shown(cx, "chip-here.png"), "shown as a picture");
        assert!(shown(cx, "chip-gone.png") && shown(cx, "chip-here.txt"));

        view.update(cx, |v, cx| {
            v.sessions = ["one", "two"]
                .map(|id| Session::from_msgs(id, Vec::new()))
                .into();
            v.current_session = Some("two".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "on:session-two") && !shown(cx, "on:session-one"));

        click(cx, "chat-preset");
        assert!(shown(cx, "on:preset-No preset"));
        click(cx, "chat-preset");
    }

    use crate::ui::testing::*;
    use gpui::{TestAppContext, VisualTestContext};

    type View = Entity<ChatView>;

    /// Stands in for `ffmpeg`: a "clip" appears, and stopping succeeds unless
    /// `mic-fail` exists.
    fn fake_mic(dir: &std::path::Path, name: &str) -> Result<Recording, String> {
        let state = dir.parent().unwrap();
        record::capture(state.join("fake-mic").to_str().unwrap(), &[], dir, name)
    }

    fn open<'a>(
        sandbox: &Sandbox,
        cx: &'a mut TestAppContext,
    ) -> (View, &'a mut VisualTestContext) {
        let script = sandbox.state().join("fake-mic");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nfor last; do :; done\nhead -c 100 /dev/zero > \"$last\"\n\
                 cat > /dev/null\ntest ! -f \"{}/mic-fail\"\n",
                sandbox.state().display()
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        cx.update(|cx| cx.bind_keys(crate::ui::key_bindings()));
        let cmds = sandbox.env.chat_cmds();
        let downloads = sandbox.dir.path().to_path_buf();
        let (view, cx) = cx.add_window_view(|_, cx| {
            let mut view = ChatView::with_cmds(cmds, cx);
            view.downloads_dir = Some(downloads);
            view.recorder = fake_mic;
            view.start_consumer(cx);
            view.start_consumer(cx);
            view
        });
        roomy(cx);
        (view, cx)
    }

    fn with_library(
        sandbox: &Sandbox,
        view: &View,
        cx: &mut VisualTestContext,
    ) -> Entity<ModelsView> {
        let cmds = sandbox.env.model_cmds();
        let library = cx.new(|cx| ModelsView::from_cmds(cmds, cx));
        view.update(cx, |v, cx| v.attach_library(library.clone(), cx));
        cx.run_until_parked();
        library
    }

    fn answered(view: &View, cx: &mut VisualTestContext) {
        settle(cx, |cx| {
            view.read_with(cx, |v, _| !v.sending && !v.state.busy)
        });
    }

    fn type_in(view: &View, text: &str, cx: &mut VisualTestContext) {
        view.update(cx, |v, cx| {
            v.input.update(cx, |i, cx| i.set_content(text, cx));
        });
        cx.run_until_parked();
    }

    fn msg(role: Role, content: &str) -> ChatMsg {
        ChatMsg {
            role,
            content: content.into(),
            attachments: Vec::new(),
            usage: None,
        }
    }

    fn set_msgs(view: &View, msgs: Vec<ChatMsg>, cx: &mut VisualTestContext) {
        view.update(cx, |v, cx| {
            v.state.msgs = msgs;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn clipboard(cx: &mut VisualTestContext) -> String {
        cx.read_from_clipboard().and_then(|c| c.text()).unwrap()
    }

    fn draft(view: &View, cx: &mut VisualTestContext) -> String {
        view.read_with(cx, |v, cx| v.input.read(cx).content().to_string())
    }

    #[gpui::test]
    fn send_copy_regenerate_and_keep_the_session(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        // Nothing to send or export yet.
        click(cx, "chat-send");
        click(cx, "chat-export");
        view.update(cx, |v, cx| {
            v.send(cx);
            v.regenerate(cx);
            v.cancel(cx);
        });
        assert!(view.read_with(cx, |v, _| v.state.msgs.is_empty() && !v.sending));

        click(cx, STARTERS[1]);
        assert_eq!(draft(&view, cx), STARTERS[1]);
        click(cx, "chat-send");
        answered(&view, cx);
        assert_eq!(draft(&view, cx), "");
        let reply = view.read_with(cx, |v, _| v.state.msgs[1].clone());
        assert_eq!(reply.content, "Hello **there**");
        assert_eq!(reply.usage.map(|u| u.completion_tokens), Some(2));

        click(cx, "chat-copy-1");
        assert_eq!(clipboard(cx), "Hello **there**");

        click(cx, "chat-regenerate");
        answered(&view, cx);
        assert_eq!(view.read_with(cx, |v, _| v.state.msgs.len()), 2);

        // Each finished chat is its own session, oldest first.
        click(cx, "chat-new");
        type_in(&view, "second", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        let ids: Vec<String> =
            view.read_with(cx, |v, _| v.sessions.iter().map(|s| s.id.clone()).collect());
        assert!(ids.len() == 2 && ids[0] < ids[1], "{ids:?}");
        view.update(cx, |v, cx| {
            v.delete_session(&ids[1], cx);
            v.open_session(&ids[0], cx);
        });
        cx.run_until_parked();

        // The finished chat was saved and can be reopened and deleted.
        let id = view
            .read_with(cx, |v, _| v.current_session.clone())
            .unwrap();
        click(cx, "chat-new");
        assert!(view.read_with(cx, |v, _| v.state.msgs.is_empty()));
        click(cx, format!("session-{id}"));
        assert_eq!(view.read_with(cx, |v, _| v.state.msgs.len()), 2);
        view.update(cx, |v, cx| {
            v.open_session("no-such", cx);
            v.delete_session("no-such", cx);
        });
        assert_eq!(view.read_with(cx, |v, _| v.state.msgs.len()), 2);
        click(cx, format!("session-del-{id}"));
        assert!(view.read_with(cx, |v, _| v.sessions.is_empty() && v.state.msgs.is_empty()));
        assert!(!shown(cx, format!("session-{id}")));
    }

    #[gpui::test]
    fn enter_sends_and_a_running_reply_can_be_stopped(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(|request| {
            if compact(request).contains("\"stream\":true") {
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            (
                200,
                "data: {\"choices\":[{\"delta\":{\"content\":\"late\"}}]}\n\ndata: [DONE]\n\n"
                    .into(),
            )
        });
        let (view, cx) = open(&sandbox, cx);
        view.update_in(cx, |v, window, cx| v.focus_input(window, cx));
        cx.run_until_parked();
        cx.simulate_input("hi");
        cx.simulate_keystrokes("enter");
        settle(cx, |cx| view.read_with(cx, |v, _| v.state.busy));
        assert!(shown(cx, "chat-stop"));
        // The mic waits for the reply to end.
        click(cx, "chat-mic");
        assert!(view.read_with(cx, |v, _| v.recording.is_none()));
        click(cx, "chat-stop");
        view.update(cx, |v, cx| v.cancel(cx));
        answered(&view, cx);
        assert!(view.read_with(cx, |v, _| !v.stopping && v.state.error.is_none()));
        // Stopped before the first word: only the question stays.
        assert_eq!(view.read_with(cx, |v, _| v.state.msgs.len()), 1);

        // A turn the bridge no longer knows leaves Stop usable.
        view.update(cx, |v, cx| {
            v.state.turn = Some(99);
            v.state.busy = true;
            v.cancel(cx);
            assert!(!v.stopping);
            // Events of another turn are ignored.
            v.on_event(ChatEvent::Done { turn: 1 }, cx);
            assert!(v.state.busy);
            v.on_event(
                ChatEvent::Error {
                    turn: 99,
                    message: "broke".into(),
                },
                cx,
            );
            assert!(!v.state.busy && v.state.error.is_some());
        });
    }

    #[gpui::test]
    fn attach_from_the_picker_and_by_dropping(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let file = |name: &str| {
            let path = sandbox.dir.path().join(name);
            std::fs::write(&path, include_bytes!("../../icons/128x128@2x.png")).unwrap();
            path
        };
        let (image, clip, note) = (file("a.png"), file("b.wav"), file("c.txt"));

        click(cx, "chat-attach");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.pending.is_empty()));
        click(cx, "chat-attach");
        let picked = vec![image.clone(), sandbox.dir.path().to_path_buf()];
        cx.simulate_path_prompt_response(move |_| Some(picked));
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.pending.len()), 1, "not folders");

        let position = gpui::point(px(800.), px(300.));
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position,
            paths: ExternalPaths(vec![clip.clone(), note.clone()].into()),
        });
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.pending.len()), 3);

        click(cx, "unattach-2");
        assert_eq!(view.read_with(cx, |v, _| v.pending.len()), 2);

        // Sent without words: the clip decides the question, and both the
        // picture and the clip stay visible in the transcript.
        click(cx, "chat-send");
        answered(&view, cx);
        let sent = view.read_with(cx, |v, _| v.state.msgs[0].clone());
        assert_eq!(sent.content, "Answer what is said in the audio.");
        assert_eq!(sent.attachments.len(), 2);

        view.update(cx, |v, cx| {
            v.attach(vec![image.clone()], cx);
            v.send(cx);
        });
        answered(&view, cx);
        assert_eq!(
            view.read_with(cx, |v, _| v.state.msgs[2].content.clone()),
            "Describe the attached files."
        );
    }

    #[gpui::test]
    fn replies_render_markdown_and_their_code_copies(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let markdown = "# Title\n\n- **bold** and `code`\n\ntext\n\n```rust\nfn a() {}\n```\n\n```\nplain\n```";
        set_msgs(
            &view,
            vec![msg(Role::User, "q"), msg(Role::Assistant, markdown)],
            cx,
        );
        let blocks = markdown::parse(markdown);
        let code: Vec<usize> = blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| matches!(b, Block::Code { .. }))
            .map(|(i, _)| i)
            .collect();
        click(cx, format!("code-copy-{}", 1000 + code[0]));
        assert_eq!(clipboard(cx), "fn a() {}");
        click(cx, format!("code-copy-{}", 1000 + code[1]));
        assert_eq!(clipboard(cx), "plain");

        // An empty reply says whether it is still coming.
        let mut silent = msg(Role::Assistant, "");
        set_msgs(&view, vec![silent.clone()], cx);
        silent.usage = Some(Default::default());
        set_msgs(&view, vec![silent], cx);
        assert!(shown(cx, "chat-copy-0"));
    }

    #[gpui::test]
    fn export_writes_markdown_or_says_why_not(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let notice =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.notice.clone().unwrap());
        set_msgs(&view, vec![msg(Role::User, "Hello, world!")], cx);
        click(cx, "chat-export");
        let path = notice(cx).strip_prefix("Exported to ").unwrap().to_string();
        assert!(path.ends_with("Hello--world-.md"), "{path}");
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .contains("Hello, world!")
        );

        set_msgs(&view, vec![msg(Role::User, "???")], cx);
        click(cx, "chat-export");
        assert!(notice(cx).ends_with("chat.md"));

        // Without a Downloads folder the state directory takes it.
        view.update(cx, |v, cx| {
            v.downloads_dir = None;
            v.export_markdown(cx);
        });
        assert!(sandbox.state().join("chat.md").is_file());
        view.update(cx, |v, cx| {
            v.downloads_dir = Some(sandbox.dir.path().join("missing"));
            v.export_markdown(cx);
        });
        assert!(notice(cx).starts_with("export failed"));
    }

    #[gpui::test]
    fn storage_failures_are_reported(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        // A file where the sessions folder belongs: nothing can be saved.
        std::fs::write(sandbox.state().join("sessions"), "").unwrap();
        type_in(&view, "hi", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        assert!(view.read_with(cx, |v, _| v.notice.is_some() && v.current_session.is_none()));

        std::fs::remove_file(sandbox.state().join("sessions")).unwrap();
        std::fs::create_dir_all(sandbox.state().join("sessions/x.json")).unwrap();
        view.update(cx, |v, cx| {
            v.notice = None;
            v.delete_session("x", cx);
            assert!(v.notice.is_some());

            v.cmds = Err("no state".into());
            v.notice = None;
            v.delete_session("x", cx);
            v.autosave(cx);
            assert_eq!(v.notice, None);
            v.export_markdown(cx);
            assert_eq!(
                v.notice.as_deref(),
                Some("export failed: no state directory")
            );
            v.toggle_recording(cx);
            assert_eq!(v.state.error.as_deref(), Some("no state directory"));
        });
    }

    #[gpui::test]
    fn presets_and_thinking_travel_with_the_request(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-preset");
        click(cx, "preset-Translator");
        assert_eq!(view.read_with(cx, |v, _| v.selected_preset), Some(2));
        assert!(!shown(cx, "preset-Translator"), "picking closes the menu");
        click(cx, "chat-preset");
        click(cx, "chat-preset");
        assert!(!shown(cx, "preset-No preset"));
        click(cx, "chat-think");
        assert!(view.read_with(cx, |v, _| v.thinking));
        type_in(&view, "hi", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        let request = compact(&sandbox.requests().pop().unwrap());
        assert!(
            request.contains(r#""reasoning_effort":"high""#),
            "{request}"
        );
        assert!(request.contains(r#""role":"system""#), "{request}");
        click(cx, "chat-think");
        click(cx, "chat-preset");
        click(cx, "preset-No preset");
        assert!(view.read_with(cx, |v, _| !v.thinking && v.selected_preset.is_none()));
    }

    #[gpui::test]
    fn the_model_menu_picks_and_loads(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        // Without a library the menu is an empty panel.
        click(cx, "chat-model");
        assert!(!shown(cx, "pick-load-alpha"));
        click(cx, "chat-model");

        // Nor is there anything to switch.
        click(cx, "chat-gpu");
        assert!(view.read_with(cx, |v, _| v.state.error.is_none()));

        sandbox.models(&[]);
        let library = with_library(&sandbox, &view, cx);
        click(cx, "chat-model");
        assert!(!shown(cx, "pick-load-alpha"), "only the hint");
        click(cx, "chat-model");
        // Picking an accelerator with no model at all explains itself.
        click(cx, "chat-gpu");
        assert!(view.read_with(cx, |v, _| {
            v.state.error.as_ref().unwrap().contains("Downloads")
        }));

        // With a library and nothing loaded, the first model is the one.
        sandbox.models(&["alpha"]);
        click(cx, "chat-model");
        click(cx, "chat-npu");
        settle(cx, |cx| library.read_with(cx, |l, _| l.loading.is_none()));
        assert_eq!(
            cx.update(|_, cx| crate::ui::active_model(cx)),
            Some("alpha,npu".into())
        );
        cx.update(|_, cx| crate::ui::set_active_model(None, &sandbox.state(), cx));
        for (label, backend) in [
            ("GPU", Some(Backend::Gpu)),
            ("NPU", Some(Backend::Npu)),
            ("Auto", None),
            ("CPU", Some(Backend::Cpu)),
        ] {
            click(cx, format!("pick-alpha-{label}"));
            assert!(library.read_with(cx, |l, _| l.choice.get("alpha").copied() == backend));
        }
        click(cx, "pick-load-alpha");
        settle(cx, |cx| library.read_with(cx, |l, _| l.loading.is_none()));
        let active = |cx: &mut VisualTestContext| cx.update(|_, cx| crate::ui::active_model(cx));
        assert_eq!(active(cx), Some("alpha,cpu".into()));

        // The loaded row offers a reload.
        click(cx, "chat-model");
        assert!(shown(cx, "pick-load-alpha"));
        click(cx, "chat-model");

        // The header switch reloads on another accelerator, not the same one.
        click(cx, "chat-cpu");
        assert!(library.read_with(cx, |l, _| l.loading.is_none()));
        click(cx, "chat-npu");
        settle(cx, |cx| library.read_with(cx, |l, _| l.loading.is_none()));
        assert_eq!(active(cx), Some("alpha,npu".into()));
        // While a load or a reply runs, the switch waits.
        library.update(cx, |l, cx| {
            l.loading = Some("alpha".into());
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "chat-gpu");
        library.update(cx, |l, cx| {
            l.loading = None;
            cx.notify();
        });
        view.update(cx, |v, cx| {
            v.state.busy = true;
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "chat-gpu");
        assert_eq!(active(cx), Some("alpha,npu".into()));

        // A model loaded without a named accelerator shows its id alone.
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn voice_records_then_sends_the_clip(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let toggle = |cx: &mut VisualTestContext| click(cx, "chat-mic");
        let idle = |cx: &mut VisualTestContext| {
            settle(cx, |cx| {
                view.read_with(cx, |v, _| {
                    v.recording.is_none() && !v.sending && !v.state.busy
                })
            });
        };
        toggle(cx);
        assert!(view.read_with(cx, |v, _| v.recording.is_some()));
        std::thread::sleep(std::time::Duration::from_millis(100));
        toggle(cx);
        idle(cx);
        let sent = view.read_with(cx, |v, _| v.state.msgs[0].clone());
        assert_eq!(sent.attachments.len(), 1);
        assert_eq!(sent.content, "Answer what is said in the audio.");

        // A typed draft is left for the user to send with the clip.
        type_in(&view, "and this", cx);
        toggle(cx);
        std::thread::sleep(std::time::Duration::from_millis(100));
        toggle(cx);
        idle(cx);
        assert_eq!(draft(&view, cx), "and this");
        assert_eq!(view.read_with(cx, |v, _| v.pending.len()), 1);

        std::fs::write(sandbox.state().join("mic-fail"), "").unwrap();
        toggle(cx);
        toggle(cx);
        idle(cx);
        assert!(view.read_with(cx, |v, _| {
            v.state
                .error
                .as_ref()
                .unwrap()
                .starts_with("recording failed")
        }));

        std::fs::remove_file(sandbox.state().join("fake-mic")).unwrap();
        toggle(cx);
        assert!(view.read_with(cx, |v, _| v.recording.is_none() && v.state.error.is_some()));
    }

    #[gpui::test]
    fn a_first_npu_reply_warns_that_it_is_slow(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,npu".into()), &sandbox.state(), cx)
        });
        view.update(cx, |v, cx| {
            v.state.msgs = vec![msg(Role::User, "q")];
            v.state.busy = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "chat-stop"));
    }

    #[gpui::test]
    fn a_long_reply_keeps_the_newest_text_in_view(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        cx.simulate_resize(gpui::size(px(1200.), px(500.)));
        let long = vec![msg(Role::Assistant, &"line\n\n".repeat(80))];
        set_msgs(&view, long.clone(), cx);
        view.update(cx, |v, cx| {
            v.state.busy = true;
            cx.notify();
        });
        cx.run_until_parked();
        let bottom = view.read_with(cx, |v, _| (v.scroll.offset().y, v.scroll.max_offset().y));
        assert!(bottom.1 > px(0.), "the transcript scrolls");
        assert_eq!(bottom.0, -bottom.1);
        // Scrolled up by hand, it stays where it was put.
        view.update(cx, |v, cx| {
            v.scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.scroll.offset().y), px(0.));
    }

    #[gpui::test]
    fn the_consumer_ends_with_the_view(cx: &mut TestAppContext) {
        let view = cx.new(|cx| ChatView::with_cmds(Err("unset".into()), cx));
        let tx = view.update(cx, |v, cx| {
            v.start_consumer(cx);
            v.tx.clone()
        });
        cx.run_until_parked();
        drop(view);
        tx.send_blocking(ChatEvent::Done { turn: 0 }).unwrap();
        cx.run_until_parked();
    }
}
