# Framework mapping

`tempest-frameworks` resolves the framework for a file in a project. Create a
resolver with `Frameworks::auto(project_root)` and call `resolve` with an absolute
file path. The file can be unsaved. The resolver follows symlinks in the existing
part of the path and returns `FrameworksError::OutsideProject` for a path that
resolves outside the canonical project root.

`resolve` returns a `Resolved` value with the framework and its source, or `None`
if it finds no framework. The `.vue`, `.svelte` and `.astro` extensions take
precedence and produce `Source::Extension`. For other files, the resolver walks
from the file's directory up to and including the project root, then uses the
first `package.json` that declares a supported framework. A manifest without a
framework declaration leaves the search to its parent. `Source::Manifest`
identifies the manifest that supplied the result.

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

The crate reads local manifests without project trust because it only inspects
data. Each manifest is limited to 1 MiB and parsed as strict JSON. The resolver
skips unreadable, oversized or invalid manifests and any manifest whose symlink
target lies outside the project. Consumers choose how to use the result for
features such as language servers and snippets.
