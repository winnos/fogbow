use std::{
    ffi::{OsStr, OsString},
    path::Path,
};

use tempest_project::read_bounded;
use tree_sitter::{Node, Parser};

use crate::{RunnerKind, Scope};

const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const REPORTER_MODULE: &str = "tempest_pytest_reporter";

/// Recognize a pytest project without importing or executing Python code.
pub fn detect(root: &Path, pytest_installed: bool) -> Option<crate::Runner> {
    let root = root.canonicalize().ok()?;
    if !root.is_dir() {
        return None;
    }
    let available = pytest_installed
        || ["pytest.ini", "conftest.py"]
            .iter()
            .any(|name| root.join(name).is_file())
        || read_bounded(&root.join("pyproject.toml"), MAX_CONFIG_BYTES)
            .ok()
            .and_then(|bytes| toml::from_str::<toml::Value>(std::str::from_utf8(&bytes).ok()?).ok())
            .is_some_and(|config| {
                config
                    .get("tool")
                    .and_then(|tool| tool.get("pytest"))
                    .and_then(|pytest| pytest.get("ini_options"))
                    .is_some_and(toml::Value::is_table)
            });
    available.then_some(crate::Runner {
        kind: RunnerKind::Pytest,
        package_dir: root,
        bin: None,
    })
}

pub fn is_test_file(path: &Path) -> bool {
    path.file_name()
        .and_then(OsStr::to_str)
        .is_some_and(|name| {
            (name.starts_with("test_") && name.ends_with(".py")) || name.ends_with("_test.py")
        })
}

/// List conventional pytest and unittest declarations in a Python document.
pub fn list_tests(path: &Path, source: &str) -> Vec<crate::TestNode> {
    if !is_test_file(path) {
        return Vec::new();
    }
    let Some(language) = tempest_syntax::language_for_path(path) else {
        return Vec::new();
    };
    let mut parser = Parser::new();
    if parser.set_language(&language.grammar).is_err() {
        return Vec::new();
    }
    let Some(tree) = parser.parse(source, None) else {
        return Vec::new();
    };
    let root = tree.root_node();
    root.named_children(&mut root.walk())
        .filter_map(|node| {
            let node = definition(node)?;
            match node.kind() {
                "function_definition" => test_function(node, source, "test_"),
                "class_definition" => test_class(node, source),
                _ => None,
            }
        })
        .collect()
}

fn definition(node: Node<'_>) -> Option<Node<'_>> {
    if node.kind() == "decorated_definition" {
        node.child_by_field_name("definition")
    } else {
        Some(node)
    }
}

fn test_function(node: Node<'_>, source: &str, prefix: &str) -> Option<crate::TestNode> {
    if node.kind() != "function_definition" {
        return None;
    }
    let name = node.child_by_field_name("name")?;
    let name = source.get(name.byte_range())?;
    if !name.starts_with(prefix) {
        return None;
    }
    Some(crate::TestNode {
        kind: crate::NodeKind::Test,
        name: Some(name.to_owned()),
        dynamic: false,
        modifier: None,
        line: node.start_position().row as u32 + 1,
        children: Vec::new(),
    })
}

fn test_class(node: Node<'_>, source: &str) -> Option<crate::TestNode> {
    let name = source.get(node.child_by_field_name("name")?.byte_range())?;
    let unittest = node
        .child_by_field_name("superclasses")
        .is_some_and(|bases| {
            bases
                .named_children(&mut bases.walk())
                .any(|base| match base.kind() {
                    "attribute" => {
                        base.child_by_field_name("object").is_some_and(|object| {
                            source.get(object.byte_range()) == Some("unittest")
                        }) && base
                            .child_by_field_name("attribute")
                            .is_some_and(|attribute| {
                                source.get(attribute.byte_range()) == Some("TestCase")
                            })
                    }
                    "identifier" => source.get(base.byte_range()) == Some("TestCase"),
                    _ => false,
                })
        });
    if !unittest && !name.starts_with("Test") {
        return None;
    }
    let prefix = if unittest { "test" } else { "test_" };
    let body = node.child_by_field_name("body")?;
    let children: Vec<_> = body
        .named_children(&mut body.walk())
        .filter_map(|child| test_function(definition(child)?, source, prefix))
        .collect();
    (!children.is_empty()).then(|| crate::TestNode {
        kind: crate::NodeKind::Suite,
        name: Some(name.to_owned()),
        dynamic: false,
        modifier: None,
        line: node.start_position().row as u32 + 1,
        children,
    })
}

pub(crate) fn arguments(scope: &Scope) -> Vec<OsString> {
    let mut args = ["-m", "pytest", "-p", REPORTER_MODULE]
        .into_iter()
        .map(OsString::from)
        .collect::<Vec<_>>();
    match scope {
        Scope::All | Scope::PlaywrightFailed(_) => {}
        Scope::File(file) => args.push(file.as_os_str().to_owned()),
        Scope::Test { file, names } => args.push(nodeid(file, names)),
        Scope::Failed(tests) => args.extend(tests.iter().map(|(file, names)| nodeid(file, names))),
    }
    args
}

fn nodeid(file: &Path, names: &[String]) -> OsString {
    let mut nodeid = file.as_os_str().to_owned();
    for (index, name) in names.iter().enumerate() {
        if index + 1 != names.len() || index == 0 || !name.starts_with('[') {
            nodeid.push("::");
        }
        nodeid.push(name);
    }
    nodeid
}
