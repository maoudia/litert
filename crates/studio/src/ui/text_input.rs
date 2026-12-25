//! Text input adapted from the GPUI `examples/input.rs`
//! example (Apache-2.0, Copyright Zed Industries, Inc. and contributors).
//! Behaviour and platform text-input glue are the upstream example's; the
//! placeholder, initial value, submit event and multiline mode are local
//! additions.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, SharedString, Style,
    TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill, point,
    prelude::*, px, relative, rgba, size,
};
use unicode_segmentation::*;

actions!(
    text_input,
    [
        Send,
        Complete,
        Older,
        Newer,
        InsertNewline,
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        Paste,
        Cut,
        Copy,
    ]
);

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    /// Grey text after the content, offered as its end.
    ghost: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Vec<WrappedLine>,
    last_layout_text: SharedString,
    last_line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    multiline: bool,
    masked: bool,
    /// Tab, Up and Down are reported to the owner. Off elsewhere, where the
    /// owners take every event for Enter.
    pub suggests: bool,
    /// No frame of its own: the container draws it.
    pub bare: bool,
}

/// Events notified by the text input to its owning view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputEvent {
    Submit,
    /// Tab, or Right at the end with something offered.
    Complete,
    Older,
    Newer,
}

impl gpui::EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    /// A fresh empty input with a placeholder.
    pub fn new(placeholder: &str, cx: &mut Context<Self>) -> Self {
        Self::build(placeholder, false, cx)
    }

    /// A multiline input (Shift+Enter inserts a newline; Enter submits).
    pub fn new_multiline(placeholder: &str, cx: &mut Context<Self>) -> Self {
        Self::build(placeholder, true, cx)
    }

    fn build(placeholder: &str, multiline: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.to_string().into(),
            ghost: SharedString::default(),
            suggests: false,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: Vec::new(),
            last_layout_text: "".into(),
            last_line_height: px(24.),
            last_bounds: None,
            is_selecting: false,
            multiline,
            masked: false,
            bare: false,
        }
    }

    /// A single-line input that shows bullets (tokens, passwords).
    pub fn new_masked(placeholder: &str, cx: &mut Context<Self>) -> Self {
        Self {
            masked: true,
            ..Self::build(placeholder, false, cx)
        }
    }

    /// Current text content.
    pub fn content(&self) -> &str {
        &self.content
    }

    /// Change what an empty input says.
    pub fn set_placeholder(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.placeholder.as_ref() != text {
            self.placeholder = text.to_string().into();
            cx.notify();
        }
    }

    #[cfg(test)]
    pub fn placeholder(&self) -> &str {
        &self.placeholder
    }

    pub fn ghost(&self) -> &str {
        &self.ghost
    }

    pub fn set_ghost(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.ghost.as_ref() != text {
            self.ghost = text.to_string().into();
            cx.notify();
        }
    }

    fn complete(&mut self, _: &Complete, _: &mut Window, cx: &mut Context<Self>) {
        if self.suggests {
            cx.emit(TextInputEvent::Complete);
        }
    }

    fn older(&mut self, _: &Older, _: &mut Window, cx: &mut Context<Self>) {
        if self.suggests {
            cx.emit(TextInputEvent::Older);
        }
    }

    fn newer(&mut self, _: &Newer, _: &mut Window, cx: &mut Context<Self>) {
        if self.suggests {
            cx.emit(TextInputEvent::Newer);
        }
    }

    /// Replace the content (cursor moves to the end).
    pub fn set_content(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string().into();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
    }

    /// Enter submits the input.
    fn submit(&mut self, _: &Send, _window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submit);
    }

    /// Shift+Enter inserts a newline in multiline inputs.
    fn insert_newline(&mut self, _: &InsertNewline, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ghost.is_empty() && self.cursor_offset() == self.content.len() {
            return cx.emit(TextInputEvent::Complete);
        }
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.is_selecting = true;
        window.request_virtual_keyboard();

        if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = if self.multiline {
                text.replace("\r\n", "\n")
            } else {
                text.replace(['\n', '\r'], " ")
            };
            self.replace_text_in_range(None, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if self.masked {
            return;
        }
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.last_bounds else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.content.len();
        }
        let index = index_for_point(
            &self.last_layout,
            point(position.x - bounds.left(), position.y - bounds.top()),
            self.last_line_height,
        );
        if self.masked {
            return unmask_offset(&self.content, index);
        }
        index.min(self.content.len())
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.last_layout_text != self.content {
            return None;
        }
        let range = self.range_from_utf16(&range_utf16);
        let start = point_for_offset(&self.last_layout, range.start, self.last_line_height)?;
        let end = point_for_offset(&self.last_layout, range.end, self.last_line_height)?;
        Some(Bounds::from_corners(
            point(bounds.left() + start.x, bounds.top() + start.y),
            point(bounds.left() + end.x, bounds.top() + end.y),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        if self.last_layout_text != self.content {
            return Vec::new();
        }
        let range = self.range_from_utf16(&range_utf16);
        selection_rects(&self.last_layout, &range, bounds, self.last_line_height)
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        if self.last_layout_text != self.content {
            return None;
        }
        let utf8_index = index_for_point(&self.last_layout, line_point, self.last_line_height);
        Some(self.offset_to_utf16(utf8_index.min(self.content.len())))
    }
}

fn point_for_offset(
    lines: &[WrappedLine],
    offset: usize,
    line_height: Pixels,
) -> Option<Point<Pixels>> {
    let mut line_start_ix = 0;
    let mut line_y = px(0.);
    for line in lines {
        let line_end_ix = line_start_ix + line.len();
        // Offsets only grow past a line, so `offset >= line_start_ix` here.
        if offset > line_end_ix {
            line_y += line.size(line_height).height;
            line_start_ix = line_end_ix + 1;
            continue;
        } else {
            let local = offset - line_start_ix;
            let pos = line.position_for_index(local, line_height)?;
            return Some(point(pos.x, line_y + pos.y));
        }
    }
    None
}

fn index_for_point(lines: &[WrappedLine], position: Point<Pixels>, line_height: Pixels) -> usize {
    let mut line_start_ix = 0;
    let mut line_y = px(0.);
    for line in lines {
        let line_bottom = line_y + line.size(line_height).height;
        if position.y > line_bottom {
            line_y = line_bottom;
            line_start_ix += line.len() + 1;
        } else {
            let within = point(position.x, position.y - line_y);
            let index = match line.closest_index_for_position(within, line_height) {
                Ok(index) | Err(index) => index,
            };
            return line_start_ix + index;
        }
    }
    line_start_ix.saturating_sub(1)
}

fn selection_rects(
    lines: &[WrappedLine],
    range: &Range<usize>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
) -> Vec<Bounds<Pixels>> {
    if range.is_empty() {
        return Vec::new();
    }
    let mut rects = Vec::new();
    let mut line_start_ix = 0;
    let mut line_y = px(0.);
    for line in lines {
        let line_end_ix = line_start_ix + line.len();
        let wraps = line.wrap_boundaries();
        let mut seg_start = 0;
        let mut boundaries = wraps.iter().map(|boundary| {
            let run = &line.runs()[boundary.run_ix];
            run.glyphs[boundary.glyph_ix].index
        });
        for row in 0..=wraps.len() {
            let seg_end = boundaries.next().unwrap_or(line.len());
            // A selection that misses this row clamps to an empty span.
            let clamp = |at: usize| at.saturating_sub(line_start_ix).clamp(seg_start, seg_end);
            let (local_start, local_end) = (clamp(range.start), clamp(range.end));
            if local_end > local_start {
                let row_start_x = line.unwrapped_layout.x_for_index(seg_start);
                let x1 = line.unwrapped_layout.x_for_index(local_start) - row_start_x;
                let x2 = line.unwrapped_layout.x_for_index(local_end) - row_start_x;
                let y = bounds.top() + line_y + line_height * row as f32;
                rects.push(Bounds::new(
                    point(bounds.left() + x1, y),
                    size(x2 - x1, line_height),
                ));
            }
            seg_start = seg_end;
        }
        line_y += line.size(line_height).height;
        line_start_ix = line_end_ix + 1;
    }
    rects
}

fn cursor_quad(
    lines: &[WrappedLine],
    offset: usize,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
) -> Option<PaintQuad> {
    let pos = point_for_offset(lines, offset, line_height)?;
    Some(fill(
        Bounds::new(
            point(bounds.left() + pos.x, bounds.top() + pos.y),
            size(px(2.), line_height),
        ),
        gpui::blue(),
    ))
}

/// The whole text as one run, with the part being composed underlined.
fn text_runs(run: TextRun, marked: Option<Range<usize>>) -> Vec<TextRun> {
    let Some(marked) = marked else {
        return vec![run];
    };
    let part = |len| TextRun { len, ..run.clone() };
    let composing = TextRun {
        underline: Some(UnderlineStyle {
            color: Some(run.color),
            thickness: px(1.0),
            wavy: false,
        }),
        ..part(marked.end - marked.start)
    };
    [part(marked.start), composing, part(run.len - marked.end)]
        .into_iter()
        .filter(|run| run.len > 0)
        .collect()
}

/// Where each line is painted, the first at `origin`.
fn line_origins(
    lines: &[WrappedLine],
    origin: Point<Pixels>,
    line_height: Pixels,
) -> Vec<Point<Pixels>> {
    lines
        .iter()
        .scan(origin.y, |y, line| {
            let at = point(origin.x, *y);
            *y += line.size(line_height).height;
            Some(at)
        })
        .collect()
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    lines: Vec<WrappedLine>,
    content: SharedString,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
    ghost: SharedString,
}

const BULLET: &str = "•";

/// Content byte offset → byte offset in the bullet string.
fn mask_offset(content: &str, offset: usize) -> usize {
    content[..offset].chars().count() * BULLET.len()
}

/// Byte offset in the bullet string → content byte offset.
fn unmask_offset(content: &str, masked: usize) -> usize {
    content
        .char_indices()
        .nth(masked / BULLET.len())
        .map_or(content.len(), |(i, _)| i)
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let line_count = self.input.read(cx).content.split('\n').count().max(1);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = (window.line_height() * line_count as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let layout_text = content.clone();
        let mut selected_range = input.selected_range.clone();
        let mut cursor = input.cursor_offset();
        let masked = input.masked && !content.is_empty();
        if masked {
            selected_range = mask_offset(&content, selected_range.start)
                ..mask_offset(&content, selected_range.end);
            cursor = mask_offset(&content, cursor);
        }
        let style = window.text_style();
        let ghost = input.ghost.clone();

        let (display_text, text_color) = if content.is_empty() {
            (
                // The offered text takes the placeholder's place.
                if ghost.is_empty() {
                    input.placeholder.clone()
                } else {
                    SharedString::default()
                },
                super::theme::Theme::new(cx).muted.opacity(0.6),
            )
        } else if masked {
            (BULLET.repeat(content.chars().count()).into(), style.color)
        } else {
            (content, style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let marked = if masked {
            None
        } else {
            input.marked_range.clone()
        };
        let runs = text_runs(run, marked);
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let lines: Vec<WrappedLine> = window
            .text_system()
            .shape_text(
                display_text,
                font_size,
                &runs,
                Some(bounds.size.width),
                None,
            )
            .unwrap_or_default()
            .into_iter()
            .collect();

        let (selection, cursor) = if selected_range.is_empty() {
            (Vec::new(), cursor_quad(&lines, cursor, bounds, line_height))
        } else {
            (
                selection_rects(&lines, &selected_range, bounds, line_height)
                    .into_iter()
                    .map(|rect| fill(rect, rgba(0x3311ff30)))
                    .collect(),
                None,
            )
        };
        PrepaintState {
            lines,
            content: layout_text,
            cursor,
            selection,
            ghost,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for selection in prepaint.selection.drain(..) {
            window.paint_quad(selection);
        }
        let line_height = window.line_height();
        let origins = line_origins(&prepaint.lines, bounds.origin, line_height);
        for (line, origin) in prepaint.lines.iter().zip(origins) {
            line.paint(
                origin,
                line_height,
                gpui::TextAlign::Left,
                Some(bounds),
                window,
                cx,
            )
            .unwrap();
        }

        // Painted apart, so the pointer can never land in it.
        if !prepaint.ghost.is_empty() {
            let end = prepaint.lines.last().map_or_else(Default::default, |line| {
                line.position_for_index(line.len(), line_height)
                    .unwrap_or_default()
            });
            let style = window.text_style();
            let run = TextRun {
                len: prepaint.ghost.len(),
                font: style.font(),
                color: super::theme::Theme::new(cx).muted.opacity(0.6),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let size = style.font_size.to_pixels(window.rem_size());
            let ghost = window
                .text_system()
                .shape_line(prepaint.ghost.clone(), size, &[run], None);
            let _ = ghost.paint(
                bounds.origin + end,
                line_height,
                gpui::TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        if focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }

        let lines = std::mem::take(&mut prepaint.lines);
        let content = prepaint.content.clone();
        self.input.update(cx, |input, _cx| {
            input.last_layout = lines;
            input.last_layout_text = content;
            input.last_bounds = Some(bounds);
            input.last_line_height = line_height;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .debug_selector({
                let name = self.placeholder.clone();
                move || format!("input-{name}")
            })
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::complete))
            .on_action(cx.listener(Self::older))
            .on_action(cx.listener(Self::newer))
            .on_action(cx.listener(Self::insert_newline))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .when(!self.bare, |this| {
                let theme = super::theme::Theme::new(cx);
                this.border_1()
                    .border_color(theme.field_border)
                    .bg(theme.field)
                    .rounded_md()
            })
            .text_color(super::theme::fg(cx))
            .line_height(px(24.))
            .text_size(px(14.))
            .child(
                div()
                    .debug_selector({
                        let name = self.placeholder.clone();
                        move || format!("field-{name}")
                    })
                    .h(px(
                        24. * self.content.split('\n').count().max(1) as f32 + 4. * 2.
                    ))
                    .w_full()
                    .p(px(4.))
                    .child(TextElement { input: cx.entity() }),
            )
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_offsets_roundtrip_multibyte() {
        let text = "a€b";
        for (i, _) in text.char_indices() {
            assert_eq!(unmask_offset(text, mask_offset(text, i)), i);
        }
        assert_eq!(
            unmask_offset(text, mask_offset(text, text.len())),
            text.len()
        );
    }

    #[gpui::test]
    async fn multiline_insert_newline_adds_line_break(cx: &mut gpui::TestAppContext) {
        let window = cx
            .update(|cx| {
                cx.open_window(Default::default(), |_, cx| {
                    cx.new(|cx| TextInput::new_multiline("", cx))
                })
            })
            .await
            .unwrap();
        window
            .update(cx, |view, window, cx| {
                view.set_content("a", cx);
                view.insert_newline(&InsertNewline, window, cx);
                assert_eq!(view.content(), "a\n");
                view.insert_newline(&InsertNewline, window, cx);
                assert_eq!(view.content(), "a\n\n");
            })
            .unwrap();
    }

    #[gpui::test]
    async fn single_line_insert_newline_is_ignored(cx: &mut gpui::TestAppContext) {
        let window = cx
            .update(|cx| {
                cx.open_window(Default::default(), |_, cx| {
                    cx.new(|cx| TextInput::new("", cx))
                })
            })
            .await
            .unwrap();
        window
            .update(cx, |view, window, cx| {
                view.set_content("a", cx);
                view.insert_newline(&InsertNewline, window, cx);
                assert_eq!(view.content(), "a");
            })
            .unwrap();
    }
}

#[cfg(test)]
#[cfg(unix)]
mod ui_tests {
    use super::*;
    fn painted(view: &Entity<TextInput>, cx: &mut VisualTestContext) -> (Bounds<Pixels>, Pixels) {
        view.read_with(cx, |v, _| (v.last_bounds.unwrap(), v.last_line_height))
    }

    #[gpui::test]
    fn the_edges_of_the_field_belong_to_its_text(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_multiline("ask", cx));
        view.update(cx, |v, cx| v.set_content("abc\ndef", cx));
        cx.run_until_parked();
        let (area, line) = painted(&view, cx);
        view.read_with(cx, |v, _| {
            let index = |x, y| v.index_for_mouse_position(point(x, y));
            assert_eq!(index(area.right(), area.top()), 3, "the top edge is inside");
            assert_eq!(index(area.right(), area.top() - px(1.)), 0);
            assert_eq!(index(area.left(), area.bottom()), 4, "so is the bottom one");
            assert_eq!(index(area.right(), area.top() + line / 2.), 3);
            // The boundary between two lines belongs to the first.
            assert_eq!(index(area.left(), area.top() + line), 0);
            assert_eq!(
                index_for_point(&v.last_layout, point(px(0.), line), line),
                0
            );
        });
    }

    #[gpui::test]
    fn an_empty_selection_keeps_its_direction(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new("name", cx));
        cx.simulate_input("abc");
        press(cx, "shift-left shift-right");
        assert_eq!(state(&view, cx).1, 3..3);
        assert!(view.read_with(cx, |v, _| v.selection_reversed));
        view.update_in(cx, |v, window, cx| {
            v.selection_reversed = false;
            v.select_to(3, window, cx);
            assert!(!v.selection_reversed, "nothing crossed over");
            // Never painted: any point is the start.
            v.last_bounds = None;
            assert_eq!(v.index_for_mouse_position(point(px(50.), px(1.))), 0);
        });
    }

    #[gpui::test]
    fn caret_and_selection_land_on_the_glyphs(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_multiline("ask", cx));
        cx.simulate_resize(size(px(120.), px(600.)));
        let long = "word ".repeat(12) + "\nsecond";
        view.update(cx, |v, cx| v.set_content(&long, cx));
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| {
            let lines = &v.last_layout;
            let height = v.last_line_height;
            let rows = lines[0].wrap_boundaries().len() + 1;
            assert!(rows > 2);
            let at = |offset| point_for_offset(lines, offset, height).unwrap();
            assert_eq!(
                at(60).y,
                height * (rows - 1) as f32,
                "the end of a line stays on it"
            );
            assert_eq!(at(61), point(px(0.), height * rows as f32));
            let origin = point(px(3.), px(5.));
            assert_eq!(
                line_origins(lines, origin, height),
                [origin, point(px(3.), px(5.) + height * rows as f32)]
            );

            let area = Bounds::new(point(px(10.), px(20.)), size(px(500.), px(500.)));
            let moved = |p: Point<Pixels>| point(area.left() + p.x, area.top() + p.y);
            let expected = Bounds::from_corners(moved(at(62)), moved(at(66)));
            assert_eq!(v.bounds_for_range(62..66, area, window, cx), Some(expected));
            let caret = cursor_quad(&v.last_layout, 63, area, height).unwrap();
            let start = moved(point_for_offset(&v.last_layout, 63, height).unwrap());
            assert_eq!(caret.bounds, Bounds::new(start, size(px(2.), height)));

            // Part of the second line: one rectangle from glyph to glyph.
            let lines = &v.last_layout;
            let x = |i| lines[1].unwrapped_layout.x_for_index(i);
            let top = area.top() + height * rows as f32;
            assert_eq!(
                selection_rects(lines, &(63..65), area, height),
                [Bounds::new(
                    point(area.left() + x(2), top),
                    size(x(4) - x(2), height)
                )]
            );
            // Part of a wrapped row, measured from where that row starts.
            let wrap = &lines[0].wrap_boundaries()[0];
            let break_at = lines[0].runs()[wrap.run_ix].glyphs[wrap.glyph_ix].index;
            let x = |i| lines[0].unwrapped_layout.x_for_index(i);
            assert_eq!(
                selection_rects(lines, &(break_at + 1..break_at + 3), area, height),
                [Bounds::new(
                    point(
                        area.left() + (x(break_at + 1) - x(break_at)),
                        area.top() + height
                    ),
                    size(x(break_at + 3) - x(break_at + 1), height)
                )]
            );
        });
    }

    #[gpui::test]
    fn a_masked_field_paints_bullets_and_the_frame_adds_its_border(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| {
            let mut input = TextInput::new_multiline("key", cx);
            input.masked = true;
            input
        });
        // The field's height, and where its text starts below the frame.
        let measure = |cx: &mut VisualTestContext| {
            let outer = cx.debug_bounds("input-key").unwrap();
            let inner = cx.debug_bounds("field-key").unwrap();
            let (text, _) = painted(&view, cx);
            (inner.size.height, text.top() - outer.top())
        };
        assert_eq!(measure(cx), (px(24. + 8.), px(1. + 4.)));
        view.update(cx, |v, cx| v.set_content("ab\ncd\nef", cx));
        cx.run_until_parked();
        assert_eq!(measure(cx).0, px(3. * 24. + 8.));
        view.read_with(cx, |v, _| {
            let painted: usize = v.last_layout.iter().map(|line| line.len()).sum();
            assert!(painted > v.content.len(), "three bytes per bullet");
        });
        view.update(cx, |v, cx| {
            v.bare = true;
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(measure(cx).1, px(4.));
    }

    #[test]
    fn composed_text_is_the_underlined_run() {
        let base = TextRun {
            len: 6,
            font: gpui::font("Helvetica"),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shape = |marked| -> Vec<(usize, bool)> {
            text_runs(base.clone(), marked)
                .iter()
                .map(|r| (r.len, r.underline.is_some()))
                .collect()
        };
        assert_eq!(shape(None), [(6, false)]);
        assert_eq!(shape(Some(1..4)), [(1, false), (3, true), (2, false)]);
        assert_eq!(shape(Some(0..6)), [(6, true)]);
    }

    use gpui::{Modifiers, TestAppContext, VisualTestContext};
    use std::{cell::Cell, rc::Rc};

    fn open(
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Context<TextInput>) -> TextInput + 'static,
    ) -> (Entity<TextInput>, &mut VisualTestContext) {
        cx.update(|cx| cx.bind_keys(crate::ui::key_bindings()));
        let (view, cx) = cx.add_window_view(|window, cx| {
            let input = build(cx);
            window.focus(&input.focus_handle, cx);
            input
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn press(cx: &mut VisualTestContext, keys: &str) {
        cx.simulate_keystrokes(&keys.replace("primary", crate::ui::testing::PRIMARY));
        cx.run_until_parked();
    }

    /// Content and selected byte range.
    fn state(view: &Entity<TextInput>, cx: &mut VisualTestContext) -> (String, Range<usize>) {
        view.read_with(cx, |v, _| (v.content.to_string(), v.selected_range.clone()))
    }

    fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
        cx.read_from_clipboard().and_then(|c| c.text())
    }

    /// Window position of the start of the character at `offset`.
    fn at(view: &Entity<TextInput>, offset: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
        view.read_with(cx, |v, _| {
            let bounds = v.last_bounds.unwrap();
            let p = point_for_offset(&v.last_layout, offset, v.last_line_height).unwrap();
            point(
                bounds.left() + p.x + px(0.5),
                bounds.top() + p.y + v.last_line_height / 2.,
            )
        })
    }

    #[gpui::test]
    fn typing_moving_selecting_and_deleting(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new("name", cx));
        let text = |s: &str| s.to_string();
        cx.simulate_input("héllo");
        assert_eq!(state(&view, cx), (text("héllo"), 6..6));
        press(cx, "left left");
        assert_eq!(state(&view, cx).1, 4..4);
        press(cx, "right");
        assert_eq!(state(&view, cx).1, 5..5);
        press(cx, "home right");
        assert_eq!(state(&view, cx).1, 1..1);
        press(cx, "shift-right");
        assert_eq!(state(&view, cx).1, 1..3, "é is two bytes");
        press(cx, "left");
        assert_eq!(state(&view, cx).1, 1..1, "left collapses to the start");
        press(cx, "shift-right right");
        assert_eq!(state(&view, cx).1, 3..3, "right collapses to the end");
        press(cx, "shift-left shift-left");
        assert_eq!(state(&view, cx).1, 0..3);
        press(cx, "shift-right");
        assert_eq!(state(&view, cx).1, 1..3, "the moving end is the left one");
        press(cx, "shift-right shift-right");
        assert_eq!(state(&view, cx).1, 3..4, "and crosses the anchor");

        press(cx, "end backspace");
        assert_eq!(state(&view, cx), (text("héll"), 5..5));
        press(cx, "home delete");
        assert_eq!(state(&view, cx), (text("éll"), 0..0));
        press(cx, "shift-right backspace");
        assert_eq!(state(&view, cx), (text("ll"), 0..0));
        press(cx, "shift-right delete");
        assert_eq!(state(&view, cx), (text("l"), 0..0));
        press(cx, "primary-a");
        cx.simulate_input("éll");
        press(cx, "home");
        // At either end there is nothing to remove.
        press(cx, "backspace end delete");
        assert_eq!(state(&view, cx).0, "éll");

        press(cx, "primary-a primary-c");
        assert_eq!(clipboard(cx).as_deref(), Some("éll"));
        press(cx, "primary-x");
        assert_eq!(state(&view, cx), (text(""), 0..0));
        press(cx, "primary-v primary-v");
        assert_eq!(state(&view, cx).0, "élléll");
        // Without a selection, copy and cut leave the clipboard alone.
        cx.write_to_clipboard(ClipboardItem::new_string("keep".into()));
        press(cx, "primary-c primary-x");
        assert_eq!(clipboard(cx).as_deref(), Some("keep"));
        assert_eq!(state(&view, cx).0, "élléll");
    }

    #[gpui::test]
    fn enter_submits_and_shift_enter_breaks_only_multiline(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_multiline("ask", cx));
        let submitted = Rc::new(Cell::new(0));
        let count = submitted.clone();
        cx.update(|_, cx| {
            cx.subscribe(&view, move |_, _: &TextInputEvent, _| {
                count.set(count.get() + 1)
            })
            .detach();
        });
        cx.simulate_input("a");
        press(cx, "shift-enter");
        cx.simulate_input("b");
        press(cx, "enter");
        assert_eq!(state(&view, cx).0, "a\nb");
        assert_eq!(submitted.get(), 1);
        cx.write_to_clipboard(ClipboardItem::new_string("x\r\ny".into()));
        press(cx, "primary-a primary-v");
        assert_eq!(state(&view, cx).0, "x\ny");
    }

    #[gpui::test]
    fn a_single_line_flattens_pasted_newlines(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new("one", cx));
        press(cx, "shift-enter primary-v");
        cx.write_to_clipboard(ClipboardItem::new_string("x\ny\rz".into()));
        press(cx, "primary-v");
        assert_eq!(state(&view, cx).0, "x y z");
        view.update(cx, |v, cx| v.set_content("new", cx));
        assert_eq!(state(&view, cx), ("new".into(), 3..3));
    }

    #[gpui::test]
    fn a_masked_input_never_reaches_the_clipboard(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_masked("token", cx));
        cx.simulate_input("s€cret");
        cx.write_to_clipboard(ClipboardItem::new_string("keep".into()));
        press(cx, "primary-a primary-c primary-x");
        assert_eq!(clipboard(cx).as_deref(), Some("keep"));
        assert_eq!(state(&view, cx).0, "s€cret");

        // A click lands on the character under its bullet.
        press(cx, "end");
        let target = view.read_with(cx, |v, _| {
            let bounds = v.last_bounds.unwrap();
            let p = point_for_offset(&v.last_layout, BULLET.len() * 2, v.last_line_height).unwrap();
            point(
                bounds.left() + p.x + px(0.5),
                bounds.top() + v.last_line_height / 2.,
            )
        });
        cx.simulate_click(target, Modifiers::default());
        assert_eq!(state(&view, cx).1, 4..4, "after s and €");
    }

    #[gpui::test]
    fn the_mouse_places_extends_and_drags(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_multiline("ask", cx));
        // Clicking an empty field keeps the caret at the start.
        let empty = view.read_with(cx, |v, _| v.last_bounds.unwrap().center());
        cx.simulate_click(empty, Modifiers::default());
        assert_eq!(state(&view, cx).1, 0..0);

        view.update(cx, |v, cx| v.set_content("abc\ndef", cx));
        cx.run_until_parked();
        let (second, fifth) = (at(&view, 1, cx), at(&view, 5, cx));
        cx.simulate_click(second, Modifiers::default());
        assert_eq!(state(&view, cx).1, 1..1);
        cx.simulate_click(fifth, Modifiers::shift());
        assert_eq!(state(&view, cx).1, 1..5);

        let none = Modifiers::default();
        cx.simulate_mouse_down(second, MouseButton::Left, none);
        cx.simulate_mouse_move(fifth, Some(MouseButton::Left), none);
        cx.simulate_mouse_up(fifth, MouseButton::Left, none);
        assert_eq!(state(&view, cx).1, 1..5);
        // Moving without the button changes nothing.
        cx.simulate_mouse_move(second, None, none);
        assert_eq!(state(&view, cx).1, 1..5);

        let (top, bottom) = view.read_with(cx, |v, _| {
            let b = v.last_bounds.unwrap();
            (
                point(b.left() + px(1.), b.top() - px(2.)),
                point(b.left() + px(1.), b.bottom() + px(2.)),
            )
        });
        view.read_with(cx, |v, _| {
            assert_eq!(v.index_for_mouse_position(top), 0);
            assert_eq!(v.index_for_mouse_position(bottom), 7);
        });
    }

    #[gpui::test]
    fn the_platform_input_method_edits_in_utf16(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_multiline("ask", cx));
        view.update_in(cx, |v, window, cx| {
            v.set_content("a𝄞b", cx);
            let mut actual = None;
            assert_eq!(
                v.text_for_range(1..3, &mut actual, window, cx).as_deref(),
                Some("𝄞")
            );
            assert_eq!(actual, Some(1..3));
            assert_eq!(v.text_length_utf16(window, cx), Some(4));
            v.set_selected_text_range(1..3, window, cx);
            let selected = v.selected_text_range(false, window, cx).unwrap();
            assert_eq!((selected.range, selected.reversed), (1..3, false));

            // Composition: marked text, replaced, then confirmed.
            v.replace_and_mark_text_in_range(None, "に", Some(1..1), window, cx);
            assert_eq!(v.content(), "aにb");
            assert_eq!(v.marked_text_range(window, cx), Some(1..2));
            assert_eq!(v.selected_range, 4..4);
            v.replace_and_mark_text_in_range(None, "日本", None, window, cx);
            assert_eq!(v.content(), "a日本b");
            assert_eq!(v.selected_range, 7..7);
        });
        // Marked text is painted underlined.
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| {
            v.unmark_text(window, cx);
            assert_eq!(v.marked_text_range(window, cx), None);
            v.replace_and_mark_text_in_range(Some(0..1), "", None, window, cx);
            assert_eq!((v.content(), v.marked_range.clone()), ("日本b", None));
            v.replace_text_in_range(Some(0..2), "ok", window, cx);
            assert_eq!(v.content(), "okb");
        });
    }

    #[gpui::test]
    fn geometry_follows_wrapped_and_broken_lines(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| TextInput::new_multiline("ask", cx));
        cx.simulate_resize(size(px(120.), px(600.)));
        let long = "word ".repeat(12) + "\nsecond";
        view.update_in(cx, |v, window, cx| {
            v.set_content(&long, cx);
            let area = Bounds::new(point(px(0.), px(0.)), size(px(100.), px(100.)));
            // Not painted yet: the input method gets no geometry.
            assert_eq!(v.bounds_for_range(0..1, area, window, cx), None);
            assert!(
                v.selection_bounds_for_range(0..1, area, window, cx)
                    .is_empty()
            );
            assert_eq!(
                v.character_index_for_point(point(px(1.), px(1.)), window, cx),
                None
            );
        });
        cx.run_until_parked();
        view.update_in(cx, |v, window, cx| {
            let area = v.last_bounds.unwrap();
            assert!(v.last_layout.len() == 2 && !v.last_layout[0].wrap_boundaries().is_empty());
            let first = v.bounds_for_range(0..1, area, window, cx).unwrap();
            let second_line = v.bounds_for_range(61..62, area, window, cx).unwrap();
            assert!(second_line.top() > first.top());
            assert!(
                v.selection_bounds_for_range(3..3, area, window, cx)
                    .is_empty()
            );
            let rows = v.selection_bounds_for_range(0..67, area, window, cx);
            assert!(rows.len() > 2, "one rectangle per visual row: {rows:?}");
            assert!(rows.windows(2).all(|w| w[0].top() < w[1].top()));
            assert_eq!(
                v.selection_bounds_for_range(61..63, area, window, cx).len(),
                1
            );
            let inside = point(area.left() + px(1.), area.top() + px(1.));
            assert_eq!(v.character_index_for_point(inside, window, cx), Some(0));
            let outside = point(area.left() - px(50.), area.top());
            assert_eq!(v.character_index_for_point(outside, window, cx), None);
            // Only the second line selected: the rows above give no rectangle.
            assert_eq!(
                v.selection_bounds_for_range(61..67, area, window, cx).len(),
                1
            );
            // Past the last line there is no position, and the index is the end.
            let lines = &v.last_layout;
            assert_eq!(point_for_offset(lines, 1000, px(24.)), None);
            assert_eq!(
                index_for_point(lines, point(px(0.), px(10_000.)), px(24.)),
                67
            );
        });
        // Until the next paint the old layout answers nothing about new text.
        view.update_in(cx, |v, window, cx| {
            let inside = v.last_bounds.unwrap().center();
            v.set_content("changed", cx);
            assert_eq!(v.character_index_for_point(inside, window, cx), None);
            v.set_content(&long, cx);
        });
        let element = TextElement {
            input: view.clone(),
        };
        assert!(element.source_location().is_none() && element.id().is_none());
        // A selection across rows is painted too.
        press(cx, "primary-a");
        assert_eq!(state(&view, cx).1, 0..67);
    }

    #[gpui::test]
    fn a_bare_input_leaves_the_frame_to_its_container(cx: &mut TestAppContext) {
        let (view, cx) = open(cx, |cx| {
            let mut input = TextInput::new("bare", cx);
            input.bare = true;
            input
        });
        assert!(cx.debug_bounds("input-bare").is_some());
        assert_eq!(view.read_with(cx, |v, _| v.content().to_string()), "");
    }
}
