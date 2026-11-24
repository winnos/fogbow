use super::{Project, file, line};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempest_bookmarks::{BookmarkStore, Breakpoint, ListView};

fn breakpoint(path: impl Into<PathBuf>, line: usize) -> Breakpoint {
    Breakpoint {
        path: path.into(),
        line,
    }
}

fn breakpoint_groups(
    store: &BookmarkStore,
    source: &[Breakpoint],
) -> Vec<(PathBuf, Vec<Breakpoint>)> {
    let ListView::Breakpoints { groups } = store.views(source).pop().unwrap() else {
        panic!("expected a final breakpoints view");
    };
    groups
}

#[test]
fn grouping_follows_first_file_appearance_and_preserves_each_files_order() {
    let project = Project::new();
    let mut store = project.open();
    let default = store.default_list();
    let a_file = store.add(file("a.ts")).unwrap();
    let b_file = store.add(file("b.ts")).unwrap();
    let a_line = store.add(line("a.ts", 0, "target")).unwrap();
    let other = store.create_list("Other").unwrap();
    store.set_default_list(other).unwrap();
    store.add(file("excluded.ts")).unwrap();
    let groups = store.grouped(default);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].0, Path::new("a.ts"));
    assert_eq!(
        groups[0]
            .1
            .iter()
            .map(|bookmark| bookmark.id)
            .collect::<Vec<_>>(),
        [a_file, a_line]
    );
    assert_eq!(groups[1].0, Path::new("b.ts"));
    assert_eq!(groups[1].1[0].id, b_file);
    store.delete_list(default).unwrap();
    assert!(store.grouped(default).is_empty());
}

#[test]
fn views_include_all_lists_in_order_and_one_last_breakpoints_view() {
    let project = Project::new();
    let mut store = project.open();
    let first = store.default_list();
    let id = store.add(file("main.ts")).unwrap();
    let second = store.create_list("Notes").unwrap();

    let views = store.views(&[]);
    let [
        ListView::Bookmarks {
            list: a,
            bookmarks: a_items,
        },
        ListView::Bookmarks {
            list: b,
            bookmarks: b_items,
        },
        ListView::Breakpoints { groups },
    ] = views.as_slice()
    else {
        panic!("expected two bookmark lists and a breakpoints view");
    };
    assert_eq!((a.id, a.name.as_str()), (first, "Bookmarks"));
    assert_eq!(a_items.len(), 1);
    assert_eq!(a_items[0].id, id);
    assert_eq!((b.id, b.name.as_str()), (second, "Notes"));
    assert!(b_items.is_empty());
    assert!(groups.is_empty());
}

#[test]
fn breakpoint_paths_are_normalized_and_outside_paths_are_skipped() {
    let project = Project::new();
    let store = project.open();
    let outside = project.root.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    let groups = breakpoint_groups(
        &store,
        &[
            breakpoint(project.root.join("src/main.ts"), 3),
            breakpoint("src/./main.ts", 2),
            breakpoint(outside.join("main.ts"), 1),
            breakpoint("../outside/main.ts", 0),
        ],
    );
    assert_eq!(
        groups,
        [(
            PathBuf::from("src/main.ts"),
            vec![breakpoint("src/main.ts", 3), breakpoint("src/main.ts", 2)],
        )]
    );
}

#[test]
fn breakpoints_group_files_in_first_appearance_order() {
    let project = Project::new();
    let store = project.open();
    let z_first = breakpoint("z.ts", 7);
    let a = breakpoint("a.ts", 2);
    let z_second = breakpoint("z.ts", 1);
    assert_eq!(
        breakpoint_groups(&store, &[z_first.clone(), a.clone(), z_second.clone()]),
        [
            (PathBuf::from("z.ts"), vec![z_first, z_second]),
            (PathBuf::from("a.ts"), vec![a])
        ],
    );
}

#[test]
fn views_do_not_write_or_persist_the_caller_breakpoints() {
    let project = Project::new();
    let mut store = project.open();
    let bookmark = store.add(file("main.ts")).unwrap();
    let path = project.store_file();
    let mut bytes = fs::read(&path).unwrap();
    bytes.push(b'\n');
    fs::write(&path, &bytes).unwrap();
    let point = breakpoint("breakpoint.ts", 1);
    let groups = breakpoint_groups(&store, std::slice::from_ref(&point));
    assert_eq!(groups, [(PathBuf::from("breakpoint.ts"), vec![point])]);
    assert_eq!(fs::read(path).unwrap(), bytes);
    let reopened = project.open();
    assert_eq!(reopened.bookmarks()[0].id, bookmark);
    assert!(reopened.in_file(Path::new("breakpoint.ts")).is_empty());
    assert!(breakpoint_groups(&reopened, &[]).is_empty());
}
