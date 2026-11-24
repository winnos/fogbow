use std::{cmp::Reverse, ops::Range, path::Path};

use fuzzy_matcher::{FuzzyMatcher, skim::SkimMatcherV2};

use crate::{Catalog, EntryKind, HistoryEntry, Input, RunConfiguration, Target, parse};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Source {
    Recent,
    Configuration,
    Script,
    Typed,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Suggestion {
    /// The text shown and matched, and the history key.
    pub display: String,
    pub source: Source,
    pub kind: EntryKind,
    pub target: Target,
    /// The raw query began with an ASCII space.
    pub skip_history: bool,
    /// Byte ranges in `display`.
    pub matched: Vec<Range<usize>>,
}

pub struct Query<'a> {
    pub line: &'a str,
    pub catalog: &'a Catalog,
    pub configurations: &'a [RunConfiguration],
    pub history: &'a [HistoryEntry],
    pub limit: usize,
}

struct Candidate {
    suggestion: Suggestion,
    last_run_ms: Option<u64>,
}

impl Candidate {
    fn new(
        display: &str,
        source: Source,
        kind: EntryKind,
        target: Target,
        skip_history: bool,
    ) -> Self {
        Self {
            suggestion: Suggestion {
                display: display.into(),
                source,
                kind,
                target,
                skip_history,
                matched: Vec::new(),
            },
            last_run_ms: None,
        }
    }

    fn promote(&mut self, last_run_ms: u64) {
        self.suggestion.source = Source::Recent;
        self.last_run_ms = self.last_run_ms.max(Some(last_run_ms));
    }
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum MatchClass {
    Exact,
    Prefix,
    Fuzzy,
}

pub fn suggest(query: &Query<'_>) -> Vec<Suggestion> {
    if query.limit == 0 {
        return Vec::new();
    }
    let skip_history = query.line.starts_with(' ');
    let line = query.line.trim();
    let mut candidates = candidates(query, skip_history);
    if line.is_empty() {
        candidates.sort_by_key(|item| (item.suggestion.source, Reverse(item.last_run_ms)));
        return candidates
            .into_iter()
            .take(query.limit)
            .map(|item| item.suggestion)
            .collect();
    }

    let typed = !candidates
        .iter()
        .any(|item| item.suggestion.display == line);
    let matcher = SkimMatcherV2::default();
    let mut ranked: Vec<_> = candidates
        .into_iter()
        .filter_map(|mut item| {
            let (class, score, matched) = match_display(&matcher, &item.suggestion.display, line)?;
            item.suggestion.matched = matched;
            Some((
                (
                    class,
                    Reverse(score),
                    item.suggestion.source,
                    Reverse(item.last_run_ms),
                ),
                item.suggestion,
            ))
        })
        .collect();
    ranked
        .sort_by(|(a_key, a), (b_key, b)| a_key.cmp(b_key).then_with(|| a.display.cmp(&b.display)));
    let mut suggestions: Vec<_> = ranked
        .into_iter()
        .take(query.limit - usize::from(typed))
        .map(|(_, suggestion)| suggestion)
        .collect();
    if typed {
        let (kind, target) = match parse(line, query.catalog) {
            Input::Script {
                package_dir,
                script,
            } => (
                EntryKind::Script,
                Target::Script {
                    package_dir,
                    script,
                },
            ),
            Input::Command { line } => (EntryKind::Command, command(&line, query.catalog.root())),
            Input::Empty => unreachable!("query is nonempty"),
        };
        suggestions
            .push(Candidate::new(line, Source::Typed, kind, target, skip_history).suggestion);
    }
    suggestions
}

fn candidates(query: &Query<'_>, skip_history: bool) -> Vec<Candidate> {
    let mut candidates = Vec::new();
    for config in query.configurations {
        candidates.push(Candidate::new(
            &config.name,
            Source::Configuration,
            EntryKind::Config,
            config.target.clone(),
            skip_history,
        ));
    }
    for script in query.catalog.scripts() {
        let target = Target::Script {
            package_dir: script.package_dir.clone(),
            script: script.script.clone(),
        };
        candidates.push(Candidate::new(
            &script.display,
            Source::Script,
            EntryKind::Script,
            target,
            skip_history,
        ));
    }
    for entry in query.history {
        if entry.kind == EntryKind::Command {
            let target = command(&entry.line, query.catalog.root());
            let mut candidate = Candidate::new(
                &entry.line,
                Source::Recent,
                entry.kind,
                target,
                skip_history,
            );
            candidate.promote(entry.last_run_ms);
            candidates.push(candidate);
        } else if let Some(candidate) = candidates.iter_mut().find(|item| {
            item.suggestion.kind == entry.kind
                && item.suggestion.display == entry.line
                && entry.package_dir.as_deref().is_none_or(|directory| {
                    matches!(&item.suggestion.target, Target::Script { package_dir, .. }
                        if package_dir.strip_prefix(query.catalog.root()) == Ok(directory))
                })
        }) {
            candidate.promote(entry.last_run_ms);
        }
    }
    candidates
}

fn command(line: &str, cwd: &Path) -> Target {
    Target::Command {
        line: line.into(),
        cwd: cwd.to_owned(),
    }
}

fn match_display(
    matcher: &SkimMatcherV2,
    display: &str,
    line: &str,
) -> Option<(MatchClass, i64, Vec<Range<usize>>)> {
    if display.starts_with(line) {
        let class = if display == line {
            MatchClass::Exact
        } else {
            MatchClass::Prefix
        };
        return Some((class, 0, std::iter::once(0..line.len()).collect()));
    }
    let (score, positions) = matcher.fuzzy_indices(display, line)?;
    // Skim reports character offsets. Walk the UTF-8 text once to convert them to byte ranges.
    let mut positions = positions.into_iter().peekable();
    let mut matched = Vec::new();
    for (index, (start, ch)) in display.char_indices().enumerate() {
        if positions.next_if_eq(&index).is_some() {
            matched.push(start..start + ch.len_utf8());
        }
    }
    Some((MatchClass::Fuzzy, score, matched))
}
