use std::{fs, path::Path, sync::Arc};

use gpui::TestAppContext;
use tempest_project::{ChangeKind, ProjectChange, TrustStore};
use tempest_text::{Buffer, SelectionSet};

use crate::{
    aliases::completion_rows,
    framework_lsp::framework_lsp_tests::{Workbench as ServerWorkbench, wait},
    refactor_test_support::Workbench,
    state::{settings_dialog::Page, theme::Appearance, trust::FolderTrust},
    theme_adapter::{ThemeAdapter, color, length},
    vue_bridge::vue_bridge_tests::{select, traffic},
};

const MAIN: &str = "src/main.ts";
const BUTTON: &str = "src/components/Button.ts";
const MANUAL: &str = "config/custom.vite.config.ts";

fn copy_fixture(root: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/alias-sample");
    for file in [
        MAIN,
        BUTTON,
        MANUAL,
        "src/assets/logo.ts",
        "src/lib/format.ts",
        "tsconfig.json",
        "vite.config.ts",
    ] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(source.join(file), path).unwrap();
    }
}

struct Project {
    _temp: tempfile::TempDir,
    work: Workbench,
}

impl Project {
    fn new(cx: &mut TestAppContext, trusted: bool, link: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        copy_fixture(&root);
        let project = if link {
            let link = temp.path().join("linked-project");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            link
        } else {
            root
        };
        let mut work = Workbench::new(&project, cx);
        work.update(|view, _, cx| {
            view.prepare_frameworks_scene_driver();
            let mut trust = FolderTrust::load(project.clone(), temp.path().join("trust"));
            if trusted {
                let (persisted, result) = trust.persist();
                result.unwrap();
                trust = persisted;
            } else {
                trust.dont_trust();
            }
            view.folder_trust = Some(trust);
            cx.notify();
        });
        work.open(&project.join(MAIN).canonicalize().unwrap());
        work.until("no syntax for alias fixture", |work| {
            work.read(|view, _| view.active_syntax_ready())
        });
        work.update(|_, window, _| window.activate_window());
        work.settle();
        work.visual
            .update(|window, _| assert!(window.is_window_active()));
        Self { _temp: temp, work }
    }

    fn select(&mut self, marker: &str, offset: usize) {
        self.work.update(|view, window, cx| {
            view.focus_editor(window, cx);
            let doc = view.documents.active().unwrap();
            let text = doc.buffer.as_ref().unwrap().to_string();
            view.select_at(text.find(marker).unwrap() + offset, false, false, cx);
        });
    }

    fn settings(&mut self) {
        self.work.update(|view, window, cx| {
            window.activate_window();
            view.open_settings_dialog(Page::Frameworks, window, cx);
            view.alias_settings_scroll.scroll_to_bottom();
        });
        self.work
            .visual
            .update(|window, cx| window.simulate_next_frame(cx));
        self.work.settle();
        self.work.click("alias-manual");
        self.work
            .visual
            .update(|window, cx| window.simulate_next_frame(cx));
        assert!(
            self.work
                .read(|view, _| view.settings_dialog.as_ref().unwrap().alias_manual)
        );
    }

    fn until_completion(&mut self, check: impl Fn(&crate::state::completion::List) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            self.work
                .visual
                .update(|window, cx| window.simulate_next_frame(cx));
            self.work.settle();
            if self.work.read(|view, _| {
                view.documents
                    .active()
                    .unwrap()
                    .completion
                    .showing
                    .as_ref()
                    .is_some_and(&check)
            }) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "alias completion did not reach the workbench"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

#[gpui::test]
fn definition_on_an_alias_specifier_opens_the_file(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.select("@/components/Button", 5);
    project
        .work
        .update(|view, _, cx| assert!(view.go_to_definition(cx)));
    project.work.until("did not open alias target", |work| {
        work.read(|view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.path.ends_with(BUTTON))
        })
    });
}

fn definition_server(cx: &mut TestAppContext, import: &str, return_empty: bool) -> ServerWorkbench {
    let work = ServerWorkbench::new(cx, true, &["typescript-language-server"]);
    let root = &work.fixture.root;
    copy_fixture(root);
    fs::write(root.join(MAIN), import).unwrap();
    fs::write(root.join("src/server-target.ts"), "export {};").unwrap();
    if return_empty {
        fs::write(root.join("no-framework-definitions"), "").unwrap();
    }
    let id = work.open(MAIN, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.active_syntax_ready()
                && view.lsp_status.connection.is_some()
                && view.lsp_attached.contains_key(&id)
        })
    });
    work
}

#[gpui::test]
fn definition_on_a_relative_specifier_is_untouched(cx: &mut TestAppContext) {
    let work = definition_server(cx, "import { Button } from './components/Button';", false);
    select(&work, "./comp", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents
                .active()
                .is_some_and(|doc| doc.path.ends_with("src/server-target.ts"))
        })
    });
    cx.quit();
}

#[gpui::test]
fn an_imported_identifier_falls_back_to_the_resolved_file_export(cx: &mut TestAppContext) {
    let work = definition_server(
        cx,
        "import { Button as LocalButton } from '@/components/Button';\nLocalButton('test');\n",
        true,
    );
    select(&work, "\nLocal", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents.active().is_some_and(|doc| {
                doc.path.ends_with(BUTTON)
                    && doc.selections.selections[0].head == "export function ".len()
            })
        })
    });
    assert!(
        traffic(&work, "typescript-language-server")
            .iter()
            .any(|message| message["method"] == "textDocument/definition")
    );
    cx.quit();
}

#[gpui::test]
fn a_default_export_reports_not_found(cx: &mut TestAppContext) {
    let work = definition_server(
        cx,
        "import Button from '@/components/Button';\nButton('test');",
        true,
    );
    select(&work, "\nBut", cx);
    work.owner
        .update(cx, |view, cx| assert!(view.go_to_definition(cx)));
    wait(cx, |cx| {
        work.owner
            .read_with(cx, |view, _| !view.definition_pending())
    });
    work.owner.read_with(cx, |view, _| {
        assert!(view.documents.active().unwrap().path.ends_with(MAIN))
    });
    cx.quit();
}

#[gpui::test]
fn completion_offers_alias_keys_then_directory_entries(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    for (typed, expected) in [("@", "@/"), ("@/comp", "@/components/")] {
        project.select("@/components/Button", typed.len());
        project
            .work
            .update(|view, _, cx| assert!(view.trigger_completion(cx)));
        project.until_completion(|list| {
            list.payload.iter().any(|row| row.label == expected) && !list.view.is_empty()
        });
    }
}

#[gpui::test]
fn alias_rows_are_deduplicated_against_server_rows(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.select("@/components/Button", "@/comp".len());
    project
        .work
        .update(|view, _, cx| assert!(view.trigger_completion(cx)));
    project.until_completion(|list| !list.payload.is_empty());
    project.work.read(|view, _| {
        let list = view
            .documents
            .active()
            .unwrap()
            .completion
            .showing
            .as_ref()
            .unwrap();
        let rows = completion_rows(
            vec!["@/components/".into(), "@/assets/".into()],
            0..0,
            list.request_version,
            Some(list),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].payload.label, "@/assets/");
    });
}

#[gpui::test]
fn a_config_change_drops_the_table(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    let alias = project.work.read(|view, _| view.alias_project().unwrap());
    let before = alias.table(&alias.root).unwrap();
    assert!(Arc::ptr_eq(&before, &alias.table(&alias.root).unwrap()));
    project.work.update(|view, _, cx| {
        view.project.as_ref().unwrap().update(cx, |_, cx| {
            cx.emit(crate::tree::ProjectFilesChanged(Arc::from([
                ProjectChange {
                    path: "vite.config.ts".into(),
                    kind: ChangeKind::Changed,
                },
            ])));
        })
    });
    project.work.settle();
    assert!(!Arc::ptr_eq(&before, &alias.table(&alias.root).unwrap()));
}

#[gpui::test]
fn power_save_rebuilds_only_on_an_explicit_request(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.select("@/components/Button", "@/comp".len());
    project.work.update(|view, _, cx| {
        view.set_power_save(true, cx);
        let doc = view.documents.active().unwrap();
        assert!(view.capture_alias_completion(doc, false).is_none());
        assert!(view.capture_alias_completion(doc, true).is_some());
        assert!(view.trigger_completion(cx));
    });
    project.until_completion(|list| list.payload.iter().any(|row| row.label == "@/components/"));
}

#[gpui::test]
fn an_untrusted_folder_gets_no_alias_rows(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, false, false);
    project.select("@/components/Button", "@/comp".len());
    project
        .work
        .update(|view, _, cx| assert!(!view.trigger_completion(cx)));
}

#[gpui::test]
fn paths_are_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, true);
    project.settings();
    project.work.update(|view, window, cx| {
        let input = &mut view.settings_dialog.as_mut().unwrap().alias_path;
        input.buffer = Buffer::new(MANUAL);
        input.selections = SelectionSet::caret(MANUAL.len());
        view.apply_alias_settings(window, cx);
        assert_eq!(
            view.settings_dialog
                .as_ref()
                .unwrap()
                .alias_status
                .as_deref(),
            Some("Using config/custom.vite.config.ts")
        );
    });
    let alias = project.work.read(|view, _| view.alias_project().unwrap());
    assert_eq!(
        tempest_resolve::manual_config(&alias.root, &TrustStore::load(&alias.trust_directory))
            .unwrap()
            .relative
            .as_deref(),
        Some(Path::new(MANUAL))
    );
}

#[gpui::test]
fn the_selected_mode_uses_the_segment_fill_and_apply_keeps_its_own_width(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.settings();
    let work = &mut project.work;
    let mut failures = Vec::new();
    for appearance in [Appearance::Dark, Appearance::Light] {
        work.update(|_, _, cx| cx.set_global(ThemeAdapter::new(appearance)));
        work.settle();
        for (selected, unselected) in [
            ("alias-automatic", "alias-manual"),
            ("alias-manual", "alias-automatic"),
        ] {
            work.click(selected);
            let selected_bounds = work.bounds(selected).unwrap();
            let unselected_bounds = work.bounds(unselected).unwrap();
            let track = work.bounds("alias-mode-track");
            let apply = work.bounds("alias-apply").unwrap();
            let pane = work.bounds("settings-page-content").unwrap();
            work.visual.update(|window, cx| {
                let a = cx.global::<ThemeAdapter>();
                let c = &a.theme.color;
                let scale = window.scale_factor();
                let quads = window.painted_quads();
                let selected_bounds = selected_bounds.scale(scale);
                let paints = |bounds, fill| {
                    quads
                        .iter()
                        .any(|quad| quad.bounds == bounds && quad.background == color(fill).into())
                };
                if !paints(selected_bounds, c.fill_active)
                    || paints(selected_bounds, c.fill_selected)
                    || paints(unselected_bounds.scale(scale), c.fill_active)
                {
                    failures.push(format!(
                        "{appearance:?} {selected} has incorrect segment fill"
                    ));
                }
                if !track.is_some_and(|track| {
                    let track = track.scale(scale);
                    paints(track, c.surface_chrome) && selected_bounds.is_contained_within(&track)
                }) {
                    failures.push(format!("{appearance:?} {selected} lacks a chrome track"));
                }
                if apply.size.width >= pane.size.width / 2.
                    || apply.size.width < length(a.scales.metric.button_min_width)
                {
                    failures.push(format!(
                        "{appearance:?} {selected} Apply width {} for pane width {}",
                        apply.size.width, pane.size.width
                    ));
                }
            });
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[gpui::test]
fn manual_path_field_telex_enter_escape_tab(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.settings();
    for (key, expected) in [("enter", "đ"), ("tab", "đđ"), ("escape", "đđ")] {
        project.work.mark("đ");
        assert!(
            project
                .work
                .read(|view, _| view.text_target().unwrap().composition().is_some())
        );
        project.work.keys(key);
        project.work.read(|view, _| {
            let input = view.text_target().unwrap();
            assert!(input.composition().is_none());
            assert_eq!(input.buffer.serialize(), expected);
        });
    }
    assert!(!project.work.root.join(".tempest/resolve.json").exists());
}

#[gpui::test]
fn space_in_a_text_field_types_a_space(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.settings();
    project.work.keys("space");
    assert_eq!(
        project
            .work
            .read(|view, _| view.text_target().unwrap().buffer.serialize()),
        " "
    );
}

#[gpui::test]
fn up_and_down_keep_alias_composition(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.settings();
    project.work.mark("đ");
    project.work.keys("up down");
    assert!(
        project
            .work
            .read(|view, _| view.text_target().unwrap().composition().is_some())
    );
}

#[gpui::test]
fn applying_a_bad_path_shows_the_error_and_writes_nothing(cx: &mut TestAppContext) {
    let mut project = Project::new(cx, true, false);
    project.settings();
    project.work.update(|view, _, _| {
        let input = &mut view.settings_dialog.as_mut().unwrap().alias_path;
        input.buffer = Buffer::new("config/missing.ts");
    });
    project.work.keys("enter");
    assert!(project.work.read(|view, _| {
        view.settings_dialog
            .as_ref()
            .unwrap()
            .alias_error
            .as_ref()
            .is_some_and(|error| error.contains("config/missing.ts"))
    }));
    let error = project
        .work
        .read(|view, _| view.settings_dialog.as_ref().unwrap().alias_error.clone());
    project.work.click("alias-manual");
    project.work.read(|view, _| {
        assert_eq!(view.settings_dialog.as_ref().unwrap().alias_error, error);
    });
    assert!(!project.work.root.join(".tempest/resolve.json").exists());
}

mod usages_and_errors {
    use super::*;
    use crate::state::{
        find_results::Status,
        find_usages::{Scope, UsageQuery, classify},
    };
    use gpui::VisualTestContext;
    use std::{collections::HashMap, os::unix::fs::PermissionsExt, sync::atomic::AtomicBool};
    use tempest_lsp::lifecycle::Encoding;
    use tempest_project::DocumentKey;

    fn from_button(project: &Project) -> Vec<crate::state::lsp::UsageTarget> {
        let alias = project.work.read(|view, _| view.alias_project().unwrap());
        alias
            .usage_targets(
                &UsageQuery {
                    origin: DocumentKey::new(alias.root.join(BUTTON)).unwrap(),
                    symbol: "Button".into(),
                    byte: "export function But".len(),
                    scope: Scope::PROJECT_FILES,
                },
                &HashMap::new(),
                Encoding::Utf16,
                &AtomicBool::new(false),
            )
            .0
    }

    #[gpui::test]
    fn usages_include_import_sites_reached_through_a_bundler_alias(cx: &mut TestAppContext) {
        let work = ServerWorkbench::new(cx, true, &["typescript-language-server"]);
        let root = &work.fixture.root;
        copy_fixture(root);
        fs::write(root.join("alias-references.json"), "[]").unwrap();
        let id = work.open(BUTTON, cx);
        wait(cx, |cx| {
            work.owner.read_with(cx, |view, _| {
                view.active_syntax_ready()
                    && view.action_context().can_references
                    && view.lsp_attached.contains_key(&id)
            })
        });
        select(&work, "export function But", cx);
        let mut visual = VisualTestContext::from_window(work.window.into(), cx);
        visual.update(|window, cx| {
            work.owner.update(cx, |view, cx| {
                view.set_power_save(true, cx);
                view.find_usages(window, cx);
            });
        });
        wait(cx, |cx| {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(32));
            work.owner.read_with(cx, |view, _| {
                view.find_window.window.active().is_some_and(|tab| {
                    matches!(&tab.run.status, Status::Done(_) | Status::Failed(_))
                })
            })
        });
        work.owner.read_with(cx, |view, _| {
            let tab = view.find_window.window.active().unwrap();
            match &tab.run.status {
                Status::Done(summary) => assert_eq!(summary.matches, 2),
                Status::Failed(message) => panic!("{message}"),
                _ => unreachable!(),
            }
        });
        assert!(
            traffic(&work, "typescript-language-server")
                .iter()
                .any(|message| message["method"] == "textDocument/references")
        );
        cx.quit();
    }

    #[gpui::test]
    fn a_text_hit_that_resolves_elsewhere_is_dropped(cx: &mut TestAppContext) {
        let project = Project::new(cx, true, false);
        let nested = project.work.root.join("src/nested");
        fs::create_dir_all(nested.join("shadow/components")).unwrap();
        fs::write(
            nested.join("main.ts"),
            "import { Button } from '@/components/Button';",
        )
        .unwrap();
        fs::write(
            nested.join("shadow/components/Button.ts"),
            "export const Button = 2;",
        )
        .unwrap();
        fs::write(
            nested.join("vite.config.ts"),
            "export default { resolve: { alias: { '@': './shadow' } } };",
        )
        .unwrap();
        let rows = from_button(&project);
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter()
                .all(|row| row.key.path() == project.work.root.join(MAIN))
        );
    }

    #[gpui::test]
    fn a_shadowing_local_declaration_does_not_collect_alias_usages(cx: &mut TestAppContext) {
        let project = Project::new(cx, true, false);
        let alias = project.work.read(|view, _| view.alias_project().unwrap());
        let origin = DocumentKey::new(alias.root.join(BUTTON)).unwrap();
        let source = "export const Button = 1;\nfunction f() { const Button = 2; return Button; }";
        let overlay = HashMap::from([(origin.clone(), Buffer::new(source))]);
        let query = UsageQuery {
            origin,
            symbol: "Button".into(),
            byte: source.rfind("Button").unwrap() + 1,
            scope: Scope::PROJECT_FILES,
        };
        assert!(
            alias
                .usage_targets(&query, &overlay, Encoding::Utf16, &AtomicBool::new(false))
                .0
                .is_empty()
        );
    }

    #[gpui::test]
    fn alias_usages_follow_the_renamed_binding_and_skip_shadowing(cx: &mut TestAppContext) {
        let project = Project::new(cx, true, false);
        let alias = project.work.read(|view, _| view.alias_project().unwrap());
        let importer = DocumentKey::new(alias.root.join(MAIN)).unwrap();
        let source = "import { Button as Action } from '@/components/Button';\nAction();\nfunction demo(Action: () => void) { Action(); }\n";
        let overlay = HashMap::from([(importer.clone(), Buffer::new(source))]);
        for (origin, symbol, byte) in [
            (
                DocumentKey::new(alias.root.join(BUTTON)).unwrap(),
                "Button",
                "export function But".len(),
            ),
            (
                importer.clone(),
                "Action",
                source.find("\nAction").unwrap() + 3,
            ),
        ] {
            let (targets, _) = alias.usage_targets(
                &UsageQuery {
                    origin,
                    symbol: symbol.into(),
                    byte,
                    scope: Scope::PROJECT_FILES,
                },
                &overlay,
                Encoding::Utf16,
                &AtomicBool::new(false),
            );
            let mut positions = targets
                .iter()
                .map(|target| {
                    assert_eq!(target.key, importer);
                    (target.range.start.line, target.range.start.character)
                })
                .collect::<Vec<_>>();
            positions.sort_unstable();
            assert_eq!(positions, [(0, 9), (1, 0)], "query from {symbol}");
        }
    }

    #[gpui::test]
    fn alias_rows_are_not_duplicated_with_server_rows(cx: &mut TestAppContext) {
        let project = Project::new(cx, true, false);
        let rows = from_button(&project);
        assert_eq!(rows.len(), 2);
        let server = crate::state::lsp::UsageTarget {
            key: DocumentKey::new(project.work.root.join(MAIN)).unwrap(),
            range: tempest_lsp::sync::Range {
                start: tempest_lsp::sync::Position {
                    line: 0,
                    character: 9,
                },
                end: tempest_lsp::sync::Position {
                    line: 0,
                    character: 15,
                },
            },
            encoding: Encoding::Utf16,
        };
        let combined = classify(
            [vec![server], rows].concat(),
            "Button",
            &HashMap::new(),
            &project.work.root,
            &AtomicBool::new(false),
        );
        assert_eq!(combined[0].usages.len(), 2);
        assert_eq!(
            combined[0].usages[0].kind,
            Some(tempest_syntax::UsageKind::Import)
        );
    }

    #[gpui::test]
    fn usages_rows_are_relative_under_a_symlinked_root(cx: &mut TestAppContext) {
        let project = Project::new(cx, true, true);
        let rows = from_button(&project);
        let files = classify(
            rows,
            "Button",
            &HashMap::new(),
            &project.work.root,
            &AtomicBool::new(false),
        );
        assert_eq!(files.len(), 1);
        assert_eq!(&*files[0].label, MAIN);
        assert!(files[0].usages[0].preview.contains("@/components/Button"));
    }

    #[gpui::test]
    fn project_errors_pass_the_overlay(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let mut project = Project::new(cx, true, false);
        let root = &project.work.root;
        let compiler = root.join("node_modules/typescript/bin");
        fs::create_dir_all(&compiler).unwrap();
        fs::write(compiler.join("tsc"), "").unwrap();
        let node = root.join("node");
        fs::write(&node, "#!/bin/sh\n/bin/cat > seen-overlay\n").unwrap();
        fs::set_permissions(node, fs::Permissions::from_mode(0o755)).unwrap();
        let root = root.clone();
        project.work.update(|view, _, cx| {
            view.set_power_save(true, cx);
            view.lsp_environment.path = root.clone().into_os_string();
            view.settings.project_errors = true;
            view.refresh_project_errors(cx);
        });
        project
            .work
            .until("Project Errors did not publish its alias report", |work| {
                work.read(|view, _| view.code_quality.project.alias_notice.is_some())
            });
        let overlay: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join("seen-overlay")).unwrap()).unwrap();
        let paths = &overlay[root.join("tsconfig.json").to_str().unwrap()];
        assert_eq!(paths["@/*"][0], root.join("src/*").to_str().unwrap());
        assert!(paths.get("#lib/*").is_none());
    }

    #[gpui::test]
    fn the_header_names_unsupported_aliases(cx: &mut TestAppContext) {
        let mut project = Project::new(cx, true, true);
        project.work.update(|view, _, _| {
            let (_, notice) = crate::aliases::project_alias_overlays(
                view.alias_project(),
                Path::new("tsconfig.json"),
                &AtomicBool::new(false),
            );
            view.code_quality.project.alias_notice = notice;
            let header = view.project_alias_header().unwrap();
            assert_eq!(header.matches("could not be read statically").count(), 1);
            assert!(header.contains("/^virtual:/"), "{header}");
        });
    }

    #[gpui::test]
    fn an_untrusted_folder_adds_no_alias_rows(cx: &mut TestAppContext) {
        let project = Project::new(cx, false, false);
        project.work.read(|view, _| {
            assert!(view.alias_project().is_none());
            let (paths, notice) = crate::aliases::project_alias_overlays(
                view.alias_project(),
                Path::new("tsconfig.json"),
                &AtomicBool::new(false),
            );
            assert!(paths.is_empty() && notice.is_none());
        });
    }
}

const ADMIN_CONFIG: &str = "apps/admin/webpack.config.js";
const ADMIN_INDEX: &str = "apps/admin/src/index.js";

fn webpack_project(cx: &mut TestAppContext) -> Project {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    copy_fixture(&root);
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/alias-sample");
    for file in [ADMIN_CONFIG, ADMIN_INDEX] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(source.join(file), path).unwrap();
    }
    let mut work = Workbench::new(&root, cx);
    work.update(|view, _, cx| {
        view.prepare_frameworks_scene_driver();
        let (trust, result) = FolderTrust::load(root.clone(), temp.path().join("trust")).persist();
        result.unwrap();
        view.folder_trust = Some(trust);
        cx.notify();
    });
    work.open(&root.join(ADMIN_INDEX).canonicalize().unwrap());
    work.until("no syntax for the webpack alias fixture", |work| {
        work.read(|view, _| view.active_syntax_ready())
    });
    work.update(|_, window, _| window.activate_window());
    work.settle();
    Project { _temp: temp, work }
}

#[gpui::test]
fn definition_through_a_webpack_alias_opens_the_file(cx: &mut TestAppContext) {
    let mut project = webpack_project(cx);
    project.select("\"Utils\"", 3);
    project
        .work
        .update(|view, _, cx| assert!(view.go_to_definition(cx)));
    project
        .work
        .until("did not open the webpack alias target", |work| {
            work.read(|view, _| {
                view.documents
                    .active()
                    .is_some_and(|doc| doc.path.ends_with("src/lib/format.ts"))
            })
        });
}

#[gpui::test]
fn completion_offers_a_webpack_exact_key(cx: &mut TestAppContext) {
    let mut project = webpack_project(cx);
    project.select("\"Utils\"", "\"Ut".len());
    project
        .work
        .update(|view, _, cx| assert!(view.trigger_completion(cx)));
    project.until_completion(|list| {
        list.payload.iter().any(|row| row.label == "Utils") && !list.view.is_empty()
    });
}

#[gpui::test]
fn clicking_a_renamed_alias_usage_selects_the_local_binding(cx: &mut TestAppContext) {
    use crate::state::{find_results::UsageValidity, find_usages::PopupRow};
    use gpui::{Modifiers, VisualTestContext};

    let (work, call) = renamed_alias_workbench(cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner
            .update(cx, |view, cx| view.open_usages_popup(window, cx));
    });
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.popup
                .as_ref()
                .and_then(|popup| popup.usages.as_ref())
                .is_some_and(|usages| !usages.rows.is_empty())
        })
    });
    let (row, validity) = work.owner.read_with(cx, |view, _| {
        let popup = view.popup.as_ref().unwrap().usages.as_ref().unwrap();
        assert_eq!(popup.model.query.symbol, "Button");
        popup
            .rows
            .iter()
            .enumerate()
            .find_map(|(row, location)| {
                let PopupRow::Usage { file, occurrence } = *location else {
                    return None;
                };
                let file = &popup.model.files[file];
                let usage = &file.usages[occurrence];
                (file.path.ends_with(MAIN) && usage.range == (call..call + 1))
                    .then_some((row, usage.usage_validity))
            })
            .expect("expected a result for the aliased call")
    });
    assert_eq!(row, 1);
    let at = visual.debug_bounds("usages-popup-row-1").unwrap().center();
    visual.simulate_click(at, Modifiers::default());
    assert!(validity == UsageValidity::Current, "the call row is stale");
    assert_renamed_alias_jump(&work, call, cx);
}

#[gpui::test]
fn the_find_window_navigates_a_renamed_alias_usage(cx: &mut TestAppContext) {
    use crate::state::find_results::{Row, Status, UsageValidity};
    use gpui::VisualTestContext;

    let (work, call) = renamed_alias_workbench(cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner.update(cx, |view, cx| {
            view.set_power_save(true, cx);
            view.find_usages(window, cx);
        });
    });
    wait(cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(32));
        work.owner.read_with(cx, |view, _| {
            view.find_window
                .window
                .active()
                .is_some_and(|tab| matches!(&tab.run.status, Status::Done(_) | Status::Failed(_)))
        })
    });
    let (index, validity) = work.owner.read_with(cx, |view, _| {
        let tab = view.find_window.window.active().unwrap();
        if let Status::Failed(message) = &tab.run.status {
            panic!("{message}");
        }
        (0..tab.tree.len())
            .find_map(|index| {
                let Row::Occurrence(file, usage) = tab.tree.row(index)? else {
                    return None;
                };
                (file.path.ends_with(MAIN) && usage.range == (call..call + 1))
                    .then_some((index, usage.usage_validity))
            })
            .expect("expected a Find result for the aliased call")
    });
    visual.update(|_, cx| {
        work.owner
            .update(cx, |view, cx| view.select_find_row(index, cx));
    });
    visual.simulate_keystrokes("enter");
    assert!(validity == UsageValidity::Current, "the call row is stale");
    assert_renamed_alias_jump(&work, call, cx);
}

fn renamed_alias_workbench(cx: &mut TestAppContext) -> (ServerWorkbench, usize) {
    let work = ServerWorkbench::new(cx, true, &["typescript-language-server"]);
    let root = &work.fixture.root;
    copy_fixture(root);
    fs::write(root.join("alias-references.json"), "[]").unwrap();
    let source = "import { Button as B } from '@/components/Button';\nB();\n";
    let call = source.find("\nB()").unwrap() + 1;
    let importer = root.join(MAIN);
    fs::write(&importer, source).unwrap();
    let id = work.open(BUTTON, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.active_syntax_ready()
                && view.action_context().can_references
                && view.lsp_attached.contains_key(&id)
        })
    });
    select(&work, "export function But", cx);
    (work, call)
}

fn assert_renamed_alias_jump(work: &ServerWorkbench, call: usize, cx: &mut TestAppContext) {
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.documents.active().is_some_and(|doc| {
                doc.path.ends_with(MAIN) && doc.selections.selections[0].range() == (call..call + 1)
            })
        })
    });
    cx.quit();
}

#[gpui::test]
fn find_usages_caps_the_combined_server_and_alias_results(cx: &mut TestAppContext) {
    use crate::state::{
        find_results::{Status, UsageValidity},
        lsp::USAGE_LIMIT,
    };
    use gpui::VisualTestContext;
    use tempest_lsp::sync::path_to_uri;

    let work = ServerWorkbench::new(cx, true, &["typescript-language-server"]);
    let root = &work.fixture.root;
    copy_fixture(root);
    fs::write(
        root.join(MAIN),
        format!(
            "import {{ Button as Action }} from '@/components/Button';\n{}",
            "Action();\n".repeat(USAGE_LIMIT - 1),
        ),
    )
    .unwrap();
    let server_only = "src/direct.ts";
    fs::write(
        root.join(server_only),
        "import { Button } from './components/Button';\n",
    )
    .unwrap();
    let locations = [
        (MAIN, 0, 9, 15),
        (server_only, 0, 9, 15),
        (MAIN, USAGE_LIMIT - 1, 0, 6),
    ]
    .map(|(path, line, start, end)| {
        serde_json::json!({
            "uri": path_to_uri(root.join(path)).unwrap(),
            "range": {
                "start": {"line": line, "character": start},
                "end": {"line": line, "character": end},
            },
        })
    });
    fs::write(
        root.join("alias-references.json"),
        serde_json::to_vec(&locations).unwrap(),
    )
    .unwrap();
    let id = work.open(BUTTON, cx);
    wait(cx, |cx| {
        work.owner.read_with(cx, |view, _| {
            view.active_syntax_ready()
                && view.action_context().can_references
                && view.lsp_attached.contains_key(&id)
        })
    });
    select(&work, "export function But", cx);
    let mut visual = VisualTestContext::from_window(work.window.into(), cx);
    visual.update(|window, cx| {
        work.owner
            .update(cx, |view, cx| view.find_usages(window, cx));
    });
    wait(cx, |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(32));
        work.owner.read_with(cx, |view, _| {
            view.find_window
                .window
                .active()
                .is_some_and(|tab| matches!(&tab.run.status, Status::Done(_) | Status::Failed(_)))
        })
    });
    work.owner.read_with(cx, |view, _| {
        let tab = view.find_window.window.active().unwrap();
        let summary = match &tab.run.status {
            Status::Done(summary) => summary,
            Status::Failed(message) => panic!("{message}"),
            _ => unreachable!(),
        };
        assert_eq!(summary.matches, USAGE_LIMIT);
        assert!(tab.results_capped());
        assert!(
            tab.tree
                .files()
                .any(|file| file.path.ends_with(server_only))
        );
        let renamed = tab
            .tree
            .files()
            .find(|file| file.path.ends_with(MAIN))
            .unwrap()
            .occurrences
            .last()
            .unwrap();
        assert_eq!(renamed.line, USAGE_LIMIT - 1);
        assert_eq!(&*renamed.matched, "Action");
        assert!(renamed.usage_validity == UsageValidity::Current);
    });
}
