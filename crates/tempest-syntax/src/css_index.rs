//! Syntax-level stylesheet definitions, references and local import candidates.
use crate::web_symbols::{attribute, child, parse, preorder};
use std::{
    ops::{ControlFlow, Range},
    path::{Path, PathBuf},
};
use tempest_text::Buffer;
use tree_sitter::{Node, ParseOptions, Parser};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Kind {
    Class,
    CustomProperty,
    ScssVariable,
    ScssMixin,
    ScssPlaceholder,
    LessVariable,
    LessMixin,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct Name {
    pub kind: Kind,
    pub text: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Occurrence {
    pub name: Name,
    pub range: Range<usize>,
    pub namespace: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ImportKind {
    Use(Option<String>),
    Forward,
    Import,
}

#[derive(Debug)]
pub struct Import {
    pub specifier: String,
    pub kind: ImportKind,
}

#[derive(Debug, Default)]
pub struct Stylesheet {
    pub definitions: Vec<Occurrence>,
    pub imports: Vec<Import>,
}

pub fn is_stylesheet(path: &Path) -> bool {
    crate::language_for_path(path).is_some_and(|lang| matches!(lang.id, "css" | "scss" | "less"))
}

pub fn supports_reference(path: &Path) -> bool {
    crate::language_for_path(path).is_some_and(|lang| {
        matches!(
            lang.id,
            "css" | "scss" | "less" | "html" | "tsx" | "javascript"
        )
    })
}

pub fn stylesheet(path: &Path, source: &str) -> Stylesheet {
    stylesheet_cancellable(path, source, || false).unwrap_or_default()
}

pub fn stylesheet_cancellable(
    path: &Path,
    source: &str,
    cancelled: impl Fn() -> bool,
) -> Option<Stylesheet> {
    if cancelled() || !is_stylesheet(path) {
        return None;
    }
    let mut parser = Parser::new();
    let language = crate::language_for_path(path)?;
    parser.set_language(&language.grammar).ok()?;
    let mut progress = |_: &tree_sitter::ParseState| {
        if cancelled() {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    };
    let tree = parser.parse_with_options(
        &mut |byte, _| source.as_bytes().get(byte..).unwrap_or_default(),
        None,
        Some(ParseOptions::new().progress_callback(&mut progress)),
    )?;
    let mut sheet = Stylesheet::default();
    for node in preorder(tree.root_node()) {
        if cancelled() {
            return None;
        }
        if let Some((kind, range)) = definition(language.id, node, source) {
            if language.id == "less"
                && kind == Kind::Class
                && node
                    .parent()
                    .is_some_and(|parent| parent.kind() == "selectors")
                && node.named_child_count() == 1
                && let Some(start) = range.start.checked_sub(1)
                && source.as_bytes().get(start) == Some(&b'.')
            {
                sheet
                    .definitions
                    .push(occurrence(Kind::LessMixin, start..range.end, source));
            }
            sheet.definitions.push(occurrence(kind, range, source));
        }
        match node.kind() {
            "use_statement" | "forward_statement" => {
                // Older Sass grammars recover an alias or `as *` inside the
                // statement by wrapping its path in a binary expression.
                if let Some(path) = preorder(node).find(|child| child.kind() == "string_value") {
                    let specifier = import_text(path, source);
                    let kind = if node.kind() == "use_statement" {
                        ImportKind::Use(sass_namespace(
                            &specifier,
                            &source[path.end_byte()..node.end_byte()],
                        ))
                    } else {
                        ImportKind::Forward
                    };
                    sheet.imports.push(Import { specifier, kind });
                }
            }
            "import_statement" => {
                sheet.imports.extend(
                    preorder(node)
                        .filter_map(|value| match value.kind() {
                            "string_value" => Some(import_text(value, source)),
                            "call_expression"
                                if child(value, "function_name").is_some_and(|name| {
                                    source[name.byte_range()].eq_ignore_ascii_case("url")
                                }) =>
                            {
                                let arg = child(value, "arguments")?.named_child(0)?;
                                (arg.kind() == "plain_value").then(|| import_text(arg, source))
                            }
                            _ => None,
                        })
                        .map(|specifier| Import {
                            specifier,
                            kind: ImportKind::Import,
                        }),
                );
            }
            _ => (),
        }
    }
    Some(sheet)
}

fn sass_namespace(specifier: &str, suffix: &str) -> Option<String> {
    let mut suffix = suffix.trim_end_matches(';').split_whitespace();
    let default = || {
        let stem = Path::new(specifier).file_stem()?.to_str()?;
        Some(stem.strip_prefix('_').unwrap_or(stem))
    };
    let namespace = if suffix.next() == Some("as") {
        suffix.next()?
    } else {
        default()?
    };
    valid_sass_identifier(namespace).then(|| namespace.to_owned())
}

fn import_text(node: Node<'_>, source: &str) -> String {
    source[node.byte_range()]
        .trim_matches(['"', '\''])
        .to_owned()
}

fn definition(dialect: &str, node: Node<'_>, source: &str) -> Option<(Kind, Range<usize>)> {
    let first = || node.named_child(0).map(|node| node.byte_range());
    match node.kind() {
        "declaration" => {
            let range = first()?;
            let name = &source[range.clone()];
            let kind = if name.starts_with("--") {
                Kind::CustomProperty
            } else if dialect == "scss" && name.starts_with('$') {
                Kind::ScssVariable
            } else if dialect == "less" && name.starts_with('@') {
                Kind::LessVariable
            } else {
                return None;
            };
            Some((kind, range))
        }
        "class_selector" if in_selector(node) => Some((Kind::Class, class_at(node)?)),
        "placeholder" if in_selector(node) => Some((Kind::ScssPlaceholder, node.byte_range())),
        "mixin_statement" => Some((
            Kind::ScssMixin,
            node.child_by_field_name("name")?.byte_range(),
        )),
        "mixin_definition" => Some((Kind::LessMixin, less_mixin(node, source)?)),
        _ => None,
    }
}

fn in_selector(mut node: Node<'_>) -> bool {
    while let Some(parent) = node.parent() {
        match parent.kind() {
            "selectors" => return true,
            "declaration" | "block" | "extend_statement" => return false,
            _ => node = parent,
        }
    }
    false
}

fn class_at(node: Node<'_>) -> Option<Range<usize>> {
    let mut cursor = node.walk();
    let name = node.named_children(&mut cursor).last()?;
    (name.kind() == "class_name").then(|| name.byte_range())
}

pub(crate) fn less_mixin(node: Node<'_>, source: &str) -> Option<Range<usize>> {
    let mut cursor = node.walk();
    let child = node
        .named_children(&mut cursor)
        .take_while(|node| node.kind() != "parameters")
        .filter(|node| matches!(node.kind(), "class_name" | "id_name"))
        .last()?;
    let start = child.start_byte();
    let prefix = source[..start].trim_end().len().checked_sub(1)?;
    Some(prefix..child.end_byte())
}

pub fn reference_at(path: &Path, source: &str, byte: usize) -> Option<Occurrence> {
    if !supports_reference(path) || byte > source.len() {
        return None;
    }
    let dialect = crate::language_for_path(path)?.id;
    let tree = parse(path, source)?;
    let root = tree.root_node();
    for at in [Some(byte), byte.checked_sub(1)].into_iter().flatten() {
        let mut node = root.named_descendant_for_byte_range(at, at)?;
        loop {
            if let Some(reference) = reference(node, source, byte, dialect) {
                return Some(reference);
            }
            let Some(parent) = node.parent() else { break };
            node = parent;
        }
    }
    None
}

fn reference(node: Node<'_>, source: &str, byte: usize, dialect: &str) -> Option<Occurrence> {
    let (kind, range) = match node.kind() {
        "class_selector" => (Kind::Class, class_at(node)?),
        "variable" => {
            let text = &source[node.byte_range()];
            let kind = if text.contains('$') {
                Kind::ScssVariable
            } else {
                Kind::LessVariable
            };
            (kind, node.byte_range())
        }
        "plain_value" if dialect == "scss" => {
            let text = &source[node.byte_range()];
            let variable = text.rsplit_once('.').map_or(text, |(_, variable)| variable);
            (valid_sass_identifier(variable.strip_prefix('$')?))
                .then_some((Kind::ScssVariable, node.byte_range()))?
        }
        "include_statement" => {
            let start = child(node, "identifier")?.start_byte();
            let end = source[start..node.end_byte()]
                .find(|ch: char| !is_sass_identifier_char(ch) && ch != '.')
                .map_or(node.end_byte(), |end| start + end);
            (Kind::ScssMixin, start..end)
        }
        "placeholder" => (Kind::ScssPlaceholder, node.byte_range()),
        "extend_statement" => {
            let value = child(node, "plain_value")?;
            let start = value.start_byte().checked_sub(1)?;
            if !source[..value.start_byte()].ends_with('%') {
                return None;
            }
            (Kind::ScssPlaceholder, start..value.end_byte())
        }
        "mixin_statement" => (
            Kind::LessMixin,
            less_mixin(child(node, "function_name")?, source)?,
        ),
        "call_expression"
            if child(node, "function_name")
                .is_some_and(|name| source[name.byte_range()].eq_ignore_ascii_case("var")) =>
        {
            let arg = child(node, "arguments")?.named_child(0)?;
            if !source[arg.byte_range()].starts_with("--") {
                return None;
            }
            (Kind::CustomProperty, arg.byte_range())
        }
        "attribute" => {
            let (name, value) = attribute(node, source)?;
            if !name.eq_ignore_ascii_case("class") {
                return None;
            }
            (Kind::Class, class_token(source, value, byte)?)
        }
        "jsx_attribute" => {
            let name = node.named_child(0)?;
            if &source[name.byte_range()] != "className" {
                return None;
            }
            (
                Kind::Class,
                class_token(source, jsx_string_range(node)?, byte)?,
            )
        }
        _ => return None,
    };
    let start = if node.kind() == "class_selector"
        && range.start > 0
        && source.as_bytes()[range.start - 1] == b'.'
    {
        range.start - 1
    } else {
        range.start
    };
    (start <= byte && byte <= range.end).then(|| occurrence(kind, range, source))
}

fn jsx_string_range(attribute: Node<'_>) -> Option<Range<usize>> {
    let value = attribute.named_child(1)?;
    let value = if value.kind() == "jsx_expression" {
        value.named_child(0)?
    } else {
        value
    };
    let static_value = value.kind() == "string"
        || (value.kind() == "template_string" && child(value, "template_substitution").is_none());
    (static_value && !value.has_error()).then(|| value.start_byte() + 1..value.end_byte() - 1)
}

/// Fast path when the editor already has a current JSX syntax snapshot.
pub fn jsx_class_at(
    tree: &crate::TreeSnapshot,
    buffer: &Buffer,
    byte: usize,
) -> Option<Occurrence> {
    let mut node = tree
        .0
        .root_node()
        .named_descendant_for_byte_range(byte, byte)?;
    while node.kind() != "jsx_attribute" {
        node = node.parent()?;
    }
    let name = node.named_child(0)?;
    if buffer.slice(name.byte_range()).ok()?.to_string() != "className" {
        return None;
    }
    let value = jsx_string_range(node)?;
    let offset = byte.checked_sub(value.start)?;
    let content = buffer.slice(value.clone()).ok()?.to_string();
    let mut reference = occurrence(
        Kind::Class,
        class_token(&content, 0..content.len(), offset)?,
        &content,
    );
    reference.range = (value.start + reference.range.start)..(value.start + reference.range.end);
    Some(reference)
}

fn is_sass_identifier_char(ch: char) -> bool {
    ch.is_alphanumeric() || matches!(ch, '_' | '-') || !ch.is_ascii()
}

fn valid_sass_identifier(text: &str) -> bool {
    !text.is_empty() && text.chars().all(is_sass_identifier_char)
}

fn class_token(source: &str, value: Range<usize>, byte: usize) -> Option<Range<usize>> {
    if !value.contains(&byte) || source.as_bytes().get(byte)?.is_ascii_whitespace() {
        return None;
    }
    let bytes = &source.as_bytes()[value.clone()];
    let offset = byte - value.start;
    let start = bytes[..offset]
        .iter()
        .rposition(u8::is_ascii_whitespace)
        .map_or(0, |i| i + 1);
    let end = bytes[offset..]
        .iter()
        .position(u8::is_ascii_whitespace)
        .map_or(bytes.len(), |i| i + offset);
    Some(value.start + start..value.start + end)
}

fn occurrence(kind: Kind, range: Range<usize>, source: &str) -> Occurrence {
    let mut text = &source[range.clone()];
    let mut namespace = None;
    if matches!(kind, Kind::ScssVariable | Kind::ScssMixin) {
        if let Some((prefix, name)) = text.rsplit_once('.') {
            namespace = Some(prefix.to_owned());
            text = name;
        }
    } else if kind == Kind::LessMixin {
        // Less mixin declarations/calls can include an enclosing namespace.
        if let Some(index) = text.rfind(['.', '#']) {
            text = &text[index..];
        }
    }
    Occurrence {
        name: Name {
            kind,
            text: text.to_owned(),
        },
        range,
        namespace,
    }
}

/// Relative imports go through the same project file inventory as project lookup.
pub fn import_candidates(importer: &Path, specifier: &str) -> Vec<PathBuf> {
    if specifier.is_empty() || specifier.contains(':') || specifier.starts_with(['/', '~', '#']) {
        return Vec::new();
    }
    let Some(directory) = importer.parent() else {
        return Vec::new();
    };
    let path = directory.join(specifier);
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => normalized.push(part),
            std::path::Component::CurDir => (),
            std::path::Component::ParentDir if normalized.pop() => (),
            _ => return Vec::new(),
        }
    }
    let scss = importer.extension().is_some_and(|ext| ext == "scss");
    let mut paths = Vec::new();
    let mut add = |path: PathBuf| {
        if scss
            && path.extension().is_some_and(|ext| ext == "scss")
            && let Some(name) = path.file_name().and_then(|name| name.to_str())
            && !name.starts_with('_')
        {
            paths.push(path.with_file_name(format!("_{name}")));
        }
        paths.push(path);
    };
    if is_stylesheet(&normalized) {
        add(normalized);
    } else if scss {
        add(append_extension(&normalized, "scss"));
        add(normalized.join("index.scss"));
        add(append_extension(&normalized, "css"));
    } else if let Some(extension) = importer.extension() {
        add(append_extension(&normalized, &extension.to_string_lossy()));
    }
    paths
}

fn append_extension(path: &Path, extension: &str) -> PathBuf {
    let mut path = path.as_os_str().to_os_string();
    path.push(".");
    path.push(extension);
    path.into()
}
