use crate::{
    foundation::Foundation,
    state::{dock::ToolWindowId, scenes::Step, terminal::Emulator, url_scan::Scanner},
    terminal::Session,
};
use gpui::{Context, EntityInputHandler, Window};
use std::time::Duration;
use tempest_process::ExitStatus;
use tempest_run::Target;

use crate::{
    run::Console,
    state::runs::{Identity, State},
};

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
const SELECTION_TRANSCRIPT: &str = concat!(
    "\x1b[32mts-sample \x1b[36m❯\x1b[0m git status --short\r\n",
    " M src/session/store.ts\r\n",
    " M src/view.tsx\r\n",
    "?? packages/demo/\r\n",
    "\x1b[32mts-sample \x1b[36m❯ \x1b[0m",
);
const DEBUGGER_OFFER_TRANSCRIPT: &str = concat!(
    "\x1b[32mts-sample \x1b[36m❯\x1b[0m node --inspect server.js\r\n",
    "Debugger listening on ws://127.0.0.1:9229/inspector\r\n",
    "Listening on :3000\r\n",
    "\x1b[?25l",
);
const DEV_SERVER_TRANSCRIPT: &str = concat!(
    "\x1b[?25l> ts-sample@1.0.0 dev\r\n> vite\r\n\r\n",
    "  \x1b[32mVITE\x1b[0m v7.2.2  ready in 184 ms\r\n\r\n",
    "  \x1b[32m➜\x1b[0m  Local:   \x1b[36mhttp://localhost:5173/\x1b[0m\r\n",
    "  \x1b[32m➜\x1b[0m  Network: use --host to expose\r\n",
);

pub(crate) fn owns(step: Step) -> bool {
    matches!(
        step,
        Step::DockEmpty
            | Step::DockTerminal
            | Step::DockTerminalUntrusted
            | Step::DockTerminalTelex
            | Step::DockTerminalSelection
            | Step::DockTerminalDebuggerOffer
            | Step::RunRunning
            | Step::RunFailed
            | Step::NpmScripts
            | Step::NpmScriptsUntrusted
            | Step::RunDialogScript
            | Step::RunDialogCommandInvalid
            | Step::RunDialogTelex
            | Step::RunSelectorMenu
            | Step::RunDevServer
            | Step::Services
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
            Step::DockTerminal
            | Step::DockTerminalUntrusted
            | Step::DockTerminalTelex
            | Step::DockTerminalSelection
            | Step::DockTerminalDebuggerOffer => {
                if self.terminal_scene != Some(step) {
                    let mut emulator = Emulator::new(10, 108, false);
                    let transcript = match step {
                        Step::DockTerminalTelex => TELEX_TRANSCRIPT,
                        Step::DockTerminalSelection => SELECTION_TRANSCRIPT,
                        Step::DockTerminalDebuggerOffer => DEBUGGER_OFFER_TRANSCRIPT,
                        _ => TERMINAL_TRANSCRIPT,
                    };
                    if step != Step::DockTerminalDebuggerOffer {
                        emulator.feed_scene_once(transcript.as_bytes());
                    }
                    self.terminal_scene = Some(step);
                    self.terminal_panel(cx).update(cx, |panel, cx| {
                        if step == Step::DockTerminalSelection {
                            panel.sessions = vec![
                                Session::scene("zsh", Emulator::new(10, 108, false)),
                                Session::scene("zsh 2", emulator),
                            ];
                            panel.active = 1;
                        } else {
                            let session = if step == Step::DockTerminalDebuggerOffer {
                                Session::scene_with_output("zsh", emulator, transcript.as_bytes())
                            } else {
                                Session::scene("zsh", emulator)
                            };
                            panel.sessions = vec![session];
                            panel.active = 0;
                        }
                        if step == Step::DockTerminalTelex {
                            panel.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
                        }
                        cx.notify();
                    });
                    cx.notify();
                }
                ToolWindowId::Terminal
            }
            Step::RunRunning | Step::RunFailed | Step::RunDevServer => {
                self.seed_run_scene(step, cx);
                ToolWindowId::Run
            }
            Step::Services => {
                self.seed_run_scene(step, cx);
                ToolWindowId::Services
            }
            Step::NpmScripts | Step::NpmScriptsUntrusted => {
                self.seed_npm_scripts_scene(step, cx);
                ToolWindowId::NpmScripts
            }
            Step::RunDialogScript | Step::RunDialogCommandInvalid | Step::RunDialogTelex => {
                return self.arrange_run_dialog_scene(step, window, cx);
            }
            Step::RunSelectorMenu => return self.arrange_run_selector_scene(cx),
            _ => return false,
        };
        if !self.dock.showing(tool) {
            self.toggle_tool_window(tool, window, cx);
        }
        if step == Step::DockTerminalSelection {
            let panel = self.terminal.as_ref().unwrap().read(cx);
            let grid = &panel.sessions[panel.active].grid;
            // A width change invalidates the emulator's selection. Wait for the
            // real dock dimensions before selecting the fixture's visible cells.
            if !grid.has_layout() {
                return false;
            }
            let mut emulator = grid.emulator.lock();
            if !emulator.has_selection() {
                emulator.start_selection(1, 3, false);
                emulator.extend_selection(3, 16, true);
                drop(emulator);
                cx.notify();
            }
        }
        self.dock.showing(tool)
            && (step != Step::DockTerminalDebuggerOffer
                || !self.terminal_inspector_offers(cx).is_empty())
    }

    fn arrange_run_selector_scene(&mut self, cx: &mut Context<Self>) -> bool {
        use tempest_run::{Package, RunConfiguration, Script};

        if !self.can_edit_configurations()
            || self.dialog.is_some()
            || self.run_widget_bounds.get().width <= 0.
        {
            return false;
        }
        if !self.run_selector_scene {
            let root = self.canonical_file_operation_root.clone().unwrap();
            self.run_config_packages = vec![Package {
                dir: root.clone(),
                name: Some("ts-sample".into()),
                scripts: vec![
                    Script {
                        name: "build".into(),
                        command: "vite build".into(),
                    },
                    Script {
                        name: "dev".into(),
                        command: "vite".into(),
                    },
                ],
            }];
            self.run_configs.saved = vec![RunConfiguration {
                name: "build".into(),
                target: Target::Script {
                    package_dir: root.clone(),
                    script: "build".into(),
                },
            }];
            self.run_configs.record_script(Target::Script {
                package_dir: root,
                script: "dev".into(),
            });
            self.recheck_run_selection();
            self.run_selector_scene = true;
        }
        if !self.run_menu_target {
            self.toggle_run_menu(cx);
        }
        self.run_menu_target && self.menu.is_some()
    }

    fn seed_run_scene(&mut self, step: Step, cx: &mut Context<Self>) {
        if self.runs.scene.is_some_and(|(current, _)| current == step) {
            return;
        }
        let now = cx.background_executor().now();
        let started = now - Duration::from_secs(if step == Step::RunDevServer { 4 } else { 12 });
        let package_dir = self.project_root.clone().unwrap_or_default();
        self.runs = Default::default();
        self.services = Default::default();
        self.runs.scene = Some((step, now));
        let script = |name: &str| Target::Script {
            package_dir: package_dir.clone(),
            script: name.into(),
        };
        let mut add = |name: &str, target, state, transcript: &str| {
            let id = self
                .runs
                .model
                .start(Identity::Saved(name.into()), name, target, started)
                .unwrap();
            let mut emulator = Emulator::new(10, 108, true);
            emulator.feed_scene_once(transcript.as_bytes());
            self.runs.consoles.insert(id, Console::new(emulator));
            self.runs.model.set_state(id, state);
            id
        };
        if step == Step::RunRunning {
            add(
                "build",
                script("build"),
                State::Running,
                concat!(
                    "\x1b[?25l> ts-sample@1.0.0 build\r\n> vite build\r\n\r\n",
                    "vite v7.2.2 building for production…\r\n",
                    "\x1b[32m✓\x1b[0m 42 modules transformed.\r\nrendering chunks…\r\n",
                ),
            );
        } else if matches!(step, Step::RunDevServer | Step::Services) {
            let id = add("dev", script("dev"), State::Running, DEV_SERVER_TRANSCRIPT);
            if step == Step::Services {
                add(
                    "build",
                    script("build"),
                    State::Exited(ExitStatus::Code(0)),
                    "\x1b[?25l\x1b[32m✓\x1b[0m built in 1.2s\r\n",
                );
                add(
                    "Type check",
                    Target::Command {
                        cwd: package_dir.clone(),
                        line: "tsc --noEmit".into(),
                    },
                    State::Exited(ExitStatus::Code(1)),
                    "\x1b[?25l\x1b[31merror\x1b[0m: Type check failed\r\n",
                );
                self.services.selection.select(id);
            }
            self.runs.model.get_mut(id).unwrap().url =
                Scanner::default().feed(DEV_SERVER_TRANSCRIPT.as_bytes());
        } else {
            add(
                "build",
                script("build"),
                State::Exited(ExitStatus::Code(0)),
                "\x1b[?25l\x1b[32m✓\x1b[0m built in 1.2s\r\n",
            );
            add(
                "test",
                script("test"),
                State::Exited(ExitStatus::Code(1)),
                concat!(
                    "\x1b[?25l> ts-sample@1.0.0 test\r\n> vitest run\r\n\r\n",
                    " \x1b[31mFAIL\x1b[0m   src/session/store.test.ts > restores a saved session\r\n",
                    "AssertionError: expected 1 to be 2\r\n\r\n",
                    "Test Files  \x1b[31m1 failed\x1b[0m (1)\r\n",
                ),
            );
        }
        cx.notify();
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

    #[gpui::test]
    fn the_debugger_offer_scene_shows_the_strip_from_its_transcript(cx: &mut TestAppContext) {
        use crate::state::scenes::find;
        use std::{cell::Cell, rc::Rc};

        let scene = find("terminal-debugger-offer").expect("terminal debugger offer scene");
        let [Step::ShowShell, Step::MainTree, step] = scene.steps else {
            panic!("terminal debugger offer must open the Project tree before the dock");
        };
        for appearance in [Appearance::Dark, Appearance::Light] {
            let fixture = crate::run_tests::Fixture::new(cx, true);
            let owner = fixture.view(cx);
            let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
            visual.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
            let arrange = |visual: &mut VisualTestContext| {
                visual.update(|window, app| {
                    owner.update(app, |view, cx| {
                        assert!(view.arrange_workbench_scene(*step, window, cx));
                        let offers = view.terminal_inspector_offers(cx);
                        assert_eq!(offers.len(), 1, "one banner produces one offer");
                        assert_eq!(offers[0].1.endpoint(), ("127.0.0.1", 9229));
                        let panel = view.terminal.as_ref().unwrap().read(cx);
                        panel.sessions[panel.active].grid.clone()
                    })
                })
            };
            let grid = arrange(&mut visual);
            assert!(Arc::ptr_eq(&grid, &arrange(&mut visual)));
            visual.run_until_parked();
            visual.update(|window, app| {
                window.refresh();
                window.draw(app).clear(app);
            });
            let snapshot = grid.emulator.lock().snapshot();
            let transcript: String = snapshot
                .rows
                .iter()
                .flatten()
                .map(|cell| cell.text)
                .collect();
            assert!(transcript.contains("node --inspect server.js"));
            assert!(transcript.contains("Debugger listening on ws://127.0.0.1:9229/"));
            assert!(transcript.contains("Listening on :3000"));

            let strip = visual
                .debug_bounds("terminal-debugger-offer")
                .expect("offer strip");
            let grid_bounds = visual.debug_bounds("terminal-grid").expect("terminal grid");
            assert!(strip.bottom() <= grid_bounds.top());
            assert!(visual.debug_bounds("terminal-attach-debugger").is_some());
            assert!(
                visual
                    .debug_bounds("terminal-debugger-offer-dismiss")
                    .is_some()
            );
            assert!(visual.debug_bounds("terminal-untrusted").is_none());

            visual.update(|window, app| window.simulate_next_frame(app));
            visual.run_until_parked();
            let redraws = Rc::new(Cell::new(0));
            let count = redraws.clone();
            visual.update(|_, app| {
                app.observe(&owner, move |_, _| count.set(count.get() + 1))
                    .detach()
            });
            visual.executor().advance_clock(Duration::from_secs(2));
            visual.run_until_parked();
            let frames = visual.update(|window, app| window.simulate_next_frame(app));
            assert_eq!((redraws.get(), frames), (0, 0), "redraws after ready");
        }
    }

    #[gpui::test]
    fn composition_and_selection_scenes_arrange_in_both_themes(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
        });
        for appearance in [Appearance::Dark, Appearance::Light] {
            cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
            for step in [Step::DockTerminalTelex, Step::DockTerminalSelection] {
                let window = cx.add_window(|window, cx| Foundation::new(window, cx));
                let arrange = |cx: &mut TestAppContext| {
                    window
                        .update(cx, |view, window, cx| {
                            let ready = view.arrange_run_scene(step, window, cx);
                            let panel = view.terminal.as_ref().unwrap().read(cx);
                            (ready, panel.sessions[panel.active].grid.clone())
                        })
                        .unwrap()
                };
                let (ready, grid) = arrange(cx);
                assert_eq!(ready, step == Step::DockTerminalTelex);
                let draw = |cx: &mut TestAppContext| {
                    AnyWindowHandle::from(window)
                        .update(cx, |_, window, cx| {
                            window.refresh();
                            window.draw(cx).clear(cx);
                        })
                        .unwrap();
                };
                draw(cx);
                let (ready, again) = arrange(cx);
                assert!(ready && Arc::ptr_eq(&grid, &again));
                draw(cx);
                let mut visual = VisualTestContext::from_window(window.into(), cx);
                assert!(visual.debug_bounds("terminal-grid").is_some());
                if step == Step::DockTerminalTelex {
                    assert!(grid.painted_input.lock().unwrap().unwrap().1);
                } else {
                    assert!(visual.debug_bounds("terminal-tab-1").is_some());
                    assert_eq!(
                        grid.emulator.lock().selected_text().as_deref(),
                        Some("src/session/store.ts\n M src/view.tsx\n?? packages/demo/")
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod run_console_tests {
    use super::*;
    use crate::{
        state::theme::Appearance,
        theme_adapter::{ThemeAdapter, register_fonts},
    };
    use gpui::{AnyWindowHandle, TestAppContext, VisualTestContext};
    use std::sync::Arc;

    #[gpui::test]
    fn run_scenes_draw_once_and_freeze_the_elapsed_time_in_both_themes(cx: &mut TestAppContext) {
        cx.update(|app| {
            gpui_component::init(app);
            register_fonts(app);
        });
        for appearance in [Appearance::Dark, Appearance::Light] {
            cx.update(|app| app.set_global(ThemeAdapter::new(appearance)));
            for step in [Step::RunRunning, Step::RunFailed] {
                let window = cx.add_window(|window, cx| Foundation::new(window, cx));
                let arrange = |cx: &mut TestAppContext| {
                    window
                        .update(cx, |view, window, cx| {
                            assert!(view.arrange_run_scene(step, window, cx));
                            let run = view.runs.model.current().unwrap();
                            assert_eq!(
                                view.runs.model.entries().len(),
                                if step == Step::RunRunning { 1 } else { 2 }
                            );
                            assert!(view.runs.header_timer.is_none());
                            (
                                view.runs.consoles[&run.id].grid.clone(),
                                run.state.header(run.started, view.run_clock(cx)),
                            )
                        })
                        .unwrap()
                };
                let (grid, initial) = arrange(cx);
                assert_eq!(
                    initial,
                    if step == Step::RunRunning {
                        "Running · 00:12"
                    } else {
                        "Exited 1"
                    }
                );
                cx.executor().advance_clock(Duration::from_secs(2));
                let (same, after) = arrange(cx);
                assert!(Arc::ptr_eq(&grid, &same));
                assert_eq!(initial, after);
                AnyWindowHandle::from(window)
                    .update(cx, |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
                let mut visual = VisualTestContext::from_window(window.into(), cx);
                for selector in ["run-header", "run-stop", "run-rerun", "terminal-grid"] {
                    assert!(
                        visual.debug_bounds(selector).is_some(),
                        "missing {selector}"
                    );
                }
            }
        }
    }
}

impl Foundation {
    fn seed_npm_scripts_scene(&mut self, step: Step, cx: &mut Context<Self>) {
        use tempest_run::{Package, Script};

        if self.npm_scripts.scene == Some(step) {
            return;
        }
        let root = self.project_root.clone().unwrap_or_default();
        let scripts = |names: &[&str]| {
            names
                .iter()
                .map(|name| Script {
                    name: (*name).into(),
                    command: String::new(),
                })
                .collect()
        };
        let packages = vec![
            Package {
                dir: root.clone(),
                name: Some("ts-sample".into()),
                scripts: scripts(&["dev", "build", "test"]),
            },
            Package {
                dir: root.join("packages/demo"),
                name: Some("@sample/demo".into()),
                scripts: scripts(&["dev", "preview"]),
            },
        ];
        self.npm_scripts = Default::default();
        self.npm_scripts.scene = Some(step);
        self.npm_scripts.model.replace(
            &root,
            packages.into_iter().map(|package| {
                let manager = tempest_run::detect(&package.dir, &root);
                (package, manager)
            }),
        );
        cx.notify();
    }
}
