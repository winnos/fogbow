use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::Error;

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
}

#[derive(Debug)]
pub struct Sources {
    directory: PathBuf,
}

impl Sources {
    pub fn new(project_root: &Path) -> Self {
        Self {
            directory: project_root.join(".tempest"),
        }
    }

    pub fn load(&self) -> Result<BTreeMap<String, DataSource>, Error> {
        match fs::read(self.directory.join("data-sources.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(Error::shared_json),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, id: &str, source: &DataSource) -> Result<(), Error> {
        fs::create_dir_all(&self.directory)?;
        // Lock a stable sibling across the read and atomic replacement.
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.directory.join("data-sources.lock"))?;
        lock.lock()?;
        let mut sources = self.load()?;
        sources.insert(id.to_owned(), source.clone());
        let mut bytes = serde_json::to_vec_pretty(&sources).map_err(Error::shared_json)?;
        bytes.push(b'\n');
        tempest_project::atomic::write(&self.directory.join("data-sources.json"), &bytes)?;
        Ok(())
    }
}
