use super::*;
use tempest_lsp::lifecycle::ServerId;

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
    }
}

fn inputs<'a>(documents: &'a [DocumentInput<'a>]) -> Inputs<'a> {
    Inputs {
        canonical_root: Some(Path::new("/project")),
        active: Some(1),
        documents,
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
