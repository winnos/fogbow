//! Local, lockfile-scoped findings from the last explicit npm audit.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use nodejs_semver::{Range, Version};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempest_project::atomic;

use crate::{HintError, Lockfile, cacache::read_bounded, manifest, spec::Spec};

const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Advisory {
    pub package: String,
    pub vulnerable_range: String,
    pub id: String,
    pub severity: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Report {
    pub checked_at: SystemTime,
    pub advisories: Vec<Advisory>,
    #[serde(default)]
    packages: BTreeMap<String, String>,
}

impl Report {
    pub fn new<'a>(
        checked_at: SystemTime,
        advisories: Vec<Advisory>,
        declarations: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Self {
        let packages = declarations
            .into_iter()
            .filter_map(|(name, declared)| {
                let spec = Spec::parse(declared);
                spec.selector()?;
                Some((name.to_owned(), spec.package_name(name).to_owned()))
            })
            .collect();
        Self {
            checked_at,
            advisories,
            packages,
        }
    }

    pub fn from_manifest(
        path: &Path,
        checked_at: SystemTime,
        advisories: Vec<Advisory>,
    ) -> Result<Self, HintError> {
        let declarations = manifest::dependencies(path)?;
        Ok(Self::new(
            checked_at,
            advisories,
            declarations
                .iter()
                .map(|dependency| (dependency.name.as_str(), dependency.declared.as_str())),
        ))
    }

    pub(crate) fn covers(&self, name: &str, package: &str) -> bool {
        self.packages
            .get(name)
            .is_some_and(|target| target == package)
    }
}

/// An alias hit is cacheable only if the audit names the declared target.
pub fn matches_alias_target(declared: &str, reported: &str) -> bool {
    match Spec::parse(declared) {
        Spec::Alias { target, .. } => target == reported,
        _ => true,
    }
}

pub(crate) fn affects(version: &str, advisories: &[&Advisory]) -> bool {
    Version::parse(version).is_ok_and(|version| {
        advisories.iter().any(|advisory| {
            Range::parse(&advisory.vulnerable_range).is_ok_and(|range| range.satisfies(&version))
        })
    })
}

#[derive(Deserialize, Serialize)]
struct StoredReport {
    lockfile_hash: String,
    report: Report,
}

pub struct Store(PathBuf);

impl Store {
    pub fn new(cache_dir: &Path) -> Self {
        Self(cache_dir.join("advisories"))
    }

    pub fn save(&self, manifest: &Path, lockfile: &Lockfile, report: &Report) -> io::Result<()> {
        let path = self.path(manifest)?;
        fs::create_dir_all(&self.0)?;
        atomic::write(
            &path,
            &serde_json::to_vec(&StoredReport {
                lockfile_hash: lockfile.hash.clone(),
                report: report.clone(),
            })?,
        )
    }

    pub fn load(&self, manifest: &Path, lockfile: &Lockfile, now: SystemTime) -> Option<Report> {
        let stored = self.read_fresh(manifest, now)?;
        (stored.lockfile_hash == lockfile.hash).then_some(stored.report)
    }

    pub(crate) fn load_for_project(
        &self,
        root: &Path,
        manifest: &Path,
        now: SystemTime,
    ) -> Option<Report> {
        let stored = self.read_fresh(manifest, now)?;
        let lockfile = Lockfile::for_audit(root, manifest.parent()?)?;
        (stored.lockfile_hash == lockfile.hash).then_some(stored.report)
    }

    fn read_fresh(&self, manifest: &Path, now: SystemTime) -> Option<StoredReport> {
        let path = self.path(manifest).ok()?;
        let stored: StoredReport = serde_json::from_slice(&read_bounded(&path)?).ok()?;
        let age = now.duration_since(stored.report.checked_at).ok()?;
        (age <= MAX_AGE).then_some(stored)
    }

    fn path(&self, manifest: &Path) -> io::Result<PathBuf> {
        let canonical = manifest.canonicalize()?;
        let digest = Sha256::digest(canonical.as_os_str().as_encoded_bytes());
        Ok(self.0.join(format!("{digest:x}.json")))
    }
}

/// Finds a stable upgrade outside every recorded range for a flagged package.
pub fn safe_candidate(
    versions: &[String],
    declared: &str,
    advisories: &[&Advisory],
) -> Option<String> {
    if advisories.is_empty() {
        return None;
    }
    let current = Version::parse(declared).ok()?;
    let ranges = advisories
        .iter()
        .map(|advisory| Range::parse(&advisory.vulnerable_range))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    versions
        .iter()
        .filter_map(|version| Version::parse(version).ok())
        .filter(|version| version > &current && !version.is_prerelease())
        .filter(|version| ranges.iter().all(|range| !range.satisfies(version)))
        .max()
        .map(|version| version.to_string())
}
