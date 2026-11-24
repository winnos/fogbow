use super::{Project, file};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tempest_bookmarks::{AnchorState, Mnemonic, Target};

fn install_v1(project: &Project) -> PathBuf {
    let root = project.root.canonicalize().unwrap();
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let directory = project.support.join("bookmarks/v1");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{hash:x}.json"));
    let encoded_root = serde_json::to_string(&root).unwrap();
    let fixture = include_str!("../../../../fixtures/bookmarks/v1.json");
    fs::write(&path, fixture.replace("\"__ROOT__\"", &encoded_root)).unwrap();
    path
}

#[test]
fn v1_snapshot_loads_with_its_meaning() {
    let project = Project::new();
    install_v1(&project);
    let mut store = project.open();
    let bookmarks = store.bookmarks();
    let expected = [
        (
            1,
            "app.ts",
            Target::File,
            Mnemonic::new('F'),
            "project entry",
            AnchorState::Exact,
        ),
        (3, "exact.ts", Target::Line(1), None, "", AnchorState::Exact),
        (
            4,
            "approx.ts",
            Target::Line(1),
            None,
            "",
            AnchorState::Approximate,
        ),
    ];
    assert_eq!(bookmarks.len(), expected.len());
    for (bookmark, (id, path, target, mnemonic, description, state)) in
        bookmarks.iter().zip(expected)
    {
        assert_eq!(serde_json::to_value(bookmark.id).unwrap(), id);
        assert_eq!(bookmark.path, Path::new(path));
        assert_eq!(bookmark.target, target);
        assert_eq!(bookmark.mnemonic, mnemonic);
        assert_eq!(bookmark.description, description);
        assert_eq!(bookmark.state, state);
    }

    for (path, text) in [
        ("exact.ts", "inserted\nabove\nexact target\nbelow"),
        ("approx.ts", "inserted\ntop\napproximate target\nbottom"),
    ] {
        let path = Path::new(path);
        store.reconcile(path, text).unwrap();
        let reconciled = store.in_file(path);
        assert_eq!(reconciled[0].target, Target::Line(2));
        assert_eq!(reconciled[0].state, AnchorState::Exact);
    }
    assert_eq!(
        serde_json::to_value(store.add(file("new.ts")).unwrap()).unwrap(),
        6
    );
}
