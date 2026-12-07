use super::{Grid, GridLayout};
use crate::{
    state::{
        terminal::{Chunk, Emulator, Receive, Stream, drain},
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, length, register_fonts, resolve_terminal_reply},
};
use gpui::{
    AnyWindowHandle, Bounds, Context, Point, TestAppContext, Window, WindowHandle, div, prelude::*,
    size,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);

struct GridView {
    grid: Arc<Grid>,
    paints: Rc<Cell<usize>>,
    resizes: Rc<Cell<usize>>,
}

impl Render for GridView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let paints = self.paints.clone();
        let resizes = self.resizes.clone();
        div().flex().flex_col().size_full().child(self.grid.view(
            cx.global::<ThemeAdapter>(),
            None,
            move |_, resized| {
                paints.set(paints.get() + 1);
                resizes.set(resizes.get() + usize::from(resized));
            },
        ))
    }
}

fn draw(cx: &mut TestAppContext, window: WindowHandle<GridView>) {
    AnyWindowHandle::from(window)
        .update(cx, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
}

#[gpui::test]
fn sgr_nine_paints_a_strikethrough(cx: &mut TestAppContext) {
    cx.update(|app| {
        register_fonts(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    let mut emulator = Emulator::new(2, 8, true);
    emulator.advance(Stream::Stdout, b"\x1b[9mhit\x1b[29m plain");
    let window = cx.add_window(|_, _| GridView {
        grid: Grid::new(emulator),
        paints: Rc::default(),
        resizes: Rc::default(),
    });
    draw(cx, window);
    window
        .update(cx, |_, window, _| {
            let lines = window.painted_underlines();
            assert_eq!(
                lines.len(),
                1,
                "SGR 9 must paint one strike across the styled span"
            );
        })
        .unwrap();
}

#[gpui::test]
fn four_mebibytes_through_the_drain_path_keep_wakes_bounded_by_frames(cx: &mut TestAppContext) {
    cx.update(|app| {
        register_fonts(app);
        app.set_global(ThemeAdapter::new(Appearance::Dark));
    });
    let grid = Grid::new(Emulator::new(2, 8, true));
    let paints = Rc::new(Cell::new(0));
    let resizes = Rc::new(Cell::new(0));
    let window = cx.add_window(|_, _| GridView {
        grid: grid.clone(),
        paints: paints.clone(),
        resizes: resizes.clone(),
    });
    draw(cx, window);
    assert_eq!(resizes.get(), 1);
    let before = paints.get();
    let (input, output) = mpsc::channel();
    let (progress, parsed) = mpsc::channel();
    let (wake, wakes) = mpsc::channel();
    let worker_grid = grid.clone();
    let worker = thread::spawn(move || {
        let mut started = false;
        drain(
            |receive| {
                if matches!(receive, Receive::Ready) {
                    return Err(mpsc::RecvTimeoutError::Timeout);
                }
                if started {
                    progress.send(()).unwrap();
                }
                let bytes = output.recv_timeout(TIMEOUT)?;
                started = true;
                Ok(Chunk::<()>::Output(Stream::Stdout, bytes))
            },
            &worker_grid.emulator,
            &worker_grid.dirty,
            || wake.send(()).unwrap(),
            |_| panic!("pipe replies are discarded"),
            |_| {},
        );
    });
    let draws = 32;
    for _ in 0..draws {
        input.send(b"y\n".repeat(64 * 1024)).unwrap();
        parsed.recv_timeout(TIMEOUT).unwrap();
        draw(cx, window);
    }
    input
        .send(b"\x1b[31mred\x1b[0m\n\x1b[38;5;123mindexed\x1b[0m\n".to_vec())
        .unwrap();
    parsed.recv_timeout(TIMEOUT).unwrap();
    drop(input);
    worker.join().unwrap();
    assert_eq!(paints.get() - before, draws);
    assert_eq!(resizes.get(), 1);
    let wakes = wakes.try_iter().count();
    assert!(
        (2..=draws + 1).contains(&wakes),
        "{wakes} wakes for {draws} draws"
    );
    assert_eq!(
        grid.emulator.lock().history_len(),
        crate::state::terminal::SCROLLBACK_LINES
    );
}

#[gpui::test]
fn the_painter_gets_the_lock_within_one_chunk_while_draining_a_flood(_: &mut TestAppContext) {
    let grid = Grid::new(Emulator::new(2, 8, false));
    let (started, ready) = mpsc::channel();
    let worker_grid = grid.clone();
    let worker = thread::spawn(move || {
        let mut count = 0;
        drain(
            |receive| {
                if count == 1 && matches!(receive, Receive::Ready) {
                    started.send(()).unwrap();
                    let deadline = Instant::now() + TIMEOUT;
                    while !worker_grid.emulator.painter_waiting() {
                        assert!(
                            Instant::now() < deadline,
                            "the painter did not request the lock"
                        );
                        thread::yield_now();
                    }
                    return Err(mpsc::RecvTimeoutError::Timeout);
                }
                count += 1;
                Ok(match count {
                    1 => Chunk::Output(Stream::Pty, b"\x1b[H1".to_vec()),
                    2..=32 => Chunk::Output(Stream::Pty, b"\x1b[H2".repeat(16 * 1024)),
                    _ => Chunk::Exited(()),
                })
            },
            &worker_grid.emulator,
            &worker_grid.dirty,
            || {},
            |_| {},
            |_| {},
        );
    });
    ready.recv_timeout(TIMEOUT).unwrap();
    let (snapshot, _) = grid.prepare(2, 8);
    assert_eq!(snapshot.rows[0][0].text, '1');
    worker.join().unwrap();
    assert_eq!(grid.emulator.lock().snapshot().rows[0][0].text, '2');
}

#[test]
fn display_queries_use_the_grid_dimensions_and_current_theme() {
    let layout = GridLayout::new(
        Bounds::new(Point::default(), size(length(160.), length(64.))),
        length(8.),
        length(16.),
    );
    assert_eq!((layout.rows, layout.cols), (4, 20));
    for appearance in [Appearance::Dark, Appearance::Light] {
        let theme = ThemeAdapter::new(appearance);
        let colors = &theme.theme.color;
        let mut emulator = Emulator::new(layout.rows, layout.cols, false);
        let replies = emulator.advance(Stream::Pty, b"\x1b]11;?\x07\x1b[14t");
        let replies: Vec<_> = replies
            .into_iter()
            .filter_map(|reply| resolve_terminal_reply(reply, colors, layout.window_size()))
            .collect();
        let crate::state::theme::Color([r, g, b, _]) = colors.surface_editor;
        assert_eq!(
            replies,
            [
                format!("\x1b]11;rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x07"),
                "\x1b[4;64;160t".to_owned()
            ],
        );
    }
}
