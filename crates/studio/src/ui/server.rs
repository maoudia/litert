//! The Status page (statistics, activity, system) and the Server page
//! (network, endpoints, startup). Both read the same polled state.

use gpui::{
    ClipboardItem, Context, Entity, FontWeight, Hsla, Window, div, prelude::*, px, relative,
};

use crate::address;
use crate::stats::{self, Activity, Record};
use crate::ui::logs::LogView;
use crate::ui::system::{self, Readings, gigabytes, npu_state};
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
    /// The model parameters card of the Server page.
    pub params: Option<Entity<crate::ui::params::ParamsView>>,
}

impl ServerView {
    /// Test/embedding constructor over injected commands.
    pub fn with_cmds(cmds: ServerCmds, cx: &mut Context<Self>) -> Self {
        Self::build(Ok(cmds), cx)
    }

    pub(crate) fn build(cmds: Result<ServerCmds, String>, cx: &mut Context<Self>) -> Self {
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
            params: None,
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
                if !poll.answering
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
    /// Ours runs, or one started outside the app holds the port.
    answering: bool,
    system: Readings,
    records: Vec<Record>,
    activity: Activity,
}

fn poll(cmds: &ServerCmds) -> Result<Poll, String> {
    let status = cmds.status()?;
    let log = std::fs::read_to_string(lmkit_core::supervisor::log_file(&cmds.state_dir))
        .unwrap_or_default();
    Ok(Poll {
        answering: status.running || lmkit_core::supervisor::port_open(&status.host, status.port),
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
                    .children(hour_label(hour))
            }),
        ))
        .children(activity.days.iter().map(|day| {
            labelled(
                day.label.clone(),
                cells(&|hour| {
                    let color = heat_color(day.hours[hour], peak, theme);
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
                    .child(crate::ui::model_name(id, cx)),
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
        let (state, fg, bg) = hero_state(self.status.is_some(), self.busy, running, theme);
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
        let exposed = host == "0.0.0.0";
        widgets::card(theme)
            .gap_2()
            .children(widgets::mark(exposed, "lan-warning".into()))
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
                    .text_color(if exposed { theme.warn } else { theme.muted })
                    .child(if exposed {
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
        let state_dir = cmds.state_dir.clone();
        widgets::segmented(theme).children(address::choices(listen).into_iter().map(|host| {
            let (value, state_dir) = (host.clone(), state_dir.clone());
            widgets::segment(
                format!("url-{host}"),
                "link",
                host.clone(),
                chosen == host,
                theme,
                cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                    this.error = address::choose(&value, &state_dir).err();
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
            widgets::switch("autostart", autostart, theme).on_click(cx.listener(
                move |this, _: &gpui::ClickEvent, _w, cx| this.set_autostart(!autostart, cx),
            )),
        ))
    }

    fn system_card(&self, theme: &Theme) -> gpui::Div {
        let r = &self.system;
        let ram = match memory_share(r.ram_used, r.ram_total) {
            Some((used, total, share)) => {
                let color = meter_color(share, theme);
                row("System memory", theme)
                    .children(widgets::mark(true, "memory".into()))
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
            .children(r.npu_busy.map(|busy| {
                row("Neural Engine (NPU)", theme)
                    .child(value_text(npu_state(busy).to_string(), theme))
            }))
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
        let shown = records_since(&self.records, since);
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

        let per_model = per_model(&shown).into_iter().map(|(model, s)| {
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
                                .child(crate::ui::model_name(model, cx)),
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
            Page::Server => {
                let mut page = self.server_page(&theme, cx);
                // First, so it is seen without scrolling.
                if let Some(params) = &self.params {
                    page.insert(0, params.clone().into_any_element());
                }
                ("Server", page)
            }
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

/// The hours named above the heatmap: every third one.
fn hour_label(hour: usize) -> Option<String> {
    hour.is_multiple_of(3).then(|| format!("{hour:02}"))
}

/// One heatmap cell: the busiest hour is opaque, a quiet one a quarter.
fn heat_color(requests: u32, peak: u32, theme: &Theme) -> gpui::Hsla {
    if requests == 0 {
        theme.hover
    } else {
        theme
            .ok
            .opacity(0.25 + 0.75 * requests as f32 / peak as f32)
    }
}

fn hero_state(
    known: bool,
    busy: bool,
    running: bool,
    theme: &Theme,
) -> (&'static str, gpui::Hsla, gpui::Hsla) {
    if busy {
        ("Working…", theme.warn, theme.warn_bg)
    } else if !known {
        ("Checking…", theme.muted, theme.hover)
    } else if running {
        ("Running", theme.ok, theme.ok_bg)
    } else {
        ("Stopped", theme.muted, theme.hover)
    }
}

/// Used and total bytes with the share in use, when both are known.
fn memory_share(used: Option<u64>, total: Option<u64>) -> Option<(u64, u64, f64)> {
    let (used, total) = (used?, total.filter(|total| *total > 0)?);
    Some((used, total, used as f64 / total as f64))
}

/// Memory past nine tenths is a warning.
fn meter_color(share: f64, theme: &Theme) -> gpui::Hsla {
    if share > 0.9 {
        theme.warn
    } else {
        theme.accent
    }
}

fn records_since(records: &[Record], since: u64) -> Vec<&Record> {
    records.iter().filter(|r| r.at >= since).collect()
}

/// A summary per model, by name.
fn per_model<'a>(records: &[&'a Record]) -> Vec<(&'a str, stats::Summary)> {
    let mut models: Vec<&str> = records.iter().map(|r| r.model.as_str()).collect();
    models.sort_unstable();
    models.dedup();
    models
        .into_iter()
        .map(|model| {
            let own = records.iter().copied().filter(|r| r.model == model);
            (model, stats::summarize(own))
        })
        .collect()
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
        click(cx, "autostart");
        assert!(dir.path().join(AUTOSTART).exists());
        click(cx, "autostart");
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

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    #[gpui::test]
    fn a_running_server_keeps_its_model_and_marks_the_range(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "start");
        settle(cx, |cx| running(&view, cx));
        idle(&view, cx);
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();
        assert!(cx.update(|_, cx| crate::ui::active_model(cx)).is_some());

        show(&view, Page::Status, cx);
        view.update(cx, |v, cx| {
            (v.system.ram_used, v.system.ram_total) = (Some(1), Some(2));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "memory"));
        click(cx, "All time");
        assert!(shown(cx, "on:All time") && !shown(cx, "on:Session"));
    }

    #[test]
    fn the_heatmap_names_every_third_hour() {
        assert_eq!(hour_label(3).as_deref(), Some("03"));
        assert_eq!(hour_label(4), None);
    }

    #[gpui::test]
    fn colours_and_states_follow_the_numbers(cx: &mut gpui::TestAppContext) {
        let theme = cx.update(|cx| Theme::new(cx));
        assert_eq!(heat_color(0, 8, &theme), theme.hover);
        assert_eq!(heat_color(8, 8, &theme), theme.ok.opacity(1.));
        assert_eq!(heat_color(4, 8, &theme), theme.ok.opacity(0.625));
        let state = |known, busy, running| hero_state(known, busy, running, &theme);
        assert_eq!(state(true, true, true).0, "Working…");
        assert_eq!(state(false, false, false).0, "Checking…");
        assert_eq!(state(true, false, true), ("Running", theme.ok, theme.ok_bg));
        assert_eq!(state(true, false, false).0, "Stopped");
        assert_eq!(memory_share(Some(1), Some(4)), Some((1, 4, 0.25)));
        assert_eq!(memory_share(Some(1), Some(0)), None);
        assert_eq!(memory_share(None, Some(4)), None);
        assert_eq!(meter_color(0.9, &theme), theme.accent);
        assert_eq!(meter_color(0.91, &theme), theme.warn);
    }

    #[test]
    fn statistics_are_cut_by_time_and_split_by_model() {
        let record = |at, model: &str| Record {
            at,
            model: model.into(),
            ..Record::default()
        };
        let records = [record(1, "b"), record(2, "a"), record(3, "b")];
        assert_eq!(records_since(&records, 2).len(), 2);
        let split = per_model(&records_since(&records, 0));
        let counts: Vec<_> = split.iter().map(|(m, s)| (*m, s.requests)).collect();
        assert_eq!(counts, [("a", 1), ("b", 2)]);
    }

    #[gpui::test]
    fn the_chosen_options_are_the_marked_ones(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        // A server started by hand answers on the port: the choice stays.
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();
        assert!(cx.update(|_, cx| crate::ui::active_model(cx)).is_some());
        let config = sandbox.state().join("config.toml");
        let listening = std::fs::read_to_string(&config).unwrap();
        // A port nothing listens on: a freed one could be taken again by a
        // test running alongside.
        std::fs::write(&config, "port = 1\n").unwrap();
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| crate::ui::active_model(cx)),
            None,
            "nothing runs"
        );
        std::fs::write(&config, listening).unwrap();
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();

        show(&view, Page::Server, cx);
        for (on, off) in [
            ("on:This computer", "on:Local network"),
            ("on:url-127.0.0.1", "on:url-localhost"),
        ] {
            assert!(shown(cx, on) && !shown(cx, off), "{on}");
        }
        assert!(!shown(cx, "lan-warning") && !shown(cx, "on:autostart"));
        view.update(cx, |v, cx| {
            v.status.as_mut().unwrap().host = "0.0.0.0".into();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "lan-warning"));

        show(&view, Page::Status, cx);
        assert!(shown(cx, "on:Session") && !shown(cx, "on:All time"));
    }

    use crate::ui::testing::*;
    use std::time::Duration;

    type Visual = gpui::VisualTestContext;

    fn open<'a>(
        sandbox: &Sandbox,
        cx: &'a mut gpui::TestAppContext,
    ) -> (Entity<ServerView>, &'a mut Visual) {
        let cmds = sandbox.env.server_cmds().unwrap();
        let (view, cx) = cx.add_window_view(|_, cx| ServerView::with_cmds(cmds, cx));
        roomy(cx);
        view.update(cx, |v, cx| v.refresh(cx));
        cx.run_until_parked();
        (view, cx)
    }

    fn idle(view: &Entity<ServerView>, cx: &mut Visual) {
        settle(cx, |cx| view.read_with(cx, |v, _| !v.busy));
    }

    fn running(view: &Entity<ServerView>, cx: &mut Visual) -> bool {
        view.read_with(cx, |v, _| v.running())
    }

    fn show(view: &Entity<ServerView>, page: Page, cx: &mut Visual) {
        view.update(cx, |v, cx| {
            v.page = page;
            cx.notify();
        });
        cx.run_until_parked();
    }

    fn clipboard(cx: &mut Visual) -> String {
        cx.read_from_clipboard().and_then(|c| c.text()).unwrap()
    }

    #[gpui::test]
    fn start_restart_and_stop_from_the_header(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        assert!(!running(&view, cx));
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));

        click(cx, "start");
        settle(cx, |cx| running(&view, cx));
        idle(&view, cx);
        show(&view, Page::Server, cx);
        let first = view.read_with(cx, |v, _| v.status.as_ref().unwrap().pid);
        click(cx, "restart");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| {
                !v.busy && v.status.as_ref().unwrap().pid != first
            })
        });
        // Saving while it runs restarts it too.
        click(cx, "save-port");
        idle(&view, cx);
        assert!(view.read_with(cx, |v, _| v.error.is_none() && v.notice.is_some()));

        click(cx, "stop");
        settle(cx, |cx| !running(&view, cx));
        assert!(view.read_with(cx, |v, _| v.error.is_none()));
    }

    #[gpui::test]
    fn failed_starts_and_restarts_are_shown(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let (view, cx) = open(&sandbox, cx);
        click(cx, "start");
        settle(cx, |cx| running(&view, cx));
        idle(&view, cx);
        std::fs::remove_file(sandbox.dir.path().join("litert-lm")).unwrap();
        click(cx, "restart");
        settle(cx, |cx| {
            view.read_with(cx, |v, _| !v.busy && v.error.is_some())
        });
        view.update(cx, |v, cx| {
            v.error = None;
            v.status.as_mut().unwrap().running = false;
            v.toggle(cx);
            // Nothing else starts while one action runs.
            v.toggle(cx);
            v.restart(cx);
        });
        settle(cx, |cx| {
            view.read_with(cx, |v, _| !v.busy && v.error.is_some())
        });
    }

    #[gpui::test]
    fn autostart_runs_once_and_only_when_stopped(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        std::fs::write(sandbox.state().join(AUTOSTART), "").unwrap();
        let (view, cx) = open(&sandbox, cx);
        view.update(cx, |v, cx| v.start_if_wanted(cx));
        settle(cx, |cx| running(&view, cx));
        idle(&view, cx);
        view.update(cx, |v, cx| {
            v.start_if_wanted(cx);
            assert!(!v.busy, "already running");
        });

        // Turning it off and on again is saved; a failure is reported.
        show(&view, Page::Server, cx);
        assert!(shown(cx, "on:autostart"));
        click(cx, "autostart");
        assert!(!sandbox.state().join(AUTOSTART).exists());
        view.update(cx, |v, cx| v.set_autostart(false, cx));
        assert!(view.read_with(cx, |v, _| v.error.as_ref().unwrap().contains("startup")));
    }

    #[gpui::test]
    fn endpoints_addresses_and_network_form(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let port = config::load(&config::path(&sandbox.state()))
            .unwrap()
            .port
            .unwrap();
        let (view, cx) = open(&sandbox, cx);
        show(&view, Page::Server, cx);
        for (label, path) in [
            ("OpenAI base URL", "/v1"),
            ("Chat completions", "/v1/chat/completions"),
            ("Responses", "/v1/responses"),
            ("Embeddings", "/v1/embeddings"),
            ("Models / health", "/v1/models"),
        ] {
            click(cx, label);
            assert_eq!(clipboard(cx), format!("http://127.0.0.1:{port}{path}"));
        }
        click(cx, "url-localhost");
        click(cx, "OpenAI base URL");
        assert_eq!(clipboard(cx), format!("http://localhost:{port}/v1"));

        let save = |host: &str, port: &str, cx: &mut Visual| {
            view.update(cx, |v, cx| {
                v.host.update(cx, |i, cx| i.set_content(host, cx));
                v.port.update(cx, |i, cx| i.set_content(port, cx));
                v.save_network(None, cx);
            });
            view.read_with(cx, |v, _| v.error.clone())
        };
        for host in ["", "a b", "http://x"] {
            assert!(
                save(host, "80", cx).unwrap().starts_with("address"),
                "{host}"
            );
        }
        for bad in ["0", "65536", "x"] {
            assert!(save("h", bad, cx).unwrap().starts_with("port"), "{bad}");
        }
        assert_eq!(save("h.local", "1", cx), None);
        click(cx, "This computer");
        let cfg = config::load(&config::path(&sandbox.state())).unwrap();
        assert_eq!(
            (cfg.host.as_deref(), cfg.port),
            (Some("127.0.0.1"), Some(1))
        );
        click(cx, "Local network");
        cx.run_until_parked();
        assert!(shown(cx, "url-127.0.0.1"));

        // Neither an unwritable address choice nor config goes unnoticed.
        let choice = sandbox.state().join("url_host");
        let _ = std::fs::remove_file(&choice);
        std::fs::create_dir(&choice).unwrap();
        click(cx, "url-localhost");
        assert!(view.read_with(cx, |v, _| v.error.is_some()));
        std::fs::remove_file(config::path(&sandbox.state())).unwrap();
        std::fs::create_dir(config::path(&sandbox.state())).unwrap();
        assert!(save("h", "2", cx).is_some());
    }

    #[gpui::test]
    fn a_state_directory_that_cannot_be_made_is_reported(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::PermissionsExt;
        let sandbox = Sandbox::new();
        let locked = sandbox.dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let mut cmds = sandbox.env.server_cmds().unwrap();
        cmds.state_dir = locked.join("state");
        let view = cx.new(|cx| ServerView::with_cmds(cmds, cx));
        view.update(cx, |v, cx| {
            v.port.update(cx, |i, cx| i.set_content("80", cx));
            v.host.update(cx, |i, cx| i.set_content("h", cx));
            v.save_network(None, cx);
            assert!(v.error.is_some());
        });
    }

    #[gpui::test]
    fn status_page_shows_statistics_activity_and_the_machine(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let file = stats::file(&sandbox.state());
        for (at, model) in [
            (1, "old"),
            (stats::now() + 5, "alpha"),
            (stats::now() + 5, "beta"),
        ] {
            let record = Record {
                at,
                model: model.into(),
                prompt_tokens: 1500,
                completion_tokens: 9,
                first_token_ms: 500,
                total_ms: 1500,
                ..Record::default()
            };
            stats::append(&file, &record);
        }
        std::fs::write(
            lmkit_core::supervisor::log_file(&sandbox.state()),
            "127.0.0.1 - - [22/Dec/2026 22:02:40] \"POST /v1/chat/completions HTTP/1.1\" 200 -\n",
        )
        .unwrap();
        let (view, cx) = open(&sandbox, cx);
        assert_eq!(view.read_with(cx, |v, _| v.records.len()), 3);
        assert!(view.read_with(cx, |v, _| v.activity.ok == 1));
        click(cx, "All time");
        assert!(view.read_with(cx, |v, _| !v.session_only));
        click(cx, "Session");
        assert!(view.read_with(cx, |v, _| v.session_only));

        // Every reading present, under and over the memory warning, then none.
        for used in [Some(5), Some(95), None] {
            view.update(cx, |v, cx| {
                v.system = Readings {
                    server_bytes: used,
                    uptime: used.map(|_| "01:00".into()),
                    ram_used: used,
                    ram_total: Some(100),
                    gpu_percent: used,
                    gpu_bytes: used,
                    npu_busy: used.map(|u| u > 50),
                    cpu_percent: used,
                    milliwatts: used,
                };
                cx.notify();
            });
            cx.run_until_parked();
        }
        for running in [true, false] {
            view.update(cx, |v, cx| {
                v.status.as_mut().unwrap().running = running;
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(shown(cx, "stop"), running);
        }
        cx.update(|_, cx| {
            crate::ui::set_active_model(Some("alpha,gpu".into()), &sandbox.state(), cx)
        });
        cx.run_until_parked();
        cx.update(|_, cx| crate::ui::set_active_model(Some("alpha".into()), &sandbox.state(), cx));
        cx.run_until_parked();

        // Clearing asks twice; changing the range disarms it.
        click(cx, "stats-clear");
        click(cx, "All time");
        assert!(view.read_with(cx, |v, _| !v.confirm_clear));
        std::fs::remove_file(&file).unwrap();
        click(cx, "stats-clear");
        click(cx, "stats-clear");
        assert!(view.read_with(cx, |v, _| v.records.is_empty() && v.error.is_none()));
        view.update(cx, |v, cx| {
            std::fs::create_dir(&file).unwrap();
            v.confirm_clear = true;
            v.clear_stats(cx);
        });
        assert!(view.read_with(cx, |v, _| v.error.as_ref().unwrap().contains("clear")));
    }

    #[gpui::test]
    fn polling_keeps_the_status_current(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let cmds = sandbox.env.server_cmds().unwrap();
        let view = cx.new(|cx| ServerView::with_cmds(cmds, cx));
        let tick = |cx: &mut gpui::TestAppContext| {
            cx.executor().advance_clock(Duration::from_secs(2));
            cx.run_until_parked();
        };
        view.update(cx, |v, cx| {
            v.start_polling(cx);
            v.start_polling(cx);
        });
        cx.run_until_parked();
        assert!(view.read_with(cx, |v, _| v.status.is_some()));
        // A config that stops parsing surfaces on the next tick.
        std::fs::write(config::path(&sandbox.state()), "[").unwrap();
        tick(cx);
        assert!(view.read_with(cx, |v, _| v.error.is_some()));
        drop(view);
        tick(cx);
        tick(cx);
    }

    #[gpui::test]
    fn without_commands_every_action_reports_or_does_nothing(cx: &mut gpui::TestAppContext) {
        let (view, cx) =
            cx.add_window_view(|_, cx| ServerView::build(Err("no state dir".into()), cx));
        roomy(cx);
        view.update(cx, |v, cx| {
            v.start_polling(cx);
            v.refresh(cx);
            v.toggle(cx);
            v.restart(cx);
            v.save_network(None, cx);
            v.set_autostart(true, cx);
            v.start_if_wanted(cx);
            v.confirm_clear = true;
            v.clear_stats(cx);
            assert_eq!(v.base_url(), None);
        });
        show(&view, Page::Server, cx);
        assert_eq!(
            view.read_with(cx, |v, _| v.error.clone()),
            Some("no state dir".into())
        );
    }

    #[test]
    fn binary_sources_have_labels() {
        use BinarySource::*;
        let labels = [Explicit, Env, ConfigFile, Install, Path].map(|s| source_label(&s));
        assert_eq!(labels, ["explicit", "env", "config", "install", "path"]);
    }
}
