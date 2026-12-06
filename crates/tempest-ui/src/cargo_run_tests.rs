use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use gpui::TestAppContext;
use tempest_process::ExitStatus;
use tempest_run::{RunConfiguration, Target, save_configurations};

use crate::{
    refactor_test_support::Workbench,
    state::{
        run_configs::Selection,
        run_dialog::{Dialog, Field},
        runs::State,
        tooltip::Rect,
    },
};

const METADATA: &str =
    include_str!("../../tempest-run/tests/run/fixtures/cargo-metadata-single.json");

const SHIM: &str = r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
    printf '%s\n' "$$" > metadata.pid
    if [ -f hold-metadata ]; then exec /bin/sleep 60; fi
    printf '.\n' >> metadata.calls
    if [ -f fail-metadata ] || [ -f fail-next-metadata ]; then
        /bin/rm -f fail-next-metadata
        printf 'error: fake Cargo metadata failure\n' >&2
        exit 1
    fi
    for stage in added removed; do
        if [ -p "metadata-$stage.fifo" ]; then
            /bin/cp metadata.json "metadata-$stage.tmp"
            /bin/mv "metadata-$stage.tmp" "metadata-$stage.captured"
            /bin/cat "metadata-$stage.fifo" >/dev/null
            /bin/rm "metadata-$stage.fifo"
            exec /bin/cat "metadata-$stage.captured"
        fi
    done
    exec /bin/cat metadata.json
fi
printf '%s\n' "$PWD" "$@" > invocation
"#;

pub(crate) struct Fixture {
    _temp: tempfile::TempDir,
    pub(crate) root: PathBuf,
    bin: PathBuf,
    support: PathBuf,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let location = temp.path().canonicalize().unwrap();
        let root = location.join("project");
        let bin = location.join("bin");
        let support = location.join("support");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&bin).unwrap();
        let cargo = bin.join("cargo");
        fs::write(&cargo, SHIM).unwrap();
        fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
        Self {
            _temp: temp,
            root,
            bin,
            support,
        }
    }

    pub(crate) fn open(
        &self,
        root: &Path,
        trusted: bool,
        power_save: bool,
        cx: &mut TestAppContext,
    ) -> Workbench {
        cx.executor().allow_parking();
        if trusted {
            tempest_project::TrustStore::load(&self.support)
                .trust(root)
                .unwrap();
        }
        let mut work = Workbench::new(root, cx);
        work.update(|view, _, cx| {
            view.prepare_rust_scene_driver(self.bin.clone().into_os_string());
            view.set_power_save(power_save, cx);
            view.begin_folder_trust(self.support.clone(), cx);
        });
        work.until("trust did not load", |work| {
            work.read(|view, _| {
                view.run_config_load.is_none()
                    && if trusted {
                        view.server_trust() == Some(true)
                    } else {
                        view.trust_dialog_visible()
                    }
            })
        });
        work
    }
}

pub(crate) fn crate_at(root: &Path) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        root.join("metadata.json"),
        METADATA.replace("$ROOT", root.to_str().unwrap()),
    )
    .unwrap();
}

fn selector(work: &mut Workbench) {
    work.update(|view, _, cx| view.toggle_run_menu(cx));
    assert!(work.read(|view, _| view.run_menu_target));
}

fn titles(work: &Workbench) -> Vec<String> {
    work.read(|view, _| {
        view.menu.as_ref().unwrap().state.levels[0]
            .rows
            .iter()
            .filter(|row| row.configuration.is_some())
            .map(|row| row.title().to_owned())
            .collect()
    })
}

fn pick(work: &mut Workbench, label: &str) {
    work.update(|view, window, cx| {
        let menu = &mut view.menu.as_mut().unwrap().state;
        let index = menu.levels[0]
            .rows
            .iter()
            .position(|row| row.title() == label)
            .unwrap();
        let effect = menu.activate(0, index);
        view.menu_effect(effect, window, cx);
    });
}

#[gpui::test]
fn cargo_run_rows_follow_angular_and_use_the_relative_workspace_directory(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    let member = fixture.root.join("apps/demo");
    crate_at(&member);
    fs::write(
        fixture.root.join("angular.json"),
        r#"{"projects":{"web":{"targets":{"serve":{}}}}}"#,
    )
    .unwrap();
    save_configurations(
        &fixture.root,
        &[RunConfiguration {
            name: "Saved build".into(),
            target: Target::Command {
                line: "cargo build".into(),
                cwd: member.clone(),
            },
        }],
    )
    .unwrap();
    let link = fixture.root.with_file_name("linked");
    symlink(&fixture.root, &link).unwrap();
    let mut work = fixture.open(&link, true, false, cx);
    assert!(!member.join("metadata.pid").exists());
    work.update(|view, _, cx| view.open_document(link.join("apps/demo/src/main.rs"), cx));
    work.until("nested Cargo workspace did not load", |work| {
        work.read(|view, _| view.cargo_run.workspaces.len() == 1 && view.angular_targets.len() == 1)
    });
    work.update(|view, _, _| {
        view.run_configs.record_temporary(
            "Scratch",
            Target::Command {
                line: "scratch".into(),
                cwd: fixture.root.clone(),
            },
        );
    });
    selector(&mut work);
    assert_eq!(
        titles(&work),
        [
            "Saved build",
            "Scratch",
            "ng: web:serve",
            "cargo run · apps/demo",
            "cargo test · apps/demo",
            "cargo check · apps/demo",
            "cargo run: app (bin app) · apps/demo",
        ]
    );
    pick(&mut work, "cargo run: app (bin app) · apps/demo");
    work.until("the chosen Cargo row did not run", |work| {
        work.read(|view, _| {
            view.runs
                .model
                .current()
                .is_some_and(|run| run.state == State::Exited(ExitStatus::Code(0)))
        })
    });
    assert_eq!(
        fs::read_to_string(member.join("invocation")).unwrap(),
        format!("{}\nrun\n-p\napp\n--bin\napp\n", member.display())
    );
    work.read(|view, _| {
        assert_eq!(view.run_configs.selected, Some(Selection::Temporary(1)));
        let entry = view.run_configs.selected().unwrap().clone();
        let dialog = Dialog::new(
            &[entry],
            None,
            view.canonical_file_operation_root.as_deref().unwrap(),
        );
        assert_eq!(
            dialog.current().unwrap().text(Field::WorkingDirectory),
            "apps/demo"
        );
    });
    cx.quit();
}

#[gpui::test]
fn cargo_run_waits_for_trust_and_reuses_metadata_for_features(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let mut work = fixture.open(&fixture.root, false, false, cx);
    work.update(|view, _, cx| view.answer_folder_trust(false, cx));
    selector(&mut work);
    assert!(titles(&work).is_empty());
    assert!(!fixture.root.join("metadata.pid").exists());
    work.update(|view, _, cx| view.begin_folder_trust(fixture.support.clone(), cx));
    work.until("trust prompt did not open", |work| {
        work.read(|view, _| view.trust_dialog_visible())
    });
    work.update(|view, _, cx| view.answer_folder_trust(true, cx));
    work.until("trust grant did not start Cargo discovery", |work| {
        work.read(|view, _| view.cargo_run.workspaces.len() == 1)
    });
    let calls = fixture.root.join("metadata.calls");
    let initial = fs::read_to_string(&calls).unwrap();
    work.update(|view, _, cx| {
        let mut settings = view.settings.clone();
        settings.rust_cargo_features = "fast, trace".into();
        view.apply_settings(Ok(settings), cx);
    });
    selector(&mut work);
    pick(&mut work, "cargo check");
    work.until(
        "the chosen Cargo command did not write its arguments",
        |_| {
            fs::read_to_string(fixture.root.join("invocation"))
                .is_ok_and(|line| line.ends_with("\ncheck\n--features\nfast,trace\n"))
        },
    );
    assert_eq!(fs::read_to_string(calls).unwrap(), initial);
    cx.quit();
}

#[gpui::test]
fn cargo_run_defers_in_power_save_and_refreshes_a_saved_or_external_manifest(
    cx: &mut TestAppContext,
) {
    use tempest_project::{ChangeKind, ProjectChange, ProjectEvent};

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let mut work = fixture.open(&fixture.root, true, true, cx);
    assert!(!fixture.root.join("metadata.pid").exists());
    selector(&mut work);
    work.until(
        "opening the selector in Power Save did not refresh the Cargo rows",
        |work| titles(work).contains(&"cargo run: app (bin app)".to_owned()),
    );
    work.update(|view, _, cx| view.clear_menu(cx));
    let manifest = fixture.root.join("Cargo.toml");
    let metadata = fixture.root.join("metadata.json");
    let original = fs::read_to_string(&metadata).unwrap();
    let id = work.open(&manifest);
    fs::write(&metadata, original.replace("\"app\"", "\"updated\"")).unwrap();
    work.keys("enter");
    assert!(work.read(|view, _| view.documents.get(id).unwrap().dirty));
    let revision = work.read(|view, _| view.documents.successful_save_revision());
    work.update(|view, _, cx| view.save_document(id, cx));
    work.until("manifest save did not finish", |work| {
        work.read(|view, _| view.documents.successful_save_revision() > revision)
    });
    assert_eq!(
        fs::read_to_string(fixture.root.join("metadata.calls")).unwrap(),
        ".\n"
    );
    selector(&mut work);
    work.until("save did not invalidate the Cargo rows", |work| {
        titles(work).contains(&"cargo run: updated (bin updated)".to_owned())
    });
    work.update(|view, _, cx| {
        view.clear_menu(cx);
        view.set_power_save(false, cx);
    });
    fs::write(&metadata, original.replace("\"app\"", "\"external\"")).unwrap();
    fs::write(
        &manifest,
        "[package]\nname = \"external\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |project, cx| {
            project.handle_watch_event(
                Ok(ProjectEvent::Changes(vec![ProjectChange {
                    path: "Cargo.toml".into(),
                    kind: ChangeKind::Changed,
                }])),
                cx,
            );
        });
    });
    work.until(
        "external manifest edit did not invalidate Cargo discovery",
        |work| work.read(|view, _| view.cargo_run.workspaces[0].packages[0].name == "external"),
    );
    cx.quit();
}

fn wait_for_metadata(work: &mut Workbench, calls: usize) {
    let call_log = work.root.join("metadata.calls");
    work.until("Cargo metadata probe did not settle", |work| {
        fs::read_to_string(&call_log).is_ok_and(|log| log.lines().count() >= calls)
            && work.read(|view, _| !view.cargo_metadata_pending())
    });
    assert_eq!(fs::read_to_string(call_log).unwrap().lines().count(), calls);
}

#[gpui::test]
fn cargo_run_refreshes_added_and_removed_implicit_targets(cx: &mut TestAppContext) {
    use tempest_project::{ChangeKind, ProjectChange};

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let mut work = fixture.open(&fixture.root, true, false, cx);
    wait_for_metadata(&mut work, 1);
    selector(&mut work);

    let metadata_path = fixture.root.join("metadata.json");
    let original = fs::read(&metadata_path).unwrap();
    let mut metadata: serde_json::Value = serde_json::from_slice(&original).unwrap();
    let relative = Path::new("src/bin/tool.rs");
    let target = fixture.root.join(relative);
    let emit = |work: &mut Workbench, kind| {
        work.update(|view, _, cx| {
            view.project.as_ref().unwrap().update(cx, |_, cx| {
                cx.emit(crate::tree::ProjectFilesChanged(
                    vec![ProjectChange {
                        path: relative.into(),
                        kind,
                    }]
                    .into(),
                ));
            });
        });
    };
    fs::create_dir(target.parent().unwrap()).unwrap();
    fs::write(&target, "fn main() {}\n").unwrap();
    metadata["packages"][0]["targets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "kind": ["bin"], "name": "tool", "src_path": target,
        }));
    fs::write(&metadata_path, serde_json::to_vec(&metadata).unwrap()).unwrap();
    emit(&mut work, ChangeKind::Changed);
    let has_tool = |work: &Workbench| {
        titles(work)
            .iter()
            .any(|title| title.starts_with("cargo run: tool"))
    };
    work.until("added Cargo target did not appear", has_tool);
    wait_for_metadata(&mut work, 2);

    emit(&mut work, ChangeKind::Changed);
    assert!(work.read(|view, _| !view.cargo_metadata_pending()));

    fs::remove_file(&target).unwrap();
    fs::write(&metadata_path, original).unwrap();
    emit(&mut work, ChangeKind::Removed);
    work.until("removed Cargo target remained", |work| !has_tool(work));
    wait_for_metadata(&mut work, 3);
    cx.quit();
}

fn emit_implicit_target_change(
    work: &mut Workbench,
    path: &Path,
    kind: tempest_project::ChangeKind,
) {
    work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |_, cx| {
            cx.emit(crate::tree::ProjectFilesChanged(
                vec![tempest_project::ProjectChange {
                    path: path.into(),
                    kind,
                }]
                .into(),
            ));
        });
    });
}

fn metadata_with_tool(root: &Path, original: &[u8], path: &Path, kind: &str) {
    let mut metadata: serde_json::Value = serde_json::from_slice(original).unwrap();
    metadata["packages"][0]["targets"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "kind": [kind], "name": "tool", "src_path": root.join(path),
        }));
    fs::write(
        root.join("metadata.json"),
        serde_json::to_vec(&metadata).unwrap(),
    )
    .unwrap();
}

fn has_tool(work: &Workbench) -> bool {
    titles(work)
        .iter()
        .any(|title| title.starts_with("cargo run: tool"))
}

#[gpui::test]
fn cargo_run_implicit_targets_follow_directory_form_examples(cx: &mut TestAppContext) {
    use tempest_project::ChangeKind;

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let original = fs::read(fixture.root.join("metadata.json")).unwrap();
    let mut work = fixture.open(&fixture.root, true, false, cx);
    wait_for_metadata(&mut work, 1);
    selector(&mut work);

    let relative = Path::new("examples/tool/main.rs");
    let target = fixture.root.join(relative);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "fn main() {}\n").unwrap();
    metadata_with_tool(&fixture.root, &original, relative, "example");
    emit_implicit_target_change(&mut work, relative, ChangeKind::Changed);
    work.until("the directory-form example did not appear", has_tool);
    wait_for_metadata(&mut work, 2);

    fs::remove_file(target).unwrap();
    fs::write(fixture.root.join("metadata.json"), original).unwrap();
    emit_implicit_target_change(&mut work, relative, ChangeKind::Removed);
    work.until("the deleted directory-form example remained", |work| {
        !has_tool(work)
    });
    wait_for_metadata(&mut work, 3);
    cx.quit();
}

fn assert_implicit_target_removed(
    cx: &mut TestAppContext,
    source: &str,
    removal: &str,
    kind: &str,
    symlinked: bool,
) {
    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let metadata = fixture.root.join("metadata.json");
    let original = fs::read(&metadata).unwrap();
    let source = Path::new(source);
    let target = fixture.root.join(source);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    if symlinked {
        let implementation = fixture.root.join("src/tool_impl.rs");
        fs::write(&implementation, "fn main() {}\n").unwrap();
        symlink(&implementation, &target).unwrap();
    } else {
        fs::write(&target, "fn main() {}\n").unwrap();
    }
    metadata_with_tool(&fixture.root, &original, source, kind);
    let mut work = fixture.open(&fixture.root, true, false, cx);
    wait_for_metadata(&mut work, 1);
    selector(&mut work);
    assert!(has_tool(&work));

    let removed = fixture.root.join(removal);
    if removed.is_dir() {
        fs::remove_dir_all(removed).unwrap();
    } else {
        fs::remove_file(removed).unwrap();
    }
    fs::write(metadata, original).unwrap();
    emit_implicit_target_change(
        &mut work,
        Path::new(removal),
        tempest_project::ChangeKind::Removed,
    );
    work.until("the deleted implicit target remained", |work| {
        !has_tool(work)
    });
    wait_for_metadata(&mut work, 2);
    cx.quit();
}

#[gpui::test]
fn cargo_run_implicit_targets_follow_symlink_removal(cx: &mut TestAppContext) {
    assert_implicit_target_removed(cx, "src/bin/tool.rs", "src/bin/tool.rs", "bin", true);
}

#[gpui::test]
fn cargo_run_implicit_targets_follow_bin_directory_removal(cx: &mut TestAppContext) {
    assert_implicit_target_removed(cx, "src/bin/tool/main.rs", "src/bin", "bin", false);
}

#[gpui::test]
fn cargo_run_implicit_targets_follow_examples_directory_removal(cx: &mut TestAppContext) {
    assert_implicit_target_removed(cx, "examples/tool.rs", "examples", "example", false);
}

#[gpui::test]
fn cargo_run_discards_in_flight_metadata_for_a_deleted_target(cx: &mut TestAppContext) {
    use tempest_project::ChangeKind;

    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let metadata = fixture.root.join("metadata.json");
    let original = fs::read(&metadata).unwrap();
    let mut work = fixture.open(&fixture.root, true, false, cx);
    wait_for_metadata(&mut work, 1);
    selector(&mut work);
    assert!(!has_tool(&work));

    let hold_reply = |stage| {
        let gate = fixture.root.join(format!("metadata-{stage}.fifo"));
        assert!(
            std::process::Command::new("/usr/bin/mkfifo")
                .arg(&gate)
                .status()
                .unwrap()
                .success()
        );
        gate
    };
    let relative = Path::new("src/bin/tool.rs");
    let target = fixture.root.join(relative);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, "fn main() {}\n").unwrap();
    metadata_with_tool(&fixture.root, &original, relative, "bin");
    let added_gate = hold_reply("added");
    emit_implicit_target_change(&mut work, relative, ChangeKind::Changed);
    work.until("the add probe did not capture its metadata", |_| {
        fixture.root.join("metadata-added.captured").exists()
    });

    fs::remove_file(target).unwrap();
    fs::write(metadata, original).unwrap();
    let removed_gate = hold_reply("removed");
    let removed_snapshot = fixture.root.join("metadata-removed.captured");
    emit_implicit_target_change(&mut work, relative, ChangeKind::Removed);
    fs::write(added_gate, "release").unwrap();
    work.until("the stale probe did not finish", |work| {
        removed_snapshot.exists() || work.read(|view, _| !view.cargo_metadata_pending())
    });
    // The fresh result is still held, so it cannot hide a stale row publication.
    assert!(
        !has_tool(&work),
        "in-flight metadata published a deleted target"
    );
    assert!(
        removed_snapshot.exists(),
        "the deletion did not cause a new probe"
    );
    fs::write(removed_gate, "release").unwrap();
    wait_for_metadata(&mut work, 3);
    assert!(!has_tool(&work));
    cx.quit();
}

#[gpui::test]
fn cargo_run_retries_failed_metadata_when_the_selector_opens(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    crate_at(&fixture.root);
    fs::write(fixture.root.join("fail-next-metadata"), "").unwrap();
    let mut work = fixture.open(&fixture.root, true, false, cx);
    wait_for_metadata(&mut work, 1);
    assert!(work.read(|view, _| view.cargo_run.workspaces.is_empty()));

    selector(&mut work);
    work.until(
        "opening the selector did not retry Cargo metadata",
        |work| {
            titles(work)
                .iter()
                .any(|title| title == "cargo run: app (bin app)")
        },
    );
    wait_for_metadata(&mut work, 2);
    cx.quit();
}

#[gpui::test]
fn cargo_run_keeps_known_rows_when_a_later_metadata_probe_fails(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let mut work = fixture.open(&fixture.root, true, false, cx);
    wait_for_metadata(&mut work, 1);
    selector(&mut work);
    let before = titles(&work);
    assert!(
        before
            .iter()
            .any(|title| title == "cargo run: app (bin app)")
    );

    fs::write(fixture.root.join("fail-metadata"), "").unwrap();
    work.update(|view, _, cx| view.refresh_cargo_run(cx));
    wait_for_metadata(&mut work, 2);
    assert_eq!(titles(&work), before);
    cx.quit();
}

#[gpui::test]
fn cargo_run_gutter_reports_the_metadata_error(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    crate_at(&fixture.root);
    fs::write(fixture.root.join("fail-metadata"), "").unwrap();
    let mut work = fixture.open(&fixture.root, true, false, cx);
    work.open(&fixture.root.join("src/main.rs"));
    wait_for_metadata(&mut work, 1);
    work.until("Cargo gutter action did not appear", |work| {
        work.read(|view, _| {
            view.documents
                .active()
                .and_then(|doc| view.cargo_main_row(doc))
                == Some(0)
        })
    });
    work.update(|view, _, cx| {
        let anchor = Rect {
            x: 40.,
            y: 80.,
            width: 16.,
            height: 16.,
        };
        assert!(view.open_cargo_gutter_menu(0, anchor, cx));
    });
    work.visual
        .update(|window, cx| window.simulate_next_frame(cx));
    work.read(|view, _| {
        let row = &view.menu.as_ref().unwrap().state.levels[0].rows[0];
        assert!(!row.enabled);
        assert_eq!(
            view.tooltips.content_for("menu-0-0").unwrap().lines(),
            ["error: fake Cargo metadata failure"]
        );
    });
    wait_for_metadata(&mut work, 2);
    cx.quit();
}

fn held_probe(fixture: &crate::run_tests::Fixture, cx: &mut TestAppContext) -> libc::pid_t {
    use crate::run_tests::wait;

    crate_at(&fixture.project);
    fs::write(fixture.project.join("hold-metadata"), "").unwrap();
    let cargo = fixture.project.join("cargo");
    fs::write(&cargo, SHIM).unwrap();
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
    fixture.view(cx).update(cx, |view, cx| {
        view.run_environment = Some(fixture.project.clone().into_os_string());
        view.refresh_cargo_run(cx);
    });
    let path = fixture.project.join("metadata.pid");
    let pid = || {
        fs::read_to_string(&path)
            .ok()?
            .trim()
            .parse::<libc::pid_t>()
            .ok()
    };
    wait(cx, |_| pid().is_some());
    let pid = pid().unwrap();
    assert_eq!(unsafe { libc::getpgid(pid) }, pid);
    pid
}

#[gpui::test]
fn cargo_run_cmd_q_reaps_metadata(cx: &mut TestAppContext) {
    let fixture = crate::run_tests::Fixture::new(cx, true);
    let pid = held_probe(&fixture, cx);
    let view = fixture.view(cx);
    cx.dispatch_action(fixture.window.into(), crate::actions::Quit);
    assert!(view.read_with(cx, |view, _| view.quit_started));
    crate::run_tests::wait(cx, |_| unsafe { libc::kill(pid, 0) } == -1);
    assert_eq!(unsafe { libc::killpg(pid, 0) }, -1);
}

#[gpui::test]
fn cargo_run_project_switch_reaps_metadata_before_replacement(cx: &mut TestAppContext) {
    let fixture = crate::run_tests::Fixture::new(cx, true);
    let pid = held_probe(&fixture, cx);
    let outgoing = fixture.view(cx);
    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: fixture.next.clone(),
        })
    });
    crate::run_tests::wait(cx, |cx| {
        fixture.view(cx).read_with(cx, |view, _| {
            view.project_root.as_ref() == Some(&fixture.next)
        })
    });
    assert_eq!(
        outgoing.read_with(cx, |view, _| view.project_root.clone()),
        Some(fixture.project.clone())
    );
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
    assert_eq!(unsafe { libc::killpg(pid, 0) }, -1);
    cx.quit();
}

#[gpui::test]
fn cargo_run_selector_opens_with_three_hundred_examples(cx: &mut TestAppContext) {
    let fixture = Fixture::new();
    crate_at(&fixture.root);
    let path = fixture.root.join("metadata.json");
    let mut metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let targets = metadata["packages"][0]["targets"].as_array_mut().unwrap();
    targets.extend((0..300).map(|index| {
        serde_json::json!({
            "kind": ["example"],
            "name": format!("example-{index}"),
            "src_path": fixture.root.join(format!("examples/example-{index}.rs"))
        })
    }));
    fs::write(path, serde_json::to_vec(&metadata).unwrap()).unwrap();
    let mut work = fixture.open(&fixture.root, true, false, cx);
    work.until("Cargo examples did not load", |work| {
        work.read(|view, _| !view.cargo_run.workspaces.is_empty())
    });
    let start = std::time::Instant::now();
    selector(&mut work);
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    eprintln!(
        "Run selector with 300 Cargo examples: {:.1} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
    let titles = titles(&work);
    assert_eq!(titles.len(), 305);
    assert_eq!(
        titles.last().unwrap(),
        "cargo run: example-299 (example app)"
    );
    const LAST_ROW: &str = "menu-row-title-0-304";
    assert!(work.bounds(LAST_ROW).is_none());
    work.update(|view, window, cx| {
        view.menu.as_mut().unwrap().state.hover(0, Some(304), 0);
        view.menu_effect(crate::state::menu::Effect::None, window, cx);
    });
    work.visual.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
    assert!(work.bounds(LAST_ROW).is_some());
    cx.quit();
}

#[gpui::test]
fn cargo_run_project_switch_reaps_a_running_cargo_run_and_its_child(cx: &mut TestAppContext) {
    use crate::run_tests::wait;

    let fixture = crate::run_tests::Fixture::new(cx, true);
    crate_at(&fixture.project);
    let cargo = fixture.project.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then exec /bin/cat metadata.json; fi
/bin/sleep 60 &
child=$!
printf '%s %s\n' "$$" "$child" > run.pid
wait "$child"
"#,
    )
    .unwrap();
    fs::set_permissions(cargo, fs::Permissions::from_mode(0o755)).unwrap();
    let view = fixture.view(cx);
    view.update(cx, |view, cx| {
        view.run_environment = Some(fixture.project.clone().into_os_string());
        view.refresh_cargo_run(cx);
    });
    wait(cx, |cx| {
        view.read_with(cx, |view, _| view.cargo_run.workspaces.len() == 1)
    });
    fixture
        .window
        .update(cx, |_, window, cx| {
            view.update(cx, |view, cx| {
                view.toggle_run_menu(cx);
                let menu = &mut view.menu.as_mut().unwrap().state;
                let index = menu.levels[0]
                    .rows
                    .iter()
                    .position(|row| row.title() == "cargo run")
                    .unwrap();
                let effect = menu.activate(0, index);
                view.menu_effect(effect, window, cx);
            })
        })
        .unwrap();
    let pid_file = fixture.project.join("run.pid");
    wait(cx, |_| {
        fs::read_to_string(&pid_file).is_ok_and(|text| text.ends_with('\n'))
    });
    let text = fs::read_to_string(&pid_file).unwrap();
    let (cargo, child) = text.trim().split_once(' ').unwrap();
    let (cargo, child): (libc::pid_t, libc::pid_t) =
        (cargo.parse().unwrap(), child.parse().unwrap());
    let alive = |pid| unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive(cargo) && alive(child));
    assert_eq!(unsafe { libc::getpgid(child) }, cargo);

    cx.update(|app| {
        app.dispatch_action(&crate::project_switch::OpenRecentProject {
            path: fixture.next.clone(),
        })
    });
    wait(cx, |cx| {
        fixture.view(cx).read_with(cx, |view, _| {
            view.project_root.as_ref() == Some(&fixture.next)
        })
    });
    let survivors = [cargo, child]
        .into_iter()
        .filter(|pid| alive(*pid))
        .collect::<Vec<_>>();
    for pid in &survivors {
        unsafe { libc::kill(*pid, libc::SIGKILL) };
    }
    assert!(
        survivors.is_empty(),
        "cargo run processes survived: {survivors:?}"
    );
    cx.quit();
}
