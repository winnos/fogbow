//! Branch labels and popup rows shared by the toolbar, picker and keyboard.

use tempest_git::{Branch, RemoteBranch};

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
        };
        Item {
            text,
            enabled: !matches!(
                self,
                Self::Heading(_) | Self::Checkout(Target::Local(Branch { current: true, .. }))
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
}

impl BranchSession {
    pub fn new(page: Page, catalog: Option<Catalog>) -> Self {
        let mut session = Self {
            page,
            catalog,
            rows: Vec::new(),
            requested: None,
        };
        session.rows = session.rows();
        session
    }

    fn rows(&self) -> Vec<Row> {
        match &self.page {
            Page::Branches => {
                let mut rows = vec![Row::NewBranch(None)];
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
