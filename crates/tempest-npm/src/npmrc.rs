use std::{collections::BTreeMap, fs, path::Path};

use tempest_project::TrustStore;

use crate::secret::Secret;

pub(crate) const DEFAULT_REGISTRY: &str = "https://registry.npmjs.org/";

#[derive(Default)]
pub(crate) struct Npmrc {
    registry: Option<String>,
    scoped_registries: BTreeMap<String, String>,
    tokens: BTreeMap<String, Secret>,
}

impl Npmrc {
    pub(crate) fn load(
        root: &Path,
        manifest_dir: &Path,
        user_file: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
        trust: &TrustStore,
    ) -> Self {
        let mut config = Self::default();
        if let Some(file) = user_file {
            config.read(file, env);
        }
        if TrustStore::load(trust.directory()).is_trusted(root) {
            let dirs = manifest_dir
                .ancestors()
                .take_while(|dir| dir.starts_with(root))
                .collect::<Vec<_>>();
            for dir in dirs.into_iter().rev() {
                if let Ok(file) = dir.join(".npmrc").canonicalize()
                    && file.starts_with(root)
                {
                    config.read(&file, env);
                }
            }
        }
        config
    }

    pub(crate) fn registry(&self, package: &str) -> &str {
        package
            .split_once('/')
            .and_then(|(scope, _)| self.scoped_registries.get(scope))
            .or(self.registry.as_ref())
            .map_or(DEFAULT_REGISTRY, String::as_str)
    }

    fn read(&mut self, file: &Path, env: &dyn Fn(&str) -> Option<String>) {
        let Ok(source) = fs::read_to_string(file) else {
            return;
        };
        for line in source.lines() {
            let line = line.split([';', '#']).next().unwrap_or_default();
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if key == "registry" {
                self.registry = Some(registry_url(value, env));
            } else if let Some(scope) = key.strip_suffix(":registry")
                && scope.starts_with('@')
            {
                self.scoped_registries
                    .insert(scope.to_owned(), registry_url(value, env));
            } else if let Some(scope) = key.strip_suffix(":_authToken")
                && scope.starts_with("//")
                && scope.ends_with('/')
            {
                self.tokens
                    .insert(scope.to_owned(), Secret::new(expand(value, env)));
            }
        }
    }
}

fn registry_url(value: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut registry = expand(value, env);
    if !registry.ends_with('/') {
        registry.push('/');
    }
    registry
}

fn expand(mut value: &str, env: &dyn Fn(&str) -> Option<String>) -> String {
    let mut expanded = String::new();
    while let Some((prefix, placeholder)) = value.split_once("${") {
        let Some((name, rest)) = placeholder.split_once('}') else {
            break;
        };
        expanded.push_str(prefix);
        if let Some(replacement) = env(name) {
            expanded.push_str(&replacement);
        } else {
            expanded.push_str("${");
            expanded.push_str(name);
            expanded.push('}');
        }
        value = rest;
    }
    expanded.push_str(value);
    expanded
}
