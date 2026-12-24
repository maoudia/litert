//! Shared look: embedded line icons, buttons, cards, badges, segments.

use std::borrow::Cow;

use gpui::{
    App, AssetSource, ClickEvent, Div, FontWeight, Hsla, Pixels, SharedString, Stateful, Svg,
    Window, div, prelude::*, px, svg,
};

use super::brands::BRANDS;
use super::theme::Theme;

/// 24×24 stroke icons drawn for this app.
const ICONS: &[(&str, &str)] = &[
    (
        "gauge",
        r#"<path d="M4 18a9 9 0 1 1 16 0"/><path d="M12 14l4-5"/><circle cx="12" cy="14" r="1.5"/>"#,
    ),
    (
        "logs",
        r#"<rect x="4" y="3" width="16" height="18" rx="3"/><path d="M8 8h8M8 12h8M8 16h5"/>"#,
    ),
    (
        "chat",
        r#"<path d="M4 6a3 3 0 0 1 3-3h10a3 3 0 0 1 3 3v8a3 3 0 0 1-3 3H10l-6 4z"/><path d="M8 8h8M8 12h5"/>"#,
    ),
    (
        "cube",
        r#"<path d="M12 3l8 4.5v9L12 21l-8-4.5v-9z"/><path d="M4 7.5l8 4.5 8-4.5M12 12v9"/>"#,
    ),
    (
        "sliders",
        r#"<path d="M4 7h10M18 7h2M4 17h2M10 17h10"/><circle cx="16" cy="7" r="2"/><circle cx="8" cy="17" r="2"/>"#,
    ),
    (
        "cpu",
        r#"<rect x="6" y="6" width="12" height="12" rx="2"/><rect x="10" y="10" width="4" height="4"/><path d="M9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3"/>"#,
    ),
    (
        "gpu",
        r#"<rect x="2" y="7" width="20" height="11" rx="2"/><circle cx="9" cy="12.5" r="3"/><path d="M15 11h4M15 14h4M5 18v3M11 18v3"/>"#,
    ),
    (
        "npu",
        r#"<circle cx="12" cy="12" r="3"/><circle cx="5" cy="5" r="2"/><circle cx="19" cy="5" r="2"/><circle cx="5" cy="19" r="2"/><circle cx="19" cy="19" r="2"/><path d="M6.5 6.5l3.4 3.4M17.5 6.5l-3.4 3.4M6.5 17.5l3.4-3.4M17.5 17.5l-3.4-3.4"/>"#,
    ),
    (
        "spark",
        r#"<path d="M12 3l2 6 6 2-6 2-2 6-2-6-6-2 6-2z"/><path d="M19 17v4M17 19h4"/>"#,
    ),
    ("bolt", r#"<path d="M13 2L4 14h7l-1 8 9-12h-7z"/>"#),
    ("eject", r#"<path d="M12 5l8 10H4z"/><path d="M4 19h16"/>"#),
    ("play", r#"<path d="M7 4l13 8-13 8z"/>"#),
    (
        "stop",
        r#"<rect x="6" y="6" width="12" height="12" rx="2"/>"#,
    ),
    (
        "refresh",
        r#"<path d="M20 11a8 8 0 0 0-14-5L4 8M4 4v4h4M4 13a8 8 0 0 0 14 5l2-2M20 20v-4h-4"/>"#,
    ),
    (
        "sun",
        r#"<circle cx="12" cy="12" r="4"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2"/>"#,
    ),
    (
        "moon",
        r#"<path d="M20 14.5A8.5 8.5 0 0 1 9.500 4a8.5 8.5 0 1 0 10.5 10.500z"/>"#,
    ),
    (
        "monitor",
        r#"<rect x="3" y="4" width="18" height="12" rx="2"/><path d="M8 20h8M12 16v4"/>"#,
    ),
    (
        "folder",
        r#"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"#,
    ),
    ("download", r#"<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>"#),
    (
        "more",
        r#"<circle cx="5" cy="12" r="1.5"/><circle cx="12" cy="12" r="1.5"/><circle cx="19" cy="12" r="1.5"/>"#,
    ),
    (
        "plug",
        r#"<path d="M9 7V3M15 7V3M7 7h10v4a5 5 0 0 1-10 0zM12 16v5"/>"#,
    ),
    (
        "server",
        r#"<rect x="3" y="4" width="18" height="7" rx="2"/><rect x="3" y="13" width="18" height="7" rx="2"/><path d="M7 7.5h.01M7 16.5h.01"/>"#,
    ),
    (
        "trash",
        r#"<path d="M4 7h16M10 7V4h4v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/>"#,
    ),
    (
        "copy",
        r#"<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h8"/>"#,
    ),
    (
        "code",
        r#"<path d="M8 6l-6 6 6 6M16 6l6 6-6 6M14 4l-4 16"/>"#,
    ),
    (
        "terminal",
        r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M7 9l3 3-3 3M12 15h5"/>"#,
    ),
    (
        "braces",
        r#"<path d="M9 4c-4 0 0 8-5 8 5 0 1 8 5 8M15 4c4 0 0 8 5 8-5 0-1 8-5 8"/>"#,
    ),
    (
        "link",
        r#"<path d="M10 14a4 4 0 0 0 6 0l3-3a4 4 0 0 0-6-6l-1 1M14 10a4 4 0 0 0-6 0l-3 3a4 4 0 0 0 6 6l1-1"/>"#,
    ),
    ("external", r#"<path d="M7 17L17 7M8 7h9v9"/>"#),
    (
        "asterisk",
        r#"<path d="M12 3v18M4 7.500l16 9M20 7.5l-16 9"/>"#,
    ),
    (
        "clip",
        r#"<path d="M20 11l-8 8a5 5 0 0 1-7-7l9-9a3.500 3.500 0 0 1 5 5l-9 9a2 2 0 0 1-3-3l8-8"/>"#,
    ),
    (
        "mic",
        r#"<rect x="9" y="3" width="6" height="12" rx="3"/><path d="M5 11a7 7 0 0 0 14 0M12 18v3"/>"#,
    ),
    (
        "speaker",
        r#"<path d="M11 5L6 9H3v6h3l5 4z"/><path d="M15.500 8.500a5 5 0 0 1 0 7M18.500 6a8 8 0 0 1 0 12"/>"#,
    ),
    (
        "database",
        r#"<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.700 3.600 3 8 3s8-1.300 8-3V6M4 12c0 1.700 3.600 3 8 3s8-1.300 8-3"/>"#,
    ),
    (
        "brain",
        r#"<path d="M12 5a3 3 0 0 0-6 .1 4 4 0 0 0-2.500 5.800 4 4 0 0 0 .500 6.600A4 4 0 1 0 12 18z"/><path d="M12 5a3 3 0 0 1 6 .1 4 4 0 0 1 2.500 5.800 4 4 0 0 1-.500 6.600A4 4 0 1 1 12 18"/><path d="M15 13a4.500 4.500 0 0 1-3-4 4.500 4.500 0 0 1-3 4M17.500 10.500h.500M6 10.500h.500"/>"#,
    ),
    (
        "persona",
        r#"<circle cx="10" cy="8" r="4"/><path d="M3 21a7 7 0 0 1 12-5M19 12v6M16 15h6"/>"#,
    ),
    (
        "pencil",
        r#"<path d="M17 3a2.800 2.800 0 0 1 4 4L8 20l-5 1 1-5z"/><path d="M15 5l4 4"/>"#,
    ),
    (
        "continue",
        r#"<path d="M4 6h16M4 12h10M4 18h6M14 18h6M17 15l3 3-3 3"/>"#,
    ),
    (
        "globe",
        r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18 14 14 0 0 1 0-18"/>"#,
    ),
    (
        "book",
        r#"<path d="M5 4a2 2 0 0 1 2-2h12v17H7a2 2 0 0 0-2 2zM5 21a2 2 0 0 0 2 1h12v-3"/><path d="M9 7h6M9 11h6"/>"#,
    ),
    ("close", r#"<path d="M6 6l12 12M18 6L6 18"/>"#),
    ("plus", r#"<path d="M12 5v14M5 12h14"/>"#),
    (
        "panel",
        r#"<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M15 4v16"/>"#,
    ),
    (
        "fork",
        r#"<circle cx="6" cy="6" r="2.5"/><circle cx="18" cy="6" r="2.5"/><circle cx="12" cy="18" r="2.5"/><path d="M6 8.5v1a3 3 0 0 0 3 3h6a3 3 0 0 0 3-3v-1M12 12.5v3"/>"#,
    ),
    ("send", r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#),
];

/// The desktop icon, reused inside the window.
pub const APP_ICON: &str = "app-icon.png";

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path == APP_ICON {
            return Ok(Some(Cow::Borrowed(include_bytes!(
                "../../icons/128x128@2x.png"
            ))));
        }
        if let Some((_, mark)) = BRANDS.iter().find(|(name, _)| path == *name) {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="black"><path d="{mark}"/></svg>"#
            );
            return Ok(Some(Cow::Owned(svg.into_bytes())));
        }
        Ok(ICONS.iter().find(|(name, _)| path == *name).map(|(_, body)| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round">{body}</svg>"#
            );
            Cow::Owned(svg.into_bytes())
        }))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .chain(BRANDS)
            .map(|(name, _)| (*name).into())
            .collect())
    }
}

/// Where the loading bar's left edge is: from just off the left to the right.
fn sweep(delta: f32) -> f32 {
    delta * 1.3 - 0.3
}

/// A model load in progress. The server reports no percentage, so the bar
/// only shows that work goes on, next to the time taken and its last words.
pub fn loading(id: &str, seconds: u64, log_line: &str, theme: &Theme) -> Div {
    use gpui::{Animation, AnimationExt, relative};
    let bar = div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(theme.accent_soft)
        .child(
            div()
                .h_full()
                .w(relative(0.3))
                .rounded_full()
                .bg(theme.accent)
                .with_animation(
                    "loading-bar",
                    Animation::new(std::time::Duration::from_millis(1400)).repeat(),
                    |this, delta| this.ml(relative(sweep(delta))),
                ),
        );
    div()
        .debug_selector(|| "loading".to_string())
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .child(div().text_sm().child(format!("Loading {id} · {seconds} s")))
        .child(bar)
        .children((!log_line.is_empty()).then(|| {
            div()
                .debug_selector(|| "loading-log".to_string())
                .text_xs()
                .text_color(theme.muted)
                .truncate()
                .child(log_line.to_string())
        }))
}

/// The accelerators a model runs on, each with its icon.
pub fn accelerators(id: &str, runs: &[crate::engine::Backend], theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .children(runs.iter().map(|b| {
            let name = format!("runs-{id}-{}", b.id());
            div()
                .debug_selector(move || name)
                .flex()
                .gap_1()
                .items_center()
                .px_2()
                .py_0p5()
                .rounded_md()
                .bg(theme.accent_soft)
                .text_xs()
                .text_color(theme.accent)
                .child(icon(b.id(), 12., theme.accent))
                .child(b.label())
        }))
}

/// The name of an icon-only control, shown on hover.
struct Tip(&'static str);

impl gpui::Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.card)
            .shadow_md()
            .text_xs()
            .text_color(theme.fg)
            .child(self.0)
    }
}

/// A quiet icon button for the actions under a message.
pub fn icon_button(
    id: impl Into<SharedString>,
    icon_name: &'static str,
    tip: &'static str,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id: SharedString = id.into();
    let selector = id.clone();
    let hover = theme.hover;
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .p_1()
        .rounded_md()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .tooltip(move |_, cx| cx.new(|_| Tip(tip)).into())
        .on_click(on_click)
        .child(icon(icon_name, 14., theme.muted))
}

pub fn icon(name: &'static str, size: f32, color: Hsla) -> Svg {
    svg()
        .path(name)
        .size(px(size))
        .flex_none()
        .text_color(color)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Primary,
    /// Switched on or selected: tinted rather than filled.
    Tinted,
    Plain,
    Danger,
}

pub fn button(
    id: impl Into<SharedString>,
    icon_name: Option<&'static str>,
    label: impl Into<SharedString>,
    kind: Kind,
    disabled: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let (id, label, on_click) = (id.into(), label.into(), Box::new(on_click));
    build_button(id, icon_name, label, kind, disabled, theme, on_click)
}

/// A narrow chat bar control whose icon already says what it is: the name
/// shows on hover, and `label` only says how much is on.
#[allow(clippy::too_many_arguments)]
pub fn chip(
    id: &'static str,
    icon_name: &'static str,
    tip: &'static str,
    label: String,
    kind: Kind,
    disabled: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    build_button(
        id.into(),
        Some(icon_name),
        label.into(),
        kind,
        disabled,
        theme,
        Box::new(on_click),
    )
    .px_2()
    .gap_1()
    .tooltip(move |_, cx| cx.new(|_| Tip(tip)).into())
}

fn lifted(kind: Kind) -> bool {
    kind == Kind::Plain
}

type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// `button` without the generics, so there is one copy of it.
fn build_button(
    id: SharedString,
    icon_name: Option<&'static str>,
    label: SharedString,
    kind: Kind,
    disabled: bool,
    theme: &Theme,
    on_click: OnClick,
) -> Stateful<Div> {
    let (bg, fg) = match kind {
        Kind::Primary => (theme.accent, theme.on_accent),
        Kind::Tinted => (theme.accent_soft, theme.accent),
        Kind::Plain => (theme.card, theme.fg),
        Kind::Danger => (theme.danger_bg, theme.danger),
    };
    let selector = id.to_string();
    let selector_off = selector.clone();
    div()
        .id(id)
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .px_3()
        .py_1()
        .rounded_lg()
        .bg(bg)
        // A plain button is white on white cards: a hairline and a shadow lift it.
        .when(lifted(kind), |this| {
            this.border_1().border_color(theme.border).shadow_sm()
        })
        .text_color(fg)
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .children(mark(disabled, format!("off:{selector_off}")))
        .when_some(icon_name, |this, name| this.child(icon(name, 15., fg)))
        .when(!label.is_empty(), |this| this.child(label))
        .when(disabled, |this| this.opacity(0.45))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(|s| s.opacity(0.85))
                .on_click(on_click)
        })
}

/// One cell of a segmented control.
pub fn segment(
    id: impl Into<SharedString>,
    icon_name: &'static str,
    label: impl Into<SharedString>,
    active: bool,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if active { theme.fg } else { theme.muted };
    let id: SharedString = id.into();
    let selector = id.to_string();
    let selected = mark(active, format!("on:{id}"));
    let label: SharedString = label.into();
    div()
        .id(id)
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_md()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .cursor_pointer()
        .map(|this| {
            if active {
                this.bg(theme.selected).shadow_sm()
            } else {
                this.hover(|s| s.bg(theme.hover))
            }
        })
        .children(selected)
        .when(!icon_name.is_empty(), |this| {
            this.child(icon(icon_name, 14., fg))
        })
        .when(!label.is_empty(), |this| this.child(label))
        .on_click(on_click)
}

pub fn segmented(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .gap_0p5()
        .p_0p5()
        .rounded_lg()
        .bg(theme.track)
}

/// The one on/off control. It carries no click of its own inside a row that
/// already has one.
pub fn switch(id: impl Into<SharedString>, on: bool, theme: &Theme) -> gpui::Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id.clone())
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .w(gpui::px(34.))
        .h(gpui::px(20.))
        .px(gpui::px(2.))
        .rounded_full()
        .cursor_pointer()
        .bg(if on {
            theme.accent
        } else {
            theme.muted.opacity(0.35)
        })
        .when(on, |this| this.justify_end())
        .children(mark(on, format!("on:{id}")))
        .child(
            div()
                .size(gpui::px(16.))
                .rounded_full()
                .bg(gpui::white())
                .shadow_sm(),
        )
}

pub fn card(theme: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .p_4()
        .gap_3()
        .rounded_xl()
        .border_1()
        .border_color(theme.border)
        .bg(theme.card)
}

pub fn badge(label: impl Into<SharedString>, fg: Hsla, bg: Hsla) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .px_2()
        .rounded_full()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .bg(bg)
        .child(label.into())
}

/// Small grey section title above a card.
pub fn section(title: &'static str, detail: impl Into<SharedString>, theme: &Theme) -> Div {
    div()
        .flex()
        .gap_2()
        .items_baseline()
        .text_color(theme.muted)
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(div().text_xs().child(detail.into()))
}

pub fn page_title(title: &'static str) -> Div {
    div().text_2xl().font_weight(FontWeight::BOLD).child(title)
}

pub fn error_banner(message: &str, theme: &Theme) -> Div {
    div()
        .p_3()
        .rounded_lg()
        .bg(theme.danger_bg)
        .text_sm()
        .text_color(theme.danger)
        .child(message.to_string())
}

/// A dot no one sees that lets the UI tests read a state shown only by colour
/// or opacity: `on:{id}` for the selected control, `off:{id}` for a disabled one.
pub fn mark(on: bool, name: String) -> Option<Div> {
    on.then(|| div().absolute().size_px().debug_selector(move || name))
}

/// Whether a list scrolled to `offset` out of `max` is within `slack` of its
/// end, so it should keep following new lines.
pub fn near_end(offset: Pixels, max: Pixels, slack: Pixels) -> bool {
    offset <= -max + slack
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, TestAppContext, px};

    struct Controls;

    impl gpui::Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = Theme::new(cx);
            let pill = |id: &'static str, label: &'static str, disabled| {
                button(
                    id,
                    Some("trash"),
                    label,
                    Kind::Plain,
                    disabled,
                    &theme,
                    |_, _, _| {},
                )
            };
            div()
                .flex()
                .items_start()
                .child(pill("bare", "", true))
                .child(pill("named", "a long label", false))
                .child(segment("seg-bare", "cpu", "", false, &theme, |_, _, _| {}))
                .child(segment(
                    "seg-named",
                    "cpu",
                    "a long label",
                    true,
                    &theme,
                    |_, _, _| {},
                ))
        }
    }

    #[gpui::test]
    fn labels_take_room_and_states_are_marked(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Controls);
        cx.run_until_parked();
        let mut width = |id| cx.debug_bounds(id).unwrap().size.width;
        assert!(width("named") > width("bare") + px(40.));
        assert!(width("seg-named") > width("seg-bare") + px(40.));
        assert!(cx.debug_bounds("off:bare").is_some() && cx.debug_bounds("off:named").is_none());
        assert!(cx.debug_bounds("on:seg-named").is_some());
        assert!(cx.debug_bounds("on:seg-bare").is_none());
        for id in ["named", "seg-bare", "seg-named"] {
            let middle = cx.debug_bounds(id).unwrap().center();
            cx.simulate_click(middle, gpui::Modifiers::default());
        }
    }

    #[test]
    fn a_list_follows_only_near_its_end() {
        let near = |offset| near_end(px(offset), px(100.), px(40.));
        assert!(near(-100.) && near(-60.));
        assert!(!near(-59.) && !near(0.));
    }

    #[test]
    fn the_loading_bar_sweeps_from_off_screen_to_the_end() {
        assert!((sweep(0.) + 0.3).abs() < 1e-6 && (sweep(1.) - 1.0).abs() < 1e-6);
        assert!((sweep(0.5) - 0.35).abs() < 1e-6);
    }

    #[test]
    fn every_icon_is_served_as_svg() {
        for (name, _) in ICONS.iter().chain(BRANDS) {
            let bytes = Assets.load(name).unwrap().expect(name);
            assert!(bytes.starts_with(b"<svg"));
        }
        assert!(Assets.load("nope").unwrap().is_none());
        assert!(
            Assets
                .load(APP_ICON)
                .unwrap()
                .unwrap()
                .starts_with(b"\x89PNG")
        );
        for vendor in crate::catalog::Npu::ALL {
            let mark = Assets.load(vendor.icon()).unwrap().unwrap();
            assert!(String::from_utf8_lossy(&mark).contains(r#"fill="black""#));
        }
        assert_eq!(Assets.list("").unwrap().len(), ICONS.len() + BRANDS.len());
    }

    #[test]
    fn only_a_plain_button_is_lifted() {
        assert!(lifted(Kind::Plain) && !lifted(Kind::Tinted));
    }
}
