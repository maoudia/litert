//! What the menu bar item says about the server and what its entries do. The
//! native item itself is in `tray.rs`; everything here runs without one.

use std::collections::VecDeque;
use std::time::Duration;

use gpui::{App, AppContext, Context, Task};
use lmkit_core::supervisor;

use crate::ServerCmds;
use crate::stats::{self, Record};
use crate::ui::models::ModelsView;
use crate::ui::system::{self, Readings, gigabytes};

/// Readings kept for the graphs: two minutes.
pub const HISTORY: usize = 40;

/// The server as last looked at.
#[derive(Clone, Debug, Default)]
pub struct Health {
    /// The server this app started is up.
    pub running: bool,
    /// Something answers on the port that the app did not start.
    pub outside: bool,
    pub address: String,
    /// The model spec the chat loaded, such as `gemma,npu`.
    pub model: Option<String>,
    pub system: Readings,
    pub speed: Speed,
}

/// What the replies so far cost, from the app's own records.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Speed {
    pub tokens: u64,
    /// Tokens a second of the last reply and of all, reading then writing.
    pub prefill: [Option<f64>; 2],
    pub decode: [Option<f64>; 2],
}

pub fn speed(records: &[Record]) -> Speed {
    let both = |of: fn(&Record) -> Option<f64>| {
        let all: Vec<f64> = records.iter().filter_map(of).collect();
        let mean = (!all.is_empty()).then(|| all.iter().sum::<f64>() / all.len() as f64);
        [records.last().and_then(of), mean]
    };
    Speed {
        tokens: records.iter().map(|r| r.completion_tokens).sum(),
        prefill: both(Record::prefill_tps),
        decode: both(Record::decode_tps),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Toggle,
    Restart,
    Open,
    Quit,
    /// Quit and take the server down with the app.
    Shutdown,
}

impl Action {
    pub const ALL: [Action; 5] = [
        Action::Toggle,
        Action::Restart,
        Action::Open,
        Action::Quit,
        Action::Shutdown,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Action::Toggle => "toggle",
            Action::Restart => "restart",
            Action::Open => "open",
            Action::Quit => "quit",
            Action::Shutdown => "shutdown",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.id() == id)
    }
}

/// Keeps the item's state and runs what is asked of it.
pub struct Monitor {
    cmds: ServerCmds,
    pub health: Health,
    /// CPU and GPU shares of the last readings, oldest first.
    pub history: VecDeque<[Option<u64>; 2]>,
    pub busy: bool,
    pub error: Option<String>,
    watch: Option<Task<()>>,
    /// The installed models, kept here so a load outlives the panel.
    pub models: Option<gpui::Entity<ModelsView>>,
}

fn look(cmds: &ServerCmds) -> Result<Health, String> {
    let status = cmds.status()?;
    Ok(Health {
        running: status.running,
        outside: !status.running && supervisor::port_open(&status.host, status.port),
        address: format!("{}:{}", status.host, status.port),
        model: crate::engine::read_active(&cmds.state_dir)
            .map(|spec| crate::sources::named_spec(&crate::sources::load(&cmds.state_dir), &spec)),
        system: system::read(status.pid),
        speed: speed(&stats::load(&stats::file(&cmds.state_dir))),
    })
}

impl Monitor {
    pub fn new(cmds: ServerCmds) -> Self {
        Self {
            cmds,
            health: Health::default(),
            history: VecDeque::new(),
            busy: false,
            error: None,
            watch: None,
            models: None,
        }
    }

    /// Look at the server every few seconds for as long as the item lives.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        self.watch = Some(cx.spawn(async move |this, cx| {
            let mut alive = true;
            while alive {
                alive = this.update(cx, |monitor, cx| monitor.refresh(cx)).is_ok();
                cx.background_executor().timer(Duration::from_secs(3)).await;
            }
        }));
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let cmds = self.cmds.clone();
        let task = cx.background_spawn(async move { look(&cmds) });
        cx.spawn(async move |this, cx| {
            let seen = task.await;
            let _ = this.update(cx, |monitor, cx| {
                match seen {
                    Ok(health) => monitor.keep(health),
                    Err(e) => monitor.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn keep(&mut self, health: Health) {
        let now = &health.system;
        self.history.push_back([now.cpu_percent, now.gpu_percent]);
        if self.history.len() > HISTORY {
            self.history.pop_front();
        }
        self.health = health;
    }

    /// Start, stop or restart. One at a time.
    fn run(&mut self, stop: bool, start: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        if stop {
            crate::ui::set_active_model(None, &self.cmds.state_dir, cx);
        }
        cx.notify();
        let cmds = self.cmds.clone();
        let task = cx.background_spawn(async move {
            if stop {
                cmds.stop()?;
            }
            if start {
                cmds.start(Some(supervisor::READY_TIMEOUT))?;
            }
            Ok::<_, String>(())
        });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |monitor, cx| {
                monitor.busy = false;
                monitor.error = done.err();
                monitor.refresh(cx);
            });
        })
        .detach();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        let running = self.health.running;
        self.run(running, !running, cx);
    }

    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.run(true, true, cx);
    }

    /// Stop the server this app started, then quit. A stop that fails keeps
    /// the app open to say so.
    pub fn shutdown(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        crate::ui::set_active_model(None, &self.cmds.state_dir, cx);
        cx.notify();
        let cmds = self.cmds.clone();
        let task = cx.background_spawn(async move { cmds.stop() });
        cx.spawn(async move |this, cx| {
            let done = task.await;
            let _ = this.update(cx, |monitor, cx| {
                monitor.busy = false;
                match done {
                    Ok(_) => cx.quit(),
                    Err(e) => monitor.error = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_label(&self) -> &'static str {
        if self.health.running {
            "Stop Server"
        } else {
            "Start Server"
        }
    }

    /// Whether Start/Stop, and Restart, can be chosen.
    pub fn can(&self) -> (bool, bool) {
        let free = !self.busy && !self.health.outside;
        (free, free && self.health.running)
    }

    /// The lines of health, top of the menu.
    pub fn lines(&self) -> [String; 4] {
        let health = &self.health;
        let state = if self.busy {
            "Working…"
        } else if health.running {
            "Running"
        } else if health.outside {
            "Running, started outside the app"
        } else {
            "Stopped"
        };
        let model = match &health.model {
            Some(spec) if health.running => {
                let (id, backend) = crate::engine::split_spec(spec);
                backend.map_or_else(
                    || format!("Model: {id}"),
                    |b| format!("Model: {id} · {}", b.label()),
                )
            }
            _ => "No model loaded".to_string(),
        };
        let now = &health.system;
        let server = match (now.server_bytes, &now.uptime) {
            (Some(bytes), Some(up)) => format!("Server {} · up {up}", gigabytes(bytes)),
            _ => format!("Address {}", health.address),
        };
        let percent = |v: Option<u64>| v.map_or("–".to_string(), |v| format!("{v}%"));
        let memory = now
            .ram_used
            .zip(now.ram_total)
            .map_or("–".to_string(), |(used, total)| {
                format!("{} / {}", gigabytes(used), gigabytes(total))
            });
        let first = self.error.as_ref().map_or_else(
            || format!("LMKit Server: {state} · {}", health.address),
            |e| format!("Error: {e}"),
        );
        [
            first,
            model,
            server,
            format!(
                "CPU {} · GPU {} · RAM {memory}",
                percent(now.cpu_percent),
                percent(now.gpu_percent)
            ),
        ]
    }
}

/// The bolt of the menu bar item as black with transparency, which macOS
/// tints to match the bar. Faint while the server is down.
pub fn icon(size: u32, running: bool) -> Vec<u8> {
    // The outline of the bolt on a 24 by 24 grid.
    const BOLT: [(f32, f32); 6] = [
        (14., 1.),
        (4., 14.),
        (11., 14.),
        (10., 23.),
        (20., 10.),
        (13., 10.),
    ];
    let inside = |x: f32, y: f32| {
        let mut within = false;
        for i in 0..BOLT.len() {
            let (ax, ay) = BOLT[i];
            let (bx, by) = BOLT[(i + 1) % BOLT.len()];
            if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
                within = !within;
            }
        }
        within
    };
    let alpha = if running { 255 } else { 100 };
    let step = 24. / size as f32;
    (0..size * size)
        .flat_map(|i| {
            let (x, y) = (i % size, i / size);
            let on = inside((x as f32 + 0.5) * step, (y as f32 + 0.5) * step);
            [0, 0, 0, if on { alpha } else { 0 }]
        })
        .collect()
}

/// Do what a menu entry asks.
pub fn perform(
    action: Action,
    monitor: &gpui::Entity<Monitor>,
    env: &crate::ui::Env,
    cx: &mut App,
) {
    match action {
        Action::Toggle => monitor.update(cx, |m, cx| m.toggle(cx)),
        Action::Restart => monitor.update(cx, |m, cx| m.restart(cx)),
        Action::Open => crate::ui::show_window(env, cx),
        Action::Quit => cx.quit(),
        Action::Shutdown => monitor.update(cx, |m, cx| m.shutdown(cx)),
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::ui::testing::*;

    #[gpui::test]
    fn only_the_last_readings_are_kept(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let cmds = sandbox.env.server_cmds().unwrap();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(cmds)));
        monitor.update(cx, |m, _| {
            for i in 0..45 {
                m.keep(Health {
                    system: Readings {
                        cpu_percent: Some(i),
                        ..Readings::default()
                    },
                    ..Health::default()
                });
            }
            assert_eq!(m.history.len(), HISTORY);
            assert_eq!(m.history[0], [Some(5), None]);
        });
    }

    #[gpui::test]
    fn one_entry_stops_the_server_and_quits(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let env = sandbox.env.clone();
        let cmds = env.server_cmds().unwrap();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(cmds)));
        monitor.update(cx, |m, cx| m.toggle(cx));
        cx.run_until_parked();
        let pid = lmkit_core::supervisor::pid_file(&sandbox.state());
        assert!(pid.exists());
        cx.update(|cx| perform(Action::Shutdown, &monitor, &env, cx));
        monitor.update(cx, |m, cx| {
            // Asked twice, it stops once.
            m.shutdown(cx);
            assert!(m.busy);
        });
        cx.run_until_parked();
        assert!(!pid.exists());

        // A server that cannot be stopped is said so, and the app stays.
        std::fs::write(&pid, "0").unwrap();
        monitor.update(cx, |m, cx| m.shutdown(cx));
        cx.run_until_parked();
        assert!(monitor.read_with(cx, |m, _| m.error.as_ref().unwrap().contains("pid")));
    }

    #[test]
    fn speeds_are_the_last_reply_and_the_mean() {
        assert_eq!(speed(&[]), Speed::default());
        let reply = |total_ms| Record {
            prompt_tokens: 100,
            completion_tokens: 11,
            first_token_ms: 500,
            total_ms,
            ..Record::default()
        };
        let said = speed(&[reply(1500), reply(2500)]);
        assert_eq!(said.tokens, 22);
        assert_eq!(said.prefill, [Some(200.), Some(200.)]);
        assert!(said.decode[0].unwrap() < said.decode[1].unwrap());
    }

    #[test]
    fn every_entry_is_found_by_its_id() {
        for action in Action::ALL {
            assert_eq!(Action::from_id(action.id()), Some(action));
        }
        assert_eq!(Action::from_id("other"), None);
    }

    #[test]
    fn the_icon_is_a_bolt_that_fades_when_stopped() {
        let on = icon(24, true);
        assert_eq!(on.len(), 24 * 24 * 4);
        let alpha = |pixels: &[u8], x: usize, y: usize| pixels[(y * 24 + x) * 4 + 3];
        assert_eq!(alpha(&on, 12, 11), 255);
        assert_eq!((alpha(&on, 0, 0), alpha(&on, 22, 22)), (0, 0));
        assert_eq!(alpha(&icon(24, false), 12, 11), 100);
        let lit = on.chunks(4).filter(|p| p[3] > 0).count();
        assert_eq!(lit, 105);
        // The two pixels whose centres sit on an edge.
        assert_eq!((alpha(&on, 13, 5), alpha(&on, 10, 18)), (0, 255));
        let small: Vec<String> = icon(12, true)
            .chunks(4 * 12)
            .map(|row| {
                row.chunks(4)
                    .map(|p| if p[3] > 0 { '#' } else { '.' })
                    .collect()
            })
            .collect();
        assert_eq!(
            small,
            [
                "............",
                "......#.....",
                ".....##.....",
                ".....##.....",
                "....###.....",
                "...#######..",
                "..#######...",
                ".....###....",
                ".....##.....",
                ".....##.....",
                ".....#......",
                "............",
            ]
        );
    }

    #[gpui::test]
    fn the_item_says_how_the_server_is_and_starts_and_stops_it(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let cmds = sandbox.env.server_cmds().unwrap();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(cmds)));
        let lines = |cx: &mut gpui::TestAppContext| monitor.read_with(cx, |m, _| m.lines());
        assert!(lines(cx)[0].contains("Stopped"));
        assert_eq!(lines(cx)[1], "No model loaded");
        assert!(lines(cx)[3].starts_with("CPU – · GPU – · RAM –"));

        monitor.update(cx, |m, cx| m.watch(cx));
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        // The sandbox's stand-in holds the port, as a server started by hand would.
        assert!(lines(cx)[0].contains("outside"));
        assert_eq!(monitor.read_with(cx, |m, _| m.can()), (false, false));

        monitor.update(cx, |m, cx| {
            m.toggle(cx);
            // Asked again while it works, nothing more happens.
            m.restart(cx);
            assert!(m.lines()[0].contains("Working"));
            assert_eq!(m.can(), (false, false));
        });
        cx.run_until_parked();
        monitor.read_with(cx, |m, _| {
            assert!(m.health.running, "{:?}", m.error);
            assert_eq!(m.toggle_label(), "Stop Server");
            assert_eq!(m.can(), (true, true));
        });
        monitor.update(cx, |m, cx| {
            m.restart(cx);
            assert!(m.busy);
            m.health.running = true;
            assert_eq!(m.can(), (false, false));
        });
        cx.run_until_parked();
        assert!(monitor.read_with(cx, |m, _| m.health.running));

        std::fs::write(sandbox.state().join("active-model"), "gemma,npu").unwrap();
        monitor.update(cx, |m, cx| m.refresh(cx));
        cx.run_until_parked();
        assert!(
            ["Server ", "Address "]
                .iter()
                .any(|p| lines(cx)[2].starts_with(p))
        );
        monitor.update(cx, |m, _| {
            for (spec, said) in [
                ("gemma,npu", "Model: gemma · NPU"),
                ("gemma", "Model: gemma"),
            ] {
                m.health.model = Some(spec.into());
                assert_eq!(m.lines()[1], said);
            }
            m.health.system = Readings {
                server_bytes: Some(1 << 30),
                uptime: Some("01:02".into()),
                ram_used: Some(1 << 30),
                ram_total: Some(2 << 30),
                cpu_percent: Some(5),
                ..Readings::default()
            };
            assert!(m.lines()[2].ends_with("up 01:02"));
            assert!(m.lines()[3].starts_with("CPU 5% · GPU – · RAM 1"));
        });

        monitor.update(cx, |m, cx| m.toggle(cx));
        cx.run_until_parked();
        assert!(!monitor.read_with(cx, |m, _| m.health.running));
        assert_eq!(
            monitor.read_with(cx, |m, _| m.toggle_label()),
            "Start Server"
        );

        monitor.update(cx, |m, _| {
            m.health = Health {
                model: Some("gemma".into()),
                ..Health::default()
            };
            assert_eq!(m.can(), (true, false));
            assert_eq!(m.lines()[1], "No model loaded");
        });

        std::fs::write(sandbox.state().join("config.toml"), "port = [").unwrap();
        // A start that cannot read its config says so, and a pid file that
        // names no server stops nothing and says so too.
        monitor.update(cx, |m, cx| m.run(false, true, cx));
        cx.run_until_parked();
        assert!(monitor.read_with(cx, |m, _| m.error.is_some() && !m.busy));
        std::fs::write(sandbox.state().join("server.pid"), "0\n").unwrap();
        monitor.update(cx, |m, cx| m.run(true, false, cx));
        cx.run_until_parked();
        assert!(monitor.read_with(cx, |m, _| m.error.is_some() && !m.busy));
        monitor.update(cx, |m, cx| m.refresh(cx));
        cx.run_until_parked();
        assert!(lines(cx)[0].starts_with("Error: "));
    }

    #[gpui::test]
    fn its_entries_open_the_window_again_and_quit(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let env = sandbox.env.clone();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(env.server_cmds().unwrap())));
        cx.update(|cx| perform(Action::Open, &monitor, &env, cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        // With a window up, it is brought forward instead.
        cx.update(|cx| perform(Action::Open, &monitor, &env, cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| perform(Action::Restart, &monitor, &env, cx));
        cx.run_until_parked();
        cx.update(|cx| perform(Action::Toggle, &monitor, &env, cx));
        cx.run_until_parked();
        // Closed, then brought back: by the menu or by the Dock.
        let window = cx.windows()[0];
        window
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        cx.update(|cx| perform(Action::Open, &monitor, &env, cx));
        cx.run_until_parked();
        assert_eq!(cx.windows().len(), 1);
        cx.update(|cx| perform(Action::Quit, &monitor, &env, cx));
    }
}
