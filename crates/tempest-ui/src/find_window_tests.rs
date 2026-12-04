use crate::{
    foundation::Foundation,
    state::{
        actions::ActionId,
        dock::ToolWindowId,
        find_results::{SessionId, Status, TextQuery},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};
use gpui::{
    App, Context, Entity, EntityInputHandler, TestAppContext, VisualTestContext, Window, size,
};
use std::{
    fs,
    time::{Duration, Instant},
};
use tempest_scopes::{BuiltIn, CONFIG_PATH, ScopeFile, ScopeRef};

#[path = "find_replace_tests.rs"]
mod find_replace;

#[test]
fn visual_review_disclosure_glyph_uses_the_tree_ink_in_both_themes() {
    use gpui::Styled as _;

    for appearance in [Appearance::Dark, Appearance::Light] {
        let a = ThemeAdapter::new(appearance);
        for expanded in [true, false] {
            assert_eq!(
                super::chevron_glyph(0, expanded, &a).style().text.color,
                Some(crate::theme_adapter::color(a.theme.color.text_muted))
            );
        }
    }
}

#[gpui::test]
fn visual_review_find_files_show_disclosure_glyphs_but_occurrences_do_not(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    let expanded = work.visual.debug_bounds("find-chevron-expanded-0").unwrap();
    let icon_size = ThemeAdapter::new(Appearance::Dark).scales.metric.icon_sm;
    assert_eq!(expanded.size, size(length(icon_size), length(icon_size)));
    assert!(work.visual.debug_bounds("find-result-1").is_some());
    assert!(
        work.visual
            .debug_bounds("find-chevron-expanded-1")
            .is_none()
    );
    assert!(
        work.visual
            .debug_bounds("find-chevron-collapsed-1")
            .is_none()
    );

    work.click("find-chevron-expanded-0");
    assert_eq!(
        work.visual.debug_bounds("find-chevron-collapsed-0"),
        Some(expanded)
    );
    assert!(work.visual.debug_bounds("find-result-1").is_none());
}

pub(crate) fn assert_full_width_selection(visual: &mut VisualTestContext, row: &'static str) {
    let list = visual.debug_bounds("find-results-list").unwrap();
    let row = visual.debug_bounds(row).unwrap();
    assert_eq!(row.origin.x, list.origin.x);
    assert_eq!(row.size.width, list.size.width);
    visual.update(|window, cx| {
        let row = window.pixel_snap_bounds(row).scale(window.scale_factor());
        let c = &cx.global::<ThemeAdapter>().theme.color;
        let fill = crate::theme_adapter::color(c.fill_selected).into();
        assert!(
            window
                .painted_quads()
                .iter()
                .any(|quad| { quad.bounds == row && quad.background == fill }),
            "selected fill must paint the full row"
        );
    });
}

#[gpui::test]
fn visual_review_find_selection_fills_the_tree_width(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    work.click("find-result-1");
    assert_full_width_selection(&mut work.visual, "find-result-1");
}

#[gpui::test]
fn visual_review_no_matches_appears_in_the_tree(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("tiếng");
    let list = work.visual.debug_bounds("find-results-list").unwrap();
    let message = work.visual.debug_bounds("find-empty-No matches").unwrap();
    assert!(list.contains(&message.center()));
}

#[gpui::test]
fn the_tree_keeps_two_rows_at_the_minimum_dock_height(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle\nneedle\nneedle\n")]);
    work.search("needle");
    let a = ThemeAdapter::new(Appearance::Dark);
    let m = &a.scales.metric;
    work.update(|view, window, cx| {
        view.resize_dock(m.dock_height_min, cx.global::<ThemeAdapter>(), window);
        cx.notify();
    });
    assert_eq!(
        work.visual.debug_bounds("dock").unwrap().size.height,
        length(160.)
    );
    assert!(
        work.visual
            .debug_bounds("find-results-list")
            .unwrap()
            .size
            .height
            >= length(2. * m.tree_row_height)
    );
    let height = m.titlebar_height + m.statusbar_height + m.dock_editor_min_height;
    work.visual
        .simulate_resize(size(length(800.), length(height + 120.)));
    work.visual.run_until_parked();
    assert_eq!(
        work.visual.debug_bounds("dock").unwrap().size.height,
        length(120.)
    );
    assert!(work.visual.debug_bounds("find-query").is_some());
    assert!(work.visual.debug_bounds("find-status").is_none());
    assert!(
        work.visual
            .debug_bounds("find-results-list")
            .unwrap()
            .size
            .height
            >= length(m.tree_row_height)
    );
}

#[gpui::test]
fn find_in_files_raises_a_short_dock_to_the_default_height(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    let a = ThemeAdapter::new(Appearance::Dark);
    work.update(|view, window, cx| {
        view.resize_dock(
            a.scales.metric.dock_height_min,
            cx.global::<ThemeAdapter>(),
            window,
        );
        cx.notify();
    });
    work.keys("cmd-shift-f");
    assert_eq!(
        work.visual.debug_bounds("dock").unwrap().size.height,
        length(a.scales.metric.dock_height_default),
    );
}

use super::{Focus, Inbox, status_text};
use crate::theme_adapter::length;
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

struct Workbench {
    owner: Entity<Foundation>,
    visual: VisualTestContext,
    root: tempfile::TempDir,
}

impl Workbench {
    fn open(cx: &mut TestAppContext, files: &[(&str, &str)]) -> Self {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().unwrap();
        for (path, contents) in files {
            let path = root.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
        cx.update(|app| {
            gpui_component::init(app);
            app.set_global(ThemeAdapter::new(Appearance::Dark));
            crate::theme_adapter::register_fonts(app);
            app.bind_keys(crate::actions::key_bindings(app));
        });
        let window = cx.add_window(|window, cx| {
            let mut view = Foundation::new(window, cx);
            view.lsp_environment.path.clear();
            view.open_project(root.path().to_owned(), cx);
            view.focus_editor(window, cx);
            view
        });
        let owner = window.root(cx).unwrap();
        let work = Self {
            owner,
            visual: VisualTestContext::from_window(window.into(), cx),
            root,
        };
        work.visual
            .simulate_resize(size(length(1000.), length(800.)));
        work.visual.run_until_parked();
        work
    }

    fn update<T>(
        &mut self,
        update: impl FnOnce(&mut Foundation, &mut Window, &mut Context<Foundation>) -> T,
    ) -> T {
        let result = self
            .visual
            .update(|window, cx| self.owner.update(cx, |view, cx| update(view, window, cx)));
        self.visual.run_until_parked();
        result
    }

    fn read<T>(&self, read: impl FnOnce(&Foundation, &App) -> T) -> T {
        self.owner.read_with(&self.visual, read)
    }

    fn keys(&mut self, keys: &str) {
        self.visual.simulate_keystrokes(keys);
        self.visual.run_until_parked();
    }

    fn field(&mut self, focus: Focus) {
        self.update(|view, window, cx| view.focus_find_window(focus, window, cx));
    }

    fn open_file(&mut self, path: &str) {
        let path = self.root.path().join(path);
        self.update(|view, _, cx| view.open_document(path, cx));
        self.until(|view| view.documents_ready());
    }

    fn input(&mut self, text: &str) {
        self.visual.simulate_input(text);
        self.visual.run_until_parked();
    }

    fn mark(&mut self) {
        self.update(|view, window, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
            let range = view.marked_text_range(window, cx).unwrap();
            assert_eq!(range.len(), "tiếng".encode_utf16().count());
        });
    }

    fn search(&mut self, text: &str) {
        self.keys("cmd-shift-f");
        self.input(text);
        self.finished();
    }

    fn new_search(&mut self, pattern: &str) -> SessionId {
        self.update(|view, window, cx| {
            view.begin_text_find(
                TextQuery {
                    pattern: pattern.into(),
                    ..TextQuery::default()
                },
                window,
                cx,
            );
            view.start_text_find(cx);
        });
        self.finished();
        self.read(|view, _| view.find_window.window.active().unwrap().id)
    }

    fn finished(&mut self) {
        self.until(|view| {
            view.find_window.pending.is_none()
                && matches!(
                    view.find_window.window.active().unwrap().run.status,
                    Status::Done(_)
                )
        });
    }

    #[track_caller]
    fn until(&mut self, ready: impl Fn(&Foundation) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(8);
        while !self.read(|view, _| ready(view)) {
            self.visual
                .executor()
                .advance_clock(Duration::from_millis(32));
            self.visual.run_until_parked();
            assert!(Instant::now() < deadline, "find window did not settle");
            std::thread::yield_now();
        }
    }

    fn paths(&self) -> Vec<String> {
        self.read(|view, _| {
            view.find_window
                .window
                .active()
                .unwrap()
                .tree
                .files()
                .map(|file| file.label.to_string())
                .collect()
        })
    }

    fn preview_ready(&mut self) {
        self.until(|view| {
            view.find_window
                .preview
                .source
                .as_ref()
                .is_some_and(Result::is_ok)
        });
    }

    fn matches(&self) -> usize {
        self.read(|view, _| view.find_window.window.active().unwrap().tree.counts().1)
    }

    fn click(&mut self, target: &'static str) {
        let at = self.visual.debug_bounds(target).unwrap().center();
        self.visual
            .simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::default());
        self.visual
            .simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::default());
        self.visual.run_until_parked();
    }

    fn choose_scope(&mut self, label: &str) {
        self.click("find-scope");
        self.input(label);
        self.keys("enter");
        assert!(self.read(|view, _| view.scope_picker().is_none()));
    }

    fn install_scopes(&mut self, scopes: &[(&str, &str)], renames: &[(String, String)]) {
        let root = self.root.path();
        let config = root.join(CONFIG_PATH);
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        let scopes: Vec<_> = scopes
            .iter()
            .map(|(name, pattern)| serde_json::json!({ "name": name, "pattern": pattern }))
            .collect();
        fs::write(config, serde_json::json!({ "scopes": scopes }).to_string()).unwrap();
        let file = ScopeFile::load(root);
        self.update(move |view, _, cx| view.install_scopes(file, renames, cx));
    }

    fn scope(&self) -> Option<ScopeRef> {
        self.read(|view, _| {
            view.find_window
                .window
                .active()
                .unwrap()
                .header
                .scope
                .clone()
        })
    }

    fn scope_error(&mut self, expected: &str) {
        self.until(|view| {
            let session = view.find_window.window.active().unwrap();
            session.header.error.as_deref() == Some(expected)
                && matches!(&session.run.status, Status::Failed(message) if message == expected)
                && !view.find_window.live.contains_key(&session.id)
        });
    }
}

#[gpui::test]
fn each_search_into_a_pinned_window_adds_a_tab(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle other third")]);
    let first = work.new_search("needle");
    work.click("find-pin");
    let second = work.new_search("other");
    work.click("find-pin");
    let third = work.new_search("third");
    assert_eq!(
        work.read(|view, _| view
            .find_window
            .window
            .sessions
            .iter()
            .map(|tab| (tab.id, tab.pinned))
            .collect::<Vec<_>>()),
        [(first, true), (second, true), (third, false)]
    );
    assert!(work.visual.debug_bounds("find-session-tab-2").is_some());
}

#[gpui::test]
fn a_new_search_replaces_the_unpinned_tab_and_leaves_the_pinned_one_untouched(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle other third")]);
    let pinned = work.new_search("needle");
    work.click("find-pin");
    let unpinned = work.new_search("other");
    work.click("find-session-tab-0");
    let new = work.new_search("third");
    assert_ne!(unpinned, new);
    work.read(|view, _| {
        let sessions = &view.find_window.window.sessions;
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].id, pinned);
        assert_eq!(sessions[0].header.query.text(), "needle");
        assert!(sessions[0].pinned);
        assert_eq!(sessions[1].id, new);
    });
}

#[gpui::test]
fn pin_toggles_from_the_button_the_palette_and_the_tab_menu(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle other")]);
    let first = work.new_search("needle");
    work.click("find-pin");
    let second = work.new_search("other");
    work.keys("cmd-shift-p");
    work.input("Pin Search Tab");
    work.read(|view, _| {
        let popup = view.popup.as_ref().unwrap();
        let row = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(popup.actions[row], ActionId::PinFindTab);
    });
    work.keys("enter");
    work.visual
        .update(|window, app| window.simulate_next_frame(app));
    work.visual.run_until_parked();
    let at = work
        .visual
        .debug_bounds("find-session-tab-0")
        .unwrap()
        .center();
    work.visual
        .simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::default());
    work.visual.run_until_parked();
    work.read(|view, _| {
        assert_eq!(view.find_window.menu_target, Some(first));
        assert_eq!(
            view.menu.as_ref().unwrap().state.levels[0].rows[0].title(),
            "Unpin"
        );
    });
    work.keys("down enter");
    work.read(|view, _| {
        let tabs = &view.find_window.window;
        assert!(!tabs.sessions[0].pinned);
        assert!(tabs.active().unwrap().pinned);
        assert_eq!(tabs.active().unwrap().id, second);
    });
    work.visual
        .simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::default());
    work.visual.run_until_parked();
    work.keys("down down enter");
    work.read(|view, _| {
        assert_eq!(view.find_window.window.sessions.len(), 1);
        assert_eq!(view.find_window.window.active().unwrap().id, second);
    });
}

#[gpui::test]
fn cmd_r_reruns_into_the_same_tab_and_keeps_surviving_exclusions(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "let needle = 1;\nlet needle = 2;\n")]);
    let id = work.new_search("needle");
    work.keys("down down backspace");
    work.click("find-pin");
    fs::write(
        work.root.path().join("a.ts"),
        "// inserted\nlet needle = 1;\n",
    )
    .unwrap();
    work.keys("cmd-r");
    work.finished();
    work.read(|view, _| {
        let tab = view.find_window.window.active().unwrap();
        assert_eq!(tab.id, id);
        assert_eq!(tab.run.epoch, 2);
        assert!(tab.pinned);
        let file = tab.tree.files().next().unwrap();
        assert_eq!(file.occurrences[0].line, 1);
        assert_eq!(tab.excluded.len(), 1);
        let excluded = tab.excluded.iter().next().unwrap();
        assert_eq!(excluded.path, file.path);
        assert_eq!(excluded.range, file.occurrences[0].range);
    });
    fs::write(work.root.path().join("a.ts"), "let needle = 3;\n").unwrap();
    work.keys("cmd-r");
    work.finished();
    work.read(|view, _| {
        let tab = view.find_window.window.active().unwrap();
        assert!(tab.excluded.is_empty());
        assert!(status_text(tab, false).contains("1 exclusion dropped because files changed"));
    });
}

#[gpui::test]
fn rerun_sees_a_file_changed_on_disk_since_the_first_run(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.new_search("needle");
    fs::write(work.root.path().join("b.ts"), "needle needle").unwrap();
    work.click("find-rerun");
    work.finished();
    assert_eq!(work.paths(), ["a.ts", "b.ts"]);
    assert_eq!(work.matches(), 3);
}

#[gpui::test]
fn cmd_r_outside_the_find_window_still_reruns_the_run_configuration(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    let trust_dir = tempfile::tempdir().unwrap();
    work.update(|view, _, cx| view.begin_folder_trust(trust_dir.path().to_owned(), cx));
    work.until(Foundation::trust_dialog_visible);
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    work.until(|view| view.server_trust() == Some(true));
    let cwd = work.root.path().to_owned();
    let run = work.update(|view, _, _| {
        let target = tempest_run::Target::Command {
            line: "exit 0".into(),
            cwd,
        };
        let run = view
            .runs
            .model
            .start((&target).into(), "Local run", target, Instant::now())
            .unwrap();
        let model = view.runs.model.get_mut(run).unwrap();
        model.state = crate::state::runs::State::Stopped;
        model.url = Some("http://localhost:8000/".into());
        run
    });
    work.keys("cmd-3 cmd-r");
    work.read(|view, _| assert!(view.runs.model.get(run).unwrap().url.is_some()));
    work.keys("escape cmd-r");
    work.read(|view, _| assert!(view.runs.model.get(run).unwrap().url.is_none()));
    work.until(|view| {
        matches!(
            view.runs.model.get(run).unwrap().state,
            crate::state::runs::State::Exited(_)
        )
    });
}

#[gpui::test]
fn cmd_w_closes_the_search_tab_and_keeps_the_editor_tab(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle other")]);
    work.open_file("a.ts");
    let first = work.new_search("needle");
    work.click("find-pin");
    work.new_search("other");
    work.keys("cmd-w");
    work.read(|view, _| {
        assert_eq!(view.find_window.window.sessions.len(), 1);
        assert_eq!(view.find_window.window.active().unwrap().id, first);
        assert_eq!(view.documents.tabs.len(), 1);
    });
}

#[gpui::test]
fn closing_a_running_tab_cancels_its_search(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    let id = work.new_search("needle");
    let cancel = Arc::new(AtomicBool::new(false));
    work.update(|view, _, cx| {
        let epoch = view.find_window.window.active_mut().unwrap().restart();
        view.attach_find_drain(
            id,
            epoch,
            Arc::default(),
            cancel.clone(),
            Default::default(),
            cx,
        );
    });
    work.keys("cmd-w");
    assert!(cancel.load(Ordering::Relaxed));
    work.read(|view, _| assert!(view.find_window.window.active().is_none()));
}

#[gpui::test]
fn closing_the_last_tab_shows_the_empty_text_and_keeps_cmd_3_available(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.open_file("a.ts");
    work.new_search("needle");
    work.click("find-close");
    assert!(work.visual.debug_bounds("dock-empty").is_some());
    work.keys("cmd-w");
    work.read(|view, _| {
        assert!(view.find_window_focused());
        assert_eq!(view.documents.tabs.len(), 1);
        assert!(
            ActionId::FindToolWindow
                .spec()
                .enabled(&view.action_context(), true)
        );
    });
    work.keys("cmd-3");
    work.read(|view, _| assert!(!view.dock.visible_on(crate::state::dock::Side::Bottom)));
}

#[gpui::test]
fn a_pinned_tab_header_is_read_only_and_cmd_shift_f_searches_in_another_tab(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    let pinned = work.new_search("needle");
    work.click("find-pin");
    work.click("find-query");
    work.keys("tab");
    work.input("extra");
    work.read(|view, _| {
        assert!(view.find_window_text().is_none());
        assert_eq!(
            view.find_window
                .window
                .active()
                .unwrap()
                .header
                .query
                .text(),
            "needle"
        );
    });
    work.keys("cmd-shift-f");
    work.finished();
    work.read(|view, _| {
        let tabs = &view.find_window.window;
        assert_eq!(tabs.sessions[0].id, pinned);
        assert_eq!(tabs.sessions.len(), 2);
        assert_eq!(tabs.active().unwrap().header.query.text(), "needle");
        assert!(view.find_window_text().is_some());
    });
}

#[gpui::test]
fn find_tab_shortcuts_cycle_pinned_and_unpinned_tabs(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle other")]);
    let first = work.new_search("needle");
    work.click("find-pin");
    let second = work.new_search("other");
    let active =
        |work: &Workbench| work.read(|view, _| view.find_window.window.active().unwrap().id);
    work.field(Focus::Tree);
    work.keys("alt-cmd-right");
    assert_eq!(active(&work), first);
    work.keys("alt-cmd-left");
    assert_eq!(active(&work), second);
    work.keys("escape alt-cmd-right");
    assert_eq!(active(&work), second);
}

#[gpui::test]
fn switching_tabs_keeps_each_tree_selection_and_scroll(cx: &mut TestAppContext) {
    let text = "needle other\n".repeat(120);
    let mut work = Workbench::open(cx, &[("a.ts", &text)]);
    work.new_search("needle");
    work.keys("down end");
    let first = work.read(|view, _| {
        (
            selected_row(view),
            view.find_window.scroll.0.borrow().base_handle.offset(),
        )
    });
    assert_eq!(first.0, Some(120));
    assert!(first.1.y < gpui::Pixels::ZERO);
    work.click("find-pin");
    work.new_search("other");
    work.keys("down pagedown");
    let second = work.read(|view, _| {
        (
            selected_row(view),
            view.find_window.scroll.0.borrow().base_handle.offset(),
        )
    });
    assert_ne!(first, second);
    work.click("find-session-tab-0");
    assert_eq!(
        work.read(|view, _| (
            selected_row(view),
            view.find_window.scroll.0.borrow().base_handle.offset()
        )),
        first
    );
    work.click("find-session-tab-1");
    assert_eq!(
        work.read(|view, _| (
            selected_row(view),
            view.find_window.scroll.0.borrow().base_handle.offset()
        )),
        second
    );
}

#[gpui::test]
fn selecting_an_occurrence_previews_its_file_around_the_match(cx: &mut TestAppContext) {
    let text = format!(
        "{}\tneedle\r\n\tneedle again\r\n{}",
        "before\r\n".repeat(12),
        "after\r\n".repeat(12)
    );
    let mut work = Workbench::open(cx, &[("a.ts", &text)]);
    work.new_search("needle");
    work.keys("down down");
    work.preview_ready();
    work.read(|view, _| {
        let source = view
            .find_window
            .preview
            .source
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap();
        assert_eq!(source.lines, 2..23);
        assert_eq!(source.buffer.line(12).unwrap().to_string(), "\tneedle\n");
        assert_eq!(
            source.buffer.line(13).unwrap().to_string(),
            "\tneedle again\n"
        );
    });
    let panel = work.visual.debug_bounds("find-preview").unwrap();
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.update(|_, _, cx| {
            cx.set_global(ThemeAdapter::new(appearance));
            cx.notify();
        });
        work.visual.update(|window, app| {
            let a = app.global::<ThemeAdapter>();
            let colors = &a.theme.color;
            let quads = window.painted_quads();
            let left = panel.left().scale(window.scale_factor());
            assert!(quads.iter().any(|quad| {
                quad.bounds.left() > left
                    && quad.background
                        == crate::theme_adapter::color(colors.editor_find_match).into()
            }));
            assert!(quads.iter().any(|quad| {
                quad.bounds.left() > left
                    && quad.background
                        == crate::theme_adapter::color(colors.editor_find_match_current).into()
                    && quad.border_color
                        == crate::theme_adapter::color(colors.editor_find_match_current_border)
            }));
        });
    }
    assert!(work.visual.debug_bounds("find-preview-line-12").is_some());
}

#[gpui::test]
fn the_preview_follows_next_and_previous_occurrence(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle first"), ("b.ts", "needle second")]);
    work.new_search("needle");
    work.keys("down cmd-alt-down");
    work.preview_ready();
    let preview_text = |view: &Foundation, _: &App| {
        view.find_window
            .preview
            .source
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .buffer
            .serialize()
    };
    assert_eq!(work.read(preview_text), "needle first");
    work.keys("cmd-alt-down");
    work.preview_ready();
    assert_eq!(work.read(preview_text), "needle second");
    work.keys("cmd-alt-up");
    work.preview_ready();
    assert_eq!(work.read(preview_text), "needle first");
}

#[gpui::test]
fn the_preview_of_an_open_file_shows_its_unsaved_text(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "saved\nneedle\n")]);
    work.open_file("a.ts");
    work.keys("cmd-a");
    work.input("unsaved\nneedle\n");
    work.new_search("needle");
    work.keys("down down");
    work.preview_ready();
    work.read(|view, _| {
        assert!(view.documents.active().unwrap().dirty);
        let preview = &view.find_window.preview;
        assert_eq!(preview.cache.len(), 0);
        assert_eq!(
            preview
                .source
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .buffer
                .serialize(),
            "unsaved\nneedle\n"
        );
    });
    assert_eq!(
        fs::read_to_string(work.root.path().join("a.ts")).unwrap(),
        "saved\nneedle\n"
    );
}

#[gpui::test]
fn a_closed_file_is_read_in_the_background_and_cached(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle\ncontext\n")]);
    work.new_search("needle");
    work.keys("down down");
    work.preview_ready();
    work.read(|view, _| {
        assert!(view.documents.tabs.is_empty());
        assert_eq!(view.find_window.preview.cache.len(), 1);
    });
    work.keys("up");
    work.read(|view, _| assert!(view.find_window.preview.source.is_none()));
    fs::remove_file(work.root.path().join("a.ts")).unwrap();
    work.keys("down");
    work.read(|view, _| {
        assert_eq!(
            view.find_window
                .preview
                .source
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .buffer
                .serialize(),
            "needle\ncontext\n"
        );
    });
}

#[gpui::test]
fn a_preview_that_arrives_for_an_older_selection_is_dropped(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle first"), ("b.ts", "needle second")]);
    work.new_search("needle");
    work.keys("down down");
    work.preview_ready();
    work.update(|view, _, cx| {
        let target = view.find_window.preview.target.clone().unwrap();
        view.select_find_row(3, cx);
        view.finish_find_preview(
            target,
            Ok(tempest_text::Buffer::new("obsolete response")),
            cx,
        );
        assert_eq!(
            view.find_window
                .preview
                .source
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .buffer
                .serialize(),
            "needle first"
        );
    });
    work.preview_ready();
    work.read(|view, _| {
        assert_eq!(
            view.find_window
                .preview
                .source
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .buffer
                .serialize(),
            "needle second"
        );
    });
}

#[gpui::test]
fn the_preview_cache_evicts_by_file_count_and_text_bytes(cx: &mut TestAppContext) {
    let small_paths: Vec<_> = (0..9).map(|index| format!("{index}.ts")).collect();
    let mut files: Vec<_> = small_paths
        .iter()
        .map(|path| (path.as_str(), "needle\n"))
        .collect();
    let big = format!("needle\n{}", " ".repeat(9 * 1024 * 1024));
    files.extend([("a.ts", big.as_str()), ("b.ts", big.as_str())]);
    let mut work = Workbench::open(cx, &files);
    work.new_search("needle");
    work.field(Focus::Tree);
    for index in 0..files.len() {
        work.update(|view, _, cx| view.select_find_row(2 * index + 1, cx));
        work.preview_ready();
        let files = work.read(|view, _| view.find_window.preview.cache.len());
        assert_eq!(files, if index == 10 { 1 } else { (index + 1).min(8) });
    }
}

#[gpui::test]
fn a_changed_file_shows_the_rerun_notice_instead_of_a_wrong_highlight(cx: &mut TestAppContext) {
    use crate::find_preview::Unavailable;

    let mut work = Workbench::open(cx, &[("a.ts", "first\nneedle\n")]);
    work.new_search("needle");
    fs::write(work.root.path().join("a.ts"), "other\nneedle\n").unwrap();
    work.keys("down down");
    work.until(|view| {
        matches!(
            view.find_window.preview.source,
            Some(Err(Unavailable::Changed))
        )
    });
    assert!(work.visual.debug_bounds("find-preview-message").is_some());
    assert!(work.visual.debug_bounds("find-preview-line-1").is_none());
    work.keys("cmd-r");
    work.finished();
    work.preview_ready();
    work.read(|view, _| {
        assert_eq!(
            view.find_window
                .preview
                .source
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .buffer
                .serialize(),
            "other\nneedle\n"
        );
    });
}

#[gpui::test]
fn the_preview_hides_below_its_minimum_width_and_the_tree_takes_the_row(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.new_search("needle");
    work.keys("down down tab");
    work.preview_ready();
    let a = ThemeAdapter::new(Appearance::Dark);
    let min_width =
        a.scales.metric.find_window_tree_width + a.scales.metric.find_window_preview_min_width;
    let viewport_width = min_width + 2. * a.scales.metric.stripe_width;
    work.visual
        .simulate_resize(size(length(viewport_width), length(800.)));
    work.visual.run_until_parked();
    assert_eq!(
        work.visual
            .debug_bounds("find-results-list")
            .unwrap()
            .size
            .width,
        length(a.scales.metric.find_window_tree_width)
    );
    assert_eq!(
        work.visual.debug_bounds("find-preview").unwrap().size.width,
        length(a.scales.metric.find_window_preview_min_width)
    );
    work.visual
        .simulate_resize(size(length(viewport_width - 1.), length(800.)));
    work.visual.run_until_parked();
    assert!(work.visual.debug_bounds("find-preview").is_none());
    assert_eq!(
        work.visual
            .debug_bounds("find-results-list")
            .unwrap()
            .size
            .width,
        length(min_width - 1.)
    );
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Tree));
}

#[gpui::test]
fn the_preview_fills_the_panel_height_at_the_default_and_minimum_dock_heights(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.new_search("needle");
    work.keys("down down");
    work.preview_ready();
    let a = ThemeAdapter::new(Appearance::Dark);
    let m = &a.scales.metric;
    for height in [m.dock_height_default, m.dock_height_min] {
        work.update(|view, window, cx| {
            view.resize_dock(height, cx.global::<ThemeAdapter>(), window);
            cx.notify();
        });
        let tree = work.visual.debug_bounds("find-results-list").unwrap();
        let preview = work.visual.debug_bounds("find-preview").unwrap();
        assert_eq!(preview.origin.y, tree.origin.y);
        assert_eq!(preview.size.height, tree.size.height);
        assert!(preview.size.height >= length(2. * m.tree_row_height));
    }
}

#[gpui::test]
fn only_visible_preview_rows_are_shaped_for_a_long_file(cx: &mut TestAppContext) {
    let text = format!(
        "{}needle\n{}",
        "before\n".repeat(2500),
        "after\n".repeat(2500)
    );
    let mut work = Workbench::open(cx, &[("a.ts", &text)]);
    work.new_search("needle");
    work.keys("down down");
    work.preview_ready();
    work.update(|view, _, cx| {
        let preview = &view.find_window.preview;
        assert_eq!(
            preview.source.as_ref().unwrap().as_ref().unwrap().lines,
            2490..2511
        );
        preview.built_rows.set(0);
        cx.notify();
    });
    work.read(|view, _| assert!((1..21).contains(&view.find_window.preview.built_rows.get())));
    assert!(work.visual.debug_bounds("find-preview-line-2500").is_some());
}

#[gpui::test]
fn the_preview_takes_tab_focus_scrolls_and_opens_the_source(cx: &mut TestAppContext) {
    let text = format!("{}needle\n{}", "before\n".repeat(12), "after\n".repeat(12));
    let mut work = Workbench::open(cx, &[("a.ts", &text)]);
    work.new_search("needle");
    work.keys("down down tab");
    work.preview_ready();
    let state = |view: &Foundation, _: &App| {
        (
            view.find_window.focus,
            selected_row(view),
            view.find_window
                .preview
                .scroll
                .0
                .borrow()
                .base_handle
                .offset()
                .y,
        )
    };
    let before = work.read(state);
    assert_eq!(before.0, Focus::Preview);
    work.keys("pageup");
    let after = work.read(state);
    assert_eq!(after.1, before.1);
    assert!(after.2 > before.2);
    work.keys("down");
    assert!(work.read(state).2 < after.2);
    work.keys("enter");
    work.until(|view| view.editor_focused() && view.documents.active().is_some());
    work.read(|view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(doc.selections.selections[0].range(), 84..90);
    });
}

#[gpui::test]
fn cmd_shift_f_shows_the_find_tab_and_focuses_the_query(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle")]);
    work.keys("cmd-shift-f");
    work.read(|view, _| {
        assert!(view.dock.showing(ToolWindowId::Find));
        assert!(view.find_window_focused());
        assert_eq!(view.find_window.focus, Focus::Query);
        assert!(view.text_target().is_some());
    });
    assert!(work.visual.debug_bounds("find-query").is_some());
}

#[gpui::test]
fn the_query_is_seeded_from_a_single_line_selection_or_the_word_at_the_caret(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle string")]);
    work.open_file("a.txt");
    work.keys("cmd-shift-f");
    work.read(|view, _| assert_eq!(view.text_target().unwrap().text(), "needle"));
    work.keys("escape");
    work.update(|view, _, cx| {
        let id = view.documents.active.unwrap();
        view.documents.get_mut(id).unwrap().selections.selections[0] = tempest_text::Selection {
            anchor: 7,
            head: 13,
        };
        cx.notify();
    });
    work.keys("cmd-shift-f");
    work.read(|view, _| assert_eq!(view.text_target().unwrap().text(), "string"));
}

#[gpui::test]
fn cmd_3_opens_and_toggles_the_empty_find_tab(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-3");
    assert!(work.visual.debug_bounds("dock-tab-find").is_some());
    assert!(work.visual.debug_bounds("dock-empty").is_some());
    work.read(|view, _| {
        assert!(view.find_window_focused());
        assert!(view.find_window.window.active().is_none());
    });
    work.keys("cmd-3");
    assert!(work.visual.debug_bounds("dock").is_none());
}

#[gpui::test]
fn typing_runs_a_debounced_search_and_fills_the_tree_in_path_order(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("z.ts", "needle"), ("a.ts", "needle")]);
    work.keys("cmd-shift-f");
    work.input("needle");
    work.read(|view, _| assert!(view.find_window.pending.is_some()));
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(249));
    work.visual.run_until_parked();
    assert_eq!(work.matches(), 0);
    work.finished();
    assert_eq!(work.paths(), ["a.ts", "z.ts"]);
    assert_eq!(work.matches(), 2);
}

#[gpui::test]
fn case_words_and_regex_toggles_change_the_results(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "foo FOO foobar fOo7 foo9")]);
    work.search("foo");
    assert_eq!(work.matches(), 5);
    work.click("find-case");
    work.finished();
    assert_eq!(work.matches(), 3);
    work.click("find-word");
    work.finished();
    assert_eq!(work.matches(), 1);
    work.click("find-regex");
    work.keys("cmd-a");
    work.input("foo[0-9]");
    work.finished();
    assert_eq!(work.matches(), 1);
}

#[gpui::test]
fn the_mask_ts_but_not_spec_ts_filters_real_search_results(cx: &mut TestAppContext) {
    let files = [
        ("a.ts", "needle"),
        ("a.spec.ts", "needle"),
        ("a.js", "needle"),
        ("src/deep.ts", "needle"),
    ];
    let mut work = Workbench::open(cx, &files);
    work.search("needle");
    work.keys("tab");
    work.input("*.ts,!*.spec.ts");
    work.finished();
    assert_eq!(work.paths(), ["a.ts", "src/deep.ts"]);
}

#[gpui::test]
fn a_directory_scope_limits_results_and_keeps_parent_gitignore_rules(cx: &mut TestAppContext) {
    let files = [
        ("a.ts", "needle"),
        ("src/a.ts", "needle"),
        ("src/a.hidden.ts", "needle"),
        (".gitignore", "*.hidden.ts"),
    ];
    let mut work = Workbench::open(cx, &files);
    work.search("needle");
    work.keys("tab");
    work.input("*.ts");
    work.finished();
    assert_eq!(work.paths(), ["a.ts", "src/a.ts"]);
    work.choose_scope("Directory");
    work.input("src");
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
}

#[gpui::test]
fn the_scope_button_opens_the_picker_with_directory_first(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f");
    let trigger = work.visual.debug_bounds("find-scope").unwrap();
    work.click("find-scope");
    work.read(|view, _| {
        let picker = view.scope_picker().unwrap();
        assert_eq!(picker.site, crate::scope_picker::Site::Find);
        assert_eq!(picker.rows[0].label, "Directory…");
        assert_eq!(picker.rows[1].label, "Project Files");
        assert!(picker.rows[1].checked);
    });
    let picker = work.visual.debug_bounds("scope-picker").unwrap();
    let border = length(ThemeAdapter::new(Appearance::Dark).scales.border.hairline);
    let below = picker.top() - trigger.bottom();
    let above = trigger.top() - picker.bottom();
    assert!(
        (-border..=border).contains(&below) || (-border..=border).contains(&above),
        "picker {picker:?} must meet its trigger {trigger:?}"
    );
}

#[gpui::test]
fn a_user_scope_limits_results_and_combines_with_file_masks(cx: &mut TestAppContext) {
    let mut work = Workbench::open(
        cx,
        &[
            ("src/a.ts", "needle"),
            ("src/a.spec.ts", "needle"),
            ("src/a.js", "needle"),
            ("lib/b.ts", "needle"),
        ],
    );
    work.install_scopes(&[("Source", "src/** && !**/*.spec.ts")], &[]);
    work.search("needle");
    work.keys("tab");
    work.input("*.ts");
    work.finished();
    work.choose_scope("Source");
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
}

#[gpui::test]
fn choosing_directory_shows_the_directory_field_and_clears_the_scope(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.keys("cmd-shift-f");
    work.choose_scope("Source");
    assert_eq!(work.scope(), Some(ScopeRef::User("Source".into())));
    assert!(work.visual.debug_bounds("find-directory").is_none());
    work.choose_scope("Directory");
    assert_eq!(work.scope(), None);
    assert!(work.visual.debug_bounds("find-directory").is_some());
    work.choose_scope("Source");
    assert!(work.visual.debug_bounds("find-directory").is_none());
}

#[gpui::test]
fn choosing_directory_focuses_the_directory_field(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f");
    work.choose_scope("Directory");
    work.input("src");
    work.read(|view, _| {
        assert!(view.find_window_focused());
        assert_eq!(view.find_window.focus, Focus::Directory);
        assert_eq!(view.text_target().unwrap().text(), "src");
    });
}

#[gpui::test]
fn open_files_are_snapshotted_when_the_search_starts(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle"), ("b.ts", "needle")]);
    work.search("needle");
    work.open_file("a.ts");
    work.choose_scope("Open Files");
    assert_eq!(work.scope(), Some(ScopeRef::BuiltIn(BuiltIn::OpenFiles)));
    work.update(|view, _, cx| view.start_text_find(cx));
    work.open_file("b.ts");
    work.finished();
    assert_eq!(work.paths(), ["a.ts"]);
    work.update(|view, _, cx| view.start_text_find(cx));
    work.finished();
    assert_eq!(work.paths(), ["a.ts", "b.ts"]);
}

#[gpui::test]
fn a_deleted_scope_stops_the_search_with_an_error(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.search("needle");
    work.choose_scope("Source");
    work.finished();
    work.install_scopes(&[], &[]);
    work.scope_error("Scope 'Source' no longer exists");
}

#[gpui::test]
fn recreating_the_selected_scope_reruns_find(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle"), ("lib/b.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.search("needle");
    work.choose_scope("Source");
    work.finished();
    work.install_scopes(&[], &[]);
    work.scope_error("Scope 'Source' no longer exists");
    work.install_scopes(&[("Source", "lib/**")], &[]);
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert_eq!(
            session.header.error, None,
            "recreating the scope must clear the error"
        );
    });
    work.finished();
    assert_eq!(work.paths(), ["lib/b.ts"]);
}

#[gpui::test]
fn an_invalid_scope_stops_the_search_with_an_error(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.search("needle");
    work.choose_scope("Source");
    work.finished();
    work.install_scopes(&[("Source", "src/** &&")], &[]);
    work.scope_error("Scope 'Source' has an invalid pattern");
}

#[gpui::test]
fn editing_the_selected_scopes_pattern_reruns_find(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle"), ("lib/b.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.search("needle");
    work.choose_scope("Source");
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
    work.install_scopes(&[("Source", "lib/**")], &[]);
    work.finished();
    assert_eq!(work.paths(), ["lib/b.ts"]);
}

#[gpui::test]
fn a_renamed_scope_keeps_the_find_selection(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("src/a.ts", "needle")]);
    work.install_scopes(&[("Source", "src/**")], &[]);
    work.search("needle");
    work.choose_scope("Source");
    work.finished();
    let epoch = work.read(|view, _| view.find_window.window.active().unwrap().run.epoch);
    assert_eq!(work.paths(), ["src/a.ts"]);
    fs::write(
        work.root.path().join(CONFIG_PATH),
        r#"{"scopes":[{"name":"Code","pattern":"src/**"}]}"#,
    )
    .unwrap();
    let file = ScopeFile::load(work.root.path());
    work.update(|view, _, cx| {
        view.install_scopes(file, &[("Source".into(), "Code".into())], cx);
        let session = view.find_window.window.active().unwrap();
        let wanted = view.find_window.wanted.get(&session.id);
        assert_eq!(
            wanted.and_then(|query| query.scope.as_ref()),
            Some(&ScopeRef::User("Code".into())),
        );
        assert_eq!(session.run.epoch, epoch, "the search restarted");
        assert!(matches!(session.run.status, Status::Done(_)));
    });
    assert_eq!(work.scope(), Some(ScopeRef::User("Code".into())));
    work.read(|view, _| assert!(view.find_window.pending.is_none()));
    assert_eq!(work.paths(), ["src/a.ts"]);
}

#[gpui::test]
fn changed_files_without_git_is_disabled_and_stops_find_with_an_error(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    work.click("find-scope");
    work.read(|view, _| {
        let picker = view.scope_picker().unwrap();
        let row = picker
            .rows
            .iter()
            .find(|row| row.label == "Changed Files")
            .unwrap();
        assert!(!row.enabled);
        assert_eq!(row.reason, Some("No Git repository"));
    });
    work.keys("escape");
    work.update(|view, window, cx| {
        view.set_find_scope(Some(ScopeRef::BuiltIn(BuiltIn::ChangedFiles)), window, cx);
        view.start_text_find(cx);
    });
    work.scope_error("No Git repository");
}

#[gpui::test]
fn the_tests_and_current_file_built_ins_limit_find(cx: &mut TestAppContext) {
    let mut work = Workbench::open(
        cx,
        &[
            ("src/a.ts", "needle"),
            ("src/a.test.ts", "needle"),
            ("src/__tests__/b.ts", "needle"),
        ],
    );
    work.search("needle");
    work.choose_scope("Tests");
    work.finished();
    assert_eq!(work.paths(), ["src/__tests__/b.ts", "src/a.test.ts"]);
    work.open_file("src/a.ts");
    work.choose_scope("Current File");
    work.update(|view, _, cx| view.start_text_find(cx));
    work.finished();
    assert_eq!(work.paths(), ["src/a.ts"]);
}

#[gpui::test]
fn a_vietnamese_scope_finds_files_stored_decomposed(cx: &mut TestAppContext) {
    use unicode_normalization::UnicodeNormalization;

    let decomposed: String = "tài-liệu/ghi-chú.md".nfd().collect();
    let mut work = Workbench::open(cx, &[(&decomposed, "needle"), ("docs/a.md", "needle")]);
    work.install_scopes(&[("Ghi chú", "tài-liệu/ || ghi-chú.md")], &[]);
    work.search("needle");
    work.choose_scope("Ghi");
    work.finished();
    let paths = work.paths();
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert_eq!(paths[0].nfc().collect::<String>(), "tài-liệu/ghi-chú.md");
}

#[gpui::test]
fn changed_files_find_includes_a_decomposed_modified_path(cx: &mut TestAppContext) {
    use tempest_git::{Change, Entry, Head, Sequence};
    use unicode_normalization::UnicodeNormalization;

    let composed = "ghi-chú.md";
    let decomposed: String = composed.nfd().collect();
    let mut work = Workbench::open(cx, &[(&decomposed, "needle"), ("other.md", "needle")]);
    let root = work.root.path().canonicalize().unwrap();
    work.update(|view, _, _| {
        assert!(view.apply_git_snapshot(Ok(crate::state::git::Ready {
            worktree: root,
            head: Head {
                branch: None,
                oid: None
            },
            entries: vec![Entry::Tracked {
                path: composed.into(),
                orig_path: None,
                index: Change::Unmodified,
                worktree: Change::Modified,
            }],
            sequence: Sequence::None,
        })));
    });
    work.search("needle");
    work.choose_scope("Changed Files");
    work.finished();
    assert_eq!(work.paths(), [decomposed]);
}

#[gpui::test]
fn a_pinned_session_does_not_open_the_picker(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    work.click("find-pin");
    work.click("find-scope");
    assert!(work.read(|view, _| view.find_window.window.active().unwrap().pinned));
    assert!(work.visual.debug_bounds("scope-picker").is_none());
}

#[gpui::test]
fn closing_the_picker_returns_focus_to_the_find_header(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f tab");
    work.click("find-scope");
    assert!(work.visual.debug_bounds("scope-picker").is_some());
    work.keys("escape");
    work.input("*.ts");
    work.read(|view, _| {
        assert!(view.find_window_focused());
        assert_eq!(view.find_window.focus, Focus::Masks);
        assert_eq!(view.text_target().unwrap().text(), "*.ts");
    });
}

#[gpui::test]
fn an_invalid_regex_or_glob_shows_in_the_header_and_keeps_the_last_tree(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    work.click("find-regex");
    work.keys("cmd-a");
    work.input("(");
    work.until(|view| {
        view.find_window
            .window
            .active()
            .unwrap()
            .header
            .error
            .is_some()
    });
    assert_eq!(work.matches(), 1);
    work.keys("cmd-a");
    work.input("needle");
    work.finished();
    work.keys("tab");
    work.input("[");
    work.until(|view| {
        view.find_window
            .window
            .active()
            .unwrap()
            .header
            .error
            .as_ref()
            .is_some_and(|error| error.contains("Invalid glob"))
    });
    assert_eq!(work.matches(), 1);
    assert!(work.visual.debug_bounds("find-status").is_some());
}

#[gpui::test]
fn unsaved_text_in_an_open_buffer_is_searched(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "on disk")]);
    work.open_file("a.ts");
    work.keys("cmd-a");
    work.input("onlyunsaved");
    work.keys("cmd-shift-f");
    work.finished();
    assert_eq!(work.paths(), ["a.ts"]);
    assert_eq!(work.matches(), 1);
    assert_eq!(
        fs::read_to_string(work.root.path().join("a.ts")).unwrap(),
        "on disk"
    );
}

#[gpui::test]
fn a_capped_search_says_so_and_no_matches_show_the_empty_result(cx: &mut TestAppContext) {
    let text = "needle\n".repeat(20_001);
    let mut work = Workbench::open(cx, &[("a.txt", &text)]);
    work.search("needle");
    assert_eq!(work.matches(), 20_000);
    work.read(|view, _| {
        assert_eq!(
            status_text(view.find_window.window.active().unwrap(), false),
            "Results capped at 20,000"
        )
    });
    work.keys("cmd-a");
    work.input("absent");
    work.finished();
    work.read(|view, _| {
        assert_eq!(
            status_text(view.find_window.window.active().unwrap(), false),
            "No matches"
        )
    });
}

fn file_event(path: &str) -> tempest_project::FileMatches {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join(path), "needle\n").unwrap();
    let events = Mutex::new(Vec::new());
    let root = root.path().canonicalize().unwrap();
    tempest_project::search_project(
        &tempest_project::SearchRequest {
            root,
            pattern: "needle".into(),
            options: Default::default(),
            include: vec![],
            exclude: vec![],
            include_node_modules: false,
            replace_with: None,
        },
        &AtomicBool::new(false),
        &|file| events.lock().unwrap().push(file),
    )
    .unwrap();
    events.into_inner().unwrap().pop().unwrap()
}

#[gpui::test]
fn only_visible_rows_are_built_for_a_five_thousand_row_tree(cx: &mut TestAppContext) {
    let text = "needle\n".repeat(5000);
    let mut work = Workbench::open(cx, &[("a.txt", &text)]);
    work.search("needle");
    assert_eq!(work.matches(), 5000);
    work.read(|view, _| {
        let built = view.find_window.built_rows.get();
        assert!((1..1000).contains(&built), "built {built} rows");
    });
    assert!(work.visual.debug_bounds("find-result-0").is_some());
    assert!(work.visual.debug_bounds("find-result-4999").is_none());
}

#[gpui::test]
fn editing_the_query_cancels_the_running_search(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "needle new")]);
    work.keys("cmd-shift-f");
    let cancelled = Arc::new(AtomicBool::new(false));
    work.update(|view, _, cx| {
        view.find_window.pending.take();
        let session = view.find_window.window.active_mut().unwrap();
        let id = session.id;
        let epoch = session.restart();
        view.attach_find_drain(
            id,
            epoch,
            Arc::new(Mutex::new(Inbox::default())),
            cancelled.clone(),
            Default::default(),
            cx,
        );
    });
    work.input("new");
    assert!(cancelled.load(Ordering::Relaxed));
    work.finished();
    assert_eq!(work.matches(), 1);
}

#[gpui::test]
fn a_batch_from_a_cancelled_run_never_reaches_the_tree(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f");
    work.update(|view, _, cx| {
        view.find_window.pending.take();
        let session = view.find_window.window.active_mut().unwrap();
        let id = session.id;
        let old = session.restart();
        session.restart();
        view.attach_find_drain(
            id,
            old,
            Arc::new(Mutex::new(Inbox {
                files: vec![file_event("late.txt")],
                ..Inbox::default()
            })),
            Arc::new(AtomicBool::new(false)),
            Default::default(),
            cx,
        );
    });
    work.visual
        .executor()
        .advance_clock(Duration::from_millis(32));
    work.visual.run_until_parked();
    assert!(work.paths().is_empty());
    work.read(|view, _| assert!(view.find_window.live.is_empty()));
}

#[gpui::test]
fn many_files_arrive_in_one_notify_per_tick(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f");
    work.keys("down");
    let inbox = Arc::new(Mutex::new(Inbox::default()));
    let observed = Rc::new(Cell::new(0));
    let _observer = work.update(|view, _, cx| {
        view.find_window.pending.take();
        let session = view.find_window.window.active_mut().unwrap();
        let id = session.id;
        let epoch = session.restart();
        view.attach_find_drain(
            id,
            epoch,
            inbox.clone(),
            Arc::new(AtomicBool::new(false)),
            Default::default(),
            cx,
        );
        let owner = cx.entity();
        let observed = observed.clone();
        cx.observe(&owner, move |_, _, _| observed.set(observed.get() + 1))
    });
    inbox
        .lock()
        .unwrap()
        .files
        .extend([file_event("b.txt"), file_event("c.txt")]);
    let tick = |work: &mut Workbench| {
        work.visual
            .executor()
            .advance_clock(Duration::from_millis(32));
        work.visual.run_until_parked();
    };
    let prior = observed.get();
    tick(&mut work);
    assert_eq!(work.paths(), ["b.txt", "c.txt"]);
    assert_eq!(observed.get(), prior + 1);
    tick(&mut work);
    assert_eq!(observed.get(), prior + 1);
    work.keys("down down");
    let selected = work.read(|view, _| view.find_window.window.active().unwrap().selected.clone());
    inbox.lock().unwrap().files.push(file_event("a.txt"));
    tick(&mut work);
    work.read(|view, _| {
        let session = view.find_window.window.active().unwrap();
        assert_eq!(session.selected, selected);
        assert_eq!(session.tree.index_of(selected.as_ref().unwrap()), Some(3));
    });
}

#[gpui::test]
fn arrows_enter_and_f4_move_and_open_the_source_at_the_match(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "x needle\nneedle")]);
    work.open_file("a.txt");
    work.keys("cmd-shift-f");
    work.keys("cmd-a");
    work.input("needle");
    work.finished();
    for key in ["enter", "f4"] {
        work.field(Focus::Query);
        work.keys("down down");
        work.read(|view, _| {
            let session = view.find_window.window.active().unwrap();
            assert_eq!(
                session.tree.index_of(session.selected.as_ref().unwrap()),
                Some(1)
            );
        });
        work.keys(key);
        work.read(|view, _| {
            assert!(view.editor_focused());
            assert_eq!(
                view.documents.active().unwrap().selections.selections[0].range(),
                2..8
            );
        });
    }
}

#[gpui::test]
fn opening_a_match_in_a_closed_file_selects_it_after_the_file_loads(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "x needle")]);
    work.search("needle");
    work.keys("down down f4");
    work.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.selections.selections[0].range() == (2..8))
    });
}

#[gpui::test]
fn tab_cycles_the_header_fields_and_the_tree_and_escape_focuses_the_editor(
    cx: &mut TestAppContext,
) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f tab");
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Masks));
    work.choose_scope("Directory");
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Directory));
    work.keys("tab");
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Tree));
    work.keys("tab");
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Query));
    work.keys("escape");
    work.read(|view, _| assert!(view.editor_focused()));
}

#[gpui::test]
fn cmd_a_cmd_c_cmd_v_and_cmd_z_edit_the_query_with_dock_focus(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[]);
    work.keys("cmd-shift-f");
    work.input("needle");
    work.keys("cmd-a cmd-c backspace cmd-v");
    work.read(|view, _| assert_eq!(view.text_target().unwrap().text(), "needle"));
    work.keys("cmd-z");
    work.read(|view, _| assert_eq!(view.text_target().unwrap().text(), ""));
}

fn telex_field(cx: &mut TestAppContext, focus: Focus) -> Workbench {
    let mut work = Workbench::open(
        cx,
        &[
            ("other/tiếng", "needle tiếng"),
            ("tiếng/file.txt", "needle tiếng"),
            ("other.txt", "needle"),
        ],
    );
    // The query test starts with an empty field. The other fields qualify a real query.
    if focus == Focus::Query {
        work.keys("cmd-shift-f");
    } else {
        work.search("needle");
        match focus {
            Focus::Masks => work.keys("tab"),
            Focus::Directory => work.choose_scope("Directory"),
            _ => unreachable!(),
        }
    }
    work.read(|view, _| assert_eq!(view.find_window.focus, focus));
    work.mark();
    work
}

macro_rules! ime_checks {
    ($focus:ident, $mark:ident, $enter:ident, $escape:ident, $tab:ident, $candidate:ident) => {
        #[gpui::test]
        fn $mark(cx: &mut TestAppContext) {
            let mut work = telex_field(cx, Focus::$focus);
            work.read(|view, _| {
                let input = view.text_target().unwrap();
                assert!(input.buffer.is_empty());
                assert_eq!(input.text(), "tiếng");
            });
            work.finished();
            let expected: &[&str] = match Focus::$focus {
                Focus::Query => &["other/tiếng", "tiếng/file.txt"],
                Focus::Masks => &["other/tiếng"],
                Focus::Directory => &["tiếng/file.txt"],
                _ => unreachable!(),
            };
            assert_eq!(work.paths(), expected);
            work.read(|view, _| assert!(view.text_target().unwrap().composition().is_some()));
        }

        #[gpui::test]
        fn $enter(cx: &mut TestAppContext) {
            let mut work = telex_field(cx, Focus::$focus);
            let epoch = work.read(|view, _| view.find_window.window.active().unwrap().run.epoch);
            work.keys("enter");
            work.read(|view, _| {
                assert!(view.find_window_focused());
                assert_eq!(view.find_window.focus, Focus::$focus);
                let input = view.text_target().unwrap();
                assert!(input.composition().is_none());
                assert_eq!(input.buffer.serialize(), "tiếng");
                assert_eq!(view.find_window.window.active().unwrap().run.epoch, epoch);
            });
        }

        #[gpui::test]
        fn $escape(cx: &mut TestAppContext) {
            let mut work = telex_field(cx, Focus::$focus);
            work.keys("escape");
            work.read(|view, _| {
                assert!(view.find_window_focused());
                assert_eq!(view.find_window.focus, Focus::$focus);
                let input = view.text_target().unwrap();
                assert!(input.composition().is_none());
                assert!(input.buffer.is_empty());
            });
        }

        #[gpui::test]
        fn $tab(cx: &mut TestAppContext) {
            let mut work = telex_field(cx, Focus::$focus);
            work.keys("tab");
            work.read(|view, _| {
                assert_eq!(view.find_window.focus, Focus::$focus);
                let input = view.text_target().unwrap();
                assert!(input.composition().is_none());
                assert_eq!(input.buffer.serialize(), "tiếng");
            });
        }

        #[gpui::test]
        fn $candidate(cx: &mut TestAppContext) {
            let mut work = telex_field(cx, Focus::$focus);
            let field = work.visual.debug_bounds(Focus::$focus.selector()).unwrap();
            work.update(|view, window, cx| {
                let range = view.marked_text_range(window, cx).unwrap();
                let bounds = view.input.line_bounds.unwrap();
                let candidate = view.bounds_for_range(range, bounds, window, cx).unwrap();
                let line = length(cx.global::<ThemeAdapter>().scales.typography.ui_md.line);
                assert_eq!(candidate.bottom(), bounds.top() + line);
                assert!(candidate.top() >= field.top() && candidate.bottom() <= field.bottom());
                assert!(candidate.left() >= field.left() && candidate.right() <= field.right());
                assert!(candidate.size.width > gpui::Pixels::ZERO);
            });
        }
    };
}

ime_checks!(
    Query,
    query_field_marks_telex_text,
    enter_while_composing_in_the_query_field_commits_without_running,
    escape_while_composing_in_the_query_field_cancels_the_mark_and_keeps_focus,
    tab_while_composing_in_the_query_field_commits_the_mark_without_moving,
    the_candidate_window_sits_under_the_query_field
);
ime_checks!(
    Masks,
    mask_field_marks_telex_text,
    enter_while_composing_in_the_mask_field_commits_without_running,
    escape_while_composing_in_the_mask_field_cancels_the_mark_and_keeps_focus,
    tab_while_composing_in_the_mask_field_commits_the_mark_without_moving,
    the_candidate_window_sits_under_the_mask_field
);
ime_checks!(
    Directory,
    directory_field_marks_telex_text,
    enter_while_composing_in_the_directory_field_commits_without_running,
    escape_while_composing_in_the_directory_field_cancels_the_mark_and_keeps_focus,
    tab_while_composing_in_the_directory_field_commits_the_mark_without_moving,
    the_candidate_window_sits_under_the_directory_field
);

#[gpui::test]
fn cmd_shift_f_while_composing_in_the_editor_commits_the_mark_first(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.txt", "")]);
    work.open_file("a.txt");
    work.mark();
    work.keys("cmd-shift-f");
    work.read(|view, _| {
        assert!(view.composition().is_none());
        assert_eq!(
            view.documents
                .active()
                .unwrap()
                .buffer
                .as_ref()
                .unwrap()
                .serialize(),
            "tiếng"
        );
        assert_eq!(view.text_target().unwrap().text(), "tiếng");
    });
}

fn selected_row(view: &Foundation) -> Option<usize> {
    let session = view.find_window.window.active()?;
    session.tree.index_of(session.selected.as_ref()?)
}

#[gpui::test]
fn right_expands_and_left_collapses_or_moves_to_the_file(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle needle")]);
    work.search("needle");
    work.keys("down down left");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(0));
    work.keys("left");
    work.read(|view, _| assert_eq!(view.find_window.window.active().unwrap().tree.len(), 1));
    work.keys("right");
    work.read(|view, _| assert_eq!(view.find_window.window.active().unwrap().tree.len(), 3));
    work.keys("right");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(1));
}

#[gpui::test]
fn cmd_equals_and_cmd_minus_expand_and_collapse_all_inside_the_window(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle"), ("b.ts", "needle")]);
    work.search("needle");
    let inspect = |work: &Workbench| {
        work.read(|view, cx| {
            (
                view.find_window.window.active().unwrap().tree.len(),
                cx.global::<ThemeAdapter>().scales.typography.code_md.size,
            )
        })
    };
    let (_, font) = inspect(&work);
    work.keys("down down cmd--");
    assert_eq!(inspect(&work), (2, font));
    assert_eq!(work.read(|view, _| selected_row(view)), Some(0));
    work.keys("cmd-=");
    assert_eq!(inspect(&work), (4, font));
}

#[gpui::test]
fn cmd_equals_still_zooms_the_editor_when_the_window_is_not_focused(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.open_file("a.ts");
    work.keys("cmd-shift-f");
    work.finished();
    let size = |work: &Workbench| {
        work.read(|_, cx| cx.global::<ThemeAdapter>().scales.typography.code_md.size)
    };
    let before = size(&work);
    work.keys("escape");
    work.keys("cmd-=");
    assert_eq!(size(&work), before + 1.);
    work.read(|view, _| assert_eq!(view.find_window.window.active().unwrap().tree.len(), 2));
}

#[gpui::test]
fn cmd_alt_down_steps_to_the_next_occurrence_and_expands_its_file(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle"), ("b.ts", "needle")]);
    work.search("needle");
    work.keys("down cmd-- alt-cmd-down");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(1));
    work.keys("alt-cmd-down");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(3));
    work.keys("alt-cmd-up");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(1));
}

#[gpui::test]
fn cmd_alt_down_in_the_editor_still_adds_a_caret(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle\nneedle\n")]);
    work.open_file("a.ts");
    work.keys("cmd-shift-f");
    work.finished();
    work.keys("escape alt-cmd-down");
    work.read(|view, _| {
        assert_eq!(
            view.documents.active().unwrap().selections.selections.len(),
            2
        );
        assert!(selected_row(view).is_none());
    });
}

#[gpui::test]
fn next_occurrence_from_the_palette_opens_it_in_the_editor(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("b.ts", "x needle")]);
    work.search("needle");
    work.keys("escape");
    work.keys("cmd-shift-p");
    work.input("Next Occurrence");
    work.read(|view, _| {
        let popup = view.popup.as_ref().unwrap();
        let row = popup.state.filtered[popup.state.selected.unwrap()].index;
        assert_eq!(
            popup.actions[row],
            crate::state::actions::ActionId::NextOccurrence
        );
    });
    work.keys("enter");
    work.visual
        .update(|window, app| window.simulate_next_frame(app));
    work.visual.run_until_parked();
    work.until(|view| {
        view.documents
            .active()
            .is_some_and(|doc| doc.selections.selections[0].range() == (2..8))
    });
}

#[gpui::test]
fn backspace_and_delete_toggle_exclusion_on_an_occurrence_a_file_and_back(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle needle")]);
    work.search("needle");
    let excluded = |work: &Workbench| {
        work.read(|view, _| view.find_window.window.active().unwrap().excluded.len())
    };
    work.keys("down down backspace");
    assert_eq!(excluded(&work), 1);
    work.keys("delete");
    assert_eq!(excluded(&work), 0);
    work.keys("left delete");
    assert_eq!(excluded(&work), 2);
    work.keys("backspace");
    assert_eq!(excluded(&work), 0);
}

#[gpui::test]
fn backspace_in_the_query_field_deletes_a_character_and_excludes_nothing(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    work.keys("down down tab");
    work.read(|view, _| assert_eq!(view.find_window.focus, Focus::Preview));
    work.keys("tab backspace");
    work.read(|view, _| {
        assert_eq!(view.text_target().unwrap().text(), "needl");
        assert!(
            view.find_window
                .window
                .active()
                .unwrap()
                .excluded
                .is_empty()
        );
    });
}

#[test]
fn an_excluded_row_is_painted_struck_through() {
    let a = ThemeAdapter::new(Appearance::Dark);
    let excluded = super::result_highlight(true, &a);
    let included = super::result_highlight(false, &a);
    assert_eq!(
        excluded.color,
        Some(crate::theme_adapter::color(a.theme.color.text_muted))
    );
    assert_eq!(
        excluded.strikethrough.unwrap().thickness,
        length(a.scales.border.hairline)
    );
    assert!(included.strikethrough.is_none());
}

#[gpui::test]
fn page_keys_move_the_selection_by_a_visible_page(cx: &mut TestAppContext) {
    let text = "needle\n".repeat(80);
    let mut work = Workbench::open(cx, &[("a.ts", &text)]);
    work.search("needle");
    work.keys("down");
    let page = work.read(|view, app| view.find_page_rows(app));
    assert!(page > 1);
    work.keys("pagedown");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(page));
    work.keys("pagedown");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(2 * page));
    work.keys("pageup");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(page));
    work.keys("end");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(80));
    work.keys("home");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(0));
}

#[gpui::test]
fn a_tree_of_thousands_of_files_stays_virtualised_at_its_end_and_after_expand_all(
    cx: &mut TestAppContext,
) {
    let names: Vec<String> = (0..1500).map(|n| format!("src/f{n:04}.ts")).collect();
    let files: Vec<(&str, &str)> = names
        .iter()
        .map(|name| (name.as_str(), "needle\nneedle\n"))
        .collect();
    let mut work = Workbench::open(cx, &files);
    work.search("needle");
    assert_eq!(work.matches(), 3000);
    let rows = work.read(|view, _| view.find_window.window.active().unwrap().tree.len());
    assert_eq!(rows, 4500);
    let rebuilt = |work: &mut Workbench, keys: &str| {
        work.update(|view, _, cx| {
            view.find_window.built_rows.set(0);
            cx.notify();
        });
        work.keys(keys);
        work.read(|view, _| view.find_window.built_rows.get())
    };
    let built = rebuilt(&mut work, "down end");
    assert_eq!(work.read(|view, _| selected_row(view)), Some(rows - 1));
    assert!((1..1000).contains(&built), "built {built} rows at the end");
    assert!(work.visual.debug_bounds("find-result-4499").is_some());
    assert!(work.visual.debug_bounds("find-result-0").is_none());
    let built = rebuilt(&mut work, "cmd-- cmd-= home");
    work.read(|view, _| assert_eq!(view.find_window.window.active().unwrap().tree.len(), rows));
    assert!(
        (1..1000).contains(&built),
        "built {built} rows after expand all"
    );
    assert!(work.visual.debug_bounds("find-result-0").is_some());
    assert!(work.visual.debug_bounds("find-result-4499").is_none());
}

#[gpui::test]
fn opening_a_result_from_a_maximised_dock_shows_the_editor(cx: &mut TestAppContext) {
    let mut work = Workbench::open(cx, &[("a.ts", "needle")]);
    work.search("needle");
    work.keys(r#"cmd-""#);
    assert!(work.visual.debug_bounds("editor-column").is_none());
    work.click("find-result-1");
    work.keys("enter");
    work.until(|view| view.documents_ready());
    assert!(work.visual.debug_bounds("editor-column").is_some());
    work.read(|view, _| assert!(view.editor_focused()));
}
