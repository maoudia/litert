//! The files where the terminal in front is.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{ClickEvent, Context, div, prelude::*};

use super::ChatView;
use crate::remote;
use crate::term::Term;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

#[derive(Default)]
pub(super) struct Files {
    pub folder: String,
    pub names: Vec<String>,
    /// The file being read: its path and text.
    pub shown: Option<(String, String)>,
    /// What is being done, or how the last thing ended.
    pub busy: Option<&'static str>,
    pub said: Option<Result<String, String>>,
}

impl Files {
    fn listed(&mut self, (folder, names): (String, Vec<String>)) {
        self.folder = folder;
        self.names = names;
        self.shown = None;
    }
}

impl ChatView {
    /// Do `work` where the terminal is, then `done` with what it gave. The
    /// result is dropped when another terminal has come to the front.
    fn with_files<T: Send + 'static>(
        &mut self,
        doing: &'static str,
        work: impl FnOnce(&Term) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Files, T) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = self.session.clone().filter(|_| {
            // One thing at a time.
            self.terminals.files.busy.is_none()
        }) else {
            return;
        };
        self.terminals.files.busy = Some(doing);
        self.terminals.files.said = None;
        let there = session.clone();
        let task = cx.background_spawn(async move { work(&there) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                let front = view.session.as_ref();
                if !front.is_some_and(|s| Arc::ptr_eq(s, &session)) {
                    return;
                }
                let files = &mut view.terminals.files;
                files.busy = None;
                match result {
                    Ok(got) => done(files, got),
                    Err(e) => files.said = Some(Err(e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn list_folder(&mut self, folder: String, cx: &mut Context<Self>) {
        self.with_files(
            "Reading the folder…",
            move |term| remote::list(term, &folder),
            Files::listed,
            cx,
        );
    }

    /// Show the folder the shell is in.
    pub(super) fn open_files(&mut self, cx: &mut Context<Self>) {
        let folder = self
            .session
            .as_ref()
            .map_or_else(String::new, |s| s.folder());
        self.list_folder(folder, cx);
    }

    /// Go into a folder, or read a file.
    fn open_name(&mut self, name: &str, cx: &mut Context<Self>) {
        let path = remote::join(&self.terminals.files.folder, name);
        if is_folder(name) {
            return self.list_folder(path, cx);
        }
        let from = path.clone();
        self.with_files(
            "Reading the file…",
            move |term| remote::read(term, &from),
            |files, text| files.shown = Some((path, text)),
            cx,
        );
    }

    fn download(&mut self, path: String, cx: &mut Context<Self>) {
        let into = self.home.clone().unwrap_or(".".into()).join("Downloads");
        self.with_files(
            "Downloading…",
            move |term| remote::download(term, &path, &into),
            |files, to| files.said = Some(Ok(format!("Saved as {}", to.display()))),
            cx,
        );
    }

    /// Copy files from this computer into the folder shown.
    pub(super) fn upload(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let folder = self.terminals.files.folder.clone();
        self.with_files(
            "Uploading…",
            move |term| {
                for path in &paths {
                    remote::upload(term, path, &folder)?;
                }
                remote::list(term, &folder)
            },
            |files, listing| {
                files.listed(listing);
                files.said = Some(Ok("Uploaded".into()));
            },
            cx,
        );
    }

    fn pick_upload(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Upload".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |view, cx| view.upload(paths, cx));
            }
        })
        .detach();
    }

    pub(super) fn files_part(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let files = &self.terminals.files;
        let busy = files.busy.is_some();
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family("Menlo")
                    .text_xs()
                    .child(files.folder.clone()),
            )
            .child(widgets::icon_button(
                "files-refresh",
                "refresh",
                "Read the folder again",
                theme,
                cx.listener(|this, _: &ClickEvent, _w, cx| {
                    this.list_folder(this.terminals.files.folder.clone(), cx)
                }),
            ))
            .child(widgets::button(
                "files-upload",
                None,
                "Upload here",
                Kind::Plain,
                busy,
                theme,
                cx.listener(|this, _: &ClickEvent, _w, cx| this.pick_upload(cx)),
            ));
        let said = match (files.busy, &files.said) {
            (Some(doing), _) => Some(div().text_xs().text_color(theme.muted).child(doing)),
            (None, Some(Ok(done))) => Some(div().text_xs().child(done.clone())),
            (None, Some(Err(e))) => Some(widgets::error_banner(e, theme)),
            (None, None) => None,
        };
        let body = match &files.shown {
            Some((path, text)) => self.file_view(path, text, theme, cx),
            None => self.folder_view(theme, cx),
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .child(head)
            .children(said)
            .child(body)
    }

    fn folder_view(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let hover = theme.hover;
        let files = &self.terminals.files;
        let up = (!matches!(files.folder.as_str(), "" | "/")).then(|| "..".to_string());
        let rows: Vec<_> = up
            .into_iter()
            .chain(files.names.iter().cloned())
            .map(|name| {
                let folder = is_folder(&name);
                let selector = format!("file-{name}");
                let path = remote::join(&files.folder, &name);
                let get = (!folder).then(|| {
                    widgets::icon_button(
                        format!("get-{name}"),
                        "download",
                        "Download",
                        theme,
                        cx.listener(move |this, _: &ClickEvent, _w, cx| {
                            this.download(path.clone(), cx)
                        }),
                    )
                });
                let open = div()
                    .id(selector.clone())
                    .debug_selector(move || selector)
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_sm()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .child(widgets::icon(
                        if folder { "folder" } else { "book" },
                        14.,
                        if folder { theme.accent } else { theme.muted },
                    ))
                    .child(name.trim_end_matches('/').to_string())
                    .on_click(
                        cx.listener(move |this, _: &ClickEvent, _w, cx| this.open_name(&name, cx)),
                    );
                div().flex().items_center().child(open).children(get)
            })
            .collect();
        div()
            .id("files-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(rows)
    }

    fn file_view(
        &self,
        path: &str,
        text: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let quoted = format!("{path}\n{text}");
        let bar = div()
            .flex()
            .flex_none()
            .gap_2()
            .child(widgets::button(
                "file-back",
                None,
                "Back",
                Kind::Plain,
                false,
                theme,
                cx.listener(|this, _: &ClickEvent, _w, cx| {
                    this.terminals.files.shown = None;
                    cx.notify();
                }),
            ))
            .child(widgets::button(
                "file-quote",
                Some("continue"),
                "Add to the message",
                Kind::Plain,
                false,
                theme,
                cx.listener(move |this, _: &ClickEvent, _w, cx| this.quote_text(&quoted, cx)),
            ));
        div()
            .id("file-view")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap_2()
            .overflow_y_scroll()
            .child(bar)
            .child(div().font_family("Menlo").text_xs().child(text.to_string()))
    }
}

/// A name the listing marks as a folder, or the way up.
fn is_folder(name: &str) -> bool {
    name.ends_with('/') || name == ".."
}

#[cfg(test)]
mod tests {
    use super::is_folder;

    #[test]
    fn only_folders_and_the_way_up_are_opened_as_folders() {
        assert!(is_folder("Zoo/") && is_folder(".."));
        assert!(!is_folder("a.bin") && !is_folder("..x") && !is_folder("Zoo"));
    }
}
