//! The "Model parameters" card of the Server page.

use std::path::PathBuf;

use gpui::{Context, Entity, FontWeight, Window, div, prelude::*, px};

use crate::engine;
use crate::modelconfig::{self, Field, NUMBERS, WORDS};
use crate::ui::models::ModelsView;
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

pub struct ParamsView {
    cli_base: Option<PathBuf>,
    library: Entity<ModelsView>,
    /// The model being edited; the first one until another is picked.
    pub model: Option<String>,
    /// The list of models is showing.
    picking: bool,
    /// One input per [`NUMBERS`].
    numbers: Vec<Entity<TextInput>>,
    /// One choice per [`WORDS`]; empty is the model's own.
    words: Vec<String>,
    /// The model the form currently shows.
    shown: Option<String>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

impl ParamsView {
    pub fn new(
        cli_base: Option<PathBuf>,
        library: Entity<ModelsView>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        Self {
            cli_base,
            library,
            model: None,
            picking: false,
            numbers: NUMBERS
                .iter()
                .map(|_| cx.new(|cx| TextInput::new("default", cx)))
                .collect(),
            words: vec![String::new(); WORDS.len()],
            shown: None,
            notice: None,
            error: None,
        }
    }

    /// Put what is saved for `id` into the form.
    fn show(&mut self, id: String, cx: &mut Context<Self>) {
        let saved = match &self.cli_base {
            Some(base) => modelconfig::load(base, &id),
            None => Err("no home directory for litert-lm".into()),
        };
        self.error = saved.as_ref().err().cloned();
        let saved = saved.unwrap_or_default();
        let text = |field: &Field| match saved.get(field.key) {
            Some(serde_json::Value::String(word)) => word.to_lowercase(),
            Some(value) => value.to_string(),
            None => String::new(),
        };
        for (field, input) in NUMBERS.iter().zip(&self.numbers) {
            let text = text(field);
            input.update(cx, |input, cx| input.set_content(&text, cx));
        }
        self.words = WORDS.iter().map(text).collect();
        self.shown = Some(id);
    }

    pub fn save(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        let (Some(base), Some(id)) = (self.cli_base.clone(), self.shown.clone()) else {
            return;
        };
        let typed: Vec<String> = self
            .numbers
            .iter()
            .map(|input| input.read(cx).content().to_string())
            .chain(self.words.iter().cloned())
            .collect();
        let saved = NUMBERS
            .iter()
            .chain(&WORDS)
            .zip(&typed)
            .map(|(field, typed)| Ok((field.key, field.parse(typed)?)))
            .collect::<Result<Vec<_>, String>>()
            .and_then(|changes| modelconfig::save(&base, &id, &changes));
        match saved {
            Ok(()) => {
                self.error = None;
                self.notice =
                    Some("Saved. Settings marked ↻ apply after the server restarts.".into());
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }
}

fn label(field: &Field, theme: &Theme) -> gpui::Div {
    let mark = if field.restart { " ↻" } else { "" };
    div()
        .w(px(220.))
        .flex_none()
        .text_sm()
        .text_color(theme.muted)
        .child(format!("{}{mark}", field.label))
}

/// Whether speculative decoding has something to work with.
fn drafter_note(key: &str, drafter: Option<bool>) -> Option<&'static str> {
    let has = drafter.filter(|_| key == "speculative_decoding")?;
    Some(if has {
        "this model has a drafter"
    } else {
        "this model has no drafter"
    })
}

impl gpui::Render for ParamsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let ids: Vec<String> = self
            .library
            .read(cx)
            .rows
            .iter()
            .map(|row| row.id.clone())
            .collect();
        let current = self
            .model
            .clone()
            .filter(|id| ids.contains(id))
            .or_else(|| ids.first().cloned());
        if let Some(id) = current.clone()
            && self.shown != current
        {
            self.show(id, cx);
        }
        let card = widgets::card(&theme).child(
            div()
                .font_weight(FontWeight::BOLD)
                .child("Model parameters"),
        );
        if current.is_none() {
            return card.child(
                div()
                    .text_sm()
                    .text_color(theme.muted)
                    .child("No models yet. Get one in Downloads."),
            );
        }
        // Each empty field says what the model does with it.
        let shared = self
            .cli_base
            .as_deref()
            .map(modelconfig::defaults)
            .unwrap_or_default();
        let info = current
            .as_ref()
            .and_then(|id| self.library.read(cx).info.get(id).copied());
        for (field, input) in NUMBERS.iter().zip(&self.numbers) {
            let unset = modelconfig::unset(field, &shared, info.as_ref());
            input.update(cx, |input, cx| input.set_placeholder(&unset, cx));
        }
        let drafter = info.and_then(|info| info.drafter);
        // A dropdown: one entry until opened, however many models there are.
        let chosen = current.clone().unwrap_or_default();
        let about: Vec<(String, String, String)> = {
            let library = self.library.read(cx);
            library
                .rows
                .iter()
                .map(|row| {
                    let info = library.info.get(&row.id);
                    let details = engine::details(&row.size, row.runs, info);
                    (row.id.clone(), crate::ui::model_name(&row.id, cx), details)
                })
                .collect()
        };
        let lines = |name: String, details: String| {
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(name),
                )
                .child(div().text_xs().text_color(theme.muted).child(details))
        };
        let picker = about.iter().find(|(id, ..)| *id == chosen).map(|row| {
            div()
                .id("params-model")
                .debug_selector(|| "params-model".to_string())
                .children(widgets::mark(true, format!("on:picked-{}", row.0)))
                .flex()
                .items_center()
                .gap_3()
                .w_full()
                .max_w(px(520.))
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(theme.field_border)
                .bg(theme.field)
                .cursor_pointer()
                .child(widgets::icon("cube", 18., theme.accent))
                .child(lines(row.1.clone(), row.2.clone()))
                .child(div().text_color(theme.muted).child(if self.picking {
                    "▴"
                } else {
                    "▾"
                }))
                .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                    this.picking = !this.picking;
                    cx.notify();
                }))
        });
        let list = self.picking.then(|| {
            div()
                .id("params-models")
                .flex()
                .flex_col()
                .w_full()
                .max_w(px(520.))
                .max_h(px(280.))
                .overflow_y_scroll()
                .p_1()
                .rounded_lg()
                .border_1()
                .border_color(theme.field_border)
                .bg(theme.field)
                .shadow_lg()
                .children(about.into_iter().map(|(id, name, details)| {
                    let id_of = format!("params-model-{id}");
                    let selector = id_of.clone();
                    let active = chosen == id;
                    let ticked = widgets::mark(active, format!("on:{id_of}"));
                    div()
                        .id(gpui::SharedString::from(id_of))
                        .debug_selector(move || selector)
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_3()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.hover))
                        .when(active, |this| this.bg(theme.accent_soft))
                        .child(lines(name, details))
                        .children(ticked)
                        .children(active.then(|| div().text_color(theme.accent).child("✓")))
                        .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.model = Some(id.clone());
                            this.picking = false;
                            this.notice = None;
                            cx.notify();
                        }))
                }))
        });
        let numbers = NUMBERS.iter().zip(&self.numbers).map(|(field, input)| {
            div()
                .flex()
                // The side panel is too narrow for both on one line.
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .child(label(field, &theme))
                .child(div().w(px(180.)).child(input.clone()))
        });
        let words = WORDS.iter().enumerate().map(|(i, field)| {
            let chosen = self.words[i].clone();
            let choices = std::iter::once("")
                .chain(field.words().iter().copied())
                .map(|word| {
                    let name = if word.is_empty() { "auto" } else { word };
                    widgets::segment(
                        format!("params-{}-{name}", field.key),
                        "",
                        name,
                        chosen == word,
                        &theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.words[i] = word.to_string();
                            cx.notify();
                        }),
                    )
                });
            div()
                .flex()
                // The side panel is too narrow for both on one line.
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_1()
                .child(label(field, &theme))
                .child(widgets::segmented(&theme).children(choices))
                .children(
                    drafter_note(field.key, drafter)
                        .map(|note| div().text_xs().text_color(theme.muted).child(note)),
                )
        });
        card.children(picker)
            .children(list)
            .children(numbers)
            .children(words)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(widgets::button(
                        "params-save",
                        None,
                        "Save",
                        Kind::Primary,
                        false,
                        &theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.save(cx)),
                    ))
                    .children(
                        self.notice
                            .clone()
                            .map(|n| div().text_xs().text_color(theme.muted).child(n)),
                    ),
            )
            .children(
                self.error
                    .as_deref()
                    .map(|e| widgets::error_banner(e, &theme)),
            )
    }
}

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    use crate::ui::testing::*;

    #[gpui::test]
    fn parameters_are_shown_saved_and_refused(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.models(&["alpha", "beta"]);
        let base = tempfile::tempdir().unwrap();
        std::fs::write(
            base.path().join("config.json"),
            r#"{"models":{"beta":{"temperature":0.5,"kv_cache_type":"INT8"}}}"#,
        )
        .unwrap();
        let cmds = sandbox.env.model_cmds();
        let library = cx.update(|cx| cx.new(|cx| ModelsView::from_cmds(cmds, cx)));
        let dir = Some(base.path().to_path_buf());
        let (view, cx) = cx.add_window_view(|_, cx| ParamsView::new(dir, library.clone(), cx));
        roomy(cx);
        cx.run_until_parked();
        // No models yet: nothing to save.
        view.update(cx, |v, cx| v.save(cx));
        library.update(cx, |l, cx| l.refresh(cx));
        cx.run_until_parked();
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();

        assert!(!shown(cx, "params-model-beta"));
        assert!(shown(cx, "on:picked-alpha"));
        click(cx, "params-model");
        assert!(shown(cx, "on:params-model-alpha") && !shown(cx, "on:params-model-beta"));
        click(cx, "params-model-beta");
        assert!(!shown(cx, "params-model-beta"));
        assert!(shown(cx, "on:picked-beta"));
        let typed = |cx: &mut gpui::VisualTestContext, i: usize| {
            view.read_with(cx, |v, cx| v.numbers[i].read(cx).content().to_string())
        };
        assert_eq!(typed(cx, 0), "0.5");
        // Empty fields say what the model will do.
        library.update(cx, |l, cx| {
            l.info.insert(
                "beta".into(),
                engine::parse_info(
                    "Sampler Top K: 64\nMax Context Tokens: 32768\nSpeculative Decoding: YES",
                ),
            );
            cx.notify();
        });
        cx.run_until_parked();
        let says = |cx: &mut gpui::VisualTestContext, i: usize| {
            view.read_with(cx, |v, cx| v.numbers[i].read(cx).placeholder().to_string())
        };
        assert_eq!(says(cx, 2), "64 (model)");
        assert_eq!(says(cx, 3), "no limit");
        assert_eq!(says(cx, 4), "32768 (model)");
        assert_eq!(says(cx, 6), "automatic");
        library.update(cx, |l, cx| {
            let info = engine::parse_info("Speculative Decoding: NO");
            l.info.insert("beta".into(), info);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "on:params-kv_cache_type-int8"));
        click(cx, "params-speculative_decoding-on");
        click(cx, "params-save");
        let kept = modelconfig::load(base.path(), "beta").unwrap();
        assert_eq!(kept.get("temperature"), Some(&serde_json::json!(0.5)));
        assert!(view.read_with(cx, |v, _| v.notice.is_some() && v.error.is_none()));

        view.update(cx, |v, cx| {
            v.numbers[0].update(cx, |input, cx| input.set_content("hot", cx));
        });
        click(cx, "params-save");
        assert!(view.read_with(cx, |v, _| v.error.is_some() && v.notice.is_none()));

        // Without a home for the CLI there is nothing to read.
        view.update(cx, |v, cx| {
            v.cli_base = None;
            v.show("alpha".into(), cx);
            assert!(v.error.as_ref().unwrap().contains("no home directory"));
            v.save(cx);
        });
    }

    #[test]
    fn only_speculative_decoding_speaks_of_a_drafter() {
        let key = "speculative_decoding";
        assert_eq!(
            drafter_note(key, Some(true)),
            Some("this model has a drafter")
        );
        assert_eq!(
            drafter_note(key, Some(false)),
            Some("this model has no drafter")
        );
        assert_eq!(drafter_note(key, None), None);
        assert_eq!(drafter_note("top_k", Some(true)), None);
    }
}
