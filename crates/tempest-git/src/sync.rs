use std::{
    collections::{HashSet, VecDeque},
    ffi::OsString,
    fmt, io,
    path::PathBuf,
};

use tempest_process::{Collected, Event, ExitStatus, ProcessError, Running, Stream};

use crate::{
    Cancel, Entry, GitError, Progress, Repository, Sequence, SequenceOutcome,
    invoke::Mode,
    log::valid_oid,
    progress::{Lines, parse, redact},
};

const STDOUT_BYTES: usize = 1024 * 1024;
const STDERR_BYTES: usize = 64 * 1024;
const AUTH_MARKERS: &[&str] = &[
    "terminal prompts disabled",
    "could not read Username",
    "could not read Password",
    "Authentication failed",
    "Permission denied (publickey",
    "Host key verification failed",
    "returned error: 401",
    "returned error: 403",
];

#[derive(Debug)]
pub enum SyncError {
    Cancelled,
    AuthRequired { remote: String },
    NoUpstream,
    DetachedHead,
    UnknownRemote(String),
    Git(GitError),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Git sync was cancelled"),
            Self::AuthRequired { remote } => write!(f, "Authentication required for {remote:?}"),
            Self::NoUpstream => f.write_str("The current branch has no remote upstream"),
            Self::DetachedHead => f.write_str("HEAD is detached"),
            Self::UnknownRemote(remote) => write!(f, "Unknown Git remote {remote:?}"),
            Self::Git(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SyncError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Git(error) => Some(error),
            _ => None,
        }
    }
}

impl From<GitError> for SyncError {
    fn from(error: GitError) -> Self {
        let error = match error {
            GitError::Failed { code, stderr } => GitError::Failed {
                code,
                stderr: redact(&stderr),
            },
            error => error,
        };
        Self::Git(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upstream {
    pub remote: String,
    pub branch: String,
    pub tracking_ref: String,
}

#[derive(Clone, Default)]
pub struct PushOptions {
    pub remote: Option<String>,
    pub set_upstream: bool,
    pub force_with_lease: bool,
    pub tags: Tags,
}

impl fmt::Debug for PushOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PushOptions")
            .field("remote", &self.remote.as_deref().map(redact))
            .field("set_upstream", &self.set_upstream)
            .field("force_with_lease", &self.force_with_lease)
            .field("tags", &self.tags)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tags {
    #[default]
    None,
    All,
    CurrentBranch,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PushReport {
    pub remote: String,
    pub branch: String,
    pub refs: Vec<PushedRef>,
    pub upstream_set: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PushedRef {
    pub source: Option<String>,
    pub destination: String,
    pub status: RefStatus,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RefStatus {
    FastForward,
    Forced,
    New,
    Deleted,
    UpToDate,
    Rejected(Reject),
    RemoteRejected(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reject {
    NonFastForward { fetch_first: bool },
    StaleLease,
    NotIntegrated,
    AlreadyExists,
    Other(String),
}

#[derive(Debug)]
pub struct RemoteFetch {
    pub remote: String,
    pub error: Option<SyncError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Integrate {
    Merge,
    Rebase,
}

#[derive(Debug)]
pub enum UpdateOutcome {
    UpToDate,
    Integrated {
        head: String,
        before: Option<String>,
        after: String,
    },
    Stopped(Sequence),
    Blocked {
        reason: BlockReason,
    },
    FetchFailed {
        remote: String,
        error: SyncError,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum BlockReason {
    LocalChanges(Vec<PathBuf>),
    Untracked(Vec<PathBuf>),
}

struct IntegrationTarget {
    upstream: Upstream,
    before: Option<String>,
    fork_point: Option<String>,
}

impl Repository {
    /// List configured remote names in Git's order.
    pub fn remotes(&self) -> Result<Vec<String>, GitError> {
        let output = self
            .git
            .invoke_raw(&["remote".into()], &[], Mode::Read, None)?;
        Ok(read_result(output)?.lines().map(str::to_owned).collect())
    }

    /// Return the current branch's tracked remote branch, if configured.
    pub fn upstream(&self) -> Result<Option<Upstream>, SyncError> {
        let reference = format!("refs/heads/{}", self.current_branch()?);
        Ok(self.branch_upstream(&reference)?)
    }

    fn branch_upstream(&self, reference: &str) -> Result<Option<Upstream>, GitError> {
        let args = [
            "for-each-ref",
            "--format=%(refname)%00%(upstream:remotename)%00%(upstream:remoteref)%00%(upstream)",
            reference,
        ]
        .map(OsString::from);
        let text = read_result(self.git.invoke_raw(&args, &[], Mode::Read, None)?)?;
        let prefix = format!("{reference}\0");
        let Some(record) = text.lines().find_map(|line| line.strip_prefix(&prefix)) else {
            return Ok(None);
        };
        let Some((remote, refs)) = record.split_once('\0') else {
            return Err(GitError::Parse("invalid upstream record".into()));
        };
        let Some((remote_ref, tracking_ref)) = refs.split_once('\0') else {
            return Err(GitError::Parse("invalid upstream record".into()));
        };
        if matches!(remote, "" | ".") || tracking_ref.is_empty() {
            return Ok(None);
        }
        let Some(branch) = remote_ref.strip_prefix("refs/heads/") else {
            return Ok(None);
        };
        Ok(Some(Upstream {
            remote: remote.into(),
            branch: branch.into(),
            tracking_ref: tracking_ref.into(),
        }))
    }

    pub(crate) fn current_branch(&self) -> Result<String, SyncError> {
        let args = ["symbolic-ref", "--quiet", "HEAD"].map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        if output.code == Some(1) {
            return Err(SyncError::DetachedHead);
        }
        read_result(output)?
            .trim_end_matches('\n')
            .strip_prefix("refs/heads/")
            .filter(|branch| !branch.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| GitError::Parse("invalid symbolic HEAD".into()).into())
    }

    pub(crate) fn checked_remote(&self, name: &str) -> Result<(), SyncError> {
        if name.starts_with('-')
            || name.contains(':')
            || !self.remotes()?.iter().any(|remote| remote == name)
        {
            return Err(SyncError::UnknownRemote(redact(name)));
        }
        Ok(())
    }

    /// Push the current branch. Git's per-ref rejections are part of the report.
    pub fn push(
        &self,
        options: &PushOptions,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<PushReport, SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let branch = self.current_branch()?;
        let source = format!("refs/heads/{branch}");
        if let Some(remote) = &options.remote {
            self.checked_remote(remote)?;
        }
        let upstream = self.branch_upstream(&source)?;
        let remote = match &options.remote {
            Some(remote) => remote.as_str(),
            None => {
                let upstream = upstream.as_ref().ok_or(SyncError::NoUpstream)?;
                self.checked_remote(&upstream.remote)?;
                &upstream.remote
            }
        };
        let matching_upstream = upstream
            .as_ref()
            .filter(|upstream| upstream.remote == remote);
        let remote_branch =
            matching_upstream.map_or(branch.as_str(), |upstream| upstream.branch.as_str());
        let destination = format!("refs/heads/{remote_branch}");
        let set_upstream = options.set_upstream || upstream.is_none();
        let mut report = PushReport {
            remote: redact(remote),
            branch: branch.to_owned(),
            refs: Vec::new(),
            upstream_set: false,
        };
        let lease = if options.force_with_lease {
            let tracking_ref = match matching_upstream {
                Some(upstream) => Some(upstream.tracking_ref.clone()),
                None => self.push_tracking_ref(remote, &destination)?,
            };
            let oid = match tracking_ref {
                Some(reference) => self.resolve_commit(&reference)?,
                None => None,
            };
            if let Some(oid) = &oid
                && !self.lease_is_integrated(oid, &source)?
            {
                if cancel.is_cancelled() {
                    return Err(SyncError::Cancelled);
                }
                report.refs.push(PushedRef {
                    source: Some(source),
                    destination,
                    status: RefStatus::Rejected(Reject::NotIntegrated),
                });
                return Ok(report);
            }
            Some(oid.unwrap_or_default())
        } else {
            None
        };
        let args = push_args(
            remote,
            &source,
            &destination,
            set_upstream,
            lease.as_deref(),
            options.tags,
        );
        let output = self.run_streamed(remote, &args, progress, cancel)?;
        report.refs = parse_push(&String::from_utf8_lossy(&output.stdout));
        if report.refs.is_empty() {
            return Err(failure(remote, &output));
        }
        report.upstream_set = set_upstream
            && self.branch_upstream(&source)?.is_some_and(|upstream| {
                upstream.remote == remote && upstream.branch == remote_branch
            });
        Ok(report)
    }

    fn push_tracking_ref(
        &self,
        remote: &str,
        destination: &str,
    ) -> Result<Option<String>, GitError> {
        let key = format!("remote.{remote}.fetch");
        let args = ["config", "--null", "--get-all", &key].map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        if output.code == Some(1) && output.stderr.is_empty() {
            return Ok(None);
        }
        Ok(read_result(output)?
            .split_terminator('\0')
            .find_map(|refspec| tracking_destination(refspec, destination)))
    }

    fn lease_is_integrated(&self, oid: &str, source: &str) -> Result<bool, GitError> {
        if self.is_ancestor(oid, "HEAD")? {
            return Ok(true);
        }
        let args = [
            "reflog",
            "show",
            "--format=%H",
            "--no-show-signature",
            "--no-notes",
            "--no-patch",
            "--no-color",
            source,
            "--",
        ]
        .map(OsString::from);
        let tips = read_result(self.git.invoke_raw(&args, &[], Mode::Read, None)?)?;
        if !tips.lines().all(valid_oid) {
            return Err(GitError::Parse("invalid branch reflog commit ID".into()));
        }
        if tips.is_empty() {
            return Ok(false);
        }
        // An explicit Git lease disables --force-if-includes. Check whether
        // the lease is reachable from any previous tip of the branch.
        let mut excluded = String::with_capacity(tips.len() + tips.lines().count());
        for tip in tips.lines() {
            excluded.push('^');
            excluded.push_str(tip);
            excluded.push('\n');
        }
        let args = ["rev-list", "--max-count=1", oid, "--stdin"].map(OsString::from);
        let missing =
            read_result(
                self.git
                    .invoke_raw(&args, excluded.as_bytes(), Mode::Read, None)?,
            )?;
        Ok(missing.is_empty())
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool, GitError> {
        let args = ["merge-base", "--is-ancestor", ancestor, descendant].map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        if output.code == Some(1) && output.stderr.is_empty() {
            return Ok(false);
        }
        read_result(output).map(|_| true)
    }

    /// Fetch the configured remote, streaming progress until Git exits.
    pub fn fetch(
        &self,
        remote: &str,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<(), SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        self.checked_remote(remote)?;
        let args = ["fetch", "--progress", "--no-auto-maintenance", remote].map(OsString::from);
        let output = self.run_streamed(remote, &args, progress, cancel)?;
        if output.code == Some(0) {
            Ok(())
        } else {
            Err(failure(remote, &output))
        }
    }

    /// Fetch eligible remotes in Git's order and collect their individual results.
    pub fn fetch_all(
        &self,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<Vec<RemoteFetch>, SyncError> {
        let mut fetched = self.fetch_remotes(None, progress, cancel)?;
        for entry in &mut fetched {
            entry.remote = redact(&entry.remote);
        }
        Ok(fetched)
    }

    fn fetch_remotes(
        &self,
        upstream: Option<&str>,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<Vec<RemoteFetch>, SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let remotes = self.remotes()?;
        let skipped = self.fetch_all_exclusions()?;
        let mut fetched = Vec::new();
        for remote in remotes
            .into_iter()
            .filter(|name| upstream == Some(name.as_str()) || !skipped.contains(name))
        {
            let error = self.fetch(&remote, progress, cancel).err();
            if matches!(error, Some(SyncError::Cancelled)) {
                return Err(SyncError::Cancelled);
            }
            fetched.push(RemoteFetch { remote, error });
        }
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        Ok(fetched)
    }

    fn fetch_all_exclusions(&self) -> Result<HashSet<String>, GitError> {
        let args = [
            "config",
            "--null",
            "--type=bool",
            "--get-regexp",
            r"^remote\..*\.(skipfetchall|skipdefaultupdate)$",
        ]
        .map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        let mut skipped = HashSet::new();
        if output.code == Some(1) && output.stderr.is_empty() {
            return Ok(skipped);
        }
        let settings = read_result(output)?;
        for entry in settings.split_terminator('\0') {
            let Some((key, value)) = entry.split_once('\n') else {
                return Err(GitError::Parse("invalid fetch-all config record".into()));
            };
            let Some((remote, _)) = key
                .strip_prefix("remote.")
                .and_then(|key| key.rsplit_once('.'))
            else {
                return Err(GitError::Parse("invalid fetch-all config key".into()));
            };
            // Git applies the two setting names as aliases in config order.
            match value {
                "true" => {
                    skipped.insert(remote.to_owned());
                }
                "false" => {
                    skipped.remove(remote);
                }
                _ => return Err(GitError::Parse("invalid fetch-all config value".into())),
            }
        }
        Ok(skipped)
    }

    /// Fetch the current branch's remote, then integrate its updated upstream.
    pub fn pull(
        &self,
        integrate: Integrate,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<UpdateOutcome, SyncError> {
        let target = self.prepare_integration(integrate)?;
        let remote = &target.upstream.remote;
        match self.fetch(remote, progress, cancel) {
            Ok(()) => self.integrate_upstream(target, integrate, cancel),
            Err(SyncError::Cancelled) => Err(SyncError::Cancelled),
            Err(error) => Ok(UpdateOutcome::FetchFailed {
                remote: redact(remote),
                error,
            }),
        }
    }

    /// Fetch the upstream remote and all eligible remotes before integrating.
    pub fn update_project(
        &self,
        integrate: Integrate,
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<UpdateOutcome, SyncError> {
        let target = self.prepare_integration(integrate)?;
        let mut first_failure = None;
        let upstream = &target.upstream.remote;
        let fetched = self.fetch_remotes(Some(upstream), progress, cancel)?;
        for RemoteFetch { remote, error } in fetched {
            if let Some(error) = error {
                let is_upstream = remote == *upstream;
                let outcome = UpdateOutcome::FetchFailed {
                    remote: redact(&remote),
                    error,
                };
                if is_upstream {
                    return Ok(outcome);
                }
                first_failure.get_or_insert(outcome);
            }
        }
        if let Some(outcome) = first_failure {
            return Ok(outcome);
        }
        self.integrate_upstream(target, integrate, cancel)
    }

    fn prepare_integration(&self, integrate: Integrate) -> Result<IntegrationTarget, SyncError> {
        let branch = self.current_branch()?;
        self.require_no_sequence()?;
        let upstream = self
            .branch_upstream(&format!("refs/heads/{branch}"))?
            .ok_or(SyncError::NoUpstream)?;
        let before = self.resolve_commit(&upstream.tracking_ref)?;
        let fork_point = if integrate == Integrate::Rebase && before.is_some() {
            self.fork_point(&upstream.tracking_ref)?
        } else {
            None
        };
        Ok(IntegrationTarget {
            upstream,
            before,
            fork_point,
        })
    }

    fn fork_point(&self, tracking_ref: &str) -> Result<Option<String>, GitError> {
        let args = ["merge-base", "--fork-point", "--", tracking_ref, "HEAD"].map(OsString::from);
        let output = self.git.invoke_raw(&args, &[], Mode::Read, None)?;
        if output.code == Some(1) && output.stderr.is_empty() {
            return Ok(None);
        }
        let text = read_result(output)?;
        let oid = text.trim_end();
        if !valid_oid(oid) {
            return Err(GitError::Parse("invalid fork point commit ID".into()));
        }
        Ok(Some(oid.to_owned()))
    }

    fn integrate_upstream(
        &self,
        target: IntegrationTarget,
        integrate: Integrate,
        cancel: &Cancel,
    ) -> Result<UpdateOutcome, SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let after = self
            .resolve_commit(&target.upstream.tracking_ref)?
            .ok_or(SyncError::NoUpstream)?;
        if self.is_ancestor(&after, "HEAD")? {
            return Ok(UpdateOutcome::UpToDate);
        }
        if let Some(reason) = self.integration_block(integrate, cancel)? {
            return Ok(UpdateOutcome::Blocked { reason });
        }
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let outcome = match (integrate, target.fork_point.as_deref()) {
            (Integrate::Merge, _) => {
                self.protect_ignored_paths(&after, false)?;
                let reference = &target.upstream.tracking_ref;
                let short = reference
                    .strip_prefix("refs/remotes/")
                    .or_else(|| reference.strip_prefix("refs/heads/"))
                    .unwrap_or(reference);
                let message = format!("Merge remote-tracking branch '{short}'");
                self.merge_upstream(&after, &message, cancel)
            }
            (Integrate::Rebase, Some(base)) => self.rebase(base, Some(&after), None),
            (Integrate::Rebase, None) => self.rebase(&after, None, None),
        };
        match outcome {
            SequenceOutcome::Completed { head } => Ok(UpdateOutcome::Integrated {
                head,
                before: target.before,
                after,
            }),
            SequenceOutcome::Stopped(sequence) => Ok(UpdateOutcome::Stopped(sequence)),
            SequenceOutcome::Failed(GitError::Dirty) => {
                let reason = self
                    .integration_block(integrate, cancel)?
                    .unwrap_or_else(|| BlockReason::LocalChanges(Vec::new()));
                Ok(UpdateOutcome::Blocked { reason })
            }
            SequenceOutcome::Failed(GitError::Process(ProcessError::Io(error)))
                if error.kind() == io::ErrorKind::Interrupted && cancel.is_cancelled() =>
            {
                Err(SyncError::Cancelled)
            }
            SequenceOutcome::Failed(error) => {
                if integrate == Integrate::Merge
                    && let GitError::Failed { stderr, .. } = &error
                    && let Some(reason) = self.merge_untracked_block(stderr)?
                {
                    return Ok(UpdateOutcome::Blocked { reason });
                }
                Err(error.into())
            }
        }
    }

    fn integration_block(
        &self,
        integrate: Integrate,
        cancel: &Cancel,
    ) -> Result<Option<BlockReason>, SyncError> {
        let status = self
            .status_for_cancellable(None, cancel)
            .map_err(|error| match error {
                GitError::Process(ProcessError::Io(error))
                    if error.kind() == io::ErrorKind::Interrupted && cancel.is_cancelled() =>
                {
                    SyncError::Cancelled
                }
                error => error.into(),
            })?;
        let mut tracked = Vec::new();
        let mut untracked = Vec::new();
        for entry in status.entries {
            match entry {
                Entry::Tracked { path, .. } | Entry::Conflicted { path, .. } => tracked.push(path),
                Entry::Untracked { path } => untracked.push(path),
            }
        }
        if !tracked.is_empty() {
            Ok(Some(BlockReason::LocalChanges(tracked)))
        } else if integrate == Integrate::Rebase && !untracked.is_empty() {
            Ok(Some(BlockReason::Untracked(untracked)))
        } else {
            Ok(None)
        }
    }

    fn merge_untracked_block(&self, stderr: &str) -> Result<Option<BlockReason>, GitError> {
        const OVERWRITTEN: &str =
            "error: The following untracked working tree files would be overwritten by merge:\n";
        const LOST: &str =
            "error: Updating the following directories would lose untracked files in them:\n";
        let Some((diagnostic, _)) =
            stderr.split_once("\nPlease move or remove them before you merge.")
        else {
            return Ok(None);
        };
        if !diagnostic.contains(OVERWRITTEN) && !diagnostic.contains(LOST) {
            return Ok(None);
        }
        // Match Git's diagnostic against the actual untracked paths, including
        // files inside a directory that Git would have to replace.
        let diagnostic = format!("\n{diagnostic}\n");
        let paths: Vec<_> = self
            .status_for(None)?
            .entries
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Untracked { path }
                    if path.ancestors().any(|candidate| {
                        diagnostic.contains(&format!("\n\t{}\n", candidate.to_string_lossy()))
                    }) =>
                {
                    Some(path)
                }
                _ => None,
            })
            .collect();
        Ok((!paths.is_empty()).then_some(BlockReason::Untracked(paths)))
    }
}

fn push_args(
    remote: &str,
    source: &str,
    destination: &str,
    set_upstream: bool,
    lease: Option<&str>,
    tags: Tags,
) -> Vec<OsString> {
    let mut args = ["push", "--porcelain", "--progress"]
        .map(OsString::from)
        .to_vec();
    if set_upstream {
        args.push("-u".into());
    }
    if let Some(oid) = lease {
        args.push(format!("--force-with-lease={destination}:{oid}").into());
    }
    args.push(
        match tags {
            Tags::None => "--no-follow-tags",
            Tags::All => "--tags",
            Tags::CurrentBranch => "--follow-tags",
        }
        .into(),
    );
    args.extend([remote.into(), format!("{source}:{destination}").into()]);
    args
}

fn tracking_destination(refspec: &str, branch_ref: &str) -> Option<String> {
    let refspec = refspec.strip_prefix('+').unwrap_or(refspec);
    let (source, tracking) = refspec.split_once(':')?;
    if tracking.is_empty() {
        return None;
    }
    if let Some((prefix, suffix)) = source.split_once('*') {
        let matched = branch_ref.strip_prefix(prefix)?.strip_suffix(suffix)?;
        Some(tracking.replace('*', matched))
    } else {
        (source == branch_ref).then(|| tracking.to_owned())
    }
}

fn parse_push(output: &str) -> Vec<PushedRef> {
    output.lines().filter_map(parse_push_line).collect()
}

fn parse_push_line(line: &str) -> Option<PushedRef> {
    let mut fields = line.split('\t');
    let (flag, refs, text) = (fields.next()?, fields.next()?, fields.next()?);
    if flag.chars().count() != 1 || fields.next().is_some() {
        return None;
    }
    let (source, destination) = refs.split_once(':')?;
    let status = match flag {
        " " => RefStatus::FastForward,
        "+" => RefStatus::Forced,
        "*" => RefStatus::New,
        "-" => RefStatus::Deleted,
        "=" => RefStatus::UpToDate,
        "!" => parse_push_rejection(text),
        _ => RefStatus::Rejected(Reject::Other(redact(line))),
    };
    Some(PushedRef {
        source: (!source.is_empty()).then(|| redact(source)),
        destination: redact(destination),
        status,
    })
}

fn parse_push_rejection(text: &str) -> RefStatus {
    if let Some(reason) = text
        .strip_prefix("[remote rejected] (")
        .and_then(|reason| reason.strip_suffix(')'))
    {
        return RefStatus::RemoteRejected(redact(reason));
    }
    RefStatus::Rejected(match text.rsplit_once(" (").map(|(_, reason)| reason) {
        Some("non-fast-forward)") => Reject::NonFastForward { fetch_first: false },
        Some("fetch first)") => Reject::NonFastForward { fetch_first: true },
        Some("stale info)") => Reject::StaleLease,
        Some("already exists)") => Reject::AlreadyExists,
        _ => Reject::Other(redact(text)),
    })
}

fn read_result(output: Collected) -> Result<String, GitError> {
    if output.code != Some(0) {
        return Err(GitError::Failed {
            code: output.code,
            stderr: redact(&String::from_utf8_lossy(&output.stderr)),
        });
    }
    String::from_utf8(output.stdout).map_err(|error| GitError::Parse(error.to_string()))
}

pub(crate) struct Streamed {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Repository {
    pub(crate) fn run_streamed(
        &self,
        remote: &str,
        args: &[OsString],
        progress: &mut dyn FnMut(Progress),
        cancel: &Cancel,
    ) -> Result<Streamed, SyncError> {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        drain(self.git.stream(args, &[])?, remote, progress, cancel)
    }
}

pub(crate) fn drain(
    running: Running,
    remote: &str,
    progress: &mut dyn FnMut(Progress),
    cancel: &Cancel,
) -> Result<Streamed, SyncError> {
    let killer = running.killer();
    let _registration = cancel.register(killer.clone());
    let mut stdout = Vec::new();
    let mut output_limit = false;
    let mut lines = Lines::default();
    let mut stderr = VecDeque::<String>::new();
    let mut stderr_bytes = 0;
    let mut unsafe_directory = false;
    let mut emit = |line: &str| {
        unsafe_directory |= line.contains("detected dubious ownership");
        stderr_bytes += line.len() + 1;
        while stderr_bytes > STDERR_BYTES {
            stderr_bytes -= stderr.pop_front().expect("one line fits in the tail").len();
        }
        stderr.push_back(format!("{line}\n"));
        if let Some(event) = parse(remote, line) {
            progress(event);
        }
    };
    let code = loop {
        match running.events().recv() {
            Ok(Event::Stdout(chunk)) if !output_limit => {
                if stdout.len() + chunk.len() > STDOUT_BYTES {
                    output_limit = true;
                    killer.kill();
                } else {
                    stdout.extend(chunk);
                }
            }
            Ok(Event::Stdout(_)) => {}
            Ok(Event::Stderr(chunk)) => lines.push(&chunk, &mut emit),
            Ok(Event::Exited(ExitStatus::Code(code))) => break Some(code),
            Ok(Event::Exited(ExitStatus::Signal(_))) => break None,
            Err(error) => {
                return Err(GitError::Process(ProcessError::Io(io::Error::other(error))).into());
            }
        }
    };
    lines.finish(&mut emit);
    if cancel.is_cancelled() {
        return Err(SyncError::Cancelled);
    }
    if output_limit {
        return Err(GitError::Process(ProcessError::OutputLimit(Stream::Stdout)).into());
    }
    if code != Some(0) && unsafe_directory {
        return Err(GitError::UnsafeDirectory.into());
    }
    Ok(Streamed {
        code,
        stdout,
        stderr: stderr.into_iter().collect(),
    })
}

pub(crate) fn failure(remote: &str, output: &Streamed) -> SyncError {
    if AUTH_MARKERS
        .iter()
        .any(|marker| output.stderr.contains(marker))
    {
        SyncError::AuthRequired {
            remote: redact(remote),
        }
    } else {
        GitError::Failed {
            code: output.code,
            stderr: output.stderr.clone(),
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs, thread,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::{
        lock_hook_fixture,
        test_support::{Fixture, SleepingHook},
    };

    #[test]
    fn push_args_only_force_the_destination_with_an_explicit_lease() {
        let source = "refs/heads/local";
        let destination = "refs/heads/remote";
        let oid = "0123456789012345678901234567890123456789";
        for set_upstream in [false, true] {
            for lease in [None, Some(""), Some(oid)] {
                for tags in [Tags::None, Tags::All, Tags::CurrentBranch] {
                    let args = push_args("origin", source, destination, set_upstream, lease, tags);
                    let force_flags = args
                        .iter()
                        .filter(|arg| arg.to_str().unwrap().starts_with("--force"))
                        .cloned()
                        .collect::<Vec<_>>();
                    assert_eq!(
                        force_flags,
                        lease
                            .map(|oid| OsString::from(format!(
                                "--force-with-lease={destination}:{oid}"
                            )))
                            .into_iter()
                            .collect::<Vec<_>>(),
                    );
                    assert_eq!(args.iter().any(|arg| arg == "-u"), set_upstream);
                    assert_eq!(
                        args.last(),
                        Some(&OsString::from(format!("{source}:{destination}")))
                    );
                }
            }
        }
    }

    #[test]
    fn parses_only_push_status_records_and_redacts_their_diagnostics() {
        let refs = parse_push(concat!(
            "To https://user:SECRET@host/repo\n",
            "*\trefs/heads/main:refs/heads/main\t[new branch]\n",
            "branch 'main' set up to track 'origin/main'.\n",
            "-\t:refs/heads/dead\t[deleted]\n",
            "!\trefs/tags/v1:refs/tags/v1\t[rejected] (already exists)\n",
            "!\trefs/heads/main:refs/heads/main\t[remote rejected] (policy at https://u:SECRET@h/r)\n",
            "?\trefs/heads/main:refs/heads/main\tsee https://u:SECRET@h/r\n",
            "!\trefs/heads/main:refs/heads/main\tunknown https://u:SECRET@h/r\n",
            "*\trefs/heads/main:refs/heads/main\t[new branch]\textra\n",
            "Done\n",
        ));
        assert_eq!(refs.len(), 6);
        assert_eq!(refs[0].status, RefStatus::New);
        assert_eq!(refs[1].source, None);
        assert_eq!(refs[1].status, RefStatus::Deleted);
        assert_eq!(refs[2].status, RefStatus::Rejected(Reject::AlreadyExists));
        assert_eq!(
            refs[3].status,
            RefStatus::RemoteRejected("policy at https://***@h/r".into()),
        );
        for entry in &refs[4..] {
            assert!(matches!(
                &entry.status,
                RefStatus::Rejected(Reject::Other(_))
            ));
        }
        assert!(!format!("{refs:?}").contains("SECRET"));
    }

    #[test]
    fn checked_remote_refuses_options_transports_and_unconfigured_names() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        for (input, expected) in [
            ("-x", "-x"),
            ("file:///tmp/r", "file:///tmp/r"),
            ("a/b", "a/b"),
            ("unknown", "unknown"),
            ("https://u:SECRET@h/r", "https://***@h/r"),
            ("ext::helper", "ext::helper"),
        ] {
            let error = repo.checked_remote(input).unwrap_err();
            assert!(matches!(&error, SyncError::UnknownRemote(name) if name == expected));
            assert!(!format!("{error} {error:?}").contains("SECRET"));
        }
    }

    #[test]
    fn streams_progress_lines_from_stderr() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let mut progress = Vec::new();
        let args = [
            "-c",
            r"alias.emit=!printf 'remote: Counting objects: 25%% (1/4)\rremote: Counting objects: 100%% (4/4), done.\nremote: Ready\n' >&2; printf result",
            "emit",
        ].map(OsString::from);
        let output = repo
            .run_streamed(
                "origin",
                &args,
                &mut |event| progress.push(event),
                &Cancel::new(),
            )
            .unwrap();
        assert_eq!(output.code, Some(0));
        assert_eq!(output.stdout, b"result");
        assert_eq!(
            progress,
            [
                Progress::Phase {
                    remote: "origin".into(),
                    phase: "Counting objects".into(),
                    current: 1,
                    total: Some(4),
                    done: false
                },
                Progress::Phase {
                    remote: "origin".into(),
                    phase: "Counting objects".into(),
                    current: 4,
                    total: Some(4),
                    done: true
                },
                Progress::Message {
                    remote: "origin".into(),
                    text: "remote: Ready".into()
                },
            ]
        );
    }

    #[test]
    fn cancel_kills_the_held_child() {
        let _lock = lock_hook_fixture();
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let hook = SleepingHook::install(&fixture, "pre-commit", "");
        let cancel = Cancel::new();
        let result = thread::scope(|scope| {
            let work = scope.spawn(|| {
                repo.run_streamed(
                    "origin",
                    &["commit", "--allow-empty", "-m", "x"].map(OsString::from),
                    &mut |_| {},
                    &cancel,
                )
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while !hook.has_started() && !work.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            cancel.cancel();
            work.join().unwrap()
        });
        hook.assert_gone();
        assert!(matches!(result, Err(SyncError::Cancelled)));
        assert!(!fixture.root.join(".git/index.lock").exists());
    }

    #[test]
    fn cancelled_token_spawns_nothing() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        fs::remove_file(&fixture.marker).unwrap();
        let cancel = Cancel::new();
        cancel.cancel();
        let args = ["version"].map(OsString::from);
        assert!(matches!(
            repo.run_streamed("origin", &args, &mut |_| {}, &cancel),
            Err(SyncError::Cancelled)
        ));
        assert!(!fixture.marker.exists());
    }

    #[test]
    fn untrusted_project_is_refused_before_spawn() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        fs::remove_file(&fixture.marker).unwrap();
        fs::remove_file(fixture.settings.join("trust.json")).unwrap();
        let args = ["version"].map(OsString::from);
        assert!(matches!(
            repo.run_streamed("origin", &args, &mut |_| {}, &Cancel::new()),
            Err(SyncError::Git(GitError::Untrusted))
        ));
        assert!(!fixture.marker.exists());
    }

    #[test]
    fn detects_git_ownership_rejection() {
        let fixture = Fixture::new();
        let mut repo = fixture.open(&fixture.root);
        repo.git
            .extra_env
            .push(("GIT_TEST_ASSUME_DIFFERENT_OWNER".into(), "1".into()));
        assert!(matches!(
            repo.run_streamed(
                "origin",
                &["status"].map(OsString::from),
                &mut |_| {},
                &Cancel::new()
            ),
            Err(SyncError::Git(GitError::UnsafeDirectory))
        ));
    }

    #[test]
    fn classifies_authentication_failures() {
        for marker in [
            "terminal prompts disabled",
            "could not read Username",
            "could not read Password",
            "Authentication failed",
            "Permission denied (publickey",
            "Host key verification failed",
            "returned error: 401",
            "returned error: 403",
            "does not appear to be a git repository",
            "returned error: 404",
        ] {
            let output = Streamed {
                code: Some(128),
                stdout: Vec::new(),
                stderr: format!("fatal: https://user:SECRET@host/repo: {marker}"),
            };
            let error = failure("origin", &output);
            if matches!(
                marker,
                "does not appear to be a git repository" | "returned error: 404"
            ) {
                assert!(matches!(
                    error,
                    SyncError::Git(GitError::Failed {
                        code: Some(128),
                        ..
                    })
                ));
            } else {
                assert!(matches!(&error, SyncError::AuthRequired { remote } if remote == "origin"));
            }
            assert!(!format!("{error} {error:?}").contains("SECRET"));
        }
    }

    #[test]
    fn stderr_tail_starts_with_a_complete_redacted_line() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let mut progress = Vec::new();
        let line = format!("{} 'https://user:SECRET@host/repo'", "x".repeat(1000));
        let args = [
            "-c",
            &format!("alias.emit=!i=0; while test \"$i\" -lt 70; do printf '%s\n' \"$i {line}\" >&2; i=$((i+1)); done; exit 128"),
            "emit",
        ].map(OsString::from);
        let output = repo
            .run_streamed(
                "origin",
                &args,
                &mut |event| progress.push(event),
                &Cancel::new(),
            )
            .unwrap();
        let line = redact(&line);
        let recent = (0..70)
            .rev()
            .map(|i| format!("{i} {line}\n"))
            .take(STDERR_BYTES / (line.len() + 4))
            .collect::<Vec<_>>();
        assert_eq!(output.stderr, recent.into_iter().rev().collect::<String>());
        assert_eq!(progress.len(), 70);
        assert!(!format!("{progress:?}").contains("SECRET"));
        assert!(!format!("{:?}", failure("origin", &output)).contains("SECRET"));
    }

    #[test]
    fn caps_stdout_and_reaps_the_command() {
        let fixture = Fixture::new();
        let repo = fixture.open(&fixture.root);
        let args = [
            "-c",
            "alias.flood=!exec /usr/bin/head -c 1048577 /dev/zero",
            "flood",
        ]
        .map(OsString::from);
        assert!(matches!(
            repo.run_streamed("origin", &args, &mut |_| {}, &Cancel::new()),
            Err(SyncError::Git(GitError::Process(
                ProcessError::OutputLimit(Stream::Stdout)
            )))
        ));
    }
}
