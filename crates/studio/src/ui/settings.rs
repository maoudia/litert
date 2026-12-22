//! Settings view: one input per `config.toml` key, Save persists the file.
//! Empty fields are removed (`None`); numeric validation matches the
//! former Svelte view (port 1..=65535, max_tokens 1..=u32::MAX).

use std::path::PathBuf;

use gpui::{Context, Entity, Window, div, prelude::*};

use crate::ui::text_input::TextInput;
use lmkit_core::config::{self, FileConfig};

pub struct SettingsView {
    state_dir: Result<PathBuf, String>,
    pub loaded: bool,
    pub load_error: Option<String>,
    pub error: Option<String>,
    pub saving: bool,
    pub saved_flash: bool,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    model: Entity<TextInput>,
    system: Entity<TextInput>,
    backend: Entity<TextInput>,
    max_tokens: Entity<TextInput>,
    binary: Entity<TextInput>,
}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::from_state_dir(lmkit_core::supervisor::state_dir(), cx)
    }

    pub fn from_state_dir(state_dir: Result<PathBuf, String>, cx: &mut Context<Self>) -> Self {
        let mk = |placeholder: &str, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(placeholder, cx))
        };
        Self {
            state_dir,
            loaded: false,
            load_error: None,
            error: None,
            saving: false,
            saved_flash: false,
            host: mk("127.0.0.1", cx),
            port: mk("9379", cx),
            model: mk("", cx),
            system: mk("", cx),
            backend: mk("", cx),
            max_tokens: mk("", cx),
            binary: mk("/path/to/litert-lm", cx),
        }
    }

    /// Load the config from disk (background thread in the real app).
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let dir = match self.state_dir.clone() {
            Ok(dir) => dir,
            Err(e) => {
                self.load_error = Some(e);
                cx.notify();
                return;
            }
        };
        let loaded = config::load(&config::path(&dir));
        match loaded {
            Ok(cfg) => {
                self.load_error = None;
                self.fill(&cfg, cx);
                self.loaded = true;
            }
            Err(e) => {
                self.load_error = Some(e);
            }
        }
        cx.notify();
    }

    fn fill(&mut self, cfg: &FileConfig, cx: &mut Context<Self>) {
        let set = |input: &Entity<TextInput>, text: String, cx: &mut Context<Self>| {
            input.update(cx, |i, cx| i.set_content(&text, cx));
        };
        set(&self.host, cfg.host.clone().unwrap_or_default(), cx);
        set(
            &self.port,
            cfg.port.map(|p| p.to_string()).unwrap_or_default(),
            cx,
        );
        set(&self.model, cfg.model.clone().unwrap_or_default(), cx);
        set(&self.system, cfg.system.clone().unwrap_or_default(), cx);
        set(&self.backend, cfg.backend.clone().unwrap_or_default(), cx);
        set(
            &self.max_tokens,
            cfg.max_tokens.map(|t| t.to_string()).unwrap_or_default(),
            cx,
        );
        set(&self.binary, cfg.binary.clone().unwrap_or_default(), cx);
    }

    /// Validate and persist the form.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        if !self.loaded || self.saving {
            return;
        }
        let port_raw = self.port.read(cx).content().trim().to_string();
        let tokens_raw = self.max_tokens.read(cx).content().trim().to_string();
        let port = if port_raw.is_empty() {
            None
        } else {
            match port_raw.parse::<u16>() {
                Ok(p) if p >= 1 => Some(p),
                _ => {
                    self.error = Some(format!(
                        "port: \"{port_raw}\" must be a whole number from 1 to 65535"
                    ));
                    cx.notify();
                    return;
                }
            }
        };
        let max_tokens = if tokens_raw.is_empty() {
            None
        } else {
            match tokens_raw.parse::<u32>() {
                Ok(t) if t >= 1 => Some(t),
                _ => {
                    self.error = Some(format!(
                        "max_tokens: \"{tokens_raw}\" must be a whole number from 1 to 4294967295"
                    ));
                    cx.notify();
                    return;
                }
            }
        };
        let text = |input: &Entity<TextInput>, cx: &mut Context<Self>| {
            let s = input.read(cx).content().to_string();
            if s.is_empty() { None } else { Some(s) }
        };
        let cfg = FileConfig {
            host: text(&self.host, cx),
            port,
            model: text(&self.model, cx),
            system: text(&self.system, cx),
            backend: text(&self.backend, cx),
            max_tokens,
            binary: text(&self.binary, cx),
        };
        let dir = match self.state_dir.clone() {
            Ok(dir) => dir,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.saving = true;
        self.error = None;
        self.saved_flash = false;
        match config::save(&config::path(&dir), &cfg) {
            Ok(()) => self.saved_flash = true,
            Err(e) => self.error = Some(e),
        }
        self.saving = false;
        cx.notify();
    }
}

fn field(label: &str, theme: &super::theme::Theme, input: Entity<TextInput>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .mb_2()
        .child(
            div()
                .text_sm()
                .text_color(theme.muted)
                .child(label.to_string()),
        )
        .child(input)
}

impl gpui::Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = super::theme::Theme::new(cx);
        div()
            .id("settings-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(div().text_xl().child("Settings"))
            .when(self.load_error.is_some(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.danger)
                        .bg(theme.danger_bg)
                        .text_color(theme.danger)
                        .child(self.load_error.clone().unwrap_or_default())
                        .child(
                            "Fix config.toml in the app's state directory, then retry. Saving stays disabled until the load succeeds, so a broken file is never overwritten.",
                        )
                        .child(
                            div()
                                .id("settings-retry")
                                .px_3()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(theme.danger)
                                .cursor_pointer()
                                .child("Retry")
                                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.load(cx)
                                })),
                        ),
                )
            })
            .when(self.error.is_some(), |this| {
                this.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.danger)
                        .bg(theme.danger_bg)
                        .text_color(theme.danger)
                        .child(self.error.clone().unwrap_or_default()),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(if self.loaded {
                        let _ = &theme;
                        div()
                            .flex()
                            .flex_col()
                            .child(field("Host", &theme, self.host.clone()))
                            .child(field("Port", &theme, self.port.clone()))
                            .child(field("Model", &theme, self.model.clone()))
                            .child(field("System prompt", &theme, self.system.clone()))
                            .child(field("Backend", &theme, self.backend.clone()))
                            .child(field("Max tokens", &theme, self.max_tokens.clone()))
                            .child(field("Binary path", &theme, self.binary.clone()))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(theme.muted)
                                    .mb_2()
                                    .child("Empty fields are removed from config.toml."),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .id("settings-save")
                                            .px_3()
                                            .py_1()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(theme.border)
                                            .bg(theme.card)
                                            .cursor_pointer()
                                            .child(if self.saving { "Saving…" } else { "Save" })
                                            .on_click(cx.listener(
                                                |this, _: &gpui::ClickEvent, _w, cx| {
                                                    this.save(cx)
                                                },
                                            )),
                                    )
                                    .when(self.saved_flash, |this| {
                                        this.child(
                                            div().text_color(theme.ok).child("Saved."),
                                        )
                                    }),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .text_color(theme.muted)
                            .child("Loading…")
                            .into_any_element()
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    async fn settings_roundtrip(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| SettingsView::from_state_dir(Ok(dir.path().to_path_buf()), cx));
        view.update(cx, |view, cx| {
            view.load(cx);
            view.port.update(cx, |i, cx| i.set_content("9000", cx));
            view.save(cx);
        });
        let cfg = config::load(&config::path(dir.path())).unwrap();
        assert_eq!(cfg.port, Some(9000));

        // Empty port saves as None.
        view.update(cx, |view, cx| {
            view.port.update(cx, |i, cx| i.set_content("", cx));
            view.save(cx);
        });
        let cfg = config::load(&config::path(dir.path())).unwrap();
        assert_eq!(cfg.port, None);

        // Non-numeric port sets an error and does not save.
        view.update(cx, |view, cx| {
            view.port.update(cx, |i, cx| i.set_content("nope", cx));
            view.save(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.error.is_some());
        });
        let cfg = config::load(&config::path(dir.path())).unwrap();
        assert_eq!(cfg.port, None);
    }

    #[gpui::test]
    async fn invalid_max_tokens_sets_error(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| SettingsView::from_state_dir(Ok(dir.path().to_path_buf()), cx));
        view.update(cx, |view, cx| {
            view.load(cx);
            view.max_tokens.update(cx, |i, cx| i.set_content("0", cx));
            view.save(cx);
        });
        view.read_with(cx, |view, _| {
            assert!(view.error.as_deref().unwrap_or("").contains("max_tokens"));
        });
    }
}
