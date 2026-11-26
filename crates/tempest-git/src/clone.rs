use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io,
    os::unix::fs::MetadataExt,
    path::Path,
};

use tempest_process::{ProcessError, find_executable, spawn};

use crate::{
    Cancel, GitError, Progress, SyncError,
    invoke::{Mode, spec},
    sync::{drain, failure},
};

/// Whether the URL authority includes a password in its userinfo.
pub fn clone_url_has_password(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    !scheme.contains('/')
        && rest
            .split(['/', '?', '#'])
            .next()
            .and_then(|authority| authority.rsplit_once('@'))
            .is_some_and(|(userinfo, _)| userinfo.contains(':'))
}

/// Clone into a new or empty directory. Relative sources are resolved by Git
/// from the destination's parent. Call from a background thread.
pub fn clone(
    url: &str,
    destination: &Path,
    path_env: &OsStr,
    progress: &mut dyn FnMut(Progress),
    cancel: &Cancel,
) -> Result<(), SyncError> {
    if cancel.is_cancelled() {
        return Err(SyncError::Cancelled);
    }
    if url.trim().is_empty() || url.trim_start().starts_with('-') {
        return Err(invalid("Enter a repository URL or local path"));
    }
    if clone_url_has_password(url) {
        return Err(invalid(
            "Remove the password from the URL and use Git's credential helper.",
        ));
    }
    let (Some(name), Some(parent)) = (destination.file_name(), destination.parent()) else {
        return Err(invalid("Choose a destination directory"));
    };
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let parent = parent
        .canonicalize()
        .ok()
        .filter(|path| path.is_dir())
        .ok_or_else(|| invalid("The destination parent must be an existing directory"))?;
    let destination = parent.join(name);
    let program = find_executable(OsStr::new("git"), path_env).ok_or(GitError::GitNotFound)?;
    let created = match fs::create_dir(&destination) {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(filesystem(error)),
    };
    let metadata = fs::symlink_metadata(&destination).map_err(filesystem)?;
    if !metadata.is_dir() {
        return Err(invalid("The destination must be an empty directory"));
    }
    let directory = File::open(&destination).map_err(filesystem)?;
    directory.try_lock().map_err(|error| {
        filesystem(io::Error::other(format!(
            "Cannot reserve the destination: {error}"
        )))
    })?;
    if !same_directory(&directory.metadata().map_err(filesystem)?, &metadata)
        || !same_directory(
            &fs::symlink_metadata(&destination).map_err(filesystem)?,
            &metadata,
        )
        || fs::read_dir(&destination)
            .map_err(filesystem)?
            .next()
            .is_some()
    {
        return Err(invalid("The destination must be an empty directory"));
    }

    let args = [
        OsString::from("-c"),
        "protocol.ext.allow=never".into(),
        "-c".into(),
        "transfer.credentialsInUrl=die".into(),
        "clone".into(),
        "--progress".into(),
        "--".into(),
        url.into(),
        destination.as_os_str().to_owned(),
    ];
    let spec = spec(
        &program,
        &parent,
        path_env,
        &args,
        Mode::Write,
        &[],
        #[cfg(test)]
        &[],
    );
    let mut spawned = false;
    let result = (|| {
        if cancel.is_cancelled() {
            return Err(SyncError::Cancelled);
        }
        let running = spawn(&spec).map_err(GitError::Process)?;
        spawned = true;
        // drain waits for Exited, which the runner sends after reaping Git.
        let output = drain(running, "origin", progress, cancel)?;
        if output.code == Some(0) {
            Ok(())
        } else {
            Err(failure("origin", &output))
        }
    })();
    if let Err(error) = &result
        && (created || spawned)
        && let Err(cleanup) = clean(&destination, &metadata, created)
    {
        return Err(filesystem(io::Error::other(format!(
            "{error}. Could not clean up the clone destination: {cleanup}"
        ))));
    }
    result
}

fn same_directory(current: &Metadata, original: &Metadata) -> bool {
    current.is_dir() && current.dev() == original.dev() && current.ino() == original.ino()
}

fn clean(destination: &Path, original: &Metadata, created: bool) -> io::Result<()> {
    let current = match fs::symlink_metadata(destination) {
        Ok(current) => current,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !same_directory(&current, original) {
        return Ok(());
    }
    if created {
        return fs::remove_dir_all(destination);
    }
    for entry in fs::read_dir(destination)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn invalid(message: &'static str) -> SyncError {
    filesystem(io::Error::new(io::ErrorKind::InvalidInput, message))
}

fn filesystem(error: io::Error) -> SyncError {
    GitError::Process(ProcessError::Io(error)).into()
}
