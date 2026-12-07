use std::{
    collections::{BTreeSet, HashSet},
    ffi::{OsStr, OsString},
    fmt, fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::Duration,
};

use fogbow_process::ProcessError;
use tempfile::Builder;

use crate::{
    GitError, Repository, Sequence, SequenceOutcome, invoke::Mode, log::valid_oid, path_from_bytes,
};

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
            .and_then(|()| self.protect_ignored_paths(onto.unwrap_or(upstream), onto.is_some()))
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

    pub(crate) fn protect_ignored_paths(
        &self,
        target: &str,
        allow_merge_base: bool,
    ) -> Result<(), GitError> {
        let ignored = self.git.invoke(
            &[
                "ls-files",
                "--full-name",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
            ]
            .map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        if ignored.is_empty() {
            return Ok(());
        }
        // Git accepts a unique merge base as an explicit --onto value.
        let target = if allow_merge_base && let Some((left, right)) = target.split_once("...") {
            let left = if left.is_empty() { "HEAD" } else { left };
            let right = if right.is_empty() { "HEAD" } else { right };
            let bases = self.git.invoke(
                &["merge-base", "--all", "--", left, right].map(OsString::from),
                &[],
                Mode::Read,
                None,
            )?;
            let base = String::from_utf8_lossy(&bases).trim_end().to_owned();
            if !valid_oid(&base) {
                return Err(GitError::Parse(
                    "rebase target has no unique merge base".into(),
                ));
            }
            base
        } else {
            self.resolve_commit(target)?
                .ok_or_else(|| GitError::Parse("cannot resolve rebase target".into()))?
        };
        let tracked = self.git.invoke(
            &["ls-tree", "--full-tree", "-r", "--name-only", "-z", &target].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let paths = |bytes: &[u8]| {
            bytes
                .split(|&byte| byte == 0)
                .filter(|record| !record.is_empty())
                .map(|record| {
                    path_from_bytes(record.to_vec())
                        .map_err(|error| GitError::Parse(error.to_string()))
                })
                .collect::<Result<BTreeSet<_>, _>>()
        };
        let tracked = paths(&tracked)?;
        for path in paths(&ignored)? {
            if path.ancestors().any(|parent| tracked.contains(parent))
                || tracked
                    .range(path.clone()..)
                    .next()
                    .is_some_and(|child| child.starts_with(&path))
            {
                return Err(GitError::IgnoredCheckout { path });
            }
        }
        Ok(())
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

struct RenderedTodo {
    text: Vec<u8>,
    messages: Vec<(PathBuf, String)>,
}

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

impl Repository {
    pub fn rebase_interactive(
        &self,
        plan: &RebasePlan,
        timeout: Option<Duration>,
    ) -> SequenceOutcome {
        self.start_interactive(plan, timeout)
            .unwrap_or_else(SequenceOutcome::Failed)
    }

    fn start_interactive(
        &self,
        plan: &RebasePlan,
        timeout: Option<Duration>,
    ) -> Result<SequenceOutcome, GitError> {
        let base = self.validated_base(plan).map_err(|error| match error {
            PlanError::Git(error) => error,
            PlanError::Dirty => GitError::Dirty,
            PlanError::SequenceInProgress => GitError::SequenceInProgress,
            error => GitError::InvalidRebasePlan(Box::new(error)),
        })?;
        self.protect_ignored_paths(&base, false)?;
        let scratch = self.git_dir()?.join("fogbow/rebase");
        if scratch
            .as_os_str()
            .as_bytes()
            .iter()
            .any(|byte| matches!(byte, b'\r' | b'\n'))
        {
            return Err(GitError::Parse(
                "rebase scratch path contains a line break".into(),
            ));
        }
        fs::create_dir_all(&scratch).map_err(rebase_io)?;
        // Isolate preparation from any earlier plan until Git takes the todo.
        let staging = Builder::new()
            .prefix("plan-")
            .tempdir_in(&scratch)
            .map_err(rebase_io)?;
        let todo = render_todo(plan, staging.path());
        let todo_path = staging.path().join("todo");
        fs::write(&todo_path, todo.text).map_err(rebase_io)?;
        for (path, message) in todo.messages {
            fs::write(path, message).map_err(rebase_io)?;
        }
        let mut editor = b"cp -- ".to_vec();
        editor.extend(quote_shell_word(todo_path.as_os_str()));
        let editor = OsString::from_vec(editor);
        let outcome = self.run_sequence(
            &[
                "rebase",
                "-i",
                "--no-fork-point",
                "--no-rebase-merges",
                "--reapply-cherry-picks",
                "--",
                &base,
            ],
            timeout,
            &[("GIT_SEQUENCE_EDITOR", editor.as_os_str())],
        );
        if matches!(outcome, SequenceOutcome::Stopped(Sequence::Rebase { .. })) {
            let _ = staging.keep();
        } else {
            staging.close().map_err(rebase_io)?;
            // There may be other prepared plans, or files left after a shell-run rebase.
            // Keep those files intact while removing the parent when it is empty.
            match fs::remove_dir(&scratch) {
                Ok(()) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                    ) => {}
                Err(error) => return Err(rebase_io(error)),
            }
        }
        Ok(outcome)
    }
}

const LEGACY_REBASE_PARENT: &str = "tempest";

pub(crate) fn remove_rebase_scratch(dir: &Path) -> Result<(), GitError> {
    for parent in ["fogbow", LEGACY_REBASE_PARENT] {
        let path = dir.join(parent);
        if parent == LEGACY_REBASE_PARENT {
            match path.symlink_metadata() {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(rebase_io(error)),
            }
        }
        match fs::remove_dir_all(path.join("rebase")) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(rebase_io(error)),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "legacy_rebase_scratch.rs"]
mod legacy_rebase_scratch;

fn rebase_io(error: io::Error) -> GitError {
    GitError::Process(ProcessError::Io(error))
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
