//! Branch labels and popup rows shared by the toolbar, picker and keyboard.

use tempest_git::{
    BlockReason, Branch, PushReport, RefStatus, Reject, RemoteBranch, RemoteFetch, SyncError,
    UpdateOutcome,
};

use super::{
    git::{Off, Repo, Token},
    popup::{Item, Popup},
};

pub const FOLDER_UNTRUSTED: &str = "Git off — folder not trusted";
pub const REPOSITORY_UNTRUSTED: &str = "Git off — repository not trusted";

pub fn widget_label(repo: &Repo) -> Option<String> {
    let text = match repo {
        Repo::Ready(ready) => match (&ready.head.branch, &ready.head.oid) {
            (Some(name), Some(_)) => return Some(name.clone()),
            (Some(name), None) => return Some(format!("{name} (no commits)")),
            (None, Some(oid)) => return Some(format!("{} (detached)", short_oid(oid))),
            (None, None) => return None,
        },
        Repo::Off(Off::Untrusted) => FOLDER_UNTRUSTED,
        Repo::Off(Off::UntrustedWorktree(_)) => REPOSITORY_UNTRUSTED,
        Repo::Off(Off::GitNotFound) => "Git not found",
        Repo::Off(Off::NoRepository | Off::Failed(_)) | Repo::Opening => return None,
    };
    Some(text.into())
}

pub fn short_oid(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Target {
    Local(Branch),
    Remote(RemoteBranch),
}

impl Target {
    pub fn label(&self) -> String {
        match self {
            Self::Local(branch) => branch.name.clone(),
            Self::Remote(branch) => format!("{}/{}", branch.remote, branch.name),
        }
    }

    pub fn reference(&self) -> String {
        let namespace = match self {
            Self::Local(_) => "heads",
            Self::Remote(_) => "remotes",
        };
        format!("refs/{namespace}/{}", self.label())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Page {
    Branches,
    Actions(Target),
    Name(Option<Target>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Row {
    Heading(&'static str),
    Branch(Target),
    Checkout(Target),
    NewBranch(Option<Target>),
    Delete(Branch),
    Sync(SyncOperation, bool),
    Cancel(SyncOperation),
}

impl Row {
    fn item(&self) -> Item {
        let text = match self {
            Self::Heading(title) => (*title).into(),
            Self::Branch(branch) => branch.label(),
            Self::Checkout(_) => "Checkout".into(),
            Self::NewBranch(None) => "New Branch…".into(),
            Self::NewBranch(Some(branch)) => format!("New Branch from '{}'…", branch.label()),
            Self::Delete(_) => "Delete".into(),
            Self::Sync(operation, _) => operation.title().into(),
            Self::Cancel(operation) => format!("Cancel {}", operation.title()),
        };
        Item {
            text,
            enabled: !matches!(
                self,
                Self::Heading(_)
                    | Self::Checkout(Target::Local(Branch { current: true, .. }))
                    | Self::Sync(_, false)
            ),
        }
    }
}

#[derive(Clone, Default)]
pub struct Catalog {
    pub local: Vec<Branch>,
    pub remote: Vec<RemoteBranch>,
}

pub struct BranchSession {
    pub page: Page,
    pub catalog: Option<Catalog>,
    pub rows: Vec<Row>,
    pub requested: Option<Token>,
    sync: Option<SyncOperation>,
}

impl BranchSession {
    pub fn new(page: Page, catalog: Option<Catalog>) -> Self {
        let mut session = Self {
            page,
            catalog,
            rows: Vec::new(),
            requested: None,
            sync: None,
        };
        session.rows = session.rows();
        session
    }

    fn rows(&self) -> Vec<Row> {
        match &self.page {
            Page::Branches => {
                let mut rows = Vec::new();
                rows.extend(self.sync.map(Row::Cancel));
                rows.push(Row::NewBranch(None));
                rows.extend(
                    [
                        SyncOperation::Update,
                        SyncOperation::Push,
                        SyncOperation::Fetch,
                    ]
                    .into_iter()
                    .map(|operation| Row::Sync(operation, self.sync.is_none())),
                );
                if let Some(catalog) = &self.catalog {
                    if !catalog.local.is_empty() {
                        rows.push(Row::Heading("Local"));
                        rows.extend(
                            catalog
                                .local
                                .iter()
                                .cloned()
                                .map(|b| Row::Branch(Target::Local(b))),
                        );
                    }
                    if !catalog.remote.is_empty() {
                        rows.push(Row::Heading("Remote"));
                        rows.extend(
                            catalog
                                .remote
                                .iter()
                                .cloned()
                                .map(|b| Row::Branch(Target::Remote(b))),
                        );
                    }
                }
                rows
            }
            Page::Actions(target) => {
                let mut rows = vec![
                    Row::Checkout(target.clone()),
                    Row::NewBranch(Some(target.clone())),
                ];
                if let Target::Local(branch) = target
                    && !branch.current
                {
                    rows.push(Row::Delete(branch.clone()));
                }
                rows
            }
            Page::Name(_) => Vec::new(),
        }
    }

    pub fn items(&self) -> Vec<Item> {
        self.rows.iter().map(Row::item).collect()
    }

    pub fn set_catalog(&mut self, popup: &mut Popup, catalog: Catalog) {
        self.catalog = Some(catalog);
        self.refresh_rows(popup);
    }

    pub fn set_sync(&mut self, popup: &mut Popup, sync: Option<SyncOperation>) {
        if self.sync != sync {
            self.sync = sync;
            self.refresh_rows(popup);
        }
    }

    fn refresh_rows(&mut self, popup: &mut Popup) {
        let rows = self.rows();
        if self.rows != rows {
            self.rows = rows;
            popup.set_items(self.items());
            self.hide_headings(popup);
        }
    }

    pub fn filter(&self, popup: &mut Popup, query: &str) {
        if popup.query() != query {
            popup.filter(query);
            self.hide_headings(popup);
        }
    }

    fn hide_headings(&self, popup: &mut Popup) {
        if !popup.query().is_empty() {
            popup.set_ranked(
                &popup.query().to_owned(),
                popup
                    .filtered
                    .iter()
                    .filter(|m| !matches!(self.rows[m.index], Row::Heading(_)))
                    .cloned()
                    .collect(),
            );
        }
    }

    pub fn name_message(&self, name: &str) -> Option<&'static str> {
        if name.is_empty() {
            return Some("Enter a name for the new branch");
        }
        if name.starts_with('-') || name == "HEAD" {
            return Some("Git reserves this branch name");
        }
        if name.bytes().any(|byte| byte <= b' ' || byte == 127) {
            return Some("Branch names cannot contain spaces or control characters");
        }
        if name.contains("..")
            || name.contains("@{")
            || name.ends_with('.')
            || name
                .split('/')
                .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
            || name.bytes().any(|byte| b"~^:?*[\\".contains(&byte))
        {
            return Some("Enter a valid Git branch name");
        }
        if self.catalog.as_ref().is_some_and(|catalog| {
            catalog.local.iter().any(|branch| {
                branch.name == name
                    || branch
                        .name
                        .strip_prefix(name)
                        .is_some_and(|rest| rest.starts_with('/'))
                    || name
                        .strip_prefix(&branch.name)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
        }) {
            return Some("A branch with this name or prefix already exists");
        }
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SyncOperation {
    Fetch,
    Update,
    Push,
    Pull,
}

impl SyncOperation {
    pub fn title(self) -> &'static str {
        match self {
            Self::Fetch => "Fetch",
            Self::Update => "Update Project",
            Self::Push => "Push",
            Self::Pull => "Pull",
        }
    }

    pub fn integrates_worktree(self) -> bool {
        matches!(self, Self::Update | Self::Pull)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextStep {
    UpdateProject,
    ResolveConflicts,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Feedback {
    Status(String),
    Dialog {
        title: String,
        body: String,
        next: Option<NextStep>,
    },
}

impl Feedback {
    pub fn fetched(remotes: Vec<RemoteFetch>) -> Self {
        for RemoteFetch { remote, error } in remotes {
            if let Some(error) = error {
                return Self::error(SyncOperation::Fetch, error, Some(&remote));
            }
        }
        Self::Status("Fetch complete".into())
    }

    pub fn updated(outcome: UpdateOutcome) -> Self {
        match outcome {
            UpdateOutcome::UpToDate => Self::Status("Already up to date".into()),
            UpdateOutcome::Integrated { .. } => Self::Status("Project updated".into()),
            UpdateOutcome::Stopped(_) => Self::Dialog {
                title: "Update stopped".into(),
                body: "Git stopped the merge with conflicts. Resolve the conflicted files to continue.".into(),
                next: Some(NextStep::ResolveConflicts),
            },
            UpdateOutcome::Blocked { reason } => {
                let (message, paths) = match reason {
                    BlockReason::LocalChanges(paths) => ("Updating would overwrite local changes", paths),
                    BlockReason::Untracked(paths) => ("Updating would overwrite untracked files", paths),
                };
                let paths = paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n");
                Self::Dialog {
                    title: "Update blocked".into(),
                    body: format!("{message}. Move or commit the affected changes and try again.\n\n{paths}"),
                    next: None,
                }
            }
            UpdateOutcome::FetchFailed { remote, error } => Self::error(SyncOperation::Update, error, Some(&remote)),
        }
    }

    pub fn pushed(report: PushReport) -> Self {
        let rejection = report
            .refs
            .iter()
            .find_map(|reference| match &reference.status {
                RefStatus::Rejected(reason) => Some(match reason {
                    Reject::NonFastForward { .. } => {
                        "The remote branch has commits that are missing locally."
                    }
                    Reject::StaleLease => "The remote branch moved after its last fetch.",
                    Reject::NotIntegrated => "The remote branch tip has not been integrated.",
                    Reject::AlreadyExists => "The remote reference already exists.",
                    Reject::Other(reason) => reason,
                }),
                RefStatus::RemoteRejected(reason) => Some(reason),
                _ => None,
            });
        if let Some(reason) = rejection {
            return Self::Dialog {
                title: "Push rejected".into(),
                body: format!("{} rejected the push. {reason}", report.remote),
                next: Some(NextStep::UpdateProject),
            };
        }
        if report
            .refs
            .iter()
            .all(|reference| reference.status == RefStatus::UpToDate)
        {
            return Self::Status(format!("{} is up to date", report.remote));
        }
        Self::Status(format!("Pushed to {}", report.remote))
    }

    pub fn error(operation: SyncOperation, error: SyncError, remote: Option<&str>) -> Self {
        let message = match error {
            SyncError::Cancelled => {
                return Self::Status(format!("{} cancelled", operation.title()));
            }
            SyncError::AuthRequired { remote } => {
                return Self::Dialog {
                    title: "Git credentials required".into(),
                    body: format!(
                        "Git needs credentials for {remote}. Set up a credential helper or SSH key and retry."
                    ),
                    next: None,
                };
            }
            error => error.to_string(),
        };
        Self::Dialog {
            title: format!("{} failed", operation.title()),
            body: remote.map_or_else(
                || message.clone(),
                |remote| format!("Could not fetch from {remote}.\n\n{message}"),
            ),
            next: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempest_git::{GitError, PushedRef, Sequence};

    fn push(status: RefStatus) -> PushReport {
        PushReport {
            remote: "origin".into(),
            branch: "main".into(),
            refs: vec![PushedRef {
                source: Some("refs/heads/main".into()),
                destination: "refs/heads/main".into(),
                status,
            }],
            upstream_set: false,
        }
    }

    #[test]
    fn successful_updates_and_pushes_show_status() {
        for (feedback, expected) in [
            (
                Feedback::updated(UpdateOutcome::UpToDate),
                "Already up to date",
            ),
            (
                Feedback::updated(UpdateOutcome::Integrated {
                    head: "head".into(),
                    before: Some("before".into()),
                    after: "after".into(),
                }),
                "Project updated",
            ),
            (
                Feedback::pushed(push(RefStatus::FastForward)),
                "Pushed to origin",
            ),
            (Feedback::pushed(push(RefStatus::New)), "Pushed to origin"),
            (
                Feedback::pushed(push(RefStatus::UpToDate)),
                "origin is up to date",
            ),
        ] {
            assert_eq!(feedback, Feedback::Status(expected.into()));
        }
    }

    #[test]
    fn every_push_rejection_offers_update() {
        for status in [
            RefStatus::Rejected(Reject::NonFastForward { fetch_first: true }),
            RefStatus::Rejected(Reject::StaleLease),
            RefStatus::Rejected(Reject::NotIntegrated),
            RefStatus::Rejected(Reject::AlreadyExists),
            RefStatus::Rejected(Reject::Other("other rejection".into())),
            RefStatus::RemoteRejected("hook declined".into()),
        ] {
            assert!(matches!(
                Feedback::pushed(push(status)),
                Feedback::Dialog {
                    next: Some(NextStep::UpdateProject),
                    ..
                }
            ));
        }
    }

    #[test]
    fn blocked_updates_list_every_path() {
        for reason in [
            BlockReason::LocalChanges(vec!["first.ts".into(), "second.ts".into()]),
            BlockReason::Untracked(vec!["first.ts".into(), "second.ts".into()]),
        ] {
            assert!(
                matches!(Feedback::updated(UpdateOutcome::Blocked { reason }), Feedback::Dialog {
                body, next: None, ..
            } if body.ends_with("first.ts\nsecond.ts"))
            );
        }
    }

    #[test]
    fn a_stopped_update_offers_resolving_conflicts() {
        assert!(matches!(
            Feedback::updated(UpdateOutcome::Stopped(Sequence::Unreadable)),
            Feedback::Dialog {
                next: Some(NextStep::ResolveConflicts),
                ..
            }
        ));
    }

    #[test]
    fn fetch_failures_name_the_remote_and_diagnostic() {
        let git_error = || {
            SyncError::from(GitError::Failed {
                code: Some(1),
                stderr: "fatal: no such repository".into(),
            })
        };
        let update = Feedback::updated(UpdateOutcome::FetchFailed {
            remote: "origin".into(),
            error: git_error(),
        });
        let fetch = Feedback::fetched(vec![RemoteFetch {
            remote: "origin".into(),
            error: Some(git_error()),
        }]);
        for failure in [update, fetch] {
            assert!(matches!(failure, Feedback::Dialog { body, next: None, .. }
                if body.contains("origin") && body.contains("fatal: no such repository")));
        }
    }

    #[test]
    fn sync_errors_display_the_typed_reason() {
        for error in [
            SyncError::Git(GitError::TimedOut),
            SyncError::NoUpstream,
            SyncError::DetachedHead,
            SyncError::UnknownRemote("other".into()),
        ] {
            let expected = error.to_string();
            assert!(matches!(Feedback::error(SyncOperation::Push, error, None),
                Feedback::Dialog { body, next: None, .. } if body == expected));
        }
    }

    #[test]
    fn authentication_errors_name_gits_credential_options() {
        assert!(
            matches!(Feedback::error(SyncOperation::Fetch, SyncError::AuthRequired { remote: "origin".into() }, None), Feedback::Dialog {
            body, next: None, ..
        } if body.contains("origin") && body.contains("credential helper or SSH key"))
        );
    }

    #[test]
    fn cancellation_names_the_operation() {
        for operation in [
            SyncOperation::Fetch,
            SyncOperation::Update,
            SyncOperation::Push,
        ] {
            assert_eq!(
                Feedback::error(operation, SyncError::Cancelled, None),
                Feedback::Status(format!("{} cancelled", operation.title())),
            );
        }
    }
}
