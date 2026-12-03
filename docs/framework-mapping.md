# Framework mapping

`tempest-frameworks` resolves the framework for a file in a project. Create a
resolver with `Frameworks::load(project_root)` and call `resolve` with an absolute
file path. The file can be unsaved. Resolution uses the canonical path for the
existing portion. Paths outside the canonical project root return
`FrameworksError::OutsideProject`.

`resolve` returns a `Resolved` value with the framework and its source, or `None`
if it finds no framework. The resolver uses these sources in order.

1. The first matching `.tempest/frameworks.json` rule produces `Source::Rule`
   with the rule's zero-based index.
2. The `.vue`, `.svelte` and `.astro` extensions produce `Source::Extension`.
3. The resolver walks from the file's directory up to and including the project
   root and uses the first `package.json` that declares a supported framework.
   A manifest without a framework declaration leaves the search to its parent.
   `Source::Manifest` identifies the manifest that supplied the result.

Within a manifest, string values in `dependencies`, `devDependencies` and
`peerDependencies` count as declarations. The first framework in this order
wins across all three sections.

| Framework | Packages |
| --- | --- |
| Astro | `astro` |
| Angular | `@angular/core` |
| Svelte | `svelte`, `@sveltejs/kit` |
| Vue | `vue`, `nuxt` |
| React | `react`, `next` |

The crate reads local configuration and manifests without project trust because
it only inspects data. Each manifest is limited to 1 MiB and parsed as strict
JSON. The resolver skips unreadable, oversized or invalid manifests and any
manifest whose symlink target lies outside the project. Consumers choose how to
use the result for features such as language servers and snippets.

## Project rules

Save an ordered `frameworks` array in `.tempest/frameworks.json`. The file uses
JSONC and supports comments and trailing commas.

```jsonc
{
  "frameworks": [
    { "files": ["apps/admin/**"], "framework": "angular" },
    { "files": ["apps/shop/**/*.tsx", "packages/ui/**/*.tsx"], "framework": "react" },
  ],
}
```

Each `files` array contains one or more string globs. A rule matches if any of
its globs matches. Globs are case-sensitive and match project-relative paths
with `/` separators. For example, `*.svelte` matches only at the root and
`**/*.svelte` also matches nested files. Supported framework names are `vue`,
`angular`, `react`, `svelte` and `astro`.

Invalid JSONC, unknown keys, missing fields, empty `files` arrays, non-string
entries, invalid globs and unknown framework names return
`FrameworksError::Config` with the file, line and column. The configuration file
is limited to 1 MiB and its canonical path must stay under the project root.
A missing file means an empty rule set. After reporting a configuration
diagnostic, the caller can explicitly use `Frameworks::auto(project_root)` to
use extensions and manifests alone.

The framework language-server host provides Vue and Svelte document sessions. Angular file mapping is used by the Angular template integration.
