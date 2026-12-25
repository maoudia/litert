//! The panel beside the conversation: what fills the context window, how hard
//! the computer is working, and the model's settings. Closed until asked for.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, FontWeight, Hsla, Image, Task, div, prelude::*, px, relative, rgb};

use super::tooling::{asked, brief};
use super::{ChatView, Fill};
use crate::chat_state::Role;
use crate::ui::system::{self, Readings, gigabytes};
use crate::ui::theme::Theme;
use crate::ui::widgets;
use crate::{tools, web};

const WIDTH: f32 = 320.;
/// Readings kept for the graphs, one every `EVERY`.
const SAMPLES: usize = 60;
const EVERY: Duration = Duration::from_secs(2);
/// Replies shown in the growth graph.
const REPLIES: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTab {
    Context,
    Monitor,
    Model,
    Terminal,
    /// One tool call in full, opened from its line in the chat.
    Call,
}

impl PanelTab {
    fn width(self) -> f32 {
        // Command output needs more room than the other tabs.
        if self == PanelTab::Terminal {
            WIDTH + 320.
        } else {
            WIDTH
        }
    }
}

/// Tests ask nothing of the network.
const ICONS: &str = if cfg!(test) {
    "http://127.0.0.1:1/"
} else {
    web::ICONS
};

/// The most of a result the panel lays out.
const LONGEST: usize = 20_000;

/// One page a search found.
#[derive(Debug, PartialEq)]
struct Hit {
    title: String,
    url: String,
    snippet: String,
}

/// The pages in a search result: title, address and snippet, a blank line
/// apart. Only web addresses, which are safe to open.
fn hits(result: &str) -> Vec<Hit> {
    result
        .split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines();
            let title = lines.next()?.to_string();
            let url = lines.next()?.to_string();
            let web = url.starts_with("https://") || url.starts_with("http://");
            web.then(|| Hit {
                title,
                url,
                snippet: lines.collect::<Vec<_>>().join(" "),
            })
        })
        .collect()
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split('/')
        .next()
        .unwrap_or(rest)
        .trim_start_matches("www.")
}

/// The site's icon, or its first letter until there is one.
fn site_icon(n: usize, host: &str, icon: Option<Arc<Image>>, theme: &Theme) -> gpui::Div {
    let square = div().size(px(16.)).flex_none().rounded_sm();
    match icon {
        Some(image) => square
            .debug_selector(move || format!("favicon-{n}"))
            .child(gpui::img(image).size(px(16.))),
        None => square
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.track)
            .text_xs()
            .child(
                host.chars()
                    .take(1)
                    .collect::<String>()
                    .to_ascii_uppercase(),
            ),
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pub(super) tab: Option<PanelTab>,
    /// The call shown: which reply, and which of its calls.
    call: (usize, usize),
    pub(super) history: Vec<Readings>,
    /// Reads the computer while the Monitor tab is up; dropping it stops it.
    pub(super) sampling: Option<Task<()>>,
    /// Site icons by host; `None` while on its way or when there is none.
    icons: HashMap<String, Option<Arc<Image>>>,
    /// Another place to get them from, instead of [`ICONS`].
    pub(super) icons_at: Option<String>,
}

impl Panel {
    /// Whether the chat list still fits, leaving the conversation room.
    pub(super) fn fits_beside_list(&self, window: gpui::Pixels) -> bool {
        // The app's sidebar, the chat list and a readable conversation.
        self.tab
            .is_none_or(|tab| window >= px(212. + 200. + 480. + tab.width()))
    }
}

/// Split the counted total by the length of what went in, at four characters
/// a token. What the text does not explain (the chat template, attached
/// files) is left over; an estimate above the total is scaled down to it.
fn breakdown(chars: &[(&'static str, usize)], used: u64) -> Vec<(&'static str, u64)> {
    let guess: Vec<(&str, u64)> = chars
        .iter()
        .map(|(name, n)| (*name, n.div_ceil(4) as u64))
        .collect();
    let total: u64 = guess.iter().map(|(_, n)| n).sum();
    let mut parts: Vec<(&str, u64)> = guess
        .into_iter()
        .map(|(name, n)| {
            let n = if total > used { n * used / total } else { n };
            (name, n)
        })
        .collect();
    let explained: u64 = parts.iter().map(|(_, n)| n).sum();
    parts.push(("Unattributed", used - explained));
    parts.retain(|(_, n)| *n > 0);
    parts
}

fn color(name: &str) -> Hsla {
    rgb(match name {
        "Messages" => 0x007aff,
        "Thinking" => 0xaf52de,
        "Tool results" => 0x34c759,
        "System prompt" => 0xff9500,
        "Skills" => 0xff2d55,
        "Tool catalog" => 0x5ac8fa,
        "Project" => 0x5856d6,
        "MCP" => 0xffcc00,
        _ => 0x8e8e93,
    })
    .into()
}

/// Vertical bars, newest on the right, each a share of `top`.
fn bars(values: &[u64], top: u64, color: Hsla, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_end()
        .justify_end()
        .gap(px(2.))
        .h(px(44.))
        .p_1()
        .rounded_md()
        .bg(theme.bg)
        .children(values.iter().map(|v| {
            div()
                .flex_1()
                .max_w(px(12.))
                .rounded_sm()
                .h(relative(height(*v, top)))
                .bg(color)
        }))
}

/// A bar's share of the chart; a low value still shows.
fn height(value: u64, top: u64) -> f32 {
    (value as f32 / top.max(1) as f32).clamp(0.04, 1.)
}

fn call_title(name: &str) -> String {
    if name == "web_search" {
        "Search results".to_string()
    } else {
        name.to_string()
    }
}

fn percent(used: u64, total: u64) -> u64 {
    used * 100 / total.max(1)
}

fn row(name: impl Into<gpui::SharedString>, value: String, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(div().text_color(theme.muted).child(name.into()))
        .child(value)
}

impl ChatView {
    /// Show `tab`, or close the panel if it is the one showing.
    pub(super) fn toggle_panel(&mut self, tab: PanelTab, cx: &mut Context<Self>) {
        let tab = (self.panel.tab != Some(tab)).then_some(tab);
        self.show_panel(tab, cx);
    }

    fn show_panel(&mut self, tab: Option<PanelTab>, cx: &mut Context<Self>) {
        self.panel.tab = tab;
        self.panel.sampling = (tab == Some(PanelTab::Monitor)).then(|| {
            cx.spawn(async move |this, cx| {
                let mut open = true;
                while open {
                    let read = cx.background_spawn(async { system::read(None) }).await;
                    let kept = this.update(cx, |view, cx| {
                        let history = &mut view.panel.history;
                        history.push(read);
                        history.drain(..history.len().saturating_sub(SAMPLES));
                        cx.notify();
                    });
                    open = kept.is_ok();
                    cx.background_executor().timer(EVERY).await;
                }
            })
        });
        cx.notify();
    }

    pub(super) fn open_call(&mut self, at: usize, i: usize, cx: &mut Context<Self>) {
        self.panel.call = (at, i);
        self.show_panel(Some(PanelTab::Call), cx);
    }

    /// Close the panel if it shows a call: its chat is no longer on screen.
    pub(super) fn close_call(&mut self, cx: &mut Context<Self>) {
        if self.panel.tab == Some(PanelTab::Call) {
            self.show_panel(None, cx);
        }
    }

    /// Get the icons of the sites on show. Only when DuckDuckGo did the
    /// searching: with a server of one's own, no one else learns the sites.
    pub(super) fn fetch_icons(&mut self, cx: &mut Context<Self>) {
        if self.panel.tab != Some(PanelTab::Call) || !self.enabled.searxng.trim().is_empty() {
            return;
        }
        let (at, i) = self.panel.call;
        let Some(c) = self.state.msgs.get(at).and_then(|m| m.calls.get(i)) else {
            return;
        };
        if c.call.name != "web_search" {
            return;
        }
        for hit in hits(c.result.as_deref().unwrap_or_default()) {
            let host = host(&hit.url).to_string();
            if self.panel.icons.contains_key(&host) {
                continue;
            }
            self.panel.icons.insert(host.clone(), None);
            let base = self.panel.icons_at.clone().unwrap_or(ICONS.into());
            let name = host.clone();
            let found = cx.background_spawn(async move { web::favicon(&base, &name) });
            cx.spawn(async move |this, cx| {
                let image = found
                    .await
                    .map(|(format, bytes)| Arc::new(Image::from_bytes(format, bytes)));
                let _ = this.update(cx, |view, cx| {
                    view.panel.icons.insert(host, image);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn call_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let (at, i) = self.panel.call;
        let Some(c) = self.state.msgs.get(at).and_then(|m| m.calls.get(i)) else {
            return widgets::card(theme).child("This call is no longer in the chat.");
        };
        let result = c.result.clone().unwrap_or_default();
        let hits = if c.call.name == "web_search" {
            hits(&result)
        } else {
            Vec::new()
        };
        let mono = |text: String| {
            div()
                .font_family("Menlo")
                .text_xs()
                .text_color(theme.muted)
                .child(text)
        };
        let phrase = asked(&c.call.name, &c.call.arguments);
        let engine = if self.enabled.searxng.trim().is_empty() {
            "DuckDuckGo"
        } else {
            "your SearXNG server"
        };
        let head = if c.call.name == "web_search" {
            let found = (!hits.is_empty()).then(|| format!("{} results · {engine}", hits.len()));
            widgets::card(theme)
                .debug_selector(|| "search-phrase".to_string())
                .gap_1()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(widgets::icon("globe", 16., theme.muted))
                        .child(div().flex_1().text_sm().child(phrase)),
                )
                .children(found.map(|f| {
                    div()
                        .debug_selector(|| "search-count".to_string())
                        .text_xs()
                        .text_color(theme.muted)
                        .child(f)
                }))
        } else {
            widgets::card(theme).child(mono(phrase))
        };
        let body = div().flex().flex_col().gap_3().child(head);
        if hits.is_empty() {
            return body.child(widgets::card(theme).child(mono(brief(&result, LONGEST))));
        }
        body.children(hits.into_iter().enumerate().map(|(n, hit)| {
            let url = hit.url.clone();
            widgets::card(theme)
                .id(("hit", n))
                .debug_selector(move || format!("hit-{n}"))
                .gap_1()
                .cursor_pointer()
                .hover(|s| s.bg(theme.hover))
                .child({
                    let site = host(&hit.url);
                    let icon = self.panel.icons.get(site).cloned().flatten();
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(theme.muted)
                        .child(site_icon(n, site, icon, theme))
                        .child(div().flex_1().truncate().child(site.to_string()))
                        .child(format!("{}", n + 1))
                })
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(hit.title),
                )
                .child(div().text_xs().text_color(theme.muted).child(hit.snippet))
                .child(
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(theme.accent)
                        .child(brief(&hit.url, 90)),
                )
                .on_click(cx.listener(move |_, _: &gpui::ClickEvent, _w, cx| cx.open_url(&url)))
        }))
    }

    pub(super) fn side_panel(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let tab = self.panel.tab?;
        let tabs = [
            (PanelTab::Context, "Context", "panel-context"),
            (PanelTab::Monitor, "Monitor", "panel-monitor"),
            (PanelTab::Model, "Model", "panel-model"),
            (PanelTab::Terminal, "Terminal", "panel-terminal"),
        ]
        .map(|(to, label, id)| {
            widgets::segment(
                id,
                "",
                label,
                tab == to,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.show_panel(Some(to), cx)
                }),
            )
        });
        let body = match tab {
            PanelTab::Context => self.context_tab(theme, cx),
            PanelTab::Monitor => self.monitor_tab(theme),
            PanelTab::Model => div()
                .flex()
                .flex_col()
                .gap_3()
                .children(self.voice_card(theme, cx))
                .children(self.params.clone()),
            PanelTab::Terminal => self.terminal_tab(theme, cx),
            PanelTab::Call => self.call_tab(theme, cx),
        };
        let head = if tab == PanelTab::Call {
            let (at, i) = self.panel.call;
            let call = self.state.msgs.get(at).and_then(|m| m.calls.get(i));
            div()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(call.map(|c| call_title(&c.call.name)).unwrap_or_default())
        } else {
            widgets::segmented(theme).children(tabs)
        };
        Some(
            div()
                .id("side-panel")
                .debug_selector(|| "side-panel".to_string())
                .flex()
                .flex_col()
                .flex_none()
                .gap_3()
                .w(px(tab.width()))
                .h_full()
                .p_3()
                .pt(px(36.))
                // The terminal fills the height and scrolls itself.
                .when(tab != PanelTab::Terminal, |this| this.overflow_y_scroll())
                .border_l_1()
                .border_color(theme.border)
                .bg(theme.bg)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(head)
                        .child(widgets::icon_button(
                            "panel-close",
                            "close",
                            "Close panel",
                            theme,
                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.show_panel(None, cx)
                            }),
                        )),
                )
                .child(body),
        )
    }

    /// The length of each thing the next request carries.
    fn context_chars(&self, cx: &gpui::App) -> [(&'static str, usize); 8] {
        let messages = self
            .state
            .msgs
            .iter()
            .filter(|m| matches!(m.role, Role::User | Role::Assistant))
            .map(|m| m.content.len())
            .sum();
        let results = self
            .state
            .msgs
            .iter()
            .flat_map(|m| &m.calls)
            .map(|c| c.call.arguments.len() + c.result.as_ref().map_or(0, String::len))
            .sum();
        // The last reply's thinking is the only one still counted.
        let thought = self
            .state
            .msgs
            .iter()
            .rev()
            .find_map(|m| m.usage.as_ref())
            .map_or(0, |u| u.reasoning_tokens as usize * 4);
        let preset = self.selected_preset.and_then(|i| self.presets.get(i));
        let size = |list: Vec<serde_json::Value>| -> usize {
            list.iter().map(|v| v.to_string().len()).sum()
        };
        let offered = self.offered(cx);
        let (builtin, skills) = if offered.is_empty() {
            (0, 0)
        } else {
            (
                size(tools::builtin(&self.enabled)),
                self.skill_catalog().map_or(0, |s| s.len()),
            )
        };
        [
            ("Messages", messages),
            ("Thinking", thought),
            ("Tool results", results),
            ("System prompt", preset.map_or(0, |p| p.system.len())),
            (
                "Project",
                self.projects
                    .active()
                    .map_or(0, |p| crate::projects::prompt(&p.folder).len()),
            ),
            ("Skills", skills),
            ("Tool catalog", builtin),
            ("MCP", size(self.hub.definitions(&self.enabled.mcp))),
        ]
    }

    fn context_tab(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let Some(fill) = self.fill(cx) else {
            return widgets::card(theme).child(
                div()
                    .text_sm()
                    .text_color(theme.muted)
                    .child("Load a model to see its context window."),
            );
        };
        let parts = breakdown(&self.context_chars(cx), fill.used);
        let replies: Vec<&crate::stats::Record> = self
            .state
            .msgs
            .iter()
            .filter_map(|m| m.usage.as_ref())
            .collect();
        let cached = replies
            .last()
            .filter(|u| u.cached_tokens > 0 && u.prompt_tokens > 0)
            .map(|u| u.cached_tokens * 100 / u.prompt_tokens);
        let sizes: Vec<u64> = replies
            .iter()
            .skip(replies.len().saturating_sub(REPLIES))
            .map(|u| u.prompt_tokens + u.completion_tokens)
            .collect();
        let accent = if fill.nearly_full() {
            theme.warn
        } else {
            theme.accent
        };
        let Fill { model, used, max } = fill.clone();
        let share = |n: u64| relative((n as f32 / max as f32).min(1.));
        let summary = widgets::card(theme)
            .child(div().text_xs().text_color(theme.muted).child(model))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(accent)
                            .child(format!("{:.1}%", fill.percent())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted)
                            .child(format!("{used} / {max} tokens")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .h(px(8.))
                    .w_full()
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.track)
                    .children(
                        parts
                            .iter()
                            .map(|(name, n)| div().h_full().w(share(*n)).bg(color(name))),
                    ),
            )
            .children(parts.iter().map(|(name, n)| {
                let id = format!("context-{name}");
                div()
                    .debug_selector(move || id)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(8.)).rounded_full().bg(color(name)))
                    .child(div().flex_1().child(row(*name, format!("{n}"), theme)))
            }))
            .child(row(
                "Remaining",
                max.saturating_sub(used).to_string(),
                theme,
            ))
            .children(cached.map(|p| {
                row("Read from cache", format!("{p}%"), theme)
                    .debug_selector(|| "context-cached".to_string())
            }))
            .child(div().text_xs().text_color(theme.muted).child(
                "The total is what the server counted; the split is estimated from text length.",
            ))
            .when(fill.nearly_full(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(theme.warn)
                        .child("Nearly full. Start a new chat or delete old exchanges."),
                )
            });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(summary)
            .when(!sizes.is_empty(), |this| {
                this.child(
                    widgets::card(theme)
                        .child(widgets::section("ADDED OVER TIME", "per reply", theme))
                        .child(bars(
                            &sizes,
                            sizes.iter().copied().max().unwrap_or(1),
                            theme.accent,
                            theme,
                        )),
                )
            })
    }

    fn monitor_tab(&self, theme: &Theme) -> gpui::Div {
        let now = self.panel.history.last().cloned().unwrap_or_default();
        let graph = |title: &'static str,
                     value: Option<u64>,
                     detail: Option<String>,
                     of: fn(&Readings) -> Option<u64>,
                     tint: u32| {
            let past: Vec<u64> = self.panel.history.iter().filter_map(of).collect();
            widgets::card(theme)
                .child(row(
                    title,
                    value.map_or_else(|| "–".into(), |v| format!("{v}%")),
                    theme,
                ))
                .child(bars(&past, 100, rgb(tint).into(), theme))
                .children(detail.map(|d| div().text_xs().text_color(theme.muted).child(d)))
        };
        let memory = now.ram_used.zip(now.ram_total);
        let last = self.state.msgs.iter().rev().find_map(|m| m.usage.as_ref());
        let speed = |v: Option<f64>| v.map_or_else(|| "–".into(), |v| format!("{v:.0} tok/s"));
        let decode: Vec<u64> = self
            .state
            .msgs
            .iter()
            .filter_map(|m| m.usage.as_ref()?.decode_tps())
            .map(|v| v as u64)
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                widgets::card(theme)
                    .child(widgets::section("LAST REPLY", "", theme))
                    .child(row(
                        "Generation",
                        speed(last.and_then(|u| u.decode_tps())),
                        theme,
                    ))
                    .child(row(
                        "Prompt reading",
                        speed(last.and_then(|u| u.prefill_tps())),
                        theme,
                    ))
                    .child(row(
                        "First token",
                        last.map_or_else(
                            || "–".into(),
                            |u| format!("{:.1} s", u.first_token_ms as f64 / 1000.),
                        ),
                        theme,
                    ))
                    .when(!decode.is_empty(), |this| {
                        this.child(bars(
                            &decode,
                            decode.iter().copied().max().unwrap_or(1),
                            theme.accent,
                            theme,
                        ))
                    }),
            )
            .child(graph(
                "CPU",
                now.cpu_percent,
                None,
                |r| r.cpu_percent,
                0xff9500,
            ))
            .child(graph(
                "GPU",
                now.gpu_percent,
                now.gpu_bytes
                    .map(|b| format!("{} of memory in use by the GPU", gigabytes(b))),
                |r| r.gpu_percent,
                0xaf52de,
            ))
            .child(graph(
                "Memory",
                memory.map(|(used, total)| percent(used, total)),
                memory.map(|(used, total)| format!("{} of {}", gigabytes(used), gigabytes(total))),
                |r| {
                    r.ram_used
                        .zip(r.ram_total)
                        .map(|(used, total)| percent(used, total))
                },
                0x34c759,
            ))
            .children(
                now.milliwatts
                    .map(|mw| row("Power", format!("{:.1} W", mw as f64 / 1000.), theme)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Panel, PanelTab, breakdown, call_title, height, hits, host, percent};
    use gpui::px;

    #[test]
    fn bars_and_titles_read_right() {
        assert_eq!(height(1, 4), 0.25);
        assert_eq!(height(0, 0), 0.04);
        assert_eq!(call_title("web_search"), "Search results");
        assert_eq!(call_title("run_agent"), "run_agent");
    }

    #[test]
    fn the_chat_list_gives_way_to_the_panel_in_a_narrow_window() {
        let panel = |tab| Panel {
            tab,
            ..Panel::default()
        };
        assert!(panel(None).fits_beside_list(px(600.)));
        assert!(panel(Some(PanelTab::Context)).fits_beside_list(px(1212.)));
        assert!(!panel(Some(PanelTab::Terminal)).fits_beside_list(px(1212.)));
    }

    #[test]
    fn the_split_adds_up_to_what_the_server_counted() {
        // Short of the total: the rest has no text to explain it.
        assert_eq!(
            breakdown(&[("Messages", 40), ("Skills", 0)], 25),
            [("Messages", 10), ("Unattributed", 15)]
        );
        // Over the total: scaled down, never above it.
        assert_eq!(
            breakdown(&[("Messages", 120), ("MCP", 40)], 20),
            [("Messages", 15), ("MCP", 5)]
        );
        assert!(breakdown(&[("Messages", 8)], 0).is_empty());
    }

    #[test]
    fn a_search_result_is_read_back_as_pages() {
        let found =
            hits("T\nhttps://www.a.example/x\none\ntwo\n\nno address\n\nB\njavascript:x\ny");
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].title.as_str(), found[0].snippet.as_str()),
            ("T", "one two")
        );
        assert_eq!(host(&found[0].url), "a.example");
        assert_eq!(host("plain"), "plain");
        // A blank block has no title.
        assert_eq!(hits("\n\nT\nhttps://www.a.example/x\nsnip").len(), 1);
    }

    #[test]
    fn memory_is_a_share_of_the_total() {
        assert_eq!((percent(3, 4), percent(9, 0)), (75, 900));
    }

    #[test]
    fn every_category_has_its_own_colour() {
        let names = [
            "Messages",
            "Thinking",
            "Tool results",
            "System prompt",
            "Skills",
            "Tool catalog",
            "Project",
            "MCP",
            "Unattributed",
        ];
        for (i, a) in names.iter().enumerate() {
            for b in &names[i + 1..] {
                assert_ne!(super::color(a), super::color(b), "{a} {b}");
            }
        }
    }
}
