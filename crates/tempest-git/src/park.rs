//! The per-user Parked changes patch store.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, DirBuilder, File, OpenOptions},
    io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tempest_diff::{FileChange, FileDiff, PatchBase, emit_hunks, parse_unified};
use tempest_process::ProcessError;
use tempest_project::atomic;

use crate::{
    Change, DiffTarget, Entry, GitError, Repository, invoke::Mode, path_from_bytes,
    sequence::conflict_paths,
};

const STORE_VERSION: u8 = 1;
const ID_PREFIX: &str = "entry-";
const ID_RANDOM_LEN: usize = 16;
const PATCH_ARGS: &[&str] = &[
    "--binary",
    "--full-index",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParkSelection {
    /// Worktree-relative paths. Directory paths include their changed descendants.
    Paths(Vec<PathBuf>),
    /// Zero-based hunk indices in the file's worktree-versus-HEAD diff.
    Hunks { file: PathBuf, hunks: Vec<usize> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkEntry {
    pub version: u8,
    pub id: String,
    pub name: String,
    /// Nanoseconds since the Unix epoch.
    pub created: u128,
    pub base: Option<String>,
    pub branch: Option<String>,
    pub files: Vec<ParkFile>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkFile {
    #[serde(with = "stored_path")]
    pub path: PathBuf,
    pub status: ParkFileStatus,
    pub binary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParkFileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    ModeOnly,
}

#[derive(Debug)]
pub enum RestoreOutcome {
    Clean,
    Conflicted { paths: Vec<PathBuf> },
    Failed(GitError),
}

pub struct ParkStore<'a> {
    root: PathBuf,
    repository: &'a Repository,
}

struct CapturedPatch {
    patch: Vec<u8>,
    reverse_patch: Option<Vec<u8>>,
    index_paths: Vec<PathBuf>,
    worktree_paths: BTreeSet<PathBuf>,
    files: Vec<ParkFile>,
}

#[derive(PartialEq, Eq)]
enum WorkingFile {
    Regular { bytes: Vec<u8>, mode: u32 },
    Symlink(PathBuf),
}

impl<'a> ParkStore<'a> {
    pub fn open(app_support: &Path, repository: &'a Repository) -> Result<Self, GitError> {
        let bytes = repository.git.invoke(
            &["rev-parse", "--path-format=absolute", "--git-common-dir"].map(OsString::from),
            &[],
            Mode::Read,
            None,
        )?;
        let common = parse_path(bytes.strip_suffix(b"\n").unwrap_or(&bytes).to_vec())?
            .canonicalize()
            .map_err(store_io)?;
        let key = format!(
            "{:x}",
            Sha256::digest(common.as_os_str().as_encoded_bytes())
        );
        fs::create_dir_all(app_support).map_err(store_io)?;
        let store = app_support.join("parked-changes");
        private_dir(&store)?;
        let root = store.join(key);
        private_dir(&root)?;
        Ok(Self { root, repository })
    }

    pub fn save(&self, name: &str, selection: ParkSelection) -> Result<ParkEntry, GitError> {
        let _lock = self.lock()?;
        let status = self.repository.status_for(None)?;
        let base = status
            .head
            .oid
            .ok_or_else(|| GitError::Park("repository has no commit at HEAD".into()))?;
        let capture = match selection {
            ParkSelection::Paths(paths) => self.capture_paths(&base, &status.entries, &paths)?,
            ParkSelection::Hunks { file, hunks } => {
                for entry in &status.entries {
                    if let Entry::Tracked {
                        path, orig_path, ..
                    } = entry
                        && (path == &file || orig_path.as_ref() == Some(&file))
                    {
                        require_captured_index(entry)?;
                    }
                }
                self.capture_hunks(&file, &hunks)?
            }
        };
        let reverse = capture.reverse_patch.as_deref().unwrap_or(&capture.patch);
        self.apply(&["--reverse", "--check"], reverse, Mode::Read)?;
        let entry = self.publish(
            name,
            Some(base),
            status.head.branch,
            capture.files,
            &capture.patch,
        )?;

        // The published entry is the recovery copy if either mutation fails.
        self.apply_worktree(&["--reverse"], reverse, &capture.worktree_paths)?;
        self.repository.unstage(
            &capture
                .index_paths
                .iter()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
        )?;
        Ok(entry)
    }

    pub fn list(&self) -> Result<Vec<ParkEntry>, GitError> {
        let _lock = self.lock()?;
        let mut entries = Vec::new();
        for dir in fs::read_dir(&self.root).map_err(store_io)? {
            let dir = dir.map_err(store_io)?;
            if let Some(id) = dir.file_name().to_str().filter(|id| valid_id(id)) {
                let entry = self.read_entry(id)?;
                entries.push(entry);
            }
        }
        entries.sort_by(|left, right| {
            right
                .created
                .cmp(&left.created)
                .then_with(|| right.id.cmp(&left.id))
        });
        Ok(entries)
    }

    pub fn drop(&self, id: &str) -> Result<(), GitError> {
        let _lock = self.lock()?;
        self.remove(id)
    }

    /// Bring back a patch. Removal is optional and comes after a clean apply.
    pub fn restore(&self, id: &str, remove_when_clean: bool) -> RestoreOutcome {
        self.restore_inner(id, remove_when_clean)
            .unwrap_or_else(RestoreOutcome::Failed)
    }

    fn restore_inner(&self, id: &str, remove_when_clean: bool) -> Result<RestoreOutcome, GitError> {
        let _lock = self.lock()?;
        let entry = self.read_entry(id)?;
        let patch = fs::read(self.entry_dir(id)?.join("changes.patch")).map_err(store_io)?;
        let paths = if let Some(diffs) = external_git_diff(&patch) {
            patch_paths(&diffs)?
        } else {
            entry.files.into_iter().map(|file| file.path).collect()
        };
        match self.apply(&["--check"], &patch, Mode::Read) {
            Ok(_) => self.apply_worktree(&[], &patch, &paths)?,
            Err(GitError::Failed { .. }) => {
                // Dry-run every path before Git may update the index or the
                // worktree. Git's check succeeds for a valid conflicted merge.
                self.apply(&["--check", "--3way"], &patch, Mode::Read)?;
                let result = self.apply(&["--3way"], &patch, Mode::Write);
                if matches!(result, Err(GitError::Failed { .. })) {
                    let conflicts: Vec<_> = conflict_paths(self.repository.status_for(None)?)
                        .into_iter()
                        .filter(|path| paths.contains(path))
                        .collect();
                    if !conflicts.is_empty() {
                        return Ok(RestoreOutcome::Conflicted { paths: conflicts });
                    }
                }
                result?;
            }
            Err(error) => return Err(error),
        }
        if remove_when_clean {
            self.remove(id)?;
        }
        Ok(RestoreOutcome::Clean)
    }

    /// Store an external patch after Git checks that it applies to this worktree.
    pub fn import(&self, name: &str, patch: &[u8]) -> Result<ParkEntry, GitError> {
        let _lock = self.lock()?;
        let summary = self.apply(&["--check", "--stat", "--summary"], patch, Mode::Read)?;
        let files = if let Some(diffs) = external_git_diff(patch) {
            patch_paths(&diffs)?;
            diffs.iter().map(file_info).collect::<Result<Vec<_>, _>>()?
        } else {
            let stat = self.apply(&["--numstat", "-z"], patch, Mode::Read)?;
            let stat = stat
                .strip_suffix(b"\0")
                .ok_or_else(|| GitError::Parse("apply numstat has no file records".into()))?;
            stat.split(|&byte| byte == 0)
                .map(|record| imported_file(record, &summary))
                .collect::<Result<Vec<_>, _>>()?
        };
        if files.is_empty() {
            return Err(GitError::Park("patch has no files".into()));
        }
        self.publish(name, None, None, files, patch)
    }

    fn capture_paths(
        &self,
        base: &str,
        entries: &[Entry],
        paths: &[PathBuf],
    ) -> Result<CapturedPatch, GitError> {
        for path in paths {
            validate_path(path)?;
        }
        let selected = |path: &Path| paths.iter().any(|parent| path.starts_with(parent));
        let mut tracked = Vec::new();
        let mut untracked = Vec::new();
        for entry in entries {
            match entry {
                Entry::Tracked {
                    path, orig_path, ..
                } if selected(path) || orig_path.as_deref().is_some_and(selected) => {
                    require_captured_index(entry)?;
                    tracked.push(path.clone());
                    tracked.extend(orig_path.iter().cloned());
                }
                Entry::Untracked { path } if selected(path) => untracked.push(path),
                Entry::Conflicted { path, .. } if selected(path) => {
                    return Err(GitError::UnresolvedConflicts {
                        paths: vec![path.clone()],
                    });
                }
                _ => {}
            }
        }
        let mut patch = Vec::new();
        if !tracked.is_empty() {
            let mut args = diff_args();
            args.extend(["--no-relative", "--find-renames", base, "--"].map(OsString::from));
            args.extend(tracked.iter().map(|path| self.repository.pathspec(path)));
            patch = self.repository.git.invoke(&args, &[], Mode::Read, None)?;
        }
        for path in untracked {
            let mut args = vec!["-C".into(), self.repository.worktree.as_os_str().into()];
            args.extend(diff_args());
            args.extend(["--no-index", "--", "/dev/null"].map(OsString::from));
            args.push(path.as_os_str().into());
            let output = self
                .repository
                .git
                .invoke_raw(&args, &[], Mode::Read, None)?;
            match output.code {
                Some(1) if !output.stdout.is_empty() => patch.extend(output.stdout),
                code => {
                    return Err(GitError::Failed {
                        code,
                        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
                    });
                }
            }
        }
        if patch.is_empty() {
            return Err(GitError::Park("selection has no changes to park".into()));
        }
        let diffs = parse_patch(&patch)?;
        Ok(CapturedPatch {
            worktree_paths: patch_paths(&diffs)?,
            files: diffs.iter().map(file_info).collect::<Result<_, _>>()?,
            patch,
            reverse_patch: None,
            index_paths: tracked,
        })
    }

    fn capture_hunks(&self, path: &Path, hunks: &[usize]) -> Result<CapturedPatch, GitError> {
        validate_path(path)?;
        let diffs = self
            .repository
            .diff(DiffTarget::WorktreeVsHead, Some(path))?;
        let [file] = diffs.as_slice() else {
            return Err(GitError::HunkUnsupported(
                "requires a single modified text file",
            ));
        };
        let name = path.as_os_str().as_encoded_bytes();
        if file.change != FileChange::Modified
            || file.binary
            || file.mode_changed
            || file.old_path.as_deref() != Some(name)
            || file.new_path.as_deref() != Some(name)
        {
            return Err(GitError::HunkUnsupported(
                "requires a modified text file with unchanged mode",
            ));
        }
        let emit = |base| {
            emit_hunks(file, hunks, base).ok_or(GitError::HunkUnsupported("invalid hunk selection"))
        };
        Ok(CapturedPatch {
            patch: emit(PatchBase::Old)?,
            reverse_patch: Some(emit(PatchBase::New)?),
            index_paths: vec![path.to_owned()],
            worktree_paths: BTreeSet::from([path.to_owned()]),
            files: vec![file_info(file)?],
        })
    }

    fn apply_worktree(
        &self,
        flags: &[&str],
        patch: &[u8],
        paths: &BTreeSet<PathBuf>,
    ) -> Result<(), GitError> {
        let worktree = self.repository.worktree();
        let snapshot = |root: &Path| {
            paths
                .iter()
                .map(|path| WorkingFile::read(root, path))
                .collect::<Result<Vec<_>, _>>()
        };
        let before = snapshot(worktree)?;
        let scratch = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.root)
            .map_err(store_io)?;
        for (path, file) in paths.iter().zip(&before) {
            if let Some(file) = file {
                file.write(&scratch.path().join(path))?;
            }
        }
        // Applying to an isolated copy gives the expected result even for
        // selected hunks, where the rest of the file must stay modified.
        let mut args = vec![
            "-C".into(),
            scratch.path().as_os_str().into(),
            "--git-dir".into(),
            self.repository.git_dir()?.into_os_string(),
            "--work-tree".into(),
            scratch.path().as_os_str().into(),
        ];
        args.extend(apply_args(flags));
        self.repository.git.invoke(&args, patch, Mode::Read, None)?;
        let expected = snapshot(scratch.path())?;
        let applied = self.apply(flags, patch, Mode::Write);
        let after = snapshot(worktree);
        let result = applied.and_then(|_| match &after {
            Ok(after) if *after == expected => Ok(()),
            Ok(_) => Err(GitError::Park(
                "patch application left unexpected worktree contents".into(),
            )),
            Err(error) => Err(GitError::Park(format!(
                "cannot verify patch application: {error}"
            ))),
        });
        if let Err(error) = result {
            // Git can write some paths and still report an error, or report
            // success after a failed unlink. Restore any paths that it changed.
            let rollback = || -> Result<(), GitError> {
                let mut restore = Vec::new();
                for (path, original) in paths.iter().zip(&before).rev() {
                    let current = WorkingFile::read(worktree, path)?;
                    if current != *original {
                        if current.is_some() {
                            fs::remove_file(worktree.join(path)).map_err(store_io)?;
                        }
                        if let Some(original) = original {
                            restore.push((path, original));
                        }
                    }
                }
                for (path, original) in restore.into_iter().rev() {
                    original.write(&worktree.join(path))?;
                }
                Ok(())
            };
            return match rollback() {
                Ok(()) => Err(error),
                Err(rollback) => Err(GitError::Park(format!(
                    "{error}; could not roll back patch application: {rollback}"
                ))),
            };
        }
        Ok(())
    }

    fn lock(&self) -> Result<File, GitError> {
        let lock = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.root.join("lock"))
            .map_err(store_io)?;
        lock.lock().map_err(store_io)?;
        Ok(lock)
    }

    fn publish(
        &self,
        name: &str,
        base: Option<String>,
        branch: Option<String>,
        files: Vec<ParkFile>,
        patch: &[u8],
    ) -> Result<ParkEntry, GitError> {
        let staging = tempfile::Builder::new()
            .prefix(".pending-")
            .rand_bytes(ID_RANDOM_LEN)
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(&self.root)
            .map_err(store_io)?;
        let name_on_disk = staging
            .path()
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix(".pending-"))
            .ok_or_else(|| GitError::Park("cannot allocate an entry ID".into()))?;
        let id = format!("{ID_PREFIX}{name_on_disk}");
        let created = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| GitError::Park(error.to_string()))?
            .as_nanos();
        let entry = ParkEntry {
            version: STORE_VERSION,
            id,
            name: name.into(),
            created,
            base,
            branch,
            files,
        };
        let destination = self.root.join(&entry.id);
        if destination.exists() {
            return Err(GitError::Park("entry ID already exists".into()));
        }
        atomic::write(
            &staging.path().join("meta.json"),
            &serde_json::to_vec(&entry).map_err(metadata_error)?,
        )
        .map_err(store_io)?;
        atomic::write(&staging.path().join("changes.patch"), patch).map_err(store_io)?;
        fs::rename(staging.path(), destination).map_err(store_io)?;
        File::open(&self.root)
            .and_then(|dir| dir.sync_all())
            .map_err(store_io)?;
        Ok(entry)
    }

    fn entry_dir(&self, id: &str) -> Result<PathBuf, GitError> {
        if !valid_id(id) {
            return Err(GitError::Park("invalid entry ID".into()));
        }
        let dir = self.root.join(id);
        if !fs::symlink_metadata(&dir).map_err(store_io)?.is_dir() {
            return Err(GitError::Park("entry is not a directory".into()));
        }
        Ok(dir)
    }

    fn read_entry(&self, id: &str) -> Result<ParkEntry, GitError> {
        let bytes = fs::read(self.entry_dir(id)?.join("meta.json")).map_err(store_io)?;
        let entry: ParkEntry = serde_json::from_slice(&bytes).map_err(metadata_error)?;
        if entry.version != STORE_VERSION || entry.id != id {
            return Err(GitError::Park(
                "unsupported metadata version or mismatched entry ID".into(),
            ));
        }
        Ok(entry)
    }

    fn remove(&self, id: &str) -> Result<(), GitError> {
        fs::remove_dir_all(self.entry_dir(id)?).map_err(store_io)?;
        File::open(&self.root)
            .and_then(|dir| dir.sync_all())
            .map_err(store_io)?;
        Ok(())
    }

    fn apply(&self, flags: &[&str], patch: &[u8], mode: Mode) -> Result<Vec<u8>, GitError> {
        let args = apply_args(flags).collect::<Vec<_>>();
        self.repository.git.invoke(&args, patch, mode, None)
    }
}

fn require_captured_index(entry: &Entry) -> Result<(), GitError> {
    if let Entry::Tracked {
        path,
        index,
        worktree,
        ..
    } = entry
        && *index != Change::Unmodified
        && *worktree != Change::Unmodified
    {
        return Err(GitError::Park(format!(
            "staged changes for {} differ from the worktree",
            path.display()
        )));
    }
    Ok(())
}

fn apply_args<'a>(flags: &'a [&'a str]) -> impl Iterator<Item = OsString> + 'a {
    ["apply", "--whitespace=nowarn"]
        .into_iter()
        .chain(flags.iter().copied())
        .chain(["-"])
        .map(OsString::from)
}

fn diff_args() -> Vec<OsString> {
    ["diff"]
        .into_iter()
        .chain(PATCH_ARGS.iter().copied())
        .map(OsString::from)
        .collect()
}

fn parse_patch(patch: &[u8]) -> Result<Vec<FileDiff>, GitError> {
    parse_unified(patch).map_err(|error| GitError::Parse(error.to_string()))
}

fn external_git_diff(patch: &[u8]) -> Option<Vec<FileDiff>> {
    const PREFIX: &[u8] = b"diff --git ";
    let diff = if patch.starts_with(PREFIX) {
        patch
    } else {
        let start = patch
            .windows(PREFIX.len() + 1)
            .position(|window| window == b"\ndiff --git ")?;
        &patch[start + 1..]
    };
    let end = diff.windows(5).position(|window| window == b"\n-- \n");
    parse_patch(end.map_or(diff, |end| &diff[..=end])).ok()
}

fn imported_file(record: &[u8], summary: &[u8]) -> Result<ParkFile, GitError> {
    let mut fields = record.splitn(3, |&byte| byte == b'\t');
    let (Some(added), Some(_), Some(path)) = (fields.next(), fields.next(), fields.next()) else {
        return Err(GitError::Parse("invalid apply numstat record".into()));
    };
    let status = summary
        .split(|&byte| byte == b'\n')
        .find_map(|line| {
            if line.strip_prefix(b" create ") == Some(path) {
                Some(ParkFileStatus::Added)
            } else if line.strip_prefix(b" delete ") == Some(path) {
                Some(ParkFileStatus::Deleted)
            } else {
                None
            }
        })
        .unwrap_or(ParkFileStatus::Modified);
    let path = parse_path(path.to_vec())?;
    validate_path(&path)?;
    Ok(ParkFile {
        path,
        status,
        binary: added == b"-",
    })
}

fn patch_paths(files: &[FileDiff]) -> Result<BTreeSet<PathBuf>, GitError> {
    files
        .iter()
        .flat_map(|file| file.old_path.iter().chain(&file.new_path))
        .map(|bytes| {
            let path = parse_path(bytes.clone())?;
            validate_path(&path)?;
            Ok(path)
        })
        .collect()
}

impl WorkingFile {
    fn read(root: &Path, path: &Path) -> Result<Option<Self>, GitError> {
        for parent in path
            .ancestors()
            .skip(1)
            .filter(|p| !p.as_os_str().is_empty())
        {
            if let Ok(metadata) = fs::symlink_metadata(root.join(parent))
                && metadata.is_symlink()
            {
                return Err(GitError::Park(
                    "patch path is beyond a symbolic link".into(),
                ));
            }
        }
        let path = root.join(path);
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(store_io(error)),
        };
        if metadata.is_symlink() {
            fs::read_link(path)
                .map(Self::Symlink)
                .map(Some)
                .map_err(store_io)
        } else if metadata.is_file() {
            Ok(Some(Self::Regular {
                bytes: fs::read(path).map_err(store_io)?,
                mode: metadata.permissions().mode() & 0o777,
            }))
        } else if metadata.is_dir() {
            Ok(None)
        } else {
            Err(GitError::Park(
                "patch path is not a regular file or symbolic link".into(),
            ))
        }
    }

    fn write(&self, path: &Path) -> Result<(), GitError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(store_io)?;
        }
        match self {
            Self::Regular { bytes, mode } => {
                fs::write(path, bytes).map_err(store_io)?;
                fs::set_permissions(path, fs::Permissions::from_mode(*mode)).map_err(store_io)
            }
            Self::Symlink(target) => symlink(target, path).map_err(store_io),
        }
    }
}

fn file_info(file: &FileDiff) -> Result<ParkFile, GitError> {
    let path = file
        .new_path
        .as_ref()
        .or(file.old_path.as_ref())
        .ok_or_else(|| GitError::Parse("patch is missing the file path".into()))?;
    Ok(ParkFile {
        path: parse_path(path.clone())?,
        status: match file.change {
            FileChange::Modified => ParkFileStatus::Modified,
            FileChange::Added => ParkFileStatus::Added,
            FileChange::Deleted => ParkFileStatus::Deleted,
            FileChange::Renamed => ParkFileStatus::Renamed,
            FileChange::ModeOnly => ParkFileStatus::ModeOnly,
        },
        binary: file.binary,
    })
}

fn validate_path(path: &Path) -> Result<(), GitError> {
    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err(GitError::Park("choose a worktree-relative path".into()));
    }
    Ok(())
}

fn private_dir(path: &Path) -> Result<(), GitError> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(store_io(error)),
    }
    let metadata = fs::symlink_metadata(path).map_err(store_io)?;
    if !metadata.is_dir() {
        return Err(GitError::Park("store path is not a directory".into()));
    }
    if metadata.permissions().mode() & 0o777 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).map_err(store_io)?;
    }
    Ok(())
}

fn valid_id(id: &str) -> bool {
    id.strip_prefix(ID_PREFIX).is_some_and(|suffix| {
        suffix.len() == ID_RANDOM_LEN && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

fn parse_path(bytes: Vec<u8>) -> Result<PathBuf, GitError> {
    path_from_bytes(bytes).map_err(|error| GitError::Parse(error.to_string()))
}

fn store_io(error: io::Error) -> GitError {
    GitError::Process(ProcessError::Io(error))
}

fn metadata_error(error: serde_json::Error) -> GitError {
    GitError::Park(format!("invalid metadata: {error}"))
}

mod stored_path {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StoredPath {
        Text(String),
        Bytes(Vec<u8>),
    }

    pub(super) fn serialize<S: Serializer>(path: &Path, serializer: S) -> Result<S::Ok, S::Error> {
        match path.to_str() {
            Some(text) => text.serialize(serializer),
            None => path.as_os_str().as_encoded_bytes().serialize(serializer),
        }
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PathBuf, D::Error> {
        match StoredPath::deserialize(deserializer)? {
            StoredPath::Text(text) => Ok(text.into()),
            StoredPath::Bytes(bytes) => crate::path_from_bytes(bytes).map_err(D::Error::custom),
        }
    }
}
