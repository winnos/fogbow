//! Plan an Introduce Field edit against one JavaScript or TypeScript snapshot.
use crate::state::{
    documents::Indentation, generate::hover_type, indent::newline_unit, lsp::HoverAnswer,
};
use std::ops::Range;
use tempest_lsp::{lifecycle::Encoding, sync::Position};
use tempest_syntax::{
    TreeSnapshot,
    class_shape::{
        ClassShape, FieldExpression, FieldOccurrence, MemberKind, NameKind, field_expression,
    },
};
use tempest_text::{Buffer, Change, SelectionSet, Transaction};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Occurrences {
    This,
    All(usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Init {
    Field,
    Constructor,
    Method,
}

impl Init {
    pub const ALL: [Self; 3] = [Self::Field, Self::Constructor, Self::Method];

    pub fn label(self) -> &'static str {
        match self {
            Self::Field => "Field declaration",
            Self::Constructor => "Constructor",
            Self::Method => "Current method",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Visibility {
    Private,
    Protected,
    Public,
    None,
}

impl Visibility {
    pub const ALL: [Self; 4] = [Self::Private, Self::Protected, Self::Public, Self::None];

    pub fn label(self) -> &'static str {
        match self {
            Self::Private => "Private",
            Self::Protected => "Protected",
            Self::Public => "Public",
            Self::None => "None",
        }
    }

    fn modifier(self) -> &'static str {
        match self {
            Self::Private => "private ",
            Self::Protected => "protected ",
            Self::Public => "public ",
            Self::None => "",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Options {
    pub occurrences: Occurrences,
    pub init: Init,
    pub visibility: Visibility,
    pub readonly: bool,
}

pub struct Context {
    pub field: FieldExpression,
    pub typescript: bool,
    buffer: Buffer,
    indentation: Indentation,
}

impl Context {
    pub fn new(
        tree: &TreeSnapshot,
        buffer: &Buffer,
        selection: Range<usize>,
        indentation: Indentation,
        typescript: bool,
    ) -> Option<Self> {
        let field = field_expression(tree, buffer, selection)?;
        if !field
            .occurrences
            .iter()
            .any(|occurrence| occurrence.range == field.expression)
        {
            return None;
        }
        Some(Self {
            field,
            typescript,
            indentation,
            buffer: buffer.snapshot(),
        })
    }

    pub fn options(&self) -> Options {
        Options {
            occurrences: Occurrences::This,
            init: Init::ALL
                .into_iter()
                .find(|&init| rules(self, Occurrences::This, false).init(init).is_none())
                .unwrap_or(Init::Method),
            visibility: if self.typescript {
                Visibility::Private
            } else {
                Visibility::None
            },
            readonly: false,
        }
    }

    pub fn default_name(&self) -> String {
        let base = self
            .field
            .hover
            .as_ref()
            .filter(|name| name.kind == NameKind::Identifier && !name.text.contains('\\'))
            .map_or("value", |name| name.text.as_str());
        let mut candidate = base.to_owned();
        let names = member_names(&self.field.class);
        for suffix in 2.. {
            if !names.contains(&candidate) {
                return candidate;
            }
            candidate = format!("{base}{suffix}");
        }
        unreachable!()
    }

    pub fn type_text(&self, answer: &HoverAnswer) -> Option<String> {
        let name = &self.field.hover.as_ref()?.text;
        hover_type(answer, name).or_else(|| {
            crate::state::generate::hover_signatures(answer).find_map(|signature| {
                let (left, annotation) = signature.split_once(':')?;
                let (kind, binding) = left.rsplit_once(' ')?;
                let annotation = annotation.trim();
                (matches!(
                    kind,
                    "const" | "let" | "var" | "(parameter)" | "(local var)"
                ) && binding.trim_end_matches('?') == name
                    && !annotation.is_empty())
                .then(|| annotation.to_owned())
            })
        })
    }

    fn is_static(&self) -> bool {
        self.field.class.members[self.field.member]
            .modifiers
            .is_static
    }

    fn occurrences(&self, choice: Occurrences) -> impl Iterator<Item = &FieldOccurrence> {
        self.field
            .occurrences
            .iter()
            .filter(move |item| match choice {
                Occurrences::This => item.range == self.field.expression,
                Occurrences::All(_) => true,
            })
    }
}

pub fn member_names(class: &ClassShape) -> Vec<String> {
    let mut names = vec!["constructor".into(), "prototype".into()];
    names.extend(
        class
            .members
            .iter()
            .filter_map(|member| member.name.as_ref())
            .map(|name| {
                name.text
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .trim()
                    .trim_matches(['\'', '"'])
                    .to_owned()
            }),
    );
    if let Some(constructor) = class.constructor() {
        names.extend(
            constructor
                .parameters
                .iter()
                .filter(|param| param.modifiers.visibility.is_some() || param.modifiers.readonly)
                .filter_map(|param| param.name.as_ref().map(|name| name.text.clone())),
        );
    }
    names
}

pub struct Availability {
    field: Option<&'static str>,
    constructor: Option<&'static str>,
    method: Option<&'static str>,
}

impl Availability {
    pub fn init(&self, init: Init) -> Option<&'static str> {
        match init {
            Init::Field => self.field,
            Init::Constructor => self.constructor,
            Init::Method => self.method,
        }
    }

    pub fn readonly(&self, context: &Context, init: Init) -> bool {
        context.typescript && init != Init::Method
    }
}

pub fn rules(context: &Context, occurrences: Occurrences, has_type: bool) -> Availability {
    let class = &context.field.class;
    let reads_locals = context.field.local.then_some("Uses a local or parameter");
    let field = reads_locals.or(context
        .field
        .requires_current_method
        .then_some("Requires its current method"));
    let constructor = if context.is_static() {
        Some("Static context")
    } else if context
        .occurrences(occurrences)
        .any(|part| class.members[part.member].kind == MemberKind::Field)
    {
        Some("Used in a field initializer")
    } else if class.constructor().is_some_and(|ctor| {
        ctor.body.is_none() || (!class.extends.is_empty() && ctor.super_call.is_none())
    }) || (context.typescript
        && class.constructor().is_none()
        && class.extends.first().is_some_and(|base| base.computed))
    {
        Some("Constructor cannot be generated")
    } else if context.field.constructor_shadows {
        Some("Constructor shadows a name used by the expression")
    } else {
        field
    };
    let method = if context.is_static() {
        Some("Static context")
    } else if class.members[context.field.member].kind == MemberKind::Field {
        Some("Used in a field initializer")
    } else if context
        .occurrences(occurrences)
        .any(|item| item.statement_scoped_read)
    {
        Some("Uses a binding declared inside its statement")
    } else if method_statement(context, occurrences, context.field.member).is_none() {
        Some("Requires one method and block")
    } else if context.typescript && (!has_type || context.field.hover.is_none()) {
        Some("Type cannot be inferred")
    } else {
        None
    };
    Availability {
        field,
        constructor,
        method,
    }
}

pub struct Edit {
    pub changes: Vec<Change>,
    pub name: Position,
}

pub fn edits(
    context: &Context,
    options: Options,
    name: &str,
    type_text: Option<&str>,
) -> Option<Edit> {
    let class = &context.field.class;
    let rules = rules(context, options.occurrences, type_text.is_some());
    if rules.init(options.init).is_some()
        || (options.readonly && !rules.readonly(context, options.init))
        || (!context.typescript && options.visibility != Visibility::None)
        || member_names(class).iter().any(|existing| existing == name)
        || matches!(options.occurrences, Occurrences::All(n) if n != context.field.occurrences.len())
    {
        return None;
    }
    let buffer = &context.buffer;
    let expression = buffer
        .slice(context.field.expression.clone())
        .ok()?
        .to_string();
    let member_indent = format!(
        "{}{}",
        line_indent(buffer, class.range.start),
        newline_unit(&context.indentation)
    );
    let receiver = format!("this.{name}");
    let modifiers = format!(
        "{}{}{}",
        options.visibility.modifier(),
        if context.is_static() { "static " } else { "" },
        if options.readonly { "readonly " } else { "" },
    );
    let initializer = match options.init {
        Init::Field => format!(" = {expression}"),
        Init::Method if context.typescript => format!("!: {}", type_text?),
        _ => String::new(),
    };
    let assignment = format!("{receiver} = {expression};");
    let member_start = context
        .occurrences(options.occurrences)
        .find(|item| class.members[item.member].kind == MemberKind::Field)
        .map(|item| class.members[item.member].range.start);
    let (byte, prefix, suffix) = if let Some(start) = member_start {
        before(buffer, start, &member_indent)
    } else {
        closing(buffer, class.body_end, &member_indent, class.range.start)
    };
    let name_in_insertion = prefix.len() + modifiers.len();
    let mut field = format!("{prefix}{modifiers}{name}{initializer};");
    let mut changes = Vec::new();
    match options.init {
        Init::Field => {}
        Init::Constructor => {
            if let Some((index, constructor)) =
                class.members.iter().enumerate().find(|(_, member)| {
                    member.kind == MemberKind::Constructor && member.body.is_some()
                })
            {
                let body = constructor.body.as_ref()?;
                let statement_indent =
                    format!("{member_indent}{}", newline_unit(&context.indentation));
                if let Some(statement) = method_statement(context, options.occurrences, index) {
                    let (byte, prefix, suffix) = before(buffer, statement, &statement_indent);
                    changes.push(Change::new(
                        byte..byte,
                        format!("{prefix}{assignment}{suffix}"),
                    ));
                } else {
                    let (byte, prefix, suffix) = closing(
                        buffer,
                        body.end - 1,
                        &statement_indent,
                        constructor.range.start,
                    );
                    changes.push(Change::new(
                        byte..byte,
                        format!("{prefix}{assignment}{suffix}"),
                    ));
                }
            } else {
                let (parameters, super_call) = if let Some(base) = class.extends.first() {
                    let expression = buffer.slice(base.expression.clone()).ok()?.to_string();
                    let type_arguments = base
                        .type_arguments
                        .iter()
                        .map(|argument| {
                            buffer
                                .slice(argument.clone())
                                .ok()
                                .map(|part| part.to_string())
                        })
                        .collect::<Option<Vec<_>>>()?;
                    let type_arguments = if type_arguments.is_empty() {
                        String::new()
                    } else {
                        format!("<{}>", type_arguments.join(", "))
                    };
                    let annotation = if context.typescript {
                        format!(": ConstructorParameters<typeof {expression}{type_arguments}>")
                    } else {
                        String::new()
                    };
                    (format!("...args{annotation}"), Some("super(...args);"))
                } else {
                    (String::new(), None)
                };
                let indent = format!("{member_indent}{}", newline_unit(&context.indentation));
                field.push_str(&format!("\n{member_indent}constructor({parameters}) {{\n"));
                if let Some(super_call) = super_call {
                    field.push_str(&format!("{indent}{super_call}\n"));
                }
                field.push_str(&format!("{indent}{assignment}\n{member_indent}}}"));
            }
        }
        Init::Method => {
            let at = method_statement(context, options.occurrences, context.field.member)?;
            let member = &class.members[context.field.member];
            let indent = format!(
                "{}{}",
                line_indent(buffer, member.range.start),
                newline_unit(&context.indentation)
            );
            let (byte, prefix, suffix) = before(buffer, at, &indent);
            changes.push(Change::new(
                byte..byte,
                format!("{prefix}{assignment}{suffix}"),
            ));
        }
    }

    let name_byte = byte + name_in_insertion;
    changes.push(Change::new(byte..byte, format!("{field}{suffix}")));
    for occurrence in context.occurrences(options.occurrences) {
        let replacement = if occurrence.jsx_child {
            format!("{{{receiver}}}")
        } else {
            receiver.clone()
        };
        changes.push(Change::new(occurrence.range.clone(), replacement));
    }
    let delta: isize = changes
        .iter()
        .filter(|change| change.range.start < byte)
        .map(delta)
        .sum();
    changes.sort_by_key(|change| change.range.start);
    let name_at = name_byte.checked_add_signed(delta)?;
    let mut after = buffer.snapshot();
    let mut selection = SelectionSet::caret(0);
    Transaction::new(changes.clone(), selection.clone(), selection.clone())
        .apply(&mut after, &mut selection)
        .ok()?;
    Some(Edit {
        changes,
        name: Encoding::Utf16.position(&after, name_at),
    })
}

fn delta(change: &Change) -> isize {
    change.text().len() as isize - change.range.len() as isize
}

fn method_statement(context: &Context, choice: Occurrences, member: usize) -> Option<usize> {
    let mut matches = context
        .occurrences(choice)
        .filter(|item| item.member == member);
    let (statement, block) = matches.next()?.statement.as_ref()?;
    if matches.any(|item| {
        item.statement
            .as_ref()
            .is_none_or(|(_, other)| other != block)
    }) {
        return None;
    }
    if member == context.field.member
        && context
            .occurrences(choice)
            .any(|other| other.member != member)
    {
        return None;
    }
    Some(statement.start)
}

fn line_indent(buffer: &Buffer, byte: usize) -> String {
    buffer
        .line(buffer.byte_to_line(byte))
        .map_or_else(String::new, |line| {
            line.to_string()
                .chars()
                .take_while(|ch| matches!(ch, ' ' | '\t'))
                .collect()
        })
}

fn line_start(buffer: &Buffer, byte: usize) -> Option<usize> {
    let start = buffer.line_to_byte(buffer.byte_to_line(byte));
    buffer
        .slice(start..byte)
        .ok()?
        .to_string()
        .chars()
        .all(|ch| matches!(ch, ' ' | '\t'))
        .then_some(start)
}

fn before(buffer: &Buffer, point: usize, fallback: &str) -> (usize, String, String) {
    if let Some(start) = line_start(buffer, point) {
        (start, line_indent(buffer, point), "\n".into())
    } else {
        (point, format!("\n{fallback}"), format!("\n{fallback}"))
    }
}

fn closing(buffer: &Buffer, point: usize, indent: &str, opening: usize) -> (usize, String, String) {
    if let Some(start) = line_start(buffer, point) {
        (start, indent.to_owned(), "\n".into())
    } else {
        (
            point,
            format!("\n{indent}"),
            format!("\n{}", line_indent(buffer, opening)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use tempest_syntax::{SyntaxState, language_for_path};

    fn setup(source: &str, expression: &str, typescript: bool) -> Context {
        let path = Path::new(if typescript { "sample.ts" } else { "sample.js" });
        setup_path(path, source, expression, typescript)
    }

    fn setup_path(path: &Path, source: &str, expression: &str, typescript: bool) -> Context {
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path(path).unwrap(), &buffer)
            .unwrap()
            .snapshot();
        let start = source.find(expression).unwrap();
        Context::new(
            &tree,
            &buffer,
            start..start + expression.trim_end_matches([' ', ';', '+']).len(),
            Indentation {
                size: 4,
                tab_width: 4,
                insert_spaces: true,
            },
            typescript,
        )
        .expect("class expression")
    }

    fn apply(context: &Context, options: Options, type_text: Option<&str>) -> String {
        let name = context.default_name();
        let edit = edits(context, options, &name, type_text).unwrap();
        let mut buffer = context.buffer.snapshot();
        let mut selections = SelectionSet::caret(0);
        Transaction::new(edit.changes, selections.clone(), selections.clone())
            .apply(&mut buffer, &mut selections)
            .unwrap();
        let byte = Encoding::Utf16.byte(&buffer, edit.name);
        assert_eq!(
            buffer.slice(byte..byte + name.len()).unwrap().to_string(),
            name
        );
        buffer.serialize()
    }

    #[test]
    fn all_occurrences_exclude_shadowed_reads() {
        let source = "const amount = 1; class A { a() { return amount; } b() { const amount = 2; return amount; } c() { return amount; } }";
        let context = setup(source, "amount;", false);
        assert_eq!(context.field.occurrences.len(), 2);
        let text = apply(
            &context,
            Options {
                occurrences: Occurrences::All(2),
                ..context.options()
            },
            None,
        );
        assert!(text.contains("b() { const amount = 2; return amount; }"));
        assert_eq!(text.matches("return this.amount;").count(), 2);
    }

    #[test]
    fn constructor_is_disabled_when_it_shadows_an_expression_binding() {
        for constructor in [
            "constructor(amount) {}",
            "constructor() { const amount = 2; }",
        ] {
            let source =
                format!("const amount = 1; class A {{ {constructor} a() {{ return amount; }} }}");
            let context = setup(&source, "amount;", false);
            let availability = rules(&context, Occurrences::This, false);
            assert!(availability.init(Init::Constructor).is_some());
            assert!(availability.init(Init::Field).is_none());
        }
    }

    #[test]
    fn current_method_cannot_move_a_read_before_its_loop_binding() {
        let source = "class A { walk() { for (let i=0; i < 2; i++) tick(); } }";
        let context = setup(&source, "i ", false);
        let reason = rules(&context, Occurrences::This, false).init(Init::Method);
        assert!(
            reason.is_some(),
            "Current method would insert the read before the loop"
        );
    }

    #[test]
    fn field_declaration_preserves_initializer_order_in_ts_and_js() {
        for typescript in [true, false] {
            let context = setup(
                "class Account {\n    base = 2;\n    total = this.base * 3;\n}\n",
                "this.base * 3",
                typescript,
            );
            let out = apply(&context, context.options(), None);
            let modifier = if typescript { "private " } else { "" };
            assert_eq!(
                out,
                format!(
                    "class Account {{\n    base = 2;\n    {modifier}value = this.base * 3;\n    total = this.value;\n}}\n"
                )
            );
            let available = rules(&context, Occurrences::This, true);
            assert_eq!(
                available.init(Init::Constructor),
                Some("Used in a field initializer")
            );
            assert!(available.init(Init::Method).is_some());
        }
    }

    #[test]
    fn constructor_initialisation_in_ts_and_js() {
        for typescript in [true, false] {
            let context = setup(
                "const seed = 3;\nclass Account {\n    constructor() {\n        run();\n    }\n    total() { return seed; }\n}\n",
                "seed;",
                typescript,
            );
            let mut options = context.options();
            options.init = Init::Constructor;
            options.readonly = typescript;
            let out = apply(&context, options, None);
            let modifiers = if typescript { "private readonly " } else { "" };
            assert_eq!(
                out,
                format!(
                    "const seed = 3;\nclass Account {{\n    constructor() {{\n        run();\n        this.seed = seed;\n    }}\n    total() {{ return this.seed; }}\n    {modifiers}seed;\n}}\n"
                )
            );
        }
    }

    #[test]
    fn current_method_handles_ts_and_js_and_restricts_occurrences_to_local_scope() {
        for typescript in [true, false] {
            let context = setup(
                "class Account {\n    total(amount) {\n        return amount + amount;\n    }\n    other(amount) { return amount; }\n}\n",
                "amount +",
                typescript,
            );
            assert_eq!(context.field.occurrences.len(), 2);
            let mut options = context.options();
            options.init = Init::Method;
            options.occurrences = Occurrences::All(2);
            let ty = typescript.then_some("number");
            let out = apply(&context, options, ty);
            let declaration = if typescript {
                "private amount!: number;"
            } else {
                "amount;"
            };
            assert_eq!(
                out,
                format!(
                    "class Account {{\n    total(amount) {{\n        this.amount = amount;\n        return this.amount + this.amount;\n    }}\n    other(amount) {{ return amount; }}\n    {declaration}\n}}\n"
                )
            );
            let availability = rules(&context, Occurrences::This, ty.is_some());
            assert!(availability.init(Init::Field).is_some());
            assert!(availability.init(Init::Constructor).is_some());
            assert!(!availability.readonly(&context, Init::Method));
        }
    }

    #[test]
    fn all_occurrences_match_syntax_and_whitespace_in_the_class() {
        let context = setup(
            "class C { m(x) { return x+1 + (x + 1); } n(x) { return x+1; } }",
            "x+1",
            false,
        );
        assert_eq!(context.field.occurrences.len(), 2);
        let mut options = context.options();
        options.occurrences = Occurrences::All(2);
        let out = apply(&context, options, None);
        assert!(out.contains("return this.value + (this.value);"), "{out}");
        assert!(out.contains("return x+1;"), "{out}");
    }

    #[test]
    fn name_is_unique_and_static_context_only_allows_declaration() {
        let context = setup(
            "const seed = 1;\nclass Account {\n    static seed = 9;\n    static total() { return seed; }\n    instance() { return seed; }\n}\n",
            "seed;",
            true,
        );
        assert_eq!(context.default_name(), "seed2");
        assert_eq!(context.field.occurrences.len(), 1);
        let options = context.options();
        assert_eq!(options.init, Init::Field);
        let out = apply(&context, options, None);
        assert!(
            out.contains("static total() { return this.seed2; }"),
            "{out}"
        );
        assert!(out.contains("private static seed2 = seed;"), "{out}");
        let rules = rules(&context, Occurrences::This, true);
        assert_eq!(rules.init(Init::Constructor), Some("Static context"));
        assert_eq!(rules.init(Init::Method), Some("Static context"));
    }

    #[test]
    fn derived_constructor_forwards_arguments_before_assigning_the_field() {
        for typescript in [true, false] {
            let context = setup(
                "class Account extends Base {\n    total() { return 42; }\n}\n",
                "42",
                typescript,
            );
            let mut options = context.options();
            options.init = Init::Constructor;
            let out = apply(&context, options, None);
            let annotation = if typescript {
                ": ConstructorParameters<typeof Base>"
            } else {
                ""
            };
            assert!(out.contains(&format!("constructor(...args{annotation}) {{\n        super(...args);\n        this.value = 42;\n    }}")), "{out}");
        }
    }

    #[test]
    fn ts_current_method_stays_disabled_without_quick_info() {
        let context = setup("class Account {\n    total() { return 7; }\n}\n", "7", true);
        assert!(context.field.hover.is_none());
        assert_eq!(
            rules(&context, Occurrences::This, false).init(Init::Method),
            Some("Type cannot be inferred")
        );
        let mut options = context.options();
        options.init = Init::Method;
        assert!(edits(&context, options, "totalValue", None).is_none());
    }

    #[test]
    fn jsx_children_are_replaced_by_a_jsx_expression() {
        for (path, typescript) in [("sample.tsx", true), ("sample.jsx", false)] {
            let context = setup_path(
                Path::new(path),
                "class Page { render() { return <main><span>Hi</span></main>; } }",
                "<span>Hi</span>",
                typescript,
            );
            let result = apply(&context, context.options(), None);
            assert!(result.contains("<main>{this.value}</main>"), "{result}");
            assert!(result.contains("value = <span>Hi</span>;"), "{result}");
        }
    }
}
