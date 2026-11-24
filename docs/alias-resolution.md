# Import alias resolution

`tempest-resolve` maps a bare import specifier and its importing file to an
existing file and reports which configuration resolved it. Every call reloads
the trust store and requires approval of the canonical project root before
reading configuration. Config files must resolve inside that root. Resolution
uses the local filesystem, keeps no persistent data, and makes no network
requests. The editor UI is a later milestone.
[Public exports](../crates/tempest-resolve/src/lib.rs)

## Lookup order

1. **TypeScript or JavaScript `paths`.** Walk up from the importer's directory
   to the project root and use the nearest `tsconfig.json` or `jsconfig.json`,
   preferring `tsconfig.json` in the same directory. An exact key beats a
   single-wildcard key. Among matching wildcards, the longest prefix wins.
   Try the chosen key's targets in order, relative to the effective `baseUrl`
   or to the configuration that defines `paths`.
2. **Bundler aliases.** Look for Vite configs first, then webpack configs.
   For each bundler, search from the importer's directory up to the root.
   Relative alias targets are based at the config file's directory. For Vite,
   a slash-prefixed string target also uses that directory when the absolute
   path has no file or directory on disk.
3. **TypeScript or JavaScript `baseUrl`.** Try the bare specifier relative to
   `baseUrl`, which is relative to the config file that defines it.

Each candidate is tried as written, then with `.ts`, `.tsx`, `.d.ts`, `.js`,
`.jsx`, `.mts`, `.cts`, `.mjs`, `.cjs` and `.json` appended in that order.
A missing JS-family file can also resolve by replacing its extension with
`.ts`, `.tsx`, `.mts` or `.cts`. For a directory, the same appended-extension
order is tried on its `index` file.
[Lookup implementation](../crates/tempest-resolve/src/resolve.rs) · [File probing](../crates/tempest-resolve/src/probe.rs)

## TypeScript configuration

The resolver supports JSONC, relative `extends` and package `extends` via
ancestor `node_modules` directories. For a bare package it uses the package
manifest's `tsconfig` field when present, or the package's `tsconfig.json`.
For a package subpath it tries the path as written, then with `.json`.
`extends` arrays apply in order and the local options apply last. A new
`paths` object replaces an inherited one in full.

When the nearest `tsconfig.json` and its `extends` chain provide neither
`paths` nor `baseUrl`, the resolver checks its `references` in order for the
first referenced config that provides either option. A reference can name a
file or a directory containing `tsconfig.json`. The config chain is capped at
16 files. `include` and `files` are outside this lookup.
[TypeScript config loader](../crates/tempest-resolve/src/tsconfig.rs)

## Static Vite and webpack aliases

The resolver parses JavaScript or TypeScript with tree-sitter and executes no
config code. It reads literal objects from `export default` or
`module.exports`, including literal objects passed to `defineConfig` or
returned directly by a simple config function. `resolve.alias` can be an
object map or an array of `{ find, replacement }` entries with string `find`
values. The first match in declaration order wins for both Vite and webpack.
Webpack also accepts ordered `{ name, alias, onlyModule? }` entries with a
string target. A webpack object key ending in `$` or a list entry with
`onlyModule: true` requires an exact match. Other keys can match a whole
specifier or a slash-delimited prefix.
[Vite alias options](https://vite.dev/config/shared-options.html#resolve-alias) · [webpack alias options](https://webpack.js.org/configuration/resolve/#resolvealias) · [webpack resolver alias order](https://github.com/webpack/enhanced-resolve/blob/main/lib/AliasUtils.js)

Supported targets include string literals, template literals with only
`${__dirname}` substitutions, `path.resolve(__dirname, …)` and
`path.join(__dirname, …)` with string arguments, and
`fileURLToPath(new URL("./relative/path", import.meta.url))`. Named `resolve`
and `join` imports from `path` or `node:path` are also recognized.

`Unsupported` records config locations for forms the resolver could not read
statically, such as regex `find` values, spreads and computed replacements.
A spread in the config object, the `resolve` object, or the alias collection
or its entries prevents that config from supplying an alias resolution.
These diagnostics are returned with `ResolveError::NotFound` when no lookup succeeds. To
make a computed alias available to the editor, declare an equivalent mapping
in `compilerOptions.paths`. [Bundler parser](../crates/tempest-resolve/src/bundler.rs)
