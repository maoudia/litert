//! Downloads page: LiteRT models from Hugging Face, small ones first.

use gpui::{Context, Entity, FontWeight, Window, div, prelude::*, px};

use crate::catalog::{self, CatalogFile, Npu};
use crate::ui::Env;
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
    downloading: Option<String>,
    /// Bytes of the current download already on disk.
    fetched: u64,
    pub error: Option<String>,
    notice: Option<String>,
    search: Entity<TextInput>,
}

impl DiscoverView {
    pub fn new(env: Env, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextInput::new("Search models…", cx));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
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
            downloading: None,
            fetched: 0,
            error: None,
            notice: None,
            search,
        }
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
                cx.notify();
            });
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
        let name = file
            .repo
            .rsplit('/')
            .next()
            .unwrap_or(&file.repo)
            .to_string();
        let size = size_label(file.size);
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
                get_label(
                    self.downloading.as_deref(),
                    &key,
                    usable,
                    self.fetched,
                    file.size,
                ),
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
            .child(widgets::section("LITERT COMMUNITY", count, &theme))
            .children(rows)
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
}
