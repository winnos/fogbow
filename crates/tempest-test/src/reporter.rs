use std::path::PathBuf;

use serde::Deserialize;

use crate::{
    RunnerKind, Status, TestEvent, TestReport,
    report::{parse_failure, parse_status},
};

pub const MARKER_ENV: &str = "TEMPEST_TEST_MARKER";
pub const REPORT_ENV: &str = "TEMPEST_TEST_REPORT";
const MAX_LINE_BYTES: usize = 1024 * 1024;

pub fn reporter_source(kind: RunnerKind) -> (&'static str, &'static str) {
    match kind {
        RunnerKind::Jest => (
            "jest-reporter.cjs",
            include_str!("reporter/jest-reporter.cjs"),
        ),
        RunnerKind::Vitest => (
            "vitest-reporter.mjs",
            include_str!("reporter/vitest-reporter.mjs"),
        ),
        RunnerKind::Mocha => (
            "mocha-reporter.cjs",
            include_str!("reporter/mocha-reporter.cjs"),
        ),
    }
}

/// Split marked reporter records from ordinary runner stdout.
pub struct StreamSplitter {
    marker: Vec<u8>,
    pending: Vec<u8>,
    oversized: bool,
}

impl StreamSplitter {
    pub fn new(marker: &str) -> Self {
        Self {
            marker: marker.as_bytes().to_vec(),
            pending: Vec::new(),
            oversized: false,
        }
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
                    if let Some((offset, event)) = offset.and_then(|offset| {
                        let json = &self.pending[offset + self.marker.len()..];
                        let event = serde_json::from_slice::<Record>(json).ok()?.into_event()?;
                        Some((offset, event))
                    }) {
                        if offset > 0 {
                            events.push(stdout(self.pending[..offset].to_vec()));
                        }
                        events.push(event);
                    } else {
                        events.push(stdout(std::mem::take(&mut self.pending)));
                    }
                    self.pending.clear();
                }
            }
        }
        events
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
    Start {
        file: PathBuf,
        names: Vec<String>,
    },
    Result {
        file: PathBuf,
        names: Vec<String>,
        status: String,
        line: Option<u32>,
        messages: Vec<String>,
    },
    File {
        file: PathBuf,
        failed: bool,
        message: Option<String>,
    },
}

impl Record {
    fn into_event(self) -> Option<TestEvent> {
        Some(match self {
            Self::Start { file, names } => TestEvent::Started { file, names },
            Self::Result {
                file,
                names,
                status,
                line,
                messages,
            } => {
                let status = parse_status(&status);
                if status == Status::Unknown {
                    return None;
                }
                let line = line.filter(|line| *line > 0);
                let failures = messages
                    .iter()
                    .map(|text| parse_failure(&file, line, text))
                    .collect();
                TestEvent::Finished {
                    file,
                    test: TestReport {
                        names,
                        status,
                        line,
                        failures,
                    },
                }
            }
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
