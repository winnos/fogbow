use std::fs;
use std::io::ErrorKind;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use tree_sitter::{Node, Parser};

use crate::Dialect;

/// A default or namespace import of a CSS Module.
#[derive(Debug, Eq, PartialEq)]
pub struct CssModuleImport {
    pub binding: String,
    pub specifier: String,
    /// The confined absolute path for a relative import, including unsaved files.
    pub path: Option<PathBuf>,
    pub dialect: Dialect,
}

/// An imported module member at a UTF-8 byte offset in a JS or TS buffer.
#[derive(Debug, Eq, PartialEq)]
pub struct MemberQuery {
    pub import: CssModuleImport,
    /// The portion of the member before the cursor.
    pub prefix: String,
    /// The whole member token, or an empty range after an incomplete dot.
    pub replace: Range<usize>,
}

/// Finds a dotted access on a CSS Module import in caller-supplied JS or TS text.
///
/// Use the prefix for stylesheet completions and the replacement range for a
/// definition query. The caller supplies stylesheet text, including for paths
/// that need alias resolution.
pub fn member_at(
    project_root: &Path,
    importer: &Path,
    source: &str,
    offset: usize,
) -> Option<MemberQuery> {
    if !importer.is_absolute() || !source.is_char_boundary(offset) {
        return None;
    }
    let language = tempest_syntax::language_for_path(importer)?;
    let mut parser = Parser::new();
    parser.set_language(&language.grammar).ok()?;
    let tree = parser.parse(source, None)?;
    let root = tree.root_node();
    let (binding, replace) = member(root, source, offset)?;
    let mut cursor = root.walk();
    let (specifier, dialect) = root
        .named_children(&mut cursor)
        .filter_map(|statement| stylesheet_import(statement, source, binding))
        .next()?;
    let path = relative_path(project_root, importer, &specifier);
    Some(MemberQuery {
        import: CssModuleImport {
            binding: binding.to_owned(),
            specifier,
            path,
            dialect,
        },
        prefix: source[replace.start..offset].to_owned(),
        replace,
    })
}

fn member<'a>(root: Node<'_>, source: &'a str, offset: usize) -> Option<(&'a str, Range<usize>)> {
    let (previous, _) = source[..offset].char_indices().next_back()?;
    let leaf = root.descendant_for_byte_range(previous, offset)?;
    let mut candidate = None;
    let mut current = Some(leaf);
    let mut inside_substitution = false;
    while let Some(node) = current {
        match node.kind() {
            "comment" | "string" | "regex" | "jsx_text" => return None,
            "template_string" if !inside_substitution => return None,
            "member_expression" if candidate.is_none() => {
                if let Some(object) = node.child_by_field_name("object")
                    && object.kind() == "identifier"
                {
                    let property = node.child_by_field_name("property");
                    if let Some(property) = property
                        && !property.is_missing()
                        && property.start_byte() <= offset
                        && offset <= property.end_byte()
                    {
                        candidate = Some((object, property.byte_range()));
                    } else if leaf.kind() == "."
                        && leaf.parent() == Some(node)
                        && leaf.end_byte() == offset
                    {
                        candidate = Some((object, offset..offset));
                    }
                }
            }
            "ERROR" if candidate.is_none() && leaf.kind() == "." && leaf.parent() == Some(node) => {
                // The object may be inside a preceding declaration or assignment.
                // Find its last byte through any whitespace and let the tree
                // distinguish a plain identifier from a property or other token.
                let before = source[..leaf.start_byte()].trim_end();
                if leaf.end_byte() == offset
                    && let Some((start, _)) = before.char_indices().next_back()
                    && let Some(object) = root.descendant_for_byte_range(start, before.len())
                    && object.kind() == "identifier"
                    && object.end_byte() == before.len()
                {
                    candidate = Some((object, offset..offset));
                }
            }
            _ => {}
        }
        inside_substitution = node.kind() == "template_substitution";
        current = node.parent();
    }
    let (object, range) = candidate?;
    Some((&source[object.byte_range()], range))
}

fn stylesheet_import(
    statement: Node<'_>,
    source: &str,
    binding: &str,
) -> Option<(String, Dialect)> {
    if statement.kind() != "import_statement" {
        return None;
    }
    let mut cursor = statement.walk();
    if statement
        .children(&mut cursor)
        .any(|node| node.kind() == "type")
    {
        return None;
    }
    let clause = statement
        .named_children(&mut cursor)
        .find(|node| node.kind() == "import_clause")?;
    let mut cursor = clause.walk();
    let matches = clause.named_children(&mut cursor).any(|node| {
        let name = match node.kind() {
            "identifier" => Some(node),
            "namespace_import" => {
                let mut cursor = node.walk();
                node.named_children(&mut cursor)
                    .find(|child| child.kind() == "identifier")
            }
            _ => None,
        };
        name.is_some_and(|name| source[name.byte_range()] == *binding)
    });
    if !matches {
        return None;
    }

    let literal = statement.child_by_field_name("source")?;
    if literal.kind() != "string" || literal.has_error() {
        return None;
    }
    let quoted = &source[literal.byte_range()];
    let specifier = decode_specifier(quoted.get(1..quoted.len().checked_sub(1)?)?)?;
    let dialect = Dialect::from_path(Path::new(&specifier))?;
    Some((specifier, dialect))
}

fn decode_specifier(raw: &str) -> Option<String> {
    if !raw.contains('\\') {
        return Some(raw.to_owned());
    }
    let mut text = Vec::new();
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        let ch = if ch == '\\' {
            match chars.next()? {
                'u' if chars.peek() == Some(&'{') => {
                    chars.next();
                    let mut value = 0u32;
                    let mut digits = 0;
                    loop {
                        let digit = chars.next()?;
                        if digit == '}' && digits > 0 {
                            break;
                        }
                        value = value.checked_mul(16)?.checked_add(digit.to_digit(16)?)?;
                        digits += 1;
                    }
                    char::from_u32(value)?
                }
                escape @ ('x' | 'u') => {
                    let digits = if escape == 'x' { 2 } else { 4 };
                    let mut value = 0u16;
                    for _ in 0..digits {
                        value = value * 16 + chars.next()?.to_digit(16)? as u16;
                    }
                    text.push(value);
                    continue;
                }
                '\r' => {
                    chars.next_if_eq(&'\n');
                    continue;
                }
                '\n' | '\u{2028}' | '\u{2029}' => continue,
                'b' => '\x08',
                'f' => '\x0c',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'v' => '\x0b',
                '0'..='9' => return None,
                ch => ch,
            }
        } else {
            ch
        };
        text.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
    }
    String::from_utf16(&text).ok()
}

fn relative_path(project_root: &Path, importer: &Path, specifier: &str) -> Option<PathBuf> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let root = project_root.canonicalize().ok()?;
    let path = resolve_path(&importer.parent()?.join(specifier), 40)?;
    path.starts_with(root).then_some(path)
}

fn resolve_path(path: &Path, links_left: u8) -> Option<PathBuf> {
    match path.canonicalize() {
        Ok(path) => return Some(path),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(_) => return None,
    }

    // Walk the existing prefix, including any dangling links, before admitting
    // a path for a file that may still be unsaved.
    let mut resolved = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Prefix(_) | Component::RootDir => resolved.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                resolved.pop();
            }
            Component::Normal(name) => {
                resolved.push(name);
                match resolved.canonicalize() {
                    Ok(path) => resolved = path,
                    Err(error) if error.kind() == ErrorKind::NotFound => {
                        match fs::read_link(&resolved) {
                            Ok(target) => {
                                resolved.pop();
                                resolved = resolve_path(
                                    &resolved.join(target),
                                    links_left.checked_sub(1)?,
                                )?;
                            }
                            Err(error) if error.kind() == ErrorKind::NotFound => {}
                            Err(_) => return None,
                        }
                    }
                    Err(_) => return None,
                }
            }
        }
    }
    Some(resolved)
}
