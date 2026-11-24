use std::{collections::HashSet, ffi::OsString, fmt, time::Duration};
#[cfg(test)]
use std::{
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use crate::{GitError, Repository, SequenceOutcome, invoke::Mode, log::valid_oid};

impl Repository {
    pub fn rebase(
        &self,
        upstream: &str,
        onto: Option<&str>,
        timeout: Option<Duration>,
    ) -> SequenceOutcome {
        if let Err(error) = self
            .require_no_sequence()
            .and_then(|()| self.require_clean(false))
        {
            return SequenceOutcome::Failed(error);
        }
        let mut args = vec!["rebase"];
        if let Some(base) = onto {
            args.extend(["--onto", base]);
        }
        args.extend(["--", upstream]);
        self.run_sequence(&args, timeout, &[])
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RebasePlan {
    pub base: String,
    pub steps: Vec<PlanStep>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    /// The full object ID of a commit in the original range.
    pub commit: String,
    pub action: PlanAction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanAction {
    Pick,
    Reword { message: String },
    Squash { message: Option<String> },
    Fixup,
    Drop,
}

#[derive(Debug)]
pub enum PlanError {
    InvalidBase(String),
    MissingCommit(String),
    UnknownCommit(String),
    DuplicateCommit(String),
    MergeCommit(String),
    LeadingSquashOrFixup,
    Dirty,
    SequenceInProgress,
    Git(GitError),
}

impl fmt::Display for PlanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidBase(base) => write!(f, "Cannot resolve rebase base {base:?}"),
            Self::MissingCommit(oid) => write!(f, "Rebase plan is missing commit {oid}"),
            Self::UnknownCommit(oid) => write!(f, "Commit {oid:?} is outside the rebase range"),
            Self::DuplicateCommit(oid) => write!(f, "Rebase plan repeats commit {oid}"),
            Self::MergeCommit(oid) => write!(f, "Rebase plan includes merge commit {oid}"),
            Self::LeadingSquashOrFixup => {
                f.write_str("Squash and fixup require an earlier kept commit")
            }
            Self::Dirty => GitError::Dirty.fmt(f),
            Self::SequenceInProgress => GitError::SequenceInProgress.fmt(f),
            Self::Git(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PlanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            _ => None,
        }
    }
}

impl From<GitError> for PlanError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Dirty => Self::Dirty,
            GitError::SequenceInProgress => Self::SequenceInProgress,
            error => Self::Git(error),
        }
    }
}

impl Repository {
    pub fn validate_rebase_plan(&self, plan: &RebasePlan) -> Result<(), PlanError> {
        self.validated_base(plan).map(|_| ())
    }

    fn validated_base(&self, plan: &RebasePlan) -> Result<String, PlanError> {
        self.require_no_sequence()?;
        self.require_clean(false)?;
        let base = self
            .resolve_commit(&plan.base)?
            .ok_or_else(|| PlanError::InvalidBase(plan.base.clone()))?;
        let range = format!("{base}..HEAD");
        let output = self.git.invoke(
            &["rev-list", "--parents", &range, "--"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let text =
            std::str::from_utf8(&output).map_err(|error| GitError::Parse(error.to_string()))?;
        let mut commits = HashSet::new();
        for line in text.lines() {
            let mut fields = line.split(' ');
            let oid = fields
                .next()
                .filter(|oid| valid_oid(oid))
                .ok_or_else(|| GitError::Parse("invalid rebase commit ID".into()))?;
            if fields.nth(1).is_some() {
                return Err(PlanError::MergeCommit(oid.into()));
            }
            commits.insert(oid);
        }

        let mut seen = HashSet::with_capacity(plan.steps.len());
        for step in &plan.steps {
            let oid = step.commit.as_str();
            if !commits.contains(oid) {
                return Err(PlanError::UnknownCommit(oid.into()));
            }
            if !seen.insert(oid) {
                return Err(PlanError::DuplicateCommit(oid.into()));
            }
        }
        // Report missing commits in Git's order.
        for line in text.lines() {
            let oid = line.split(' ').next().unwrap_or_default();
            if !seen.contains(oid) {
                return Err(PlanError::MissingCommit(oid.into()));
            }
        }
        if let Some(step) = plan
            .steps
            .iter()
            .find(|step| step.action != PlanAction::Drop)
            && matches!(step.action, PlanAction::Squash { .. } | PlanAction::Fixup)
        {
            return Err(PlanError::LeadingSquashOrFixup);
        }
        Ok(base)
    }
}

#[cfg(test)]
struct RenderedTodo {
    text: Vec<u8>,
    messages: Vec<(PathBuf, String)>,
}

#[cfg(test)]
fn render_todo(plan: &RebasePlan, directory: &Path) -> RenderedTodo {
    let mut todo = RenderedTodo {
        text: Vec::new(),
        messages: Vec::new(),
    };
    let mut squash_message = None;
    for step in &plan.steps {
        if matches!(step.action, PlanAction::Pick | PlanAction::Reword { .. })
            && let Some(message) = squash_message.take()
        {
            todo.amend(directory, message);
        }
        let verb = match &step.action {
            PlanAction::Pick | PlanAction::Reword { .. } => "pick",
            PlanAction::Squash { message } => {
                if let Some(message) = message {
                    squash_message = Some(message);
                }
                "squash"
            }
            PlanAction::Fixup => "fixup",
            PlanAction::Drop => "drop",
        };
        todo.text
            .extend(format!("{verb} {}\n", step.commit).bytes());
        if let PlanAction::Reword { message } = &step.action {
            todo.amend(directory, message);
        }
    }
    if let Some(message) = squash_message {
        todo.amend(directory, message);
    }
    todo
}

#[cfg(test)]
impl RenderedTodo {
    fn amend(&mut self, directory: &Path, message: &str) {
        let path = directory.join(format!("message-{}", self.messages.len()));
        self.text
            .extend(b"exec git commit --amend --only --no-verify --cleanup=verbatim -F ");
        self.text.extend(quote_shell_word(path.as_os_str()));
        self.text.push(b'\n');
        self.messages.push((path, message.to_owned()));
    }
}

#[cfg(test)]
fn quote_shell_word(word: &OsStr) -> Vec<u8> {
    let mut quoted = vec![b'\x27'];
    for &byte in word.as_bytes() {
        if byte == b'\x27' {
            quoted.extend(b"'\\''");
        } else {
            quoted.push(byte);
        }
    }
    quoted.push(b'\x27');
    quoted
}

#[cfg(test)]
mod rebase_plan_tests {
    use super::*;

    #[test]
    fn renders_reword_as_pick_then_amend() {
        let plan = RebasePlan {
            base: "base".into(),
            steps: vec![PlanStep {
                commit: "abc".into(),
                action: PlanAction::Reword {
                    message: "#new\n".into(),
                },
            }],
        };
        let todo = render_todo(&plan, Path::new("/tmp/rebase"));
        assert_eq!(
            todo.text,
            b"pick abc\nexec git commit --amend --only --no-verify --cleanup=verbatim -F '/tmp/rebase/message-0'\n"
        );
        assert_eq!(
            todo.messages,
            [(PathBuf::from("/tmp/rebase/message-0"), "#new\n".into())]
        );
    }

    #[test]
    fn quotes_message_paths_with_spaces_and_quotes() {
        assert_eq!(
            quote_shell_word(OsStr::new("/tmp/the repo's git/message-0")),
            b"'/tmp/the repo'\\''s git/message-0'"
        );
    }
}
