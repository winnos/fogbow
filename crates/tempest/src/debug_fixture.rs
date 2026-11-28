use std::{fs, io, path::PathBuf};
use tempest_ui::state::scenes::DebugScene;

const VARIABLES_SOURCE: &str = "function start() {\n  const port = 3000;\n  const config = { host: 'localhost', retries: 3 };\n  console.log(`Listening on ${config.host}:${port}`);\n  return port;\n}\n\nstart();\n";

pub(crate) fn build(kind: DebugScene) -> io::Result<(tempfile::TempDir, PathBuf)> {
    let temporary = tempfile::tempdir()?;
    let root = temporary.path().join("debugger-sample");
    fs::create_dir(&root)?;
    let (name, source) = match kind {
        DebugScene::GutterBreakpoints => (
            "server.js",
            "function configure() {\n  const retries = 3;\n  return { retries };\n}\n\nconst configuration = configure();\nconsole.log(configuration);\n",
        ),
        DebugScene::WindowPaused
        | DebugScene::Console
        | DebugScene::WindowEmpty
        | DebugScene::PausedLine => (
            "server.js",
            "function start() {\n  const port = 3000;\n  console.log(`Listening on :${port}`);\n  return port;\n}\n\nstart();\n",
        ),
        DebugScene::Variables
        | DebugScene::Watches
        | DebugScene::WatchTelex
        | DebugScene::Evaluate
        | DebugScene::EvaluateTelex
        | DebugScene::QuickEvaluate
        | DebugScene::HoverValue => ("server.js", VARIABLES_SOURCE),
        DebugScene::TestPaused => (
            tempest_ui::test_scenes::DEBUG_TEST_FILE,
            tempest_ui::test_scenes::DEBUG_TEST_SOURCE,
        ),
        DebugScene::ConsoleRepl
        | DebugScene::ConsoleMultiline
        | DebugScene::ConsoleTelex
        | DebugScene::ConsoleCompletion
        | DebugScene::ConsoleRunning => ("server.js", VARIABLES_SOURCE),
        DebugScene::AttachPicker
        | DebugScene::AttachPickerTelex
        | DebugScene::AttachPickerEmpty
        | DebugScene::Attached => ("server.js", VARIABLES_SOURCE),
    };
    fs::write(root.join(name), source)?;
    Ok((temporary, root.canonicalize()?))
}
