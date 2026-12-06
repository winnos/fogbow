use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use tempest_project::{atomic, path_key};

#[derive(Deserialize, Serialize)]
struct Selection {
    interpreter: PathBuf,
}

fn path(directory: &Path, root: &Path) -> io::Result<PathBuf> {
    let key = path_key(&root.canonicalize()?);
    Ok(directory.join("python/v1").join(format!("{key}.json")))
}

pub fn load(directory: &Path, root: &Path) -> io::Result<Option<PathBuf>> {
    let path = path(directory, root)?;
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let selection = serde_json::from_slice::<Selection>(&bytes)?;
    Ok(Some(selection.interpreter))
}

pub fn save(directory: &Path, root: &Path, interpreter: &Path) -> io::Result<()> {
    let path = path(directory, root)?;
    fs::create_dir_all(path.parent().expect("selection directory"))?;
    let data = serde_json::to_vec(&Selection {
        interpreter: interpreter.to_owned(),
    })?;
    atomic::write(&path, &data)
}
