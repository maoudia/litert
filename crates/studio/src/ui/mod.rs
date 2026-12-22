//! GPUI application shell: window, tab bar, theme and single-instance lock.

pub mod chat;
pub mod discover;
pub mod emitter;
pub mod integrate;
pub mod logs;
pub mod models;
pub mod server;
pub mod settings;
pub mod system;
pub mod text_input;
pub mod theme;
pub mod widgets;

use std::fs::{File, OpenOptions};
use std::path::Path;

use gpui::{
    App, Bounds, Context, Entity, FocusHandle, FontWeight, Global, KeyBinding, TitlebarOptions,
    Window, WindowBounds, WindowOptions, actions, div, point, prelude::*, px, size,
};

use crate::ui::chat::ChatView;
use crate::ui::discover::DiscoverView;
use crate::ui::integrate::IntegrateView;
use crate::ui::models::ModelsView;
use crate::ui::server::{Page, ServerView};
use crate::ui::settings::SettingsView;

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
        Tab1, Tab2, Tab3, Tab4, PrevTab, NextTab, FirstTab, LastTab, NewChat, FocusInput,
        CancelChat, Tab5,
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

pub struct Shell {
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
    pub fn new(cx: &mut Context<Self>) -> Self {
        let models = cx.new(ModelsView::new);
        let chat = cx.new(ChatView::new);
        chat.update(cx, |chat, cx| chat.attach_library(models.clone(), cx));
        cx.observe(&models, |_, _, cx| cx.notify()).detach();
        Self {
            tab: Tab::Server,
            server: cx.new(ServerView::new),
            chat,
            models,
            discover: cx.new(DiscoverView::new),
            integrate: cx.new(IntegrateView::new),
            settings: cx.new(SettingsView::new),
            focus: cx.focus_handle(),
            polling: false,
        }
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
        // Network: only once a window polls, never in headless tests.
        if tab == Tab::Downloads && self.polling {
            self.discover.update(cx, |view, cx| view.scan(cx));
        }
        if tab == Tab::Models {
            self.models.update(cx, |models, cx| models.refresh(cx));
        }
        cx.notify();
    }

    /// Kick off background polling and initial loads (called once the
    /// window exists, never in headless tests).
    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        self.polling = true;
        if let Ok(dir) = lmkit_core::supervisor::state_dir() {
            cx.set_global(ActiveModel(crate::engine::read_active(&dir)));
        }
        self.server.update(cx, |server, cx| {
            server.refresh(cx);
            server.start_polling(cx);
            server.start_if_wanted(cx);
        });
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
                        .when(active, |this| {
                            this.bg(theme.accent).font_weight(FontWeight::SEMIBOLD)
                        })
                        .when(!active, |this| this.hover(|s| s.bg(theme.hover)))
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
                            cx.listener(move |_, _: &gpui::ClickEvent, _w, cx| {
                                let dir = lmkit_core::supervisor::state_dir().ok();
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
            .on_action(cx.listener(|this, _: &CancelChat, _w, cx| {
                this.chat.update(cx, |chat, cx| chat.cancel(cx));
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

/// Run the desktop app. A second launch exits quietly when the lock is held.
pub fn run() {
    let dir = match lmkit_core::supervisor::state_dir() {
        Ok(dir) => dir,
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
    gpui_platform::application()
        .with_assets(widgets::Assets)
        .run(|cx: &mut App| {
            cx.bind_keys([
                secondary!("1", Tab1, None),
                secondary!("2", Tab2, None),
                secondary!("3", Tab3, None),
                secondary!("4", Tab4, None),
                secondary!("5", Tab5, None),
                secondary!("n", NewChat, None),
                secondary!("k", FocusInput, None),
                KeyBinding::new("escape", CancelChat, None),
                KeyBinding::new("left", PrevTab, None),
                KeyBinding::new("right", NextTab, None),
                KeyBinding::new("home", FirstTab, None),
                KeyBinding::new("end", LastTab, None),
                KeyBinding::new("enter", text_input::Send, Some("TextInput")),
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
            ]);
            let bounds = Bounds::centered(None, size(px(1100.), px(760.)), cx);
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("LMKit Studio".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(14.), px(14.))),
                    }),
                    window_min_size: Some(size(px(820.), px(560.))),
                    ..Default::default()
                },
                |window, cx| {
                    window
                        .observe_window_appearance(|window, _| window.refresh())
                        .detach();
                    cx.new(Shell::new)
                },
            );
            cx.spawn(async move |cx| {
                if let Ok(window) = opening.await {
                    let _ = cx.update(|cx| {
                        window.update(cx, |shell, window, cx| {
                            shell.start_polling(cx);
                            window.focus(&shell.focus, cx);
                        })
                    });
                }
            })
            .detach();
            cx.activate(true);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn clicking_the_sidebar_and_composer(cx: &mut gpui::TestAppContext) {
        let (shell, cx) = cx.add_window_view(|_, cx| Shell::new(cx));
        cx.run_until_parked();
        // Pages that start no process and no request.
        for (selector, tab) in [
            ("nav-Chat", Tab::Chat),
            ("nav-Integrations", Tab::Integrations),
            ("nav-Settings", Tab::Settings),
            ("nav-Chat", Tab::Chat),
        ] {
            let bounds = cx.debug_bounds(selector).expect(selector);
            cx.simulate_click(bounds.center(), gpui::Modifiers::default());
            cx.run_until_parked();
            shell.read_with(cx, |shell, _| assert_eq!(shell.tab, tab));
        }
        assert!(cx.debug_bounds("chat-model").is_some());
        assert!(cx.debug_bounds("chat-send").is_some());
    }

    #[gpui::test]
    async fn shell_switches_tab(cx: &mut gpui::TestAppContext) {
        let shell = cx.new(Shell::new);
        shell.update(cx, |shell, cx| {
            assert_eq!(shell.tab, Tab::Server);
            shell.set_tab(Tab::Chat, cx);
            assert_eq!(shell.tab, Tab::Chat);
        });
    }

    #[gpui::test]
    async fn shell_renders_all_tabs(cx: &mut gpui::TestAppContext) {
        let window = cx
            .update(|cx| cx.open_window(Default::default(), |_, cx| cx.new(Shell::new)))
            .await
            .unwrap();
        for (.., tab) in TABS {
            window
                .update(cx, |shell, _window, cx| shell.set_tab(tab, cx))
                .unwrap();
        }
    }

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
}
