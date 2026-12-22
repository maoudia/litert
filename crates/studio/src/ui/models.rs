//! Models view: raw passthrough of `litert-lm` registry operations, with
//! import, rename and two-step delete forms.

use gpui::{Context, Entity, Window, div, prelude::*};

use crate::ui::text_input::TextInput;
use crate::{ImportRequest, ModelCmds};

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

pub struct ModelsView {
    cmds: Result<ModelCmds, String>,
    pub output: String,
    pub error: Option<String>,
    pub busy_list: bool,
    pub busy_import: bool,
    pub busy_rename: bool,
    pub busy_delete: bool,
    pub delete_armed: bool,
    import_source: Entity<TextInput>,
    import_id: Entity<TextInput>,
    import_hf_repo: Entity<TextInput>,
    import_hf_token: Entity<TextInput>,
    rename_old: Entity<TextInput>,
    rename_new: Entity<TextInput>,
    delete_id: Entity<TextInput>,
}

impl ModelsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::from_cmds(ModelCmds::live(), cx)
    }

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
            import_source: cx.new(|cx| TextInput::new("/path/to/model.litertlm", cx)),
            import_id: cx.new(|cx| TextInput::new("", cx)),
            import_hf_repo: cx.new(|cx| TextInput::new("org/model-litert-lm", cx)),
            import_hf_token: cx.new(|cx| TextInput::new("", cx)),
            rename_old: cx.new(|cx| TextInput::new("", cx)),
            rename_new: cx.new(|cx| TextInput::new("", cx)),
            delete_id: cx.new(|cx| TextInput::new("", cx)),
        }
    }

    fn run(
        &mut self,
        cx: &mut Context<Self>,
        op: Op,
        f: impl FnOnce(ModelCmds) -> Result<String, String> + Send + 'static,
    ) {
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
                        view.output = text;
                        view.error = None;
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
        self.run(cx, Op::List, |cmds| cmds.list());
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
        self.run(cx, Op::Import, move |cmds| cmds.import(&req));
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
        self.run(cx, Op::Rename, move |cmds| cmds.rename(&old, &new_id));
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
        self.run(cx, Op::Delete, move |cmds| cmds.delete(&id));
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

fn action_button(
    id: &'static str,
    label: String,
    disabled: bool,
    danger: bool,
    theme: &super::theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let color = if danger { theme.danger } else { theme.fg };
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(if danger { theme.danger } else { theme.border })
        .bg(theme.card)
        .text_color(color)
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

impl gpui::Render for ModelsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = super::theme::Theme::new(cx);
        let import_disabled = self.import_source.read(cx).content().trim().is_empty();
        let rename_disabled = self.rename_old.read(cx).content().trim().is_empty()
            || self.rename_new.read(cx).content().trim().is_empty();
        div()
            .id("models-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(div().text_xl().child("Models"))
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
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_lg().child("Registry"))
                            .child(action_button(
                                "models-refresh",
                                if self.busy_list {
                                    "running…".into()
                                } else {
                                    "Refresh list".into()
                                },
                                self.busy_list,
                                false,
                                &theme,
                                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.refresh(cx)),
                            )),
                    )
                    .child(
                        div()
                            .id("models-output")
                            .min_h_8()
                            .max_h_64()
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .bg(theme.card)
                            .text_sm()
                            .child(self.output.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(div().text_lg().child("Import"))
                    .child(field(
                        "Path or file name (required)",
                        &theme,
                        self.import_source.clone(),
                    ))
                    .child(field(
                        "Registry id (optional)",
                        &theme,
                        self.import_id.clone(),
                    ))
                    .child(field(
                        "HF repo (optional)",
                        &theme,
                        self.import_hf_repo.clone(),
                    ))
                    .child(field(
                        "HF token (optional)",
                        &theme,
                        self.import_hf_token.clone(),
                    ))
                    .child(action_button(
                        "models-import",
                        if self.busy_import {
                            "running…".into()
                        } else {
                            "Import".into()
                        },
                        self.busy_import || import_disabled,
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.import_model(cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(div().text_lg().child("Rename"))
                    .child(field("Current id", &theme, self.rename_old.clone()))
                    .child(field("New id", &theme, self.rename_new.clone()))
                    .child(action_button(
                        "models-rename",
                        if self.busy_rename {
                            "running…".into()
                        } else {
                            "Rename".into()
                        },
                        self.busy_rename || rename_disabled,
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.rename_model(cx)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(div().text_lg().child("Delete"))
                    .child(field("Model id", &theme, self.delete_id.clone()))
                    .child(action_button(
                        "models-delete",
                        if self.delete_armed {
                            "Confirm delete?".into()
                        } else {
                            "Delete".into()
                        },
                        self.busy_delete,
                        self.delete_armed,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.delete_model(cx)),
                    )),
            )
    }
}

#[cfg(unix)]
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
