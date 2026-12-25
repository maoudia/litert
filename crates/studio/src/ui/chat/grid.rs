//! A terminal on screen: drawing it, and handing it keys, text and the mouse.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    FontWeight, HighlightStyle, Hsla, KeyDownEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollEvent, Size, StyledText, Task,
    UTF16Selection, UnderlineStyle, Window, canvas, div, point, prelude::*, px, rgb, size,
};

use crate::term::{self, Term};
use crate::ui::theme::Theme;

const FONT: &str = "Menlo";
const SIZE: f32 = 12.;
const LINE: f32 = 16.;
/// A terminal stays dark in both themes, so programs' colours read the same.
const BACKGROUND: u32 = 0x1e1e1e;
const TEXT: u32 = 0xd4d4d4;
const PICKED: u32 = 0x264f78;
const ANSI: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666,
    0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
];

/// The colour of `color`, or `default`.
fn paint(color: vt100::Color, default: u32) -> u32 {
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        vt100::Color::Idx(n @ 0..16) => ANSI[n as usize],
        // The 6×6×6 cube.
        vt100::Color::Idx(n @ 16..232) => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            let n = n - 16;
            u32::from_be_bytes([0, level(n / 36), level(n / 6 % 6), level(n % 6)])
        }
        vt100::Color::Idx(n) => {
            let v = 8 + 10 * (n - 232);
            u32::from_be_bytes([0, v, v, v])
        }
    }
}

/// How one cell looks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    ink: u32,
    fill: u32,
    bold: bool,
    underline: bool,
}

/// A row and a column of the screen.
type Spot = (u16, u16);

/// The columns of row `at` between two places, whichever comes first.
fn picked_columns((a, b): (Spot, Spot), at: u16) -> Range<u16> {
    let (first, last) = (a.min(b), a.max(b));
    let from = if at == first.0 { first.1 } else { 0 };
    let to = if at == last.0 { last.1 + 1 } else { u16::MAX };
    if (first.0..=last.0).contains(&at) {
        from..to
    } else {
        0..0
    }
}

/// One row as text and the stretches that share a look; `picked` are the
/// selected columns.
fn row(screen: &vt100::Screen, at: u16, picked: Range<u16>) -> (String, Vec<(Range<usize>, Look)>) {
    let cursor = (!screen.hide_cursor() && screen.scrollback() == 0)
        .then(|| screen.cursor_position())
        .filter(|(row, _)| *row == at)
        .map(|(_, col)| col);
    let mut text = String::new();
    let mut looks: Vec<(Range<usize>, Look)> = Vec::new();
    for col in 0..term::size(screen).1 {
        let Some(cell) = screen.cell(at, col).filter(|c| !c.is_wide_continuation()) else {
            continue;
        };
        let mut ink = paint(cell.fgcolor(), TEXT);
        let mut fill = paint(cell.bgcolor(), BACKGROUND);
        if cell.inverse() != (cursor == Some(col)) {
            std::mem::swap(&mut ink, &mut fill);
        }
        if picked.contains(&col) {
            fill = PICKED;
        }
        let look = Look {
            ink,
            fill,
            bold: cell.bold(),
            underline: cell.underline(),
        };
        let from = text.len();
        text.push_str(match cell.contents() {
            "" => " ",
            contents => contents,
        });
        match looks.last_mut() {
            Some((range, last)) if *last == look => range.end = text.len(),
            _ => looks.push((from..text.len(), look)),
        }
    }
    (text, looks)
}

fn colour(value: u32) -> Hsla {
    rgb(value).into()
}

fn style(look: Look) -> HighlightStyle {
    HighlightStyle {
        color: Some(colour(look.ink)),
        background_color: (look.fill != BACKGROUND).then(|| colour(look.fill)),
        font_weight: look.bold.then_some(FontWeight::BOLD),
        underline: look.underline.then(|| UnderlineStyle {
            thickness: px(1.),
            ..UnderlineStyle::default()
        }),
        ..HighlightStyle::default()
    }
}

/// How many rows and columns fit in `bounds` with cells this wide.
fn fit(bounds: Bounds<Pixels>, cell: Pixels) -> (u16, u16) {
    (
        cells(bounds.size.height, LINE),
        cells(bounds.size.width, f32::from(cell).max(1.)),
    )
}

/// How many cells of `each` wide fit in `space`.
fn cells(space: Pixels, each: f32) -> u16 {
    (f32::from(space) / each) as u16
}

/// The cell under `at`, when the screen starts at `corner` with cells `letter` wide.
fn spot_in(
    at: Point<Pixels>,
    corner: Point<Pixels>,
    letter: Pixels,
    (rows, cols): (u16, u16),
) -> Spot {
    let count = |space: Pixels, each: f32, most: u16| {
        ((f32::from(space) / each).max(0.) as u16).min(most - 1)
    };
    (
        count(at.y - corner.y, LINE, rows),
        count(at.x - corner.x, f32::from(letter), cols),
    )
}

/// The text from one cell to another, both ends included.
fn text_between(screen: &vt100::Screen, a: Spot, b: Spot) -> String {
    let (first, last) = (a.min(b), a.max(b));
    screen.contents_between(first.0, first.1, last.0, last.1 + 1)
}

/// Cmd, or Ctrl with Shift, is the app's; Ctrl alone is the shell's.
fn app_key(held: &Modifiers) -> bool {
    held.platform || held.control && held.shift
}

/// Alt with a key writes it after Escape, as most terminals do.
fn alt_key(held: &Modifiers, name: &str) -> Option<Vec<u8>> {
    (held.alt && !held.control).then(|| format!("\x1b{name}").into_bytes())
}

/// The width of a cell, or Menlo's 0.6 em should the font not answer.
fn cell_width<E>(advance: Result<Size<Pixels>, E>) -> Pixels {
    advance.map_or(px(SIZE * 0.6), |l| l.width)
}

/// The box of the cell at `(row, col)` on a screen that starts at `corner`.
fn cell_box(corner: Point<Pixels>, letter: Pixels, (row, col): Spot) -> Bounds<Pixels> {
    let at = point(letter * f32::from(col), px(LINE) * f32::from(row));
    Bounds::new(corner + at, size(letter, px(LINE)))
}

pub struct TermView {
    term: Arc<Term>,
    pub focus: FocusHandle,
    /// Take the keyboard when it is next drawn.
    pub wants_focus: bool,
    /// Where a selection began and where it is now.
    picked: Option<(Spot, Spot)>,
    /// What an input method has not finished yet.
    composing: String,
    /// A wheel turn smaller than a line waits here.
    turned: f32,
    /// The top left corner on the window, and the width of a letter.
    corner: Point<Pixels>,
    letter: Pixels,
    _follow: Task<()>,
}

impl TermView {
    pub fn new(term: Arc<Term>, cx: &mut Context<Self>) -> Self {
        Self {
            _follow: Self::follow(term.clone(), cx),
            term,
            focus: cx.focus_handle(),
            wants_focus: true,
            picked: None,
            composing: String::new(),
            turned: 0.,
            corner: Point::default(),
            letter: px(SIZE * 0.6),
        }
    }

    /// Redraw as the terminal writes, for as long as it is open.
    fn follow(term: Arc<Term>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut seen = 0;
            let mut open = true;
            // The view owns this task, so it cannot outlive the view.
            while open {
                cx.background_executor()
                    .timer(Duration::from_millis(30))
                    .await;
                // Read first: a last change must not be missed.
                open = !term.closed();
                let version = term.version();
                if std::mem::replace(&mut seen, version) != version {
                    let _ = this.update(cx, |view, cx| {
                        // The text under a selection has moved.
                        view.picked = None;
                        cx.notify();
                    });
                }
            }
        })
    }

    fn spot(&self, at: Point<Pixels>) -> Spot {
        spot_in(
            at,
            self.corner,
            self.letter,
            self.term.with_screen(term::size),
        )
    }

    /// The selected text.
    fn picked_text(&self) -> Option<String> {
        let (a, b) = self.picked.filter(|(a, b)| a != b)?;
        Some(self.term.with_screen(|screen| text_between(screen, a, b)))
    }

    fn key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let held = &key.modifiers;
        // Ctrl alone belongs to the shell.
        let app = app_key(held);
        if app && key.key == "v" {
            if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                self.term.paste(&text);
            }
        } else if app && key.key == "c" {
            if let Some(text) = self.picked_text() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        } else {
            let cursor = self.term.with_screen(vt100::Screen::application_cursor);
            // Letters go on to the input method, which gives them back whole.
            let Some(bytes) = keys(key, cursor) else {
                return;
            };
            self.term.send(&bytes);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.turned += f32::from(event.delta.pixel_delta(px(LINE)).y) / LINE;
        let lines = self.turned.trunc();
        self.turned -= lines;
        // A full-screen program scrolls itself, by its arrow keys.
        let (full, cursor) = self
            .term
            .with_screen(|s| (s.alternate_screen(), s.application_cursor()));
        if full {
            let key = arrow(if lines.is_sign_positive() { 'A' } else { 'B' }, cursor);
            self.term.send(&key.repeat(lines.abs() as usize));
        } else {
            self.term.scroll(lines as isize);
        }
        cx.notify();
    }
}

impl gpui::Render for TermView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::new(cx);
        if std::mem::take(&mut self.wants_focus) {
            window.focus(&self.focus, cx);
        }
        let typing = self.focus.is_focused(window);
        let rows: Vec<_> =
            self.term.with_screen(|screen| {
                (0..term::size(screen).0)
                    .map(|at| {
                        let picked = self.picked.map_or(0..0, |spots| picked_columns(spots, at));
                        let (text, looks) = row(screen, at, picked);
                        let styles = looks.into_iter().map(|(range, look)| (range, style(look)));
                        div().h(px(LINE)).flex_none().whitespace_nowrap().child(
                            StyledText::new(text).with_highlights(styles.collect::<Vec<_>>()),
                        )
                    })
                    .collect()
            });
        let (view, input, focus) = (cx.entity(), cx.entity(), self.focus.clone());
        let measure = canvas(
            move |bounds, window, cx| {
                let font = window.text_system().resolve_font(&gpui::font(FONT));
                let letter = window.text_system().advance(font, px(SIZE), 'm');
                view.update(cx, |view, _| {
                    view.corner = bounds.origin;
                    // Menlo's advance, should the font not answer.
                    view.letter = cell_width(letter);
                    let (rows, cols) = fit(bounds, view.letter);
                    view.term.resize(rows, cols);
                });
            },
            move |bounds, (), window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, input), cx);
            },
        )
        .absolute()
        .size_full();
        div()
            .id("term-screen")
            .debug_selector(|| "term-screen".to_string())
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .p_2()
            .rounded_lg()
            .bg(rgb(BACKGROUND))
            .border_2()
            // The frame says where the keys go.
            .border_color(if typing { theme.accent } else { theme.border })
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus, cx);
                    let spot = this.spot(event.position);
                    this.picked = Some((spot, spot));
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _w, cx| {
                let now = this.spot(event.position);
                if let Some((_, to)) = this.picked.as_mut().filter(|_| event.dragging()) {
                    *to = now;
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(Self::key))
            .on_scroll(cx.listener(Self::wheel))
            .child(
                div()
                    .relative()
                    .size_full()
                    .overflow_hidden()
                    .font_family(FONT)
                    .text_size(px(SIZE))
                    .line_height(px(LINE))
                    .text_color(colour(TEXT))
                    .child(measure)
                    .children(rows),
            )
    }
}

/// Typed text arrives here, dead keys and input methods included. The
/// terminal holds it, not this view, so there is none to read back.
impl EntityInputHandler for TermView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _actual: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.composing.clear();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        self.term.send(text.as_bytes());
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.composing = text.to_string();
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where an input method shows its choices: at the cursor.
        let (row, col) = self.term.with_screen(vt100::Screen::cursor_position);
        Some(cell_box(self.corner, self.letter, (row, col)))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

fn arrow(last: char, app_cursor: bool) -> Vec<u8> {
    let start = if app_cursor { "\x1bO" } else { "\x1b[" };
    format!("{start}{last}").into_bytes()
}

/// What a key sends; `None` for a letter, and for what the app keeps.
fn keys(key: &Keystroke, app_cursor: bool) -> Option<Vec<u8>> {
    // On a Mac, Option writes characters instead.
    keys_with(key, app_cursor, !cfg!(target_os = "macos"))
}

/// `keys`, saying whether Option sends its key after Escape.
fn keys_with(key: &Keystroke, app_cursor: bool, alt_sends: bool) -> Option<Vec<u8>> {
    let held = &key.modifiers;
    if held.platform {
        return None;
    }
    let fixed: &[u8] = match key.key.as_str() {
        // By words, as in the Mac's own terminal.
        "left" if held.alt => b"\x1bb",
        "right" if held.alt => b"\x1bf",
        "up" => return Some(arrow('A', app_cursor)),
        "down" => return Some(arrow('B', app_cursor)),
        "right" => return Some(arrow('C', app_cursor)),
        "left" => return Some(arrow('D', app_cursor)),
        "home" => return Some(arrow('H', app_cursor)),
        "end" => return Some(arrow('F', app_cursor)),
        "enter" => b"\r",
        "backspace" => b"\x7f",
        "tab" if held.shift => b"\x1b[Z",
        "tab" => b"\t",
        "escape" => b"\x1b",
        "delete" => b"\x1b[3~",
        "pageup" => b"\x1b[5~",
        "pagedown" => b"\x1b[6~",
        "f1" => b"\x1bOP",
        "f2" => b"\x1bOQ",
        "f3" => b"\x1bOR",
        "f4" => b"\x1bOS",
        "f5" => b"\x1b[15~",
        "f6" => b"\x1b[17~",
        "f7" => b"\x1b[18~",
        "f8" => b"\x1b[19~",
        "f9" => b"\x1b[20~",
        "f10" => b"\x1b[21~",
        "f11" => b"\x1b[23~",
        "f12" => b"\x1b[24~",
        _ => b"",
    };
    if !fixed.is_empty() {
        return Some(fixed.to_vec());
    }
    let name = if key.key == "space" { " " } else { &key.key };
    match name.as_bytes() {
        // Ctrl with a letter or `[ \ ] space` is a control code.
        [c @ (b'a'..=b'z' | b'[' | b'\\' | b']' | b' ')] if held.control => Some(vec![c & 0x1f]),
        // On a Mac, Option writes characters instead.
        _ if alt_sends => alt_key(held, name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, size};

    fn screen(bytes: &[u8]) -> vt100::Parser {
        let two = std::num::NonZeroU16::new(2).unwrap();
        let ten = std::num::NonZeroU16::new(10).unwrap();
        let mut parser = vt100::Parser::new(two, ten, 0);
        parser.process(bytes);
        parser
    }

    #[test]
    fn colours_come_from_the_palette_the_cube_and_the_greys() {
        use vt100::Color::{Default, Idx, Rgb};
        assert_eq!(paint(Default, 7), 7);
        assert_eq!(paint(Rgb(1, 2, 3), 0), 0x010203);
        assert_eq!(paint(Idx(1), 0), 0xcd3131);
        assert_eq!(paint(Idx(16), 9), 0);
        assert_eq!(paint(Idx(67), 0), 0x5f87af);
        assert_eq!(paint(Idx(231), 0), 0xffffff);
        assert_eq!(paint(Idx(232), 0), 0x080808);
        assert_eq!(paint(Idx(255), 0), 0xeeeeee);
    }

    #[test]
    fn a_row_groups_what_looks_alike_and_marks_the_cursor() {
        let parser = screen(b"a\x1b[31mbc\x1b[0;1;4;7md");
        let (text, looks) = row(parser.screen(), 0, 0..0);
        assert_eq!(text, "abcd      ");
        let spans: Vec<_> = looks.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(spans, [0..1, 1..3, 3..4, 4..5, 5..10]);
        assert_eq!(looks[1].1.ink, 0xcd3131);
        let inverse = looks[2].1;
        assert!(inverse.bold && inverse.underline);
        assert_eq!((inverse.ink, inverse.fill), (BACKGROUND, TEXT));
        // The cursor's cell is the other way round.
        assert_eq!(looks[3].1.fill, TEXT);
        assert!(style(inverse).underline.is_some() && style(looks[0].1).underline.is_none());
        assert!(style(looks[0].1).background_color.is_none());

        // A hidden cursor marks nothing; a wide letter takes one place.
        let parser = screen("\x1b[?25l漢".as_bytes());
        let (text, looks) = row(parser.screen(), 0, 0..0);
        assert_eq!(text, "漢        ");
        assert_eq!(looks.len(), 1);
        assert_eq!(row(parser.screen(), 5, 0..0).0, "");
    }

    #[test]
    fn the_box_decides_the_size() {
        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(700.), px(330.)));
        assert_eq!(fit(bounds, px(7.)), (20, 100));
        assert_eq!(fit(bounds, px(0.)), (20, 700));
    }

    #[test]
    fn colour_and_look_say_what_the_cell_shows() {
        assert_eq!(colour(0x112233), rgb(0x112233).into());
        let plain = style(Look {
            ink: 0x111111,
            fill: BACKGROUND,
            bold: false,
            underline: false,
        });
        assert_eq!(plain.color, Some(colour(0x111111)));
        assert_eq!(plain.background_color, None);
        assert_eq!(plain.font_weight, None);
        assert!(plain.underline.is_none());
        let loud = style(Look {
            ink: 1,
            fill: 2,
            bold: true,
            underline: true,
        });
        assert_eq!(loud.background_color, Some(colour(2)));
        assert_eq!(loud.font_weight, Some(FontWeight::BOLD));
        assert_eq!(loud.underline.unwrap().thickness, px(1.));
    }

    #[test]
    fn a_cell_is_found_and_sized_from_where_the_screen_starts() {
        let (corner, letter) = (point(px(100.), px(50.)), px(10.));
        assert_eq!(
            spot_in(point(px(131.), px(85.)), corner, letter, (5, 10)),
            (2, 3)
        );
        assert_eq!(
            spot_in(point(px(1000.), px(1000.)), corner, letter, (5, 10)),
            (4, 9)
        );
        assert_eq!(
            spot_in(point(px(0.), px(0.)), corner, letter, (5, 10)),
            (0, 0)
        );
        assert_eq!(cells(px(50.), 10.), 5);
        assert_eq!(cells(px(-3.), 10.), 0);
        assert_eq!(cell_width(Ok::<_, ()>(size(px(8.), px(16.)))), px(8.));
        assert_eq!(cell_width(Err::<Size<Pixels>, _>(())), px(SIZE * 0.6));
        let bounds = cell_box(point(px(10.), px(20.)), px(8.), (2, 3));
        assert_eq!(bounds.origin, point(px(34.), px(52.)));
        assert_eq!(bounds.size, size(px(8.), px(LINE)));
    }

    #[test]
    fn a_selection_copies_both_of_its_ends() {
        let parser = screen(b"abcd");
        let text = |a, b| text_between(parser.screen(), a, b);
        assert_eq!(text((0, 1), (0, 2)), "bc");
        assert_eq!(text((0, 2), (0, 1)), "bc");
    }

    #[test]
    fn cmd_or_ctrl_shift_is_the_apps_and_ctrl_alone_is_the_shells() {
        let held = |platform, control, shift| Modifiers {
            platform,
            control,
            shift,
            ..Default::default()
        };
        assert!(app_key(&held(true, false, false)));
        assert!(app_key(&held(false, true, true)));
        assert!(!app_key(&held(false, true, false)));
        assert!(!app_key(&held(false, false, true)));
        let alt = |control| Modifiers {
            alt: true,
            control,
            ..Default::default()
        };
        assert_eq!(alt_key(&alt(false), "b"), Some(b"\x1bb".to_vec()));
        assert_eq!(alt_key(&alt(true), "b"), None);
        assert_eq!(alt_key(&Modifiers::default(), "b"), None);
    }

    #[test]
    fn option_sends_a_key_only_where_it_is_not_for_characters() {
        let alt_b = Keystroke::parse("alt-b").unwrap();
        assert_eq!(keys_with(&alt_b, false, true), Some(b"\x1bb".to_vec()));
        assert_eq!(keys_with(&alt_b, false, false), None);
    }

    #[test]
    fn keys_become_what_a_terminal_reads() {
        let sent = |spec: &'static str, app: bool| keys(&Keystroke::parse(spec).unwrap(), app);
        for (spec, bytes) in [
            ("up", "\x1b[A"),
            ("down", "\x1b[B"),
            ("right", "\x1b[C"),
            ("left", "\x1b[D"),
            ("home", "\x1b[H"),
            ("end", "\x1b[F"),
            ("enter", "\r"),
            ("backspace", "\x7f"),
            ("tab", "\t"),
            ("shift-tab", "\x1b[Z"),
            ("escape", "\x1b"),
            ("delete", "\x1b[3~"),
            ("pageup", "\x1b[5~"),
            ("pagedown", "\x1b[6~"),
            ("ctrl-c", "\x03"),
            ("ctrl-d", "\x04"),
            ("ctrl-[", "\x1b"),
            ("ctrl-space", "\0"),
            ("alt-left", "\x1bb"),
            ("alt-right", "\x1bf"),
            ("f1", "\x1bOP"),
            ("f2", "\x1bOQ"),
            ("f3", "\x1bOR"),
            ("f4", "\x1bOS"),
            ("f5", "\x1b[15~"),
            ("f6", "\x1b[17~"),
            ("f7", "\x1b[18~"),
            ("f8", "\x1b[19~"),
            ("f9", "\x1b[20~"),
            ("f10", "\x1b[21~"),
            ("f11", "\x1b[23~"),
            ("f12", "\x1b[24~"),
        ] {
            assert_eq!(sent(spec, false), Some(bytes.into()), "{spec}");
        }
        assert_eq!(sent("up", true), Some("\x1bOA".into()));
        // Letters come back from the input method.
        for spec in ["cmd-k", "ctrl-1", "a", "space", "shift-a"] {
            assert_eq!(sent(spec, false), None, "{spec}");
        }
        let alt = sent("alt-b", false).unwrap_or_default();
        assert_eq!(alt.is_empty(), cfg!(target_os = "macos"));
    }

    #[test]
    fn a_selection_runs_from_its_first_place_to_its_last() {
        for spots in [((1, 4), (3, 2)), ((3, 2), (1, 4))] {
            let columns = |at| picked_columns(spots, at);
            assert_eq!(columns(0), 0..0);
            assert_eq!(columns(1), 4..u16::MAX);
            assert_eq!(columns(2), 0..u16::MAX);
            assert_eq!(columns(3), 0..3);
            assert_eq!(columns(4), 0..0);
        }
        let parser = screen(b"abcd");
        let (_, looks) = row(parser.screen(), 0, 1..3);
        assert_eq!((looks[1].0.clone(), looks[1].1.fill), (1..3, PICKED));
    }
}
