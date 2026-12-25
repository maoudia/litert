//! The MCP servers in Settings: switch, remove, add a known one or your own,
//! and copy those of other apps when asked.

use std::path::Path;

use gpui::{Context, Entity, SharedString, Window, div, prelude::*};

use super::ChatView;
use crate::mcp;
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

pub struct McpView {
    chat: Entity<ChatView>,
    name: Entity<TextInput>,
    target: Entity<TextInput>,
    /// The list of other apps' servers is open.
    reviewing: bool,
    error: Option<String>,
}

/// The mark, the name and what it runs.
fn about(icon: &'static str, title: String, detail: String, theme: &Theme) -> [gpui::Div; 2] {
    [
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(gpui::px(30.))
            .rounded_lg()
            .bg(theme.track)
            .child(widgets::icon(icon, 16., theme.fg)),
        div()
            .flex_1()
            .min_w_0()
            .child(div().text_sm().truncate().child(title))
            .child(
                div()
                    .text_xs()
                    .truncate()
                    .text_color(theme.muted)
                    .child(detail),
            ),
    ]
}

fn line(theme: &Theme, parts: [gpui::Div; 2]) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border.opacity(0.5))
        .children(parts)
}

impl McpView {
    pub fn new(chat: Entity<ChatView>, cx: &mut Context<Self>) -> Self {
        cx.observe(&chat, |_, _, cx| cx.notify()).detach();
        let name = cx.new(|cx| TextInput::new("Name (optional)", cx));
        let target = cx.new(|cx| TextInput::new("https://… or a command to run", cx));
        cx.subscribe(&target, |this, _, _: &TextInputEvent, cx| {
            this.add_typed(cx)
        })
        .detach();
        Self {
            chat,
            name,
            target,
            reviewing: false,
            error: None,
        }
    }

    /// Change the settings file, then read the servers again.
    fn change(
        &mut self,
        edit: impl FnOnce(&Path) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(home) = self.chat.read(cx).home.clone() else {
            return false;
        };
        self.error = edit(&home).err();
        self.chat.update(cx, |chat, cx| chat.look_around(cx));
        cx.notify();
        self.error.is_none()
    }

    fn add_typed(&mut self, cx: &mut Context<Self>) {
        let target = self.target.read(cx).content().trim().to_string();
        let Some(entry) = mcp::entry(&target) else {
            return;
        };
        let typed = self.name.read(cx).content().trim().to_string();
        let name = if typed.is_empty() {
            mcp::name_of(&target)
        } else {
            typed
        };
        if self.change(|home| mcp::add(home, &name, entry), cx) {
            for input in [&self.name, &self.target] {
                input.update(cx, |i, cx| i.set_content("", cx));
            }
        }
    }

    fn remove(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.change(|home| mcp::remove(home, name), cx) {
            self.chat
                .update(cx, |chat, cx| chat.forget_server(name, cx));
        }
    }

    fn added(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let chat = self.chat.read(cx);
        let rows: Vec<_> = chat
            .servers
            .iter()
            .map(|server| {
                (
                    server.name.clone(),
                    server.icon(),
                    format!("{}{}", server.name, chat.server_state(&server.name)),
                    server.target(),
                    chat.enabled.mcp.contains(&server.name),
                )
            })
            .collect();
        if rows.is_empty() {
            return widgets::card(theme).child(
                div()
                    .text_sm()
                    .text_color(theme.muted)
                    .child("No server added yet. Pick one below, add your own, or import."),
            );
        }
        widgets::card(theme).gap_1().children(rows.into_iter().map(
            |(name, icon, title, target, on)| {
                let (gone, flipped) = (name.clone(), name.clone());
                line(theme, about(icon, title, target, theme))
                    .child(widgets::button(
                        format!("server-remove-{name}"),
                        None,
                        "Remove",
                        Kind::Plain,
                        false,
                        theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.remove(&gone, cx)
                        }),
                    ))
                    .child(
                        widgets::switch(format!("server-{name}"), on, theme).on_click(cx.listener(
                            move |this, _: &gpui::ClickEvent, _w, cx| {
                                this.chat
                                    .update(cx, |chat, cx| chat.toggle_server(&flipped, cx))
                            },
                        )),
                    )
            },
        ))
    }

    fn catalog(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let have: Vec<String> = self
            .chat
            .read(cx)
            .servers
            .iter()
            .map(|s| s.name.clone())
            .collect();
        let rows = mcp::CATALOG.iter().map(|&(name, what, target)| {
            let added = have.iter().any(|n| n == name);
            line(
                theme,
                about(
                    mcp::icon_of(name),
                    format!("{name} · {what}"),
                    target.to_string(),
                    theme,
                ),
            )
            .child(widgets::button(
                format!("catalog-{name}"),
                None,
                if added { "Added" } else { "Add" },
                Kind::Plain,
                added,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    let entry = mcp::entry(target).unwrap_or_default();
                    this.change(|home| mcp::add(home, name, entry), cx);
                }),
            ))
        });
        widgets::card(theme).gap_1().children(rows)
    }

    fn own(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        widgets::card(theme).child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(gpui::px(180.)).child(self.name.clone()))
                .child(div().flex_1().min_w_0().child(self.target.clone()))
                .child(widgets::button(
                    "server-add",
                    None,
                    "Add",
                    Kind::Primary,
                    false,
                    theme,
                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.add_typed(cx)),
                )),
        )
    }

    /// Nothing is copied from another app until it is picked here.
    fn import(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let found = &self.chat.read(cx).importable;
        let card = widgets::card(theme).gap_1();
        if found.is_empty() {
            return card.child(
                div().text_sm().text_color(theme.muted).child(
                    "No other servers found in Claude, opencode, Copilot, VS Code or Cursor.",
                ),
            );
        }
        let ask = SharedString::from(format!(
            "{} set up in other apps. Import copies their settings, keys included, into ~/.lmkit/mcp.json.",
            found.len()
        ));
        let rows: Vec<_> = found
            .iter()
            .filter(|_| self.reviewing)
            .map(|s| {
                (
                    s.name.clone(),
                    s.icon(),
                    format!("{} · {}", s.name, s.from),
                    s.target(),
                )
            })
            .collect();
        card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(div().flex_1().min_w_0().text_sm().child(ask))
                .child(widgets::button(
                    "server-review",
                    None,
                    if self.reviewing { "Hide" } else { "Review" },
                    Kind::Plain,
                    false,
                    theme,
                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                        this.reviewing = !this.reviewing;
                        cx.notify();
                    }),
                )),
        )
        .children(rows.into_iter().map(|(name, icon, title, target)| {
            let picked = name.clone();
            line(theme, about(icon, title, target, theme)).child(widgets::button(
                format!("import-{name}"),
                None,
                "Import",
                Kind::Plain,
                false,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.change(|home| mcp::import(home, &picked), cx);
                }),
            ))
        }))
    }
}

impl gpui::Render for McpView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(widgets::section(
                "MCP SERVERS",
                "tools for the model; a server runs only while switched on",
                &theme,
            ))
            .children(
                self.error
                    .as_deref()
                    .map(|e| widgets::error_banner(e, &theme)),
            )
            .child(self.added(&theme, cx))
            .child(widgets::section("IMPORT", "from other apps", &theme))
            .child(self.import(&theme, cx))
            .child(widgets::section("WELL KNOWN", "one click to add", &theme))
            .child(self.catalog(&theme, cx))
            .child(widgets::section("YOUR OWN", "a URL or a command", &theme))
            .child(self.own(&theme, cx))
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::ui::testing::{Sandbox, click, roomy, settle, shown};

    #[gpui::test]
    fn servers_are_imported_only_when_asked_then_switched_and_removed(
        cx: &mut gpui::TestAppContext,
    ) {
        let sandbox = Sandbox::new();
        let home = sandbox.env.home.clone();
        let theirs = r#"{"mcpServers":{"gone":{"command":"/no/such/server"}}}"#;
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".claude.json"), theirs).unwrap();
        let cmds = sandbox.env.chat_cmds();
        let chat = cx.new(|cx| ChatView::with_cmds(cmds, cx));
        let (view, cx) = cx.add_window_view(|_, cx| McpView::new(chat.clone(), cx));
        roomy(cx);
        // Without a home there is nowhere to write.
        click(cx, "catalog-time");
        assert!(view.read_with(cx, |v, _| v.error.is_none()));
        chat.update(cx, |c, cx| c.set_home(home.clone(), cx));
        settle(cx, |cx| chat.read_with(cx, |c, _| !c.importable.is_empty()));

        // Their servers wait behind Review.
        assert!(!shown(cx, "import-gone") && !shown(cx, "server-gone"));
        click(cx, "server-review");
        click(cx, "import-gone");
        settle(cx, |cx| chat.read_with(cx, |c, _| c.servers.len() == 1));
        assert!(!shown(cx, "on:server-gone"), "added, not started");
        click(cx, "server-gone");
        assert!(shown(cx, "on:server-gone"));
        settle(cx, |cx| chat.read_with(cx, |c, _| c.connecting.is_empty()));
        assert!(chat.read_with(cx, |c, _| c.server_state("gone").contains("cannot start")));
        click(cx, "server-remove-gone");
        settle(cx, |cx| chat.read_with(cx, |c, _| c.servers.is_empty()));
        assert!(chat.read_with(cx, |c, _| c.enabled.mcp.is_empty()));
        assert_eq!(
            std::fs::read_to_string(home.join(".claude.json")).unwrap(),
            theirs
        );

        // A known one in one click, and your own; a name is used once.
        click(cx, "catalog-time");
        settle(cx, |cx| chat.read_with(cx, |c, _| c.servers.len() == 1));
        let typed = |name: &str, target: &str, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| {
                v.name.update(cx, |i, cx| i.set_content(name, cx));
                v.target.update(cx, |i, cx| i.set_content(target, cx));
            });
            cx.run_until_parked();
        };
        click(cx, "server-add");
        assert!(view.read_with(cx, |v, _| v.error.is_none()));
        typed("time", "https://a.test/mcp", cx);
        click(cx, "server-add");
        assert!(view.read_with(cx, |v, _| v.error.as_ref().unwrap().contains("already")));
        typed("", "https://a.test/mcp", cx);
        view.update(cx, |v, cx| {
            v.target.update(cx, |_, cx| cx.emit(TextInputEvent::Submit))
        });
        settle(cx, |cx| chat.read_with(cx, |c, _| c.servers.len() == 2));
        assert!(view.read_with(cx, |v, cx| v.target.read(cx).content().is_empty()));
        assert!(shown(cx, "server-a.test"));

        // A settings file gone bad is reported and left alone.
        std::fs::write(home.join(".lmkit/mcp.json"), "{").unwrap();
        click(cx, "server-remove-a.test");
        assert!(view.read_with(cx, |v, _| v.error.as_ref().unwrap().contains("JSON")));
    }
}
