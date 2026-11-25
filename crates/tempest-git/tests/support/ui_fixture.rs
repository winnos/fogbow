//! Isolated Git commands for native scene and UI integration fixtures.

use std::{env, io, path::Path, process::Command};

pub fn git(directory: &Path, args: &[&str]) -> io::Result<String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let output = Command::new("git")
        .current_dir(directory)
        .env_clear()
        .env("PATH", path)
        .env("LC_ALL", "C")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "file")
        .env("GIT_AUTHOR_NAME", "Tempest Test")
        .env("GIT_AUTHOR_EMAIL", "tempest@example.invalid")
        .env("GIT_COMMITTER_NAME", "Tempest Test")
        .env("GIT_COMMITTER_EMAIL", "tempest@example.invalid")
        .env("GIT_AUTHOR_DATE", "2025-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2025-01-01T00:00:00Z")
        .args(args)
        .output()?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim_end().into())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr)
                .trim_end()
                .to_owned(),
        ))
    }
}
