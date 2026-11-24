use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::run::resolve_path;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coverage {
    pub files: Vec<FileCoverage>,
    pub complete: bool,
}

impl Coverage {
    /// Sum observed hits by file, line and branch.
    pub fn merge(&mut self, other: Self) {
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
    let resolved = resolve_path(&base.join(path), 40).ok()?;
    resolved.starts_with(root).then_some(resolved)
}
