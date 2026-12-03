use std::{
    collections::HashMap,
    io,
    path::{Component, Path, PathBuf},
};

use tempest_syntax::language_for_path;
use tree_sitter::{Node, Parser};

use crate::{
    Resolution, ResolveError, Unsupported, Via,
    probe::probe,
    resolve::{config_file, read_config},
};

const VITE: &[&str] = &[
    "vite.config.ts",
    "vite.config.mts",
    "vite.config.js",
    "vite.config.mjs",
    "vite.config.cjs",
];
const WEBPACK: &[&str] = &[
    "webpack.config.js",
    "webpack.config.cjs",
    "webpack.config.mjs",
    "webpack.config.ts",
];

pub(crate) fn resolve(
    root: &Path,
    directory: &Path,
    specifier: &str,
    unsupported: &mut Vec<Unsupported>,
) -> Result<Option<Resolution>, ResolveError> {
    let (paths, _) = config_candidates(root, directory)?;
    for (path, webpack) in paths {
        let Some(config) = config_file(root, &path)? else {
            continue;
        };
        if let Some(path) =
            read_aliases(root, &path, &config, webpack, unsupported)?.resolve(specifier)
        {
            return Ok(Some(Resolution {
                path,
                via: Via::BundlerAlias { config },
            }));
        }
    }
    Ok(None)
}

fn invalid_config(config: &Path, error: impl std::fmt::Display) -> ResolveError {
    ResolveError::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("{}: {error}", config.display()),
    ))
}

struct ConfigSyntax<'a, 'tree> {
    source: &'a str,
    config: &'a Path,
    directory: &'a Path,
    root: Node<'tree>,
}

impl<'a, 'tree> ConfigSyntax<'a, 'tree> {
    fn text(&self, node: Node<'_>) -> &'a str {
        &self.source[node.byte_range()]
    }

    fn aliases(
        &self,
        webpack: bool,
        unsupported: &mut Vec<Unsupported>,
    ) -> Option<Vec<StaticAlias>> {
        let exported = nodes(self.root)
            .filter_map(|statement| self.exported(statement))
            .last()?;
        let Some(config) = self.config_object(exported) else {
            self.unsupported(unsupported, exported, None);
            return None;
        };
        if self.report_spreads(config, unsupported) {
            return None;
        }
        let resolve = self.property(config, "resolve")?;
        let Some(resolve_value) =
            field_expression(resolve, "value").filter(|node| node.kind() == "object")
        else {
            self.unsupported(unsupported, resolve, None);
            return None;
        };
        if self.report_spreads(resolve_value, unsupported) {
            return None;
        }
        let alias = self.property(resolve_value, "alias")?;
        let Some(aliases) = field_expression(alias, "value")
            .filter(|node| matches!(node.kind(), "object" | "array"))
        else {
            self.unsupported(unsupported, alias, None);
            return None;
        };

        let path_imports = self.path_imports();
        let object_aliases = aliases.kind() == "object";
        // A duplicate object key keeps its original position and takes the last value.
        let mut object_entries = HashMap::new();
        if object_aliases {
            object_entries
                .extend(nodes(aliases).filter_map(|entry| Some((self.key(entry)?, entry))));
        }
        let mut ambiguous = false;
        let mut rules = Vec::new();
        for mut entry in nodes(aliases) {
            ambiguous |= is_spread(entry)
                || !object_aliases && entry.kind() == "object" && nodes(entry).any(is_spread);
            let (key, value, only_module) = if object_aliases {
                let key = self.key(entry);
                if let Some(key) = &key {
                    let Some(last) = object_entries.remove(key) else {
                        continue;
                    };
                    entry = last;
                }
                let value = field_expression(entry, "value");
                (key, value, None)
            } else {
                self.array_entry(entry, webpack)
            };
            let target = value
                .filter(|_| !entry.has_error())
                .and_then(|node| self.target(node, &path_imports, webpack));
            if key.is_none() || target.is_none() {
                self.unsupported(unsupported, entry, key.clone());
            }
            if let Some(mut key) = key {
                let exact = only_module == Some(true)
                    || (only_module.is_none() && webpack && key.ends_with('$'));
                if only_module.is_none() && exact {
                    key.pop();
                }
                rules.push(StaticAlias { key, target, exact });
            }
        }
        (!ambiguous).then_some(rules)
    }

    fn report_spreads(&self, object: Node<'tree>, unsupported: &mut Vec<Unsupported>) -> bool {
        let before = unsupported.len();
        for spread in nodes(object).filter(|&node| is_spread(node)) {
            self.unsupported(unsupported, spread, None);
        }
        unsupported.len() != before
    }

    fn array_entry(
        &self,
        entry: Node<'tree>,
        webpack: bool,
    ) -> (Option<String>, Option<Node<'tree>>, Option<bool>) {
        if entry.kind() != "object" {
            return (None, None, None);
        }
        let native_webpack = webpack && self.property(entry, "name").is_some();
        let (key_field, target_field) = if native_webpack {
            ("name", "alias")
        } else {
            ("find", "replacement")
        };
        let key = self
            .property(entry, key_field)
            .and_then(|pair| field_expression(pair, "value"))
            .and_then(|node| self.string(node, None));
        let mut value = self
            .property(entry, target_field)
            .and_then(|pair| field_expression(pair, "value"))
            .filter(|_| nodes(entry).all(|field| self.key(field).is_some()));
        let mut only_module = false;
        if native_webpack && let Some(flag) = self.property(entry, "onlyModule") {
            match field_expression(flag, "value").map(|node| node.kind()) {
                Some("true") => only_module = true,
                Some("false") => {}
                _ => value = None,
            }
        }
        (key, value, native_webpack.then_some(only_module))
    }

    fn unsupported(&self, unsupported: &mut Vec<Unsupported>, node: Node<'_>, key: Option<String>) {
        unsupported.push(Unsupported {
            config: self.config.to_path_buf(),
            key,
            range: node.byte_range(),
        });
    }

    fn exported(&self, statement: Node<'tree>) -> Option<Node<'tree>> {
        if statement.kind() == "export_statement" && has_token(statement, "default") {
            return statement
                .child_by_field_name("value")
                .or_else(|| statement.child_by_field_name("declaration"));
        }

        if statement.kind() != "expression_statement" {
            return None;
        }
        let assignment = expression(nodes(statement).next()?);
        if assignment.kind() != "assignment_expression" {
            return None;
        }
        let (object, property) = member(field_expression(assignment, "left")?)?;
        (object.kind() == "identifier"
            && self.text(object) == "module"
            && self.text(property) == "exports")
            .then(|| assignment.child_by_field_name("right"))
            .flatten()
    }

    fn config_object(&self, exported: Node<'tree>) -> Option<Node<'tree>> {
        let mut node = expression(exported);
        if node.kind() == "call_expression" {
            let function = field_expression(node, "function")?;
            if function.kind() != "identifier" || self.text(function) != "defineConfig" {
                return None;
            }
            let args = arguments(node)?;
            let [argument] = args.as_slice() else {
                return None;
            };
            node = *argument;
        }
        if matches!(
            node.kind(),
            "arrow_function" | "function_expression" | "function_declaration"
        ) {
            node = field_expression(node, "body")?;
            if node.kind() == "statement_block" {
                let statement = nodes(node).find(|statement| {
                    !matches!(
                        statement.kind(),
                        "lexical_declaration" | "variable_declaration" | "empty_statement"
                    )
                })?;
                if statement.kind() != "return_statement" {
                    return None;
                }
                node = expression(nodes(statement).next()?);
            }
        }
        (node.kind() == "object").then_some(node)
    }

    fn property(&self, object: Node<'tree>, name: &str) -> Option<Node<'tree>> {
        nodes(object)
            .filter(|&node| self.key(node).as_deref() == Some(name))
            .last()
    }

    fn key(&self, entry: Node<'_>) -> Option<String> {
        let key = match entry.kind() {
            "pair" => entry.child_by_field_name("key")?,
            "method_definition" => entry.child_by_field_name("name")?,
            "shorthand_property_identifier" => entry,
            _ => return None,
        };
        match key.kind() {
            "property_identifier" | "shorthand_property_identifier" => Some(self.text(key).into()),
            _ => self.string(key, None),
        }
    }

    fn path_imports(&self) -> HashMap<&'a str, PathMethod> {
        let mut imports = HashMap::new();
        for statement in nodes(self.root).filter(|node| node.kind() == "import_statement") {
            if has_token(statement, "type") {
                continue;
            }
            let module = statement
                .child_by_field_name("source")
                .and_then(|node| self.string(node, None));
            if !matches!(module.as_deref(), Some("path" | "node:path")) {
                continue;
            }
            let named = nodes(statement)
                .find(|node| node.kind() == "import_clause")
                .and_then(|clause| nodes(clause).find(|node| node.kind() == "named_imports"));
            for specifier in named.into_iter().flat_map(nodes) {
                if has_token(specifier, "type") {
                    continue;
                }
                if let Some(name) = specifier.child_by_field_name("name")
                    && let Some(method) = PathMethod::from_name(self.text(name))
                {
                    let local = specifier.child_by_field_name("alias").unwrap_or(name);
                    imports.insert(self.text(local), method);
                }
            }
        }
        imports
    }

    fn target(
        &self,
        node: Node<'tree>,
        path_imports: &HashMap<&str, PathMethod>,
        webpack: bool,
    ) -> Option<PathBuf> {
        if matches!(node.kind(), "string" | "template_string") {
            let replacement = self.string(node, self.directory.to_str())?;
            let target = Path::new(&replacement);
            if !webpack
                && replacement.starts_with('/')
                && !target.exists()
                && probe(target).is_none()
            {
                return Some(self.directory.join(replacement.trim_start_matches('/')));
            }
            return Some(self.directory.join(target));
        }

        let function = field_expression(node, "function")?;
        let args = arguments(node)?;
        if function.kind() == "identifier" && self.text(function) == "fileURLToPath" {
            let [url] = args.as_slice() else {
                return None;
            };
            return self.url_path(*url);
        }
        let method = if function.kind() == "identifier" {
            *path_imports.get(self.text(function))?
        } else {
            let (object, property) = member(function)?;
            if object.kind() != "identifier" || self.text(object) != "path" {
                return None;
            }
            PathMethod::from_name(self.text(property))?
        };

        let [base, parts @ ..] = args.as_slice() else {
            return None;
        };
        if base.kind() != "identifier" || self.text(*base) != "__dirname" {
            return None;
        }
        let mut path = self.directory.to_path_buf();
        for part in parts {
            let text = self.string(*part, None)?;
            if text.is_empty() {
                continue;
            }
            match method {
                PathMethod::Resolve => path.push(text),
                PathMethod::Join => path.push(text.trim_start_matches(std::path::is_separator)),
            }
        }
        Some(normalize(&path, matches!(method, PathMethod::Join)))
    }

    fn url_path(&self, node: Node<'tree>) -> Option<PathBuf> {
        if node.kind() != "new_expression" {
            return None;
        }
        let constructor = field_expression(node, "constructor")?;
        if constructor.kind() != "identifier" || self.text(constructor) != "URL" {
            return None;
        }
        let args = arguments(node)?;
        let [url, base] = args.as_slice() else {
            return None;
        };
        let (object, property) = member(*base)?;
        if object.kind() != "meta_property"
            || !has_token(object, "import")
            || self.text(property) != "url"
        {
            return None;
        }
        let url = self.string(*url, None)?;
        let path = url.split(['?', '#']).next()?.replace('\\', "/");
        // Accept paths relative to the configuration's file URL, without a scheme or host.
        if path.is_empty() || path.starts_with("//") || path.split('/').next()?.contains(':') {
            return None;
        }
        let mut decoded = Vec::new();
        let mut bytes = path.bytes();
        while let Some(byte) = bytes.next() {
            let byte = if byte == b'%' {
                let byte = hex(bytes.next()?)? * 16 + hex(bytes.next()?)?;
                if byte == b'/' {
                    return None;
                }
                byte
            } else {
                byte
            };
            decoded.push(byte);
        }
        Some(normalize(
            &self.directory.join(String::from_utf8(decoded).ok()?),
            true,
        ))
    }

    fn string(&self, node: Node<'_>, dirname: Option<&str>) -> Option<String> {
        if !(node.kind() == "string" || node.kind() == "template_string" && dirname.is_some())
            || node.has_error()
        {
            return None;
        }
        let mut decoded = Vec::new();
        for part in nodes(node) {
            match part.kind() {
                "string_fragment" => decoded.extend(self.text(part).encode_utf16()),
                "escape_sequence" => decode_escape(self.text(part), &mut decoded)?,
                "template_substitution" => {
                    let substitution = expression(nodes(part).next()?);
                    if substitution.kind() != "identifier" || self.text(substitution) != "__dirname"
                    {
                        return None;
                    }
                    decoded.extend(dirname?.encode_utf16());
                }
                _ => return None,
            }
        }
        String::from_utf16(&decoded).ok()
    }
}

#[derive(Clone, Copy)]
enum PathMethod {
    Resolve,
    Join,
}

impl PathMethod {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "resolve" => Some(Self::Resolve),
            "join" => Some(Self::Join),
            _ => None,
        }
    }
}

fn nodes(node: Node<'_>) -> impl Iterator<Item = Node<'_>> {
    let mut next = node.named_child(0);
    std::iter::from_fn(move || {
        let node = next?;
        next = node.next_named_sibling();
        Some(node)
    })
    .filter(|node| node.kind() != "comment")
}

fn is_spread(node: Node<'_>) -> bool {
    node.kind() == "spread_element"
}

fn has_token(node: Node<'_>, kind: &str) -> bool {
    let mut cursor = node.walk();
    node.children(&mut cursor).any(|child| child.kind() == kind)
}

fn expression(mut node: Node<'_>) -> Node<'_> {
    while node.kind() == "parenthesized_expression" {
        let Some(inner) = nodes(node).next() else {
            break;
        };
        node = inner;
    }
    node
}

fn field_expression<'tree>(node: Node<'tree>, field: &str) -> Option<Node<'tree>> {
    node.child_by_field_name(field).map(expression)
}

fn member(node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    if node.kind() != "member_expression" || has_token(node, "optional_chain") {
        return None;
    }
    Some((
        field_expression(node, "object")?,
        node.child_by_field_name("property")?,
    ))
}

fn arguments(node: Node<'_>) -> Option<Vec<Node<'_>>> {
    let args = node.child_by_field_name("arguments")?;
    (args.kind() == "arguments" && !has_token(node, "?.") && !has_token(node, "optional_chain"))
        .then(|| nodes(args).map(expression).collect())
}

fn normalize(path: &Path, preserve_trailing_separator: bool) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir if normalized.has_root() => {
                normalized.pop();
            }
            Component::CurDir => {}
            _ => normalized.push(component),
        }
    }
    if preserve_trailing_separator
        && path
            .as_os_str()
            .as_encoded_bytes()
            .last()
            .is_some_and(|byte| std::path::is_separator(char::from(*byte)))
    {
        normalized.push("");
    }
    normalized
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).map(|digit| digit as u8)
}

fn decode_escape(escape: &str, decoded: &mut Vec<u16>) -> Option<()> {
    let escape = escape.strip_prefix('\\')?;
    let character = match escape {
        "\r" | "\n" | "\r\n" | "\u{2028}" | "\u{2029}" => return Some(()),
        "b" => '\u{8}',
        "f" => '\u{c}',
        "n" => '\n',
        "r" => '\r',
        "t" => '\t',
        "v" => '\u{b}',
        _ if escape.starts_with("u{") => {
            let code =
                u32::from_str_radix(escape.strip_prefix("u{")?.strip_suffix('}')?, 16).ok()?;
            if let Ok(unit) = u16::try_from(code) {
                decoded.push(unit);
                return Some(());
            }
            char::from_u32(code)?
        }
        _ if escape.starts_with(['u', 'x']) => {
            decoded.push(u16::from_str_radix(&escape[1..], 16).ok()?);
            return Some(());
        }
        _ if escape.starts_with(|ch| matches!(ch, '0'..='7')) => {
            decoded.push(u16::from_str_radix(escape, 8).ok()?);
            return Some(());
        }
        _ => escape.chars().next()?,
    };
    decoded.extend_from_slice(character.encode_utf16(&mut [0; 2]));
    Some(())
}

pub(crate) struct StaticAlias {
    pub key: String,
    pub target: Option<PathBuf>,
    pub exact: bool,
}

pub(crate) struct BundlerAliases {
    pub config: PathBuf,
    pub rules: Vec<StaticAlias>,
    pub unsupported_names: Vec<String>,
}

impl BundlerAliases {
    pub(crate) fn resolve(&self, specifier: &str) -> Option<PathBuf> {
        let (rule, suffix) = self.rules.iter().find_map(|rule| {
            let suffix = specifier.strip_prefix(&rule.key)?;
            (suffix.is_empty()
                || !rule.exact && (rule.key.ends_with('/') || suffix.starts_with('/')))
            .then_some((rule, suffix))
        })?;
        let mut candidate = rule.target.as_ref()?.as_os_str().to_owned();
        candidate.push(suffix);
        probe(Path::new(&candidate))
    }
}

pub(crate) fn config_candidates(
    root: &Path,
    directory: &Path,
) -> Result<(Vec<(PathBuf, bool)>, Option<PathBuf>), ResolveError> {
    let manual = crate::manual::read(root)?;
    if let Some(path) = manual.relative {
        let webpack = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains("webpack"));
        return Ok((vec![(root.join(path), webpack)], manual.input));
    }
    let mut paths = Vec::new();
    for (names, webpack) in [(VITE, false), (WEBPACK, true)] {
        paths.extend(
            directory
                .ancestors()
                .take_while(|dir| dir.starts_with(root))
                .flat_map(|dir| names.iter().map(move |name| (dir.join(name), webpack))),
        );
    }
    Ok((paths, manual.input))
}

pub(crate) fn read_aliases(
    root: &Path,
    path: &Path,
    config: &Path,
    webpack: bool,
    unsupported: &mut Vec<Unsupported>,
) -> Result<BundlerAliases, ResolveError> {
    let source = read_config(config)?;
    let language = language_for_path(path)
        .filter(|language| matches!(language.id, "javascript" | "typescript" | "tsx"))
        .unwrap_or_else(|| language_for_path("config.ts").expect("TypeScript grammar"));
    let mut parser = Parser::new();
    parser
        .set_language(&language.grammar)
        .map_err(|error| invalid_config(config, error))?;
    let tree = parser
        .parse(&source, None)
        .ok_or_else(|| invalid_config(config, "Could not parse bundler configuration"))?;
    let syntax = ConfigSyntax {
        source: &source,
        config,
        directory: config.parent().unwrap_or(root),
        root: tree.root_node(),
    };
    let first_unsupported = unsupported.len();
    let rules = syntax.aliases(webpack, unsupported).unwrap_or_default();
    let unsupported_names = unsupported[first_unsupported..]
        .iter()
        .map(|entry| {
            if let Some(key) = &entry.key {
                return key.clone();
            }
            let expression = syntax
                .root
                .named_descendant_for_byte_range(entry.range.start, entry.range.end);
            if let Some(regex) = expression
                .and_then(|node| syntax.property(node, "find"))
                .and_then(|node| field_expression(node, "value"))
                .filter(|value| value.kind() == "regex")
            {
                return syntax.text(regex).to_owned();
            }
            let line = source[..entry.range.start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count()
                + 1;
            let name = config.strip_prefix(root).unwrap_or(config);
            format!("{}:{line}", name.display())
        })
        .collect();
    Ok(BundlerAliases {
        config: config.to_owned(),
        rules,
        unsupported_names,
    })
}
