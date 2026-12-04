//! Safe Delete checks and workspace plans shared by the editor and fixtures.
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex, atomic::AtomicBool},
};

use tempest_project::{
    DocumentKey, SearchRequest, read_bounded, search_project_with_overlay,
    search_project_with_skipped_paths,
};
use tempest_syntax::removal::{Removal, text_occurrence};
use tempest_text::{Buffer, Change, SearchOptions};

use crate::state::{
    find_results::{Anchor, Occurrence, UsageValidity},
    find_usages::{UsageFile, classify},
    lsp::{Answer, UsageTarget, workspace_edit_offsets},
    refactor::{EditPlan, PlanError, Sources, resolve_bytes},
};

#[derive(Debug, PartialEq, Eq)]
pub enum UsageCheck {
    Found(usize),
    None,
    Unknown(String),
}

pub struct SymbolUsages {
    pub check: UsageCheck,
    pub files: Vec<UsageFile>,
}

impl SymbolUsages {
    pub fn require_configured_project(&mut self, configured: bool) {
        if self.check == UsageCheck::None && !configured {
            self.check = UsageCheck::Unknown("TypeScript does not see the whole project".into());
        }
    }
}

pub fn symbol_usages(
    answer: Result<Answer, String>,
    key: &DocumentKey,
    buffer: &Buffer,
    removal: &Removal,
    root: &Path,
    overlays: &HashMap<DocumentKey, Buffer>,
) -> SymbolUsages {
    let checked = match answer {
        Ok(Answer::References { capped: true, .. }) => {
            Err("the references result was capped".into())
        }
        Ok(Answer::References { targets, .. }) => Ok(targets),
        Ok(_) => Err("the server did not return references for this declaration".into()),
        Err(reason) => Err(reason),
    };
    let unknown = |reason| SymbolUsages {
        check: UsageCheck::Unknown(reason),
        files: Vec::new(),
    };
    let targets = match checked {
        Ok(targets) => targets,
        Err(reason) => return unknown(reason),
    };
    let mut usages = Vec::new();
    for target in targets {
        if &target.key == key {
            let Some(mut ranges) =
                workspace_edit_offsets(buffer, target.encoding, std::iter::once(target.range))
            else {
                return unknown("a reference no longer matches the declaration file".into());
            };
            let range = ranges.pop().unwrap();
            let within = |outer: &std::ops::Range<usize>| {
                outer.start <= range.start && range.end <= outer.end
            };
            if within(&removal.name) || removal.exports.iter().any(within) {
                continue;
            }
        }
        usages.push(target);
    }
    if usages.is_empty() {
        return SymbolUsages {
            check: UsageCheck::None,
            files: Vec::new(),
        };
    }
    let root = match root.canonicalize() {
        Ok(root) => root,
        Err(error) => return unknown(error.to_string()),
    };
    let name = buffer.slice(removal.name.clone()).unwrap().to_string();
    let files = classify(usages, &name, overlays, &root, &AtomicBool::new(false));
    let count = files.iter().map(|file| file.usages.len()).sum();
    if count == 0 {
        return unknown("the returned references no longer match the source".into());
    }
    SymbolUsages {
        check: UsageCheck::Found(count),
        files,
    }
}

pub fn symbol_plan(
    key: &DocumentKey,
    version: Option<u64>,
    removal: &Removal,
    sources: &Sources,
    root: &Path,
) -> Result<EditPlan, PlanError> {
    let changes = std::iter::once(&removal.declaration)
        .chain(&removal.exports)
        .map(|range| Change::new(range.clone(), removal.replacement(range)))
        .collect();
    resolve_bytes(key, version, changes, sources, root)
}

const SCRIPT_EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
const MAX_SEARCH_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn search_request(root: &Path, pattern: String, options: SearchOptions) -> SearchRequest {
    SearchRequest {
        root: root.to_owned(),
        pattern,
        options,
        include: SCRIPT_EXTENSIONS
            .iter()
            .map(|extension| format!("*.{extension}"))
            .collect(),
        exclude: Vec::new(),
        include_node_modules: false,
        replace_with: None,
    }
}

fn search_buffer(path: &Path, overlays: &HashMap<DocumentKey, Buffer>) -> Result<Buffer, String> {
    let key = DocumentKey::new(path).map_err(|error| error.to_string())?;
    if let Some(buffer) = overlays.get(&key) {
        return Ok(buffer.snapshot());
    }
    let bytes = read_bounded(path, MAX_SEARCH_FILE_BYTES).map_err(|error| error.to_string())?;
    let source = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    Ok(Buffer::new(source))
}

pub(crate) fn symbol_text_occurrences(
    root: &Path,
    symbol: &str,
    overlays: &HashMap<DocumentKey, Buffer>,
    cancelled: &AtomicBool,
) -> Result<Vec<UsageFile>, String> {
    let request = search_request(
        root,
        symbol.to_owned(),
        SearchOptions {
            whole_word: true,
            case_sensitive: true,
            regex: false,
        },
    );
    let files = Mutex::new(Vec::new());
    let result = search_project_with_overlay(
        &request,
        &|path| {
            overlays
                .get(&DocumentKey::new(root.join(path)).ok()?)
                .map(Buffer::snapshot)
        },
        cancelled,
        &|hits| {
            let path = root.join(&hits.path);
            let Ok(buffer) = search_buffer(&path, overlays) else {
                return;
            };
            let Some(tree) = crate::state::move_symbol::parse(&path, &buffer) else {
                return;
            };
            let usages = hits
                .matches
                .into_iter()
                .enumerate()
                .filter(|(_, hit)| text_occurrence(&tree, hit.range.clone()))
                .map(|(ordinal, hit)| Occurrence {
                    range: hit.range,
                    line: hit.line,
                    column: hit.column,
                    preview: hit.preview.into(),
                    preview_match: hit.preview_match,
                    matched: hit.matched.into(),
                    replacement: None,
                    truncated: hit.truncated,
                    kind: None,
                    anchor: Anchor {
                        line_hash: hit.line_hash,
                        ordinal,
                    },
                    usage_validity: UsageValidity::Current,
                })
                .collect::<Vec<_>>();
            if !usages.is_empty() {
                files.lock().unwrap().push(UsageFile {
                    path: Arc::from(path),
                    label: Arc::from(hits.path.to_string_lossy().as_ref()),
                    relative: Some(Arc::from(hits.path)),
                    in_project: true,
                    usages,
                });
            }
        },
    )
    .map_err(|error| error.to_string())?;
    if result.cancelled || result.capped {
        return Err("the text search did not finish".into());
    }
    let mut files = files.into_inner().unwrap();
    files.sort_unstable_by(|left, right| left.path.cmp(&right.path));
    Ok(files)
}

/// A named parameter and the original signature used for its call-site rewrite.
pub struct ParameterRemoval {
    signature: tempest_syntax::call_sites::Signature,
    index: usize,
}

impl ParameterRemoval {
    pub fn find(path: &Path, before: &Buffer, removal: &Removal) -> Result<Self, String> {
        use tempest_syntax::call_sites::signature_at;
        let tree = crate::state::move_symbol::parse(path, before)
            .ok_or_else(|| "The parameter's signature could not be parsed.".to_owned())?;
        let signature =
            signature_at(&tree, before, removal.name.start).map_err(|error| error.to_string())?;
        let index = signature
            .parameters
            .iter()
            .position(|param| {
                param
                    .name
                    .as_ref()
                    .is_some_and(|name| name.range == removal.name)
            })
            .ok_or_else(|| "The parameter could not be identified.".to_owned())?;
        Ok(Self { signature, index })
    }

    pub fn callable(&self) -> &tempest_syntax::call_sites::Signature {
        &self.signature
    }

    pub fn plan(
        &self,
        target: (&DocumentKey, u64, &Buffer),
        references: Vec<UsageTarget>,
        implementations: Vec<crate::state::lsp::DefinitionTarget>,
        sources: &Sources,
        root: &Path,
    ) -> Result<EditPlan, String> {
        use crate::state::change_signature::{self, Form, Rewrite};

        let (key, version, before) = target;
        let path = key.path();
        let typescript = tempest_syntax::language_for_path(path)
            .is_some_and(|language| matches!(language.id, "typescript" | "tsx"));
        let mut form = Form::from_signature(&self.signature, before, typescript);
        form.rows.remove(self.index);
        change_signature::plan(
            Rewrite {
                path,
                version: Some(version),
                before,
                signature: &self.signature,
                form: &form,
            },
            references,
            implementations,
            sources,
            root,
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Importer {
    pub path: std::path::PathBuf,
    pub line: usize,
    pub specifier: String,
}

pub(crate) fn file_usages(
    root: &Path,
    target: &Path,
    trust: &tempest_project::TrustStore,
    overlays: &HashMap<DocumentKey, Buffer>,
    cancelled: &AtomicBool,
) -> (UsageCheck, Vec<Importer>) {
    match scan_importers(root, target, trust, overlays, cancelled) {
        Ok(importers) if importers.is_empty() => (UsageCheck::None, importers),
        Ok(importers) => (UsageCheck::Found(importers.len()), importers),
        Err(reason) => (UsageCheck::Unknown(reason), Vec::new()),
    }
}

fn scan_importers(
    root: &Path,
    target: &Path,
    trust: &tempest_project::TrustStore,
    overlays: &HashMap<DocumentKey, Buffer>,
    cancelled: &AtomicBool,
) -> Result<Vec<Importer>, String> {
    use std::sync::atomic::Ordering;
    use tempest_resolve::{ResolveError, ResolveRequest, probe_relative, resolve};

    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let target = target.canonicalize().map_err(|error| error.to_string())?;
    let target_relative = target
        .strip_prefix(&root)
        .map_err(|_| "the selected file is outside the project".to_owned())?;
    if !trust.is_trusted(&root) {
        return Err("the project is not trusted".into());
    }
    let name = target_relative
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| "the file name is unavailable".to_owned())?;
    let name = match target_relative.extension().and_then(|ext| ext.to_str()) {
        Some("ts" | "mts" | "cts") => name
            .strip_suffix(".d")
            .filter(|stem| !stem.is_empty())
            .unwrap_or(name),
        _ => name,
    };
    let index_directory = target_relative
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("index."))
        .then(|| target_relative.parent())
        .flatten();
    let mut spellings = vec![name];
    if index_directory.is_some()
        && let Some(folder) = target
            .parent()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
    {
        spellings.push(folder);
    }
    let nearby = |path: &Path| {
        index_directory.is_some_and(|directory| {
            path.parent() == Some(directory)
                || directory
                    .parent()
                    .is_some_and(|parent| path.parent() == Some(parent))
        })
    };
    let mentions_target = |text: &str| spellings.iter().any(|spelling| text.contains(spelling));
    let mut terms: Vec<_> = spellings
        .iter()
        .map(|spelling| regex::escape(spelling))
        .collect();
    // An escape can hide every literal spelling of a module name.
    terms.push(r#"['"\x60][^'"\x60\r\n]*\\"#.to_owned());
    // A path alias can spell the target without its stem.
    let (aliases, catch_all) =
        tempest_resolve::path_alias_search_terms(&root, &target, SCRIPT_EXTENSIONS)
            .map_err(|error| error.to_string())?;
    terms.extend(aliases.iter().map(|alias| regex::escape(alias)));
    let request = search_request(
        &root,
        terms.join("|"),
        SearchOptions {
            case_sensitive: true,
            whole_word: false,
            regex: true,
        },
    );
    let hits = Mutex::new(HashMap::new());
    let skipped = Mutex::new(Vec::new());
    let summary = search_project_with_skipped_paths(
        &request,
        &|path| {
            // These scripts may use a dot-only import without matching the search.
            if nearby(path) {
                hits.lock().unwrap().insert(path.to_owned(), true);
            }
            overlays
                .get(&DocumentKey::new(root.join(path)).ok()?)
                .map(Buffer::snapshot)
        },
        cancelled,
        &|found| {
            let plausible = nearby(&found.path)
                || found
                    .matches
                    .iter()
                    .any(|hit| mentions_target(&hit.matched) || hit.matched.contains('\\'));
            hits.lock().unwrap().insert(found.path, plausible);
        },
        &|path| skipped.lock().unwrap().push(path.to_owned()),
    )
    .map_err(|error| error.to_string())?;
    if summary.cancelled || cancelled.load(Ordering::Relaxed) {
        return Err("the import search was cancelled".into());
    }
    if summary.capped {
        return Err("the import search reached its result limit".into());
    }
    let mut unknown = catch_all.then(|| "a catch-all alias could not be checked".to_owned());
    let mut importers = Vec::new();
    let mut hits: Vec<_> = hits.into_inner().unwrap().into_iter().collect();
    hits.sort_unstable();
    for (relative, plausible) in hits {
        if cancelled.load(Ordering::Relaxed) {
            return Err("the import search was cancelled".into());
        }
        let candidate = (|| {
            let importer = root
                .join(&relative)
                .canonicalize()
                .map_err(|error| error.to_string())?;
            if importer == target {
                return Ok(None);
            }
            let buffer = search_buffer(&importer, overlays)?;
            let tree = crate::state::move_symbol::parse(&importer, &buffer)
                .ok_or_else(|| "could not parse script".to_owned())?;
            Ok::<_, String>(Some((importer, buffer, tree)))
        })();
        let (importer, buffer, tree) = match candidate {
            Ok(Some(candidate)) => candidate,
            Ok(None) => continue,
            Err(reason) => {
                if plausible {
                    unknown.get_or_insert_with(|| format!("{}: {reason}", relative.display()));
                }
                continue;
            }
        };
        for (range, specifier) in tempest_syntax::module_refs::specifiers(&tree, &buffer) {
            if specifier.contains('\\') {
                unknown.get_or_insert_with(|| {
                    format!(
                        "{}: an escaped module path could not be checked",
                        relative.display()
                    )
                });
                continue;
            }
            let resolved = if matches!(specifier.as_str(), "." | "..")
                || specifier.starts_with("./")
                || specifier.starts_with("../")
            {
                probe_relative(&importer, &specifier)
            } else {
                match resolve(
                    &ResolveRequest {
                        project_root: &root,
                        importer: &importer,
                        specifier: &specifier,
                    },
                    trust,
                ) {
                    Ok(resolved) => Some(resolved.path),
                    Err(ResolveError::NotFound { unsupported }) if unsupported.is_empty() => None,
                    Err(error) => {
                        if mentions_target(&specifier) {
                            unknown
                                .get_or_insert_with(|| format!("{}: {error}", relative.display()));
                        }
                        continue;
                    }
                }
            };
            if resolved.as_deref() == Some(target.as_path()) {
                importers.push(Importer {
                    path: relative.clone(),
                    line: buffer.byte_to_line(range.start) + 1,
                    specifier,
                });
            }
        }
    }
    if importers.is_empty() {
        spellings.push("\\");
        for relative in skipped.into_inner().unwrap() {
            let path = root.join(&relative);
            if path != target
                && (nearby(&relative) || skipped_mentions(&path, &spellings, cancelled))
            {
                unknown
                    .get_or_insert_with(|| format!("{} could not be searched", relative.display()));
                break;
            }
        }
        if let Some(reason) = unknown {
            return Err(reason);
        }
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err("the import search was cancelled".into());
    }
    Ok(importers)
}

fn skipped_mentions(path: &Path, spellings: &[&str], cancelled: &AtomicBool) -> bool {
    use std::{io::Read, sync::atomic::Ordering};

    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let overlap = spellings
        .iter()
        .map(|spelling| spelling.len() - 1)
        .max()
        .unwrap_or_default();
    let mut bytes = vec![0; 8192 + overlap];
    let mut retained = 0;
    while !cancelled.load(Ordering::Relaxed) {
        let Ok(read) = file.read(&mut bytes[retained..]) else {
            return false;
        };
        if read == 0 {
            break;
        }
        let end = retained + read;
        if spellings.iter().any(|spelling| {
            bytes[..end]
                .windows(spelling.len())
                .any(|window| window == spelling.as_bytes())
        }) {
            return true;
        }
        retained = end.min(overlap);
        bytes.copy_within(end - retained..end, 0);
    }
    false
}

#[cfg(test)]
mod file_scan_tests {
    use super::*;
    use std::{fs, path::PathBuf};
    use tempest_project::TrustStore;

    struct Project {
        _dir: tempfile::TempDir,
        root: PathBuf,
        trust: TrustStore,
    }

    impl Project {
        fn new(trusted: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("project");
            fs::create_dir(&root).unwrap();
            let mut trust = TrustStore::load(dir.path().join("trust"));
            if trusted {
                trust.trust(&root).unwrap();
            }
            Self {
                _dir: dir,
                root,
                trust,
            }
        }

        fn write(&self, path: &str, source: &str) -> PathBuf {
            let path = self.root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, source).unwrap();
            path
        }

        fn scan(&self, path: &Path) -> (UsageCheck, Vec<Importer>) {
            file_usages(
                &self.root,
                path,
                &self.trust,
                &HashMap::new(),
                &AtomicBool::new(false),
            )
        }
    }

    #[test]
    fn file_reports_relative_import_alias_and_reexport_only_for_the_selected_file() {
        let project = Project::new(true);
        let target = project.write("lib/report.ts", "export const report = 1;");
        project.write("duplicate/report.ts", "export const report = 2;");
        project.write(
            "tsconfig.json",
            r#"{"compilerOptions":{"paths":{"@weekly":["./lib/report"]}}}"#,
        );
        project.write("consumer.ts",
            "import { report } from './lib/report.js';\nexport { report as alias } from '@weekly';\nexport { report as other } from './duplicate/report';\n");
        project.write("reexport.ts", "export * from './lib/report';");
        let (check, rows) = project.scan(&target);
        assert_eq!(check, UsageCheck::Found(3));
        assert_eq!(
            rows.iter()
                .map(|row| row.specifier.as_str())
                .collect::<Vec<_>>(),
            ["./lib/report.js", "@weekly", "./lib/report"]
        );
    }

    #[test]
    fn file_finds_an_index_module_imported_by_folder_name() {
        let project = Project::new(true);
        let target = project.write("lib/utils/index.ts", "export const value = 1;");
        project.write("consumer.ts", "export { value } from './lib/utils';");
        let (check, rows) = project.scan(&target);
        assert_eq!(check, UsageCheck::Found(1));
        assert_eq!(rows[0].specifier, "./lib/utils");
    }

    #[test]
    fn file_finds_an_index_importer_in_the_same_folder() {
        let project = Project::new(true);
        let target = project.write("dir/index.ts", "export const x = 1;");
        project.write("dir/consumer.ts", "import { x } from '.';");
        let (check, importers) = project.scan(&target);
        assert_eq!(check, UsageCheck::Found(1));
        assert_eq!(importers[0].path, Path::new("dir/consumer.ts"));
    }

    #[test]
    fn file_reports_an_index_importer_through_an_unsupported_alias() {
        let project = Project::new(true);
        let target = project.write("src/lib/index.js", "export const x = 1;");
        project.write(
            "vite.config.js",
            "const dir = './src'; export default { resolve: { alias: { '@': dir } } };",
        );
        project.write("src/use.js", "import '@/lib';");
        assert!(
            matches!(project.scan(&target).0, UsageCheck::Unknown(reason) if reason.contains("src/use.js"))
        );
    }

    #[test]
    fn file_reports_an_importer_with_an_escaped_specifier() {
        let project = Project::new(true);
        let target = project.write("name.ts", "export const x = 1;");
        project.write("consumer.ts", r"import { x } from './\u006eame';");
        assert!(
            matches!(project.scan(&target).0, UsageCheck::Unknown(reason) if reason.contains("escaped module path"))
        );
    }

    #[test]
    fn file_resolves_runtime_extensions_to_typescript_before_literal_javascript() {
        let project = Project::new(true);
        let ts = project.write("foo.ts", "export const value = 1;");
        let js = project.write("foo.js", "export const value = 2;");
        let mts = project.write("foo.mts", "export const value = 3;");
        project.write("foo.mjs", "export const value = 4;");
        let cts = project.write("foo.cts", "export const value = 5;");
        project.write("foo.cjs", "export const value = 6;");
        let declaration = project.write("types.d.ts", "export declare const value: number;");
        project.write("types.js", "export const value = 7;");
        project.write(
            "ts-consumer.tsx",
            "import './foo.js'; import './foo.mjs'; import './foo.cjs'; import './types.js';",
        );
        project.write("js-consumer.js", "import './foo.js';");
        for target in [ts, mts, cts, declaration] {
            let (check, rows) = project.scan(&target);
            assert_eq!(check, UsageCheck::Found(1), "{}", target.display());
            assert_eq!(rows[0].path, Path::new("ts-consumer.tsx"));
        }
        let (check, rows) = project.scan(&js);
        assert_eq!(check, UsageCheck::Found(1));
        assert_eq!(rows[0].path, Path::new("js-consumer.js"));
    }

    #[test]
    fn file_treats_an_untrusted_project_as_unknown() {
        let project = Project::new(false);
        let target = project.write("target.ts", "export const value = 1;");
        project.write("consumer.ts", "export { value } from './target';");
        assert!(
            matches!(project.scan(&target), (UsageCheck::Unknown(reason), _) if reason.contains("not trusted"))
        );
    }

    #[test]
    fn file_treats_a_capped_or_cancelled_search_as_unknown() {
        let project = Project::new(true);
        let target = project.write("target.ts", "export const value = 1;");
        let matches = "// target\n".repeat(tempest_project::PROJECT_MATCH_LIMIT + 1);
        project.write("large.ts", &matches);
        assert!(
            matches!(project.scan(&target), (UsageCheck::Unknown(reason), _) if reason.contains("limit"))
        );
        let cancelled = AtomicBool::new(true);
        assert!(matches!(
            file_usages(&project.root, &target, &project.trust, &HashMap::new(), &cancelled),
            (UsageCheck::Unknown(reason), _) if reason.contains("cancelled")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn file_canonicalizes_both_paths_and_uses_relative_rows_under_a_symlinked_root() {
        let project = Project::new(true);
        project.write("lib/report.ts", "export const value = 1;");
        project.write("uses/consumer.ts", "export { value } from '../lib/report';");
        let link = project.root.parent().unwrap().join("link");
        std::os::unix::fs::symlink(&project.root, &link).unwrap();
        let (check, rows) = file_usages(
            &link,
            &link.join("lib/report.ts"),
            &project.trust,
            &HashMap::new(),
            &AtomicBool::new(false),
        );
        assert_eq!(check, UsageCheck::Found(1));
        assert_eq!(rows[0].path, Path::new("uses/consumer.ts"));
    }

    #[test]
    fn file_finds_an_alias_without_the_target_stem_in_a_nested_config() {
        let project = Project::new(true);
        let target = project.write("lib/factory-impl.ts", "export const value = 1;");
        project.write(
            "app/inherited.json",
            r#"{"compilerOptions":{"paths":{"@factory/*":["../lib/*-impl"]}}}"#,
        );
        project.write("app/tsconfig.json", r#"{"extends":"./inherited.json"}"#);
        project.write("app/use.ts", "import '@factory/factory';");
        assert_eq!(project.scan(&target).0, UsageCheck::Found(1));
    }

    #[test]
    fn file_search_ignores_skipped_scripts_without_the_target_stem() {
        let project = Project::new(true);
        let target = project.write("report.ts", "export const value = 1;");
        project.write("binary.js", "\0import './unrelated';");
        let oversized = project.write("large.js", "import './unrelated';");
        let large = fs::OpenOptions::new().write(true).open(oversized).unwrap();
        large.set_len(MAX_SEARCH_FILE_BYTES + 1).unwrap();
        assert_eq!(project.scan(&target).0, UsageCheck::None);

        project.write("binary.js", "\0import './report';");
        assert!(matches!(project.scan(&target).0, UsageCheck::Unknown(_)));
    }

    #[test]
    fn file_search_keeps_known_importers_when_an_unsupported_candidate_mentions_the_stem() {
        let project = Project::new(true);
        let target = project.write("report.ts", "export const value = 1;");
        project.write(
            "vite.config.js",
            "const dir = './src'; export default { resolve: { alias: { '@': dir } } };",
        );
        project.write("candidate.ts", "import '@/unrelated'; // report");
        assert_eq!(project.scan(&target).0, UsageCheck::None);
        project.write("candidate.ts", "import '@/report';");
        assert!(matches!(project.scan(&target).0, UsageCheck::Unknown(_)));
        project.write("known.ts", "import './report';");
        let (check, importers) = project.scan(&target);
        assert_eq!(check, UsageCheck::Found(1));
        assert_eq!(importers[0].path, Path::new("known.ts"));
    }

    #[test]
    fn file_finds_its_importer_among_unrelated_imports_beyond_the_match_limit() {
        let project = Project::new(true);
        let target = project.write("lib/report.ts", "export const report = 1;");
        project.write("lib/other.ts", "export const other = 1;");
        let unrelated = "import { other } from '../lib/other';\n".repeat(10);
        for index in 0..tempest_project::PROJECT_MATCH_LIMIT / 10 + 1 {
            project.write(&format!("views/view-{index}.ts"), &unrelated);
        }
        project.write(
            "uses/consumer.ts",
            "import { report } from '../lib/report';\n",
        );
        let (check, rows) = project.scan(&target);
        assert_eq!(check, UsageCheck::Found(1));
        assert_eq!(rows[0].path, Path::new("uses/consumer.ts"));
        let unused = project.write("lib/unused.ts", "export const unused = 1;");
        assert_eq!(project.scan(&unused).0, UsageCheck::None);
    }

    #[test]
    fn file_uses_unsaved_importer_text_and_returns_none_for_an_unrelated_stem() {
        let project = Project::new(true);
        let target = project.write("lib/report.ts", "export const value = 1;");
        project.write("elsewhere/report.ts", "export const value = 2;");
        let importer = project.write("consumer.ts", "export { value } from './elsewhere/report';");
        assert_eq!(project.scan(&target).0, UsageCheck::None);
        let overlays = HashMap::from([(
            DocumentKey::new(importer).unwrap(),
            Buffer::new("export { value } from './lib/report';"),
        )]);
        assert_eq!(
            file_usages(
                &project.root,
                &target,
                &project.trust,
                &overlays,
                &AtomicBool::new(false)
            )
            .0,
            UsageCheck::Found(1)
        );
    }
}
