use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{
    RunnerKind, Status, TestEvent, TestReport, karma,
    report::{ProjectFields, duration_ms, parse_failure, parse_status},
};

pub const MARKER_ENV: &str = "TEMPEST_TEST_MARKER";
pub const REPORT_ENV: &str = "TEMPEST_TEST_REPORT";
const MAX_LINE_BYTES: usize = 1024 * 1024;

/// Return the embedded JavaScript reporter for runners that use one.
pub fn reporter_source(kind: RunnerKind) -> Option<(&'static str, &'static str)> {
    Some(match kind {
        RunnerKind::Jest => (
            "jest-reporter.cjs",
            include_str!("reporter/jest-reporter.cjs"),
        ),
        RunnerKind::Vitest => (
            "vitest-reporter.mjs",
            include_str!("reporter/vitest-reporter.mjs"),
        ),
        RunnerKind::Karma => (
            "karma-reporter.cjs",
            include_str!("reporter/karma-reporter.cjs"),
        ),
        RunnerKind::Mocha => (
            "mocha-reporter.cjs",
            include_str!("reporter/mocha-reporter.cjs"),
        ),
        RunnerKind::Playwright => (
            "playwright-reporter.mjs",
            include_str!("reporter/playwright-reporter.mjs"),
        ),
        RunnerKind::Cypress => (
            "cypress-reporter.cjs",
            include_str!("reporter/cypress-reporter.cjs"),
        ),
        RunnerKind::Pytest => (
            "tempest_pytest_reporter.py",
            include_str!("reporter/tempest_pytest_reporter.py"),
        ),
        RunnerKind::Cargo => return None,
    })
}

/// Split marked reporter records from ordinary runner stdout.
pub struct StreamSplitter {
    marker: Vec<u8>,
    pending: Vec<u8>,
    oversized: bool,
    playwright_root: Option<PathBuf>,
    karma: Option<karma::Index>,
}

impl StreamSplitter {
    pub fn new(marker: &str) -> Self {
        Self {
            marker: marker.as_bytes().to_vec(),
            pending: Vec::new(),
            oversized: false,
            playwright_root: None,
            karma: None,
        }
    }

    pub(crate) fn with_karma(
        mut self,
        root: &Path,
        config: &Path,
        scoped_file: Option<&Path>,
    ) -> Self {
        self.karma = Some(karma::Index::new(
            root.to_owned(),
            config.to_owned(),
            scoped_file.map(Path::to_owned),
        ));
        self
    }

    pub fn push(&mut self, bytes: &[u8]) -> Vec<TestEvent> {
        let mut events = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let complete = part.ends_with(b"\n");
            let line_len = self.pending.len() + part.len() - usize::from(complete);
            if self.oversized || line_len > MAX_LINE_BYTES {
                let mut output = std::mem::take(&mut self.pending);
                output.extend_from_slice(part);
                events.push(stdout(output));
                self.oversized = !complete;
            } else {
                self.pending.extend_from_slice(part);
                if complete {
                    let offset = if self.marker.is_empty() {
                        Some(0)
                    } else {
                        self.pending
                            .windows(self.marker.len())
                            .position(|window| window == self.marker)
                    };
                    if let Some((offset, record)) = offset.and_then(|offset| {
                        let json = &self.pending[offset + self.marker.len()..];
                        Some((offset, serde_json::from_slice::<Record>(json).ok()?))
                    }) {
                        let event = match record {
                            Record::Root { path } => {
                                self.playwright_root = Some(path);
                                None
                            }
                            Record::Files { paths, frameworks } if self.karma.is_some() => {
                                if let Some(index) = &mut self.karma {
                                    index.update(paths, &frameworks);
                                }
                                None
                            }
                            record => match record.into_event(self.karma.as_ref()) {
                                Some(event) => Some(event),
                                None => {
                                    events.push(stdout(std::mem::take(&mut self.pending)));
                                    continue;
                                }
                            },
                        };
                        if offset > 0 {
                            events.push(stdout(self.pending[..offset].to_vec()));
                        }
                        events.extend(event);
                    } else {
                        events.push(stdout(std::mem::take(&mut self.pending)));
                    }
                    self.pending.clear();
                }
            }
        }
        events
    }

    pub(crate) fn take_playwright_root(&mut self) -> Option<PathBuf> {
        self.playwright_root.take()
    }

    pub fn finish(&mut self) -> Vec<TestEvent> {
        self.oversized = false;
        if self.pending.is_empty() {
            Vec::new()
        } else {
            vec![stdout(std::mem::take(&mut self.pending))]
        }
    }
}

fn stdout(bytes: Vec<u8>) -> TestEvent {
    TestEvent::Output {
        stderr: false,
        bytes,
    }
}

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "lowercase")]
enum Record {
    Projects {
        names: Vec<String>,
    },
    Root {
        path: PathBuf,
    },
    Files {
        paths: Vec<PathBuf>,
        #[serde(default)]
        frameworks: Vec<String>,
    },
    Start {
        file: PathBuf,
        names: Vec<String>,
    },
    Result {
        file: Option<PathBuf>,
        names: Vec<String>,
        status: String,
        line: Option<u32>,
        #[serde(default)]
        duration: Option<f64>,
        messages: Vec<String>,
        #[serde(flatten)]
        project: ProjectFields,
    },
    Console {
        file: PathBuf,
        names: Vec<String>,
        stderr: bool,
        text: String,
    },
    File {
        file: PathBuf,
        failed: bool,
        message: Option<String>,
    },
}

impl Record {
    fn into_event(self, karma: Option<&karma::Index>) -> Option<TestEvent> {
        Some(match self {
            Self::Root { .. } | Self::Files { .. } => return None,
            Self::Projects { names } => TestEvent::Projects(names),
            Self::Start { file, names } => TestEvent::Started { file, names },
            Self::Result {
                file,
                names,
                status,
                line,
                duration,
                messages,
                project,
            } => {
                let file = file.or_else(|| karma.map(|index| index.file_for(&names)))?;
                let status = parse_status(&status);
                if status == Status::Unknown {
                    return None;
                }
                let line = line.filter(|line| *line > 0);
                let failures: Vec<_> = messages
                    .iter()
                    .map(|text| parse_failure(&file, line, text))
                    .collect();
                let duration_ms = duration_ms(duration);
                let projects = project.outcomes(status, duration_ms, &failures);
                TestEvent::Finished {
                    file,
                    test: TestReport {
                        names,
                        status,
                        line,
                        duration_ms,
                        failures,
                        projects,
                    },
                }
            }
            Self::Console {
                file,
                names,
                stderr,
                text,
            } => TestEvent::TestOutput {
                file,
                names,
                stderr,
                text,
            },
            Self::File {
                file,
                failed,
                message,
            } => TestEvent::FileFinished {
                file,
                failed,
                message,
            },
        })
    }
}
