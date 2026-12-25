//! The command bar under the terminal: run a line there or ask about it, with
//! the history's suggestion in grey.

use gpui::{Context, Entity, Focusable as _, Subscription, Window, div, prelude::*};
use lmkit_core::openai::{Extras, chat_stream_with_history};

use super::ChatView;
use super::terminal::context;
use crate::chat::ChatCmds;
use crate::term::{self, Report};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

gpui::actions!(command_bar, [ToggleBar, LeaveBar]);

/// What the remote shells keep, read once per terminal.
const HISTORY: &str = "for f in ~/.bash_history ~/.zsh_history; do tail -n 500 \"$f\"; done \
                       2>/dev/null; true";

/// What the model is asked for after a command ends.
const NEXT: &str = "Reply with the single shell command to run next, and nothing else.";

/// The one plain command in a reply: no fence, prompt or commentary after it.
fn one_command(reply: &str) -> Option<String> {
    let line = reply
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```"))?;
    let line = line.trim_matches('`');
    let line = line.strip_prefix("$ ").unwrap_or(line).trim();
    (!line.is_empty() && line.len() <= 200 && !line.chars().any(char::is_control))
        .then(|| line.to_string())
}

/// What `model` would run after what `told` says.
fn next_command(cmds: &ChatCmds, model: Option<String>, told: &str) -> Option<String> {
    let target = cmds
        .effective_with_system(model.as_deref(), Some(told))
        .ok()?;
    let extras = Extras {
        thinking: Some(false),
        ..Extras::default()
    };
    let mut reply = Vec::new();
    chat_stream_with_history(
        &target.host,
        target.port,
        &target.model,
        &[],
        NEXT,
        target.system.as_deref(),
        None,
        &extras,
        &mut reply,
    )
    .ok()?;
    one_command(&String::from_utf8_lossy(&reply))
}

/// The last command, when it failed.
fn failed(reports: &[Report]) -> Option<(String, i32)> {
    let last = reports.last()?;
    let status = last.status.filter(|status| *status != 0)?;
    Some((last.command.clone(), status))
}

/// The newest command that starts with `typed` and says more.
fn suggest<'a>(mut history: impl Iterator<Item = &'a str>, typed: &str) -> Option<&'a str> {
    if typed.is_empty() {
        return None;
    }
    history.find(|command| command.len() > typed.len() && command.starts_with(typed))
}

pub(super) struct Bar {
    pub input: Entity<TextInput>,
    /// Enter asks the model rather than running the line.
    pub ask: bool,
    /// The shell's history file, newest first. `None` until it was read.
    pub remote: Option<Vec<String>>,
    pub reading: bool,
    /// How far Up has gone back.
    back: Option<usize>,
    /// The model suggests what to run next.
    pub guessing: bool,
    pub guess: Option<String>,
    /// Commands ended when the last guess was asked for.
    pub seen: u64,
    _subs: [Subscription; 2],
}

impl Bar {
    pub fn new(cx: &mut Context<ChatView>) -> Self {
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Command, then Enter", cx);
            input.bare = true;
            input.suggests = true;
            input
        });
        let said = cx.subscribe(&input, |view, _, event: &TextInputEvent, cx| match event {
            TextInputEvent::Submit => view.submit_bar(cx),
            TextInputEvent::Complete => view.complete_bar(cx),
            TextInputEvent::Older => view.walk_history(true, cx),
            TextInputEvent::Newer => view.walk_history(false, cx),
        });
        let typed = cx.observe(&input, |view, _, cx| view.suggest_in_bar(cx));
        Self {
            input,
            ask: false,
            remote: None,
            reading: false,
            back: None,
            guessing: true,
            guess: None,
            seen: 0,
            _subs: [said, typed],
        }
    }
}

impl ChatView {
    /// Forget what belonged to the terminal that was in front.
    pub(super) fn reset_bar(&mut self, cx: &mut Context<Self>) {
        let bar = &mut self.terminals.bar;
        bar.remote = None;
        bar.reading = false;
        bar.back = None;
        bar.guess = None;
        bar.seen = self.session.as_ref().map_or(0, |s| s.ended());
        bar.input.update(cx, |input, cx| input.set_content("", cx));
    }

    /// Ask for the next command once one has ended, the bar is free and the
    /// model is not answering.
    pub(super) fn guess_next(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.clone() else {
            return;
        };
        let ended = session.ended();
        if std::mem::replace(&mut self.terminals.bar.seen, ended) == ended {
            return;
        }
        self.terminals.bar.guess = None;
        self.suggest_in_bar(cx);
        let busy = self.sending || self.state.busy || self.running();
        let typing = !self.terminals.bar.input.read(cx).content().is_empty();
        if !self.terminals.bar.guessing || self.terminals.bar.ask || busy || typing {
            return;
        }
        // Its own look at the terminal: leaving it out of messages is another
        // matter than asking for suggestions.
        let told = context(&session.name, &session.folder(), &session.reports());
        let (Ok(cmds), Some(told)) = (self.cmds.clone(), told) else {
            return;
        };
        let model = crate::ui::active_model(cx);
        let task = cx.background_spawn(async move { next_command(&cmds, model, &told) });
        cx.spawn(async move |this, cx| {
            let guess = task.await;
            let _ = this.update(cx, |view, cx| {
                // Another command or another machine since: the guess is old.
                let same = view.session.as_ref();
                if same.is_some_and(|s| std::sync::Arc::ptr_eq(s, &session))
                    && session.ended() == ended
                {
                    view.terminals.bar.guess = guess;
                    view.suggest_in_bar(cx);
                }
            });
        })
        .detach();
    }

    /// Ask the model about the command that failed.
    pub(super) fn ask_about(&mut self, ask: String, cx: &mut Context<Self>) {
        if self.sending || self.state.busy {
            return;
        }
        self.terminals.context_off = false;
        self.input
            .update(cx, |input, cx| input.set_content(&ask, cx));
        self.send(cx);
    }

    /// This session's commands, then the shell's own, newest first.
    fn bar_history(&self) -> Vec<String> {
        let ran = self.session.as_ref().map_or_else(Vec::new, |s| s.reports());
        let ran = ran.into_iter().rev().map(|r| r.command);
        ran.chain(self.terminals.bar.remote.iter().flatten().cloned())
            .collect()
    }

    pub(super) fn read_history(&mut self, cx: &mut Context<Self>) {
        let bar = &mut self.terminals.bar;
        let Some(session) = self.session.clone() else {
            return;
        };
        if bar.remote.is_some() || bar.reading {
            return;
        }
        bar.reading = true;
        let asked = session.clone();
        let task = cx.background_spawn(async move { asked.aside(HISTORY).output() });
        cx.spawn(async move |this, cx| {
            let out = task.await;
            let _ = this.update(cx, |view, cx| {
                // The terminal in front may be another one by now.
                let same = view.session.as_ref();
                if !same.is_some_and(|s| std::sync::Arc::ptr_eq(s, &session)) {
                    return;
                }
                view.terminals.bar.reading = false;
                // Not logged in yet: asked again at the next key.
                view.terminals.bar.remote = out
                    .ok()
                    .filter(|out| out.status.success())
                    .map(|out| term::history_of(&String::from_utf8_lossy(&out.stdout)));
                view.suggest_in_bar(cx);
            });
        })
        .detach();
    }

    fn suggest_in_bar(&mut self, cx: &mut Context<Self>) {
        let typed = self.terminals.bar.input.read(cx).content().to_string();
        if !typed.is_empty() {
            self.read_history(cx);
        }
        let history = self.bar_history();
        // The model's guess stands in the empty bar; typing asks the history.
        let guess = self.terminals.bar.guess.as_deref();
        let whole = if typed.is_empty() {
            guess
        } else {
            suggest(history.iter().map(String::as_str), &typed)
                .or_else(|| suggest(guess.into_iter(), &typed))
        };
        let rest = whole
            .filter(|_| !self.terminals.bar.ask)
            .map_or(String::new(), |whole| whole[typed.len()..].to_string());
        let input = &self.terminals.bar.input;
        input.update(cx, |input, cx| input.set_ghost(&rest, cx));
    }

    /// Take the grey suggestion.
    fn complete_bar(&mut self, cx: &mut Context<Self>) {
        self.terminals.bar.input.update(cx, |input, cx| {
            let whole = format!("{}{}", input.content(), input.ghost());
            input.set_content(&whole, cx);
        });
    }

    fn walk_history(&mut self, older: bool, cx: &mut Context<Self>) {
        self.read_history(cx);
        let history = self.bar_history();
        let back = self.terminals.bar.back;
        let back = if older {
            let next = back.map_or(0, |n| n + 1);
            (next < history.len()).then_some(next).or(back)
        } else {
            back.and_then(|n| n.checked_sub(1))
        };
        self.terminals.bar.back = back;
        let line = back.map_or("", |n| history[n].as_str()).to_string();
        let input = &self.terminals.bar.input;
        input.update(cx, |input, cx| input.set_content(&line, cx));
    }

    fn submit_bar(&mut self, cx: &mut Context<Self>) {
        let line = self.terminals.bar.input.read(cx).content().to_string();
        let Some(session) = self.session.clone() else {
            return;
        };
        if self.terminals.bar.ask {
            // Kept in the bar while the model is still answering.
            if line.trim().is_empty() || self.sending || self.state.busy {
                return;
            }
            self.input
                .update(cx, |input, cx| input.set_content(&line, cx));
            self.send(cx);
        } else if session.running().is_some() {
            // Something that runs is reading: the line is its answer.
            session.send(format!("{line}\r").as_bytes());
        } else if let Err(why) = session.run(&line) {
            self.terminal_error = Some(why);
            cx.notify();
            return;
        }
        self.terminal_error = None;
        self.terminals.bar.back = None;
        let input = &self.terminals.bar.input;
        input.update(cx, |input, cx| input.set_content("", cx));
        cx.notify();
    }

    pub(super) fn switch_bar(&mut self, cx: &mut Context<Self>) {
        let bar = &mut self.terminals.bar;
        bar.ask = !bar.ask;
        let ask = bar.ask;
        bar.input.update(cx, |input, cx| {
            input.set_placeholder(
                if ask {
                    "Ask about this terminal, then Enter"
                } else {
                    "Command, then Enter"
                },
                cx,
            )
        });
        self.suggest_in_bar(cx);
        cx.notify();
    }

    /// Cmd-I: to the bar, and in it from one mode to the other.
    pub(super) fn toggle_bar(
        &mut self,
        _: &ToggleBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.is_none() {
            return;
        }
        let handle = self.terminals.bar.input.focus_handle(cx);
        if handle.is_focused(window) {
            self.switch_bar(cx);
        } else {
            window.focus(&handle, cx);
            cx.notify();
        }
    }

    pub(super) fn leave_bar(&mut self, _: &LeaveBar, _: &mut Window, cx: &mut Context<Self>) {
        let front = self.session.as_ref().and_then(|session| {
            let open = &self.terminals.open;
            open.iter()
                .find(|(t, _)| std::sync::Arc::ptr_eq(t, session))
        });
        if let Some((_, view)) = front {
            view.update(cx, |view, cx| {
                view.wants_focus = true;
                cx.notify();
            });
        }
    }

    /// The bar itself, unless a question or a full-screen program has the
    /// terminal.
    pub(super) fn command_bar(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        self.session.as_ref().filter(|s| s.quiet())?;
        let ask = self.terminals.bar.ask;
        let help = failed(&self.session.as_ref()?.reports()).map(|(command, status)| {
            let about = format!("The command `{command}` failed with exit status {status}.");
            let chip = |id: &'static str, label: &'static str, ask: String| {
                widgets::button(
                    id,
                    Some("spark"),
                    label,
                    Kind::Plain,
                    false,
                    theme,
                    cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| {
                        view.ask_about(ask.clone(), cx)
                    }),
                )
                .into_any_element()
            };
            div()
                .flex()
                .gap_2()
                .child(chip("bar-fix", "Fix", format!("{about} Fix it.")))
                .child(chip(
                    "bar-explain",
                    "Explain",
                    format!("{about} Explain why."),
                ))
        });
        let guessing = self.terminals.bar.guessing;
        let row = div()
            .key_context("CommandBar")
            .on_action(cx.listener(Self::leave_bar))
            .debug_selector(|| "command-bar".to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(theme.field_border)
            .bg(theme.field)
            .child(widgets::button(
                "bar-mode",
                None,
                if ask { "Ask" } else { "Run" },
                if ask { Kind::Tinted } else { Kind::Plain },
                false,
                theme,
                cx.listener(|view, _: &gpui::ClickEvent, _w, cx| view.switch_bar(cx)),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(self.terminals.bar.input.clone()),
            )
            .child(widgets::chip(
                "bar-guess",
                "spark",
                "Model suggestions",
                String::new(),
                if guessing { Kind::Tinted } else { Kind::Plain },
                false,
                theme,
                cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                    let bar = &mut view.terminals.bar;
                    bar.guessing = !bar.guessing;
                    bar.guess = None;
                    view.suggest_in_bar(cx);
                    cx.notify();
                }),
            ));
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_2()
                .children(help)
                .child(row),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_plain_command_is_taken_from_a_reply() {
        let of = |reply: &str| one_command(reply).unwrap_or_default();
        assert_eq!(of("```sh\n$ df -h\n```\nThat shows the disk."), "df -h");
        assert_eq!(of("`ls -la`"), "ls -la");
        assert_eq!(of("\n  \n"), "");
        assert_eq!(of(&"x".repeat(201)), "");
        assert_eq!(of("a\u{1b}b"), "");
    }

    #[test]
    fn only_a_failed_last_command_is_offered_help() {
        let ran = |status| Report {
            command: "make".into(),
            output: String::new(),
            status,
        };
        assert_eq!(failed(&[ran(Some(2))]), Some(("make".into(), 2)));
        assert_eq!(failed(&[ran(Some(2)), ran(Some(0))]), None);
        assert_eq!((failed(&[ran(None)]), failed(&[])), (None, None));
    }

    #[test]
    fn the_newest_longer_command_is_suggested() {
        let history = ["git status", "git stash", "ls"];
        let of = |typed| suggest(history.into_iter(), typed);
        assert_eq!(of("git st"), Some("git status"));
        assert_eq!(of("git stas"), Some("git stash"));
        assert_eq!((of("ls"), of(""), of("cd")), (None, None, None));
    }
}
