//! Postfix template applicability, completion payloads and snippet text.
use std::{collections::HashSet, ops::Range, sync::Arc};

use tempest_syntax::postfix::{Candidate, Context, Parent};

use super::{
    documents::Indentation,
    lsp::{Additional, ItemAnswer, ItemPayload, ItemRanges, MainEdit},
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Statement,
    Return,
    Declaration,
    Conditional,
    Expression,
    Await,
    Constructor,
    Spread,
}

pub struct Template {
    pub key: &'static str,
    pub description: &'static str,
    pub example: &'static str,
    snippet: &'static str,
    rule: Rule,
    ts_only: bool,
    grouped: bool,
}

impl Template {
    pub fn statement(&self) -> bool {
        matches!(
            self.rule,
            Rule::Statement | Rule::Return | Rule::Declaration | Rule::Conditional
        )
    }

    pub fn applicable<'a>(
        &self,
        context: &'a Context,
        typescript: bool,
    ) -> impl Iterator<Item = &'a Candidate> {
        context
            .candidates
            .iter()
            .enumerate()
            .filter(move |(index, candidate)| {
                (!self.ts_only || typescript)
                    && (!context.object_entry || self.rule == Rule::Spread)
                    && match self.rule {
                        Rule::Statement | Rule::Return | Rule::Declaration | Rule::Conditional => {
                            context.whole_statement
                                && *index + 1 == context.candidates.len()
                                && match self.rule {
                                    Rule::Return => context.return_allowed,
                                    Rule::Declaration => !context.unbraced_body,
                                    Rule::Conditional => !context.would_capture_else,
                                    _ => true,
                                }
                        }
                        Rule::Expression => true,
                        Rule::Await => context.await_allowed,
                        Rule::Constructor => candidate.constructor,
                        Rule::Spread => candidate.parent != Parent::Other,
                    }
            })
            .map(|(_, candidate)| candidate)
    }
}

macro_rules! template {
    (@ts ts_only) => { true };
    (@ts grouped) => { false };
    (@grouped ts_only) => { false };
    (@grouped grouped) => { true };
    ($key:literal, $description:literal, $example:literal, $snippet:expr, $rule:ident $(, $flag:ident)*) => {
        Template {
            key: $key,
            description: $description,
            example: $example,
            snippet: $snippet,
            rule: Rule::$rule,
            ts_only: false $(|| template!(@ts $flag))*,
            grouped: false $(|| template!(@grouped $flag))*,
        }
    };
}
const FOR_OF: &str = "for (const ${1:item} of $EXPR$) {\n\t$0\n}";
pub const TEMPLATES: &[Template] = &[
    template!(
        "if",
        "Wrap in an if statement",
        "ready.if → if (ready) { … }",
        "if ($EXPR$) {\n\t$0\n}",
        Conditional
    ),
    template!(
        "not",
        "Negate the expression",
        "ready.not → !ready",
        "!$EXPR$$0",
        Expression,
        grouped
    ),
    template!(
        "for",
        "Iterate over values",
        "items.for → for (const item of items) { … }",
        FOR_OF,
        Statement
    ),
    template!(
        "forof",
        "Iterate over values",
        "items.forof → for (const item of items) { … }",
        FOR_OF,
        Statement
    ),
    template!(
        "const",
        "Declare a constant",
        "result.const → const value = result;",
        "const ${1:value} = $EXPR$;$0",
        Declaration
    ),
    template!(
        "let",
        "Declare a block-scoped variable",
        "result.let → let value = result;",
        "let ${1:value} = $EXPR$;$0",
        Declaration
    ),
    template!(
        "return",
        "Return the expression",
        "result.return → return result;",
        "return $EXPR$;$0",
        Return
    ),
    template!(
        "log",
        "Log to the console",
        "result.log → console.log(result);",
        "console.log($EXPR$);$0",
        Statement
    ),
    template!(
        "await",
        "Await the expression",
        "request.await → await request",
        "await $EXPR$$0",
        Await,
        grouped
    ),
    template!(
        "par",
        "Wrap in parentheses",
        "value.par → (value)",
        "($EXPR$)$0",
        Expression
    ),
    template!(
        "typeof",
        "Get the expression’s type",
        "value.typeof → typeof value",
        "typeof $EXPR$$0",
        Expression,
        grouped
    ),
    template!(
        "notnull",
        "Check for a non-null value",
        "user.notnull → if (user !== null) { … }",
        "if ($EXPR$ !== null) {\n\t$0\n}",
        Conditional,
        grouped
    ),
    template!(
        "null",
        "Check for null",
        "user.null → if (user === null) { … }",
        "if ($EXPR$ === null) {\n\t$0\n}",
        Conditional,
        grouped
    ),
    template!(
        "undefined",
        "Check for undefined",
        "user.undefined → if (user === undefined) { … }",
        "if ($EXPR$ === undefined) {\n\t$0\n}",
        Conditional,
        grouped
    ),
    template!(
        "else",
        "Wrap in a negated if statement",
        "ready.else → if (!ready) { … }",
        "if (!$EXPR$) {\n\t$0\n}",
        Conditional,
        grouped
    ),
    template!(
        "forin",
        "Iterate over property names",
        "record.forin → for (const key in record) { … }",
        "for (const ${1:key} in $EXPR$) {\n\t$0\n}",
        Statement
    ),
    template!(
        "fori",
        "Iterate by index",
        "items.fori → for (let i = 0; i < items.length; i++) { … }",
        "for (let ${1:i} = 0; ${1} < $EXPR$.length; ${1}++) {\n\t$0\n}",
        Statement,
        grouped
    ),
    template!(
        "var",
        "Declare a function-scoped variable",
        "result.var → var value = result;",
        "var ${1:value} = $EXPR$;$0",
        Declaration
    ),
    template!(
        "arg",
        "Pass as a function argument",
        "value.arg → fn(value)",
        "${1:fn}($EXPR$)$0",
        Expression
    ),
    template!(
        "new",
        "Call a constructor",
        "Widget.new → new Widget()",
        "new $EXPR$($0)",
        Constructor
    ),
    template!(
        "spread",
        "Spread into the enclosing list",
        "[items.spread] → [...items]",
        "...$EXPR$$0",
        Spread
    ),
    template!(
        "as",
        "Assert a TypeScript type",
        "value.as → value as Type",
        "$EXPR$ as ${1:Type}$0",
        Expression,
        ts_only,
        grouped
    ),
    template!(
        "switch",
        "Wrap in a switch statement",
        "kind.switch → switch (kind) { … }",
        "switch ($EXPR$) {\n\t$0\n}",
        Statement
    ),
    template!(
        "throw",
        "Throw the expression",
        "error.throw → throw error;",
        "throw $EXPR$;$0",
        Statement
    ),
    template!(
        "instanceof",
        "Check against a constructor",
        "value.instanceof → value instanceof Type",
        "$EXPR$ instanceof ${1:Type}$0",
        Expression,
        grouped
    ),
];

pub fn disabled(list: &str) -> HashSet<&str> {
    list.split(';')
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .collect()
}

pub fn body(
    template: &Template,
    expression: &str,
    primary: bool,
    base: &str,
    indent: &Indentation,
) -> String {
    let mut escaped = String::with_capacity(expression.len());
    let group = template.grouped && !primary;
    if group {
        escaped.push('(');
    }
    for ch in expression.chars() {
        if matches!(ch, '\\' | '$' | '}') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    if group {
        escaped.push(')');
    }
    let unit = if indent.insert_spaces {
        " ".repeat(indent.size)
    } else {
        "\t".into()
    };
    let mut lines = template.snippet.split('\n');
    let mut text = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        text.push('\n');
        text.push_str(base);
        if let Some(line) = line.strip_prefix('\t') {
            text.push_str(&unit);
            text.push_str(line);
        } else {
            text.push_str(line);
        }
    }
    text.replace("$EXPR$", &escaped)
}

const MARKER: &str = "tempestPostfix";

pub fn template(payload: &ItemPayload) -> Option<&'static Template> {
    let key = payload.raw.get(MARKER)?.get("key")?.as_str()?;
    TEMPLATES.iter().find(|template| template.key == key)
}

pub fn rows(
    context: &Context,
    enabled: bool,
    disabled_list: &str,
    typescript: bool,
    caret: usize,
    version: u64,
) -> Vec<ItemAnswer> {
    if !enabled {
        return Vec::new();
    }
    let disabled = disabled(disabled_list);
    TEMPLATES
        .iter()
        .filter(|template| !disabled.contains(template.key))
        .filter_map(|template| {
            let ranges: Vec<Range<usize>> = template
                .applicable(context, typescript)
                .map(|candidate| candidate.range.clone())
                .collect();
            let first = ranges.first()?;
            Some(ItemAnswer {
                payload: ItemPayload {
                    label: format!(".{}", template.key),
                    label_detail: None,
                    label_description: None,
                    kind: 15, // CompletionItemKind::Snippet
                    detail: Some(template.description.into()),
                    documentation: None,
                    deprecated: false,
                    preselect: false,
                    sort_text: Some(format!("~{}", template.key)),
                    filter_text: template.key.into(),
                    // The live expression and its indentation are substituted on acceptance.
                    insert: template.snippet.into(),
                    snippet: true,
                    edit_text: None,
                    raw: Arc::new(
                        serde_json::json!({ (MARKER): { "key": template.key, "ranges": ranges } }),
                    ),
                },
                ranges: ItemRanges {
                    version,
                    main: MainEdit::Range(first.start..caret),
                    additional: Additional::Valid(Vec::new()),
                },
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::snippet;
    use tempest_syntax::{SyntaxState, language_for_path};
    use tempest_text::Buffer;

    fn at(source: &str) -> Context {
        let buffer = Buffer::new(source);
        let tree = SyntaxState::new(language_for_path("x.ts").unwrap(), &buffer).unwrap();
        tempest_syntax::postfix::context(&tree.snapshot(), &buffer, source.rfind('.').unwrap())
            .unwrap()
    }

    fn expand(
        template: &Template,
        expression: &str,
        primary: bool,
        base: &str,
        spaces: bool,
    ) -> String {
        snippet::parse(&body(
            template,
            expression,
            primary,
            base,
            &Indentation {
                size: 2,
                tab_width: 2,
                insert_spaces: spaces,
            },
        ))
        .text
    }

    #[test]
    fn postfix_excludes_return_outside_functions() {
        assert!(
            TEMPLATES
                .iter()
                .find(|item| item.key == "return")
                .unwrap()
                .applicable(&at("export {}; value.return;"), true)
                .next()
                .is_none()
        );
        assert!(
            TEMPLATES
                .iter()
                .find(|item| item.key == "return")
                .unwrap()
                .applicable(&at("function f() { value.return; }"), true)
                .next()
                .is_some()
        );
    }

    #[test]
    fn postfix_excludes_declarations_in_unbraced_bodies() {
        for source in [
            "if (ready) value.const;",
            "if (ready) ok(); else value.let;",
            "for (;;) value.var;",
            "while (ready) value.const;",
            "do value.const; while (ready);",
            "for (const item of items) value.let;",
        ] {
            for template in TEMPLATES
                .iter()
                .filter(|item| matches!(item.key, "const" | "let" | "var"))
            {
                assert!(
                    template.applicable(&at(source), true).next().is_none(),
                    "{source} .{}",
                    template.key
                );
            }
        }
        assert!(
            TEMPLATES
                .iter()
                .find(|item| item.key == "const")
                .unwrap()
                .applicable(&at("if (ready) { value.const; }"), true)
                .next()
                .is_some()
        );
    }

    #[test]
    fn postfix_excludes_conditionals_that_would_capture_an_else() {
        for source in [
            "if (ready) value.if; else recover();",
            "if (ready) while (working) value.if; else recover();",
        ] {
            for template in TEMPLATES
                .iter()
                .filter(|item| matches!(item.key, "if" | "notnull" | "else"))
            {
                assert!(
                    template.applicable(&at(source), true).next().is_none(),
                    "{source} .{}",
                    template.key
                );
            }
        }
        assert!(
            TEMPLATES
                .iter()
                .find(|item| item.key == "if")
                .unwrap()
                .applicable(&at("if (ready) value.if;"), true)
                .next()
                .is_some()
        );
    }

    #[test]
    fn every_postfix_template_expands() {
        let expected = [
            ("if", "if (x) {\n  \n}"),
            ("not", "!x"),
            ("for", "for (const item of x) {\n  \n}"),
            ("forof", "for (const item of x) {\n  \n}"),
            ("const", "const value = x;"),
            ("let", "let value = x;"),
            ("return", "return x;"),
            ("log", "console.log(x);"),
            ("await", "await x"),
            ("par", "(x)"),
            ("typeof", "typeof x"),
            ("notnull", "if (x !== null) {\n  \n}"),
            ("null", "if (x === null) {\n  \n}"),
            ("undefined", "if (x === undefined) {\n  \n}"),
            ("else", "if (!x) {\n  \n}"),
            ("forin", "for (const key in x) {\n  \n}"),
            ("fori", "for (let i = 0; i < x.length; i++) {\n  \n}"),
            ("var", "var value = x;"),
            ("arg", "fn(x)"),
            ("new", "new x()"),
            ("spread", "...x"),
            ("as", "x as Type"),
            ("switch", "switch (x) {\n  \n}"),
            ("throw", "throw x;"),
            ("instanceof", "x instanceof Type"),
        ];
        assert_eq!(TEMPLATES.len(), expected.len());
        for (key, text) in expected {
            let template = TEMPLATES
                .iter()
                .find(|template| template.key == key)
                .unwrap();
            assert_eq!(expand(template, "x", true, "", true), text, ".{key}");
        }
    }

    #[test]
    fn postfix_escapes_expressions_and_uses_the_file_indentation() {
        assert_eq!(
            expand(&TEMPLATES[0], r#"foo("$0\\}")"#, true, "  ", true),
            "if (foo(\"$0\\\\}\")) {\n    \n  }"
        );
        assert_eq!(
            expand(&TEMPLATES[0], "x", true, "\t", false),
            "if (x) {\n\t\t\n\t}"
        );
        assert_eq!(expand(&TEMPLATES[1], "x + y", false, "", true), "!(x + y)");
    }

    #[test]
    fn rules_and_settings_limit_postfix_rows() {
        fn offers(source: &str, key: &str, typescript: bool) -> bool {
            rows(&at(source), true, "", typescript, source.len(), 1)
                .iter()
                .any(|row| row.payload.filter_text == key)
        }

        assert!(offers("x.if", "if", true));
        assert!(!offers("let a = x.if", "if", true));
        assert!(offers("let a = x.not", "not", false));
        assert!(offers("async function f() { x.await }", "await", true));
        assert!(!offers("x.await", "await", true));
        assert!(offers("Box.new", "new", false));
        assert!(!offers("Box().new", "new", false));
        assert!(!offers("x.spread", "spread", false));
        assert!(offers("const x = {obj.spread}", "spread", false));
        assert!(!offers("const x = {obj.spread}", "par", false));
        assert!(offers("[x.spread]", "spread", false));
        assert!(offers("fn(x.spread)", "spread", false));
        assert!(offers("x.as", "as", true));
        assert!(!offers("x.as", "as", false));
        let context = at("x.if");
        assert!(rows(&context, false, "", true, 4, 1).is_empty());
        assert!(
            rows(&context, true, "if; not;", true, 4, 1)
                .iter()
                .all(|row| !matches!(row.payload.filter_text.as_str(), "if" | "not"))
        );
    }
}
