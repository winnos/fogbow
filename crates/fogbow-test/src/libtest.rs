//! Line parser for the merged output of stable Cargo and libtest in pretty mode.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{Location, Status};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Executable {
        /// Source key, relative to the package when Cargo reports a relative path.
        source: PathBuf,
        /// Opaque artifact path, for matching Cargo's build messages in a workspace.
        executable: PathBuf,
    },
    DocTests {
        crate_name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    /// No complete libtest summary. Any discovered tests without results are errored.
    Incomplete {
        message: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    TargetStarted(Target),
    TestFinished {
        name: String,
        status: Status,
        ignore_reason: Option<String>,
    },
    FailureOutput {
        name: String,
        text: String,
        /// Cargo prints relative panic paths from the workspace root.
        location: Option<Location>,
    },
    TargetFinished(Outcome),
    RunFailed(String),
}

#[derive(Default)]
pub struct Parser {
    target: Option<TargetRun>,
}

struct TargetRun {
    doctests: bool,
    batch: Option<Batch>,
    failed: Option<bool>,
    unfinished: Option<String>,
    process_error: Option<String>,
}

struct Batch {
    count: usize,
    finished: usize,
    failures: HashSet<String>,
    output: Option<Vec<String>>,
}

impl Parser {
    /// Feed one line in arrival order, without its line ending.
    pub fn push_line(&mut self, line: &str) -> Vec<Event> {
        let mut events = Vec::new();

        // Captured stdout is arbitrary text. A summary can end this section
        // only after libtest's footer listing the tests that actually failed.
        if let Some(batch) = self
            .target
            .as_mut()
            .and_then(|target| target.batch.as_mut())
            && let Some(output) = &mut batch.output
        {
            if summary_failures(line, batch.count) == Some(batch.failures.len())
                && let Some(footer) = footer_start(output, &batch.failures)
            {
                emit_failure_output(&output[..footer], &batch.failures, &mut events);
            } else {
                output.push(line.to_owned());
                return events;
            }
        }

        if let Some(target) = target_header(line) {
            events.extend(self.finish());
            self.target = Some(TargetRun {
                doctests: matches!(target, Target::DocTests { .. }),
                batch: None,
                failed: None,
                unfinished: None,
                process_error: None,
            });
            events.push(Event::TargetStarted(target));
            return events;
        }

        if line.starts_with("error: ")
            && !line.starts_with("error: test failed, to rerun pass ")
            && !line.starts_with("error: doctest failed, to rerun pass ")
        {
            events.extend(self.finish());
            events.push(Event::RunFailed(line.to_owned()));
            return events;
        }

        let Some(target) = &mut self.target else {
            return events;
        };
        if let Some(count) = test_count(line)
            && target.batch.is_none()
        {
            target.batch = Some(Batch {
                count,
                finished: 0,
                failures: HashSet::new(),
                output: None,
            });
        } else if let Some(details) = line.strip_prefix("  process didn't exit successfully: ") {
            target.process_error = Some(format!("process didn't exit successfully: {details}"));
        } else if let Some(batch) = &mut target.batch {
            if batch.finished < batch.count {
                if let Some((name, status, ignore_reason)) = test_result(line) {
                    batch.finished += 1;
                    if status == Status::Failed {
                        batch.failures.insert(name.to_owned());
                    }
                    events.push(Event::TestFinished {
                        name: name.to_owned(),
                        status,
                        ignore_reason: ignore_reason.map(str::to_owned),
                    });
                } else if let Some(name) = interrupted_test(line) {
                    target.unfinished = Some(name.to_owned());
                }
            } else if line == "failures:" && !batch.failures.is_empty() {
                batch.output = Some(Vec::new());
            } else if summary_failures(line, batch.count) == Some(batch.failures.len()) {
                target.failed = Some(target.failed.unwrap_or(false) || !batch.failures.is_empty());
                target.batch = None;
                // rustdoc can print separate summaries for different doctest modes.
                if !target.doctests {
                    events.extend(self.finish());
                }
            }
        }
        events
    }

    /// Call at EOF. A new target header also closes the previous target.
    pub fn finish(&mut self) -> Vec<Event> {
        let Some(target) = self.target.take() else {
            return Vec::new();
        };
        let mut events = Vec::new();
        let outcome = match target.failed {
            Some(failed) if target.batch.is_none() && target.process_error.is_none() => {
                if failed {
                    Outcome::Failed
                } else {
                    Outcome::Passed
                }
            }
            _ => Outcome::Incomplete {
                message: target.process_error,
            },
        };
        if matches!(outcome, Outcome::Incomplete { .. })
            && let Some(name) = target.unfinished
        {
            events.push(Event::TestFinished {
                name,
                status: Status::Failed,
                ignore_reason: None,
            });
        }
        events.push(Event::TargetFinished(outcome));
        events
    }
}

fn target_header(line: &str) -> Option<Target> {
    let line = line.trim_start();
    if let Some(crate_name) = line.strip_prefix("Doc-tests ")
        && !crate_name.is_empty()
        && !crate_name.contains(char::is_whitespace)
    {
        return Some(Target::DocTests {
            crate_name: crate_name.to_owned(),
        });
    }

    let header = line.strip_prefix("Running ")?;
    let header = header.strip_prefix("unittests ").unwrap_or(header);
    let (source, executable) = header.strip_suffix(')')?.split_once(" (")?;
    if source.is_empty() || executable.is_empty() || source.trim() != source {
        return None;
    }
    Some(Target::Executable {
        source: source.into(),
        executable: executable.into(),
    })
}

fn test_count(line: &str) -> Option<usize> {
    let (count, unit) = line.strip_prefix("running ")?.split_once(' ')?;
    let count = count.parse().ok()?;
    (unit == if count == 1 { "test" } else { "tests" }).then_some(count)
}

fn result_name(name: &str) -> Option<&str> {
    let name = [" - should panic", " - compile fail", " - compile"]
        .into_iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name);
    (!name.is_empty() && name.trim() == name).then_some(name)
}

fn test_result(line: &str) -> Option<(&str, Status, Option<&str>)> {
    let (name, status) = line.strip_prefix("test ")?.split_once(" ... ")?;
    let (status, reason) = match status {
        "ok" => (Status::Passed, None),
        "FAILED" => (Status::Failed, None),
        "ignored" => (Status::Skipped, None),
        ignored => (Status::Skipped, Some(ignored.strip_prefix("ignored, ")?)),
    };
    Some((result_name(name)?, status, reason))
}

fn interrupted_test(line: &str) -> Option<&str> {
    let line = line.strip_prefix("test ")?;
    let name = if let Some(name) = line.strip_suffix(" ... ") {
        name
    } else {
        let (name, rerun) = line.split_once(" ... error: test failed, to rerun pass `")?;
        rerun.strip_suffix('`')?;
        name
    };
    result_name(name)
}

fn summary_failures(line: &str, expected: usize) -> Option<usize> {
    let (result, counts) = line.strip_prefix("test result: ")?.split_once(". ")?;
    let (counts, duration) = counts.split_once("; finished in ")?;
    duration.strip_suffix('s')?.parse::<f64>().ok()?;

    let mut counts = counts.split("; ");
    let mut read = |unit| counts.next()?.strip_suffix(unit)?.parse::<usize>().ok();
    let passed = read(" passed")?;
    let failed = read(" failed")?;
    let ignored = read(" ignored")?;
    let measured = read(" measured")?;
    read(" filtered out")?;
    (counts.next().is_none()
        && passed
            .checked_add(failed)?
            .checked_add(ignored)?
            .checked_add(measured)?
            == expected
        && result == if failed == 0 { "ok" } else { "FAILED" })
    .then_some(failed)
}

fn footer_start(lines: &[String], failures: &HashSet<String>) -> Option<usize> {
    let end = lines.iter().rposition(|line| !line.is_empty())? + 1;
    let start = end.checked_sub(failures.len() + 1)?;
    if lines[start] != "failures:" {
        return None;
    }
    let names = lines[start + 1..end]
        .iter()
        .map(|line| result_name(line.strip_prefix("    ")?))
        .collect::<Option<HashSet<_>>>()?;
    (names.len() == failures.len() && names.iter().all(|&name| failures.contains(name)))
        .then_some(start)
}

fn emit_failure_output(lines: &[String], failures: &HashSet<String>, events: &mut Vec<Event>) {
    let mut blocks = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            let name = result_name(line.strip_prefix("---- ")?.strip_suffix(" stdout ----")?)?;
            failures.contains(name).then_some((index, name))
        })
        .peekable();
    while let Some((index, name)) = blocks.next() {
        let end = blocks.peek().map_or(lines.len(), |(index, _)| *index);
        let text = lines[index + 1..end].join("\n");
        let text = text.trim_end_matches('\n');
        events.push(Event::FailureOutput {
            name: name.to_owned(),
            text: text.to_owned(),
            location: text.lines().find_map(panic_location),
        });
    }
}

fn panic_location(line: &str) -> Option<Location> {
    let (_, location) = line.strip_prefix("thread '")?.split_once(" panicked at ")?;
    let (file_and_line, column) = location.strip_suffix(':')?.rsplit_once(':')?;
    let (file, line) = file_and_line.rsplit_once(':')?;
    Some(Location {
        file: file.into(),
        line: line.parse().ok()?,
        column: Some(column.parse().ok()?),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedTest {
    pub file: PathBuf,
    pub names: Vec<String>,
    pub line: Option<u32>,
}

/// Resolve against the canonical workspace root supplied by the caller. The target's
/// root file and discovered source files can be absolute or workspace-relative.
pub fn resolve_test(
    target: &Target,
    name: &str,
    workspace_root: &Path,
    target_root_file: &Path,
    source_files: &[PathBuf],
) -> ResolvedTest {
    if matches!(target, Target::DocTests { .. })
        && let Some((file, label)) = name.rsplit_once(" - ")
        && let Some((_, line)) = label
            .strip_suffix(')')
            .and_then(|label| label.rsplit_once(" (line "))
        && let Ok(line) = line.parse()
    {
        return ResolvedTest {
            file: workspace_root.join(file),
            // One item can contain several doctests, each with a distinct line.
            names: vec![label.to_owned()],
            line: Some(line),
        };
    }

    let names = name_chain(name);
    let root_file = workspace_root.join(target_root_file);
    let mut file = root_file.clone();
    let mut longest = 0;
    if let Some(root) = root_file.parent() {
        for candidate in source_files {
            let candidate = workspace_root.join(candidate);
            if candidate != root_file
                && let Some(prefix) = module_prefix(root, &candidate)
                && prefix.len() > longest
                && prefix.len() < names.len()
                && prefix
                    .iter()
                    .zip(&names)
                    .all(|(module, name)| *module == name.strip_prefix("r#").unwrap_or(name))
            {
                longest = prefix.len();
                file = candidate;
            }
        }
    }
    ResolvedTest {
        file,
        names: names[longest..]
            .iter()
            .map(|name| (*name).to_owned())
            .collect(),
        line: None,
    }
}

fn module_prefix<'a>(root: &Path, file: &'a Path) -> Option<Vec<&'a str>> {
    let path = file.strip_prefix(root).ok()?;
    if path.extension()? != "rs" {
        return None;
    }
    let mut parts = path
        .parent()?
        .iter()
        .map(|part| part.to_str())
        .collect::<Option<Vec<_>>>()?;
    let stem = path.file_stem()?.to_str()?;
    if stem != "mod" {
        parts.push(stem);
    }
    Some(parts)
}

fn name_chain(name: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut chars = name.char_indices().peekable();
    while let Some((index, ch)) = chars.next() {
        match ch {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            '-' if depth > 0 => {
                chars.next_if(|&(_, next)| next == '>');
            }
            ':' if depth == 0
                && chars.next_if(|&(_, next)| next == ':').is_some()
                && chars.peek().is_none_or(|&(_, next)| next != '<') =>
            {
                names.push(&name[start..index]);
                start = index + 2;
            }
            _ => {}
        }
    }
    names.push(&name[start..]);
    names
}
