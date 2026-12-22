//! Server view: running status, start/stop controls and the live log.

use gpui::{Context, Entity, Window, div, prelude::*};

use crate::ui::logs::LogView;
use crate::{BinarySource, ServerCmds, ServerStatus};

pub struct ServerView {
    cmds: Result<ServerCmds, String>,
    pub status: Option<ServerStatus>,
    pub busy: bool,
    pub error: Option<String>,
    pub log: Entity<LogView>,
    polling_started: bool,
}

impl ServerView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let live = ServerCmds::live();
        let cmds = live.clone();
        let log = cx.new(|cx| LogView::new(cmds.clone().ok(), cx));
        Self {
            cmds,
            status: None,
            busy: false,
            error: None,
            log,
            polling_started: false,
        }
    }

    /// Test/embedding constructor over injected commands.
    pub fn with_cmds(cmds: ServerCmds, cx: &mut Context<Self>) -> Self {
        let log = cx.new(|cx| LogView::new(Some(cmds.clone()), cx));
        Self {
            cmds: Ok(cmds),
            status: None,
            busy: false,
            error: None,
            log,
            polling_started: false,
        }
    }

    /// Refresh status on a background thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let cmds = match self.cmds.clone() {
            Ok(cmds) => cmds,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let task = cx.background_spawn(async move { cmds.status() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                match result {
                    Ok(status) => view.status = Some(status),
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Start when stopped, stop when running.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let cmds = match self.cmds.clone() {
            Ok(cmds) => cmds,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let running = self.status.as_ref().is_some_and(|s| s.running);
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = cx.background_spawn(async move {
            if running {
                cmds.stop().map(|_| ())
            } else {
                cmds.start(Some(lmkit_core::supervisor::READY_TIMEOUT))
                    .map(|_| ())
            }
        });
        cx.spawn(async move |this, cx| {
            let action_result = task.await;
            this.update(cx, |view, cx| {
                view.busy = false;
                if let Err(e) = action_result {
                    view.error = Some(e);
                }
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Poll status every 2 s (called once from the app shell).
    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        if self.polling_started {
            return;
        }
        self.polling_started = true;
        let Ok(cmds) = self.cmds.clone() else {
            return;
        };
        self.log.update(cx, |log, cx| log.start_polling(cx));
        cx.spawn(async move |this, cx| {
            loop {
                let cmds = cmds.clone();
                let result = cx.background_spawn(async move { cmds.status() }).await;
                if this
                    .update(cx, |view, cx| {
                        match result {
                            Ok(status) => view.status = Some(status),
                            Err(e) => view.error = Some(e),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        })
        .detach();
    }
}

fn source_label(source: &BinarySource) -> &'static str {
    match source {
        BinarySource::Explicit => "explicit",
        BinarySource::Env => "env",
        BinarySource::ConfigFile => "config",
        BinarySource::Install => "install",
        BinarySource::Path => "path",
    }
}

impl gpui::Render for ServerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = super::theme::Theme::new(cx);
        let running = self.status.as_ref().is_some_and(|s| s.running);
        div()
            .id("server-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .size_full()
            .text_color(theme.fg)
            .child(div().text_xl().child("Server"))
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
            .child(match self.status.clone() {
                Some(status) => {
                    let pid = status.pid.map(|p| format!("  pid {p}")).unwrap_or_default();
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .px_2()
                                        .rounded_full()
                                        .text_sm()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .bg(if running { theme.ok_bg } else { theme.card })
                                        .text_color(if running { theme.ok } else { theme.muted })
                                        .child(if running { "Running" } else { "Stopped" }),
                                )
                                .child(div().text_sm().text_color(theme.muted).child(pid)),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted)
                                .child(format!("{}:{}", status.host, status.port)),
                        )
                        .child(div().text_sm().text_color(theme.muted).child(format!(
                            "{} ({})",
                            status.binary,
                            source_label(&status.binary_source)
                        )))
                }
                None => div().child("Loading status…"),
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button(
                        "start",
                        "Start",
                        self.busy || running,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.toggle(cx)),
                    ))
                    .child(button(
                        "stop",
                        "Stop",
                        self.busy || !running,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.toggle(cx)),
                    )),
            )
            .child(div().text_lg().child("Logs"))
            .child(self.log.clone())
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    disabled: bool,
    theme: &super::theme::Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.card)
        .text_color(theme.fg)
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

#[cfg(test)]
mod tests {
    use super::*;
    use lmkit_core::supervisor;

    fn cmds(state_dir: &std::path::Path) -> ServerCmds {
        ServerCmds {
            state_dir: state_dir.to_path_buf(),
            bin_env: None,
            home: tempfile::tempdir().unwrap().keep(),
            cwd: tempfile::tempdir().unwrap().keep(),
        }
    }

    #[gpui::test]
    async fn refresh_populates_status(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ServerView::with_cmds(cmds(dir.path()), cx));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            let status = view.status.as_ref().expect("status populated");
            assert!(!status.running);
            assert_eq!(status.port, supervisor::DEFAULT_PORT);
        });
    }

    #[gpui::test]
    async fn toggle_when_stopped_sets_busy_then_error_on_missing_binary(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut c = cmds(dir.path());
        c.bin_env = Some("/nonexistent".into());
        let view = cx.new(|cx| ServerView::with_cmds(c, cx));
        view.update(cx, |view, cx| view.toggle(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(!view.busy);
            assert!(view.error.is_some());
        });
    }
}
