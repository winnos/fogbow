use super::*;
use std::sync::Arc;
use tempest_lsp::lifecycle::ServerId;
use tempest_scopes::Matcher;

fn diagnostic(byte: usize, severity: Severity) -> Diagnostic {
    Diagnostic {
        server: ServerId(1),
        range: byte..byte + 1,
        severity,
        unnecessary: false,
        deprecated: false,
        source: Some("typescript".into()),
        code: Some(byte.to_string()),
        message: format!("problem at {byte}"),
    }
}

fn document<'a>(id: DocumentId, path: &'a str, entries: &'a [Diagnostic]) -> DocumentInput<'a> {
    DocumentInput {
        id,
        canonical_path: Some(Path::new(path)),
        path: Path::new(path),
        version: 0,
        revision: 0,
        entries,
        buffer: None,
        typescript_published: false,
    }
}

static EMPTY_PROJECT: std::sync::OnceLock<ProjectProblems> = std::sync::OnceLock::new();

fn inputs<'a>(documents: &'a [DocumentInput<'a>]) -> Inputs<'a> {
    Inputs {
        canonical_root: Some(Path::new("/project")),
        scratches_root: None,
        active: Some(1),
        documents,
        project: EMPTY_PROJECT.get_or_init(ProjectProblems::default),
        scope: None,
    }
}

fn positions(model: &Model) -> Vec<(DocumentId, usize)> {
    model
        .tree()
        .rows()
        .iter()
        .filter_map(|row| match model.tree().get(&row.key).unwrap() {
            ProblemNode::Problem(problem) => {
                Some((problem.document, problem.diagnostic.range.start))
            }
            _ => None,
        })
        .collect()
}

fn labels(model: &Model) -> Vec<&str> {
    model
        .tree()
        .rows()
        .iter()
        .filter_map(|row| match model.tree().get(&row.key).unwrap() {
            ProblemNode::File { label, .. } => Some(label.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn file_tab_lists_the_active_document_sorted_by_position() {
    let active = [
        diagnostic(9, Severity::Error),
        diagnostic(2, Severity::Warning),
    ];
    let other = [diagnostic(4, Severity::Error)];
    let documents = [
        document(1, "/project/z.ts", &active),
        document(2, "/project/a.ts", &other),
    ];
    let mut model = Model::default();
    model.rebuild(&inputs(&documents));
    assert_eq!(positions(&model), [(1, 2), (1, 9)]);
    let mut input = inputs(&documents);
    input.active = Some(2);
    model.rebuild(&input);
    assert_eq!(positions(&model), [(2, 4)]);
}

#[test]
fn project_tab_groups_by_file_worst_severity_first_then_path() {
    let errors = [diagnostic(1, Severity::Error)];
    let warning = [diagnostic(1, Severity::Warning)];
    let documents = [
        document(1, "/project/a.ts", &warning),
        document(2, "/project/z.ts", &errors),
        document(3, "/project/b.ts", &errors),
    ];
    let mut model = Model {
        tab: Tab::Project,
        ..Model::default()
    };
    model.rebuild(&inputs(&documents));
    assert_eq!(labels(&model), ["b.ts", "z.ts", "a.ts"]);
    assert_eq!(positions(&model), [(3, 1), (2, 1), (1, 1)]);
}

#[test]
fn labels_are_project_relative_through_a_symlinked_root() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("work").join("src");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("index.ts"), "const a = 0;").unwrap();
    let alias = temp.path().join("alias");
    std::os::unix::fs::symlink(real.parent().unwrap(), &alias).unwrap();
    let root = alias.canonicalize().unwrap();
    let opened = alias.join("src/index.ts");
    let path = opened.canonicalize().unwrap();
    let entries = [diagnostic(0, Severity::Error)];
    let documents = [DocumentInput {
        id: 1,
        canonical_path: Some(&path),
        path: &opened,
        version: 0,
        revision: 0,
        entries: &entries,
        buffer: None,
        typescript_published: false,
    }];
    let mut model = Model {
        tab: Tab::Project,
        ..Model::default()
    };
    model.rebuild(&Inputs {
        canonical_root: Some(&root),
        ..inputs(&documents)
    });
    assert_eq!(labels(&model), ["src/index.ts"]);
}

#[test]
fn severity_toggles_hide_rows_and_keep_unfiltered_counts() {
    let entries = [
        diagnostic(1, Severity::Warning),
        diagnostic(2, Severity::Error),
    ];
    let documents = [document(1, "/project/a.ts", &entries)];
    let mut model = Model {
        tab: Tab::Project,
        ..Model::default()
    };
    model.rebuild(&inputs(&documents));
    model.filters.toggle(Filter::Warnings);
    assert!(model.rebuild(&inputs(&documents)));
    assert_eq!(positions(&model), [(1, 2)]);
    assert_eq!(model.counts.get(Filter::Warnings), 1);
    let group = &model.tree().rows()[0];
    let Some(ProblemNode::File { counts, .. }) = model.tree().get(&group.key) else {
        panic!("file group")
    };
    assert_eq!(counts.get(Filter::Warnings), 1);
}

#[test]
fn hints_share_the_info_toggle() {
    let entries = [diagnostic(1, Severity::Info), diagnostic(2, Severity::Hint)];
    let documents = [document(1, "/project/a.ts", &entries)];
    let mut model = Model::default();
    model.rebuild(&inputs(&documents));
    assert_eq!(model.counts.get(Filter::Info), 2);
    model.filters.toggle(Filter::Info);
    model.rebuild(&inputs(&documents));
    assert!(model.tree().is_empty());
    assert_eq!(model.counts.get(Filter::Info), 2);
}

#[test]
fn expansion_and_selection_survive_a_rebuild() {
    let entries = [diagnostic(0, Severity::Warning)];
    let mut documents = [
        document(1, "/project/a.ts", &entries),
        document(2, "/project/b.ts", &entries),
    ];
    let mut model = Model {
        tab: Tab::Project,
        ..Model::default()
    };
    model.rebuild(&inputs(&documents));
    let first_group = model.tree().rows()[0].key.clone();
    let second_child = model.tree().rows()[3].key.clone();
    model.tree_mut().toggle(&first_group);
    model.tree_mut().select(Some(second_child.clone()));

    let mut moved = entries.clone();
    moved[0].range = 3..4;
    documents[1].entries = &moved;
    documents[1].revision += 1;
    assert!(model.rebuild(&inputs(&documents)));
    assert!(!model.tree().expanded().contains(&first_group));
    assert_eq!(model.tree().selected(), Some(&second_child));
    assert_eq!(positions(&model), [(2, 3)]);
}

#[test]
fn a_file_group_disappears_when_its_last_problem_clears() {
    let entries = [diagnostic(1, Severity::Error)];
    let mut documents = [document(1, "/project/a.ts", &entries)];
    let mut model = Model {
        tab: Tab::Project,
        ..Model::default()
    };
    model.rebuild(&inputs(&documents));
    assert_eq!(labels(&model), ["a.ts"]);
    documents[0].entries = &[];
    documents[0].revision += 1;
    model.rebuild(&inputs(&documents));
    assert!(model.tree().is_empty());
}

#[test]
fn rebuild_is_skipped_when_no_revision_changed() {
    let entries = [diagnostic(1, Severity::Error)];
    let mut documents = [document(1, "/project/a.ts", &entries)];
    let mut model = Model::default();
    assert!(model.rebuild(&inputs(&documents)));
    assert_eq!(model.tree().len(), 1);
    let rebuilds = model.tree().rebuilds();
    documents[0].version += 1;
    assert!(!model.rebuild(&inputs(&documents)));
    assert_eq!(model.tree().len(), 1);
    assert_eq!(model.tree().rebuilds(), rebuilds);
}

fn compiler_row(path: Option<&Path>) -> TscDiagnostic {
    TscDiagnostic {
        location: path.map(|path| tempest_format::TscLocation {
            path: path.to_owned(),
            line: 1,
            column: 1,
        }),
        code: "TS2322".into(),
        message: "Incompatible type".into(),
    }
}

fn project_model() -> Model {
    Model {
        tab: Tab::Project,
        ..Model::default()
    }
}

fn compiler_count(model: &Model) -> usize {
    model
        .tree()
        .rows()
        .iter()
        .filter(|row| matches!(model.tree().get(&row.key), Some(ProblemNode::Compiler(_))))
        .count()
}

fn pattern(pattern: &str) -> Membership {
    Membership::Pattern(Arc::new(Matcher::new(pattern).unwrap()))
}

fn scoped<'a>(selection: &'a ScopeRef, membership: &'a Membership) -> ProjectScope<'a> {
    ProjectScope {
        selection,
        membership,
        registry_generation: 0,
        git_status_generation: None,
    }
}

#[test]
fn the_project_tab_drops_groups_outside_the_scope() {
    let entries = [diagnostic(1, Severity::Warning)];
    let documents = [
        document(1, "/project/src/open.ts", &entries),
        document(2, "/project/lib/open.ts", &entries),
    ];
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_row(Some(Path::new("/project/src/closed.ts"))),
        compiler_row(Some(Path::new("/project/lib/closed.ts"))),
    ]);
    let mut model = project_model();
    let selection = ScopeRef::User("Source".into());
    model.rebuild(&Inputs {
        project: &project,
        scope: Some(scoped(&selection, &pattern("src/**"))),
        ..inputs(&documents)
    });
    assert_eq!(labels(&model), ["src/closed.ts", "src/open.ts"]);
    assert_eq!(positions(&model), [(1, 1)]);
    assert_eq!(compiler_count(&model), 1);
}

#[test]
fn diagnostics_without_a_file_are_always_kept() {
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_row(None),
        compiler_row(Some(Path::new("/project/lib/closed.ts"))),
    ]);
    let mut model = project_model();
    let selection = ScopeRef::User("Source".into());
    model.rebuild(&Inputs {
        project: &project,
        scope: Some(scoped(&selection, &pattern("src/**"))),
        ..inputs(&[])
    });
    assert_eq!(labels(&model), ["Project"]);
    assert_eq!(compiler_count(&model), 1);
    assert_eq!(model.counts.get(Filter::Errors), 1);
}

#[test]
fn the_file_tab_ignores_the_scope() {
    let entries = [diagnostic(1, Severity::Warning)];
    let documents = [document(1, "/project/lib/open.ts", &entries)];
    let mut project = ProjectProblems::default();
    project.replace(vec![compiler_row(Some(Path::new("/project/lib/open.ts")))]);
    let mut model = Model::default();
    let selection = ScopeRef::User("Source".into());
    model.rebuild(&Inputs {
        project: &project,
        scope: Some(scoped(&selection, &pattern("src/**"))),
        ..inputs(&documents)
    });
    assert_eq!(positions(&model), [(1, 1)]);
    assert_eq!(compiler_count(&model), 1);
}

#[test]
fn counts_follow_the_scope() {
    let warnings = [diagnostic(1, Severity::Warning)];
    let errors = [
        diagnostic(1, Severity::Error),
        diagnostic(2, Severity::Info),
    ];
    let documents = [
        document(1, "/project/src/open.ts", &warnings),
        document(2, "/project/lib/open.ts", &errors),
    ];
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_row(Some(Path::new("/project/src/closed.ts"))),
        compiler_row(Some(Path::new("/project/lib/closed.ts"))),
    ]);
    let mut model = project_model();
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&documents)
    });
    assert_eq!(model.counts, Counts([3, 1, 1]));
    let selection = ScopeRef::User("Source".into());
    model.rebuild(&Inputs {
        project: &project,
        scope: Some(scoped(&selection, &pattern("src/**"))),
        ..inputs(&documents)
    });
    assert_eq!(model.counts, Counts([1, 1, 0]));
}

#[test]
fn changing_the_scope_rebuilds_although_the_documents_did_not_change() {
    let entries = [diagnostic(1, Severity::Warning)];
    let documents = [
        document(1, "/project/src/open.ts", &entries),
        document(2, "/project/lib/open.ts", &entries),
    ];
    let selection = ScopeRef::User("Source".into());
    let other = ScopeRef::User("Library".into());
    let source = pattern("src/**");
    let library = pattern("lib/**");
    let mut input = inputs(&documents);
    let mut model = project_model();
    input.scope = Some(scoped(&selection, &source));
    assert!(model.rebuild(&input));
    assert_eq!(labels(&model), ["src/open.ts"]);
    assert!(!model.rebuild(&input));
    input.scope = Some(scoped(&other, &library));
    assert!(model.rebuild(&input));
    assert_eq!(labels(&model), ["lib/open.ts"]);
    input.scope = Some(ProjectScope {
        registry_generation: 1,
        ..scoped(&other, &source)
    });
    assert!(model.rebuild(&input));
    assert_eq!(labels(&model), ["src/open.ts"]);
}

#[cfg(unix)]
#[test]
fn the_project_tab_scope_matches_under_a_tmp_symlink_root() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path().join("real");
    let alias = temp.path().join("alias");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::create_dir_all(root.join("lib")).unwrap();
    for path in ["src/open.ts", "src/closed.ts", "lib/other.ts"] {
        std::fs::write(root.join(path), "").unwrap();
    }
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let canonical = alias.canonicalize().unwrap();
    let opened = alias.join("src/open.ts");
    let key = opened.canonicalize().unwrap();
    let entries = [diagnostic(1, Severity::Warning)];
    let documents = [DocumentInput {
        canonical_path: Some(&key),
        path: &opened,
        ..document(1, "", &entries)
    }];
    let output = format!(
        "{}(1,1): error TS2322: Incompatible type\n{}(1,1): error TS2322: Incompatible type",
        alias.join("src/closed.ts").display(),
        alias.join("lib/other.ts").display(),
    );
    let mut project = ProjectProblems::default();
    project.replace(tempest_format::parse_tsc_output(&canonical, &output));
    let selection = ScopeRef::User("Source".into());
    let mut model = project_model();
    model.rebuild(&Inputs {
        canonical_root: Some(&canonical),
        project: &project,
        scope: Some(scoped(&selection, &pattern("src/**"))),
        ..inputs(&documents)
    });
    assert_eq!(labels(&model), ["src/closed.ts", "src/open.ts"]);
    assert_eq!(positions(&model), [(1, 1)]);
    assert_eq!(compiler_count(&model), 1);
}

#[test]
fn live_diagnostics_hide_tsc_rows_for_an_open_file() {
    let mut project = ProjectProblems::default();
    project.replace(vec![compiler_row(Some(Path::new("/project/a.ts")))]);
    let live = [diagnostic(1, Severity::Warning)];
    let mut doc = document(1, "/project/a.ts", &live);
    doc.typescript_published = true;
    let mut model = project_model();
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&[doc])
    });
    assert_eq!(positions(&model), [(1, 1)]);
    assert_eq!(labels(&model), ["a.ts"]);
    assert_eq!(compiler_count(&model), 0);
    assert_eq!(model.counts.get(Filter::Errors), 0);
}

#[test]
fn scratch_diagnostics_use_the_scratch_label() {
    let live = [diagnostic(1, Severity::Warning)];
    let docs = [document(1, "/support/scratches/scratch.ts", &live)];
    let mut model = project_model();
    model.rebuild(&Inputs {
        scratches_root: Some(Path::new("/support/scratches")),
        ..inputs(&docs)
    });
    assert_eq!(labels(&model), ["Scratches/scratch.ts"]);
    assert_eq!(positions(&model), [(1, 1)]);
}

#[test]
fn explicit_compile_deduplicates_only_matching_codes_and_utf16_positions() {
    let path = Path::new("/project/a.ts");
    let mut project = ProjectProblems {
        source: Source::Compile("tsconfig.json".into()),
        ..ProjectProblems::default()
    };
    project.replace(
        [(3, "TS2322"), (4, "TS2322"), (3, "TS2304")]
            .into_iter()
            .map(|(column, code)| {
                let mut row = compiler_row(Some(path));
                row.location.as_mut().unwrap().column = column;
                row.code = code.into();
                row
            })
            .collect(),
    );
    let buffer = Buffer::new("😀ab");
    let live = [Diagnostic {
        code: Some("2322".into()),
        ..diagnostic("😀".len(), Severity::Error)
    }];
    let mut doc = document(1, "/project/a.ts", &live);
    doc.buffer = Some(&buffer);
    doc.typescript_published = true;
    let mut model = project_model();
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&[doc])
    });
    assert_eq!(project.rows[&Some(path.to_owned())].len(), 3);
    assert_eq!(compiler_count(&model), 2);
    assert_eq!(model.counts.get(Filter::Errors), 3);
}

#[test]
fn unopened_files_keep_their_tsc_rows() {
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_row(Some(Path::new("/project/open.ts"))),
        compiler_row(Some(Path::new("/project/unopened.ts"))),
    ]);
    let documents = [document(1, "/project/open.ts", &[])];
    let input = Inputs {
        project: &project,
        ..inputs(&documents)
    };
    let mut model = project_model();
    model.rebuild(&input);
    assert_eq!(labels(&model), ["open.ts", "unopened.ts"]);
    assert_eq!(compiler_count(&model), 2);
    model.tab = Tab::File;
    model.rebuild(&input);
    assert_eq!(compiler_count(&model), 1);
    assert_eq!(model.counts.get(Filter::Errors), 1);
}

#[test]
fn clearing_the_last_live_error_does_not_resurrect_its_tsc_row() {
    let mut project = ProjectProblems::default();
    project.replace(vec![compiler_row(Some(Path::new("/project/a.ts")))]);
    let live = [diagnostic(1, Severity::Error)];
    let mut documents = [document(1, "/project/a.ts", &live)];
    documents[0].typescript_published = true;
    let mut model = project_model();
    let rebuild = |model: &mut Model, docs: &[DocumentInput<'_>]| {
        model.rebuild(&Inputs {
            project: &project,
            ..inputs(docs)
        });
    };
    rebuild(&mut model, &documents);
    assert_eq!(positions(&model), [(1, 1)]);
    documents[0].entries = &[];
    documents[0].revision += 1;
    rebuild(&mut model, &documents);
    assert!(model.tree().is_empty());
    documents[0].typescript_published = false;
    rebuild(&mut model, &documents);
    assert_eq!(compiler_count(&model), 1, "a new server has no publish yet");
    rebuild(&mut model, &[]);
    assert_eq!(compiler_count(&model), 1, "closed files use project rows");
}

#[test]
fn fileless_errors_go_to_the_project_group() {
    let mut project = ProjectProblems::default();
    project.replace(vec![compiler_row(None)]);
    let mut model = project_model();
    let input = Inputs {
        project: &project,
        ..inputs(&[])
    };
    model.rebuild(&input);
    assert_eq!(labels(&model), ["Project"]);
    assert_eq!(compiler_count(&model), 1);
    model.filters.toggle(Filter::Errors);
    model.rebuild(&input);
    assert!(model.tree().is_empty());
    assert_eq!(model.counts.get(Filter::Errors), 1);
}

#[cfg(unix)]
#[test]
fn tsc_rows_overlay_open_files_when_the_root_was_opened_through_a_symlink() {
    let temp = tempfile::tempdir_in("/tmp").unwrap();
    let root = temp.path().join("real");
    let alias = temp.path().join("alias");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/index.ts"), "").unwrap();
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    let canonical = alias.canonicalize().unwrap();
    let opened = alias.join("src/index.ts");
    let key = opened.canonicalize().unwrap();
    let mut project = ProjectProblems::default();
    project.replace(tempest_format::parse_tsc_output(
        &canonical,
        &format!("{}(1,1): error TS2322: Incompatible type", opened.display()),
    ));
    let entries = [diagnostic(0, Severity::Warning)];
    let mut documents = [DocumentInput {
        id: 1,
        canonical_path: Some(&key),
        path: &opened,
        version: 0,
        revision: 0,
        entries: &[],
        buffer: None,
        typescript_published: false,
    }];
    let rebuild = |model: &mut Model, docs: &[DocumentInput<'_>]| {
        model.rebuild(&Inputs {
            canonical_root: Some(&canonical),
            project: &project,
            ..inputs(docs)
        });
    };
    let mut model = project_model();
    rebuild(&mut model, &documents);
    assert_eq!(labels(&model), ["src/index.ts"]);
    assert_eq!(compiler_count(&model), 1);
    documents[0].entries = &entries;
    documents[0].typescript_published = true;
    documents[0].revision += 1;
    rebuild(&mut model, &documents);
    assert_eq!(labels(&model), ["src/index.ts"]);
    assert_eq!(positions(&model), [(1, 0)]);
    assert_eq!(compiler_count(&model), 0);
}

fn compiler_at(path: &Path, line: usize) -> TscDiagnostic {
    TscDiagnostic {
        location: Some(tempest_format::TscLocation {
            path: path.to_owned(),
            line,
            column: 1,
        }),
        code: "TS2322".into(),
        message: format!("Incompatible type {line}"),
    }
}

#[test]
fn an_empty_project_has_no_rows_and_zero_counts_on_both_tabs() {
    let project = ProjectProblems::default();
    for root in [Some(Path::new("/project")), None] {
        for tab in [Tab::File, Tab::Project] {
            let mut model = Model {
                tab,
                ..Model::default()
            };
            assert!(model.rebuild(&Inputs {
                canonical_root: root,
                scratches_root: None,
                active: None,
                documents: &[],
                project: &project,
                scope: None,
            }));
            assert!(model.tree().is_empty());
            for filter in Filter::ALL {
                assert_eq!(model.counts.get(filter), 0);
            }
        }
    }
}

#[test]
fn a_group_whose_problems_clear_and_return_comes_back_expanded() {
    let entries = [diagnostic(1, Severity::Error)];
    let mut documents = [document(1, "/project/a.ts", &entries)];
    let mut model = project_model();
    model.rebuild(&inputs(&documents));
    assert_eq!(model.tree().len(), 2);
    documents[0].entries = &[];
    documents[0].revision += 1;
    model.rebuild(&inputs(&documents));
    assert!(model.tree().is_empty());
    documents[0].entries = &entries;
    documents[0].revision += 1;
    model.rebuild(&inputs(&documents));
    assert_eq!(labels(&model), ["a.ts"]);
    assert_eq!(positions(&model), [(1, 1)]);
}

#[test]
fn switching_the_project_root_forgets_groups_and_selection() {
    let mut project = ProjectProblems::default();
    project.replace(vec![compiler_row(None)]);
    let mut model = project_model();
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&[])
    });
    let group = model.tree().rows()[0].key.clone();
    model.tree_mut().select(Some(group.clone()));
    model.tree_mut().toggle(&group);
    assert_eq!(compiler_count(&model), 0);
    model.rebuild(&Inputs {
        canonical_root: Some(Path::new("/other")),
        project: &project,
        ..inputs(&[])
    });
    assert_eq!(model.tree().selected(), None);
    assert_eq!(labels(&model), ["Project"]);
    assert_eq!(compiler_count(&model), 1);
}

#[test]
fn the_errors_toggle_hides_compiler_rows_but_keeps_their_count() {
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_at(Path::new("/project/b.ts"), 1),
        compiler_at(Path::new("/project/b.ts"), 2),
        compiler_row(None),
    ]);
    let mut model = project_model();
    let rebuild = |model: &mut Model| {
        model.rebuild(&Inputs {
            project: &project,
            ..inputs(&[])
        });
    };
    rebuild(&mut model);
    assert_eq!(compiler_count(&model), 3);
    model.filters.toggle(Filter::Errors);
    rebuild(&mut model);
    assert!(model.tree().is_empty());
    assert_eq!(model.counts.get(Filter::Errors), 3);
}

#[test]
fn eslint_rows_stay_when_typescript_publishes_over_compiler_rows() {
    let mut project = ProjectProblems::default();
    project.replace(vec![compiler_at(Path::new("/project/a.ts"), 1)]);
    let eslint = [Diagnostic {
        server: ServerId(u64::MAX),
        source: Some("eslint".into()),
        code: Some("no-unused-vars".into()),
        ..diagnostic(4, Severity::Warning)
    }];
    let mut documents = [document(1, "/project/a.ts", &eslint)];
    let mut model = project_model();
    let rebuild = |model: &mut Model, docs: &[DocumentInput<'_>]| {
        model.rebuild(&Inputs {
            project: &project,
            ..inputs(docs)
        });
    };
    rebuild(&mut model, &documents);
    assert_eq!(labels(&model), ["a.ts"]);
    assert_eq!(
        (compiler_count(&model), positions(&model)),
        (1, vec![(1, 4)])
    );
    documents[0].typescript_published = true;
    rebuild(&mut model, &documents);
    assert_eq!(
        (compiler_count(&model), positions(&model)),
        (0, vec![(1, 4)])
    );
    assert_eq!(model.counts.get(Filter::Warnings), 1);
    assert_eq!(model.counts.get(Filter::Errors), 0);
}

#[test]
fn files_outside_the_root_or_without_a_root_show_their_name() {
    let entries = [diagnostic(1, Severity::Error)];
    let documents = [document(1, "/elsewhere/lib/x.ts", &entries)];
    for root in [Some(Path::new("/project")), None] {
        let mut model = project_model();
        model.rebuild(&Inputs {
            canonical_root: root,
            ..inputs(&documents)
        });
        assert_eq!(labels(&model), ["x.ts"]);
    }
}

#[test]
fn thousands_of_live_and_compiler_problems_group_and_count_exactly() {
    let paths = (0..2_000)
        .map(|index| PathBuf::from(format!("/project/disk/{index:04}.ts")))
        .collect::<Vec<_>>();
    let mut project = ProjectProblems::default();
    project.replace(
        paths
            .iter()
            .flat_map(|path| (1..=3).map(|line| compiler_at(path, line)))
            .collect(),
    );
    let open = (0..500)
        .map(|index| format!("/project/open/{index:03}.ts"))
        .collect::<Vec<_>>();
    let entries = [
        diagnostic(1, Severity::Warning),
        diagnostic(2, Severity::Warning),
        diagnostic(3, Severity::Info),
        diagnostic(4, Severity::Hint),
    ];
    let documents = open
        .iter()
        .enumerate()
        .map(|(index, path)| document(index as DocumentId + 1, path, &entries))
        .collect::<Vec<_>>();
    let mut model = project_model();
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&documents)
    });
    assert_eq!(model.counts.get(Filter::Errors), 6_000);
    assert_eq!(model.counts.get(Filter::Warnings), 1_000);
    assert_eq!(model.counts.get(Filter::Info), 1_000);
    assert_eq!(model.tree().len(), 2_500 + 6_000 + 2_000);
    let labels = labels(&model);
    assert_eq!(labels.len(), 2_500);
    assert_eq!(labels[0], "disk/0000.ts");
    assert_eq!(labels[1_999], "disk/1999.ts");
    assert_eq!(labels[2_000], "open/000.ts");
    assert_eq!(labels[2_499], "open/499.ts");
}

#[test]
fn a_compiler_refresh_keeps_the_selected_diagnostic() {
    let path = Path::new("/project/a.ts");
    let selected = compiler_at(path, 2);
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_at(path, 1),
        selected.clone(),
        compiler_at(path, 3),
    ]);
    let mut model = project_model();
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&[])
    });
    let key = model.tree().rows()[2].key.clone();
    model.tree_mut().select(Some(key));

    project.replace(vec![selected.clone(), compiler_at(path, 3)]);
    model.rebuild(&Inputs {
        project: &project,
        ..inputs(&[])
    });
    let key = model
        .tree()
        .selected()
        .expect("the diagnostic still exists");
    let Some(ProblemNode::Compiler(actual)) = model.tree().get(key) else {
        panic!("expected a compiler diagnostic");
    };
    assert_eq!(actual, &selected);
}

#[test]
fn switching_editor_tabs_does_not_rebuild_project_errors() {
    let entries = [diagnostic(1, Severity::Error)];
    let documents = [
        document(1, "/project/a.ts", &entries),
        document(2, "/project/b.ts", &entries),
    ];
    let mut model = project_model();
    let mut input = inputs(&documents);
    model.rebuild(&input);
    assert_eq!(model.tree().len(), 4);
    let rebuilds = model.tree().rebuilds();

    input.active = Some(2);
    let rebuilt = model.rebuild(&input);
    assert_eq!(model.tree().len(), 4);
    assert_eq!(model.tree().rebuilds(), rebuilds);
    assert!(!rebuilt);
}

#[test]
fn file_tab_merges_compiler_rows_until_typescript_publishes() {
    let mut project = ProjectProblems::default();
    project.replace(vec![
        compiler_at(Path::new("/project/a.ts"), 1),
        compiler_at(Path::new("/project/b.ts"), 1),
        compiler_row(None),
    ]);
    let live = [diagnostic(4, Severity::Warning)];
    let mut documents = [
        document(1, "/project/a.ts", &live),
        document(2, "/project/b.ts", &[]),
    ];
    let mut model = Model::default();
    let rebuild = |model: &mut Model, documents| {
        model.rebuild(&Inputs {
            project: &project,
            ..inputs(documents)
        })
    };
    rebuild(&mut model, &documents);
    assert_eq!(
        (compiler_count(&model), positions(&model)),
        (1, vec![(1, 4)])
    );
    assert_eq!(model.counts.get(Filter::Errors), 1);

    project.replace(vec![compiler_at(Path::new("/project/a.ts"), 2)]);
    assert!(model.rebuild(&Inputs {
        project: &project,
        ..inputs(&documents)
    }));
    let row = &model.tree().rows()[1];
    let Some(ProblemNode::Compiler(compiler)) = model.tree().get(&row.key) else {
        panic!("expected the refreshed compiler row");
    };
    assert_eq!(compiler.location.as_ref().unwrap().line, 2);

    documents[0].typescript_published = true;
    assert!(model.rebuild(&Inputs {
        project: &project,
        ..inputs(&documents)
    }));
    assert_eq!(
        (compiler_count(&model), positions(&model)),
        (0, vec![(1, 4)])
    );
    assert_eq!(model.counts.get(Filter::Errors), 0);
}

#[test]
fn a_multi_line_message_shows_its_first_line_in_the_row() {
    let message = "Type 'number | \"3\"' is not assignable to type 'number'.\n  Type 'string' is not assignable to type 'number'.";
    assert_eq!(
        row_message(message),
        "Type 'number | \"3\"' is not assignable to type 'number'."
    );
    assert_eq!(row_message("first\r\nsecond"), "first");
    assert_eq!(row_message("one line"), "one line");
    assert_eq!(row_message(""), "");
}
