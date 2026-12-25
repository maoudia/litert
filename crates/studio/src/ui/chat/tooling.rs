//! The chat's tools: the Search, Tools and Skills switches, the cards of what
//! the model asks to run, and the loop that hands results back to it.

use gpui::{Context, FontWeight, SharedString, div, prelude::*};
use lmkit_core::openai::ToolCall;

use super::{ChatView, Menu, Thinking, Turn, menu_hint, menu_panel, menu_title, state_dir_of};
use crate::chat_state::Call;
use crate::mcp;
use crate::skills;
use crate::tools::{self, Approval, Enabled, MAX_ROUNDS};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

pub(super) fn brief(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_string(),
    }
}

/// What a call asks for, whole: the words searched, the page or the command,
/// without
/// the JSON around them. Anything else is shown as sent, since it is approved
/// from what is shown.
pub(super) fn asked(name: &str, arguments: &str) -> String {
    let key = match name {
        "web_search" => "query",
        "web_fetch" => "url",
        // The only thing they read, so nothing that runs is left out.
        "run_command" | "terminal_run" => "command",
        _ => return arguments.to_string(),
    };
    serde_json::from_str::<serde_json::Value>(arguments)
        .ok()
        .and_then(|value| value[key].as_str().map(str::to_string))
        .unwrap_or_else(|| arguments.to_string())
}

/// What "Always allow" would cover: this exact command, writes to this one
/// file, or else the tool. A terminal command is tied to `machine`, the one
/// its terminal is on.
fn grant(call: &ToolCall, machine: Option<&str>) -> Option<(String, String)> {
    let what = match call.name.as_str() {
        super::terminal::TOOL => format!("{}\n{}", machine?, call.arguments),
        "run_command" => call.arguments.clone(),
        // No path to tie it to: nothing to remember.
        "write_file" => serde_json::from_str::<serde_json::Value>(&call.arguments).ok()?["path"]
            .as_str()?
            .to_string(),
        _ => String::new(),
    };
    Some((call.name.clone(), what))
}

/// The same, in words.
fn covers(name: &str) -> &'static str {
    match name {
        "run_command" => "this exact command",
        super::terminal::TOOL => "this exact command on this machine",
        "write_file" => "writing this file",
        _ => "this tool",
    }
}

/// How a chat-bar switch looks with `n` things on.
fn lit(n: usize) -> Kind {
    if n == 0 { Kind::Plain } else { Kind::Tinted }
}

/// The icon of a tool, by name.
/// What a call is about, in a few words: the first text among its arguments.
fn subject(arguments: &str) -> String {
    let first = serde_json::from_str::<serde_json::Value>(arguments)
        .ok()
        .and_then(|value| {
            let fields = value.as_object()?;
            fields.values().find_map(|v| v.as_str().map(str::to_string))
        });
    let line = first.unwrap_or(arguments.to_string()).replace('\n', " ");
    brief(&line, 80)
}

fn icon_of(name: &str) -> &'static str {
    match name {
        "web_search" | "web_fetch" => "globe",
        "run_command" => "terminal",
        "read_file" | "write_file" => "folder",
        "load_skill" => "book",
        _ => "plug",
    }
}

/// What the model is told when the user says no.
const REFUSED: &str = "The user refused this call.";

/// Skills listed while a `/` is typed; typing on narrows them.
const SLASH_ROWS: usize = 6;

impl ChatView {
    /// Where the user's files, skills and server settings are.
    pub fn set_home(&mut self, home: std::path::PathBuf, cx: &mut Context<Self>) {
        self.home = Some(home);
        self.look_around(cx);
    }

    /// Find the skills and MCP servers installed right now.
    pub(in crate::ui) fn look_around(&mut self, cx: &mut Context<Self>) {
        let Some(home) = self.home.clone() else {
            return;
        };
        let folder = self.folder().unwrap_or(home.clone());
        let task = cx.background_spawn(async move {
            (
                skills::find_in(&home, &folder),
                mcp::installed(&home),
                mcp::importable(&home),
            )
        });
        cx.spawn(async move |this, cx| {
            let (skills, servers, importable) = task.await;
            let _ = this.update(cx, |view, cx| {
                view.skills = skills;
                view.servers = servers;
                view.importable = importable;
                for name in view.enabled.mcp.clone() {
                    view.connect(&name, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn keep(&mut self, cx: &mut Context<Self>) {
        if let Some(Err(e)) = state_dir_of(&self.cmds).map(|dir| self.enabled.save(&dir)) {
            self.state.error = Some(format!("could not save the tool settings: {e}"));
        }
        cx.notify();
    }

    /// Start an enabled MCP server and learn its tools.
    pub(super) fn connect(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(server) = self.servers.iter().find(|s| s.name == name).cloned() else {
            return;
        };
        if self.hub.count(name).is_some() || !self.connecting.insert(name.to_string()) {
            return;
        }
        self.mcp_errors.remove(name);
        let hub = self.hub.clone();
        let task = cx.background_spawn(async move { (hub.connect(&server), server.name) });
        cx.spawn(async move |this, cx| {
            let (result, name) = task.await;
            let _ = this.update(cx, |view, cx| {
                view.connecting.remove(&name);
                if let Err(e) = result {
                    view.mcp_errors.insert(name.clone(), e);
                }
                // Switched off while it was starting.
                if !view.enabled.mcp.contains(&name) {
                    view.hub.disconnect(&name);
                }
                cx.notify();
            });
        })
        .detach();
    }

    #[cfg(all(test, unix))]
    pub(in crate::ui) fn has_importable(&self) -> bool {
        !self.importable.is_empty()
    }

    /// Drop what was chosen about a server that is gone.
    pub(super) fn forget_server(&mut self, name: &str, cx: &mut Context<Self>) {
        self.hub.disconnect(name);
        self.mcp_errors.remove(name);
        self.enabled.mcp.retain(|n| n != name);
        self.keep(cx);
    }

    /// The added servers that are switched on.
    fn servers_on(&self) -> usize {
        let on = |s: &&mcp::Server| self.enabled.mcp.contains(&s.name);
        self.servers.iter().filter(on).count()
    }

    /// Starting, the number of tools, or why it failed.
    pub(super) fn server_state(&self, name: &str) -> String {
        if self.connecting.contains(name) {
            " · starting…".to_string()
        } else if let Some(e) = self.mcp_errors.get(name) {
            format!(" · {e}")
        } else {
            self.hub
                .count(name)
                .map_or_else(String::new, |n| format!(" · {n} tools"))
        }
    }

    pub(super) fn toggle_server(&mut self, name: &str, cx: &mut Context<Self>) {
        Enabled::flip(&mut self.enabled.mcp, name);
        if self.enabled.mcp.iter().any(|n| n == name) {
            self.connect(name, cx);
        } else {
            self.hub.disconnect(name);
            self.mcp_errors.remove(name);
        }
        self.keep(cx);
    }

    /// Whether the loaded model is known not to call tools.
    fn model_lacks_tools(&self, cx: &gpui::App) -> bool {
        self.model_info(cx).is_some_and(|info| !info.tools)
    }

    /// The tool definitions to offer with the next request.
    pub(super) fn offered(&self, cx: &gpui::App) -> Vec<serde_json::Value> {
        if self.model_lacks_tools(cx) {
            return Vec::new();
        }
        let mut offered = tools::builtin(&self.enabled);
        offered.extend(self.hub.definitions(&self.enabled.mcp));
        offered.extend(self.terminal_tool());
        offered
    }

    /// What the system prompt says about the enabled skills.
    pub(super) fn skill_catalog(&self) -> Option<String> {
        let on: Vec<&skills::Skill> = self
            .skills
            .iter()
            .filter(|s| self.enabled.skills.contains(&s.name))
            .collect();
        skills::catalog(&on)
    }

    /// The skill called last in the conversation, `prompt` included: it holds
    /// until another is called.
    pub(super) fn called_skill<'a>(
        &self,
        prompt: &'a str,
        sent: &'a [crate::chat_state::ChatMsg],
    ) -> Option<skills::Skill> {
        let earlier = sent
            .iter()
            .rev()
            .filter(|m| m.role == crate::chat_state::Role::User);
        std::iter::once(prompt)
            .chain(earlier.map(|m| m.content.as_str()))
            .find_map(|text| skills::called(&self.skills, text))
            .cloned()
    }

    /// The skills the `/` being typed can still name, above the composer.
    pub(super) fn slash_list(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let typed = self.input.read(cx).content().to_string();
        let found = skills::starting(&self.skills, &typed);
        let rows: Vec<_> = found
            .iter()
            .take(SLASH_ROWS)
            .map(|skill| {
                let name = skill.name.clone();
                let about: String = skill.description.chars().take(70).collect();
                div().flex().child(widgets::button(
                    format!("slash-{name}"),
                    None,
                    format!("/{name}  {about}"),
                    Kind::Plain,
                    false,
                    theme,
                    cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                        view.fill_slash(&name, cx)
                    }),
                ))
            })
            .collect();
        (!rows.is_empty()).then(|| div().flex().flex_col().gap_1().children(rows))
    }

    fn fill_slash(&mut self, name: &str, cx: &mut Context<Self>) {
        let whole = format!("/{name} ");
        self.input
            .update(cx, |input, cx| input.set_content(&whole, cx));
    }

    /// Tab takes the first skill on the list.
    pub(super) fn complete_slash(&mut self, cx: &mut Context<Self>) {
        let typed = self.input.read(cx).content().to_string();
        if let Some(name) = skills::starting(&self.skills, &typed)
            .first()
            .map(|s| s.name.clone())
        {
            self.fill_slash(&name, cx);
        }
    }

    /// Run what may run by itself; once every call has its result, give them
    /// to the model.
    pub(super) fn advance(&mut self, cx: &mut Context<Self>) {
        if self.state.busy || self.sending {
            return;
        }
        let Some(reply) = self.state.msgs.last().filter(|m| !m.calls.is_empty()) else {
            return;
        };
        if reply.calls.iter().all(|c| c.result.is_some()) {
            if self.rounds >= MAX_ROUNDS {
                self.notice = Some(format!("Stopped after {MAX_ROUNDS} rounds of tool calls."));
                cx.notify();
                return;
            }
            self.rounds += 1;
            self.start(String::new(), Turn::Resume, cx);
            return;
        }
        // A tool switched off since it was allowed does not run by itself.
        let offered = self.offered(cx);
        let granted = |call: &ToolCall| {
            grant(call, self.machine()).is_some_and(|g| self.allowed.contains(&g))
                && offered
                    .iter()
                    .any(|t| t["function"]["name"] == call.name.as_str())
        };
        let context = self.tool_context(cx);
        let free: Vec<String> = reply
            .calls
            .iter()
            .filter(|c| c.result.is_none() && !c.running)
            .filter(|c| {
                let read_only = self.hub.read_only(&c.call.name, &self.enabled.mcp)
                    || context.plain_read(&c.call);
                tools::runs_unasked(&c.call, &self.enabled, read_only) || granted(&c.call)
            })
            .map(|c| c.call.id.clone())
            .collect();
        for id in free {
            self.run_call(&id, cx);
        }
    }

    fn tool_context(&self, cx: &gpui::App) -> tools::Context {
        let agent = self.cmds.as_ref().ok().and_then(|c| {
            let (host, port) = c.addr().ok()?;
            Some(crate::agent::Config {
                watch: self.helper.clone(),
                host,
                port,
                model: crate::ui::active_model(cx)?,
                window: self.saved("max_num_tokens", cx).unwrap_or(4096),
            })
        });
        tools::Context {
            agent,
            home: self.home.clone().unwrap_or_else(|| ".".into()),
            folder: self.folder().unwrap_or_else(|| ".".into()),
            enabled: self.enabled.clone(),
        }
    }

    fn call_mut(&mut self, id: &str) -> Option<&mut Call> {
        self.state
            .msgs
            .last_mut()?
            .calls
            .iter_mut()
            .find(|c| c.call.id == id)
    }

    /// Whether a tool is at work.
    pub(super) fn running(&self) -> bool {
        self.state
            .msgs
            .last()
            .is_some_and(|m| m.calls.iter().any(|c| c.running))
    }

    /// The user allowed call `id`, or it needs no asking.
    pub(super) fn run_call(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(call) = self
            .call_mut(id)
            .filter(|c| c.result.is_none() && !c.running)
        else {
            return;
        };
        call.running = true;
        let call: ToolCall = call.call.clone();
        if call.name == super::terminal::TOOL {
            self.run_in_terminal(id.to_string(), call, cx);
            cx.notify();
            return;
        }
        if call.name == crate::agent::TOOL {
            self.helper.reset();
            // The card follows the helper's steps while it works.
            cx.spawn(async move |this, cx| {
                let mut on = true;
                while on {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(300))
                        .await;
                    on = this
                        .update(cx, |view, cx| {
                            cx.notify();
                            view.running()
                        })
                        .unwrap_or(false);
                }
            })
            .detach();
        }
        let hub = self.hub.clone();
        let context = self.tool_context(cx);
        let id = id.to_string();
        let task = cx.background_spawn(async move {
            hub.call(&call.name, &context.enabled.mcp, &call.arguments)
                .unwrap_or_else(|| context.run(&call))
                .unwrap_or_else(|e| format!("Error: {e}"))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| view.answer(&id, result, cx));
        })
        .detach();
        cx.notify();
    }

    /// Record what came of call `id` and carry on.
    pub(super) fn answer(&mut self, id: &str, result: String, cx: &mut Context<Self>) {
        // The chat may have moved on while the tool ran.
        let Some(call) = self.call_mut(id) else {
            return;
        };
        call.running = false;
        call.result = Some(result);
        self.autosave(cx);
        self.advance(cx);
        cx.notify();
    }

    /// The name of the open terminal's machine.
    fn machine(&self) -> Option<&str> {
        self.session.as_ref().map(|s| s.name.as_str())
    }

    /// Allow call `id`, and from now on what it asks for.
    fn always_allow(&mut self, id: &str, cx: &mut Context<Self>) {
        let machine = self.machine().map(str::to_string);
        let granted = self
            .call_mut(id)
            .and_then(|c| grant(&c.call, machine.as_deref()));
        self.allowed.extend(granted);
        self.run_call(id, cx);
    }

    pub(super) fn refuse_call(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .call_mut(id)
            .is_some_and(|c| c.result.is_none() && !c.running)
        {
            self.answer(id, REFUSED.into(), cx);
        }
    }

    /// The cards of the calls of message `at`.
    pub(super) fn call_cards(
        &self,
        at: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        // Only the newest reply's calls can still be answered.
        let newest = at + 1 == self.state.msgs.len();
        let waiting = newest && !self.state.busy;
        self.state.msgs[at]
            .calls
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let asking = waiting && c.result.is_none() && !c.running;
                let status = match &c.result {
                    Some(r) if r == REFUSED => "refused",
                    Some(r) if r.starts_with("Error:") => "failed",
                    Some(_) => "done",
                    None if c.running => "running…",
                    None if asking => "wants to run",
                    None => "not run",
                };
                let id = c.call.id.clone();
                let refuse = id.clone();
                // Say which machine a shell command would reach.
                let name = match self.session.as_ref() {
                    Some(session) if c.call.name == super::terminal::TOOL && asking => {
                        format!("{} on {}", c.call.name, session.name)
                    }
                    _ => c.call.name.clone(),
                };
                div()
                    .debug_selector(move || format!("call-{at}-{i}"))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.card)
                    .child(
                        div()
                            .id(format!("call-open-{at}-{i}"))
                            .debug_selector(move || format!("call-open-{at}-{i}"))
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .cursor_pointer()
                            .child(widgets::icon(icon_of(&c.call.name), 14., theme.muted))
                            .child(div().font_weight(FontWeight::BOLD).child(name))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.muted)
                                    .child(subject(&c.call.arguments)),
                            )
                            .child(
                                div()
                                    .debug_selector(move || format!("status-{at}-{i}-{status}"))
                                    .text_color(if asking { theme.warn } else { theme.muted })
                                    .child(status),
                            )
                            .child(widgets::icon("panel", 14., theme.muted))
                            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                view.open_call(at, i, cx)
                            })),
                    )
                    .when(c.running && c.call.name == crate::agent::TOOL, |this| {
                        this.children(
                            self.helper.last(6).into_iter().map(|step| {
                                div().px_2().text_xs().text_color(theme.muted).child(step)
                            }),
                        )
                        .children(self.helper.pending().map(|call| {
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .px_2()
                                        .py_1p5()
                                        .rounded_md()
                                        .bg(theme.bg)
                                        .font_family("Menlo")
                                        .text_xs()
                                        .child(asked(&call.name, &call.arguments)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .justify_end()
                                        .gap_2()
                                        .child(widgets::button(
                                            format!("helper-deny-{at}-{i}"),
                                            None,
                                            "Deny",
                                            Kind::Plain,
                                            false,
                                            theme,
                                            cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                                                view.helper.answer(false);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(widgets::button(
                                            format!("helper-allow-{at}-{i}"),
                                            None,
                                            "Allow once",
                                            Kind::Primary,
                                            false,
                                            theme,
                                            cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                                                view.helper.answer(true);
                                                cx.notify();
                                            }),
                                        )),
                                )
                        }))
                        .child(div().flex().justify_end().child(widgets::button(
                            format!("helper-stop-{at}-{i}"),
                            None,
                            "Stop",
                            Kind::Plain,
                            false,
                            theme,
                            cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                                view.helper.stop();
                                cx.notify();
                            }),
                        )))
                    })
                    // Everything that would run is shown before it is allowed.
                    .when(asking, |this| {
                        this.child(
                            div()
                                .px_2()
                                .py_1p5()
                                .rounded_md()
                                .bg(theme.bg)
                                .font_family("Menlo")
                                .text_xs()
                                .child(asked(&c.call.name, &c.call.arguments)),
                        )
                    })
                    .when(asking, |this| {
                        let grantable = grant(&c.call, self.machine()).is_some();
                        let (once, always) = (id.clone(), id);
                        this.children(grantable.then(|| {
                            div().text_xs().text_color(theme.muted).child(format!(
                                "Always allow covers {}, until the app restarts.",
                                covers(&c.call.name)
                            ))
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap_2()
                                .child(widgets::button(
                                    format!("call-deny-{at}-{i}"),
                                    None,
                                    "Deny",
                                    Kind::Plain,
                                    false,
                                    theme,
                                    cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                        view.refuse_call(&refuse, cx)
                                    }),
                                ))
                                .child(widgets::button(
                                    format!("call-allow-{at}-{i}"),
                                    None,
                                    "Allow once",
                                    if grantable {
                                        Kind::Plain
                                    } else {
                                        Kind::Primary
                                    },
                                    false,
                                    theme,
                                    cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                        view.run_call(&once, cx)
                                    }),
                                ))
                                .children(grantable.then(|| {
                                    widgets::button(
                                        format!("call-always-{at}-{i}"),
                                        None,
                                        "Always allow",
                                        Kind::Primary,
                                        false,
                                        theme,
                                        cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                                            view.always_allow(&always, cx)
                                        }),
                                    )
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    /// A row that switches something on or off.
    fn switch_row(
        &self,
        id: String,
        (mark, name, detail): (Option<&'static str>, String, String),
        on: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
        flip: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> gpui::AnyElement {
        let selector = id.clone();
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_lg()
            .cursor_pointer()
            .hover(|s| s.bg(theme.hover))
            .when(on, |this| this.bg(theme.accent_soft))
            .children(widgets::mark(on, format!("on:{id}")))
            .children(mark.map(|name| widgets::icon(name, 16., theme.fg)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().text_sm().truncate().child(name))
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(theme.muted)
                            .child(detail),
                    ),
            )
            .child(widgets::switch(format!("switch-{id}"), on, theme))
            .on_click(cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| flip(view, cx)))
            .into_any_element()
    }

    /// Said for as long as nothing waits for an OK, with the way out.
    pub(super) fn danger_line(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        (self.enabled.approval == Approval::Full).then(|| {
            div()
                .debug_selector(|| "full-auto".to_string())
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_lg()
                .bg(theme.danger_bg)
                .text_xs()
                .text_color(theme.danger)
                .child(
                    div()
                        .flex_1()
                        .child("Full auto: the model runs any command without asking you."),
                )
                .child(widgets::button(
                    "full-auto-off",
                    None,
                    "Turn off",
                    Kind::Danger,
                    false,
                    theme,
                    cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                        view.enabled.approval = Approval::Ask;
                        view.keep(cx);
                    }),
                ))
        })
    }

    pub(super) fn tools_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let approval = self.enabled.approval;
        let levels = Approval::EACH.map(|level| {
            widgets::segment(
                format!("approval-{}", level.label()),
                "",
                level.label(),
                approval == level,
                theme,
                cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                    view.enabled.approval = level;
                    // Choosing a level takes back what was allowed for good.
                    view.allowed.clear();
                    view.keep(cx);
                    view.advance(cx);
                }),
            )
        });
        let mut panel = menu_panel(theme)
            .child(menu_title("Tools", theme, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .px_2()
                    .items_center()
                    .child(div().text_xs().child("Approval"))
                    .child(widgets::segmented(theme).children(levels)),
            )
            .child(
                div()
                    .px_2()
                    .text_xs()
                    .text_color(match approval {
                        Approval::Full => theme.danger,
                        Approval::Auto => theme.warn,
                        _ => theme.muted,
                    })
                    .child(approval.explain()),
            );
        if self.model_lacks_tools(cx) {
            panel = panel.child(menu_hint("The loaded model cannot call tools.", theme));
        }
        let shell = self.switch_row(
            "tool-shell".into(),
            (
                None,
                "Files and shell".into(),
                "Run commands, read and write files".into(),
            ),
            self.enabled.shell,
            theme,
            cx,
            |view, cx| {
                view.enabled.shell = !view.enabled.shell;
                view.keep(cx);
            },
        );
        let agents = self.switch_row(
            "tool-agents".into(),
            (
                None,
                "Helpers".into(),
                "Hand big tasks to a helper with a window of its own".into(),
            ),
            self.enabled.agents,
            theme,
            cx,
            |view, cx| {
                view.enabled.agents = !view.enabled.agents;
                view.keep(cx);
            },
        );
        panel = panel.child(shell).child(agents).child(
            div()
                .px_2()
                .text_xs()
                .text_color(theme.muted)
                .child("MCP servers"),
        );
        self.server_rows(panel, theme, cx)
    }

    /// The MCP servers alone, from the chat bar.
    pub(super) fn mcp_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let mut panel = menu_panel(theme).child(menu_title("MCP servers", theme, cx));
        if self.model_lacks_tools(cx) {
            panel = panel.child(menu_hint("The loaded model cannot call tools.", theme));
        }
        self.server_rows(panel, theme, cx)
    }

    fn server_rows(&self, panel: gpui::Div, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let servers: Vec<_> = self
            .servers
            .iter()
            .map(|server| {
                let name = server.name.clone();
                let on = self.enabled.mcp.contains(&name);
                let state = self.server_state(&name);
                self.switch_row(
                    format!("mcp-{name}"),
                    (
                        Some(server.icon()),
                        format!("{name}{state}"),
                        server.target(),
                    ),
                    on,
                    theme,
                    cx,
                    move |view, cx| view.toggle_server(&name, cx),
                )
            })
            .collect();
        let mut panel = panel.children(servers);
        if self.servers.is_empty() {
            panel = panel.child(menu_hint("No server added yet.", theme));
        }
        if !self.importable.is_empty() {
            panel = panel.child(menu_hint(
                format!("{} more set up in other apps.", self.importable.len()),
                theme,
            ));
        }
        panel.child(div().flex().px_2().child(widgets::button(
            "mcp-manage",
            Some("sliders"),
            "Manage servers",
            Kind::Plain,
            false,
            theme,
            cx.listener(|view, _: &gpui::ClickEvent, window, cx| {
                view.menu = None;
                window.dispatch_action(Box::new(crate::ui::ManageServers), cx);
                cx.notify();
            }),
        )))
    }

    pub(super) fn thinking_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let budget = self.saved("thinking_budget", cx);
        let levels = [
            (Thinking::Off, "Off", "Answer straight away".to_string()),
            (
                Thinking::Budget,
                "Budget",
                budget.map_or("No budget saved for this model".into(), |n| {
                    format!("Up to {n} tokens")
                }),
            ),
            (Thinking::Full, "Full", "As long as the model needs".into()),
        ];
        let rows: Vec<_> = levels
            .into_iter()
            .filter(|(level, ..)| *level != Thinking::Budget || budget.is_some())
            .map(|(level, name, detail)| {
                self.switch_row(
                    format!("think-{name}"),
                    (None, name.into(), detail),
                    self.thinking == level,
                    theme,
                    cx,
                    move |view, cx| {
                        view.thinking = level;
                        view.menu = None;
                        cx.notify();
                    },
                )
            })
            .collect();
        menu_panel(theme)
            .child(menu_title("Thinking", theme, cx))
            .children(rows)
    }

    pub(super) fn skills_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let panel = menu_panel(theme).child(menu_title("Skills", theme, cx));
        if self.skills.is_empty() {
            return panel.child(menu_hint(
                "No skills. Put a folder with a SKILL.md in ~/.lmkit/skills.",
                theme,
            ));
        }
        let rows: Vec<_> = self
            .skills
            .iter()
            .map(|skill| {
                let name = skill.name.clone();
                self.switch_row(
                    format!("skill-{name}"),
                    (
                        None,
                        format!("{name} ({})", skill.from),
                        skill.description.clone(),
                    ),
                    self.enabled.skills.contains(&name),
                    theme,
                    cx,
                    move |view, cx| {
                        Enabled::flip(&mut view.enabled.skills, &name);
                        view.keep(cx);
                    },
                )
            })
            .collect();
        panel.children(rows)
    }

    /// The Search, Tools and Skills buttons of the composer.
    pub(super) fn tool_count(&self) -> usize {
        usize::from(self.enabled.shell) + usize::from(self.enabled.agents) + self.servers_on()
    }

    pub(super) fn search_button(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        widgets::chip(
            "chat-search",
            "globe",
            "Web search",
            String::new(),
            if self.enabled.search {
                Kind::Tinted
            } else {
                Kind::Plain
            },
            false,
            theme,
            cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                view.enabled.search = !view.enabled.search;
                view.keep(cx);
            }),
        )
    }

    /// Files and shell, switched straight from the chat bar.
    pub(super) fn tools_button(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.enabled.shell;
        div()
            .children(widgets::mark(on, "on:chip-tools".into()))
            .child(widgets::chip(
                "chip-tools",
                "code",
                "Files and shell",
                String::new(),
                if on { Kind::Tinted } else { Kind::Plain },
                self.model_lacks_tools(cx),
                theme,
                cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                    view.enabled.shell = !view.enabled.shell;
                    view.keep(cx);
                }),
            ))
    }

    /// What goes with the next message, on the chat bar rather than hidden in
    /// a menu.
    pub(super) fn active_chips(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let preset = self
            .selected_preset
            .and_then(|i| self.presets.get(i))
            .map(|p| p.name.clone());
        // MCP and Skills are always there to be switched; a preset shows once
        // chosen, by its name.
        let preset = preset.map(|name| {
            widgets::button(
                "chip-preset",
                Some("persona"),
                name,
                Kind::Tinted,
                false,
                theme,
                cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                    view.toggle_menu(Menu::Presets, cx)
                }),
            )
            .into_any_element()
        });
        let (servers, skills) = (self.servers_on(), self.enabled.skills.len());
        let switches = [
            ("chip-mcp", "plug", "MCP servers", servers, Menu::Mcp),
            ("chip-skills", "book", "Skills", skills, Menu::Skills),
        ]
        .map(|(id, icon, tip, on, menu)| {
            widgets::chip(
                id,
                icon,
                tip,
                if on > 0 {
                    on.to_string()
                } else {
                    String::new()
                },
                lit(on),
                false,
                theme,
                cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| view.toggle_menu(menu, cx)),
            )
            .into_any_element()
        });
        preset.into_iter().chain(switches).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_allow_is_as_narrow_as_the_harm_it_could_do() {
        let on = |machine: Option<&str>, name: &str, arguments: &str| {
            let call = ToolCall {
                id: "c".into(),
                name: name.into(),
                arguments: arguments.into(),
            };
            grant(&call, machine)
        };
        let of = |name: &str, arguments: &str| on(None, name, arguments);
        let said = |name: &str, what: &str| Some((name.to_string(), what.to_string()));
        let terminal = super::super::terminal::TOOL;
        assert_eq!(of(terminal, "{}"), None);
        assert_eq!(
            on(Some("me@box"), terminal, "{}"),
            said(terminal, "me@box\n{}")
        );
        assert_eq!(covers(terminal), "this exact command on this machine");
        assert_eq!(
            of("run_command", r#"{"command":"ls"}"#),
            said("run_command", r#"{"command":"ls"}"#)
        );
        assert_eq!(
            of("write_file", r#"{"path":"a","content":"x"}"#),
            said("write_file", "a")
        );
        assert_eq!(of("write_file", "{}"), None);
        assert_eq!(of("write_file", "nonsense"), None);
        assert_eq!(of("read_file", r#"{"path":"a"}"#), said("read_file", ""));
        assert_eq!(covers("run_command"), "this exact command");
        assert_eq!(covers("write_file"), "writing this file");
        assert_eq!(covers("server__tool"), "this tool");
    }

    #[test]
    fn a_switch_is_lit_only_with_something_on() {
        assert!(lit(0) == Kind::Plain && lit(2) == Kind::Tinted);
    }

    #[test]
    fn long_arguments_are_cut_and_each_tool_has_its_icon() {
        assert_eq!(brief("abcdef", 3), "abc…");
        assert_eq!(brief("ab", 3), "ab");
        for (name, icon) in [
            ("web_search", "globe"),
            ("run_command", "terminal"),
            ("read_file", "folder"),
            ("load_skill", "book"),
            ("server__tool", "plug"),
        ] {
            assert_eq!(icon_of(name), icon, "{name}");
        }
        assert_eq!(subject(r#"{"query":"a\nb"}"#), "a b");
        assert_eq!(subject("{\"n\":1}"), "{\"n\":1}");
        assert_eq!(asked("web_search", r#"{"query":"rust"}"#), "rust");
        assert_eq!(asked("run_command", r#"{"command":"ls -a"}"#), "ls -a");
        assert_eq!(
            asked("web_fetch", r#"{"url":"https://a.example"}"#),
            "https://a.example"
        );
        for (name, raw) in [
            ("web_search", "not json"),
            ("write_file", r#"{"path":"x"}"#),
        ] {
            assert_eq!(asked(name, raw), raw);
        }
    }
}
