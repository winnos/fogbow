use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use tempest_project::TrustStore;

use crate::{
    Resolution, ResolveError, Unsupported, Via,
    bundler::{self, BundlerAliases},
    manual::trusted_root,
    resolve::config_file,
    tsconfig::{self, Options},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AliasRule {
    pub key: String,
    pub target: PathBuf,
    pub exact: bool,
    pub via: Via,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigInput {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub length: u64,
}

impl ConfigInput {
    fn read(path: PathBuf) -> std::io::Result<Self> {
        let metadata = path.metadata()?;
        Ok(Self {
            path,
            modified: metadata.modified()?,
            length: metadata.len(),
        })
    }
}

pub struct AliasTable {
    pub root: PathBuf,
    pub rules: Vec<AliasRule>,
    pub unsupported: Vec<Unsupported>,
    pub inputs: Vec<ConfigInput>,
    options: Options,
    pub(crate) bundlers: Vec<BundlerAliases>,
}

impl AliasTable {
    pub fn is_current(&self) -> bool {
        self.inputs.iter().all(|input| {
            ConfigInput::read(input.path.clone()).is_ok_and(|current| current == *input)
        })
    }

    /// Resolve using this snapshot of the importing directory's configuration.
    pub fn resolve(&self, specifier: &str) -> Option<Resolution> {
        if !matches!(
            Path::new(specifier).components().next(),
            Some(Component::Normal(_))
        ) {
            return None;
        }
        self.options
            .resolve_paths(specifier)
            .or_else(|| {
                self.bundlers.iter().find_map(|bundler| {
                    Some(Resolution {
                        path: bundler.resolve(specifier)?,
                        via: Via::BundlerAlias {
                            config: bundler.config.clone(),
                        },
                    })
                })
            })
            .or_else(|| self.options.resolve_base_url(specifier))
    }
}

pub fn load_table(
    root: &Path,
    directory: &Path,
    trust: &TrustStore,
) -> Result<AliasTable, ResolveError> {
    let root = trusted_root(root, trust)?;
    let directory = directory.canonicalize().map_err(ResolveError::Io)?;
    if !directory.is_dir() || !directory.starts_with(&root) {
        return Err(ResolveError::NotFound {
            unsupported: Vec::new(),
        });
    }
    let (options, mut inputs) = tsconfig::table_options(&root, &directory)?;
    let mut rules: Vec<AliasRule> = options.aliases().collect();
    let mut unsupported = Vec::new();
    let mut bundlers = Vec::new();
    let (candidates, manual) = bundler::config_candidates(&root, &directory)?;
    inputs.extend(manual);
    for (path, webpack) in candidates {
        let Some(config) = config_file(&root, &path)? else {
            continue;
        };
        inputs.insert(path.clone());
        let aliases = bundler::read_aliases(&root, &path, &config, webpack, &mut unsupported)?;
        rules.extend(aliases.rules.iter().filter_map(|rule| {
            Some(AliasRule {
                key: rule.key.clone(),
                target: rule.target.clone()?,
                exact: rule.exact,
                via: Via::BundlerAlias {
                    config: config.clone(),
                },
            })
        }));
        bundlers.push(aliases);
    }
    let inputs = inputs
        .into_iter()
        .map(ConfigInput::read)
        .collect::<Result<_, _>>()
        .map_err(ResolveError::Io)?;
    Ok(AliasTable {
        root,
        rules,
        unsupported,
        inputs,
        options,
        bundlers,
    })
}

const LIMIT: usize = 2_000;

/// Complete keys first, then filesystem entries under the matching alias.
pub fn enumerate(table: &AliasTable, importer_dir: &Path, partial: &str) -> Vec<String> {
    if (!importer_dir.starts_with(&table.root)
        && !importer_dir
            .canonicalize()
            .is_ok_and(|dir| dir.starts_with(&table.root)))
        || partial.starts_with(['.', '/'])
    {
        return Vec::new();
    }
    let mut items = BTreeSet::new();
    for rule in &table.rules {
        let (key, key_suffix) = if matches!(rule.via, Via::TsconfigPaths { .. }) {
            rule.key.split_once('*').unwrap_or((&rule.key, ""))
        } else {
            (rule.key.as_str(), "")
        };
        let bundler = matches!(rule.via, Via::BundlerAlias { .. });
        let prefix_rule = !rule.exact && (!bundler || rule.target.is_dir());
        let label = if prefix_rule && !key.is_empty() && !key.ends_with('/') {
            format!("{key}/")
        } else {
            key.to_owned()
        };
        if !label.is_empty() && label.starts_with(partial) {
            items.insert(label.clone());
        }
        if prefix_rule {
            let prefix = if bundler { &label } else { key };
            if let Some(rest) = partial.strip_prefix(prefix) {
                complete_directory(table, rule, prefix, key_suffix, rest, &mut items);
            }
        }
        if items.len() >= LIMIT {
            break;
        }
    }
    items.into_iter().take(LIMIT).collect()
}

fn complete_directory(
    table: &AliasTable,
    rule: &AliasRule,
    key: &str,
    key_suffix: &str,
    partial: &str,
    items: &mut BTreeSet<String>,
) {
    let (subdir, name) = partial
        .rsplit_once('/')
        .map_or(("", partial), |(dir, name)| (dir, name));
    let has_subdir = !subdir.is_empty();
    let target = rule.target.to_string_lossy();
    let (directory, target_prefix, target_suffix) = if matches!(rule.via, Via::TsconfigPaths { .. })
    {
        let Some((prefix, suffix)) = target.split_once('*') else {
            return;
        };
        let (directory, prefix) = prefix.rsplit_once('/').unwrap_or(("", prefix));
        (Path::new(directory), prefix, suffix)
    } else {
        (rule.target.as_path(), "", "")
    };
    if has_subdir && !target_prefix.is_empty() {
        return;
    }
    let Ok(directory) = directory.join(subdir).canonicalize() else {
        return;
    };
    if !directory.starts_with(&table.root) {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(name_on_disk) = entry.file_name().into_string() else {
            continue;
        };
        let Some(stem) = name_on_disk.strip_prefix(target_prefix) else {
            continue;
        };
        if !stem.starts_with(name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let label = if kind.is_dir() {
            format!("{stem}/")
        } else if kind.is_file() {
            let Some(stem) = file_label(stem, target_suffix) else {
                continue;
            };
            format!("{stem}{key_suffix}")
        } else {
            continue;
        };
        if has_subdir {
            items.insert(format!("{key}{subdir}/{label}"));
        } else {
            items.insert(format!("{key}{label}"));
        }
        if items.len() >= LIMIT {
            break;
        }
    }
}

fn file_label(name: &str, target_suffix: &str) -> Option<String> {
    let (stem, extension) = name.rsplit_once('.')?;
    match extension {
        "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs" => {
            if target_suffix.is_empty() {
                Some(stem.strip_suffix(".d").unwrap_or(stem).to_owned())
            } else {
                Some(name.strip_suffix(target_suffix)?.to_owned())
            }
        }
        "css" | "scss" | "sass" | "less" | "vue" | "svelte" | "json" => {
            Some(name.strip_suffix(target_suffix)?.to_owned())
        }
        _ => None,
    }
}

#[derive(Default)]
pub struct PathsOverlay {
    pub paths: std::collections::BTreeMap<String, Vec<PathBuf>>,
    pub unsupported: BTreeSet<String>,
}

/// Produce search terms for a target. Confirm each candidate with the importing
/// file's table, since nearer configs can override the same spelling.
pub fn reverse_terms(table: &AliasTable, target: &Path) -> (BTreeSet<String>, bool) {
    let mut terms = BTreeSet::new();
    let mut catch_all = false;
    let Ok(target) = target.canonicalize() else {
        return (terms, catch_all);
    };
    let spellings = target_spellings(&target);
    for rule in &table.rules {
        if rule.exact {
            if crate::probe::probe(&rule.target).as_deref() == Some(&target) {
                terms.insert(rule.key.clone());
            }
        } else if matches!(rule.via, Via::BundlerAlias { .. }) {
            if crate::probe::probe(&rule.target).as_deref() == Some(&target) {
                terms.insert(rule.key.clone());
            }
            if let Ok(directory) = rule.target.canonicalize()
                && directory.is_dir()
            {
                for spelling in &spellings {
                    if let Some(suffix) = spelling
                        .strip_prefix(&directory)
                        .ok()
                        .and_then(Path::to_str)
                        && !suffix.is_empty()
                    {
                        terms.insert(format!("{}/{suffix}", rule.key.trim_end_matches('/')));
                    }
                }
            }
        } else if let Some((prefix, suffix)) = rule.key.split_once('*') {
            if suffix.contains('*') {
                continue;
            }
            let mapping = rule.target.to_string_lossy();
            if let Some((before, after)) = mapping.split_once('*') {
                let (parent, leaf) = before.rsplit_once('/').unwrap_or(("", before));
                let Ok(parent) = Path::new(parent).canonicalize() else {
                    continue;
                };
                for spelling in &spellings {
                    if let Some(capture) = spelling
                        .strip_prefix(&parent)
                        .ok()
                        .and_then(Path::to_str)
                        .and_then(|path| path.strip_prefix(leaf)?.strip_suffix(after))
                    {
                        let term = format!("{prefix}{capture}{suffix}");
                        if !term.is_empty() {
                            terms.insert(term);
                        }
                    }
                }
            } else if crate::probe::probe(&rule.target).as_deref() == Some(&target) {
                if let Some(literal) = [prefix, suffix].into_iter().find(|part| !part.is_empty()) {
                    terms.insert(literal.to_owned());
                } else {
                    catch_all = true;
                }
            }
        }
    }
    (terms, catch_all)
}

fn target_spellings(target: &Path) -> Vec<PathBuf> {
    let mut spellings = vec![target.to_owned()];
    let Some(name) = target.file_name().and_then(|name| name.to_str()) else {
        return spellings;
    };
    if let Some((stem, extension)) = name.rsplit_once('.') {
        if matches!(
            extension,
            "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs" | "json"
        ) {
            let stem = stem.strip_suffix(".d").unwrap_or(stem);
            spellings.push(target.with_file_name(stem));
            let runtime = match extension {
                "ts" => Some("js"),
                "tsx" => Some("jsx"),
                "mts" => Some("mjs"),
                "cts" => Some("cjs"),
                _ => None,
            };
            if let Some(runtime) = runtime {
                spellings.push(target.with_file_name(format!("{stem}.{runtime}")));
            }
            if stem == "index"
                && let Some(directory) = target.parent()
            {
                spellings.push(directory.to_owned());
            }
        }
    }
    spellings
}

/// TypeScript receives absolute targets, independent of its baseUrl.
pub fn paths_overlay(table: &AliasTable) -> PathsOverlay {
    let mut overlay = PathsOverlay::default();
    for bundler in &table.bundlers {
        overlay
            .unsupported
            .extend(bundler.unsupported_names.iter().cloned());
        for rule in &bundler.rules {
            let Some(target) = &rule.target else { continue };
            let Some(target) = target
                .canonicalize()
                .ok()
                .or_else(|| crate::probe::probe(target))
                .filter(|target| {
                    target.starts_with(&table.root) && (target.is_dir() || target.is_file())
                })
            else {
                overlay.unsupported.insert(rule.key.clone());
                continue;
            };
            overlay
                .paths
                .entry(rule.key.clone())
                .or_insert_with(|| vec![target.clone()]);
            if !rule.exact {
                let pattern = format!("{}/*", rule.key.trim_end_matches('/'));
                overlay
                    .paths
                    .entry(pattern)
                    .or_insert_with(|| vec![target.join("*")]);
            }
        }
    }
    overlay
}
