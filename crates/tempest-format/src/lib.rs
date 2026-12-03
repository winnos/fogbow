//! Project-local formatting and linting for trusted workspaces.

mod discovery;
mod edit;
mod eslint;
mod on_save;
mod prettier;
mod process;

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub use discovery::{ResolvedTool, Tool, Unavailable, discover};
pub use edit::{Formatted, TextEdit, trimmed_edit};
pub use eslint::{
    Diagnostic, Fixed, LintReport, Severity, Suggestion, eslint_fix, eslint_fix_cancellable,
    eslint_lint, eslint_lint_cancellable,
};
pub use on_save::{
    SaveOutcome, SaveRequest, Step, StepKind, StepOutcome, StepReport, run_on_save, start_on_save,
};
pub use prettier::prettier_format;
pub use process::ToolError;

pub struct Document<'a> {
    pub project_root: &'a Path,
    pub path: &'a Path,
    /// Text in its on-disk line-ending form.
    pub text: &'a str,
    pub trusted: bool,
    pub path_env: Option<&'a OsStr>,
}

impl Document<'_> {
    fn resolve(&self, tool: Tool) -> Result<(ResolvedTool, PathBuf), ToolError> {
        let tool = discover(
            tool,
            self.project_root,
            self.path,
            self.trusted,
            self.path_env,
        )?;
        let root = self
            .project_root
            .canonicalize()
            .map_err(|_| Unavailable::OutsideProject)?;
        let path = discovery::project_file(&root, self.path)?;
        Ok((tool, path))
    }
}

impl process::Output {
    fn failure(self) -> ToolError {
        let message = String::from_utf8_lossy(&self.stderr)
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(5)
            .collect::<Vec<_>>()
            .join("\n");
        ToolError::Failed {
            code: self.code,
            message,
        }
    }
}

mod tsc;
pub use tsc::{TscDiagnostic, TscError, TscLocation, check_typescript_project, parse_tsc_output};

mod eslint_config;
pub use eslint_config::{EslintConfig, eslint_config};

#[cfg(unix)]
mod eslint_worker;
#[cfg(unix)]
pub use eslint_worker::{
    EslintDiagnostic, EslintFix, EslintPosition, EslintReport, EslintWorker, EslintWorkerError,
};

pub use discovery::prettier_declared;
pub use prettier::prettier_format_cancellable;
pub use prettier::prettier_format_if_declared;

pub use tsc::check_typescript_project_with_paths;
pub use tsc::typescript_compiler;

mod code_style;
pub use code_style::{PrettierStyle, prettier_style};

#[cfg(unix)]
pub use eslint_worker::EslintStyle;

mod stylelint_config;
pub use stylelint_config::{is_stylelint_config, stylelint_config};

#[cfg(unix)]
mod stylelint_worker;
#[cfg(unix)]
pub use stylelint_worker::{
    StylelintDiagnostic, StylelintFix, StylelintFixCancellation, StylelintPosition,
    StylelintSeverity, StylelintWorker, StylelintWorkerError,
};
