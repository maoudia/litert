//! The project chip under the composer and its picker.

use gpui::{Context, SharedString, div, prelude::*, px};

use super::{ChatView, Menu, menu_panel, menu_title, state_dir_of};
use crate::projects::{self, Project};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

/// Found folders shown at once; the search reaches the rest.
const SHOWN: usize = 30;

impl ChatView {
    /// The folder the tools work in: the project, else home.
    pub(super) fn folder(&self) -> Option<std::path::PathBuf> {
        self.projects
            .active()
            .map(|p| p.folder.clone())
            .or_else(|| self.home.clone())
    }

    /// A folder with home written `~`.
    fn short(&self, folder: &std::path::Path) -> String {
        match self.home.as_ref().and_then(|h| folder.strip_prefix(h).ok()) {
            Some(rest) => format!("~/{}", rest.display()),
            None => folder.display().to_string(),
        }
    }

    /// Find the folders other tools know, off the main thread.
    pub(super) fn find_projects(&mut self, cx: &mut Context<Self>) {
        let Some(home) = self.home.clone() else {
            return;
        };
        let task = cx.background_spawn(async move { projects::discover(&home) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |view, cx| {
                view.found_projects = found;
                cx.notify();
            });
        })
        .detach();
    }

    fn keep_projects(&mut self) {
        if let Some(Err(e)) = state_dir_of(&self.cmds).map(|dir| self.projects.save(&dir)) {
            self.notice = Some(e);
        }
    }

    /// Work in `project`, or in none. The chat on screen stays with the
    /// project it belongs to, so changing starts a new one.
    pub fn choose_project(&mut self, project: Option<Project>, cx: &mut Context<Self>) {
        // A reply being written belongs to the project it was asked in.
        if self.state.busy || self.sending || self.running() {
            return;
        }
        let before = self.projects.current.clone();
        match project {
            Some(project) => self.projects.choose(project),
            None => self.projects.current = None,
        }
        self.keep_projects();
        self.menu = None;
        if before != self.projects.current {
            self.new_chat(cx);
            self.look_around(cx);
        }
        cx.notify();
    }

    pub(super) fn forget_project(&mut self, folder: &std::path::Path, cx: &mut Context<Self>) {
        let was_current = self.projects.current.as_deref() == Some(folder);
        if was_current && (self.state.busy || self.sending || self.running()) {
            return;
        }
        self.projects.remove(folder);
        self.keep_projects();
        if was_current {
            self.new_chat(cx);
            self.look_around(cx);
        }
        cx.notify();
    }

    /// The system's folder dialog, which can also make a new folder.
    fn open_folder(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open project".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.into_iter().next()
            {
                let _ = this.update(cx, |view, cx| {
                    view.choose_project(Some(Project::new(folder, "")), cx)
                });
            }
        })
        .detach();
    }

    /// Name a folder that does not exist yet, make it and work there.
    fn new_project(&mut self, cx: &mut Context<Self>) {
        let start = self.home.clone().unwrap_or(".".into());
        let picked = cx.prompt_for_new_path(&start, Some("New project"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(folder))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |view, cx| match std::fs::create_dir_all(&folder) {
                Ok(()) => view.choose_project(Some(Project::new(folder, "")), cx),
                Err(e) => {
                    view.notice = Some(format!("cannot create {}: {e}", folder.display()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn project_chip(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let name = self
            .projects
            .active()
            .map_or_else(|| "Choose project".to_string(), |p| p.name.clone());
        div().flex().child(widgets::button(
            "chat-project",
            Some("folder"),
            name,
            Kind::Plain,
            false,
            theme,
            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.toggle_menu(Menu::Projects, cx)),
        ))
    }

    /// One project of the picker; `mine` ones can be taken off the list.
    fn project_row(
        &self,
        id: String,
        project: &Project,
        mine: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let active = self.projects.current.as_deref() == Some(project.folder.as_path());
        let chosen = project.clone();
        let gone = project.folder.clone();
        let hover = theme.hover;
        let selector = id.clone();
        let remove = format!("forget-{id}");
        div()
            .flex()
            .items_center()
            .rounded_md()
            .when(active, |this| this.bg(theme.accent_soft))
            .children(widgets::mark(active, format!("on:{id}")))
            .child(
                div()
                    .id(SharedString::from(id))
                    .debug_selector(move || selector)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(widgets::icon("folder", 14., theme.muted))
                    .child(div().text_sm().flex_none().child(project.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted)
                            .child(self.short(&project.folder)),
                    )
                    .children((!project.from.is_empty()).then(|| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(theme.muted)
                            .child(project.from.clone())
                    }))
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.choose_project(Some(chosen.clone()), cx)
                    })),
            )
            .when(mine, |this| {
                this.child(widgets::icon_button(
                    remove,
                    "close",
                    "Remove from the list (the folder stays)",
                    theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.forget_project(&gone, cx)
                    }),
                ))
            })
    }

    pub(super) fn project_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let query = self.project_search.read(cx).content().to_string();
        let mine: Vec<Project> = self
            .projects
            .list
            .iter()
            .filter(|p| p.matches(&query))
            .cloned()
            .collect();
        let others: Vec<Project> = self
            .found_projects
            .iter()
            .filter(|p| !self.projects.list.iter().any(|m| m.folder == p.folder))
            .filter(|p| p.matches(&query))
            .cloned()
            .collect();
        let hidden = others.len().saturating_sub(SHOWN);
        let heading = |text: &'static str| {
            div()
                .px_2()
                .pt_1()
                .text_xs()
                .text_color(theme.muted)
                .child(text)
        };
        let mine_rows: Vec<gpui::Div> = mine
            .iter()
            .enumerate()
            .map(|(i, p)| self.project_row(format!("project-{i}"), p, true, theme, cx))
            .collect();
        let other_rows: Vec<gpui::Div> = others
            .iter()
            .take(SHOWN)
            .enumerate()
            .map(|(i, p)| self.project_row(format!("found-{i}"), p, false, theme, cx))
            .collect();
        menu_panel(theme)
            .child(menu_title("Project", theme, cx))
            .child(
                div()
                    .w_full()
                    .min_h(px(28.))
                    .child(self.project_search.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(widgets::button(
                        "project-open",
                        Some("folder"),
                        "Open folder…",
                        Kind::Plain,
                        false,
                        theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.open_folder(cx)),
                    ))
                    .child(widgets::button(
                        "project-new",
                        Some("plus"),
                        "New project…",
                        Kind::Plain,
                        false,
                        theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.new_project(cx)),
                    ))
                    .when(self.projects.current.is_some(), |this| {
                        this.child(widgets::button(
                            "project-none",
                            None,
                            "No project",
                            Kind::Plain,
                            false,
                            theme,
                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.choose_project(None, cx)
                            }),
                        ))
                    }),
            )
            .children(mine_rows)
            .when(!other_rows.is_empty(), |this| {
                this.child(heading("Found in your other tools"))
            })
            .children(other_rows)
            .children((hidden > 0).then(|| {
                div()
                    .debug_selector(|| "project-more".to_string())
                    .px_2()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(format!("{hidden} more: search to reach them."))
            }))
    }
}
