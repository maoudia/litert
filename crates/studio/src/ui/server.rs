//! The Status page (statistics, activity, system) and the Server page
//! (network, endpoints, startup). Both read the same polled state.

use gpui::{
    ClipboardItem, Context, Entity, FontWeight, Hsla, Window, div, prelude::*, px, relative,
};

use crate::address;
use crate::stats::{self, Activity, Record};
use crate::ui::logs::LogView;
use crate::ui::system::{self, Readings, gigabytes};
use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, Kind};
use crate::{BinarySource, ServerCmds, ServerStatus};
use lmkit_core::config;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Status,
    Server,
}

/// Marker file: start the server when the app opens.
const AUTOSTART: &str = "autostart";

pub struct ServerView {
    cmds: Result<ServerCmds, String>,
    pub page: Page,
    pub status: Option<ServerStatus>,
    pub busy: bool,
    pub error: Option<String>,
    pub log: Entity<LogView>,
    polling_started: bool,
    system: Readings,
    records: Vec<Record>,
    activity: Activity,
    /// Statistics since this launch, or since forever.
    session_only: bool,
    launched: u64,
    confirm_clear: bool,
    autostart: bool,
    host: Entity<TextInput>,
    port: Entity<TextInput>,
    port_filled: bool,
    notice: Option<String>,
}

impl ServerView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self::build(ServerCmds::live(), cx)
    }

    /// Test/embedding constructor over injected commands.
    pub fn with_cmds(cmds: ServerCmds, cx: &mut Context<Self>) -> Self {
        Self::build(Ok(cmds), cx)
    }

    fn build(cmds: Result<ServerCmds, String>, cx: &mut Context<Self>) -> Self {
        let log = cx.new(|cx| LogView::new(cmds.clone().ok(), cx));
        let host = cx.new(|cx| TextInput::new("127.0.0.1", cx));
        let port = cx.new(|cx| TextInput::new("9379", cx));
        let autostart = cmds
            .as_ref()
            .is_ok_and(|c| c.state_dir.join(AUTOSTART).exists());
        Self {
            cmds,
            page: Page::Status,
            status: None,
            busy: false,
            error: None,
            log,
            polling_started: false,
            system: Readings::default(),
            records: Vec::new(),
            activity: Activity::default(),
            session_only: true,
            launched: stats::now(),
            confirm_clear: false,
            autostart,
            host,
            port,
            port_filled: false,
            notice: None,
        }
    }

    /// Refresh status on a background thread.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let cmds = match self.cmds.clone() {
            Ok(cmds) => cmds,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        let task = cx.background_spawn(async move { poll(&cmds) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| view.apply(result, cx)).ok();
        })
        .detach();
    }

    fn apply(&mut self, result: Result<Poll, String>, cx: &mut Context<Self>) {
        match result {
            Ok(poll) => {
                // A stopped server holds no model.
                if !poll.status.running
                    && let Ok(cmds) = &self.cmds
                {
                    crate::ui::set_active_model(None, &cmds.state_dir, cx);
                }
                if !self.port_filled {
                    let host = poll.status.host.clone();
                    self.host
                        .update(cx, |input, cx| input.set_content(&host, cx));
                    let port = poll.status.port.to_string();
                    self.port
                        .update(cx, |input, cx| input.set_content(&port, cx));
                    self.port_filled = true;
                }
                self.status = Some(poll.status);
                self.system = poll.system;
                self.records = poll.records;
                self.activity = poll.activity;
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    /// Start the server if the user asked for that at launch.
    pub fn start_if_wanted(&mut self, cx: &mut Context<Self>) {
        let stopped = self
            .cmds
            .as_ref()
            .is_ok_and(|c| c.status().is_ok_and(|s| !s.running));
        if self.autostart && stopped {
            self.toggle(cx);
        }
    }

    fn set_autostart(&mut self, on: bool, cx: &mut Context<Self>) {
        let Ok(cmds) = &self.cmds else { return };
        let marker = cmds.state_dir.join(AUTOSTART);
        let done = if on {
            std::fs::create_dir_all(&cmds.state_dir).and_then(|()| std::fs::write(&marker, ""))
        } else {
            std::fs::remove_file(&marker)
        };
        match done {
            Ok(()) => self.autostart = on,
            Err(e) => self.error = Some(format!("cannot save the startup setting: {e}")),
        }
        cx.notify();
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        let Ok(cmds) = self.cmds.clone() else { return };
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        crate::ui::set_active_model(None, &cmds.state_dir, cx);
        cx.notify();
        let task = cx.background_spawn(async move {
            cmds.stop()?;
            cmds.start(Some(lmkit_core::supervisor::READY_TIMEOUT))
                .map(|_| ())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |view, cx| {
                view.busy = false;
                if let Err(e) = result {
                    view.error = Some(e);
                }
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Write host and/or port to config.toml, restarting a running server.
    pub fn save_network(&mut self, host: Option<&str>, cx: &mut Context<Self>) {
        let Ok(cmds) = self.cmds.clone() else { return };
        // A preset button gives the address; otherwise the field has it.
        if let Some(preset) = host {
            self.host
                .update(cx, |input, cx| input.set_content(preset, cx));
        }
        let host = self.host.read(cx).content().trim().to_string();
        if host.is_empty() || host.contains(|c: char| c.is_whitespace() || c == '/') {
            self.error = Some(format!(
                "address: \"{host}\" must be an IP address or a host name"
            ));
            cx.notify();
            return;
        }
        let raw = self.port.read(cx).content().trim().to_string();
        let port = match raw.parse::<u16>() {
            Ok(port) if port > 0 => port,
            _ => {
                self.error = Some(format!(
                    "port: \"{raw}\" must be a whole number from 1 to 65535"
                ));
                cx.notify();
                return;
            }
        };
        let file = config::path(&cmds.state_dir);
        let saved = config::load(&file).and_then(|mut cfg| {
            cfg.port = Some(port);
            cfg.host = Some(host.clone());
            std::fs::create_dir_all(&cmds.state_dir).map_err(|e| e.to_string())?;
            config::save(&file, &cfg)
        });
        match saved {
            Ok(()) => {
                self.error = None;
                self.notice = Some("Saved.".into());
                if self.status.as_ref().is_some_and(|s| s.running) {
                    self.restart(cx);
                } else {
                    self.refresh(cx);
                }
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn clear_stats(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.confirm_clear, true) {
            cx.notify();
            return;
        }
        self.confirm_clear = false;
        if let Ok(cmds) = &self.cmds {
            match std::fs::remove_file(stats::file(&cmds.state_dir)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    self.error = Some(format!("cannot clear statistics: {e}"));
                }
                _ => self.records.clear(),
            }
        }
        cx.notify();
    }

    /// Start when stopped, stop when running.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.busy {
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
        let running = self.status.as_ref().is_some_and(|s| s.running);
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = cx.background_spawn(async move {
            if running {
                cmds.stop().map(|_| ())
            } else {
                cmds.start(Some(lmkit_core::supervisor::READY_TIMEOUT))
                    .map(|_| ())
            }
        });
        cx.spawn(async move |this, cx| {
            let action_result = task.await;
            this.update(cx, |view, cx| {
                view.busy = false;
                if let Err(e) = action_result {
                    view.error = Some(e);
                }
                view.refresh(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Poll status every 2 s (called once from the app shell).
    pub fn start_polling(&mut self, cx: &mut Context<Self>) {
        if self.polling_started {
            return;
        }
        self.polling_started = true;
        let Ok(cmds) = self.cmds.clone() else {
            return;
        };
        self.log.update(cx, |log, cx| log.start_polling(cx));
        cx.spawn(async move |this, cx| {
            loop {
                let cmds = cmds.clone();
                let result = cx.background_spawn(async move { poll(&cmds) }).await;
                if this.update(cx, |view, cx| view.apply(result, cx)).is_err() {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(2))
                    .await;
            }
        })
        .detach();
    }
}

struct Poll {
    status: ServerStatus,
    system: Readings,
    records: Vec<Record>,
    activity: Activity,
}

fn poll(cmds: &ServerCmds) -> Result<Poll, String> {
    let status = cmds.status()?;
    let log = std::fs::read_to_string(lmkit_core::supervisor::log_file(&cmds.state_dir))
        .unwrap_or_default();
    Ok(Poll {
        system: system::read(status.pid),
        records: stats::load(&stats::file(&cmds.state_dir)),
        // shortcut: rereads the whole log every poll; tail it if logs grow large.
        activity: stats::activity(&log, 7),
        status,
    })
}

fn source_label(source: &BinarySource) -> &'static str {
    match source {
        BinarySource::Explicit => "explicit",
        BinarySource::Env => "env",
        BinarySource::ConfigFile => "config",
        BinarySource::Install => "install",
        BinarySource::Path => "path",
    }
}

/// A big centred number with a caption.
fn metric(title: &'static str, value: String, theme: &Theme) -> gpui::Div {
    widgets::card(theme)
        .flex_1()
        .min_w(px(180.))
        .items_center()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .text_color(theme.muted)
                .child(title),
        )
        .child(div().text_2xl().font_weight(FontWeight::BOLD).child(value))
}

fn row(label: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .py_1()
        .border_b_1()
        .border_color(theme.border.opacity(0.5))
        .text_sm()
        .child(div().flex_none().child(label))
}

fn value_text(value: impl Into<String>, theme: &Theme) -> gpui::Div {
    div()
        .min_w_0()
        .truncate()
        .font_family("Menlo")
        .text_xs()
        .text_color(theme.muted)
        .child(value.into())
}

fn meter(fraction: f64, color: Hsla, theme: &Theme) -> gpui::Div {
    div()
        .w(px(220.))
        .h(px(6.))
        .rounded_full()
        .bg(theme.hover)
        .child(
            div()
                .h_full()
                .rounded_full()
                .w(relative(fraction.clamp(0., 1.) as f32))
                .bg(color),
        )
}

/// Requests per hour, darker meaning busier.
fn heatmap(activity: &Activity, theme: &Theme) -> gpui::Div {
    let peak = activity
        .days
        .iter()
        .flat_map(|d| d.hours)
        .max()
        .unwrap_or(1)
        .max(1);
    let cells = |cell: &dyn Fn(usize) -> gpui::Div| {
        div().flex().flex_1().gap_0p5().children((0..24).map(cell))
    };
    let labelled = |label: String, content: gpui::Div| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(52.))
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted)
                    .child(label),
            )
            .child(content)
    };
    widgets::card(theme)
        .gap_1()
        .child(labelled(
            String::new(),
            cells(&|hour| {
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(theme.muted)
                    .when(hour % 3 == 0, |this| this.child(format!("{hour:02}")))
            }),
        ))
        .children(activity.days.iter().map(|day| {
            labelled(
                day.label.clone(),
                cells(&|hour| {
                    let n = day.hours[hour];
                    let color = if n == 0 {
                        theme.hover
                    } else {
                        theme.ok.opacity(0.25 + 0.75 * n as f32 / peak as f32)
                    };
                    div().flex_1().h(px(14.)).rounded_sm().bg(color)
                }),
            )
        }))
        .when(activity.days.is_empty(), |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme.muted)
                    .child("No requests yet."),
            )
        })
}

fn active_card(theme: &Theme, cx: &gpui::App) -> gpui::Div {
    let active = crate::ui::active_model(cx);
    match active.as_deref().map(crate::engine::split_spec) {
        Some((id, backend)) => widgets::card(theme)
            .flex_row()
            .items_center()
            .child(widgets::icon(
                backend.map_or("cube", |b| b.id()),
                20.,
                theme.accent,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(id.to_string()),
            )
            .child(value_text(backend.map_or("Auto", |b| b.label()), theme))
            .child(widgets::badge("Loaded", theme.ok, theme.ok_bg)),
        None => widgets::card(theme).child(
            div()
                .text_sm()
                .text_color(theme.muted)
                .child("No model loaded. Load one from Models or Chat."),
        ),
    }
}

impl ServerView {
    fn running(&self) -> bool {
        self.status.as_ref().is_some_and(|s| s.running)
    }

    /// Where clients on this computer reach the server.
    fn base_url(&self) -> Option<String> {
        let cmds = self.cmds.as_ref().ok()?;
        self.status
            .as_ref()
            .map(|s| address::base_url(&address::chosen(&s.host, &cmds.state_dir), s.port))
    }

    fn hero(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let running = self.running();
        let (state, fg, bg) = match (&self.status, self.busy) {
            (_, true) => ("Working…", theme.warn, theme.warn_bg),
            (None, _) => ("Checking…", theme.muted, theme.hover),
            _ if running => ("Running", theme.ok, theme.ok_bg),
            _ => ("Stopped", theme.muted, theme.hover),
        };
        let address = self.status.as_ref().map_or(String::new(), |s| {
            let verb = if running {
                "Listening on"
            } else {
                "Will listen on"
            };
            format!("{verb} {}:{}", s.host, s.port)
        });
        widgets::card(theme)
            .flex_row()
            .items_center()
            .child(gpui::img(widgets::APP_ICON).size(px(52.)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::BOLD)
                                    .child(concat!("LMKit ", env!("CARGO_PKG_VERSION"))),
                            )
                            .child(widgets::badge(state, fg, bg)),
                    )
                    .child(div().text_sm().text_color(theme.muted).child(address)),
            )
            .when(running, |this| {
                this.child(widgets::button(
                    "restart",
                    Some("refresh"),
                    "Restart",
                    Kind::Plain,
                    self.busy,
                    theme,
                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.restart(cx)),
                ))
            })
            .child(widgets::button(
                if running { "stop" } else { "start" },
                Some(if running { "stop" } else { "play" }),
                if running { "Stop" } else { "Start" },
                if running { Kind::Danger } else { Kind::Primary },
                self.busy,
                theme,
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.toggle(cx)),
            ))
    }

    fn network_card(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let host = self
            .status
            .as_ref()
            .map(|s| s.host.clone())
            .unwrap_or_default();
        let listen = widgets::segmented(theme).children(
            [
                ("127.0.0.1", "monitor", "This computer"),
                ("0.0.0.0", "plug", "Local network"),
            ]
            .map(|(address, icon, label)| {
                widgets::segment(
                    label,
                    icon,
                    label,
                    host == address,
                    theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.save_network(Some(address), cx)
                    }),
                )
            }),
        );
        widgets::card(theme)
            .gap_2()
            .child(row("Listen on", theme).child(listen))
            .child(row("Address", theme).child(div().w(px(220.)).child(self.host.clone())))
            .child(
                row("Port", theme).child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().w(px(110.)).child(self.port.clone()))
                        .child(widgets::button(
                            "save-port",
                            None,
                            "Save",
                            Kind::Plain,
                            self.busy,
                            theme,
                            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                this.save_network(None, cx)
                            }),
                        )),
                ),
            )
            .child(row("Address in URLs", theme).child(self.url_hosts(&host, theme, cx)))
            .child(
                div()
                    .text_xs()
                    .text_color(if host == "0.0.0.0" {
                        theme.warn
                    } else {
                        theme.muted
                    })
                    .child(if host == "0.0.0.0" {
                        "The server has no password: anyone on your network can use it."
                    } else {
                        "Saving restarts a running server."
                    }),
            )
    }

    /// Which name the endpoint and integration URLs carry.
    fn url_hosts(&self, listen: &str, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let Ok(cmds) = &self.cmds else { return div() };
        let chosen = address::chosen(listen, &cmds.state_dir);
        widgets::segmented(theme).children(address::choices(listen).into_iter().map(|host| {
            let value = host.clone();
            widgets::segment(
                format!("url-{host}"),
                "link",
                host.clone(),
                chosen == host,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    if let Ok(cmds) = &this.cmds {
                        this.error = address::choose(&value, &cmds.state_dir).err();
                    }
                    cx.notify();
                }),
            )
        }))
    }

    fn endpoints_card(&self, theme: &Theme) -> gpui::Div {
        let base = self.base_url().unwrap_or_default();
        let endpoints = [
            ("OpenAI base URL", "/v1"),
            ("Chat completions", "/v1/chat/completions"),
            ("Responses", "/v1/responses"),
            ("Embeddings", "/v1/embeddings"),
            ("Models / health", "/v1/models"),
        ]
        .map(|(label, path)| {
            let url = format!("{base}{path}");
            let copy = url.clone();
            row(label, theme).child(
                div()
                    .flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(value_text(url, theme))
                    .child(widgets::button(
                        label,
                        Some("copy"),
                        "",
                        Kind::Plain,
                        false,
                        theme,
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        },
                    )),
            )
        });
        widgets::card(theme).gap_1().children(endpoints)
    }

    fn startup_card(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let autostart = self.autostart;
        widgets::card(theme).child(row("Start the server when the app opens", theme).child(
            widgets::segmented(theme).children([(false, "stop", "Off"), (true, "play", "On")].map(
                |(on, icon, label)| {
                    widgets::segment(
                        label,
                        icon,
                        label,
                        autostart == on,
                        theme,
                        cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                            if this.autostart != on {
                                this.set_autostart(on, cx);
                            }
                        }),
                    )
                },
            )),
        ))
    }

    fn system_card(&self, theme: &Theme) -> gpui::Div {
        let r = &self.system;
        let ram = match (r.ram_used, r.ram_total) {
            (Some(used), Some(total)) if total > 0 => {
                let share = used as f64 / total as f64;
                let color = if share > 0.9 {
                    theme.warn
                } else {
                    theme.accent
                };
                row("System memory", theme)
                    .child(meter(share, color, theme))
                    .child(value_text(
                        format!("{} / {}", gigabytes(used), gigabytes(total)),
                        theme,
                    ))
            }
            _ => row("System memory", theme).child(value_text("—", theme)),
        };
        let dash = || "—".to_string();
        widgets::card(theme)
            .gap_1()
            .child(ram)
            .child(row("CPU load", theme).child(value_text(
                r.cpu_percent.map_or_else(dash, |p| format!("{p}%")),
                theme,
            )))
            .child(row("GPU load", theme).child(value_text(
                r.gpu_percent.map_or_else(dash, |p| format!("{p}%")),
                theme,
            )))
            .child(
                row("GPU memory", theme)
                    .child(value_text(r.gpu_bytes.map_or_else(dash, gigabytes), theme)),
            )
            .child(
                row("Power draw, whole computer", theme).child(value_text(
                    r.milliwatts
                        .map_or_else(dash, |mw| format!("{:.1} W", mw as f64 / 1000.)),
                    theme,
                )),
            )
            .child(row("Server memory", theme).child(value_text(
                r.server_bytes.map_or_else(dash, gigabytes),
                theme,
            )))
            .child(
                row("Server uptime", theme)
                    .child(value_text(r.uptime.clone().unwrap_or_else(dash), theme)),
            )
    }

    fn status_page(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let since = if self.session_only { self.launched } else { 0 };
        let shown: Vec<&Record> = self.records.iter().filter(|r| r.at >= since).collect();
        let summary = stats::summarize(shown.iter().copied());
        let speed = |v: Option<f64>| v.map_or("—".into(), |v| format!("{v:.1} tok/s"));

        let range = widgets::segmented(theme).children(
            [(true, "bolt", "Session"), (false, "gauge", "All time")].map(|(only, icon, label)| {
                widgets::segment(
                    label,
                    icon,
                    label,
                    self.session_only == only,
                    theme,
                    cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.session_only = only;
                        this.confirm_clear = false;
                        cx.notify();
                    }),
                )
            }),
        );
        let clear = widgets::button(
            "stats-clear",
            Some("trash"),
            if self.confirm_clear {
                "Delete all?"
            } else {
                ""
            },
            if self.confirm_clear {
                Kind::Danger
            } else {
                Kind::Plain
            },
            self.records.is_empty(),
            theme,
            cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.clear_stats(cx)),
        );

        let mut models: Vec<&str> = shown.iter().map(|r| r.model.as_str()).collect();
        models.sort_unstable();
        models.dedup();
        let per_model = models.into_iter().map(|model| {
            let s = stats::summarize(shown.iter().copied().filter(|r| r.model == model));
            widgets::card(theme)
                .flex_row()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(model.to_string()),
                        )
                        .child(value_text(
                            format!(
                                "prompt {} · output {} · cached {}",
                                stats::compact(s.prompt_tokens),
                                stats::compact(s.completion_tokens),
                                stats::compact(s.cached_tokens)
                            ),
                            theme,
                        )),
                )
                .child(value_text(
                    format!("{} chats · {}", s.requests, speed(s.generation_tps)),
                    theme,
                ))
        });

        vec![
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    widgets::section("CHAT STATS", "measured from chats in this app", theme)
                        .flex_1(),
                )
                .child(range)
                .child(clear)
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(metric("CHATS", stats::compact(summary.requests), theme))
                .child(metric(
                    "PROMPT TOKENS",
                    stats::compact(summary.prompt_tokens),
                    theme,
                ))
                .child(metric(
                    "OUTPUT TOKENS",
                    stats::compact(summary.completion_tokens),
                    theme,
                ))
                .child(metric(
                    "CACHED TOKENS",
                    stats::compact(summary.cached_tokens),
                    theme,
                ))
                .into_any_element(),
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .child(metric(
                    "TIME TO FIRST TOKEN",
                    summary
                        .first_token_ms
                        .map_or("—".into(), |ms| format!("{:.1} s", ms as f64 / 1000.)),
                    theme,
                ))
                .child(metric(
                    "TOKEN GENERATION",
                    speed(summary.generation_tps),
                    theme,
                ))
                .into_any_element(),
            widgets::section("ACTIVE NOW", "", theme).into_any_element(),
            active_card(theme, cx).into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(per_model)
                .into_any_element(),
            widgets::section(
                "REQUESTS",
                format!(
                    "all clients, from the server log · {} ok · {} failed",
                    self.activity.ok, self.activity.failed
                ),
                theme,
            )
            .into_any_element(),
            heatmap(&self.activity, theme).into_any_element(),
            widgets::section("SYSTEM", std::env::consts::ARCH, theme).into_any_element(),
            self.system_card(theme).into_any_element(),
        ]
    }

    fn server_page(&self, theme: &Theme, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let process = self.status.as_ref().map(|status| {
            widgets::card(theme)
                .gap_1()
                .child(row("Process", theme).child(value_text(
                    status.pid.map_or("—".into(), |p| format!("pid {p}")),
                    theme,
                )))
                .child(row("Binary", theme).child(value_text(
                    format!(
                        "{} ({})",
                        status.binary,
                        source_label(&status.binary_source)
                    ),
                    theme,
                )))
        });

        let mut page = vec![
            widgets::section("NETWORK", "", theme).into_any_element(),
            self.network_card(theme, cx).into_any_element(),
            widgets::section("API ENDPOINTS", "OpenAI compatible", theme).into_any_element(),
            self.endpoints_card(theme).into_any_element(),
            widgets::section("STARTUP", "", theme).into_any_element(),
            self.startup_card(theme, cx).into_any_element(),
        ];
        if let Some(process) = process {
            page.push(widgets::section("PROCESS", "", theme).into_any_element());
            page.push(process.into_any_element());
        }
        page
    }
}

impl gpui::Render for ServerView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let (title, content) = match self.page {
            Page::Status => ("Status", self.status_page(&theme, cx)),
            Page::Server => ("Server", self.server_page(&theme, cx)),
        };
        div()
            .id(title)
            .size_full()
            .overflow_y_scroll()
            .text_color(theme.fg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .w_full()
                    .max_w(px(900.))
                    .mx_auto()
                    .p_6()
                    .pt(px(36.))
                    .child(widgets::page_title(title))
                    .when_some(self.error.as_deref(), |this, e| {
                        this.child(widgets::error_banner(e, &theme))
                    })
                    .child(self.hero(&theme, cx))
                    .children(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lmkit_core::supervisor;

    fn cmds(state_dir: &std::path::Path) -> ServerCmds {
        ServerCmds {
            state_dir: state_dir.to_path_buf(),
            bin_env: None,
            home: tempfile::tempdir().unwrap().keep(),
            cwd: tempfile::tempdir().unwrap().keep(),
        }
    }

    #[gpui::test]
    async fn refresh_populates_status(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let view = cx.new(|cx| ServerView::with_cmds(cmds(dir.path()), cx));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            let status = view.status.as_ref().expect("status populated");
            assert!(!status.running);
            assert_eq!(status.port, supervisor::DEFAULT_PORT);
        });
    }

    #[gpui::test]
    async fn saving_the_port_keeps_the_other_settings(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = config::path(dir.path());
        std::fs::write(&file, "model = \"m\"\n").unwrap();
        let view = cx.new(|cx| ServerView::with_cmds(cmds(dir.path()), cx));
        view.update(cx, |view, cx| {
            view.port
                .update(cx, |input, cx| input.set_content("8123", cx));
            view.save_network(Some("0.0.0.0"), cx);
        });
        cx.run_until_parked();
        let cfg = config::load(&file).unwrap();
        assert_eq!((cfg.port, cfg.model.as_deref()), (Some(8123), Some("m")));
        assert_eq!(cfg.host.as_deref(), Some("0.0.0.0"));
    }

    fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let bounds = cx.debug_bounds(selector).expect(selector);
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    async fn clicking_startup_and_clear_stats(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let stats_file = stats::file(dir.path());
        stats::append(&stats_file, &Record::default());
        let c = cmds(dir.path());
        let (view, cx) = cx.add_window_view(|_, cx| ServerView::with_cmds(c, cx));
        view.update(cx, |view, cx| view.refresh(cx));
        cx.run_until_parked();

        // Deleting the statistics takes two clicks.
        click(cx, "stats-clear");
        assert!(stats_file.exists());
        click(cx, "stats-clear");
        assert!(!stats_file.exists());

        view.update(cx, |view, cx| {
            view.page = Page::Server;
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "On");
        assert!(dir.path().join(AUTOSTART).exists());
        click(cx, "Off");
        assert!(!dir.path().join(AUTOSTART).exists());
        click(cx, "Local network");
        let cfg = config::load(&config::path(dir.path())).unwrap();
        assert_eq!(cfg.host.as_deref(), Some("0.0.0.0"));
    }

    #[gpui::test]
    async fn toggle_when_stopped_sets_busy_then_error_on_missing_binary(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let mut c = cmds(dir.path());
        c.bin_env = Some("/nonexistent".into());
        let view = cx.new(|cx| ServerView::with_cmds(c, cx));
        view.update(cx, |view, cx| view.toggle(cx));
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(!view.busy);
            assert!(view.error.is_some());
        });
    }
}
