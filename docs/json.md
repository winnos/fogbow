# JSON core

`tempest-json` is the native, gpui-free backend for recovering JSON, JSONC and
JSON5 parsing, schema validation and completion. It implements the JSON
language support previously assigned to `vscode-json-language-server` in the
feature spec. Editor wiring and an LSP front end are follow-up work.

## Analyze one document snapshot

The caller selects a `Mode`. Use `Mode::Json` for strict JSON such as
`package.json`, `Mode::Jsonc` for tsconfig, jsconfig and JSON ESLint config,
and `Mode::Json5` when the file format explicitly permits JSON5. JSONC accepts
comments and trailing commas. JSON5 also accepts syntax such as single-quoted
strings, unquoted property names and hexadecimal numbers.

Extensionless `.eslintrc` and `.prettierrc` can contain YAML. Run the JSON
path for these files only when the first token after whitespace, BOM and
comments is `{` or `[`. The public `tokenize` function and `TokenKind` can
help the caller identify that token.

Use one `Resolver` across edits to reuse compiled schemas. The source, ranges
and cursor should be from the same document version. Local resolution can
perform synchronous filesystem I/O. Run it on the language-service worker
and apply the editor's folder trust policy before allowing local reads.

```rust
use std::path::Path;

use tempest_json::{
    CompletionItem, Diagnostic, Document, LineIndex, Mappings, Mode, Resolved, Resolver,
    complete, parse, validate,
};

pub fn analyze(
    resolver: &mut Resolver,
    path: &Path,
    project_root: &Path,
    source: &str,
    mode: Mode,
    mappings: &Mappings,
    cursor: Option<(u32, u32)>,
) -> (Vec<Diagnostic>, Vec<CompletionItem>) {
    let document: Document<'_> = parse(source, mode);
    let mut diagnostics = document.diagnostics().to_vec();
    let Resolved {
        schema,
        diagnostics: resolution_diagnostics,
        ..
    } = resolver.resolve(path, project_root, &document, mappings);
    diagnostics.extend(resolution_diagnostics);

    let Some(schema) = schema else {
        return (diagnostics, Vec::new());
    };
    let schemas = resolver.schemas();
    diagnostics.extend(validate(schemas, schema, &document));

    let positions = LineIndex::new(source);
    let items = cursor
        .and_then(|(line, utf16_column)| positions.offset(line, utf16_column))
        .map(|offset| complete(schemas, schema, &document, offset))
        .unwrap_or_default();
    (diagnostics, items)
}
```

Diagnostics are merged from syntax parsing, schema resolution and schema
validation. Map `Severity::Error`, `Severity::Warning` and `Severity::Info`
to the front end's corresponding levels. Validation diagnostics can also
carry the schema keyword and a JSON Pointer in `schema_path`. The parser
recovers around incomplete input so completion and validation can use the
same tree during edits.

A `CompletionItem` provides a label, a property or value kind, the exact
`insert_text` and a `replace` range. Apply the replacement to the matching
document snapshot. `Documentation` identifies Markdown through its
`markdown` field and otherwise contains plain text. Completion can also mark
a suggestion deprecated. It suggests new properties alongside literal
values from `enum`, `const`, `default`, `examples`, boolean and null schemas.

## Convert byte ranges to LSP positions

`Diagnostic::range` and `CompletionItem::replace` are half-open UTF-8 byte
ranges. With UTF-16 position encoding, convert both ends using
`LineIndex::position`.

```rust
use std::ops::Range;

use tempest_json::{LineIndex, Position};

pub fn lsp_range(index: &LineIndex<'_>, range: Range<usize>) -> ((u32, u32), (u32, u32)) {
    let start: Position = index.position(range.start);
    let end = index.position(range.end);
    ((start.line, start.utf16_column), (end.line, end.utf16_column))
}
```

Lines and columns are zero-based. `Position::utf8_column` gives the column in
bytes when the caller uses UTF-8. `LineIndex` recognizes LF, CRLF and lone CR.
A leading BOM occupies bytes and contributes zero columns. For an incoming
UTF-16 cursor, `LineIndex::offset` returns `None` for a missing line, a column
past the end of a line or a column inside a surrogate pair. Apply protocol
clamping rules in the LSP front end before asking for completion.

## Resolve a schema offline

Pass an absolute document path or a path relative to `project_root` to
`Resolver::resolve`. The selected `SchemaSource` and target appear in
`Resolved::source` and `Resolved::uri` even if that schema is unavailable.

1. A root `$schema` string.
2. The first matching `Mapping` in `Mappings::project`.
3. The first matching `Mapping` in `Mappings::user`.
4. The bundled catalogue.

A pattern with `/` matches the project-relative path. Other patterns match
the basename. `*` stays within a path component and `**` can match across
directories. Within a consulted tier, an invalid glob produces a warning
and is skipped. If two matching mappings in the selected tier name different
targets, one warning at the document start names the first two distinct
targets. Higher tiers take precedence silently. An unavailable candidate still
wins its tier.

A relative local target is based on the document's directory for `$schema`
and on the project root for a project mapping. User mappings require an
absolute path. Absolute local `file://` URLs can use percent escapes.
The resolver reads regular files up to 8 MiB and caches their compiled result
by retrieval URI, canonical path, file length and modification time. Unreadable,
invalid or oversized root schemas produce a warning. For a local root schema,
the resolver follows references to up to 32 additional local file URIs per
resolution, including relative paths and file URIs with fragments.

HTTP and HTTPS targets use embedded or explicitly registered schema text.
`Resolver::add_schema(&mut self, uri: &str, text: &str)` returns a
`Result<SchemaId, SchemaError>` and is also the entry point for supplying
external reference targets. A successful replacement invalidates the old
`SchemaId`. Use the ID immediately with `Resolver::schemas()`, which returns
the `SchemaSet`, and resolve again after a new edit or schema replacement.

Unknown HTTP or HTTPS document schemas yield one info diagnostic on the
`$schema` value or at the document start for mappings. Recognized
draft meta-schema URIs resolve quietly when their text has not been supplied.
Validation emits one info diagnostic per unresolved `$ref` target. URI userinfo
is omitted from diagnostics and from the selected URI returned by the resolver.
The resolver uses registered schema text for remote references.

## Bundled catalogue

| Files matched | Embedded schema |
| --- | --- |
| `package.json` | `package.json` |
| `tsconfig.json`, `tsconfig.*.json` | `tsconfig.json` |
| `jsconfig.json` | `jsconfig.json` |
| `.eslintrc`, `.eslintrc.json` | `eslintrc.json` |
| `.prettierrc`, `.prettierrc.json` | `prettierrc.json` |
| ESLint schema reference only | `partial-eslint-plugins.json` |

`bundled()` returns the `BundledSchema` records. `bundled_for_uri` recognizes
both SchemaStore hosts, HTTP and HTTPS, an optional `.json` suffix and an
optional empty fragment. The source bytes, revision, hashes and licensing are
recorded in [the SchemaStore provenance](../crates/tempest-json/schemas/PROVENANCE.md)
and [third-party notices](../THIRD-PARTY-NOTICES.md).

## Validation coverage

`Draft::Draft7` is the default. Draft-04 and draft-06 use draft-07 coverage with
legacy `id` and boolean exclusive bounds supported. Draft-2019-09 uses the
`Draft::Draft2020` evaluator, whose keyword behavior follows draft-2020-12.

- Structure and logic cover schema IDs, local references and anchors,
  definitions, `allOf`, `anyOf`, `oneOf`, `not` and `if`/`then`/`else`.
- Value assertions cover `type`, `enum`, `const`, string lengths in Unicode
  code points, `pattern`, numeric bounds and `multipleOf`.
- Object assertions cover properties, pattern properties, additional
  properties, property names, required keys and property counts. Draft-07
  supports `dependencies`. Draft-2020-12 supports `dependentRequired`,
  `dependentSchemas` and `unevaluatedProperties`.
- Array assertions cover length, uniqueness and `contains`. Draft-07
  supports tuple or homogeneous `items` and `additionalItems`.
  Draft-2020-12 supports `prefixItems`, `items`, `minContains`,
  `maxContains` and `unevaluatedItems`.

A draft-07 `$ref` supersedes sibling validation assertions. Sibling
annotations are available for completion and take precedence over annotations
on the target. Draft-2020-12 applies sibling assertions alongside `$ref`.

Regexes use Rust's bounded, search-style engine with ASCII digit and word
classes for `\d` and `\w`. An unsupported ECMA pattern such as lookaround
passes the `pattern` assertion. Unsupported `patternProperties` patterns
cover every key without evaluating their subschema. A branch that passes due
to that coverage cannot by itself establish a `oneOf` conflict. Numeric
comparisons use `f64` precision.

Missing and error placeholders pass through validation while the user types.
An active pair of schema and instance location terminates a reference cycle.
After 128 evaluation levels, a deeper branch passes and validation emits one
warning at the document start.

`format` is an annotation. Dynamic and recursive reference keywords,
`$vocabulary`, `content*`, `defaultSnippets`, `errorMessage`, a standalone
hover API and a bundled meta-schema catalogue are outside this release.
