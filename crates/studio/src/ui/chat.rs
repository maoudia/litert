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
use crate::mcp;
use crate::modelconfig;
use crate::presets::{self, Preset};
use crate::preview;
use crate::projects::{self as project_files, Project, Projects};
use crate::record::{self, Recording};
use crate::skills::Skill;
use crate::speak;
use crate::store::{self, Session};
use crate::tools::Enabled;
use crate::ui::emitter::GpuiEmitter;
use crate::ui::models::ModelsView;
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

mod bar;
mod files;
mod grid;
mod panel;
mod projects;
mod rail;
mod servers;
mod terminal;
pub(super) use bar::{LeaveBar, ToggleBar};
#[cfg(target_os = "macos")]
pub(super) const BAR_KEY: &str = "cmd-i";
#[cfg(not(target_os = "macos"))]
pub(super) const BAR_KEY: &str = "ctrl-shift-i";
mod tooling;
mod voice;
use panel::PanelTab;
pub use servers::McpView;

/// Where the next request comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Turn {
    /// The composer's text and files.
    Draft,
    /// Words the app sends for the user.
    Typed,
    /// Ask message `.0` again, dropping what followed.
    Again(usize),
    /// Tools have answered; nothing new is said.
    Resume,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    Models,
    Presets,
    Tools,
    Skills,
    Mcp,
    Projects,
    /// What the + button offers.
    Add,
    /// How much the model thinks.
    Think,
}

/// A reply being read aloud.
struct Speech {
    at: usize,
    voice: speak::Voice,
    _watch: gpui::Task<()>,
}

/// How much the model thinks before it answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Thinking {
    #[default]
    Off,
    /// Up to the budget saved for the model, which the server applies.
    Budget,
    Full,
}

impl Thinking {
    /// What the request says; nothing leaves it to the server's settings.
    fn request(self) -> Option<bool> {
        match self {
            Thinking::Off => Some(false),
            Thinking::Budget => None,
            Thinking::Full => Some(true),
        }
    }
}

/// What an empty chat offers to ask, one of each row: learn, code, write,
/// decide. Nothing that needs news or the weather, the model is offline.
const STARTERS: [[&str; 6]; 4] = [
    [
        "Explain how a neural network learns",
        "Explain quantum computing like I'm five",
        "Why is the sky blue but sunsets red?",
        "Quiz me on world capitals",
        "Teach me ten useful phrases in Japanese",
        "How does public-key encryption work?",
    ],
    [
        "Write a Python function that reverses a list",
        "Build a snake game in HTML and JavaScript",
        "Draw a login flow as a Mermaid diagram",
        "Explain this regex: ^\\d{4}-\\d{2}-\\d{2}$",
        "Write a shell script that backs up a folder",
        "Give me a mock coding interview question",
    ],
    [
        "Draft a short, friendly follow-up email",
        "Write a haiku about debugging at 3 a.m.",
        "Tell me a story where the villain is right",
        "Help me politely decline a meeting",
        "Turn my rough notes into a clear summary",
        "Write a toast for a friend's birthday",
    ],
    [
        "Give me three ideas for dinner tonight",
        "Plan a three-day trip to Kyoto",
        "Make me a 20-minute workout with no equipment",
        "Recommend five books that change how you think",
        "Help me choose between two job offers",
        "Play twenty questions with me",
    ],
];

/// The four shown for `seed`: each row is turned by its own digit of it.
fn starters(seed: u64) -> [&'static str; 4] {
    [0, 1, 2, 3].map(|row| STARTERS[row][(seed / 6u64.pow(row as u32) % 6) as usize])
}

fn now_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_micros() as u64)
}

pub struct ChatView {
    /// Which starters the empty chat shows; a new chat draws again.
    seed: u64,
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
    /// Events of the turn being started, kept until its id is known.
    early: Vec<ChatEvent>,
    pub stopping: bool,
    /// Files waiting to go with the next message.
    pub pending: Vec<Attachment>,
    thinking: Thinking,
    /// The switches of the Search, Tools and Skills buttons.
    enabled: Enabled,
    home: Option<std::path::PathBuf>,
    skills: Vec<Skill>,
    servers: Vec<mcp::Server>,
    /// Those of other apps, not added here.
    importable: Vec<mcp::Server>,
    hub: mcp::Hub,
    connecting: std::collections::HashSet<String>,
    mcp_errors: std::collections::HashMap<String, String>,
    /// Rounds of tool calls the current question has taken.
    rounds: usize,
    /// What "Always allow" was chosen for, until the app restarts.
    allowed: std::collections::HashSet<(String, String)>,
    /// Where `litert-lm` keeps its per-model settings.
    pub cli_base: Option<std::path::PathBuf>,
    recording: Option<Recording>,
    /// Starts a recording; swapped in tests, which never open the microphone.
    recorder: fn(&std::path::Path, &str) -> Result<Recording, String>,
    consumer_started: bool,
    scroll: ScrollHandle,
    /// Library and loading state for the model picker.
    pub library: Option<Entity<ModelsView>>,
    menu: Option<Menu>,
    projects: Projects,
    /// Folders other tools know, read when the picker opens.
    found_projects: Vec<Project>,
    project_search: Entity<TextInput>,
    panel: panel::Panel,
    /// The terminal in front in the Terminal tab.
    session: Option<Arc<crate::term::Term>>,
    opening_shell: bool,
    terminal_error: Option<String>,
    terminals: terminal::Terminals,
    /// Who writes down a voice clip; `None` sends the clip to the chat.
    voice_model: Option<String>,
    /// The model settings, shared with the Server page.
    pub params: Option<Entity<crate::ui::params::ParamsView>>,
    /// The reply whose token count is open.
    usage_open: Option<usize>,
    /// What the running helper is doing.
    helper: crate::agent::Watch,
    /// Replies whose reasoning is unfolded.
    thought_open: std::collections::HashSet<usize>,
    /// The question whose rail mark is under the pointer.
    rail_hover: Option<usize>,
    /// Take the keyboard at the next draw.
    focus_next: bool,
    speech: Option<Speech>,
    /// What reads a reply aloud.
    voice_program: (&'static str, &'static [&'static str]),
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
        | ChatEvent::Thought { turn, .. }
        | ChatEvent::Calls { turn, .. }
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
        cx.observe(&input, |_, input, cx| {
            // Tab is the list's while a `/` is being typed, else the window's.
            let slash = input.read(cx).content().starts_with('/');
            input.update(cx, |input, _| input.suggests = slash);
            cx.notify();
        })
        .detach();
        let project_search = cx.new(|cx| TextInput::new("Search projects…", cx));
        cx.observe(&project_search, |_, _, cx| cx.notify()).detach();
        let submit = cx.subscribe(&input, |this, _, event, cx| match event {
            TextInputEvent::Submit => this.send(cx),
            TextInputEvent::Complete => this.complete_slash(cx),
            TextInputEvent::Older | TextInputEvent::Newer => {}
        });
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
            early: Vec::new(),
            stopping: false,
            pending: Vec::new(),
            thinking: Thinking::Off,
            enabled: state_dir.as_deref().map(Enabled::load).unwrap_or_default(),
            home: None,
            skills: Vec::new(),
            servers: Vec::new(),
            importable: Vec::new(),
            hub: mcp::Hub::default(),
            connecting: Default::default(),
            mcp_errors: Default::default(),
            rounds: 0,
            allowed: Default::default(),
            seed: now_seed(),
            cli_base: None,
            recording: None,
            recorder: record::start,
            consumer_started: false,
            scroll: ScrollHandle::new(),
            library: None,
            menu: None,
            projects: state_dir.as_deref().map(Projects::load).unwrap_or_default(),
            found_projects: Vec::new(),
            project_search,
            panel: Default::default(),
            session: None,
            opening_shell: false,
            terminal_error: None,
            terminals: terminal::Terminals::new(cx),
            voice_model: state_dir.as_deref().and_then(voice::load),
            params: None,
            usage_open: None,
            helper: Default::default(),
            thought_open: Default::default(),
            rail_hover: None,
            focus_next: false,
            speech: None,
            voice_program: state_dir
                .as_deref()
                .and_then(speak::custom)
                .unwrap_or_else(|| speak::program(std::env::consts::OS)),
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
        self.start(prompt, Turn::Draft, cx);
    }

    /// Ask the last question again. The old exchange is only replaced once
    /// the new turn has started, so a failed retry loses nothing.
    pub fn regenerate(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.state.msgs.iter().rposition(|m| m.role == Role::User) else {
            return;
        };
        let prompt = self.state.msgs[at].content.clone();
        self.start(prompt, Turn::Again(at), cx);
    }

    fn start(&mut self, prompt: String, from: Turn, cx: &mut Context<Self>) {
        let empty = prompt.is_empty() && from != Turn::Resume;
        if empty || self.state.busy || self.sending || self.running() || self.loading_model(cx) {
            return;
        }
        let replace_from = match from {
            Turn::Again(at) => Some(at),
            _ => None,
        };
        let draft = from == Turn::Draft;
        if from != Turn::Resume {
            self.rounds = 0;
        }
        self.sending = true;
        let mut kept = self.state.clone();
        kept.msgs.truncate(replace_from.unwrap_or(kept.msgs.len()));
        let history = kept.history();
        let model = crate::ui::active_model(cx);
        let rows = self
            .library
            .as_ref()
            .map_or_else(Vec::new, |l| l.read(cx).rows.clone());
        let attachments = match replace_from {
            Some(at) => self.state.msgs[at].attachments.clone(),
            None if draft => self.pending.clone(),
            None => Vec::new(),
        };
        let thinking = self.thinking.request();
        let preset = self.selected_preset.and_then(|i| self.presets.get(i));
        let (preset, system) = preset.map(|p| (p.name.clone(), p.system.clone())).unzip();
        let offered = self.offered(cx);
        let how = crate::tools::how_to(&offered, self.remote_host());
        let terminal = self.terminal_context();
        let project = self.projects.active().map(|p| p.folder.clone());
        // The catalog only helps a model that can then read a skill.
        let catalog = (!offered.is_empty())
            .then(|| self.skill_catalog())
            .flatten();
        let called = self
            .called_skill(&prompt, &kept.msgs)
            .map(|skill| (skill, self.skills.clone()));
        let cli_base = self.cli_base.clone();
        let cmds = self.cmds.clone();
        let bridge = Arc::clone(&self.bridge);
        let tx = self.tx.clone();
        let prompt_task = prompt.clone();
        let sent = attachments.clone();
        let task = cx.background_spawn(async move {
            let cmds = cmds?;
            let mut target = cmds.effective_with_system(model.as_deref(), system.as_deref())?;
            target.thinking = thinking;
            target.model = engine::fit(target.model, &rows);
            if let Some(base) = &cli_base {
                let id = engine::split_spec(&target.model).0;
                target.sampling = modelconfig::sampling(&modelconfig::load(base, id)?);
            }
            target.tools = offered;
            if let Some(folder) = &project {
                let about = project_files::prompt(folder);
                target.system = Some(match target.system {
                    Some(system) => format!("{system}\n\n{about}"),
                    None => about,
                });
            }
            if let Some(how) = how {
                target.system = Some(match target.system {
                    Some(system) => format!("{system}\n\n{how}"),
                    None => how,
                });
            }
            if let Some(terminal) = terminal {
                let system = target.system.into_iter().chain([terminal]);
                target.system = Some(system.collect::<Vec<_>>().join("\n\n"));
            }
            if let Some(catalog) = catalog {
                target.system = Some(match target.system {
                    Some(system) => format!("{system}\n\n{catalog}"),
                    None => catalog,
                });
            }
            if let Some((skill, all)) = called {
                let how = crate::skills::instructions(&all, &skill)
                    .map_err(|e| format!("cannot read /{}: {e}", skill.name))?;
                let system = target.system.into_iter().chain([how]);
                target.system = Some(system.collect::<Vec<_>>().join("\n\n"));
            }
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
                let early = std::mem::take(&mut view.early);
                match result {
                    Ok(turn) => {
                        if let Some(at) = replace_from {
                            view.state.msgs.truncate(at);
                        }
                        if from == Turn::Resume {
                            view.state.resume(turn);
                        } else {
                            view.state.start_turn(turn, prompt, attachments);
                        }
                        view.state.preset = preset;
                        if draft {
                            view.pending.clear();
                            view.input.update(cx, |input, cx| input.set_content("", cx));
                        }
                        for event in early {
                            view.on_event(event, cx);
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

    fn dismiss_error(&mut self, cx: &mut Context<Self>) {
        self.state.error = None;
        if let Some(library) = &self.library {
            library.update(cx, |library, cx| {
                library.error = None;
                cx.notify();
            });
        }
        cx.notify();
    }

    /// What the loaded model can do, once known.
    fn model_info(&self, cx: &gpui::App) -> Option<engine::Info> {
        let spec = crate::ui::active_model(cx)?;
        let library = self.library.as_ref()?.read(cx);
        library.info.get(engine::split_spec(&spec).0).copied()
    }

    /// A number saved for the loaded model.
    fn saved(&self, key: &str, cx: &gpui::App) -> Option<u64> {
        // shortcut: reads a small file while drawing; cache it if it grows.
        let spec = crate::ui::active_model(cx)?;
        let id = engine::split_spec(&spec).0;
        modelconfig::load(self.cli_base.as_deref()?, id)
            .ok()?
            .get(key)?
            .as_u64()
    }

    fn loading_model(&self, cx: &gpui::App) -> bool {
        self.library
            .as_ref()
            .is_some_and(|l| l.read(cx).loading.is_some())
    }

    /// A turn that failed before any reply goes back to the composer, so
    /// sending again does not stack the same question.
    fn restore_draft(&mut self, cx: &mut Context<Self>) {
        if !self.input.read(cx).content().is_empty() || !self.pending.is_empty() {
            return;
        }
        if let Some(message) = self.state.msgs.pop_if(|m| m.role == Role::User) {
            self.pending = message.attachments;
            self.input
                .update(cx, |input, cx| input.set_content(&message.content, cx));
        }
    }

    /// Carry on from reply `at` in a new chat; this one stays as it is.
    fn fork(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        let msgs = self.state.msgs[..=at].to_vec();
        self.new_chat(cx);
        self.state.msgs = msgs;
        self.autosave(cx);
        // It reads like the chat it left, so say where the user now is.
        let current = self.current_session.clone();
        let branch = self
            .sessions
            .iter_mut()
            .find(|s| Some(&s.id) == current.as_ref());
        if let Some((branch, dir)) = branch.zip(state_dir_of(&self.cmds)) {
            branch.title = format!("{BRANCH}{}", branch.title);
            let said = "Branched: you are now in the new chat.".to_string();
            self.notice = Some(store::save(&dir, branch).err().unwrap_or(said));
        }
        self.scroll.scroll_to_bottom();
        self.focus_next = true;
    }

    /// Take back the question behind reply `at`, and everything after it,
    /// into the composer.
    fn revert(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        let Some(from) = self.state.msgs[..at]
            .iter()
            .rposition(|m| m.role == Role::User)
        else {
            return;
        };
        let question = self.state.msgs[from].clone();
        self.state.msgs.truncate(from);
        self.state.error = None;
        self.pending = question.attachments;
        self.input
            .update(cx, |input, cx| input.set_content(&question.content, cx));
        self.keep_or_drop_session(cx);
        cx.notify();
    }

    /// The icons under reply `at`, after its copy button. Only the newest
    /// reply can be asked again or carried on.
    fn message_actions(
        &self,
        at: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let last = at + 1 == self.state.msgs.len();
        let button = |id: String, icon, tip, act: fn(&mut Self, usize, &mut Context<Self>)| {
            widgets::icon_button(
                id,
                icon,
                tip,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| act(this, at, cx)),
            )
            .into_any_element()
        };
        let mut actions = Vec::new();
        let reply = &self.state.msgs[at];
        if !reply.content.is_empty() {
            let speaking = speaking_at(self.speech.as_ref().map(|s| s.at), at);
            actions.push(button(
                format!("chat-speak-{at}"),
                if speaking { "stop" } else { "speaker" },
                if speaking {
                    "Stop reading"
                } else {
                    "Read aloud"
                },
                Self::read_aloud,
            ));
        }
        if reply.usage.is_some() {
            actions.push(button(
                format!("chat-usage-{at}"),
                "database",
                "Tokens used",
                Self::toggle_usage,
            ));
        }
        if last {
            actions.push(button(
                "chat-regenerate".into(),
                "refresh",
                "Regenerate",
                |this, _, cx| this.regenerate(cx),
            ));
            actions.push(button(
                "chat-continue".into(),
                "continue",
                "Continue the answer",
                |this, _, cx| this.carry_on(cx),
            ));
        }
        actions.push(button(
            format!("chat-undo-{at}"),
            "pencil",
            "Edit the question",
            Self::revert,
        ));
        actions.push(button(
            format!("chat-fork-{at}"),
            "fork",
            "Branch into a new chat",
            Self::fork,
        ));
        actions.push(button(
            format!("chat-delete-{at}"),
            "trash",
            "Delete this exchange",
            Self::delete_exchange,
        ));
        actions
    }

    /// Ask the model to go on from its last reply; the draft stays.
    pub fn carry_on(&mut self, cx: &mut Context<Self>) {
        self.start("Continue.".into(), Turn::Typed, cx);
    }

    /// Drop the exchange reply `at` belongs to: the question, its replies and
    /// their tool calls. The rest stays.
    fn delete_exchange(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.state.busy {
            return;
        }
        let from = self.state.msgs[..at]
            .iter()
            .rposition(|m| m.role == Role::User)
            .unwrap_or(at);
        let to = self.state.msgs[at + 1..]
            .iter()
            .position(|m| m.role == Role::User)
            .map_or(self.state.msgs.len(), |next| at + 1 + next);
        self.state.msgs.drain(from..to);
        self.state.error = None;
        self.keep_or_drop_session(cx);
        cx.notify();
    }

    /// Save the chat after messages were taken out of it.
    fn keep_or_drop_session(&mut self, cx: &mut Context<Self>) {
        match self.current_session.clone() {
            // Nothing left to keep: an empty chat is not a saved one.
            Some(id) if self.state.msgs.is_empty() => {
                let _ = state_dir_of(&self.cmds).map(|dir| store::delete(&dir, &id));
                self.sessions.retain(|s| s.id != id);
                self.current_session = None;
            }
            Some(_) => self.autosave(cx),
            None => {}
        }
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
                    Ok(path) if view.voice_model.is_some() => {
                        let model = view.voice_model.clone().unwrap_or_default();
                        view.dictate(model, path, cx);
                    }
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

    /// Escape closes an open menu first, then stops the reply.
    pub fn escape(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        } else {
            self.cancel(cx);
        }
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
        // The reply can outrun the news of which turn it is.
        if self.sending {
            self.early.push(event);
            return;
        }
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
                self.advance(cx);
            } else {
                self.state.error = self.state.error.take().map(|e| engine::explain(&e));
                self.restore_draft(cx);
            }
        }
        cx.notify();
    }

    fn autosave(&mut self, _cx: &mut Context<Self>) {
        let Some(dir) = state_dir_of(&self.cmds) else {
            return;
        };
        let id = self.current_session.clone().unwrap_or_else(now_id);
        let mut session = Session::from_msgs(id.clone(), self.state.msgs.clone());
        session.project = self.projects.current.clone();
        let old = self.sessions.iter().find(|s| s.id == id);
        if let Some(old) = old.filter(|s| s.title.starts_with(BRANCH)) {
            session.title = old.title.clone();
        }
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
        self.seed = now_seed();
        self.current_session = None;
        self.notice = None;
        self.stopping = false;
        self.forget_reply_views(cx);
        cx.notify();
    }

    /// Put away what points at a reply of the chat on screen.
    fn forget_reply_views(&mut self, cx: &mut Context<Self>) {
        self.usage_open = None;
        self.rail_hover = None;
        self.speech = None;
        self.close_call(cx);
    }

    /// Show or hide what reply `at` cost.
    fn toggle_usage(&mut self, at: usize, cx: &mut Context<Self>) {
        self.usage_open = (self.usage_open != Some(at)).then_some(at);
        // Under the last reply the card opens below the fold.
        if opens_below(self.usage_open, at, self.state.msgs.len()) {
            self.scroll.scroll_to_bottom();
        }
        cx.notify();
    }

    /// Read reply `at` aloud, or stop if it is being read.
    fn read_aloud(&mut self, at: usize, cx: &mut Context<Self>) {
        let was = self.speech.take().map(|s| s.at);
        cx.notify();
        if was == Some(at) {
            return;
        }
        let Some(text) = self.state.msgs.get(at).map(|m| speak::plain(&m.content)) else {
            return;
        };
        let (program, args) = self.voice_program;
        match speak::Voice::start(program, args, text) {
            Ok(voice) => {
                let watch = cx.spawn(async move |this, cx| {
                    let mut speaking = true;
                    while speaking {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(200))
                            .await;
                        let kept = this.update(cx, |view, cx| {
                            if view.speech.as_mut().is_some_and(|s| s.voice.done()) {
                                view.speech = None;
                                cx.notify();
                            }
                            view.speech.is_some()
                        });
                        speaking = kept.unwrap_or(false);
                    }
                });
                self.speech = Some(Speech {
                    at,
                    voice,
                    _watch: watch,
                });
            }
            Err(e) => self.notice = Some(e),
        }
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
            let project = s.project.clone();
            self.forget_reply_views(cx);
            // The chat's own project comes with it.
            if project != self.projects.current {
                self.projects.current = project;
                let _ = state_dir_of(&self.cmds).map(|dir| self.projects.save(&dir));
                self.look_around(cx);
            }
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
        let folder = self.downloads_dir.clone().unwrap_or(dir);
        let name = crate::export::file_name(&session.title);
        let picked = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn(async move |this, cx| {
            // Cancelling the dialog writes nothing.
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| {
                view.notice = Some(match std::fs::write(&path, markdown) {
                    Ok(()) => format!("Exported to {}", path.display()),
                    Err(e) => format!("export failed: {e}"),
                });
                cx.notify();
            });
        })
        .detach();
    }
}

impl ChatView {
    /// Newest first; with a project chosen, only its chats.
    fn listed_sessions(&self) -> impl Iterator<Item = &Session> {
        let project = self.projects.current.as_ref();
        self.sessions
            .iter()
            .rev()
            .filter(move |s| project.is_none() || s.project.as_ref() == project)
    }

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
            .bg(theme.sidebar)
            .child(widgets::button(
                "chat-new",
                Some("plus"),
                "New chat",
                Kind::Plain,
                false,
                theme,
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.new_chat(cx)),
            ))
            .children(self.listed_sessions().map(|session| {
                let id = session.id.clone();
                let del_id = id.clone();
                let active = current.as_deref() == Some(id.as_str());
                let selected = widgets::mark(active, format!("on:session-{id}"));
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded_lg()
                    .when(active, |this| this.bg(theme.track))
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

fn copy_button(id: String, text: String, theme: &Theme) -> impl IntoElement {
    widgets::icon_button(id, "copy", "Copy", theme, move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
    })
}

/// Open a page the model wrote in the browser.
fn open_button(at: usize, html: String, theme: &Theme) -> impl IntoElement {
    widgets::icon_button(
        format!("code-open-{at}"),
        "external",
        "Open in the browser (offline)",
        theme,
        move |_, _, cx| {
            let _ = preview::save_page(&html)
                .map(|file| cx.open_url(&format!("file://{}", file.display())));
        },
    )
}

/// The code itself, or the diagram it describes.
fn code_body(language: &str, code: String, at: usize, theme: &Theme) -> gpui::Div {
    let drawn = (language == "mermaid")
        .then(|| preview::diagram(&code))
        .flatten();
    match drawn {
        // Diagrams are drawn for a white page, in the dark theme too.
        Some(diagram) => div()
            .debug_selector(move || format!("diagram-{at}"))
            .flex()
            .justify_center()
            .p_3()
            .bg(gpui::white())
            .child(
                gpui::img(diagram.image)
                    .w(px(diagram.width.min(WIDEST)))
                    .h(px(fitted_height(diagram.width, diagram.height))),
            ),
        None => div()
            .p_3()
            .font_family("Menlo")
            .text_sm()
            .text_color(theme.fg)
            .child(code),
    }
}

pub(crate) fn reply(message: usize, content: &str, theme: &Theme) -> gpui::Div {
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
                    .overflow_hidden()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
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
                                language.clone()
                            })
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .children((language == "html").then(|| {
                                        open_button(block_id(message, i), code.clone(), theme)
                                    }))
                                    .child(copy_button(
                                        format!("code-copy-{}", block_id(message, i)),
                                        code.clone(),
                                        theme,
                                    )),
                            ),
                    )
                    .child(code_body(&language, code, block_id(message, i), theme))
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
            background_color: Some(theme.track),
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

fn turn(
    i: usize,
    m: ChatMsg,
    (actions, cards): (Option<Vec<gpui::AnyElement>>, Vec<gpui::AnyElement>),
    usage: Option<gpui::Div>,
    on_tokens: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    (open, unfold): (
        bool,
        impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ),
    theme: &Theme,
) -> impl IntoElement {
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
                .children(m.preset.map(|name| {
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .text_color(theme.muted)
                        .child(widgets::icon("persona", 12., theme.muted))
                        .child(name)
                }))
                .children(
                    m.usage
                        .as_ref()
                        .map(|u| u.reasoning_tokens)
                        .filter(|&n| thought(n) || !m.thought.is_empty())
                        .map(|tokens| {
                            let text = m.thought.clone();
                            let foldable = !text.is_empty();
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .id(("chat-thought", i))
                                        .debug_selector(move || format!("chat-thought-{i}"))
                                        .flex()
                                        .gap_1()
                                        .items_center()
                                        .text_xs()
                                        .text_color(theme.muted)
                                        .when(foldable, |d| d.cursor_pointer().on_click(unfold))
                                        .child(widgets::icon("brain", 12., theme.muted))
                                        .child(format!("Thought for {tokens} tokens"))
                                        .children(foldable.then_some(if open {
                                            "▾"
                                        } else {
                                            "▸"
                                        })),
                                )
                                .children((foldable && open).then(|| {
                                    div()
                                        .debug_selector(move || format!("chat-thought-text-{i}"))
                                        .pl_3()
                                        .border_l_2()
                                        .border_color(theme.field_border)
                                        .text_sm()
                                        .text_color(theme.muted)
                                        .child(text)
                                }))
                        }),
                )
                .children(if !content.is_empty() {
                    Some(reply(i, &content, theme))
                } else {
                    // A reply that only asks for tools has nothing to say yet.
                    cards
                        .is_empty()
                        .then(|| div().text_color(theme.muted).child(pending))
                })
                .children(cards)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .items_center()
                        .child(copy_button(format!("chat-copy-{i}"), content, theme))
                        .children(actions.into_iter().flatten())
                        .children(m.usage.map(|u| {
                            let time = u.clock(jiff::tz::TimeZone::system());
                            div()
                                .id(("chat-tokens", i))
                                .debug_selector(move || format!("chat-tokens-{i}"))
                                .cursor_pointer()
                                .on_click(on_tokens)
                                .pl_2()
                                .text_xs()
                                .text_color(theme.muted)
                                .child(match time {
                                    Some(time) => format!("{time} · {}", u.summary()),
                                    None => u.summary(),
                                })
                        })),
                )
                .children(usage),
        )
}

/// How opaque "Thinking…" is `delta` of the way through a beat.
fn pulse(delta: f32) -> f32 {
    0.4 + (delta - 0.5).abs()
}

/// The assistant's side of a turn that has not produced anything yet.
fn waiting(theme: &Theme) -> gpui::Div {
    use gpui::{Animation, AnimationExt};
    div()
        .debug_selector(|| "chat-waiting".to_string())
        .flex()
        .flex_none()
        .gap_3()
        .items_center()
        .child(gpui::img(widgets::APP_ICON).size(px(26.)).flex_none())
        .child(
            div()
                .text_color(theme.muted)
                .child("Thinking…")
                .with_animation(
                    "waiting",
                    Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                    |this, delta| this.opacity(pulse(delta)),
                ),
        )
}

impl ChatView {
    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu = (self.menu != Some(menu)).then_some(menu);
        if matches!(self.menu, Some(Menu::Tools | Menu::Skills | Menu::Mcp)) {
            self.look_around(cx);
        }
        if self.menu == Some(Menu::Projects) {
            self.find_projects(cx);
        }
        if self.menu == Some(Menu::Models)
            && let Some(library) = &self.library
        {
            library.update(cx, |library, cx| library.refresh(cx));
        }
        cx.notify();
    }

    fn model_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let panel = menu_panel(theme).child(menu_title("Models", theme, cx));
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
        let about: Vec<(String, String)> = rows
            .iter()
            .map(|row| {
                let info = library.read(cx).info.get(&row.id);
                (
                    crate::ui::model_name(&row.id, cx),
                    engine::details(&row.size, row.runs, info),
                )
            })
            .collect();
        panel.children(rows.into_iter().zip(about).map(|(row, (name, details))| {
            let id = row.id.clone();
            let loaded = active
                .as_deref()
                .is_some_and(|spec| engine::split_spec(spec).0 == id);
            let chosen = choice.get(&id).copied();
            let backends =
                widgets::segmented(theme).children(engine::choices(row.runs).into_iter().map(
                    |(backend, icon, label)| {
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
                    },
                ));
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
                        .child(div().text_sm().truncate().child(name))
                        .child(div().text_xs().text_color(theme.muted).child(details)),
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

    /// The tokens of reply `at`, as the server counted them.
    fn usage_card(&self, at: usize, theme: &Theme, cx: &gpui::App) -> Option<gpui::Div> {
        let used = self.state.msgs.get(at)?.usage.as_ref()?;
        let row = |name: &'static str, value: String| {
            div()
                .flex()
                .justify_between()
                .gap_6()
                .child(div().text_color(theme.muted).child(name))
                .child(div().font_family("Menlo").child(value))
        };
        let count = |n: u64| format!("{n} tokens");
        let new = used.prompt_tokens.saturating_sub(used.cached_tokens);
        let total = spent(used.prompt_tokens, used.completion_tokens);
        let context = self
            .fill(cx)
            .map(|fill| format!("{:.1}%", total as f32 * 100. / fill.max as f32));
        Some(
            widgets::card(theme)
                .debug_selector(move || format!("usage-{at}"))
                .max_w(px(320.))
                .gap_1()
                .text_xs()
                .child(row("Input, from cache", count(used.cached_tokens)))
                .child(row("Input, new", count(new)))
                .child(row("Output", count(used.completion_tokens)))
                .child(row("of which thinking", count(used.reasoning_tokens)))
                .child(row("Total", count(total)))
                .children(context.map(|c| row("Context after this reply", c))),
        )
    }

    /// Attach, preset, tools and skills, behind one button.
    fn add_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let preset = self
            .selected_preset
            .and_then(|i| self.presets.get(i))
            .map_or("none".to_string(), |p| p.name.clone());
        let row = |id: &'static str, icon, name: &'static str, state: String| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .py_1p5()
                .rounded_lg()
                .text_sm()
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child(widgets::icon(icon, 14., theme.muted))
                .child(div().flex_1().child(name))
                .child(div().text_color(theme.muted).child(state))
        };
        let opens = |menu: Menu| {
            move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.toggle_menu(menu, cx)
            }
        };
        menu_panel(theme)
            .child(menu_title("Add", theme, cx))
            .child(
                row("chat-attach", "plus", "Files and images", String::new()).on_click(
                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                        this.menu = None;
                        this.browse(cx);
                    }),
                ),
            )
            .child(
                row("chat-preset", "persona", "Preset", preset)
                    .on_click(cx.listener(opens(Menu::Presets))),
            )
            .child(
                row("chat-tools", "code", "Tools", on(self.tool_count()))
                    .on_click(cx.listener(opens(Menu::Tools))),
            )
            .child(
                row(
                    "chat-skills",
                    "book",
                    "Skills",
                    on(self.enabled.skills.len()),
                )
                .on_click(cx.listener(opens(Menu::Skills))),
            )
    }

    fn preset_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let choices = std::iter::once((None, "No preset".to_string())).chain(
            self.presets
                .iter()
                .enumerate()
                .map(|(i, p)| (Some(i), p.name.clone())),
        );
        let panel = menu_panel(theme).child(menu_title("Preset", theme, cx));
        panel.children(choices.map(|(choice, name)| {
            let chosen = self.selected_preset == choice;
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
                .when(chosen, |this| this.bg(theme.accent_soft))
                .children(widgets::mark(chosen, format!("on:preset-{name}")))
                .child(name)
                .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.selected_preset = choice;
                    this.menu = None;
                    cx.notify();
                }))
        }))
    }
}

/// How full the model's context window is.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Fill {
    model: String,
    /// Tokens the chat takes so far: the last reply's prompt and answer.
    used: u64,
    max: u64,
}

impl Fill {
    fn percent(&self) -> f32 {
        self.used as f32 * 100. / self.max as f32
    }

    /// What is used of what, such as `Context 1.9k / 32.8k · 6%`.
    fn label(&self) -> String {
        let short = |n: u64| {
            if n < 1000 {
                n.to_string()
            } else {
                format!("{:.1}k", n as f64 / 1000.).replace(".0k", "k")
            }
        };
        format!(
            "Context {} / {} · {:.0}%",
            short(self.used),
            short(self.max),
            self.percent()
        )
    }

    /// Worth a warning: the chat will soon no longer fit.
    fn nearly_full(&self) -> bool {
        self.percent() >= 80.
    }
}

impl ChatView {
    /// `None` until the loaded model's window is known.
    fn fill(&self, cx: &gpui::App) -> Option<Fill> {
        let spec = crate::ui::active_model(cx)?;
        let id = engine::split_spec(&spec).0;
        // A third part of the spec overrides the model's own window.
        let asked = spec.split(',').nth(2).and_then(|n| n.parse().ok());
        let max = asked
            .or_else(|| self.saved("max_num_tokens", cx))
            .or_else(|| {
                let library = self.library.as_ref()?.read(cx);
                library.info.get(id)?.context.map(u64::from)
            })?;
        let used = self
            .state
            .msgs
            .iter()
            .rev()
            .find_map(|m| m.usage.as_ref())
            .map_or(0, |u| u.prompt_tokens + u.completion_tokens);
        Some(Fill {
            model: crate::ui::model_name(id, cx),
            used,
            max,
        })
    }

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
        let active = crate::ui::active_model(cx);
        let (id, current) = active
            .as_deref()
            .map(engine::split_spec)
            .map_or((None, None), |(id, backend)| (Some(id), backend));
        let runs = self.library.as_ref().map_or(&Backend::AUTO[..], |library| {
            let library = library.read(cx);
            let first = library.rows.first().map(|row| row.id.as_str());
            id.or(first).map_or(&Backend::AUTO, |id| library.runs(id))
        });
        widgets::segmented(theme).children(runs.iter().map(|b| (*b, b.label())).map(
            |(backend, label)| {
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
            },
        ))
    }
}

/// Marks the title of a branched chat.
const BRANCH: &str = "↳ ";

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

/// A menu's name and the way out of it.
fn menu_title(title: &'static str, theme: &Theme, cx: &mut Context<ChatView>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .px_2()
        .child(div().text_xs().text_color(theme.muted).child(title))
        .child(widgets::icon_button(
            "menu-close",
            "close",
            "Close (Esc)",
            theme,
            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                this.menu = None;
                cx.notify();
            }),
        ))
}

fn menu_hint(text: impl Into<gpui::SharedString>, theme: &Theme) -> gpui::Div {
    div()
        .p_2()
        .text_sm()
        .text_color(theme.muted)
        .child(text.into())
}

/// Keeps the transcript and composer at a readable width.
fn column() -> gpui::Div {
    div().flex().flex_col().w_full().max_w(px(760.)).mx_auto()
}

impl gpui::Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.fetch_icons(cx);
        // The chat list gives way when the side panel would squeeze the chat.
        let listed = self.panel.fits_beside_list(window.viewport_size().width);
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
        let names = crate::ui::sources(cx);
        let (model_icon, model_label) = model_label(
            active
                .as_deref()
                .map(|spec| crate::sources::named_spec(&names, spec))
                .as_deref(),
            loading
                .as_deref()
                .map(|id| crate::sources::name(&names, id))
                .as_deref(),
        );
        let slow = slow_hint(loading.is_some(), busy, &messages, active.as_deref());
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
        let asked_twice = asked_twice(messages.iter().map(|m| &m.role));
        if std::mem::take(&mut self.focus_next) {
            self.focus_input(window, cx);
        }
        let unanswered = busy && messages.last().is_some_and(|m| m.role == Role::User);
        let transcript = div()
            .id("chat-messages")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            // Each message is a child of the scrolled box, so the rail can
            // go to it.
            .flex()
            .flex_col()
            .gap_6()
            .py_4()
            .when(asked_twice, |this| this.px(px(56.)))
            .when(empty, |this| {
                this.child(
                    column()
                        .gap_3()
                        .items_center()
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
                            starters(self.seed).map(|starter| {
                                widgets::button(
                                    starter,
                                    Some("spark"),
                                    starter,
                                    Kind::Plain,
                                    false,
                                    &theme,
                                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                        this.input
                                            .update(cx, |input, cx| input.set_content(starter, cx));
                                    }),
                                )
                            }),
                        )),
                )
            })
            .children(messages.iter().cloned().enumerate().map(|(i, m)| {
                // Only the end of an exchange carries the actions.
                let closing = i + 1 == count
                    || self
                        .state
                        .msgs
                        .get(i + 1)
                        .is_some_and(|m| m.role == Role::User);
                let actions = (m.role == Role::Assistant && !busy && closing)
                    .then(|| self.message_actions(i, &theme, cx));
                let cards = self.call_cards(i, &theme, cx);
                let usage = (self.usage_open == Some(i))
                    .then(|| self.usage_card(i, &theme, cx))
                    .flatten();
                let tokens =
                    cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| view.toggle_usage(i, cx));
                let open = self.thought_open.contains(&i);
                let unfold = cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                    if !view.thought_open.remove(&i) {
                        view.thought_open.insert(i);
                    }
                    cx.notify();
                });
                column().child(turn(
                    i,
                    m,
                    (actions, cards),
                    usage,
                    tokens,
                    (open, unfold),
                    &theme,
                ))
            }))
            .children(unanswered.then(|| column().child(waiting(&theme))));

        let rail = self.rail(&messages, &theme, cx);
        let transcript = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(transcript)
            .children(rail);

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
                draft_empty || self.sending || loading.is_some(),
                &theme,
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.send(cx)),
            )
            .into_any_element()
        };
        // The project picker opens under its button at the top; the others
        // belong to the composer and open above it.
        let picking_project = self.menu == Some(Menu::Projects);
        let menu = match self.menu {
            Some(Menu::Models) => Some(self.model_menu(&theme, cx)),
            Some(Menu::Presets) => Some(self.preset_menu(&theme, cx)),
            Some(Menu::Tools) => Some(self.tools_menu(&theme, cx)),
            Some(Menu::Skills) => Some(self.skills_menu(&theme, cx)),
            Some(Menu::Mcp) => Some(self.mcp_menu(&theme, cx)),
            Some(Menu::Projects) => None,
            Some(Menu::Add) => Some(self.add_menu(&theme, cx)),
            Some(Menu::Think) => Some(self.thinking_menu(&theme, cx)),
            None => None,
        };
        let composer = column()
            .id("chat-composer")
            // A click anywhere else puts the open menu away.
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.menu != Some(Menu::Projects) && this.menu.take().is_some() {
                    cx.notify();
                }
            }))
            .flex_none()
            .gap_2()
            .children(self.password_form(&theme, cx))
            .children(self.context_chip(&theme, cx))
            .children(self.danger_line(&theme, cx))
            // A long list scrolls instead of pushing the composer off screen.
            .children(menu.map(|menu| {
                div()
                    .id("chat-menu")
                    .flex()
                    .flex_col()
                    .flex_none()
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .child(menu)
            }))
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
                    .children(self.slash_list(&theme, cx))
                    .children(self.pending_chips(&theme, cx))
                    .child(div().w_full().child(self.input.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(widgets::chip(
                                "chat-add",
                                "plus",
                                "Add files, preset or tools",
                                String::new(),
                                Kind::Plain,
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.toggle_menu(Menu::Add, cx)
                                }),
                            ))
                            .child(widgets::chip(
                                "chat-think",
                                "brain",
                                "Thinking",
                                match self.thinking {
                                    Thinking::Off => String::new(),
                                    Thinking::Budget => self
                                        .saved("thinking_budget", cx)
                                        .map_or_else(String::new, |n| format!("≤ {n}")),
                                    Thinking::Full => "Full".into(),
                                },
                                thinking_kind(self.thinking),
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.toggle_menu(Menu::Think, cx)
                                }),
                            ))
                            .child(self.search_button(&theme, cx))
                            .child(self.tools_button(&theme, cx))
                            .children(self.active_chips(&theme, cx))
                            // Wraps under the switches when both do not fit.
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .justify_end()
                                    .gap_1()
                                    .items_center()
                                    .ml_auto()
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
                    ),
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
                    .flex_col()
                    .flex_none()
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .when(picking_project, |this| {
                        this.on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }))
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(self.backend_toggle(&theme, cx))
                                    .child(self.project_chip(&theme, cx)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .justify_end()
                                    .ml_auto()
                                    .gap_2()
                                    .children(self.fill(cx).map(|fill| {
                                        widgets::button(
                                            "chat-context",
                                            None,
                                            fill.label(),
                                            if fill.nearly_full() {
                                                Kind::Danger
                                            } else {
                                                Kind::Plain
                                            },
                                            false,
                                            &theme,
                                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                                this.toggle_panel(PanelTab::Context, cx)
                                            }),
                                        )
                                    }))
                                    .child(widgets::button(
                                        "chat-export",
                                        Some("download"),
                                        "Export",
                                        Kind::Plain,
                                        empty,
                                        &theme,
                                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                            this.export_markdown(cx)
                                        }),
                                    ))
                                    .child(widgets::button(
                                        "chat-panel",
                                        Some("panel"),
                                        "",
                                        Kind::Plain,
                                        false,
                                        &theme,
                                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                            this.toggle_panel(PanelTab::Context, cx)
                                        }),
                                    )),
                            ),
                    )
                    .children(picking_project.then(|| {
                        div()
                            .id("project-picker")
                            .flex()
                            .flex_col()
                            .w_full()
                            .max_w(px(520.))
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .child(self.project_menu(&theme, cx))
                    })),
            )
            .child(transcript)
            .children(loading.as_deref().map(|id| {
                let (seconds, line) = self.library.as_ref().map_or((0, String::new()), |l| {
                    let l = l.read(cx);
                    (l.elapsed, l.log_line.clone())
                });
                column().flex_none().child(widgets::loading(
                    &crate::ui::model_name(id, cx),
                    seconds,
                    &line,
                    &theme,
                ))
            }))
            .children(self.state.error.clone().or(load_error).map(|e| {
                column()
                    .flex_none()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(widgets::error_banner(&e, &theme)),
                    )
                    .child(widgets::button(
                        "chat-error-dismiss",
                        None,
                        "Dismiss",
                        Kind::Plain,
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.dismiss_error(cx)),
                    ))
            }))
            .children(self.notice.clone().map(|n| {
                column()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(n)
            }))
            // Said only when there is something to wait for.
            .children(slow.then(|| {
                column()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.warn)
                    .child(engine::SLOW_FIRST_RUN)
            }))
            // Always last: nothing goes below the chat bar.
            .child(composer);

        div()
            .id("chat-view")
            .flex()
            .size_full()
            .text_color(theme.fg)
            .on_action(cx.listener(Self::toggle_bar))
            .children(listed.then(|| self.history_list(&theme, cx)))
            .child(body.bg(theme.field).min_w_0())
            .children(self.side_panel(&theme, cx))
    }
}

/// A model without its publisher, which the picker already lists: the chat
/// bar has one line to fit in.
fn short(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

/// Diagrams are never drawn wider than this.
const WIDEST: f32 = 680.;

/// The height of a diagram once its width fits.
fn fitted_height(width: f32, height: f32) -> f32 {
    height * (WIDEST / width).min(1.)
}

/// Names code block `block` of message `message` apart from every other.
fn block_id(message: usize, block: usize) -> usize {
    message * 1000 + block
}

fn speaking_at(speech: Option<usize>, at: usize) -> bool {
    speech == Some(at)
}

/// The cost card just opened under the last reply, so below the fold.
fn opens_below(open: Option<usize>, at: usize, replies: usize) -> bool {
    open == Some(at) && at + 1 == replies
}

fn thought(tokens: u64) -> bool {
    tokens > 0
}

fn spent(prompt: u64, reply: u64) -> u64 {
    prompt + reply
}

/// How many of something are on, for a menu row.
fn on(n: usize) -> String {
    match n {
        0 => "off".to_string(),
        n => format!("{n} on"),
    }
}

fn asked_twice<'a>(roles: impl Iterator<Item = &'a Role>) -> bool {
    roles.filter(|r| **r == Role::User).count() > 1
}

fn thinking_kind(thinking: Thinking) -> Kind {
    if thinking == Thinking::Off {
        Kind::Plain
    } else {
        Kind::Tinted
    }
}

/// Icon and text of the model picker.
fn model_label(active: Option<&str>, loading: Option<&str>) -> (&'static str, String) {
    if let Some(id) = loading {
        return ("bolt", format!("Loading {id}…"));
    }
    match active.map(engine::split_spec) {
        Some((id, Some(b))) => (b.id(), short(id).to_string()),
        Some((id, None)) => ("cube", short(id).to_string()),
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
                preset: None,
                calls: Vec::new(),
                thought: String::new(),
            },
            ChatMsg {
                role: Role::Assistant,
                content: "a".into(),
                attachments: Vec::new(),
                usage: None,
                preset: None,
                calls: Vec::new(),
                thought: String::new(),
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
                preset: None,
                calls: Vec::new(),
                thought: String::new(),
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
                preset: None,
                calls: Vec::new(),
                thought: String::new(),
            });
            view.export_markdown(cx);
        });
        cx.simulate_new_path_selection(|folder| Some(folder.join("hi.md")));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            let notice = view.notice.clone().unwrap_or_default();
            assert!(notice.starts_with("Exported to"), "{notice}");
        });
        let exported = std::fs::read_to_string(dir.path().join("hi.md")).unwrap();
        assert!(exported.contains("**You:**"));
    }

    #[test]
    fn the_picker_and_the_hints_follow_the_conversation() {
        assert_eq!(model_label(Some("a,gpu"), None), ("gpu", "a".into()));
        assert_eq!(model_label(Some("a"), None), ("cube", "a".into()));
        assert_eq!(model_label(None, None), ("cube", "Choose a model".into()));
        assert_eq!(model_label(Some("pub/a"), None), ("cube", "a".into()));
        assert_eq!(
            model_label(Some("a"), Some("b")),
            ("bolt", "Loading b…".into())
        );

        let msg = |role, content: &str| ChatMsg {
            role,
            content: content.into(),
            attachments: Vec::new(),
            usage: None,
            preset: None,
            calls: Vec::new(),
            thought: String::new(),
        };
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

        click(cx, "chat-add");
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
            (None, Some(theme.track))
        );
        assert_eq!(attachment_icon(attach::Kind::Audio), "mic");
        assert_eq!(attachment_icon(attach::Kind::Text), "clip");
    }

    #[gpui::test]
    fn choices_are_marked_and_unusable_buttons_are_off(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        assert!(shown(cx, "off:chat-send"), "nothing typed");

        view.update(cx, |v, cx| {
            v.state.busy = true;
            v.start("again".into(), Turn::Draft, cx);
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

        click(cx, "chat-add");
        click(cx, "chat-preset");
        assert!(shown(cx, "on:preset-No preset"));
        click(cx, "chat-add");
        click(cx, "chat-preset");
    }

    use crate::projects::Project;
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
            preset: None,
            calls: Vec::new(),
            thought: String::new(),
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
    fn a_failed_turn_returns_to_the_composer_and_says_why(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(|_| {
            (
                500,
                r#"{"error":{"message":"Signature not found: decode"}}"#.into(),
            )
        });
        let (view, cx) = open(&sandbox, cx);
        for _ in 0..2 {
            type_in(&view, "hello", cx);
            click(cx, "chat-send");
            answered(&view, cx);
        }
        // Twice sent, nothing stacked, and the question is ready to resend.
        assert!(view.read_with(cx, |v, _| v.state.msgs.is_empty()));
        assert_eq!(draft(&view, cx), "hello");
        let why = view.read_with(cx, |v, _| v.state.error.clone().unwrap());
        assert!(why.contains("can't run on this accelerator"), "{why}");
        click(cx, "chat-error-dismiss");
        assert!(view.read_with(cx, |v, _| v.state.error.is_none()));
        assert!(!shown(cx, "chat-error-dismiss"));

        // A newer draft is not overwritten, and part of a reply is kept.
        let fail = |turn| ChatEvent::Error {
            turn,
            message: "lost".into(),
        };
        view.update(cx, |v, cx| {
            v.state.start_turn(7, "old".into(), Vec::new());
            v.on_event(fail(7), cx);
            assert_eq!(v.state.msgs.len(), 1);
            v.state.start_turn(8, "next".into(), Vec::new());
            v.state.msgs.push(msg(Role::Assistant, "par"));
            v.input.update(cx, |i, cx| i.set_content("", cx));
            v.on_event(fail(8), cx);
            assert_eq!(v.state.msgs.len(), 3);
        });
    }

    #[gpui::test]
    fn a_loading_model_shows_progress_and_holds_sending(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let library = with_library(&sandbox, &view, cx);
        assert!(shown(cx, "off:chat-send"), "nothing to send yet");
        type_in(&view, "hello", cx);
        assert!(!shown(cx, "off:chat-send"));
        library.update(cx, |l, cx| {
            l.loading = Some("alpha".into());
            l.log_line = "Initializing engine".into();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "loading") && shown(cx, "loading-log"));
        assert!(shown(cx, "off:chat-send"));
        click(cx, "chat-send");
        view.update(cx, |v, cx| v.send(cx));
        // Retry and edit reach the request without going through the composer.
        view.update(cx, |v, cx| v.start("again".into(), Turn::Draft, cx));
        assert!(view.read_with(cx, |v, _| !v.sending));
        assert_eq!(draft(&view, cx), "hello");
        library.update(cx, |l, cx| {
            l.loading = None;
            l.error = Some("could not load".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!shown(cx, "loading"));
        library.update(cx, |l, cx| {
            l.loading = Some("alpha".into());
            l.log_line.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "loading") && !shown(cx, "loading-log"));
        library.update(cx, |l, cx| {
            l.loading = None;
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "chat-error-dismiss");
        assert!(library.read_with(cx, |l, _| l.error.is_none()));
    }

    #[gpui::test]
    fn a_message_goes_to_an_accelerator_the_model_has(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let library = with_library(&sandbox, &view, cx);
        library.update(cx, |l, cx| l.refresh(cx));
        settle(cx, |cx| library.read_with(cx, |l, _| !l.rows.is_empty()));
        library.update(cx, |l, _| l.rows[0].runs = &[crate::engine::Backend::Npu]);
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,gpu".into()), &sandbox.state(), cx)
        });
        type_in(&view, "hello", cx);
        view.update(cx, |v, cx| v.send(cx));
        answered(&view, cx);
        let request = compact(&sandbox.requests().pop().unwrap());
        assert!(request.contains(r#""model":"alpha,npu""#), "{request}");
    }

    #[gpui::test]
    fn replies_can_be_branched_and_taken_back(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        for question in ["first", "second"] {
            type_in(&view, question, cx);
            click(cx, "chat-send");
            answered(&view, cx);
        }
        // Branching keeps the original chat and copies up to that reply.
        click(cx, "chat-fork-1");
        view.read_with(cx, |v, _| {
            assert_eq!((v.sessions.len(), v.state.msgs.len()), (2, 2));
            assert_eq!(v.sessions[0].msgs.len(), 4);
            assert!(v.notice.as_ref().unwrap().contains("new chat"));
        });
        // Its title still tells it apart once the talk goes on.
        type_in(&view, "third", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        view.read_with(cx, |v, _| {
            assert!(v.sessions[1].title.starts_with("↳ first"));
        });
        view.update(cx, |v, cx| {
            v.state.msgs.truncate(2);
            cx.notify();
        });
        cx.run_until_parked();
        // Taking back the only exchange leaves no empty chat behind.
        click(cx, "chat-undo-1");
        assert_eq!(draft(&view, cx), "first");
        view.read_with(cx, |v, _| {
            assert!(v.state.msgs.is_empty() && v.current_session.is_none());
            assert_eq!(v.sessions.len(), 1);
        });
        let id = view.read_with(cx, |v, _| v.sessions[0].id.clone());
        click(cx, format!("session-{id}"));
        click(cx, "chat-undo-3");
        assert_eq!(draft(&view, cx), "second");
        view.read_with(cx, |v, _| {
            assert_eq!(v.state.msgs.len(), 2);
            assert_eq!(v.sessions[0].msgs.len(), 2);
        });

        // Not while answering, and not without a question to take back.
        view.update(cx, |v, cx| {
            v.state.busy = true;
            v.fork(1, cx);
            v.revert(1, cx);
            assert_eq!(v.state.msgs.len(), 2);
            v.state.busy = false;
            v.state.msgs = vec![msg(Role::Assistant, "alone")];
            v.current_session = None;
            v.revert(0, cx);
            assert_eq!(v.state.msgs.len(), 1);
            // An unsaved chat is edited without being saved.
            v.state.msgs = vec![msg(Role::User, "q"), msg(Role::Assistant, "a")];
            v.revert(1, cx);
            assert!(v.current_session.is_none());
            // Without a state folder a branch is shown but cannot be kept.
            v.cmds = Err("no home".into());
            v.state.msgs = vec![msg(Role::User, "q")];
            v.fork(0, cx);
            assert!(v.notice.is_none() && v.current_session.is_none());
        });
    }

    #[gpui::test]
    fn an_answer_can_be_carried_on_and_an_exchange_deleted(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-add");
        click(cx, "chat-preset");
        click(cx, "preset-Concise");
        type_in(&view, "first", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        // The draft is left alone by "continue".
        type_in(&view, "not yet", cx);
        click(cx, "chat-continue");
        answered(&view, cx);
        assert_eq!(draft(&view, cx), "not yet");
        view.read_with(cx, |v, _| {
            assert_eq!(v.state.msgs.len(), 4);
            assert_eq!(v.state.msgs[2].content, "Continue.");
            assert_eq!(v.state.msgs[3].preset.as_deref(), Some("Concise"));
        });
        click(cx, "chat-delete-1");
        view.read_with(cx, |v, _| {
            assert_eq!(v.state.msgs.len(), 2);
            assert_eq!(v.state.msgs[0].content, "Continue.");
            assert_eq!(v.sessions[0].msgs.len(), 2);
        });
        view.update(cx, |v, cx| {
            v.state.busy = true;
            v.delete_exchange(1, cx);
            assert_eq!(v.state.msgs.len(), 2, "not while a reply is written");
            v.state.busy = false;
        });
        // Deleting everything deletes the saved chat too.
        click(cx, "chat-delete-1");
        assert!(view.read_with(cx, |v, _| v.sessions.is_empty() && v.state.msgs.is_empty()));
    }

    #[gpui::test]
    fn projects_are_picked_imported_made_and_forgotten(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        let (app, site) = (home.path().join("app"), home.path().join("site"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&site).unwrap();
        let known = serde_json::json!({"projects": {app.to_str().unwrap(): {}, site.to_str().unwrap(): {}}});
        std::fs::write(home.path().join(".claude.json"), known.to_string()).unwrap();
        view.update(cx, |v, cx| v.set_home(home.path().to_path_buf(), cx));
        // A chat from before any project.
        set_msgs(&view, vec![msg(Role::User, "loose")], cx);
        view.update(cx, |v, cx| v.autosave(cx));
        let loose = view
            .read_with(cx, |v, _| v.current_session.clone())
            .unwrap();

        // Picking a found folder imports it and starts a chat of its own.
        click(cx, "chat-project");
        cx.run_until_parked();
        assert!(shown(cx, "found-0") && shown(cx, "found-1") && !shown(cx, "project-none"));
        click(cx, "found-0");
        view.read_with(cx, |v, _| {
            assert_eq!(v.folder(), Some(app.clone()));
            assert_eq!(v.projects.list[0].from, "Claude Code");
            assert!(v.state.msgs.is_empty() && v.listed_sessions().count() == 0);
        });
        assert_eq!(Projects::load(&sandbox.state()).current, Some(app.clone()));
        set_msgs(&view, vec![msg(Role::User, "about app")], cx);
        view.update(cx, |v, cx| v.autosave(cx));
        assert_eq!(view.read_with(cx, |v, _| v.listed_sessions().count()), 1);

        // Opening a chat brings its project, or none, with it.
        view.update(cx, |v, cx| v.choose_project(None, cx));
        assert_eq!(view.read_with(cx, |v, _| v.listed_sessions().count()), 2);
        let about = view.read_with(cx, |v, _| {
            v.listed_sessions()
                .find(|s| s.id != loose)
                .unwrap()
                .id
                .clone()
        });
        view.update(cx, |v, cx| v.open_session(&about, cx));
        assert_eq!(view.read_with(cx, |v, _| v.folder()), Some(app.clone()));
        view.update(cx, |v, cx| v.open_session(&loose, cx));
        assert_eq!(
            view.read_with(cx, |v, _| v.folder()),
            Some(home.path().into())
        );

        // Searching narrows the list.
        click(cx, "chat-project");
        cx.run_until_parked();
        let search = view.read_with(cx, |v, _| v.project_search.clone());
        search.update(cx, |input, cx| input.set_content("site", cx));
        cx.run_until_parked();
        assert!(shown(cx, "found-0") && !shown(cx, "project-0"));
        search.update(cx, |input, cx| input.set_content("", cx));
        cx.run_until_parked();

        // A new folder is made where the user says; cancelling makes none.
        click(cx, "project-new");
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.projects.list.len()), 1);
        click(cx, "project-new");
        cx.simulate_new_path_selection(|folder| Some(folder.join("fresh")));
        cx.run_until_parked();
        assert!(home.path().join("fresh").is_dir());
        assert_eq!(
            view.read_with(cx, |v, _| v.folder()),
            Some(home.path().join("fresh"))
        );

        // Forgetting one leaves its folder.
        click(cx, "chat-project");
        cx.run_until_parked();
        assert!(shown(cx, "on:project-1") && shown(cx, "project-none"));
        click(cx, "forget-project-1");
        assert!(home.path().join("fresh").is_dir());
        view.read_with(cx, |v, _| {
            assert!(v.projects.current.is_none() && v.projects.list.len() == 1)
        });
        click(cx, "project-0");
        click(cx, "chat-project");
        click(cx, "project-none");
        assert!(view.read_with(cx, |v, _| v.projects.current.is_none()));
    }

    #[gpui::test]
    fn the_context_meter_follows_the_loaded_window(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        sandbox.models(&["alpha"]);
        let library = with_library(&sandbox, &view, cx);
        assert!(!shown(cx, "chat-context"), "no model loaded");
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,cpu,10".into()), &sandbox.state(), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |v, cx| v.fill(cx).map(|f| (f.used, f.max))),
            Some((0, 10))
        );
        click(cx, "chat-context");
        assert!(shown(cx, "side-panel") && shown(cx, "on:panel-context"));
        click(cx, "chat-context");
        assert!(!shown(cx, "side-panel"));
        // The last reply's prompt and answer are what the chat takes.
        let mut reply = msg(Role::Assistant, "r");
        reply.usage = Some(crate::stats::Record {
            prompt_tokens: 7,
            completion_tokens: 2,
            ..Default::default()
        });
        set_msgs(&view, vec![reply], cx);
        let fill = view.read_with(cx, |v, cx| v.fill(cx)).unwrap();
        assert!(fill.nearly_full() && fill.used == 9);
        click(cx, "chat-panel");
        assert!(shown(cx, "context-Messages") && shown(cx, "context-Unattributed"));
        // The other tabs, and the way out.
        click(cx, "panel-monitor");
        assert!(shown(cx, "on:panel-monitor") && !shown(cx, "context-Messages"));
        // The Neural Engine and power rows too: CI's virtual Mac reads neither.
        view.update(cx, |v, cx| {
            v.panel.history.push(crate::ui::system::Readings {
                npu_busy: Some(true),
                milliwatts: Some(1500),
                ..Default::default()
            });
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "panel-model");
        assert!(shown(cx, "on:panel-model"));
        click(cx, "panel-context");
        click(cx, "panel-close");
        assert!(!shown(cx, "side-panel"));

        // Without an override the model's own window counts, once known.
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        cx.run_until_parked();
        library.update(cx, |l, cx| {
            l.info.clear();
            cx.notify();
        });
        assert_eq!(view.read_with(cx, |v, cx| v.fill(cx)), None);
        library.update(cx, |l, cx| {
            let info = engine::Info {
                context: Some(100),
                ..Default::default()
            };
            l.info.insert("alpha".into(), info);
            cx.notify();
        });
        cx.run_until_parked();
        let fill = view.read_with(cx, |v, cx| v.fill(cx)).unwrap();
        assert!(!fill.nearly_full() && fill.max == 100);
    }

    #[gpui::test]
    fn an_unanswered_question_shows_it_is_being_worked_on(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, cx| {
            v.state.start_turn(1, "hi".into(), Vec::new());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "chat-waiting"));
        // Nothing to branch from a question, or while the answer is coming.
        assert!(!shown(cx, "chat-fork-0"));
        view.update(cx, |v, cx| {
            v.state.busy = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!shown(cx, "chat-waiting") && !shown(cx, "chat-fork-0"));
        view.update(cx, |v, cx| {
            v.state.busy = true;
            v.state.msgs.push(msg(Role::Assistant, "so far"));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!shown(cx, "chat-fork-1"));
        assert_eq!([pulse(0.), pulse(0.5), pulse(1.)], [0.9, 0.4, 0.9]);
        set_msgs(&view, vec![msg(Role::Assistant, "yo")], cx);
        assert!(!shown(cx, "chat-waiting"));

        // Icon buttons name themselves on hover.
        view.update(cx, |v, cx| {
            v.state.busy = false;
            cx.notify();
        });
        cx.run_until_parked();
        let at = cx.debug_bounds("chat-fork-0").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        // So do the icon switches of the chat bar.
        let at = cx.debug_bounds("chat-add").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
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

        let starter = view.read_with(cx, |v, _| starters(v.seed)[1]);
        click(cx, starter);
        assert_eq!(draft(&view, cx), starter);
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

        click(cx, "chat-add");
        click(cx, "chat-attach");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.pending.is_empty()));
        click(cx, "chat-add");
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

    /// Accept the save dialog with the name it suggests.
    fn pick(cx: &mut VisualTestContext) {
        cx.simulate_new_path_selection(|folder| {
            // The test dialog is told the folder only.
            Some(folder.join("saved.md"))
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn export_writes_markdown_or_says_why_not(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let notice =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.notice.clone().unwrap());
        set_msgs(&view, vec![msg(Role::User, "Hello, world!")], cx);
        click(cx, "chat-export");
        // Cancelling writes nothing.
        cx.simulate_new_path_selection(|_| None);
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.notice.is_none()));
        click(cx, "chat-export");
        pick(cx);
        let path = notice(cx).strip_prefix("Exported to ").unwrap().to_string();
        assert!(path.ends_with("saved.md"), "{path}");
        assert!(
            std::fs::read_to_string(path)
                .unwrap()
                .contains("Hello, world!")
        );

        set_msgs(&view, vec![msg(Role::User, "???")], cx);
        click(cx, "chat-export");
        pick(cx);
        assert!(notice(cx).ends_with("saved.md"));

        // Without a Downloads folder the state directory takes it.
        view.update(cx, |v, cx| {
            v.downloads_dir = None;
            v.export_markdown(cx);
        });
        pick(cx);
        assert!(sandbox.state().join("saved.md").is_file());
        view.update(cx, |v, cx| {
            v.downloads_dir = Some(sandbox.dir.path().join("missing"));
            v.export_markdown(cx);
        });
        pick(cx);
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
        click(cx, "chat-add");
        click(cx, "chat-preset");
        click(cx, "preset-Translator");
        assert_eq!(view.read_with(cx, |v, _| v.selected_preset), Some(2));
        assert!(!shown(cx, "preset-Translator"), "picking closes the menu");
        // The chip of what is in use opens its menu, and closes it again.
        click(cx, "chip-preset");
        click(cx, "chip-preset");
        assert!(!shown(cx, "preset-No preset"));
        click(cx, "chat-think");
        click(cx, "think-Full");
        assert!(view.read_with(cx, |v, _| v.thinking == Thinking::Full && v.menu.is_none()));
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
        click(cx, "think-Off");
        click(cx, "chat-add");
        click(cx, "chat-preset");
        click(cx, "preset-No preset");
        assert!(view.read_with(cx, |v, _| v.thinking == Thinking::Off
            && v.selected_preset.is_none()));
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
        assert!(
            !shown(cx, "pick-load-alpha"),
            "a click elsewhere closed the menu"
        );
        // So do Escape and the menu's own button.
        click(cx, "chat-model");
        view.update(cx, |v, cx| v.escape(cx));
        cx.run_until_parked();
        assert!(!shown(cx, "pick-load-alpha"));
        click(cx, "chat-model");
        click(cx, "menu-close");
        assert!(!shown(cx, "pick-load-alpha"));
        click(cx, "chat-model");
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
    fn diagrams_are_drawn_and_pages_open_in_the_browser(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let text = "```mermaid\nflowchart LR\n A --> B\n```\n\n```html\n<h1>Hi</h1>\n```";
        set_msgs(&view, vec![msg(Role::Assistant, text)], cx);
        assert!(shown(cx, "diagram-0") && !shown(cx, "code-open-0"));
        assert!(!shown(cx, "diagram-1"));
        click(cx, "code-open-1");
        let url = cx.cx.opened_url().unwrap();
        assert!(
            url.starts_with("file://") && url.ends_with(".html"),
            "{url}"
        );
    }

    #[cfg(unix)]
    #[gpui::test]
    fn the_terminal_runs_commands_and_the_model_only_with_permission(cx: &mut TestAppContext) {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;

        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join(".ssh")).unwrap();
        std::fs::write(home.path().join(".ssh/config"), "Host box\n").unwrap();
        view.update(cx, |v, cx| v.set_home(home.path().to_path_buf(), cx));
        click(cx, "chat-panel");
        click(cx, "panel-terminal");
        assert!(
            shown(cx, "term-host-box") && view.read_with(cx, |v, _| v.terminal_tool().is_none())
        );
        view.update(cx, |v, cx| {
            let input = v.terminals.host_input.clone();
            input.update(cx, |input, cx| input.set_content("-oBad", cx));
            v.connect_typed_host(cx);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.terminal_error.is_some())
        });

        click(cx, "term-local");
        settle(cx, |cx| view.read_with(cx, |v, _| v.session.is_some()));
        let session = view.read_with(cx, |v, _| v.session.clone()).unwrap();
        let tool = view
            .read_with(cx, |v, _| v.terminal_tool())
            .unwrap()
            .to_string();
        assert!(tool.contains("on this computer"), "{tool}");
        click(cx, "term-screen");
        // Nothing to paste yet.
        cx.simulate_keystrokes("cmd-v");
        cx.update(|_, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("echo pasted".into()))
        });
        cx.simulate_keystrokes("cmd-v cmd-j");
        let on_screen = |session: &crate::term::Term, text: &str| {
            session.with_screen(|s| s.contents()).contains(text)
        };
        settle(cx, |_| on_screen(&session, "echo pasted"));
        session.send(&[3]);
        settle(cx, |_| session.running().is_none());
        let ran = session.reports().len();

        // Even at Auto, a shell command waits for a click.
        let ask = |id: &str, arguments: &str| {
            let mut reply = msg(Role::Assistant, "");
            let call = ToolCall {
                id: id.into(),
                name: "terminal_run".into(),
                arguments: arguments.into(),
            };
            reply.calls = vec![Call {
                call,
                result: None,
                running: false,
            }];
            vec![msg(Role::User, "go"), reply]
        };
        set_msgs(&view, ask("a", r#"{"command":"echo from-model"}"#), cx);
        view.update(cx, |v, cx| {
            v.enabled.approval = crate::tools::Approval::Auto;
            v.advance(cx);
        });
        cx.run_until_parked();
        assert_eq!(session.reports().len(), ran);
        click(cx, "call-allow-1-0");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                v.state
                    .msgs
                    .get(1)
                    .is_some_and(|m| m.calls[0].result.is_some())
            })
        });
        let result = view.read_with(cx, |v, _| v.state.msgs[1].calls[0].result.clone());
        let result = result.unwrap();
        assert!(result.contains("from-model"), "{result}");
        assert!(result.ends_with("exit status 0"), "{result}");
        // What it printed can go into the next message.
        click(cx, "term-quote");
        assert!(draft(&view, cx).contains("$ echo from-model\n"));

        // Full auto runs it unasked, says so above the box, and turns off.
        let ran = session.reports().len();
        answered(&view, cx);
        view.update(cx, |v, _| {
            v.enabled.approval = crate::tools::Approval::Full;
        });
        set_msgs(&view, ask("f", r#"{"command":"echo full"}"#), cx);
        view.update(cx, |v, cx| {
            v.advance(cx);
            cx.notify();
        });
        settle(cx, |_| session.reports().len() == ran + 1);
        click(cx, "full-auto-off");
        assert!(!shown(cx, "full-auto"));
        assert!(view.read_with(cx, |v, _| {
            v.enabled.approval == crate::tools::Approval::Ask
        }));

        // Always allow covers that exact command there, and no other.
        let ran = session.reports().len();
        answered(&view, cx);
        set_msgs(&view, ask("c", r#"{"command":"echo kept"}"#), cx);
        click(cx, "call-always-1-0");
        settle(cx, |_| session.reports().len() == ran + 1);
        answered(&view, cx);
        set_msgs(&view, ask("d", r#"{"command":"echo other"}"#), cx);
        view.update(cx, |v, cx| v.advance(cx));
        cx.run_until_parked();
        assert_eq!(session.reports().len(), ran + 1);
        set_msgs(&view, ask("e", r#"{"command":"echo kept"}"#), cx);
        view.update(cx, |v, cx| v.advance(cx));
        settle(cx, |_| session.reports().len() == ran + 2);

        // The last commands go with the next message until left out.
        let told = view.read_with(cx, |v, _| v.terminal_context()).unwrap();
        assert!(told.contains("$ echo kept\n"), "{told}");
        assert!(told.contains("on this computer"), "{told}");
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        click(cx, "terminal-context-off");
        assert!(view.read_with(cx, |v, _| v.terminal_context().is_none()));
        assert!(!shown(cx, "terminal-context"));

        // The bar: Cmd-I goes there, the history offers, Tab takes, Enter runs.
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        cx.simulate_keystrokes(BAR_KEY);
        let bar = |cx: &mut VisualTestContext| {
            view.read_with(cx, |v, cx| {
                let input = v.terminals.bar.input.read(cx);
                (input.content().to_string(), input.ghost().to_string())
            })
        };
        let ran = session.reports().len();
        cx.simulate_input("echo k");
        cx.run_until_parked();
        assert_eq!(bar(cx), ("echo k".into(), "ept".into()));
        // Away from the end, Right moves the cursor and takes nothing.
        cx.simulate_keystrokes("left right");
        assert_eq!(bar(cx).0, "echo k");
        cx.simulate_keystrokes("tab");
        assert_eq!(bar(cx).0, "echo kept");
        cx.simulate_keystrokes("enter");
        settle(cx, |_| session.reports().len() == ran + 1);
        assert_eq!(bar(cx).0, "");
        cx.simulate_keystrokes("up up down");
        assert_eq!(bar(cx).0, "echo kept");
        cx.simulate_keystrokes("down");
        assert_eq!(bar(cx).0, "");
        cx.simulate_input("echo k");
        cx.simulate_keystrokes("right");
        assert_eq!(bar(cx).0, "echo kept");
        // In the bar the same key turns to asking, where nothing is offered.
        cx.simulate_keystrokes(BAR_KEY);
        assert!(view.read_with(cx, |v, _| v.terminals.bar.ask));
        cx.run_until_parked();
        assert_eq!(bar(cx).1, "");
        let asked = view.read_with(cx, |v, _| v.state.msgs.len());
        cx.simulate_keystrokes("enter");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.state.msgs.len() > asked && !v.sending)
        });
        assert_eq!(bar(cx).0, "");
        click(cx, "bar-mode");
        assert!(!view.read_with(cx, |v, _| v.terminals.bar.ask));
        cx.simulate_keystrokes("escape");

        // The model offers what to run next, and helps when a command fails.
        sandbox.serve(|_| {
            let data = r#"data: {"choices":[{"delta":{"content":"df -h"}}]}"#;
            (200, format!("{data}\n\ndata: [DONE]\n\n"))
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| !v.sending && !v.state.busy)
        });
        let tick = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(50));
            cx.run_until_parked();
        };
        session.run("false").unwrap();
        settle(cx, |cx| {
            tick(cx);
            bar(cx).1 == "df -h"
        });
        let said = view.read_with(cx, |v, _| v.state.msgs.len());
        click(cx, "bar-fix");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                v.state.msgs.len() > said && !v.sending && !v.state.busy
            })
        });
        let asked = view.read_with(cx, |v, _| v.state.msgs[said].content.clone());
        assert!(
            asked.contains("`false` failed with exit status 1. Fix it."),
            "{asked}"
        );
        click(cx, "bar-explain");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| !v.sending && !v.state.busy)
        });
        // It does not think about it: there is no one to read that.
        let asked = sandbox.requests();
        let next = asked.iter().find(|r| r.contains("single shell command"));
        let next = next.expect("the next command was asked for");
        assert!(
            next.replace(' ', "")
                .contains(r#""reasoning_effort":"none""#),
            "{next}"
        );

        // No suggestion is asked for while something else is going on.
        let guess = |cx: &mut VisualTestContext| {
            let before = sandbox.requests().len();
            view.update(cx, |v, cx| {
                v.terminals.bar.seen = u64::MAX;
                v.guess_next(cx);
            });
            cx.run_until_parked();
            sandbox.requests().len() > before
        };
        assert!(guess(cx), "asked when free");
        // Nothing has ended since: the guess stays.
        view.update(cx, |v, cx| {
            v.terminals.bar.guess = Some("kept".into());
            v.guess_next(cx);
            assert_eq!(v.terminals.bar.guess.as_deref(), Some("kept"));
        });
        let set = |cx: &mut VisualTestContext, how: fn(&mut ChatView, bool)| {
            view.update(cx, |v, _| how(v, true));
            assert!(!guess(cx));
            view.update(cx, |v, _| how(v, false));
        };
        set(cx, |v, on| v.sending = on);
        set(cx, |v, on| v.state.busy = on);
        set(cx, |v, on| v.terminals.bar.ask = on);
        let calls = view.read_with(cx, |v, _| v.state.msgs.clone());
        set_msgs(&view, ask("r", "{}"), cx);
        view.update(cx, |v, _| v.state.msgs[1].calls[0].running = true);
        assert!(!guess(cx));
        set_msgs(&view, calls, cx);
        view.update(cx, |v, cx| {
            let input = v.terminals.bar.input.clone();
            input.update(cx, |input, cx| input.set_content("ty", cx));
        });
        assert!(!guess(cx));

        // While the model answers, a question stays where it was typed.
        let said = view.read_with(cx, |v, _| v.state.msgs.len());
        for how in [
            (|v, on| v.sending = on) as fn(&mut ChatView, bool),
            |v, on| v.state.busy = on,
        ] {
            view.update(cx, |v, cx| {
                v.terminals.bar.ask = true;
                how(v, true);
                v.ask_about("why".into(), cx);
                let input = v.terminals.bar.input.clone();
                input.update(cx, |_, cx| cx.emit(TextInputEvent::Submit));
            });
            cx.run_until_parked();
            assert_eq!(bar(cx).0, "ty");
            assert_ne!(draft(&view, cx), "why");
            view.update(cx, |v, _| {
                how(v, false);
                v.terminals.bar.ask = false;
            });
        }
        assert_eq!(view.read_with(cx, |v, _| v.state.msgs.len()), said);

        // The shell's own history is read.
        view.update(cx, |v, cx| {
            v.terminals.bar.remote = None;
            v.read_history(cx);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.terminals.bar.remote.is_some())
        });

        click(cx, "bar-guess");
        assert!(!view.read_with(cx, |v, _| v.terminals.bar.guessing));
        assert!(!guess(cx));
        assert_eq!(bar(cx).1, "");
        view.update(cx, |v, cx| {
            v.reset_bar(cx);
            assert!(v.terminals.bar.input.read(cx).content().is_empty());
            assert!(v.terminals.bar.remote.is_none());
        });

        // A password question gets a form of its own.
        assert!(!shown(cx, "password-form"));
        let number = session
            .run("printf 'Password: '; read x; echo typed $x")
            .unwrap();
        // The terminal view looks for new output on a timer.
        let tick = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(50));
            cx.run_until_parked();
        };
        settle(cx, |cx| {
            tick(cx);
            shown(cx, "password-form")
        });
        view.update(cx, |v, cx| {
            let input = v.terminals.password.clone();
            input.update(cx, |input, cx| input.set_content("s3cretpw", cx));
        });
        click(cx, "password-send");
        let report = session.wait(number, std::time::Duration::from_secs(10));
        assert!(report.output.contains("typed ••••"), "{}", report.output);
        settle(cx, |cx| {
            tick(cx);
            !shown(cx, "password-form")
        });
        // Enter does the same as the button, and nothing is sent unasked.
        view.update(cx, |v, cx| {
            let input = v.terminals.password.clone();
            input.update(cx, |_, cx| cx.emit(TextInputEvent::Submit));
        });

        // A pending command does not follow to another session.
        answered(&view, cx);
        set_msgs(&view, ask("b", r#"{"command":"echo never"}"#), cx);
        click(cx, "term-disconnect");
        answered(&view, cx);
        let result = view.read_with(cx, |v, _| v.state.msgs[1].calls[0].result.clone());
        assert!(result.unwrap().contains("refused"));
        assert!(view.read_with(cx, |v, _| v.session.is_none()));
    }

    #[gpui::test]
    fn leaving_the_bar_focuses_the_terminal_and_only_the_monitor_samples(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-panel");
        click(cx, "panel-monitor");
        assert!(view.read_with(cx, |v, _| v.panel.sampling.is_some()));
        click(cx, "panel-terminal");
        assert!(view.read_with(cx, |v, _| v.panel.sampling.is_none()));
        click(cx, "term-local");
        settle(cx, |cx| view.read_with(cx, |v, _| v.session.is_some()));
        view.update_in(cx, |v, window, cx| {
            let front = v.terminals.open[0].1.clone();
            front.update(cx, |view, _| view.wants_focus = false);
            v.leave_bar(&LeaveBar, window, cx);
            assert!(front.read(cx).wants_focus);
        });
    }

    #[gpui::test]
    fn the_command_bar_does_nothing_where_it_should_not(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-panel");
        click(cx, "panel-terminal");
        // Tab and the arrows are the bar's: elsewhere they send nothing.
        click(cx, "input-Ask anything…");
        type_in(&view, "draft", cx);
        cx.simulate_keystrokes("tab up down");
        assert_eq!(draft(&view, cx), "draft");
        assert!(view.read_with(cx, |v, _| v.state.msgs.is_empty() && !v.sending));
        // No terminal: the key and the bar's events come to nothing.
        view.update_in(cx, |v, window, cx| {
            v.toggle_bar(&ToggleBar, window, cx);
            v.leave_bar(&LeaveBar, window, cx);
        });
        view.update(cx, |v, cx| {
            let input = v.terminals.bar.input.clone();
            input.update(cx, |_, cx| {
                cx.emit(TextInputEvent::Submit);
                cx.emit(TextInputEvent::Older);
            });
            v.guess_next(cx);
        });
        cx.run_until_parked();

        click(cx, "term-local");
        settle(cx, |cx| view.read_with(cx, |v, _| v.session.is_some()));
        let session = view.read_with(cx, |v, _| v.session.clone()).unwrap();
        let tick = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(50));
            cx.run_until_parked();
        };
        let type_and_enter = |line: &'static str, cx: &mut VisualTestContext| {
            view.update(cx, |v, cx| {
                let input = v.terminals.bar.input.clone();
                input.update(cx, |input, cx| {
                    input.set_content(line, cx);
                    cx.emit(TextInputEvent::Submit);
                });
            });
            cx.run_until_parked();
        };
        // A running command reads what the bar sends.
        let number = session
            .run("printf 'rea%s\\n' dy; read x; echo got $x")
            .unwrap();
        // Typed before the shell hands the terminal over, Enter is lost on Linux.
        settle(cx, |_| {
            session
                .with_screen(vt100::Screen::contents)
                .contains("ready")
        });
        type_and_enter("hi", cx);
        let report = session.wait(number, std::time::Duration::from_secs(10));
        assert!(report.output.contains("got hi"), "{}", report.output);

        // Nothing is asked while a reply is on its way, and no empty question.
        view.update(cx, |v, cx| v.switch_bar(cx));
        type_and_enter("  ", cx);
        view.update(cx, |v, cx| {
            v.sending = true;
            v.ask_about("why".into(), cx);
            v.sending = false;
            v.switch_bar(cx);
        });
        assert!(view.read_with(cx, |v, _| v.state.msgs.is_empty()));

        // A guess or a history that comes back late is for nobody.
        view.update(cx, |v, cx| {
            let input = v.terminals.bar.input.clone();
            input.update(cx, |input, cx| input.set_content("", cx));
            v.terminals.bar.seen = u64::MAX;
            v.guess_next(cx);
            v.terminals.bar.remote = None;
            v.terminals.bar.reading = false;
            v.read_history(cx);
            v.session = None;
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.terminals.bar.guess.is_none()));
        view.update(cx, |v, cx| {
            v.session = Some(session.clone());
            // With no way to the model there is no guess to ask for.
            v.cmds = Err("unset".into());
            v.terminals.bar.seen = u64::MAX;
            v.guess_next(cx);
        });

        // A terminal that ended says why the line did not run.
        session.close();
        settle(cx, |cx| {
            tick(cx);
            session.closed()
        });
        type_and_enter("ls", cx);
        assert!(view.read_with(cx, |v, _| v.terminal_error.is_some()));
    }

    #[gpui::test]
    fn a_chosen_model_writes_down_the_clip_first(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        sandbox.models(&["alpha", "ear"]);
        let library = with_library(&sandbox, &view, cx);
        library.update(cx, |l, cx| l.refresh(cx));
        cx.run_until_parked();
        click(cx, "chat-panel");
        click(cx, "panel-model");
        assert!(!shown(cx, "voice-chat"), "no model is known to take audio");
        library.update(cx, |l, cx| {
            let info = engine::Info {
                audio: true,
                ..Default::default()
            };
            l.info.insert("ear".into(), info);
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "voice-ear");
        assert!(shown(cx, "on:voice-ear"));
        assert_eq!(voice::load(&sandbox.state()), Some("ear".into()));
        click(cx, "chat-mic");
        std::thread::sleep(std::time::Duration::from_millis(100));
        click(cx, "chat-mic");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                v.recording.is_none() && v.state.msgs.len() == 2 && !v.sending && !v.state.busy
            })
        });
        // The words are sent, not the clip.
        let sent = view.read_with(cx, |v, _| v.state.msgs[0].clone());
        assert!(sent.attachments.is_empty() && !sent.content.is_empty());
        click(cx, "voice-chat");
        assert_eq!(voice::load(&sandbox.state()), None);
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

    /// A server whose model asks to run `command`, then says what came back.
    fn asks_to_run(sandbox: &Sandbox, command: &'static str, always: bool) {
        sandbox.serve(move |request| {
            let request = compact(request);
            let body = if !request.contains(r#""stream":true"#) {
                r#"{"data":[{"id":"alpha"}]}"#.to_string()
            } else if request.contains(r#""role":"tool""#) && !always {
                concat!(
                    r#"data: {"choices":[{"delta":{"content":"All done"}}]}"#,
                    "\n\ndata: [DONE]\n\n"
                )
                .to_string()
            } else {
                let call = serde_json::json!({"choices": [{"delta": {"tool_calls": [{
                    "index": 0,
                    "id": "c1",
                    "function": {
                        "name": "run_command",
                        "arguments": serde_json::json!({"command": command}).to_string(),
                    },
                }]}}]});
                format!("data: {call}\n\ndata: [DONE]\n\n")
            };
            (200, body)
        });
    }

    fn result_of(view: &View, at: usize, cx: &mut VisualTestContext) -> Option<String> {
        view.read_with(cx, |v, _| {
            v.state.msgs.get(at)?.calls.first()?.result.clone()
        })
    }

    fn finished(view: &View, cx: &mut VisualTestContext) {
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                !v.sending && !v.state.busy && !v.running() && v.state.msgs.len() > 1
            })
        });
    }

    fn ask(view: &View, text: &str, cx: &mut VisualTestContext) {
        type_in(view, text, cx);
        click(cx, "chat-send");
        finished(view, cx);
    }

    #[gpui::test]
    fn a_working_helper_shows_its_steps_and_can_be_stopped(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let mut reply = msg(Role::Assistant, "");
        reply.calls = vec![crate::chat_state::Call {
            call: lmkit_core::openai::ToolCall {
                id: "c".into(),
                name: crate::agent::TOOL.into(),
                arguments: r#"{"task":"look"}"#.into(),
            },
            result: None,
            running: true,
        }];
        set_msgs(&view, vec![msg(Role::User, "go"), reply], cx);
        view.update(cx, |v, _| v.helper.log("ran read_file".into()));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(shown(cx, "helper-stop-1-0"));
        click(cx, "helper-stop-1-0");
        assert!(view.read_with(cx, |v, _| v.helper.stopped()));
    }

    #[gpui::test]
    fn a_helper_asks_on_its_card_and_waits_for_the_answer(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let mut reply = msg(Role::Assistant, "");
        reply.calls = vec![crate::chat_state::Call {
            call: lmkit_core::openai::ToolCall {
                id: "c".into(),
                name: crate::agent::TOOL.into(),
                arguments: r#"{"task":"look"}"#.into(),
            },
            result: None,
            running: true,
        }];
        set_msgs(&view, vec![msg(Role::User, "go"), reply], cx);
        let watch = view.read_with(cx, |v, _| v.helper.clone());
        let asked = std::thread::spawn({
            let watch = watch.clone();
            move || watch.ask_for_test("run_command")
        });
        while watch.pending().is_none() {}
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(shown(cx, "helper-allow-1-0") && shown(cx, "helper-deny-1-0"));
        click(cx, "helper-allow-1-0");
        assert!(asked.join().unwrap());
        let denied = std::thread::spawn({
            let watch = watch.clone();
            move || watch.ask_for_test("run_command")
        });
        while watch.pending().is_none() {}
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        click(cx, "helper-deny-1-0");
        assert!(!denied.join().unwrap());
    }

    #[gpui::test]
    fn the_model_hands_a_task_to_a_helper_and_gets_its_answer_back(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(|request| {
            let request = compact(request);
            let body = if !request.contains(r#""stream":true"#) {
                r#"{"data":[{"id":"alpha"}]}"#.to_string()
            } else if request.contains(&compact("You help another assistant")) {
                concat!(
                    r#"data: {"choices":[{"delta":{"content":"found it"}}]}"#,
                    "\n\ndata: [DONE]\n\n"
                )
                .to_string()
            } else if request.contains(r#""role":"tool""#) {
                concat!(
                    r#"data: {"choices":[{"delta":{"content":"All done"}}]}"#,
                    "\n\ndata: [DONE]\n\n"
                )
                .to_string()
            } else {
                let call = serde_json::json!({"choices": [{"delta": {"tool_calls": [{
                    "index": 0,
                    "id": "c1",
                    "function": {
                        "name": "run_agent",
                        "arguments": r#"{"task":"look around"}"#,
                    },
                }]}}]});
                format!("data: {call}\n\ndata: [DONE]\n\n")
            };
            (200, body)
        });
        let (view, cx) = open(&sandbox, cx);
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        click(cx, "chat-add");
        click(cx, "chat-tools");
        click(cx, "tool-agents");
        click(cx, "menu-close");
        ask(&view, "go", cx);
        finished(&view, cx);
        // The card's refresh ends once the helper has.
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        assert_eq!(result_of(&view, 1, cx).as_deref(), Some("found it"));
        assert!(
            view.read_with(cx, |v, _| v.state.msgs.last().unwrap().content
                == "All done")
        );
    }

    #[gpui::test]
    fn the_helpers_switch_offers_the_tool_to_the_model(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-add");
        click(cx, "chat-tools");
        click(cx, "tool-agents");
        assert!(shown(cx, "on:tool-agents"));
        click(cx, "menu-close");
        ask(&view, "go", cx);
        assert!(sandbox.requests().last().unwrap().contains("run_agent"));
    }

    #[gpui::test]
    fn a_tool_runs_only_once_allowed_and_its_result_goes_back(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        asks_to_run(&sandbox, "echo from-the-tool", false);
        let (view, cx) = open(&sandbox, cx);
        // Switch on files and shell from the Tools menu.
        click(cx, "chat-add");
        click(cx, "chat-tools");
        click(cx, "tool-shell");
        assert!(shown(cx, "on:tool-shell"));
        click(cx, "menu-close");

        ask(&view, "run it", cx);
        assert!(shown(cx, "call-1-0") && shown(cx, "call-allow-1-0"));
        assert_eq!(result_of(&view, 1, cx), None, "nothing ran yet");
        assert!(sandbox.requests().last().unwrap().contains("run_command"));
        click(cx, "call-allow-1-0");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.state.msgs.len() == 3 && !v.state.busy)
        });
        assert_eq!(result_of(&view, 1, cx).as_deref(), Some("from-the-tool\n"));
        view.read_with(cx, |v, _| {
            assert_eq!(v.state.msgs[2].content, "All done");
            assert_eq!(v.sessions[0].msgs.len(), 3);
        });
        assert!(!shown(cx, "call-allow-1-0"));
        // The whole exchange goes at once.
        click(cx, "chat-delete-2");
        assert!(view.read_with(cx, |v, _| v.state.msgs.is_empty()));
    }

    #[gpui::test]
    fn a_model_with_commands_is_told_to_run_them(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let told = |sandbox: &Sandbox| {
            sandbox
                .requests()
                .iter()
                .any(|r| r.contains("call the tool at once"))
        };
        type_in(&view, "hi", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        assert!(!told(&sandbox), "nothing to run with");
        view.update(cx, |v, _| {
            v.enabled.shell = true;
            v.presets = vec![crate::presets::Preset {
                name: "p".into(),
                system: "Be brief.".into(),
            }];
            v.selected_preset = Some(0);
        });
        type_in(&view, "run it", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        assert!(told(&sandbox));
    }

    #[gpui::test]
    fn what_arrives_before_the_turn_is_known_is_not_lost(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        type_in(&view, "hi", cx);
        view.update(cx, |v, cx| {
            v.send(cx);
            // The first turn's id is 0: this is its reply, ahead of the news.
            let early = ChatEvent::Token {
                turn: 0,
                text: "Early. ".into(),
            };
            v.on_event(early, cx);
        });
        answered(&view, cx);
        view.read_with(cx, |v, _| {
            assert!(v.state.msgs[1].content.starts_with("Early. Hello"));
        });
    }

    #[gpui::test]
    fn always_allow_runs_the_same_command_without_asking_again(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        // The model asks for the same command after every result.
        asks_to_run(&sandbox, "echo again", true);
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, _| v.enabled.shell = true);
        let stopped = |cx: &mut VisualTestContext| {
            settle(cx, |cx| {
                view.read_with(cx, |v, _| v.notice.is_some() && !v.state.busy)
            });
        };
        ask(&view, "run it", cx);
        click(cx, "call-always-1-0");
        // One click, and it runs until the limit on rounds.
        stopped(cx);
        assert_eq!(result_of(&view, 1, cx).as_deref(), Some("again\n"));
        let last = view.read_with(cx, |v, _| v.state.msgs.len() - 1);
        assert_eq!(result_of(&view, last, cx).as_deref(), Some("again\n"));

        // Nothing is run while a message is on its way.
        view.update(cx, |v, cx| {
            v.state.msgs[last].calls[0].result = None;
            v.sending = true;
            v.advance(cx);
            assert!(!v.running());
            v.sending = false;
        });

        // Switched off since: it is asked about again, though others are on.
        view.update(cx, |v, cx| {
            v.enabled.shell = false;
            v.enabled.search = true;
            v.state.msgs[last].calls[0].result = None;
            v.advance(cx);
        });
        cx.run_until_parked();
        assert_eq!(result_of(&view, last, cx), None);

        // Choosing a level takes the permission back.
        view.update(cx, |v, _| v.enabled.shell = true);
        assert!(view.read_with(cx, |v, _| v.allowed.len() == 1));
        click(cx, "chat-add");
        click(cx, "chat-tools");
        click(cx, "approval-Ask");
        assert!(view.read_with(cx, |v, _| v.allowed.is_empty()));
        assert_eq!(result_of(&view, last, cx), None);
    }

    #[test]
    fn the_context_meter_says_of_what() {
        let label = |used, max| {
            Fill {
                model: "m".into(),
                used,
                max,
            }
            .label()
        };
        assert_eq!(label(999, 4000), "Context 999 / 4k · 25%");
        assert_eq!(label(1000, 32_768), "Context 1k / 32.8k · 3%");
    }

    fn stand_in(name: &str) -> crate::mcp::Server {
        crate::mcp::Server {
            name: name.into(),
            from: "LMKit",
            transport: crate::mcp::Transport::Http {
                url: "http://127.0.0.1:1".into(),
                headers: Default::default(),
            },
        }
    }

    #[gpui::test]
    fn the_rail_shows_each_exchange_and_goes_to_it(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let long = "line\n\n".repeat(60);
        let talk = |n: usize| {
            (0..n)
                .flat_map(|i| {
                    [
                        msg(Role::User, &format!("question {i}")),
                        msg(Role::Assistant, &long),
                    ]
                })
                .collect::<Vec<_>>()
        };
        set_msgs(&view, talk(1), cx);
        assert!(!shown(cx, "rail-0"), "nothing to jump between");
        set_msgs(&view, talk(3), cx);
        cx.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(700.)));
        cx.run_until_parked();
        let at = cx.debug_bounds("rail-0").unwrap().center();
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(shown(cx, "rail-card-0"));
        let next = cx.debug_bounds("rail-2").unwrap().center();
        cx.simulate_mouse_move(next, None, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(shown(cx, "rail-card-2") && !shown(cx, "rail-card-0"));
        cx.simulate_mouse_move(at, None, gpui::Modifiers::default());
        cx.run_until_parked();
        let off = gpui::point(at.x + gpui::px(500.), at.y);
        cx.simulate_mouse_move(off, None, gpui::Modifiers::default());
        cx.run_until_parked();
        assert!(!shown(cx, "rail-card-0"));

        let top = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.scroll.offset().y);
        let bottom = top(cx);
        click(cx, "rail-0");
        assert!(top(cx) > bottom, "{:?} {bottom:?}", top(cx));
    }

    #[gpui::test]
    fn token_counts_open_in_sight_from_the_icon_or_the_numbers(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let mut reply = msg(Role::Assistant, &"line\n\n".repeat(60));
        reply.usage = Some(crate::stats::Record {
            prompt_tokens: 100,
            ..Default::default()
        });
        set_msgs(&view, vec![msg(Role::User, "go"), reply], cx);
        cx.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(700.)));
        view.update(cx, |v, cx| {
            v.scroll.scroll_to_bottom();
            cx.notify();
        });
        cx.run_until_parked();
        for way in ["chat-tokens-1", "chat-usage-1"] {
            click(cx, way);
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            let card = cx.debug_bounds("usage-1").unwrap();
            let shown_in = view.read_with(cx, |v, _| v.scroll.bounds());
            assert!(card.bottom() <= shown_in.bottom(), "{card:?} {shown_in:?}");
            click(cx, way);
            assert!(!shown(cx, "usage-1"));
        }
    }

    #[gpui::test]
    fn a_saved_budget_is_offered_as_a_thinking_level(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let base = sandbox.dir.path().join("cli");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            base.join("config.json"),
            r#"{"models":{"alpha":{"thinking_budget":64}}}"#,
        )
        .unwrap();
        view.update(cx, |v, _| v.cli_base = Some(base.clone()));
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        click(cx, "chat-think");
        assert!(shown(cx, "think-Full") && shown(cx, "think-Off"));
        click(cx, "think-Budget");
        assert!(view.read_with(cx, |v, _| v.thinking == Thinking::Budget));
    }

    #[gpui::test]
    fn the_thought_unfolds_under_its_header(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let mut reply = msg(Role::Assistant, "answer");
        reply.thought = "first I weigh it".into();
        reply.usage = Some(crate::stats::Record {
            reasoning_tokens: 4,
            ..Default::default()
        });
        set_msgs(&view, vec![msg(Role::User, "go"), reply], cx);
        assert!(shown(cx, "chat-thought-1"));
        assert!(!shown(cx, "chat-thought-text-1"));
        click(cx, "chat-thought-1");
        assert!(shown(cx, "chat-thought-text-1"));
        click(cx, "chat-thought-1");
        assert!(!shown(cx, "chat-thought-text-1"));
    }

    #[gpui::test]
    fn nothing_sits_below_the_chat_bar(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let chip = cx.debug_bounds("chat-project").unwrap();
        let send = cx.debug_bounds("chat-send").unwrap();
        assert!(chip.bottom() < send.top(), "{chip:?} {send:?}");

        // Its list opens under it; the chip and a click elsewhere close it.
        let picking =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.menu == Some(Menu::Projects));
        click(cx, "chat-project");
        assert!(picking(cx));
        click(cx, "chat-project");
        assert!(!picking(cx));
        click(cx, "chat-project");
        click(cx, "chat-add");
        assert!(!picking(cx));

        // Tools counts the shell and every server that is on.
        view.update(cx, |v, _| {
            v.enabled.shell = true;
            v.enabled.mcp = vec!["a".into(), "b".into()];
            assert_eq!(v.tool_count(), 1, "neither was added");
            v.servers = ["a", "b"].map(stand_in).into();
            assert_eq!(v.tool_count(), 3);
            v.enabled.shell = false;
            v.enabled.mcp.clear();
        });

        // With the side panel open the top bar wraps and stays beside it.
        cx.simulate_resize(gpui::size(gpui::px(1100.), gpui::px(900.)));
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,cpu,4096".into()), &sandbox.state(), cx)
        });
        click(cx, "chat-panel");
        let panel = cx.debug_bounds("side-panel").unwrap();
        for button in ["chat-context", "chat-export", "chat-panel"] {
            let at = cx.debug_bounds(button).unwrap();
            assert!(at.right() <= panel.left(), "{button}: {at:?} {panel:?}");
        }
    }

    #[gpui::test]
    fn a_refused_tool_never_runs(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let marker = sandbox.dir.path().join("ran");
        let command: &'static str =
            Box::leak(format!("touch {}", marker.display()).into_boxed_str());
        asks_to_run(&sandbox, command, false);
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, _| v.enabled.shell = true);
        ask(&view, "run it", cx);
        click(cx, "call-deny-1-0");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.state.msgs.len() == 3 && !v.state.busy)
        });
        assert_eq!(
            result_of(&view, 1, cx).as_deref(),
            Some("The user refused this call.")
        );
        assert!(!marker.exists());
        // Refusing or allowing again changes nothing.
        view.update(cx, |v, cx| {
            v.refuse_call("c1", cx);
            v.run_call("c1", cx);
            v.run_call("nope", cx);
        });
        cx.run_until_parked();
        assert!(!marker.exists());
    }

    #[gpui::test]
    fn auto_runs_without_asking_and_stops_after_some_rounds(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        asks_to_run(&sandbox, "true", true);
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-add");
        click(cx, "chat-tools");
        click(cx, "tool-shell");
        // The dangerous level is drawn as such before it is stepped back from.
        click(cx, "approval-Full auto");
        click(cx, "approval-Auto");
        click(cx, "menu-close");
        type_in(&view, "loop", cx);
        click(cx, "chat-send");
        settle(cx, |cx| view.read_with(cx, |v, _| v.notice.is_some()));
        view.read_with(cx, |v, _| {
            assert!(v.notice.as_ref().unwrap().contains("Stopped after 10"));
            assert_eq!(v.rounds, 10);
            assert_eq!(v.state.msgs.len(), 12);
        });
    }

    #[gpui::test]
    fn the_switches_offer_search_skills_and_servers(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let home = sandbox.env.home.clone();
        let skill = home.join(".lmkit/skills/haiku");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: haiku\ndescription: Write haiku.\n---\n",
        )
        .unwrap();
        std::fs::write(
            home.join(".lmkit/mcp.json"),
            r#"{"mcpServers":{"gone":{"command":"/no/such/server"}}}"#,
        )
        .unwrap();
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, cx| v.set_home(home, cx));
        settle(cx, |cx| view.read_with(cx, |v, _| !v.skills.is_empty()));

        click(cx, "chat-search");
        click(cx, "chat-add");
        click(cx, "chat-skills");
        click(cx, "skill-haiku");
        assert!(shown(cx, "on:skill-haiku"));
        click(cx, "menu-close");
        type_in(&view, "hi", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        let request = compact(&sandbox.requests().pop().unwrap());
        for part in ["web_search", "load_skill", "haiku:Writehaiku."] {
            assert!(request.contains(part), "{part} in {request}");
        }

        // A server that cannot start says why, and can be switched off again.
        click(cx, "chat-add");
        click(cx, "chat-tools");
        click(cx, "mcp-gone");
        settle(cx, |cx| view.read_with(cx, |v, _| v.connecting.is_empty()));
        assert!(view.read_with(cx, |v, _| v.mcp_errors["gone"].contains("cannot start")));
        click(cx, "mcp-gone");
        assert!(view.read_with(cx, |v, _| v.mcp_errors.is_empty()
            && v.enabled.mcp.is_empty()));
        // The choices survive the app.
        let saved = crate::tools::Enabled::load(&sandbox.state());
        assert!(saved.search && saved.skills == ["haiku"]);
        click(cx, "menu-close");
        click(cx, "chat-search");
        assert!(!crate::tools::Enabled::load(&sandbox.state()).search);
    }

    #[gpui::test]
    fn the_panel_splits_a_working_chat_and_follows_the_computer(cx: &mut TestAppContext) {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,cpu,1000".into()), &sandbox.state(), cx)
        });
        let mut reply = msg(Role::Assistant, "answer");
        reply.calls = vec![Call {
            call: ToolCall {
                id: "1".into(),
                name: "read_file".into(),
                arguments: "{}".into(),
            },
            result: Some("contents".into()),
            running: false,
        }];
        reply.usage = Some(crate::stats::Record {
            prompt_tokens: 100,
            completion_tokens: 20,
            cached_tokens: 50,
            first_token_ms: 100,
            total_ms: 1100,
            reasoning_tokens: 5,
            ..Default::default()
        });
        // A preset, a project and a skill, so every part has a size.
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".claude/skills/s")).unwrap();
        std::fs::write(
            home.path().join(".claude/skills/s/SKILL.md"),
            "---\nname: s\n---\n",
        )
        .unwrap();
        std::fs::write(home.path().join("AGENTS.md"), "Be brief.").unwrap();
        view.update(cx, |v, cx| {
            v.set_home(home.path().to_path_buf(), cx);
            v.selected_preset = Some(0);
            v.choose_project(Some(Project::new(home.path().to_path_buf(), "")), cx);
        });
        set_msgs(&view, vec![msg(Role::User, "question"), reply], cx);
        view.update(cx, |v, _| {
            v.enabled.search = true;
            v.enabled.skills = vec!["s".into()];
        });
        click(cx, "chat-panel");
        assert!(shown(cx, "context-Thinking") && shown(cx, "context-Tool results"));
        assert!(shown(cx, "context-Tool catalog"));
        click(cx, "panel-monitor");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        click(cx, "panel-close");
        set_msgs(&view, vec![msg(Role::Assistant, "no numbers")], cx);
        click(cx, "chat-panel");
        click(cx, "panel-monitor");
        assert!(shown(cx, "on:panel-monitor"));
    }

    #[gpui::test]
    fn a_slash_calls_a_skill_and_it_holds_for_the_chat(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        for (name, body) in [("grill-me", "Use \"grilling\"."), ("grilling", "Ask hard.")] {
            let folder = home.path().join(".claude/skills").join(name);
            std::fs::create_dir_all(&folder).unwrap();
            let text = format!("---\nname: {name}\ndescription: d\n---\n{body}\n");
            std::fs::write(folder.join("SKILL.md"), text).unwrap();
        }
        view.update(cx, |v, cx| v.set_home(home.path().to_path_buf(), cx));
        settle(cx, |cx| view.read_with(cx, |v, _| v.skills.len() > 4));
        cx.update(|_, cx| cx.bind_keys(crate::ui::key_bindings()));
        click(cx, "input-Ask anything…");
        type_in(&view, "/gri", cx);
        assert!(shown(cx, "slash-grill-me") && shown(cx, "slash-grilling"));
        cx.simulate_keystrokes("up down tab");
        assert_eq!(draft(&view, cx), "/grill-me ");
        assert!(!shown(cx, "slash-grilling"));
        type_in(&view, "/gri", cx);
        click(cx, "slash-grilling");
        assert_eq!(draft(&view, cx), "/grilling ");
        // Nothing left to complete.
        view.update(cx, |v, cx| v.complete_slash(cx));
        for text in ["/grill me on my plan", "go on"] {
            type_in(&view, text, cx);
            click(cx, "chat-send");
            answered(&view, cx);
            let sent = compact(sandbox.requests().last().unwrap());
            assert!(sent.contains(&compact("Ask hard.")), "{text}: {sent}");
        }
        std::fs::remove_file(home.path().join(".claude/skills/grill-me/SKILL.md")).unwrap();
        type_in(&view, "again", cx);
        click(cx, "chat-send");
        settle(cx, |cx| view.read_with(cx, |v, _| v.state.error.is_some()));
    }

    #[gpui::test]
    fn a_request_carries_the_project_skills_and_saved_settings(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        let project = home.path().join("app");
        std::fs::create_dir_all(project.join(".claude/skills/s")).unwrap();
        std::fs::write(
            project.join(".claude/skills/s/SKILL.md"),
            "---\nname: s\n---\n",
        )
        .unwrap();
        std::fs::write(project.join("AGENTS.md"), "Be brief.").unwrap();
        let base = home.path().join("cli");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(
            base.join("config.json"),
            r#"{"models":{"alpha":{"temperature":0.5,"thinking_budget":64}}}"#,
        )
        .unwrap();
        view.update(cx, |v, cx| {
            v.cli_base = Some(base.clone());
            v.set_home(home.path().to_path_buf(), cx);
            v.enabled.skills = vec!["s".into()];
            v.enabled.shell = true;
            v.selected_preset = Some(0);
            v.thinking = Thinking::Budget;
            v.choose_project(Some(Project::new(project.clone(), "")), cx);
        });
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        cx.run_until_parked();
        assert_eq!(Thinking::Budget.request(), None);
        let budget = view.read_with(cx, |v, cx| v.saved("thinking_budget", cx));
        assert_eq!(budget, Some(64));
        type_in(&view, "hi", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        let sent = compact(sandbox.requests().last().unwrap());
        for part in [
            "\"temperature\":0.5",
            "Be brief.",
            "load_skill",
            "run_command",
        ] {
            assert!(sent.contains(&compact(part)), "{part}: {sent}");
        }
        view.update(cx, |v, _| {
            v.state.msgs[1].usage = Some(crate::stats::Record {
                reasoning_tokens: 7,
                ..Default::default()
            });
        });
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn projects_say_what_they_cannot_do(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        // No home yet: nothing to look through.
        view.update(cx, |v, cx| v.find_projects(cx));
        view.update(cx, |v, cx| v.set_home(home.path().to_path_buf(), cx));
        let folders: Vec<_> = (0..32)
            .map(|n| home.path().join(format!("p{n:02}")))
            .collect();
        for folder in &folders {
            std::fs::create_dir(folder).unwrap();
        }
        let known: serde_json::Map<String, serde_json::Value> = folders
            .iter()
            .map(|f| (f.display().to_string(), serde_json::json!({})))
            .collect();
        let claude = serde_json::json!({"projects": known}).to_string();
        std::fs::write(home.path().join(".claude.json"), claude).unwrap();
        click(cx, "chat-project");
        cx.run_until_parked();
        assert!(shown(cx, "project-more"));
        assert_eq!(view.read_with(cx, |v, _| v.found_projects.len()), 32);

        // The system's folder dialog: cancelled, then answered.
        click(cx, "project-open");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.projects.current.is_none()));
        click(cx, "project-open");
        let outside = tempfile::tempdir().unwrap();
        let picked = outside.path().to_path_buf();
        cx.simulate_path_prompt_response(move |_| Some(vec![picked]));
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |v, _| v.folder()),
            Some(outside.path().into())
        );
        // A folder outside home is shown in full.
        click(cx, "chat-project");
        assert!(shown(cx, "project-0"));

        // A name that is already a file cannot become a folder.
        std::fs::write(home.path().join("taken"), "").unwrap();
        click(cx, "project-new");
        cx.simulate_new_path_selection(|folder| Some(folder.join("taken")));
        cx.run_until_parked();
        let said = view.read_with(cx, |v, _| v.notice.clone()).unwrap();
        assert!(said.starts_with("cannot create "), "{said}");

        // Nothing changes while a reply is written.
        view.update(cx, |v, cx| {
            v.state.busy = true;
            v.choose_project(None, cx);
            v.forget_project(outside.path(), cx);
            assert!(v.projects.current.is_some() && v.projects.list.len() == 1);
            v.state.busy = false;
            // Forgetting another project leaves this chat alone.
            v.forget_project(home.path(), cx);
        });
        // The list cannot be saved over a folder.
        let file = sandbox.state().join("projects.json");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        view.update(cx, |v, cx| v.choose_project(None, cx));
        let said = view.read_with(cx, |v, _| v.notice.clone());
        assert!(said.is_none() || said.unwrap().contains("cannot write"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn the_terminal_answers_bad_requests_and_shows_what_happened(cx: &mut TestAppContext) {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "chat-panel");
        click(cx, "panel-terminal");
        // Nothing typed, nothing connected.
        view.update(cx, |v, cx| {
            let input = v.terminals.host_input.clone();
            input.update(cx, |_, cx| cx.emit(TextInputEvent::Submit));
            v.close_terminal(cx);
        });
        let ask = |arguments: &str| {
            let mut reply = msg(Role::Assistant, "");
            reply.calls = vec![Call {
                call: ToolCall {
                    id: "a".into(),
                    name: "terminal_run".into(),
                    arguments: arguments.into(),
                },
                result: None,
                running: false,
            }];
            vec![msg(Role::User, "go"), reply]
        };
        let result = |cx: &mut VisualTestContext, arguments: &str| {
            set_msgs(&view, ask(arguments), cx);
            view.update(cx, |v, cx| v.run_call("a", cx));
            settle(cx, |cx| {
                view.read_with(cx, |v, _| {
                    v.state
                        .msgs
                        .get(1)
                        .is_some_and(|m| m.calls[0].result.is_some())
                })
            });
            let result = view.read_with(cx, |v, _| v.state.msgs[1].calls[0].result.clone());
            answered(&view, cx);
            result.unwrap()
        };
        assert!(result(cx, r#"{"command":"ls"}"#).contains("no shell session"));

        click(cx, "term-local");
        // A second click while connecting does nothing.
        view.update(cx, |v, cx| v.connect_terminal(None, cx));
        settle(cx, |cx| view.read_with(cx, |v, _| v.session.is_some()));
        let session = view.read_with(cx, |v, _| v.session.clone()).unwrap();
        // The login shell is the machine's: macOS's bash 3.2 cannot mark
        // commands, so go on in a shell that can.
        let shell = ["/bin/zsh -f -i", "/usr/bin/bash --norc --noprofile -i"]
            .into_iter()
            .find(|s| std::path::Path::new(s.split(' ').next().unwrap()).is_file())
            .expect("zsh or bash");
        session.send(format!("exec {shell}\r").as_bytes());
        settle(cx, |_| session.integrate(false).is_ok());
        assert!(result(cx, "nonsense").contains("not JSON"));
        assert!(result(cx, "{}").contains("missing"));

        // With no command of the model's, the screen is what is quoted.
        view.update(cx, |v, cx| {
            v.input.update(cx, |input, cx| input.set_content("see", cx));
            cx.notify();
        });
        session.send(b"echo on-screen\r");
        settle(cx, |_| session.reports().len() == 1);
        click(cx, "term-quote");
        assert!(draft(&view, cx).starts_with("see\n```"));
        assert!(draft(&view, cx).contains("on-screen"));

        // A long output keeps its end.
        let long = "i=0; while [ $i -lt 90 ]; do echo $i; i=$((i+1)); done";
        session.run(long).unwrap();
        settle(cx, |_| session.running().is_none());
        click(cx, "term-quote");
        assert!(draft(&view, cx).contains("… 30 lines above …"));

        // The wheel looks back; typing returns to the end.
        cx.run_until_parked();
        let at = cx.debug_bounds("term-screen").unwrap().center();
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
            ..Default::default()
        });
        view.update(cx, |v, cx| {
            v.opening_shell = true;
            v.connect_terminal(None, cx);
            v.opening_shell = false;
        });
        session.close();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(shown(cx, "term-disconnect"));
        view.update(cx, |v, cx| v.close_terminal(cx));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_quiet_terminal_is_not_redrawn(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let session = crate::term::Term::asleep(None);
        let drawn = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = drawn.clone();
        view.update(cx, |v, cx| v.add_terminal(session.clone(), cx));
        cx.update(|_, cx| {
            let screen = view.read(cx).terminals.open[0].1.clone();
            cx.observe(&screen, move |_, _| count.set(count.get() + 1))
                .detach();
        });
        let tick = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        };
        session.prints("hello");
        tick(cx);
        let settled = drawn.get();
        assert!(settled > 0, "what it prints is drawn");
        tick(cx);
        assert_eq!(drawn.get(), settled, "a quiet terminal draws nothing");
        session.close();
    }

    /// A terminal whose shell is asleep, so a test says what it prints.
    #[cfg(unix)]
    fn opened(
        view: &Entity<ChatView>,
        host: Option<&str>,
        cx: &mut VisualTestContext,
    ) -> Arc<crate::term::Term> {
        let term = crate::term::Term::asleep(host);
        click(cx, "chat-panel");
        click(cx, "panel-terminal");
        view.update(cx, |v, cx| v.add_terminal(term.clone(), cx));
        cx.run_until_parked();
        term
    }

    #[cfg(unix)]
    #[gpui::test]
    fn commands_are_listed_copied_quoted_and_put_back(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let term = opened(&view, Some("me@box"), cx);
        let tool = view.read_with(cx, |v, _| v.terminal_tool()).unwrap();
        assert!(!tool.to_string().contains("in the folder"));
        assert_eq!(
            view.read_with(cx, |v, _| v.remote_host().map(String::from)),
            Some("me@box".into())
        );
        assert!(shown(cx, "term-mark"), "offered, not done unasked");
        term.prints("welcome\r\n");
        click(cx, "term-quote");
        assert!(draft(&view, cx).contains("welcome"));
        click(cx, "term-part-commands");
        assert!(shown(cx, "on:term-part-commands") && !shown(cx, "on:term-part-screen"));
        assert!(!shown(cx, "term-copy-0") && shown(cx, "term-hint"));

        term.prints("\x1b]777;s3;run;ls\x07a\r\nb\r\n\x1b]777;s3;end;0;/srv\x07");
        term.prints("\x1b]777;s3;run;bad\x07\x1b]777;s3;end;4;/srv\x07");
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(!shown(cx, "term-hint"), "commands ran: nothing to say");
        term.prints("\x1b]777;s3;run;sleep 9\x07");
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(shown(cx, "term-running") && !shown(cx, "term-mark"));
        assert!(!shown(cx, "term-hint"), "a command runs: nothing to say");
        let tool = view.read_with(cx, |v, _| v.terminal_tool()).unwrap();
        assert!(tool.to_string().contains("on me@box, in the folder /srv"));
        assert!(shown(cx, "term-out-0") && !shown(cx, "term-out-1"));

        click(cx, "term-copy-0");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.unwrap(), "a\nb\n");
        click(cx, "term-add-0");
        assert!(draft(&view, cx).contains("$ ls\na\nb"));
        click(cx, "term-again-1");
        assert!(shown(cx, "term-screen"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_failed_command_is_explained_from_its_own_output(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let term = opened(&view, Some("me@box"), cx);
        let ran = |name: &str, output: &str, status: u8| {
            term.prints(&format!(
                "\x1b]777;s3;run;{name}\x07{output}\x1b]777;s3;end;{status};/srv\x07"
            ));
        };
        let redraw = |cx: &mut VisualTestContext| {
            view.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        };
        ran("ls", "secret-listing\r\n", 0);
        redraw(cx);
        assert!(!shown(cx, "term-failed"), "nothing failed");

        let long: String = (0..30).map(|n| format!("line {n}\r\n")).collect();
        ran("make", &long, 2);
        redraw(cx);
        assert!(shown(cx, "term-failed"), "offered under the screen");
        click(cx, "term-part-commands");
        assert!(shown(cx, "term-explain-1") && !shown(cx, "term-explain-0"));
        // A long output opens and closes.
        assert!(!shown(cx, "term-more-0"), "a short one has nothing more");
        click(cx, "term-more-1");
        assert!(shown(cx, "on:term-more-1"));
        click(cx, "term-more-1");
        assert!(!shown(cx, "on:term-more-1"));

        click(cx, "term-explain-1");
        settle(cx, |cx| view.read_with(cx, |v, _| !v.sending));
        let asked = view.read_with(cx, |v, _| {
            let user = v.state.msgs.iter().rfind(|m| m.role == Role::User);
            user.map(|m| m.content.clone()).unwrap()
        });
        assert!(
            asked.contains("on me@box") && asked.contains("exit status 2"),
            "{asked}"
        );
        assert!(
            asked.contains("$ make\n") && asked.contains("line 29"),
            "{asked}"
        );
        assert!(!asked.contains("secret-listing"), "{asked}");
        assert!(view.read_with(cx, |v, _| !v.terminals.context_off));

        // From the screen too; a command that then works takes the offer away.
        ran("false", "", 1);
        redraw(cx);
        answered(&view, cx);
        click(cx, "term-part-screen");
        click(cx, "term-failed-explain");
        settle(cx, |cx| view.read_with(cx, |v, _| !v.sending));
        assert!(view.read_with(cx, |v, _| {
            v.state.msgs.iter().any(|m| m.content.contains("$ false"))
        }));
        ran("true", "", 0);
        redraw(cx);
        assert!(!shown(cx, "term-failed"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn several_terminals_stay_open_and_a_dead_one_reconnects(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let first = opened(&view, None, cx);
        assert!(view.read_with(cx, |v, _| v.remote_host().is_none()));
        // A second one: the first goes on.
        click(cx, "term-new");
        assert!(shown(cx, "term-local") && shown(cx, "term-pill-0"));
        let input = view.read_with(cx, |v, _| v.terminals.host_input.clone());
        input.update(cx, |input, cx| {
            input.set_content("me@lmkit-test.invalid", cx);
            cx.emit(TextInputEvent::Submit);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.session.as_ref().is_some_and(|s| s.closed()))
        });
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        assert!(!first.closed() && shown(cx, "on:term-pill-1"));
        // Reconnecting takes the dead one's place.
        click(cx, "term-reconnect");
        settle(cx, |cx| view.read_with(cx, |v, _| !v.opening_shell));
        assert_eq!(view.read_with(cx, |v, _| v.terminals.open.len()), 2);
        click(cx, "term-disconnect");
        assert!(shown(cx, "on:term-pill-0"), "back to the first");
        click(cx, "term-pill-0");

        // The typed host is one click away, until it is forgotten.
        click(cx, "term-new");
        assert!(shown(cx, "term-recent-me@lmkit-test.invalid"));
        click(cx, "term-forget-me@lmkit-test.invalid");
        assert!(!shown(cx, "term-recent-me@lmkit-test.invalid"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn asking_a_shell_to_mark_its_commands_says_what_came_of_it(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let term = opened(&view, None, cx);
        term.prints("me@box's password: ");
        click(cx, "term-mark");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.terminal_error.is_some())
        });
        let error = view.read_with(cx, |v, _| v.terminal_error.clone());
        assert!(error.unwrap().contains("answer from the user"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn the_terminal_takes_typed_text_the_mouse_and_the_wheel(cx: &mut TestAppContext) {
        use gpui::{EntityInputHandler, Modifiers, point, px};
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let term = opened(&view, None, cx);
        let screen = view.read_with(cx, |v, _| v.terminals.open[0].1.clone());
        // What is typed is echoed by the terminal itself.
        cx.simulate_input("hey ~");
        // Escape and arrows go to it too, not to the app.
        cx.simulate_keystrokes("escape left");
        settle(cx, |_| {
            term.with_screen(|s| s.contents()).contains("hey ~^[^[[D")
        });
        settle(cx, |_| term.with_screen(|s| s.contents()).contains("hey ~"));
        cx.update(|window, cx| {
            screen.update(cx, |s, cx| {
                s.replace_and_mark_text_in_range(None, "^", None, window, cx);
                assert_eq!(s.marked_text_range(window, cx), Some(0..1));
                s.unmark_text(window, cx);
                assert_eq!(s.marked_text_range(window, cx), None);
                s.replace_and_mark_text_in_range(None, "^", None, window, cx);
                s.replace_text_in_range(None, "ê", window, cx);
                assert_eq!(s.marked_text_range(window, cx), None);
                assert!(s.text_for_range(0..1, &mut None, window, cx).is_none());
                assert_eq!(
                    s.selected_text_range(false, window, cx).unwrap().range,
                    0..0
                );
                assert!(
                    s.bounds_for_range(0..0, Default::default(), window, cx)
                        .is_some()
                );
                assert!(
                    s.character_index_for_point(Default::default(), window, cx)
                        .is_none()
                );
            })
        });
        settle(cx, |_| term.with_screen(|s| s.contents()).contains("ê"));

        // A plain letter is typed, not copied.
        let count_c = |term: &std::sync::Arc<crate::term::Term>| {
            term.with_screen(|s| s.contents()).matches('c').count()
        };
        let before = count_c(&term);
        cx.simulate_keystrokes("c");
        settle(cx, |_| count_c(&term) > before);

        // Drag over the first letters and copy them.
        let tick = |cx: &mut VisualTestContext| {
            cx.executor()
                .advance_clock(std::time::Duration::from_secs(1));
            cx.run_until_parked();
        };
        tick(cx);
        let corner = cx.debug_bounds("term-screen").unwrap().origin + point(px(12.), px(12.));
        let left = gpui::MouseButton::Left;
        cx.simulate_mouse_move(corner, None, Modifiers::default());
        cx.simulate_mouse_down(corner, left, Modifiers::default());
        cx.simulate_keystrokes("cmd-c");
        assert!(cx.read_from_clipboard().is_none(), "nothing is selected");
        cx.simulate_mouse_move(corner + point(px(0.), px(20.)), left, Modifiers::default());
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
        assert!(copied.starts_with("hey ~"), "{copied}");
        // New output moves the text, so the selection goes.
        term.prints("more");
        tick(cx);
        cx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("old".into())));
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied.unwrap(), "old");

        // Two half lines of the wheel make one; a full-screen program gets
        // arrow keys instead.
        let rows = term.with_screen(crate::term::size).0;
        term.prints(&"line\r\n".repeat(rows as usize + 5));
        let wheel = |cx: &mut VisualTestContext, lines: f32| {
            cx.simulate_event(gpui::ScrollEvent {
                position: corner,
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(16. * lines))),
                ..Default::default()
            });
        };
        let back = || term.with_screen(|s| s.scrollback());
        wheel(cx, 0.5);
        assert_eq!(back(), 0);
        wheel(cx, 0.5);
        assert_eq!(back(), 1);
        wheel(cx, -1.);
        assert_eq!(back(), 0);
        term.prints("\x1b[?1049h");
        wheel(cx, 2.);
        wheel(cx, -1.);
        let echoed = |s: &str| term.with_screen(|v| v.contents()).contains(s);
        settle(cx, |_| echoed("^[[A^[[A^[[B"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn files_are_browsed_read_and_copied(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("Downloads")).unwrap();
        std::fs::create_dir(home.path().join("sub")).unwrap();
        std::fs::write(home.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(home.path().join("up.txt"), "sent").unwrap();
        view.update(cx, |v, cx| v.set_home(home.path().to_path_buf(), cx));
        // With no terminal there is nothing to read.
        view.update(cx, |v, cx| v.open_files(cx));
        let term = opened(&view, None, cx);
        term.prints(&format!("\x1b]777;s3;end;0;{}\x07", home.path().display()));
        let idle = |cx: &mut VisualTestContext| {
            settle(cx, |cx| {
                view.read_with(cx, |v, _| v.terminals.files.busy.is_none())
            });
        };
        click(cx, "term-part-files");
        idle(cx);
        click(cx, "file-a.txt");
        idle(cx);
        click(cx, "file-quote");
        assert!(draft(&view, cx).contains("a.txt\nalpha"));
        click(cx, "file-back");
        click(cx, "get-a.txt");
        idle(cx);
        let saved = std::fs::read_to_string(home.path().join("Downloads/a.txt"));
        assert_eq!(saved.unwrap(), "alpha");

        click(cx, "file-sub/");
        idle(cx);
        // Closing the system's dialog changes nothing; choosing a file sends it.
        click(cx, "files-upload");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        click(cx, "files-upload");
        let up = home.path().join("up.txt");
        cx.simulate_path_prompt_response(move |_| Some(vec![up]));
        cx.run_until_parked();
        idle(cx);
        assert!(shown(cx, "file-up.txt"));
        assert_eq!(
            std::fs::read_to_string(home.path().join("sub/up.txt")).unwrap(),
            "sent"
        );
        let again = vec![home.path().join("up.txt")];
        view.update(cx, |v, cx| v.upload(again, cx));
        idle(cx);
        let said = view.read_with(cx, |v, _| v.terminals.files.said.clone());
        assert!(said.unwrap().unwrap_err().contains("already there"));
        click(cx, "files-refresh");
        idle(cx);
        click(cx, "file-..");
        // One thing at a time; and an answer for a terminal no longer in
        // front is dropped.
        view.update(cx, |v, cx| {
            v.open_files(cx);
            v.show_terminal(None, cx);
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.terminals.files.names.is_empty()));
    }

    #[gpui::test]
    fn menus_say_when_there_is_nothing_to_switch_on(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let library = with_library(&sandbox, &view, cx);
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        library.update(cx, |l, cx| {
            l.info.insert("alpha".into(), engine::Info::default());
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.menu = Some(Menu::Tools);
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.menu = Some(Menu::Skills);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "menu-close"));
        // The settings cannot be saved over a folder.
        let file = sandbox.state().join("tools.json");
        std::fs::create_dir_all(&file).unwrap();
        view.update(cx, |v, cx| v.keep(cx));
        assert!(view.read_with(cx, |v, _| v.state.error.is_some()));
    }

    #[gpui::test]
    fn a_voice_clip_can_be_added_to_what_was_typed_or_fail(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let idle = |cx: &mut VisualTestContext| {
            settle(cx, |cx| view.read_with(cx, |v, _| v.notice.is_none()));
        };
        let clip = sandbox.state().join("clip.wav");
        std::fs::write(&clip, "sound").unwrap();
        type_in(&view, "typed", cx);
        view.update(cx, |v, cx| v.dictate("ear".into(), clip.clone(), cx));
        idle(cx);
        assert!(draft(&view, cx).starts_with("typed "));
        // The listener gets the sound itself, and is not left to think.
        let asked = sandbox.requests().pop().unwrap();
        assert!(asked.contains("c291bmQ="), "{asked}");
        assert!(asked.contains(r#""reasoning_effort": "none""#), "{asked}");

        sandbox.serve(|_| (200, "data: [DONE]\n\n".into()));
        view.update(cx, |v, cx| v.dictate("ear".into(), clip.clone(), cx));
        idle(cx);
        let said = view.read_with(cx, |v, _| v.state.error.clone()).unwrap();
        assert!(said.contains("nothing was heard"), "{said}");

        let file = sandbox.state().join("voice-model");
        std::fs::create_dir_all(&file).unwrap();
        view.update(cx, |v, cx| v.set_voice_model(Some("ear".into()), cx));
        assert!(view.read_with(cx, |v, _| v.notice.is_some()));
    }

    #[gpui::test]
    fn servers_and_calls_that_come_to_nothing_are_let_go(cx: &mut TestAppContext) {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join(".lmkit")).unwrap();
        std::fs::write(
            home.path().join(".lmkit/mcp.json"),
            // `ok` answers the two questions of a connection and nothing more.
            r#"{"mcpServers":{"broken":{"command":"/no/such/server"},"ok":{"command":"sh","args":["-c","while read -r l; do case $l in *initialize*) echo '{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}';; *tools/list*) echo '{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[]}}';; esac; done"]}}}"#,
        )
        .unwrap();
        view.update(cx, |v, cx| {
            v.enabled.mcp = vec!["broken".into()];
            v.set_home(home.path().to_path_buf(), cx);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.mcp_errors.contains_key("broken"))
        });
        view.update(cx, |v, cx| {
            v.connect("unknown", cx);
            v.connect("broken", cx);
            // Asked twice while it starts, then switched off.
            v.connect("broken", cx);
            v.connect("ok", cx);
            v.enabled.mcp.clear();
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.hub.count("ok").is_none()));
        view.update(cx, |v, cx| {
            v.enabled.mcp = vec!["ok".into()];
            v.connect("ok", cx);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| v.hub.count("ok").is_some())
        });
        click(cx, "chat-add");
        click(cx, "chat-tools");

        // A call that fails says so; an answer nobody waits for is dropped.
        let mut reply = msg(Role::Assistant, "");
        reply.calls = vec![Call {
            call: ToolCall {
                id: "a".into(),
                name: "no_such_tool".into(),
                arguments: "{}".into(),
            },
            result: None,
            running: false,
        }];
        set_msgs(&view, vec![msg(Role::User, "go"), reply], cx);
        view.update(cx, |v, cx| {
            v.answer("nobody", "late".into(), cx);
            v.state.busy = true;
            v.advance(cx);
            v.state.busy = false;
            v.run_call("a", cx);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                v.state
                    .msgs
                    .get(1)
                    .is_some_and(|m| m.calls[0].result.is_some())
            })
        });
        let result = view.read_with(cx, |v, _| v.state.msgs[1].calls[0].result.clone());
        assert!(result.unwrap().starts_with("Error:"));
    }

    #[gpui::test]
    fn unreadable_settings_and_a_page_that_cannot_be_saved_are_let_pass(cx: &mut TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.json"), "{broken").unwrap();
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        view.update(cx, |v, _| v.cli_base = Some(dir.path().to_path_buf()));
        assert_eq!(
            view.read_with(cx, |v, cx| v.saved("thinking_budget", cx)),
            None
        );

        // A page no other run of these tests makes.
        let page = format!("<i>{}</i>", dir.path().display());
        let file = crate::preview::save_page(&page).unwrap();
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        set_msgs(
            &view,
            vec![msg(Role::Assistant, &format!("```html\n{page}\n```"))],
            cx,
        );
        click(cx, "code-open-0");
        assert!(cx.cx.opened_url().is_none());
        std::fs::remove_dir(&file).unwrap();

        // A project without a preset: its folder alone is the system prompt.
        view.update(cx, |v, cx| {
            v.cli_base = None;
            // Choosing where one already is changes nothing.
            v.choose_project(None, cx);
            v.choose_project(Some(Project::new(dir.path().to_path_buf(), "")), cx);
        });
        type_in(&view, "hi", cx);
        click(cx, "chat-send");
        answered(&view, cx);
        assert!(compact(sandbox.requests().last().unwrap()).contains("projectfolder"));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_reply_shows_its_calls_tokens_and_reads_aloud(cx: &mut TestAppContext) {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,cpu,1000".into()), &sandbox.state(), cx)
        });
        let call = |name: &str, result: &str| Call {
            call: ToolCall {
                id: "a".into(),
                name: name.into(),
                arguments: r#"{"query":"lille"}"#.into(),
            },
            result: Some(result.into()),
            running: false,
        };
        let mut reply = msg(Role::Assistant, "Here.");
        reply.calls = vec![
            call("web_search", "Title\nhttps://a.example/p\nText"),
            call("read_file", "body"),
        ];
        reply.usage = Some(crate::stats::Record {
            prompt_tokens: 100,
            cached_tokens: 40,
            completion_tokens: 20,
            ..Default::default()
        });
        let msgs = vec![msg(Role::User, "find"), reply];
        set_msgs(&view, msgs.clone(), cx);

        // A call is one line; its pages are in the panel and open from there.
        // The site's icon comes from a stand-in for the icon service.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}/", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n\x89PNG..",
                );
            }
        });
        view.update(cx, |v, _| {
            v.panel.icons_at = Some(at);
            // With a search server of one's own, no one is asked for icons.
            v.enabled.searxng = "http://search.example".into();
        });
        click(cx, "call-open-1-0");
        assert!(shown(cx, "search-phrase") && !shown(cx, "favicon-0"));
        view.update(cx, |v, cx| {
            v.enabled.searxng.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "favicon-0") && shown(cx, "search-count"));
        // A search that failed has a phrase and no count.
        let mut failed = msgs.clone();
        failed[1].calls[0].result = Some("Error: no results".into());
        set_msgs(&view, failed, cx);
        assert!(shown(cx, "search-phrase") && !shown(cx, "search-count"));
        set_msgs(&view, msgs.clone(), cx);
        click(cx, "hit-0");
        assert_eq!(cx.cx.opened_url().as_deref(), Some("https://a.example/p"));
        click(cx, "call-open-1-1");
        assert!(!shown(cx, "hit-0") && shown(cx, "side-panel"));
        set_msgs(&view, Vec::new(), cx);
        assert!(shown(cx, "side-panel"), "a call that is gone says so");
        view.update(cx, |v, cx| v.new_chat(cx));
        cx.run_until_parked();
        assert!(!shown(cx, "side-panel"));

        set_msgs(&view, msgs, cx);
        click(cx, "chat-usage-1");
        assert!(shown(cx, "usage-1"));
        click(cx, "chat-usage-1");
        assert!(!shown(cx, "usage-1"));

        view.update(cx, |v, _| v.voice_program = ("sleep", &["30"]));
        click(cx, "chat-speak-1");
        // `sleep` ignores its input: the voice is still at it.
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.speech.is_some()));
        click(cx, "chat-speak-1");
        assert!(view.read_with(cx, |v, _| v.speech.is_none()));
        view.update(cx, |v, cx| {
            v.voice_program = ("true", &[]);
            v.read_aloud(1, cx);
            v.read_aloud(9, cx);
            assert!(v.speech.is_none());
            v.read_aloud(1, cx);
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.speech.is_none()));
        view.update(cx, |v, cx| {
            v.voice_program = ("/no/such/voice", &[]);
            v.read_aloud(1, cx);
        });
        assert!(view.read_with(cx, |v, _| v.notice.is_some()));

        click(cx, "chat-add");
        click(cx, "chat-attach");
        assert!(view.read_with(cx, |v, _| v.menu.is_none()));
        cx.simulate_path_prompt_response(|_| None);
    }

    #[test]
    fn thinking_menu_picks_a_level() {
        assert_eq!(Thinking::Off.request(), Some(false));
        assert_eq!(Thinking::Full.request(), Some(true));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn what_is_not_there_is_not_shown_and_a_quiet_shell_is_let_be(cx: &mut TestAppContext) {
        use crate::chat_state::Call;
        use lmkit_core::openai::ToolCall;
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,cpu,1000".into()), &sandbox.state(), cx)
        });
        let mut reply = msg(Role::Assistant, "");
        reply.calls = vec![Call {
            call: ToolCall {
                id: "a".into(),
                name: "write_file".into(),
                arguments: "{}".into(),
            },
            result: None,
            running: false,
        }];
        reply.usage = Some(crate::stats::Record {
            prompt_tokens: 100,
            ..Default::default()
        });
        set_msgs(&view, vec![msg(Role::User, "go"), reply], cx);
        assert!(shown(cx, "status-1-0-wants to run"));
        // Tool calls are switched on and off on the bar itself.
        assert!(!shown(cx, "on:chip-tools"));
        click(cx, "chip-tools");
        assert!(shown(cx, "on:chip-tools"));
        assert!(crate::tools::Enabled::load(&sandbox.state()).shell);
        view.read_with(cx, |v, cx| {
            let offered = v.offered(cx);
            assert!(
                offered
                    .iter()
                    .any(|t| t["function"]["name"] == "run_command")
            );
        });
        click(cx, "chip-tools");
        assert!(!crate::tools::Enabled::load(&sandbox.state()).shell);
        // MCP and skills are one click away with nothing switched on.
        for (chip, menu) in [("chip-mcp", Menu::Mcp), ("chip-skills", Menu::Skills)] {
            click(cx, chip);
            assert!(view.read_with(cx, |v, _| v.menu == Some(menu)));
            click(cx, chip);
        }
        view.update(cx, |v, cx| {
            v.servers.clear();
            cx.notify();
        });
        click(cx, "chip-mcp");
        click(cx, "menu-close");
        click(cx, "chat-panel");
        assert!(!shown(cx, "context-cached"), "nothing came from the cache");
    }

    #[gpui::test]
    fn nothing_new_is_asked_while_one_leaves_and_tools_need_a_model_that_takes_them(
        cx: &mut TestAppContext,
    ) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        let library = with_library(&sandbox, &view, cx);
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        view.update(cx, |v, cx| {
            v.enabled.search = true;
            assert!(!v.offered(cx).is_empty());
        });
        library.update(cx, |l, _| {
            l.info.insert(
                "alpha".into(),
                crate::engine::Info {
                    context: None,
                    tools: false,
                    thinking: false,
                    vision: false,
                    audio: false,
                    ..Default::default()
                },
            );
        });
        // The MCP menu says why switching a server on would do nothing.
        click(cx, "chip-mcp");
        click(cx, "menu-close");
        type_in(&view, "hi", cx);
        view.update(cx, |v, cx| {
            assert!(v.offered(cx).is_empty());
            v.sending = true;
            v.send(cx);
            v.start("hi".into(), Turn::Draft, cx);
            assert!(v.state.msgs.is_empty() && !v.state.busy);
            v.sending = false;
            // A turn that goes on after a tool leaves the draft's files alone:
            // this one is missing, so reading it would fail the turn.
            v.pending = vec![crate::attach::Attachment::new("/nowhere/a.txt".into())];
            v.start(String::new(), Turn::Resume, cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |v, _| {
            assert_eq!(v.state.error, None);
            assert_eq!(v.pending.len(), 1);
        });
    }

    #[test]
    fn starters_take_one_of_each_row_and_every_one_can_show() {
        assert_eq!(starters(0), [0, 1, 2, 3].map(|row| STARTERS[row][0]));
        let last = 6u64.pow(4) - 1;
        assert_eq!(starters(last), [0, 1, 2, 3].map(|row| STARTERS[row][5]));
        assert_eq!(starters(1 + 6 * 2)[0], STARTERS[0][1]);
        assert_eq!(starters(1 + 6 * 2)[1], STARTERS[1][2]);
        assert!(now_seed() > 0);
    }

    #[test]
    fn small_decisions_of_the_transcript() {
        assert_eq!(fitted_height(1360., 500.), 250.);
        assert_eq!(fitted_height(340., 500.), 500.);
        assert_eq!(block_id(2, 3), 2003);
        assert!(speaking_at(Some(1), 1) && !speaking_at(Some(2), 1) && !speaking_at(None, 1));
        assert!(opens_below(Some(1), 1, 2));
        assert!(!opens_below(Some(0), 0, 2) && !opens_below(None, 1, 2));
        assert!(thought(1) && !thought(0));
        assert_eq!(spent(5, 7), 12);
        assert_eq!((on(0).as_str(), on(2).as_str()), ("off", "2 on"));
        assert!(asked_twice(
            [Role::User, Role::Assistant, Role::User].iter()
        ));
        assert!(!asked_twice([Role::User, Role::Assistant].iter()));
        assert!(!asked_twice([].iter()));
        assert!(thinking_kind(Thinking::Off) == Kind::Plain);
        assert!(thinking_kind(Thinking::Full) == Kind::Tinted);
    }

    #[gpui::test]
    fn deleting_an_exchange_takes_all_its_replies(cx: &mut TestAppContext) {
        let view = cx.new(|cx| ChatView::with_cmds(Err("unset".into()), cx));
        view.update(cx, |v, cx| {
            v.state.msgs = [Role::User, Role::Assistant, Role::Assistant, Role::User]
                .into_iter()
                .enumerate()
                .map(|(i, role)| ChatMsg::new(role, i.to_string()))
                .collect();
            v.delete_exchange(1, cx);
        });
        view.read_with(cx, |v, _| {
            let left: Vec<&str> = v.state.msgs.iter().map(|m| m.content.as_str()).collect();
            assert_eq!(left, ["3"]);
        });
    }
}
