use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use tree_sitter::{Node, Parser};

use crate::discover::string_name;

const CONFIG_EXTENSIONS: &[&str] = &["ts", "js", "mjs", "cjs", "mts", "cts"];
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;
const MAX_WALK_ENTRIES: usize = 10_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mode {
    E2e,
    Component,
}

impl Mode {
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Self::E2e => "--e2e",
            Self::Component => "--component",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::E2e => "e2e",
            Self::Component => "component",
        }
    }

    fn default_pattern(self) -> &'static str {
        match self {
            Self::E2e => "cypress/e2e/**/*.cy.{js,jsx,ts,tsx}",
            Self::Component => "**/*.cy.{js,jsx,ts,tsx}",
        }
    }
}

#[derive(Default)]
pub(crate) struct Config {
    modes: Vec<ModePattern>,
}

struct ModePattern {
    mode: Mode,
    patterns: GlobSet,
    literal: bool,
}

impl Config {
    pub(crate) fn read(package: &Path) -> Self {
        let path = CONFIG_EXTENSIONS
            .iter()
            .map(|ext| package.join(format!("cypress.config.{ext}")))
            .find(|candidate| candidate.symlink_metadata().is_ok());
        path.as_deref().and_then(parse_config).unwrap_or_default()
    }

    pub(crate) fn mode_for(&self, package: &Path, file: &Path) -> Mode {
        file.strip_prefix(package)
            .ok()
            .and_then(|path| self.classify(path))
            .unwrap_or(match self.modes.as_slice() {
                [entry] => entry.mode,
                _ => Mode::E2e,
            })
    }

    pub(crate) fn all_modes(&self, package: &Path) -> Vec<Mode> {
        if self.modes.is_empty() {
            // Without a literal mode declaration, Cypress resolves its own e2e spec list.
            return vec![Mode::E2e];
        }
        let mut found: Vec<_> = self
            .modes
            .iter()
            .filter(|entry| !entry.literal)
            .map(|entry| entry.mode)
            .collect();
        if found.len() == self.modes.len() {
            return found;
        }
        let mut directories = vec![package.to_path_buf()];
        let mut remaining = MAX_WALK_ENTRIES;
        while remaining > 0
            && let Some(directory) = directories.pop()
        {
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.take(remaining) {
                remaining -= 1;
                let Ok(entry) = entry else { continue };
                if entry.file_name() == "node_modules" {
                    continue;
                }
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                let path = entry.path();
                if kind.is_dir() {
                    if !entry.file_name().as_encoded_bytes().starts_with(b".") {
                        directories.push(path);
                    }
                } else if kind.is_file()
                    && let Ok(relative) = path.strip_prefix(package)
                {
                    for entry in &self.modes {
                        if !found.contains(&entry.mode) && entry.patterns.is_match(relative) {
                            found.push(entry.mode);
                        }
                    }
                    if found.len() == self.modes.len() {
                        return self.modes.iter().map(|entry| entry.mode).collect();
                    }
                }
            }
        }
        // An incomplete walk cannot establish that a mode has no specs.
        self.modes
            .iter()
            .map(|entry| entry.mode)
            .filter(|mode| remaining == 0 || found.contains(mode))
            .collect()
    }

    fn classify(&self, path: &Path) -> Option<Mode> {
        self.modes
            .iter()
            .find_map(|entry| entry.patterns.is_match(path).then_some(entry.mode))
    }
}

fn parse_config(path: &Path) -> Option<Config> {
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CONFIG_BYTES {
        return None;
    }
    let mut source = String::new();
    File::open(path)
        .ok()?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut source)
        .ok()?;
    if source.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    let language = tempest_syntax::language_for_path(path)?;
    let mut parser = Parser::new();
    parser.set_language(&language.grammar).ok()?;
    let tree = parser.parse(&source, None)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let mut cursor = root.walk();
    let exported = root
        .named_children(&mut cursor)
        .filter_map(|node| exported_value(node, &source))
        .last()?;
    let object = config_object(exported, &source)?;
    let modes = [Mode::E2e, Mode::Component]
        .into_iter()
        .filter_map(|mode| {
            let section = property(object, mode.key(), &source)?;
            let patterns = property(section, "specPattern", &source)
                .and_then(|value| string_patterns(value, &source))
                .and_then(|patterns| compile_patterns(patterns.iter().map(String::as_str)));
            let literal = patterns.is_some();
            Some(ModePattern {
                mode,
                literal,
                patterns: patterns.unwrap_or_else(|| {
                    compile_patterns([mode.default_pattern()]).expect("valid Cypress default glob")
                }),
            })
        })
        .collect();
    Some(Config { modes })
}

fn exported_value<'a>(node: Node<'a>, source: &str) -> Option<Node<'a>> {
    if node.kind() == "export_statement" {
        return node.child_by_field_name("value");
    }
    if node.kind() != "expression_statement" {
        return None;
    }
    let assignment = node.named_child(0)?;
    if assignment.kind() != "assignment_expression" {
        return None;
    }
    let left = assignment.child_by_field_name("left")?;
    let object = left.child_by_field_name("object")?;
    let property = left.child_by_field_name("property")?;
    if source.get(object.byte_range())? != "module"
        || source.get(property.byte_range())? != "exports"
    {
        return None;
    }
    assignment.child_by_field_name("right")
}

fn config_object<'a>(mut value: Node<'a>, source: &str) -> Option<Node<'a>> {
    if value.kind() == "call_expression" {
        let callee = value.child_by_field_name("function")?;
        if source.get(callee.byte_range())? != "defineConfig" {
            return None;
        }
        let arguments = value.child_by_field_name("arguments")?;
        let mut cursor = arguments.walk();
        value = arguments
            .named_children(&mut cursor)
            .find(|child| !child.is_extra())?;
    }
    (value.kind() == "object").then_some(value)
}

fn property<'a>(object: Node<'a>, name: &str, source: &str) -> Option<Node<'a>> {
    if object.kind() != "object" {
        return None;
    }
    let mut cursor = object.walk();
    object
        .named_children(&mut cursor)
        .filter_map(|pair| {
            let key = pair.child_by_field_name("key")?;
            let matches = if key.kind() == "string" {
                string_name(key, source).as_deref() == Some(name)
            } else {
                source.get(key.byte_range())? == name
            };
            matches.then(|| pair.child_by_field_name("value")).flatten()
        })
        .last()
}

fn string_patterns(value: Node<'_>, source: &str) -> Option<Vec<String>> {
    let literal = |node: Node<'_>| {
        (node.kind() == "string")
            .then(|| string_name(node, source))
            .flatten()
    };
    if value.kind() == "array" {
        let mut cursor = value.walk();
        value
            .named_children(&mut cursor)
            .filter(|node| !node.is_extra())
            .map(literal)
            .collect()
    } else {
        Some(vec![literal(value)?])
    }
}

fn compile_patterns<'a>(patterns: impl IntoIterator<Item = &'a str>) -> Option<GlobSet> {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns {
        let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
        builder.add(
            GlobBuilder::new(pattern)
                .literal_separator(true)
                .build()
                .ok()?,
        );
    }
    builder.build().ok()
}
