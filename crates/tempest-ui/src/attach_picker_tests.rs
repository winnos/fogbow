use gpui::{App, Entity, EntityInputHandler, Global, TestAppContext, VisualTestContext};
use std::{cell::RefCell, fs, path::Path};
use tempest_dap::{Inspector, InspectorPort, InspectorProcess};

use crate::{
    actions,
    attach_picker::{AttachRow, items, process_rows, ranked},
    debug_tests::{launch, node_fixture},
    foundation::Foundation,
    state::{
        actions::ActionId,
        debug::{DebugCommand, LaunchKind, Phase},
        theme::Appearance,
    },
    theme_adapter::ThemeAdapter,
};

#[derive(Default)]
struct PaintedQuery(RefCell<String>);

impl Global for PaintedQuery {}

pub(crate) fn record_painted_query(cx: &App, text: &str) {
    if let Some(query) = cx.try_global::<PaintedQuery>() {
        text.clone_into(&mut query.0.borrow_mut());
    }
}

fn assert_painted_query(visual: &mut VisualTestContext, expected: &str) {
    visual.update(|window, app| {
        app.set_global(PaintedQuery::default());
        window.refresh();
        window.draw(app).clear(app);
        assert_eq!(app.global::<PaintedQuery>().0.borrow().as_str(), expected);
    });
}

#[test]
fn the_typed_row_is_pinned_first_for_every_query() {
    for query in ["", "9330", "localhost:9555", "server"] {
        assert_eq!(ranked(&[], query)[0].index, 0, "{query:?}");
    }
}

#[test]
fn an_empty_query_offers_the_default_port() {
    let items = items(&[], "");
    assert_eq!(items[0].text, "Attach to 127.0.0.1:9229");
    assert!(items[0].enabled);
}

#[test]
fn a_typed_port_or_host_port_fills_the_typed_row() {
    for (query, address) in [
        ("9330", "127.0.0.1:9330"),
        ("localhost:9330", "127.0.0.1:9330"),
        ("[::1]:9330", "[::1]:9330"),
    ] {
        let items = items(&[], query);
        assert_eq!(items[0].text, format!("Attach to {address}"));
        assert!(items[0].enabled);
    }
}

#[test]
fn an_unparsable_query_disables_the_typed_row() {
    let items = items(&[], "server");
    assert_eq!(items[0].text, "Attach to host:port — type an address");
    assert!(!items[0].enabled);
}

fn dispatch_attach(visual: &mut VisualTestContext) {
    visual.update(|window, cx| window.dispatch_action(actions::action(ActionId::DebugAttach), cx));
    visual.run_until_parked();
}

fn open(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    open_with(owner, visual, Vec::new());
}

#[gpui::test]
fn the_command_palette_keeps_its_query_placeholder(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.update(|window, app| owner.update(app, |view, cx| view.open_palette(window, cx)));
    assert_painted_query(&mut visual, "Type a command name");
}

#[gpui::test]
fn the_attach_picker_paints_its_query_placeholder(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    assert_painted_query(&mut visual, "Filter Node processes or type host:port");
}

fn open_with(owner: &Entity<Foundation>, visual: &mut VisualTestContext, rows: Vec<AttachRow>) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.open_attach_picker_with(Some(rows), window, cx);
        });
    });
    visual.run_until_parked();
}

fn assert_attach(owner: &Entity<Foundation>, visual: &VisualTestContext, port: u16) {
    owner.read_with(visual, |view, _| {
        assert!(view.popup.is_none());
        let [DebugCommand::Launch(request)] = view.debug_commands() else {
            panic!(
                "expected one attach request, got {:?}",
                view.debug_commands()
            );
        };
        assert_eq!(
            request.target,
            LaunchKind::Attach {
                host: "127.0.0.1".into(),
                port,
            }
        );
    });
}

#[gpui::test]
fn the_attach_action_opens_the_picker_with_the_default_target(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.items[0].text, "Attach to 127.0.0.1:9229");
        assert_eq!(state.selected, Some(0));
    });
    assert!(visual.debug_bounds("picker-input").is_some());
}

#[gpui::test]
fn enter_on_the_typed_row_starts_an_attach_to_that_target(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.simulate_keystrokes("enter");
    assert_attach(&owner, &visual, 9229);
}

#[gpui::test]
fn typing_a_port_then_enter_attaches_to_loopback_on_that_port(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.simulate_input("9444");
    visual.simulate_keystrokes("enter");
    assert_attach(&owner, &visual, 9444);
}

#[gpui::test]
fn the_attach_action_is_disabled_while_a_session_is_live(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(
            !ActionId::DebugAttach
                .spec()
                .enabled(&view.action_context(), true)
        );
        assert!(view.popup.is_none());
        assert_eq!(view.debug_commands().len(), 1);
    });
}

#[gpui::test]
fn the_attach_action_reports_an_untrusted_folder(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, false);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none());
        assert!(view.debug_commands().is_empty());
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some(crate::npm_scripts::TRUST_NOTICE)
        );
    });
    assert!(visual.debug_bounds("debug-status").is_some());
}

#[gpui::test]
fn the_attach_action_reports_an_ending_session(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    launch(&fixture, cx);
    let owner = fixture.view(cx);
    owner.update(cx, |view, cx| {
        view.debug.controller.phase = Phase::Ending;
        cx.notify();
    });
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    visual.run_until_parked();
    dispatch_attach(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none());
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some("A debug session is already active")
        );
    });
    assert!(visual.debug_bounds("debug-status").is_some());
}

#[gpui::test]
fn an_attach_refused_after_the_picker_closes_shows_its_reason(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    owner.update(&mut visual, |view, _| {
        view.debug.controller.phase = Phase::Ending
    });
    visual.simulate_keystrokes("enter");
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none());
        assert!(view.debug_commands().is_empty());
        assert_eq!(
            view.debug.controller.failure.as_deref(),
            Some("A debug session is already active")
        );
    });
    assert!(visual.debug_bounds("debug-status").is_some());
}

fn mark(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    visual.update(|window, app| {
        owner.update(app, |view, cx| {
            view.replace_and_mark_text_in_range(None, "tiếng", None, window, cx);
        });
    });
    visual.run_until_parked();
}

#[gpui::test]
fn the_attach_picker_query_shows_telex_marked_text(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    mark(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.popup.as_ref().unwrap().state.query(), "tiếng");
        assert!(view.line_input.as_ref().unwrap().composition().is_some());
        let bounds = view.input.line_bounds.unwrap();
        assert!(bounds.size.width > gpui::Pixels::default());
    });
}

fn assert_composing_key(cx: &mut TestAppContext, key: &str, expected_text: &str) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    mark(&owner, &mut visual);
    visual.simulate_keystrokes(key);
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_some());
        let input = view.line_input.as_ref().unwrap();
        assert!(input.composition().is_none());
        assert_eq!(input.text(), expected_text);
        assert_eq!(view.popup.as_ref().unwrap().state.query(), expected_text);
        assert!(view.debug_commands().is_empty());
    });
}

#[gpui::test]
fn enter_while_composing_in_the_attach_picker_commits_the_mark_and_does_not_attach(
    cx: &mut TestAppContext,
) {
    assert_composing_key(cx, "enter", "tiếng");
}

#[gpui::test]
fn tab_while_composing_in_the_attach_picker_commits_the_mark(cx: &mut TestAppContext) {
    assert_composing_key(cx, "tab", "tiếng");
}

#[gpui::test]
fn escape_while_composing_in_the_attach_picker_clears_the_mark_and_keeps_the_picker(
    cx: &mut TestAppContext,
) {
    assert_composing_key(cx, "escape", "");
}

#[gpui::test]
fn escape_without_a_mark_closes_the_attach_picker(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.popup.is_none() && view.editor_focused());
        assert!(view.debug_commands().is_empty());
    });
}

fn scanned(pid: u32, cwd: &Path, script: &str) -> InspectorProcess {
    InspectorProcess {
        pid,
        argv: [
            "/opt/node/bin/node",
            "--require",
            "preload",
            "--inspect-port",
            "9555",
            "--inspect",
            script,
        ]
        .map(str::to_owned)
        .into(),
        cwd: Some(cwd.to_owned()),
        inspector: Inspector {
            host: "127.0.0.1".into(),
            port: InspectorPort::Fixed(9555),
        },
    }
}

fn process(pid: u32, command: &str, port: Option<u16>) -> AttachRow {
    AttachRow::Process {
        pid,
        command: command.into(),
        host: "127.0.0.1".into(),
        port,
    }
}

#[cfg(unix)]
#[test]
fn process_rows_show_project_relative_scripts_through_a_symlinked_root() {
    let temp = tempfile::tempdir().unwrap();
    let project = temp.path().join("project");
    let opened = temp.path().join("opened");
    fs::create_dir_all(project.join("pkg")).unwrap();
    fs::write(project.join("server.js"), "").unwrap();
    fs::write(project.join("pkg/server.js"), "").unwrap();
    std::os::unix::fs::symlink(&project, &opened).unwrap();
    let project = project.canonicalize().unwrap();
    let opened_script = opened.join("server.js");
    let rows = process_rows(
        vec![
            scanned(4, &project, "server.js"),
            scanned(3, &project, opened_script.to_str().unwrap()),
            scanned(2, &project, "./pkg/server.js"),
            scanned(1, &project.join("pkg"), "server.js"),
        ],
        &opened,
    );
    let commands: Vec<_> = rows
        .iter()
        .map(|row| match row {
            AttachRow::Process { command, .. } => command.as_str(),
            _ => panic!("expected a process"),
        })
        .collect();
    assert_eq!(
        commands,
        [
            "node --require preload --inspect-port 9555 --inspect server.js",
            "node --require preload --inspect-port 9555 --inspect server.js",
            "node --require preload --inspect-port 9555 --inspect pkg/server.js",
            "node --require preload --inspect-port 9555 --inspect pkg/server.js",
        ]
    );
}

#[test]
fn processes_under_the_project_sort_first_then_by_descending_pid() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let script = root.join("app.js");
    fs::write(&script, "").unwrap();
    let outside = temp.path().join("outside.js");
    fs::write(&outside, "").unwrap();
    let rows = process_rows(
        vec![
            scanned(50, temp.path(), "outside.js"),
            scanned(20, &root, "app.js"),
            scanned(10, temp.path(), script.to_str().unwrap()),
            scanned(40, &root, outside.to_str().unwrap()),
        ],
        &root,
    );
    let pids: Vec<_> = rows
        .iter()
        .map(|row| match row {
            AttachRow::Process { pid, .. } => *pid,
            _ => panic!("expected a process"),
        })
        .collect();
    assert_eq!(pids, [20, 10, 50, 40]);
}

#[test]
fn a_random_port_process_is_a_disabled_row() {
    let mut candidate = scanned(4242, Path::new("/project"), "server.js");
    candidate.inspector.port = InspectorPort::Random;
    let rows = process_rows(vec![candidate], Path::new("/project"));
    assert!(matches!(rows[0], AttachRow::Process { port: None, .. }));
    assert!(!items(&rows, "")[1].enabled);
}

#[test]
fn an_empty_scan_shows_the_empty_note() {
    let rows = process_rows(Vec::new(), Path::new("/project"));
    let items = items(&rows, "");
    assert_eq!(items[1].text, "No Node.js processes with --inspect found");
    assert!(!items[1].enabled);
}

#[test]
fn a_filter_keeps_the_typed_row_and_ranks_processes() {
    let rows = [
        process(4232, "node --inspect worker.js", Some(9229)),
        process(4242, "node --inspect server.js", Some(9555)),
        process(4200, "node --inspect proxy.js", None),
    ];
    for query in ["srv", "4242", "9555"] {
        let indices: Vec<_> = ranked(&rows, query).iter().map(|row| row.index).collect();
        assert_eq!(indices, [0, 2], "{query}");
    }
}

#[gpui::test]
fn the_picker_lists_injected_processes_with_pid_and_port(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open_with(
        &owner,
        &mut visual,
        vec![
            process(4242, "node --inspect server.js", Some(9229)),
            process(4243, "node --inspect=0 worker.js", None),
        ],
    );
    owner.read_with(&visual, |view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items[1].text, "node --inspect server.js");
        assert!(items[1].enabled && !items[2].enabled);
    });
    assert!(
        visual
            .debug_bounds("attach-picker-detail-pid 4242 · :9229")
            .is_some()
    );
    assert!(
        visual
            .debug_bounds("attach-picker-detail-pid 4243 · random port — type host:port")
            .is_some(),
        "random-port process detail should include pid 4243"
    );
}

#[gpui::test]
fn accepting_a_process_row_attaches_to_its_port(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open_with(
        &owner,
        &mut visual,
        vec![process(4242, "node --inspect server.js", Some(9555))],
    );
    visual.simulate_keystrokes("down enter");
    assert_attach(&owner, &visual, 9555);
}

#[gpui::test]
fn typing_a_listed_pid_selects_that_process(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open_with(
        &owner,
        &mut visual,
        vec![process(4242, "node --inspect server.js", Some(9555))],
    );
    for query in ["9555", "4242"] {
        visual.simulate_keystrokes("cmd-a");
        visual.simulate_input(query);
        owner.read_with(&visual, |view, _| {
            let state = &view.popup.as_ref().unwrap().state;
            assert_eq!(state.filtered[0].index, 0);
            assert!(state.items[0].enabled);
            assert_eq!(state.filtered[state.selected.unwrap()].index, 1);
        });
    }
    visual.simulate_keystrokes("enter");
    assert_attach(&owner, &visual, 9555);
}

#[gpui::test]
fn the_scan_replaces_the_loading_note_and_uses_the_current_query(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    dispatch_attach(&mut visual);
    let generation = owner.read_with(&visual, |view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.items[1].text, "Looking for Node.js processes…");
        assert!(!state.items[1].enabled);
        view.popup_generation
    });
    visual.simulate_input("4242");
    owner.update(&mut visual, |view, cx| {
        view.apply_attach_scan(
            generation,
            vec![process(4242, "node --inspect server.js", Some(9555))],
            cx,
        );
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.query(), "4242");
        assert_eq!(state.filtered[state.selected.unwrap()].index, 1);
    });
    visual.simulate_keystrokes("enter");
    assert_attach(&owner, &visual, 9555);
}

#[gpui::test]
fn a_late_scan_result_is_dropped_after_the_picker_closes(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    open(&owner, &mut visual);
    let generation = owner.read_with(&visual, |view, _| view.popup_generation);
    visual.simulate_keystrokes("escape");
    owner.update(&mut visual, |view, cx| {
        view.apply_attach_scan(generation, vec![process(42, "old", Some(9555))], cx);
        assert!(view.popup.is_none());
    });
    open_with(&owner, &mut visual, vec![process(43, "new", Some(9777))]);
    owner.update(&mut visual, |view, cx| {
        view.apply_attach_scan(generation, vec![process(42, "old", Some(9555))], cx);
        assert_eq!(view.popup.as_ref().unwrap().state.items[1].text, "new");
    });
}

#[gpui::test]
fn the_picker_renders_only_the_visible_rows_of_five_thousand(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    let rows = (1..=5000)
        .map(|id| process(id, "node --inspect server.js", Some(9555)))
        .collect();
    open_with(&owner, &mut visual, rows);
    owner.read_with(&visual, |view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        assert_eq!(state.filtered.len(), 5001);
        let painted = view.debug.attach_picker.as_ref().unwrap().rendered_rows();
        assert!(
            (state.visible.len()..=state.visible.len() * 8).contains(&painted),
            "{painted}"
        );
    });
    assert!(visual.debug_bounds("picker-row-0").is_some());
    assert!(visual.debug_bounds("picker-row-4999").is_none());
}

#[gpui::test]
fn the_attach_picker_paints_in_both_themes(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
        open_with(
            &owner,
            &mut visual,
            vec![process(4242, "node --inspect server.js", Some(9229))],
        );
        assert!(visual.debug_bounds("picker-input").is_some());
        assert!(visual.debug_bounds("picker-row-0").is_some());
        assert!(
            visual
                .debug_bounds("attach-picker-detail-pid 4242 · :9229")
                .is_some()
        );
        visual.simulate_keystrokes("escape");
    }
}

fn seed_terminal_offers(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    use crate::{state::terminal::Emulator, terminal::Session};

    visual.update(|_, app| {
        owner.update(app, |view, cx| {
            view.terminal_panel(cx).update(cx, |panel, cx| {
                panel.sessions = vec![
                    Session::scene_with_output(
                        "zsh",
                        Emulator::new(10, 108, false),
                        b"Debugger listening on ws://127.0.0.1:9333/inspector\r\n",
                    ),
                    Session::scene_with_output(
                        "zsh 2",
                        Emulator::new(10, 108, false),
                        b"Debugger listening on ws://[::1]:9444/inspector\r\n",
                    ),
                ];
                cx.notify();
            });
        });
    });
}

#[gpui::test]
fn terminal_offers_are_listed_after_the_typed_row(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    seed_terminal_offers(&owner, &mut visual);
    open_with(
        &owner,
        &mut visual,
        vec![process(42, "node third.js", Some(9555))],
    );
    owner.read_with(&visual, |view, _| {
        let state = &view.popup.as_ref().unwrap().state;
        let labels: Vec<_> = state
            .filtered
            .iter()
            .map(|row| state.items[row.index].text.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "Attach to 127.0.0.1:9229",
                "zsh · 127.0.0.1:9333",
                "zsh 2 · [::1]:9444",
                "node third.js",
            ]
        );
    });
}

#[gpui::test]
fn accepting_a_terminal_offer_attaches_to_it(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    seed_terminal_offers(&owner, &mut visual);
    open(&owner, &mut visual);
    visual.simulate_keystrokes("down enter");
    assert_attach(&owner, &visual, 9333);
}

#[gpui::test]
fn a_terminal_offer_hides_the_duplicate_process_row(cx: &mut TestAppContext) {
    let fixture = node_fixture(cx, true);
    let owner = fixture.view(cx);
    let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
    seed_terminal_offers(&owner, &mut visual);
    dispatch_attach(&mut visual);
    owner.update(&mut visual, |view, cx| {
        let generation = view.popup_generation;
        view.apply_attach_scan(
            generation,
            vec![
                process(42, "node duplicate.js", Some(9333)),
                process(43, "node other.js", Some(9444)),
            ],
            cx,
        );
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), 4);
        assert_eq!(items[1].text, "zsh · 127.0.0.1:9333");
        assert_eq!(items[3].text, "node other.js");

        view.terminal_panel(cx).update(cx, |panel, cx| {
            panel.sessions[0].inject_pty_event(tempest_process::pty::Event::Exited(
                tempest_process::ExitStatus::Code(0),
            ));
            cx.notify();
        });
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let items = &view.popup.as_ref().unwrap().state.items;
        assert_eq!(items.len(), 4);
        assert_eq!(items[1].text, "zsh 2 · [::1]:9444");
        assert_eq!(items[2].text, "node duplicate.js");
        assert_eq!(items[3].text, "node other.js");
    });
}

#[gpui::test]
fn attach_scenes_arrange_and_paint_in_both_themes(cx: &mut TestAppContext) {
    use crate::state::scenes::{Step, find};
    use std::{cell::Cell, rc::Rc, time::Duration};

    for name in [
        "debug-attach-picker",
        "debug-attach-picker-telex",
        "debug-attach-picker-empty",
        "debug-attached",
    ] {
        let [Step::ShowShell, Step::Debug(kind)] = find(name).expect(name).steps else {
            panic!("{name} should drive the Debug scene directly");
        };
        let fixture = node_fixture(cx, true);
        fs::write(fixture.project.join("server.js"), "function start() {\n  const port = 3000;\n  console.log(port);\n  return port;\n}\n\nstart();\n").unwrap();
        let owner = fixture.view(cx);
        let mut visual = VisualTestContext::from_window(fixture.window.into(), cx);
        for appearance in [Appearance::Dark, Appearance::Light] {
            visual.update(|_, app| app.set_global(ThemeAdapter::new(appearance)));
            for _ in 0..3 {
                visual.update(|window, app| {
                    owner.update(app, |view, cx| {
                        view.arrange_debug_scene(*kind, &fixture.project, window, cx);
                    });
                });
                visual.run_until_parked();
            }
            visual.update(|window, app| {
                window.refresh();
                window.draw(app).clear(app);
            });
            owner.read_with(&visual, |view, app| {
                assert!(view.debug_scene_ready(*kind), "{name}");
                if name == "debug-attached" {
                    assert!(view.debug.controller.attached());
                    assert_eq!(view.debug.controller.phase, Phase::Stopped);
                    assert!(!view.debug.controller.scopes_pending);
                    return;
                }
                let state = &view.popup.as_ref().unwrap().state;
                let input = view.line_input.as_ref().unwrap();
                assert!(view.caret_visible(app));
                match name {
                    "debug-attach-picker" => {
                        assert_eq!(state.items.len(), 7);
                        assert_eq!(state.selected, Some(0));
                        assert_eq!(state.items[0].text, "Attach to 127.0.0.1:9229");
                        assert!(state.items[1].text.contains("127.0.0.1:9333"));
                        assert_eq!(state.items[2].text, "node --inspect server.js");
                        assert!(!state.items[6].enabled);
                        assert_eq!(state.filtered.len(), 7);
                    }
                    "debug-attach-picker-telex" => {
                        assert_eq!(input.composition().unwrap().text, "tiếng");
                        assert!(input.buffer.is_empty());
                        assert_eq!(state.query(), "tiếng");
                    }
                    "debug-attach-picker-empty" => {
                        assert_eq!(state.items.len(), 2);
                        assert_eq!(state.items[0].text, "Attach to 127.0.0.1:9229");
                        assert_eq!(
                            state.items[1].text,
                            "No Node.js processes with --inspect found"
                        );
                        assert!(!state.items[1].enabled);
                    }
                    _ => unreachable!(),
                }
            });
            if name == "debug-attached" {
                assert!(visual.debug_bounds("debug-detach").is_some());
                assert!(visual.debug_bounds("debug-stop").is_none());
            } else {
                assert!(visual.debug_bounds("picker-input").is_some());
                assert!(visual.debug_bounds("picker-row-0").is_some());
                let expected = if name == "debug-attach-picker-telex" {
                    "tiếng"
                } else {
                    "Filter Node processes or type host:port"
                };
                assert_painted_query(&mut visual, expected);
            }
            if name == "debug-attach-picker" {
                assert!(
                    visual
                        .debug_bounds("attach-picker-detail-pid 4242 · :9229")
                        .is_some()
                );
                assert!(
                    visual
                        .debug_bounds(
                            "attach-picker-detail-pid 4238 · random port — type host:port"
                        )
                        .is_some(),
                    "random-port scene detail should include pid 4238"
                );
            }
        }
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
        assert_eq!(
            (redraws.get(), frames),
            (0, 0),
            "{name} redraws after ready"
        );
    }
}
