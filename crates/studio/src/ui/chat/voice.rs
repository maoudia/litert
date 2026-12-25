//! Which model listens to a voice clip. A chosen one writes down what was
//! said and the words go to the chat's model; with none, the clip itself does.

use std::path::{Path, PathBuf};

use gpui::{Context, div, prelude::*};
use lmkit_core::openai::{Extras, chat_stream_with_history};

use super::{ChatView, state_dir_of};
use crate::attach::Attachment;
use crate::chat::ChatCmds;
use crate::engine;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

const FILE: &str = "voice-model";
const ASK: &str = "Transcribe this audio word for word. Reply with the words only.";

pub(super) fn load(state_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(state_dir.join(FILE)).ok()?;
    Some(text.trim().to_string()).filter(|id| !id.is_empty())
}

/// What `model` hears in the clip.
fn transcribe(cmds: &ChatCmds, model: String, clip: PathBuf) -> Result<String, String> {
    let target = cmds.effective_with_system(Some(&model), None)?;
    let extras = Extras {
        parts: vec![Attachment::new(clip).part()?],
        thinking: Some(false),
        ..Extras::default()
    };
    let mut heard = Vec::new();
    chat_stream_with_history(
        &target.host,
        target.port,
        &target.model,
        &[],
        ASK,
        None,
        None,
        &extras,
        &mut heard,
    )?;
    let heard = String::from_utf8_lossy(&heard).trim().to_string();
    if heard.is_empty() {
        return Err("nothing was heard in the clip".into());
    }
    Ok(heard)
}

impl ChatView {
    /// Put what the voice model hears into the message box, and send it if
    /// nothing was typed there.
    pub(super) fn dictate(&mut self, model: String, clip: PathBuf, cx: &mut Context<Self>) {
        let rows = self
            .library
            .as_ref()
            .map_or_else(Vec::new, |l| l.read(cx).rows.clone());
        let model = engine::fit(model, &rows);
        let cmds = self.cmds.clone();
        self.notice = Some("Transcribing…".into());
        let task = cx.background_spawn(async move { transcribe(&cmds?, model, clip) });
        cx.spawn(async move |this, cx| {
            let heard = task.await;
            let _ = this.update(cx, |view, cx| {
                view.notice = None;
                match heard {
                    Ok(words) => {
                        let typed = view.input.read(cx).content().trim().to_string();
                        let text = if typed.is_empty() {
                            words
                        } else {
                            format!("{typed} {words}")
                        };
                        view.input
                            .update(cx, |input, cx| input.set_content(&text, cx));
                        if typed.is_empty() {
                            view.send(cx);
                        }
                    }
                    Err(e) => view.state.error = Some(engine::explain(&e)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn set_voice_model(&mut self, model: Option<String>, cx: &mut Context<Self>) {
        if let Some(dir) = state_dir_of(&self.cmds)
            && let Err(e) = std::fs::write(dir.join(FILE), model.as_deref().unwrap_or(""))
        {
            self.notice = Some(format!("cannot save the voice model: {e}"));
        }
        self.voice_model = model;
        cx.notify();
    }

    /// The choice of listener; absent when no installed model takes audio.
    pub(super) fn voice_card(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let library = self.library.as_ref()?.read(cx);
        let ids: Vec<String> = library
            .rows
            .iter()
            .map(|row| row.id.clone())
            .filter(|id| library.info.get(id).is_some_and(|i| i.audio))
            .collect();
        let names = crate::ui::sources(cx);
        if ids.is_empty() {
            return None;
        }
        let choice = |id: Option<String>, selector: String, label: String| {
            let kind = if self.voice_model == id {
                Kind::Tinted
            } else {
                Kind::Plain
            };
            let mark = widgets::mark(self.voice_model == id, format!("on:{selector}"));
            div().children(mark).child(widgets::button(
                selector,
                None,
                label,
                kind,
                false,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.set_voice_model(id.clone(), cx)
                }),
            ))
        };
        let same = choice(None, "voice-chat".into(), "The chat's model".into());
        let others: Vec<gpui::Div> = ids
            .into_iter()
            .map(|id| {
                let name = crate::sources::name(&names, &id);
                choice(Some(id.clone()), format!("voice-{id}"), name)
            })
            .collect();
        Some(
            widgets::card(theme)
                .child(widgets::section("VOICE INPUT", "who listens", theme))
                .child(div().flex().flex_wrap().gap_1().child(same).children(others))
                .child(div().text_xs().text_color(theme.muted).child(
                    "A separate model writes down your words first; switching models takes a moment.",
                )),
        )
    }
}
