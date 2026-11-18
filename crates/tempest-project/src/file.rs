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
}

#[derive(Debug)]
pub struct FileState {
    key: DocumentKey,
    known_mtime: SystemTime,
    read_only_reason: Option<String>,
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
    let key = DocumentKey::new(path)?;
    let mut file = fs::File::open(key.path())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let known_mtime = file.metadata()?.modified()?;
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
    })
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
        fs::write(self.key.path(), buffer.serialize())?;
        let mtime = fs::metadata(self.key.path())?.modified()?;
        self.known_mtime = mtime;
        Ok(mtime)
    }
}
