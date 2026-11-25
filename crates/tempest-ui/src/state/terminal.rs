//! Terminal emulation and output delivery shared by the dock consoles.

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Point, Side},
    selection::{Selection, SelectionType},
    sync::FairMutex,
    term::{self, Config, Osc52, TermMode, cell::Flags},
    vte::ansi::{ClearMode, Color, CursorShape, Handler, NamedColor, Processor, Rgb},
};
use std::{
    borrow::Cow,
    ops::{DerefMut, Range},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::Instant,
};

pub const SCROLLBACK_LINES: usize = 10_000;
const BATCH_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Pty,
    Stdout,
    Stderr,
}

type ColorReply = Arc<dyn Fn(Rgb) -> String + Send + Sync>;
type SizeReply = Arc<dyn Fn(WindowSize) -> String + Send + Sync>;

pub enum Reply {
    Write(String),
    Color(usize, ColorReply),
    Size(SizeReply),
}

#[derive(Clone, Default)]
struct Listener {
    replies: Arc<Mutex<Vec<Reply>>>,
    title: Arc<Mutex<Option<String>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let reply = match event {
            Event::PtyWrite(text) => Reply::Write(text),
            Event::ColorRequest(index, format) => Reply::Color(index, format),
            Event::TextAreaSizeRequest(format) => Reply::Size(format),
            Event::Title(title) => {
                *self.title.lock().unwrap() = Some(super::label::single_line(&title));
                return;
            }
            Event::ResetTitle => {
                *self.title.lock().unwrap() = None;
                return;
            }
            // OSC 52 is disabled in the terminal and never reaches the OS clipboard.
            _ => return,
        };
        self.replies.lock().unwrap().push(reply);
    }
}

pub struct Emulator {
    term: Term<Listener>,
    listener: Listener,
    processors: [Processor; 3],
    lf_implies_cr: bool,
    after_cr: [bool; 3],
    scene_fed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct GridSize {
    rows: usize,
    cols: usize,
}

impl GridSize {
    fn new(rows: usize, cols: usize) -> Self {
        // These are the terminal library's minimum dimensions.
        Self {
            rows: rows.max(1),
            cols: cols.max(2),
        }
    }
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

impl Emulator {
    pub fn new(rows: usize, cols: usize, lf_implies_cr: bool) -> Self {
        let listener = Listener::default();
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            osc52: Osc52::Disabled,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &GridSize::new(rows, cols), listener.clone()),
            listener,
            processors: Default::default(),
            lf_implies_cr,
            after_cr: [false; 3],
            scene_fed: false,
        }
    }

    pub fn advance(&mut self, stream: Stream, bytes: &[u8]) -> Vec<Reply> {
        let index = stream as usize;
        let bytes = if self.lf_implies_cr {
            // vte dispatches bare LF to linefeed(), which bypasses newline mode.
            with_carriage_returns(bytes, &mut self.after_cr[index])
        } else {
            Cow::Borrowed(bytes)
        };
        self.processors[index].advance(&mut self.term, &bytes);
        self.take_replies(stream)
    }

    fn take_replies(&self, stream: Stream) -> Vec<Reply> {
        let replies = std::mem::take(&mut *self.listener.replies.lock().unwrap());
        if stream == Stream::Pty {
            replies
        } else {
            Vec::new()
        }
    }

    fn sync_deadline(&self) -> Option<Instant> {
        self.processors
            .iter()
            .filter_map(|parser| parser.sync_timeout().sync_timeout())
            .min()
    }

    fn flush_sync(&mut self, through: Option<Instant>) -> (bool, Vec<Reply>) {
        let mut flushed = false;
        let mut replies = Vec::new();
        for stream in [Stream::Pty, Stream::Stdout, Stream::Stderr] {
            let parser = &mut self.processors[stream as usize];
            if parser
                .sync_timeout()
                .sync_timeout()
                .is_some_and(|deadline| through.is_none_or(|now| deadline <= now))
            {
                parser.stop_sync(&mut self.term);
                replies.extend(self.take_replies(stream));
                flushed = true;
            }
        }
        (flushed, replies)
    }

    /// Apply the scene's transcript only once, even when its arrangement is polled.
    pub fn feed_scene_once(&mut self, bytes: &[u8]) {
        if !self.scene_fed {
            self.scene_fed = true;
            self.advance(Stream::Pty, bytes);
        }
    }

    /// Returns whether the effective dimensions changed.
    pub fn resize(&mut self, rows: usize, cols: usize) -> bool {
        let size = GridSize::new(rows, cols);
        if (size.rows, size.cols) == self.size() {
            return false;
        }
        self.term.resize(size);
        true
    }

    pub fn size(&self) -> (usize, usize) {
        (self.term.screen_lines(), self.term.columns())
    }

    pub fn reset(&mut self) {
        self.term.reset_state();
        self.processors = Default::default();
        self.after_cr = [false; 3];
        self.scene_fed = false;
    }

    pub fn scroll(&mut self, lines: i32) {
        let limit = SCROLLBACK_LINES as i32;
        self.term
            .scroll_display(Scroll::Delta(lines.clamp(-limit, limit)));
    }

    pub fn app_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub fn alternate_screen(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn start_selection(&mut self, row: usize, col: usize, trailing: bool) {
        let point = term::viewport_to_point(
            self.term.grid().display_offset(),
            Point::new(row, Column(col)),
        );
        let side = if trailing { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(SelectionType::Simple, point, side));
    }

    pub fn extend_selection(&mut self, row: usize, col: usize, trailing: bool) {
        let point = term::viewport_to_point(
            self.term.grid().display_offset(),
            Point::new(row, Column(col)),
        );
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, if trailing { Side::Right } else { Side::Left });
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn has_selection(&self) -> bool {
        self.term
            .selection
            .as_ref()
            .is_some_and(|selection| selection.to_range(&self.term).is_some())
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string()
    }

    pub fn select_all(&mut self) {
        let top = Point::new(self.term.topmost_line(), Column(0));
        let bottom = Point::new(self.term.bottommost_line(), self.term.last_column());
        let mut selection = Selection::new(SelectionType::Simple, top, Side::Left);
        selection.update(bottom, Side::Right);
        self.term.selection = Some(selection);
    }

    pub fn clear(&mut self) {
        self.term.clear_screen(ClearMode::All);
        self.term.clear_screen(ClearMode::Saved);
        self.term.goto(0, 0);
        self.clear_selection();
    }

    pub fn history_len(&self) -> usize {
        self.term.history_size()
    }

    pub(crate) fn title(&self) -> Arc<Mutex<Option<String>>> {
        self.listener.title.clone()
    }

    pub fn snapshot(&self) -> Snapshot {
        let content = self.term.renderable_content();
        let cols = self.term.columns();
        let mut rows = Vec::with_capacity(self.term.screen_lines());
        for cell in content.display_iter {
            if cell.point.column.0 == 0 {
                rows.push(Vec::with_capacity(cols));
            }
            let mut snapshot = Cell::from(cell.cell);
            snapshot.selected = content.selection.as_ref().is_some_and(|selection| {
                selection.contains_cell(&cell, content.cursor.point, CursorShape::Hidden)
            });
            rows.last_mut().unwrap().push(snapshot);
        }
        let cursor = (content.cursor.shape != CursorShape::Hidden)
            .then(|| term::point_to_viewport(content.display_offset, content.cursor.point))
            .flatten()
            .filter(|point| point.line < rows.len())
            .map(|point| (point.line, point.column.0));
        Snapshot {
            rows,
            cursor,
            cursor_shape: content.cursor.shape,
        }
    }
}

pub fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    let mut bytes = Vec::with_capacity(
        text.len()
            + if bracketed {
                START.len() + END.len()
            } else {
                0
            },
    );
    if bracketed {
        bytes.extend_from_slice(START);
    }
    let mut after_cr = false;
    for byte in text.bytes() {
        if byte != b'\n' || !after_cr {
            bytes.push(if byte == b'\n' { b'\r' } else { byte });
            if bracketed && bytes.ends_with(END) {
                bytes.truncate(bytes.len() - END.len());
            }
        }
        after_cr = byte == b'\r';
    }
    if bracketed {
        bytes.extend_from_slice(END);
    }
    bytes
}

fn with_carriage_returns<'a>(bytes: &'a [u8], after_cr: &mut bool) -> Cow<'a, [u8]> {
    let mut translated = Vec::new();
    let mut start = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' && !*after_cr {
            translated.extend_from_slice(&bytes[start..index]);
            translated.push(b'\r');
            start = index;
        }
        *after_cr = byte == b'\r';
    }
    if translated.is_empty() {
        Cow::Borrowed(bytes)
    } else {
        translated.extend_from_slice(&bytes[start..]);
        Cow::Owned(translated)
    }
}

#[derive(Debug)]
pub struct Snapshot {
    pub rows: Vec<Vec<Cell>>,
    pub cursor: Option<(usize, usize)>,
    pub cursor_shape: CursorShape,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Paint {
    #[default]
    Default,
    Ansi(u8),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl From<Color> for Paint {
    fn from(color: Color) -> Self {
        match color {
            Color::Named(named) if named <= NamedColor::BrightWhite => Self::Ansi(named as u8),
            Color::Named(_) => Self::Default,
            Color::Indexed(index) => Self::Indexed(index),
            Color::Spec(Rgb { r, g, b }) => Self::Rgb(r, g, b),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Cell {
    pub text: char,
    pub suffix: Option<Box<[char]>>,
    pub fg: Paint,
    pub bg: Paint,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub dim: bool,
    pub inverse: bool,
    pub wide: bool,
    pub spacer: bool,
    pub selected: bool,
}

impl From<&term::cell::Cell> for Cell {
    fn from(cell: &term::cell::Cell) -> Self {
        let flags = cell.flags;
        let hidden = flags.contains(Flags::HIDDEN);
        Self {
            text: if hidden || cell.c == '\t' {
                ' '
            } else {
                cell.c
            },
            suffix: cell
                .zerowidth()
                .filter(|suffix| !hidden && !suffix.is_empty())
                .map(Box::from),
            fg: cell.fg.into(),
            bg: cell.bg.into(),
            bold: flags.contains(Flags::BOLD),
            italic: flags.contains(Flags::ITALIC),
            underline: flags.intersects(Flags::ALL_UNDERLINES),
            strikethrough: flags.contains(Flags::STRIKEOUT),
            dim: flags.contains(Flags::DIM),
            inverse: flags.contains(Flags::INVERSE),
            wide: flags.contains(Flags::WIDE_CHAR),
            spacer: flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
            selected: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextStyle {
    pub paint: Paint,
    pub use_default_bg: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub dim: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Run {
    pub start: usize,
    pub text: String,
    pub style: TextStyle,
}

pub fn text_runs(cells: &[Cell]) -> Vec<Run> {
    let mut runs: Vec<Run> = Vec::new();
    let mut can_extend = false;
    for (col, cell) in cells.iter().enumerate() {
        if cell.spacer {
            can_extend = false;
            continue;
        }
        let paint = if cell.inverse { cell.bg } else { cell.fg };
        let style = TextStyle {
            paint,
            use_default_bg: cell.inverse && paint == Paint::Default,
            bold: cell.bold,
            italic: cell.italic,
            underline: cell.underline,
            strikethrough: cell.strikethrough,
            dim: cell.dim,
        };
        let standalone = cell.wide || cell.suffix.is_some();
        let previous = runs
            .last_mut()
            .filter(|run| can_extend && !standalone && run.style == style);
        if let Some(run) = previous {
            run.text.push(cell.text);
        } else {
            let mut text = String::from(cell.text);
            if let Some(suffix) = &cell.suffix {
                text.extend(suffix.iter());
            }
            runs.push(Run {
                start: col,
                text,
                style,
            });
        }
        can_extend = !standalone;
    }
    runs
}

#[derive(Debug, PartialEq, Eq)]
pub struct BackgroundRun {
    pub columns: Range<usize>,
    pub paint: Paint,
    pub use_default_fg: bool,
}

pub fn background_runs(cells: &[Cell]) -> Vec<BackgroundRun> {
    let mut runs: Vec<BackgroundRun> = Vec::new();
    for (col, cell) in cells.iter().enumerate() {
        // A spacer is the second column of the preceding glyph.
        let cell = if cell.spacer && col > 0 && cells[col - 1].wide {
            &cells[col - 1]
        } else {
            cell
        };
        let paint = if cell.inverse { cell.fg } else { cell.bg };
        let use_default_fg = cell.inverse && paint == Paint::Default;
        if let Some(last) = runs
            .last_mut()
            .filter(|last| last.paint == paint && last.use_default_fg == use_default_fg)
        {
            last.columns.end += 1;
        } else {
            runs.push(BackgroundRun {
                columns: col..col + 1,
                paint,
                use_default_fg,
            });
        }
    }
    runs
}

#[derive(Default)]
pub struct Coalescer(AtomicBool);

impl Coalescer {
    pub fn mark(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

pub enum Chunk<Status> {
    Output(Stream, Vec<u8>),
    Exited(Status),
}

pub enum Receive {
    Wait(Option<Instant>),
    Ready,
}

impl Receive {
    pub fn read<T>(&self, receiver: &Receiver<T>) -> Result<T, RecvTimeoutError> {
        match *self {
            Self::Wait(Some(deadline)) => {
                receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            }
            Self::Wait(None) => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Self::Ready => receiver.try_recv().map_err(|error| match error {
                TryRecvError::Empty => RecvTimeoutError::Timeout,
                TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            }),
        }
    }
}

pub struct SharedEmulator {
    emulator: FairMutex<Emulator>,
    painters: Mutex<usize>,
    painted: Condvar,
}

impl SharedEmulator {
    pub fn new(emulator: Emulator) -> Self {
        Self {
            emulator: FairMutex::new(emulator),
            painters: Mutex::new(0),
            painted: Condvar::new(),
        }
    }

    pub fn lock(&self) -> impl DerefMut<Target = Emulator> + '_ {
        *self.painters.lock().unwrap() += 1;
        let emulator = self.emulator.lock();
        *self.painters.lock().unwrap() -= 1;
        self.painted.notify_one();
        emulator
    }

    fn lock_for_drain(&self) -> impl DerefMut<Target = Emulator> + '_ {
        // FairMutex's lease alone does not reserve the data lock against a
        // drain which repeatedly acquires it with lock_unfair.
        drop(
            self.painted
                .wait_while(self.painters.lock().unwrap(), |count| *count > 0)
                .unwrap(),
        );
        self.emulator.lock_unfair()
    }

    #[cfg(test)]
    pub(crate) fn painter_waiting(&self) -> bool {
        *self.painters.lock().unwrap() > 0
    }
}

/// Wait outside the emulator lock, then parse up to one batch of ready bytes.
/// Give waiting painters priority over another batch.
/// The reply sink runs outside the lock and feeds the session's input FIFO.
pub fn drain<Status>(
    mut source: impl FnMut(Receive) -> Result<Chunk<Status>, RecvTimeoutError>,
    emulator: &SharedEmulator,
    dirty: &Coalescer,
    wake: impl Fn(),
    mut reply: impl FnMut(Reply),
    on_exit: impl FnOnce(Status),
) {
    let mut pending = None;
    let mut offset = 0;
    let mut sync_deadline = None;
    let mut publish = |needs_wake, replies| {
        if needs_wake {
            wake();
        }
        for event in replies {
            reply(event);
        }
    };
    let flush = |through| {
        let mut emulator = emulator.lock_for_drain();
        let (flushed, replies) = emulator.flush_sync(through);
        (flushed && dirty.mark(), replies, emulator.sync_deadline())
    };
    let status = loop {
        let now = Instant::now();
        if sync_deadline.is_some_and(|deadline| deadline <= now) {
            let (needs_wake, replies, deadline) = flush(Some(now));
            publish(needs_wake, replies);
            sync_deadline = deadline;
        }
        let next = pending
            .take()
            .map_or_else(|| source(Receive::Wait(sync_deadline)), Ok);
        let (mut stream, mut bytes) = match next {
            Ok(Chunk::Output(stream, bytes)) => (stream, bytes),
            Ok(Chunk::Exited(status)) => break Some(status),
            Err(RecvTimeoutError::Disconnected) => break None,
            Err(RecvTimeoutError::Timeout) => continue,
        };
        let mut replies = Vec::new();
        let needs_wake = {
            let mut emulator = emulator.lock_for_drain();
            let mut budget = BATCH_BYTES;
            loop {
                let count = (bytes.len() - offset).min(budget);
                let end = offset + count;
                replies.extend(emulator.advance(stream, &bytes[offset..end]));
                budget -= count;
                if end < bytes.len() {
                    pending = Some(Chunk::Output(stream, bytes));
                    offset = end;
                    break;
                }
                offset = 0;
                if budget == 0 {
                    break;
                }
                match source(Receive::Ready) {
                    Ok(Chunk::Output(next_stream, next_bytes)) => {
                        stream = next_stream;
                        bytes = next_bytes;
                    }
                    next => {
                        pending = next.ok();
                        break;
                    }
                }
            }
            sync_deadline = emulator.sync_deadline();
            dirty.mark()
        };
        publish(needs_wake, replies);
    };
    let (needs_wake, replies, _) = flush(None);
    publish(needs_wake, replies);
    if let Some(status) = status {
        on_exit(status);
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
