//! Downloads page: LiteRT models from Hugging Face, small ones first.

use gpui::{Context, Entity, FontWeight, Window, div, prelude::*, px};

use crate::catalog::{self, CatalogFile, Npu};
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};
use crate::{ImportRequest, ModelCmds};

const GB: u64 = 1_000_000_000;

const SIZES: [(&str, Option<u64>); 3] = [
    ("Lite ≤ 1 GB", Some(GB)),
    ("≤ 4 GB", Some(4 * GB)),
    ("Any size", None),
];

pub struct DiscoverView {
    pub files: Vec<CatalogFile>,
    /// Repos whose sizes are read, out of how many.
    scanned: (usize, usize),
    scanning: bool,
    size: usize,
    chat_only: bool,
    vendor: Option<Npu>,
    downloading: Option<String>,
    /// Bytes of the current download already on disk.
    fetched: u64,
    pub error: Option<String>,
    notice: Option<String>,
    search: Entity<TextInput>,
}

impl DiscoverView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search models…", cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        Self {
            files: Vec::new(),
            scanned: (0, 0),
            scanning: false,
            size: 0,
            chat_only: true,
            vendor: None,
            downloading: None,
            fetched: 0,
            error: None,
            notice: None,
            search,
        }
    }

    /// Read the catalog once; rows appear as each repo's sizes arrive.
    pub fn scan(&mut self, cx: &mut Context<Self>) {
        if self.scanning || !self.files.is_empty() {
            return;
        }
        self.scanning = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let repos = cx
                .background_spawn(async move { catalog::fetch_repos() })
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
                let files = cx
                    .background_spawn(async move { catalog::fetch_files(&repo) })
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
                cx.notify();
            });
        })
        .detach();
    }

    fn download(&mut self, file: CatalogFile, cx: &mut Context<Self>) {
        if self.downloading.is_some() {
            return;
        }
        let cmds = match ModelCmds::live() {
            Ok(cmds) => cmds,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let id = catalog::registry_id(&file.file);
        self.downloading = Some(format!("{}/{}", file.repo, file.file));
        self.error = None;
        self.notice = None;
        self.fetched = 0;
        self.watch_progress(file.repo.clone(), cx);
        cx.notify();
        let request = ImportRequest {
            source: file.file,
            id: Some(id.clone()),
            hf_repo: Some(file.repo),
            hf_token: None,
        };
        let task = cx.background_spawn(async move { cmds.import(&request) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                view.downloading = None;
                match result {
                    Ok(_) => view.notice = Some(format!("Added {id}. Load it in Models.")),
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
        let Some(base) = catalog::cli_base() else {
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
        let busy = self.downloading.as_deref() == Some(key.as_str());
        let name = file
            .repo
            .rsplit('/')
            .next()
            .unwrap_or(&file.repo)
            .to_string();
        let size = if file.size < GB {
            format!("{} MB", file.size / 1_000_000)
        } else {
            format!("{:.1} GB", file.size as f64 / GB as f64)
        };
        let npu = catalog::npu(&file.file);
        let usable = catalog::runnable(&file.file);
        widgets::card(theme)
            .flex_none()
            .flex_row()
            .items_center()
            .child(widgets::icon(
                if npu.is_some() { "npu" } else { "cube" },
                22.,
                theme.accent,
            ))
            .child(
                div()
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
                    ),
            )
            .children(npu.map(|v| {
                widgets::badge(
                    format!("{} NPU", v.label()),
                    theme.accent,
                    theme.accent_soft,
                )
            }))
            .child(widgets::badge(size, theme.fg, theme.hover))
            .child(widgets::button(
                format!("get-{i}"),
                Some("download"),
                if busy {
                    // Past the last byte, the CLI still registers the model.
                    if self.fetched >= file.size {
                        "Installing…".to_string()
                    } else {
                        format!("{}%", self.fetched * 100 / file.size.max(1))
                    }
                } else if usable {
                    "Get".to_string()
                } else {
                    "Other hardware".to_string()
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
        let needle = self.search.read(cx).content().to_string();
        let matching: Vec<CatalogFile> = catalog::filter(
            &self.files,
            &needle,
            SIZES[self.size].1,
            self.chat_only,
            self.vendor,
        )
        .into_iter()
        .cloned()
        .collect();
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
                        if vendor.is_some() { "npu" } else { "monitor" },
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
            .child(div().flex().flex_wrap().child(vendors))
            .child(div().text_xs().text_color(theme.muted).child(
                match self.vendor {
                    Some(Npu::Nvidia) => {
                        "TensorRT RTX speeds up this model on GeForce RTX, on Windows and Linux."
                    }
                    Some(Npu::Apple) => "Core AI runs on the Apple Neural Engine: load with NPU.",
                    Some(Npu::Intel) => "OpenVINO builds for the NPU of Intel Core Ultra.",
                    _ => "\"Runs here\" hides builds made for other hardware.",
                },
            ))
            .when_some(self.error.as_deref(), |this, e| {
                this.child(widgets::error_banner(e, &theme))
            })
            .children(
                self.notice
                    .clone()
                    .map(|n| div().text_sm().text_color(theme.ok).child(n)),
            )
            .child(widgets::section("LITERT COMMUNITY", count, &theme))
            .children(rows)
    }
}
