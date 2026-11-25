use std::path::Path;

use tempest_interpreter::{PathError, PathMap};

fn map() -> PathMap {
    PathMap::new(Path::new("/work/project"), Path::new("/app")).unwrap()
}

#[test]
fn maps_a_local_path_to_the_remote_root_and_back() {
    let map = map();
    for suffix in ["src/main.js", "src/lib", ""] {
        let local = map.local_root().join(suffix);
        let remote = map.remote_root().join(suffix);
        assert_eq!(map.to_remote(&local).unwrap(), remote);
        assert_eq!(map.to_local(&remote).unwrap(), local);
    }
}

#[test]
fn matches_roots_by_component_not_by_string_prefix() {
    let map = map();
    assert_eq!(map.to_local(Path::new("/app2/x")), None);
    let outside = Path::new("/work/project-old/x");
    assert_eq!(
        map.to_remote(outside),
        Err(PathError::Outside(outside.into()))
    );
}

#[test]
fn resolves_dot_and_dot_dot_before_matching() {
    let map = map();
    assert_eq!(
        map.to_remote(Path::new("/work/project/a/../b/./c"))
            .unwrap(),
        Path::new("/app/b/c")
    );
    assert_eq!(
        map.to_local(Path::new("/app/a/../b/./c")).unwrap(),
        Path::new("/work/project/b/c")
    );
    let outside = Path::new("/work/project/../escape");
    assert_eq!(
        map.to_remote(outside),
        Err(PathError::Outside(outside.into()))
    );
    assert_eq!(map.to_local(Path::new("/app/../etc/passwd")), None);
}

#[test]
fn refuses_relative_empty_and_nul_paths() {
    let map = map();
    for value in ["relative", "", "/bad\0path"] {
        let invalid = Path::new(value);
        assert_eq!(
            PathMap::new(invalid, map.remote_root()),
            Err(PathError::Invalid(invalid.into()))
        );
        assert_eq!(
            PathMap::new(map.local_root(), invalid),
            Err(PathError::Invalid(invalid.into()))
        );
        assert_eq!(
            map.to_remote(invalid),
            Err(PathError::Invalid(invalid.into()))
        );
        assert_eq!(map.to_local(invalid), None);
    }
}

#[test]
fn drops_a_remote_path_outside_the_root() {
    assert_eq!(
        map().to_local(Path::new("/usr/lib/node_modules/x.js")),
        None
    );
}

#[test]
fn neither_mapping_side_can_be_the_filesystem_root() {
    let map = map();
    for path in ["/", "/project/.."] {
        let root = Path::new(path);
        assert_eq!(
            PathMap::new(root, map.remote_root()),
            Err(PathError::Invalid(root.into()))
        );
        assert_eq!(
            PathMap::new(map.local_root(), root),
            Err(PathError::Invalid(root.into()))
        );
    }
}

#[test]
fn normalizes_the_remote_root() {
    let map = PathMap::new(Path::new("/work/project"), Path::new("/srv/../app/")).unwrap();
    assert_eq!(map.remote_root(), Path::new("/app"));
}
