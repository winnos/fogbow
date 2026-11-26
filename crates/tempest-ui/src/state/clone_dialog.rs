use std::{
    fs, io,
    path::{Path, PathBuf},
};

use tempest_git::{Progress, clone_url_has_password};
use tempest_text::{Buffer, SelectionSet};

use super::{git::Activity, line_input::LineInput};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Focus {
    Url,
    Directory,
    Browse,
    Cancel,
    Clone,
}

#[derive(Debug)]
pub enum Phase {
    Editing,
    Cloning(Activity),
    Failed(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    Url,
    Credentials,
    Transport,
    MissingSource,
    Directory,
    MissingParent,
    TargetNotEmpty,
    TargetUnreadable,
}

impl Invalid {
    pub fn message(self) -> &'static str {
        match self {
            Self::Url => "Enter a repository URL or local path.",
            Self::Credentials => {
                "Remove the password from the URL and use Git's credential helper."
            }
            Self::Transport => "The ext transport is disabled.",
            Self::MissingSource => "The local repository path does not exist.",
            Self::Directory => "Choose a destination directory.",
            Self::MissingParent => "The destination parent must be an existing directory.",
            Self::TargetNotEmpty => "Choose a new or empty directory.",
            Self::TargetUnreadable => "The destination directory could not be read.",
        }
    }
}

pub struct Form {
    pub url: LineInput,
    pub directory: LineInput,
    pub focus: Focus,
    pub phase: Phase,
    base: PathBuf,
    directory_edited: bool,
    derived_from: u64,
}

impl Form {
    pub fn new(base: PathBuf) -> Self {
        Self {
            url: LineInput::default(),
            directory: LineInput::default(),
            focus: Focus::Url,
            phase: Phase::Editing,
            base,
            directory_edited: false,
            derived_from: 0,
        }
    }

    pub fn focused(&self) -> Option<&LineInput> {
        if self.running() {
            return None;
        }
        match self.focus {
            Focus::Url => Some(&self.url),
            Focus::Directory => Some(&self.directory),
            _ => None,
        }
    }

    pub fn focused_mut(&mut self) -> Option<&mut LineInput> {
        if self.running() {
            return None;
        }
        match self.focus {
            Focus::Url => Some(&mut self.url),
            Focus::Directory => Some(&mut self.directory),
            _ => None,
        }
    }

    pub fn tab(&mut self, backwards: bool) {
        let mut order = vec![Focus::Url, Focus::Directory, Focus::Browse, Focus::Cancel];
        if self.request().is_ok() {
            order.push(Focus::Clone);
        }
        let index = order
            .iter()
            .position(|focus| *focus == self.focus)
            .unwrap_or(0);
        self.focus = order[(index + if backwards { order.len() - 1 } else { 1 }) % order.len()];
    }

    pub fn set_directory(&mut self, directory: &Path) {
        self.directory_edited = true;
        self.directory = line(&directory.to_string_lossy());
    }

    pub fn sync_directory(&mut self) {
        self.directory_edited |= self.directory.revision != 0;
        if self.directory_edited || self.derived_from == self.url.revision {
            return;
        }
        self.derived_from = self.url.revision;
        self.directory = directory_name(&self.url.buffer.serialize())
            .map(|name| line(&self.base.join(name).to_string_lossy()))
            .unwrap_or_default();
    }

    pub fn request(&self) -> Result<(String, PathBuf), Invalid> {
        let source = self.url.buffer.serialize();
        let source = source.trim();
        if source.is_empty() || source.starts_with('-') || source.contains('\0') {
            return Err(Invalid::Url);
        }
        if source.starts_with("ext::") {
            return Err(Invalid::Transport);
        }
        if clone_url_has_password(source) {
            return Err(Invalid::Credentials);
        }
        let source = if source.starts_with("file://") {
            tempest_lsp::sync::uri_to_key(source).map_err(|_| Invalid::MissingSource)?;
            source.to_owned()
        } else if let Some((_, rest)) = source.split_once("://") {
            if rest.is_empty() || rest.starts_with('/') {
                return Err(Invalid::Url);
            }
            source.to_owned()
        } else if scp_path(source).is_some() {
            source.to_owned()
        } else {
            let path = self.base.join(source);
            if !path.exists() {
                return Err(Invalid::MissingSource);
            }
            path.into_os_string()
                .into_string()
                .map_err(|_| Invalid::MissingSource)?
        };

        let directory = self.directory.buffer.serialize();
        let directory = directory.trim();
        if directory.is_empty() || directory.contains('\0') {
            return Err(Invalid::Directory);
        }
        let destination = self.base.join(directory);
        if destination.file_name().is_none() {
            return Err(Invalid::Directory);
        }
        if !destination.parent().is_some_and(Path::is_dir) {
            return Err(Invalid::MissingParent);
        }
        match fs::symlink_metadata(&destination) {
            Ok(meta) if meta.is_dir() => {
                match fs::read_dir(&destination).map(|mut entries| entries.next()) {
                    Ok(None) => {}
                    Ok(Some(Ok(_))) => return Err(Invalid::TargetNotEmpty),
                    _ => return Err(Invalid::TargetUnreadable),
                }
            }
            Ok(_) => return Err(Invalid::TargetNotEmpty),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(Invalid::TargetUnreadable),
        }
        Ok((source, destination))
    }

    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Cloning(_))
    }

    pub fn start(&mut self) {
        self.phase = Phase::Cloning(Activity {
            title: "Cloning repository…".into(),
            remote: None,
            phase: None,
            percent: None,
            cancellable: true,
        });
    }

    pub fn progress(&mut self, event: Progress) {
        let Phase::Cloning(activity) = &mut self.phase else {
            return;
        };
        match event {
            Progress::Phase {
                remote,
                phase,
                current,
                total,
                done,
            } => {
                activity.remote = Some(remote);
                activity.phase = Some(phase);
                activity.percent = if done {
                    Some(100)
                } else {
                    total.filter(|total| *total != 0).map(|total| {
                        (u128::from(current.min(total)) * 100 / u128::from(total)) as u8
                    })
                };
            }
            Progress::Message { remote, text } => {
                activity.remote = Some(remote);
                activity.phase = Some(text);
                activity.percent = None;
            }
        }
    }
}

fn line(text: &str) -> LineInput {
    let text = super::line_input::pasted_text(text);
    LineInput {
        buffer: Buffer::new(&text),
        selections: SelectionSet::caret(text.len()),
        ..LineInput::default()
    }
}

fn scp_path(source: &str) -> Option<&str> {
    let (host, path) = source
        .split_once("]:")
        .filter(|(host, _)| host.contains('['))
        .or_else(|| source.split_once(':'))?;
    (!host.is_empty() && !host.contains('/') && !path.is_empty()).then_some(path)
}

pub fn directory_name(source: &str) -> Option<&str> {
    let source = source.trim();
    if source.starts_with('-') {
        return None;
    }
    let path = if let Some((_, rest)) = source.split_once("://") {
        let rest = rest.split(['?', '#']).next()?;
        rest.split_once('/')?.1
    } else {
        scp_path(source).unwrap_or(source)
    };
    let name = path.trim_end_matches('/').rsplit('/').next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    (!matches!(name, "" | "." | "..")).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clone_url_with_a_password_is_invalid() {
        let temp = tempfile::tempdir().unwrap();
        let mut form = Form::new(temp.path().to_owned());
        form.set_directory(&temp.path().join("clone"));
        for url in [
            "https://user@example.invalid/x.git",
            "https://example.invalid:8443/team:x@host.git",
        ] {
            form.url = line(url);
            assert!(form.request().is_ok());
        }
        for url in [
            "https://user:pw@example.invalid/x.git",
            "https://user:p%40ss@example.invalid/x.git",
        ] {
            form.url = line(url);
            assert_eq!(
                form.request().err().map(Invalid::message),
                Some("Remove the password from the URL and use Git's credential helper.")
            );
        }
    }

    #[test]
    fn directory_names_from_urls_scp_addresses_and_paths() {
        for (source, name) in [
            ("https://example.invalid/team/notes.git", "notes"),
            ("https://example.invalid/team/notes.git?ref=main", "notes"),
            ("git@example.invalid:team/notes.git", "notes"),
            ("git@example.invalid:notes.git", "notes"),
            ("git@[::1]:notes.git", "notes"),
            ("file:///tmp/notes.git", "notes"),
            ("/tmp/notes.git/", "notes"),
            ("notes", "notes"),
        ] {
            assert_eq!(directory_name(source), Some(name));
        }
        assert_eq!(directory_name("https://example.invalid/"), None);
        assert_eq!(directory_name("/tmp/.."), None);
    }
}
