//! Project-local Tailwind inputs, cached so watcher batches only read changed CSS.
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs::{self, File},
    io::Read,
    path::Path,
};
use tempest_project::{ChangeKind, ProjectChange};

pub(crate) const SERVER: &str = "node_modules/.bin/tailwindcss-language-server";
const INPUT_BYTES: u64 = 256 * 1024;
const CONFIGS: [&str; 6] = [
    "tailwind.config.js",
    "tailwind.config.cjs",
    "tailwind.config.mjs",
    "tailwind.config.ts",
    "tailwind.config.cts",
    "tailwind.config.mts",
];

#[derive(Clone, Default)]
pub(crate) struct Inputs {
    configs: HashMap<std::path::PathBuf, Option<Vec<String>>>,
    stylesheets: HashSet<std::path::PathBuf>,
}

pub(crate) fn language(path: &Path) -> Option<&'static str> {
    let language = tempest_syntax::language_for_path(path)?.lsp_language_id;
    matches!(
        language,
        "html"
            | "css"
            | "scss"
            | "less"
            | "javascript"
            | "javascriptreact"
            | "typescript"
            | "typescriptreact"
    )
    .then_some(language)
}

pub(crate) fn config(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| CONFIGS.contains(&name))
}

fn css(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "css")
}

pub(crate) fn relevant(path: &Path) -> bool {
    path == Path::new(SERVER)
        || (!path
            .components()
            .any(|part| part.as_os_str() == "node_modules")
            && (config(path)
                || css(path)
                || path.ends_with("package.json")
                || path.ends_with("package-lock.json")
                || path.ends_with("pnpm-lock.yaml")
                || path.ends_with("yarn.lock")))
}

fn declares_tailwind(directory: &Path) -> bool {
    fs::read(directory.join("package.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .is_some_and(|manifest| {
            [
                "dependencies",
                "devDependencies",
                "peerDependencies",
                "optionalDependencies",
            ]
            .iter()
            .any(|key| manifest[key].get("tailwindcss").is_some())
        })
}

fn imports_tailwind(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    file.take(INPUT_BYTES).read_to_end(&mut bytes).is_ok()
        && has_import(&String::from_utf8_lossy(&bytes))
}

fn has_import(mut css: &str) -> bool {
    while !css.is_empty() {
        if let Some(comment) = css.strip_prefix("/*") {
            let Some((_, after)) = comment.split_once("*/") else {
                return false;
            };
            css = after;
        } else if let Some(rest) = css.strip_prefix("@import")
            && rest.starts_with(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '"' | '\''))
        {
            let value = rest.trim_start();
            if value.starts_with("\"tailwindcss\"") || value.starts_with("'tailwindcss'") {
                return true;
            }
            css = rest;
        } else {
            let ch = css.chars().next().unwrap();
            css = &css[ch.len_utf8()..];
            if matches!(ch, '"' | '\'') {
                while let Some(next) = css.chars().next() {
                    css = &css[next.len_utf8()..];
                    if next == ch {
                        break;
                    }
                    if next == '\\'
                        && let Some(escaped) = css.chars().next()
                    {
                        css = &css[escaped.len_utf8()..];
                    }
                }
            }
        }
    }
    false
}

impl Inputs {
    pub(crate) fn scan(root: &Path) -> Self {
        let mut inputs = Self::default();
        let _ = tempest_project::visit_project_files(
            root,
            &[],
            || false,
            |path| {
                if config(path) || css(path) {
                    inputs.refresh_file(root, path);
                }
            },
        );
        inputs.refresh_configs(root, Path::new(""));
        inputs
    }

    pub(crate) fn update(&mut self, root: &Path, changes: &[ProjectChange]) {
        let mut packages = BTreeSet::new();
        for change in changes {
            let path = &change.path;
            if change.kind == ChangeKind::Removed {
                self.configs.retain(|config, _| !config.starts_with(path));
                self.stylesheets.retain(|css| !css.starts_with(path));
            } else if config(path) || css(path) {
                self.refresh_file(root, path);
            }
            if path.ends_with("package.json") {
                packages.insert(path.parent().unwrap());
            }
        }
        for directory in packages {
            let descendants: Vec<_> = self
                .configs
                .keys()
                .filter(|path| path.starts_with(directory) && path.parent() != Some(directory))
                .cloned()
                .collect();
            self.refresh_configs(root, directory);
            for path in descendants {
                self.refresh_file(root, &path);
            }
        }
    }

    pub(crate) fn has_configuration(&self) -> bool {
        self.configs.values().any(Option::is_some) || !self.stylesheets.is_empty()
    }

    pub(crate) fn dark_markers(&self) -> impl Iterator<Item = &String> {
        self.configs.values().filter_map(Option::as_ref).flatten()
    }

    fn refresh_configs(&mut self, root: &Path, directory: &Path) {
        for name in CONFIGS {
            self.refresh_file(root, &directory.join(name));
        }
    }

    fn refresh_file(&mut self, root: &Path, path: &Path) {
        let absolute = root.join(path);
        if config(path) {
            let directory = path.parent().unwrap();
            if !absolute.is_file() {
                self.configs.remove(path);
                return;
            }
            let eligible = directory.as_os_str().is_empty()
                || directory
                    .ancestors()
                    .any(|ancestor| declares_tailwind(&root.join(ancestor)));
            let markers = eligible.then(|| {
                tempest_project::read_bounded(&absolute, INPUT_BYTES)
                    .ok()
                    .and_then(|source| {
                        Some(tempest_syntax::class_tokens::dark_mode_markers(
                            path,
                            std::str::from_utf8(&source).ok()?,
                        ))
                    })
                    .unwrap_or_default()
            });
            self.configs.insert(path.to_owned(), markers);
        } else if css(path) {
            self.stylesheets.remove(path);
            if absolute.is_file() && imports_tailwind(&absolute) {
                self.stylesheets.insert(path.to_owned());
            }
        }
    }
}
