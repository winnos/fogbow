use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    path::{Path, PathBuf},
};

use crate::{
    ArchiveLimits, Capability, InstallError, Manifest, ManifestError, PluginId, Source, Version,
    archive, state,
};

#[derive(Clone, Debug)]
pub struct Store {
    directory: PathBuf,
    bundled: Option<PathBuf>,
    engine: Version,
}

#[derive(Debug)]
pub enum StoreError {
    Io(io::Error),
    UnknownPlugin,
    BundledNotUninstallable,
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::UnknownPlugin => f.write_str("Unknown plugin"),
            Self::BundledNotUninstallable => f.write_str("Bundled plugins cannot be uninstalled"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug)]
pub struct Registry {
    plugins: Vec<Plugin>,
    errors: Vec<DiscoveryError>,
}

impl Registry {
    pub fn plugins(&self) -> &[Plugin] {
        &self.plugins
    }

    pub fn get(&self, id: &PluginId) -> Option<&Plugin> {
        let index = self
            .plugins
            .binary_search_by(|plugin| plugin.manifest.id.cmp(id))
            .ok()?;
        Some(&self.plugins[index])
    }

    pub fn errors(&self) -> &[DiscoveryError] {
        &self.errors
    }
}

#[derive(Debug)]
pub struct Plugin {
    pub manifest: Manifest,
    pub source: Source,
    pub root: PathBuf,
    pub enablement: Enablement,
    /// Persisted grants limited to capabilities declared by this manifest.
    pub granted: BTreeSet<Capability>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enablement {
    Enabled,
    Disabled,
    CrashDisabled,
}

#[derive(Debug)]
pub struct DiscoveryError {
    pub source: Source,
    pub directory: PathBuf,
    pub errors: Vec<ManifestError>,
}

impl Store {
    /// `app_support` is the per-user directory. State lives under `<app_support>/plugins`.
    pub fn new(app_support: impl AsRef<Path>, bundled: Option<PathBuf>, engine: Version) -> Self {
        Self {
            directory: app_support.as_ref().join("plugins"),
            bundled,
            engine,
        }
    }

    pub fn plugins_dir(&self) -> &Path {
        &self.directory
    }

    pub fn engine(&self) -> &Version {
        &self.engine
    }

    pub fn discover(&self) -> Registry {
        self.sweep_staging();
        let mut registry = self.scan();
        // Read state after the directories so a newly published plugin uses the latest state.
        let state = state::State::load(&self.directory);
        for plugin in &mut registry.plugins {
            let Some(entry) = state.plugins.get(plugin.manifest.id.as_str()) else {
                continue;
            };
            if let Some(granted) = &entry.granted {
                plugin.granted = granted
                    .iter()
                    .filter_map(|name| Capability::parse(name))
                    .filter(|capability| plugin.manifest.capabilities.contains(capability))
                    .collect();
            }
            plugin.enablement =
                if entry.crash_disabled.as_deref() == Some(plugin.manifest.version.as_str()) {
                    Enablement::CrashDisabled
                } else {
                    match entry.enabled {
                        Some(true) => Enablement::Enabled,
                        Some(false) => Enablement::Disabled,
                        None => plugin.enablement,
                    }
                };
        }
        registry
    }

    pub fn enable(&self, id: &PluginId) -> Result<(), StoreError> {
        self.set_enabled(id, true)
    }

    pub fn disable(&self, id: &PluginId) -> Result<(), StoreError> {
        self.set_enabled(id, false)
    }

    #[cfg(unix)]
    pub(crate) fn mark_crash_disabled<G>(
        &self,
        id: &PluginId,
        version: &Version,
        running_guard: impl Fn() -> Option<G>,
    ) -> io::Result<bool> {
        let Some(_lock) =
            state::lock_until_cancelled(&self.directory, || running_guard().is_none())?
        else {
            return Ok(false);
        };
        let mut state = state::State::load(&self.directory);
        let entry = state.plugins.entry(id.as_str().to_owned()).or_default();
        entry.crash_disabled = Some(version.as_str().to_owned());
        // Stop and host closure share this guard with the write, so neither can
        // be overtaken by a crash-disable write waiting for the file lock.
        let Some(_running) = running_guard() else {
            return Ok(false);
        };
        state.write(&self.directory)?;
        Ok(true)
    }

    pub fn grant(&self, id: &PluginId, capabilities: &[Capability]) -> Result<(), StoreError> {
        self.update_grants(id, capabilities, true)
    }

    pub fn revoke(&self, id: &PluginId, capabilities: &[Capability]) -> Result<(), StoreError> {
        self.update_grants(id, capabilities, false)
    }

    /// Installs a local gzip-compressed tar archive without enabling the plugin.
    pub fn install_archive(
        &self,
        archive: &Path,
        limits: &ArchiveLimits,
    ) -> Result<PluginId, InstallError> {
        let _lock = state::lock(&self.directory)?;
        let staging = self.directory.join(".staging");
        fs::create_dir_all(&staging)?;
        if !staging.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Plugin staging must be a directory").into());
        }
        let staged = tempfile::Builder::new().tempdir_in(&staging)?;
        archive::extract(archive, staged.path(), limits)?;
        let id = Manifest::load(staged.path(), Source::User, &self.engine)
            .map_err(InstallError::Manifest)?
            .id;

        if let Some(bundled) = &self.bundled
            && entry_exists(&bundled.join(id.as_str()))?
        {
            return Err(InstallError::BundledId(id));
        }
        let installed = self.directory.join("installed");
        let destination = installed.join(id.as_str());
        if entry_exists(&destination)? {
            return Err(InstallError::AlreadyInstalled(id));
        }

        let mut state = state::State::load(&self.directory);
        state.plugins.remove(id.as_str());
        // Publish before the rename so discovery cannot see the new plugin with old grants.
        state.write(&self.directory)?;
        fs::create_dir_all(&installed)?;
        if !installed.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Installed plugins must be in a directory").into());
        }
        let installed = fs::File::open(installed)?;
        let staged = staged.keep();
        if let Err(error) = fs::rename(&staged, &destination) {
            fs::remove_dir_all(&staged)?;
            return Err(error.into());
        }
        installed.sync_all()?;
        Ok(id)
    }

    /// The caller must stop a running plugin before uninstalling it.
    pub fn uninstall(&self, id: &PluginId) -> Result<(), StoreError> {
        let _lock = state::lock(&self.directory)?;
        if let Some(bundled) = &self.bundled
            && entry_exists(&bundled.join(id.as_str()))?
        {
            return Err(StoreError::BundledNotUninstallable);
        }
        let root = self.directory.join("installed").join(id.as_str());
        match root.metadata() {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(StoreError::UnknownPlugin),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::UnknownPlugin);
            }
            Err(error) => return Err(error.into()),
        }

        let staging = self.directory.join(".staging");
        fs::create_dir_all(&staging)?;
        if !staging.symlink_metadata()?.is_dir() {
            return Err(io::Error::other("Plugin staging must be a directory").into());
        }
        let removed = tempfile::tempdir_in(staging)?;
        let mut state = state::State::load(&self.directory);
        state.plugins.remove(id.as_str());
        // Publish first so an interrupted uninstall leaves a disabled plugin.
        state.write(&self.directory)?;
        fs::rename(&root, removed.path().join(id.as_str()))?;
        removed.close()?;
        Ok(())
    }

    fn set_enabled(&self, id: &PluginId, enabled: bool) -> Result<(), StoreError> {
        let _lock = state::lock(&self.directory)?;
        if self.scan().get(id).is_none() {
            return Err(StoreError::UnknownPlugin);
        }
        let mut state = state::State::load(&self.directory);
        let entry = state.plugins.entry(id.as_str().to_owned()).or_default();
        entry.enabled = Some(enabled);
        entry.crash_disabled = None;
        Ok(state.write(&self.directory)?)
    }

    fn update_grants(
        &self,
        id: &PluginId,
        capabilities: &[Capability],
        grant: bool,
    ) -> Result<(), StoreError> {
        let _lock = state::lock(&self.directory)?;
        let registry = self.scan();
        let plugin = registry.get(id).ok_or(StoreError::UnknownPlugin)?;
        let mut state = state::State::load(&self.directory);
        let entry = state.plugins.entry(id.as_str().to_owned()).or_default();
        let mut granted: BTreeSet<_> = entry
            .granted
            .take()
            .map(|names| names.into_iter().collect())
            .unwrap_or_else(|| {
                plugin
                    .granted
                    .iter()
                    .map(|capability| capability.as_str().to_owned())
                    .collect()
            });
        for capability in capabilities {
            if grant {
                granted.insert(capability.as_str().to_owned());
            } else {
                granted.remove(capability.as_str());
            }
        }
        entry.granted = Some(granted.into_iter().collect());
        Ok(state.write(&self.directory)?)
    }

    fn scan(&self) -> Registry {
        let installed = self.directory.join("installed");
        let sources = [
            (Source::Bundled, self.bundled.as_deref()),
            (Source::User, Some(installed.as_path())),
        ];
        let mut plugins = BTreeMap::new();
        let mut errors = Vec::new();
        for (source, directory) in sources {
            let Some(directory) = directory else {
                continue;
            };
            let unreadable = |directory: PathBuf, error: io::Error| DiscoveryError {
                source,
                directory,
                errors: vec![ManifestError::Unreadable(error.kind())],
            };
            let entries = match fs::read_dir(directory) {
                Ok(entries) => entries,
                Err(error) if missing_entry(directory, &error) => continue,
                Err(error) => {
                    errors.push(unreadable(directory.to_path_buf(), error));
                    continue;
                }
            };
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(error) => {
                        errors.push(unreadable(directory.to_path_buf(), error));
                        continue;
                    }
                };
                let name = entry.file_name();
                if name.as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                let root = entry.path();
                match root.metadata() {
                    Ok(metadata) if metadata.is_dir() => {}
                    Ok(_) => continue,
                    Err(error) if missing_entry(&root, &error) => continue,
                    Err(error) => {
                        errors.push(unreadable(root, error));
                        continue;
                    }
                }
                match Manifest::load(&root, source, &self.engine).and_then(|manifest| {
                    let mut errors = Vec::new();
                    if name != manifest.id.as_str() {
                        errors.push(ManifestError::IdMismatch);
                    }
                    if plugins.contains_key(&manifest.id) {
                        errors.push(ManifestError::DuplicateId);
                    }
                    if errors.is_empty() {
                        Ok(manifest)
                    } else {
                        Err(errors)
                    }
                }) {
                    Ok(manifest) => {
                        let granted = match source {
                            Source::Bundled => manifest.capabilities.clone(),
                            Source::User => BTreeSet::new(),
                        };
                        plugins.insert(
                            manifest.id.clone(),
                            Plugin {
                                manifest,
                                source,
                                root,
                                enablement: match source {
                                    Source::Bundled => Enablement::Enabled,
                                    Source::User => Enablement::Disabled,
                                },
                                granted,
                            },
                        );
                    }
                    Err(mut rejected) => {
                        // Reserved user manifests cannot return their parsed id.
                        if rejected.contains(&ManifestError::ReservedId)
                            && name
                                .to_str()
                                .and_then(PluginId::parse)
                                .is_some_and(|id| plugins.contains_key(&id))
                        {
                            rejected.push(ManifestError::DuplicateId);
                        }
                        errors.push(DiscoveryError {
                            source,
                            directory: root,
                            errors: rejected,
                        });
                    }
                }
            }
        }
        Registry {
            plugins: plugins.into_values().collect(),
            errors,
        }
    }

    fn sweep_staging(&self) {
        let staging = self.directory.join(".staging");
        if !staging.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            return;
        }
        let Some(_lock) = state::try_lock(&self.directory) else {
            return;
        };
        for entry in fs::read_dir(staging).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                let _ = fs::remove_dir_all(entry.path());
            } else {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn missing_entry(path: &Path, error: &io::Error) -> bool {
    // A dangling symlink is present even though following it returns NotFound.
    error.kind() == io::ErrorKind::NotFound && matches!(entry_exists(path), Ok(false))
}

fn entry_exists(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
