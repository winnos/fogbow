# JSON core

`tempest-json` is the native, gpui-free backend for recovering JSON, JSONC and
JSON5 parsing, schema validation, completion and hover. It implements the
JSON language support previously assigned to `vscode-json-language-server`
in the feature spec. The editor validates open JSON-family documents on its
background executor and publishes byte-range results to the document's
existing diagnostic store. The status bar identifies the selected schema.

## Analyze one document snapshot

The caller selects a `Mode`. Use `Mode::Json` for strict JSON such as
`package.json`, `Mode::Jsonc` for tsconfig, jsconfig and JSON ESLint config,
and `Mode::Json5` when the file format explicitly permits JSON5. JSONC accepts
comments and trailing commas. JSON5 also accepts syntax such as single-quoted
strings, unquoted property names and hexadecimal numbers.

The editor chooses the dialect by filename and extension.

| Dialect | Files |
| --- | --- |
| JSONC | `*.jsonc`, `tsconfig.json`, `tsconfig.*.json`, `jsconfig.json`, `jsconfig.*.json`, `.vscode/*.json`, `.devcontainer.json`, `.devcontainer/devcontainer.json`, `.eslintrc.json`, `.eslintrc`, `.tempest/run.json` |
| JSON5 | `*.json5`, `.babelrc` |
| JSON | Other `*.json`, including the remaining `.tempest/*.json`, and `.prettierrc` |

Tempest's resolved user `settings.json` and `keymap.json` paths use JSONC
and retain the `json` registry ID.

Extensionless `.eslintrc` and `.prettierrc` can contain YAML. The editor
enables JSON highlighting when the first token after whitespace, a BOM
and C-style comments is `{` or `[`. Other starting tokens leave the buffer
as plain text. The comment command still uses the filename's rules.

JSON and JSONC highlighting use the tree-sitter JSON grammar. JSON5
highlighting uses the `tempest-json` tokenizer. JSON5 folding and bracket
matching use the JSON grammar and can miss pairs in JSON5-specific syntax.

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

`hover(schemas, schema, &document, offset)` returns a `Hover` with a byte
range and Markdown for the key or value at the cursor. It follows the
same schema paths as completion and shows the schema title, its Markdown
or plain description, a matching enum value's description and deprecation
information when available. Hover skips comments and positions without
schema documentation.

## Convert byte ranges to LSP positions

`Diagnostic::range`, `CompletionItem::replace` and `Hover::range` are
half-open UTF-8 byte ranges. With UTF-16 position encoding, convert both
ends using `LineIndex::position`.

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

A mapping or catalogue pattern with `/` matches the project-relative path.
Other patterns match the basename. `*` stays within a path component and
`**` can match across directories. Within a consulted tier, an invalid
glob produces a warning and is skipped. If two matching mappings in the selected tier name different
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

Set `Resolver::restrict_document_schemas(Some(root))` to confine local
reads selected by a document's `$schema` to the project root. The check
uses canonical filesystem paths and applies to the schema and its local
references. A refused target produces a warning on the `$schema` value.
Pass `None` to lift the restriction.

Every tier checks bundled IDs and aliases first, including `tempest://`
and `vscode://` targets. Other HTTP and HTTPS targets use explicitly
registered schema text.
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

| Pattern | Short name | Explicit URI aliases |
| --- | --- | --- |
| `package.json` | `package` | `https://www.schemastore.org/package` |
| `tsconfig.json`, `tsconfig.*.json` | `tsconfig` | `http://json.schemastore.org/tsconfig`, `https://www.schemastore.org/tsconfig` |
| `jsconfig.json` | `jsconfig` | `https://www.schemastore.org/jsconfig` |
| `.eslintrc`, `.eslintrc.json` | `eslintrc` | |
| `.prettierrc`, `.prettierrc.json` | `prettierrc` | `http://json.schemastore.org/prettierrc` |
| ESLint schema reference only | `partial-eslint-plugins` | |
| `.babelrc`, `.babelrc.json`, `babel.config.json` | `babelrc` | `https://www.schemastore.org/babelrc` |
| `.vscode/launch.json` | `vscode-launch` | `vscode://schemas/launch` |
| `.vscode/tasks.json` | `vscode-tasks` | `vscode://schemas/tasks` |
| `.vscode/extensions.json` | `vscode-extensions` | |

The bundle filename is the short name followed by `.json`. The three
VS Code configuration schemas cover common fields, and their canonical
IDs use `tempest://schemas/<short-name>.json`. The path patterns select
these files in the project's `.vscode` directory.

`bundled()` returns the `BundledSchema` records. `bundled_by_name`
accepts the short name with or without `.json`. `bundled_for_uri`
accepts the canonical ID and any listed alias, with an optional empty
fragment. SchemaStore IDs also accept the `www.schemastore.org` and
`json.schemastore.org` hosts, HTTP and HTTPS, and an optional `.json`
suffix. Source revisions, hashes and licensing are recorded in
[the bundled schema provenance](../crates/tempest-json/schemas/PROVENANCE.md)
and [third-party notices](../THIRD-PARTY-NOTICES.md).

## Editor schema associations

Tempest checks a document's `$schema` first, then the first matching
`json.schemas` entry in user settings, then the
bundled catalogue. Entries use source order. A glob containing `/` matches
the project-relative path. Other globs match the filename. Targets can be
absolute paths, paths starting with `~/`, HTTP(S) URLs or catalogue short
names such as `package`. A URL outside the local catalogue or registered
schemas stays offline. Open JSON documents are checked again when the
mapping changes. See the example in [user settings](settings.md#settings).

Tempest generates fallback schemas for its own configuration paths from
the settings and action registries. `tempest://schemas/settings` describes
known settings, their defaults and their allowed ranges. The
`tempest://schemas/keymap` schema lists action identifiers with their titles
and accepts `null` for unbinding a key. Association uses the resolved user
configuration paths, including symlink targets.

## Editor completion and hover

Completion and hover use a committed text snapshot and the document's saved
schema set. The background executor parses the snapshot in the document's
dialect and calls `complete` or `hover` without accessing the resolver.

The editor wraps suggestions in its existing `CompletionAnswer`. It uses
the core byte range for the replacement, preserves deprecation, and uses
`markdownDescription` when available or plain-text `description` otherwise.
The `HoverAnswer` carries the core byte range and Markdown for the shared
hover card. Document tickets discard stale results. Both features require a
resolved schema and a valid UTF-8 document of at most 2 MiB with language
features enabled.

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
on the target. Hover applies the same precedence to descriptions.
Draft-2020-12 applies sibling assertions alongside `$ref`.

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
`$vocabulary`, `content*`, `defaultSnippets`, `errorMessage` and a bundled
meta-schema catalogue are outside this release.
