//! Settings view: one input per `config.toml` key, Save persists the file.
//! Empty fields are removed (`None`); numeric validation matches the
//! former Svelte view (port 1..=65535, max_tokens 1..=u32::MAX).

use std::path::PathBuf;

use gpui::{Context, Entity, Window, div, prelude::*};

use crate::ui::chat::McpView;
use crate::ui::storage::StorageView;
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};
use lmkit_core::config::{self, FileConfig};

/// The tab of Settings that is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Part {
    #[default]
    General,
    Servers,
    Storage,
}

pub struct SettingsView {
    state_dir: Result<PathBuf, String>,
    pub loaded: bool,
    pub load_error: Option<String>,
    pub error: Option<String>,
    pub saved_flash: bool,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    model: Entity<TextInput>,
    system: Entity<TextInput>,
    backend: Entity<TextInput>,
    max_tokens: Entity<TextInput>,
    binary: Entity<TextInput>,
    /// The MCP servers, managed below the form.
    pub mcp: Option<Entity<McpView>>,
    /// Where data lives, shown under its own tab.
    pub storage: Option<Entity<StorageView>>,
    pub part: Part,
}

impl SettingsView {
    pub fn from_state_dir(state_dir: Result<PathBuf, String>, cx: &mut Context<Self>) -> Self {
        let mk = |placeholder: &str, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(placeholder, cx))
        };
        Self {
            state_dir,
            loaded: false,
            load_error: None,
            error: None,
            saved_flash: false,
            host: mk("127.0.0.1", cx),
            port: mk("9379", cx),
            model: mk("", cx),
            system: mk("", cx),
            backend: mk("", cx),
            max_tokens: mk("", cx),
            binary: mk("/path/to/litert-lm", cx),
            mcp: None,
            storage: None,
            part: Part::General,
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
        // Saving stays off until a load succeeded, which needs a state dir.
        let Some(dir) = self.state_dir.clone().ok().filter(|_| self.loaded) else {
            return;
        };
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
            // Chosen under Storage, so kept as the file has it.
            models_dir: config::load(&config::path(&dir))
                .ok()
                .and_then(|cfg| cfg.models_dir),
        };
        self.error = None;
        self.saved_flash = false;
        match config::save(&config::path(&dir), &cfg) {
            Ok(()) => self.saved_flash = true,
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }
}

fn field(
    label: &'static str,
    help: &'static str,
    theme: &Theme,
    control: impl IntoElement,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_sm().child(label))
        .child(control)
        .child(div().text_xs().text_color(theme.muted).child(help))
}

impl gpui::Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        div()
            .id("settings-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .pt(gpui::px(36.))
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(widgets::page_title("Settings"))
            .child(div().flex().child(widgets::segmented(&theme).children(
                [
                    (Part::General, "settings-general", "sliders", "General"),
                    (Part::Servers, "settings-mcp", "plug", "MCP servers"),
                    (Part::Storage, "settings-storage", "cube", "Storage"),
                ]
                .map(|(part, id, icon, label)| {
                    widgets::segment(
                        id,
                        icon,
                        label,
                        self.part == part,
                        &theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.part = part;
                            if let Some(storage) = this.storage.clone() {
                                storage.update(cx, |view, cx| view.refresh(cx));
                            }
                            cx.notify();
                        }),
                    )
                }),
            )))
            .map(|this| match (self.part, self.mcp.clone(), self.storage.clone()) {
                (Part::Servers, Some(mcp), _) => this.child(mcp),
                (Part::Storage, _, Some(storage)) => this.child(storage),
                _ => this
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
                                .debug_selector(|| "settings-retry".into())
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
            .map(|this| {
                if !self.loaded {
                    return this.child(div().text_color(theme.muted).child("Loading…"));
                }
                let backend = self.backend.read(cx).content().trim().to_string();
                let backends = widgets::segmented(&theme).children(
                    [
                        ("", "spark", "Auto"),
                        ("gpu", "gpu", "GPU"),
                        ("npu", "npu", "NPU"),
                        ("cpu", "cpu", "CPU"),
                    ]
                    .map(|(value, icon, label)| {
                        widgets::segment(
                            label,
                            icon,
                            label,
                            backend == value,
                            &theme,
                            cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.backend
                                    .update(cx, |input, cx| input.set_content(value, cx));
                                cx.notify();
                            }),
                        )
                    }),
                );
                this.child(widgets::section("DEFAULTS", "used by chat and the CLI", &theme))
                    .child(
                        widgets::card(&theme)
                            .child(field(
                                "Model",
                                "Id from Models. Empty picks the only installed one.",
                                &theme,
                                self.model.clone(),
                            ))
                            .child(field(
                                "Backend",
                                "Hardware to run on, when a model is not loaded from the app.",
                                &theme,
                                div().flex().child(backends),
                            ))
                            .child(field(
                                "Max tokens",
                                "Longest reply. Empty leaves it to the server.",
                                &theme,
                                self.max_tokens.clone(),
                            ))
                            .child(field(
                                "System prompt",
                                "Sent before every chat that has no preset.",
                                &theme,
                                self.system.clone(),
                            )),
                    )
                    .child(widgets::section("SERVER", "applies at the next start", &theme))
                    .child(
                        widgets::card(&theme)
                            .child(field(
                                "Host",
                                "127.0.0.1 keeps it private.",
                                &theme,
                                self.host.clone(),
                            ))
                            .child(field("Port", "Default 9379.", &theme, self.port.clone()))
                            .child(field(
                                "Binary path",
                                "The litert-lm executable. Empty searches for it.",
                                &theme,
                                self.binary.clone(),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap_3()
                            .items_center()
                            .child(widgets::button(
                                "settings-save",
                                None,
                                "Save",
                                Kind::Primary,
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.save(cx)),
                            ))
                            .child(if self.saved_flash {
                                div().text_sm().text_color(theme.ok).child("Saved.")
                            } else {
                                div()
                                    .text_sm()
                                    .text_color(theme.muted)
                                    .child("Empty fields are removed from config.toml.")
                            }),
                    )
            }),
            })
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

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[gpui::test]
    fn the_saved_backend_is_the_marked_one(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        std::fs::write(config::path(&sandbox.state()), "backend = \"cpu\"\n").unwrap();
        let state = sandbox.env.state_dir.clone();
        let (view, cx) = cx.add_window_view(|_, cx| SettingsView::from_state_dir(state, cx));
        roomy(cx);
        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();
        assert!(shown(cx, "on:CPU") && !shown(cx, "on:GPU"));
    }

    use crate::ui::testing::*;

    #[gpui::test]
    fn editing_and_saving_by_clicking(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let file = config::path(&sandbox.state());
        std::fs::write(
            &file,
            "host = \"127.0.0.1\"\nport = 9000\nmodel = \"m\"\nsystem = \"s\"\nbackend = \"cpu\"\nmax_tokens = 5\nbinary = \"/b\"\n",
        )
        .unwrap();
        let state = sandbox.env.state_dir.clone();
        let (view, cx) = cx.add_window_view(|_, cx| SettingsView::from_state_dir(state, cx));
        roomy(cx);
        // Nothing can be saved before the file was read.
        view.update(cx, |v, cx| v.save(cx));
        assert!(!view.read_with(cx, |v, _| v.saved_flash));

        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();
        for (segment, backend) in [("GPU", "gpu"), ("NPU", "npu"), ("CPU", "cpu"), ("Auto", "")] {
            click(cx, segment);
            assert_eq!(
                view.read_with(cx, |v, cx| v.backend.read(cx).content().to_string()),
                backend
            );
        }
        // Without its views, the other tabs show the form.
        click(cx, "settings-storage");
        assert!(shown(cx, "on:settings-storage") && !shown(cx, "on:settings-general"));
        click(cx, "settings-general");
        click(cx, "settings-save");
        assert!(view.read_with(cx, |v, _| v.saved_flash));
        let cfg = config::load(&file).unwrap();
        assert_eq!((cfg.port, cfg.max_tokens), (Some(9000), Some(5)));
        assert_eq!(cfg.backend, None, "Auto removes the key");
        assert_eq!(cfg.binary.as_deref(), Some("/b"));

        for (field, value, expected) in [("port", "0", "port"), ("port", "70000", "port")] {
            view.update(cx, |v, cx| {
                assert_eq!(field, "port");
                v.port.update(cx, |i, cx| i.set_content(value, cx));
                v.save(cx);
            });
            assert!(view.read_with(cx, |v, _| v.error.as_ref().unwrap().starts_with(expected)));
        }
        view.update(cx, |v, cx| {
            v.port.update(cx, |i, cx| i.set_content("65535", cx));
            v.max_tokens.update(cx, |i, cx| i.set_content("1", cx));
            v.save(cx);
        });
        let cfg = config::load(&file).unwrap();
        assert_eq!((cfg.port, cfg.max_tokens), (Some(65535), Some(1)));

        // A write that fails is shown instead of "Saved.".
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        click(cx, "settings-save");
        assert!(view.read_with(cx, |v, _| v.error.is_some() && !v.saved_flash));
    }

    #[gpui::test]
    fn a_broken_file_blocks_saving_until_retried(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let file = config::path(&sandbox.state());
        std::fs::write(&file, "not toml [").unwrap();
        let state = sandbox.env.state_dir.clone();
        let (view, cx) = cx.add_window_view(|_, cx| SettingsView::from_state_dir(state, cx));
        roomy(cx);
        view.update(cx, |v, cx| v.load(cx));
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.load_error.is_some() && !v.loaded));
        assert!(!shown(cx, "settings-save"));

        std::fs::write(&file, "port = 1234\n").unwrap();
        click(cx, "settings-retry");
        assert!(view.read_with(cx, |v, _| v.load_error.is_none() && v.loaded));
    }

    #[gpui::test]
    fn no_state_directory_is_reported(cx: &mut gpui::TestAppContext) {
        let view = cx.new(|cx| SettingsView::from_state_dir(Err("no home".into()), cx));
        view.update(cx, |v, cx| {
            v.load(cx);
            v.save(cx);
        });
        assert_eq!(
            view.read_with(cx, |v, _| v.load_error.clone()),
            Some("no home".into())
        );
    }
}
