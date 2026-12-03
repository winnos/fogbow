use std::{
    collections::HashMap,
    fmt, io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, SystemTime},
};

use tempest_project::{TrustStore, jsonc::ConfigError};

use crate::{
    FetchError, Installed, Lockfile, Section, SpecKind, Transport,
    advisories::{self, Report, Store},
    cacache::Cacache,
    cache::{Cache, CacheEntry},
    installed,
    manifest::{self, Dependency},
    npmrc::{DEFAULT_REGISTRY, Npmrc},
    registry::Package,
    spec::{Spec, valid_package_name},
};

type EnvLookup = dyn Fn(&str) -> Option<String> + Send + Sync;

pub struct Options {
    pub cache_dir: PathBuf,
    pub network: bool,
    pub user_npmrc: Option<PathBuf>,
    pub env: Arc<EnvLookup>,
    pub clock: Arc<dyn Fn() -> SystemTime + Send + Sync>,
}

pub struct HintRequest<'a> {
    pub project_root: &'a Path,
    pub manifest: &'a Path,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Freshness {
    Fresh,
    Stale,
    Offline { fetched_at: SystemTime },
    Missing,
    Unavailable(Reason),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reason {
    UnsupportedAuth,
    InsecureRegistryWithToken,
    NotFound,
    Unauthorized,
    InvalidName,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Hint {
    pub name: String,
    pub section: Section,
    pub declared: String,
    /// Byte range of the version string contents in the original manifest.
    pub declared_range: Range<usize>,
    pub spec: SpecKind,
    pub latest: Option<String>,
    pub compatible: Option<String>,
    pub installed: Installed,
    pub freshness: Freshness,
    pub private_registry: bool,
    pub upgrade_fix_allowed: bool,
    pub safe: Option<String>,
    pub installed_vulnerable: bool,
    pub source: Option<Source>,
    pub fetched_at: Option<SystemTime>,
    pub advisory_checked_at: Option<SystemTime>,
    pub name_range: Range<usize>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    TempestCache,
    NpmCache,
}

#[derive(Debug)]
pub enum HintError {
    Io(io::Error),
    Manifest(ConfigError),
    OutsideProject,
}

impl fmt::Display for HintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Manifest(error) => error.fmt(f),
            Self::OutsideProject => f.write_str("Package manifest is outside the project"),
        }
    }
}

impl std::error::Error for HintError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Manifest(error) => Some(error),
            Self::OutsideProject => None,
        }
    }
}

#[derive(Debug)]
pub struct Update {
    pub name: String,
    pub result: Result<(), FetchError>,
}

pub struct NpmHints {
    cache: Arc<Cache>,
    user_npmrc: Option<PathBuf>,
    env: Arc<EnvLookup>,
    workers: Option<Workers>,
    updates: Receiver<Update>,
    cacache: Cacache,
}

struct LocalSources {
    npm_cache: Option<PathBuf>,
    lockfile: Option<Lockfile>,
    report: Option<Report>,
}

impl NpmHints {
    pub fn new(options: Options, transport: Arc<dyn Transport>) -> io::Result<Self> {
        let cache = Arc::new(Cache::new(options.cache_dir, options.clock)?);
        let (send, updates) = mpsc::channel();
        let workers = options
            .network
            .then(|| Workers::new(&cache, transport, send))
            .transpose()?;
        Ok(Self {
            cache,
            user_npmrc: options.user_npmrc,
            env: options.env,
            workers,
            updates,
            cacache: Cacache::default(),
        })
    }

    pub fn updates(&self) -> &Receiver<Update> {
        &self.updates
    }

    /// Returns local hints and queues any refreshes without waiting for the network.
    pub fn hints(
        &self,
        request: &HintRequest<'_>,
        trust: &TrustStore,
    ) -> Result<Vec<Hint>, HintError> {
        let root = request.project_root.canonicalize().map_err(HintError::Io)?;
        let path = request.manifest.canonicalize().map_err(HintError::Io)?;
        let dir = path
            .parent()
            .filter(|dir| dir.starts_with(&root))
            .ok_or(HintError::OutsideProject)?;
        let dependencies = manifest::dependencies(&path)?;
        let npmrc = Arc::new(Npmrc::load(
            &root,
            dir,
            self.user_npmrc.as_deref(),
            self.env.as_ref(),
            trust,
        ));
        Ok(dependencies
            .into_iter()
            .map(|dependency| self.hint(dependency, &root, dir, &npmrc, None))
            .collect())
    }

    fn hint(
        &self,
        dependency: Dependency,
        root: &Path,
        dir: &Path,
        npmrc: &Arc<Npmrc>,
        local: Option<&LocalSources>,
    ) -> Hint {
        let spec = Spec::parse(&dependency.declared);
        let package = spec.package_name(&dependency.name);
        let mut hint = Hint {
            name: dependency.name.clone(),
            section: dependency.section,
            declared: dependency.declared.clone(),
            declared_range: dependency.declared_range,
            spec: spec.kind(),
            latest: None,
            compatible: None,
            installed: Installed::NotInstalled,
            freshness: Freshness::Missing,
            private_registry: false,
            upgrade_fix_allowed: false,
            safe: None,
            installed_vulnerable: false,
            source: None,
            fetched_at: None,
            advisory_checked_at: None,
            name_range: dependency.name_range,
        };
        if !valid_package_name(&dependency.name) || !valid_package_name(package) {
            hint.freshness = Freshness::Unavailable(Reason::InvalidName);
            return hint;
        }

        let mut versions = None;
        let selector = spec.selector();
        if let Some(selector) = selector {
            let registry = npmrc.registry(package);
            hint.private_registry = registry != DEFAULT_REGISTRY;
            hint.upgrade_fix_allowed = !hint.private_registry;
            let (entry, freshness) = self.entry(registry, package, &hint.name, npmrc);
            hint.freshness = freshness;
            let entry = if let Some(entry) = entry {
                hint.source = Some(Source::TempestCache);
                Some(Arc::new(entry))
            } else {
                local
                    .and_then(|local| local.npm_cache.as_deref())
                    .and_then(|cache| self.cacache.read(cache, registry, package))
                    .filter(|entry| {
                        !entry
                            .versions
                            .iter()
                            .chain(entry.dist_tags.keys())
                            .chain(entry.dist_tags.values())
                            .any(|value| npmrc.contains_token(value))
                    })
                    .inspect(|entry| {
                        hint.source = Some(Source::NpmCache);
                        hint.freshness = Freshness::Offline {
                            fetched_at: entry.fetched_at,
                        };
                    })
            };
            if let Some(entry) = entry {
                hint.fetched_at = Some(entry.fetched_at);
                hint.compatible = selector.compatible(&entry.versions, &entry.dist_tags);
                hint.latest = entry.dist_tags.get("latest").cloned();
                versions = Some(entry);
            }
        }
        hint.installed = installed::find(
            root,
            dir,
            &dependency.name,
            selector,
            hint.compatible.as_deref(),
        );
        if hint.installed == Installed::NotInstalled
            && let Some(version) = local
                .and_then(|local| local.lockfile.as_ref())
                .and_then(|lockfile| lockfile.version(dir, &dependency.name))
        {
            hint.installed = Installed::Version {
                satisfies: selector.map_or(Some(true), |selector| {
                    selector.satisfies(&version, hint.compatible.as_deref())
                }),
                version,
            };
        }
        if !hint.private_registry
            && let Some(report) = local.and_then(|local| local.report.as_ref())
            && report.covers(&hint.name, package)
            && let Some(entry) = versions
        {
            let advisories = report
                .advisories
                .iter()
                .filter(|advisory| advisory.package == dependency.name)
                .collect::<Vec<_>>();
            let current = match &hint.installed {
                Installed::Version { version, .. } => {
                    hint.installed_vulnerable = advisories::affects(version, &advisories);
                    Some(version.as_str())
                }
                Installed::NotInstalled => hint.compatible.as_deref(),
            };
            hint.safe = current.and_then(|current| {
                advisories::safe_candidate(&entry.versions, current, &advisories)
            });
            hint.advisory_checked_at = hint.safe.as_ref().map(|_| report.checked_at);
        }
        hint
    }

    fn entry(
        &self,
        registry: &str,
        name: &str,
        dependency: &str,
        npmrc: &Arc<Npmrc>,
    ) -> (Option<CacheEntry>, Freshness) {
        let package = Package {
            registry: registry.to_owned(),
            name: name.to_owned(),
        };
        if let Some(reason) = package.blocked(npmrc) {
            return (None, Freshness::Unavailable(reason));
        }

        let Some(workers) = &self.workers else {
            let entry = self.cache.read(registry, name);
            let freshness = offline(&entry);
            return (entry, freshness);
        };

        // Hold this through the cache read and queue decision. A fetch publishes its
        // cache entry before clearing Pending, so a concurrent read cannot queue it twice.
        let mut states = workers.states.lock().expect("npm refresh state");
        let entry = self.cache.read(registry, name);
        if entry
            .as_ref()
            .is_some_and(|entry| self.cache.is_fresh(entry))
        {
            return (entry, Freshness::Fresh);
        }
        let backoff = match states.get(&package) {
            Some(Refresh::Pending) => {
                let freshness = pending(&entry);
                return (entry, freshness);
            }
            Some(Refresh::Failed(failure)) => {
                let auth_changed = failure.reason == Some(Reason::Unauthorized)
                    && failure.auth != package.auth_fingerprint(npmrc);
                if auth_changed {
                    INITIAL_BACKOFF
                } else if self
                    .cache
                    .now()
                    .duration_since(failure.at)
                    .unwrap_or_default()
                    >= failure.backoff
                {
                    (failure.backoff * 2).min(MAX_BACKOFF)
                } else {
                    let freshness = failure.reason.as_ref().map_or_else(
                        || offline(&entry),
                        |reason| Freshness::Unavailable(reason.clone()),
                    );
                    return (entry, freshness);
                }
            }
            None => INITIAL_BACKOFF,
        };

        let refresh = Job {
            package,
            dependency: dependency.to_owned(),
            npmrc: Arc::clone(npmrc),
            cached: entry.clone(),
            backoff,
        };
        states.insert(refresh.package.clone(), Refresh::Pending);
        let freshness = if let Err(error) = workers.send.send(refresh) {
            states.remove(&error.0.package);
            offline(&entry)
        } else {
            pending(&entry)
        };
        (entry, freshness)
    }

    /// Returns hints for the current buffer using the registry cache, npm's
    /// read-only cache and the project's lockfile. Only opt-in refresh is queued.
    pub fn hints_for_source(
        &self,
        text: &str,
        request: &HintRequest<'_>,
        trust: &TrustStore,
    ) -> Result<Vec<Hint>, HintError> {
        let root = request.project_root.canonicalize().map_err(HintError::Io)?;
        let path = request.manifest.canonicalize().map_err(HintError::Io)?;
        let dir = path
            .parent()
            .filter(|dir| dir.starts_with(&root))
            .ok_or(HintError::OutsideProject)?;
        let dependencies = manifest::dependencies_from_source(&path, text)?;
        let npmrc = Arc::new(Npmrc::load(
            &root,
            dir,
            self.user_npmrc.as_deref(),
            self.env.as_ref(),
            trust,
        ));
        let lockfile = Lockfile::find(&root, dir);
        let report =
            Store::new(self.cache.directory()).load_for_project(&root, &path, self.cache.now());
        let local = LocalSources {
            npm_cache: npmrc.cache_directory(self.env.as_ref()),
            lockfile,
            report,
        };
        Ok(dependencies
            .into_iter()
            .map(|dependency| self.hint(dependency, &root, dir, &npmrc, Some(&local)))
            .collect())
    }
}

fn pending(entry: &Option<CacheEntry>) -> Freshness {
    if entry.is_some() {
        Freshness::Stale
    } else {
        Freshness::Missing
    }
}

fn offline(entry: &Option<CacheEntry>) -> Freshness {
    entry
        .as_ref()
        .map_or(Freshness::Missing, |entry| Freshness::Offline {
            fetched_at: entry.fetched_at,
        })
}

struct Job {
    package: Package,
    dependency: String,
    npmrc: Arc<Npmrc>,
    cached: Option<CacheEntry>,
    backoff: Duration,
}

const INITIAL_BACKOFF: Duration = Duration::from_secs(60);
const MAX_BACKOFF: Duration = Duration::from_secs(3600);

enum Refresh {
    Pending,
    Failed(Failure),
}

struct Failure {
    at: SystemTime,
    backoff: Duration,
    reason: Option<Reason>,
    auth: Option<[u8; 32]>,
}

struct Workers {
    states: Arc<Mutex<HashMap<Package, Refresh>>>,
    send: Sender<Job>,
}

impl Workers {
    fn new(
        cache: &Arc<Cache>,
        transport: Arc<dyn Transport>,
        updates: Sender<Update>,
    ) -> io::Result<Self> {
        let states = Arc::new(Mutex::new(HashMap::new()));
        let (send, receive) = mpsc::channel::<Job>();
        let receive = Arc::new(Mutex::new(receive));
        for _ in 0..4 {
            let states = Arc::downgrade(&states);
            let receive = Arc::clone(&receive);
            let cache = Arc::clone(cache);
            let transport = Arc::clone(&transport);
            let updates = updates.clone();
            thread::Builder::new()
                .name("tempest-npm".into())
                .spawn(move || {
                    loop {
                        let job = receive.lock().expect("npm refresh queue").recv();
                        let Ok(Job {
                            package,
                            dependency,
                            npmrc,
                            cached,
                            backoff,
                        }) = job
                        else {
                            break;
                        };
                        if states.strong_count() == 0 {
                            break;
                        }
                        let result = package.fetch(&cache, transport.as_ref(), &npmrc, cached);
                        let Some(states) = states.upgrade() else {
                            break;
                        };
                        let mut states = states.lock().expect("npm refresh state");
                        match &result {
                            Ok(()) => {
                                states.remove(&package);
                            }
                            Err(error) => {
                                let reason = match error {
                                    FetchError::Unavailable(reason) => Some(reason.clone()),
                                    _ => None,
                                };
                                let auth = if reason == Some(Reason::Unauthorized) {
                                    package.auth_fingerprint(&npmrc)
                                } else {
                                    None
                                };
                                states.insert(
                                    package,
                                    Refresh::Failed(Failure {
                                        at: cache.now(),
                                        backoff,
                                        reason,
                                        auth,
                                    }),
                                );
                            }
                        }
                        if updates
                            .send(Update {
                                name: dependency,
                                result,
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })?;
        }
        Ok(Self { states, send })
    }
}
