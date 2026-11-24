use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde::Deserialize;
use serde_json::Value;

use crate::{
    Advisory, AdvisoryHit, AuditWarning, Relation, Severity,
    parser::{AdvisoryId, OutputError, ReportBuilder, json_report},
};

#[derive(Deserialize)]
struct Report {
    vulnerabilities: BTreeMap<String, Vulnerability>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vulnerability {
    is_direct: bool,
    via: Vec<Via>,
    effects: Vec<String>,
    #[serde(default)]
    fix_available: Value,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Via {
    Package(String),
    Advisory(RawAdvisory),
}

#[derive(Deserialize)]
struct RawAdvisory {
    source: AdvisoryId,
    title: String,
    url: Option<String>,
    severity: Severity,
    range: String,
    #[serde(default)]
    cves: Vec<String>,
}

pub(crate) fn parse(stdout: &[u8], out: &mut ReportBuilder<'_>) -> Result<(), OutputError> {
    let value = json_report(stdout)?;
    if value.get("auditReportVersion").is_none() && value.get("advisories").is_some() {
        crate::v1::parse_advisories(value, None, out)
    } else {
        parse_v2(value, out)
    }
}

fn parse_v2(value: Value, out: &mut ReportBuilder<'_>) -> Result<(), OutputError> {
    if value.get("auditReportVersion").and_then(Value::as_u64) != Some(2) {
        return Err(OutputError::Invalid(
            "Expected an npm v2 audit report".into(),
        ));
    }
    let Report { vulnerabilities } = serde_json::from_value(value)?;

    // A string in `via` points at the package whose advisory caused this
    // entry. Index its reverse edge alongside the explicit `effects` edges.
    let mut effects = BTreeMap::<&str, BTreeSet<&str>>::new();
    for (name, entry) in &vulnerabilities {
        effects
            .entry(name)
            .or_default()
            .extend(entry.effects.iter().map(String::as_str));
        for via in &entry.via {
            if let Via::Package(source) = via {
                if vulnerabilities.contains_key(source) {
                    effects.entry(source).or_default().insert(name);
                } else {
                    out.warnings.push(AuditWarning::UnresolvedAdvisory {
                        package: name.clone(),
                        via: source.clone(),
                    });
                }
            }
        }
    }

    for (name, entry) in &vulnerabilities {
        let advisories: Vec<_> = entry
            .via
            .iter()
            .filter_map(|via| match via {
                Via::Advisory(advisory) => Some(advisory),
                Via::Package(_) => None,
            })
            .collect();
        if advisories.is_empty() {
            continue;
        }
        let paths = if entry.is_direct {
            vec![(name.as_str(), Relation::Direct)]
        } else {
            direct_paths(name, &vulnerabilities, &effects)
        };
        for raw in advisories {
            let hit = AdvisoryHit {
                advisory: Advisory {
                    id: match &raw.source {
                        AdvisoryId::Number(id) => id.to_string(),
                        AdvisoryId::Text(id) => id.clone(),
                    },
                    title: raw.title.clone(),
                    url: raw.url.clone(),
                    severity: raw.severity,
                    vulnerable_range: raw.range.clone(),
                    cves: raw.cves.clone(),
                },
                package: name.clone(),
                installed: Vec::new(),
                relation: None,
                fix: None,
            };
            if paths.is_empty() {
                out.record(None, hit);
                continue;
            }
            for (root, relation) in &paths {
                let mut hit = hit.clone();
                hit.relation = Some(relation.clone());
                hit.fix = fix_version(&vulnerabilities[*root].fix_available);
                out.record(Some(root), hit);
            }
        }
    }
    Ok(())
}

fn fix_version(v: &Value) -> Option<String> {
    Some(format!(
        "{}@{}",
        v.get("name")?.as_str()?,
        v.get("version")?.as_str()?,
    ))
}

fn direct_paths<'a>(
    source: &'a str,
    vulnerabilities: &BTreeMap<String, Vulnerability>,
    effects: &BTreeMap<&'a str, BTreeSet<&'a str>>,
) -> Vec<(&'a str, Relation)> {
    let mut paths = Vec::new();
    let mut previous = BTreeMap::from([(source, None)]);
    let mut queue = VecDeque::from([source]);
    while let Some(package) = queue.pop_front() {
        if package != source
            && vulnerabilities
                .get(package)
                .is_some_and(|entry| entry.is_direct)
        {
            let mut path = vec![package.to_owned()];
            let mut cursor = package;
            while let Some(parent) = previous[cursor] {
                path.push(str::to_owned(parent));
                cursor = parent;
            }
            paths.push((package, Relation::Transitive { path }));
        }
        for next in effects.get(package).into_iter().flatten() {
            if let std::collections::btree_map::Entry::Vacant(slot) = previous.entry(next) {
                slot.insert(Some(package));
                queue.push_back(next);
            }
        }
    }
    paths
}
