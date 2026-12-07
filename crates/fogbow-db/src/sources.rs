use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Error, PrivateStore};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EngineKind {
    Sqlite,
    Postgres,
    Mysql,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tls {
    Disable,
    Require,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DataSource {
    pub name: String,
    pub engine: EngineKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls: Option<Tls>,
}

impl DataSource {
    pub fn effective_tls(&self) -> Tls {
        self.tls.unwrap_or(match self.host.as_deref() {
            Some("127.0.0.1" | "::1" | "localhost") => Tls::Disable,
            _ => Tls::Require,
        })
    }

    pub(crate) fn endpoint(&self, project_root: &Path, user: Option<&str>) -> EndpointFingerprint {
        let engine = match self.engine {
            EngineKind::Sqlite => b"sqlite".as_slice(),
            EngineKind::Postgres => b"postgres".as_slice(),
            EngineKind::Mysql => b"mysql".as_slice(),
        };
        let port = self.port.map(u16::to_be_bytes);
        let path = self.path.as_ref().map(|path| project_root.join(path));
        let mut digest = Sha256::new();
        for field in [
            Some(engine),
            self.host.as_deref().map(str::as_bytes),
            port.as_ref().map(<[u8; 2]>::as_slice),
            self.database.as_deref().map(str::as_bytes),
            path.as_deref()
                .map(|path| path.as_os_str().as_encoded_bytes()),
            user.map(str::as_bytes),
        ] {
            if let Some(field) = field {
                digest.update([1]);
                digest.update((field.len() as u64).to_be_bytes());
                digest.update(field);
            } else {
                digest.update([0]);
            }
        }
        EndpointFingerprint(format!("{:x}", digest.finalize()))
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct EndpointFingerprint(String);

#[derive(Debug)]
pub struct Sources {
    project_root: PathBuf,
}

impl Sources {
    pub fn new(project_root: &Path) -> Self {
        Self {
            project_root: project_root.to_owned(),
        }
    }

    pub fn load(&self) -> Result<BTreeMap<String, DataSource>, Error> {
        let path = fogbow_project::legacy::config_file(&self.project_root, "data-sources.json");
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(Error::shared_json),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, app_support: &Path, id: &str, source: &DataSource) -> Result<(), Error> {
        let private = PrivateStore::new(&self.project_root, app_support)?;
        let (_, _lock) = private.lock("data-sources.lock")?;
        let directory = self.project_root.join(fogbow_project::legacy::CONFIG_DIR);
        fogbow_project::legacy::check_config_write(&self.project_root, &directory)?;
        fs::create_dir_all(&directory)?;
        let mut sources = self.load()?;
        sources.insert(id.to_owned(), source.clone());
        let mut bytes = serde_json::to_vec_pretty(&sources).map_err(Error::shared_json)?;
        bytes.push(b'\n');
        fogbow_project::atomic::write(&directory.join("data-sources.json"), &bytes)?;
        Ok(())
    }
}
