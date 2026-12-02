//! Prepare JSX extraction from one source snapshot and build a workspace edit.
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Range,
    path::Path,
};

use tempest_syntax::{SyntaxState, TreeSnapshot, language_for_path, react, scope};
use tempest_text::{Buffer, Change};

use super::{
    change_signature::{identifier, project_script},
    generate::{hover_signatures, hover_type},
    lsp::{HoverAnswer, UsageTarget, workspace_edit_offsets},
    move_symbol::parse,
    refactor::{Conflict, EditPlan, Sources, resolve_byte_files_with},
};

mod file;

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
    local_types: Vec<String>,
}

pub struct Options<'a> {
    pub name: &'a str,
    pub kind: Kind,
    pub destination: Option<&'a str>,
    pub types: &'a HashMap<usize, String>,
    pub trusted: bool,
}

#[derive(Debug)]
pub struct Extraction {
    pub props: Vec<Prop>,
    syntax: react::Extraction,
    tree: TreeSnapshot,
    occupied: HashSet<String>,
    typescript: bool,
    dependencies: file::Dependencies,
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
                    let base = match first.name.trim_start_matches('#') {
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
                    local_types: scope::local_type_names_at(tree, before, first.hover.start),
                }
            })
            .collect();
        Ok(Self {
            props,
            dependencies: file::Dependencies::read(tree, before, &syntax),
            syntax,
            tree: tree.clone(),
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
                let (head, annotation) = top_level_annotation(hover_signatures(answer).next()?)?;
                let function = head
                    .strip_prefix("(method) ")
                    .or_else(|| head.strip_prefix("function "))
                    .or_else(|| head.strip_prefix("(alias) function "));
                let annotation = if let Some(function) = function {
                    let parameters = &function[function.find(['<', '('])?..];
                    format!("{parameters} => {annotation}")
                } else {
                    annotation.to_owned()
                };
                parses_type(&annotation).then_some(annotation)
            })
    }

    pub fn plan(
        &self,
        path: &Path,
        version: u64,
        options: Options<'_>,
        sources: &Sources,
        root: &Path,
    ) -> Result<EditPlan, String> {
        let Options {
            name,
            kind,
            destination,
            types,
            trusted,
        } = options;
        self.validate_name(name)?;
        let before = sources
            .open_buffer(path, version)
            .ok_or("The open source snapshot is unavailable.")?;
        let (types, warnings) = self.types_at_destination(types, destination.is_some());
        let types = &types;
        let destination = destination
            .map(|value| {
                if let Some(reason) = self.dependencies.reason(types) {
                    return Err(reason);
                }
                Self::separate_path(root, path, value)
            })
            .transpose()?;
        let component_parent = self.react_parent(name);
        let import_edits = destination
            .as_ref()
            .map(|destination| self.dependencies.selection_imports(path, destination))
            .transpose()?
            .unwrap_or_default();
        let (replacement, definition) = self
            .render(before, name, kind, types, &component_parent, import_edits)
            .ok_or("The source selection changed.")?;
        let (creates, insertion) = if let Some(destination) = destination {
            let mut imports = self.dependencies.imports(path, &destination, types)?;
            imports.push_str(&class_import(kind, &component_parent));
            if !imports.is_empty() {
                imports.push('\n');
            }
            let specifier = self.dependencies.import_path(path, &destination)?;
            let import = file::import_binding(name, name, &specifier, false);
            (
                vec![(destination, format!("{imports}export {definition}\n"))],
                format!("{import}\n"),
            )
        } else {
            let mut prefix = class_import(kind, &component_parent);
            if !prefix.is_empty() {
                prefix.push('\n');
            }
            (Vec::new(), format!("{prefix}{definition}\n\n"))
        };
        let at = self.syntax.insert_before;
        let mut changes = vec![
            Change::new(at..at, insertion),
            Change::new(self.syntax.selection.range.clone(), replacement),
        ];
        if !creates.is_empty() {
            let compiler = tempest_resolve::compiler_options(root, path, trusted);
            let automatic = compiler.jsx.as_deref().is_some_and(|jsx| {
                jsx.eq_ignore_ascii_case("react-jsx") || jsx.eq_ignore_ascii_case("react-jsxdev")
            });
            // The replacement component tag still uses the project's JSX factories.
            let keep_bindings = if automatic {
                Vec::new()
            } else {
                [
                    Some(compiler.jsx_factory.as_deref().unwrap_or("React")),
                    compiler.jsx_fragment_factory.as_deref(),
                ]
                .into_iter()
                .flatten()
                .map(|factory| factory.split('.').next().unwrap().trim())
                .collect()
            };
            changes.extend(react::moved_import_removals(
                &self.tree,
                before,
                &self.syntax,
                &keep_bindings,
            ));
        }
        let mut plan = resolve_byte_files_with(
            [(path.to_owned(), Some(version))],
            creates,
            sources,
            root,
            |_, _| Ok(std::mem::take(&mut changes)),
        )
        .map_err(|error| error.to_string())?;
        plan.label = TITLE.into();
        plan.conflicts
            .extend(warnings.into_iter().map(|reason| Conflict {
                blocking: false,
                path: path.to_owned(),
                reason,
            }));
        Ok(plan)
    }

    fn types_at_destination(
        &self,
        types: &HashMap<usize, String>,
        separate: bool,
    ) -> (HashMap<usize, String>, Vec<String>) {
        let mut usable = HashMap::new();
        let mut warnings = Vec::new();
        for prop in &self.props {
            let Some(annotation) = types.get(&prop.hover) else {
                continue;
            };
            let unavailable = annotation_names(annotation).into_iter().find(|name| {
                prop.local_types.contains(name) || !self.dependencies.type_in_scope(name, separate)
            });
            if let Some(name) = unavailable {
                warnings.push(format!(
                    "Using any for prop {} because type name {name} is unavailable in the extracted component.",
                    prop.name
                ));
            } else {
                usable.insert(prop.hover, annotation.clone());
            }
        }
        (usable, warnings)
    }

    fn react_parent(&self, name: &str) -> String {
        fresh_name("ReactComponent", |alias| {
            alias == name
                || self.occupied.contains(alias)
                || self.props.iter().any(|prop| prop.name == alias)
        })
    }

    fn render(
        &self,
        before: &Buffer,
        name: &str,
        kind: Kind,
        types: &HashMap<usize, String>,
        parent: &str,
        mut edits: Vec<(Range<usize>, String)>,
    ) -> Option<(String, String)> {
        let selection = &self.syntax.selection;
        let mut jsx = before.slice(selection.range.clone()).ok()?.to_string();
        edits.extend(
            self.props
                .iter()
                .flat_map(|prop| prop.rewrites.iter().cloned()),
        );
        let mut replacement = format!("<{name}");
        if let Some(key) = &selection.key {
            replacement.push(' ');
            replacement.push_str(&before.slice(key.clone()).ok()?.to_string());
            let offset = key.start - selection.range.start;
            let start = selection.range.start + jsx[..offset].trim_end_matches([' ', '\t']).len();
            edits.push((start..key.end, String::new()));
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        for (range, text) in edits {
            jsx.replace_range(
                range.start - selection.range.start..range.end - selection.range.start,
                &text,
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

fn class_import(kind: Kind, parent: &str) -> String {
    if kind == Kind::Class {
        file::import_binding("Component", parent, "react", false)
    } else {
        String::new()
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

fn top_level_annotation(signature: &str) -> Option<(&str, &str)> {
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
            ':' if depth == 0 => return Some((&signature[..index], signature[index + 1..].trim())),
            _ => {}
        }
    }
    None
}

fn parses_type(annotation: &str) -> bool {
    parsed_type(annotation).is_some()
}

fn parsed_type(annotation: &str) -> Option<(SyntaxState, Buffer)> {
    if annotation.is_empty() || annotation.contains('…') {
        return None;
    }
    let source = Buffer::new(&format!("type Parsed = {annotation};"));
    let Ok(syntax) = SyntaxState::new(language_for_path(Path::new("type.ts")).unwrap(), &source)
    else {
        return None;
    };
    let root = syntax.tree().root_node();
    (!root.has_error()
        && root.named_child_count() == 1
        && root.named_child(0).is_some_and(|alias| {
            alias.child_by_field_name("value").is_some_and(|ty| {
                ty.start_byte() == "type Parsed = ".len() && ty.end_byte() + 1 == source.len_bytes()
            })
        }))
    .then_some((syntax, source))
}

fn annotation_names(annotation: &str) -> Vec<String> {
    let Some((syntax, source)) = parsed_type(annotation) else {
        return Vec::new();
    };
    let range = "type Parsed = ".len()..source.len_bytes() - 1;
    scope::free_type_identifiers(&syntax.snapshot(), &source, range)
        .into_iter()
        .map(|reference| reference.name)
        .collect()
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
    fn extracted_prop_types_keep_globals_and_library_names() {
        let (_, extraction) = prepared(
            Path::new("view.tsx"),
            "import type * as React from 'react'; \
             function View(date: Date, onClick: (event: React.MouseEvent<HTMLButtonElement, MouseEvent>) => void) { \
             return <button onClick={onClick}>{String(date)}</button>; }",
            "<button onClick={onClick}>{String(date)}</button>",
        );
        let types = extraction
            .props
            .iter()
            .map(|prop| {
                let ty = match prop.name.as_str() {
                    "date" => "Date",
                    "onClick" => "(event: React.MouseEvent<HTMLButtonElement, MouseEvent>) => void",
                    name => panic!("unexpected prop {name}"),
                };
                (prop.hover, ty.to_owned())
            })
            .collect::<HashMap<_, _>>();
        assert_eq!(types.len(), 2);
        for separate in [false, true] {
            let (usable, warnings) = extraction.types_at_destination(&types, separate);
            assert_eq!(usable, types, "{warnings:?}");
            assert!(warnings.is_empty(), "{warnings:?}");
        }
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
        assert_eq!(
            infer("function score<T>(value: T): T"),
            Some("<T>(value: T) => T".into())
        );
        assert_eq!(
            infer("(method) Score.total(value: number): void"),
            Some("(value: number) => void".into())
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
                Vec::new(),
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
                Vec::new(),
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

    #[test]
    fn to_class_refuses_references_that_predate_a_new_open_caller() {
        use crate::state::documents::Documents;
        use tempest_lsp::{
            lifecycle::Encoding,
            sync::{Position, Range},
        };
        use tempest_project::{DocumentKey, open_file};
        use tempest_text::{EditKind, SelectionSet, Transaction};

        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let view = root.join("view.tsx");
        let caller = root.join("caller.ts");
        let source = "export function View() { return <span />; }\n";
        let mut documents = Documents::default();
        let mut open = |path: &Path, text| {
            std::fs::write(path, text).unwrap();
            let id = documents.request_open(path.to_owned(), None).unwrap().id;
            documents.complete_open(id, Ok(open_file(path).unwrap()));
            id
        };
        let view_id = open(&view, source);
        let caller_id = open(&caller, "export const other = 1;\n");
        let sources = Sources::capture(&documents, |_| None);
        let before = sources.versions();
        let byte = source.find("View").unwrap();
        let prepare = || {
            Conversion::ToClass
                .prepare(
                    &view,
                    sources.open_version(&view).unwrap(),
                    byte,
                    &sources,
                    &root,
                )
                .unwrap()
        };
        let references = vec![UsageTarget {
            key: DocumentKey::new(&view).unwrap(),
            range: Range {
                start: Position {
                    line: 0,
                    character: byte,
                },
                end: Position {
                    line: 0,
                    character: byte + 4,
                },
            },
            encoding: Encoding::Utf16,
        }];
        assert!(
            prepare()
                .finish(Some((references.clone(), &sources)))
                .is_ok()
        );

        let caller = documents.get_mut(caller_id).unwrap();
        let replacement = "import { View } from './view';\nView();\n";
        let transaction = Transaction::new(
            vec![Change::new(
                0..caller.buffer.as_ref().unwrap().len_bytes(),
                replacement,
            )],
            caller.selections.clone(),
            SelectionSet::caret(replacement.len()),
        );
        caller
            .apply(&transaction, EditKind::Isolated, std::time::Duration::ZERO)
            .unwrap();
        assert_eq!(
            documents.get(view_id).unwrap().version,
            sources.open_version(&view).unwrap()
        );
        let current = Sources::capture(&documents, |_| None).at_request(&before, None);
        let reason = prepare().finish(Some((references, &current))).unwrap_err();
        assert!(
            reason.contains("files changed while checking; try again"),
            "{reason}"
        );
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Conversion {
    ToFunction,
    ToClass,
}

pub struct PreparedConversion {
    plan: EditPlan,
    bindings: Vec<Range<usize>>,
    source: std::path::PathBuf,
    root: std::path::PathBuf,
}

pub(crate) const REFERENCES_UNAVAILABLE: &str =
    "TypeScript references are unavailable for this component.";

impl PreparedConversion {
    pub fn reference_bytes(&self) -> impl Iterator<Item = usize> + '_ {
        self.bindings.iter().map(|range| range.start)
    }

    pub fn finish(
        self,
        references: Option<(Vec<UsageTarget>, &Sources)>,
    ) -> Result<EditPlan, String> {
        if !self.bindings.is_empty() {
            let (references, sources) = references.ok_or(REFERENCES_UNAVAILABLE)?;
            check_component_uses(
                &self.source,
                &self.bindings,
                references,
                sources,
                &self.root,
            )?;
        }
        Ok(self.plan)
    }
}

fn check_component_uses(
    source: &Path,
    bindings: &[Range<usize>],
    references: Vec<UsageTarget>,
    sources: &Sources,
    root: &Path,
) -> Result<(), String> {
    if sources.stale_paths().any(super::move_symbol::is_script) {
        return Err("The files changed while checking; try again.".into());
    }
    let root = root.canonicalize().map_err(|_| REFERENCES_UNAVAILABLE)?;
    let mut files = BTreeMap::<_, Vec<_>>::new();
    for reference in references {
        if !project_script(reference.key.path(), &root) {
            return Err(format!(
                "Cannot check a component reference at {}.",
                reference_site(&root, &reference)
            ));
        }
        files
            .entry(reference.key.path().to_owned())
            .or_default()
            .push(reference);
    }
    let mut refusal = None;
    let checked = resolve_byte_files_with(
        files
            .keys()
            .map(|path| (path.clone(), sources.open_version(path))),
        Vec::new(),
        sources,
        &root,
        |path, buffer| {
            if refusal.is_some() {
                return Ok(Vec::new());
            }
            let tree = parse(path, buffer);
            // TypeScript strips the BOM from unopened files before returning locations.
            let bom = !sources.is_open(path)
                && buffer
                    .slice(0..3)
                    .is_ok_and(|prefix| prefix.to_string() == "\u{feff}");
            for reference in &files[path] {
                let mut range = reference.range;
                if bom {
                    for point in [&mut range.start, &mut range.end] {
                        if point.line == 0 {
                            point.character += match reference.encoding {
                                tempest_lsp::lifecycle::Encoding::Utf8 => 3,
                                tempest_lsp::lifecycle::Encoding::Utf16 => 1,
                            };
                        }
                    }
                }
                let usage =
                    workspace_edit_offsets(buffer, reference.encoding, std::iter::once(range))
                        .and_then(|mut ranges| ranges.pop())
                        .and_then(|range| {
                            if path == source && bindings.contains(&range) {
                                Some(react::ComponentUse::JsxOrModuleBinding)
                            } else {
                                react::component_use(tree.as_ref()?, range)
                            }
                        });
                let site = || reference_site(&root, reference);
                refusal = Some(match usage {
                    Some(react::ComponentUse::JsxOrModuleBinding) => continue,
                    Some(react::ComponentUse::DirectCall) => {
                        format!("The component is called directly at {}.", site())
                    }
                    Some(react::ComponentUse::Value) => {
                        format!("The component is used as a value at {}.", site())
                    }
                    None => format!("Cannot check a component reference at {}.", site()),
                });
                break;
            }
            Ok(Vec::new())
        },
    )
    .map_err(|_| "The source changed while checking TypeScript references.")?;
    if let Some(reason) = refusal {
        Err(reason)
    } else if checked.has_blocking_conflict() {
        Err("A file with component references could not be checked.".into())
    } else {
        Ok(())
    }
}

fn reference_site(root: &Path, reference: &UsageTarget) -> String {
    let path = reference.key.path();
    let relative = path
        .strip_prefix(root)
        .unwrap_or_else(|_| Path::new(path.file_name().unwrap_or_default()));
    format!("{}:{}", relative.display(), reference.range.start.line + 1)
}

impl Conversion {
    pub fn title(self) -> &'static str {
        match self {
            Self::ToFunction => "Convert to Function Component",
            Self::ToClass => "Convert to Class Component",
        }
    }

    pub fn plan(
        self,
        path: &Path,
        version: u64,
        byte: usize,
        sources: &Sources,
        root: &Path,
    ) -> Result<EditPlan, String> {
        self.prepare(path, version, byte, sources, root)?
            .finish(None)
    }

    pub fn prepare(
        self,
        path: &Path,
        version: u64,
        byte: usize,
        sources: &Sources,
        root: &Path,
    ) -> Result<PreparedConversion, String> {
        if !jsx_path(path) {
            return Err("Component conversion requires a TSX or JSX file.".into());
        }
        let before = sources
            .open_buffer(path, version)
            .ok_or("The open source snapshot is unavailable.")?;
        let syntax = SyntaxState::new(language_for_path(path).unwrap(), before)
            .map_err(|_| "The JSX syntax is unavailable.")?;
        let typed = path.extension().is_some_and(|extension| extension == "tsx");
        let (mut changes, bindings) = match self {
            Self::ToFunction => react::to_function(&syntax.snapshot(), before, byte, typed)
                .map(|changes| (changes, Vec::new())),
            Self::ToClass => react::to_class(&syntax.snapshot(), before, byte, typed)
                .map(|conversion| (conversion.changes, conversion.bindings)),
        }
        .map_err(|reasons| {
            reasons
                .into_iter()
                .map(|reason| reason.0)
                .collect::<Vec<_>>()
                .join("\n")
        })?;
        if matches!(self, Self::ToClass) && bindings.is_empty() {
            return Err("The component needs a name to check TypeScript references.".into());
        }
        let mut plan = resolve_byte_files_with(
            [(path.to_owned(), Some(version))],
            Vec::new(),
            sources,
            root,
            |_, _| Ok(std::mem::take(&mut changes)),
        )
        .map_err(|error| error.to_string())?;
        plan.label = self.title().into();
        Ok(PreparedConversion {
            plan,
            bindings,
            source: path.to_owned(),
            root: root.to_owned(),
        })
    }
}
