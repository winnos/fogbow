//! Resolve the test counterpart and build a resource edit for a new test file.
use std::path::{Path, PathBuf};

use tempest_lsp::{
    lifecycle::Encoding,
    sync::{Position, Range},
    workspace_edit::{Operation, TextEdit, WorkspaceEdit, new_file_uri},
};
use tempest_syntax::{SyntaxState, TreeSnapshot, language_for_path, top_level::static_imports};
use tempest_test::{RunnerKind, detect};
use tempest_text::Buffer;

use crate::state::{
    refactor::{EditPlan, Sources, resolve},
    test_subject::{counterparts, is_test_path},
};

pub enum TestFile {
    Open(PathBuf),
    Create { path: PathBuf, runner: RunnerKind },
}

impl TestFile {
    pub fn find(root: Option<&Path>, source: &Path) -> Result<Self, &'static str> {
        if is_test_path(source) {
            return Err("Already in a test file");
        }
        let root = root
            .and_then(|path| path.canonicalize().ok())
            .ok_or("Open a project first")?;
        let source = source
            .canonicalize()
            .map_err(|_| "Save the source file first")?;
        if !source.starts_with(&root) {
            return Err("Source file is outside the project");
        }
        if let Some(path) = counterparts(&root, &source, |candidate| {
            let resolved = candidate.canonicalize().ok()?;
            resolved.is_file().then_some(resolved)
        })
        .into_iter()
        .next()
        {
            return Ok(Self::Open(path));
        }
        let directory = source.parent().ok_or("Source folder unavailable")?;
        let runner = detect(&root, directory)
            .map_err(|_| "Cannot check the test runner")?
            .ok_or("No test runner detected")?
            .kind;
        let stem = source
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or("Unsupported file name")?;
        let extension = source
            .extension()
            .and_then(|name| name.to_str())
            .ok_or("Unsupported file extension")?;
        Ok(Self::Create {
            path: source.with_file_name(format!("{stem}.test.{extension}")),
            runner,
        })
    }
}

pub fn plan(
    root: &Path,
    path: &Path,
    runner: RunnerKind,
    source: &Path,
    tree: Option<&TreeSnapshot>,
    buffer: &Buffer,
    sources: &Sources,
) -> Result<EditPlan, String> {
    let skeleton = skeleton(source, runner, tree, buffer).ok_or("Unsupported source file name")?;
    let uri = new_file_uri(path).map_err(|error| error.to_string())?;
    let start = Position {
        line: 0,
        character: 0,
    };
    let edit = WorkspaceEdit {
        operations: vec![
            Operation::Create {
                uri: uri.clone(),
                overwrite: false,
                ignore_if_exists: false,
            },
            Operation::Edit {
                uri,
                version: None,
                edits: vec![TextEdit {
                    range: Range { start, end: start },
                    new_text: skeleton,
                    annotation: None,
                }],
            },
        ],
        ..WorkspaceEdit::default()
    };
    resolve(&edit, Encoding::Utf16, sources, root).map_err(|error| error.to_string())
}

fn skeleton(
    source: &Path,
    runner: RunnerKind,
    tree: Option<&TreeSnapshot>,
    buffer: &Buffer,
) -> Option<String> {
    let stem = source.file_stem()?.to_str()?;
    let extension = source.extension()?.to_str()?;
    let fallback = tree
        .is_none()
        .then(|| {
            SyntaxState::new(language_for_path(source)?, buffer)
                .ok()
                .map(|syntax| syntax.snapshot())
        })
        .flatten();
    let relative_imports = tree
        .or(fallback.as_ref())
        .map(|tree| static_imports(tree, buffer))
        .unwrap_or_default();
    let ending = relative_imports
        .iter()
        .filter(|name| name.starts_with("./") || name.starts_with("../"))
        .find_map(
            |name| match Path::new(name).extension().and_then(|ext| ext.to_str()) {
                Some(ext @ ("ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs")) => {
                    Some(format!(".{ext}"))
                }
                None => Some(String::new()),
                _ => None,
            },
        )
        .unwrap_or_else(|| match extension {
            "mts" => ".mjs".into(),
            "cts" => ".cjs".into(),
            "js" | "jsx" | "mjs" | "cjs" => format!(".{extension}"),
            _ => String::new(),
        });
    let subject = serde_json::to_string(&format!("./{stem}{ending}")).ok()?;
    let description = serde_json::to_string(stem).ok()?;
    let require = matches!(extension, "cts" | "cjs");
    let framework = match runner {
        RunnerKind::Vitest => "vitest",
        RunnerKind::Playwright => "@playwright/test",
        _ => "",
    };
    let framework_import = match (framework, require) {
        ("", _) => String::new(),
        ("@playwright/test", true) => format!("const {{ test }} = require(\"{framework}\");\n"),
        (framework, _) => format!("import {{ test }} from \"{framework}\";\n"),
    };
    let source_import = if require {
        format!("require({subject});")
    } else {
        format!("import {subject};")
    };
    let declaration = match runner {
        RunnerKind::Vitest | RunnerKind::Jest => format!("test.todo({description});"),
        RunnerKind::Karma | RunnerKind::Mocha => format!("it({description});"),
        RunnerKind::Playwright => format!("test.fixme({description}, () => {{}});"),
        RunnerKind::Cypress => format!("it.skip({description}, () => {{}});"),
        RunnerKind::Pytest => return None,
        RunnerKind::Cargo => return None,
    };
    Some(format!(
        "{framework_import}{source_import}\n\n{declaration}\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_skeleton_uses_the_runner_syntax() {
        let source = Path::new("src/account.ts");
        let buffer = Buffer::new("export const account = 1;");
        for (runner, expected) in [
            (RunnerKind::Vitest, "test.todo(\"account\");"),
            (RunnerKind::Jest, "test.todo(\"account\");"),
            (RunnerKind::Mocha, "it(\"account\");"),
        ] {
            let text = skeleton(source, runner, None, &buffer).unwrap();
            assert!(text.contains("import \"./account\";"), "{text}");
            assert!(text.ends_with(&format!("{expected}\n")), "{text}");
            assert_eq!(
                text.contains("from \"vitest\""),
                runner == RunnerKind::Vitest
            );
        }
    }
}
