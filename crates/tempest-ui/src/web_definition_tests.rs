use crate::{
    refactor_test_support::{Workbench, with_server},
    state::css_definitions::Index,
};
use gpui::TestAppContext;
use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use tempest_syntax::css_index::reference_at;
use tempest_text::{Buffer, EditCommand, EditKind};

fn place(work: &mut Workbench, source: &str, name: &str) {
    let at = source.rfind(name).unwrap() + 1;
    work.update(|view, window, cx| {
        view.focus_editor(window, cx);
        view.select_at(at, false, false, cx);
    });
}

fn jump(work: &mut Workbench, source: &str, name: &str, expected: &str, byte: usize) {
    place(work, source, name);
    work.until("F12 is enabled at the reference", |work| {
        work.read(|view, _| view.local_definition_available())
    });
    work.keys("f12");
    work.until("F12 did not jump to the stylesheet symbol", |work| {
        work.read(|view, _| {
            !view.definition_pending()
                && view.documents.active().is_some_and(|doc| {
                    doc.path.ends_with(expected) && doc.selections.selections[0].head == byte
                })
        })
    });
}

#[gpui::test]
fn f12_navigates_stylesheet_references_without_a_server(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let mut work = Workbench::new(temp.path(), cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    for (file, source, usage, target, byte) in [
        (
            "same.scss",
            "$tone: red; .x { color: $tone; }",
            "$tone",
            "same.scss",
            0,
        ),
        (
            "same.css",
            ":root { --tone: red; } .x { color: var(--tone); }",
            "--tone",
            "same.css",
            8,
        ),
        (
            "main.scss",
            "@use \"tokens\" as *; .x { color: $brand; }",
            "$brand",
            "_tokens.scss",
            0,
        ),
        (
            "main.scss",
            "@use \"tokens\" as *; .x { @include ring; }",
            "ring",
            "_tokens.scss",
            20,
        ),
        (
            "main.less",
            "@import \"legacy\"; .x { .glow(); }",
            ".glow",
            "legacy.less",
            0,
        ),
        (
            "index.html",
            "<main class='badge'></main>",
            "badge",
            "badge.scss",
            1,
        ),
        (
            "component.tsx",
            "const card = <main className={'badge'} />;",
            "badge",
            "badge.scss",
            1,
        ),
    ] {
        work.write("_tokens.scss", "$brand: red; @mixin ring { color: red; }");
        work.write("legacy.less", ".glow() { color: red; }");
        work.write("badge.scss", ".badge { color: red; }");
        let path = work.write(file, source);
        // Use a fresh document when the scenario changes text for this path.
        let id = work.open(&path);
        jump(&mut work, source, usage, target, byte);
        work.update(|view, _, cx| view.close_document(id, cx));
    }
    assert!(work.read(|view, _| view.stylesheet_index().unwrap().contains_class("badge")));
}

#[gpui::test]
fn dirty_buffer_targets_and_chooser_paths_work_through_a_symlink(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir(&root).unwrap();
    let aliased = temp.path().join("alias");
    std::os::unix::fs::symlink(&root, &aliased).unwrap();
    let mut work = Workbench::new(&aliased, cx);
    work.update(|view, _, _| view.prepare_web_scene_driver());
    let sheet = work.write("dirty.scss", ".before {}");
    work.write("other.less", ".badge {}");
    let source = "<main class='badge'></main>";
    let html = work.write("index.html", source);
    work.open(&sheet);
    work.update(|view, _, cx| {
        view.select_at(0, false, false, cx);
        view.edit(EditCommand::Insert(".badge {}\n"), EditKind::Isolated, cx);
    });
    work.open(&html);
    assert!(work.read(|view, _| view.stylesheet_index().is_none()));
    place(&mut work, source, "badge");
    work.keys("f12");
    work.until("two CSS targets", |work| {
        work.read(|view, _| {
            view.popup
                .as_ref()
                .and_then(|popup| popup.symbols.as_ref())
                .is_some_and(|symbols| {
                    assert_eq!(
                        symbols
                            .rows
                            .iter()
                            .map(|row| row.name.as_str())
                            .collect::<Vec<_>>(),
                        ["dirty.scss:1", "other.less:1"]
                    );
                    true
                })
        })
    });
    work.keys("enter");
    work.until("chooser opens the dirty buffer", |work| {
        work.read(|view, _| {
            view.documents.active().is_some_and(|doc| {
                doc.path.ends_with("dirty.scss")
                    && doc.dirty
                    && doc.selections.selections[0].head == 1
            })
        })
    });
}

#[gpui::test]
fn unknown_static_jsx_class_falls_through_to_the_typescript_server(cx: &mut TestAppContext) {
    with_server(
        cx,
        r#"    if method == 'textDocument/definition':
        send(dict(id=message['id'], result=None))"#,
        |work, fixture| {
            let source = "const view = <main className='unknown' />;";
            let path = work.write("origin.tsx", source);
            work.open(&path);
            work.until("TypeScript connection", |work| {
                work.read(|view, _| view.language_server_ready())
            });
            place(work, source, "unknown");
            work.keys("f12");
            work.until("TypeScript fallback", |_| {
                fixture
                    .messages()
                    .iter()
                    .any(|m| m["method"] == "textDocument/definition")
            });
        },
    );
}

#[test]
fn project_tiers_reuse_disk_parses_and_honor_ignores_and_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let source = "@use \"imports\"; .x { color: $brand; }";
    for (file, contents) in [
        (".gitignore", "ignored/\n"),
        ("main.scss", source),
        ("imports/_index.scss", "@forward \"tokens\";"),
        ("imports/_tokens.scss", "$brand: red; .known {}"),
        ("unrelated.scss", "$brand: blue;"),
        ("ignored/file.css", ".ignored {}"),
        ("node_modules/pkg/file.css", ".package {}"),
        ("dist/bundle.css", ".generated {}"),
    ] {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    let index = Index::build(&root, Default::default(), None, || false)
        .unwrap()
        .unwrap();
    assert_eq!(index.file_count(), 4);
    assert!(index.contains_class("known"));
    for name in ["ignored", "package", "generated"] {
        assert!(!index.contains_class(name));
    }
    let main = Path::new("main.scss");
    let reference = reference_at(main, source, source.find("$brand").unwrap() + 1).unwrap();
    let targets = index.targets(&root.join(main), &reference);
    assert_eq!(targets.len(), 1);
    assert!(targets[0].key.path().ends_with("imports/_tokens.scss"));

    let local = format!("$brand: green;\n{source}");
    let overlay = [(main.to_owned(), Buffer::new(&local))].into();
    let local_index = Index::build(&root, overlay, Some(&index), || false)
        .unwrap()
        .unwrap();
    let local_reference = reference_at(main, &local, local.rfind("$brand").unwrap() + 1).unwrap();
    let targets = local_index.targets(&root.join(main), &local_reference);
    assert_eq!(targets.len(), 1);
    assert!(targets[0].key.path().ends_with(main));

    let dirty = [(
        Path::new("imports/_tokens.scss").to_owned(),
        Buffer::new(".dirty {}"),
    )]
    .into();
    let updated = Index::build(&root, dirty, Some(&index), || false)
        .unwrap()
        .unwrap();
    assert!(!updated.contains_class("known"));
    assert!(updated.contains_class("dirty"));
    let targets = updated.targets(&root.join(main), &reference);
    assert_eq!(targets.len(), 1);
    assert!(targets[0].key.path().ends_with("unrelated.scss"));
    let checks = AtomicUsize::new(0);
    let cancelled = Index::build(&root, Default::default(), None, || {
        checks.fetch_add(1, Ordering::Relaxed) >= 2
    })
    .unwrap();
    assert!(cancelled.is_none());
}

#[test]
fn indexing_runs_on_a_dedicated_utility_thread() {
    let caller = std::thread::current().id();
    let worker = crate::web_definition::stylesheet_worker(move |_| {
        assert_ne!(std::thread::current().id(), caller);
        #[cfg(target_os = "macos")]
        {
            let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
            let mut relative = 0;
            // SAFETY: the out-pointers are valid for a query of the calling thread.
            let result = unsafe {
                libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative)
            };
            assert_eq!(result, 0);
            assert_eq!(class as u32, libc::qos_class_t::QOS_CLASS_UTILITY as u32);
        }
    })
    .unwrap();
    worker.blocking_recv().unwrap();
}

#[test]
fn fix_b1_scss_namespaces_take_precedence_over_same_file_and_project_names() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let declarations = "$accent: red; @mixin ring { color: red; }";
    let source = format!(
        "@use 'palette' as p; @use 'defaults'; {declarations} \
         .card {{ color: p.$accent; @include defaults.ring(); color: missing.$accent; }}"
    );
    for (file, text) in [
        ("main.scss", source.as_str()),
        ("_palette.scss", declarations),
        ("_defaults.scss", declarations),
        ("unrelated.scss", declarations),
    ] {
        fs::write(root.join(file), text).unwrap();
    }
    let index = Index::build(&root, Default::default(), None, || false)
        .unwrap()
        .unwrap();
    let main = Path::new("main.scss");
    for (usage, expected) in [
        ("p.$accent", Some("_palette.scss")),
        ("defaults.ring", Some("_defaults.scss")),
        ("missing.$accent", None),
    ] {
        let start = source.find(usage).unwrap();
        for byte in [start, start + usage.len() - 1] {
            let reference = reference_at(main, &source, byte).expect(usage);
            let targets = index.targets(&root.join(main), &reference);
            let paths: Vec<_> = targets
                .iter()
                .map(|target| {
                    target
                        .key
                        .path()
                        .strip_prefix(&root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                })
                .collect();
            assert_eq!(
                paths,
                expected.into_iter().collect::<Vec<_>>(),
                "{usage} at {byte}"
            );
        }
    }
}

#[gpui::test]
fn fix_b1_unresolved_stylesheet_reference_falls_back_to_css_server(cx: &mut TestAppContext) {
    crate::web_completion_tests::with_web_servers(
        cx,
        |_| {},
        |work, _| {
            work.write(
                "server-target.css",
                "/* definition known only to the server */",
            );
            let source = ".card { color: var(--external); }";
            crate::web_completion_tests::open(work, "origin.css", source);
            place(work, source, "--external");
            work.keys("f12");
            crate::web_completion_tests::until_frame(
                work,
                "CSS server definition target",
                |work| {
                    work.read(|view, _| {
                        view.documents.active().is_some_and(|doc| {
                            doc.path.ends_with("server-target.css")
                                && doc.selections.selections[0].head == 3
                        })
                    })
                },
            );
        },
    );
}
