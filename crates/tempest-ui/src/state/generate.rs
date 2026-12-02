//! Generate commands, field selection and editor transactions.
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    ops::Range,
};

use tempest_lsp::hover::MarkupKind;
use tempest_syntax::class_shape::{ClassShape, MemberKind, NameKind, Visibility};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

use super::{documents::Indentation, lsp::HoverAnswer, popup::Item};

pub mod implement;
pub mod test_file;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    Constructor,
    Getter,
    Setter,
    Accessors,
    Implement,
    Override,
    TestFile,
}

impl Command {
    pub const ALL: [Self; 7] = [
        Self::Constructor,
        Self::Getter,
        Self::Setter,
        Self::Accessors,
        Self::Implement,
        Self::Override,
        Self::TestFile,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Constructor => "Constructor",
            Self::Getter => "Getter",
            Self::Setter => "Setter",
            Self::Accessors => "Getter and Setter",
            Self::Implement => "Implement Members",
            Self::Override => "Override Methods",
            Self::TestFile => "Test File…",
        }
    }
}

pub fn rows(
    in_class: bool,
    shape: Option<&ClassShape>,
    test_file: bool,
    declaration_file: bool,
    typescript: bool,
    accessor_server: bool,
    test_file_reason: Option<&str>,
) -> Vec<(Option<Command>, Item)> {
    let mut rows = Command::ALL
        .into_iter()
        .filter(|command| match command {
            Command::TestFile => !test_file,
            _ => in_class,
        })
        .map(|command| {
            let reason = match command {
                Command::Implement => shape.map_or(Some("Incomplete class body"), |shape| {
                    if declaration_file || shape.ambient {
                        Some("Declaration only")
                    } else if shape.name.is_none() {
                        Some("Class name required")
                    } else if shape.implements.is_empty() && shape.extends.is_empty() {
                        Some("No interface or base class")
                    } else if !accessor_server {
                        Some("TypeScript server unavailable")
                    } else {
                        None
                    }
                }),
                Command::Override => shape.map_or(Some("Incomplete class body"), |shape| {
                    if declaration_file || shape.ambient {
                        Some("Declaration only")
                    } else if shape.extends.is_empty() {
                        Some("No base class")
                    } else if shape.extends.iter().any(|base| base.computed) {
                        Some(super::override_members::UNRESOLVED_BASE)
                    } else if !accessor_server {
                        Some("TypeScript server unavailable")
                    } else {
                        None
                    }
                }),
                Command::TestFile => test_file_reason,
                _ => shape.map_or(Some("Incomplete class body"), |shape| {
                    if declaration_file || shape.ambient {
                        Some("Declaration only")
                    } else if command == Command::Constructor && shape.constructor().is_some() {
                        Some("Already declared")
                    } else if command == Command::Accessors && !accessor_server {
                        Some("TypeScript server unavailable")
                    } else {
                        let fields = fields(shape, command, typescript);
                        if fields.iter().any(|field| field.reason.is_none()) {
                            None
                        } else {
                            fields
                                .first()
                                .and_then(|field| field.reason)
                                .or(Some("No fields"))
                        }
                    }
                }),
            };
            (Some(command), item(command.title(), reason))
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        rows.push((
            None,
            Item {
                text: "Nothing to generate here".into(),
                enabled: false,
            },
        ));
    }
    rows
}

fn item(name: &str, reason: Option<&str>) -> Item {
    Item {
        text: reason.map_or_else(|| name.to_owned(), |reason| format!("{name} · {reason}")),
        enabled: reason.is_none(),
    }
}

pub struct Field {
    pub member: usize,
    pub reason: Option<&'static str>,
}

pub fn fields(shape: &ClassShape, command: Command, typescript: bool) -> Vec<Field> {
    let mut declared = HashMap::<_, Vec<_>>::new();
    let mut accessor_counts = HashMap::<_, usize>::new();
    for member in &shape.members {
        if let Some(name) = &member.name {
            let key = member.modifiers.is_static;
            let spelling = name.text.trim_matches(['\'', '"']);
            declared
                .entry((key, spelling))
                .or_default()
                .push(member.kind);
            if member.kind == MemberKind::Field
                && let Some(accessor) = accessor_name(&name.text)
            {
                *accessor_counts.entry((key, accessor)).or_default() += 1;
            }
        }
    }
    shape
        .members
        .iter()
        .enumerate()
        .filter_map(|(index, member)| {
            if member.kind != MemberKind::Field {
                return None;
            }
            let name = member.name.as_ref()?;
            let is_static = member.modifiers.is_static;
            let reason = if name.kind == NameKind::Other {
                Some("Identifier required")
            } else if member.modifiers.is_abstract
                || member.modifiers.declare
                || member.modifiers.accessor
            {
                Some("Declaration only")
            } else if command == Command::Constructor {
                if is_static {
                    Some("Static field")
                } else if typescript && member.annotation.is_none() {
                    Some("Type annotation required")
                } else {
                    None
                }
            } else if command == Command::Accessors {
                if name.kind == NameKind::Private {
                    Some("Private names unsupported")
                } else if is_static && shape.name.is_none() {
                    Some("Class name required")
                } else if member.modifiers.override_member {
                    Some("Override field")
                } else {
                    None
                }
            } else if command == Command::Setter && member.modifiers.readonly {
                Some("Readonly field")
            } else if let Some(accessor) = accessor_name(&name.text) {
                let opposite = if command == Command::Getter {
                    MemberKind::Setter
                } else {
                    MemberKind::Getter
                };
                if is_static && shape.name.is_none() {
                    Some("Class name required")
                } else if accessor == "constructor"
                    || declared
                        .get(&(is_static, accessor))
                        .is_some_and(|kinds| kinds.iter().any(|kind| *kind != opposite))
                    || accessor_counts
                        .get(&(is_static, accessor))
                        .copied()
                        .unwrap_or(0)
                        > 1
                {
                    Some("Accessor name already used")
                } else {
                    None
                }
            } else {
                Some("Requires an _ or # prefix")
            };
            Some(Field {
                member: index,
                reason,
            })
        })
        .collect()
}

fn accessor_name(name: &str) -> Option<&str> {
    name.strip_prefix(['_', '#'])
        .filter(|name| !name.is_empty())
}

pub struct Checklist {
    pub command: Command,
    choices: Vec<(usize, Item)>,
    checked: Vec<bool>,
}

impl Checklist {
    pub fn new(command: Command, shape: &ClassShape, typescript: bool) -> Self {
        let choices = fields(shape, command, typescript)
            .into_iter()
            .map(|field| {
                let name = shape.members[field.member].name.as_ref().unwrap();
                (field.member, item(&name.text, field.reason))
            })
            .collect();
        Self::from_choices(command, choices)
    }

    pub fn members(command: Command, names: impl IntoIterator<Item = String>) -> Self {
        let choices = names
            .into_iter()
            .map(|name| item(&name, None))
            .enumerate()
            .collect();
        Self::from_choices(command, choices)
    }

    pub fn overrides(methods: &[super::override_members::Override]) -> Self {
        let choices = methods
            .iter()
            .enumerate()
            .map(|(index, method)| (index, item(&method.name, method.reason.as_deref())))
            .collect();
        Self::from_choices(Command::Override, choices)
    }

    fn from_choices(command: Command, choices: Vec<(usize, Item)>) -> Self {
        let checked = choices.iter().map(|(_, item)| item.enabled).collect();
        Self {
            command,
            choices,
            checked,
        }
    }

    pub fn items(&self) -> Vec<Item> {
        self.choices.iter().map(|(_, item)| item.clone()).collect()
    }

    pub fn checked(&self, row: usize) -> bool {
        self.checked[row]
    }

    pub fn set_all(&mut self, checked: bool) {
        for (selected, (_, item)) in self.checked.iter_mut().zip(&self.choices) {
            *selected = checked && item.enabled;
        }
    }

    pub fn toggle(&mut self, row: usize) {
        if self.choices[row].1.enabled {
            self.checked[row] = !self.checked[row];
        }
    }

    pub fn selected(&self) -> impl Iterator<Item = usize> + '_ {
        self.choices
            .iter()
            .zip(&self.checked)
            .filter_map(|((index, _), checked)| checked.then_some(*index))
    }
}

pub fn hover_type(answer: &HoverAnswer, field: &str) -> Option<String> {
    let property = format!(".{field}");
    hover_signatures(answer).find_map(|signature| {
        let signature = signature.strip_prefix("(property) ")?;
        let (before, annotation) = signature.split_once(':')?;
        let before = before.trim_end_matches('?');
        let annotation = annotation.trim();
        ((before.ends_with(&property) || before == field) && !annotation.is_empty())
            .then(|| annotation.to_owned())
    })
}

pub(crate) fn hover_signatures(answer: &HoverAnswer) -> impl Iterator<Item = &str> {
    answer
        .contents
        .iter()
        .filter_map(|markup| match &markup.kind {
            MarkupKind::Code(_) | MarkupKind::PlainText => Some(markup.text.trim()),
            MarkupKind::Markdown => {
                let (fence, rest) = markup.text.trim_start().split_once('\n')?;
                fence.starts_with("```").then_some(())?;
                Some(rest.split_once("\n```")?.0.trim())
            }
        })
}

pub struct Generation {
    pub transaction: Transaction,
    pub stops: Vec<Vec<Range<usize>>>,
}

struct MemberInsertion {
    range: Range<usize>,
    prefix: String,
    suffix: String,
    indent: String,
    body_indent: String,
}

fn member_insertion(
    buffer: &Buffer,
    shape: &ClassShape,
    indentation: Indentation,
) -> Option<MemberInsertion> {
    let close_start = buffer.line_to_byte(buffer.byte_to_line(shape.body_end));
    let close_prefix = buffer.slice(close_start..shape.body_end).ok()?.to_string();
    let own_line = close_prefix.chars().all(|ch| matches!(ch, ' ' | '\t'));
    let header = buffer
        .line(buffer.byte_to_line(shape.range.start))?
        .to_string();
    let base = if own_line {
        close_prefix.as_str()
    } else {
        &header[..header.len() - header.trim_start_matches([' ', '\t']).len()]
    };
    let unit = if indentation.insert_spaces {
        " ".repeat(indentation.size)
    } else {
        "\t".into()
    };
    let member_indent = format!("{base}{unit}");
    let statement_indent = format!("{member_indent}{unit}");
    let start = if own_line {
        close_start
    } else {
        close_start + close_prefix.trim_end_matches([' ', '\t']).len()
    };
    Some(MemberInsertion {
        range: start..if own_line { start } else { shape.body_end },
        prefix: if own_line { String::new() } else { "\n".into() },
        suffix: if own_line {
            "\n".into()
        } else {
            format!("\n{base}")
        },
        indent: member_indent,
        body_indent: statement_indent,
    })
}

pub fn generate(
    buffer: &Buffer,
    selections: &SelectionSet,
    shape: &ClassShape,
    checklist: &Checklist,
    indentation: Indentation,
    typescript: bool,
    inferred: &HashMap<usize, String>,
) -> Option<Generation> {
    checklist.selected().next()?;
    let MemberInsertion {
        range,
        prefix: mut text,
        suffix,
        indent: member_indent,
        body_indent: statement_indent,
    } = member_insertion(buffer, shape, indentation)?;
    let start = range.start;
    let mut super_stop = None;
    match checklist.command {
        Command::Constructor => {
            let mut parameters = Vec::new();
            let mut used = HashSet::new();
            for index in checklist.selected() {
                let member = &shape.members[index];
                let field = &member.name.as_ref()?.text;
                let name = field.trim_start_matches('#');
                let mut parameter = if reserved_parameter(name) {
                    format!("_{name}")
                } else {
                    name.to_owned()
                };
                while !used.insert(parameter.clone()) {
                    parameter.push('_');
                }
                let annotation = if typescript {
                    member
                        .annotation
                        .clone()
                        .and_then(|range| buffer.slice(range).ok())
                        .map(|ty| format!(": {ty}"))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                parameters.push((field, parameter, annotation));
            }
            let declaration = parameters
                .iter()
                .map(|(_, name, annotation)| format!("{name}{annotation}"))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(text, "{member_indent}constructor({declaration}) {{").unwrap();
            if !shape.extends.is_empty() {
                write!(text, "{statement_indent}super(").unwrap();
                super_stop = Some(start + text.len());
                text.push_str(");\n");
            }
            for (field, parameter, _) in parameters {
                writeln!(text, "{statement_indent}this.{field} = {parameter};").unwrap();
            }
            write!(text, "{member_indent}}}").unwrap();
        }
        Command::Getter | Command::Setter => {
            for (offset, index) in checklist.selected().enumerate() {
                if offset > 0 {
                    text.push_str("\n\n");
                }
                let member = &shape.members[index];
                let name = &member.name.as_ref()?.text;
                let accessor = accessor_name(name)?;
                let accessor = if accessor.starts_with(|ch: char| ch.is_ascii_digit()) {
                    format!("\"{accessor}\"")
                } else {
                    accessor.to_owned()
                };
                let receiver = if member.modifiers.is_static {
                    shape.name.as_ref()?.text.as_str()
                } else {
                    "this"
                };
                let access =
                    if typescript && member.modifiers.visibility == Some(Visibility::Protected) {
                        "protected "
                    } else {
                        ""
                    };
                let static_modifier = if member.modifiers.is_static {
                    "static "
                } else {
                    ""
                };
                if checklist.command == Command::Getter {
                    writeln!(
                        text,
                        "{member_indent}{access}{static_modifier}get {accessor}() {{"
                    )
                    .unwrap();
                    writeln!(text, "{statement_indent}return {receiver}.{name};").unwrap();
                } else {
                    let declared = member
                        .annotation
                        .clone()
                        .and_then(|range| buffer.slice(range).ok())
                        .map(|ty| ty.to_string());
                    let ty = declared
                        .as_deref()
                        .or_else(|| inferred.get(&index).map(String::as_str));
                    let annotation = match (typescript, ty) {
                        (true, Some(ty)) => format!(": {ty}"),
                        _ => String::new(),
                    };
                    writeln!(text, "{member_indent}{access}{static_modifier}set {accessor}(value{annotation}) {{").unwrap();
                    writeln!(text, "{statement_indent}{receiver}.{name} = value;").unwrap();
                }
                write!(text, "{member_indent}}}").unwrap();
            }
        }
        _ => return None,
    }
    let end = start + text.len();
    text.push_str(&suffix);
    let mut stops = Vec::new();
    if let Some(super_stop) = super_stop {
        stops.push(vec![super_stop..super_stop]);
    }
    stops.push(vec![end..end]);
    Some(Generation {
        transaction: Transaction::new(
            vec![Change::new(range, text)],
            selections.clone(),
            SelectionSet::caret(super_stop.unwrap_or(end)),
        ),
        stops,
    })
}

pub fn generate_overrides<'a>(
    buffer: &Buffer,
    selections: &SelectionSet,
    shape: &ClassShape,
    indentation: Indentation,
    methods: impl IntoIterator<Item = &'a super::override_members::Override>,
) -> Option<Transaction> {
    generate_overrides_checked(buffer, selections, shape, indentation, methods)
        .ok()
        .flatten()
}

pub(crate) fn generate_overrides_checked<'a>(
    buffer: &Buffer,
    selections: &SelectionSet,
    shape: &ClassShape,
    indentation: Indentation,
    methods: impl IntoIterator<Item = &'a super::override_members::Override>,
) -> Result<Option<Transaction>, String> {
    let methods: Vec<_> = methods.into_iter().collect();
    let imports = super::override_members::import_edit(methods.iter().copied(), buffer)?;
    let MemberInsertion {
        range,
        prefix: mut text,
        suffix,
        indent,
        body_indent,
    } = match member_insertion(buffer, shape, indentation) {
        Some(insertion) => insertion,
        None => return Ok(None),
    };
    for (index, method) in methods.into_iter().enumerate() {
        if index > 0 {
            text.push_str("\n\n");
        }
        method.write(&mut text, &indent, &body_indent);
    }
    let mut end = range.start + text.len();
    text.push_str(&suffix);
    let mut changes = Vec::new();
    if let Some(imports) = imports {
        end += imports.text().len();
        changes.push(imports);
    }
    changes.push(Change::new(range, text));
    Ok(Some(Transaction::new(
        changes,
        selections.clone(),
        SelectionSet::caret(end),
    )))
}

fn reserved_parameter(name: &str) -> bool {
    // Class bodies are always strict. Property names follow different rules than bindings.
    matches!(
        name,
        "arguments"
            | "await"
            | "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "eval"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "implements"
            | "import"
            | "in"
            | "instanceof"
            | "interface"
            | "let"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "static"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_lsp::hover::Markup;
    use tempest_syntax::{SyntaxState, class_shape::class_at, language_for_path};

    fn shape(path: &str, source: &str) -> (Buffer, ClassShape) {
        let buffer = Buffer::new(source);
        let syntax = SyntaxState::new(language_for_path(path).unwrap(), &buffer).unwrap();
        let class = class_at(&syntax.snapshot(), &buffer, source.find("class").unwrap()).unwrap();
        (buffer, class)
    }

    fn render(path: &str, source: &str, command: Command) -> (String, Vec<Vec<Range<usize>>>) {
        let (mut buffer, class) = shape(path, source);
        let mut selections = SelectionSet::caret(class.body_start);
        let typescript = path.ends_with(".ts");
        let list = Checklist::new(command, &class, typescript);
        let plan = generate(
            &buffer,
            &selections,
            &class,
            &list,
            Indentation {
                size: 2,
                tab_width: 2,
                insert_spaces: true,
            },
            typescript,
            &HashMap::new(),
        )
        .unwrap();
        plan.transaction
            .apply(&mut buffer, &mut selections)
            .unwrap();
        (buffer.serialize(), plan.stops)
    }

    #[test]
    fn constructs_typescript_and_javascript_classes() {
        for (path, field, parameter) in [
            ("account.ts", "readonly id: number;", "id: number"),
            ("account.js", "id;", "id"),
        ] {
            for base in ["", " extends Base"] {
                let source = format!("class Account{base} {{\n  {field}\n}}\n");
                let (text, stops) = render(path, &source, Command::Constructor);
                let super_call = if base.is_empty() {
                    ""
                } else {
                    "    super();\n"
                };
                assert_eq!(
                    text,
                    format!(
                        "class Account{base} {{\n  {field}\n  constructor({parameter}) {{\n{super_call}    this.id = id;\n  }}\n}}\n"
                    )
                );
                if !base.is_empty() {
                    let argument = text.find("super(").unwrap() + "super(".len();
                    assert_eq!(stops[0], [argument..argument]);
                    assert_eq!(stops.len(), 2);
                }
                let reparsed =
                    SyntaxState::new(language_for_path(path).unwrap(), &Buffer::new(&text))
                        .unwrap();
                assert!(!reparsed.tree().root_node().has_error(), "{text}");
            }
        }
    }

    #[test]
    fn single_accessors_follow_prefixes_and_show_disabled_reasons() {
        let source = "class Account { private _name: string = ''; #number = 1; readonly _id = 0; plain = 1; }";
        let (buffer, class) = shape("account.ts", source);
        let list = Checklist::new(Command::Setter, &class, true);
        let items = list.items();
        assert!(items[0].enabled);
        assert!(items[1].enabled);
        assert_eq!(items[2].text, "_id · Readonly field");
        assert_eq!(items[3].text, "plain · Requires an _ or # prefix");
        assert_eq!(list.selected().collect::<Vec<_>>(), [0, 1]);
        let (getters, _) = render("account.ts", source, Command::Getter);
        assert!(getters.contains("get name() {\n    return this._name;"));
        assert!(getters.contains("get number() {\n    return this.#number;"));
        let (setters, _) = render("account.ts", source, Command::Setter);
        assert!(setters.contains("set name(value: string) {\n    this._name = value;"));
        assert!(setters.contains("set number(value) {\n    this.#number = value;"));
        assert_eq!(buffer.serialize(), source);
    }

    #[test]
    fn constructor_conflicts_and_accessor_collisions_are_disabled() {
        let (_, class) = shape(
            "account.ts",
            "class Account { _name = ''; name() {} constructor() {} }",
        );
        let rows = rows(
            true,
            Some(&class),
            false,
            false,
            true,
            false,
            Some("No test runner detected"),
        );
        assert_eq!(rows[0].1.text, "Constructor · Already declared");
        assert_eq!(rows[1].1.text, "Getter · Accessor name already used");
        assert!(!rows[1].1.enabled);
    }

    #[test]
    fn extracts_a_property_type_from_typescript_hover() {
        let answer = HoverAnswer {
            contents: vec![Markup {
                kind: MarkupKind::Markdown,
                text: "```typescript\n(property) Account._name?: string | undefined\n```\nA name."
                    .into(),
            }],
            range: None,
        };
        assert_eq!(
            hover_type(&answer, "_name").as_deref(),
            Some("string | undefined")
        );
        assert_eq!(hover_type(&answer, "_id"), None);
    }
}
const ACCESSOR_KIND: &str = "refactor.rewrite.property.generateAccessors";

pub struct AccessorTarget<'a> {
    pub key: &'a tempest_project::DocumentKey,
    pub version: u64,
    pub encoding: tempest_lsp::lifecycle::Encoding,
    pub sources: &'a super::refactor::Sources,
    pub root: &'a std::path::Path,
}

/// Ask TypeScript for every field on the same document snapshot, then build one plan.
pub async fn accessor_plan(
    target: AccessorTarget<'_>,
    fields: &[Range<usize>],
    mut request: impl AsyncFnMut(super::lsp::Query) -> Result<super::lsp::Answer, String>,
) -> Result<super::refactor::EditPlan, String> {
    use super::{
        lsp::{Answer, Query},
        refactor::{resolve_bytes, resolve_with_source},
    };
    use tempest_lsp::{
        code_action::{Delivered, EditSource, Purpose, Trigger},
        lifecycle::Encoding,
    };

    let mut changes = Vec::new();
    for range in fields {
        let Answer::CodeActions(actions) = request(Query::CodeActions {
            range: range.clone(),
            only: vec![ACCESSOR_KIND.into()],
            trigger: Trigger::Invoked,
        })
        .await?
        else {
            return Err("TypeScript did not return accessor actions".into());
        };
        let action = actions
            .into_iter()
            .find(|action| action.kind.as_deref() == Some(ACCESSOR_KIND) && action.is_supported())
            .ok_or("TypeScript could not generate accessors for a selected field")?;
        let Answer::Delivered(Delivered::Edit { edit, source, .. }) = request(Query::Deliver {
            action,
            purpose: Purpose::Preview,
        })
        .await?
        else {
            return Err("TypeScript did not return accessor edits".into());
        };
        let encoding = if source == EditSource::TsserverRequest {
            Encoding::Utf16
        } else {
            target.encoding
        };
        let resolved = resolve_with_source(&edit, encoding, target.sources, target.root, source)
            .map_err(accessor_plan_error)?;
        if !resolved.conflicts.is_empty() {
            return Err("TypeScript returned an unapplicable accessor edit".into());
        }
        let [file] = resolved.files.as_slice() else {
            return Err("TypeScript did not return edits for the selected class".into());
        };
        if !resolved.ops.is_empty() || file.key.path() != target.key.path() {
            return Err("The accessor edits affect other files".into());
        }
        changes.extend(file.changes.iter().cloned());
    }
    let plan = resolve_bytes(
        target.key,
        Some(target.version),
        changes,
        target.sources,
        target.root,
    )
    .map_err(accessor_plan_error)?;
    if !plan.conflicts.is_empty() {
        return Err("The accessor edits could not be validated".into());
    }
    Ok(plan)
}

fn accessor_plan_error(error: super::refactor::PlanError) -> String {
    use super::refactor::PlanError;
    match error {
        PlanError::Overlap(_) => "The accessor edits overlap",
        PlanError::Stale(_) => "The document changed while generating accessors",
        _ => "TypeScript returned an invalid accessor edit",
    }
    .into()
}
