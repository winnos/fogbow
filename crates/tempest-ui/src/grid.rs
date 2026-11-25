//! Shared terminal grid rendering for the dock.

use crate::{
    state::terminal::{
        Coalescer, Emulator, Paint, SharedEmulator, Snapshot, TextStyle, background_runs, text_runs,
    },
    terminal_input::{GridInput, MarkedText},
    theme_adapter::{TerminalPalette, ThemeAdapter, color, length, terminal_paint},
};
use alacritty_terminal::event::WindowSize;
use gpui::{prelude::*, *};
use std::sync::Arc;

pub(crate) struct Grid {
    pub(crate) emulator: SharedEmulator,
    pub(crate) dirty: Coalescer,
    #[cfg(test)]
    pub(crate) painted_input: std::sync::Mutex<Option<(Bounds<Pixels>, bool)>>,
}

impl Grid {
    pub(crate) fn new(emulator: Emulator) -> Arc<Self> {
        Arc::new(Self {
            emulator: SharedEmulator::new(emulator),
            dirty: Coalescer::default(),
            #[cfg(test)]
            painted_input: Default::default(),
        })
    }

    fn prepare(&self, rows: usize, cols: usize) -> (Snapshot, bool) {
        let mut emulator = self.emulator.lock();
        self.dirty.take();
        let resized = emulator.size() != (rows, cols) && emulator.resize(rows, cols);
        (emulator.snapshot(), resized)
    }

    pub(crate) fn view(
        self: &Arc<Self>,
        a: &ThemeAdapter,
        input: Option<GridInput>,
        on_layout: impl Fn(WindowSize, bool) + 'static,
    ) -> impl IntoElement {
        let grid = Arc::clone(self);
        #[cfg(test)]
        let painted = grid.clone();
        let m = &a.scales.metric;
        let typography = Typography::new(a);
        div()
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
                        let (snapshot, resized) = grid.prepare(layout.rows, layout.cols);
                        on_layout(layout.window_size(), resized);
                        (snapshot, layout, typography, input)
                    },
                    move |bounds, (snapshot, layout, typography, input), window, cx| {
                        let cursor =
                            layout.cell_bounds(snapshot.cursor.unwrap_or((layout.rows - 1, 0)));
                        #[cfg(test)]
                        {
                            *painted.painted_input.lock().unwrap() =
                                input.as_ref().map(|input| (cursor, input.marked.is_some()));
                        }
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            paint_grid(snapshot, layout, &typography, window, cx);
                            if let Some(mark) =
                                input.as_ref().and_then(|input| input.marked.as_ref())
                            {
                                paint_mark(mark, cursor, &typography, window, cx);
                            }
                        });
                        if let Some(input) = input {
                            window.handle_input(
                                &input.focus,
                                ElementInputHandler::new(cursor, input.panel),
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            )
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
    typography: &Typography,
    window: &mut Window,
    cx: &mut App,
) {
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
    let line = window
        .text_system()
        .shape_line(text.into(), typography.size, &[run], None);
    window.paint_quad(fill(
        Bounds::new(
            cursor.origin,
            size(line.width.max(cursor.size.width), cursor.size.height),
        ),
        background,
    ));
    line.paint(
        cursor.origin,
        typography.line_height,
        TextAlign::Left,
        None,
        window,
        cx,
    )
    .expect("terminal marked text paint");
    let rule = Bounds::new(
        point(cursor.left(), cursor.bottom() - typography.hairline),
        size(line.width, typography.hairline),
    );
    window.paint_quad(fill(rule, ink));
    window.paint_quad(fill(
        Bounds::new(
            point(cursor.left() + line.x_for_index(caret_index), cursor.top()),
            size(typography.hairline, typography.line_height),
        ),
        caret,
    ));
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
            strikethrough: None,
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
    window: &mut Window,
    cx: &mut App,
) {
    let palette = TerminalPalette::new(&cx.global::<ThemeAdapter>().theme.color);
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
        for mut run in text_runs(row) {
            if !run.style.underline {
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
    if let Some((row, col)) = snapshot.cursor {
        let cell = &snapshot.rows[row][col];
        let origin = layout.cell_origin(row, col);
        let width = layout.cell_width * if cell.wide { 2. } else { 1. };
        window.paint_quad(fill(
            Bounds::new(origin, size(width, layout.line_height)),
            color(palette.cursor),
        ));
        if cell.text != ' ' || cell.suffix.is_some() {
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
