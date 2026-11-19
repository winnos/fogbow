use std::{
    fmt, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempest_text::Buffer;

/// The filesystem's canonical spelling is shared by tabs, trust and jump targets.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DocumentKey(PathBuf);

impl DocumentKey {
    pub fn new(path: impl AsRef<Path>) -> io::Result<Self> {
        fs::canonicalize(path).map(Self)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

#[derive(Debug)]
pub struct OpenedFile {
    pub disk: FileState,
    pub buffer: Buffer,
    /// Original on-disk byte length, captured before reading content.
    pub size_bytes: u64,
}

#[derive(Debug)]
pub struct FileState {
    key: DocumentKey,
    known_mtime: SystemTime,
    read_only_reason: Option<String>,
}

#[derive(Debug)]
pub enum OpenError {
    Io(io::Error),
    TooLarge { size_bytes: u64, limit: u64 },
}
impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::TooLarge { size_bytes, limit } => {
                write!(f, "File has {size_bytes} bytes; limit is {limit}")
            }
        }
    }
}
impl std::error::Error for OpenError {}
impl From<io::Error> for OpenError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug)]
pub enum SaveError {
    Conflict,
    ReadOnly(String),
    Io(io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict => f.write_str("The file changed on disk since it was opened or saved"),
            Self::ReadOnly(reason) => f.write_str(reason),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Blocking I/O: run this on the background executor, then publish the result.
/// Invalid UTF-8 is displayed with replacement characters and can never be saved.
pub fn open_file(path: impl AsRef<Path>) -> io::Result<OpenedFile> {
    open_file_with_limit(path, u64::MAX).map_err(|error| match error {
        OpenError::Io(error) => error,
        error => io::Error::other(error),
    })
}

/// The caller owns the policy. Check handle metadata before the first read and
/// bound the read as well, so a file growing during loading cannot bypass it.
pub fn open_file_with_limit(path: impl AsRef<Path>, limit: u64) -> Result<OpenedFile, OpenError> {
    let key = DocumentKey::new(path)?;
    let file = fs::File::open(key.path())?;
    let metadata = file.metadata()?;
    let size_bytes = metadata.len();
    if size_bytes > limit {
        return Err(OpenError::TooLarge { size_bytes, limit });
    }
    let known_mtime = metadata.modified()?;
    let mut bytes = Vec::new();
    #[cfg(test)]
    CONTENT_READS.with(|reads| reads.set(reads.get() + 1));
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(OpenError::TooLarge {
            size_bytes: bytes.len() as u64,
            limit,
        });
    }
    let (text, read_only_reason) = match String::from_utf8(bytes) {
        Ok(text) => (text, None),
        Err(error) => (
            String::from_utf8_lossy(error.as_bytes()).into_owned(),
            Some(format!(
                "Read-only: invalid UTF-8 at byte {}",
                error.utf8_error().valid_up_to()
            )),
        ),
    };
    Ok(OpenedFile {
        disk: FileState {
            key,
            known_mtime,
            read_only_reason,
        },
        buffer: Buffer::new(&text),
        size_bytes,
    })
}

#[cfg(test)]
thread_local! { static CONTENT_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;
#[cfg(test)]
mod size_tests {
    use super::*;
    #[test]
    fn file_above_the_cap_is_refused_before_any_read() {
        let temp = super::test_support::TestDirectory::new();
        let path = temp.0.join("sparse.js");
        fs::File::create(&path).unwrap().set_len(1025).unwrap();
        CONTENT_READS.with(|reads| reads.set(0));
        assert!(matches!(
            open_file_with_limit(&path, 1024),
            Err(OpenError::TooLarge {
                size_bytes: 1025,
                limit: 1024
            })
        ));
        CONTENT_READS.with(|reads| {
            assert_eq!(
                reads.get(),
                0,
                "metadata must reject before reading content"
            )
        });
        fs::write(&path, "const a = 1;").unwrap();
        let opened = open_file_with_limit(&path, 12).unwrap();
        assert_eq!(opened.buffer.to_string(), "const a = 1;");
        assert_eq!(opened.size_bytes, 12);
        CONTENT_READS.with(|reads| assert_eq!(reads.get(), 1));
    }
}

impl FileState {
    pub fn key(&self) -> &DocumentKey {
        &self.key
    }
    pub fn known_mtime(&self) -> SystemTime {
        self.known_mtime
    }
    pub fn read_only_reason(&self) -> Option<&str> {
        self.read_only_reason.as_deref()
    }

    /// Does not mutate this state: the document applies the returned text as a
    /// Reload transaction, then adopts the returned disk state on success.
    pub fn reload(&self) -> io::Result<OpenedFile> {
        open_file(self.key.path())
    }

    /// Keep the known timestamp unchanged on every failure. `force` bypasses
    /// only the conflict check, never read-only protection or I/O errors.
    pub fn save(&mut self, buffer: &Buffer, force: bool) -> Result<SystemTime, SaveError> {
        if let Some(reason) = &self.read_only_reason {
            return Err(SaveError::ReadOnly(reason.clone()));
        }
        if !force {
            match fs::metadata(self.key.path()) {
                Ok(metadata) if metadata.modified()? == self.known_mtime => {}
                Ok(_) => return Err(SaveError::Conflict),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(SaveError::Conflict);
                }
                Err(error) => return Err(error.into()),
            }
        }
        crate::atomic::write(self.key.path(), buffer.serialize().as_bytes())?;
        let mtime = fs::metadata(self.key.path())?.modified()?;
        self.known_mtime = mtime;
        Ok(mtime)
    }
}
