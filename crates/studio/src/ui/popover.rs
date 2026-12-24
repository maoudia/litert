//! What the menu bar bolt opens: the server and its model, what that costs,
//! and the ways out.

use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, Hsla, PathBuilder, Pixels, Point,
    SharedString, Window, WindowBounds, WindowHandle, WindowKind, WindowOptions, canvas, div,
    point, prelude::*, px, relative, size,
};

use crate::ui::menubar::{self, Action, Monitor};
use crate::ui::models::ModelsView;
use crate::ui::system::{gigabytes, npu_state};
use crate::ui::theme::Theme;
use crate::ui::widgets;
use crate::ui::{Env, Tab};

const WIDTH: f32 = 320.;
const HEIGHT: f32 = 512.;

/// Where the panel goes: centred under the icon, on the screen. The icon's
/// frame is in physical pixels from the top left.
pub fn anchor(x: f64, y: f64, width: f64, height: f64, screen: f32) -> Point<Pixels> {
    // A menu bar is at most 37 points high, so a taller icon is at 2x.
    // shortcut: assumes the icon is on the main display.
    let scale = if height > 40. { 2. } else { 1. };
    let centre = ((x + width / 2.) / scale) as f32;
    let left = (centre - WIDTH / 2.).min(screen - WIDTH - 8.).max(8.);
    point(px(left), px(((y + height) / scale) as f32 + 4.))
}

pub struct Panel {
    monitor: Entity<Monitor>,
    env: Env,
    models: Entity<ModelsView>,
    picking: bool,
    _live: gpui::Task<()>,
}

fn group(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap_2()
        .p_2p5()
        .rounded_xl()
        .bg(theme.track)
}

/// Something to press, drawn on a card.
fn chip(id: impl Into<SharedString>, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    div()
        .id(id)
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_center()
        .gap_1p5()
        .px_2()
        .py_1p5()
        .rounded_lg()
        .bg(theme.card)
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .cursor_pointer()
        .hover(|s| s.bg(theme.hover))
}

fn pace(now: [Option<f64>; 2]) -> String {
    let [last, mean] = now.map(|v| v.map_or("—".to_string(), |v| format!("{v:.0}")));
    format!("{last} now · {mean} avg tok/s")
}

fn line(name: &'static str, value: String) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .text_xs()
        .child(div().child(name))
        .child(div().font_family("Menlo").child(value))
}

/// Where `values` (0 to 100) fall in a box, oldest at the left; the newest
/// always sits at the right edge.
/// A button that cannot be used is faded.
fn dimmed(enabled: bool) -> f32 {
    if enabled { 1. } else { 0.45 }
}

/// A total of memory that is known and not nothing.
fn known_total(total: Option<u64>) -> Option<u64> {
    total.filter(|t| *t > 0)
}

/// How high `v` percent of `height` is.
fn level(height: f32, v: u64) -> f32 {
    height * v.min(100) as f32 / 100.
}

/// The shares of the total that the GPU and the rest of the memory take.
fn split(total: Option<u64>, used: u64, gpu: u64) -> (f32, f32) {
    let share = |bytes: u64| total.map_or(0., |t| (bytes as f32 / t as f32).min(1.));
    (share(gpu), share(used - gpu))
}

/// What the picker shows: the model loading, the one running, or none.
fn picked_label(loading: Option<String>, model: Option<&str>, running: bool) -> String {
    match (loading, model) {
        (Some(name), _) => format!("Loading {name}…"),
        (None, Some(spec)) if running => spec.replace(',', " · "),
        _ => "Choose a model".to_string(),
    }
}

fn plot(values: &[u64], bounds: Bounds<Pixels>) -> Vec<Point<Pixels>> {
    let step = f32::from(bounds.size.width) / (menubar::HISTORY - 1) as f32;
    let height = f32::from(bounds.size.height) - 2.;
    let first = menubar::HISTORY.saturating_sub(values.len());
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            point(
                bounds.left() + px((first + i) as f32 * step),
                bounds.bottom() - px(1. + level(height, *v)),
            )
        })
        .collect()
}

/// Lines over faint areas, one for each series.
fn graph(series: Vec<(Vec<u64>, Hsla)>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            for (values, color) in series {
                let points = plot(&values, bounds);
                let [Some(first), Some(last)] = [points.first(), points.last()] else {
                    continue;
                };
                let mut area = PathBuilder::fill();
                area.move_to(point(first.x, bounds.bottom()));
                for p in &points {
                    area.line_to(*p);
                }
                area.line_to(point(last.x, bounds.bottom()));
                area.close();
                let faint = color.opacity(0.12);
                let _ = area.build().map(|path| window.paint_path(path, faint));
                let mut stroke = PathBuilder::stroke(px(1.5));
                stroke.move_to(*first);
                for p in &points {
                    stroke.line_to(*p);
                }
                let _ = stroke.build().map(|path| window.paint_path(path, color));
            }
        },
    )
    .w_full()
    .h(px(40.))
    .flex_none()
}

impl Panel {
    pub fn new(monitor: Entity<Monitor>, env: Env, cx: &mut Context<Self>) -> Self {
        cx.observe(&monitor, |_, _, cx| cx.notify()).detach();
        let kept = monitor.read(cx).models.clone();
        let models = kept.unwrap_or_else(|| {
            let cmds = env.model_cmds();
            let models = cx.new(|cx| ModelsView::from_cmds(cmds, cx));
            monitor.update(cx, |m, _| m.models = Some(models.clone()));
            models
        });
        cx.observe(&models, |_, _, cx| cx.notify()).detach();
        models.update(cx, |m, cx| m.refresh(cx));
        // The graph moves faster while it is looked at.
        let watched = monitor.clone();
        let live = cx.spawn(async move |this, cx| {
            let mut open = true;
            while open {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(1))
                    .await;
                open = this
                    .update(cx, |_, cx| watched.update(cx, |m, cx| m.refresh(cx)))
                    .is_ok();
            }
        });
        Self {
            monitor,
            env,
            models,
            picking: false,
            _live: live,
        }
    }

    fn act(&self, action: Action, cx: &mut Context<Self>) {
        let (monitor, env) = (self.monitor.clone(), self.env.clone());
        cx.defer(move |cx| menubar::perform(action, &monitor, &env, cx));
    }

    /// Put the panel away and open the studio on `tab`.
    fn go(&self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        window.remove_window();
        let env = self.env.clone();
        cx.defer(move |cx| crate::ui::show_at(&env, tab, cx));
    }

    fn pick(&mut self, id: String, cx: &mut Context<Self>) {
        self.picking = false;
        self.models.update(cx, |m, cx| m.load_model(id, cx));
        cx.notify();
    }

    /// The model picker, and Start, Stop, Restart and the address.
    fn server(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let monitor = self.monitor.read(cx);
        let health = &monitor.health;
        let library = self.models.read(cx);
        let loading = library
            .loading
            .as_deref()
            .map(|id| crate::ui::model_name(id, cx));
        let picked = picked_label(loading, health.model.as_deref(), health.running);
        let choices: Vec<(String, String, String)> = library
            .rows
            .iter()
            .filter(|_| self.picking)
            .map(|row| {
                (
                    row.id.clone(),
                    crate::ui::model_name(&row.id, cx),
                    crate::engine::details(&row.size, row.runs, library.info.get(&row.id)),
                )
            })
            .collect();
        let (can_toggle, can_restart) = monitor.can();
        let running = health.running;
        let address = format!("http://{}/v1", health.address);
        let list: Vec<_> = choices
            .into_iter()
            .map(|(id, name, details)| {
                chip(format!("pick-{id}"), theme)
                    .flex_col()
                    .items_start()
                    .gap_0()
                    .child(div().w_full().truncate().child(name))
                    .child(
                        div()
                            .w_full()
                            .truncate()
                            .text_color(theme.muted)
                            .child(details),
                    )
                    .on_click(cx.listener(move |this, _: &gpui::ClickEvent, _w, cx| {
                        this.pick(id.clone(), cx)
                    }))
            })
            .collect();
        let square = |id: &'static str, icon: &'static str| {
            chip(id, theme)
                .flex_none()
                .w(px(34.))
                .child(widgets::icon(icon, 14., theme.fg))
        };
        // Stopping cuts off whoever is using the server, so it is red.
        let (icon, label, ink, fill) = if running {
            ("stop", "Stop Server", theme.danger, theme.danger_bg)
        } else {
            ("play", "Start Server", theme.fg, theme.card)
        };
        group(theme)
            .child(
                chip("panel-model", theme)
                    .justify_between()
                    .child(div().min_w_0().truncate().child(picked))
                    .child("⌄")
                    .on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                        this.picking = !this.picking;
                        cx.notify();
                    })),
            )
            .children(list)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        chip(Action::Toggle.id(), theme)
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink)
                            .bg(fill)
                            .child(widgets::icon(icon, 13., ink))
                            .child(label)
                            .children(widgets::mark(!can_toggle, "off:toggle".into()))
                            .opacity(dimmed(can_toggle))
                            // The monitor ignores what it cannot do.
                            .when(can_toggle, |this| {
                                this.on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.act(Action::Toggle, cx)
                                }))
                            }),
                    )
                    .child(
                        square(Action::Restart.id(), "refresh")
                            .opacity(dimmed(can_restart))
                            .when(can_restart, |this| {
                                this.on_click(cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                                    this.act(Action::Restart, cx)
                                }))
                            }),
                    )
                    .child(square("panel-copy", "copy").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(address.clone()));
                    })),
            )
    }

    /// What is in memory and how fast it answers.
    fn memory(&self, theme: &Theme, cx: &App) -> gpui::Div {
        let health = &self.monitor.read(cx).health;
        let now = &health.system;
        let total = known_total(now.ram_total);
        let used = now.ram_used.unwrap_or(0);
        let gpu = now.gpu_bytes.unwrap_or(0).min(used);
        let (gpu_share, rest_share) = split(total, used, gpu);
        let amount = |bytes: Option<u64>| bytes.map_or("–".to_string(), gigabytes);
        let dot = |color: Hsla, text: String| {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().size(px(6.)).rounded_full().bg(color))
                .child(text)
        };
        let loaded = health.model.as_ref().filter(|_| health.running);
        group(theme)
            .child(div().text_xs().truncate().child(loaded.map_or_else(
                || "None loaded — models load on demand".to_string(),
                |spec| spec.replace(',', " · "),
            )))
            .child(
                div()
                    .flex()
                    .h(px(6.))
                    .rounded_full()
                    .overflow_hidden()
                    .bg(theme.ok.opacity(0.35))
                    .child(div().h_full().w(relative(gpu_share)).bg(theme.accent))
                    .child(
                        div()
                            .h_full()
                            .w(relative(rest_share))
                            .bg(theme.muted.opacity(0.6)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .text_xs()
                    .child(dot(theme.accent, format!("GPU {}", gigabytes(gpu))))
                    .child(dot(
                        theme.ok,
                        format!("{} free", amount(total.map(|t| t.saturating_sub(used)))),
                    ))
                    .child(
                        div()
                            .text_color(theme.muted)
                            .child(format!("{} total", amount(total))),
                    ),
            )
            .child(line("Tokens generated", health.speed.tokens.to_string()))
            .child(line("Decode", pace(health.speed.decode)))
            .child(line("Prefill", pace(health.speed.prefill)))
    }

    /// The processor and the GPU over the last readings.
    fn load(&self, theme: &Theme, cx: &App) -> gpui::Div {
        let monitor = self.monitor.read(cx);
        let now = &monitor.health.system;
        let past = |i: usize| -> Vec<u64> { monitor.history.iter().filter_map(|h| h[i]).collect() };
        let percent = |v: Option<u64>| v.map_or("–".to_string(), |v| format!("{v}%"));
        group(theme)
            .child(line(
                "CPU (blue) · GPU (green)",
                format!(
                    "{} · {}",
                    percent(now.cpu_percent),
                    percent(now.gpu_percent)
                ),
            ))
            .child(graph(vec![(past(0), theme.accent), (past(1), theme.ok)]))
            .children(
                now.npu_busy
                    .map(|busy| line("NPU (Neural Engine)", npu_state(busy).into())),
            )
    }
}

impl gpui::Render for Panel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        let server = self.server(&theme, cx);
        let monitor = self.monitor.read(cx);
        let (state, color) = if monitor.busy {
            ("Working…", theme.warn)
        } else if monitor.health.running {
            ("Running", theme.ok)
        } else if monitor.health.outside {
            ("Started outside the app", theme.warn)
        } else {
            ("Stopped", theme.muted)
        };
        let error = monitor
            .error
            .clone()
            .or_else(|| self.models.read(cx).error.clone());
        let tile = |id: &'static str, icon: &'static str, label: &'static str, fg: Hsla| {
            chip(id, &theme)
                .flex_1()
                .flex_col()
                .gap_1()
                .py_2()
                .child(widgets::icon(icon, 16., fg))
                .child(label)
        };
        let tiles = div()
            .flex()
            .flex_none()
            .gap_1p5()
            .child(
                tile(Action::Open.id(), "chat", "Chat", theme.accent).on_click(
                    cx.listener(|this, _: &gpui::ClickEvent, w, cx| this.go(Tab::Chat, w, cx)),
                ),
            )
            .child(
                tile("panel-models", "cube", "Models", theme.accent).on_click(
                    cx.listener(|this, _: &gpui::ClickEvent, w, cx| this.go(Tab::Models, w, cx)),
                ),
            )
            .child(tile(Action::Quit.id(), "close", "Quit", theme.fg).on_click(
                cx.listener(|this, _: &gpui::ClickEvent, _w, cx| this.act(Action::Quit, cx)),
            ))
            .child(
                tile(Action::Shutdown.id(), "stop", "Stop & quit", theme.danger).on_click(
                    cx.listener(|this, _: &gpui::ClickEvent, _w, cx| {
                        this.act(Action::Shutdown, cx)
                    }),
                ),
            );
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .size_full()
            .bg(theme.card)
            .border_1()
            .border_color(theme.field_border)
            .text_color(theme.fg)
            .text_sm()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(div().font_weight(FontWeight::BOLD).child("LMKit"))
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .rounded_full()
                            .bg(theme.track)
                            .text_xs()
                            .child(div().size(px(7.)).rounded_full().bg(color))
                            .child(state),
                    )
                    .child(
                        chip("panel-settings", &theme)
                            .child(widgets::icon("sliders", 13., theme.muted))
                            .on_click(cx.listener(|this, _: &gpui::ClickEvent, w, cx| {
                                this.go(Tab::Settings, w, cx)
                            })),
                    ),
            )
            .child(
                div()
                    .id("panel-body")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap_2()
                    .overflow_y_scroll()
                    .children(error.map(|e| widgets::error_banner(&e, &theme)))
                    .child(server)
                    .child(self.memory(&theme, cx))
                    .child(self.load(&theme, cx)),
            )
            .child(tiles)
    }
}

/// Open the panel at `at`, or close the one that is up. It goes away when
/// something else is clicked.
pub fn toggle(monitor: &Entity<Monitor>, env: &Env, at: Point<Pixels>, cx: &mut App) {
    let open: Vec<WindowHandle<Panel>> = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Panel>())
        .collect();
    if !open.is_empty() {
        for window in open {
            let _ = window.update(cx, |_, window, _| window.remove_window());
        }
        return;
    }
    monitor.update(cx, |m, cx| m.refresh(cx));
    let options = panel_window(at);
    let (monitor, env) = (monitor.clone(), env.clone());
    let opened = cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            cx.observe_window_activation(window, |_, window, _| {
                if !window.is_window_active() {
                    window.remove_window();
                }
            })
            .detach();
            Panel::new(monitor, env, cx)
        })
    });
    cx.spawn(async move |cx| {
        let opened: Result<WindowHandle<Panel>, _> = opened.await;
        cx.update(|cx| {
            cx.activate(true);
            // A system that refuses the panel still has the right-click menu.
            let _ = opened.and_then(|w| w.update(cx, |_, window, _| window.activate_window()));
        });
    })
    .detach();
}

/// The panel: a free popup where the menu bar is, with no title bar and not movable.
fn panel_window(at: Point<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            at,
            size(px(WIDTH), px(HEIGHT)),
        ))),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        ..Default::default()
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;
    use crate::ui::testing::*;

    #[test]
    fn the_numbers_and_words_of_the_panel() {
        assert_eq!((dimmed(true), dimmed(false)), (1., 0.45));
        assert_eq!(
            (known_total(Some(0)), known_total(Some(5))),
            (None, Some(5))
        );
        // The newest value is at the right edge, and 50 percent is half the height.
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(30.)));
        let last = plot(&[50], bounds)[0];
        assert!((f32::from(last.x) - 100.).abs() < 0.01, "{last:?}");
        assert_eq!(last.y, px(15.));
        assert_eq!(level(100., 50), 50.);
        assert_eq!(level(100., 250), 100.);
        assert_eq!(split(Some(100), 60, 20), (0.2, 0.4));
        assert_eq!(split(None, 60, 20), (0., 0.));
        assert_eq!(
            picked_label(Some("Gemma".into()), Some("x"), true),
            "Loading Gemma…"
        );
        assert_eq!(picked_label(None, Some("gemma,npu"), true), "gemma · npu");
        assert_eq!(
            picked_label(None, Some("gemma,npu"), false),
            "Choose a model"
        );
        assert_eq!(picked_label(None, None, true), "Choose a model");
    }

    #[test]
    fn the_panel_sits_under_the_icon_and_a_taller_icon_is_at_two_times() {
        // A 40-point icon is still a menu bar's: at one time.
        assert_eq!(
            anchor(500., 10., 20., 40., 2000.),
            gpui::point(gpui::px(350.), gpui::px(54.))
        );
        assert_eq!(
            anchor(500., 10., 20., 41., 2000.),
            gpui::point(gpui::px(95.), gpui::px(29.5))
        );
    }

    #[test]
    fn the_panel_is_a_free_popup_at_the_menu_bar() {
        let at = gpui::point(gpui::px(3.), gpui::px(4.));
        let options = panel_window(at);
        assert!(matches!(
            options.window_bounds,
            Some(WindowBounds::Windowed(b)) if b.origin == at && b.size == gpui::size(gpui::px(WIDTH), gpui::px(HEIGHT))
        ));
        assert!(options.titlebar.is_none());
        assert!(matches!(options.kind, WindowKind::PopUp));
        assert!(!options.is_movable);
    }

    #[test]
    fn the_panel_hangs_under_the_icon_and_stays_on_screen() {
        // Retina: physical pixels halved.
        assert_eq!(anchor(2000., 0., 48., 48., 1512.), point(px(852.), px(28.)));
        assert_eq!(anchor(2990., 0., 48., 48., 1512.).x, px(1184.));
        assert_eq!(anchor(0., 0., 24., 24., 1512.), point(px(8.), px(28.)));
    }

    #[test]
    fn a_graph_ends_at_the_right_edge() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(39.), px(12.)));
        assert_eq!(
            plot(&[0, 100, 200], bounds),
            [
                point(px(37.), px(11.)),
                point(px(38.), px(1.)),
                point(px(39.), px(1.))
            ]
        );
        assert_eq!(pace([Some(12.4), None]), "12 now · — avg tok/s");
    }

    fn panel(cx: &mut gpui::TestAppContext) -> Option<WindowHandle<Panel>> {
        cx.windows().into_iter().find_map(|w| w.downcast::<Panel>())
    }

    #[gpui::test]
    fn the_bolt_opens_and_closes_the_panel(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let env = sandbox.env.clone();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(env.server_cmds().unwrap())));
        let at = point(px(10.), px(30.));
        cx.update(|cx| toggle(&monitor, &env, at, cx));
        cx.run_until_parked();
        assert!(panel(cx).is_some());
        cx.update(|cx| toggle(&monitor, &env, at, cx));
        cx.run_until_parked();
        assert!(cx.windows().is_empty());

        // Clicking elsewhere puts it away.
        cx.update(|cx| toggle(&monitor, &env, at, cx));
        cx.run_until_parked();
        let window = cx.windows()[0];
        gpui::VisualTestContext::from_window(window, cx).deactivate_window();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
    }

    #[gpui::test]
    fn the_panel_runs_the_server_and_loads_a_model(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        sandbox.models(&["alpha"]);
        let env = sandbox.env.clone();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(env.server_cmds().unwrap())));
        let (watched, shown_env) = (monitor.clone(), env.clone());
        let (view, cx) = cx.add_window_view(|_, cx| Panel::new(watched, shown_env, cx));
        roomy(cx);
        monitor.update(cx, |m, cx| {
            // The sandbox's stand-in holds the port until the app's server runs.
            m.health.outside = true;
            m.error = Some("it broke".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(shown(cx, "off:toggle"));
        click(cx, "toggle");
        click(cx, "restart");
        assert!(!monitor.read_with(cx, |m, _| m.busy), "both are off");
        monitor.update(cx, |m, cx| {
            m.health.outside = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(!shown(cx, "off:toggle"), "free again");
        click(cx, "toggle");
        settle(cx, |cx| {
            monitor.read_with(cx, |m, _| m.health.running && !m.busy)
        });
        click(cx, "restart");
        settle(cx, |cx| monitor.read_with(cx, |m, _| !m.busy));
        // Left open, it keeps looking.
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        click(cx, "panel-copy");
        let copied = cx.read_from_clipboard().and_then(|c| c.text()).unwrap();
        assert!(copied.ends_with("/v1"), "{copied}");

        click(cx, "panel-model");
        click(cx, "pick-alpha");
        settle(cx, |cx| {
            view.read_with(cx, |v, cx| v.models.read(cx).loading.is_none())
        });
        monitor.update(cx, |m, cx| m.refresh(cx));
        cx.run_until_parked();
        assert!(monitor.read_with(cx, |m, _| m.health.model.is_some()));
        monitor.update(cx, |m, cx| {
            m.health.system.ram_used = Some(1 << 30);
            m.health.system.ram_total = Some(2 << 30);
            // CI's virtual Mac has no Neural Engine to read.
            m.health.system.npu_busy = Some(true);
            m.history.push_back([Some(95), None]);
            m.history.push_back([Some(20), Some(40)]);
            cx.notify();
        });
        cx.run_until_parked();
        click(cx, "toggle");
        settle(cx, |cx| {
            monitor.read_with(cx, |m, _| !m.health.running && !m.busy)
        });
        // Opened again, it shares the list it already has.
        let (watched, again) = (monitor.clone(), env.clone());
        cx.update(|_, cx| cx.new(|cx| Panel::new(watched, again, cx)));
    }

    #[gpui::test]
    fn its_tiles_open_the_studio_there_or_leave(cx: &mut gpui::TestAppContext) {
        let sandbox = Sandbox::new();
        let env = sandbox.env.clone();
        let monitor = cx.update(|cx| cx.new(|_| Monitor::new(env.server_cmds().unwrap())));
        let at = point(px(10.), px(30.));
        let press = |id: &str, cx: &mut gpui::TestAppContext| {
            cx.update(|cx| toggle(&monitor, &env, at, cx));
            cx.run_until_parked();
            let window = panel(cx).unwrap();
            let mut visual = gpui::VisualTestContext::from_window(window.into(), cx);
            roomy(&mut visual);
            click(&mut visual, id);
            cx.run_until_parked();
        };
        for (id, tab) in [
            ("open", Tab::Chat),
            ("panel-models", Tab::Models),
            ("panel-settings", Tab::Settings),
        ] {
            press(id, cx);
            assert!(panel(cx).is_none(), "{id}: the panel is put away");
            let shell = cx.windows()[0].downcast::<crate::ui::Shell>().unwrap();
            shell
                .update(cx, |shell, _, _| assert_eq!(shell.tab(), tab, "{id}"))
                .unwrap();
        }
        // Neither asks the panel to close: the whole app goes.
        for id in ["quit", "shutdown"] {
            press(id, cx);
            let window = panel(cx).unwrap();
            window
                .update(cx, |_, window, _| window.remove_window())
                .unwrap();
            cx.run_until_parked();
        }
    }
}
