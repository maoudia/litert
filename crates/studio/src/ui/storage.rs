//! The "Storage" part of Settings: where the models live, and what on disk
//! can be cleared.

use std::path::PathBuf;
use std::time::SystemTime;

use gpui::{Context, FontWeight, PathPromptOptions, Window, div, prelude::*, px};
use lmkit_core::config;

use crate::storage::{self, Clear, Item};
use crate::ui::system::gigabytes;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};

pub struct StorageView {
    state_dir: Option<PathBuf>,
    base: Option<PathBuf>,
    pub items: Vec<Item>,
    /// The model folder saved for the next start.
    chosen: Option<String>,
    /// The item whose Clear was pressed once.
    armed: Option<&'static str>,
    pub notice: Option<String>,
    pub error: Option<String>,
}

fn size(bytes: u64) -> String {
    match bytes {
        0 => "empty".into(),
        1..1_000_000 => format!("{} KB", bytes.div_ceil(1000)),
        1_000_000..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => gigabytes(bytes),
    }
}

impl StorageView {
    pub fn new(state_dir: Option<PathBuf>, base: Option<PathBuf>) -> Self {
        Self {
            state_dir,
            base,
            items: Vec::new(),
            chosen: None,
            armed: None,
            notice: None,
            error: None,
        }
    }

    /// Look at the disk again.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // shortcut: walked on the UI thread; these folders hold dozens of
        // files, move it to a background task if they ever hold thousands.
        self.items = storage::scan(
            self.base.as_deref(),
            self.state_dir.as_deref(),
            SystemTime::now(),
        );
        self.chosen = self
            .state_dir
            .as_deref()
            .and_then(|dir| config::load(&config::path(dir)).ok())
            .and_then(|cfg| cfg.models_dir);
        self.armed = None;
        cx.notify();
    }

    /// Save the folder for the next start; `None` is litert-lm's own.
    fn set_folder(&mut self, folder: Option<String>, cx: &mut Context<Self>) {
        let Some(dir) = self.state_dir.clone() else {
            return;
        };
        let file = config::path(&dir);
        let saved = config::load(&file).and_then(|mut cfg| {
            cfg.models_dir = folder;
            // A folder that cannot be made shows up as the save failing.
            let _ = std::fs::create_dir_all(&dir);
            config::save(&file, &cfg)
        });
        self.refresh(cx);
        self.error = saved.as_ref().err().cloned();
        self.notice = saved
            .is_ok()
            .then(|| "Saved. Quit and reopen LMKit Studio to use it.".into());
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Keep models here".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(folder) = paths.first()
            {
                let folder = folder.display().to_string();
                let _ = this.update(cx, |view, cx| view.set_folder(Some(folder), cx));
            }
        })
        .detach();
    }

    /// The first press asks, the second clears.
    fn clear(&mut self, key: &'static str, cx: &mut Context<Self>) {
        if self.armed != Some(key) {
            self.armed = Some(key);
            cx.notify();
            return;
        }
        let done = self
            .items
            .iter()
            .find(|item| item.key == key)
            .map_or(Ok(()), storage::clear);
        self.refresh(cx);
        self.error = done.err();
        self.notice = None;
    }

    fn row(&self, item: &Item, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let key = item.key;
        let folder = item.folder.clone();
        let clearable = item.clear != Clear::Never;
        let label = clear_label(self.armed, key);
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .py_1()
            .child(
                div()
                    .flex_1()
                    .min_w(px(240.))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(item.name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted)
                            .child(item.about.clone()),
                    ),
            )
            .child(div().text_sm().child(size(item.bytes)))
            .child(widgets::button(
                format!("storage-open-{key}"),
                None,
                "Open folder",
                Kind::Plain,
                !item.folder.exists(),
                theme,
                move |_, _, cx| {
                    let path = folder.display().to_string().replace(' ', "%20");
                    cx.open_url(&format!("file://{path}"));
                },
            ))
            .children(clearable.then(|| {
                widgets::button(
                    format!("storage-clear-{key}"),
                    None,
                    label,
                    Kind::Danger,
                    item.bytes == 0,
                    theme,
                    cx.listener(move |view, _: &gpui::ClickEvent, _w, cx| view.clear(key, cx)),
                )
            }))
    }
}

/// Clearing asks again, on the row that was clicked only.
fn clear_label<K: PartialEq>(armed: Option<K>, key: K) -> &'static str {
    if armed == Some(key) {
        "Really clear?"
    } else {
        "Clear"
    }
}

impl gpui::Render for StorageView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let base = self
            .base
            .as_ref()
            .map_or("no home directory".to_string(), |b| b.display().to_string());
        let next = self
            .chosen
            .clone()
            .filter(|chosen| *chosen != base)
            .map(|chosen| format!("Next start: {chosen}"));
        let folder = widgets::card(&theme)
            .child(div().font_weight(FontWeight::BOLD).child("Model folder"))
            .child(div().text_sm().child(base.clone()))
            .children(next.map(|n| {
                div()
                    .text_sm()
                    .text_color(theme.accent)
                    .children(widgets::mark(true, "storage-next".into()))
                    .child(n)
            }))
            .child(div().text_xs().text_color(theme.muted).child(
                "Models, their settings and downloads live here. Changing it moves nothing: \
                 copy the folder first to keep your models. A LITERT_LM_DIR variable set \
                 outside the app wins.",
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(widgets::button(
                        "storage-choose",
                        None,
                        "Choose…",
                        Kind::Primary,
                        self.state_dir.is_none(),
                        &theme,
                        cx.listener(|view, _: &gpui::ClickEvent, _w, cx| view.choose(cx)),
                    ))
                    .children(self.chosen.is_some().then(|| {
                        widgets::button(
                            "storage-default",
                            None,
                            "Use default",
                            Kind::Plain,
                            false,
                            &theme,
                            cx.listener(|view, _: &gpui::ClickEvent, _w, cx| {
                                view.set_folder(None, cx)
                            }),
                        )
                    })),
            );
        let total: u64 = self.items.iter().map(|item| item.bytes).sum();
        let items = self.items.clone();
        let rows: Vec<gpui::Div> = items
            .iter()
            .map(|item| self.row(item, &theme, cx))
            .collect();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .child(folder)
            .child(
                widgets::card(&theme)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(format!("On disk: {}", size(total))),
                    )
                    .children(rows),
            )
            .children(
                self.notice
                    .clone()
                    .map(|n| div().text_sm().text_color(theme.ok).child(n)),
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
    use crate::ui::settings::SettingsView;
    use crate::ui::testing::*;

    struct Holder(gpui::Entity<SettingsView>);

    impl gpui::Render for Holder {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn sizes_clearing_and_the_model_folder(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (base, state) = (dir.path().join("my cli"), dir.path().join("app"));
        std::fs::create_dir_all(base.join("models/a")).unwrap();
        let cache = base.join("models/a/model.litertlm_1.xnnpack_cache");
        std::fs::write(&cache, vec![0; 2_000_000]).unwrap();
        let (held, at) = (state.clone(), base.clone());
        let (view, cx) = cx.add_window_view(|_, _| StorageView::new(Some(held), Some(at)));
        roomy(cx);
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();

        click(cx, "storage-open-caches");
        assert!(cx.opened_url().unwrap().contains("my%20cli/models"));
        click(cx, "storage-clear-caches");
        assert!(cache.exists(), "asked first");
        click(cx, "storage-clear-caches");
        assert!(!cache.exists());
        assert!(view.read_with(cx, |v, _| v.error.is_none() && v.armed.is_none()));

        // Closing the dialog changes nothing.
        click(cx, "storage-choose");
        cx.simulate_path_prompt_response(|_| None);
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.chosen.is_none()));

        click(cx, "storage-choose");
        cx.simulate_path_prompt_response(|_| Some(vec!["/elsewhere".into()]));
        cx.run_until_parked();
        let file = config::path(&state);
        let saved = || config::load(&file).unwrap().models_dir;
        assert_eq!(saved().as_deref(), Some("/elsewhere"));
        assert!(shown(cx, "storage-next"));
        click(cx, "storage-default");
        assert_eq!(saved(), None);
        assert!(!shown(cx, "storage-next"));

        // A config that cannot be read is left alone.
        std::fs::write(&file, "not toml [").unwrap();
        view.update(cx, |v, cx| v.set_folder(Some("/x".into()), cx));
        assert!(view.read_with(cx, |v, _| v.error.is_some() && v.notice.is_none()));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "not toml [");

        view.update(cx, |v, cx| {
            v.state_dir = None;
            v.base = None;
            v.set_folder(None, cx);
            v.refresh(cx);
            assert!(v.items.is_empty());
        });
        cx.run_until_parked();
        // Its tab in Settings looks at the disk when it is opened.
        let held = state.clone();
        let (disk, settings) = cx.update(|_, cx| {
            let disk = cx.new(|_| StorageView::new(Some(held.clone()), None));
            let settings = cx.new(|cx| SettingsView::from_state_dir(Ok(held), cx));
            (disk, settings)
        });
        let shown_disk = disk.clone();
        let (_, cx) = cx.add_window_view(move |_, cx| {
            settings.update(cx, |view, _| view.storage = Some(shown_disk));
            Holder(settings)
        });
        roomy(cx);
        click(cx, "settings-storage");
        assert!(shown(cx, "storage-choose"));
        assert_eq!(disk.read_with(cx, |v, _| v.items.len()), 4);

        assert_eq!(
            [size(0), size(1), size(500_000_000), size(3_000_000_000)],
            ["empty", "1 KB", "500 MB", &gigabytes(3_000_000_000)]
        );
    }

    #[test]
    fn only_the_clicked_row_asks_again() {
        assert_eq!(clear_label(Some(1), 1), "Really clear?");
        assert_eq!(clear_label(Some(2), 1), "Clear");
        assert_eq!(clear_label(None, 1), "Clear");
    }
}
