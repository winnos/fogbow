use std::{env, fs, path::Path};
use tempest_project::atomic;

#[test]
fn writes_to_an_existing_bare_relative_path() {
    let directory = tempfile::tempdir().unwrap();
    let original = env::current_dir().unwrap();
    let path = Path::new("x.txt");
    fs::write(directory.path().join(path), b"old").unwrap();
    env::set_current_dir(directory.path()).unwrap();
    let result = atomic::write(path, b"new");
    let contents = fs::read(path);
    env::set_current_dir(original).unwrap();

    result.unwrap();
    assert_eq!(contents.unwrap(), b"new");
}
