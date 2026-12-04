use std::{fs, time::Duration};

use gpui::{
    Corners, Edges, Entity, EntityInputHandler, Modifiers, MouseButton, ScrollStrategy,
    TestAppContext, VisualTestContext, size,
};
use tempest_git::LogPage;

use crate::{
    foundation::Foundation,
    git_test_support::Fixture,
    git_tests::mount,
    state::{
        git_log::{Field, tests::row},
        git_window::Tab,
        theme::Appearance,
    },
    theme_adapter::{ThemeAdapter, color, length},
};

fn workbench(
    fixture: &Fixture,
    cx: &mut TestAppContext,
) -> (Entity<Foundation>, VisualTestContext) {
    let owner = mount(fixture, cx);
    let window = cx.update(|app| app.windows()[0]);
    (owner, VisualTestContext::from_window(window, cx))
}

fn draw(visual: &mut VisualTestContext) {
    visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

fn show(visual: &mut VisualTestContext) {
    visual.simulate_keystrokes("cmd-9");
    visual.run_until_parked();
    draw(visual);
    visual.run_until_parked();
    draw(visual);
}

fn click(visual: &mut VisualTestContext, selector: &'static str) {
    let at = visual
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no bounds for {selector}"))
        .center();
    visual.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();
    draw(visual);
}

fn status(owner: &Entity<Foundation>, visual: &mut VisualTestContext) {
    owner.read_with(visual, |view, _| {
        view.request_git_status();
        view.git.session.as_ref().unwrap().drain();
    });
    visual.run_until_parked();
    draw(visual);
}

#[gpui::test]
fn nothing_loads_while_the_git_window_is_hidden(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "committed\n");
    let (owner, mut visual) = workbench(&fixture, cx);
    status(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(!view.git_tab_showing(Tab::Log));
        assert_eq!(view.git.log.model.generation, 0);
        assert!(view.git.log.idle());
    });
}

#[gpui::test]
fn an_unborn_repository_shows_no_commits_yet(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    assert!(visual.debug_bounds("git-empty-No commits yet").is_some());
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.idle());
        assert!(view.git.log.model.generation > 0);
        assert!(view.git.log.model.error.is_none());
        assert!(view.git.log.model.rows.is_empty());
    });
}

#[gpui::test]
fn the_log_paints_a_bounded_number_of_rows_for_5000_commits(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    owner.update(&mut visual, |view, cx| {
        let generation = view.git.log.model.begin();
        view.adopt_git_log(
            generation,
            LogPage {
                rows: (0..5_000).map(|index| row(&index.to_string())).collect(),
                cursor: None,
                graph: true,
            },
            true,
        );
        cx.notify();
    });
    draw(&mut visual);
    let painted = (0..5_000)
        .filter(|index| {
            visual
                .debug_bounds(format!("git-log-row-{index}").leak())
                .is_some()
        })
        .count();
    assert!(
        (1..=200).contains(&painted),
        "painted {painted} of 5000 rows"
    );
    eprintln!("Painted {painted} of 5000 log rows");
}

#[gpui::test]
fn selecting_a_commit_loads_its_details_and_changed_files(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("file.txt"), "committed\n").unwrap();
    fixture.git(&["add", "file.txt"]);
    fixture.git(&[
        "commit",
        "-m",
        "Document the change",
        "-m",
        "The full commit body",
    ]);
    let oid = fixture.git(&["rev-parse", "HEAD"]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    click(&mut visual, "git-log-row-0");
    assert!(visual.debug_bounds("git-log-message").is_some());
    assert!(visual.debug_bounds("git-log-file-0:file.txt").is_some());
    owner.read_with(&visual, |view, _| {
        let details = view
            .git
            .log
            .details
            .content
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap();
        assert_eq!(details.summary.oid, oid);
        assert_eq!(details.summary.subject, "Document the change");
        assert_eq!(details.body.trim_end(), "The full commit body");
        assert_eq!(details.files[0].path, std::path::Path::new("file.txt"));
    });
}

#[gpui::test]
fn double_click_on_a_changed_file_opens_a_revision_diff_tab(cx: &mut TestAppContext) {
    use crate::state::git_view::{DiffBase, short_oid};
    use gpui::{MouseDownEvent, MouseUpEvent};

    let fixture = Fixture::new();
    let before = fixture.commit_file("file.txt", "before\n");
    let after = fixture.commit_file("file.txt", "after\n");
    fs::write(fixture.root.join("file.txt"), "uncommitted\n").unwrap();
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    click(&mut visual, "git-log-row-0");
    let position = visual
        .debug_bounds("git-log-file-0:file.txt")
        .unwrap()
        .center();
    visual.simulate_event(MouseDownEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 2,
        first_mouse: false,
    });
    visual.simulate_event(MouseUpEvent {
        button: MouseButton::Left,
        position,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        let doc = view.documents.active().unwrap();
        assert_eq!(
            doc.name(),
            format!("file.txt ({} ↔ {})", short_oid(&before), short_oid(&after))
        );
        let tab = doc.diff().unwrap();
        assert!(matches!(tab.base, DiffBase::Revisions(_)));
        let data = tab.content.as_ref().unwrap().as_ref().unwrap();
        assert_eq!(data.left.line(0), "before");
        assert_eq!(data.right.line(0), "after");
    });
}

#[gpui::test]
fn a_ref_change_while_hidden_reloads_on_show(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "committed\n");
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    let generation = owner.read_with(&visual, |view, _| view.git.log.model.generation);
    show(&mut visual); // Cmd-9 hides the window after opening it.
    fixture.git(&["tag", "after-hide"]);
    status(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.model.stale);
        assert_eq!(view.git.log.model.generation, generation);
    });
    show(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(
            view.git.log.model.rows[0]
                .commit
                .refs
                .iter()
                .any(|r| r == "refs/tags/after-hide")
        );
        assert!(!view.git.log.model.stale);
    });
}

#[gpui::test]
fn a_fetch_that_moves_only_a_remote_branch_reloads_the_shown_log(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let first = fixture.commit_file("file.txt", "committed\n");
    let remote = fixture.bare_remote();
    fixture.git(&["push", "origin", "main"]);
    fixture.git(&["switch", "-c", "publish"]);
    let next = fixture.commit_file("file.txt", "remote-only\n");
    fixture.git(&["push", &remote, "HEAD:refs/heads/main"]);
    fixture.git(&["switch", "main"]);
    fixture.git(&["branch", "-D", "publish"]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.rows[0].commit.oid, first)
    });
    fixture.git(&["fetch", "origin"]);
    assert_eq!(fixture.git(&["rev-parse", "HEAD"]), first);
    status(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        let tip = &view.git.log.model.rows[0].commit;
        assert_eq!(tip.oid, next);
        assert!(tip.refs.iter().any(|r| r == "refs/remotes/origin/main"));
    });
}

#[gpui::test]
fn power_save_does_not_reload_on_a_ref_change_but_refresh_does(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let old = fixture.commit_file("file.txt", "committed\n");
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    let generation = owner.read_with(&visual, |view, _| view.git.log.model.generation);
    owner.update(&mut visual, |view, cx| view.set_power_save(true, cx));
    let new = fixture.commit_file("file.txt", "new commit\n");
    status(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.model.stale);
        assert_eq!(view.git.log.model.generation, generation);
        assert_eq!(view.git.log.model.rows[0].commit.oid, old);
    });
    click(&mut visual, "git-log-refresh");
    owner.read_with(&visual, |view, _| {
        assert!(!view.git.log.model.stale);
        assert_eq!(view.git.log.model.rows[0].commit.oid, new);
    });
}

fn open_at(
    owner: &Entity<Foundation>,
    visual: &mut VisualTestContext,
    fixture: &Fixture,
    project: &std::path::Path,
) {
    fixture.trust(project);
    fixture.trust(&fixture.root);
    owner.update(visual, |view, cx| {
        view.lsp_environment.path = fixture.path_env.clone();
        view.open_project(project.to_owned(), cx);
        view.begin_folder_trust(fixture.support.clone(), cx);
        assert_eq!(
            view.canonical_file_operation_root.as_deref(),
            Some(project.canonicalize().unwrap().as_path())
        );
    });
    visual.run_until_parked();
    status(owner, visual);
}

#[gpui::test]
fn changed_file_paths_are_project_relative_through_a_symlinked_root(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("project")).unwrap();
    fixture.commit_file("project/file.txt", "committed\n");
    let alias = fixture.root.with_file_name("project-alias");
    std::os::unix::fs::symlink(fixture.root.join("project"), &alias).unwrap();
    let (owner, mut visual) = workbench(&fixture, cx);
    open_at(&owner, &mut visual, &fixture, &alias);
    show(&mut visual);
    click(&mut visual, "git-log-row-0");
    assert!(visual.debug_bounds("git-log-file-0:file.txt").is_some());
    assert!(
        visual
            .debug_bounds("git-log-file-0:project/file.txt")
            .is_none()
    );
}

#[gpui::test]
fn a_subfolder_project_shows_paths_outside_it_worktree_relative(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let project = fixture.root.join("project");
    fs::create_dir(&project).unwrap();
    fixture.commit_file("project/file.txt", "committed\n");
    fixture.commit_file("outside.txt", "outside\n");
    let (owner, mut visual) = workbench(&fixture, cx);
    open_at(&owner, &mut visual, &fixture, &project);
    show(&mut visual);
    click(&mut visual, "git-log-row-0");
    assert!(visual.debug_bounds("git-log-file-0:outside.txt").is_some());
}

fn paged_history(
    cx: &mut TestAppContext,
) -> (Fixture, Entity<Foundation>, VisualTestContext, Vec<String>) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "initial\n");
    for i in 1..41 {
        fixture.git(&["commit", "--allow-empty", "-m", &format!("Revision {i}")]);
    }
    let oids = fixture
        .git(&["rev-list", "--reverse", "HEAD"])
        .lines()
        .map(str::to_owned)
        .collect();
    let (owner, mut visual) = workbench(&fixture, cx);
    owner.update(&mut visual, |view, _| view.git.log.page_size = Some(14));
    show(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.rows.len(), 14);
        assert!(view.git.log.model.cursor.is_some());
    });
    (fixture, owner, visual, oids)
}

#[gpui::test]
fn a_pending_commit_beyond_the_loaded_pages_is_paged_to_and_revealed(cx: &mut TestAppContext) {
    let (_fixture, owner, mut visual, oids) = paged_history(cx);
    owner.update(&mut visual, |view, cx| {
        view.select_git_log_commit(oids[4].clone(), cx)
    });
    visual.run_until_parked();
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.selected, Some(36));
        assert_eq!(view.git.log.model.selected_oid(), Some(oids[4].as_str()));
        assert!(view.git.log.model.pending.is_none());
        assert!(view.git.log.idle());
    });
    assert!(visual.debug_bounds("git-log-row-36").is_some());
}

#[gpui::test]
fn reload_keeps_the_scroll_anchor_and_selection_below_page_one(cx: &mut TestAppContext) {
    let (fixture, owner, mut visual, oids) = paged_history(cx);
    owner.update(&mut visual, |view, cx| {
        view.select_git_log_commit(oids[7].clone(), cx)
    });
    visual.run_until_parked();
    owner.update(&mut visual, |view, cx| {
        view.git
            .log
            .scroll
            .scroll_to_item_strict(14, ScrollStrategy::Top);
        cx.notify();
    });
    draw(&mut visual);
    let state = |view: &Foundation, cx: &gpui::App| {
        let log = &view.git.log;
        let height = cx
            .global::<crate::theme_adapter::ThemeAdapter>()
            .scales
            .metric
            .tree_row_height;
        let top = log.top(height);
        (
            top,
            log.model.rows[top].commit.oid.clone(),
            log.model.rows.len(),
            log.model.selected_oid().unwrap().to_owned(),
        )
    };
    let (index, anchor, loaded, selection) = owner.read_with(&visual, state);
    assert_eq!(index, 14);
    assert!(loaded >= 30);
    assert_eq!(selection, oids[7]);
    let launcher = fixture.root.with_file_name("bin").join("git");
    let commands = fixture.root.join(".git/log-commands");
    let wrapper = std::fs::read_to_string(&launcher).unwrap();
    std::fs::write(
        launcher,
        wrapper.replace("exec git ", &format!(
            "for arg do case \"$arg\" in --max-count=*) printf '%s\\n' \"${{arg#*=}}\" >> '{}';; esac; done\nexec git ",
            commands.display(),
        )),
    )
    .unwrap();
    let latest = fixture.commit_file("file.txt", "new HEAD\n");
    status(&owner, &mut visual);
    let limits: Vec<usize> = std::fs::read_to_string(commands)
        .unwrap()
        .lines()
        .map(|limit| limit.parse().unwrap())
        .collect();
    assert!(!limits.is_empty());
    assert!(
        limits.iter().all(|limit| *limit <= 15),
        "refresh Git limits: {limits:?}"
    );
    let (index, top, new_count, selected) = owner.read_with(&visual, state);
    assert_eq!(index, 15);
    assert_eq!(top, anchor);
    assert!(new_count >= loaded);
    assert_eq!(selected, selection);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.rows[0].commit.oid, latest)
    });
}

#[gpui::test]
fn a_write_finishing_during_a_page_fetch_does_not_stall_paging(cx: &mut TestAppContext) {
    use crate::git_test_support::WAIT;
    use std::{path::Path, sync::mpsc};
    let (fixture, owner, mut visual, oids) = paged_history(cx);
    fs::write(fixture.root.join("stage.txt"), "stage this\n").unwrap();
    let (started, reading) = mpsc::channel();
    let (finished, written) = mpsc::channel();
    owner.update(&mut visual, |view, cx| {
        // The pending request must recover on its own when auto-reload is paused.
        view.set_power_save(true, cx);
        view.git.log.before_next_page = Some(Box::new(move || {
            started.send(()).unwrap();
            written.recv_timeout(WAIT).unwrap();
        }));
        view.select_git_log_commit(oids[4].clone(), cx);
        assert!(view.git.log.model.loading);
        assert!(view.git_write(
            "Stage",
            false,
            move |repo, _, _| {
                reading.recv_timeout(WAIT).unwrap();
                repo.stage(&[Path::new("stage.txt")])
            },
            |_, result, _| result.unwrap()
        ));
        assert!(view.git_write(
            "Check the index",
            false,
            move |repo, _, _| {
                // The real write worker advances its epoch before starting this job.
                finished.send(()).unwrap();
                repo.status()
            },
            |_, result, _| {
                result.unwrap();
            }
        ));
    });
    visual.run_until_parked();
    status(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.idle());
        assert!(!view.git.log.model.loading);
        assert_eq!(view.git.log.model.selected_oid(), Some(oids[4].as_str()));
        assert!(view.git.log.model.pending.is_none());
    });
    assert_eq!(fixture.git(&["show", ":stage.txt"]), "stage this");
}

#[gpui::test]
fn the_git_log_and_revision_diff_scenes_reach_ready(cx: &mut TestAppContext) {
    use crate::{
        state::{scenes::GitScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "first\n");
    fixture.git(&["switch", "-c", "feature"]);
    fixture.commit_file("file.txt", "after merge\n");
    fixture.git(&["switch", "main"]);
    fixture.git(&["merge", "--no-ff", "-m", "Merge feature", "feature"]);
    fixture.git(&["tag", "v1"]);
    fixture.trust(&fixture.root);
    let (owner, mut visual) = workbench(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for kind in [GitScene::Log, GitScene::RevisionDiff] {
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    view.lsp_environment.path = fixture.path_env.clone();
                    view.arrange_git_scene(kind, &fixture.root, &fixture.support, window, cx);
                });
            });
            visual.run_until_parked();
            status(&owner, &mut visual);
            for _ in 0..8 {
                if owner.read_with(&visual, |view, _| view.git_scene_ready(kind)) {
                    break;
                }
                visual.update(|window, cx| {
                    owner.update(cx, |view, cx| {
                        view.advance_git_scene(kind, &fixture.root, window, cx)
                    });
                });
                visual.run_until_parked();
                draw(&mut visual);
            }
            assert!(
                owner.read_with(&visual, |view, _| view.git_scene_ready(kind)),
                "{kind:?} was not ready in {appearance:?}"
            );
        }
        owner.update(&mut visual, |view, cx| {
            view.close_document(view.documents.active.unwrap(), cx);
        });
    }
}

#[gpui::test]
fn filter_triggers_are_bordered_chips_with_a_caret(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "committed\n");
    let (_, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        draw(&mut visual);
        for field in Field::ALL {
            let label = field.label();
            let chip = visual
                .debug_bounds(format!("git-log-filter-{label}").leak())
                .unwrap_or_else(|| panic!("{label} trigger is missing"));
            let caret_size = visual.update(|window, cx| {
                let a = cx.global::<ThemeAdapter>();
                let scale = window.scale_factor();
                let bounds = chip.scale(scale);
                let border = Edges::all(length(a.scales.border.hairline)).scale(scale);
                let corners = Corners::all(length(a.scales.radius.sm)).scale(scale);
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        quad.bounds == bounds
                            && quad.border_color == color(a.theme.color.border_default)
                            && quad.border_widths == border
                            && quad.corner_radii == corners
                    }),
                    "{label} trigger must paint the chip border in {appearance:?}"
                );
                length(a.scales.metric.menu_chevron_size)
            });
            let caret = visual
                .debug_bounds(format!("git-log-filter-chevron-{label}").leak())
                .unwrap_or_else(|| panic!("{label} trigger has no caret"));
            assert!(caret.is_contained_within(&chip) && caret.left() > chip.center().x);
            assert_eq!(caret.size, size(caret_size, caret_size));

            visual.simulate_mouse_move(chip.center(), None, Modifiers::default());
            draw(&mut visual);
            visual.update(|window, cx| {
                let hover = color(cx.global::<ThemeAdapter>().theme.color.fill_hover);
                assert!(
                    window.painted_quads().iter().any(|quad| {
                        quad.bounds == chip.scale(window.scale_factor())
                            && quad.background == hover.into()
                    }),
                    "{label} trigger must carry the hover fill in {appearance:?}"
                );
            });
        }
    }
}

fn enter_filter(visual: &mut VisualTestContext, button: &'static str, value: &str) {
    click(visual, button);
    visual.simulate_input(value);
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    draw(visual);
}

fn mark_log_filter(owner: &Entity<Foundation>, visual: &mut VisualTestContext, text: &str) {
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            view.replace_and_mark_text_in_range(None, text, None, window, cx);
        });
    });
    draw(visual);
}

fn filter_clock(visual: &mut VisualTestContext, ms: u64) {
    visual.executor().advance_clock(Duration::from_millis(ms));
    visual.run_until_parked();
}

fn graph_column_is_visible(visual: &mut VisualTestContext) -> bool {
    use crate::theme_adapter::{ThemeAdapter, length};
    let row = visual.debug_bounds("git-log-row-0").unwrap();
    let subject = visual.debug_bounds("git-log-subject-0").unwrap();
    let threshold = visual.update(|_, cx| {
        let space = &cx.global::<ThemeAdapter>().scales.space;
        length(space.step_2 + space.step_1)
    });
    subject.left() - row.left() > threshold
}

#[gpui::test]
fn typing_in_the_text_filter_cancels_the_superseded_query(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.git(&["commit", "--allow-empty", "-m", "Cache warmup"]);
    fixture.git(&["commit", "--allow-empty", "-m", "Cache lookup"]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    visual.update(|window, cx| {
        owner.update(cx, |view, cx| {
            // Keep both submissions in this update so the first read cannot deliver
            // its result before the second submission supersedes it.
            view.open_log_filter(Field::Text, window, cx);
            view.replace_text_in_range(None, "Cache", window, cx);
            assert!(view.log_filter_key(Field::Text, "enter", window, cx));
            let first = view.git.log.page_cancel().unwrap();
            view.open_log_filter(Field::Text, window, cx);
            view.replace_text_in_range(None, " lookup", window, cx);
            assert!(view.log_filter_key(Field::Text, "enter", window, cx));
            assert!(first.is_cancelled());
            assert!(!view.git.log.page_cancel().unwrap().is_cancelled());
        });
    });
    visual.run_until_parked();
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.idle());
        assert_eq!(view.git.log.model.rows.len(), 1);
        assert_eq!(view.git.log.model.rows[0].commit.subject, "Cache lookup");
    });
}

#[gpui::test]
fn the_text_filter_does_not_query_while_text_is_marked(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.git(&["commit", "--allow-empty", "-m", "tiếng Việt"]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    click(&mut visual, "git-log-filter-Text");
    let generation = owner.read_with(&visual, |view, _| view.git.log.model.generation);
    visual.simulate_input("t");
    draw(&mut visual);
    filter_clock(&mut visual, 200);
    visual.simulate_input("i");
    draw(&mut visual);
    filter_clock(&mut visual, 200);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.generation, generation);
    });
    mark_log_filter(&owner, &mut visual, "ếng");
    filter_clock(&mut visual, 600);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.generation, generation);
        assert!(view.git.log.filters.text.is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
    });
}

#[gpui::test]
fn enter_commits_marked_text_escape_clears_it_and_tab_is_consumed_while_composing(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new();
    fixture.git(&["commit", "--allow-empty", "-m", "tiếng Việt"]);
    fixture.git(&["commit", "--allow-empty", "-m", "Skip this commit"]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    click(&mut visual, "git-log-filter-Text");
    mark_log_filter(&owner, &mut visual, "tiế");
    visual.simulate_keystrokes("tab");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.input_composition().unwrap().text, "tiế");
        assert!(view.owned_popup().is_some());
    });
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.input_composition().is_none());
        assert!(view.line_input.as_ref().unwrap().text().is_empty());
        assert!(view.owned_popup().is_some());
    });
    mark_log_filter(&owner, &mut visual, "tiếng");
    visual.update(|window, cx| {
        assert!(!owner.read(cx).git.log.filter_debouncing());
        assert!(window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
        assert!(owner.read(cx).git.log.filter_debouncing());
    });
    owner.read_with(&visual, |view, _| {
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "tiếng");
        assert!(view.owned_popup().is_some());
    });
    filter_clock(&mut visual, 299);
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.filters.text.is_none())
    });
    filter_clock(&mut visual, 1);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.filters.text.as_deref(), Some("tiếng"));
        assert_eq!(view.git.log.model.rows.len(), 1);
        assert_eq!(view.git.log.model.rows[0].commit.subject, "tiếng Việt");
    });
    visual.simulate_input("discard this draft");
    draw(&mut visual);
    visual.simulate_keystrokes("escape");
    filter_clock(&mut visual, 300);
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_none());
        assert_eq!(view.git.log.filters.text.as_deref(), Some("tiếng"));
    });
}

#[gpui::test]
fn an_empty_result_shows_the_empty_state(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("file.txt", "committed\n");
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    enter_filter(&mut visual, "git-log-filter-Text", "no matching subject");
    assert!(
        visual
            .debug_bounds("git-empty-No commits match the filters")
            .is_some()
    );
    assert!(visual.debug_bounds("git-log-filter-popup").is_none());
    click(&mut visual, "git-log-clear-Text");
    assert!(visual.debug_bounds("git-log-row-0").is_some());
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.filters.chips().is_empty())
    });
}

#[gpui::test]
fn a_filtered_log_hides_the_graph_column(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.git(&["commit", "--allow-empty", "-m", "One"]);
    fixture.git(&[
        "commit",
        "--allow-empty",
        "--author",
        "An Nguyen <an@example.invalid>",
        "-m",
        "Two",
    ]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    assert!(graph_column_is_visible(&mut visual));
    enter_filter(&mut visual, "git-log-filter-Author", "An Nguyen");
    assert!(visual.debug_bounds("git-log-row-0").is_some());
    assert!(!graph_column_is_visible(&mut visual));
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.rows.len(), 1);
        assert_eq!(view.git.log.model.rows[0].commit.author_name, "An Nguyen");
    });
}

#[gpui::test]
fn branch_and_path_filters_use_the_named_ref_and_project_root(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let project = fixture.root.join("project");
    fs::create_dir(&project).unwrap();
    fixture.commit_file("file.txt", "repo root\n");
    fixture.git(&["switch", "-c", "feature"]);
    let feature = fixture.commit_file("project/file.txt", "project feature\n");
    fixture.git(&["switch", "main"]);
    fs::create_dir_all(&project).unwrap();
    let main = fixture.commit_file("project/file.txt", "project main\n");
    let alias = fixture.root.with_file_name("project-alias");
    std::os::unix::fs::symlink(&project, &alias).unwrap();
    let (owner, mut visual) = workbench(&fixture, cx);
    open_at(&owner, &mut visual, &fixture, &alias);
    show(&mut visual);
    enter_filter(&mut visual, "git-log-filter-Branch", "feat");
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.git.log.filters.branch.as_deref(),
            Some("refs/heads/feature")
        );
        assert!(
            !view
                .git
                .log
                .model
                .rows
                .iter()
                .any(|row| row.commit.oid == main)
        );
    });
    enter_filter(&mut visual, "git-log-filter-Path", "file.txt");
    assert!(graph_column_is_visible(&mut visual));
    owner.read_with(&visual, |view, _| {
        assert_eq!(
            view.git.log.filters.path.as_deref(),
            Some(std::path::Path::new("file.txt"))
        );
        assert_eq!(view.git.log.model.rows.len(), 1);
        assert_eq!(view.git.log.model.rows[0].commit.oid, feature);
    });
}

#[gpui::test]
fn the_filter_scenes_reach_ready(cx: &mut TestAppContext) {
    use crate::{
        state::{scenes::GitScene, theme::Appearance},
        theme_adapter::ThemeAdapter,
    };
    let fixture = Fixture::new();
    fixture.git(&[
        "commit",
        "--allow-empty",
        "--author",
        "An Nguyen <an@example.invalid>",
        "-m",
        "Warm the cache",
    ]);
    fixture.trust(&fixture.root);
    let (owner, mut visual) = workbench(&fixture, cx);
    for appearance in [Appearance::Dark, Appearance::Light] {
        visual.update(|_, cx| cx.set_global(ThemeAdapter::new(appearance)));
        for kind in [
            GitScene::LogFiltered,
            GitScene::LogEmpty,
            GitScene::LogFilterTelex,
        ] {
            visual.update(|window, cx| {
                owner.update(cx, |view, cx| {
                    view.lsp_environment.path = fixture.path_env.clone();
                    view.arrange_git_scene(kind, &fixture.root, &fixture.support, window, cx);
                });
            });
            visual.run_until_parked();
            status(&owner, &mut visual);
            for _ in 0..8 {
                if owner.read_with(&visual, |view, _| view.git_scene_ready(kind)) {
                    break;
                }
                visual.update(|window, cx| {
                    owner.update(cx, |view, cx| {
                        view.advance_git_scene(kind, &fixture.root, window, cx)
                    });
                });
                visual.run_until_parked();
                draw(&mut visual);
            }
            assert!(
                owner.read_with(&visual, |view, _| view.git_scene_ready(kind)),
                "{kind:?} was not ready in {appearance:?}"
            );
            match kind {
                GitScene::LogFiltered => {
                    assert!(visual.debug_bounds("git-log-clear-Author").is_some());
                    assert!(visual.debug_bounds("git-log-clear-Text").is_some());
                    assert!(visual.debug_bounds("git-log-row-0").is_some());
                    assert!(!graph_column_is_visible(&mut visual));
                }
                GitScene::LogEmpty => assert!(
                    visual
                        .debug_bounds("git-empty-No commits match the filters")
                        .is_some()
                ),
                GitScene::LogFilterTelex => {
                    assert!(visual.debug_bounds("git-log-filter-popup").is_some());
                    visual.simulate_keystrokes("escape escape");
                }
                _ => unreachable!(),
            }
        }
    }
}

fn import_empty_commits(fixture: &Fixture, count: usize) {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let mut stream = String::new();
    for index in 1..=count {
        let subject = format!("Commit {index}");
        stream.push_str(&format!(
            "commit refs/heads/main\nmark :{index}\ncommitter Tempest Test <tempest@example.invalid> {} +0000\ndata {}\n{subject}\n",
            1_700_000_000 + index,
            subject.len() + 1,
        ));
        if index > 1 {
            stream.push_str(&format!("from :{}\n", index - 1));
        }
        stream.push('\n');
    }
    let mut child = Command::new("git")
        .args(["fast-import", "--quiet"])
        .current_dir(&fixture.root)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stream.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[gpui::test]
fn the_log_loads_2000_rows_and_pages_the_rest_near_the_end(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    import_empty_commits(&fixture, 2_100);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.idle());
        assert_eq!(view.git.log.model.rows.len(), 2_000);
        assert_eq!(view.git.log.model.rows[0].commit.subject, "Commit 2100");
        assert!(view.git.log.model.cursor.is_some());
    });
    let scroll_to = |owner: &Entity<Foundation>, visual: &mut VisualTestContext, row: usize| {
        owner.update(visual, |view, cx| {
            view.git
                .log
                .scroll
                .scroll_to_item_strict(row, ScrollStrategy::Top);
            cx.notify();
        });
        draw(visual);
        visual.run_until_parked();
        draw(visual);
    };
    scroll_to(&owner, &mut visual, 1_000);
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.git.log.model.rows.len(), 2_000);
    });
    scroll_to(&owner, &mut visual, 1_600);
    owner.read_with(&visual, |view, _| {
        assert!(view.git.log.idle());
        assert_eq!(view.git.log.model.rows.len(), 2_100);
        assert_eq!(view.git.log.model.rows[2_099].commit.subject, "Commit 1");
        assert!(view.git.log.model.cursor.is_none());
    });
    let painted = (0..2_100)
        .filter(|index| {
            visual
                .debug_bounds(format!("git-log-row-{index}").leak())
                .is_some()
        })
        .count();
    assert!(
        (1..=200).contains(&painted),
        "painted {painted} of 2100 rows"
    );
    assert!(visual.debug_bounds("git-log-row-1600").is_some());
}

#[gpui::test]
fn telex_in_the_author_and_branch_filters_commits_before_applying(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.git(&["commit", "--allow-empty", "-m", "Base"]);
    fixture.git(&[
        "commit",
        "--allow-empty",
        "--author",
        "Nguyễn An <an@example.invalid>",
        "-m",
        "Vietnamese author",
    ]);
    fixture.git(&["branch", "feature"]);
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);
    let enter = |owner: &Entity<Foundation>, visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            assert!(window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
            assert!(owner.read(cx).input_composition().is_none());
        });
        visual.run_until_parked();
        draw(visual);
    };

    click(&mut visual, "git-log-filter-Author");
    visual.simulate_input("Nguy");
    mark_log_filter(&owner, &mut visual, "ễ");
    visual.simulate_keystrokes("tab");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.input_composition().unwrap().text, "ễ");
        assert!(view.git.log.filters.author.is_none());
    });
    enter(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_some());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "Nguyễ");
        assert!(view.git.log.filters.author.is_none());
    });
    visual.simulate_input("n");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_none());
        assert_eq!(view.git.log.filters.author.as_deref(), Some("Nguyễn"));
        assert_eq!(view.git.log.model.rows.len(), 1);
        assert_eq!(view.git.log.model.rows[0].commit.author_name, "Nguyễn An");
    });
    click(&mut visual, "git-log-clear-Author");

    click(&mut visual, "git-log-filter-Branch");
    mark_log_filter(&owner, &mut visual, "fea");
    visual.simulate_keystrokes("tab");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.input_composition().unwrap().text, "fea");
        assert!(view.git.log.filters.branch.is_none());
    });
    enter(&owner, &mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_some());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "fea");
        assert!(view.git.log.filters.branch.is_none());
    });
    mark_log_filter(&owner, &mut visual, "x");
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_some());
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "fea");
        assert!(view.git.log.filters.branch.is_none());
    });
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_none());
        assert_eq!(
            view.git.log.filters.branch.as_deref(),
            Some("refs/heads/feature")
        );
    });
}

#[gpui::test]
fn telex_in_the_path_filter_commits_before_applying(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    fixture.commit_file("other.txt", "other\n");
    let vietnamese = fixture.commit_file("đề.txt", "nội dung\n");
    let (owner, mut visual) = workbench(&fixture, cx);
    show(&mut visual);

    click(&mut visual, "git-log-filter-Path");
    mark_log_filter(&owner, &mut visual, "đề");
    visual.simulate_keystrokes("tab");
    owner.read_with(&visual, |view, _| {
        assert_eq!(view.input_composition().unwrap().text, "đề");
        assert!(view.git.log.filters.path.is_none());
    });
    visual.update(|window, cx| {
        assert!(window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    });
    visual.run_until_parked();
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.input_composition().is_none());
        assert!(view.owned_popup().is_some());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "đề");
        assert!(view.git.log.filters.path.is_none());
    });
    mark_log_filter(&owner, &mut visual, "x");
    visual.simulate_keystrokes("escape");
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_some());
        assert!(view.input_composition().is_none());
        assert_eq!(view.line_input.as_ref().unwrap().text(), "đề");
    });
    visual.simulate_input(".txt");
    visual.simulate_keystrokes("enter");
    visual.run_until_parked();
    draw(&mut visual);
    owner.read_with(&visual, |view, _| {
        assert!(view.owned_popup().is_none());
        assert_eq!(
            view.git.log.filters.path.as_deref(),
            Some(std::path::Path::new("đề.txt"))
        );
        assert_eq!(view.git.log.model.rows.len(), 1);
        assert_eq!(view.git.log.model.rows[0].commit.oid, vietnamese);
    });
}
