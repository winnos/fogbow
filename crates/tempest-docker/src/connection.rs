use std::ffi::OsStr;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use url::Url;

use crate::DockerError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp {
        host: String,
        port: u16,
        tls: Option<TlsFiles>,
    },
    Ssh {
        user: Option<String>,
        host: String,
        port: Option<u16>,
    },
    Context(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsFiles {
    pub ca: PathBuf,
    pub cert: PathBuf,
    pub key: PathBuf,
}

impl TlsFiles {
    pub(crate) fn in_directory(directory: &Path) -> Self {
        Self {
            ca: directory.join("ca.pem"),
            cert: directory.join("cert.pem"),
            key: directory.join("key.pem"),
        }
    }
}

impl Endpoint {
    /// Accepts `unix://PATH`, `tcp://HOST[:PORT]` and `ssh://[USER@]HOST[:PORT]`.
    pub fn parse(input: &str) -> Result<Self, DockerError> {
        let invalid = || DockerError::Invalid("invalid Docker host URL".into());
        if let Some(path) = input.strip_prefix("unix://") {
            return if Path::new(path).is_absolute() && !path.contains('\0') {
                Ok(Self::Unix(path.into()))
            } else {
                Err(invalid())
            };
        }

        let (scheme, authority) = input.split_once("://").ok_or_else(invalid)?;
        if authority.chars().any(char::is_control) {
            return Err(invalid());
        }
        let url = Url::parse(input).map_err(|_| invalid())?;
        let host = url
            .host_str()
            .filter(|host| !host.is_empty())
            .ok_or_else(invalid)?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if url.query().is_some()
            || url.fragment().is_some()
            || !matches!(url.path(), "" | "/")
            || url.password().is_some()
            || url.port() == Some(0)
            || !valid_host(host)
        {
            return Err(invalid());
        }
        let user = url.username();
        let has_user = authority.contains('@');
        match scheme {
            "tcp" if !has_user => Ok(Self::Tcp {
                host: host.into(),
                port: url.port().unwrap_or(2375),
                tls: None,
            }),
            "ssh" if !has_user || valid_ssh_user(user) => Ok(Self::Ssh {
                user: has_user.then(|| user.into()),
                host: host.into(),
                port: url.port(),
            }),
            _ => Err(invalid()),
        }
    }

    pub fn context(name: &str) -> Result<Self, DockerError> {
        if valid_context(name) {
            Ok(Self::Context(name.into()))
        } else {
            Err(DockerError::Invalid("invalid Docker context name".into()))
        }
    }
}

pub(crate) fn valid_context(name: &str) -> bool {
    valid_name(name, b"_.+-")
}

pub(crate) fn valid_host(host: &str) -> bool {
    host.parse::<std::net::Ipv6Addr>().is_ok() || valid_name(host, b".-_")
}

pub(crate) fn valid_ssh_user(user: &str) -> bool {
    user.as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && user
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn valid_name(name: &str, punctuation: &[u8]) -> bool {
    name.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || punctuation.contains(&byte))
}

pub struct DiscoveryEnv<'a> {
    pub docker_host: Option<&'a str>,
    pub docker_context: Option<&'a str>,
    pub docker_tls_verify: Option<&'a OsStr>,
    pub docker_cert_path: Option<&'a Path>,
    pub home: &'a Path,
    pub xdg_runtime_dir: Option<&'a Path>,
    pub system_socket: &'a Path,
}

impl<'a> DiscoveryEnv<'a> {
    pub fn new(home: &'a Path) -> Self {
        Self {
            docker_host: None,
            docker_context: None,
            docker_tls_verify: None,
            docker_cert_path: None,
            home,
            xdg_runtime_dir: None,
            system_socket: Path::new("/var/run/docker.sock"),
        }
    }
}

/// Existing Docker Desktop, system, Colima, OrbStack and XDG sockets in that order.
pub fn existing_sockets(env: &DiscoveryEnv<'_>) -> Vec<PathBuf> {
    [
        env.home.join(".docker/run/docker.sock"),
        env.system_socket.to_path_buf(),
        env.home.join(".colima/default/docker.sock"),
        env.home.join(".orbstack/run/docker.sock"),
    ]
    .into_iter()
    .chain(env.xdg_runtime_dir.map(|dir| dir.join("docker.sock")))
    .filter(|path| {
        path.metadata()
            .is_ok_and(|info| info.file_type().is_socket())
    })
    .collect()
}
