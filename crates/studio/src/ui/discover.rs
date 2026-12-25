//! Downloads page: LiteRT models from Hugging Face, small ones first.

use gpui::{Context, Entity, FontWeight, Window, div, prelude::*, px};

use crate::catalog::{self, CatalogFile, Npu, Sort};
use crate::engine;
use crate::ui::Env;
use crate::ui::models::ModelsView;
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};
use crate::{ImportRequest, ModelCmds, sources};

const GB: u64 = 1_000_000_000;

const SIZES: [(&str, Option<u64>); 3] = [
    ("Lite ≤ 1 GB", Some(GB)),
    ("≤ 4 GB", Some(4 * GB)),
    ("Any size", None),
];

pub struct DiscoverView {
    cmds: Result<ModelCmds, String>,
    api: String,
    cli_base: Option<std::path::PathBuf>,
    pub files: Vec<CatalogFile>,
    /// Repos whose sizes are read, out of how many.
    scanned: (usize, usize),
    scanning: bool,
    size: usize,
    chat_only: bool,
    vendor: Option<Npu>,
    sort: Sort,
    /// The models installed here, shown above the catalog.
    library: Option<Entity<ModelsView>>,
    downloading: Option<String>,
    /// Bytes of the current download already on disk.
    fetched: u64,
    pub error: Option<String>,
    notice: Option<String>,
    search: Entity<TextInput>,
    /// The repo whose model card is open, with the card once it is read.
    readme: Option<(String, Option<Result<String, String>>)>,
}

impl DiscoverView {
    pub fn new(env: Env, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search models, or paste owner/name…", cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&search, |view, _, event, cx| {
            if matches!(event, TextInputEvent::Submit) {
                view.look_up(cx);
            }
        })
        .detach();
        Self {
            cmds: env.model_cmds(),
            api: env.catalog_api,
            cli_base: env.cli_base,
            files: Vec::new(),
            scanned: (0, 0),
            scanning: false,
            size: 0,
            chat_only: true,
            vendor: None,
            sort: Sort::default(),
            library: None,
            downloading: None,
            fetched: 0,
            error: None,
            notice: None,
            search,
            readme: None,
        }
    }

    fn show_readme(&mut self, repo: String, cx: &mut Context<Self>) {
        self.readme = Some((repo.clone(), None));
        cx.notify();
        let (api, wanted) = (self.api.clone(), repo.clone());
        let task = cx.background_spawn(async move { catalog::readme_from(&api, &wanted) });
        cx.spawn(async move |this, cx| {
            let card = task.await;
            this.update(cx, |view, cx| {
                // The reader may have moved on.
                if let Some((open, slot)) = &mut view.readme
                    && *open == repo
                {
                    *slot = Some(card);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn readme_page(
        &self,
        repo: &str,
        card: Option<&Result<String, String>>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let url = catalog::page_url(repo);
        let body = match card {
            None => div()
                .debug_selector(|| "readme-loading".into())
                .text_color(theme.muted)
                .child("Reading the model card…"),
            Some(Err(e)) => widgets::error_banner(e, theme),
            Some(Ok(text)) => div()
                .debug_selector(|| "readme-text".into())
                .child(crate::ui::chat::reply(0, text, theme)),
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(widgets::button(
                        "readme-back",
                        None,
                        "← Downloads",
                        Kind::Plain,
                        false,
                        theme,
                        cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                            this.readme = None;
                            cx.notify();
                        }),
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .child(repo.to_string()),
                    )
                    .child(widgets::icon_button(
                        "readme-page",
                        "external",
                        "Open on Hugging Face",
                        theme,
                        move |_, _, cx| cx.open_url(&url),
                    )),
            )
            .child(body)
    }

    pub fn attach_library(&mut self, library: Entity<ModelsView>, cx: &mut Context<Self>) {
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        self.library = Some(library);
    }

    /// The id `file` would be installed under here.
    fn local_id(&self, file: &CatalogFile, cx: &gpui::App) -> String {
        let id = catalog::registry_id(&file.file);
        sources::local_id(&crate::ui::sources(cx), &id, &file.repo)
    }

    /// Name the supplier of models installed before it was recorded: those
    /// whose file has the size of files in one repo only.
    fn learn_sources(&mut self, cx: &mut Context<Self>) {
        let (Ok(cmds), Some(library)) = (&self.cmds, &self.library) else {
            return;
        };
        let known = sources::load(&cmds.state_dir);
        for row in &library.read(cx).rows {
            let model = cmds.home.join(".litert-lm/models").join(&row.id);
            let Ok(size) = std::fs::metadata(model.join("model.litertlm")).map(|m| m.len()) else {
                continue;
            };
            let mut repos = self
                .files
                .iter()
                .filter(|f| f.size == size)
                .map(|f| &f.repo);
            if let Some(repo) = repos.next()
                && repos.all(|other| other == repo)
                && !known.contains_key(&row.id)
            {
                sources::set(&cmds.state_dir, &row.id, Some(repo));
            }
        }
        cx.set_global(crate::ui::Sources(sources::load(&cmds.state_dir)));
    }

    /// The repo an installed model was published in, once the catalog is read.
    fn published_in(&self, id: &str) -> Option<String> {
        let home = &self.cmds.as_ref().ok()?.home;
        let file = home
            .join(".litert-lm/models")
            .join(id)
            .join("model.litertlm");
        let size = std::fs::metadata(file).ok()?.len();
        self.files
            .iter()
            .find(|f| f.size == size)
            .map(|f| f.repo.clone())
    }

    fn installed(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let library = self.library.as_ref()?.read(cx);
        if library.rows.is_empty() {
            return None;
        }
        let active = crate::ui::active_model(cx);
        let rows = library.rows.iter().map(|row| {
            let loaded = active
                .as_deref()
                .map(engine::split_spec)
                .filter(|(id, _)| *id == row.id);
            let badge = if library.loading.as_deref() == Some(&row.id) {
                Some("Loading…".to_string())
            } else {
                loaded.map(|(_, backend)| {
                    backend.map_or("Loaded".to_string(), |b| format!("Loaded · {}", b.label()))
                })
            };
            let id = row.id.clone();
            // The same size as a published file is that file: its card applies.
            let repo = self.published_in(&row.id);
            widgets::card(theme)
                .flex_none()
                .flex_row()
                .items_center()
                .debug_selector(move || format!("installed-{id}"))
                .child(widgets::icon("cube", 18., theme.accent))
                .child({
                    let id = row.id.clone();
                    div()
                        .id(gpui::SharedString::from(format!("about-{id}")))
                        .debug_selector(move || format!("about-{id}"))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(crate::ui::model_name(&row.id, cx))
                        .when_some(repo, |name, repo| {
                            name.cursor_pointer().on_click(cx.listener(
                                move |this, _: &gpui::ClickEvent, _w, cx| {
                                    this.show_readme(repo.clone(), cx)
                                },
                            ))
                        })
                })
                .child(widgets::accelerators(&row.id, row.runs, theme))
                .children(badge.map(|b| {
                    let (id, text) = (row.id.clone(), b.clone());
                    div()
                        .debug_selector(move || format!("badge-{id}-{text}"))
                        .child(widgets::badge(b, theme.ok, theme.hover))
                }))
                .child(widgets::badge(row.size.clone(), theme.fg, theme.hover))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap_2()
                .child(widgets::section(
                    "ON THIS COMPUTER",
                    format!("{}", library.rows.len()),
                    theme,
                ))
                .children(rows),
        )
    }

    #[cfg(test)]
    #[cfg(unix)]
    pub(crate) fn scanning(&self) -> bool {
        self.scanning
    }

    /// Read the catalog once; rows appear as each repo's sizes arrive.
    pub fn scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning || !self.files.is_empty() {
            return;
        }
        self.scanning = true;
        self.error = None;
        cx.notify();
        let api = self.api.clone();
        cx.spawn(async move |this, cx| {
            let base = api.clone();
            let repos = cx
                .background_spawn(async move { catalog::repos_from(&base) })
                .await;
            let repos = match repos {
                Ok(repos) => repos,
                Err(e) => {
                    let _ = this.update(cx, |view, cx| {
                        view.scanning = false;
                        view.error = Some(e);
                        cx.notify();
                    });
                    return;
                }
            };
            let total = repos.len();
            for (done, repo) in repos.into_iter().enumerate() {
                // One unreadable repo only hides its own rows.
                let base = api.clone();
                let files = cx
                    .background_spawn(async move { catalog::files_from(&base, &repo) })
                    .await
                    .unwrap_or_default();
                let alive = this.update(cx, |view, cx| {
                    view.files.extend(files);
                    view.scanned = (done + 1, total);
                    cx.notify();
                });
                if alive.is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |view, cx| {
                view.scanning = false;
                view.learn_sources(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The repo the search box names, and whether its files are listed.
    fn named(&self, cx: &Context<Self>) -> Option<(String, bool)> {
        let id = catalog::repo_id(self.search.read(cx).content())?;
        let listed = self.files.iter().any(|f| f.repo.eq_ignore_ascii_case(id));
        Some((id.to_string(), listed))
    }

    /// Fetch the repo named in the search box: the scan only reads LiteRT's own.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        let Some((id, false)) = self.named(cx) else {
            return;
        };
        self.error = None;
        let (api, repo) = (self.api.clone(), id.clone());
        let task = cx.background_spawn(async move { catalog::repo_files(&api, &repo) });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            this.update(cx, |view, cx| {
                match found {
                    Ok(files) if files.is_empty() => {
                        view.error = Some(format!("No .litertlm model in {id}"));
                    }
                    // A second Enter may have added them meanwhile.
                    Ok(files) => {
                        view.files.retain(|f| !f.repo.eq_ignore_ascii_case(&id));
                        view.files.extend(files);
                    }
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn download(&mut self, file: CatalogFile, cx: &mut Context<Self>) {
        if self.downloading.is_some() {
            return;
        }
        let cmds = match self.cmds.clone() {
            Ok(cmds) => cmds,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let id = self.local_id(&file, cx);
        self.downloading = Some(format!("{}/{}", file.repo, file.file));
        self.error = None;
        self.notice = None;
        self.fetched = 0;
        self.watch_progress(file.repo.clone(), cx);
        cx.notify();
        let (id_of_it, repo) = (id.clone(), file.repo.clone());
        let request = ImportRequest {
            source: file.file,
            id: Some(id.clone()),
            hf_repo: Some(file.repo),
            hf_token: None,
        };
        let task = cx.background_spawn(async move {
            let done = cmds.import(&request)?;
            sources::set(&cmds.state_dir, &id_of_it, Some(&repo));
            Ok::<_, String>(done)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                view.downloading = None;
                match result {
                    Ok(_) => {
                        view.notice = Some(format!("Added {id}. Load it in Models."));
                        if let Some(library) = &view.library {
                            library.update(cx, |library, cx| library.refresh(cx));
                        }
                    }
                    Err(e) => view.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Poll the download's size on disk until it ends.
    fn watch_progress(&mut self, repo: String, cx: &mut Context<Self>) {
        let Some(base) = self.cli_base.clone() else {
            return;
        };
        // Files a previous download of this repo left behind don't count.
        let before = catalog::fetched_bytes(&base, &repo);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let bytes = catalog::fetched_bytes(&base, &repo).saturating_sub(before);
                let still = this.update(cx, |view, cx| {
                    view.fetched = bytes;
                    cx.notify();
                    view.downloading.is_some()
                });
                if !still.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }

    fn row(
        &self,
        i: usize,
        file: CatalogFile,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let key = format!("{}/{}", file.repo, file.file);
        // Someone else's repo says whose it is.
        let name = file
            .repo
            .strip_prefix("litert-community/")
            .unwrap_or(&file.repo)
            .to_string();
        let size = size_label(file.size);
        let npu = catalog::npu(&file.file);
        let elsewhere = catalog::made_for(&file.file);
        // Importing the same file again would only cost the download.
        let id = self.local_id(&file, cx);
        let installed = self
            .library
            .as_ref()
            .is_some_and(|l| l.read(cx).rows.iter().any(|row| row.id == id));
        let usable = elsewhere.is_none() && !installed;
        let tags = [
            Some(match elsewhere {
                None => ("Runs here", theme.ok),
                Some(device) => (device, theme.warn),
            }),
            catalog::other_use(&file.repo).map(|use_| (use_, theme.warn)),
            catalog::note(&file.file).map(|note| (note, theme.muted)),
        ];
        let page = catalog::page_url(&file.repo);
        let repo = file.repo.clone();
        widgets::card(theme)
            .flex_none()
            .flex_row()
            .items_center()
            .child(widgets::icon(
                npu.map_or("cube", Npu::icon),
                22.,
                theme.accent,
            ))
            .child(
                div()
                    .id(("readme", i))
                    .debug_selector(move || format!("readme-{i}"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.show_readme(repo.clone(), cx)
                    }))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted)
                            .truncate()
                            .child(format!("{} · {} downloads", file.file, file.downloads)),
                    )
                    .child(div().flex().flex_wrap().gap_1().pt_1().children(
                        tags.into_iter().flatten().map(|(tag, color)| {
                            div()
                                .debug_selector(move || format!("tag-{i}-{tag}"))
                                .child(widgets::badge(tag, color, theme.hover))
                        }),
                    )),
            )
            .children(npu.map(|v| widgets::badge(v.label().to_string(), theme.fg, theme.hover)))
            .child(widgets::accelerators(
                &i.to_string(),
                catalog::runs(&file.file),
                theme,
            ))
            .child(widgets::badge(size, theme.fg, theme.hover))
            .child(widgets::icon_button(
                format!("page-{i}"),
                "external",
                "Open on Hugging Face",
                theme,
                move |_, _, cx| cx.open_url(&page),
            ))
            .child(widgets::button(
                format!("get-{i}"),
                Some("download"),
                if installed {
                    "Installed".to_string()
                } else {
                    get_label(
                        self.downloading.as_deref(),
                        &key,
                        usable,
                        self.fetched,
                        file.size,
                    )
                },
                Kind::Plain,
                self.downloading.is_some() || !usable,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.download(file.clone(), cx)
                }),
            ))
    }
}

impl gpui::Render for DiscoverView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        if let Some((repo, card)) = &self.readme {
            let page = self.readme_page(repo, card.as_ref(), &theme, cx);
            return div()
                .id("readme-view")
                .size_full()
                .overflow_y_scroll()
                .p_6()
                .pt(px(36.))
                .text_color(theme.fg)
                .child(page)
                .into_any_element();
        }
        let needle = self.search.read(cx).content().to_string();
        let named = self.named(cx);
        // A repo asked for by name shows all it holds, whatever the filters say.
        let mut matching = match &named {
            Some((id, true)) => self
                .files
                .iter()
                .filter(|f| f.repo.eq_ignore_ascii_case(id))
                .collect(),
            _ => catalog::filter(
                &self.files,
                &needle,
                SIZES[self.size].1,
                self.chat_only,
                self.vendor,
            ),
        };
        self.sort.apply(&mut matching);
        let matching: Vec<CatalogFile> = matching.into_iter().cloned().collect();
        let count = if self.scanning {
            format!(
                "{} shown · reading {}/{}",
                matching.len(),
                self.scanned.0,
                self.scanned.1
            )
        } else {
            format!("{} shown", matching.len())
        };
        let rows: Vec<_> = matching
            .into_iter()
            .enumerate()
            .map(|(i, f)| self.row(i, f, &theme, cx))
            .collect();
        let sizes =
            widgets::segmented(&theme).children(SIZES.iter().enumerate().map(|(i, (label, _))| {
                widgets::segment(
                    *label,
                    "cube",
                    *label,
                    self.size == i,
                    &theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.size = i;
                        cx.notify();
                    }),
                )
            }));
        let kinds = widgets::segmented(&theme).children(
            [(true, "chat", "Chat"), (false, "spark", "All kinds")].map(|(only, icon, label)| {
                widgets::segment(
                    label,
                    icon,
                    label,
                    self.chat_only == only,
                    &theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.chat_only = only;
                        cx.notify();
                    }),
                )
            }),
        );
        let vendors = widgets::segmented(&theme).children(
            std::iter::once(None)
                .chain(Npu::ALL.map(Some))
                .map(|vendor| {
                    let label = vendor.map_or("Runs here", Npu::label);
                    widgets::segment(
                        label,
                        vendor.map_or("monitor", Npu::icon),
                        label,
                        self.vendor == vendor,
                        &theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            this.vendor = vendor;
                            // NPU builds are mostly past the lite size.
                            if vendor.is_some() {
                                this.size = SIZES.len() - 1;
                            }
                            cx.notify();
                        }),
                    )
                }),
        );
        let sorts = widgets::segmented(&theme).children(Sort::ALL.map(|sort| {
            widgets::segment(
                sort.label(),
                "sliders",
                sort.label(),
                self.sort == sort,
                &theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.sort = sort;
                    cx.notify();
                }),
            )
        }));
        let installed = self.installed(&theme, cx);
        div()
            .id("discover-view")
            .flex()
            .flex_col()
            .gap_3()
            .p_6()
            .pt(px(36.))
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(widgets::page_title("Downloads"))
            .child(div().flex_none().child(self.search.clone()))
            .child(div().flex().flex_wrap().gap_2().child(sizes).child(kinds))
            .child(div().flex().flex_wrap().gap_2().child(vendors).child(sorts))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(vendor_note(self.vendor)),
            )
            .when_some(self.error.as_deref(), |this, e| {
                this.child(widgets::error_banner(e, &theme))
            })
            .children(
                self.notice
                    .clone()
                    .map(|n| div().text_sm().text_color(theme.ok).child(n)),
            )
            .children(installed)
            .children(named.as_ref().filter(|(_, listed)| !listed).map(|(id, _)| {
                div().flex().child(widgets::button(
                    "look-up",
                    Some("download"),
                    format!("Look up {id} on Hugging Face"),
                    Kind::Plain,
                    false,
                    &theme,
                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.look_up(cx)),
                ))
            }))
            .child(widgets::section(
                if matches!(named, Some((_, true))) {
                    "HUGGING FACE"
                } else {
                    "LITERT COMMUNITY"
                },
                count,
                &theme,
            ))
            .children(rows)
            .into_any_element()
    }
}

fn size_label(bytes: u64) -> String {
    if bytes < GB {
        format!("{} MB", bytes / 1_000_000)
    } else {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    }
}

/// What a row's button says while `downloading` is being fetched.
fn get_label(
    downloading: Option<&str>,
    key: &str,
    usable: bool,
    fetched: u64,
    size: u64,
) -> String {
    if downloading != Some(key) {
        return if usable { "Get" } else { "Other hardware" }.into();
    }
    // Past the last byte, the CLI still registers the model.
    if fetched >= size {
        "Installing…".into()
    } else {
        format!("{}%", fetched * 100 / size.max(1))
    }
}

fn vendor_note(vendor: Option<Npu>) -> &'static str {
    match vendor {
        Some(Npu::Nvidia) => {
            "TensorRT RTX speeds up this model on GeForce RTX, on Windows and Linux."
        }
        Some(Npu::Apple) => "Core AI runs on the Apple Neural Engine: load with NPU.",
        Some(Npu::Intel) => "OpenVINO builds for the NPU of Intel Core Ultra.",
        _ => "\"Runs here\" hides builds made for other hardware.",
    }
}

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[gpui::test]
    fn the_chosen_filters_are_the_marked_ones(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (_, cx) = open(&sandbox, cx);
        for (on, off) in [
            ("on:Lite ≤ 1 GB", "on:Any size"),
            ("on:Chat", "on:All kinds"),
            ("on:Runs here", "on:Apple"),
        ] {
            assert!(shown(cx, on) && !shown(cx, off), "{on}");
        }
    }

    #[gpui::test]
    fn a_download_turns_the_other_buttons_off(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        assert!(shown(cx, "get-0") && !shown(cx, "off:get-0"));
        view.update(cx, |v, cx| {
            v.downloading = Some("another".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "off:get-0"));
    }

    #[test]
    fn rows_say_the_size_and_the_progress() {
        let limits = SIZES.map(|(_, limit)| limit);
        assert_eq!(limits, [Some(1_000_000_000), Some(4_000_000_000), None]);
        assert_eq!(size_label(999_999_999), "999 MB");
        assert_eq!(size_label(1_000_000_000), "1.0 GB");
        assert_eq!(size_label(2_500_000_000), "2.5 GB");
        let label = |key, usable, fetched| get_label(key, "r/f", usable, fetched, 200);
        assert_eq!(label(None, true, 0), "Get");
        assert_eq!(label(Some("other"), false, 0), "Other hardware");
        assert_eq!(label(Some("r/f"), true, 50), "25%");
        assert_eq!(label(Some("r/f"), true, 200), "Installing…");
        assert!(vendor_note(Some(Npu::Nvidia)).starts_with("TensorRT"));
        assert!(vendor_note(Some(Npu::Apple)).starts_with("Core AI"));
        assert!(vendor_note(Some(Npu::Intel)).starts_with("OpenVINO"));
        assert!(vendor_note(None).starts_with("\"Runs here\""));
    }

    use crate::ui::testing::*;
    use std::time::Duration;

    #[gpui::test]
    fn anyones_repo_is_looked_up_by_name(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(|request| {
            let body = if request.contains("/tree/main") {
                r#"[{"path":"big_coreai_4k.litertlm","size":3000000000}]"#
            } else if request.contains("/o/empty") {
                r#"{"id":"o/empty","siblings":[]}"#
            } else if request.contains("/o/gone") {
                return (404, String::new());
            } else {
                r#"{"id":"Someone/model","downloads":7,"siblings":[{"rfilename":"big_coreai_4k.litertlm"}]}"#
            };
            (200, body.to_string())
        });
        let (view, cx) = open(&sandbox, cx);
        let ask = |text: &str, cx: &mut gpui::VisualTestContext| {
            view.update(cx, |v, cx| {
                v.search.update(cx, |i, cx| {
                    i.set_content(text, cx);
                    cx.emit(TextInputEvent::Submit);
                    // An impatient second Enter lists nothing twice.
                    cx.emit(TextInputEvent::Submit);
                });
            });
            cx.run_until_parked();
        };
        // Too big for "Lite", yet shown: it was asked for by name.
        ask("https://huggingface.co/Someone/model", cx);
        settle(cx, |cx| shown(cx, "get-0"));
        assert!(!shown(cx, "look-up") && !shown(cx, "get-1"));
        for (text, said) in [("o/empty", "No .litertlm model"), ("o/gone", "unreachable")] {
            ask(text, cx);
            settle(cx, |cx| {
                view.read_with(cx, |v, _| {
                    v.error.as_deref().is_some_and(|e| e.contains(said))
                })
            });
            assert!(shown(cx, "look-up"));
        }
        click(cx, "look-up");
        // Only Enter asks: the box's other keys do nothing here.
        view.update(cx, |v, cx| {
            v.search
                .update(cx, |_, cx| cx.emit(TextInputEvent::Complete));
        });
        // Not a repo's name: nothing to look up.
        ask("just words", cx);
        assert!(!shown(cx, "look-up"));
    }

    /// One small chat model, one vendor build and one repo that cannot be read.
    fn catalog_answers(request: &str) -> (u16, String) {
        if request.contains("/tree/main") {
            if request.contains("o/broken") {
                return (500, String::new());
            }
            return (
                200,
                r#"[{"path":"tiny.litertlm","size":5000000},
                    {"path":"big_qualcomm_sm8750.litertlm","size":2000000000}]"#
                    .into(),
            );
        }
        let repo = |id: &str| {
            format!(r#"{{"id":"{id}","downloads":3,"siblings":[{{"rfilename":"a.litertlm"}}]}}"#)
        };
        (200, format!("[{},{}]", repo("o/chat"), repo("o/broken")))
    }

    fn open<'a>(
        sandbox: &Sandbox,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<DiscoverView>, &'a mut gpui::VisualTestContext) {
        let env = sandbox.env.clone();
        let (view, cx) = cx.add_window_view(|_, cx| DiscoverView::new(env, cx));
        roomy(cx);
        (view, cx)
    }

    fn scanned<'a>(
        sandbox: &Sandbox,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<DiscoverView>, &'a mut gpui::VisualTestContext) {
        sandbox.serve(catalog_answers);
        let (view, cx) = open(sandbox, cx);
        view.update(cx, |v, cx| {
            v.scan(cx);
            v.scan(cx);
        });
        settle(cx, |cx| view.read_with(cx, |v, _| !v.scanning));
        (view, cx)
    }

    #[gpui::test]
    fn scan_once_then_filter_by_size_kind_and_vendor(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        assert_eq!(
            view.read_with(cx, |v, _| (v.files.len(), v.scanned)),
            (2, (2, 2))
        );
        view.update(cx, |v, cx| v.scan(cx));
        assert_eq!(
            sandbox.requests().len(),
            3,
            "a finished scan is not repeated"
        );

        assert!(shown(cx, "get-0") && !shown(cx, "get-1"));
        for (segment, size) in [("≤ 4 GB", 1), ("Any size", 2), ("Lite ≤ 1 GB", 0)] {
            click(cx, segment);
            assert_eq!(view.read_with(cx, |v, _| v.size), size);
        }
        click(cx, "All kinds");
        assert!(view.read_with(cx, |v, _| !v.chat_only));
        click(cx, "Chat");
        assert!(view.read_with(cx, |v, _| v.chat_only));
        for vendor in Npu::ALL {
            click(cx, vendor.label());
            assert_eq!(
                view.read_with(cx, |v, _| (v.vendor, v.size)),
                (Some(vendor), 2)
            );
        }
        click(cx, Npu::Qualcomm.label());
        // Shown, but it cannot be fetched for this computer.
        click(cx, "get-0");
        assert!(view.read_with(cx, |v, _| v.downloading.is_none()));
        click(cx, "Runs here");
        assert_eq!(view.read_with(cx, |v, _| (v.vendor, v.size)), (None, 2));
        view.update(cx, |v, cx| {
            v.search.update(cx, |i, cx| i.set_content("nothing", cx));
        });
        cx.run_until_parked();
        assert!(!shown(cx, "get-0"));
    }

    #[gpui::test]
    fn get_imports_from_the_repo_and_reports(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        click(cx, "get-0");
        settle(cx, |cx| view.read_with(cx, |v, _| v.downloading.is_none()));
        assert!(
            sandbox
                .argv()
                .contains("import tiny.litertlm tiny --from-huggingface-repo o/chat")
        );
        assert_eq!(
            view.read_with(cx, |v, _| v.notice.clone()),
            Some("Added tiny. Load it in Models.".into())
        );

        sandbox.fail_cli(true);
        click(cx, "get-0");
        settle(cx, |cx| view.read_with(cx, |v, _| v.error.is_some()));
        assert!(view.read_with(cx, |v, _| v.notice.is_none() && v.downloading.is_none()));
    }

    #[gpui::test]
    fn progress_counts_only_the_new_bytes(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        let partial = sandbox.env.cli_base.clone().unwrap().join("downloading");
        std::fs::create_dir_all(&partial).unwrap();
        std::fs::write(partial.join("old"), [0; 100]).unwrap();
        let tick = |cx: &mut gpui::VisualTestContext| {
            cx.executor().advance_clock(Duration::from_millis(500));
            cx.run_until_parked();
        };
        view.update(cx, |v, cx| {
            v.downloading = Some("o/chat/tiny.litertlm".into());
            v.watch_progress("o/chat".into(), cx);
            // A second download waits for the first.
            v.download(v.files[0].clone(), cx);
        });
        cx.run_until_parked();
        std::fs::write(partial.join("new"), [0; 40]).unwrap();
        tick(cx);
        assert_eq!(view.read_with(cx, |v, _| v.fetched), 40);
        // Past the last byte the row says it is installing.
        view.update(cx, |v, cx| {
            v.fetched = u64::MAX / 200;
            cx.notify();
        });
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.downloading = None;
            cx.notify();
        });
        tick(cx);
        std::fs::write(partial.join("new"), [0; 90]).unwrap();
        tick(cx);
        assert_eq!(view.read_with(cx, |v, _| v.fetched), 40, "polling stopped");
    }

    #[gpui::test]
    fn rows_open_their_page_and_sort(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        click(cx, "page-0");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://huggingface.co/o/chat")
        );
        assert!(shown(cx, "on:Most downloaded") && !shown(cx, "on:Smallest"));
        for sort in Sort::ALL.into_iter().rev() {
            click(cx, sort.label());
            assert_eq!(view.read_with(cx, |v, _| v.sort), sort);
        }
    }

    #[gpui::test]
    fn a_model_opens_its_card_in_the_app(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        sandbox.serve(|request| {
            assert!(request.contains("/o/chat/raw/main/README.md"), "{request}");
            (200, "---\nx: 1\n---\n# Tiny\n".into())
        });
        click(cx, "readme-0");
        settle(cx, |cx| shown(cx, "readme-text"));
        assert_eq!(
            view.read_with(cx, |v, _| v.readme.clone()),
            Some(("o/chat".into(), Some(Ok("\n# Tiny\n".into()))))
        );
        click(cx, "readme-page");
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://huggingface.co/o/chat")
        );
        click(cx, "readme-back");
        assert!(shown(cx, "get-0") && !shown(cx, "readme-text"));

        sandbox.serve(|_| (404, String::new()));
        click(cx, "readme-0");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| matches!(v.readme, Some((_, Some(Err(_))))))
        });
        // A card that arrives after another was opened is dropped.
        view.update(cx, |v, cx| {
            v.show_readme("o/slow".into(), cx);
            v.readme = Some(("o/other".into(), None));
        });
        cx.run_until_parked();
        assert!(shown(cx, "readme-loading"));
    }

    #[gpui::test]
    fn installed_models_are_listed_with_what_is_loaded(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = scanned(&sandbox, cx);
        assert!(!shown(cx, "installed-alpha"));
        let cmds = sandbox.env.model_cmds();
        let library = cx.new(|cx| ModelsView::from_cmds(cmds, cx));
        view.update(cx, |v, cx| v.attach_library(library.clone(), cx));
        cx.run_until_parked();
        // Nothing listed until the registry has been read.
        assert!(!shown(cx, "installed-alpha"));
        click(cx, "get-0");
        settle(cx, |cx| view.read_with(cx, |v, _| v.downloading.is_none()));
        settle(cx, |cx| shown(cx, "installed-alpha"));
        assert!(shown(cx, "installed-beta"));
        // Only a file the catalog publishes has a card to open.
        let model = sandbox.env.home.join(".litert-lm/models/alpha");
        std::fs::create_dir_all(&model).unwrap();
        let file = std::fs::File::create(model.join("model.litertlm")).unwrap();
        file.set_len(5_000_000).unwrap();
        let other = sandbox.env.home.join(".litert-lm/models/beta");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("model.litertlm"), "own build").unwrap();
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        click(cx, "about-beta");
        assert!(view.read_with(cx, |v, _| v.readme.is_none()));
        view.update(cx, |_, cx| cx.notify());
        cx.run_until_parked();
        click(cx, "about-alpha");
        assert_eq!(
            view.read_with(cx, |v, _| v.readme.as_ref().map(|r| r.0.clone())),
            Some("o/chat".into())
        );
        click(cx, "readme-back");
        assert!(!shown(cx, "badge-alpha-Loaded") && !shown(cx, "badge-beta-Loaded"));
        for (spec, badge) in [("alpha,npu", "Loaded · NPU"), ("alpha", "Loaded")] {
            cx.update(|_, cx| crate::ui::set_active_model(Some(spec.into()), &sandbox.state(), cx));
            cx.run_until_parked();
            assert!(shown(cx, format!("badge-alpha-{badge}")), "{badge}");
            assert!(!shown(cx, format!("badge-beta-{badge}")), "{badge}");
        }
        library.update(cx, |l, cx| {
            l.loading = Some("beta".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "badge-beta-Loading…"));
        assert!(!shown(cx, "badge-alpha-Loading…"));
    }

    #[gpui::test]
    fn closing_the_page_ends_a_scan(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(catalog_answers);
        let env = sandbox.env.clone();
        let view = cx.new(|cx| DiscoverView::new(env, cx));
        cx.executor().allow_parking();
        view.update(cx, |v, cx| v.scan(cx));
        drop(view);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_unreachable_catalog_and_a_missing_state_dir_show(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.serve(|_| (500, String::new()));
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, cx| v.scan(cx));
        settle(cx, |cx| view.read_with(cx, |v, _| !v.scanning));
        assert!(view.read_with(cx, |v, _| {
            v.error.as_ref().unwrap().contains("Hugging Face")
        }));

        view.update(cx, |v, cx| {
            v.cmds = Err("no state dir".into());
            v.cli_base = None;
            v.download(
                CatalogFile {
                    repo: "o/r".into(),
                    file: "a.litertlm".into(),
                    size: 1,
                    downloads: 0,
                },
                cx,
            );
            v.watch_progress("o/r".into(), cx);
        });
        assert_eq!(
            view.read_with(cx, |v, _| v.error.clone()),
            Some("no state dir".into())
        );
    }

    #[gpui::test]
    fn an_installed_model_learns_who_published_it(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.models(&["tiny", "other", "odd"]);
        let odd = sandbox.env.home.join(".litert-lm/models/odd");
        std::fs::create_dir_all(&odd).unwrap();
        std::fs::write(odd.join("model.litertlm"), "no such size").unwrap();
        let folder = sandbox.env.home.join(".litert-lm/models/tiny");
        std::fs::create_dir_all(&folder).unwrap();
        let model = std::fs::File::create(folder.join("model.litertlm")).unwrap();
        model.set_len(5_000_000).unwrap();
        sandbox.serve(catalog_answers);
        let (view, cx) = open(&sandbox, cx);
        let cmds = sandbox.env.model_cmds();
        let library = cx.update(|_, cx| cx.new(|cx| ModelsView::from_cmds(cmds, cx)));
        library.update(cx, |l, cx| l.refresh(cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.attach_library(library.clone(), cx);
            v.scan(cx);
        });
        settle(cx, |cx| view.read_with(cx, |v, _| !v.scanning));
        cx.update(|_, cx| {
            assert_eq!(crate::ui::model_name("tiny", cx), "o/tiny");
            assert_eq!(crate::ui::model_name("other", cx), "other");
        });
        // A size two repos publish says nothing about who made it.
        sandbox.models(&["twin"]);
        let twin = sandbox.env.home.join(".litert-lm/models/twin");
        std::fs::create_dir_all(&twin).unwrap();
        let model = std::fs::File::create(twin.join("model.litertlm")).unwrap();
        model.set_len(5_000_000).unwrap();
        library.update(cx, |l, cx| l.refresh(cx));
        cx.run_until_parked();
        view.update(cx, |v, cx| {
            v.files.push(CatalogFile {
                repo: "o/else".into(),
                file: "t.litertlm".into(),
                size: 5_000_000,
                downloads: 1,
            });
            v.learn_sources(cx);
        });
        cx.update(|_, cx| assert_eq!(crate::ui::model_name("twin", cx), "twin"));
    }

    #[gpui::test]
    fn an_installed_model_is_not_fetched_again(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.models(&["tiny"]);
        let (view, cx) = scanned(&sandbox, cx);
        assert!(shown(cx, "tag-0-Runs here") && !shown(cx, "off:get-0"));
        let cmds = sandbox.env.model_cmds();
        let library = cx.update(|_, cx| cx.new(|cx| ModelsView::from_cmds(cmds, cx)));
        library.update(cx, |l, cx| l.refresh(cx));
        view.update(cx, |v, cx| v.attach_library(library.clone(), cx));
        cx.run_until_parked();
        assert!(shown(cx, "off:get-0"), "it is already here");

        // A build for something else than chat says so, with its window.
        view.update(cx, |v, cx| {
            v.files = vec![CatalogFile {
                repo: "o/embeddinggemma".into(),
                file: "e_4k.litertlm".into(),
                size: 1,
                downloads: 1,
            }];
            v.chat_only = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "tag-0-Embeddings, not chat") && shown(cx, "tag-0-4k context"));
    }
}
