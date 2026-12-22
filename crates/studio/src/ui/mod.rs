//! GPUI application shell: window, tab bar, theme and single-instance lock.

pub mod chat;
pub mod emitter;
pub mod logs;
pub mod models;
pub mod server;
pub mod settings;
pub mod text_input;
pub mod theme;

use std::fs::{File, OpenOptions};
use std::path::Path;

use gpui::{
    App, Bounds, Context, Entity, FocusHandle, KeyBinding, TitlebarOptions, Window, WindowBounds,
    WindowOptions, actions, div, prelude::*, px, size,
};

use crate::ui::chat::ChatView;
use crate::ui::models::ModelsView;
use crate::ui::server::ServerView;
use crate::ui::settings::SettingsView;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Server,
    Chat,
    Models,
    Settings,
}

const TABS: [(&str, Tab); 4] = [
    ("Server", Tab::Server),
    ("Chat", Tab::Chat),
    ("Models", Tab::Models),
    ("Settings", Tab::Settings),
];

actions!(
    studio,
    [
        Tab1, Tab2, Tab3, Tab4, PrevTab, NextTab, FirstTab, LastTab, NewChat, FocusInput,
        CancelChat,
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
    pub settings: Entity<SettingsView>,
    focus: FocusHandle,
}

impl Shell {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            tab: Tab::Server,
            server: cx.new(ServerView::new),
            chat: cx.new(ChatView::new),
            models: cx.new(ModelsView::new),
            settings: cx.new(SettingsView::new),
            focus: cx.focus_handle(),
        }
    }

    pub fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Chat {
            self.chat.update(cx, |chat, cx| chat.refresh_models(cx));
        }
        if tab == Tab::Server {
            self.server.update(cx, |server, cx| server.refresh(cx));
        }
        if tab == Tab::Models {
            self.models.update(cx, |models, cx| models.refresh(cx));
        }
        cx.notify();
    }

    /// Kick off background polling and initial loads (called once the
    /// window exists, never in headless tests).
    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        self.server.update(cx, |server, cx| {
            server.refresh(cx);
            server.start_polling(cx);
        });
        self.chat.update(cx, |chat, cx| {
            chat.start_consumer(cx);
            chat.refresh_models(cx);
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
            .position(|(_, tab)| *tab == self.tab)
            .unwrap_or(0) as isize;
        let len = TABS.len() as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        self.set_tab(TABS[next].1, cx);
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
            .flex_col()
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
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .children(TABS.iter().map(|(label, tab)| {
                        let active = self.tab == *tab;
                        let target = *tab;
                        div()
                            .id(*label)
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(if active { theme.accent } else { theme.border })
                            .bg(if active { theme.card } else { theme.bg })
                            .when(active, |this| this.font_weight(gpui::FontWeight::SEMIBOLD))
                            .cursor_pointer()
                            .child(*label)
                            .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.set_tab(target, cx)
                            }))
                    })),
            )
            .child(div().flex_1().overflow_hidden().child(match self.tab {
                Tab::Server => self.server.clone().into_any_element(),
                Tab::Chat => self.chat.clone().into_any_element(),
                Tab::Models => self.models.clone().into_any_element(),
                Tab::Settings => self.settings.clone().into_any_element(),
            }))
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
    gpui_platform::application().run(|cx: &mut App| {
        cx.bind_keys([
            secondary!("1", Tab1, None),
            secondary!("2", Tab2, None),
            secondary!("3", Tab3, None),
            secondary!("4", Tab4, None),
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
        let bounds = Bounds::centered(None, size(px(1000.), px(700.)), cx);
        let opening = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("LMKit Studio".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            |_window, cx| cx.new(Shell::new),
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
        for tab in [Tab::Server, Tab::Chat, Tab::Models, Tab::Settings] {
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
        drop(first);
        assert!(acquire(dir.path()).is_some());
    }
}
