use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

type Values = BTreeMap<String, String>;

pub struct Environments {
    shared: BTreeMap<String, Environment>,
    private: BTreeMap<String, Environment>,
    private_path: PathBuf,
}

pub struct EnvValue<'a> {
    pub value: &'a str,
    pub private: bool,
}

#[derive(Default)]
struct Environment {
    values: Values,
    tls: TlsOptions,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct TlsOptions {
    pub verify: bool,
    pub ca: Option<PathBuf>,
    pub client_cert: Option<PathBuf>,
    pub client_key: Option<PathBuf>,
}

impl Default for TlsOptions {
    fn default() -> Self {
        Self {
            verify: true,
            ca: None,
            client_cert: None,
            client_key: None,
        }
    }
}

#[derive(Debug)]
pub enum EnvError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    SharedTls {
        path: PathBuf,
        environment: String,
    },
    InvalidValue {
        path: PathBuf,
        environment: String,
        name: String,
    },
    InvalidGitMarker(PathBuf),
}

impl fmt::Display for EnvError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Self::Json { path, .. } => write!(f, "{}: invalid environment JSON", path.display()),
            Self::SharedTls { path, environment } => {
                write!(f, "{}: $tls is private ({environment})", path.display())
            }
            Self::InvalidValue {
                path,
                environment,
                name,
            } => write!(
                f,
                "{}: invalid value for {environment}.{name}",
                path.display()
            ),
            Self::InvalidGitMarker(path) => write!(f, "{}: invalid Git marker", path.display()),
        }
    }
}

impl std::error::Error for EnvError {}

impl Environments {
    pub fn load(root: &Path, app_support: &Path) -> Result<Self, EnvError> {
        let root = canonical(root)?;
        let private_path = app_support
            .join("http")
            .join(path_key(
                &git_common_dir(&root)?.unwrap_or_else(|| root.clone()),
            ))
            .join("http-env.private.json");
        let shared = read(&root.join(".tempest/http-env.json"), false)?;
        let private = read(&private_path, true)?;
        Ok(Self {
            shared,
            private,
            private_path,
        })
    }

    pub fn names(&self) -> BTreeSet<&str> {
        self.shared
            .keys()
            .chain(self.private.keys())
            .map(String::as_str)
            .collect()
    }

    pub fn private_path(&self) -> &Path {
        &self.private_path
    }

    pub(crate) fn private_values(
        &self,
        environment: &str,
    ) -> impl Iterator<Item = (&String, &String)> {
        self.private
            .get(environment)
            .into_iter()
            .flat_map(|env| env.values.iter())
    }

    pub fn get(&self, environment: &str, name: &str) -> Option<EnvValue<'_>> {
        if let Some(value) = self
            .private
            .get(environment)
            .and_then(|env| env.values.get(name))
        {
            return Some(EnvValue {
                value,
                private: true,
            });
        }
        self.shared
            .get(environment)?
            .values
            .get(name)
            .map(|value| EnvValue {
                value,
                private: false,
            })
    }

    pub fn tls(&self, environment: &str) -> TlsOptions {
        self.private
            .get(environment)
            .map(|env| env.tls.clone())
            .unwrap_or_default()
    }
}

pub(crate) fn path_key(canonical: &Path) -> String {
    format!(
        "{:x}",
        Sha256::digest(canonical.as_os_str().as_encoded_bytes())
    )
}

fn read(path: &Path, private: bool) -> Result<BTreeMap<String, Environment>, EnvError> {
    let Some(bytes) = optional_read(path)? else {
        return Ok(BTreeMap::new());
    };
    let invalid_json = |source| EnvError::Json {
        path: path.to_owned(),
        source,
    };
    let json: BTreeMap<String, BTreeMap<String, serde_json::Value>> =
        serde_json::from_slice(&bytes).map_err(invalid_json)?;
    json.into_iter()
        .map(|(environment, values)| {
            let mut result = Environment::default();
            for (name, value) in values {
                let value = match value {
                    value if name == "$tls" => {
                        if !private {
                            return Err(EnvError::SharedTls {
                                path: path.to_owned(),
                                environment,
                            });
                        }
                        result.tls = serde_json::from_value(value).map_err(invalid_json)?;
                        for file in [
                            &mut result.tls.ca,
                            &mut result.tls.client_cert,
                            &mut result.tls.client_key,
                        ]
                        .into_iter()
                        .flatten()
                        {
                            if file.is_relative() {
                                *file = path.with_file_name(&*file);
                            }
                        }
                        continue;
                    }
                    serde_json::Value::String(value) => value,
                    serde_json::Value::Bool(value) => value.to_string(),
                    serde_json::Value::Number(value) => value.to_string(),
                    _ => {
                        return Err(EnvError::InvalidValue {
                            path: path.to_owned(),
                            environment,
                            name,
                        });
                    }
                };
                result.values.insert(name, value);
            }
            Ok((environment, result))
        })
        .collect()
}

fn canonical(path: &Path) -> Result<PathBuf, EnvError> {
    path.canonicalize().map_err(|source| EnvError::Io {
        path: path.to_owned(),
        source,
    })
}

fn optional_read(path: &Path) -> Result<Option<Vec<u8>>, EnvError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(EnvError::Io {
            path: path.to_owned(),
            source,
        }),
    }
}

fn git_common_dir(root: &Path) -> Result<Option<PathBuf>, EnvError> {
    for directory in root.ancestors() {
        let marker = directory.join(".git");
        match fs::metadata(&marker) {
            Ok(metadata) if metadata.is_dir() => return canonical(&marker).map(Some),
            Ok(metadata) if metadata.is_file() => {
                let text = fs::read_to_string(&marker).map_err(|source| EnvError::Io {
                    path: marker.clone(),
                    source,
                })?;
                let git_dir = text
                    .trim_end()
                    .strip_prefix("gitdir: ")
                    .filter(|path| !path.is_empty())
                    .ok_or_else(|| EnvError::InvalidGitMarker(marker.clone()))?;
                let git_dir = canonical(&directory.join(git_dir))?;
                let common = git_dir.join("commondir");
                if let Some(bytes) = optional_read(&common)? {
                    let relative = std::str::from_utf8(&bytes)
                        .ok()
                        .map(str::trim_end)
                        .filter(|path| !path.is_empty())
                        .ok_or(EnvError::InvalidGitMarker(common))?;
                    return canonical(&git_dir.join(relative)).map(Some);
                }
                return Ok(Some(git_dir));
            }
            Ok(_) => return Err(EnvError::InvalidGitMarker(marker)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(EnvError::Io {
                    path: marker,
                    source,
                });
            }
        }
    }
    Ok(None)
}
