//! Live-follow server log view: search, minimum level, time range, newest
//! first. Polls `ServerCmds::logs_tail` every second.

use std::time::Duration;

use std::collections::HashSet;

use gpui::{ClipboardItem, Context, Entity, ScrollHandle, Window, div, prelude::*, px};

use crate::ServerCmds;
use crate::logfilter::{Entry, Level, parse};
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};
use jiff::civil::DateTime;
use jiff::tz::TimeZone;

pub struct LogView {
    cmds: Option<ServerCmds>,
    pub raw: String,
    pub level: Level,
    /// Log lines whose full text is shown.
    open: HashSet<String>,
    range: Range,
    pub newest_first: bool,
    pub error: Option<String>,
    needle_input: Entity<TextInput>,
    scroll: ScrollHandle,
    polling_started: bool,
    /// Delete was clicked once; the next click does it.
    confirm_clear: bool,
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

/// How far back to look.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Range {
    All,
    Hour,
    Day,
}

impl Range {
    const EACH: [(Range, &'static str); 3] = [
        (Range::All, "All time"),
        (Range::Hour, "1 h"),
        (Range::Day, "24 h"),
    ];

    /// The oldest time shown, seen from `now`.
    fn since(self, now: DateTime) -> Option<DateTime> {
        let hours = match self {
            Range::All => return None,
            Range::Hour => 1,
            Range::Day => 24,
        };
        now.checked_sub(jiff::Span::new().hours(hours)).ok()
    }
}

impl LogView {
    pub fn new(cmds: Option<ServerCmds>, cx: &mut Context<Self>) -> Self {
        let needle_input =
            cx.new(|cx| TextInput::new("Search: words, -exclude, 500, 2026-12-23", cx));
        Self {
            cmds,
            raw: String::new(),
            level: Level::Info,
            open: HashSet::new(),
            range: Range::All,
            newest_first: true,
            error: None,
            needle_input,
            scroll: ScrollHandle::new(),
            polling_started: false,
            confirm_clear: false,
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

    fn clear(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.confirm_clear, true) {
            cx.notify();
            return;
        }
        self.confirm_clear = false;
        if let Some(cmds) = &self.cmds {
            match cmds.logs_clear() {
                Ok(()) => {
                    self.error = None;
                    self.raw.clear();
                    self.open.clear();
                }
                Err(e) => self.error = Some(e),
            }
        }
        cx.notify();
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

    /// Lines matching the search and the range, at any level, oldest first.
    fn found(&self, cx: &gpui::App) -> Vec<Entry> {
        let needle = self.needle_input.read(cx).content().to_string();
        let now = jiff::Zoned::now().datetime();
        let since = self.range.since(now);
        let mut all = parse(&self.raw);
        all.retain(|e| e.matches(&needle) && since.is_none_or(|from| e.at >= Some(from)));
        all
    }

    fn row(
        &self,
        i: usize,
        e: Entry,
        zone: &TimeZone,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (fg, bg) = level_colors(e.level, theme);
        let open = self.open.contains(&e.raw);
        let stamp = e.stamp(zone);
        let key = e.raw.clone();
        let full = open.then(|| (e.detail.unwrap_or_default(), e.raw.clone()));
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
            // Trouble stands out down the whole row, not only in its badge.
            .when(trouble(e.level), |this| this.bg(bg))
            .cursor_pointer()
            .hover(|s| s.bg(theme.hover))
            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                if !view.open.remove(&key) {
                    view.open.insert(key.clone());
                }
                cx.notify();
            }))
            .child(
                div()
                    .w(px(212.))
                    .flex_none()
                    .font_family("Menlo")
                    .text_color(theme.muted)
                    .child(stamp),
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
                    .children(full.map(|(detail, raw)| {
                        let copy = raw.clone();
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .mt_2()
                            .p_2()
                            .rounded_md()
                            .bg(theme.bg)
                            .font_family("Menlo")
                            .text_color(theme.muted)
                            .children(filled(detail))
                            .child(raw)
                            .child(div().flex().child(widgets::icon_button(
                                format!("log-copy-{i}"),
                                "copy",
                                "Copy this line",
                                theme,
                                move |_, _, cx| {
                                    cx.stop_propagation();
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                },
                            )))
                    })),
            )
    }
}

/// One choice of a segmented control.
/// Warnings and worse.
fn trouble(level: Level) -> bool {
    level >= Level::Warn
}

/// The detail of an entry, when it has one.
fn filled<T: AsRef<str>>(detail: T) -> Option<T> {
    (!detail.as_ref().is_empty()).then_some(detail)
}

/// What each level would show: it and everything more severe.
fn level_counts(found: impl Iterator<Item = Level> + Clone) -> [usize; LEVELS.len()] {
    LEVELS.map(|level| found.clone().filter(|l| *l >= level).count())
}

fn summary(total: usize, shown: usize) -> String {
    if total > shown {
        format!("Newest {shown} of {total} lines")
    } else {
        format!("{total} lines")
    }
}

/// Oldest first follows the tail unless the reader scrolled up; newest first
/// stays at the top by itself.
fn follows_tail(newest_first: bool, offset: gpui::Pixels, max: gpui::Pixels) -> bool {
    !newest_first && widgets::near_end(offset, max, gpui::px(24.))
}

fn chip(
    selector: String,
    label: String,
    active: bool,
    tint: Option<gpui::Hsla>,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    let mark = widgets::mark(active, format!("on:{selector}"));
    div()
        .id(gpui::SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .px_2()
        .py_1()
        .rounded_md()
        .text_xs()
        .cursor_pointer()
        .text_color(tint.unwrap_or(if active { theme.fg } else { theme.muted }))
        .when(active, |this| this.bg(theme.selected).shadow_sm())
        .children(mark)
        .child(label)
        .on_click(on_click)
}

impl gpui::Render for LogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let zone = TimeZone::system();
        let found = self.found(cx);
        let counts = level_counts(found.iter().map(|e| e.level));
        let mut shown = found;
        shown.retain(|e| e.level >= self.level);
        let total = shown.len();
        shown.drain(..total.saturating_sub(SHOWN));
        let copied: Vec<String> = shown.iter().map(|e| e.raw.clone()).collect();
        if self.newest_first {
            shown.reverse();
        }
        let empty = shown.is_empty();
        let summary = summary(total, shown.len());
        let rows: Vec<_> = shown
            .into_iter()
            .enumerate()
            .map(|(i, e)| self.row(i, e, &zone, &theme, cx))
            .collect();
        if follows_tail(
            self.newest_first,
            self.scroll.offset().y,
            self.scroll.max_offset().y,
        ) {
            self.scroll.scroll_to_bottom();
        }
        let levels = LEVELS.into_iter().zip(counts).map(|(level, count)| {
            chip(
                format!("level-{}", level.label()),
                format!("{} {count}", level.label()),
                self.level == level,
                Some(level_colors(level, &theme).0),
                &theme,
                cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                    view.level = level;
                    cx.notify();
                }),
            )
        });
        let levels = widgets::segmented(&theme).children(levels);
        let ranges = Range::EACH.map(|(range, label)| {
            chip(
                format!("range-{label}"),
                label.to_string(),
                self.range == range,
                None,
                &theme,
                cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                    view.range = range;
                    cx.notify();
                }),
            )
        });
        let ranges = widgets::segmented(&theme).children(ranges);
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap_2()
            .when_some(self.error.as_deref(), |this, e| {
                this.child(widgets::error_banner(e, &theme))
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().child(self.needle_input.clone()))
                    .child(widgets::button(
                        "logs-order",
                        None,
                        if self.newest_first {
                            "Newest first ↓"
                        } else {
                            "Oldest first ↑"
                        },
                        Kind::Plain,
                        false,
                        &theme,
                        cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                            view.newest_first = !view.newest_first;
                            view.scroll.set_offset(gpui::point(px(0.), px(0.)));
                            cx.notify();
                        }),
                    ))
                    .child(widgets::button(
                        "logs-copy",
                        None,
                        "Copy shown",
                        Kind::Plain,
                        copied.is_empty(),
                        &theme,
                        cx.listener(move |_, _: &gpui::ClickEvent, _w, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copied.join("\n")));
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
                    ))
                    .child(widgets::button(
                        "logs-delete",
                        None,
                        if self.confirm_clear {
                            "Really delete?"
                        } else {
                            "Delete logs"
                        },
                        Kind::Danger,
                        self.raw.is_empty(),
                        &theme,
                        cx.listener(|view, _: &gpui::ClickEvent, _w, cx| view.clear(cx)),
                    ))
                    .children(self.confirm_clear.then(|| {
                        widgets::button(
                            "logs-keep",
                            None,
                            "Keep",
                            Kind::Plain,
                            false,
                            &theme,
                            cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                                view.confirm_clear = false;
                                cx.notify();
                            }),
                        )
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(levels)
                    .child(ranges)
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(theme.muted).child(summary)),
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
                                .child("Nothing to show. Widen the range, level or search."),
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
        Level::Info => (theme.accent, theme.accent_soft),
        Level::Debug => (theme.ok, theme.ok_bg),
        Level::Trace => (theme.muted, theme.hover),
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
            (theme.accent, theme.accent_soft)
        );
        assert_eq!(level_colors(Level::Debug, &theme), (theme.ok, theme.ok_bg));
        assert_eq!(
            level_colors(Level::Trace, &theme),
            (theme.muted, theme.hover)
        );
    }

    use crate::ui::testing::*;

    #[test]
    fn ranges_reach_back_from_now() {
        let now: DateTime = "2026-12-23T10:00:00".parse().unwrap();
        assert_eq!(Range::All.since(now), None);
        let from = |range: Range| range.since(now).unwrap().to_string();
        assert_eq!(from(Range::Hour), "2026-12-23T09:00:00");
        assert_eq!(from(Range::Day), "2026-12-22T10:00:00");
    }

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
        // Newest first: the last line of the log is on top.
        assert!(view.read_with(cx, |v, _| v.newest_first));
        click(cx, "logs-order");
        assert!(view.read_with(cx, |v, _| !v.newest_first));
        click(cx, "logs-order");
        // The log is from another day, so a recent range is empty.
        click(cx, "range-1 h");
        assert!(!shown(cx, "log-0"));
        click(cx, "range-24 h");
        assert!(shown(cx, "on:range-24 h") && !shown(cx, "on:range-All time"));
        click(cx, "range-All time");
        assert!(shown(cx, "on:range-All time") && !shown(cx, "on:range-24 h"));
        assert!(shown(cx, "log-2"));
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
        assert!(view.read_with(cx, |v, _| v.open.len() == 1));
        click(cx, "log-copy-0");
        let line = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
        assert!(line.contains("code 500"), "{line}");
        click(cx, "log-0");
        assert!(view.read_with(cx, |v, _| v.open.is_empty()));
        click(cx, "level-INFO");
        assert!(view.read_with(cx, |v, _| v.level == Level::Info));

        click(cx, "logs-copy");
        assert_eq!(
            cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
            Some(LOG.trim_end())
        );

        // Deleting takes two clicks, and can be backed out of.
        std::fs::write(&file, LOG).unwrap();
        click(cx, "logs-refresh");
        click(cx, "logs-delete");
        click(cx, "logs-keep");
        assert!(!shown(cx, "logs-keep"));
        click(cx, "logs-delete");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), LOG);
        click(cx, "logs-delete");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "");
        assert!(view.read_with(cx, |v, _| v.raw.is_empty() && v.error.is_none()));

        // A log that cannot be emptied is reported; a missing one is empty already.
        std::fs::write(&file, LOG).unwrap();
        click(cx, "logs-refresh");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        click(cx, "logs-delete");
        click(cx, "logs-delete");
        assert!(view.read_with(cx, |v, _| {
            v.error.as_ref().unwrap().contains("cannot delete")
        }));
        std::fs::remove_dir(&file).unwrap();
        click(cx, "logs-delete");
        click(cx, "logs-delete");
        assert!(!file.exists());
        assert!(view.read_with(cx, |v, _| v.error.is_none() && v.raw.is_empty()));
        std::fs::write(&file, LOG).unwrap();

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
            v.newest_first = false;
            v.raw = "line\n".repeat(500);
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
            v.clear(cx);
            v.clear(cx);
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| !v.polling_started && v.raw.is_empty()));
    }

    #[test]
    fn small_decisions_of_the_log() {
        assert!(trouble(Level::Warn) && trouble(Level::Error) && !trouble(Level::Info));
        assert_eq!((filled("x"), filled("")), (Some("x"), None));
        let found = [Level::Info, Level::Error].into_iter();
        assert_eq!(level_counts(found), [2, 2, 2, 1, 1]);
        assert_eq!(summary(3, 3), "3 lines");
        assert_eq!(summary(2, 3), "2 lines");
        assert_eq!(summary(5, 3), "Newest 3 of 5 lines");
        let (end, top) = (gpui::px(-100.), gpui::px(0.));
        assert!(follows_tail(false, end, gpui::px(100.)));
        assert!(!follows_tail(true, end, gpui::px(100.)));
        assert!(!follows_tail(false, top, gpui::px(100.)));
    }
}
