use std::{collections::BTreeMap, path::PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::{
    AdvisoryHit, AuditReport, AuditWarning, DeclaredDependency, DependencyFinding, PackageManager,
};

#[derive(Debug)]
pub(crate) enum OutputError {
    Invalid(String),
    Manager(String),
    NoLockfile(String),
}

impl From<serde_json::Error> for OutputError {
    fn from(error: serde_json::Error) -> Self {
        Self::Invalid(error.to_string())
    }
}

impl OutputError {
    pub(crate) fn manager(code: Option<&str>, summary: String) -> Self {
        match code {
            Some("ENOLOCK" | "EAUDITNOLOCK" | "ERR_PNPM_NO_LOCKFILE") => Self::NoLockfile(summary),
            _ => Self::Manager(summary),
        }
    }
}

pub(crate) fn json_report(stdout: &[u8]) -> Result<Value, OutputError> {
    let value: Value = serde_json::from_slice(stdout)?;
    if let Some(error) = value.get("error") {
        let code = error.get("code").and_then(Value::as_str);
        let summary = ["summary", "message"]
            .into_iter()
            .find_map(|key| error.get(key).and_then(Value::as_str))
            .or_else(|| error.as_str())
            .or(code)
            .unwrap_or("The package manager reported an audit error");
        return Err(OutputError::manager(code, summary.to_owned()));
    }
    Ok(value)
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum AdvisoryId {
    Number(u64),
    Text(String),
}

impl From<AdvisoryId> for String {
    fn from(id: AdvisoryId) -> Self {
        match id {
            AdvisoryId::Number(id) => id.to_string(),
            AdvisoryId::Text(id) => id,
        }
    }
}

pub(crate) struct ReportBuilder<'a> {
    pub(crate) declared: &'a BTreeMap<String, DeclaredDependency>,
    pub(crate) warnings: Vec<AuditWarning>,
    findings: BTreeMap<String, DependencyFinding>,
    unmapped: Vec<AdvisoryHit>,
}

impl<'a> ReportBuilder<'a> {
    pub(crate) fn new(declared: &'a BTreeMap<String, DeclaredDependency>) -> Self {
        Self {
            declared,
            warnings: Vec::new(),
            findings: BTreeMap::new(),
            unmapped: Vec::new(),
        }
    }

    pub(crate) fn record(&mut self, root: Option<&str>, hit: AdvisoryHit) {
        if let Some(dependency) = root.and_then(|root| self.declared.get(root)) {
            let finding = self
                .findings
                .entry(dependency.name.clone())
                .or_insert_with(|| DependencyFinding {
                    dependency: dependency.clone(),
                    hits: Vec::new(),
                });
            merge_hit(&mut finding.hits, hit);
        } else {
            let warning = AuditWarning::UnmappedAdvisory {
                package: hit.package.clone(),
                id: hit.advisory.id.clone(),
            };
            if merge_hit(&mut self.unmapped, hit) && !self.warnings.contains(&warning) {
                self.warnings.push(warning);
            }
        }
    }

    pub(crate) fn finish(
        self,
        manager: PackageManager,
        manager_version: Option<String>,
        package_dir: PathBuf,
    ) -> AuditReport {
        AuditReport {
            manager,
            manager_version,
            package_dir,
            findings: self.findings.into_values().collect(),
            unmapped: self.unmapped,
            warnings: self.warnings,
        }
    }
}

/// Returns whether this is a new hit for this package, advisory and relation.
fn merge_hit(hits: &mut Vec<AdvisoryHit>, mut hit: AdvisoryHit) -> bool {
    if let Some(existing) = hits.iter_mut().find(|existing| {
        existing.advisory.id == hit.advisory.id
            && existing.package == hit.package
            && existing.relation == hit.relation
    }) {
        existing.installed.append(&mut hit.installed);
        existing.installed.sort_unstable();
        existing.installed.dedup();
        return false;
    }
    hit.installed.sort_unstable();
    hit.installed.dedup();
    hits.push(hit);
    true
}
