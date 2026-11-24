use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

use crate::{DataSource, Error, Secret, sources::EndpointFingerprint};

const PRIVATE_FILE: &str = "data-sources.private.json";

/// Private credentials are saved through [`PrivateStore`].
///
/// ```compile_fail,E0599
/// use tempest_db::Credentials;
/// let credentials = Credentials::default();
/// let _ = Credentials::serialize(&credentials, serde_json::value::Serializer);
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credentials {
    pub password: Option<Secret>,
    pub user: Option<String>,
}

impl Credentials {
    pub fn user_for<'a>(&'a self, source: &'a DataSource) -> Option<&'a str> {
        self.user.as_deref().or(source.user.as_deref())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PrivateEntry {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "read_password",
        serialize_with = "write_password"
    )]
    password: Option<Secret>,
    #[serde(skip_serializing_if = "Option::is_none")]
    user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    endpoint: Option<EndpointFingerprint>,
}

impl PrivateEntry {
    fn credentials(self) -> Credentials {
        Credentials {
            password: self.password,
            user: self.user,
        }
    }
}

fn read_password<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Secret>, D::Error> {
    Ok(Option::<String>::deserialize(input)?.map(Secret::new))
}

fn write_password<S: Serializer>(password: &Option<Secret>, output: S) -> Result<S::Ok, S::Error> {
    password.as_ref().map(Secret::expose).serialize(output)
}

#[derive(Debug)]
pub struct PrivateStore {
    project_root: PathBuf,
    path: PathBuf,
}

impl PrivateStore {
    pub fn new(project_root: &Path, app_support: &Path) -> Result<Self, Error> {
        let project_root = project_root.canonicalize()?;
        let key = path_key(
            git_common_dir(&project_root)?
                .as_deref()
                .unwrap_or(&project_root),
        );
        let path = app_support.join("db").join(key).join(PRIVATE_FILE);
        Ok(Self { project_root, path })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self, id: &str) -> Result<Credentials, Error> {
        Ok(read(&self.path)?
            .remove(id)
            .map_or_else(Credentials::default, PrivateEntry::credentials))
    }

    pub(crate) fn load_for_source(
        &self,
        id: &str,
        source: &DataSource,
    ) -> Result<Credentials, Error> {
        let Some(mut entry) = read(&self.path)?.remove(id) else {
            return Ok(Credentials::default());
        };
        let saved_endpoint = entry.endpoint.take();
        let credentials = entry.credentials();
        if (credentials.password.is_some() || credentials.user.is_some())
            && saved_endpoint.as_ref()
                != Some(&source.endpoint(&self.project_root, credentials.user_for(source)))
        {
            return Err(Error::CredentialsEndpointChanged);
        }
        Ok(credentials)
    }

    /// Save credentials for the source settings the user confirmed.
    pub fn save(
        &self,
        id: &str,
        source: &DataSource,
        credentials: &Credentials,
    ) -> Result<(), Error> {
        let (parent, _lock) = self.lock("data-sources.private.lock")?;
        let path = parent.join(PRIVATE_FILE);
        let mut entries = read(&path)?;
        entries.insert(
            id.to_owned(),
            PrivateEntry {
                password: credentials.password.clone(),
                user: credentials.user.clone(),
                endpoint: Some(source.endpoint(&self.project_root, credentials.user_for(source))),
            },
        );
        let mut staged = tempfile::NamedTempFile::new_in(&parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            staged
                .as_file()
                .set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        serde_json::to_writer_pretty(&mut staged, &entries).map_err(private_json)?;
        staged.write_all(b"\n")?;
        staged.as_file().sync_all()?;
        staged.persist(path).map_err(|failure| failure.error)?;
        #[cfg(unix)]
        fs::File::open(parent)?.sync_all()?;
        Ok(())
    }

    pub(crate) fn lock(&self, name: &str) -> Result<(PathBuf, fs::File), Error> {
        let parent = self
            .path
            .parent()
            .expect("private store has a parent directory");
        let mut directory = fs::DirBuilder::new();
        directory.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            directory.mode(0o700);
        }
        directory.create(parent)?;
        let parent = parent.canonicalize()?;
        if parent.starts_with(&self.project_root) {
            return Err(Error::PrivateStoreInProject);
        }
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(parent.join(name))?;
        lock.lock()?;

        Ok((parent, lock))
    }
}

fn read(path: &Path) -> Result<BTreeMap<String, PrivateEntry>, Error> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.into()),
    };
    serde_json::from_reader(io::BufReader::new(file)).map_err(private_json)
}

fn private_json(error: serde_json::Error) -> Error {
    Error::PrivateJson {
        line: error.line(),
        column: error.column(),
    }
}

fn path_key(canonical: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(canonical.as_os_str().as_encoded_bytes())
    )
}

// Match the project key used by tempest-http for repositories and linked worktrees.
fn git_common_dir(root: &Path) -> Result<Option<PathBuf>, Error> {
    for directory in root.ancestors() {
        let marker = directory.join(".git");
        match fs::metadata(&marker) {
            Ok(metadata) if metadata.is_dir() => return Ok(Some(marker.canonicalize()?)),
            Ok(metadata) if metadata.is_file() => {
                let text = fs::read_to_string(&marker)?;
                let git_dir = text
                    .trim_end()
                    .strip_prefix("gitdir: ")
                    .filter(|path| !path.is_empty())
                    .ok_or(Error::InvalidGitMarker)?;
                let git_dir = directory.join(git_dir).canonicalize()?;
                let common = match fs::read_to_string(git_dir.join("commondir")) {
                    Ok(relative) if !relative.trim_end().is_empty() => {
                        git_dir.join(relative.trim_end()).canonicalize()?
                    }
                    Ok(_) => return Err(Error::InvalidGitMarker),
                    Err(error) if error.kind() == io::ErrorKind::NotFound => git_dir,
                    Err(error) => return Err(error.into()),
                };
                return Ok(Some(common));
            }
            Ok(_) => return Err(Error::InvalidGitMarker),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(None)
}
