use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::{
    Advisory, AdvisoryHit, Relation, Severity,
    parser::{AdvisoryId, OutputError, ReportBuilder, json_report},
};

#[derive(Deserialize)]
struct Report {
    advisories: BTreeMap<String, RawAdvisory>,
}

#[derive(Deserialize)]
struct RawAdvisory {
    id: Option<AdvisoryId>,
    module_name: String,
    title: String,
    url: Option<String>,
    severity: Severity,
    vulnerable_versions: String,
    patched_versions: Option<String>,
    #[serde(default)]
    cves: Vec<String>,
    #[serde(default)]
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
struct Finding {
    version: String,
    #[serde(default)]
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct ClassicAdvisory {
    resolution: Resolution,
    advisory: RawAdvisory,
}

#[derive(Deserialize)]
struct Resolution {
    id: Option<AdvisoryId>,
    path: String,
}

pub(crate) fn parse_pnpm(
    stdout: &[u8],
    importer: &str,
    out: &mut ReportBuilder<'_>,
) -> Result<(), OutputError> {
    parse_advisories(json_report(stdout)?, Some(importer), out)
}

pub(crate) fn parse_advisories(
    value: Value,
    importer: Option<&str>,
    out: &mut ReportBuilder<'_>,
) -> Result<(), OutputError> {
    let Report { advisories } = serde_json::from_value(value)?;
    for (id, raw) in advisories {
        let (hit, findings) = raw.into_hit(id);
        if findings.is_empty() {
            out.record(None, hit);
            continue;
        }
        for finding in findings {
            if finding.paths.is_empty() {
                let mut hit = hit.clone();
                hit.installed.push(finding.version);
                out.record(None, hit);
                continue;
            }
            for path in finding.paths {
                let mut hit = hit.clone();
                hit.installed.push(finding.version.clone());
                record_path(&path, importer, hit, out);
            }
        }
    }
    Ok(())
}

pub(crate) fn parse_classic(stdout: &[u8], out: &mut ReportBuilder<'_>) -> Result<(), OutputError> {
    let mut recognized = false;
    for line in stdout
        .split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.is_empty())
    {
        let event: Value = serde_json::from_slice(line)?;
        let data = event.get("data").cloned().unwrap_or_default();
        match event.get("type").and_then(Value::as_str) {
            Some("auditAdvisory") => {
                let ClassicAdvisory {
                    resolution,
                    advisory,
                } = serde_json::from_value(data)?;
                let id = resolution.id.map(String::from).unwrap_or_default();
                let (mut hit, findings) = advisory.into_hit(id);
                if hit.advisory.id.is_empty() {
                    return Err(OutputError::Invalid(
                        "Yarn Classic advisory has no ID".into(),
                    ));
                }
                hit.installed = findings
                    .into_iter()
                    .filter(|finding| finding.paths.contains(&resolution.path))
                    .map(|finding| finding.version)
                    .collect();
                record_path(&resolution.path, None, hit, out);
                recognized = true;
            }
            Some("auditSummary") if data.is_object() => recognized = true,
            Some("error") => {
                let summary = data.as_str().unwrap_or("Yarn Classic audit failed");
                return Err(OutputError::Manager(summary.to_owned()));
            }
            _ => {}
        }
    }
    if !recognized {
        return Err(OutputError::Invalid(
            "Expected Yarn Classic audit records".into(),
        ));
    }
    Ok(())
}

impl RawAdvisory {
    fn into_hit(self, fallback_id: String) -> (AdvisoryHit, Vec<Finding>) {
        let hit = AdvisoryHit {
            advisory: Advisory {
                id: self.id.map(String::from).unwrap_or(fallback_id),
                title: self.title,
                url: self.url,
                severity: self.severity,
                vulnerable_range: self.vulnerable_versions,
                cves: self.cves,
            },
            package: self.module_name,
            installed: Vec::new(),
            relation: None,
            fix: self
                .patched_versions
                .filter(|range| !range.is_empty() && range != "<0.0.0"),
        };
        (hit, self.findings)
    }
}

fn record_path(
    path: &str,
    importer: Option<&str>,
    mut hit: AdvisoryHit,
    out: &mut ReportBuilder<'_>,
) {
    let mut segments = path.split('>').map(str::trim).peekable();
    if let Some(importer) = importer {
        // pnpm has used both the relative importer id and a slash-escaped
        // spelling. Strip only a match for the package being audited.
        let escaped = importer.replace('/', "__");
        if segments
            .peek()
            .is_some_and(|&first| first == importer || first == escaped)
        {
            segments.next();
        } else if segments.peek() == Some(&".") {
            // This is a path from the root importer of a different package.
            out.record(None, hit);
            return;
        }
    }

    let path = segments
        .map(package_name)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let root = path
        .first()
        .filter(|_| path.iter().all(|name| !name.is_empty()))
        .cloned();
    hit.relation = match path.len() {
        _ if root.is_none() => None,
        1 => Some(Relation::Direct),
        _ => Some(Relation::Transitive { path }),
    };
    out.record(root.as_deref(), hit);
}

// Some pnpm versions add the installed version to path segments. Skip the
// leading @ of a scoped name when looking for that separator.
fn package_name(segment: &str) -> &str {
    segment
        .match_indices('@')
        .find(|&(offset, _)| offset != 0)
        .map_or(segment, |(offset, _)| &segment[..offset])
}
