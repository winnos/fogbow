use std::{fmt::Write as _, fs, io, path::PathBuf};
use tempest_ui::{
    json_scenes::fixture,
    state::{json::SCHEMA_SIZE_LIMIT, scenes::JsonScene},
};

pub(crate) fn build(scene: JsonScene) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-json-scene-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?;
    let (file, source) = fixture(scene);
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, source)?;
    Ok((temporary, root))
}

pub(crate) fn perf() -> io::Result<(tempfile::TempDir, [PathBuf; 2])> {
    let temporary = tempfile::Builder::new()
        .prefix("tempest-json-perf-")
        .tempdir()?;
    let root = temporary.path().canonicalize()?;
    let paths = [root.join("package.json"), root.join("package-lock.json")];

    let mut manifest =
        String::from("{\n  \"name\": \"validation-fixture\",\n  \"private\": 3,\n  \"files\": [\n");
    for index in 0..5000 {
        if index > 0 {
            manifest.push_str(",\n");
        }
        write!(manifest, "    \"dist/module-{index:04}.js\"").unwrap();
    }
    manifest.push_str("\n  ]\n}\n");
    fs::write(&paths[0], manifest)?;

    let mut lock = String::from(
        "{\n  \"name\": \"validation-fixture\",\n  \"lockfileVersion\": 3,\n  \"packages\": {\n    \"\": { \"name\": \"validation-fixture\" },\n",
    );
    let mut index = 0;
    while lock.len() <= SCHEMA_SIZE_LIMIT {
        writeln!(
            lock,
            "    \"node_modules/library-{index}\": {{\n      \"version\": \"1.0.0\",\n      \"resolved\": \"https://example.invalid/packages/library-{index}.tgz\",\n      \"license\": \"MIT\"\n    }},"
        ).unwrap();
        index += 1;
    }
    // The trailing comma gives the syntax-only path a real diagnostic to publish.
    lock.push_str("  }\n}\n");
    fs::write(&paths[1], lock)?;
    Ok((temporary, paths))
}
