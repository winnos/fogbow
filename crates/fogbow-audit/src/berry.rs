use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use serde::Deserialize;
use serde_json::Value;

use crate::{
    Advisory, AdvisoryHit, AuditWarning, Relation, Severity,
    parser::{AdvisoryId, OutputError, ReportBuilder},
};

#[derive(Deserialize)]
struct TreeRow<T> {
    value: String,
    children: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AdvisoryFields {
    #[serde(rename = "ID")]
    id: AdvisoryId,
    issue: String,
    #[serde(rename = "URL")]
    url: Option<String>,
    severity: Severity,
    #[serde(rename = "Vulnerable Versions")]
    vulnerable_range: String,
    #[serde(default, rename = "Tree Versions")]
    versions: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct PackageFields {
    version: Option<String>,
    #[serde(default)]
    dependencies: Vec<Resolution>,
}

#[derive(Deserialize)]
struct Resolution {
    descriptor: String,
    locator: Option<String>,
}

pub(crate) struct BerryAudit {
    hits: Vec<AdvisoryHit>,
    warnings: Vec<AuditWarning>,
}

pub(crate) fn parse_audit(stdout: &[u8]) -> Result<BerryAudit, OutputError> {
    let mut hits = Vec::new();
    let mut warnings = Vec::new();
    let mut clean = false;
    for (number, line) in lines(stdout) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            warnings.push(AuditWarning::MalformedLine { line: number });
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("info")
                if value.get("data").and_then(Value::as_str) == Some("No audit suggestions") =>
            {
                clean = true;
            }
            Some("error") => {
                let summary = value
                    .get("data")
                    .and_then(Value::as_str)
                    .unwrap_or("Yarn Berry audit failed");
                return Err(OutputError::Manager(summary.to_owned()));
            }
            Some("info" | "warning") => {}
            _ => match serde_json::from_value::<TreeRow<AdvisoryFields>>(value) {
                Ok(row) => hits.push(row.into()),
                Err(_) => warnings.push(AuditWarning::MalformedLine { line: number }),
            },
        }
    }
    if !clean && hits.is_empty() {
        return Err(OutputError::Invalid(
            "Expected Yarn Berry audit records".into(),
        ));
    }
    Ok(BerryAudit { hits, warnings })
}

impl From<TreeRow<AdvisoryFields>> for AdvisoryHit {
    fn from(row: TreeRow<AdvisoryFields>) -> Self {
        let fields = row.children;
        Self {
            advisory: Advisory {
                id: fields.id.into(),
                title: fields.issue,
                url: fields.url,
                severity: fields.severity,
                vulnerable_range: fields.vulnerable_range,
                cves: Vec::new(),
            },
            package: row.value,
            installed: fields.versions,
            relation: None,
            fix: None,
        }
    }
}

impl BerryAudit {
    pub(crate) fn map(self, graph: Option<&[u8]>, workspace: &str, out: &mut ReportBuilder<'_>) {
        out.warnings.extend(self.warnings);
        if let Some(graph) = graph.and_then(Graph::parse)
            && let Some(root) = graph.workspace(workspace)
        {
            graph.map_hits(root, &self.hits, out);
        } else {
            out.warnings.push(AuditWarning::GraphUnavailable);
            for hit in self.hits {
                out.record(None, hit);
            }
        }
    }
}

struct Graph(BTreeMap<String, PackageFields>);

impl Graph {
    fn parse(stdout: &[u8]) -> Option<Self> {
        let mut graph = BTreeMap::new();
        for (_, line) in lines(stdout) {
            let TreeRow { value, children } =
                serde_json::from_slice::<TreeRow<PackageFields>>(line).ok()?;
            locator_parts(&value)?;
            if graph.insert(value, children).is_some() {
                return None;
            }
        }
        Some(Self(graph))
    }

    fn workspace(&self, path: &str) -> Option<&str> {
        let mut candidates = self.0.keys().filter_map(|key| {
            let (_, reference) = locator_parts(key)?;
            (reference.strip_prefix("workspace:")? == path).then_some(key.as_str())
        });
        let root = candidates.next()?;
        candidates.next().is_none().then_some(root)
    }

    fn resolve(&self, locator: &str) -> Option<&str> {
        if let Some((locator, _)) = self.0.get_key_value(locator) {
            return Some(locator);
        }
        // `yarn info` omits virtual instances unless asked for them. Their
        // non-virtual locators still identify the package and its base edges.
        let (name, reference) = locator_parts(locator)?;
        let (_, base) = reference.strip_prefix("virtual:")?.split_once('#')?;
        self.0
            .get_key_value(&format!("{name}@{base}"))
            .map(|(locator, _)| locator.as_str())
    }

    fn map_hits(&self, root: &str, hits: &[AdvisoryHit], out: &mut ReportBuilder<'_>) {
        let mut by_package: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut unmatched: Vec<BTreeSet<&str>> = Vec::with_capacity(hits.len());
        for (index, hit) in hits.iter().enumerate() {
            by_package.entry(&hit.package).or_default().push(index);
            unmatched.push(hit.installed.iter().map(String::as_str).collect());
        }

        if !hits.is_empty() {
            for edge in &self.0[root].dependencies {
                let Some((declared, _)) = locator_parts(&edge.descriptor) else {
                    continue;
                };
                if !out.declared.contains_key(declared) {
                    continue;
                }
                self.walk(root, edge, |package, version, relation| {
                    for &index in by_package.get(package).into_iter().flatten() {
                        if hits[index]
                            .installed
                            .iter()
                            .any(|installed| installed == version)
                        {
                            unmatched[index].remove(version);
                            let mut hit = hits[index].clone();
                            hit.installed = vec![version.to_owned()];
                            hit.relation = Some(relation());
                            out.record(Some(declared), hit);
                        }
                    }
                });
            }
        }

        for (hit, missing) in hits.iter().zip(unmatched) {
            if !missing.is_empty() || hit.installed.is_empty() {
                let mut hit = hit.clone();
                hit.installed = missing.into_iter().map(str::to_owned).collect();
                out.record(None, hit);
            }
        }
    }

    fn walk(
        &self,
        workspace: &str,
        first: &Resolution,
        mut visit: impl FnMut(&str, &str, &dyn Fn() -> Relation),
    ) {
        let Some((first_locator, first_name)) = self.edge(first) else {
            return;
        };
        if first_locator == workspace {
            return;
        }
        let mut queue = VecDeque::from([first_locator]);
        let mut parents = HashMap::from([(first_locator, (None, first_name))]);
        while let Some(locator) = queue.pop_front() {
            let node = &self.0[locator];
            if let (Some((name, _)), Some(version)) =
                (locator_parts(locator), node.version.as_deref())
            {
                visit(name, version, &|| {
                    if locator == first_locator {
                        return Relation::Direct;
                    }
                    let mut path = Vec::new();
                    let mut current = Some(locator);
                    while let Some(locator) = current {
                        let (parent, name) = parents[locator];
                        path.push(name.to_owned());
                        current = parent;
                    }
                    path.reverse();
                    Relation::Transitive { path }
                });
            }

            for edge in &node.dependencies {
                if let Some((next, name)) = self.edge(edge)
                    && next != workspace
                    && let std::collections::hash_map::Entry::Vacant(slot) = parents.entry(next)
                {
                    slot.insert((Some(locator), name));
                    queue.push_back(next);
                }
            }
        }
    }

    fn edge<'a>(&'a self, edge: &'a Resolution) -> Option<(&'a str, &'a str)> {
        let (name, _) = locator_parts(&edge.descriptor)?;
        Some((self.resolve(edge.locator.as_deref()?)?, name))
    }
}

fn locator_parts(locator: &str) -> Option<(&str, &str)> {
    let separator = locator.get(1..)?.find('@')? + 1;
    let (name, reference) = locator.split_at(separator);
    let reference = &reference[1..];
    (!reference.is_empty()).then_some((name, reference))
}

fn lines(stdout: &[u8]) -> impl Iterator<Item = (usize, &[u8])> {
    stdout
        .split(|&byte| byte == b'\n')
        .map(<[u8]>::trim_ascii)
        .enumerate()
        .filter(|(_, line)| !line.is_empty())
        .map(|(index, line)| (index + 1, line))
}
