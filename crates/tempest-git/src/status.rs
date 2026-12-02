use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::{Cancel, GitError, Repository, path_from_bytes};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Unmodified,
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    BothModified,
    BothAdded,
    BothDeleted,
    AddedByUs,
    AddedByThem,
    DeletedByUs,
    DeletedByThem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Tracked {
        path: PathBuf,
        orig_path: Option<PathBuf>,
        index: Change,
        worktree: Change,
    },
    Untracked {
        path: PathBuf,
    },
    Conflicted {
        path: PathBuf,
        kind: ConflictKind,
        stages: [Option<String>; 3],
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// The local branch name, or None for a detached HEAD.
    pub branch: Option<String>,
    /// The HEAD object ID, or None before the first commit.
    pub oid: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub head: Head,
    pub entries: Vec<Entry>,
}

impl Repository {
    /// Report HEAD and changes in the opened project, with worktree-relative paths.
    pub fn status(&self) -> Result<Status, GitError> {
        self.status_for(self.project_pathspec())
    }

    pub fn status_cancellable(&self, cancel: &Cancel) -> Result<Status, GitError> {
        self.status_for_cancellable(self.project_pathspec(), cancel)
    }

    pub(crate) fn status_for(&self, path: Option<&Path>) -> Result<Status, GitError> {
        self.status_for_cancellable(path, &Cancel::default())
    }

    pub(crate) fn status_for_cancellable(
        &self,
        path: Option<&Path>,
        cancel: &Cancel,
    ) -> Result<Status, GitError> {
        let mut args = [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
        ]
        .map(OsString::from)
        .to_vec();
        if let Some(path) = path {
            args.extend(["--".into(), path.as_os_str().to_owned()]);
        }
        parse(&self.git.invoke_read(&args, &[], None, cancel)?)
    }
}

fn parse(output: &[u8]) -> Result<Status, GitError> {
    let output = output
        .strip_suffix(b"\0")
        .ok_or_else(|| GitError::Parse("missing status record terminator".into()))?;
    let mut head = Head {
        branch: None,
        oid: None,
    };
    let mut entries = Vec::new();
    let mut records = output.split(|&byte| byte == 0);
    while let Some(record) = records.next() {
        let entry = match record {
            [b'#', b' ', header @ ..] => {
                // Porcelain v2 permits new headers; read the two we use.
                if let Some(oid) = header.strip_prefix(b"branch.oid ") {
                    head.oid = (oid != b"(initial)").then(|| text(oid)).transpose()?;
                } else if let Some(branch) = header.strip_prefix(b"branch.head ") {
                    head.branch = (branch != b"(detached)")
                        .then(|| text(branch))
                        .transpose()?;
                }
                continue;
            }
            [b'1', b' ', data @ ..] => {
                let [xy, _, _, _, _, _, _, path] = fields(data)?;
                tracked(xy, path, None)?
            }
            [b'2', b' ', data @ ..] => {
                let [xy, _, _, _, _, _, _, _, path] = fields(data)?;
                let original = records
                    .next()
                    .ok_or_else(|| GitError::Parse("missing original path".into()))?;
                tracked(xy, path, Some(parse_path(original)?))?
            }
            [b'u', b' ', data @ ..] => {
                let [xy, _, _, _, _, _, base, ours, theirs, path] = fields(data)?;
                Entry::Conflicted {
                    path: parse_path(path)?,
                    kind: conflict(xy)?,
                    stages: [stage(base)?, stage(ours)?, stage(theirs)?],
                }
            }
            [b'?', b' ', path @ ..] => Entry::Untracked {
                path: parse_path(path)?,
            },
            _ => return Err(GitError::Parse("unknown porcelain v2 status record".into())),
        };
        entries.push(entry);
    }
    Ok(Status { head, entries })
}

fn fields<const N: usize>(data: &[u8]) -> Result<[&[u8]; N], GitError> {
    let mut parts = data.splitn(N, |&byte| byte == b' ');
    let mut result = [&[][..]; N];
    for field in &mut result {
        *field = parts
            .next()
            .filter(|part| !part.is_empty())
            .ok_or_else(|| GitError::Parse("missing status field".into()))?;
    }
    Ok(result)
}

fn tracked(xy: &[u8], path: &[u8], orig_path: Option<PathBuf>) -> Result<Entry, GitError> {
    let [index, worktree] = xy else {
        return Err(GitError::Parse("malformed status XY field".into()));
    };
    Ok(Entry::Tracked {
        path: parse_path(path)?,
        orig_path,
        index: change(*index)?,
        worktree: change(*worktree)?,
    })
}

fn change(code: u8) -> Result<Change, GitError> {
    Ok(match code {
        b'.' => Change::Unmodified,
        b'M' => Change::Modified,
        b'A' => Change::Added,
        b'D' => Change::Deleted,
        b'R' => Change::Renamed,
        b'C' => Change::Copied,
        b'T' => Change::TypeChanged,
        _ => {
            return Err(GitError::Parse(format!(
                "unknown status change byte {code}"
            )));
        }
    })
}

fn conflict(xy: &[u8]) -> Result<ConflictKind, GitError> {
    Ok(match xy {
        b"UU" => ConflictKind::BothModified,
        b"AA" => ConflictKind::BothAdded,
        b"DD" => ConflictKind::BothDeleted,
        b"AU" => ConflictKind::AddedByUs,
        b"UA" => ConflictKind::AddedByThem,
        b"DU" => ConflictKind::DeletedByUs,
        b"UD" => ConflictKind::DeletedByThem,
        _ => return Err(GitError::Parse("unknown conflict status".into())),
    })
}

fn stage(oid: &[u8]) -> Result<Option<String>, GitError> {
    oid.iter()
        .any(|&byte| byte != b'0')
        .then(|| text(oid))
        .transpose()
}

fn text(bytes: &[u8]) -> Result<String, GitError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|error| GitError::Parse(error.to_string()))
}

fn parse_path(bytes: &[u8]) -> Result<PathBuf, GitError> {
    if bytes.is_empty() {
        return Err(GitError::Parse("empty status path".into()));
    }
    path_from_bytes(bytes.to_vec()).map_err(|error| GitError::Parse(error.to_string()))
}
