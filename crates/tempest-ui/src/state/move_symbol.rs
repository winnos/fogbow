//! Destination and conflict checks for a TypeScript move refactoring.
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt, fs,
    io::ErrorKind,
    ops::Range,
    path::{Path, PathBuf},
};
use tempest_lsp::{
    code_action::{Action, Delivered, EditSource},
    command::NO_REFACTOR_EDITS,
    rpc::Error,
    workspace_edit::{Operation, TextEdit},
};
use tempest_syntax::{SyntaxState, TreeSnapshot, language_for_path, top_level};
use tempest_text::Buffer;

pub(crate) const TITLE: &str = "Move to File…";
pub(crate) const HINT: &str = "Choose a destination file";
pub(crate) const NEW_FILE: &str = "New File…";
pub(crate) const SAME_FILE: &str = "Choose a different file";
pub(crate) const NO_CHANGES: &str = "TypeScript returned no changes for this move";

pub(crate) fn is_move(action: &Action) -> bool {
    matches!(
        action.kind.as_deref(),
        Some("refactor.move.file" | "refactor.move.newFile")
    )
}

/// Keep server-supplied Move actions only at an eligible declaration or selection.
pub fn retain_eligible_actions(actions: &mut Vec<Action>, eligible: impl FnOnce() -> bool) {
    if actions.iter().any(is_move) && !eligible() {
        actions.retain(|action| !is_move(action));
    }
}

const TYPESCRIPT: &[&str] = &["ts", "tsx", "mts", "cts"];
const JAVASCRIPT: &[&str] = &["js", "jsx", "mjs", "cjs"];

fn family(path: &Path) -> Option<&'static [&'static str]> {
    let ext = path.extension()?.to_str()?;
    let name = path.file_name()?.to_str()?;
    if [".d.ts", ".d.mts", ".d.cts"]
        .iter()
        .any(|end| name.ends_with(end))
    {
        None
    } else if TYPESCRIPT.contains(&ext) {
        Some(TYPESCRIPT)
    } else if JAVASCRIPT.contains(&ext) {
        Some(JAVASCRIPT)
    } else {
        None
    }
}

pub(crate) fn is_script(path: &Path) -> bool {
    family(path).is_some()
}

fn compatible(source: &Path, target: &Path, has_jsx: bool) -> bool {
    is_script(target)
        && family(source) == family(target)
        && (!has_jsx
            || matches!(
                target.extension().and_then(|ext| ext.to_str()),
                Some("tsx" | "jsx")
            ))
}

pub(crate) fn targets(
    index: &[PathBuf],
    source: &Path,
    has_jsx: bool,
    excluded: &Excludes,
) -> Vec<PathBuf> {
    index
        .iter()
        .filter(|target| {
            target.as_path() != source
                && compatible(source, target, has_jsx)
                && !excluded.contains(target)
        })
        .cloned()
        .collect()
}

#[derive(Default)]
pub(crate) struct Excludes {
    base: PathBuf,
    patterns: Option<GlobSet>,
}

impl Excludes {
    /// Read the nearest tsconfig for the source. Pattern paths are relative to that config.
    pub(crate) fn read(root: &Path, source: &Path) -> Self {
        let Some((folder, source)) = source
            .ancestors()
            .skip(1)
            .take_while(|folder| folder.starts_with(root))
            .find_map(|folder| {
                fs::read_to_string(folder.join("tsconfig.json"))
                    .ok()
                    .map(|text| (folder, text))
            })
        else {
            return Self::default();
        };
        let mut globs = GlobSetBuilder::new();
        if let Some(exclude) = tempest_project::jsonc::parse("tsconfig.json", &source)
            .ok()
            .as_ref()
            .and_then(|value| value.as_object())
            .and_then(|object| object.get_array("exclude"))
        {
            for value in &exclude.elements {
                let Some(pattern) = value.as_string_lit() else {
                    continue;
                };
                let pattern = pattern.value.trim_start_matches("./").trim_end_matches('/');
                if !pattern.is_empty()
                    && let Ok(glob) = GlobBuilder::new(pattern).literal_separator(true).build()
                {
                    globs.add(glob);
                }
            }
        }
        Self {
            base: folder.strip_prefix(root).unwrap().into(),
            patterns: globs.build().ok(),
        }
    }

    fn contains(&self, relative: &Path) -> bool {
        self.patterns.as_ref().is_some_and(|globs| {
            relative
                .strip_prefix(&self.base)
                .is_ok_and(|path| path.ancestors().any(|part| globs.is_match(part)))
        })
    }
}

pub(crate) fn default_new_path(source: &Path, name: Option<&str>, has_jsx: bool) -> String {
    let ext = match (has_jsx, family(source) == Some(TYPESCRIPT)) {
        (true, true) => "tsx",
        (true, false) => "jsx",
        _ => source
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("ts"),
    };
    let folder = source.parent().unwrap_or_else(|| Path::new(""));
    let stem = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("symbol");
    let path = name.map(|name| folder.join(format!("{name}.{ext}")));
    path.filter(|path| path != source)
        .unwrap_or_else(|| folder.join(format!("{stem}-moved.{ext}")))
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PathError {
    Empty,
    Invalid,
    OutsideProject,
    MissingFolder,
    NotScript,
    Source,
    Exists,
    Excluded,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "Enter a destination file path",
            Self::Invalid => "Enter a valid file path",
            Self::OutsideProject => "Choose a path inside the project",
            Self::MissingFolder => "The destination folder does not exist",
            Self::NotScript => "Choose a compatible TypeScript or JavaScript extension",
            Self::Source => SAME_FILE,
            Self::Exists => "A file or folder already exists at that path",
            Self::Excluded => "That path is excluded by tsconfig.json",
        })
    }
}

pub(crate) fn validate_new_path(
    root: &Path,
    source: &Path,
    value: &str,
    has_jsx: bool,
    excluded: &Excludes,
) -> Result<PathBuf, PathError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(PathError::Empty);
    }
    if value.contains(['\0', '\r', '\n']) || value.ends_with('/') {
        return Err(PathError::Invalid);
    }
    let relative = Path::new(value);
    if relative.is_absolute() {
        return Err(PathError::OutsideProject);
    }
    let leaf = relative.file_name().ok_or(PathError::Invalid)?;
    let parent = root.join(relative.parent().ok_or(PathError::Invalid)?);
    let parent = parent
        .canonicalize()
        .map_err(|_| PathError::MissingFolder)?;
    if !parent.is_dir() {
        return Err(PathError::MissingFolder);
    }
    let path = parent.join(leaf);
    if path == source {
        return Err(PathError::Source);
    }
    check_destination(root, source, &path, has_jsx, excluded)?;
    match path.symlink_metadata() {
        Ok(_) => Err(PathError::Exists),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(path),
        Err(_) => Err(PathError::Invalid),
    }
}

pub(crate) fn check_destination(
    root: &Path,
    source: &Path,
    path: &Path,
    has_jsx: bool,
    excluded: &Excludes,
) -> Result<(), PathError> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| PathError::OutsideProject)?;
    if !compatible(source, path, has_jsx) {
        return Err(PathError::NotScript);
    }
    if excluded.contains(relative) {
        return Err(PathError::Excluded);
    }
    Ok(())
}

#[derive(Default)]
pub struct Moved {
    pub(crate) names: Vec<String>,
    pub(crate) default_export: bool,
    pub(crate) has_jsx: bool,
}

impl Moved {
    pub fn scan(
        path: &Path,
        buffer: &Buffer,
        tree: Option<TreeSnapshot>,
        range: Range<usize>,
    ) -> Option<Self> {
        let tree = tree.or_else(|| parse(path, buffer))?;
        let module = top_level::scan(&tree, buffer);
        let statement_at_name = module
            .declarations
            .iter()
            .find(|declaration| {
                declaration.name_range.start <= range.start
                    && range.end <= declaration.name_range.end
            })
            .map(|declaration| &declaration.range);
        if statement_at_name.is_none()
            && (range.is_empty() || !top_level::covers_statements(&tree, &range))
        {
            return None;
        }
        let selected = |statement: &Range<usize>| {
            if let Some(at_name) = statement_at_name {
                statement == at_name
            } else {
                range.start <= statement.start && statement.end <= range.end
            }
        };
        let mut names = Vec::new();
        for declaration in &module.declarations {
            if selected(&declaration.range) && !names.contains(&declaration.name) {
                names.push(declaration.name.clone());
            }
        }
        let default_export = module.default_exports.iter().any(selected);
        if names.is_empty() && !default_export {
            return None;
        }
        Some(Self {
            default_export,
            has_jsx: top_level::contains_jsx(&tree, range),
            names,
        })
    }
}

pub(crate) fn parse(path: &Path, buffer: &Buffer) -> Option<TreeSnapshot> {
    Some(
        SyntaxState::new(language_for_path(path)?, buffer)
            .ok()?
            .snapshot(),
    )
}

pub fn conflict(
    moved: &Moved,
    target: &top_level::Module,
    source: &Path,
    destination: &Path,
    label: &Path,
) -> Option<String> {
    let label = label.display();
    for name in &moved.names {
        if target.declarations.iter().any(|item| &item.name == name) {
            return Some(format!("{name} is already declared in {label}"));
        }
        if target
            .imports
            .iter()
            .any(|item| &item.name == name && !imports_source(&item.module, destination, source))
        {
            return Some(format!("{name} is already imported in {label}"));
        }
        if target.exports.iter().any(|item| &item.name == name) {
            return Some(format!("{name} is already exported in {label}"));
        }
    }
    (moved.default_export && !target.default_exports.is_empty())
        .then(|| format!("{label} already has a default export"))
}

fn imports_source(specifier: &str, destination: &Path, source: &Path) -> bool {
    resolve_relative_module(specifier, destination, |candidate| {
        candidate
            .is_file()
            .then(|| candidate.canonicalize().ok())
            .flatten()
    })
    .is_some_and(|path| path == source)
}

pub(crate) fn wildcard_conflict(
    moved: &Moved,
    target: &top_level::Module,
    source: &Path,
    destination: &Path,
    label: &Path,
    open_buffers: &HashMap<PathBuf, Buffer>,
) -> Option<String> {
    const MAX_DEPTH: usize = 3;

    if target.wildcard_exports.is_empty() || moved.names.iter().all(|name| name == "default") {
        return None;
    }
    let mut visited = HashSet::from([destination.to_owned()]);
    let mut pending = VecDeque::new();
    let mut enqueue = |specifiers: &[String], importer: &Path, depth, pending: &mut VecDeque<_>| {
        for specifier in specifiers {
            let path = resolve_relative_module(specifier, importer, |candidate| {
                if let Ok(path) = candidate.canonicalize() {
                    return (open_buffers.contains_key(&path) || path.is_file()).then_some(path);
                }
                let path = candidate
                    .parent()?
                    .canonicalize()
                    .ok()?
                    .join(candidate.file_name()?);
                open_buffers.contains_key(&path).then_some(path)
            });
            if let Some(path) = path
                && visited.insert(path.clone())
            {
                pending.push_back((path, depth));
            }
        }
    };
    enqueue(&target.wildcard_exports, destination, 1, &mut pending);
    while let Some((path, depth)) = pending.pop_front() {
        let buffer = open_buffers.get(&path).map(Buffer::snapshot).or_else(|| {
            fs::read_to_string(&path)
                .ok()
                .map(|text| Buffer::new(&text))
        });
        let Some(buffer) = buffer else { continue };
        let Some(language) = language_for_path(&path) else {
            continue;
        };
        let Ok(syntax) = SyntaxState::new(language, &buffer) else {
            continue;
        };
        let module = top_level::scan(&syntax.snapshot(), &buffer);
        let from_source = path == source;
        if let Some(name) = moved.names.iter().find(|name| {
            if name.as_str() == "default" {
                return false;
            }
            module.exports.iter().any(|item| {
                &item.name == *name
                    && (!from_source
                        || item.module.is_some()
                        || aliases_local_export(&syntax, &buffer, name))
            }) || (!from_source
                && module
                    .declarations
                    .iter()
                    .any(|item| item.exported && &item.name == *name))
        }) {
            return Some(format!("{name} is already exported in {}", label.display()));
        }
        if depth < MAX_DEPTH {
            enqueue(&module.wildcard_exports, &path, depth + 1, &mut pending);
        }
    }
    None
}

fn aliases_local_export(syntax: &SyntaxState, buffer: &Buffer, name: &str) -> bool {
    let root = syntax.tree().root_node();
    root.named_children(&mut root.walk()).any(|statement| {
        statement.kind() == "export_statement"
            && statement.child_by_field_name("source").is_none()
            && statement
                .named_children(&mut statement.walk())
                .any(|clause| {
                    clause.kind() == "export_clause"
                        && clause.named_children(&mut clause.walk()).any(|specifier| {
                            let Some(alias) = specifier.child_by_field_name("alias") else {
                                return false;
                            };
                            let Some(local) = specifier.child_by_field_name("name") else {
                                return false;
                            };
                            buffer.slice(alias.byte_range()).is_ok_and(|alias| {
                                alias.to_string().trim_matches(['\'', '"']) == name
                            }) && buffer.slice(local.byte_range()).is_ok_and(|local| {
                                !local.chunks().flat_map(str::bytes).eq(name.bytes())
                            })
                        })
                })
    })
}

fn resolve_relative_module(
    specifier: &str,
    importer: &Path,
    existing: impl Fn(&Path) -> Option<PathBuf>,
) -> Option<PathBuf> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let path = importer.parent()?.join(specifier);
    let extensions: &[&str] = match path.extension().and_then(|ext| ext.to_str()) {
        Some("js") => &["ts", "tsx", "d.ts", "js", "jsx"],
        Some("jsx") => &["tsx", "ts", "d.ts", "jsx", "js"],
        Some("mjs") => &["mts", "d.mts", "mjs"],
        Some("cjs") => &["cts", "d.cts", "cjs"],
        _ => &[],
    };
    extensions
        .iter()
        .find_map(|ext| existing(&path.with_extension(ext)))
        .or_else(|| existing(&path))
        .or_else(|| {
            ["ts", "tsx", "d.ts", "js", "jsx", "mts", "cts", "mjs", "cjs"]
                .into_iter()
                .find_map(|ext| {
                    let mut name = path.as_os_str().to_owned();
                    name.push(format!(".{ext}"));
                    existing(Path::new(&name))
                })
        })
        .or_else(|| {
            ["ts", "tsx", "d.ts", "js", "jsx", "mts", "cts", "mjs", "cjs"]
                .into_iter()
                .find_map(|ext| existing(&path.join(format!("index.{ext}"))))
        })
}

pub(crate) fn failure(error: &Error) -> String {
    match error {
        Error::Protocol(reason) if reason == NO_REFACTOR_EDITS => NO_CHANGES.into(),
        Error::Protocol(reason) => reason.clone(),
        error => error.to_string(),
    }
}

/// tsserver can replace a consumer's import with a deletion followed by an
/// insertion at its end. Review the pair as one replacement.
pub fn prepare_delivery(mut delivered: Delivered) -> Delivered {
    if let Delivered::Edit {
        edit,
        source: EditSource::TsserverRequest,
        ..
    } = &mut delivered
    {
        for operation in &mut edit.operations {
            if let Operation::Edit { edits, .. } = operation {
                let mut replacements: Vec<TextEdit> = Vec::with_capacity(edits.len());
                for next in std::mem::take(edits) {
                    if let Some(last) = replacements.last_mut()
                        && last.range.start != last.range.end
                        && last.range.end == next.range.start
                        && next.range.start == next.range.end
                        && last.annotation == next.annotation
                    {
                        last.new_text.push_str(&next.new_text);
                    } else {
                        replacements.push(next);
                    }
                }
                *edits = replacements;
            }
        }
    }
    delivered
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn module(path: &Path, text: &str) -> top_level::Module {
        let buffer = Buffer::new(text);
        top_level::scan(&parse(path, &buffer).unwrap(), &buffer)
    }

    #[test]
    fn wildcard_conflicts_scan_disk_up_to_three_relative_hops() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let target = root.join("target.ts");
        fs::write(root.join("first.ts"), "export * from './second.js';").unwrap();
        fs::write(root.join("second.ts"), "export * from './third.js';").unwrap();
        fs::write(
            root.join("third.ts"),
            "export { size as area } from './fourth.js';\nexport * from './fourth.js';",
        )
        .unwrap();
        fs::write(root.join("fourth.ts"), "export const size = 1;").unwrap();
        let barrel = module(&target, "export * from './first.js';");
        let label = Path::new("target.ts");
        let check = |name: &str| {
            let moved = Moved {
                names: vec![name.into()],
                ..Moved::default()
            };
            wildcard_conflict(
                &moved,
                &barrel,
                &root.join("source.ts"),
                &target,
                label,
                &HashMap::new(),
            )
        };
        assert_eq!(
            check("area").as_deref(),
            Some("area is already exported in target.ts")
        );
        assert_eq!(check("size"), None);
    }

    #[test]
    fn wildcard_exports_follow_other_bindings_reexported_by_the_source() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let source = root.join("source.ts");
        let target = root.join("target.ts");
        fs::write(root.join("other.ts"), "export const area = 1;").unwrap();
        let barrel = module(&target, "export * from './source.js';");
        let moved = Moved {
            names: vec!["area".into()],
            ..Moved::default()
        };
        let conflict_for = |reexport| {
            fs::write(&source, format!("const area = 2;\n{reexport}")).unwrap();
            wildcard_conflict(
                &moved,
                &barrel,
                &source,
                &target,
                Path::new("target.ts"),
                &HashMap::new(),
            )
        };
        assert_eq!(conflict_for("export { area };"), None);
        for reexport in [
            "export * from './other.js';",
            "export { area } from './other.js';",
            "const other = 3; export { other as area };",
        ] {
            assert_eq!(
                conflict_for(reexport).as_deref(),
                Some("area is already exported in target.ts"),
            );
        }
    }

    #[test]
    fn only_typescript_and_javascript_sources_are_targets_and_declaration_files_are_not() {
        for path in paths(&[
            "a.ts", "a.tsx", "a.mts", "a.cts", "a.js", "a.jsx", "a.mjs", "a.cjs",
        ]) {
            assert!(is_script(&path), "{path:?}");
        }
        for path in paths(&["a.d.ts", "a.d.mts", "a.d.cts", "a.css", "a"]) {
            assert!(!is_script(&path), "{path:?}");
        }
    }

    #[test]
    fn the_source_file_is_not_a_target() {
        let source = Path::new("src/shape.ts");
        assert_eq!(
            targets(
                &paths(&["src/shape.ts", "src/other.ts"]),
                source,
                false,
                &Excludes::default()
            ),
            paths(&["src/other.ts"]),
        );
    }

    #[test]
    fn typescript_sources_list_typescript_targets_and_javascript_sources_list_javascript() {
        let index = paths(&[
            "a.ts",
            "b.tsx",
            "a.mts",
            "b.cts",
            "a.js",
            "b.jsx",
            "a.mjs",
            "b.cjs",
            "api.d.ts",
            "readme.md",
        ]);
        let select = |source, jsx| targets(&index, Path::new(source), jsx, &Excludes::default());
        assert_eq!(
            select("source.ts", false),
            paths(&["a.ts", "b.tsx", "a.mts", "b.cts"])
        );
        assert_eq!(
            select("source.js", false),
            paths(&["a.js", "b.jsx", "a.mjs", "b.cjs"])
        );
        assert_eq!(select("source.tsx", true), paths(&["b.tsx"]));
        assert_eq!(select("source.jsx", true), paths(&["b.jsx"]));
    }

    #[test]
    fn a_new_path_must_be_a_script_in_an_existing_folder_inside_the_project() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir_all(root.join("src")).unwrap();
        let root = root.canonicalize().unwrap();
        std::os::unix::fs::symlink(temp.path(), root.join("outside")).unwrap();
        let source = root.join("src/shapes.tsx");
        let validate = |value| validate_new_path(&root, &source, value, true, &Excludes::default());
        for (value, error) in [
            (" ", PathError::Empty),
            ("new\0.tsx", PathError::Invalid),
            ("new\n.tsx", PathError::Invalid),
            ("src/new.tsx/", PathError::Invalid),
            ("missing/new.tsx", PathError::MissingFolder),
            ("../new.tsx", PathError::OutsideProject),
            ("outside/new.tsx", PathError::OutsideProject),
            ("src/new.ts", PathError::NotScript),
            ("src/new.jsx", PathError::NotScript),
            ("src/new.d.ts", PathError::NotScript),
            ("src/shapes.tsx", PathError::Source),
        ] {
            assert_eq!(validate(value), Err(error), "{value:?}");
        }
        assert_eq!(validate("src/new.tsx"), Ok(root.join("src/new.tsx")));
        let browser = root.join("src/browser.js");
        assert_eq!(
            validate_new_path(&root, &browser, "src/new.ts", false, &Excludes::default()),
            Err(PathError::NotScript)
        );
        assert_eq!(
            validate_new_path(&root, &browser, "src/new.jsx", true, &Excludes::default()),
            Ok(root.join("src/new.jsx"))
        );
    }

    #[test]
    fn an_existing_path_is_refused_as_a_new_file() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        fs::write(root.join("existing.ts"), "export {}").unwrap();
        fs::create_dir(root.join("folder.ts")).unwrap();
        std::os::unix::fs::symlink(root.join("missing.ts"), root.join("dangling.ts")).unwrap();
        for name in ["existing.ts", "folder.ts", "dangling.ts"] {
            assert_eq!(
                validate_new_path(
                    &root,
                    &root.join("source.ts"),
                    name,
                    false,
                    &Excludes::default()
                ),
                Err(PathError::Exists),
            );
        }
    }

    #[test]
    fn a_new_path_through_a_symlinked_root_resolves_inside_the_project() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        fs::create_dir_all(root.join("src")).unwrap();
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        let canonical = alias.canonicalize().unwrap();
        assert_eq!(
            validate_new_path(
                &canonical,
                &canonical.join("src/a.ts"),
                "src/moved.ts",
                false,
                &Excludes::default()
            ),
            Ok(canonical.join("src/moved.ts")),
        );
    }

    #[test]
    fn tsconfig_excluded_folders_files_and_globs_are_skipped() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::write(
            root.join("tsconfig.json"),
            r#"{
            // Project output is excluded.
            "exclude": ["perf", "bad-utf8.ts", "src/**/*.generated.ts",],
        }"#,
        )
        .unwrap();
        fs::create_dir_all(root.join("perf")).unwrap();
        let excluded = Excludes::read(root, &root.join("src/shapes.ts"));
        let index = paths(&[
            "perf/a.ts",
            "bad-utf8.ts",
            "src/model.generated.ts",
            "src/lib/types.generated.ts",
            "src/geometry.ts",
        ]);
        assert_eq!(
            targets(&index, Path::new("src/shapes.ts"), false, &excluded),
            paths(&["src/geometry.ts"])
        );
        let root = root.canonicalize().unwrap();
        assert_eq!(
            validate_new_path(
                &root,
                &root.join("shapes.ts"),
                "perf/new.ts",
                false,
                &excluded
            ),
            Err(PathError::Excluded)
        );
    }

    #[test]
    fn moved_names_come_from_complete_statements_or_a_range_on_a_binding() {
        let path = Path::new("a.ts");
        let source = "const { one, two } = shape;\nexport function* three() {}";
        let buffer = Buffer::new(source);
        let moved = |range| Moved::scan(path, &buffer, None, range);
        let first_end = source.find('\n').unwrap();
        assert_eq!(moved(0..first_end).unwrap().names, ["one", "two"]);
        assert_eq!(moved(first_end + 1..source.len()).unwrap().names, ["three"]);
        assert_eq!(
            moved(0..source.len()).unwrap().names,
            ["one", "two", "three"]
        );
        let caret = source.find("two").unwrap();
        for range in [
            caret..caret,
            caret + 1..caret + 2,
            caret..caret + 3,
            caret + 3..caret + 3,
        ] {
            assert_eq!(moved(range).unwrap().names, ["one", "two"]);
        }
        assert!(moved(0..source.len() - 1).is_none());
        let initializer = source.find("shape").unwrap();
        assert!(moved(initializer..initializer).is_none());
    }

    #[test]
    fn an_import_from_the_source_is_not_a_conflict_and_an_import_from_elsewhere_is() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let source = root.join("source.ts");
        fs::write(&source, "export const area = 1;").unwrap();
        fs::create_dir(root.join("lib")).unwrap();
        let index = root.join("lib/index.ts");
        fs::write(&index, "export const area = 1;").unwrap();
        let label = Path::new("target.ts");
        let destination = root.join(label);
        let moved = Moved {
            names: vec!["area".into()],
            ..Default::default()
        };
        let check = |text: &str, source: &Path| {
            conflict(
                &moved,
                &module(&destination, text),
                source,
                &destination,
                label,
            )
        };
        assert_eq!(check("import { area } from './source.js';", &source), None);
        assert_eq!(check("import { area } from './source';", &source), None);
        assert_eq!(check("import { area } from './lib';", &index), None);
        for specifier in ["./elsewhere", "source", "@/source"] {
            let text = format!("import {{ imported as area }} from '{specifier}';");
            assert_eq!(
                check(&text, &source).as_deref(),
                Some("area is already imported in target.ts"),
                "{specifier}"
            );
        }
    }

    #[test]
    fn declared_exported_and_default_names_are_conflicts() {
        let source = Path::new("source.ts");
        let target = Path::new("target.ts");
        let buffer = Buffer::new("export default function area() {}");
        let moved = Moved::scan(source, &buffer, None, 25..25).unwrap();
        for (text, message) in [
            ("const area = 1;", "area is already declared in target.ts"),
            (
                "export { size as area } from './size';",
                "area is already exported in target.ts",
            ),
            (
                "export default 42;",
                "target.ts already has a default export",
            ),
            (
                "export { size as default } from './size';",
                "target.ts already has a default export",
            ),
        ] {
            assert_eq!(
                conflict(&moved, &module(target, text), source, target, target).as_deref(),
                Some(message),
            );
        }
    }

    #[test]
    fn protocol_errors_show_their_reason_and_empty_edits_show_the_friendly_sentence() {
        let reason = "Cannot move statements to the selected file";
        assert_eq!(failure(&Error::Protocol(reason.into())), reason);
        assert_eq!(
            failure(&Error::Protocol(NO_REFACTOR_EDITS.into())),
            "TypeScript returned no changes for this move"
        );
    }
}
