//! Prepare JSX extraction from one source snapshot and build a workspace edit.
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::Path,
};

use tempest_syntax::{SyntaxState, TreeSnapshot, language_for_path, react, scope};
use tempest_text::{Buffer, Change};

use super::{
    change_signature::identifier,
    generate::{hover_signatures, hover_type},
    lsp::HoverAnswer,
    refactor::{EditPlan, PlanError, Sources, resolve_byte_files_with},
};

pub const TITLE: &str = "Extract Component";

pub fn jsx_path(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("tsx" | "jsx")
    )
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Kind {
    #[default]
    Functional,
    Class,
}

#[derive(Clone, Debug)]
pub struct Prop {
    pub name: String,
    pub hover: usize,
    source_name: String,
    expression: String,
    rewrites: Vec<(Range<usize>, String)>,
}

#[derive(Debug)]
pub struct Extraction {
    pub props: Vec<Prop>,
    syntax: react::Extraction,
    occupied: HashSet<String>,
    typescript: bool,
}

impl Extraction {
    pub fn prepare(
        path: &Path,
        tree: &TreeSnapshot,
        before: &Buffer,
        selection: Range<usize>,
    ) -> Result<Self, String> {
        if !jsx_path(path) {
            return Err("Extract Component requires a TSX or JSX file.".into());
        }
        let syntax = react::extraction(tree, before, selection).map_err(|reasons| {
            reasons
                .into_iter()
                .map(|reason| reason.0)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        let mut allocated = scope::declared_names(tree, before, &syntax.selection.range)
            .into_iter()
            .chain(
                syntax
                    .dependencies
                    .iter()
                    .map(|reference| reference.name.clone()),
            )
            .collect::<HashSet<_>>();
        let module = tempest_syntax::top_level::scan(tree, before);
        let occupied = scope::declared_names(tree, before, &syntax.enclosing)
            .into_iter()
            .chain(module.declarations.into_iter().map(|decl| decl.name))
            .chain(module.imports.into_iter().map(|binding| binding.name))
            .chain(
                syntax
                    .dependencies
                    .iter()
                    .map(|reference| reference.name.clone()),
            )
            .collect::<HashSet<_>>();
        // Prefer keeping names of direct identifiers. A flattened member may share one of
        // those names or shadow a declaration inside the selected JSX.
        let direct = syntax
            .captures
            .iter()
            .filter(|capture| !capture.member && capture.name != "key")
            .map(|capture| capture.name.as_str())
            .collect::<HashSet<_>>();
        let mut groups: Vec<(String, Vec<&react::Capture>)> = Vec::new();
        let mut indices = HashMap::new();
        for capture in &syntax.captures {
            let expression = before
                .slice(capture.expression.clone())
                .unwrap()
                .to_string();
            let index = *indices.entry(expression.clone()).or_insert_with(|| {
                groups.push((expression, Vec::new()));
                groups.len() - 1
            });
            groups[index].1.push(capture);
        }
        let props = groups
            .into_iter()
            .map(|(expression, captures)| {
                let first = captures[0];
                let name = if !first.member && first.name != "key" {
                    first.name.clone()
                } else {
                    let base = match first.name.as_str() {
                        "key" => "itemKey".into(),
                        name if !identifier(name, false) => format!("{name}Value"),
                        name => name.to_owned(),
                    };
                    let base = if captures.iter().any(|capture| capture.tag) {
                        let mut chars = base.chars();
                        let first = chars.next().unwrap();
                        if first.is_uppercase() {
                            base
                        } else {
                            format!("{}{}", first.to_uppercase(), chars.as_str())
                        }
                    } else {
                        base
                    };
                    let name = fresh_name(&base, |name| {
                        allocated.contains(name) || direct.contains(name)
                    });
                    allocated.insert(name.clone());
                    name
                };
                let rewrites = captures
                    .iter()
                    .flat_map(|capture| {
                        let replacement = if capture.shorthand && name != capture.name {
                            format!("{}: {name}", capture.name)
                        } else {
                            name.clone()
                        };
                        capture
                            .rewrites
                            .iter()
                            .cloned()
                            .map(move |range| (range, replacement.clone()))
                    })
                    .collect();
                Prop {
                    name,
                    hover: first.hover.start,
                    source_name: first.name.clone(),
                    expression,
                    rewrites,
                }
            })
            .collect();
        Ok(Self {
            props,
            syntax,
            occupied,
            typescript: path.extension().is_some_and(|ext| ext == "tsx"),
        })
    }

    pub fn validate_name(&self, name: &str) -> Result<(), String> {
        if !name.chars().next().is_some_and(char::is_uppercase) || !identifier(name, false) {
            return Err("Enter a PascalCase component name.".into());
        }
        if self.occupied.contains(name) {
            return Err(format!("The name {name} is already used in this file."));
        }
        Ok(())
    }

    pub fn typescript(&self) -> bool {
        self.typescript
    }

    pub fn infer_type(&self, prop: &Prop, answer: &HoverAnswer) -> Option<String> {
        hover_type(answer, &prop.source_name)
            .filter(|annotation| parses_type(annotation))
            .or_else(|| {
                hover_signatures(answer).find_map(|signature| {
                    let annotation = top_level_annotation(signature)?;
                    parses_type(annotation).then(|| annotation.to_owned())
                })
            })
    }

    pub fn plan(
        &self,
        path: &Path,
        version: u64,
        name: &str,
        kind: Kind,
        types: &HashMap<usize, String>,
        sources: &Sources,
        root: &Path,
    ) -> Result<EditPlan, String> {
        self.validate_name(name)?;
        let mut plan = resolve_byte_files_with(
            [(path.to_owned(), Some(version))],
            Vec::new(),
            sources,
            root,
            |path, before| {
                self.changes(before, name, kind, types)
                    .ok_or_else(|| PlanError::InvalidRange(path.to_owned()))
            },
        )
        .map_err(|error| error.to_string())?;
        plan.label = TITLE.into();
        Ok(plan)
    }

    fn changes(
        &self,
        before: &Buffer,
        name: &str,
        kind: Kind,
        types: &HashMap<usize, String>,
    ) -> Option<Vec<Change>> {
        let parent = fresh_name("ReactComponent", |alias| {
            alias == name
                || self.occupied.contains(alias)
                || self.props.iter().any(|prop| prop.name == alias)
        });
        let (replacement, definition) = self.render(before, name, kind, types, &parent)?;
        let prefix = if kind == Kind::Class {
            format!("import {{ Component as {parent} }} from \"react\";\n\n")
        } else {
            String::new()
        };
        let insertion = self.syntax.insert_before;
        Some(vec![
            Change::new(insertion..insertion, format!("{prefix}{definition}\n\n")),
            Change::new(self.syntax.selection.range.clone(), replacement),
        ])
    }

    fn render(
        &self,
        before: &Buffer,
        name: &str,
        kind: Kind,
        types: &HashMap<usize, String>,
        parent: &str,
    ) -> Option<(String, String)> {
        let selection = &self.syntax.selection;
        let mut jsx = before.slice(selection.range.clone()).ok()?.to_string();
        let mut edits = self
            .props
            .iter()
            .flat_map(|prop| {
                prop.rewrites
                    .iter()
                    .map(|(range, name)| (range.clone(), name.as_str()))
            })
            .collect::<Vec<_>>();
        let mut replacement = format!("<{name}");
        if let Some(key) = &selection.key {
            replacement.push(' ');
            replacement.push_str(&before.slice(key.clone()).ok()?.to_string());
            let offset = key.start - selection.range.start;
            let start = selection.range.start + jsx[..offset].trim_end_matches([' ', '\t']).len();
            edits.push((start..key.end, ""));
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, text) in edits {
            jsx.replace_range(
                range.start - selection.range.start..range.end - selection.range.start,
                text,
            );
        }
        if selection.fragment_needed {
            jsx = format!("<>{jsx}</>");
        }
        let mut bindings = Vec::new();
        let mut annotations = Vec::new();
        for prop in &self.props {
            replacement.push_str(&format!(" {}={{{}}}", prop.name, prop.expression));
            bindings.push(prop.name.as_str());
            if self.typescript {
                let annotation = types.get(&prop.hover).map_or("any", String::as_str);
                annotations.push(format!("{}: {annotation};", prop.name));
            }
        }
        replacement.push_str(" />");
        let binding = format!("{{ {} }}", bindings.join(", "));
        let annotation = format!("{{ {} }}", annotations.join(" "));
        let definition = match kind {
            Kind::Functional => {
                let parameter = match (self.props.is_empty(), self.typescript) {
                    (true, _) => String::new(),
                    (false, true) => format!("{binding}: {annotation}"),
                    (false, false) => binding,
                };
                format!("function {name}({parameter}) {{\n  return ({jsx});\n}}")
            }
            Kind::Class => {
                let generics = if self.typescript && !self.props.is_empty() {
                    format!("<{annotation}>")
                } else {
                    String::new()
                };
                let bind = if self.props.is_empty() {
                    String::new()
                } else {
                    format!("    const {binding} = this.props;\n")
                };
                format!(
                    "class {name} extends {parent}{generics} {{\n  render() {{\n{bind}    return ({jsx});\n  }}\n}}"
                )
            }
        };
        Some((replacement, definition))
    }
}

fn fresh_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(base) {
        return base.to_owned();
    }
    (2..)
        .map(|suffix| format!("{base}{suffix}"))
        .find(|candidate| !taken(candidate))
        .expect("a fresh identifier")
}

fn top_level_annotation(signature: &str) -> Option<&str> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in signature.char_indices() {
        if let Some(end) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == end {
                quote = None;
            }
            continue;
        }
        match ch {
            '\'' | '"' | '\x60' => quote = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            ':' if depth == 0 => return Some(signature[index + 1..].trim()),
            _ => {}
        }
    }
    None
}

fn parses_type(annotation: &str) -> bool {
    if annotation.is_empty() || annotation.contains('…') {
        return false;
    }
    let source = Buffer::new(&format!("type Parsed = {annotation};"));
    let Ok(syntax) = SyntaxState::new(language_for_path(Path::new("type.ts")).unwrap(), &source)
    else {
        return false;
    };
    let root = syntax.tree().root_node();
    !root.has_error()
        && root.named_child_count() == 1
        && root.named_child(0).is_some_and(|alias| {
            alias.child_by_field_name("value").is_some_and(|ty| {
                ty.start_byte() == "type Parsed = ".len() && ty.end_byte() + 1 == source.len_bytes()
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_lsp::hover::{Markup, MarkupKind};

    fn prepared(path: &Path, source: &str, selection: &str) -> (Buffer, Extraction) {
        let before = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path(path).unwrap(), &before)
            .unwrap()
            .snapshot();
        let start = source.find(selection).unwrap();
        let extraction =
            Extraction::prepare(path, &tree, &before, start..start + selection.len()).unwrap();
        (before, extraction)
    }

    #[test]
    fn hover_types_use_top_level_colons_and_reject_truncated_or_invalid_display() {
        let (_, extraction) = prepared(
            Path::new("view.tsx"),
            "function View(props: { score: number }) { return <b>{props.score}</b> }",
            "<b>{props.score}</b>",
        );
        let prop = &extraction.props[0];
        let infer = |signature: &str| {
            extraction.infer_type(
                prop,
                &HoverAnswer {
                    contents: vec![Markup {
                        kind: MarkupKind::PlainText,
                        text: signature.into(),
                    }],
                    range: None,
                },
            )
        };
        assert_eq!(
            infer("(property) { score: number; }.score: number"),
            Some("number".into())
        );
        assert_eq!(
            infer("const score: (x: number) => { result: string }"),
            Some("(x: number) => { result: string }".into())
        );
        assert_eq!(infer("(property) score: string | … 18 more …"), None);
        assert_eq!(infer("(property) score: { without: }"), None);
        assert_eq!(
            infer("(property) score: number; type Wrong = boolean"),
            None
        );
    }

    #[test]
    fn jsx_key_stays_on_replacement_and_class_props_are_untyped() {
        let (before, extraction) = prepared(
            Path::new("view.jsx"),
            "class View extends Component { action = () => {}; render() {\
            return <b key={this.props.id} onClick={this.action}>{this.state.counter}</b>; } }",
            "<b key={this.props.id} onClick={this.action}>{this.state.counter}</b>",
        );
        let (replacement, component) = extraction
            .render(
                &before,
                "ButtonLabel",
                Kind::Class,
                &HashMap::new(),
                "ReactComponent",
            )
            .unwrap();
        assert_eq!(
            replacement,
            "<ButtonLabel key={this.props.id} action={this.action} counter={this.state.counter} />"
        );
        assert!(component.contains("const { action, counter } = this.props;"));
        assert!(component.contains("<b onClick={action}>{counter}</b>"));
        assert!(!component.contains("key"));
        assert!(!component.contains(": any"));
    }

    #[test]
    fn flattening_members_avoids_collisions_and_rewrites_matching_jsx_tags() {
        let (before, extraction) = prepared(
            Path::new("view.tsx"),
            "function View(props: Props) { const title = 'x';\
                return <props.Badge>{title}{props.title}{props.key}</props.Badge>; }",
            "<props.Badge>{title}{props.title}{props.key}</props.Badge>",
        );
        let (replacement, component) = extraction
            .render(
                &before,
                "Label",
                Kind::Functional,
                &HashMap::new(),
                "ReactComponent",
            )
            .unwrap();
        assert_eq!(
            replacement,
            "<Label Badge={props.Badge} title={title} title2={props.title} itemKey={props.key} />"
        );
        assert!(
            component.contains("<Badge>{title}{title2}{itemKey}</Badge>"),
            "{component}"
        );
        assert!(component.contains("itemKey: any;"));
    }
}
