# JavaScript language level

Set the project language level in `.tempest/language-level.json`. The file
accepts JSONC, including comments and trailing commas. Both `level` and
`folders` are optional.

```jsonc
{
  // A folder may override the project level.
  "level": "es6",
  "folders": {
    "legacy": "es5.1",
    "legacy/modern": "latest",
  },
}
```

The core defines the order **ES5.1 < ES6+ < latest**. The configuration values
`"es5.1"`, `"es6"` and `"latest"` correspond to `Level::Es5_1`, `Level::Es6`
and `Level::Latest`. The LSP layer decides which language behavior to apply
for each value.

Folder keys are project-relative paths with `/` separators and ordinary
components. A trailing slash is removed when comparing keys. For a document,
the longest matching folder prefix wins by whole path components
(`Source::Folder`), followed by the project level (`Source::Project`), then
`Level::Latest` (`Source::Default`). The example gives `legacy/modern/app.js`
the level `latest`, `legacy/app.js` the level `es5.1` and a root-level
`app.js` the level `es6`.

Folder matching uses the document path relative to the canonical project
root after resolving symlinks. If `src/legacy` links to `vendor/legacy` inside
the project, an override for `vendor/legacy` applies to documents opened
through that link. Unsaved paths use their canonical existing prefix.

## LSP integration

Call `LanguageLevels::load(project_root)` once per project and reload it
when the configuration file changes. Call `resolve` with an absolute
document path. Its `Resolution` gives the `configured` level, the
`effective` level and the setting's `source`.

Documents opened with a `.jsx` or `.tsx` extension, matched
case-insensitively, upgrade from ES5.1 to ES6+. The result keeps `configured` at `Level::Es5_1`, sets `effective` to
`Level::Es6` and sets `jsx_upgraded` so the caller can show an informational
note. A caller that detects JSX in the content of a `.js` document can
call `Level::with_jsx` on the configured level. It returns the effective
level and whether an upgrade occurred.

The LSP consumer uses this setting for JavaScript documents. TypeScript
documents follow the `target` in `tsconfig.json`. The core can be called
from `tempest-lsp` because its only workspace dependency is
`tempest-project`.

## Diagnostics and edits

Invalid JSONC, invalid UTF-8, unknown or duplicate keys, invalid folder
paths, duplicate normalized folder paths, invalid levels and files over
1 MiB return `LangLevelError::Config`. The diagnostic includes the
configuration file and its one-based line and column. When loading returns
a configuration diagnostic, the LSP consumer shows it and uses
`Level::Latest` for every file until a valid configuration loads.

A path outside the canonical root returns `LangLevelError::OutsideProject`.
Filesystem errors, including a configuration path that is a directory,
return `LangLevelError::Io`. Reading and writing the local data requires
no project trust.

The future settings UI can call `set_project_level` and `set_folder_level`
with a level to set it or with `None` to remove it. The folder setter returns
`LangLevelError::InvalidFolder` for an invalid folder argument. Both writers
validate the existing file and publish plain JSON inside the canonical
project root. An advisory lock on the settings directory serializes edits.
Setting an unchanged value preserves the existing file and its JSONC comments.
Publishing a changed value drops JSONC comments.
