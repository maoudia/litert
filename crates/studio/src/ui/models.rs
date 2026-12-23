//! Models view: the active model, the library with backend choice and load,
//! per-model rename/delete, and import.

use std::collections::HashMap;

use gpui::{Context, Entity, FontWeight, PathPromptOptions, Window, div, prelude::*, px};

use crate::engine::{self, Backend, ModelRow};
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};
use crate::{ImportRequest, ModelCmds, ServerCmds};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Op {
    List,
    Import,
    Rename,
    Delete,
}

impl Op {
    fn busy(self, view: &mut ModelsView, value: bool) {
        match self {
            Op::List => view.busy_list = value,
            Op::Import => view.busy_import = value,
            Op::Rename => view.busy_rename = value,
            Op::Delete => view.busy_delete = value,
        }
    }
}

/// One CLI call, boxed so `run` exists once.
type Command = Box<dyn FnOnce(ModelCmds) -> Result<String, String> + Send>;

pub struct ModelsView {
    cmds: Result<ModelCmds, String>,
    pub output: String,
    pub error: Option<String>,
    pub busy_list: bool,
    pub busy_import: bool,
    pub busy_rename: bool,
    pub busy_delete: bool,
    pub delete_armed: bool,
    pub rows: Vec<ModelRow>,
    /// Backend picked per model; absent means Auto.
    pub choice: HashMap<String, Backend>,
    /// Model being loaded or ejected.
    pub loading: Option<String>,
    expanded: Option<String>,
    import_source: Entity<TextInput>,
    import_id: Entity<TextInput>,
    import_hf_repo: Entity<TextInput>,
    import_hf_token: Entity<TextInput>,
    rename_old: Entity<TextInput>,
    rename_new: Entity<TextInput>,
    delete_id: Entity<TextInput>,
}

impl ModelsView {
    pub fn from_cmds(cmds: Result<ModelCmds, String>, cx: &mut Context<Self>) -> Self {
        Self {
            cmds,
            output: String::new(),
            error: None,
            busy_list: false,
            busy_import: false,
            busy_rename: false,
            busy_delete: false,
            delete_armed: false,
            rows: Vec::new(),
            choice: HashMap::new(),
            loading: None,
            expanded: None,
            import_source: cx.new(|cx| TextInput::new("/path/to/model.litertlm", cx)),
            import_id: cx.new(|cx| TextInput::new("", cx)),
            import_hf_repo: cx.new(|cx| TextInput::new("org/model-litert-lm", cx)),
            import_hf_token: cx.new(|cx| TextInput::new_masked("hf_…", cx)),
            rename_old: cx.new(|cx| TextInput::new("", cx)),
            rename_new: cx.new(|cx| TextInput::new("", cx)),
            delete_id: cx.new(|cx| TextInput::new("", cx)),
        }
    }

    fn run(&mut self, cx: &mut Context<Self>, op: Op, f: Command) {
        let cmds = match self.cmds.clone() {
            Ok(cmds) => cmds,
            Err(e) => {
                self.output.clear();
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        op.busy(self, true);
        let task = cx.background_spawn(async move { f(cmds) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                op.busy(view, false);
                match result {
                    Ok(text) => {
                        if op == Op::List {
                            view.rows = engine::parse_list(&text);
                        }
                        view.output = text;
                        view.error = None;
                        // Show the change in the library.
                        if op != Op::List && !view.rows.is_empty() {
                            view.expanded = None;
                            view.refresh(cx);
                        }
                    }
                    Err(e) => {
                        view.output.clear();
                        view.error = Some(e);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy_list {
            return;
        }
        self.run(cx, Op::List, Box::new(|cmds| cmds.list()));
    }

    /// Import one model from the form.
    pub fn import_model(&mut self, cx: &mut Context<Self>) {
        if self.busy_import {
            return;
        }
        let source = self.import_source.read(cx).content().trim().to_string();
        if source.is_empty() {
            return;
        }
        let opt = |s: String| (!s.trim().is_empty()).then_some(s.trim().to_string());
        let req = ImportRequest {
            source,
            id: opt(self.import_id.read(cx).content().to_string()),
            hf_repo: opt(self.import_hf_repo.read(cx).content().to_string()),
            hf_token: opt(self.import_hf_token.read(cx).content().to_string()),
        };
        self.run(cx, Op::Import, Box::new(move |cmds| cmds.import(&req)));
    }

    /// Rename one registry id.
    pub fn rename_model(&mut self, cx: &mut Context<Self>) {
        if self.busy_rename {
            return;
        }
        let old = self.rename_old.read(cx).content().trim().to_string();
        let new_id = self.rename_new.read(cx).content().trim().to_string();
        if old.is_empty() || new_id.is_empty() {
            return;
        }
        self.run(
            cx,
            Op::Rename,
            Box::new(move |cmds| cmds.rename(&old, &new_id)),
        );
    }

    /// Two-step delete: first click arms, second deletes.
    pub fn delete_model(&mut self, cx: &mut Context<Self>) {
        if self.busy_delete {
            return;
        }
        if !self.delete_armed {
            self.delete_armed = true;
            cx.notify();
            return;
        }
        self.delete_armed = false;
        let id = self.delete_id.read(cx).content().trim().to_string();
        self.run(cx, Op::Delete, Box::new(move |cmds| cmds.delete(&id)));
    }

    fn server(&self) -> Result<ServerCmds, String> {
        let c = self.cmds.clone()?;
        Ok(ServerCmds {
            state_dir: c.state_dir,
            bin_env: c.bin_env,
            home: c.home,
            cwd: c.cwd,
        })
    }

    /// Start the server if needed, then make it load `id`.
    pub fn load_model(&mut self, id: String, cx: &mut Context<Self>) {
        let choice = self.choice.get(&id).copied();
        self.engine_task(id.clone(), cx, move |server| {
            let status = server.status()?;
            if !status.running {
                server.start(Some(lmkit_core::supervisor::READY_TIMEOUT))?;
            }
            engine::load(&id, choice, |spec| {
                lmkit_core::openai::chat(&status.host, status.port, spec, "Hi", None, Some(1))
                    .map(|_| ())
                    .map_err(|_| "The server rejected it".to_string())
            })
            .map(Some)
        });
    }

    /// The server has no unload call, so free the memory by restarting it.
    pub fn eject(&mut self, id: String, cx: &mut Context<Self>) {
        self.engine_task(id, cx, |server| {
            server.stop()?;
            server.start(Some(lmkit_core::supervisor::READY_TIMEOUT))?;
            Ok(None)
        });
    }

    fn engine_task(
        &mut self,
        id: String,
        cx: &mut Context<Self>,
        f: impl FnOnce(ServerCmds) -> Result<Option<String>, String> + Send + 'static,
    ) {
        if self.loading.is_some() {
            return;
        }
        let server = match self.server() {
            Ok(server) => server,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let state_dir = server.state_dir.clone();
        self.loading = Some(id);
        self.error = None;
        cx.notify();
        let task = cx.background_spawn(async move { f(server) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                view.loading = None;
                match result {
                    Ok(spec) => crate::ui::set_active_model(spec, &state_dir, cx),
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_row(&mut self, id: &str, cx: &mut Context<Self>) {
        self.delete_armed = false;
        if self.expanded.as_deref() == Some(id) {
            self.expanded = None;
        } else {
            self.expanded = Some(id.to_string());
            self.rename_old.update(cx, |i, cx| i.set_content(id, cx));
            self.delete_id.update(cx, |i, cx| i.set_content(id, cx));
            self.rename_new.update(cx, |i, cx| i.set_content("", cx));
        }
        cx.notify();
    }

    /// Native file picker for the import source.
    fn browse(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let input = self.import_source.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.first()
            {
                let path = path.display().to_string();
                input.update(cx, |i, cx| i.set_content(&path, cx));
            }
        })
        .detach();
    }

    fn active_card(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let card = widgets::card(theme);
        if let Some(id) = &self.loading {
            return card.child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(widgets::icon("bolt", 20., theme.accent))
                    .child(
                        div()
                            .flex_1()
                            .child(format!("Working on {id}… this can take a minute."))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.warn)
                                    .child(engine::SLOW_FIRST_RUN),
                            ),
                    ),
            );
        }
        let Some(spec) = crate::ui::active_model(cx) else {
            return card.child(
                div()
                    .text_sm()
                    .text_color(theme.muted)
                    .child("No model loaded. Press Load on a model below."),
            );
        };
        let (id, backend) = engine::split_spec(&spec);
        let id = id.to_string();
        let eject_id = id.clone();
        card.child(
            div()
                .flex()
                .gap_3()
                .items_center()
                .child(widgets::icon(
                    backend.map_or("cube", |b| b.id()),
                    24.,
                    theme.ok,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(id),
                )
                .children(
                    backend.map(|b| widgets::badge(b.label(), theme.accent, theme.accent_soft)),
                )
                .child(widgets::badge("● Loaded", theme.ok, theme.ok_bg))
                .child(widgets::button(
                    "models-eject",
                    Some("eject"),
                    "Eject",
                    Kind::Plain,
                    false,
                    theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.eject(eject_id.clone(), cx)
                    }),
                )),
        )
    }

    fn model_row(&self, row: &ModelRow, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let id = row.id.clone();
        let chosen = self.choice.get(&id).copied();
        let load = load_label(
            self.loading.as_deref(),
            crate::ui::active_model(cx).as_deref(),
            &id,
        );
        let options = [
            (None, "spark", "Auto"),
            (Some(Backend::Gpu), "gpu", "GPU"),
            (Some(Backend::Npu), "npu", "NPU"),
            (Some(Backend::Cpu), "cpu", "CPU"),
        ];
        let backends = widgets::segmented(theme).children(options.map(|(b, icon, label)| {
            let id = id.clone();
            widgets::segment(
                format!("backend-{id}-{label}"),
                icon,
                label,
                chosen == b,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    match b {
                        Some(b) => this.choice.insert(id.clone(), b),
                        None => this.choice.remove(&id),
                    };
                    cx.notify();
                }),
            )
        }));
        let (load_id, more_id) = (id.clone(), id.clone());
        let open = self.expanded.as_deref() == Some(id.as_str());
        widgets::card(theme)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .child(widgets::icon("cube", 24., theme.accent))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(180.))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(id.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted)
                                    .child(format!("{} · {}", row.size, row.modified)),
                            ),
                    )
                    .child(backends)
                    .child(widgets::button(
                        format!("load-{id}"),
                        Some("play"),
                        load,
                        Kind::Primary,
                        self.loading.is_some(),
                        theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.load_model(load_id.clone(), cx)
                        }),
                    ))
                    .child(widgets::button(
                        format!("more-{id}"),
                        Some("more"),
                        "",
                        Kind::Plain,
                        false,
                        theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.toggle_row(&more_id, cx)
                        }),
                    )),
            )
            .when(open, |this| {
                this.child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().child(self.rename_new.clone()))
                        .child(widgets::button(
                            "models-rename",
                            None,
                            "Rename",
                            Kind::Plain,
                            self.busy_rename
                                || self.rename_new.read(cx).content().trim().is_empty(),
                            theme,
                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.rename_model(cx)),
                        ))
                        .child(widgets::button(
                            "models-delete",
                            None,
                            if self.delete_armed {
                                "Confirm delete?"
                            } else {
                                "Delete"
                            },
                            Kind::Danger,
                            self.busy_delete,
                            theme,
                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.delete_model(cx)),
                        )),
                )
            })
    }
}

fn field(label: &'static str, theme: &Theme, input: Entity<TextInput>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(220.))
        .gap_1()
        .child(div().text_xs().text_color(theme.muted).child(label))
        .child(input)
}

impl gpui::Render for ModelsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let import_disabled = self.import_source.read(cx).content().trim().is_empty();
        let rows: Vec<_> = self
            .rows
            .iter()
            .map(|row| self.model_row(row, &theme, cx))
            .collect();
        let count = format!("{} installed", self.rows.len());
        div()
            .id("models-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .pt(px(36.))
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(widgets::page_title("Models"))
                    .child(widgets::button(
                        "models-refresh",
                        Some("refresh"),
                        "Refresh",
                        Kind::Plain,
                        self.busy_list,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.refresh(cx)),
                    )),
            )
            .when_some(self.error.as_deref(), |this, e| {
                this.child(widgets::error_banner(e, &theme))
            })
            .child(widgets::section("ACTIVE MODEL", "", &theme))
            .child(self.active_card(&theme, cx))
            .child(widgets::section("LIBRARY", count, &theme))
            .children(rows)
            .child(widgets::section(
                "ADD A MODEL",
                "from a file or Hugging Face",
                &theme,
            ))
            .child(
                widgets::card(&theme)
                    .flex_none()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_end()
                            .child(field(
                                "Path or file name (required)",
                                &theme,
                                self.import_source.clone(),
                            ))
                            .child(widgets::button(
                                "models-browse",
                                Some("folder"),
                                "Browse",
                                Kind::Plain,
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.browse(cx)),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(field("Registry id", &theme, self.import_id.clone()))
                            .child(field("HF repo", &theme, self.import_hf_repo.clone()))
                            .child(field("HF token", &theme, self.import_hf_token.clone())),
                    )
                    .child(div().flex().justify_end().child(widgets::button(
                        "models-import",
                        Some("download"),
                        if self.busy_import {
                            "Importing…"
                        } else {
                            "Import"
                        },
                        Kind::Primary,
                        self.busy_import || import_disabled,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.import_model(cx)),
                    ))),
            )
    }
}

#[cfg(unix)]
/// What a model's load button says, given the model being loaded and the spec
/// of the one the server holds.
fn load_label(loading: Option<&str>, active: Option<&str>, id: &str) -> &'static str {
    if loading == Some(id) {
        "Loading…"
    } else if active.is_some_and(|spec| engine::split_spec(spec).0 == id) {
        "Reload"
    } else {
        "Load"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[gpui::test]
    async fn models_delete_calls_registry(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("argv.txt");
        let script = dir.path().join("fake-litert-lm");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\nprintf 'ok\\n'\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cmds = ModelCmds {
            state_dir: dir.path().join("state"),
            bin_env: Some(script.to_string_lossy().into_owned()),
            home: dir.path().join("home"),
            cwd: dir.path().to_path_buf(),
        };
        let view = cx.new(|cx| ModelsView::from_cmds(Ok(cmds), cx));
        view.update(cx, |view, cx| {
            view.delete_id.update(cx, |i, cx| i.set_content("x", cx));
            view.delete_model(cx);
            view.delete_model(cx);
        });
        cx.run_until_parked();
        let got = std::fs::read_to_string(&log).unwrap();
        assert_eq!(got.lines().collect::<Vec<_>>(), vec!["delete", "x"]);
    }
}

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[test]
    fn the_load_button_says_what_it_will_do() {
        assert_eq!(load_label(Some("a"), Some("a,gpu"), "a"), "Loading…");
        assert_eq!(load_label(Some("b"), Some("a,gpu"), "a"), "Reload");
        assert_eq!(load_label(None, Some("b"), "a"), "Load");
        assert_eq!(load_label(None, None, "a"), "Load");
    }

    #[gpui::test]
    fn forms_are_closed_or_disabled_until_usable(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        idle(&view, cx);
        assert!(!shown(cx, "models-rename"), "rows start closed");
        assert!(shown(cx, "off:models-import"), "nothing to import yet");
        click(cx, "more-alpha");
        assert!(shown(cx, "off:models-rename"), "no new name yet");
        view.update(cx, |v, cx| {
            v.rename_new.update(cx, |i, cx| i.set_content("gamma", cx));
            v.import_source
                .update(cx, |i, cx| i.set_content("some/repo", cx));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!shown(cx, "off:models-rename"));
        view.update(cx, |v, cx| {
            v.refresh(cx);
            assert!(v.busy_list);
        });
        idle(&view, cx);
        assert!(view.read_with(cx, |v, _| !v.busy_list));
    }

    use crate::ui::testing::*;

    fn open<'a>(
        sandbox: &Sandbox,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<ModelsView>, &'a mut gpui::VisualTestContext) {
        let cmds = sandbox.env.model_cmds();
        let (view, cx) = cx.add_window_view(|_, cx| ModelsView::from_cmds(cmds, cx));
        roomy(cx);
        click(cx, "models-refresh");
        (view, cx)
    }

    fn idle(view: &Entity<ModelsView>, cx: &mut gpui::VisualTestContext) {
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                v.loading.is_none()
                    && !(v.busy_list || v.busy_import || v.busy_rename || v.busy_delete)
            })
        });
    }

    #[gpui::test]
    fn pick_a_backend_load_reload_and_eject(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        assert_eq!(view.read_with(cx, |v, _| v.rows.len()), 2);
        for (label, backend) in [
            ("GPU", Some(Backend::Gpu)),
            ("NPU", Some(Backend::Npu)),
            ("Auto", None),
            ("CPU", Some(Backend::Cpu)),
        ] {
            click(cx, format!("backend-alpha-{label}"));
            assert!(view.read_with(cx, |v, _| v.choice.get("alpha").copied() == backend));
            assert!(shown(cx, format!("on:backend-alpha-{label}")));
        }

        click(cx, "load-alpha");
        idle(&view, cx);
        assert_eq!(
            cx.update(|_, cx| crate::ui::active_model(cx)),
            Some("alpha,cpu".into())
        );
        assert!(sandbox.argv().contains("serve --host 127.0.0.1"));
        assert_eq!(
            crate::engine::read_active(&sandbox.state()),
            Some("alpha,cpu".into())
        );

        // Loaded: the same button reloads, and Eject restarts the server.
        click(cx, "load-alpha");
        idle(&view, cx);
        click(cx, "models-eject");
        idle(&view, cx);
        assert_eq!(cx.update(|_, cx| crate::ui::active_model(cx)), None);
        assert!(view.read_with(cx, |v, _| v.error.is_none()));
    }

    #[gpui::test]
    fn a_rejected_load_says_so_and_only_one_runs_at_a_time(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(|request| {
            if request.starts_with("GET") {
                (200, r#"{"data":[]}"#.into())
            } else {
                (500, String::new())
            }
        });
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, cx| {
            v.load_model("alpha".into(), cx);
            v.load_model("beta".into(), cx);
            assert_eq!(v.loading.as_deref(), Some("alpha"));
        });
        idle(&view, cx);
        assert!(view.read_with(cx, |v, _| v.error.is_some()));
        assert_eq!(cx.update(|_, cx| crate::ui::active_model(cx)), None);
    }

    #[gpui::test]
    fn rename_delete_and_import_from_the_forms(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);

        click(cx, "more-alpha");
        assert!(shown(cx, "models-rename"));
        // No new name yet: the button is inert.
        click(cx, "models-rename");
        view.update(cx, |v, cx| {
            v.rename_model(cx);
            v.rename_new.update(cx, |i, cx| i.set_content("gamma", cx));
        });
        cx.run_until_parked();
        click(cx, "models-rename");
        idle(&view, cx);
        assert!(sandbox.argv().contains("rename alpha gamma"));
        idle(&view, cx);
        assert!(view.read_with(cx, |v, _| v.expanded.is_none()));
        // Once on opening, once to show the new name: never in a loop.
        assert!(view.read_with(cx, |v, _| v.error.is_none()));
        assert_eq!(sandbox.argv().matches("list").count(), 2);

        click(cx, "more-beta");
        click(cx, "models-delete");
        assert!(view.read_with(cx, |v, _| v.delete_armed));
        assert!(!sandbox.argv().contains("delete"));
        // Closing the row disarms the delete.
        click(cx, "more-beta");
        assert!(view.read_with(cx, |v, _| !v.delete_armed && v.expanded.is_none()));
        click(cx, "more-beta");
        click(cx, "models-delete");
        click(cx, "models-delete");
        idle(&view, cx);
        assert!(sandbox.argv().contains("delete beta"));

        // Import stays inert without a source.
        click(cx, "models-import");
        view.update(cx, |v, cx| v.import_model(cx));
        assert!(!sandbox.argv().contains("import"));
        click(cx, "models-browse");
        cx.simulate_path_prompt_response(|_| Some(vec!["/tmp/x.litertlm".into()]));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.import_id.update(cx, |i, cx| i.set_content(" x ", cx));
            v.import_hf_repo
                .update(cx, |i, cx| i.set_content("o/r", cx));
            v.import_hf_token
                .update(cx, |i, cx| i.set_content("  ", cx));
        });
        cx.run_until_parked();
        click(cx, "models-import");
        idle(&view, cx);
        assert!(
            sandbox
                .argv()
                .contains("import /tmp/x.litertlm x --from-huggingface-repo o/r\n")
        );
        // A cancelled picker leaves the field alone.
        click(cx, "models-browse");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |v, cx| v.import_source.read(cx).content().to_string()),
            "/tmp/x.litertlm"
        );
    }

    #[gpui::test]
    fn busy_operations_ignore_a_second_request(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, cx| {
            (v.busy_list, v.busy_import, v.busy_rename, v.busy_delete) = (true, true, true, true);
            v.import_source.update(cx, |i, cx| i.set_content("a", cx));
            v.rename_old.update(cx, |i, cx| i.set_content("a", cx));
            v.rename_new.update(cx, |i, cx| i.set_content("b", cx));
            v.refresh(cx);
            v.import_model(cx);
            v.rename_model(cx);
            v.delete_model(cx);
            v.expanded = Some("alpha".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(sandbox.argv(), "list\n");
        assert!(view.read_with(cx, |v, _| !v.delete_armed));
    }

    #[gpui::test]
    fn failures_are_shown(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.fail_cli(true);
        let (view, cx) = open(&sandbox, cx);
        idle(&view, cx);
        assert!(view.read_with(cx, |v, _| v.error.as_ref().unwrap().contains("boom")));

        view.update(cx, |v, cx| {
            v.cmds = Err("no state dir".into());
            v.refresh(cx);
            v.error = None;
            v.load_model("alpha".into(), cx);
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |v, _| v.error.clone()),
            Some("no state dir".into())
        );
    }
}
