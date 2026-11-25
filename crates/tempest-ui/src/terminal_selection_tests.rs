use super::{FOREGROUND_JOB, Fixture, input::TextFixture, wait};
use crate::{
    actions,
    state::{focus::FocusRegion, terminal::Stream},
};
use gpui::{
    AnyWindowHandle, ClipboardItem, Modifiers, MouseButton, MouseMoveEvent, ScrollDelta,
    ScrollEvent, TestAppContext, VisualTestContext, point,
};
use std::{cell::Cell, fs, rc::Rc};

#[gpui::test]
fn read_only_consoles_scroll_select_and_copy(cx: &mut TestAppContext) {
    use crate::state::scenes::Step;

    let f = TextFixture::new(cx);
    for step in [Step::RunRunning, Step::Services] {
        let owner = f.workbench.view(cx);
        f.workbench
            .window
            .update(cx, |_, window, cx| {
                owner.update(cx, |view, cx| {
                    assert!(view.arrange_run_scene(step, window, cx));
                });
            })
            .unwrap();
        f.workbench.draw(cx);
        let grid = owner.read_with(cx, |view, _| {
            let run = if step == Step::Services {
                view.selected_service().unwrap()
            } else {
                view.runs.model.current().unwrap()
            };
            view.runs.consoles[&run.id].grid.clone()
        });
        {
            let mut emulator = grid.emulator.lock();
            let (rows, _) = emulator.size();
            emulator.reset();
            emulator.advance(
                Stream::Stdout,
                format!("TOP{}", "\r\nnew".repeat(rows + 1)).as_bytes(),
            );
        }
        let first = || grid.emulator.lock().snapshot().rows[0][0].text;
        assert_eq!(first(), 'n');
        let mut visual = VisualTestContext::from_window(f.workbench.window.into(), cx);
        let bounds = visual.debug_bounds("terminal-grid").unwrap();
        visual.simulate_event(ScrollEvent {
            position: bounds.center(),
            delta: ScrollDelta::Lines(point(0., 2.)),
            ..Default::default()
        });
        assert_eq!(first(), 'T', "{step:?} wheel did not reach scrollback");
        for (key, row) in [
            ("end", 'n'),
            ("pageup", 'T'),
            ("pagedown", 'n'),
            ("home", 'T'),
        ] {
            assert!(!f.propagates(key, cx), "{key}");
            assert_eq!(first(), row, "{key}");
        }
        let inset = cx.read(|app| {
            crate::theme_adapter::length(
                app.global::<crate::theme_adapter::ThemeAdapter>()
                    .scales
                    .border
                    .hairline,
            )
        });
        let start = bounds.origin + point(inset, inset);
        let end = point(bounds.right() - inset, start.y);
        let modifiers = Modifiers::default();
        visual.simulate_mouse_down(start, MouseButton::Left, modifiers);
        visual.simulate_mouse_move(end, MouseButton::Left, modifiers);
        visual.simulate_mouse_up(end, MouseButton::Left, modifiers);
        write_clipboard("before", cx);
        assert!(!f.propagates("cmd-c", cx));
        assert_eq!(clipboard(cx).unwrap().trim(), "TOP", "{step:?}");
    }
}

#[gpui::test]
fn non_terminal_dock_clipboard_never_routes_to_terminal_or_editor(cx: &mut TestAppContext) {
    use crate::state::{actions::ActionId, keymap::CONTEXT_DEFAULTS};

    let f = TextFixture::new(cx);
    open_editor(&f.workbench, cx);
    f.workbench.keys("cmd-a cmd-4", cx);
    write_clipboard("clipboard", cx);
    assert!(!f.propagates("cmd-v", cx));
    assert!(f.bytes().is_empty());
    f.workbench.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "editor sentinel"
        );
    });
    let wrong_context: Vec<_> = CONTEXT_DEFAULTS
        .iter()
        .filter(|&&(id, _, context)| {
            context == "Dock"
                && matches!(
                    id,
                    ActionId::TerminalCopy | ActionId::TerminalPaste | ActionId::TerminalSelectAll
                )
        })
        .map(|row| row.0)
        .collect();
    assert!(
        wrong_context.is_empty(),
        "Dock binds terminal clipboard actions: {wrong_context:?}"
    );
}

fn focus_editor(f: &Fixture, cx: &mut TestAppContext) {
    let workbench = f.view(cx);
    AnyWindowHandle::from(f.window)
        .update(cx, |_, window, cx| {
            workbench.update(cx, |view, cx| {
                view.focus_region(FocusRegion::Editor, window, cx);
            });
        })
        .unwrap();
    f.draw(cx);
}

fn open_editor(f: &Fixture, cx: &mut TestAppContext) {
    let path = f.project.join("editor.txt");
    fs::write(&path, "editor sentinel").unwrap();
    f.view(cx)
        .update(cx, |view, cx| view.open_document(path.clone(), cx));
    wait(cx, |cx| {
        f.view(cx).read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.buffer.is_some())
        })
    });
    focus_editor(f, cx);
}

fn clipboard(cx: &TestAppContext) -> Option<String> {
    cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
}

fn write_clipboard(text: &str, cx: &TestAppContext) {
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(text.into())));
}

#[gpui::test]
fn command_c_copies_the_terminal_selection_not_the_editor_selection(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    open_editor(&f.workbench, cx);
    f.workbench.keys("cmd-a cmd-c", cx);
    assert_eq!(clipboard(cx).as_deref(), Some("editor sentinel"));
    f.workbench.open(cx);
    f.workbench.draw(cx);
    let grid = f.workbench.grid(cx);
    let cursor = grid.painted_input.lock().unwrap().unwrap().0;
    let left = cursor.left() - cursor.size.width * 8.;
    let start = point(left + cursor.size.width * 0.2, cursor.center().y);
    let end = point(left + cursor.size.width * 5.8, cursor.center().y);
    let mut visual = VisualTestContext::from_window(f.workbench.window.into(), cx);
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_event(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    f.workbench.draw(cx);
    assert_eq!(
        grid.emulator.lock().selected_text().as_deref(),
        Some("prompt")
    );
    assert!(!f.propagates("cmd-c", cx));
    assert_eq!(clipboard(cx).as_deref(), Some("prompt"));
}

#[gpui::test]
fn command_v_pastes_into_the_shell(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let marker = f.inject(
        "
        stty raw -echo
        printf '\\033[?2004h'
        exec dd bs=1 count=15 of=\"$1.paste\" 2>/dev/null
    ",
        cx,
    );
    f.open(cx);
    let grid = f.grid(cx);
    wait(cx, |_| grid.emulator.lock().bracketed_paste());
    write_clipboard("a\r\nb", cx);
    f.keys("cmd-v", cx);
    wait(cx, |_| {
        fs::read(marker.with_extension("paste"))
            .is_ok_and(|bytes| bytes == b"\x1b[200~a\rb\x1b[201~")
    });
    f.quit(cx);
}

#[gpui::test]
fn command_w_closes_the_session_not_the_editor_tab(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    open_editor(&f, cx);
    let marker = f.inject(FOREGROUND_JOB, cx);
    f.open(cx);
    let job = f.wait_for_job(&marker, cx);
    assert_ne!(job.shell, job.child_group);
    f.keys("cmd-w cmd-w", cx);
    assert_eq!(f.session_count(cx), 0);
    f.view(cx)
        .read_with(cx, |view, _| assert!(view.documents.active().is_some()));
    wait(cx, |_| job.stopped());
    job.assert_stopped();
}

#[gpui::test]
fn command_t_opens_a_session_not_go_to_symbol(cx: &mut TestAppContext) {
    let mut f = Fixture::new(cx, true);
    let symbol_requests = Rc::new(Cell::new(0));
    cx.update(|cx| {
        let count = symbol_requests.clone();
        cx.on_action::<actions::GoToSymbol>(move |_, _| count.set(count.get() + 1));
    });
    f.keys("cmd-t", cx);
    assert_eq!(symbol_requests.get(), 1);
    let first = f.inject(":", cx);
    f.open(cx);
    wait(cx, |_| first.exists());
    let marker = f.inject(":", cx);
    f.keys("cmd-t", cx);
    wait(cx, |_| {
        fs::read_to_string(&marker).is_ok_and(|text| text == ".\n")
    });
    assert_eq!(f.session_count(cx), 2);
    assert_eq!(symbol_requests.get(), 1);
    f.quit(cx);
}

fn add_session(f: &TextFixture, cx: &mut TestAppContext) {
    f.panel.update(cx, |panel, cx| {
        panel.sessions.push(crate::terminal::Session::scene(
            "second",
            crate::state::terminal::Emulator::new(24, 80, false),
        ));
        cx.notify();
    });
    f.workbench.draw(cx);
}

#[gpui::test]
fn command_shift_brackets_cycle_sessions(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    add_session(&f, cx);
    let active = |cx: &TestAppContext| f.panel.read_with(cx, |panel, _| panel.active);
    assert_eq!(active(cx), 0);
    for (key, index) in [("cmd-}", 1), ("cmd-}", 0), ("cmd-{", 1), ("cmd-{", 0)] {
        assert!(!f.propagates(key, cx));
        assert_eq!(active(cx), index, "{key}");
    }
}

#[gpui::test]
fn the_terminal_bindings_are_inert_while_the_editor_is_focused(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    add_session(&f, cx);
    open_editor(&f.workbench, cx);
    let grid = f.workbench.grid(cx);
    let count = f.workbench.session_count(cx);
    write_clipboard("clipboard insertion", cx);
    f.workbench.keys("cmd-} cmd-{ cmd-k cmd-t cmd-a cmd-v", cx);
    assert_eq!(f.workbench.session_count(cx), count);
    assert_eq!(f.panel.read_with(cx, |panel, _| panel.active), 0);
    f.workbench.view(cx).read_with(cx, |view, _| {
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .to_string(),
            "clipboard insertion"
        );
    });
    let snapshot = grid.emulator.lock().snapshot();
    assert_eq!(snapshot.rows[0][0].text, 'p');
    assert!(f.bytes().is_empty());
}

#[gpui::test]
fn command_a_selects_and_command_k_clears_the_terminal(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    let grid = f.workbench.grid(cx);
    assert!(!f.propagates("cmd-a", cx));
    let selected = grid.emulator.lock().selected_text().unwrap();
    assert_eq!(selected.lines().next(), Some("prompt>"));
    assert!(!f.propagates("cmd-k", cx));
    let emulator = grid.emulator.lock();
    assert_eq!(emulator.selected_text(), None);
    assert_eq!(emulator.snapshot().rows[0][0].text, ' ');
}

#[gpui::test]
fn the_wheel_scrolls_scrollback_and_sends_arrows_on_the_alternate_screen(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    let grid = f.workbench.grid(cx);
    {
        let mut emulator = grid.emulator.lock();
        let (rows, _) = emulator.size();
        emulator.advance(Stream::Pty, b"\rSAVED");
        let lines = "\r\nnew".repeat(rows + 1);
        emulator.advance(Stream::Pty, lines.as_bytes());
        assert_eq!(emulator.snapshot().rows[0][0].text, 'n');
        assert_eq!(emulator.history_len(), 2);
    }
    let mut visual = VisualTestContext::from_window(f.workbench.window.into(), cx);
    let position = visual.debug_bounds("terminal-grid").unwrap().center();
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 2.)),
        ..Default::default()
    });
    assert_eq!(grid.emulator.lock().snapshot().rows[0][0].text, 'S');
    assert!(f.bytes().is_empty());
    grid.emulator
        .lock()
        .advance(Stream::Pty, b"\x1b[?1049h\x1b[?1h");
    visual.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 2.)),
        ..Default::default()
    });
    assert_eq!(f.bytes(), b"\x1bOA\x1bOA");
}

#[gpui::test]
fn editor_edit_shortcuts_never_reach_the_hidden_editor_while_the_terminal_is_focused(
    cx: &mut TestAppContext,
) {
    let f = TextFixture::new(cx);
    open_editor(&f.workbench, cx);
    let mut visual = VisualTestContext::from_window(f.workbench.window.into(), cx);
    visual.simulate_keystrokes("cmd-down");
    visual.simulate_input(" one");
    visual.simulate_input(" two");
    visual.simulate_keystrokes("cmd-z cmd-a");
    let editor = |cx: &mut TestAppContext| {
        f.workbench.view(cx).read_with(cx, |view, _| {
            let doc = view.documents.active().unwrap();
            (
                doc.buffer.as_ref().unwrap().serialize(),
                doc.selections.selections[0],
                doc.history.version(),
                doc.history.can_undo(),
                doc.history.can_redo(),
            )
        })
    };
    let before = editor(cx);
    assert!(before.0.starts_with("editor sentinel one"));
    assert!(before.1.anchor != before.1.head && before.3 && before.4);
    write_clipboard("pasted", cx);
    f.workbench.open(cx);
    f.workbench
        .view(cx)
        .read_with(cx, |view, _| assert!(view.terminal_focused()));
    assert!(f.bytes().is_empty());
    for key in ["cmd-z", "cmd-shift-z", "cmd-x", "cmd-v", "cmd-a"] {
        assert!(!f.propagates(key, cx), "{key} reached AppKit");
        assert_eq!(editor(cx), before, "{key} edited the hidden editor");
    }
    assert_eq!(f.bytes(), b"pasted");
    assert_eq!(clipboard(cx).as_deref(), Some("pasted"));
}
