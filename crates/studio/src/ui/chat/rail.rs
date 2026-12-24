//! The marks beside the transcript, one per question: hover one to read what
//! was asked and answered, click it to go there.

use gpui::{Context, FontWeight, div, prelude::*, px};

use super::ChatView;
use crate::chat_state::{ChatMsg, Role};
use crate::ui::theme::Theme;

/// The first line with something on it.
fn gist(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default()
        .chars()
        .take(120)
        .collect()
}

/// A mark's length, `away` marks from the one under the pointer.
fn length(away: Option<usize>) -> f32 {
    match away {
        Some(0) => 44.,
        Some(1) => 30.,
        Some(2) => 20.,
        _ => 14.,
    }
}

impl ChatView {
    /// Nothing to jump between until there are two questions.
    pub(super) fn rail(
        &self,
        msgs: &[ChatMsg],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let asked: Vec<usize> = (0..msgs.len())
            .filter(|&i| msgs[i].role == Role::User)
            .collect();
        if asked.len() < 2 {
            return None;
        }
        let hovered = asked.iter().position(|&i| Some(i) == self.rail_hover);
        let view = self.scroll.bounds();
        let marks = asked.iter().enumerate().map(|(n, &i)| {
            let end = asked.get(n + 1).copied().unwrap_or(msgs.len());
            // As the transcript was last painted.
            let in_view = (i..end).any(|m| {
                self.scroll
                    .bounds_for_item(m)
                    .is_some_and(|b| b.bottom() > view.top() && b.top() < view.bottom())
            });
            let away = hovered.map(|h| h.abs_diff(n));
            let card = (away == Some(0)).then(|| {
                let reply = msgs[i..end]
                    .iter()
                    .filter(|m| m.role == Role::Assistant)
                    .map(|m| gist(&m.content))
                    .rfind(|g| !g.is_empty());
                div()
                    .debug_selector(move || format!("rail-card-{i}"))
                    .absolute()
                    .left(px(56.))
                    .top(px(-24.))
                    .w(px(320.))
                    .p_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.card)
                    .shadow_lg()
                    .text_sm()
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(gist(&msgs[i].content)),
                    )
                    .children(reply.map(|r| div().truncate().text_color(theme.muted).child(r)))
            });
            div()
                .id(("rail", i))
                .debug_selector(move || format!("rail-{i}"))
                .relative()
                .flex()
                .items_center()
                .h(px(9.))
                .w(px(48.))
                .cursor_pointer()
                .child(
                    div().h(px(2.)).w(px(length(away))).rounded_full().bg(theme
                        .muted
                        .opacity(if away == Some(0) || in_view { 0.9 } else { 0.3 })),
                )
                .children(card.map(gpui::deferred))
                .on_hover(cx.listener(move |view, over: &bool, _w, cx| {
                    if *over {
                        view.rail_hover = Some(i);
                    } else if view.rail_hover == Some(i) {
                        view.rail_hover = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                    view.scroll.scroll_to_top_of_item(i);
                    cx.notify();
                }))
        });
        Some(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(8.))
                .flex()
                .flex_col()
                .justify_center()
                .children(marks),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_marks_reach_out_and_the_card_reads_one_line() {
        assert_eq!(
            [Some(0), Some(1), Some(2), Some(3), None].map(length),
            [44., 30., 20., 14., 14.]
        );
        assert_eq!(gist("\n  Hello  \nmore"), "Hello");
        assert_eq!(gist(""), "");
        assert_eq!(gist(&"a".repeat(200)).len(), 120);
    }
}
