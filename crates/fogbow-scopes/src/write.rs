//! Preserve JSONC comments and untouched scopes by editing source ranges.
use std::{fs, io, ops::Range, path::Path};

use fogbow_project::{
    atomic,
    jsonc::{self, Ranged},
    legacy::{check_config_write, config_file},
};

use crate::{
    Scope, ScopeFile, ScopesError,
    config::{
        CONFIG_PATH, MAX_CONFIG_BYTES, config_label, configuration_path, parse_scopes, read_source,
    },
};

/// Keep original indices in order. Omit removed scopes and append new ones.
pub fn save_scopes(
    root: &Path,
    loaded: &ScopeFile,
    scopes: &[(Option<usize>, Scope)],
) -> Result<ScopeFile, ScopesError> {
    let io_error = ScopesError::Io;
    let root = root.canonicalize().map_err(io_error)?;
    let lock = fs::File::open(&root).map_err(io_error)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            return Err(io_error(io::Error::other(
                "Scopes configuration is busy. Try Apply again.",
            )));
        }
        Err(fs::TryLockError::Error(error)) => return Err(io_error(error)),
    }
    let destination = root.join(CONFIG_PATH);
    let path = configuration_path(&root, &destination)?;
    let label = config_label(&root, &loaded.path);
    let source = edit(loaded, scopes, &label).map_err(io_error)?;
    if source.len() > MAX_CONFIG_BYTES {
        return Err(io_error(io::Error::other(
            "Scopes configuration is too large (maximum 1 MiB)",
        )));
    }
    let parsed = parse_scopes(CONFIG_PATH, &source).map_err(ScopesError::Config)?;
    if !parsed
        .iter()
        .map(|entry| &entry.scope)
        .eq(scopes.iter().map(|(_, scope)| scope))
    {
        return Err(io_error(io::Error::other("Could not preserve scopes")));
    }
    let current = config_file(&root, CONFIG_PATH);
    if current != loaded.path
        || read_source(&configuration_path(&root, &current)?)? != loaded.source
    {
        return Err(io_error(io::Error::other(format!(
            "{label} changed on disk. Reopen Settings to load scopes again."
        ))));
    }
    if current != destination || loaded.source.as_deref() != Some(&source) {
        let parent = path.parent().expect("scopes configuration directory");
        check_config_write(&root, parent).map_err(io_error)?;
        fs::create_dir_all(parent).map_err(io_error)?;
        atomic::write(&path, source.as_bytes()).map_err(io_error)?;
    }
    Ok(ScopeFile {
        path: destination,
        source: Some(source),
        scopes: parsed,
    })
}

type Patch = (Range<usize>, String);

fn edit(loaded: &ScopeFile, scopes: &[(Option<usize>, Scope)], file: &str) -> io::Result<String> {
    let source = loaded
        .source
        .as_deref()
        .unwrap_or("{\n  \"scopes\": [\n  ]\n}\n");
    let ast = jsonc::parse(file, source).expect("loaded scopes file");
    let array = ast.as_object().unwrap().properties[0]
        .value
        .as_array()
        .unwrap();
    let end = array.end() - 1;
    let mut patches = Vec::new();
    let mut retained = vec![false; array.elements.len()];
    let mut additions = Vec::new();
    let mut previous = None;
    for (index, scope) in scopes {
        match *index {
            Some(index)
                if index < array.elements.len()
                    && previous.is_none_or(|prior| prior < index)
                    && additions.is_empty() =>
            {
                previous = Some(index);
                retained[index] = true;
                let before = &loaded.scopes[index].scope;
                if scope != before {
                    edit_scope(&array.elements[index], before, scope, &mut patches);
                }
            }
            None => additions.push(format!(
                "{{ \"name\": {}, \"pattern\": {} }}",
                quoted(&scope.name),
                quoted(&scope.pattern),
            )),
            Some(_) => return Err(io::Error::other("Invalid scope order")),
        }
    }
    let mut last = None;
    for (index, node) in array.elements.iter().enumerate() {
        let next = array.elements.get(index + 1).map_or(end, Ranged::start);
        let comma = comma(source, node.end()..next);
        if retained[index] {
            last = Some((node.end(), comma));
        } else {
            patches.push((node.start()..node.end(), String::new()));
            if let Some(comma) = comma {
                patches.push((comma..comma + 1, String::new()));
            }
        }
    }
    if !additions.is_empty() {
        if let Some((last_end, None)) = last {
            patches.push((last_end..last_end, ",".into()));
        }
        let trailing = if last.is_some_and(|(_, comma)| comma.is_some()) {
            ","
        } else {
            ""
        };
        let addition = if source[array.start()..end].contains(['\n', '\r']) {
            let closing_indent = line_indent(source, end);
            let parent_indent = closing_indent.unwrap_or("");
            let step = if parent_indent.contains('\t') {
                "\t"
            } else {
                "  "
            };
            let indent = array
                .elements
                .iter()
                .find_map(|node| line_indent(source, node.start()))
                .map_or_else(|| format!("{parent_indent}{step}"), str::to_owned);
            let newline = if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            };
            let body = additions.join(&format!(",{newline}{indent}"));
            let at = end - parent_indent.len();
            let leading = if closing_indent.is_some() {
                ""
            } else {
                newline
            };
            (
                at..at,
                format!("{leading}{indent}{body}{trailing}{newline}"),
            )
        } else {
            let leading = if last.is_some() { " " } else { "" };
            (
                end..end,
                format!("{leading}{}{trailing}", additions.join(", ")),
            )
        };
        patches.push(addition);
    }
    patches.sort_by_key(|(range, _)| (range.start, range.end));
    let mut result = String::with_capacity(source.len());
    let mut cursor = 0;
    for (range, replacement) in patches {
        result.push_str(&source[cursor..range.start]);
        result.push_str(&replacement);
        cursor = range.end;
    }
    result.push_str(&source[cursor..]);
    Ok(result)
}

fn edit_scope(node: &jsonc::Value<'_>, before: &Scope, after: &Scope, patches: &mut Vec<Patch>) {
    for field in &node.as_object().unwrap().properties {
        let (previous, next) = match field.name.as_str() {
            "name" => (&before.name, &after.name),
            "pattern" => (&before.pattern, &after.pattern),
            _ => unreachable!("validated scope field"),
        };
        if previous != next {
            let range = field.value.start()..field.value.end();
            patches.push((range, quoted(next)));
        }
    }
}

fn quoted(value: &str) -> String {
    serde_json::to_string(value).expect("serialize a scope string")
}

fn line_indent(source: &str, at: usize) -> Option<&str> {
    let line = source[..at].rsplit(['\n', '\r']).next().unwrap_or("");
    line.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t'))
        .then_some(line)
}

// Only whitespace, comments and a separator can occur between array elements.
fn comma(source: &str, range: Range<usize>) -> Option<usize> {
    let mut offset = range.start;
    while offset < range.end {
        let rest = &source[offset..range.end];
        if rest.starts_with(',') {
            return Some(offset);
        }
        offset += if let Some(comment) = rest.strip_prefix("//") {
            2 + comment.find(['\r', '\n']).unwrap_or(comment.len())
        } else if let Some(comment) = rest.strip_prefix("/*") {
            4 + comment.find("*/").expect("validated comment")
        } else {
            rest.chars().next().unwrap().len_utf8()
        };
    }
    None
}
