use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use tempest_git::{Entry, GitError, Head, Progress, Sequence};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Off {
    NoRepository,
    Untrusted,
    UntrustedWorktree(PathBuf),
    GitNotFound,
    Failed(String),
}

impl From<GitError> for Off {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Untrusted => Self::Untrusted,
            GitError::UntrustedWorktree(worktree) => Self::UntrustedWorktree(worktree),
            GitError::GitNotFound => Self::GitNotFound,
            error => Self::Failed(error.to_string()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Repo {
    Off(Off),
    Opening,
    Ready(Ready),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Ready {
    pub worktree: PathBuf,
    pub head: Head,
    pub entries: Vec<Entry>,
    pub sequence: Sequence,
}

/// Changed status paths are stored relative to the Git worktree.
pub fn changed_files(repo: &Ready, project_root: &Path) -> HashSet<PathBuf> {
    let Ok(prefix) = project_root.strip_prefix(&repo.worktree) else {
        return HashSet::new();
    };
    let normalized_prefix = nfc_path(prefix);
    repo.entries
        .iter()
        .filter_map(|entry| {
            let path = match entry {
                Entry::Tracked { path, .. }
                | Entry::Untracked { path }
                | Entry::Conflicted { path, .. } => path,
            };
            nfc_path(path)
                .strip_prefix(&normalized_prefix)
                .or_else(|_| path.strip_prefix(prefix))
                .ok()
                .map(Path::to_owned)
        })
        .collect()
}

fn nfc_path(path: &Path) -> Cow<'_, Path> {
    match path.to_str() {
        Some(path) if !path.is_ascii() => Cow::Owned(PathBuf::from(path.nfc().collect::<String>())),
        _ => Cow::Borrowed(path),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Activity {
    pub title: String,
    pub remote: Option<String>,
    pub phase: Option<String>,
    pub percent: Option<u8>,
    pub cancellable: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Token(u64);

pub struct GitState {
    pub repo: Repo,
    pub activity: Option<Activity>,
    pub result_line: Option<String>,
    generation: u64,
    latest_progress: HashMap<String, Progress>,
}

impl Default for GitState {
    fn default() -> Self {
        Self {
            repo: Repo::Off(Off::NoRepository),
            activity: None,
            result_line: None,
            generation: 0,
            latest_progress: HashMap::new(),
        }
    }
}

impl GitState {
    pub fn begin_read(&self) -> Token {
        Token(self.generation)
    }

    pub fn accept(&self, token: Token) -> bool {
        token.0 == self.generation
    }

    pub fn start_write(&mut self, title: String, cancellable: bool) {
        self.activity = Some(Activity {
            title,
            remote: None,
            phase: None,
            percent: None,
            cancellable,
        });
        self.result_line = None;
        self.latest_progress.clear();
    }

    pub fn write_finished(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.activity = None;
        self.latest_progress.clear();
    }

    pub fn progress(&mut self, event: Progress) {
        let Some(activity) = &mut self.activity else {
            return;
        };
        match &event {
            Progress::Phase {
                remote,
                phase,
                current,
                total,
                done,
            } => {
                activity.remote = Some(remote.clone());
                activity.phase = Some(phase.clone());
                activity.percent = if *done {
                    Some(100)
                } else {
                    total.filter(|&total| total != 0).map(|total| {
                        (u128::from((*current).min(total)) * 100 / u128::from(total)) as u8
                    })
                };
                self.latest_progress.insert(remote.clone(), event);
            }
            Progress::Message { remote, text } => {
                activity.remote = Some(remote.clone());
                activity.phase = Some(text.clone());
                activity.percent = None;
                self.latest_progress.insert(remote.clone(), event);
            }
        }
    }

    pub fn entry_for(&self, relative: &Path) -> Option<&Entry> {
        let Repo::Ready(ready) = &self.repo else {
            return None;
        };
        ready.entries.iter().find(|entry| match entry {
            Entry::Tracked { path, .. }
            | Entry::Untracked { path }
            | Entry::Conflicted { path, .. } => path == relative,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_with_entries(entries: Vec<Entry>) -> Ready {
        Ready {
            worktree: "/repo".into(),
            head: Head {
                branch: None,
                oid: None,
            },
            entries,
            sequence: Sequence::None,
        }
    }

    #[test]
    fn changed_files_strips_the_project_prefix_and_uses_rename_destinations() {
        let repo = ready_with_entries(vec![
            Entry::Tracked {
                path: "pkg/new.ts".into(),
                orig_path: Some("pkg/old.ts".into()),
                index: tempest_git::Change::Renamed,
                worktree: tempest_git::Change::Unmodified,
            },
            Entry::Untracked {
                path: "pkg/src/draft.ts".into(),
            },
            Entry::Conflicted {
                path: "pkg/conflict.ts".into(),
                kind: tempest_git::ConflictKind::BothModified,
                stages: [None, None, None],
            },
        ]);
        assert_eq!(
            changed_files(&repo, Path::new("/repo/pkg")),
            HashSet::from(["new.ts".into(), "src/draft.ts".into(), "conflict.ts".into()]),
        );
    }

    #[test]
    fn changed_files_skips_entries_outside_the_project() {
        let repo = ready_with_entries(vec![
            Entry::Untracked {
                path: "other/outside.ts".into(),
            },
            Entry::Untracked {
                path: "pkg-extra/outside.ts".into(),
            },
            Entry::Untracked {
                path: "pkg/inside.ts".into(),
            },
        ]);
        assert_eq!(
            changed_files(&repo, Path::new("/repo/pkg")),
            HashSet::from(["inside.ts".into()]),
        );
        assert!(changed_files(&repo, Path::new("/other")).is_empty());
    }

    #[test]
    fn a_read_older_than_the_last_write_is_rejected() {
        let mut state = GitState::default();
        let before = state.begin_read();
        assert!(state.accept(before));
        state.write_finished();
        assert!(!state.accept(before));
        assert!(state.accept(state.begin_read()));
    }

    #[test]
    fn progress_keeps_the_latest_event_per_remote() {
        let mut state = GitState::default();
        state.start_write("Fetch".into(), true);
        let event = |remote: &str, current| Progress::Phase {
            remote: remote.into(),
            phase: "Receiving objects".into(),
            current,
            total: Some(4),
            done: false,
        };
        state.progress(event("origin", 1));
        state.progress(event("fork", 3));
        state.progress(event("origin", 2));
        assert_eq!(state.latest_progress.len(), 2);
        assert_eq!(state.latest_progress["origin"], event("origin", 2));
        assert_eq!(state.latest_progress["fork"], event("fork", 3));
        let activity = state.activity.unwrap();
        assert_eq!(activity.remote.as_deref(), Some("origin"));
        assert_eq!(activity.percent, Some(50));
    }

    #[test]
    fn entry_lookup_uses_worktree_relative_paths() {
        let changed = Entry::Untracked {
            path: "packages/app/new.txt".into(),
        };
        let state = GitState {
            repo: Repo::Ready(Ready {
                worktree: "/repo".into(),
                head: Head {
                    branch: None,
                    oid: None,
                },
                entries: vec![changed.clone()],
                sequence: Sequence::None,
            }),
            ..GitState::default()
        };
        assert_eq!(
            state.entry_for(Path::new("packages/app/new.txt")),
            Some(&changed)
        );
        assert_eq!(state.entry_for(Path::new("new.txt")), None);
        assert_eq!(
            state.entry_for(Path::new("/repo/packages/app/new.txt")),
            None
        );
    }
}
