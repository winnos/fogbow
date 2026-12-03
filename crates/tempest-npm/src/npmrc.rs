use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use tempest_project::TrustStore;

use crate::secret::Secret;

pub(crate) const DEFAULT_REGISTRY: &str = "https://registry.npmjs.org/";

#[derive(Default)]
pub(crate) struct Npmrc {
    registry: Option<String>,
    scoped_registries: BTreeMap<String, String>,
    tokens: BTreeMap<String, Secret>,
    unsupported_auth: BTreeSet<String>,
    cache: Option<String>,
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
        let user_cache = config.cache.take();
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
        config.cache = user_cache;
        config
    }

    pub(crate) fn cache_directory(
        &self,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Option<std::path::PathBuf> {
        let configured = env("npm_config_cache")
            .or_else(|| env("NPM_CONFIG_CACHE"))
            .or_else(|| self.cache.clone());
        let directory = match configured.as_deref() {
            Some(path) if path.starts_with("~/") => Path::new(&env("HOME")?).join(&path[2..]),
            Some(path) => path.into(),
            None => Path::new(&env("HOME")?).join(".npm"),
        };
        // The hint reader has no npm working directory for relative user settings.
        directory.is_absolute().then(|| directory.join("_cacache"))
    }

    pub(crate) fn registry(&self, package: &str) -> &str {
        package
            .split_once('/')
            .and_then(|(scope, _)| self.scoped_registries.get(scope))
            .or(self.registry.as_ref())
            .map_or(DEFAULT_REGISTRY, String::as_str)
    }

    pub(crate) fn token(&self, scope: &str) -> Option<&Secret> {
        self.tokens
            .iter()
            .filter(|(key, _)| scope.starts_with(key.as_str()))
            .max_by_key(|(key, _)| key.len())
            .map(|(_, token)| token)
            .filter(|token| !token.as_str().is_empty())
    }

    pub(crate) fn has_unsupported_auth(&self, scope: &str) -> bool {
        self.unsupported_auth
            .iter()
            .any(|key| scope.starts_with(key))
    }

    pub(crate) fn contains_token(&self, value: &str) -> bool {
        self.tokens.values().any(|token| {
            let token = token.as_str();
            !token.is_empty() && value.contains(token)
        })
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
            if key == "cache" {
                self.cache = Some(expand(value, env));
            } else if key == "registry" {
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
            } else if let Some((scope, kind)) = key.rsplit_once(':')
                && scope.starts_with("//")
                && scope.ends_with('/')
                && matches!(
                    kind,
                    "_auth" | "username" | "_password" | "certfile" | "keyfile"
                )
            {
                self.unsupported_auth.insert(scope.to_owned());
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
