//! Edit JSONC by source range so unrelated rules and their comments stay in place.
use std::{
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
};

use fogbow_project::{
    TrustStore, atomic,
    jsonc::{self, Ranged},
    legacy::{check_config_write, config_file},
};

use crate::{
    Rule, WatchersError,
    config::{CONFIG_PATH, check_source_size, parse_rules, read_source},
    filter::Filter,
};

pub struct RuleFile {
    path: PathBuf,
    source: Option<String>,
    rules: Vec<Rule>,
}

impl RuleFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// Reading configuration for display never loads or executes a tool.
    pub fn load(root: &Path) -> Result<Self, WatchersError> {
        let relative = config_file(root, CONFIG_PATH);
        let path = relative.strip_prefix(root).unwrap_or(&relative).to_owned();
        let source = read_source(&relative)?;
        let rules = source
            .as_deref()
            .map_or_else(
                || Ok(Vec::new()),
                |source| parse_rules(&path.to_string_lossy(), source),
            )
            .map_err(WatchersError::Config)?;
        Ok(Self {
            path,
            source,
            rules: rules.into_iter().map(|entry| entry.rule).collect(),
        })
    }
}

/// Save rules in their original order, identified by their index in the loaded file.
/// Omitted originals are removed and entries with no original index are appended.
pub fn save_rules(
    root: &Path,
    trust: &TrustStore,
    loaded: &RuleFile,
    rules: &[(Option<usize>, Rule)],
) -> Result<RuleFile, WatchersError> {
    let io_error = WatchersError::Io;
    let root = root.canonicalize().map_err(io_error)?;
    let lock = fs::File::open(&root).map_err(io_error)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(fs::TryLockError::WouldBlock) => {
            return Err(io_error(io::Error::other(
                "Watcher configuration is busy. Try Apply again.",
            )));
        }
        Err(fs::TryLockError::Error(error)) => return Err(io_error(error)),
    }
    if !TrustStore::load(trust.directory()).is_trusted(&root) {
        return Err(WatchersError::Untrusted);
    }
    let path = root.join(CONFIG_PATH);
    let parent = path.parent().expect("watcher configuration directory");
    match parent.canonicalize() {
        Ok(directory) if !directory.starts_with(&root) => {
            return Err(io_error(io::Error::other(
                "Watcher configuration is outside the project",
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }
    let source = edit(loaded, rules).map_err(io_error)?;
    check_source_size(source.len())?;
    let expected: Vec<_> = rules.iter().map(|(_, rule)| rule.clone()).collect();
    let parsed = parse_rules(CONFIG_PATH, &source).map_err(WatchersError::Config)?;
    if !parsed.iter().map(|entry| &entry.rule).eq(&expected) {
        return Err(io_error(io::Error::other(
            "Could not preserve watcher rules",
        )));
    }
    let current = config_file(&root, CONFIG_PATH);
    if current != root.join(&loaded.path) || read_source(&current)? != loaded.source {
        return Err(io_error(io::Error::other(format!(
            "{} changed on disk. Reopen Settings to load it again.",
            loaded.path.display(),
        ))));
    }
    if current != path || loaded.source.as_deref() != Some(&source) {
        check_config_write(&root, parent).map_err(io_error)?;
        fs::create_dir_all(parent).map_err(io_error)?;
        atomic::write(&path, source.as_bytes()).map_err(io_error)?;
    }
    Ok(RuleFile {
        path: CONFIG_PATH.into(),
        source: Some(source),
        rules: expected,
    })
}

pub fn validate_output_filter(template: &str) -> Result<(), String> {
    Filter::new(template).map(|_| ())
}

fn edit(loaded: &RuleFile, rules: &[(Option<usize>, Rule)]) -> io::Result<String> {
    let source = loaded
        .source
        .as_deref()
        .unwrap_or("{\n  \"watchers\": [\n  ]\n}\n");
    let ast = jsonc::parse(&loaded.path.to_string_lossy(), source).expect("loaded watcher file");
    let array = ast
        .as_object()
        .unwrap()
        .properties
        .last()
        .unwrap()
        .value
        .as_array()
        .unwrap();
    let end = array.end() - 1;
    let layout = Layout::new(source, array.start(), end, &array.elements);
    let mut patches = Vec::new();
    let spans: Vec<_> = array.elements.iter().map(span).collect();
    let mut retained = vec![false; spans.len()];
    let mut additions = Vec::new();
    let mut last_index = None;
    for (index, rule) in rules {
        match *index {
            Some(index)
                if index < spans.len()
                    && last_index.is_none_or(|last| last < index)
                    && additions.is_empty() =>
            {
                last_index = Some(index);
                retained[index] = true;
                if rule != &loaded.rules[index] {
                    edit_rule(
                        source,
                        &array.elements[index],
                        &loaded.rules[index],
                        rule,
                        &layout,
                        &mut patches,
                    );
                }
            }
            None => additions.push(format_rule(rule, &layout)),
            Some(_) => return Err(io::Error::other("Invalid watcher rule order")),
        }
    }
    for (range, keep) in spans.iter().zip(&retained) {
        if !keep {
            patches.push((range.clone(), String::new()));
        }
    }
    edit_list(
        source,
        end,
        &spans,
        &retained,
        &additions,
        &layout,
        &mut patches,
    );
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

type Patch = (Range<usize>, String);

fn span(node: &impl Ranged) -> Range<usize> {
    node.start()..node.end()
}

fn fields(rule: &Rule) -> [(&'static str, Option<serde_json::Value>); 11] {
    use serde_json::json;
    [
        ("name", Some(json!(rule.name))),
        ("enabled", Some(json!(rule.enabled))),
        ("files", Some(json!(rule.files))),
        ("exclude", Some(json!(rule.exclude))),
        ("program", Some(json!(rule.program))),
        ("args", Some(json!(rule.args))),
        ("cwd", Some(json!(rule.cwd))),
        ("debounce_ms", Some(json!(rule.debounce_ms))),
        (
            "output_filter",
            rule.output_filter.as_ref().map(|filter| json!(filter)),
        ),
        ("output_paths", Some(json!(rule.output_paths))),
        ("auto_save", Some(json!(rule.auto_save))),
    ]
}

fn format_rule(rule: &Rule, layout: &Layout) -> String {
    let mut body = String::from("{");
    let field_indent = format!("{}{}", layout.indent, layout.step);
    let mut separator = "";
    for (key, value) in fields(rule)
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
    {
        body.push_str(&format!(
            "{separator}{}{}\"{key}\": {value}",
            layout.newline, field_indent
        ));
        separator = ",";
    }
    body.push_str(&format!("{}{}}}", layout.newline, layout.indent));
    body
}

fn edit_rule(
    source: &str,
    node: &jsonc::Value<'_>,
    before: &Rule,
    after: &Rule,
    rule_layout: &Layout,
    patches: &mut Vec<Patch>,
) {
    let properties = &node.as_object().unwrap().properties;
    let mut retained = vec![true; properties.len()];
    let mut additions = Vec::new();
    for ((key, previous), (_, next)) in fields(before).into_iter().zip(fields(after)) {
        if previous == next {
            continue;
        }
        let matches = || {
            properties
                .iter()
                .enumerate()
                .filter(|(_, property)| property.name.as_str() == key)
        };
        if let Some(value) = next {
            if let Some((_, property)) = matches().next_back() {
                edit_value(source, &property.value, value, patches);
            } else {
                additions.push(format!("\"{key}\": {value}"));
            }
        } else {
            for (index, property) in matches() {
                retained[index] = false;
                patches.push((span(&property.name), String::new()));
                let colon = punctuation(source, property.name.end()..property.value.start(), ':')
                    .expect("validated property colon");
                patches.push((colon..colon + 1, String::new()));
                patches.push((span(&property.value), String::new()));
            }
        }
    }
    let spans: Vec<_> = properties.iter().map(span).collect();
    let end = node.end() - 1;
    let mut layout = Layout::new(source, node.start(), end, properties);
    if layout.indent.is_empty() && !layout.newline.is_empty() {
        layout.indent = format!("{}{}", rule_layout.indent, rule_layout.step);
    }
    edit_list(source, end, &spans, &retained, &additions, &layout, patches);
}

fn edit_value(
    source: &str,
    before: &jsonc::Value<'_>,
    next: serde_json::Value,
    patches: &mut Vec<Patch>,
) {
    let (Some(array), Some(items)) = (before.as_array(), next.as_array()) else {
        patches.push((span(before), next.to_string()));
        return;
    };
    let end = array.end() - 1;
    let spans: Vec<_> = array.elements.iter().map(span).collect();
    for (element, item) in array.elements.iter().zip(items) {
        if element.as_string_lit().unwrap().value != item.as_str().unwrap() {
            patches.push((span(element), item.to_string()));
        }
    }
    let retained: Vec<_> = (0..spans.len()).map(|index| index < items.len()).collect();
    let additions: Vec<_> = items
        .iter()
        .skip(spans.len())
        .map(ToString::to_string)
        .collect();
    let layout = Layout::new(source, array.start(), end, &array.elements);
    for (range, keep) in spans.iter().zip(&retained) {
        if !keep {
            patches.push((range.clone(), String::new()));
        }
    }
    edit_list(source, end, &spans, &retained, &additions, &layout, patches);
}

// Remove the separators of deleted elements and append after the surviving comments.
fn edit_list(
    source: &str,
    end: usize,
    spans: &[Range<usize>],
    retained: &[bool],
    additions: &[String],
    layout: &Layout,
    patches: &mut Vec<Patch>,
) {
    let mut last = None;
    for (index, range) in spans.iter().enumerate() {
        let next = spans.get(index + 1).map_or(end, |next| next.start);
        let comma = punctuation(source, range.end..next, ',');
        if retained[index] {
            last = Some((range.end, comma));
        } else if let Some(comma) = comma {
            patches.push((comma..comma + 1, String::new()));
        }
    }
    if !additions.is_empty() {
        if let Some((last, None)) = last {
            patches.push((last..last, ",".into()));
        }
        let trailing = if last.is_some_and(|(_, comma)| comma.is_some()) {
            ","
        } else {
            ""
        };
        let separator = format!(",{}{}", layout.newline, layout.indent);
        let text = additions.join(&separator);
        if layout.newline.is_empty() {
            patches.push((
                end..end,
                format!("{}{text}{trailing}", if last.is_some() { " " } else { "" }),
            ));
        } else if let Some(indent) = line_indent(source, end) {
            let at = end - indent.len();
            patches.push((
                at..at,
                format!("{}{text}{trailing}{}", layout.indent, layout.newline),
            ));
        } else {
            patches.push((
                end..end,
                format!(
                    "{}{}{text}{trailing}{}",
                    layout.newline, layout.indent, layout.newline
                ),
            ));
        }
    }
}

// Gaps between nodes contain whitespace, comments and punctuation.
fn punctuation(source: &str, range: Range<usize>, needle: char) -> Option<usize> {
    let mut offset = range.start;
    while offset < range.end {
        let rest = &source[offset..range.end];
        if rest.starts_with(needle) {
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

struct Layout {
    newline: &'static str,
    indent: String,
    step: String,
}

fn line_indent(source: &str, at: usize) -> Option<&str> {
    let line = source[..at].rsplit(['\n', '\r']).next().unwrap_or("");
    line.bytes()
        .all(|byte| matches!(byte, b' ' | b'\t'))
        .then_some(line)
}

impl Layout {
    fn new(source: &str, start: usize, end: usize, nodes: &[impl Ranged]) -> Self {
        let parent = line_indent(source, end).unwrap_or("");
        let existing = nodes
            .iter()
            .find_map(|node| line_indent(source, node.start()));
        let step = existing
            .and_then(|indent| indent.strip_prefix(parent))
            .filter(|step| !step.is_empty())
            .unwrap_or(if existing.unwrap_or(parent).contains('\t') {
                "\t"
            } else {
                "  "
            });
        let multiline = source[start..end].contains(['\n', '\r']);
        Self {
            newline: if !multiline {
                ""
            } else if source.contains("\r\n") {
                "\r\n"
            } else {
                "\n"
            },
            indent: if multiline {
                existing.map_or_else(|| format!("{parent}{step}"), str::to_owned)
            } else {
                String::new()
            },
            step: if multiline {
                step.to_owned()
            } else {
                " ".into()
            },
        }
    }
}
