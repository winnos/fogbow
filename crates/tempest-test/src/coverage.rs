use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use tempest_project::resolve_path;

pub(crate) const MAX_COVERAGE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineHits {
    pub line: u32,
    pub hits: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchHits {
    /// The decision line. Reports without a decision span can use the arm's line.
    pub line: u32,
    pub block: u32,
    pub branch: u32,
    pub hits: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileCoverage {
    pub path: PathBuf,
    pub lines: Vec<LineHits>,
    pub branches: Vec<BranchHits>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineState {
    Covered,
    Partial,
    Uncovered,
}

impl FileCoverage {
    pub fn line_state(&self, line: u32) -> Option<LineState> {
        let hit = self
            .lines
            .binary_search_by_key(&line, |hit| hit.line)
            .ok()
            .map(|index| self.lines[index].hits);
        let start = self.branches.partition_point(|branch| branch.line < line);
        let mut taken = false;
        let mut untaken = false;
        for branch in self.branches[start..]
            .iter()
            .take_while(|branch| branch.line == line)
        {
            if branch.hits.is_some_and(|hits| hits > 0) {
                taken = true;
            } else {
                untaken = true;
            }
        }
        match hit {
            Some(0) => Some(LineState::Uncovered),
            Some(_) if untaken => Some(LineState::Partial),
            Some(_) => Some(LineState::Covered),
            None if taken && untaken => Some(LineState::Partial),
            None if taken => Some(LineState::Covered),
            None if untaken => Some(LineState::Uncovered),
            None => None,
        }
    }
}

/// Coverage returned by a test run or parsed from a report.
///
/// ```compile_fail,E0624
/// # use tempest_test::Coverage;
/// # fn merge(mut coverage: Coverage, incoming: Coverage) {
/// coverage.merge(incoming);
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub files: Vec<FileCoverage>,
    pub complete: bool,
}

impl Coverage {
    /// Sum observed hits by file, line and branch.
    pub(crate) fn merge(&mut self, other: Self) {
        self.complete &= other.complete;
        self.files = merge_files(
            std::mem::take(&mut self.files)
                .into_iter()
                .chain(other.files),
        );
    }
}

#[derive(Default)]
struct Hits {
    lines: BTreeMap<u32, u64>,
    branches: BTreeMap<(u32, u32, u32), Option<u64>>,
}

fn merge_files(files: impl IntoIterator<Item = FileCoverage>) -> Vec<FileCoverage> {
    let mut merged = BTreeMap::<PathBuf, Hits>::new();
    for file in files {
        let hits = merged.entry(file.path).or_default();
        for LineHits {
            line,
            hits: incoming,
        } in file.lines
        {
            let count = hits.lines.entry(line).or_default();
            *count = count.saturating_add(incoming);
        }
        for BranchHits {
            line,
            block,
            branch,
            hits: incoming,
        } in file.branches
        {
            let count = hits.branches.entry((line, block, branch)).or_default();
            if let Some(incoming) = incoming {
                *count = Some(count.unwrap_or_default().saturating_add(incoming));
            }
        }
    }
    merged
        .into_iter()
        .map(|(path, hits)| FileCoverage {
            path,
            lines: hits
                .lines
                .into_iter()
                .map(|(line, hits)| LineHits { line, hits })
                .collect(),
            branches: hits
                .branches
                .into_iter()
                .map(|((line, block, branch), hits)| BranchHits {
                    line,
                    block,
                    branch,
                    hits,
                })
                .collect(),
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IstanbulFile {
    path: Option<String>,
    statement_map: BTreeMap<u32, Span>,
    s: BTreeMap<u32, u64>,
    #[serde(default)]
    branch_map: BTreeMap<u32, Decision>,
    #[serde(default)]
    b: BTreeMap<u32, Vec<Option<u64>>>,
}

#[derive(Deserialize)]
struct Span {
    start: Position,
}

#[derive(Deserialize)]
struct Position {
    line: Option<u32>,
}

#[derive(Deserialize)]
struct Decision {
    loc: Option<Span>,
    #[serde(default)]
    locations: Vec<Option<Span>>,
}

/// Parse Istanbul's coverage-final.json within the canonical project root.
pub fn parse_istanbul(json: &[u8], base: &Path, project_root: &Path) -> Result<Coverage, String> {
    if json.len() as u64 > MAX_COVERAGE_BYTES {
        return Err("Istanbul report exceeds the coverage size limit".into());
    }
    let root = project_root
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let raw: BTreeMap<String, IstanbulFile> =
        serde_json::from_slice(json).map_err(|error| error.to_string())?;
    let mut files = Vec::new();
    for (key, file) in raw {
        let Some(path) = coverage_path(file.path.as_deref().unwrap_or(&key), base, &root) else {
            continue;
        };
        let mut lines = BTreeMap::<u32, u64>::new();
        for (id, span) in file.statement_map {
            let Some(line) = span_line(Some(&span)) else {
                continue;
            };
            let hits = *file
                .s
                .get(&id)
                .ok_or_else(|| format!("Missing Istanbul statement count {id}"))?;
            let count = lines.entry(line).or_default();
            *count = (*count).max(hits);
        }
        let mut branches = Vec::new();
        for (block, decision) in file.branch_map {
            let counts = file.b.get(&block).map_or(&[][..], Vec::as_slice);
            let line = span_line(decision.loc.as_ref());
            for index in 0..decision.locations.len().max(counts.len()) {
                let location = decision.locations.get(index).and_then(Option::as_ref);
                if let Some(line) = line.or_else(|| span_line(location)) {
                    branches.push(BranchHits {
                        line,
                        block,
                        branch: u32::try_from(index).map_err(|error| error.to_string())?,
                        hits: counts.get(index).copied().flatten(),
                    });
                }
            }
        }
        files.push(FileCoverage {
            path,
            lines: lines
                .into_iter()
                .map(|(line, hits)| LineHits { line, hits })
                .collect(),
            branches,
        });
    }
    Ok(Coverage {
        files: merge_files(files),
        complete: true,
    })
}

fn span_line(span: Option<&Span>) -> Option<u32> {
    span.and_then(|span| span.start.line)
        .filter(|&line| line > 0)
}

fn coverage_path(path: &str, base: &Path, root: &Path) -> Option<PathBuf> {
    let path = path.strip_prefix("file://").unwrap_or(path);
    if path.is_empty() {
        return None;
    }
    let resolved = resolve_path(&base.join(path)).ok()?;
    resolved.starts_with(root).then_some(resolved)
}

struct LcovRecord<'a> {
    path: &'a str,
    lines: Vec<LineHits>,
    branches: Vec<BranchHits>,
    valid: bool,
}

/// Parse line and branch counts, keeping intact records when another record is malformed.
pub fn parse_lcov(bytes: &[u8], base: &Path, project_root: &Path) -> Coverage {
    let mut result = Coverage {
        files: Vec::new(),
        complete: false,
    };
    if bytes.len() as u64 > MAX_COVERAGE_BYTES {
        return result;
    }
    let Ok(root) = project_root.canonicalize() else {
        return result;
    };
    result.complete = true;
    let mut record: Option<LcovRecord<'_>> = None;
    for line in bytes.split(|&byte| byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        if line == b"end_of_record" {
            if let Some(record) = record.take().filter(|record| record.valid) {
                if let Some(path) = coverage_path(record.path, base, &root) {
                    result.files.push(FileCoverage {
                        path,
                        lines: record.lines,
                        branches: record.branches,
                    });
                }
            } else {
                result.complete = false;
            }
            continue;
        }
        let Some((key, value)) = std::str::from_utf8(line)
            .ok()
            .and_then(|line| line.split_once(':'))
        else {
            result.complete = false;
            if let Some(record) = &mut record {
                record.valid = false;
            }
            continue;
        };
        match key {
            "SF" => {
                result.complete &= record.is_none();
                record = Some(LcovRecord {
                    path: value,
                    lines: Vec::new(),
                    branches: Vec::new(),
                    valid: !value.is_empty(),
                });
            }
            "DA" | "BRDA" => {
                if let Some(record) = &mut record {
                    record.read_count(key, value);
                } else {
                    result.complete = false;
                }
            }
            _ => {}
        }
    }

    result.complete &= record.is_none();
    result.files = merge_files(result.files);
    result
}

impl LcovRecord<'_> {
    fn read_count(&mut self, key: &str, value: &str) {
        let mut fields = value.split(',');
        let valid = if key == "DA" {
            read_line_hits(&mut fields).map(|hits| self.lines.push(hits))
        } else {
            read_branch_hits(&mut fields).map(|hits| self.branches.push(hits))
        };
        self.valid &= valid.is_some();
    }
}

fn read_line_hits<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<LineHits> {
    let line = fields.next()?.parse().ok().filter(|&line| line > 0)?;
    let hits = fields.next()?.parse().ok()?;
    let _checksum = fields.next();
    fields.next().is_none().then_some(LineHits { line, hits })
}

fn read_branch_hits<'a>(fields: &mut impl Iterator<Item = &'a str>) -> Option<BranchHits> {
    let line = fields.next()?.parse().ok().filter(|&line| line > 0)?;
    let block = fields.next()?.parse().ok()?;
    let branch = fields.next()?.parse().ok()?;
    let hits = match fields.next()? {
        "-" => None,
        hits => Some(hits.parse().ok()?),
    };
    fields.next().is_none().then_some(BranchHits {
        line,
        block,
        branch,
        hits,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;

    #[test]
    fn istanbul_coverage_deduplicates_paths_and_filters_outside_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir(&root).unwrap();
        let outside = dir.path().join("other");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("portal")).unwrap();
        let entry = |path: &str, count| {
            json!({
                "path": path,
                "statementMap": {"0":{"start":{"line":2}}},
                "s":{"0":count},
                "branchMap":{"5":{"loc":{"start":{"line":2}}}},
                "b":{"5":[count, null]}
            })
        };
        let raw = json!({
            "first": entry("shape.js", 2),
            "second": entry(&format!("file://{}/shape.js", root.display()), 3),
            "out": entry("../other/old.js", 100),
            "symlink": entry("portal/deleted.js", 100)
        });
        let parsed = parse_istanbul(raw.to_string().as_bytes(), &root, &root).unwrap();
        assert_eq!(parsed.files.len(), 1);
        let file = &parsed.files[0];
        assert_eq!(file.path, root.join("shape.js"));
        assert_eq!(file.lines, [LineHits { line: 2, hits: 5 }]);
        assert_eq!(
            file.branches
                .iter()
                .map(|branch| branch.hits)
                .collect::<Vec<_>>(),
            [Some(5), None]
        );

        let mut merged = Coverage {
            files: Vec::new(),
            complete: false,
        };
        merged.merge(parsed.clone());
        merged.merge(parsed);
        assert!(!merged.complete);
        assert_eq!(merged.files[0].lines[0].hits, 10);
        assert_eq!(merged.files[0].branches[0].hits, Some(10));
        assert_eq!(merged.files[0].branches[1].hits, None);
    }
}
