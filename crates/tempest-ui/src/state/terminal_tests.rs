use super::*;
use std::{sync::mpsc, thread, time::Duration};

#[test]
fn a_drag_selects_across_wrapped_lines() {
    let mut emulator = Emulator::new(3, 6, false);
    pty(&mut emulator, b"abcdefghij\r\nnext");
    emulator.start_selection(0, 2, false);
    emulator.extend_selection(1, 2, true);
    assert_eq!(emulator.selected_text().as_deref(), Some("cdefghi"));
    let snapshot = emulator.snapshot();
    assert!(!snapshot.rows[0][1].selected);
    assert!(snapshot.rows[0][2].selected && snapshot.rows[1][2].selected);
    assert!(!snapshot.rows[1][3].selected);
}

#[test]
fn select_all_covers_scrollback() {
    let mut emulator = Emulator::new(2, 12, false);
    pty(&mut emulator, b"first\r\nsecond\r\nthird");
    assert_eq!(emulator.history_len(), 1);
    emulator.select_all();
    assert_eq!(
        emulator.selected_text().as_deref(),
        Some("first\nsecond\nthird")
    );
}

#[test]
fn clear_empties_the_screen_and_scrollback() {
    let mut emulator = Emulator::new(2, 12, false);
    pty(&mut emulator, b"first\r\nsecond\r\nthird\x1b[?2004h");
    emulator.select_all();
    emulator.clear();
    assert_eq!(emulator.history_len(), 0);
    assert!(
        emulator
            .snapshot()
            .rows
            .iter()
            .flatten()
            .all(|cell| cell.text == ' ' && !cell.selected)
    );
    assert_eq!(emulator.selected_text(), None);
    assert!(emulator.bracketed_paste());
}

#[test]
fn paste_is_wrapped_only_in_bracketed_mode() {
    assert_eq!(paste_bytes("a\nb\r\nc\rd", false), b"a\rb\rc\rd");
    assert_eq!(
        paste_bytes("a\nb\r\nc\rd", true),
        b"\x1b[200~a\rb\rc\rd\x1b[201~"
    );
}

#[test]
fn paste_cannot_end_bracketed_mode_early() {
    assert_eq!(
        paste_bytes("one\x1b[201~two\x1b[20\x1b[201~1~three\nfour", true),
        b"\x1b[200~onetwothree\rfour\x1b[201~"
    );
}

fn pty(emulator: &mut Emulator, bytes: &[u8]) -> Vec<Reply> {
    emulator.advance(Stream::Pty, bytes)
}

fn row(snapshot: &Snapshot, index: usize) -> String {
    snapshot.rows[index].iter().map(|cell| cell.text).collect()
}

#[test]
fn sgr_colours_and_attributes_reach_the_snapshot() {
    let mut emulator = Emulator::new(2, 16, false);
    pty(
        &mut emulator,
        b"\x1b[1;2;3;4;7;91;44mX\x1b[0;38;2;1;2;3;48;5;200mY",
    );
    let snapshot = emulator.snapshot();
    let x = &snapshot.rows[0][0];
    assert_eq!(x.text, 'X');
    assert_eq!((x.fg, x.bg), (Paint::Ansi(9), Paint::Ansi(4)));
    assert!(x.bold && x.dim && x.italic && x.underline && x.inverse);
    let y = &snapshot.rows[0][1];
    assert_eq!((y.fg, y.bg), (Paint::Rgb(1, 2, 3), Paint::Indexed(200)));
    assert!(!(y.bold || y.dim || y.italic || y.underline || y.inverse));
}

#[test]
fn carriage_return_and_cursor_up_redraw_in_place() {
    let mut emulator = Emulator::new(3, 8, false);
    pty(&mut emulator, b"first\r\nsecond\rSED\x1b[A\rONE");
    let snapshot = emulator.snapshot();
    assert_eq!(row(&snapshot, 0), "ONEst   ");
    assert_eq!(row(&snapshot, 1), "SEDond  ");
    assert_eq!(snapshot.cursor, Some((0, 3)));
    pty(&mut emulator, b"\x1b[?25l");
    let hidden = emulator.snapshot();
    assert_eq!(hidden.cursor, Some((0, 3)));
    assert_eq!(hidden.cursor_shape, CursorShape::Hidden);
}

#[test]
fn scrollback_never_exceeds_ten_thousand_lines() {
    let mut emulator = Emulator::new(2, 8, false);
    pty(&mut emulator, &b"a\r\n".repeat(SCROLLBACK_LINES));
    pty(&mut emulator, b"recent\r\n");
    assert_eq!(emulator.history_len(), SCROLLBACK_LINES);
    let bottom = emulator.snapshot();
    assert_eq!(row(&bottom, 0).trim_end(), "recent");
    emulator.scroll(i32::MAX);
    emulator.scroll(i32::MAX);
    let history = emulator.snapshot();
    assert_eq!(history.rows.len(), 2);
    assert_eq!(row(&history, 0).trim_end(), "a");
    assert_eq!(history.cursor, None);
    emulator.scroll(i32::MIN);
    assert_eq!(row(&emulator.snapshot(), 0).trim_end(), "recent");
}

#[test]
fn four_mebibytes_of_output_complete_with_capped_scrollback() {
    let (done, result) = mpsc::channel();
    let worker = thread::spawn(move || {
        let emulator = Emulator::new(24, 80, true);
        let blocks = (0..64).map(|_| Chunk::Output(Stream::Stdout, b"y\n".repeat(32 * 1024)));
        let mixed =
            b"\x1b[1;31merror\x1b[0m \x1b[38;5;123mindexed\x1b[0m \x1b[38;2;20;40;60mRGB\x1b[0m\n";
        let mut chunks = blocks.chain([
            Chunk::Output(Stream::Stderr, mixed.repeat(8)),
            Chunk::Exited(()),
        ]);
        let emulator = SharedEmulator::new(emulator);
        drain(
            |_| chunks.next().ok_or(RecvTimeoutError::Disconnected),
            &emulator,
            &Coalescer::default(),
            || {},
            |_| panic!("pipe output has no reply sink"),
            |_| {
                let emulator = emulator.lock();
                let snapshot = emulator.snapshot();
                let tail = row(&snapshot, 22);
                done.send((emulator.history_len(), tail)).unwrap();
            },
        );
    });
    let (history, tail) = result
        .recv_timeout(Duration::from_secs(120))
        .expect("4 MiB drain completed");
    worker.join().unwrap();
    assert_eq!(history, SCROLLBACK_LINES);
    assert_eq!(tail.trim_end(), "error indexed RGB");
}

#[test]
fn resize_reflows_wrapped_lines() {
    let mut emulator = Emulator::new(3, 5, false);
    pty(&mut emulator, b"abcdefgh");
    assert_eq!(row(&emulator.snapshot(), 1), "fgh  ");
    assert!(!emulator.resize(3, 5));
    assert!(emulator.resize(3, 10));
    let snapshot = emulator.snapshot();
    assert_eq!(row(&snapshot, 0), "abcdefgh  ");
    assert_eq!(snapshot.cursor, Some((0, 8)));
}

#[test]
fn the_alternate_screen_leaves_scrollback_untouched() {
    let mut emulator = Emulator::new(2, 10, false);
    pty(&mut emulator, b"one\r\ntwo\r\nthree");
    let history = emulator.history_len();
    assert_eq!(history, 1);
    pty(&mut emulator, b"\x1b[?1049hfour\r\nfive\r\nsix");
    assert!(emulator.alternate_screen());
    assert_eq!(emulator.history_len(), 0);
    pty(&mut emulator, b"\x1b[?1049l");
    assert!(!emulator.alternate_screen());
    assert_eq!(emulator.history_len(), history);
    assert_eq!(row(&emulator.snapshot(), 1).trim_end(), "three");
}

#[test]
fn vietnamese_combining_marks_stay_on_their_base_cell() {
    let mut emulator = Emulator::new(1, 8, false);
    pty(&mut emulator, "tie\u{302}\u{301}ng".as_bytes());
    let snapshot = emulator.snapshot();
    assert_eq!(row(&snapshot, 0), "tieng   ");
    assert_eq!(
        snapshot.rows[0][2].suffix.as_deref(),
        Some(&['\u{302}', '\u{301}'][..])
    );
    assert_eq!(snapshot.cursor, Some((0, 5)));
}

#[test]
fn wide_cells_occupy_two_columns() {
    let mut emulator = Emulator::new(1, 8, false);
    pty(&mut emulator, "a界b".as_bytes());
    let snapshot = emulator.snapshot();
    assert!(snapshot.rows[0][1].wide);
    assert!(snapshot.rows[0][2].spacer);
    assert_eq!(snapshot.rows[0][3].text, 'b');
    assert_eq!(snapshot.cursor, Some((0, 4)));
}

#[test]
fn text_runs_split_on_style_wide_and_combining_cells() {
    let mut emulator = Emulator::new(1, 16, false);
    pty(&mut emulator, "ab\x1b[31mc界e\u{301}fg\x1b[0mhi".as_bytes());
    let snapshot = emulator.snapshot();
    let runs = text_runs(&snapshot.rows[0][..10]);
    let positions: Vec<_> = runs
        .iter()
        .map(|run| (run.start, run.text.as_str()))
        .collect();
    assert_eq!(
        positions,
        [
            (0, "ab"),
            (2, "c"),
            (3, "界"),
            (5, "e\u{301}"),
            (6, "fg"),
            (8, "hi")
        ]
    );
}

#[test]
fn background_runs_merge_identical_neighbours() {
    let mut emulator = Emulator::new(1, 8, false);
    pty(&mut emulator, "a\x1b[41mb界\x1b[0mc\x1b[7mde".as_bytes());
    let snapshot = emulator.snapshot();
    let runs = background_runs(&snapshot.rows[0]);
    assert_eq!(
        runs.iter()
            .map(|run| (run.columns.clone(), run.paint, run.use_default_fg))
            .collect::<Vec<_>>(),
        [
            (0..1, Paint::Default, false),
            (1..4, Paint::Ansi(1), false),
            (4..5, Paint::Default, false),
            (5..7, Paint::Default, true),
            (7..8, Paint::Default, false),
        ],
    );
}

#[test]
fn bare_line_feeds_return_to_column_zero_when_lf_implies_cr() {
    let mut emulator = Emulator::new(3, 8, true);
    for reset in [false, true] {
        if reset {
            emulator.reset();
        }
        emulator.advance(Stream::Stdout, b"one\r");
        emulator.advance(Stream::Stdout, b"\ntwo\nthree");
        let snapshot = emulator.snapshot();
        assert_eq!(row(&snapshot, 0), "one     ");
        assert_eq!(row(&snapshot, 1), "two     ");
        assert_eq!(row(&snapshot, 2), "three   ");
    }
    let mut emulator = Emulator::new(2, 8, false);
    pty(&mut emulator, b"one\ntwo");
    assert_eq!(row(&emulator.snapshot(), 1), "   two  ");
}

#[test]
fn an_escape_sequence_split_across_a_stdout_and_a_stderr_chunk_renders_correctly() {
    let mut emulator = Emulator::new(2, 8, true);
    emulator.advance(Stream::Stdout, b"\x1b[3");
    emulator.advance(Stream::Stderr, b"err\n");
    emulator.advance(Stream::Stdout, b"1mred");
    let snapshot = emulator.snapshot();
    assert_eq!(row(&snapshot, 0), "err     ");
    assert_eq!(snapshot.rows[0][0].fg, Paint::Default);
    assert_eq!(row(&snapshot, 1), "red     ");
    assert_eq!(snapshot.rows[1][0].fg, Paint::Ansi(1));
}

#[test]
fn a_cursor_position_query_produces_a_reply() {
    let mut emulator = Emulator::new(4, 20, false);
    let replies = pty(&mut emulator, b"\x1b[2;6H\x1b[6n");
    assert!(matches!(replies.as_slice(), [Reply::Write(bytes)] if bytes == "\x1b[2;6R"));
    let replies = emulator.advance(Stream::Stdout, b"\x1b[6n");
    assert!(replies.is_empty());
    assert!(pty(&mut emulator, b"x").is_empty());
}

#[test]
fn an_osc52_clipboard_read_produces_no_reply() {
    let mut emulator = Emulator::new(4, 20, false);
    assert!(pty(&mut emulator, b"\x1b]52;c;?\x07\x1b]52;c;dGVzdA==\x07").is_empty());
}

#[test]
fn colour_and_size_queries_preserve_reply_order() {
    let mut emulator = Emulator::new(4, 20, false);
    let replies = pty(&mut emulator, b"\x1b[c\x1b]11;?\x07\x1b[14t\x1b[18t");
    let [
        Reply::Write(da),
        Reply::Color(index, color),
        Reply::Size(size),
        Reply::Write(chars),
    ] = replies.as_slice()
    else {
        panic!("expected DA, OSC 11 and two size replies");
    };
    assert!(da.starts_with("\x1b[?"));
    assert_eq!(*index, NamedColor::Background as usize);
    assert_eq!(
        color(Rgb { r: 1, g: 2, b: 3 }),
        "\x1b]11;rgb:0101/0202/0303\x07"
    );
    assert_eq!(
        size(WindowSize {
            num_lines: 4,
            num_cols: 20,
            cell_width: 8,
            cell_height: 16
        }),
        "\x1b[4;64;160t"
    );
    assert_eq!(chars, "\x1b[8;4;20t");
}

#[test]
fn reset_clears_application_cursor_bracketed_paste_and_partial_sequences() {
    let mut emulator = Emulator::new(4, 20, false);
    pty(&mut emulator, b"\x1b[?1h\x1b[?2004h\x1b[");
    assert!(emulator.app_cursor() && emulator.bracketed_paste());
    emulator.reset();
    assert!(!emulator.app_cursor() && !emulator.bracketed_paste());
    pty(&mut emulator, b"3m");
    assert!(row(&emulator.snapshot(), 0).starts_with("3m"));
}

#[test]
fn a_scene_feed_is_applied_once() {
    let mut emulator = Emulator::new(3, 16, false);
    emulator.feed_scene_once(b"fixed transcript\r\n");
    emulator.feed_scene_once(b"fixed transcript\r\n");
    let snapshot = emulator.snapshot();
    assert_eq!(row(&snapshot, 0), "fixed transcript");
    assert_eq!(row(&snapshot, 1).trim_end(), "");
    assert_eq!(snapshot.cursor, Some((1, 0)));
}

#[test]
fn a_burst_of_chunks_requests_one_wake_until_the_next_paint() {
    let dirty = Coalescer::default();
    assert!(!dirty.take());
    assert!(dirty.mark());
    for _ in 0..100 {
        assert!(!dirty.mark());
    }
    assert!(dirty.take());
    assert!(!dirty.take());
    assert!(dirty.mark());
}

#[test]
fn the_drain_loop_wakes_once_per_paint_not_per_chunk() {
    let emulator = SharedEmulator::new(Emulator::new(4, 8, false));
    let dirty = Coalescer::default();
    let (painted, resume) = mpsc::channel();
    let (waiting, ready) = mpsc::channel();
    let (wake, wakes) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    thread::scope(|scope| {
        let emulator = &emulator;
        let dirty = &dirty;
        scope.spawn(move || {
            let mut chunks = 0;
            drain(
                |receive| {
                    if matches!(receive, Receive::Ready) {
                        return Err(RecvTimeoutError::Timeout);
                    }
                    if chunks == 2 {
                        waiting.send(()).unwrap();
                        resume.recv_timeout(timeout).unwrap();
                    }
                    chunks += 1;
                    (chunks <= 4)
                        .then(|| Chunk::<()>::Output(Stream::Pty, b"x".to_vec()))
                        .ok_or(RecvTimeoutError::Disconnected)
                },
                emulator,
                dirty,
                || wake.send(()).unwrap(),
                |_| {},
                |_| panic!("no exit status was sent"),
            );
        });
        ready.recv_timeout(timeout).unwrap();
        wakes.recv_timeout(timeout).unwrap();
        assert!(dirty.take());
        painted.send(()).unwrap();
        wakes.recv_timeout(timeout).unwrap();
    });
    assert_eq!(wakes.try_iter().count(), 0);
    assert_eq!(row(&emulator.lock().snapshot(), 0), "xxxx    ");
}

#[test]
fn the_drain_loop_reports_the_exit_status_last() {
    let emulator = SharedEmulator::new(Emulator::new(4, 8, false));
    let dirty = Coalescer::default();
    let events = Mutex::new(Vec::new());
    let mut chunks = [
        Chunk::Output(Stream::Pty, b"done\x1b[6n".to_vec()),
        Chunk::Exited(7),
    ]
    .into_iter();
    drain(
        |_| chunks.next().ok_or(RecvTimeoutError::Disconnected),
        &emulator,
        &dirty,
        || events.lock().unwrap().push("wake"),
        |reply| {
            assert!(matches!(reply, Reply::Write(bytes) if bytes == "\x1b[1;5R"));
            events.lock().unwrap().push("reply");
        },
        |status| {
            assert_eq!(status, 7);
            assert!(row(&emulator.lock().snapshot(), 0).starts_with("done"));
            events.lock().unwrap().push("exit");
        },
    );
    assert_eq!(events.into_inner().unwrap(), ["wake", "reply", "exit"]);
}

#[test]
fn interrupted_sync_becomes_visible_while_the_source_is_idle() {
    let emulator = SharedEmulator::new(Emulator::new(4, 16, false));
    let dirty = Coalescer::default();
    let (input, chunks) = mpsc::channel::<Chunk<()>>();
    let (wake, wakes) = mpsc::channel();
    input
        .send(Chunk::Output(Stream::Pty, b"\x1b[?2026hsentinel".to_vec()))
        .unwrap();
    let visible = thread::scope(|scope| {
        let emulator = &emulator;
        let dirty = &dirty;
        scope.spawn(move || {
            drain(
                |receive| receive.read(&chunks),
                emulator,
                dirty,
                || {
                    dirty.take();
                    if row(&emulator.lock().snapshot(), 0).starts_with("sentinel") {
                        let _ = wake.send(());
                    }
                },
                |_| {},
                |_| {},
            );
        });
        let visible = wakes.recv_timeout(Duration::from_secs(2));
        drop(input);
        visible
    });
    assert_eq!(
        visible,
        Ok(()),
        "idle sync deadline did not publish sentinel"
    );
}

#[test]
fn output_is_visible_before_reporting_exit_during_interrupted_sync() {
    let emulator = SharedEmulator::new(Emulator::new(4, 16, true));
    let mut chunks = [
        Chunk::Output(Stream::Stdout, b"\x1b[?2026hfinal output".to_vec()),
        Chunk::Exited(7),
    ]
    .into_iter();
    drain(
        |_| chunks.next().ok_or(RecvTimeoutError::Disconnected),
        &emulator,
        &Coalescer::default(),
        || {},
        |_| {},
        |status| {
            assert_eq!(status, 7);
            assert_eq!(
                row(&emulator.lock().snapshot(), 0).trim_end(),
                "final output"
            );
        },
    );
}

#[test]
fn closed_source_flushes_interrupted_sync() {
    let emulator = SharedEmulator::new(Emulator::new(4, 16, true));
    let mut chunk = Some(Chunk::<()>::Output(
        Stream::Stderr,
        b"\x1b[?2026hfinal output".to_vec(),
    ));
    drain(
        |_| chunk.take().ok_or(RecvTimeoutError::Disconnected),
        &emulator,
        &Coalescer::default(),
        || {},
        |_| {},
        |_| panic!("source closed without an exit status"),
    );
    assert_eq!(
        row(&emulator.lock().snapshot(), 0).trim_end(),
        "final output"
    );
}
