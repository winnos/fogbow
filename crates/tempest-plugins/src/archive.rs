use std::{
    collections::{BTreeSet, HashSet},
    fmt,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::{Component, Path, PathBuf},
};

use flate2::read::MultiGzDecoder;

use crate::{ManifestError, PluginId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArchiveLimits {
    pub entries: usize,
    pub file_bytes: u64,
    pub total_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            entries: 10_000,
            file_bytes: 64 * 1024 * 1024,
            total_bytes: 256 * 1024 * 1024,
        }
    }
}

#[derive(Debug)]
pub enum InstallError {
    Io(io::Error),
    NotAnArchive,
    UnsupportedEntry { path: String },
    UnsafePath { path: String },
    DuplicateEntry { path: String },
    TooManyEntries,
    FileTooLarge { path: String },
    ArchiveTooLarge,
    Manifest(Vec<ManifestError>),
    BundledId(PluginId),
    AlreadyInstalled(PluginId),
}

impl fmt::Display for InstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::NotAnArchive => f.write_str("Expected a gzip-compressed tar archive"),
            Self::UnsupportedEntry { path } => write!(f, "Unsupported archive entry {path:?}"),
            Self::UnsafePath { path } => write!(f, "Unsafe archive path {path:?}"),
            Self::DuplicateEntry { path } => write!(f, "Duplicate archive entry {path:?}"),
            Self::TooManyEntries => f.write_str("Plugin archive has too many entries"),
            Self::FileTooLarge { path } => {
                write!(f, "Archive file {path:?} exceeds the size limit")
            }
            Self::ArchiveTooLarge => f.write_str("Plugin archive exceeds the size limit"),
            Self::Manifest(errors) => {
                f.write_str("Invalid plugin manifest")?;
                for error in errors {
                    write!(f, ". {error}")?;
                }
                Ok(())
            }
            Self::BundledId(id) => write!(f, "Plugin {id} is bundled with Tempest"),
            Self::AlreadyInstalled(id) => write!(f, "Plugin {id} is already installed"),
        }
    }
}

impl std::error::Error for InstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        if error
            .get_ref()
            .is_some_and(|cause| cause.is::<StreamLimit>())
        {
            Self::ArchiveTooLarge
        } else {
            Self::Io(error)
        }
    }
}

pub(crate) fn extract(
    archive: &Path,
    staging: &Path,
    limits: &ArchiveLimits,
) -> Result<(), InstallError> {
    let decoder = MultiGzDecoder::new(File::open(archive)?);
    // Tar reads metadata records internally, before yielding an entry.
    let stream_limit = limits
        .total_bytes
        .saturating_add((limits.entries as u64).saturating_mul(1024))
        .saturating_add(1024 * 1024);
    let mut archive = tar::Archive::new(CountingReader {
        reader: decoder,
        remaining: stream_limit,
    });
    let mut seen = HashSet::new();
    let mut directories = BTreeSet::from([staging.to_path_buf()]);
    let mut unpacked = 0_u64;
    for (index, entry) in archive.entries()?.enumerate() {
        let mut entry = entry.map_err(|error| read_error(error, index == 0))?;
        if index >= limits.entries {
            return Err(InstallError::TooManyEntries);
        }

        let kind = entry.header().entry_type();
        if kind.is_pax_global_extensions() || kind.is_pax_local_extensions() {
            continue;
        }
        let path = entry.path().map_err(|_| InstallError::UnsafePath {
            path: String::from_utf8_lossy(&entry.path_bytes()).into_owned(),
        })?;
        let (path, key) = checked_path(&path, kind.is_dir())?;
        let pax_sparse = entry.pax_extensions()?.is_some_and(|mut records| {
            records.any(|record| {
                record.is_ok_and(|field| field.key_bytes().starts_with(b"GNU.sparse."))
            })
        });
        if kind.is_gnu_sparse() || pax_sparse {
            return Err(InstallError::UnsupportedEntry { path: key });
        }
        if path.as_os_str().is_empty()
            || path
                .file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"._"))
        {
            continue;
        }
        if !kind.is_file() && !kind.is_dir() {
            return Err(InstallError::UnsupportedEntry { path: key });
        }
        if !seen.insert(key.to_lowercase()) {
            return Err(InstallError::DuplicateEntry { path: key });
        }

        let size = entry.size();
        if kind.is_file() {
            if size > limits.file_bytes {
                return Err(InstallError::FileTooLarge { path: key });
            }
            unpacked = unpacked
                .checked_add(size)
                .filter(|total| *total <= limits.total_bytes)
                .ok_or(InstallError::ArchiveTooLarge)?;
        }
        let output = staging.join(&path);
        let directory = if kind.is_dir() {
            &output
        } else {
            output.parent().expect("path is relative to staging")
        };
        create_directories(directory, &mut directories, &key)?;
        if kind.is_file() {
            #[cfg(unix)]
            let mode = entry
                .header()
                .mode()
                .map_err(|error| read_error(error, index == 0))?;
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)
                .map_err(|error| destination_error(error, &key))?;
            if io::copy(&mut entry.by_ref().take(size), &mut file)? != size {
                return Err(
                    io::Error::new(io::ErrorKind::UnexpectedEof, "Truncated archive file").into(),
                );
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = if mode & 0o111 != 0 { 0o755 } else { 0o644 };
                file.set_permissions(fs::Permissions::from_mode(mode))?;
            }
            file.sync_all()?;
        }
    }
    let mut stream = archive.into_inner();
    if stream_limit - stream.remaining < 512 {
        return Err(InstallError::NotAnArchive);
    }
    // Tar stops at the first zero block. Finish decoding to validate all gzip members.
    io::copy(&mut stream, &mut io::sink())?;
    for directory in directories.iter().rev() {
        File::open(directory)?.sync_all()?;
    }
    Ok(())
}

fn checked_path(path: &Path, directory: bool) -> Result<(PathBuf, String), InstallError> {
    let unsafe_path = || InstallError::UnsafePath {
        path: path.to_string_lossy().into_owned(),
    };
    let text = path.to_str().ok_or_else(unsafe_path)?;
    // Components normalizes interior "." segments, so check them before iterating.
    if (cfg!(windows) && text.contains(':'))
        || text.chars().any(char::is_control)
        || text
            .split(std::path::is_separator)
            .filter(|part| !part.is_empty())
            .skip_while(|part| *part == ".")
            .any(|part| part == ".")
    {
        return Err(unsafe_path());
    }

    let mut relative = PathBuf::new();
    for component in path
        .components()
        .skip_while(|part| *part == Component::CurDir)
    {
        match component {
            Component::Normal(part) => relative.push(part),
            _ => return Err(unsafe_path()),
        }
    }
    if relative.as_os_str().is_empty() && !(directory && path.starts_with(".")) {
        return Err(unsafe_path());
    }
    let key = relative.to_string_lossy().into_owned();
    Ok((relative, key))
}

fn create_directories(
    directory: &Path,
    directories: &mut BTreeSet<PathBuf>,
    path: &str,
) -> Result<(), InstallError> {
    let missing: Vec<_> = directory
        .ancestors()
        .take_while(|parent| !directories.contains(*parent))
        .collect();
    for parent in missing.into_iter().rev() {
        fs::create_dir(parent).map_err(|error| destination_error(error, path))?;
        directories.insert(parent.to_path_buf());
    }
    Ok(())
}

fn destination_error(error: io::Error, path: &str) -> InstallError {
    if error.kind() == io::ErrorKind::AlreadyExists {
        InstallError::DuplicateEntry {
            path: path.to_owned(),
        }
    } else {
        error.into()
    }
}

fn read_error(error: io::Error, first_entry: bool) -> InstallError {
    match InstallError::from(error) {
        InstallError::Io(_) if first_entry => InstallError::NotAnArchive,
        error => error,
    }
}

#[derive(Debug)]
struct StreamLimit;

impl fmt::Display for StreamLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Decompressed archive exceeds the size limit")
    }
}

impl std::error::Error for StreamLimit {}

struct CountingReader<R> {
    reader: R,
    remaining: u64,
}

impl<R: Read> Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let allowed = self.remaining.min(buf.len() as u64) as usize;
        if allowed == 0 {
            return match self.reader.read(&mut [0])? {
                0 => Ok(0),
                _ => Err(io::Error::other(StreamLimit)),
            };
        }
        let read = self.reader.read(&mut buf[..allowed])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}
