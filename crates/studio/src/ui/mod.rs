//! GPUI application shell: window, tab bar, theme and single-instance lock.

mod brands;
pub mod chat;
pub mod discover;
pub mod emitter;
pub mod integrate;
pub mod logs;
pub mod menubar;
pub mod models;
pub mod params;
pub mod popover;
pub mod server;
pub mod settings;
pub mod storage;
pub mod system;
#[cfg(test)]
#[cfg(unix)]
pub(crate) mod testing;
pub mod text_input;
pub mod theme;
#[cfg(target_os = "macos")]
mod tray;
pub mod widgets;

use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{
    App, AsyncApp, Bounds, Context, Entity, FocusHandle, FontWeight, Global, KeyBinding,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, actions, div, point,
    prelude::*, px, size,
};

use crate::chat::ChatCmds;
use crate::ui::chat::ChatView;
use crate::ui::discover::DiscoverView;
use crate::ui::integrate::IntegrateView;
use crate::ui::models::ModelsView;
use crate::ui::server::{Page, ServerView};
use crate::ui::settings::SettingsView;
use crate::{ModelCmds, ServerCmds, catalog};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Server,
    Network,
    Logs,
    Chat,
    Models,
    Downloads,
    Integrations,
    Settings,
}

/// Sidebar entries: group heading (on its first entry), label, icon, tab.
const TABS: [(Option<&str>, &str, &str, Tab); 8] = [
    (Some("SERVER"), "Status", "gauge", Tab::Server),
    (None, "Server", "server", Tab::Network),
    (None, "Logs", "logs", Tab::Logs),
    (Some("WORKSPACE"), "Chat", "chat", Tab::Chat),
    (None, "Models", "cube", Tab::Models),
    (None, "Downloads", "download", Tab::Downloads),
    (None, "Integrations", "plug", Tab::Integrations),
    (Some("APP"), "Settings", "sliders", Tab::Settings),
];

/// The spec (`id,backend`) the running server last loaded for us.
#[derive(Default)]
pub struct ActiveModel(pub Option<String>);

impl Global for ActiveModel {}

/// Where the installed models came from, for their full names.
#[derive(Default)]
pub struct Sources(pub crate::sources::Map);

impl Global for Sources {}

pub fn sources(cx: &App) -> crate::sources::Map {
    cx.try_global::<Sources>()
        .map(|s| s.0.clone())
        .unwrap_or_default()
}

/// `org/id` of an installed model.
pub fn model_name(id: &str, cx: &App) -> String {
    crate::sources::name(&sources(cx), id)
}

pub fn active_model(cx: &App) -> Option<String> {
    cx.try_global::<ActiveModel>().and_then(|a| a.0.clone())
}

pub fn set_active_model(spec: Option<String>, state_dir: &Path, cx: &mut App) {
    if active_model(cx) == spec {
        return;
    }
    crate::engine::write_active(state_dir, spec.as_deref());
    cx.set_global(ActiveModel(spec));
    cx.refresh_windows();
}

actions!(
    studio,
    [
        Tab1,
        Tab2,
        Tab3,
        Tab4,
        PrevTab,
        NextTab,
        FirstTab,
        LastTab,
        NewChat,
        FocusInput,
        CancelChat,
        Tab5,
        ManageServers,
    ]
);

/// Exclusive lock on `state_dir/studio.lock`; `None` when another instance
/// already holds it.
pub fn acquire(dir: &Path) -> Option<File> {
    std::fs::create_dir_all(dir).ok()?;
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(dir.join("studio.lock"))
        .ok()?;
    file.try_lock().ok()?;
    Some(file)
}

/// Everything the views read from the process environment, resolved once so
/// tests can point the whole app at temporary directories and local servers.
#[derive(Clone)]
pub struct Env {
    pub state_dir: Result<PathBuf, String>,
    pub bin_env: Option<String>,
    pub model_env: Option<String>,
    pub home: PathBuf,
    pub cwd: PathBuf,
    /// Base URL of the model catalog.
    pub catalog_api: String,
    /// Where the CLI keeps partial downloads.
    pub cli_base: Option<PathBuf>,
}

impl Env {
    pub fn live() -> Self {
        let cwd = std::env::current_dir().unwrap_or_default();
        Self {
            state_dir: lmkit_core::supervisor::state_dir(),
            bin_env: std::env::var("LITERT_LM_BIN").ok(),
            model_env: std::env::var("LITERT_LM_MODEL").ok(),
            home: crate::home_dir(|name| std::env::var_os(name), &cwd),
            cwd,
            catalog_api: catalog::API.into(),
            cli_base: catalog::cli_base(),
        }
    }

    pub fn server_cmds(&self) -> Result<ServerCmds, String> {
        Ok(ServerCmds {
            state_dir: self.state_dir.clone()?,
            bin_env: self.bin_env.clone(),
            home: self.home.clone(),
            cwd: self.cwd.clone(),
        })
    }

    pub fn model_cmds(&self) -> Result<ModelCmds, String> {
        Ok(ModelCmds {
            state_dir: self.state_dir.clone()?,
            bin_env: self.bin_env.clone(),
            home: self.home.clone(),
            cwd: self.cwd.clone(),
        })
    }

    pub fn chat_cmds(&self) -> Result<ChatCmds, String> {
        Ok(ChatCmds {
            state_dir: self.state_dir.clone()?,
            env_model: self.model_env.clone(),
        })
    }
}

pub struct Shell {
    env: Env,
    pub tab: Tab,
    pub server: Entity<ServerView>,
    pub chat: Entity<ChatView>,
    pub models: Entity<ModelsView>,
    pub discover: Entity<DiscoverView>,
    pub integrate: Entity<IntegrateView>,
    pub settings: Entity<SettingsView>,
    focus: FocusHandle,
    polling: bool,
}

impl Shell {
    pub fn new(env: Env, cx: &mut Context<Self>) -> Self {
        let models = cx.new(|cx| ModelsView::from_cmds(env.model_cmds(), cx));
        let chat = cx.new(|cx| ChatView::with_cmds(env.chat_cmds(), cx));
        chat.update(cx, |chat, cx| {
            chat.cli_base = env.cli_base.clone();
            chat.set_home(env.home.clone(), cx);
            chat.attach_library(models.clone(), cx);
        });
        let params = cx.new(|cx| params::ParamsView::new(env.cli_base.clone(), models.clone(), cx));
        let server = cx.new(|cx| ServerView::build(env.server_cmds(), cx));
        chat.update(cx, |chat, _| chat.params = Some(params.clone()));
        server.update(cx, |view, _| view.params = Some(params));
        let discover = cx.new(|cx| DiscoverView::new(env.clone(), cx));
        discover.update(cx, |view, cx| view.attach_library(models.clone(), cx));
        cx.observe(&models, |_, _, cx| cx.notify()).detach();
        let settings = cx.new(|cx| SettingsView::from_state_dir(env.state_dir.clone(), cx));
        let mcp = cx.new(|cx| crate::ui::chat::McpView::new(chat.clone(), cx));
        let disk =
            cx.new(|_| storage::StorageView::new(env.state_dir.clone().ok(), env.cli_base.clone()));
        settings.update(cx, |view, _| {
            view.mcp = Some(mcp);
            view.storage = Some(disk);
        });
        // Asked for from the menu bar before this window existed.
        let tab = cx.try_global::<Wanted>().map_or(Tab::Server, |w| w.0);
        if cx.has_global::<Wanted>() {
            cx.remove_global::<Wanted>();
        }
        Self {
            tab,
            server,
            chat,
            models,
            discover,
            integrate: cx.new(|_| IntegrateView::new(env.server_cmds())),
            settings,
            env,
            focus: cx.focus_handle(),
            polling: false,
        }
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Logs {
            let log = self.server.read(cx).log.clone();
            log.update(cx, |log, cx| log.refresh(cx));
        }
        if matches!(tab, Tab::Server | Tab::Network) {
            self.server.update(cx, |server, cx| {
                server.page = if tab == Tab::Network {
                    Page::Server
                } else {
                    Page::Status
                };
                server.refresh(cx);
            });
        }
        if tab == Tab::Settings {
            // Servers added elsewhere since.
            self.chat.update(cx, |chat, cx| chat.look_around(cx));
        }
        // Network: only once a window polls, never in headless tests.
        if tab == Tab::Downloads && self.polling {
            self.discover.update(cx, |view, cx| view.scan(cx));
        }
        if matches!(tab, Tab::Models | Tab::Downloads) {
            self.models.update(cx, |models, cx| models.refresh(cx));
        }
        cx.notify();
    }

    /// Kick off background polling and initial loads (called once the
    /// window exists, never in headless tests).
    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        self.polling = true;
        if let Ok(dir) = &self.env.state_dir {
            cx.set_global(ActiveModel(crate::engine::read_active(dir)));
        }
        self.server.update(cx, |server, cx| {
            server.refresh(cx);
            server.start_polling(cx);
            // Opening the window again must not start a server stopped since.
            if !cx.has_global::<Opened>() {
                server.start_if_wanted(cx);
            }
        });
        cx.set_global(Opened);
        self.chat.update(cx, |chat, cx| {
            chat.start_consumer(cx);
        });
        self.models.update(cx, |models, cx| models.refresh(cx));
        self.settings.update(cx, |settings, cx| settings.load(cx));
    }

    fn on_new_chat(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.set_tab(Tab::Chat, cx);
        self.chat.update(cx, |chat, cx| chat.new_chat(cx));
    }

    fn step_tab(&mut self, delta: isize, cx: &mut Context<Self>) {
        let idx = TABS
            .iter()
            .position(|(.., tab)| *tab == self.tab)
            .unwrap_or(0) as isize;
        let len = TABS.len() as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        self.set_tab(TABS[next].3, cx);
    }
}

impl Shell {
    fn sidebar(&self, theme: &theme::Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.server.read(cx).status.clone();
        let running = status.as_ref().is_some_and(|s| s.running);
        let endpoint = status.map(|s| format!("{}:{}", s.host, s.port));
        let mut nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(212.))
            .h_full()
            .px_3()
            // Room for the traffic lights of the transparent titlebar.
            .pt(px(44.))
            .pb_3()
            .gap_0p5()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pb_2()
                    .child(gpui::img(widgets::APP_ICON).size(px(30.)))
                    .child(div().font_weight(FontWeight::BOLD).child("LMKit Studio")),
            );
        for (group, label, icon, tab) in TABS {
            let active = self.tab == tab;
            let fg = if active { theme.on_accent } else { theme.fg };
            if let Some(group) = group {
                nav = nav.child(
                    div()
                        .px_2()
                        .pt_4()
                        .pb_1()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.muted)
                        .child(group),
                );
            }
            nav =
                nav.child(
                    div()
                        .id(label)
                        .debug_selector(move || format!("nav-{label}"))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1p5()
                        .rounded_lg()
                        .text_sm()
                        .text_color(fg)
                        .cursor_pointer()
                        .map(|this| {
                            if active {
                                this.bg(theme.accent).font_weight(FontWeight::SEMIBOLD)
                            } else {
                                this.hover(|s| s.bg(theme.hover))
                            }
                        })
                        .child(widgets::icon(
                            icon,
                            17.,
                            if active {
                                theme.on_accent
                            } else {
                                theme.accent
                            },
                        ))
                        .child(label)
                        .children(widgets::mark(active, format!("on:nav-{label}")))
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.set_tab(tab, cx)
                        })),
                );
        }
        let modes = [
            (theme::Mode::System, "monitor", "theme-system"),
            (theme::Mode::Light, "sun", "theme-light"),
            (theme::Mode::Dark, "moon", "theme-dark"),
        ];
        nav.child(div().flex_1())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .pb_2()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(div().size(px(8.)).rounded_full().bg(if running {
                        theme.ok
                    } else {
                        theme.muted
                    }))
                    .child(match (running, endpoint) {
                        (true, Some(endpoint)) => endpoint,
                        _ => "Server stopped".into(),
                    }),
            )
            .child(
                widgets::segmented(theme)
                    .justify_around()
                    .children(modes.map(|(mode, icon, id)| {
                        widgets::segment(
                            id,
                            icon,
                            "",
                            theme::mode() == mode,
                            theme,
                            cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                let dir = this.env.state_dir.clone().ok();
                                theme::set_mode(mode, dir.as_deref(), cx);
                                cx.notify();
                            }),
                        )
                    })),
            )
    }

    fn logs_page(&self, theme: &theme::Theme, cx: &App) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .size_full()
            .p_6()
            .pt(px(36.))
            .text_color(theme.fg)
            .child(widgets::page_title("Logs"))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(self.server.read(cx).log.clone()),
            )
            .into_any_element()
    }
}

impl gpui::Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme::Theme::new(cx);
        div()
            .id("shell")
            .key_context("studio")
            .track_focus(&self.focus)
            .relative()
            .flex()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.fg)
            .on_action(cx.listener(|this, _: &Tab1, _w, cx| this.set_tab(Tab::Server, cx)))
            .on_action(cx.listener(|this, _: &Tab2, _w, cx| this.set_tab(Tab::Chat, cx)))
            .on_action(cx.listener(|this, _: &Tab3, _w, cx| this.set_tab(Tab::Models, cx)))
            .on_action(cx.listener(|this, _: &Tab4, _w, cx| this.set_tab(Tab::Settings, cx)))
            .on_action(cx.listener(|this, _: &NewChat, _w, cx| this.on_new_chat(_w, cx)))
            .on_action(cx.listener(|this, _: &PrevTab, _w, cx| this.step_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &NextTab, _w, cx| this.step_tab(1, cx)))
            .on_action(cx.listener(|this, _: &FirstTab, _w, cx| this.set_tab(Tab::Server, cx)))
            .on_action(cx.listener(|this, _: &LastTab, _w, cx| this.set_tab(Tab::Settings, cx)))
            .on_action(cx.listener(|this, _: &ManageServers, _w, cx| {
                this.settings
                    .update(cx, |view, _| view.part = settings::Part::Servers);
                this.set_tab(Tab::Settings, cx)
            }))
            .on_action(cx.listener(|this, _: &CancelChat, _w, cx| {
                this.chat.update(cx, |chat, cx| chat.escape(cx));
            }))
            .on_action(cx.listener(|this, _: &FocusInput, window, cx| {
                this.set_tab(Tab::Chat, cx);
                this.chat
                    .update(cx, |chat, cx| chat.focus_input(window, cx));
            }))
            .on_action(cx.listener(|this, _: &Tab5, _w, cx| this.set_tab(Tab::Logs, cx)))
            .child(self.sidebar(&theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(match self.tab {
                        Tab::Server | Tab::Network => self.server.clone().into_any_element(),
                        Tab::Logs => self.logs_page(&theme, cx),
                        Tab::Chat => self.chat.clone().into_any_element(),
                        Tab::Models => self.models.clone().into_any_element(),
                        Tab::Downloads => self.discover.clone().into_any_element(),
                        Tab::Integrations => self.integrate.clone().into_any_element(),
                        Tab::Settings => self.settings.clone().into_any_element(),
                    }),
            )
            // The title bar is drawn by the app, so it has to answer the
            // double click that fills the screen.
            .child(
                div()
                    .id("title-bar")
                    .debug_selector(|| "title-bar".to_string())
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(30.))
                    .on_click(|event: &gpui::ClickEvent, window, _| {
                        if event.click_count() == 2 {
                            window.titlebar_double_click();
                        }
                    }),
            )
    }
}

// `KeyBinding::new` parses static bindings without an OS, so the
// `secondary-` alias is not accepted there; spell out cmd on macOS and ctrl
// elsewhere.
#[cfg(target_os = "macos")]
macro_rules! secondary {
    ($key:literal, $action:expr, $context:expr) => {
        KeyBinding::new(concat!("cmd-", $key), $action, $context)
    };
}
#[cfg(not(target_os = "macos"))]
macro_rules! secondary {
    ($key:literal, $action:expr, $context:expr) => {
        KeyBinding::new(concat!("ctrl-", $key), $action, $context)
    };
}

/// Every shortcut of the app; the `TextInput` ones apply inside a field.
pub fn key_bindings() -> Vec<KeyBinding> {
    vec![
        secondary!("1", Tab1, None),
        secondary!("2", Tab2, None),
        secondary!("3", Tab3, None),
        secondary!("4", Tab4, None),
        secondary!("5", Tab5, None),
        secondary!("n", NewChat, None),
        secondary!("k", FocusInput, None),
        KeyBinding::new("escape", CancelChat, None),
        // A terminal with the keyboard gets these keys itself.
        KeyBinding::new("escape", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("left", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("right", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("home", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("end", gpui::NoAction, Some("Terminal")),
        KeyBinding::new("left", PrevTab, None),
        KeyBinding::new("right", NextTab, None),
        KeyBinding::new("home", FirstTab, None),
        KeyBinding::new("end", LastTab, None),
        KeyBinding::new("enter", text_input::Send, Some("TextInput")),
        KeyBinding::new("tab", text_input::Complete, Some("TextInput")),
        KeyBinding::new("up", text_input::Older, Some("TextInput")),
        KeyBinding::new("down", text_input::Newer, Some("TextInput")),
        // Ctrl-I is Tab to a shell, so it takes Shift as well off macOS.
        KeyBinding::new(chat::BAR_KEY, chat::ToggleBar, None),
        KeyBinding::new("escape", chat::LeaveBar, Some("CommandBar")),
        KeyBinding::new("shift-enter", text_input::InsertNewline, Some("TextInput")),
        KeyBinding::new("backspace", text_input::Backspace, Some("TextInput")),
        KeyBinding::new("delete", text_input::Delete, Some("TextInput")),
        KeyBinding::new("left", text_input::Left, Some("TextInput")),
        KeyBinding::new("right", text_input::Right, Some("TextInput")),
        KeyBinding::new("shift-left", text_input::SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", text_input::SelectRight, Some("TextInput")),
        secondary!("a", text_input::SelectAll, Some("TextInput")),
        secondary!("v", text_input::Paste, Some("TextInput")),
        secondary!("c", text_input::Copy, Some("TextInput")),
        secondary!("x", text_input::Cut, Some("TextInput")),
        KeyBinding::new("home", text_input::Home, Some("TextInput")),
        KeyBinding::new("end", text_input::End, Some("TextInput")),
    ]
}

fn window_options(cx: &App) -> WindowOptions {
    // All the room the screen gives, without covering the menu bar or dock.
    let bounds = cx
        .primary_display()
        .map(|display| display.visible_bounds())
        .unwrap_or(Bounds::centered(None, size(px(1100.), px(760.)), cx));
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("LMKit Studio".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(14.), px(14.))),
        }),
        window_min_size: Some(size(px(820.), px(560.))),
        ..Default::default()
    }
}

/// Bind the shortcuts, open the window and start polling; quit after
/// `quit_after` when one is given.
pub fn launch(env: Env, quit_after: Option<Duration>, cx: &mut App) {
    cx.bind_keys(key_bindings());
    open_studio(env, cx);
    let Some(after) = quit_after else { return };
    let timer = cx.background_executor().timer(after);
    cx.spawn(async move |cx| {
        timer.await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Bring the window forward, or open one if it was closed.
pub fn show_window(env: &Env, cx: &mut App) {
    cx.activate(true);
    // Not the menu bar panel, which is a window too.
    match cx.windows().iter().find_map(|w| w.downcast::<Shell>()) {
        Some(window) => {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        }
        None => open_studio(env.clone(), cx),
    }
}

/// Bring the window forward on `tab`, opening it if it was closed.
pub fn show_at(env: &Env, tab: Tab, cx: &mut App) {
    cx.set_global(Wanted(tab));
    show_window(env, cx);
    let shell = cx.windows().into_iter().find_map(|w| w.downcast::<Shell>());
    if let Some(shell) = shell {
        let _ = shell.update(cx, |shell, _, cx| shell.set_tab(tab, cx));
    }
}

/// The page asked for before there was a window to show it.
struct Wanted(Tab);

impl Global for Wanted {}

/// What a click on the Dock icon does.
fn reopener(env: Env) -> impl FnMut(&mut App) {
    move |cx| show_window(&env, cx)
}

fn open_studio(env: Env, cx: &mut App) {
    let options = window_options(cx);
    let opening = cx.open_window(options, |window, cx| {
        window
            .observe_window_appearance(|window, _| window.refresh())
            .detach();
        cx.new(|cx| Shell::new(env, cx))
    });
    cx.spawn(async move |cx| started(opening.await.map_err(Into::into), cx))
        .detach();
    cx.activate(true);
}

/// Set once the app has had its first window.
struct Opened;

impl Global for Opened {}

/// Start polling in the new window, or say why there is none.
fn started(
    window: Result<WindowHandle<Shell>, Box<dyn std::error::Error + Send + Sync>>,
    cx: &mut AsyncApp,
) {
    match window {
        Ok(window) => {
            let _ = window.update(cx, |shell, window, cx| {
                shell.start_polling(cx);
                window.focus(&shell.focus, cx);
            });
        }
        Err(e) => eprintln!("lmkit-studio: cannot open a window: {e}"),
    }
}

/// Run the desktop app. A second launch exits quietly when the lock is held.
/// `LMKIT_STUDIO_QUIT_MS` closes it again after that long (launch smoke test).
pub fn run() {
    let env = Env::live();
    let dir = match &env.state_dir {
        Ok(dir) => dir.clone(),
        Err(e) => {
            eprintln!("lmkit-studio: {e}");
            return;
        }
    };
    let Some(_lock) = acquire(&dir) else {
        // Another instance is already running.
        return;
    };
    theme::load_mode(&dir);
    let quit_after = std::env::var("LMKIT_STUDIO_QUIT_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map(Duration::from_millis);
    let app = gpui_platform::application().with_assets(widgets::Assets);
    // macOS keeps the app running without a window; the Dock brings one back.
    let reopened = env.clone();
    app.on_reopen(reopener(reopened));
    app.run(move |cx: &mut App| {
        #[cfg(target_os = "macos")]
        tray::install(env.clone(), cx);
        launch(env, quit_after, cx)
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_lock_fails() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire(dir.path());
        assert!(first.is_some());
        assert!(acquire(dir.path()).is_none());
        // Unlock, not just close: another test's child holds a copy of the
        // descriptor between fork and exec.
        first.unwrap().unlock().unwrap();
        assert!(acquire(dir.path()).is_some());
    }

    #[test]
    fn a_lock_needs_a_usable_directory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(acquire(&file).is_none());
        std::fs::create_dir(dir.path().join("studio.lock")).unwrap();
        assert!(acquire(dir.path()).is_none());
    }

    #[test]
    fn env_without_a_state_dir_gives_no_commands() {
        let env = Env {
            state_dir: Err("no home".into()),
            ..Env::live()
        };
        assert!(env.server_cmds().is_err());
        assert!(env.model_cmds().is_err());
        assert!(env.chat_cmds().is_err());
    }
}

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[gpui::test]
    fn the_window_has_its_frame(cx: &mut gpui::TestAppContext) {
        let options = cx.update(|cx| window_options(cx));
        assert!(matches!(
            options.window_bounds,
            Some(WindowBounds::Windowed(_))
        ));
        assert_eq!(options.titlebar.unwrap().title.unwrap(), "LMKit Studio");
        assert_eq!(options.window_min_size, Some(size(px(820.), px(560.))));
    }

    #[gpui::test]
    fn opening_a_page_loads_what_it_shows(cx: &mut gpui::TestAppContext) {
        let _guard = theme::mode_lock();
        let sandbox = Sandbox::new();
        let (shell, cx) = open(&sandbox, cx);
        click(cx, "theme-light");
        assert!(shown(cx, "on:theme-light") && !shown(cx, "on:theme-dark"));
        click(cx, "theme-system");

        let log = lmkit_core::supervisor::log_file(&sandbox.state());
        std::fs::write(log, "ready\n").unwrap();
        let page = |cx: &mut gpui::VisualTestContext, tab| {
            shell.update(cx, |s, cx| s.set_tab(tab, cx));
            cx.run_until_parked();
        };
        let logged = |cx: &mut gpui::VisualTestContext| {
            shell.read_with(cx, |s, cx| s.server.read(cx).log.read(cx).raw.clone())
        };
        let server_page =
            |cx: &mut gpui::VisualTestContext| shell.read_with(cx, |s, cx| s.server.read(cx).page);
        let listed = || sandbox.argv().matches("list").count();

        page(cx, Tab::Settings);
        assert_eq!((logged(cx).as_str(), listed()), ("", 0));
        page(cx, Tab::Network);
        assert!(server_page(cx) == Page::Server);
        page(cx, Tab::Server);
        assert!(server_page(cx) == Page::Status);
        page(cx, Tab::Logs);
        assert_eq!(logged(cx), "ready");
        // Without polling nothing goes to the network.
        shell.update(cx, |s, cx| {
            s.set_tab(Tab::Downloads, cx);
            assert!(!s.discover.read(cx).scanning());
        });
        page(cx, Tab::Models);
        settle(cx, |_| listed() > 0);
    }

    #[gpui::test]
    fn settings_finds_the_servers_added_elsewhere_since(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (shell, cx) = open(&sandbox, cx);
        cx.run_until_parked();
        std::fs::create_dir_all(sandbox.env.home.join(".cursor")).unwrap();
        std::fs::write(
            sandbox.env.home.join(".cursor/mcp.json"),
            r#"{"mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
        shell.update(cx, |s, cx| s.set_tab(Tab::Settings, cx));
        settle(cx, |cx| {
            shell.read_with(cx, |s, cx| s.chat.read(cx).has_importable())
        });
    }

    use crate::ui::testing::*;
    use crate::ui::theme::Mode;

    fn open<'a>(
        sandbox: &Sandbox,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<Shell>, &'a mut gpui::VisualTestContext) {
        cx.update(|cx| cx.bind_keys(key_bindings()));
        let env = sandbox.env.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let shell = Shell::new(env, cx);
            window.focus(&shell.focus, cx);
            shell
        });
        roomy(cx);
        (shell, cx)
    }

    #[gpui::test]
    fn the_chat_bar_leads_to_the_server_settings(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        std::fs::create_dir_all(sandbox.env.home.join(".cursor")).unwrap();
        std::fs::write(
            sandbox.env.home.join(".cursor/mcp.json"),
            r#"{"mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
        let (shell, cx) = open(&sandbox, cx);
        settle(cx, |cx| {
            shell.read_with(cx, |s, cx| s.chat.read(cx).has_importable())
        });
        shell.update(cx, |s, cx| s.set_tab(Tab::Chat, cx));
        cx.run_until_parked();
        click(cx, "chip-mcp");
        click(cx, "mcp-manage");
        assert!(shell.read_with(cx, |s, _| s.tab == Tab::Settings));
        assert!(shown(cx, "catalog-time") && !shown(cx, "settings-save"));
        click(cx, "settings-general");
        assert!(!shown(cx, "catalog-time"));
        click(cx, "settings-mcp");
        assert!(shown(cx, "catalog-time"));
    }

    #[gpui::test]
    fn sidebar_and_shortcuts_change_the_page(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (shell, cx) = open(&sandbox, cx);
        let tab = |cx: &mut gpui::VisualTestContext| shell.read_with(cx, |s, _| s.tab);
        for (_, label, _, expected) in TABS {
            click(cx, format!("nav-{label}"));
            assert_eq!(tab(cx), expected);
            for (_, other, _, _) in TABS {
                assert_eq!(shown(cx, format!("on:nav-{other}")), other == label);
            }
        }
        let primary = PRIMARY;
        for (key, expected) in [
            (format!("{primary}-1"), Tab::Server),
            (format!("{primary}-2"), Tab::Chat),
            (format!("{primary}-3"), Tab::Models),
            (format!("{primary}-4"), Tab::Settings),
            (format!("{primary}-5"), Tab::Logs),
            ("home".into(), Tab::Server),
            ("left".into(), Tab::Settings),
            ("right".into(), Tab::Server),
            ("right".into(), Tab::Network),
            ("end".into(), Tab::Settings),
            (format!("{primary}-n"), Tab::Chat),
        ] {
            shell.update_in(cx, |s, window, cx| window.focus(&s.focus, cx));
            cx.run_until_parked();
            cx.simulate_keystrokes(&key);
            cx.run_until_parked();
            assert_eq!(tab(cx), expected, "{key}");
        }
        cx.simulate_keystrokes(&format!("{primary}-1"));
        cx.simulate_keystrokes(&format!("{primary}-k"));
        cx.run_until_parked();
        assert_eq!(tab(cx), Tab::Chat);
        // The composer now has the focus: typing lands in it, and Escape
        // reaches the shell without leaving the page.
        cx.simulate_input("hi");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(tab(cx), Tab::Chat);
        assert!(shown(cx, "chat-send"));
    }

    #[gpui::test]
    fn theme_buttons_save_the_choice(cx: &mut gpui::TestAppContext) {
        let _guard = theme::mode_lock();
        let sandbox = Sandbox::new();
        let (_shell, cx) = open(&sandbox, cx);
        for (id, mode, saved) in [
            ("theme-dark", Mode::Dark, "dark"),
            ("theme-light", Mode::Light, "light"),
            ("theme-system", Mode::System, "system"),
        ] {
            click(cx, id);
            assert_eq!(theme::mode(), mode);
            assert_eq!(
                std::fs::read_to_string(sandbox.state().join("theme")).unwrap(),
                saved
            );
        }
    }

    #[gpui::test]
    fn polling_restores_the_model_and_shows_the_server(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        std::fs::write(sandbox.state().join("autostart"), "").unwrap();
        crate::engine::write_active(&sandbox.state(), Some("alpha,gpu"));
        let (shell, cx) = open(&sandbox, cx);
        shell.update(cx, |s, cx| s.start_polling(cx));
        settle(cx, |cx| {
            shell.read_with(cx, |s, cx| {
                s.server
                    .read(cx)
                    .status
                    .as_ref()
                    .is_some_and(|st| st.running)
            })
        });
        // The sidebar footer and the downloads scan are live now.
        click(cx, "nav-Downloads");
        settle(cx, |_| {
            sandbox.requests().iter().any(|r| r.contains("/api/models"))
        });
        let set = |spec: Option<&str>, cx: &mut gpui::VisualTestContext| {
            let spec = spec.map(str::to_string);
            let state = sandbox.state();
            cx.update(|_, cx| set_active_model(spec, &state, cx));
        };
        set(Some("alpha,cpu"), cx);
        set(Some("alpha,cpu"), cx);
        assert_eq!(
            crate::engine::read_active(&sandbox.state()),
            Some("alpha,cpu".into())
        );
        set(None, cx);
        assert_eq!(cx.update(|_, cx| active_model(cx)), None);
    }

    #[gpui::test]
    fn launch_opens_a_polling_window(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        let sandbox = Sandbox::new();
        let env = sandbox.env.clone();
        cx.update(|cx| launch(env, Some(Duration::from_secs(1)), cx));
        cx.run_until_parked();
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        let windows = cx.windows();
        assert_eq!(windows.len(), 1);
        let window = windows[0].downcast::<Shell>().unwrap();
        assert!(window.update(cx, |s, _, _| s.polling).unwrap());
    }

    #[gpui::test]
    fn a_window_that_cannot_open_is_only_reported(cx: &mut gpui::TestAppContext) {
        let mut app = cx.to_async();
        started(Err("no display".into()), &mut app);
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn the_dock_brings_a_window_back(cx: &mut gpui::TestAppContext) {
        let mut reopen = reopener(Sandbox::new().env.clone());
        cx.update(|cx| reopen(cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
    }

    #[gpui::test]
    fn polling_without_a_state_dir_still_works(cx: &mut gpui::TestAppContext) {
        let env = Env {
            state_dir: Err("no home".into()),
            ..Sandbox::new().env.clone()
        };
        let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(env, cx));
        roomy(cx);
        shell.update(cx, |s, cx| s.start_polling(cx));
        cx.run_until_parked();
        assert!(shell.read_with(cx, |s, cx| s.server.read(cx).error.is_some()));
        click(cx, "theme-system");
        // One click on the title bar does nothing; two ask the system to act.
        click(cx, "title-bar");
        let at = cx.debug_bounds("title-bar").unwrap().center();
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            button: gpui::MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at,
            button: gpui::MouseButton::Left,
            modifiers: gpui::Modifiers::default(),
            click_count: 2,
        });
    }
}
