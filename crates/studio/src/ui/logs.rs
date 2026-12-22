//! Live-follow server log view with a case-insensitive text filter and a
//! level filter. Polls `ServerCmds::logs_tail` every second.

use std::time::Duration;

use std::collections::HashSet;

use gpui::{ClipboardItem, Context, Entity, ScrollHandle, Window, div, prelude::*, px};

use crate::ServerCmds;
use crate::logfilter::{Entry, Level, entries};
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

pub struct LogView {
    cmds: Option<ServerCmds>,
    pub raw: String,
    pub level: Option<Level>,
    /// Entries whose full text is shown.
    open: HashSet<usize>,
    pub error: Option<String>,
    needle_input: Entity<TextInput>,
    scroll: ScrollHandle,
    polling_started: bool,
}

// shortcut: only the newest lines are laid out; virtualise with variable row
// heights if people need to scroll further back.
const SHOWN: usize = 400;

const LEVELS: [&str; 4] = ["ALL", "INFO", "WARN", "ERROR"];

impl LogView {
    pub fn new(cmds: Option<ServerCmds>, cx: &mut Context<Self>) -> Self {
        let needle_input = cx.new(|cx| TextInput::new("Filter logs…", cx));
        Self {
            cmds,
            raw: String::new(),
            level: None,
            open: HashSet::new(),
            error: None,
            needle_input,
            scroll: ScrollHandle::new(),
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

    fn set_level(&mut self, level: Option<Level>, cx: &mut Context<Self>) {
        self.level = level;
        self.open.clear();
        cx.notify();
    }

    fn visible(&self, cx: &Context<Self>) -> Vec<Entry> {
        let needle = self.needle_input.read(cx).content().to_string();
        entries(&self.raw, &needle, self.level)
    }

    fn row(
        &self,
        i: usize,
        e: Entry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (fg, bg) = match e.level {
            Level::Error => (theme.danger, theme.danger_bg),
            Level::Warn => (theme.warn, theme.warn_bg),
            Level::Info => (theme.muted, theme.hover),
        };
        let open = self.open.contains(&i);
        let detail = e.detail.filter(|_| open);
        div()
            .id(("log", i))
            .flex()
            .flex_none()
            .w_full()
            .gap_3()
            .px_3()
            .py_1p5()
            .border_b_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|s| s.bg(theme.hover))
            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                if !view.open.remove(&i) {
                    view.open.insert(i);
                }
                cx.notify();
            }))
            .child(
                div()
                    .w(px(62.))
                    .flex_none()
                    .font_family("Menlo")
                    .text_color(theme.muted)
                    .child(e.time),
            )
            .child(
                div()
                    .w(px(68.))
                    .flex_none()
                    .child(widgets::badge(e.level.label(), fg, bg)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(e.message)
                    .children(detail.map(|d| {
                        div()
                            .mt_2()
                            .p_2()
                            .rounded_md()
                            .bg(theme.bg)
                            .font_family("Menlo")
                            .text_color(theme.muted)
                            .child(d)
                    })),
            )
    }
}

impl gpui::Render for LogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let mut shown = self.visible(cx);
        shown.drain(..shown.len().saturating_sub(SHOWN));
        let empty = shown.is_empty();
        let rows: Vec<_> = shown
            .into_iter()
            .enumerate()
            .map(|(i, e)| self.row(i, e, &theme, cx))
            .collect();
        // Follow the tail unless the user scrolled up.
        if self.scroll.offset().y <= -self.scroll.max_offset().y + gpui::px(24.) {
            self.scroll.scroll_to_bottom();
        }
        let level_now = self.level.map_or("ALL", Level::label);
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap_3()
            .when_some(self.error.as_deref(), |this, e| {
                this.child(widgets::error_banner(e, &theme))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(self.needle_input.clone()))
                    .child(
                        widgets::segmented(&theme).children(LEVELS.iter().map(|lvl| {
                            let label = *lvl;
                            let value = [Level::Info, Level::Warn, Level::Error]
                                .into_iter()
                                .find(|l| l.label() == label);
                            let active = level_now == label;
                            div()
                                .id(label)
                                .px_2()
                                .py_1()
                                .rounded_md()
                                .text_xs()
                                .cursor_pointer()
                                .text_color(if active { theme.accent } else { theme.muted })
                                .when(active, |this| this.bg(theme.accent_soft))
                                .child(label)
                                .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                    view.set_level(value, cx);
                                }))
                        })),
                    )
                    .child(widgets::button(
                        "logs-copy",
                        None,
                        "Copy all",
                        Kind::Plain,
                        self.raw.is_empty(),
                        &theme,
                        cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(view.raw.clone()));
                        }),
                    ))
                    .child(widgets::button(
                        "logs-refresh",
                        Some("refresh"),
                        "Refresh",
                        Kind::Plain,
                        false,
                        &theme,
                        cx.listener(|view, _: &gpui::ClickEvent, _w, cx| view.refresh(cx)),
                    )),
            )
            .child(
                div()
                    .id("log-lines")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.card)
                    .text_xs()
                    .when(empty, |this| {
                        this.child(
                            div()
                                .p_4()
                                .text_color(theme.muted)
                                .child("Nothing to show. Click a level or clear the filter."),
                        )
                    })
                    .children(rows),
            )
    }
}
