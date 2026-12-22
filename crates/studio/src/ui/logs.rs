//! Live-follow server log view with a case-insensitive text filter and a
//! level filter. Polls `ServerCmds::logs_tail` every second.

use std::time::Duration;

use gpui::{
    Context, Entity, ScrollStrategy, UniformListScrollHandle, Window, div, prelude::*, px,
    uniform_list,
};

use crate::ServerCmds;
use crate::logfilter::filter_lines;
use crate::ui::text_input::TextInput;

pub struct LogView {
    cmds: Option<ServerCmds>,
    pub raw: String,
    pub level: Option<String>,
    pub error: Option<String>,
    needle_input: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    polling_started: bool,
}

const LEVELS: [&str; 4] = ["ALL", "INFO", "WARN", "ERROR"];

impl LogView {
    pub fn new(cmds: Option<ServerCmds>, cx: &mut Context<Self>) -> Self {
        let needle_input = cx.new(|cx| TextInput::new("Filter logs…", cx));
        Self {
            cmds,
            raw: String::new(),
            level: None,
            error: None,
            needle_input,
            scroll: UniformListScrollHandle::new(),
            polling_started: false,
        }
    }

    /// Read the tail of the server log on a background thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(cmds) = self.cmds.clone() else {
            return;
        };
        let task = cx.background_spawn(async move { cmds.logs_tail(2000) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                match result {
                    Ok(text) => {
                        view.raw = text;
                        view.error = None;
                    }
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Poll the log every second (called once from the app shell).
    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        if self.polling_started || self.cmds.is_none() {
            return;
        }
        self.polling_started = true;
        let Some(cmds) = self.cmds.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let cmds = cmds.clone();
                let tail = cx
                    .background_spawn(async move { cmds.logs_tail(2000) })
                    .await;
                if this
                    .update(cx, |view, cx| {
                        match tail {
                            Ok(text) => {
                                view.raw = text;
                                view.error = None;
                            }
                            Err(e) => view.error = Some(e),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn set_level(&mut self, level: Option<String>, cx: &mut Context<Self>) {
        self.level = level;
        cx.notify();
    }

    fn visible_lines(&self, cx: &Context<Self>) -> Vec<String> {
        let needle = self.needle_input.read(cx).content().to_string();
        filter_lines(&self.raw, &needle, self.level.as_deref())
            .into_iter()
            .map(str::to_string)
            .collect()
    }
}

impl gpui::Render for LogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self.visible_lines(cx);
        let count = lines.len();
        if count > 0 {
            // Follow the tail while the user has not scrolled up.
            let bottom = self.scroll.0.borrow().base_handle.offset().y
                >= self.scroll.0.borrow().base_handle.max_offset().y;
            if bottom {
                self.scroll
                    .scroll_to_item(count - 1, ScrollStrategy::Bottom);
            }
        }
        let level_now = self.level.clone().unwrap_or_else(|| "ALL".into());
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(self.error.is_some(), |this| {
                this.child(
                    div()
                        .p_2()
                        .rounded_md()
                        .border_1()
                        .border_color(super::theme::danger(cx))
                        .bg(super::theme::danger_bg(cx))
                        .text_color(super::theme::danger(cx))
                        .child(self.error.clone().unwrap_or_default()),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(self.needle_input.clone()))
                    .child(
                        div()
                            .id("logs-refresh")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(super::theme::border(cx))
                            .bg(super::theme::card(cx))
                            .cursor_pointer()
                            .child("Refresh")
                            .on_click(
                                cx.listener(|view, _: &gpui::ClickEvent, _w, cx| view.refresh(cx)),
                            ),
                    )
                    .children(LEVELS.iter().map(|lvl| {
                        let active = if *lvl == "ALL" {
                            level_now == "ALL"
                        } else {
                            level_now.eq_ignore_ascii_case(lvl)
                        };
                        let value = if *lvl == "ALL" {
                            None
                        } else {
                            Some(lvl.to_string())
                        };
                        let label = *lvl;
                        div()
                            .id(label)
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .cursor_pointer()
                            .bg(if active {
                                super::theme::accent(cx)
                            } else {
                                super::theme::card(cx)
                            })
                            .text_color(if active {
                                super::theme::bg(cx)
                            } else {
                                super::theme::fg(cx)
                            })
                            .border_color(super::theme::border(cx))
                            .child(label)
                            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                view.set_level(value.clone(), cx);
                            }))
                    })),
            )
            .child(
                div()
                    .id("log-lines")
                    .h(px(260.))
                    .w_full()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(super::theme::border(cx))
                    .bg(super::theme::card(cx))
                    .child(
                        uniform_list("log-list", count, move |range, _w, _cx| {
                            range
                                .map(|i| {
                                    div()
                                        .px_2()
                                        .py_0p5()
                                        .text_xs()
                                        .text_color(super::theme::fg(_cx))
                                        .child(lines[i].clone())
                                })
                                .collect::<Vec<_>>()
                        })
                        .track_scroll(&self.scroll)
                        .h_full(),
                    ),
            )
    }
}
