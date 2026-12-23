//! Live-follow server log view with a case-insensitive text filter and a
//! minimum level. Polls `ServerCmds::logs_tail` every second.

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
    pub level: Level,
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

const LEVELS: [Level; 5] = [
    Level::Trace,
    Level::Debug,
    Level::Info,
    Level::Warn,
    Level::Error,
];

impl LogView {
    pub fn new(cmds: Option<ServerCmds>, cx: &mut Context<Self>) -> Self {
        let needle_input = cx.new(|cx| TextInput::new("Filter logs…", cx));
        Self {
            cmds,
            raw: String::new(),
            level: Level::Info,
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
        let Some(cmds) = self.cmds.clone().filter(|_| !self.polling_started) else {
            return;
        };
        self.polling_started = true;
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

    fn set_level(&mut self, level: Level, cx: &mut Context<Self>) {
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
        let (fg, bg) = level_colors(e.level, theme);
        let open = self.open.contains(&i);
        let detail = e.detail.filter(|_| open);
        div()
            .id(("log", i))
            .debug_selector(move || format!("log-{i}"))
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
        if widgets::near_end(
            self.scroll.offset().y,
            self.scroll.max_offset().y,
            gpui::px(24.),
        ) {
            self.scroll.scroll_to_bottom();
        }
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
                    .child(widgets::segmented(&theme).children(LEVELS.map(|level| {
                        let label = level.label();
                        let active = self.level == level;
                        div()
                            .id(label)
                            .debug_selector(move || format!("level-{label}"))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .text_xs()
                            .cursor_pointer()
                            .text_color(if active { theme.accent } else { theme.muted })
                            .when(active, |this| this.bg(theme.accent_soft))
                            .children(widgets::mark(active, format!("on:level-{label}")))
                            .child(label)
                            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                view.set_level(level, cx);
                            }))
                    })))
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
                                .child("Nothing to show. Choose TRACE or clear the filter."),
                        )
                    })
                    .children(rows),
            )
    }
}

/// Text and background of a level badge.
fn level_colors(level: Level, theme: &Theme) -> (gpui::Hsla, gpui::Hsla) {
    match level {
        Level::Error => (theme.danger, theme.danger_bg),
        Level::Warn => (theme.warn, theme.warn_bg),
        _ => (theme.muted, theme.hover),
    }
}

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[gpui::test]
    fn the_chosen_level_is_the_marked_one(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, cx| LogView::new(None, cx));
        roomy(cx);
        assert!(shown(cx, "on:level-INFO") && !shown(cx, "on:level-WARN"));
    }

    #[gpui::test]
    fn levels_have_their_colours(cx: &mut gpui::TestAppContext) {
        let theme = cx.update(|cx| Theme::new(cx));
        assert_eq!(
            level_colors(Level::Error, &theme),
            (theme.danger, theme.danger_bg)
        );
        assert_eq!(
            level_colors(Level::Warn, &theme),
            (theme.warn, theme.warn_bg)
        );
        assert_eq!(
            level_colors(Level::Info, &theme),
            (theme.muted, theme.hover)
        );
    }

    use crate::ui::testing::*;

    const LOG: &str = concat!(
        "127.0.0.1 - - [22/Dec/2026 22:02:40] \"POST /v1/chat/completions HTTP/1.1\" 200 -\n",
        "something odd: warning\n",
        "127.0.0.1 - - [22/Dec/2026 22:02:53] code 500, message Failed: LiteRtLmError('x? boom')\n",
    );

    #[gpui::test]
    fn levels_rows_copy_and_refresh(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let file = lmkit_core::supervisor::log_file(&sandbox.state());
        std::fs::write(&file, LOG).unwrap();
        let cmds = sandbox.env.server_cmds().unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| LogView::new(Some(cmds), cx));
        roomy(cx);
        // Copy does nothing while there is nothing to copy.
        click(cx, "logs-copy");
        assert!(cx.read_from_clipboard().is_none());

        click(cx, "logs-refresh");
        assert_eq!(view.read_with(cx, |v, _| v.raw.lines().count()), 3);
        assert!(shown(cx, "log-2"), "INFO shows every entry here");
        for level in ["level-TRACE", "level-DEBUG"] {
            click(cx, level);
            assert!(shown(cx, "log-2"));
        }
        click(cx, "level-WARN");
        assert!(shown(cx, "log-1") && !shown(cx, "log-2"));
        click(cx, "level-ERROR");
        assert!(shown(cx, "log-0") && !shown(cx, "log-1"));

        // A click opens an entry, a second one closes it.
        click(cx, "log-0");
        assert!(view.read_with(cx, |v, _| v.open.contains(&0)));
        click(cx, "log-0");
        assert!(view.read_with(cx, |v, _| v.open.is_empty()));
        click(cx, "log-0");
        click(cx, "level-INFO");
        assert!(view.read_with(cx, |v, _| v.open.is_empty() && v.level == Level::Info));

        click(cx, "logs-copy");
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some(LOG.trim_end())
        );

        // An unreadable log is reported, then clears once it reads again.
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        click(cx, "logs-refresh");
        assert!(view.read_with(cx, |v, _| v.error.is_some()));
        std::fs::remove_dir(&file).unwrap();
        click(cx, "logs-refresh");
        assert!(view.read_with(cx, |v, _| v.error.is_none() && v.raw.is_empty()));
        assert!(!shown(cx, "log-0"));
    }

    #[gpui::test]
    fn scrolled_up_stays_where_the_reader_put_it(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| LogView::new(None, cx));
        cx.simulate_resize(gpui::size(px(800.), px(300.)));
        view.update(cx, |v, cx| {
            v.raw = "line\n".repeat(100);
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            assert!(v.scroll.max_offset().y > px(0.));
            v.scroll.set_offset(gpui::point(px(0.), px(0.)));
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(view.read_with(cx, |v, _| v.scroll.offset().y), px(0.));
    }

    #[gpui::test]
    fn polling_follows_the_log_until_the_view_is_gone(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let file = lmkit_core::supervisor::log_file(&sandbox.state());
        let cmds = sandbox.env.server_cmds().unwrap();
        let view = cx.new(|cx| LogView::new(Some(cmds), cx));
        let tick = |cx: &mut gpui::TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        };
        view.update(cx, |v, cx| {
            v.start_polling(cx);
            v.start_polling(cx);
        });
        std::fs::write(&file, "one\n").unwrap();
        tick(cx);
        assert_eq!(view.read_with(cx, |v, _| v.raw.clone()), "one");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        tick(cx);
        assert!(view.read_with(cx, |v, _| v.error.is_some()));
        drop(view);
        tick(cx);
        tick(cx);
    }

    #[gpui::test]
    fn without_commands_there_is_nothing_to_read(cx: &mut gpui::TestAppContext) {
        let view = cx.new(|cx| LogView::new(None, cx));
        view.update(cx, |v, cx| {
            v.refresh(cx);
            v.start_polling(cx);
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| !v.polling_started && v.raw.is_empty()));
    }
}
