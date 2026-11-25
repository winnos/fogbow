use super::Fixture;
use crate::{
    actions,
    state::{
        dialog::Dialog,
        keymap,
        terminal::Emulator,
        terminal_keys::{Mods, encode},
    },
    terminal::{Input, Session, TerminalPanel, write_input},
    theme_adapter::{ThemeAdapter, length},
};
use gpui::{
    AnyWindowHandle, Context, Entity, EntityInputHandler, KeyDownEvent, Keystroke, PlatformInput,
    TestAppContext, VisualTestContext, Window,
};
use std::{io, sync::mpsc};

pub(super) struct TextFixture {
    pub(super) workbench: Fixture,
    pub(super) panel: Entity<TerminalPanel>,
    received: mpsc::Receiver<Input>,
}

impl TextFixture {
    pub(super) fn new(cx: &mut TestAppContext) -> Self {
        let workbench = Fixture::new(cx, true);
        let (send, received) = mpsc::channel();
        let panel = workbench
            .view(cx)
            .update(cx, |view, cx| view.terminal_panel(cx));
        panel.update(cx, |panel, _| {
            let mut emulator = Emulator::new(24, 80, false);
            emulator.feed_scene_once(b"prompt> ");
            let mut session = Session::scene("shell", emulator);
            session.input = Some(send);
            panel.sessions.push(session);
        });
        workbench.open(cx);
        workbench.draw(cx);
        Self {
            workbench,
            panel,
            received,
        }
    }

    fn edit<R>(
        &self,
        cx: &mut TestAppContext,
        edit: impl FnOnce(&mut TerminalPanel, &mut Window, &mut Context<TerminalPanel>) -> R,
    ) -> R {
        AnyWindowHandle::from(self.workbench.window)
            .update(cx, |_, window, cx| {
                self.panel.update(cx, |panel, cx| edit(panel, window, cx))
            })
            .unwrap()
    }

    fn mark(&self, text: &str, cx: &mut TestAppContext) {
        self.edit(cx, |panel, window, cx| {
            panel.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
        self.workbench.draw(cx);
    }

    pub(super) fn bytes(&self) -> Vec<u8> {
        self.received
            .try_iter()
            .flat_map(|msg| match msg {
                Input::Bytes(bytes) => bytes,
                Input::Exited => panic!("test session exited"),
            })
            .collect()
    }

    pub(super) fn propagates(&self, key: &'static str, cx: &mut TestAppContext) -> bool {
        AnyWindowHandle::from(self.workbench.window)
            .update(cx, |_, window, app| {
                window
                    .dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse(key).unwrap(),
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        app,
                    )
                    .propagate
            })
            .unwrap()
    }
}

#[gpui::test]
fn marked_text_is_drawn_locally_and_sends_nothing(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    f.edit(cx, |panel, window, cx| {
        let mut actual = None;
        assert_eq!(panel.marked_text_range(window, cx), Some(0..5));
        assert_eq!(
            panel.selected_text_range(false, window, cx).unwrap().range,
            5..5
        );
        assert_eq!(
            panel
                .text_for_range(2..3, &mut actual, window, cx)
                .as_deref(),
            Some("ế")
        );
        assert_eq!(actual, Some(2..3));
    });
    assert!(
        f.workbench
            .grid(cx)
            .painted_input
            .lock()
            .unwrap()
            .unwrap()
            .1
    );
    assert!(f.bytes().is_empty());
}

#[gpui::test]
fn enter_while_composing_commits_the_mark_and_sends_no_carriage_return(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    assert!(!f.propagates("enter", cx));
    assert_eq!(f.bytes(), "tiếng".as_bytes());
    assert!(
        f.edit(cx, |panel, window, cx| panel.marked_text_range(window, cx))
            .is_none()
    );
}

#[gpui::test]
fn the_next_enter_sends_a_carriage_return(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    assert!(!f.propagates("enter", cx));
    assert!(!f.propagates("enter", cx));
    assert_eq!(f.bytes(), "tiếng\r".as_bytes());
}

#[gpui::test]
fn unmark_commits_the_marked_text(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    f.edit(cx, |panel, window, cx| {
        panel.unmark_text(window, cx);
        panel.unmark_text(window, cx);
    });
    assert_eq!(f.bytes(), "tiếng".as_bytes());
}

#[gpui::test]
fn committed_vietnamese_text_reaches_the_shell_as_utf8(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    cx.simulate_input(f.workbench.window.into(), "echo");
    f.mark("tiêng", cx);
    f.edit(cx, |panel, window, cx| {
        panel.replace_text_in_range(None, " tiếng Việt", window, cx);
    });
    assert_eq!(f.bytes(), "echo tiếng Việt".as_bytes());
}

#[gpui::test]
fn backspace_during_replacement_composition_sends_delete(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    assert!(!f.propagates("backspace", cx));
    f.edit(cx, |panel, window, cx| {
        panel.replace_text_in_range(None, "ế", window, cx)
    });
    f.mark("ng", cx);
    assert!(!f.propagates("backspace", cx));
    assert_eq!(f.bytes(), "\x7fếng\x7f".as_bytes());
}

#[gpui::test]
fn the_candidate_bounds_are_the_cursor_cell(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    let grid = f.workbench.grid(cx);
    let cursor = grid.painted_input.lock().unwrap().unwrap().0;
    assert_eq!(grid.emulator.lock().snapshot().cursor, Some((0, 8)));
    let mut visual = VisualTestContext::from_window(f.workbench.window.into(), cx);
    let bounds = visual.debug_bounds("terminal-grid").unwrap();
    let (pad_x, pad_y) = cx.read(|app| {
        let a = app.global::<ThemeAdapter>();
        (
            a.scales.metric.terminal_padding_x,
            a.scales.metric.terminal_padding_y,
        )
    });
    assert_eq!(cursor.top(), bounds.top() + length(pad_y));
    assert_eq!(
        cursor.left(),
        bounds.left() + length(pad_x) + cursor.size.width * 8.
    );
    let candidate = f.edit(cx, |panel, window, cx| {
        panel.bounds_for_range(0..0, cursor, window, cx)
    });
    assert_eq!(candidate, Some(cursor));
}

#[gpui::test]
fn control_r_reaches_the_shell_and_does_not_open_recent_files(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    assert!(!f.propagates("ctrl-r", cx));
    assert_eq!(f.bytes(), b"\x12");
    f.workbench
        .view(cx)
        .read_with(cx, |view, _| assert!(view.popup.is_none()));
}

#[gpui::test]
fn f12_and_f8_reach_the_shell_while_the_terminal_is_focused(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    for key in ["f12", "f8", "shift-f8", "alt-f1"] {
        assert!(
            !f.propagates(key, cx),
            "{key} fell through to the native menu"
        );
    }
    assert_eq!(f.bytes(), b"\x1b[24~\x1b[19~\x1b[19;2~\x1b[1;3P");
}

#[gpui::test]
fn unencoded_passthrough_stops_at_the_native_key_equivalent_boundary(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    let mods = Mods {
        alt: true,
        ..Mods::default()
    };
    assert_eq!(encode("backspace", mods, false), None);
    // GPUI's macOS callback returns YES to AppKit when propagation is stopped.
    assert!(!f.propagates("alt-backspace", cx));
    assert!(f.bytes().is_empty());
}

#[gpui::test]
fn a_non_command_prefix_never_waits_for_a_second_ide_key_in_the_terminal(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    cx.update(|app| {
        let map = keymap::load(
            &Default::default(),
            Some(
                r#"
            [{"key":"ctrl-k ctrl-s","action":"RecentFiles"}]
        "#,
            ),
        );
        app.clear_key_bindings();
        actions::install_keymap(map, |_| {}, app);
    });
    f.workbench.draw(cx);
    assert!(!f.propagates("ctrl-k", cx));
    assert_eq!(f.bytes(), b"\x0b");
    assert!(!f.propagates("ctrl-s", cx));
    assert_eq!(f.bytes(), b"\x13");
    f.workbench
        .view(cx)
        .read_with(cx, |view, _| assert!(view.popup.is_none()));
}

#[gpui::test]
fn option_f12_and_shift_escape_still_leave_the_terminal(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    for key in ["alt-f12", "shift-escape"] {
        assert!(!f.propagates(key, cx));
        f.workbench.view(cx).read_with(cx, |view, _| {
            assert!(!view.dock.visible && view.editor_focused())
        });
        assert!(f.bytes().is_empty());
        f.workbench.open(cx);
    }
}

#[gpui::test]
fn escape_goes_to_the_shell(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    assert!(!f.propagates("escape", cx));
    assert_eq!(f.bytes(), b"\x1b");
    f.workbench
        .view(cx)
        .read_with(cx, |view, _| assert!(view.terminal_focused()));
}

#[gpui::test]
fn escape_with_a_mark_clears_it_and_sends_nothing(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    assert!(!f.propagates("escape", cx));
    assert!(f.bytes().is_empty());
    assert!(
        f.edit(cx, |panel, window, cx| panel.marked_text_range(window, cx))
            .is_none()
    );
}

#[gpui::test]
fn an_arrow_with_a_mark_commits_then_moves(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    assert!(!f.propagates("left", cx));
    assert_eq!(f.bytes(), "tiếng\x1b[D".as_bytes());
}

#[gpui::test]
fn leaving_the_terminal_with_a_mark_commits_it_once(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    f.mark("tiếng", cx);
    f.workbench.keys("shift-escape alt-f12", cx);
    f.mark("Việt", cx);
    f.workbench.click("dock-tab-run", cx);
    f.workbench.keys("alt-f12", cx);
    f.mark("nữa", cx);
    f.workbench.click("editor-region", cx);
    assert_eq!(f.bytes(), "tiếngViệtnữa".as_bytes());
}

#[gpui::test]
fn the_terminal_handler_is_absent_while_a_dialog_popup_or_menu_is_open(cx: &mut TestAppContext) {
    let f = TextFixture::new(cx);
    let grid = f.workbench.grid(cx);
    for overlay in [0, 1, 2] {
        assert!(grid.painted_input.lock().unwrap().is_some());
        let view = f.workbench.view(cx);
        match overlay {
            0 => view.update(cx, |view, cx| {
                view.dialog = Some(Dialog::notice("Notice".into(), "Test".into()));
                cx.notify();
            }),
            1 => f.workbench.keys("cmd-shift-p", cx),
            _ => view.update(cx, |view, cx| view.toggle_project_menu(cx)),
        }
        f.workbench.draw(cx);
        assert!(
            grid.painted_input.lock().unwrap().is_none(),
            "overlay {overlay}"
        );
        f.workbench.keys("escape", cx);
        f.workbench.click("terminal-grid", cx);
        f.workbench.draw(cx);
    }
}

#[test]
fn a_write_larger_than_the_queue_is_delivered_in_order() {
    let expected: Vec<u8> = (0..(3 * 65_536)).map(|index| (index % 251) as u8).collect();
    let (send, receive) = mpsc::channel();
    send.send(Input::Bytes(expected.clone())).unwrap();
    send.send(Input::Bytes(b"last".to_vec())).unwrap();
    send.send(Input::Exited).unwrap();
    let mut received = Vec::new();
    write_input(receive, |chunk| {
        assert!(chunk.len() <= 65_536);
        received.extend_from_slice(chunk);
        Ok(())
    });
    assert_eq!(received, [expected, b"last".to_vec()].concat());
}

#[test]
fn backspaces_then_replacement_text_arrive_in_order_when_the_queue_is_full() {
    let (send, receive) = mpsc::channel();
    send.send(Input::Bytes(vec![0x7f])).unwrap();
    send.send(Input::Bytes(vec![0x7f])).unwrap();
    send.send(Input::Bytes("tiếng".as_bytes().to_vec()))
        .unwrap();
    send.send(Input::Exited).unwrap();
    let mut received = Vec::new();
    let mut failures = 0;
    write_input(receive, |chunk| {
        if failures < 2 {
            failures += 1;
            return Err(io::ErrorKind::WouldBlock.into());
        }
        received.extend_from_slice(chunk);
        Ok(())
    });
    assert_eq!(failures, 2);
    assert_eq!(received, "\x7f\x7ftiếng".as_bytes());
}
