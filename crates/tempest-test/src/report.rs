use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{Failure, Location, StackLine, Status};

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub files: Vec<FileReport>,
    pub partial: bool,
    /// Whether the report covers the entire test suite.
    pub all_files: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileReport {
    pub path: PathBuf,
    pub failed: bool,
    pub message: Option<String>,
    pub tests: Vec<TestReport>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TestReport {
    pub names: Vec<String>,
    pub status: Status,
    pub line: Option<u32>,
    pub duration_ms: Option<u64>,
    pub failures: Vec<Failure>,
    pub projects: Vec<ProjectOutcome>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ProjectOutcome {
    pub name: String,
    pub status: Status,
    pub duration_ms: Option<u64>,
    pub failures: Vec<Failure>,
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    pub content_type: String,
    pub path: PathBuf,
}

#[derive(Deserialize)]
pub(crate) struct ProjectFields {
    project: Option<String>,
    #[serde(default)]
    attachments: Vec<Attachment>,
}

impl ProjectFields {
    pub(crate) fn outcomes(
        self,
        status: Status,
        duration_ms: Option<u64>,
        failures: &[Failure],
    ) -> Vec<ProjectOutcome> {
        let Some(name) = self.project else {
            return Vec::new();
        };
        let prefix = format!("[{name}] ");
        let failures = failures
            .iter()
            .cloned()
            .map(|mut failure| {
                if let Some(message) = failure.message.strip_prefix(&prefix) {
                    failure.message = message.to_owned();
                }
                failure
            })
            .collect();
        vec![ProjectOutcome {
            name,
            status,
            duration_ms,
            failures,
            attachments: self.attachments,
        }]
    }
}

pub(crate) fn merge_projects(target: &mut Vec<ProjectOutcome>, incoming: &[ProjectOutcome]) {
    for outcome in incoming {
        if let Some(previous) = target
            .iter_mut()
            .find(|previous| previous.name == outcome.name)
        {
            previous.clone_from(outcome);
        } else {
            target.push(outcome.clone());
        }
    }
}

pub(crate) fn summarize_projects(
    projects: &[ProjectOutcome],
) -> (Status, Option<u64>, Vec<Failure>) {
    let status = [
        Status::Failed,
        Status::Running,
        Status::Passed,
        Status::Skipped,
        Status::Todo,
    ]
    .into_iter()
    .find(|status| projects.iter().any(|project| project.status == *status))
    .unwrap_or(Status::Unknown);
    let duration = projects
        .iter()
        .filter_map(|project| project.duration_ms)
        .reduce(u64::saturating_add);
    let failures = projects
        .iter()
        .flat_map(|project| {
            project.failures.iter().cloned().map(|mut failure| {
                if !project.name.is_empty() {
                    failure.message = format!("[{}] {}", project.name, failure.message);
                }
                failure
            })
        })
        .collect();
    (status, duration, failures)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawReport {
    test_results: Vec<RawFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    name: PathBuf,
    #[serde(default)]
    status: String,
    message: Option<String>,
    #[serde(default)]
    assertion_results: Vec<RawTest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTest {
    #[serde(default)]
    ancestor_titles: Vec<String>,
    title: String,
    #[serde(default)]
    status: String,
    location: Option<RawLocation>,
    duration: Option<f64>,
    #[serde(default)]
    failure_messages: Vec<String>,
    #[serde(flatten)]
    project: ProjectFields,
}

#[derive(Deserialize)]
struct RawLocation {
    line: Option<u32>,
}

/// Parse the machine-readable test report shared by Jest and Vitest.
pub fn parse_report(json: &[u8]) -> Result<Report, String> {
    let raw: RawReport = serde_json::from_slice(json).map_err(|error| error.to_string())?;
    Ok(Report {
        files: raw
            .test_results
            .into_iter()
            .map(RawFile::into_report)
            .collect(),
        partial: false,
        all_files: true,
    })
}

impl RawFile {
    fn into_report(self) -> FileReport {
        let mut tests: Vec<TestReport> = Vec::new();
        let mut project_tests = HashMap::<Vec<String>, usize>::new();
        for raw in self.assertion_results {
            let test = raw.into_report(&self.name);
            if !test.projects.is_empty() {
                if let Some(&index) = project_tests.get(&test.names) {
                    let existing = &mut tests[index];
                    merge_projects(&mut existing.projects, &test.projects);
                    (existing.status, existing.duration_ms, existing.failures) =
                        summarize_projects(&existing.projects);
                    continue;
                }
                project_tests.insert(test.names.clone(), tests.len());
            }
            tests.push(test);
        }
        FileReport {
            path: self.name,
            failed: self.status == "failed",
            message: self.message.filter(|message| !message.is_empty()),
            tests,
        }
    }
}

impl RawTest {
    fn into_report(self, file: &Path) -> TestReport {
        let mut names = self.ancestor_titles;
        names.push(self.title);
        let line = self
            .location
            .and_then(|location| location.line)
            .filter(|line| *line > 0);
        let status = parse_status(&self.status);
        let duration_ms = duration_ms(self.duration);
        let failures: Vec<_> = self
            .failure_messages
            .iter()
            .map(|text| parse_failure(file, line, text))
            .collect();
        let projects = self.project.outcomes(status, duration_ms, &failures);
        TestReport {
            names,
            status,
            line,
            duration_ms,
            failures,
            projects,
        }
    }
}

pub(crate) fn duration_ms(duration: Option<f64>) -> Option<u64> {
    duration
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round() as u64)
}

pub(crate) fn parse_status(status: &str) -> Status {
    match status {
        "passed" => Status::Passed,
        "failed" => Status::Failed,
        "pending" | "skipped" | "disabled" => Status::Skipped,
        "todo" => Status::Todo,
        _ => Status::Unknown,
    }
}

pub(crate) fn parse_failure(file: &Path, line: Option<u32>, text: &str) -> Failure {
    let message = text
        .split_inclusive('\n')
        .scan(0, |offset, part| {
            let start = *offset;
            *offset += part.len();
            Some((start, part))
        })
        .find(|(_, part)| part.trim_start().starts_with("at "))
        .map_or(text, |(start, _)| text[..start].trim_end());
    const MAX_STACK_FRAMES: usize = 64;
    let mut location = None;
    let mut stack = Vec::new();
    for part in text
        .lines()
        .map(str::trim)
        .filter(|part| part.starts_with("at "))
    {
        let frame = frame_location(&part[3..]);
        if location.is_none() {
            location = frame
                .as_ref()
                .filter(|frame| frame.file.as_os_str() == file.as_os_str())
                .cloned();
        }
        if stack.len() < MAX_STACK_FRAMES {
            stack.push(StackLine {
                text: part.to_owned(),
                location: frame.filter(|frame| frame.file.is_absolute()),
            });
        } else if location.is_some() {
            break;
        }
    }
    Failure {
        message: message.to_owned(),
        location: location.or_else(|| {
            line.map(|line| Location {
                file: file.to_owned(),
                line,
                column: None,
            })
        }),
        stack,
    }
}

fn frame_location(target: &str) -> Option<Location> {
    let target = target.strip_suffix(')').map_or(target, |frame| {
        frame.rsplit_once(" (").map_or_else(
            || frame.strip_prefix('(').unwrap_or(target),
            |(_, location)| location,
        )
    });
    let target = target.strip_prefix("async ").unwrap_or(target);
    let target = target.strip_prefix("file://").unwrap_or(target);
    let (path_and_line, column) = target.rsplit_once(':')?;
    let (path, line) = path_and_line.rsplit_once(':')?;
    let line = line.parse().ok()?;
    let column = column.parse().ok()?;
    (line > 0 && column > 0).then(|| Location {
        file: path.into(),
        line,
        column: Some(column),
    })
}
