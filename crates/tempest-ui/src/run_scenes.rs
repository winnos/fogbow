use crate::{
    foundation::Foundation,
    state::{dock::ToolWindowId, scenes::Step, terminal::Emulator},
    terminal::Session,
};
use gpui::{Context, EntityInputHandler, Window};

const TERMINAL_TRANSCRIPT: &str = concat!(
    "\x1b[32mts-sample \x1b[36m❯\x1b[0m ls -G\r\n",
    "\x1b[34msrc/  packages/\x1b[0m  package.json  README.md\r\n\r\n",
    "\x1b[30mblack        \x1b[31mred        \x1b[32mgreen        \x1b[33myellow        ",
    "\x1b[34mblue        \x1b[35mmagenta        \x1b[36mcyan        \x1b[37mwhite\x1b[0m\r\n",
    "\x1b[90mbright-black \x1b[91mbright-red \x1b[92mbright-green \x1b[93mbright-yellow ",
    "\x1b[94mbright-blue \x1b[95mbright-magenta \x1b[96mbright-cyan \x1b[97mbright-white\x1b[0m\r\n\r\n",
    "\x1b[32mts-sample \x1b[36m❯ \x1b[0m",
);
const TELEX_TRANSCRIPT: &str = concat!(
    "\x1b[32mts-sample \x1b[36m❯\x1b[0m ls -G\r\n",
    "\x1b[34msrc/  packages/\x1b[0m  package.json  README.md\r\n",
    "\x1b[32mts-sample \x1b[36m❯ \x1b[0mecho ",
);

pub(crate) fn owns(step: Step) -> bool {
    matches!(
        step,
        Step::DockEmpty
            | Step::DockTerminal
            | Step::DockTerminalUntrusted
            | Step::DockTerminalTelex
    )
}

impl Foundation {
    pub(crate) fn arrange_run_scene(
        &mut self,
        step: Step,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let tool = match step {
            Step::DockEmpty => ToolWindowId::Run,
            Step::DockTerminal | Step::DockTerminalUntrusted | Step::DockTerminalTelex => {
                if self.terminal_scene != Some(step) {
                    let telex = step == Step::DockTerminalTelex;
                    let mut emulator = Emulator::new(10, 108, false);
                    emulator.feed_scene_once(
                        if telex {
                            TELEX_TRANSCRIPT
                        } else {
                            TERMINAL_TRANSCRIPT
                        }
                        .as_bytes(),
                    );
                    self.terminal_scene = Some(step);
                    self.terminal_panel(cx).update(cx, |panel, cx| {
                        panel.sessions = vec![Session::scene("zsh", emulator)];
                        panel.active = 0;
                        if telex {
                            panel.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                        }
                        cx.notify();
                    });
                    cx.notify();
                }
                ToolWindowId::Terminal
            }
            _ => return false,
        };
        if !self.dock.visible || self.dock.active != tool {
            self.toggle_tool_window(tool, window, cx);
        }
        self.dock.visible && self.dock.active == tool
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::{terminal::Paint, theme::Appearance},
        theme_adapter::{ThemeAdapter, register_fonts},
    };
    use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext};
    use std::sync::Arc;

    #[gpui::test]
    fn both_terminal_scenes_render_fixed_ansi_output_and_only_one_shows_the_notice(
        cx: &mut TestAppContext,
    ) {
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
        });
        for (appearance, step) in [
            (Appearance::Dark, Step::DockTerminal),
            (Appearance::Dark, Step::DockTerminalUntrusted),
            (Appearance::Light, Step::DockTerminal),
            (Appearance::Light, Step::DockTerminalUntrusted),
        ] {
            cx.update(|app| {
                app.set_global(ThemeAdapter::new(appearance));
            });
            let window = cx.add_window(|window, cx| Foundation::new(window, cx));
            let arrange = |cx: &mut TestAppContext| {
                window
                    .update(cx, |view, window, cx| {
                        assert!(view.arrange_run_scene(step, window, cx));
                        view.terminal.as_ref().unwrap().read(cx).sessions[0]
                            .grid
                            .clone()
                    })
                    .unwrap()
            };
            let first = arrange(cx);
            for _ in 0..3 {
                assert!(Arc::ptr_eq(&first, &arrange(cx)));
            }
            AnyWindowHandle::from(window)
                .update(cx, |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                })
                .unwrap();
            let mut v = VisualTestContext::from_window(window.into(), cx);
            assert!(v.debug_bounds("terminal-grid").is_some());
            assert_eq!(
                v.debug_bounds("terminal-untrusted").is_some(),
                step == Step::DockTerminalUntrusted,
            );
            let snapshot = first.emulator.lock().snapshot();
            assert!(snapshot.cursor.is_some());
            for index in 0..16 {
                assert!(
                    snapshot
                        .rows
                        .iter()
                        .flatten()
                        .any(|cell| cell.text.is_alphabetic() && cell.fg == Paint::Ansi(index)),
                    "missing ANSI token {index}",
                );
            }
        }
    }
}
