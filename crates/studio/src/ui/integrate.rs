//! Integrations page: copy a ready command for each tool.

use gpui::{ClipboardItem, Context, FontWeight, Window, div, prelude::*, px};

use crate::ServerCmds;
use crate::integrations::{self, Integration};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

pub struct IntegrateView {
    copied: Option<&'static str>,
    error: Option<String>,
}

impl IntegrateView {
    pub fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            copied: None,
            error: None,
        }
    }

    fn card(
        &self,
        tool: Integration,
        config: Option<(std::path::PathBuf, String)>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let name = tool.name;
        widgets::card(theme)
            .flex_none()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(36.))
                            .rounded_lg()
                            .bg(theme.accent_soft)
                            .child(widgets::icon(tool.icon, 20., theme.accent)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                            .child(div().text_xs().text_color(theme.muted).child(tool.note)),
                    )
                    .children(tool.command.clone().map(|command| {
                        widgets::button(
                            format!("copy-{name}"),
                            None,
                            if self.copied == Some(name) {
                                "Copied"
                            } else {
                                "Copy"
                            },
                            Kind::Primary,
                            false,
                            theme,
                            cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.error = None;
                                if let Some((path, body)) = &config
                                    && let Err(e) = std::fs::write(path, body)
                                {
                                    this.error =
                                        Some(format!("cannot write {}: {e}", path.display()));
                                } else {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        command.clone(),
                                    ));
                                    this.copied = Some(name);
                                }
                                cx.notify();
                            }),
                        )
                    })),
            )
            .children(tool.command.map(|command| {
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(theme.bg)
                    .font_family("Menlo")
                    .text_xs()
                    .child(command)
            }))
    }
}

impl gpui::Render for IntegrateView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let target = ServerCmds::live().and_then(|cmds| {
            let status = cmds.status()?;
            Ok((
                format!(
                    "{}/v1",
                    crate::address::base_url(
                        &crate::address::chosen(&status.host, &cmds.state_dir),
                        status.port
                    )
                ),
                cmds.state_dir,
            ))
        });
        let spec = crate::ui::active_model(cx);
        let page = div()
            .id("integrate-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .pt(px(36.))
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(widgets::page_title("Integrations"))
            .when_some(self.error.as_deref(), |this, e| {
                this.child(widgets::error_banner(e, &theme))
            });
        let (base_url, state_dir) = match target {
            Ok(target) => target,
            Err(e) => return page.child(widgets::error_banner(&e, &theme)),
        };
        let Some(spec) = spec else {
            return page.child(
                widgets::card(&theme)
                    .child("Load a model first, so the commands name the right one."),
            );
        };
        let config = (
            state_dir.join("opencode.json"),
            integrations::opencode_config(&base_url, &spec),
        );
        let cards: Vec<_> = integrations::all(&base_url, &spec, &state_dir)
            .into_iter()
            .map(|tool| {
                let config = (tool.name == "OpenCode").then(|| config.clone());
                self.card(tool, config, &theme, cx)
            })
            .collect();
        page.child(widgets::section(
            "CONNECT A TOOL",
            format!("{base_url} · {spec}"),
            &theme,
        ))
        .children(cards)
    }
}
