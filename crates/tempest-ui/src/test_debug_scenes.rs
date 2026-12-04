use std::path::Path;

use gpui::{
    Context, EntityInputHandler, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    PlatformInput, Window, point,
};
use tempest_dap::{
    BrowserKind, SessionError, SessionEvent, SessionId,
    protocol::{Scope as DebugScope, Source, StackFrame, Thread, Variable},
};
use tempest_test::{
    Attachment, BranchHits, Coverage, Failure, FileCoverage, LineHits, Location, ProjectOutcome,
    RunnerKind, Scope, StackLine, Status, TestEvent, TestReport, list_tests_for,
};

use crate::{
    debug::{Payload, Update},
    foundation::Foundation,
    state::{
        coverage::CoverageResult,
        debug::{
            BrowserLaunch, BrowserLaunchRequest, DebugReply, LaunchKind, LaunchRequest, Phase,
        },
        dock::ToolWindowId,
        run_dialog::{Choice, Field, Focus},
        scenes::Step,
        settings_dialog::Page,
        test_debug_scenes::TestDebugScene,
        test_runs::LastRun,
    },
    theme_adapter::{ThemeAdapter, length},
};

const COVERAGE_FILES: [&str; 3] = [
    "src/refactor-gen/pricing.ts",
    "src/session/store.ts",
    "src/util.js",
];

impl Foundation {
    pub fn arrange_test_debug_scene(
        &mut self,
        kind: TestDebugScene,
        fixture: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use TestDebugScene::*;

        if self.test_debug_scene_ready(kind) {
            return;
        }
        let Some(root) = fixture.or(self.project_root.as_deref()).map(Path::to_owned) else {
            return;
        };
        if self.project_root.as_deref() != Some(&root) {
            self.open_project(root.clone(), cx);
            window.set_window_title(&crate::project_switch::window_title(&root));
        }
        match kind {
            SettingsDebugger => {
                self.settings.debugger_inline_values = true;
                self.open_settings_dialog(Page::Debugger, window, cx);
            }
            BrowserConfiguration | BrowserConfigurationTelex => {
                self.arrange_browser_configuration(kind, &root, window, cx);
            }
            InlineValues | BrowserPaused | BrowserNotFound => {
                let path = root.join(kind.fixture_files()[0].0);
                if !self.open_test_debug_fixture(&path, cx) {
                    return;
                }
                self.seed_test_debug_pause(kind, &root, &path, window, cx);
            }
            MochaStack | PlaywrightProjects => {
                self.seed_test_debug_results(kind, &root, window, cx)
            }
            CoverageGutter | CoverageWindow => {
                if !self.open_test_debug_fixture(&root.join(COVERAGE_FILES[0]), cx) {
                    return;
                }
                self.seed_coverage_scene(kind, &root, window, cx);
            }
            CoverageEmpty => self.show_tool_window(ToolWindowId::Coverage, window, cx),
        }
        self.hold_scene_caret(cx);
        cx.notify();
    }

    fn open_test_debug_fixture(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.documents.active().filter(|doc| doc.path == path) else {
            self.open_document(path.to_owned(), cx);
            return false;
        };
        doc.buffer.is_some() && self.active_syntax_ready()
    }

    fn arrange_browser_configuration(
        &mut self,
        kind: TestDebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .run_dialog
            .as_ref()
            .is_some_and(|form| form.scene == Some(Step::TestDebug(kind)))
        {
            return;
        }
        self.arrange_run_dialog_scene(Step::RunDialogScript, window, cx);
        let Some(form) = &mut self.run_dialog else {
            return;
        };
        form.model.add(&self.run_config_packages, root);
        form.model.set_text(Field::Name, "Debug checkout".into());
        form.model.focus = Focus::Choice(Choice::Type);
        self.pick_run_dialog_choice(2, window, cx);
        self.run_dialog.as_mut().unwrap().model.focus = Focus::Choice(Choice::BeforeLaunch);
        self.pick_run_dialog_choice(1, window, cx);
        let form = self.run_dialog.as_mut().unwrap();
        form.model.focus = Focus::Choice(Choice::Type);
        form.model
            .set_text(Field::Url, "http://localhost:5173/".into());
        form.scene = Some(Step::TestDebug(kind));
        self.run_dialog_key(
            &KeyDownEvent {
                keystroke: Keystroke::parse("tab").expect("scene key"),
                is_held: false,
                prefer_character_input: false,
            },
            window,
            cx,
        );
        if kind == TestDebugScene::BrowserConfigurationTelex {
            self.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        }
    }

    fn seed_test_debug_pause(
        &mut self,
        kind: TestDebugScene,
        root: &Path,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inline = kind == TestDebugScene::InlineValues;
        if !inline {
            self.show_tool_window(ToolWindowId::Debug, window, cx);
        }
        if self.debug.controller.live() {
            // The syntax tree may finish a frame after the seeded reply.
            self.refresh_inline_value_labels();
            return;
        }
        self.debug.controller.launch(LaunchRequest {
            name: if inline {
                "Checkout"
            } else {
                "Chrome — localhost:5173"
            }
            .into(),
            root: root.to_owned(),
            target: if inline {
                LaunchKind::Program(path.to_owned())
            } else {
                LaunchKind::Browser(BrowserLaunch {
                    browser: BrowserKind::Chrome,
                    request: BrowserLaunchRequest::Launch {
                        url: Some("http://localhost:5173/".into()),
                    },
                    web_root: root.to_owned(),
                })
            },
            args: Vec::new(),
            cwd: root.to_owned(),
            breakpoints: Vec::new(),
            exception_filters: Vec::new(),
        });
        let launch = self.debug.controller.launch_id();
        let mut inject =
            |view: &mut Self, payload| view.update_debug(Update { launch, payload }, cx);
        if kind == TestDebugScene::BrowserNotFound {
            inject(
                self,
                Payload::Reply(DebugReply::StartFailed(
                    SessionError::BrowserNotFound {
                        browser: BrowserKind::Chrome,
                        checked: tempest_dap::browser_candidates(
                            BrowserKind::Chrome,
                            Path::new("/Users/developer"),
                        ),
                    }
                    .to_string(),
                )),
            );
            return;
        }
        inject(self, Payload::Reply(DebugReply::Started));
        for (line, total) in if inline {
            &[(2, "107"), (3, "108")][..]
        } else {
            &[(3, "")]
        } {
            inject(
                self,
                Payload::Event(SessionEvent::Stopped {
                    session: SessionId::ROOT,
                    thread_id: Some(1),
                    reason: "breakpoint".into(),
                    description: None,
                    hit_breakpoint_ids: Vec::new(),
                    all_threads_stopped: true,
                }),
            );
            let controller = &self.debug.controller;
            let ticket = controller.ticket(controller.selected_session().unwrap());
            inject(
                self,
                Payload::Reply(DebugReply::Threads {
                    ticket,
                    result: Ok(vec![Thread {
                        id: 1,
                        name: if inline { "Main" } else { "Checkout" }.into(),
                    }]),
                }),
            );
            inject(
                self,
                Payload::Reply(DebugReply::Frames {
                    ticket,
                    thread: 1,
                    result: Ok(vec![StackFrame {
                        id: 1,
                        name: if inline { "price" } else { "start" }.into(),
                        source: Some(Source {
                            name: Some(path.file_name().unwrap().to_string_lossy().into_owned()),
                            path: Some(path.to_string_lossy().into_owned()),
                        }),
                        line: *line,
                        column: 3,
                    }]),
                }),
            );
            let frame = self.debug.controller.selected_frame().unwrap();
            inject(
                self,
                Payload::Reply(DebugReply::Scopes {
                    ticket,
                    frame,
                    result: Ok(Vec::new()),
                }),
            );
            inject(
                self,
                Payload::Reply(DebugReply::InlineScopes {
                    ticket,
                    frame: 1,
                    result: Ok(if inline {
                        vec![DebugScope {
                            name: "Local".into(),
                            variables_reference: 2,
                            expensive: false,
                        }]
                    } else {
                        Vec::new()
                    }),
                }),
            );
            if inline {
                inject(
                    self,
                    Payload::Reply(DebugReply::InlineVariables {
                        ticket,
                        scope: 0,
                        result: Ok([("subtotal", "100"), ("tax", "8"), ("total", total)]
                            .into_iter()
                            .map(|(name, value)| Variable {
                                name: name.into(),
                                value: value.to_string(),
                                type_name: None,
                                variables_reference: 0,
                            })
                            .collect()),
                    }),
                );
                self.refresh_inline_value_labels();
            }
        }
    }

    fn seed_test_debug_results(
        &mut self,
        kind: TestDebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fixture = kind.fixture_files()[0];
        let file = root.join(fixture.0);
        let playwright = kind == TestDebugScene::PlaywrightProjects;
        let runner = if playwright {
            RunnerKind::Playwright
        } else {
            RunnerKind::Mocha
        };
        self.tests.last_runner = Some(runner);
        let state = &mut self.tests.state;
        state.expect_listing(&file, 0);
        state.set_listed(&file, 0, list_tests_for(runner, &file, fixture.1));
        let epoch = state.begin(LastRun {
            package_dir: root.to_owned(),
            scope: Scope::File(file.clone()),
            options: Default::default(),
            coverage: false,
        });
        let (names, failure, projects) = if playwright {
            let failure = Failure {
                message: "Expected $108.00, received $100.00".into(),
                location: Some(Location {
                    file: file.clone(),
                    line: 3,
                    column: Some(1),
                }),
                stack: Vec::new(),
            };
            state.projects = vec!["chromium".into(), "webkit".into()];
            state.selected_projects = vec!["chromium".into()];
            state.headed = true;
            (
                vec!["shows the order total".into()],
                failure.clone(),
                vec![
                    ProjectOutcome {
                        name: "chromium".into(),
                        status: Status::Failed,
                        duration_ms: Some(124),
                        failures: vec![failure],
                        attachments: vec![
                            Attachment {
                                name: "trace".into(),
                                content_type: "application/zip".into(),
                                path: root.join("test-results/chromium/trace.zip"),
                            },
                            Attachment {
                                name: "screenshot".into(),
                                content_type: "image/png".into(),
                                path: root.join("test-results/chromium/screenshot.png"),
                            },
                        ],
                    },
                    ProjectOutcome {
                        name: "webkit".into(),
                        status: Status::Passed,
                        duration_ms: Some(86),
                        failures: Vec::new(),
                        attachments: Vec::new(),
                    },
                ],
            )
        } else {
            let source = root.join("src/pricing.js");
            let stack = [
                "calculateTax",
                "total",
                "invoice",
                "roundTax",
                "checkout",
                "runCase",
                "callFn",
                "Runnable.run",
                "Runner.runTest",
                "runNext",
                "next",
                "processImmediate",
            ]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let location = (index < 2).then(|| Location {
                    file: if index == 0 {
                        source.clone()
                    } else {
                        file.clone()
                    },
                    line: 2,
                    column: Some(3),
                });
                StackLine {
                    text: if let Some(at) = &location {
                        format!("at {name} ({}:2:3)", at.file.display())
                    } else {
                        format!("at {name} (node:internal/timers:485:21)")
                    },
                    location,
                }
            })
            .collect();
            (
                vec!["pricing".into(), "rounds fractional tax".into()],
                Failure {
                    message: "AssertionError: expected 8.01 to equal 8.00".into(),
                    location: Some(Location {
                        file: file.clone(),
                        line: 2,
                        column: Some(3),
                    }),
                    stack,
                },
                Vec::new(),
            )
        };
        for event in [
            TestEvent::Finished {
                file: file.clone(),
                test: TestReport {
                    names: names.clone(),
                    status: Status::Failed,
                    line: Some(2),
                    duration_ms: Some(124),
                    failures: vec![failure],
                    projects,
                },
            },
            TestEvent::Completed {
                report: None,
                code: Some(1),
                signal: None,
            },
        ] {
            state.apply_from_runner(epoch, &event, runner);
        }
        state.flush_rows();
        let mut selected = vec!["results".into(), file.to_string_lossy().into_owned()];
        selected.extend(names);
        if playwright {
            let tree = state.visible_rows_mut();
            let child = tree
                .rows()
                .iter()
                .find(|row| row.key.len() == selected.len() + 1 && row.key.starts_with(&selected))
                .map(|row| row.key.clone());
            selected = child.unwrap_or(selected);
        }
        state.visible_rows_mut().select(Some(selected));
        self.show_tool_window(ToolWindowId::Tests, window, cx);
    }

    fn seed_coverage_scene(
        &mut self,
        kind: TestDebugScene,
        root: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let coverage = &mut self.tests.state.coverage;
        if coverage.files.is_empty() {
            let result = CoverageResult::collect(
                root,
                Coverage {
                    complete: true,
                    files: COVERAGE_FILES
                        .iter()
                        .enumerate()
                        .map(|(index, file)| FileCoverage {
                            path: root.join(file),
                            lines: (1..=if index == 2 { 1 } else { 8 })
                                .map(|line| LineHits {
                                    line,
                                    hits: if (line as usize + index) % 3 == 0 {
                                        0
                                    } else {
                                        12
                                    },
                                })
                                .collect(),
                            branches: if index == 0 {
                                vec![
                                    BranchHits {
                                        line: 2,
                                        block: 0,
                                        branch: 0,
                                        hits: Some(4),
                                    },
                                    BranchHits {
                                        line: 2,
                                        block: 0,
                                        branch: 1,
                                        hits: Some(0),
                                    },
                                ]
                            } else {
                                Vec::new()
                            },
                        })
                        .collect(),
                },
            );
            coverage.replace(result, RunnerKind::Vitest, &Scope::All);
            self.sync_coverage_documents(cx);
        }
        if kind == TestDebugScene::CoverageWindow {
            let coverage = &self.tests.state.coverage;
            self.coverage_window.sync(coverage);
            for key in [
                vec!["src".into()],
                vec!["src".into(), "refactor-gen".into()],
            ] {
                self.coverage_window.toggle(&key, coverage);
            }
            self.show_tool_window(ToolWindowId::Coverage, window, cx);
        } else if let Some((id, bounds)) = self.input.bounds
            && let Some(doc) = self.documents.active().filter(|doc| doc.id == id)
            && self.coverage_marks(doc).is_some()
            && let Some(text) = self.input_range_bounds(0..0, bounds, window, cx)
        {
            let a = cx.global::<ThemeAdapter>();
            let position = point(
                text.origin.x - length(a.scales.metric.coverage_lane_width / 2.),
                text.center().y,
            );
            let owner = cx.weak_entity();
            window.on_next_frame(move |window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
                let _ = owner.update(cx, |view, cx| {
                    if let Some(menu) = &mut view.menu {
                        menu.animate = false;
                    }
                    view.hold_scene_caret(cx);
                });
            });
        }
    }

    pub fn test_debug_scene_ready(&self, kind: TestDebugScene) -> bool {
        use TestDebugScene::*;

        match kind {
            InlineValues => {
                self.debug.inline_labels.is_some()
                    && self
                        .debug
                        .controller
                        .inline_values
                        .shown()
                        .is_some_and(|set| {
                            set.values.get("total").is_some_and(|value| value.changed)
                        })
            }
            SettingsDebugger => {
                self.settings.debugger_inline_values
                    && self
                        .settings_dialog
                        .as_ref()
                        .is_some_and(|dialog| dialog.page == Page::Debugger)
                    && self.settings_sidebar_revealed()
            }
            BrowserConfiguration | BrowserConfigurationTelex => {
                self.run_dialog
                    .as_ref()
                    .is_some_and(|form| form.scene == Some(Step::TestDebug(kind)))
                    && self.input.line_bounds.is_some()
                    && (kind != BrowserConfigurationTelex
                        || self
                            .line_input
                            .as_ref()
                            .and_then(|line| line.composition())
                            .is_some_and(|mark| mark.text == "tiếng"))
            }
            BrowserPaused => {
                self.dock.showing(ToolWindowId::Debug)
                    && self.debug.controller.phase == Phase::Stopped
                    && self.debug.controller.paused_location().is_some()
            }
            BrowserNotFound => {
                self.dock.showing(ToolWindowId::Debug)
                    && self
                        .debug
                        .controller
                        .failure
                        .as_ref()
                        .is_some_and(|error| error.contains("was not found"))
            }
            MochaStack | PlaywrightProjects => {
                self.dock.showing(ToolWindowId::Tests)
                    && !self.tests.state.running
                    && self.tests.state.visible_rows().selected().is_some()
            }
            CoverageWindow => {
                self.dock.showing(ToolWindowId::Coverage)
                    && !self.tests.state.coverage.running
                    && !self.tests.state.coverage.files.is_empty()
            }
            CoverageEmpty => {
                self.dock.showing(ToolWindowId::Coverage)
                    && !self.tests.state.coverage.running
                    && self.tests.state.coverage.files.is_empty()
            }
            CoverageGutter => self.menu.as_ref().is_some_and(|menu| {
                menu.state
                    .levels
                    .first()
                    .and_then(|level| level.rows.first())
                    .is_some_and(|row| row.title().contains("hits"))
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::theme::Appearance;
    use TestDebugScene::*;
    use gpui::{TestAppContext, VisualTestContext};
    use std::{cell::Cell, fs, rc::Rc, time::Duration};

    fn arrange(
        cx: &mut TestAppContext,
        kind: TestDebugScene,
        appearance: Appearance,
    ) -> (
        tempfile::TempDir,
        gpui::Entity<Foundation>,
        VisualTestContext,
    ) {
        let fixture = tempfile::tempdir().unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let files = if matches!(kind, CoverageGutter | CoverageWindow) {
            COVERAGE_FILES
                .map(|path| {
                    (
                        path,
                        "export const x = 1;\nconst y = 2;\nconst z = x + y;\n",
                    )
                })
                .to_vec()
        } else {
            kind.fixture_files().to_vec()
        };
        for (relative, source) in files {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, source).unwrap();
        }
        cx.executor().allow_parking();
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(appearance));
            crate::theme_adapter::register_fonts(app);
        });
        let window = cx.add_window(|window, cx| Foundation::new(window, cx));
        let owner = window.root(cx).unwrap();
        let mut visual = VisualTestContext::from_window(window.into(), cx);
        for _ in 0..20 {
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    view.arrange_test_debug_scene(kind, Some(&root), window, cx);
                });
                window.refresh();
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
            });
            visual.run_until_parked();
            if owner.read_with(&visual, |view, _| view.test_debug_scene_ready(kind)) {
                return (fixture, owner, visual);
            }
        }
        panic!("scene {kind:?} in {appearance:?} did not settle");
    }

    #[gpui::test]
    fn every_test_debug_scene_arranges_once_and_reports_ready_in_both_themes(
        cx: &mut TestAppContext,
    ) {
        for theme in [Appearance::Dark, Appearance::Light] {
            for kind in TestDebugScene::ALL {
                let (fixture, owner, mut visual) = arrange(cx, kind, theme);
                let epoch = owner.read_with(&visual, |view, _| view.tests.state.coverage.epoch);
                visual.update(|window, cx| {
                    owner.update(cx, |view, cx| {
                        view.arrange_test_debug_scene(kind, Some(fixture.path()), window, cx);
                        assert!(view.test_debug_scene_ready(kind));
                        assert_eq!(view.tests.state.coverage.epoch, epoch);
                    });
                    window.refresh();
                    window.draw(cx).clear(cx);
                });
                let selector = match kind {
                    SettingsDebugger => "settings-inline-values-checkbox",
                    BrowserConfiguration | BrowserConfigurationTelex => "run-dialog-url",
                    BrowserPaused | BrowserNotFound => "dock-tab-debug",
                    MochaStack => "tests-failure-0-more",
                    PlaywrightProjects => "tests-attachment-0",
                    CoverageWindow => "coverage-row-0",
                    CoverageEmpty => "dock-empty",
                    CoverageGutter => "editor-column",
                    InlineValues => "editor-column",
                };
                assert!(
                    visual.debug_bounds(selector).is_some(),
                    "{kind:?} missing {selector}"
                );
            }
        }
    }

    #[gpui::test]
    fn the_coverage_window_scene_uses_the_default_side_width(cx: &mut TestAppContext) {
        let (_fixture, _, mut visual) = arrange(cx, CoverageWindow, Appearance::Dark);
        assert_eq!(
            f32::from(visual.debug_bounds("dock-right").unwrap().size.width),
            248.
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_coverage_window_scene_shows_every_name_in_full() {
        use crate::{coverage_window_tests::ui_text_width, test_support::native_text_context};

        let mut cx = native_text_context();
        let (_fixture, owner, mut visual) = arrange(&mut cx, CoverageWindow, Appearance::Dark);
        let mut clipped = Vec::new();
        for name in ["src", "refactor-gen", "pricing.ts", "session", "util.js"] {
            let index = owner
                .read_with(&visual, |view, _| {
                    view.coverage_window.row_index_by_name(name)
                })
                .unwrap_or_else(|| panic!("coverage row missing for {name}"));
            let bounds = visual
                .debug_bounds(format!("coverage-name-text-{index}").leak())
                .unwrap_or_else(|| panic!("coverage text bounds missing for {name}"));
            let needed = visual
                .update(|window, cx| ui_text_width(name, window, cx.global::<ThemeAdapter>()));
            if bounds.size.width < needed {
                clipped.push((name, bounds.size.width, needed));
            }
        }
        assert!(
            clipped.is_empty(),
            "coverage names are clipped: {clipped:?}"
        );
    }

    #[gpui::test]
    fn no_test_debug_scene_leaves_a_run_or_worker_alive(cx: &mut TestAppContext) {
        for kind in TestDebugScene::ALL {
            let (_fixture, owner, mut visual) = arrange(cx, kind, Appearance::Dark);
            owner.read_with(&visual, |view, _| {
                assert!(view.runs.model.entries().is_empty(), "{kind:?}");
                assert!(
                    !view.tests.state.running && !view.tests.state.coverage.running,
                    "{kind:?}"
                );
                assert!(
                    matches!(view.debug.controller.phase, Phase::Idle | Phase::Stopped),
                    "{kind:?}"
                );
            });
            let redraws = Rc::new(Cell::new(0));
            let observed = redraws.clone();
            visual.update(|_, cx| {
                cx.observe(&owner, move |_, _| observed.set(observed.get() + 1))
                    .detach();
            });
            visual.executor().advance_clock(Duration::from_secs(2));
            visual.run_until_parked();
            let frames = visual.update(|window, cx| window.simulate_next_frame(cx));
            assert_eq!(
                (redraws.get(), frames),
                (0, 0),
                "{kind:?} redrew after readiness"
            );
        }
    }
}
