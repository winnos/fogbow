//! Read inherited signatures and generate forwarding methods.
mod dependencies;

use dependencies::{Imports, TypeArgument, merge};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    fs,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use tempest_lsp::lifecycle::Encoding;
use tempest_syntax::{
    SyntaxState, TreeSnapshot,
    class_shape::{
        ClassShape, Heritage, Member, MemberKind, NameKind, Parameter, Visibility, class_at,
        type_identifiers_at,
    },
    language_for_path,
};
use tempest_text::Buffer;

use super::{
    documents::{DocumentId, Documents},
    file_policy::FILE_THRESHOLDS,
    lsp::{Definition, Query},
};

pub const UNRESOLVED_BASE: &str = "Base class is computed or unresolved. Members cannot be listed";
const MAX_INHERITANCE_DEPTH: usize = 16;
type Substitutions = HashMap<String, TypeArgument>;

pub struct Source {
    pub path: PathBuf,
    pub buffer: Buffer,
    tree: TreeSnapshot,
    module: dependencies::Module,
    pub snapshot: Option<BaseSnapshot>,
}

pub struct OpenSource {
    pub buffer: Buffer,
    pub document: DocumentId,
    pub version: u64,
    pub modified: SystemTime,
}

#[derive(Clone)]
pub struct BaseSnapshot {
    path: PathBuf,
    stamp: DiskStamp,
    open: Option<(DocumentId, u64)>,
}

#[derive(Clone, PartialEq, Eq)]
struct DiskStamp {
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl DiskStamp {
    fn read(path: &Path) -> Option<Self> {
        let metadata = fs::symlink_metadata(path).ok()?;
        if !metadata.is_file() {
            return None;
        }
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self {
            modified: metadata.modified().ok()?,
            len: metadata.len(),
            #[cfg(unix)]
            identity: (metadata.dev(), metadata.ino()),
        })
    }
}

impl BaseSnapshot {
    pub fn current(&self, documents: &Documents) -> bool {
        if DiskStamp::read(&self.path).as_ref() != Some(&self.stamp) {
            return false;
        }
        let current = documents
            .tabs
            .iter()
            .find(|doc| !doc.is_diff() && doc.key().is_some_and(|key| key.path() == self.path));
        match self.open {
            Some(version) => current.is_some_and(|doc| (doc.id, doc.version) == version),
            None => current.is_none_or(|doc| !doc.dirty),
        }
    }
}

impl Source {
    pub fn parse(path: PathBuf, buffer: Buffer) -> Option<Self> {
        let language = language_for_path(&path)?;
        let tree = SyntaxState::new(language, &buffer).ok()?.snapshot();
        let is_module = tempest_syntax::top_level::is_module(&tree)
            || path.extension().is_some_and(|extension| {
                matches!(extension.to_str(), Some("mts" | "cts" | "mjs" | "cjs"))
            });
        Some(Self {
            path,
            buffer,
            tree,
            module: dependencies::Module::new(is_module),
            snapshot: None,
        })
    }

    pub fn declaration(&self, byte: usize) -> Option<ClassShape> {
        class_at(&self.tree, &self.buffer, byte)
    }

    fn text(&self, range: Range<usize>) -> String {
        self.buffer.slice(range).unwrap().to_string()
    }

    fn type_text(&self, range: Range<usize>, substitutions: &Substitutions) -> String {
        substitute(
            self,
            range.clone(),
            &type_identifiers_at(&self.tree, range),
            substitutions,
            Vec::new(),
        )
    }
}

pub struct Base {
    pub source: Arc<Source>,
    pub shape: ClassShape,
}

pub fn definition_query(source: &Source, heritage: &Heritage) -> Query {
    // For a qualified base, ask at the final name rather than at its namespace.
    let start = heritage.expression.start;
    let expression = source.text(heritage.expression.clone());
    let offset = expression
        .char_indices()
        .next_back()
        .map_or(0, |(offset, _)| offset);
    Query::OverrideDefinitions {
        path: source.path.clone(),
        position: Encoding::Utf16.position(&source.buffer, start + offset),
    }
}

pub fn read_definitions(
    definitions: Vec<Definition>,
    open: &HashMap<PathBuf, OpenSource>,
) -> Vec<Base> {
    let mut parsed = HashMap::<PathBuf, Option<Arc<Source>>>::new();
    definitions
        .into_iter()
        .filter_map(|definition| {
            let target = definition.target;
            let path = target.key.path();
            let source = parsed
                .entry(path.to_owned())
                .or_insert_with(|| {
                    let stamp = DiskStamp::read(path)?;
                    let (buffer, open) = if let Some(doc) = open.get(path) {
                        if doc.modified != stamp.modified {
                            return None;
                        }
                        (doc.buffer.snapshot(), Some((doc.document, doc.version)))
                    } else {
                        let opened = tempest_project::open_file_with_limit(
                            path,
                            FILE_THRESHOLDS.large_file_bytes,
                        )
                        .ok()?;
                        if opened.disk.key().path() != path
                            || opened.disk.known_mtime() != stamp.modified
                            || opened.size_bytes != stamp.len
                            || DiskStamp::read(path).as_ref() != Some(&stamp)
                        {
                            return None;
                        }
                        (opened.buffer, None)
                    };
                    let mut source = Source::parse(path.to_owned(), buffer)?;
                    source.snapshot = Some(BaseSnapshot {
                        path: path.to_owned(),
                        stamp,
                        open,
                    });
                    Some(Arc::new(source))
                })
                .as_ref()?;
            let shape =
                source.declaration(target.encoding.byte(&source.buffer, target.position))?;
            Some(Base {
                source: source.clone(),
                shape,
            })
        })
        .collect()
}

struct Level {
    base: Base,
    substitutions: Substitutions,
}

pub struct Override {
    pub name: String,
    pub reason: Option<String>,
    import_at: usize,
    imports: Imports,
    overloads: Vec<String>,
    implementation: String,
    forwarding: String,
}

impl Override {
    pub(crate) fn unresolved(&self) -> &[dependencies::Unresolved] {
        &self.imports.unresolved
    }

    pub fn write(&self, output: &mut String, indent: &str, body_indent: &str) {
        for overload in &self.overloads {
            writeln!(output, "{indent}{overload}").unwrap();
        }
        writeln!(output, "{indent}{} {{", self.implementation).unwrap();
        writeln!(output, "{body_indent}{}", self.forwarding).unwrap();
        write!(output, "{indent}}}").unwrap();
    }
}

pub(super) fn import_edit<'a>(
    methods: impl IntoIterator<Item = &'a Override>,
    buffer: &Buffer,
) -> Result<Option<tempest_text::Change>, String> {
    let mut imports = Imports::default();
    let mut at = 0;
    for method in methods {
        if let Some(reason) = &method.reason {
            return Err(reason.clone());
        }
        at = method.import_at;
        merge(&mut imports, &method.imports)?;
    }
    if imports.bindings.is_empty() {
        return Ok(None);
    }
    // A module may place another statement after its final import on the same line.
    let mut text = String::new();
    if at > 0 {
        text.push('\n');
    }
    for import in imports.bindings.into_values() {
        text.push_str(&import);
    }
    if at > 0
        && buffer
            .slice(at..at + 1)
            .is_ok_and(|next| next.to_string() == "\n")
    {
        text.pop();
    }
    Ok(Some(tempest_text::Change::new(at..at, text)))
}

pub async fn inherited_methods(
    root: Base,
    typescript: bool,
    no_implicit_override: bool,
    mut locate: impl AsyncFnMut(&Source, &Heritage) -> Result<Vec<Base>, String>,
) -> Result<Vec<Override>, String> {
    let derived = root.source.clone();
    let type_parameters = root
        .shape
        .type_parameters
        .iter()
        .map(|parameter| parameter.name.text.clone())
        .collect::<Vec<_>>();
    let mut context = dependencies::Context {
        derived: &derived,
        type_parameters: type_parameters.iter().map(String::as_str).collect(),
        nonrelative_bases: HashMap::new(),
    };
    let import_at = tempest_syntax::top_level::import_insertion(&derived.tree, &derived.buffer);
    let mut seen_names = root
        .shape
        .members
        .iter()
        .filter_map(|member| member.name.as_ref().map(|name| member_name(&name.text)))
        .collect::<HashSet<_>>();
    let mut visited = HashSet::from([(root.source.path.clone(), root.shape.range.start)]);
    let mut parents = vec![Level {
        base: root,
        substitutions: HashMap::new(),
    }];
    let mut candidates = Vec::new();
    for _ in 0..MAX_INHERITANCE_DEPTH {
        let mut levels = Vec::new();
        for parent in parents {
            for heritage in &parent.base.shape.extends {
                if heritage.computed {
                    return Err(UNRESOLVED_BASE.into());
                }
                let bases = locate(&parent.base.source, heritage).await?;
                if bases.is_empty() {
                    return Err(UNRESOLVED_BASE.into());
                }
                let args = heritage
                    .type_arguments
                    .iter()
                    .map(|range| {
                        type_argument(
                            &context,
                            &parent.base.source,
                            range.clone(),
                            &parent.substitutions,
                        )
                    })
                    .collect::<Vec<_>>();
                for base in bases {
                    context.record_base_import(&parent.base.source, heritage, &base.source);
                    if visited.insert((base.source.path.clone(), base.shape.range.start)) {
                        let mut substitutions = Substitutions::new();
                        for (index, parameter) in base.shape.type_parameters.iter().enumerate() {
                            let value = args.get(index).cloned().or_else(|| {
                                let default = parameter.default.clone()?;
                                Some(type_argument(
                                    &context,
                                    &base.source,
                                    default,
                                    &substitutions,
                                ))
                            });
                            if let Some(value) = value {
                                substitutions.insert(parameter.name.text.clone(), value);
                            }
                        }
                        levels.push(Level {
                            base,
                            substitutions,
                        });
                    }
                }
            }
        }
        if levels.is_empty() {
            break;
        }
        // Declarations merged at the same depth can contribute additional overloads.
        let mut groups = Vec::<(String, Vec<(&Level, &Member)>)>::new();
        for level in &levels {
            for member in &level.base.shape.members {
                let Some(name) = &member.name else { continue };
                if member.modifiers.is_static || name.kind == NameKind::Private {
                    continue;
                }
                let name = member_name(&name.text);
                if seen_names.contains(&name) {
                    continue;
                }
                if let Some((_, group)) = groups.iter_mut().find(|(key, _)| *key == name) {
                    group.push((level, member));
                } else {
                    groups.push((name, vec![(level, member)]));
                }
            }
        }
        for (name, group) in groups {
            seen_names.insert(name.clone());
            if group.iter().any(|(_, member)| {
                member.kind != MemberKind::Method
                    || member.modifiers.is_abstract
                    || member.modifiers.visibility == Some(Visibility::Private)
            }) {
                continue;
            }
            if let Some(mut member) =
                render(name, &group, typescript, no_implicit_override, &context)
            {
                member.import_at = import_at;
                candidates.push(member);
            }
        }
        parents = levels;
    }
    Ok(candidates)
}

fn type_argument(
    context: &dependencies::Context<'_>,
    source: &Source,
    range: Range<usize>,
    substitutions: &Substitutions,
) -> TypeArgument {
    let mut imports = Imports::default();
    let result = context.type_imports(source, range.clone(), substitutions, &[], &mut imports);
    TypeArgument {
        text: source.type_text(range, substitutions),
        imports: result.map(|()| imports),
    }
}

fn member_name(name: &str) -> String {
    name.trim_matches(['\'', '"']).to_owned()
}

fn render(
    name: String,
    group: &[(&Level, &Member)],
    typescript: bool,
    no_implicit_override: bool,
    context: &dependencies::Context<'_>,
) -> Option<Override> {
    let (level, implementation) = group
        .iter()
        .copied()
        .find(|(_, member)| member.body.is_some())
        .or_else(|| group.last().copied())?;
    let spelling = implementation.name.as_ref()?;
    let method = match spelling.kind {
        NameKind::Identifier => format!(".{}", spelling.text),
        _ if spelling.text.starts_with('[') => spelling.text.clone(),
        _ if spelling.text.starts_with(['\'', '"']) || spelling.text.parse::<f64>().is_ok() => {
            format!("[{}]", spelling.text)
        }
        _ => return None,
    };
    let mut used = implementation
        .parameters
        .iter()
        .filter_map(|parameter| parameter.name.as_ref().map(|name| name.text.clone()))
        .collect::<HashSet<_>>();
    let mut arguments = Vec::new();
    let mut bindings = Vec::new();
    for (index, parameter) in implementation.parameters.iter().enumerate() {
        let rest = if parameter.rest { "..." } else { "" };
        if let Some(name) = &parameter.name {
            if name.text != "this" {
                arguments.push(format!("{rest}{}", name.text));
            }
        } else {
            let mut name = format!("argument{}", index + 1);
            while !used.insert(name.clone()) {
                name.push('_');
            }
            let binding = format!("{rest}{name}");
            bindings.push((parameter.binding.clone(), binding.clone()));
            arguments.push(binding);
        }
    }
    let overloads = if typescript && group.len() > 1 {
        group
            .iter()
            .filter(|(_, member)| member.body.is_none())
            .map(|(level, member)| {
                format!(
                    "{};",
                    signature(level, member, no_implicit_override, Vec::new())
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let ambient_needs_widening = !overloads.is_empty()
        && implementation.body.is_none()
        && group.iter().any(|(part, overload)| {
            !accepts_parameters((level, implementation), (part, overload))
                || !covers_type(
                    annotation(level, &implementation.annotation).as_deref(),
                    annotation(part, &overload.annotation).as_deref(),
                )
        });
    let mut imports = Imports::default();
    let reason = if typescript {
        let copied_overloads = group
            .iter()
            .copied()
            .filter(|(_, member)| !overloads.is_empty() && member.body.is_none())
            .map(|(level, member)| (level, member, false));
        let copied_implementation =
            (!ambient_needs_widening).then_some((level, implementation, true));
        copied_overloads.chain(copied_implementation).find_map(
            |(level, part, replaces_bindings)| {
                let locals = part
                    .type_parameters
                    .iter()
                    .map(|parameter| parameter.name.text.as_str())
                    .collect::<Vec<_>>();
                context
                    .type_imports(
                        &level.base.source,
                        part.signature.clone(),
                        &level.substitutions,
                        &locals,
                        &mut imports,
                    )
                    .and_then(|()| {
                        context.value_imports(
                            &level.base.source,
                            part,
                            replaces_bindings,
                            &mut imports,
                        )
                    })
                    .err()
            },
        )
    } else {
        None
    };
    let mut forwarding_arguments = arguments.join(", ");
    let implementation = if typescript {
        if implementation.modifiers.generator {
            let prefix = implementation.signature.start..spelling.range.start;
            let original = level.base.source.text(prefix.clone());
            let replacement = original.replace('*', "").replace("async ", "");
            bindings.push((prefix, replacement));
        }
        let signature = signature(level, implementation, no_implicit_override, bindings);
        if ambient_needs_widening {
            // Broaden only the hidden implementation, retaining the last overload's bindings.
            let minimum = group
                .iter()
                .map(|(_, member)| {
                    parameters(member)
                        .filter(|parameter| !omittable(parameter))
                        .count()
                })
                .min()
                .unwrap_or_default();
            let mut implementation_parameters = arguments
                .iter()
                .enumerate()
                .map(|(index, argument)| {
                    if argument.starts_with("...") {
                        format!("{argument}: any[]")
                    } else {
                        let optional = if index >= minimum { "?" } else { "" };
                        format!("{argument}{optional}: any")
                    }
                })
                .collect::<Vec<_>>();
            if !arguments
                .last()
                .is_some_and(|argument| argument.starts_with("..."))
                && group.iter().any(|(_, overload)| {
                    parameters(overload).count() > arguments.len()
                        || parameters(overload).any(|parameter| parameter.rest)
                })
            {
                let mut extra = "remaining".to_owned();
                while !used.insert(extra.clone()) {
                    extra.push('_');
                }
                implementation_parameters.push(format!("...{extra}: any[]"));
                arguments.push(format!("...{extra}"));
            }
            forwarding_arguments = asserted_arguments(&arguments, implementation);
            let access = match implementation.modifiers.visibility {
                Some(Visibility::Protected) => "protected ",
                Some(Visibility::Public) => "public ",
                _ => "",
            };
            let override_prefix =
                if no_implicit_override || implementation.modifiers.override_member {
                    "override "
                } else {
                    ""
                };
            format!(
                "{access}{override_prefix}{}({}): any",
                spelling.text,
                implementation_parameters.join(", ")
            )
        } else {
            let mut real_overloads = group.iter().filter(|(_, member)| member.body.is_none());
            if !overloads.is_empty()
                && !real_overloads.clone().any(|(part, overload)| {
                    accepts_parameters((part, overload), (level, implementation))
                })
                && let Some((_, overload)) = real_overloads.next_back()
            {
                forwarding_arguments = asserted_arguments(&arguments, overload);
            }
            signature
        }
    } else {
        let prefix = if implementation.modifiers.asynchronous && !implementation.modifiers.generator
        {
            "async "
        } else {
            ""
        };
        format!("{prefix}{}({})", spelling.text, arguments.join(", "))
    };
    Some(Override {
        name,
        reason,
        imports,
        import_at: 0,
        overloads,
        implementation,
        forwarding: format!("return super{method}({forwarding_arguments});"),
    })
}

fn parameters(member: &Member) -> impl Iterator<Item = &Parameter> {
    member.parameters.iter().filter(|parameter| {
        parameter
            .name
            .as_ref()
            .is_none_or(|name| name.text != "this")
    })
}

fn omittable(parameter: &Parameter) -> bool {
    parameter.optional || parameter.initializer.is_some() || parameter.rest
}

fn annotation(level: &Level, range: &Option<Range<usize>>) -> Option<String> {
    range.as_ref().map(|range| {
        level
            .base
            .source
            .type_text(range.clone(), &level.substitutions)
    })
}

fn covers_type(outer: Option<&str>, inner: Option<&str>) -> bool {
    match (outer, inner) {
        (None | Some("any" | "unknown"), _) => true,
        (Some(outer), Some(inner)) => inner
            .split(" | ")
            .all(|member| outer.split(" | ").any(|ty| ty == member)),
        (_, None) => false,
    }
}

fn accepts_parameters(outer: (&Level, &Member), inner: (&Level, &Member)) -> bool {
    parameters(outer.1).count() == parameters(inner.1).count()
        && parameters(outer.1)
            .zip(parameters(inner.1))
            .all(|(expected, actual)| {
                expected.rest == actual.rest
                    && (!omittable(actual) || omittable(expected))
                    && covers_type(
                        annotation(outer.0, &expected.annotation).as_deref(),
                        annotation(inner.0, &actual.annotation).as_deref(),
                    )
            })
}

fn asserted_arguments(arguments: &[String], overload: &Member) -> String {
    let tuple = parameters(overload)
        .map(|parameter| {
            if parameter.rest {
                "...never[]"
            } else if omittable(parameter) {
                "never?"
            } else {
                "never"
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("...([{}] as unknown as [{tuple}])", arguments.join(", "))
}

fn signature(
    level: &Level,
    member: &Member,
    add_override: bool,
    bindings: Vec<(Range<usize>, String)>,
) -> String {
    let mut substitutions = level.substitutions.clone();
    for parameter in &member.type_parameters {
        substitutions.remove(&parameter.name.text);
    }
    let source = &level.base.source;
    let range = member.signature.clone();
    let mut text = substitute(
        source,
        range,
        &member.type_identifiers,
        &substitutions,
        bindings,
    );
    text.truncate(
        text.trim_end_matches(|ch: char| ch == ';' || ch.is_whitespace())
            .len(),
    );
    if add_override && !member.modifiers.override_member {
        let index = ["protected", "public"]
            .into_iter()
            .find_map(|modifier| {
                let rest = text.strip_prefix(modifier)?;
                let whitespace = rest.chars().next()?.is_whitespace();
                whitespace.then(|| text.len() - rest.trim_start().len())
            })
            .unwrap_or(0);
        text.insert_str(index, "override ");
    }
    text
}

fn substitute(
    source: &Source,
    range: Range<usize>,
    identifiers: &[Range<usize>],
    substitutions: &Substitutions,
    mut edits: Vec<(Range<usize>, String)>,
) -> String {
    let mut result = source.text(range.clone());
    for identifier in identifiers {
        let name = source.text(identifier.clone());
        if range.start <= identifier.start
            && identifier.end <= range.end
            && edits
                .iter()
                .all(|(edit, _)| edit.end <= identifier.start || identifier.end <= edit.start)
            && let Some(value) = substitutions.get(&name)
        {
            let before = &result[..identifier.start - range.start];
            if !before.trim_end().ends_with('.') {
                let value = &value.text;
                let grouped = value.contains(['|', '&', '?'])
                    || value.contains("=>")
                    || ["keyof ", "typeof ", "readonly "]
                        .into_iter()
                        .any(|operator| value.starts_with(operator));
                let value = if grouped {
                    format!("({value})")
                } else {
                    value.clone()
                };
                edits.push((identifier.clone(), value));
            }
        }
    }
    edits.sort_by_key(|(range, _)| range.start);
    for (edit, value) in edits.into_iter().rev() {
        result.replace_range(edit.start - range.start..edit.end - range.start, &value);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::executor::block_on;

    fn base(path: &str, text: &str, name: &str) -> Base {
        let source = Arc::new(Source::parse(path.into(), Buffer::new(text)).unwrap());
        let shape = source.declaration(text.find(name).unwrap()).unwrap();
        Base { source, shape }
    }

    fn generated(method: &Override) -> String {
        let mut output = String::new();
        method.write(&mut output, "    ", "        ");
        output
    }

    #[test]
    fn applies_defaults_and_shadowing_and_filters_members_by_name_and_kind() {
        let current = base(
            "child.ts",
            "class Child extends Repo<User> { declared() {} }",
            "Child",
        );
        let parent = r#"
abstract class Repo<T, K = string> {
    constructor() {}
    private hidden() {}
    #hidden() {}
    static staticMethod() {}
    abstract abstractMethod(): void;
    declared() {}
    field = 0;
    get accessor() { return 0; }
    protected save(item: T, ...extra: T[]): K { throw 0; }
    shadow<K extends T>(key: K): K { return key; }
}
"#;
        let methods = block_on(inherited_methods(current, true, true, async |_, _| {
            Ok(vec![base("repo.ts", parent, "Repo")])
        }))
        .unwrap();
        assert_eq!(
            methods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
            ["save", "shadow"]
        );
        let save = generated(&methods[0]);
        assert!(
            save.contains("protected override save(item: User, ...extra: User[]): string"),
            "{save}"
        );
        assert!(
            save.contains("return super.save(item, ...extra);"),
            "{save}"
        );
        let shadow = generated(&methods[1]);
        assert!(
            shadow.contains("override shadow<K extends User>(key: K): K"),
            "{shadow}"
        );
    }

    #[test]
    fn merges_ambient_overloads_and_omits_annotations_in_javascript() {
        let parent = r#"interface Emitter<E> {
    emit(event: "open", payload: E): boolean;
    emit(event: "open" | "close", payload: E): boolean;
}
declare var Emitter: { new<E>(): Emitter<E> };
"#;
        for typescript in [true, false] {
            let current = if typescript {
                base("child.ts", "class Child extends Emitter<User> {}", "Child")
            } else {
                base("child.js", "class Child extends Emitter {}", "Child")
            };
            let methods = block_on(inherited_methods(
                current,
                typescript,
                false,
                async |_, _| {
                    Ok(vec![
                        base("emitter.d.ts", parent, "Emitter"),
                        base(
                            "emitter-extra.d.ts",
                            "interface Emitter<E> { close(event: E): void }",
                            "Emitter",
                        ),
                    ])
                },
            ))
            .unwrap();
            assert_eq!(
                methods.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
                ["emit", "close"]
            );
            let text = generated(&methods[0]);
            if typescript {
                assert!(
                    text.contains("emit(event: \"open\", payload: User): boolean;"),
                    "{text}"
                );
                assert!(
                    text.contains("emit(event: \"open\" | \"close\", payload: User): boolean;"),
                    "{text}"
                );
                assert!(
                    text.contains("emit(event: \"open\" | \"close\", payload: User): boolean {"),
                    "{text}"
                );
            } else {
                assert!(text.contains("emit(event, payload) {"), "{text}");
                assert!(!text.contains("payload:"), "{text}");
            }
            assert!(
                text.contains("return super.emit(event, payload);"),
                "{text}"
            );
        }
    }

    #[test]
    fn forwards_disjoint_overloads_without_erasing_their_public_signatures() {
        for (path, declaration, expected_implementation) in [
            (
                "base.ts",
                "class Parent { find(value: string): string; find(value: number): number; find(value: string | number): string | number { return value; } }",
                "find(value: string | number): string | number {",
            ),
            (
                "base.d.ts",
                "declare class Parent { find(value: string): string; find(value: number): number; }",
                "find(value: any): any {",
            ),
        ] {
            let current = base("child.ts", "class Child extends Parent {}", "Child");
            let methods = block_on(inherited_methods(current, true, false, async |_, _| {
                Ok(vec![base(path, declaration, "Parent")])
            }))
            .unwrap();
            let text = generated(&methods[0]);
            assert!(text.contains("find(value: string): string;"), "{text}");
            assert!(text.contains("find(value: number): number;"), "{text}");
            assert!(text.contains(expected_implementation), "{text}");
            assert!(
                text.contains("return super.find(...([value] as unknown as [never]));"),
                "{text}"
            );
        }
    }

    #[test]
    fn stops_on_cycles_and_keeps_the_nearest_declaration() {
        const A: &str = "class First extends Second { closer(): number { return 1; } }";
        const B: &str = "class Second extends First { closer(): string { return ''; } }";
        let current = base("child.ts", "class Child extends First {}", "Child");
        let methods = block_on(inherited_methods(
            current,
            true,
            false,
            async |source, _| {
                Ok(if source.path.ends_with("first.ts") {
                    vec![base("second.ts", B, "Second")]
                } else {
                    vec![base("first.ts", A, "First")]
                })
            },
        ))
        .unwrap();
        let [method] = methods.as_slice() else {
            panic!("expected one method")
        };
        assert!(generated(method).contains("closer(): number"));
    }

    #[test]
    fn inspects_at_most_sixteen_base_levels() {
        let root = base("child.ts", "class Child extends Next {}", "Child");
        let mut calls = 0;
        let methods = block_on(inherited_methods(root, true, false, async |_, _| {
            calls += 1;
            let declaration = format!("class Next extends Next {{ level{calls}() {{}} }}");
            Ok(vec![base(
                &format!("level{calls}.ts"),
                &declaration,
                "Next",
            )])
        }))
        .unwrap();
        assert_eq!(calls, 16);
        assert_eq!(methods.len(), 16);
        assert_eq!(methods.last().unwrap().name, "level16");
    }

    #[test]
    fn preserves_type_argument_precedence_in_an_array_annotation() {
        let current = base(
            "child.ts",
            "class Child extends Parent<string|number> {}",
            "Child",
        );
        let parent = "class Parent<T> { store(values: T[]): void {} }";
        let methods = block_on(inherited_methods(current, true, false, async |_, _| {
            Ok(vec![base("base.ts", parent, "Parent")])
        }))
        .unwrap();
        assert!(generated(&methods[0]).contains("store(values: (string|number)[]): void"));
    }

    #[test]
    fn refuses_computed_or_unresolved_bases() {
        let computed = base("child.ts", "class Child extends Mixin(Base) {}", "Child");
        assert_eq!(
            block_on(inherited_methods(computed, true, false, async |_, _| {
                panic!("computed base must not issue a request")
            }))
            .err()
            .as_deref(),
            Some(UNRESOLVED_BASE)
        );
        let unresolved = base("child.ts", "class Child extends Missing {}", "Child");
        assert_eq!(
            block_on(inherited_methods(unresolved, true, false, async |_, _| Ok(
                Vec::new()
            )))
            .err()
            .as_deref(),
            Some(UNRESOLVED_BASE)
        );
    }
}
