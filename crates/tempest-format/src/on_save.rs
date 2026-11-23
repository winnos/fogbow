use std::{
    ffi::OsString,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use tempest_text::LineEnding;

use crate::{Document, Formatted, TextEdit, ToolError, eslint_fix, prettier_format, trimmed_edit};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StepKind {
    EslintFix,
    Prettier,
}

#[derive(Clone, Copy, Debug)]
pub struct Step {
    pub kind: StepKind,
    pub timeout: Duration,
}

pub struct SaveRequest {
    pub project_root: PathBuf,
    pub path: PathBuf,
    pub text: String,
    pub trusted: bool,
    pub path_env: Option<OsString>,
    pub steps: Vec<Step>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StepOutcome {
    Changed,
    Unchanged,
    Skipped { reason: String },
    Failed { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StepReport {
    pub kind: StepKind,
    pub outcome: StepOutcome,
}

#[derive(Debug)]
pub struct SaveOutcome {
    pub edit: Option<TextEdit>,
    pub line_ending: Option<LineEnding>,
    pub steps: Vec<StepReport>,
}

/// Run on the calling thread. Cancellation skips pending steps and discards edits.
pub fn run_on_save(request: SaveRequest, cancelled: &AtomicBool) -> SaveOutcome {
    let mut text = request.text.clone();
    let mut reports = Vec::with_capacity(request.steps.len());
    for step in request.steps {
        let outcome = if cancelled.load(Ordering::Acquire) {
            StepOutcome::Skipped {
                reason: "Save was cancelled".into(),
            }
        } else {
            let document = Document {
                project_root: &request.project_root,
                path: &request.path,
                text: &text,
                trusted: request.trusted,
                path_env: request.path_env.as_deref(),
            };
            let result = match step.kind {
                StepKind::EslintFix => fix_step(&document, step.timeout),
                StepKind::Prettier => prettier_format(&document, step.timeout),
            };
            match result {
                Ok(formatted) if formatted.text != text => {
                    text = formatted.text;
                    StepOutcome::Changed
                }
                Ok(_) => StepOutcome::Unchanged,
                Err(ToolError::Unavailable(reason)) => StepOutcome::Skipped {
                    reason: reason.to_string(),
                },
                Err(error) => StepOutcome::Failed {
                    reason: error.to_string(),
                },
            }
        };
        reports.push(StepReport {
            kind: step.kind,
            outcome,
        });
    }
    let target = if cancelled.load(Ordering::Acquire) {
        &request.text
    } else {
        &text
    };
    let formatted = trimmed_edit(&request.text, target);
    SaveOutcome {
        edit: formatted.edit,
        line_ending: formatted.line_ending,
        steps: reports,
    }
}

fn fix_step(document: &Document<'_>, timeout: Duration) -> Result<Formatted, ToolError> {
    let fixed = eslint_fix(document, timeout)?;
    if let Some(fatal) = fixed
        .remaining
        .diagnostics
        .into_iter()
        .find(|diagnostic| diagnostic.fatal)
    {
        return Err(ToolError::Failed {
            code: Some(1),
            message: fatal.message,
        });
    }
    Ok(fixed.formatted)
}

/// Start a pipeline thread. It calls `on_done` once with the save outcome.
pub fn start_on_save(request: SaveRequest, on_done: impl FnOnce(SaveOutcome) + Send + 'static) {
    thread::spawn(move || {
        on_done(run_on_save(request, &AtomicBool::new(false)));
    });
}
