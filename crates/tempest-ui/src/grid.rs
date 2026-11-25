//! Shared terminal grid rendering for the dock.

use crate::{
    state::terminal::{
        Coalescer, Emulator, Paint, SharedEmulator, Snapshot, TextStyle, background_runs, text_runs,
    },
    state::terminal_keys::{Mods, encode},
    terminal::TerminalPanel,
    terminal_input::{GridInput, MarkedText},
    theme_adapter::{TerminalPalette, ThemeAdapter, color, length, terminal_paint},
};
use alacritty_terminal::{event::WindowSize, vte::ansi::CursorShape};
use gpui::{prelude::*, *};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub(crate) struct Grid {
    pub(crate) emulator: SharedEmulator,
    pub(crate) dirty: Coalescer,
    laid_out: AtomicBool,
    selecting: AtomicBool,
    scroll_remainder: Mutex<f32>,
    #[cfg(test)]
    pub(crate) painted_input: std::sync::Mutex<Option<(Bounds<Pixels>, bool)>>,
}

impl Grid {
    pub(crate) fn new(emulator: Emulator) -> Arc<Self> {
        Arc::new(Self {
            emulator: SharedEmulator::new(emulator),
            dirty: Coalescer::default(),
            laid_out: AtomicBool::new(false),
            selecting: AtomicBool::new(false),
            scroll_remainder: Mutex::new(0.),
            #[cfg(test)]
            painted_input: Default::default(),
        })
    }

    fn prepare(&self, rows: usize, cols: usize) -> (Snapshot, bool) {
        let mut emulator = self.emulator.lock();
        self.dirty.take();
        let resized = emulator.size() != (rows, cols) && emulator.resize(rows, cols);
        self.laid_out.store(true, Ordering::Relaxed);
        (emulator.snapshot(), resized)
    }

    pub(crate) fn has_layout(&self) -> bool {
        self.laid_out.load(Ordering::Relaxed)
    }

    pub(crate) fn view(
        self: &Arc<Self>,
        a: &ThemeAdapter,
        input: Option<GridInput>,
        on_layout: impl Fn(WindowSize, bool) + 'static,
    ) -> impl IntoElement {
        let grid = Arc::clone(self);
        let geometry = Rc::new(Cell::new(None));
        let canvas_geometry = geometry.clone();
        let panel = input.as_ref().map(|input| input.panel.clone());
        #[cfg(test)]
        let painted = grid.clone();
        let m = &a.scales.metric;
        let typography = Typography::new(a);
        let element = div()
            .id("terminal-grid")
            .debug_selector(|| "terminal-grid".into())
            .flex()
            .flex_1()
            .min_h(length(a.scales.space.step_0))
            .overflow_hidden()
            .px(length(m.terminal_padding_x))
            .py(length(m.terminal_padding_y))
            .bg(color(a.theme.color.surface_editor))
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let font = cx.text_system().resolve_font(&typography.font);
                        let width = cx
                            .text_system()
                            .em_advance(font, typography.size)
                            .unwrap_or(typography.size)
                            .max(typography.hairline);
                        let layout = GridLayout::new(bounds, width, typography.line_height);
                        canvas_geometry.set(Some(layout));
                        let (snapshot, resized) = grid.prepare(layout.rows, layout.cols);
                        on_layout(layout.window_size(), resized);
                        (snapshot, layout, typography, input)
                    },
                    move |bounds, (snapshot, layout, typography, input), window, cx| {
                        let cursor =
                            layout.cell_bounds(snapshot.cursor.unwrap_or((layout.rows - 1, 0)));
                        let unfocused = input.as_ref().is_some_and(|input| {
                            input.focus.is_none() || !window.is_window_active()
                        });
                        let mark = input.as_ref().and_then(|input| input.marked.as_ref());
                        let caret =
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                paint_grid(snapshot, layout, &typography, unfocused, window, cx);
                                mark.map_or(cursor, |mark| {
                                    paint_mark(mark, cursor, bounds, &typography, window, cx)
                                })
                            });
                        #[cfg(test)]
                        {
                            *painted.painted_input.lock().unwrap() = input
                                .as_ref()
                                .filter(|input| input.focus.is_some())
                                .map(|_| (caret, mark.is_some()));
                        }
                        if let Some(input) = input
                            && let Some(focus) = input.focus
                        {
                            window.handle_input(
                                &focus,
                                ElementInputHandler::new(caret, input.panel),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            );
        self.with_pointer_input(element, panel, geometry)
    }

    fn with_pointer_input(
        self: &Arc<Self>,
        el: Stateful<Div>,
        panel: Option<Entity<TerminalPanel>>,
        geometry: Rc<Cell<Option<GridLayout>>>,
    ) -> Stateful<Div> {
        let start = self.clone();
        let move_grid = self.clone();
        let end = self.clone();
        let release = self.clone();
        let wheel = self.clone();
        let start_panel = panel.clone();
        let move_panel = panel.clone();
        let start_layout = geometry.clone();
        let move_layout = geometry.clone();
        el.cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if let Some(layout) = start_layout.get() {
                    let (row, col, trailing) = layout.cell_at(event.position);
                    start.selecting.store(true, Ordering::Relaxed);
                    start.emulator.lock().start_selection(row, col, trailing);
                    if let Some(panel) = &start_panel {
                        panel.update(cx, |_, cx| cx.notify());
                    } else {
                        window.refresh();
                    }
                }
            })
            .on_mouse_move(move |event, window, cx| {
                if event.pressed_button == Some(MouseButton::Left)
                    && move_grid.selecting.load(Ordering::Relaxed)
                    && let Some(layout) = move_layout.get()
                {
                    let (row, col, trailing) = layout.cell_at(event.position);
                    move_grid
                        .emulator
                        .lock()
                        .extend_selection(row, col, trailing);
                    if let Some(panel) = &move_panel {
                        panel.update(cx, |_, cx| cx.notify());
                    } else {
                        window.refresh();
                    }
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, _, _| {
                end.selecting.store(false, Ordering::Relaxed);
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, _| {
                release.selecting.store(false, Ordering::Relaxed);
            })
            .on_scroll(move |event, window, cx| {
                if let Some(layout) = geometry.get() {
                    let count = {
                        let mut remaining = wheel.scroll_remainder.lock().unwrap();
                        *remaining +=
                            event.delta.pixel_delta(layout.line_height).y / layout.line_height;
                        let count = *remaining as i32;
                        *remaining -= count as f32;
                        count
                    };
                    if count == 0 {
                        return;
                    }
                    let arrows = {
                        let mut emulator = wheel.emulator.lock();
                        if panel.is_some() && emulator.alternate_screen() {
                            let key = if count > 0 { "up" } else { "down" };
                            encode(key, Mods::default(), emulator.app_cursor()).map(|bytes| {
                                bytes.repeat((count.unsigned_abs() as usize).min(layout.rows))
                            })
                        } else {
                            emulator.scroll(count);
                            None
                        }
                    };
                    if let Some(panel) = &panel {
                        panel.update(cx, |panel, cx| {
                            if let Some(arrows) = arrows
                                && let Some(session) = panel.sessions.get(panel.active)
                                && Arc::ptr_eq(&wheel, &session.grid)
                            {
                                session.write(arrows);
                            }
                            cx.notify();
                        });
                    } else {
                        window.refresh();
                    }
                    cx.stop_propagation();
                }
            })
    }
}

#[derive(Clone, Copy)]
struct GridLayout {
    origin: Point<Pixels>,
    cell_width: Pixels,
    line_height: Pixels,
    rows: usize,
    cols: usize,
}

impl GridLayout {
    fn new(bounds: Bounds<Pixels>, cell_width: Pixels, line_height: Pixels) -> Self {
        let cells = |extent: Pixels, cell: Pixels, minimum| {
            ((extent / cell).floor() as u16).max(minimum) as usize
        };
        Self {
            origin: bounds.origin,
            cell_width,
            line_height,
            rows: cells(bounds.size.height, line_height, 1),
            cols: cells(bounds.size.width, cell_width, 2),
        }
    }

    fn window_size(self) -> WindowSize {
        let num_lines = self.rows as u16;
        let num_cols = self.cols as u16;
        // Alacritty's pixel-query formatter multiplies these as u16.
        let cell_pixels =
            |span: Pixels, count| (f32::from(span).round() as u16).min(u16::MAX / count);
        WindowSize {
            num_lines,
            num_cols,
            cell_width: cell_pixels(self.cell_width, num_cols),
            cell_height: cell_pixels(self.line_height, num_lines),
        }
    }

    fn cell_origin(self, row: usize, col: usize) -> Point<Pixels> {
        self.origin + point(self.cell_width * col as f32, self.line_height * row as f32)
    }

    fn cell_bounds(self, (row, col): (usize, usize)) -> Bounds<Pixels> {
        Bounds::new(
            self.cell_origin(row, col),
            size(self.cell_width, self.line_height),
        )
    }

    fn cell_at(self, position: Point<Pixels>) -> (usize, usize, bool) {
        let relative = position - self.origin;
        let row = ((relative.y / self.line_height) as usize).min(self.rows - 1);
        let x = relative.x / self.cell_width;
        let col = (x as usize).min(self.cols - 1);
        (row, col, x - col as f32 >= 0.5)
    }
}

struct Typography {
    font: Font,
    size: Pixels,
    line_height: Pixels,
    hairline: Pixels,
}

fn paint_mark(
    mark: &MarkedText,
    cursor: Bounds<Pixels>,
    bounds: Bounds<Pixels>,
    typography: &Typography,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    let colors = &cx.global::<ThemeAdapter>().theme.color;
    let ink = color(colors.text_primary);
    let background = color(colors.surface_editor);
    let caret = color(colors.editor_caret);
    let text: String = mark
        .text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let caret_index = {
        let mut units = 0;
        text.char_indices()
            .find_map(|(index, ch)| {
                units += ch.len_utf16();
                (units > mark.selection.end).then_some(index)
            })
            .unwrap_or(text.len())
    };
    let run = TextRun {
        len: text.len(),
        font: typography.font.clone(),
        color: ink,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text);
    let text_system = window.text_system();
    let mut line = text_system.shape_line(
        text.clone(),
        typography.size,
        std::slice::from_ref(&run),
        None,
    );
    let available = bounds.size.width - typography.hairline;
    if line.width > available && available > Pixels::ZERO {
        line = text_system.shape_line(
            text,
            typography.size * (available / line.width),
            &[run],
            None,
        );
    }
    let width = (line.width + typography.hairline)
        .max(cursor.size.width)
        .min(bounds.size.width);
    let origin = point(
        cursor.left().min(bounds.right() - width).max(bounds.left()),
        cursor.top(),
    );
    window.paint_quad(fill(
        Bounds::new(origin, size(width, cursor.size.height)),
        background,
    ));
    line.paint(
        origin,
        typography.line_height,
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .expect("terminal marked text paint");
    let rule = Bounds::new(
        point(origin.x, cursor.bottom() - typography.hairline),
        size(line.width, typography.hairline),
    );
    window.paint_quad(fill(rule, ink));
    let caret_bounds = Bounds::new(
        point(
            (origin.x + line.x_for_index(caret_index))
                .min(bounds.right() - typography.hairline)
                .max(bounds.left()),
            cursor.top(),
        ),
        size(typography.hairline, typography.line_height),
    );
    window.paint_quad(fill(caret_bounds, caret));
    caret_bounds
}

impl Typography {
    fn new(a: &ThemeAdapter) -> Self {
        let style = &a.scales.typography.code_md;
        let mut font = a.font(true, style, false);
        font.features = FontFeatures::disable_ligatures();
        Self {
            font,
            size: length(style.size),
            line_height: length(style.line),
            hairline: length(a.scales.border.hairline),
        }
    }

    fn shape(
        &self,
        text: String,
        style: TextStyle,
        ink: Hsla,
        width: Pixels,
        window: &Window,
    ) -> ShapedLine {
        let mut font = self.font.clone();
        if style.bold {
            font.weight = FontWeight::BOLD;
        }
        if style.italic {
            font = font.italic();
        }
        let run = TextRun {
            len: text.len(),
            font,
            color: ink,
            background_color: None,
            underline: style.underline.then_some(UnderlineStyle {
                thickness: self.hairline,
                color: None,
                wavy: false,
            }),
            strikethrough: style.strikethrough.then_some(StrikethroughStyle {
                thickness: self.hairline,
                color: Some(ink),
            }),
        };
        window
            .text_system()
            .shape_line(text.into(), self.size, &[run], Some(width))
    }
}

fn paint_grid(
    snapshot: Snapshot,
    layout: GridLayout,
    typography: &Typography,
    unfocused: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let palette = TerminalPalette::new(&cx.global::<ThemeAdapter>().theme.color);
    let selection = color(cx.global::<ThemeAdapter>().theme.color.editor_selection);
    for (row_index, row) in snapshot.rows.iter().enumerate() {
        for run in background_runs(row) {
            if run.paint == Paint::Default && !run.use_default_fg {
                continue;
            }
            let default = if run.use_default_fg {
                palette.foreground
            } else {
                palette.background
            };
            let ink = terminal_paint(run.paint, default, false, &palette);
            window.paint_quad(fill(
                Bounds::new(
                    layout.cell_origin(row_index, run.columns.start),
                    size(
                        layout.cell_width * run.columns.len() as f32,
                        layout.line_height,
                    ),
                ),
                ink,
            ));
        }
        if let Some(first) = row.iter().position(|cell| cell.selected) {
            let last = row.iter().rposition(|cell| cell.selected).unwrap_or(first);
            window.paint_quad(fill(
                Bounds::new(
                    layout.cell_origin(row_index, first),
                    size(
                        layout.cell_width * (last - first + 1) as f32,
                        layout.line_height,
                    ),
                ),
                selection,
            ));
        }
        for mut run in text_runs(row) {
            if !run.style.underline && !run.style.strikethrough {
                run.text.truncate(run.text.trim_end_matches(' ').len());
            }
            if run.text.is_empty() {
                continue;
            }
            let default = if run.style.use_default_bg {
                palette.background
            } else {
                palette.foreground
            };
            let ink = terminal_paint(run.style.paint, default, run.style.dim, &palette);
            let width = layout.cell_width * if row[run.start].wide { 2. } else { 1. };
            typography
                .shape(run.text, run.style, ink, width, window)
                .paint(
                    layout.cell_origin(row_index, run.start),
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .expect("terminal glyph paint");
        }
    }
    if let Some((row, col)) = snapshot.cursor
        && snapshot.cursor_shape != CursorShape::Hidden
    {
        let cell = &snapshot.rows[row][col];
        let origin = layout.cell_origin(row, col);
        let width = layout.cell_width * if cell.wide { 2. } else { 1. };
        let bounds = Bounds::new(origin, size(width, layout.line_height));
        let ink = color(palette.cursor);
        let hairline = typography.hairline;
        let shape = if unfocused {
            CursorShape::HollowBlock
        } else {
            snapshot.cursor_shape
        };
        let cursor = match shape {
            CursorShape::Block => fill(bounds, ink),
            CursorShape::HollowBlock => {
                outline(bounds, ink, BorderStyle::default()).border_widths(hairline)
            }
            CursorShape::Beam => fill(Bounds::new(origin, size(hairline, layout.line_height)), ink),
            CursorShape::Underline => fill(
                Bounds::new(
                    point(origin.x, bounds.bottom() - hairline),
                    size(width, hairline),
                ),
                ink,
            ),
            CursorShape::Hidden => return,
        };
        window.paint_quad(cursor);
        if shape == CursorShape::Block && (cell.text != ' ' || cell.suffix.is_some()) {
            let mut text = String::from(cell.text);
            if let Some(suffix) = &cell.suffix {
                text.extend(suffix.iter());
            }
            let style = TextStyle {
                paint: Paint::Default,
                use_default_bg: false,
                bold: cell.bold,
                italic: cell.italic,
                underline: cell.underline,
                strikethrough: cell.strikethrough,
                dim: false,
            };
            typography
                .shape(text, style, color(palette.background), width, window)
                .paint(
                    origin,
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .expect("terminal cursor glyph paint");
        }
    }
}

#[cfg(test)]
#[path = "grid_tests.rs"]
mod tests;
