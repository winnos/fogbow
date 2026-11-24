# CSS Modules

`tempest-cssmodules` extracts classes from CSS, SCSS and Less module stylesheets.
`Dialect::from_path` recognizes `.module.css`, `.module.scss` and `.module.less`.
Use `CssModule::parse(text, dialect)` with the current stylesheet buffer.

## Extraction

`classes()` returns one `Class` per decoded name and `ClassMode` in order of
first occurrence. Each `Location` refers to the original class token, including
the dot or the complete `&-suffix`. Ranges, lines and columns are zero-based.
Ranges and columns count UTF-8 bytes. For example, `.a\:b` has the name `a:b` and
its range still covers `.a\:b`. Offsets include any leading BOM, and lines count
LF in both LF and CRLF buffers.

- Every class in a style selector is collected, including classes in
  `:not()`, `:is()`, `:where()` and `:has()`. Each repeated occurrence has its
  own location. The first is the primary location.
- `:global(...)` and `:local(...)` set the scope inside their parentheses.
  Bare `:global` and `:local` set the scope through the end of the current
  selector alternative or until the next scope keyword. A top-level comma
  resets the selector's scope. `ClassMode::Global` is available for inspection.
  Only `ClassMode::Local` contributes to completion and definition results.
- A `composes` declaration attaches a `Composition` to each class written or
  formed by suffix concatenation in that rule. `ComposesFrom` describes a local
  reference, a global reference or a file specifier. Each declaration stays in
  source order. The export table contains the rule's own class names.
- Nested rules inherit the parent's trailing scope. With a parent reference,
  tokens before `&` start local and the inherited scope applies from `&`
  onward, subject to explicit scope keywords. SCSS and Less concatenate a
  suffix onto each parent alternative ending in a class. Conditional blocks
  such as `@media` and `@supports` retain the enclosing rule.

### Static limits

- Selectors with `#{...}` or `@{...}` interpolation in the selector tokens are
  skipped along with their bodies.
- `&-suffix` needs a class as the last simple selector of the parent. Plain CSS
  supports nested class tokens and omits suffix concatenation.
- The extractor deduplicates parent alternatives by their last class and
  trailing scope. Beyond 256 distinct pairs, that parent produces no
  `&-suffix` classes. Classes written literally still have locations.
- SCSS `@include` content blocks and `@if`, `@else`, `@each`, `@for` and
  `@while` expose the literal rules inside them. Evaluation and generated loop
  output are outside the extractor. `@at-root` resets the parent.
- SCSS mixin and function bodies, Less mixin definitions and detached rulesets,
  and SCSS placeholder alternatives are skipped. A rule with only placeholder
  alternatives has its body skipped as well.
- Classes reachable only through mixin calls, `@extend` or Less `&:extend()`
  are outside the static result.
- Imported stylesheets from `@import`, `@use`, `@forward` and file-based
  `composes` remain separate. The extractor follows no references.
- `@value`, ID selectors and keyframe names are outside the class export
  surface. Bodies of `@keyframes`, `@font-face` and `@page` are skipped.
- Indented `.module.sass` and CSS-in-JS are outside the supported dialects.

## Export conventions

Pass a `Convention` with each query. The default is `CamelCase`.

| Convention | Keys for `.foo-bar` | Keys for `.foo_bar` |
| --- | --- | --- |
| `AsIs` | `foo-bar` | `foo_bar` |
| `CamelCase` | `foo-bar`, `fooBar` | `foo_bar`, `fooBar` |
| `CamelCaseOnly` | `fooBar` | `fooBar` |
| `Dashes` | `foo-bar`, `fooBar` | `foo_bar` |
| `DashesOnly` | `fooBar` | `foo_bar` |

The dash modes consume runs of hyphens and uppercase the next character. The
camelCase modes also consume underscores. A final separator run stays. The
transform preserves existing case outside separator runs and treats case
boundaries as ordinary text. Bundlers that split case boundaries or normalize
the first letter can differ. For example, Tempest produces `FooBarBaz` from
`.FooBar-baz`, `fooBARBaz` from `.fooBAR-baz`, and `foo-` from `.foo-`.

## Completion and go-to-definition

1. Call `member_at(project_root, importer, source, offset)` with the absolute
   JS or TS path and its current source text. Convert UTF-16 editor positions
   to UTF-8 byte offsets in the caller. The query uses the existing JS/TS
   grammar from [tempest-syntax](../crates/tempest-syntax/src/lib.rs).
2. Read the `CssModuleImport` from the returned `MemberQuery`. For `./` and
   `../` specifiers, its `path` is populated only if the result stays inside
   the canonical project root. That check includes existing and dangling
   symlinks. A confined path can refer to an unsaved stylesheet. For
   non-relative aliases such as
   `@/button.module.css`, the UI can pass the `specifier` to
   [tempest-resolve](../crates/tempest-resolve/src/lib.rs) under its project-trust
   rules. If confinement rejects a relative import, skip it.
3. Get the stylesheet buffer or file text in the caller and pass it to
   `CssModule::parse` with the import's `dialect`.
4. Call `completions(convention, &query.prefix)` and replace `query.replace`
   with the selected `Completion` label. Completion uses a case-sensitive
   prefix and accepts only valid JavaScript identifier names for dot access.
   One item represents each label. Its original class is the first class
   contributing that label, and its locations include every contributing
   class in source order.
5. Call `definitions(&source[query.replace], convention)` and navigate in
   the same stylesheet. The query accepts any exported key, including keys
   with hyphens. Convert stylesheet byte positions back to editor coordinates
   in the caller.

`member_at` recognizes dotted access on default and namespace imports,
including an incomplete trailing dot. Bracket access, local binding shadowing
and `require()` are outside this query. The UI can merge these results with
language-server completions and definitions. The
[layering gate](../scripts/check-layering.sh) excludes the transitive
`tempest-syntax` dependency from `tempest-lsp`, so the integration belongs in
`tempest-ui`.

## Parser choice

The stylesheet extractor is hand-written and dialect-aware. It can keep
classes from valid rules around an incomplete edit and use the original
buffer offsets directly. The CSS, SCSS and Less tree-sitter grammars would add
three generated parsers and node schemas. They would still require the
CSS Modules semantic pass for scope, suffixes and compositions. The SCSS and
Less packages considered during design also used older binding conventions
and shipped without license texts.

The multi-dialect Rust parser raffia would add a dependency and an AST
traversal. In the version evaluated during design, a fatal parse error
returned no tree and leading BOM handling required offset adjustment.
Reevaluate stylesheet grammar reuse if syntax highlighting already supplies
compatible trees. Broader static syntax coverage could justify a fuller
parser such as raffia, while Sass or Less evaluation would call for a
compiler.
